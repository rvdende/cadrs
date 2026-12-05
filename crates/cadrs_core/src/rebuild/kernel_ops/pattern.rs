//! Rebuilding patterns and mirrors (P3.8, PS22–PS26). A child of `rebuild::kernel_ops`, so it
//! shares its helpers (face lookup, merging, cutting, finishing).
//!
//! - Every copy is a kernel body moved by a [`Motion`] (a reflection for a mirror). Its faces are
//!   renamed `FaceOrigin::Instance { of, face, instance }` under the pattern's id, so the copies'
//!   faces have names of their own that survive rebuilds ("Face of Linear pattern 1").
//! - **Part**: the parts copied; New makes one part per copy (with the seed's palette entry and
//!   `source`, so it shows the seed's appearance and material, PS9.6). The other tabs use the
//!   seeds with the copies (issue #300): Add joins both to the merge scope's parts they touch;
//!   Remove and Intersect use both as tools on the merge scope, and the seeds are gone.
//! - **Face**: the pocket or boss the faces bound (`Kernel::face_tool`), copied and cut or added.
//! - **Feature** with Reapply: each instance's features are rebuilt with their sketches moved
//!   and their references to the patterned features' faces and edges mapped to the instance's
//!   (references to other geometry stay: an "Up to face" stops at the same face, PS27.5). The
//!   instances' faces are renamed afterwards.
//! - **Feature** without Reapply, and Feature mirror: the material the features removed and
//!   added (the parts before them less the parts after, and the other way) copied, cut and added.

use std::collections::{HashMap, HashSet};

use super::*;
use cadrs_kernel::naming::{self, BodyNames};
use cadrs_kernel::{Axis, BoolOp, FaceId, Kernel, Motion, PointClass};
use cadrs_sketch::{FaceName, FaceOrigin, FeaturePlane, PlaneFrame, PlaneRef};
use nalgebra::{Point3, Unit, Vector3};

use crate::applied::EdgeOrFace;
use crate::document::{AxisRef, DirectionRef, EdgeRef, FaceRef, UpTo, VertexRef};
use crate::pattern::{
    InstanceDot, MirrorFeature, MirrorPlane, PatternFeature, PatternKind, PatternType,
};

/// One copy: its grid index, its instance number (1, 2, …; the names use it) and its motion.
#[derive(Debug, Clone)]
pub(super) struct Instance {
    pub(super) index: [u32; 2],
    number: u32,
    /// (P3I.5: read by the sheet-metal-aware face patterns.)
    pub(super) motion: Motion,
    /// Its scale about its own centre of mass (a scaled feature pattern's), else 1.
    pub(super) scale: f64,
    /// What it is scaled about: a point, else each solid's own centre of mass.
    pub(super) about: Option<Point3<f64>>,
}

fn about_point(a: crate::pattern::ScaleAbout) -> Option<Point3<f64>> {
    match a {
        crate::pattern::ScaleAbout::OwnCentre => None,
        crate::pattern::ScaleAbout::Point(p) => Some(Point3::from(v3(p))),
    }
}

fn v3(p: [f64; 3]) -> Vector3<f64> {
    Vector3::new(p[0], p[1], p[2])
}

fn arr(v: Vector3<f64>) -> [f64; 3] {
    [v.x, v.y, v.z]
}

/// The id of instance `k` of feature `f` of the pattern `pattern` (Reapply): stable, so the
/// instance's names are.
fn instance_id(pattern: FeatureId, f: FeatureId, k: u32) -> FeatureId {
    let mut bytes = pattern.0.as_bytes().to_vec();
    bytes.extend_from_slice(f.0.as_bytes());
    bytes.extend_from_slice(&k.to_le_bytes());
    let hi = naming::stable_hash(&bytes);
    bytes.push(0x5a);
    let lo = naming::stable_hash(&bytes);
    FeatureId(uuid::Uuid::from_u128(
        (u128::from(hi) << 64) | u128::from(lo),
    ))
}

/// The name a copy gives the face named `n`.
use crate::pattern::instance_face;
use crate::rebuild::profiled;

/// A seed's names as its instance `k`'s: every face an instance of its original, the edges
/// and vertices named from those (the copy has the seed's topology, so the names line up with
/// the kernel's faces, edges and vertices by index as the seed's do).
fn instance_body_names(op: cadrs_kernel::OpId, names: &BodyNames, k: u32) -> BodyNames {
    let face = |n: &FaceName| instance_face(op, n, k);
    BodyNames {
        faces: names.faces.iter().map(face).collect(),
        edges: names
            .edges
            .iter()
            .map(|e| {
                e.map(|e| {
                    cadrs_sketch::EdgeName::new(face(&e.faces[0]), face(&e.faces[1]), e.index)
                })
            })
            .collect(),
        vertices: names
            .vertices
            .iter()
            .map(|v| {
                v.map(|v| {
                    let mut faces = v.faces.map(|f| face(&f));
                    faces.sort();
                    cadrs_sketch::VertexName {
                        faces,
                        index: v.index,
                    }
                })
            })
            .collect(),
        aliases: names
            .aliases
            .iter()
            .map(|(a, b)| (face(a), face(b)))
            .collect(),
    }
}

/// A rigid motion as a pose (its rotation's rows and its translation).
fn pose_of(m: &Motion) -> crate::assembly::Pose {
    let l = &m.linear;
    crate::assembly::Pose {
        rotation: [
            [l[(0, 0)], l[(0, 1)], l[(0, 2)]],
            [l[(1, 0)], l[(1, 1)], l[(1, 2)]],
            [l[(2, 0)], l[(2, 1)], l[(2, 2)]],
        ],
        translation: [m.translation.x, m.translation.y, m.translation.z],
    }
}

// ---------------------------------------------------------------------------------------------
// Curve pattern paths

/// A piece of a curve pattern's path, in model space.
#[derive(Debug, Clone, Copy)]
enum Seg {
    Line(Vector3<f64>, Vector3<f64>),
    /// Round `n` from the point `c + r·from`, through `sweep` radians (signed about `n`).
    Arc {
        c: Vector3<f64>,
        n: Vector3<f64>,
        r: f64,
        from: Vector3<f64>,
        sweep: f64,
    },
}

impl Seg {
    fn len(&self) -> f64 {
        match *self {
            Seg::Line(a, b) => (b - a).norm(),
            Seg::Arc { r, sweep, .. } => r * sweep.abs(),
        }
    }

    fn at(&self, s: f64) -> (Vector3<f64>, Vector3<f64>) {
        match *self {
            Seg::Line(a, b) => {
                let d = (b - a).normalize();
                (a + d * s, d)
            }
            Seg::Arc {
                c,
                n,
                r,
                from,
                sweep,
            } => {
                let t = if sweep >= 0.0 { s / r } else { -s / r };
                let side = n.cross(&from);
                let radial = from * t.cos() + side * t.sin();
                let tangent = (side * t.cos() - from * t.sin()) * sweep.signum();
                (c + radial * r, tangent)
            }
        }
    }

    fn start(&self) -> Vector3<f64> {
        self.at(0.0).0
    }

    fn end(&self) -> Vector3<f64> {
        self.at(self.len()).0
    }

    fn reversed(&self) -> Seg {
        match *self {
            Seg::Line(a, b) => Seg::Line(b, a),
            Seg::Arc { c, n, r, sweep, .. } => {
                let e = self.end();
                Seg::Arc {
                    c,
                    n,
                    r,
                    from: (e - c) / r,
                    sweep: -sweep,
                }
            }
        }
    }
}

/// The path's pieces, chained end to end, starting at the end nearest `start`.
fn chain_path(mut segs: Vec<Seg>, start: Vector3<f64>) -> Result<Vec<Seg>, String> {
    if segs.is_empty() {
        return Err("The path is empty".into());
    }
    let tol = 1e-4;
    // The free ends (touching no other piece); a closed path has none.
    let ends: Vec<(usize, bool)> = (0..segs.len())
        .flat_map(|i| [(i, false), (i, true)])
        .filter(|&(i, at_end)| {
            let p = if at_end {
                segs[i].end()
            } else {
                segs[i].start()
            };
            !segs.iter().enumerate().any(|(j, s)| {
                j != i && ((s.start() - p).norm() < tol || (s.end() - p).norm() < tol)
            })
        })
        .collect();
    let pick = if ends.is_empty() {
        (0..segs.len()).map(|i| (i, false)).collect::<Vec<_>>()
    } else {
        ends
    };
    let (first, at_end) = pick
        .into_iter()
        .min_by(|a, b| {
            let d = |(i, e): (usize, bool)| {
                (if e { segs[i].end() } else { segs[i].start() } - start).norm()
            };
            d(*a).total_cmp(&d(*b))
        })
        .expect("a piece");
    let s0 = segs.remove(first);
    let mut out = vec![if at_end { s0.reversed() } else { s0 }];
    while !segs.is_empty() {
        let tail = out.last().expect("one").end();
        let Some(i) = segs
            .iter()
            .position(|s| (s.start() - tail).norm() < tol || (s.end() - tail).norm() < tol)
        else {
            return Err("The path's pieces must join end to end".into());
        };
        let s = segs.remove(i);
        out.push(if (s.start() - tail).norm() < tol {
            s
        } else {
            s.reversed()
        });
    }
    Ok(out)
}

/// A point and unit tangent `s` along a chained path.
fn path_at(path: &[Seg], s: f64) -> (Vector3<f64>, Vector3<f64>) {
    let mut left = s;
    for seg in path {
        let l = seg.len();
        if left <= l + 1e-9 {
            return seg.at(left.clamp(0.0, l));
        }
        left -= l;
    }
    let last = path.last().expect("a piece");
    last.at(last.len())
}

/// The normal of the plane a path lies in, if it lies in one.
fn path_plane(path: &[Seg]) -> Option<Vector3<f64>> {
    let mut pts: Vec<Vector3<f64>> = Vec::new();
    let total: f64 = path.iter().map(Seg::len).sum();
    for i in 0..=32 {
        pts.push(path_at(path, total * f64::from(i) / 32.0).0);
    }
    for seg in path {
        if let Seg::Arc { n, .. } = seg {
            let n = n.normalize();
            if pts.iter().all(|p| (p - pts[0]).dot(&n).abs() < 1e-6) {
                return Some(n);
            }
        }
    }
    let a = pts[0];
    let far = pts
        .iter()
        .copied()
        .max_by(|p, q| (p - a).norm().total_cmp(&(q - a).norm()))?;
    let d = far - a;
    let off = pts.iter().copied().max_by(|p, q| {
        d.cross(&(p - a))
            .norm()
            .total_cmp(&d.cross(&(q - a)).norm())
    })?;
    let n = d.cross(&(off - a));
    if n.norm() < 1e-9 {
        return None;
    }
    let n = n.normalize();
    pts.iter()
        .all(|p| (p - a).dot(&n).abs() < 1e-6)
        .then_some(n)
}

impl Rebuilder {
    /// The pieces of a curve pattern's path (sketch curves exactly; part edges by their exact
    /// circle, else their polyline).
    fn path_segments(
        &self,
        before: &[Feature],
        state: &State,
        path: &[crate::advanced::PathRef],
    ) -> Result<Vec<Seg>, String> {
        use crate::advanced::PathRef;
        let lost = || "The path no longer exists".to_string();
        let mut out = Vec::new();
        let sketch_curve = |sketch: FeatureId,
                            curve: cadrs_sketch::CurveId,
                            out: &mut Vec<Seg>|
         -> Result<(), String> {
            let sk = before
                .iter()
                .find(|f| f.id == sketch)
                .and_then(|f| f.sketch())
                .ok_or_else(lost)?;
            let frame = sk.plane.ok_or_else(lost)?.frame();
            let g = &sk.geometry;
            let w = |p: cadrs_sketch::Vec2| v3(frame.to_world(p));
            match g.curves.get(curve).ok_or_else(lost)?.kind {
                CurveKind::Line { a, b } => out.push(Seg::Line(w(g.pos(a)), w(g.pos(b)))),
                CurveKind::Arc { .. } => {
                    let a = g.arc_geom(curve).ok_or_else(lost)?;
                    let from =
                        v3(frame.u) * a.start_angle.cos() + v3(frame.v) * a.start_angle.sin();
                    out.push(Seg::Arc {
                        c: w(a.center),
                        n: v3(frame.normal()),
                        r: a.radius,
                        from,
                        sweep: a.sweep,
                    });
                }
                CurveKind::Circle { center, radius } => out.push(Seg::Arc {
                    c: w(g.pos(center)),
                    n: v3(frame.normal()),
                    r: radius,
                    from: v3(frame.u),
                    sweep: std::f64::consts::TAU,
                }),
                CurveKind::Ellipse { .. }
                | CurveKind::EllipseOffset { .. }
                | CurveKind::EllipseArc { .. } => {
                    return Err("A curve pattern can't follow an ellipse yet".into());
                }
                CurveKind::Spline { .. } | CurveKind::Bezier { .. } => {
                    let pts = cadrs_sketch::hit::curve_polyline(g, curve);
                    for w2 in pts.windows(2) {
                        out.push(Seg::Line(w(w2[0]), w(w2[1])));
                    }
                }
            }
            Ok(())
        };
        for p in path {
            match p {
                PathRef::SketchCurve { sketch, curve } => sketch_curve(*sketch, *curve, &mut out)?,
                PathRef::Curve(f) => {
                    let pts = state.curves.get(f).ok_or_else(lost)?.polyline();
                    for w2 in pts.windows(2) {
                        out.push(Seg::Line(v3(w2[0]), v3(w2[1])));
                    }
                }
                PathRef::Sketch(s) => {
                    let sk = before
                        .iter()
                        .find(|f| f.id == *s)
                        .and_then(|f| f.sketch())
                        .ok_or_else(lost)?;
                    let ids: Vec<cadrs_sketch::CurveId> = sk
                        .geometry
                        .curves
                        .iter()
                        .filter(|(_, c)| !c.construction)
                        .map(|(id, _)| id)
                        .collect();
                    for c in ids {
                        sketch_curve(*s, c, &mut out)?;
                    }
                }
                PathRef::Edge(e) => {
                    let (part, _) = super::applied::edge_ids(state, e).ok_or_else(lost)?;
                    let edge = part.part.solid.edge(&e.edge).ok_or_else(lost)?;
                    let (a, b) = (
                        v3(edge.points[0]),
                        v3(*edge.points.last().ok_or_else(lost)?),
                    );
                    match edge.circle {
                        Some(c) => {
                            let (cc, n) = (v3(c.center), v3(c.normal).normalize());
                            let from = (a - cc).normalize();
                            let closed = (a - b).norm() < 1e-6;
                            let sweep = if closed {
                                std::f64::consts::TAU
                            } else {
                                let to = (b - cc).normalize();
                                // The way the polyline goes round.
                                let mid = v3(edge.midpoint()) - cc;
                                let ang = |v: Vector3<f64>| {
                                    n.cross(&from)
                                        .dot(&v)
                                        .atan2(from.dot(&v))
                                        .rem_euclid(std::f64::consts::TAU)
                                };
                                let (am, ab) = (ang(mid), ang(to));
                                if am < ab {
                                    ab
                                } else {
                                    ab - std::f64::consts::TAU
                                }
                            };
                            out.push(Seg::Arc {
                                c: cc,
                                n,
                                r: c.radius,
                                from,
                                sweep,
                            });
                        }
                        None => {
                            for w in edge.points.windows(2) {
                                out.push(Seg::Line(v3(w[0]), v3(w[1])));
                            }
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Every instance of a pattern but the seed (skipped ones too), with its motion.
    pub(super) fn pattern_instances(
        &self,
        before: &[Feature],
        x: &PatternFeature,
        state: &State,
        reference: Vector3<f64>,
    ) -> Result<Vec<Instance>, String> {
        let grid = x.grid();
        let n1 = x.first.count.max(1);
        let number = |i: [u32; 2]| i[1] * n1 + i[0] + 1;
        let mut out = Vec::new();
        match x.kind {
            PatternKind::Linear => {
                let dir = |d: &crate::pattern::LinearDirection| -> Result<Vector3<f64>, String> {
                    let r = d.direction.ok_or("Select a direction")?;
                    let u = self.direction(before, state, &r)?.into_inner();
                    Ok(if d.flip { -u } else { u } * d.distance)
                };
                let d1 = dir(&x.first)?;
                let d2 = if x.second_on {
                    dir(&x.second)?
                } else {
                    Vector3::zeros()
                };
                for (i, o) in grid.into_iter().skip(1) {
                    out.push(Instance {
                        index: i,
                        number: number(i),
                        motion: Motion::translation(d1 * o[0] + d2 * o[1]),
                        scale: 1.0,
                        about: None,
                    });
                }
            }
            PatternKind::Circular => {
                let axis = self.axis(before, state, &x.axis.ok_or("Select an axis of pattern")?)?;
                let step = x.angle_step().to_radians();
                // (a second, linear direction: each turned copy moved along it as well)
                let d2 = match (x.second_on, x.second.direction) {
                    (true, Some(r)) => {
                        let u = self.direction(before, state, &r)?.into_inner();
                        (if x.second.flip { -u } else { u }) * x.second.distance
                    }
                    _ => Vector3::zeros(),
                };
                for (i, o) in grid.into_iter().skip(1) {
                    out.push(Instance {
                        index: i,
                        number: number(i),
                        motion: Motion::rotation(&axis, step * o[0])
                            .then(&Motion::translation(d2 * o[1])),
                        scale: 1.0,
                        about: None,
                    });
                }
            }
            PatternKind::Scale => {
                // (where the seed is: only scaled)
                for (i, _) in grid.into_iter().skip(1) {
                    out.push(Instance {
                        index: i,
                        number: number(i),
                        motion: Motion::identity(),
                        scale: 1.0,
                        about: None,
                    });
                }
            }
            PatternKind::Curve => {
                let path = chain_path(self.path_segments(before, state, &x.path)?, reference)?;
                let total: f64 = path.iter().map(Seg::len).sum();
                let closed = (path[0].start() - path.last().expect("one").end()).norm() < 1e-6;
                let n = f64::from(x.first.count.max(1));
                let spacing = if x.equal_spacing {
                    if closed {
                        total / n
                    } else if n > 1.0 {
                        total / (n - 1.0)
                    } else {
                        0.0
                    }
                } else {
                    x.first.distance
                };
                let (p0, t0) = path_at(&path, 0.0);
                let normal = path_plane(&path);
                for (i, o) in grid.into_iter().skip(1) {
                    // (An instance a hair past the end, a distance typed rounded, is at the end.)
                    let s = spacing * o[0];
                    if s < -1e-9 || s > total + 1e-4 {
                        return Err("Instances run past the end of the path; reduce the count or the distance".into());
                    }
                    let s = s.min(total);
                    let (p, t) = path_at(&path, s);
                    let mut motion = Motion::translation(p - p0);
                    if x.tangent_to_curve {
                        let (axis_dir, angle) = match normal {
                            Some(nrm) => (nrm, nrm.dot(&t0.cross(&t)).atan2(t0.dot(&t))),
                            None => {
                                let c = t0.cross(&t);
                                if c.norm() < 1e-12 {
                                    (Vector3::z(), 0.0)
                                } else {
                                    (c.normalize(), c.norm().atan2(t0.dot(&t)))
                                }
                            }
                        };
                        let turn = Motion::rotation(
                            &Axis {
                                origin: Point3::from(p0),
                                dir: Unit::new_normalize(axis_dir),
                            },
                            angle,
                        );
                        motion = turn.then(&motion);
                    }
                    out.push(Instance {
                        index: i,
                        number: number(i),
                        motion,
                        scale: 1.0,
                        about: None,
                    });
                }
            }
        }
        let scales = x.scales();
        let about = x.scale.as_ref().and_then(|k| about_point(k.about));
        for (k, inst) in out.iter_mut().enumerate() {
            inst.scale = scales.get(k + 1).copied().unwrap_or(1.0);
            inst.about = about;
        }
        Ok(out)
    }

    /// The point a pattern's Skip dots are copies of: the seeds' centre.
    fn seed_reference(
        &self,
        state: &State,
        pattern_type: PatternType,
        parts: &[PartId],
        features: &[FeatureId],
        faces: &[FaceRef],
    ) -> Vector3<f64> {
        let mut pts: Vec<Vector3<f64>> = Vec::new();
        match pattern_type {
            PatternType::Part => {
                for p in parts.iter().filter_map(|p| state.part(*p)) {
                    if let Some(m) = p.part.mass {
                        pts.push(m.center_of_mass.coords);
                    }
                }
            }
            PatternType::Feature => {
                for p in &state.parts {
                    for f in &p.part.solid.faces {
                        if features.iter().any(|x| x.0 == f.name.op)
                            && let Some(c) = f.center
                        {
                            pts.push(v3(c));
                        }
                    }
                }
            }
            PatternType::Face => {
                let parts: Vec<Part> = state.parts.iter().map(|p| (*p.part).clone()).collect();
                for f in faces {
                    if let Some((p, i)) = crate::mate::find_face(&parts, f)
                        && let Some(c) = p.solid.faces[i].center.or_else(|| p.solid.face_point(i))
                    {
                        pts.push(v3(c));
                    }
                }
            }
        }
        if pts.is_empty() {
            return Vector3::zeros();
        }
        pts.iter().sum::<Vector3<f64>>() / pts.len() as f64
    }

    /// A Linear, Circular or Curve pattern.
    pub(in crate::rebuild) fn pattern(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &PatternFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let reference = self.seed_reference(state, x.pattern_type, &x.parts, &x.features, &x.faces);
        let all = self.pattern_instances(before, x, state, reference)?;
        let dots: Vec<InstanceDot> = all
            .iter()
            .map(|i| InstanceDot {
                index: i.index,
                at: arr(i.motion.point(&Point3::from(reference)).coords),
                skipped: x.is_skipped(i.index[0], i.index[1]),
            })
            .collect();
        let make: Vec<Instance> = all
            .into_iter()
            .filter(|i| !x.is_skipped(i.index[0], i.index[1]))
            .collect();
        let out = if make.is_empty() {
            // Every instance skipped (or a count of 1): nothing changes.
            Ok(Output {
                state: state.clone(),
                error: None,
                warning: None,
                contacts: None,
                owned: Vec::new(),
                stage: None,
                axis: None,
                arrows: Vec::new(),
                dots: None,
                uses: Vec::new(),
            })
        } else {
            let merge = Merge {
                op: x.op,
                merge_all: x.merge_all,
                scope: &x.merge_scope,
                scope_set: false,
                surface: all_surfaces(state, &x.parts),
            };
            match x.pattern_type {
                PatternType::Part => self.copy_parts(id, &x.parts, &make, &merge, state),
                PatternType::Feature if x.reapply && x.scale.is_some() => Err(
                    "A scaled pattern copies what the features made: turn off Reapply features"
                        .into(),
                ),
                PatternType::Feature if x.reapply => {
                    self.reapply(before, id, &x.features, &make, state)
                }
                PatternType::Feature => {
                    self.copy_feature_effect(before, id, &x.features, &make, state)
                }
                PatternType::Face => self.copy_faces(id, &x.faces, &make, state),
            }
        };
        out.map(|mut o| {
            o.dots = Some(dots);
            o
        })
    }

    /// A mirror.
    pub(in crate::rebuild) fn mirror(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &MirrorFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let lost = || "The mirror plane no longer exists".to_string();
        let frame: PlaneFrame = match x.plane.ok_or("Select a mirror plane")? {
            MirrorPlane::Plane(p) => super::advanced::plane_of(state, &p).ok_or_else(lost)?,
            MirrorPlane::Face(f) => {
                let (part, _) = face_ids(state, &f).ok_or_else(lost)?;
                face_frame(part, &f).ok_or("The mirror plane must be a flat face")?
            }
            MirrorPlane::Connector(c) => super::super::connector_frame(before, state, &c)?,
        };
        let motion = Motion::reflection(
            Point3::from(frame.origin),
            Unit::new_normalize(v3(frame.normal())),
        );
        let make = vec![Instance {
            index: [1, 0],
            number: 1,
            motion,
            scale: x.scale.as_ref().map_or(1.0, |k| k.factor),
            about: x.scale.as_ref().and_then(|k| about_point(k.about)),
        }];
        let merge = Merge {
            op: x.op,
            merge_all: x.merge_all,
            scope: &x.merge_scope,
            scope_set: false,
            // Surfaces' copies join them along their common edges.
            surface: x.mirror_type == PatternType::Part && all_surfaces(state, &x.parts),
        };
        match x.mirror_type {
            PatternType::Part => self.copy_parts(id, &x.parts, &make, &merge, state),
            PatternType::Feature if x.reapply => {
                self.reapply(before, id, &x.features, &make, state)
            }
            PatternType::Feature => self.copy_feature_effect(before, id, &x.features, &make, state),
            PatternType::Face => self.copy_faces(id, &x.faces, &make, state),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Copies

    /// Names for a moved copy of a body named `source` (by the copy's history): every face an
    /// instance of its original.
    pub(super) fn instance_names(
        &self,
        body: BodyId,
        history: &cadrs_kernel::History,
        source: &BodyNames,
        op: cadrs_kernel::OpId,
        k: u32,
    ) -> Result<BodyNames, String> {
        let n = self.kernel.faces(body).map_err(|e| e.to_string())?.len();
        let mut faces: Vec<Option<FaceName>> = vec![None; n];
        for (f, input) in &history.modified {
            if let (Some(slot), Some(sn)) = (faces.get_mut(f.0 as usize), source.face(input.face)) {
                *slot = Some(instance_face(op, &sn, k));
            }
        }
        let faces: Vec<FaceName> = faces
            .into_iter()
            .enumerate()
            .map(|(i, f)| {
                f.unwrap_or_else(|| FaceName::new(op, FaceOrigin::Unnamed { index: i as u32 }))
            })
            .collect();
        let mut names = self.names_from_faces(body, faces)?;
        // The source's merged-away names carry over: a reference to the copy of a face the
        // kernel merged into another finds the copy of that face.
        names.aliases = source
            .aliases
            .iter()
            .map(|(a, b)| (instance_face(op, a, k), instance_face(op, b, k)))
            .collect();
        Ok(names)
    }

    /// Edge and vertex names for a body whose faces are named `faces`.
    pub(super) fn names_from_faces(
        &self,
        body: BodyId,
        faces: Vec<FaceName>,
    ) -> Result<BodyNames, String> {
        let edges = self.kernel.edges(body).map_err(|e| e.to_string())?;
        let vertices = self.kernel.vertices(body).map_err(|e| e.to_string())?;
        Ok(BodyNames {
            edges: naming::name_edges(&faces, &edges, naming::joint_tolerance(&edges)),
            vertices: naming::name_vertices(&faces, &edges, &vertices),
            faces,
            aliases: Vec::new(),
        })
    }

    /// `body` (named `names`) moved by each instance's motion, the copies renamed.
    fn copies_of(
        &mut self,
        id: FeatureId,
        body: BodyId,
        names: &BodyNames,
        make: &[Instance],
    ) -> Result<Vec<(BodyId, BodyNames)>, String> {
        let mut out: Vec<(BodyId, BodyNames)> = Vec::new();
        let scaled = |inst: &Instance| (inst.scale - 1.0).abs() > 1e-12;
        // A scaled copy scales each solid of the body about its own centre of mass, carried
        // with the instance (FreeCAD's Scaled: every copy about its own centre): the pieces, with
        // their faces' faces of `body`.
        let mut pieces: Vec<(BodyId, Point3<f64>, Vec<FaceId>)> = Vec::new();
        if make.iter().any(scaled) {
            let split = self
                .kernel
                .split_solids(body)
                .map_err(|e| format!("Copy failed: {e}"))?;
            for r in split {
                let b = r.bodies[0];
                let n = self.kernel.faces(b).map(|f| f.len()).unwrap_or(0);
                let mut of = vec![FaceId(u64::MAX); n];
                for (f, input) in &r.history.modified {
                    if let Some(slot) = of.get_mut(f.0 as usize) {
                        *slot = input.face;
                    }
                }
                match self.kernel.mass_properties(b) {
                    Ok(m) => pieces.push((b, m.center_of_mass, of)),
                    Err(e) => {
                        self.kernel.release(b);
                        for (p, ..) in &pieces {
                            self.kernel.release(*p);
                        }
                        return Err(format!("Copy failed: {e}"));
                    }
                }
            }
        }
        let mut result = Ok(());
        'instances: for inst in make {
            let copies: Vec<Result<(BodyId, cadrs_kernel::History), String>> = if scaled(inst) {
                // p ↦ R·(c + s·(p − c)) + t
                let r = inst.motion.linear;
                let m = r * inst.scale;
                pieces
                    .iter()
                    .map(|(b, c, of)| {
                        let c = inst.about.unwrap_or(*c);
                        let t = r * (c.coords * (1.0 - inst.scale)) + inst.motion.translation;
                        self.kernel
                            .transform_affine(*b, m, t)
                            .map(|r| {
                                let mut h = r.history;
                                for (_, input) in &mut h.modified {
                                    if let Some(f) = of.get(input.face.0 as usize) {
                                        input.face = *f;
                                        input.body = body;
                                    }
                                }
                                (r.bodies[0], h)
                            })
                            .map_err(|e| format!("Copy failed: {e}"))
                    })
                    .collect()
            } else {
                vec![
                    self.kernel
                        .transform_motion(body, &inst.motion)
                        .map(|r| (r.bodies[0], r.history))
                        .map_err(|e| format!("Copy failed: {e}")),
                ]
            };
            for copy in copies {
                match copy.and_then(|(b, h)| {
                    match self.instance_names(b, &h, names, id.0, inst.number) {
                        Ok(n) => Ok((b, n)),
                        Err(e) => {
                            self.kernel.release(b);
                            Err(e)
                        }
                    }
                }) {
                    Ok(c) => out.push(c),
                    Err(e) => {
                        result = Err(e);
                        break 'instances;
                    }
                }
            }
        }
        for (p, ..) in &pieces {
            self.kernel.release(*p);
        }
        if let Err(e) = result {
            self.release_all(&out);
            return Err(e);
        }
        Ok(out)
    }

    fn release_all(&mut self, bodies: &[(BodyId, BodyNames)]) {
        for (b, _) in bodies {
            self.kernel.release(*b);
        }
    }

    /// Several copies as one body (their union; they may lie apart), with the bodies `with`
    /// (the parts they are copies of, where those are tools too). The copies are released,
    /// `with` are not.
    fn join(
        &mut self,
        id: FeatureId,
        mut copies: Vec<(BodyId, BodyNames)>,
        with: &[(BodyId, BodyNames)],
    ) -> Result<(BodyId, BodyNames), String> {
        if copies.len() == 1 && with.is_empty() {
            return Ok(copies.pop().expect("one"));
        }
        let all: Vec<&(BodyId, BodyNames)> = copies.iter().chain(with).collect();
        let first = all[0].0;
        let rest: Vec<BodyId> = all[1..].iter().map(|(b, _)| *b).collect();
        let t0 = web_time::Instant::now();
        let joined = self
            .kernel
            .boolean(BoolOp::Union, first, &rest)
            .and_then(|r| {
                profiled("pattern's union of the copies", t0);
                let body = r.bodies[0];
                let inputs: Vec<(BodyId, &BodyNames)> = all.iter().map(|(b, n)| (*b, n)).collect();
                Ok((
                    body,
                    naming::name_body(&self.kernel, body, id.0, &r.history, &inputs)?,
                ))
            });
        self.release_all(&copies);
        joined.map_err(|e| format!("Joining the copies failed: {e}"))
    }

    /// Part pattern or mirror: copies of the parts, New or combined with the merge scope.
    fn copy_parts(
        &mut self,
        id: FeatureId,
        seeds: &[PartId],
        make: &[Instance],
        merge: &Merge,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let op = id.0;
        if merge.op == BooleanOp::New && make.iter().all(|i| i.motion.linear.determinant() > 0.0) {
            return self.copy_parts_moved(id, seeds, make, state);
        }
        let t0 = web_time::Instant::now();
        let mut copies: Vec<(BodyId, BodyNames, PartId, u32)> = Vec::new();
        for seed in seeds {
            let Some(p) = state.part(*seed) else {
                for (b, ..) in &copies {
                    self.kernel.release(*b);
                }
                return Err("A selected part no longer exists".into());
            };
            let (Some(body), names, palette) = (p.body, p.names.clone(), p.part.palette) else {
                continue;
            };
            match self.copies_of(id, body, &names, make) {
                Ok(c) => copies.extend(c.into_iter().map(|(b, n)| (b, n, *seed, palette))),
                Err(e) => {
                    for (b, ..) in &copies {
                        self.kernel.release(*b);
                    }
                    return Err(e);
                }
            }
        }
        profiled("pattern's copies", t0);
        if copies.is_empty() {
            return Err("There is nothing to copy".into());
        }
        if merge.op == BooleanOp::New {
            let mut next = (**state).clone();
            let mut placed: Vec<Placed> = Vec::new();
            let mut sources: Vec<(PartId, PartId, u32)> = Vec::new();
            for (b, names, seed, palette) in copies {
                let pieces = self.split_named(b, op, &names, &HashMap::new());
                self.kernel.release(b);
                for piece in pieces? {
                    let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                    let pid = Self::new_id(id, &next, &taken);
                    sources.push((pid, seed, palette));
                    placed.push((pid, piece));
                }
            }
            next.geoms = state.geoms.clone();
            let mut out =
                self.finish(id, placed, next, op, state.geoms.clone(), PartKind::Solid)?;
            // PS9.6: a copy looks like its seed, and a surface's mirror image is a surface.
            if let Some(st) = Arc::get_mut(&mut out.state) {
                for (pid, seed, palette) in sources {
                    let kind = state.part(seed).map(|p| p.part.kind);
                    if let Some(p) = st.parts.iter_mut().find(|q| q.part.id == pid) {
                        p.part_mut().source = Some(seed);
                        p.part_mut().palette = palette;
                        if let Some(kind) = kind {
                            p.part_mut().kind = kind;
                        }
                    }
                }
            }
            return Ok(out);
        }
        let copies: Vec<(BodyId, BodyNames)> =
            copies.into_iter().map(|(b, n, ..)| (b, n)).collect();
        if matches!(merge.op, BooleanOp::Remove | BooleanOp::Intersect) && !merge.surface {
            return self.cut_with_parts(id, seeds, copies, merge, state);
        }
        let t0 = web_time::Instant::now();
        let joined = self.join(id, copies, &[])?;
        profiled("pattern's join", t0);
        if merge.op == BooleanOp::Add
            && !merge.surface
            && (merge.merge_all || !merge.scope.is_empty())
        {
            return self.add_with_parts(id, seeds, joined, merge, state);
        }
        // Add with no merge scope: the copies merge with the seed parts they touch, as Onshape's
        // part pattern and mirror do, not with every part they touch (a mirrored half of a cover
        // that reaches the frame stays part of the cover); touching none, they are new parts.
        let own: Vec<PartId>;
        let narrowed;
        let merge = if merge.op == BooleanOp::Add && !merge.merge_all && merge.scope.is_empty() {
            let touches = self.contacts(joined.0, state, false, true).touches;
            own = seeds
                .iter()
                .copied()
                .filter(|s| touches.contains(s))
                .collect();
            narrowed = Merge {
                op: if own.is_empty() {
                    BooleanOp::New
                } else {
                    BooleanOp::Add
                },
                merge_all: false,
                scope: &own,
                scope_set: false,
                surface: merge.surface,
            };
            &narrowed
        } else if merge.op == BooleanOp::Add && !merge.merge_all {
            // Surfaces, Add with a merge scope: the seeds merge too, with the scope and their
            // copies; a seed touching none of them stays a part of its own.
            own = merge
                .scope
                .iter()
                .copied()
                .chain(seeds.iter().copied().filter(|s| !merge.scope.contains(s)))
                .collect();
            narrowed = Merge {
                op: BooleanOp::Add,
                merge_all: false,
                scope: &own,
                scope_set: false,
                surface: merge.surface,
            };
            &narrowed
        } else {
            merge
        };
        let t0 = web_time::Instant::now();
        let out = self.combine(id, merge, joined, state, state.geoms.clone());
        profiled("pattern's merge", t0);
        out
    }

    /// Part pattern or mirror, Add with a merge scope or Merge with all: the seed parts join the
    /// scope's parts along with their copies (`joined`, released here), as Onshape's part
    /// pattern does (its boolean's tools are the seeds with the copies): one pin patterned ×4
    /// onto a flange leaves the flange with four pins and no pin part, whether or not the pin
    /// touches its copies (issue #300). What joins is what touches: a part of the scope a seed
    /// or a copy touches, and a seed touching one of those, the copies or another seed; a seed
    /// touching none stays the part it was, and copies touching none are new parts.
    fn add_with_parts(
        &mut self,
        id: FeatureId,
        seeds: &[PartId],
        joined: (BodyId, BodyNames),
        merge: &Merge,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let geoms = state.geoms.clone();
        let t0 = web_time::Instant::now();
        // What the copies touch, and what each seed does (among the other parts).
        let contacts = self.contacts(joined.0, state, false, true);
        let seed_touches: Vec<(PartId, Vec<PartId>)> = seeds
            .iter()
            .filter_map(|s| {
                let body = state.part(*s)?.body?;
                let mut others = (**state).clone();
                others.parts.retain(|p| p.part.id != *s);
                Some((*s, self.contacts(body, &others, false, true).touches))
            })
            .collect();
        let scope: Vec<PartId> = state
            .parts
            .iter()
            .filter(|p| p.part.kind == PartKind::Solid)
            .map(|p| p.part.id)
            .filter(|p| !seeds.contains(p) && (merge.merge_all || merge.scope.contains(p)))
            .filter(|p| {
                contacts.touches.contains(p) || seed_touches.iter().any(|(_, t)| t.contains(p))
            })
            .collect();
        let mut all = scope.clone();
        for (seed, touches) in &seed_touches {
            let joins = contacts.touches.contains(seed)
                || touches
                    .iter()
                    .any(|p| scope.contains(p) || seeds.contains(p));
            if joins && !all.contains(seed) {
                all.push(*seed);
            }
        }
        profiled("pattern's contacts", t0);
        // The dialog's preview: the copies over the parts as they were.
        let stage = (self.stage_for == Some(id))
            .then(|| {
                crate::brep::solid_of(&self.kernel, joined.0, &joined.1, &geoms, Some(id.0)).ok()
            })
            .flatten()
            .map(|s| Stage {
                before: state.parts.iter().map(|p| (*p.part).clone()).collect(),
                tool: Arc::new(s),
                more: Vec::new(),
                remove: false,
            });
        let mut next = State {
            geoms: geoms.clone(),
            ..(**state).clone()
        };
        let t0 = web_time::Instant::now();
        let placed = if all.is_empty() {
            self.new_parts(id, &joined, &mut next)
        } else {
            self.add(id, &joined, &all, false, &mut next)
        };
        profiled("pattern's merge", t0);
        self.kernel.release(joined.0);
        let mut out = self.finish(id, placed?, next, id.0, geoms, PartKind::Solid)?;
        out.stage = stage;
        out.contacts = Some(contacts);
        Ok(out)
    }

    /// Part pattern or mirror, Remove or Intersect: the seed parts and their copies are the
    /// tools, taken out of (or kept of) the merge scope's parts and gone afterwards, as a
    /// Boolean's tools are and as Onshape's part pattern does (its boolean's tools are the seeds
    /// with the copies, its targets the scope less those): four holes round a flange from one
    /// pin patterned ×4, and no pin left (issue #300). The scope is the parts named, all the
    /// others (Merge with all), else the ones a tool overlaps.
    ///
    /// A Remove cuts with the tools one beside another, not joined first: the kernel unites
    /// tools itself where it can and cuts one by one where it can't (three of four rods of one
    /// radius meeting at the axis, a T it can't cut with as one tool). An Intersect keeps what
    /// any tool covers, so its tools are joined. The copies are released.
    fn cut_with_parts(
        &mut self,
        id: FeatureId,
        seeds: &[PartId],
        copies: Vec<(BodyId, BodyNames)>,
        merge: &Merge,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let remove = merge.op == BooleanOp::Remove;
        let seed_tools: Vec<(BodyId, BodyNames)> = seeds
            .iter()
            .filter_map(|s| {
                let p = state.part(*s)?;
                Some((p.body?, (*p.names).clone()))
            })
            .collect();
        // The tools: the seeds' own bodies (the state's) and `made`, which are released here.
        let made: Vec<(BodyId, BodyNames)> = if remove {
            copies
        } else {
            let t0 = web_time::Instant::now();
            let joined = self.join(id, copies, &seed_tools)?;
            profiled("pattern's join", t0);
            vec![joined]
        };
        let tools: Vec<&(BodyId, BodyNames)> = if remove {
            seed_tools.iter().chain(&made).collect()
        } else {
            made.iter().collect()
        };
        let geoms = state.geoms.clone();
        let result = (|| -> Result<Output, String> {
            // With no scope given, what the tools overlap.
            let automatic = !merge.merge_all && !merge.scope_set && merge.scope.is_empty();
            let mut contacts = Contacts::default();
            if automatic {
                for tool in &tools {
                    let c = self.contacts(tool.0, state, false, false);
                    for p in c.overlaps {
                        if !seeds.contains(&p) && !contacts.overlaps.contains(&p) {
                            contacts.overlaps.push(p);
                        }
                    }
                }
                contacts.touches = contacts.overlaps.clone();
            }
            let mut scope = Self::scope(merge, state, &contacts);
            scope.retain(|p| !seeds.contains(p));
            if scope.is_empty() {
                return Err(if remove {
                    "Nothing to remove: the parts and their copies don't reach another part".into()
                } else {
                    "Nothing to intersect: the parts and their copies don't reach another part"
                        .into()
                });
            }
            // The dialog's preview of a Remove: the material it takes out of the parts.
            let removed = (self.stage_for == Some(id) && remove)
                .then(|| self.removed_volume(id, &tools, &scope, state, &geoms));
            let mut next = (**state).clone();
            let kind = if remove {
                BoolOp::Subtract
            } else {
                BoolOp::Intersect
            };
            let t0 = web_time::Instant::now();
            let mut placed = Vec::new();
            for part in &scope {
                placed.extend(self.cut(id, *part, kind, &tools, &mut next)?);
            }
            profiled("pattern's cut", t0);
            next.parts.retain(|p| !seeds.contains(&p.part.id));
            let mut out = self.finish(id, placed, next, id.0, geoms.clone(), PartKind::Solid)?;
            out.stage = removed.and_then(|mut v| {
                let first = (!v.is_empty()).then(|| v.remove(0))?;
                Some(Stage {
                    before: out.state.parts.iter().map(|p| (*p.part).clone()).collect(),
                    tool: first,
                    more: v,
                    remove: true,
                })
            });
            out.contacts = automatic.then_some(contacts);
            Ok(out)
        })();
        self.release_all(&made);
        result
    }

    /// New copies of the parts, moved by proper rigid motions (no reflection): each copy is its
    /// seed's kernel body moved, with the seed's names, mesh and mass properties moved and
    /// renamed along with it, so a pattern of thousands costs no tessellation or integration
    /// past its seed's. A seed in several pieces, or with no mass properties, is copied the
    /// long way ([`Self::copies_of`] and a split).
    fn copy_parts_moved(
        &mut self,
        id: FeatureId,
        seeds: &[PartId],
        make: &[Instance],
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let op = id.0;
        let mut next = (**state).clone();
        let mut built: Vec<Prepared> = Vec::new();
        let mut sources: Vec<(PartId, PartId, u32)> = Vec::new();
        let release = |this: &mut Self, built: &[Prepared]| {
            for (_, p, ..) in built {
                this.kernel.release(p.body);
            }
        };
        // The copies' ids in order ([`Self::new_id`] over the ones given so far would scan them
        // all for each: slow by thousands).
        let mut index = 0u32;
        let mut new_id = |next: &State| loop {
            let pid = PartId::new(id, index);
            index += 1;
            if next.part(pid).is_none() {
                break pid;
            }
        };
        for seed in seeds {
            let Some(p) = state.part(*seed) else {
                release(self, &built);
                return Err("A selected part no longer exists".into());
            };
            let (Some(body), palette) = (p.body, p.part.palette) else {
                continue;
            };
            // One piece, with mass properties: moved copies. (Split once, for the seed; a copy
            // of one piece is one piece.)
            let one_piece = p.part.mass.is_some() && {
                let pieces = self.kernel.split_solids(body).map_err(|e| e.to_string())?;
                for r in &pieces {
                    for b in &r.bodies {
                        self.kernel.release(*b);
                    }
                }
                pieces.len() == 1
            };
            if one_piece {
                let mass = p.part.mass.expect("checked");
                // The kernel's copies one by one; their meshes and mass properties side by side.
                let mut bodies = Vec::with_capacity(make.len());
                for inst in make {
                    match self.kernel.transform_motion(body, &inst.motion) {
                        Ok(r) => bodies.push(r.bodies[0]),
                        Err(e) => {
                            for b in bodies {
                                self.kernel.release(b);
                            }
                            release(self, &built);
                            return Err(format!("Copy failed: {e}"));
                        }
                    }
                }
                use rayon::prelude::*;
                let moved: Vec<(BodyNames, crate::solid::Solid, cadrs_kernel::MassProperties)> =
                    make.par_iter()
                        .map(|inst| {
                            let pose = pose_of(&inst.motion);
                            (
                                instance_body_names(op, &p.names, inst.number),
                                crate::solid::Solid::instance(
                                    p.part.solid.as_arc(),
                                    &pose,
                                    op,
                                    inst.number,
                                ),
                                crate::assembly::transform_mass(&mass, &pose),
                            )
                        })
                        .collect();
                for (copy, (names, solid, mass_moved)) in bodies.into_iter().zip(moved) {
                    let piece = Piece {
                        body: copy,
                        names,
                        from: HashSet::new(),
                        volume: mass.volume,
                    };
                    let pid = new_id(&next);
                    built.push((pid, piece, solid, mass_moved));
                    sources.push((pid, *seed, palette));
                }
            } else {
                let names = p.names.clone();
                let copies = match self.copies_of(id, body, &names, make) {
                    Ok(c) => c,
                    Err(e) => {
                        release(self, &built);
                        return Err(e);
                    }
                };
                for (b, names) in copies {
                    let pieces = self.split_named(b, op, &names, &HashMap::new());
                    self.kernel.release(b);
                    let pieces = match pieces {
                        Ok(pieces) => pieces,
                        Err(e) => {
                            release(self, &built);
                            return Err(e);
                        }
                    };
                    for piece in pieces {
                        let geoms = state.geoms.clone();
                        let solid = crate::brep::solid_of(
                            &self.kernel,
                            piece.body,
                            &piece.names,
                            &geoms,
                            Some(op),
                        );
                        let mass = self
                            .kernel
                            .mass_properties(piece.body)
                            .map_err(|e| e.to_string());
                        match (solid, mass) {
                            (Ok(s), Ok(m)) => {
                                let pid = new_id(&next);
                                sources.push((pid, *seed, palette));
                                built.push((pid, piece, s, m));
                            }
                            (Err(e), _) | (_, Err(e)) => {
                                self.kernel.release(piece.body);
                                release(self, &built);
                                return Err(format!("Failed: {e}"));
                            }
                        }
                    }
                }
            }
        }
        if built.is_empty() {
            return Err("There is nothing to copy".into());
        }
        next.geoms = state.geoms.clone();
        let mut out = self.finish_prepared(id, built, next, PartKind::Solid);
        // PS9.6: a copy looks like its seed.
        if let Some(st) = Arc::get_mut(&mut out.state) {
            for (pid, seed, palette) in sources {
                if let Some(p) = st.parts.iter_mut().find(|q| q.part.id == pid) {
                    p.part_mut().source = Some(seed);
                    p.part_mut().palette = palette;
                }
            }
        }
        Ok(out)
    }

    /// Face pattern or mirror: the pocket or boss each part's faces bound, copied and cut from
    /// or added to the part.
    fn copy_faces(
        &mut self,
        id: FeatureId,
        faces: &[FaceRef],
        make: &[Instance],
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let op = id.0;
        // The faces by part.
        let mut groups: Vec<(PartId, BodyId, Arc<BodyNames>, Vec<FaceId>)> = Vec::new();
        for f in faces {
            let (part, ids) = face_ids(state, f).ok_or("A selected face no longer exists")?;
            let Some(body) = self.body_or_skip(part) else {
                continue;
            };
            match groups.iter_mut().find(|g| g.0 == part.part.id) {
                Some(g) => {
                    for i in ids {
                        if !g.3.contains(&i) {
                            g.3.push(i);
                        }
                    }
                }
                None => groups.push((part.part.id, body, part.names.clone(), ids)),
            }
        }
        let mut next = (**state).clone();
        let mut placed: Vec<Placed> = Vec::new();
        for (pid, body, names, ids) in groups {
            let source = naming::stable_hash(format!("{op} face tool {pid:?}").as_bytes());
            let r = self
                .kernel
                .face_tool(body, &ids, source)
                .map_err(|e| format!("The faces can't be copied: {e}"))?;
            let tool = r.bodies[0];
            let named = naming::name_body(&self.kernel, tool, op, &r.history, &[(body, &names)]);
            let class = self
                .kernel
                .mass_properties(tool)
                .and_then(|m| self.kernel.classify(body, m.center_of_mass, 1e-6));
            let (tool_names, class) = match (named, class) {
                (Ok(n), Ok(c)) => (n, c),
                (Err(e), _) | (_, Err(e)) => {
                    self.kernel.release(tool);
                    return Err(format!("The faces can't be copied: {e}"));
                }
            };
            let copies = self.copies_of(id, tool, &tool_names, make);
            self.kernel.release(tool);
            let joined = self.join(id, copies?, &[])?;
            let result = match class {
                PointClass::Outside => self.cut(id, pid, BoolOp::Subtract, &[&joined], &mut next),
                PointClass::Inside => self.add(id, &joined, &[pid], false, &mut next),
                PointClass::OnBoundary => Err("The faces don't bound a pocket or a boss".into()),
            };
            self.kernel.release(joined.0);
            placed.extend(result?);
        }
        let geoms = state.geoms.clone();
        self.finish(id, placed, next, op, geoms, PartKind::Solid)
    }

    /// The state the feature `before[i]` was built on.
    fn state_before(&self, before: &[Feature], i: usize) -> Arc<State> {
        let earlier: HashSet<FeatureId> = before[..i].iter().map(|f| f.id).collect();
        self.trail
            .iter()
            .rev()
            .find(|(f, _)| earlier.contains(f))
            .map(|(_, s)| s.clone())
            .unwrap_or_default()
    }

    /// The tools of seed features that each add or remove one solid (an extrude, revolve,
    /// sweep or loft), made as new parts on the state each was built on: their copies add or
    /// remove the whole tool, as the seeds did. The parts' difference before and after the
    /// seeds would miss what a seed overlapped (material already cut away, or already
    /// there), which its copies elsewhere must still take out or add (issue #104: a pattern
    /// of a hole that overlaps another hole). `None` when a seed is another kind of feature or
    /// its tool can't be made: then the difference is what is copied.
    fn seed_tools(
        &mut self,
        before: &[Feature],
        features: &[FeatureId],
    ) -> Option<Vec<(BooleanOp, BodyId, BodyNames)>> {
        let mut out: Vec<(BooleanOp, BodyId, BodyNames)> = Vec::new();
        for (i, f) in before.iter().enumerate() {
            if !features.contains(&f.id) {
                continue;
            }
            let mut g = f.clone();
            let (op, body) = match &mut g.kind {
                FeatureKind::Extrude(x) => (&mut x.op, x.body),
                FeatureKind::Revolve(x) => (&mut x.op, x.body),
                FeatureKind::Sweep(x) => (&mut x.op, x.body),
                FeatureKind::Loft(x) => (&mut x.op, x.body),
                _ => return self.give_up(out),
            };
            let seed_op = *op;
            if body == BodyType::Surface || !matches!(seed_op, BooleanOp::Add | BooleanOp::Remove) {
                return self.give_up(out);
            }
            *op = BooleanOp::New;
            let seen = self.state_before(before, i);
            let o = self.compute(before, &g, &seen);
            let made: Vec<&PartState> = o
                .state
                .parts
                .iter()
                .filter(|p| seen.part(p.part.id).is_none() && p.part.kind == PartKind::Solid)
                .collect();
            let bodies: Vec<(BodyId, BodyNames)> = made
                .iter()
                .filter_map(|p| Some((p.body?, (*p.names).clone())))
                .collect();
            let ok = o.error.is_none() && !bodies.is_empty() && bodies.len() == made.len();
            for b in &o.owned {
                if !ok || !bodies.iter().any(|(t, _)| t == b) {
                    self.kernel.release(*b);
                }
            }
            if !ok {
                return self.give_up(out);
            }
            out.extend(bodies.into_iter().map(|(b, n)| (seed_op, b, n)));
        }
        Some(out)
    }

    /// No seed tools after all: the ones made so far released.
    fn give_up<T>(&mut self, made: Vec<(BooleanOp, BodyId, BodyNames)>) -> Option<T> {
        for (_, b, _) in made {
            self.kernel.release(b);
        }
        None
    }

    /// Feature pattern without Reapply, or Feature mirror: the material the features removed
    /// and added, copied (their whole tools when they have them, [`Self::seed_tools`]).
    fn copy_feature_effect(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        features: &[FeatureId],
        make: &[Instance],
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let op = id.0;
        let first = before
            .iter()
            .position(|f| features.contains(&f.id))
            .ok_or("The features to copy no longer exist")?;
        let prior = self.state_before(before, first);
        let tools = self.seed_tools(before, features);
        let mut next = (**state).clone();
        let mut changed: Vec<PartId> = Vec::new();
        // Bodies made here that a later step replaced.
        let mut spare: Vec<BodyId> = Vec::new();
        let result = (|| -> Result<(), String> {
            let parts: Vec<PartState> = state
                .parts
                .iter()
                .filter(|p| p.part.kind == PartKind::Solid)
                .cloned()
                .collect();
            for after in &parts {
                let Some(after_body) = after.body else {
                    continue;
                };
                let prior_part = prior.part(after.part.id);
                if prior_part.is_some_and(|p| p.body == Some(after_body)) {
                    continue;
                }
                let Some(prior_body) = prior_part.and_then(|p| p.body) else {
                    // A part the features made: its copies are new parts.
                    let copies = self.copies_of(id, after_body, &after.names, make)?;
                    for (b, names) in copies {
                        let pieces = self.split_named(b, op, &names, &HashMap::new());
                        self.kernel.release(b);
                        for piece in pieces? {
                            let pid = Self::new_id(id, &next, &[]);
                            next.next_part += 1;
                            let mut part = (*after.part).clone();
                            part.id = pid;
                            part.feature = id;
                            part.name = format!("Part {}", next.next_part);
                            part.features = vec![id];
                            part.source = Some(after.part.id);
                            next.parts.push(PartState {
                                part: Arc::new(part),
                                body: Some(piece.body),
                                names: Arc::new(piece.names),
                            });
                            changed.push(pid);
                        }
                    }
                    continue;
                };
                let pid = after.part.id;
                if let Some(tools) = &tools {
                    for (seed_op, body, names) in tools {
                        let copies = self.copies_of(id, *body, names, make)?;
                        let joined = self.join(id, copies, &[])?;
                        let placed = if *seed_op == BooleanOp::Remove {
                            self.cut(id, pid, BoolOp::Subtract, &[&joined], &mut next)
                        } else {
                            self.add(id, &joined, &[pid], false, &mut next)
                        };
                        self.kernel.release(joined.0);
                        self.place_now(&mut next, placed?, &mut changed, &mut spare);
                    }
                    continue;
                }
                let prior_names = prior_part.map(|p| p.names.clone()).unwrap_or_default();
                let inputs: Vec<(BodyId, &BodyNames)> =
                    vec![(prior_body, &prior_names), (after_body, &after.names)];
                let difference = |this: &mut Self,
                                  a: BodyId,
                                  b: BodyId|
                 -> Result<Option<(BodyId, BodyNames)>, String> {
                    match this.kernel.boolean(BoolOp::Subtract, a, &[b]) {
                        Ok(r) => {
                            let body = r.bodies[0];
                            let v = this
                                .kernel
                                .mass_properties(body)
                                .map(|m| m.volume)
                                .unwrap_or(0.0);
                            if v < 1e-9 {
                                this.kernel.release(body);
                                return Ok(None);
                            }
                            let names =
                                naming::name_body(&this.kernel, body, op, &r.history, &inputs)
                                    .map_err(|e| e.to_string())?;
                            Ok(Some((body, names)))
                        }
                        Err(cadrs_kernel::KernelError::EmptyResult(_)) => Ok(None),
                        Err(e) => Err(format!("Copying the features failed: {e}")),
                    }
                };
                let removed = difference(self, prior_body, after_body)?;
                let added = difference(self, after_body, prior_body)?;
                if let Some((b, names)) = removed {
                    let copies = self.copies_of(id, b, &names, make);
                    self.kernel.release(b);
                    let joined = self.join(id, copies?, &[])?;
                    let placed = self.cut(id, pid, BoolOp::Subtract, &[&joined], &mut next);
                    self.kernel.release(joined.0);
                    self.place_now(&mut next, placed?, &mut changed, &mut spare);
                }
                if let Some((b, names)) = added {
                    let copies = self.copies_of(id, b, &names, make);
                    self.kernel.release(b);
                    let joined = self.join(id, copies?, &[])?;
                    let placed = self.add(id, &joined, &[pid], false, &mut next);
                    self.kernel.release(joined.0);
                    self.place_now(&mut next, placed?, &mut changed, &mut spare);
                }
            }
            Ok(())
        })();
        for b in spare {
            self.kernel.release(b);
        }
        for (_, b, _) in tools.into_iter().flatten() {
            self.kernel.release(b);
        }
        if let Err(e) = result {
            for pid in &changed {
                if let Some(b) = next.part(*pid).and_then(|p| p.body) {
                    self.kernel.release(b);
                }
            }
            return Err(e);
        }
        // Mesh the parts that changed.
        let placed: Vec<Placed> = changed
            .iter()
            .filter_map(|pid| {
                let p = next.part(*pid)?;
                Some((
                    *pid,
                    Piece {
                        body: p.body?,
                        names: (*p.names).clone(),
                        from: HashSet::new(),
                        volume: 0.0,
                    },
                ))
            })
            .collect();
        let geoms = state.geoms.clone();
        self.finish(id, placed, next, op, geoms, PartKind::Solid)
    }

    /// Puts pieces a cut or join made into `next` right away (the next step works on them):
    /// the body a piece replaces goes to `spare` if this feature made it.
    fn place_now(
        &mut self,
        next: &mut State,
        placed: Vec<Placed>,
        changed: &mut Vec<PartId>,
        spare: &mut Vec<BodyId>,
    ) {
        for (pid, piece) in placed {
            match next.parts.iter_mut().find(|p| p.part.id == pid) {
                Some(p) => {
                    if let Some(old) = p.body
                        && changed.contains(&pid)
                    {
                        spare.push(old);
                    }
                    p.body = Some(piece.body);
                    p.names = Arc::new(piece.names);
                }
                None => {
                    let Some(template) = next.parts.first().map(|p| (*p.part).clone()) else {
                        spare.push(piece.body);
                        continue;
                    };
                    next.next_part += 1;
                    let mut part = template;
                    part.id = pid;
                    part.feature = pid.feature;
                    part.name = format!("Part {}", next.next_part);
                    part.features = vec![pid.feature];
                    part.source = None;
                    next.parts.push(PartState {
                        part: Arc::new(part),
                        body: Some(piece.body),
                        names: Arc::new(piece.names),
                    });
                }
            }
            if !changed.contains(&pid) {
                changed.push(pid);
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Reapply

    /// Feature pattern with Reapply features (PS22.3): each instance rebuilds the features with
    /// their sketches moved.
    fn reapply(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        seeds: &[FeatureId],
        make: &[Instance],
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let feats: Vec<Feature> = before
            .iter()
            .filter(|f| seeds.contains(&f.id))
            .cloned()
            .collect();
        if feats.len() != seeds.len() {
            return Err("A feature to pattern no longer exists".into());
        }
        // The sketches the features use (moved with each instance).
        let mut sketches: HashSet<FeatureId> = HashSet::new();
        for f in &feats {
            sketches.extend(f.input_sketches());
            if let FeatureKind::Revolve(r) = &f.kind
                && let Some(AxisRef::SketchCurve { sketch, .. }) = r.axis
            {
                sketches.insert(sketch);
            }
            if let FeatureKind::Extrude(e) = &f.kind
                && let Some(DirectionRef::SketchLine { sketch, .. }) = e.direction
            {
                sketches.insert(sketch);
            }
        }
        let mut cur = state.clone();
        let mut made: Vec<BodyId> = Vec::new();
        let mut synthetic: HashMap<uuid::Uuid, (uuid::Uuid, u32)> = HashMap::new();
        let mut failure: Option<String> = None;
        'instances: for inst in make {
            let ops: HashMap<uuid::Uuid, uuid::Uuid> = feats
                .iter()
                .map(|f| (f.id.0, instance_id(id, f.id, inst.number).0))
                .collect();
            let moved: Vec<Feature> = before
                .iter()
                .map(|f| {
                    if sketches.contains(&f.id) {
                        moved_sketch(f, &inst.motion)
                    } else {
                        f.clone()
                    }
                })
                .collect();
            for f in &feats {
                let fk = match remap_feature(f, &ops, &inst.motion) {
                    Ok(x) => x,
                    Err(e) => {
                        failure = Some(e);
                        break 'instances;
                    }
                };
                let out = self.compute(&moved, &fk, &cur);
                made.extend(out.owned.iter().copied());
                if let Some(e) = out.error {
                    failure = Some(format!(
                        "Instance {} of {}: {e}",
                        crate::pattern::index_label(inst.index),
                        f.name
                    ));
                    break 'instances;
                }
                synthetic.insert(fk.id.0, (f.id.0, inst.number));
                cur = out.state;
            }
        }
        let held: HashSet<BodyId> = state.parts.iter().filter_map(|p| p.body).collect();
        if let Some(e) = failure {
            for b in made {
                if !held.contains(&b) {
                    self.kernel.release(b);
                }
            }
            return Err(e);
        }
        // Rename the instances' faces under the pattern and mesh the parts again.
        let mut next = (*cur).clone();
        let op = id.0;
        for p in next.parts.iter_mut() {
            if !p.names.faces.iter().any(|n| synthetic.contains_key(&n.op)) {
                continue;
            }
            let Some(body) = p.body else { continue };
            let faces: Vec<FaceName> = p
                .names
                .faces
                .iter()
                .map(|n| match synthetic.get(&n.op) {
                    Some((seed, k)) => instance_face(op, &FaceName { op: *seed, ..*n }, *k),
                    None => *n,
                })
                .collect();
            let names = self.names_from_faces(body, faces)?;
            let solid = crate::brep::solid_of(&self.kernel, body, &names, &cur.geoms, Some(op))?;
            p.names = Arc::new(names);
            p.part_mut().solid = Arc::new(solid).into();
            p.part_mut()
                .features
                .retain(|f| !synthetic.contains_key(&f.0));
            if !p.part.features.contains(&id) {
                p.part_mut().features.push(id);
            }
        }
        let now: HashSet<BodyId> = next.parts.iter().filter_map(|p| p.body).collect();
        let mut owned = Vec::new();
        for b in made {
            if now.contains(&b) {
                owned.push(b);
            } else if !held.contains(&b) {
                self.kernel.release(b);
            }
        }
        Ok(Output {
            state: Arc::new(next),
            error: None,
            warning: None,
            contacts: None,
            owned,
            stage: None,
            axis: None,
            arrows: Vec::new(),
            dots: None,
            uses: Vec::new(),
        })
    }
}

/// A sketch moved by `m` (its plane's frame; its geometry stays in sketch coordinates). A
/// reflection (a mirror's Reapply) would leave the frame left-handed, its normal backwards (an
/// extrude would go the wrong way), so the frame's v is reversed and the geometry flipped in it
/// ([`flip_v`]): every point lands where the reflection puts it, the normal is the reflected one.
fn moved_sketch(f: &Feature, m: &Motion) -> Feature {
    let mut g = f.clone();
    if let FeatureKind::Sketch(s) = &mut g.kind
        && let Some(plane) = s.plane
    {
        let fr = plane.frame();
        let o = m.point(&Point3::from(fr.origin));
        let (u, mut v) = (m.vector(&v3(fr.u)), m.vector(&v3(fr.v)));
        if m.is_reflection() {
            v = -v;
            flip_v(&mut s.geometry);
        }
        s.plane = Some(PlaneRef::Feature(FeaturePlane {
            feature: f.id.0,
            origin: arr(o.coords),
            u: arr(u),
            v: arr(v),
        }));
    }
    g
}

/// The sketch's geometry mirrored in its own u axis (v → −v): points, arcs (their ends swapped,
/// so they still run counter-clockwise), spline tangents and the imprinted part edges.
fn flip_v(g: &mut cadrs_sketch::Sketch) {
    use cadrs_sketch::{CurveKind, ImprintShape, Vec2};
    let flip = |p: Vec2| Vec2::new(p.x, -p.y);
    for p in g.points.values_mut() {
        p.pos = flip(p.pos);
    }
    for c in g.curves.values_mut() {
        if let CurveKind::Arc { start, end, .. } = &mut c.kind {
            std::mem::swap(start, end);
        }
    }
    for s in g.splines.values_mut() {
        s.start_tangent = s.start_tangent.map(flip);
        s.end_tangent = s.end_tangent.map(flip);
    }
    for i in &mut g.imprint {
        i.shape = match i.shape {
            ImprintShape::Line(a, b) => ImprintShape::Line(flip(a), flip(b)),
            ImprintShape::Circle(c, r) => ImprintShape::Circle(flip(c), r),
            ImprintShape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => ImprintShape::Arc {
                center: flip(center),
                radius,
                start_angle: -(start_angle + sweep),
                sweep,
            },
            ImprintShape::Ellipse {
                center,
                major,
                minor,
            } => ImprintShape::Ellipse {
                center: flip(center),
                major: flip(major),
                minor,
            },
        };
    }
}

/// A feature of a Reapply pattern's instance: its own id, and its references to faces, edges
/// and vertices of the patterned features mapped to the instance's (`ops`: seed → instance)
/// with their stored points moved. References to anything else stay.
fn remap_feature(
    f: &Feature,
    ops: &HashMap<uuid::Uuid, uuid::Uuid>,
    m: &Motion,
) -> Result<Feature, String> {
    let face_name = |n: FaceName| match ops.get(&n.op) {
        Some(o) => FaceName { op: *o, ..n },
        None => n,
    };
    let moves = |n: &FaceName| ops.contains_key(&n.op);
    let pt = |p: [f64; 3]| arr(m.point(&Point3::from(p)).coords);
    let face = |r: FaceRef| {
        if moves(&r.face) {
            FaceRef {
                face: face_name(r.face),
                seed: pt(r.seed),
                ..r
            }
        } else {
            r
        }
    };
    let edge = |r: EdgeRef| {
        if r.edge.faces.iter().any(&moves) {
            let e = cadrs_sketch::EdgeName::new(
                face_name(r.edge.faces[0]),
                face_name(r.edge.faces[1]),
                r.edge.index,
            );
            EdgeRef {
                edge: e,
                seed: pt(r.seed),
                ..r
            }
        } else {
            r
        }
    };
    let vertex = |r: VertexRef| {
        if r.vertex.faces.iter().any(&moves) {
            let mut faces = r.vertex.faces.map(face_name);
            faces.sort();
            VertexRef {
                vertex: cadrs_sketch::VertexName {
                    faces,
                    index: r.vertex.index,
                },
                point: pt(r.point),
                ..r
            }
        } else {
            r
        }
    };
    let up_to = |u: UpTo| match u {
        UpTo::Face(r) => UpTo::Face(face(r)),
        UpTo::Vertex(r) => UpTo::Vertex(vertex(r)),
        p => p,
    };
    let direction = |d: DirectionRef| match d {
        DirectionRef::Edge(r) => DirectionRef::Edge(edge(r)),
        DirectionRef::FaceNormal(r) => DirectionRef::FaceNormal(face(r)),
        d => d,
    };
    let entity = |e: EdgeOrFace| match e {
        EdgeOrFace::Edge(r) => EdgeOrFace::Edge(edge(r)),
        EdgeOrFace::Face(r) => EdgeOrFace::Face(face(r)),
    };
    // A mirror flips its sketches' geometry (`moved_sketch`): the regions' inside points too.
    let flipped = m.is_reflection();
    let region = |r: crate::document::RegionRef| {
        if flipped {
            crate::document::RegionRef {
                seed: cadrs_sketch::Vec2::new(r.seed.x, -r.seed.y),
                ..r
            }
        } else {
            r
        }
    };
    let id = FeatureId(*ops.get(&f.id.0).ok_or("not a patterned feature")?);
    let kind = match &f.kind {
        FeatureKind::Extrude(e) => {
            let mut e = e.clone();
            e.regions = e.regions.into_iter().map(region).collect();
            e.faces = e.faces.into_iter().map(face).collect();
            e.up_to = e.up_to.map(up_to);
            e.direction = e.direction.map(direction);
            if let Some(s) = &mut e.second {
                s.up_to = s.up_to.map(up_to);
            }
            FeatureKind::Extrude(e)
        }
        FeatureKind::Revolve(r) => {
            let mut r = r.clone();
            r.regions = r.regions.into_iter().map(region).collect();
            r.faces = r.faces.into_iter().map(face).collect();
            r.up_to = r.up_to.map(up_to);
            r.axis = r.axis.map(|a| match a {
                AxisRef::Edge(x) => AxisRef::Edge(edge(x)),
                AxisRef::Face(x) => AxisRef::Face(face(x)),
                a => a,
            });
            if let Some(s) = &mut r.second {
                s.up_to = s.up_to.map(up_to);
            }
            FeatureKind::Revolve(r)
        }
        FeatureKind::Fillet(x) => {
            let mut x = x.clone();
            x.entities = x.entities.into_iter().map(entity).collect();
            for list in [&mut x.side1, &mut x.center, &mut x.side2] {
                *list = list.iter().copied().map(face).collect();
            }
            FeatureKind::Fillet(x)
        }
        FeatureKind::Chamfer(x) => {
            let mut x = x.clone();
            x.entities = x.entities.into_iter().map(entity).collect();
            x.overrides = x.overrides.into_iter().map(edge).collect();
            FeatureKind::Chamfer(x)
        }
        FeatureKind::Hole(x) => {
            let mut x = x.clone();
            x.connectors = x
                .connectors
                .into_iter()
                .map(|c| match c {
                    crate::mate::ConnectorRef::Implicit(crate::mate::ConnectorOrigin::Face(r)) => {
                        crate::mate::ConnectorRef::Implicit(crate::mate::ConnectorOrigin::Face(
                            face(r),
                        ))
                    }
                    crate::mate::ConnectorRef::Implicit(crate::mate::ConnectorOrigin::Edge(r)) => {
                        crate::mate::ConnectorRef::Implicit(crate::mate::ConnectorOrigin::Edge(
                            edge(r),
                        ))
                    }
                    c => c,
                })
                .collect();
            FeatureKind::Hole(x)
        }
        FeatureKind::Sweep(x) => {
            use crate::advanced::PathRef;
            let mut x = x.clone();
            x.regions = x.regions.into_iter().map(region).collect();
            x.faces = x.faces.into_iter().map(face).collect();
            x.path = x
                .path
                .into_iter()
                .map(|p| match p {
                    PathRef::Edge(r) => PathRef::Edge(edge(r)),
                    p => p,
                })
                .collect();
            x.lock_direction = x.lock_direction.map(direction);
            FeatureKind::Sweep(x)
        }
        FeatureKind::Sketch(_) => f.kind.clone(),
        _ => {
            return Err(format!(
                "{} can't be reapplied; turn Reapply features off",
                f.name
            ));
        }
    };
    Ok(Feature {
        id,
        name: f.name.clone(),
        kind,
        suppress_by: None,
    })
}

/// True when the parts are surfaces (and there are some): their pattern or mirror merges as
/// surfaces do.
fn all_surfaces(state: &State, parts: &[PartId]) -> bool {
    !parts.is_empty()
        && parts.iter().all(|p| {
            state
                .part(*p)
                .is_some_and(|p| p.part.kind == crate::parts::PartKind::Surface)
        })
}
