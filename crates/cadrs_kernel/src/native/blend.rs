//! Fillets and chamfers as exact tools combined by booleans.
//!
//! For each edge, the cross-section of what the blend removes (a convex edge) or adds (a
//! concave one) is built in the plane square to the edge: the corner, the two contact points
//! on the faces and the section curve between them (a circular arc for a fillet, a straight
//! line for a chamfer, a conic or a quintic). The section is swept along a straight edge
//! between two planes (exact planes and a cylinder), or turned about the axis of a circular
//! edge between a plane and a coaxial surface of revolution (a torus), and extended past the
//! edge's ends, where the end faces trim it. Where three filleted edges between planes meet,
//! the corner is the ball rolling on all three faces: a corner tool (the block between the
//! faces and the ball's centre, less the ball) leaves the exact sphere octant.

use super::boolean::{BoolOut, boolean_bodies, boolean_bodies_flush};
use super::curve::Curve;
use super::kernel::NativeKernel;
use super::math::*;
use super::nurbs::NurbsCurve;
#[allow(unused_imports)]
use super::profile;
use super::profile::{MergedFace, Piece, Src};
use super::surface::Surface;
use super::sweep::{self, Prism, Revolve};
use super::tol;
use super::topo::{Body, Face, co_range};
use crate::*;

/// What each face of a body continues: an input face, or a new face with an origin.
#[derive(Debug, Clone, PartialEq)]
pub enum FaceSrc {
    Input(usize),
    New(Origin),
}

/// A body with the origin of every face.
#[derive(Debug, Clone)]
pub struct Tracked {
    pub body: Body,
    pub src: Vec<Vec<FaceSrc>>,
}

impl Tracked {
    pub fn of(b: Body) -> Self {
        let n = b.faces.len();
        Self {
            body: b,
            src: (0..n).map(|i| vec![FaceSrc::Input(i)]).collect(),
        }
    }

    /// Combines with a tool whose faces carry `tool_src`.
    pub fn apply(&self, tool: &Body, tool_src: &[Vec<FaceSrc>], op: BoolOp) -> Result<Tracked> {
        self.apply_joined(tool, tool_src, op).map(|(t, _)| t)
    }

    /// [`Self::apply`], and whether the tool was a cavity joined to the body rather than cut
    /// ([`super::boolean::flush_cavity`]): the result's volume is then the body's less the
    /// tool's exactly.
    pub fn apply_joined(
        &self,
        tool: &Body,
        tool_src: &[Vec<FaceSrc>],
        op: BoolOp,
    ) -> Result<(Tracked, bool)> {
        // (A cavity flush with a face of a convex body, open through it: joined, not cut.)
        let flush = (op == BoolOp::Subtract)
            .then(|| super::boolean::flush_cavity(&self.body, tool))
            .flatten();
        let joined = flush.is_some();
        let r: BoolOut = match flush.map_or_else(|| boolean_bodies_flush(&self.body, tool, op), Ok)
        {
            Ok(r) => r,
            Err(e) => {
                super::kernel::dump("tracked-target", &self.body, &format!("{op:?}"));
                super::kernel::dump("tracked-tool", tool, &format!("{op:?}: {e}"));
                return Err(e);
            }
        };
        let src = r
            .from
            .iter()
            .map(|srcs| {
                let mut out: Vec<FaceSrc> = Vec::new();
                for &(o, f) in srcs {
                    let from = if o == 0 { &self.src[f] } else { &tool_src[f] };
                    for x in from {
                        if !out.contains(x) {
                            out.push(x.clone());
                        }
                    }
                }
                out
            })
            .collect();
        Ok((Tracked { body: r.body, src }, joined))
    }

    /// With no more solids than the input had (`n`): the largest kept. A blend never splits a
    /// solid: the pieces beyond are what its tools left of a corner (an island where two
    /// chamfers' cuts nearly meet, a fill run on past its corner).
    pub fn with_solids_of_input(self, n: usize) -> Result<Tracked> {
        let m = self.body.solids.len();
        if n == 0 || m <= n {
            return Ok(self);
        }
        let mut by_volume: Vec<(f64, Vec<usize>)> = (0..m)
            .map(|s| {
                let fs = self.body.solid_faces(s);
                (
                    super::mass::body_volume(&super::kernel::subset(&self.body, &fs, true)).abs(),
                    fs,
                )
            })
            .collect();
        by_volume.sort_by(|x, y| y.0.total_cmp(&x.0));
        let mut keep: Vec<usize> = by_volume
            .into_iter()
            .take(n)
            .flat_map(|(_, fs)| fs)
            .collect();
        keep.sort_unstable();
        keep.dedup();
        let mut body = super::kernel::subset(&self.body, &keep, false);
        super::boolean::assemble_shells(&mut body)?;
        let src = keep.iter().map(|&f| self.src[f].clone()).collect();
        Ok(Tracked { body, src })
    }

    pub fn into_result(mut self, k: &mut NativeKernel, input: BodyId) -> OpResult {
        // Edges split where tools met and left joining in a line or circle between the same
        // faces become one again (faces keep their indices).
        merge_edges(&mut self.body);
        let mut history = History::default();
        let n = k.get(input).map(|b| b.faces.len()).unwrap_or(0);
        let mut seen = vec![false; n];
        for (f, srcs) in self.src.iter().enumerate() {
            for s in srcs {
                match s {
                    FaceSrc::Input(i) => {
                        history.modified.push((
                            FaceId(f as u64),
                            InputFace {
                                body: input,
                                face: FaceId(*i as u64),
                            },
                        ));
                        if *i < n {
                            seen[*i] = true;
                        }
                    }
                    FaceSrc::New(o) => history.generated.push((FaceId(f as u64), *o)),
                }
            }
        }
        for (i, s) in seen.iter().enumerate() {
            if !s {
                history.deleted.push(InputFace {
                    body: input,
                    face: FaceId(i as u64),
                });
            }
        }
        let id = k.insert(self.body);
        OpResult {
            bodies: vec![id],
            history,
        }
    }
}

/// An edge to blend: its section for the faces' angle, and whether its faces are swapped.
pub type EdgeBlend = (EdgeId, Box<dyn Fn(f64) -> SectionKind>, bool);

/// The section curve of a blend between the contact points.
#[derive(Debug, Clone, Copy)]
pub enum SectionKind {
    /// A circular fillet of radius r (contact distances from the faces' angle).
    Circle { r: f64 },
    /// Straight, with the contact distances on the first and second face.
    Chamfer { d1: f64, d2: f64 },
    /// A conic with the circle's contact points for radius r and shape `rho`.
    Conic { r: f64, rho: f64 },
    /// A curvature-continuous quintic with the circle's contact points.
    /// `near` and `far`: how far its second and third poles lie from a contact point towards
    /// the corner (0 at the contact, 1 at the corner).
    Curvature { r: f64, near: f64, far: f64 },
    /// Contact points of the circle for r1 (first face) and r2 (second), the circle's weight.
    Asymmetric { r1: f64, r2: f64 },
    /// Hartmann's curvature-continuous section of order 2 between the circle's contact points
    /// for r, its middle curving with radius `center` (or taking off what the circle does).
    Thumbweight { r: f64, center: Option<f64> },
}

/// The geometry of an edge's blend in the plane square to it, in that plane's 2D coordinates:
/// the corner at the origin, the unit directions into the faces and whether the edge is
/// convex.
#[derive(Debug, Clone, Copy)]
pub struct Corner2 {
    pub u1: V2,
    pub u2: V2,
    pub convex: bool,
}

/// The loop (in 2D) of the region a blend removes (convex) or adds (concave), and the index of
/// the section piece within it.
pub fn section_loop(c: &Corner2, kind: SectionKind, src: Src) -> Result<(Vec<Piece>, P2, P2)> {
    let cos = c.u1.dot(&c.u2).clamp(-1.0, 1.0);
    let theta = cos.acos();
    if theta < tol::ANGULAR_POINT || theta > PI - tol::ANGULAR_POINT {
        return Err(KernelError::InvalidGeometry {
            op: "blend",
            why: "the faces at the edge are tangent: nothing to blend".into(),
        });
    }
    let bis = (c.u1 + c.u2).normalize();
    let tan_half = (theta / 2.0).tan();
    let (a1, a2) = match kind {
        SectionKind::Circle { r }
        | SectionKind::Conic { r, .. }
        | SectionKind::Curvature { r, .. }
        | SectionKind::Thumbweight { r, .. } => (r / tan_half, r / tan_half),
        SectionKind::Chamfer { d1, d2 } => (d1, d2),
        SectionKind::Asymmetric { r1, r2 } => (r1 / tan_half, r2 / tan_half),
    };
    let p = P2::origin();
    let c1 = p + c.u1 * a1;
    let c2 = p + c.u2 * a2;
    let pt = |q: P2| P3::new(q.x, q.y, 0.0);
    let section: Curve = match kind {
        SectionKind::Circle { r } => {
            let center = p + bis * (r / (theta / 2.0).sin());
            let x = (c1 - center).normalize();
            let to2 = (c2 - center).normalize();
            // The short arc from c1 to c2.
            let y0 = V2::new(-x.y, x.x);
            let y = if y0.dot(&to2) >= 0.0 { y0 } else { -y0 };
            let sweep = to2.dot(&y).atan2(to2.dot(&x));
            let circle = Curve::Circle {
                c: pt(center),
                x: V3::new(x.x, x.y, 0.0),
                y: V3::new(y.x, y.y, 0.0),
                r,
            };
            return finish(circle, 0.0, sweep, c1, c2, c, src);
        }
        SectionKind::Chamfer { .. } => {
            let d = c2 - c1;
            let l = d.norm();
            return finish(
                Curve::Line {
                    o: pt(c1),
                    d: V3::new(d.x / l, d.y / l, 0.0),
                },
                0.0,
                l,
                c1,
                c2,
                c,
                src,
            );
        }
        SectionKind::Conic { rho, .. } => {
            if !(rho > 0.0 && rho < 1.0) {
                return Err(KernelError::InvalidParameter(
                    "The conic's rho must lie between 0 and 1".into(),
                ));
            }
            Curve::Nurbs(std::sync::Arc::new(NurbsCurve::bezier(
                &[pt(c1), pt(p), pt(c2)],
                &[1.0, rho / (1.0 - rho), 1.0],
            )))
        }
        SectionKind::Asymmetric { .. } => {
            let w = (theta / 2.0).sin();
            Curve::Nurbs(std::sync::Arc::new(NurbsCurve::bezier(
                &[pt(c1), pt(p), pt(c2)],
                &[1.0, w, 1.0],
            )))
        }
        SectionKind::Curvature { near, far, .. } => {
            if !(near > 0.0 && near <= far && far <= 1.0) {
                return Err(KernelError::InvalidParameter(
                    "The curvature magnitude is out of range".into(),
                ));
            }
            let a = |q: P2, f: f64| q + (p - q) * f;
            let poles = [c1, a(c1, near), a(c1, far), a(c2, far), a(c2, near), c2].map(pt);
            Curve::Nurbs(std::sync::Arc::new(NurbsCurve::bezier(&poles, &[1.0; 6])))
        }
        SectionKind::Thumbweight { center, .. } => {
            let w = match center {
                Some(c) => super::gn_blend::center_w(theta, a1, c)?,
                None => super::gn_blend::equal_area_w(theta)?,
            };
            Curve::Nurbs(std::sync::Arc::new(super::gn_blend::section(
                pt(c1),
                pt(p),
                pt(c2),
                w,
            )?))
        }
    };
    finish(section, 0.0, 1.0, c1, c2, c, src)
}

/// The section loop of a circular blend whose centre and contact points are known (solved on
/// curved faces): the short arc from `c1` to `c2` about `centre`.
fn arc_section_loop(
    c: &Corner2,
    centre: P2,
    c1: P2,
    c2: P2,
    r: f64,
    src: Src,
) -> Result<Vec<Piece>> {
    let x = (c1 - centre).normalize();
    let to2 = (c2 - centre).normalize();
    let y0 = V2::new(-x.y, x.x);
    let y = if y0.dot(&to2) >= 0.0 { y0 } else { -y0 };
    let sweep = to2.dot(&y).atan2(to2.dot(&x));
    let circle = Curve::Circle {
        c: P3::new(centre.x, centre.y, 0.0),
        x: V3::new(x.x, x.y, 0.0),
        y: V3::new(y.x, y.y, 0.0),
        r,
    };
    Ok(finish(circle, 0.0, sweep, c1, c2, c, src)?.0)
}

/// The section loop of a blend whose ball (of the section's radius) was solved on curved faces:
/// a circle's arc, or a conic, curvature or Hartmann section between the ball's contact
/// points `c1` and `c2`, its corner where the faces' tangents there meet (each square to the
/// ball's radius at its contact). Others (set by distances, not a ball) as on the tangent
/// lines at the edge.
fn solved_section_loop(
    c: &Corner2,
    kind: SectionKind,
    centre: P2,
    c1: P2,
    c2: P2,
    src: Src,
) -> Result<Vec<Piece>> {
    let pt = |q: P2| P3::new(q.x, q.y, 0.0);
    let corner = || -> Result<P2> {
        // Lines through c1 and c2 square to the ball's radii there.
        let (r1, r2) = (c1 - centre, c2 - centre);
        let (d1, d2) = (V2::new(-r1.y, r1.x), V2::new(-r2.y, r2.x));
        let det = d1.x * (-d2.y) - d1.y * (-d2.x);
        if det.abs() < tol::ANGULAR * d1.norm() * d2.norm() {
            return Err(KernelError::InvalidGeometry {
                op: "blend",
                why: "the faces at the blend's contacts are parallel".into(),
            });
        }
        let w = c2 - c1;
        let s = (w.x * (-d2.y) - w.y * (-d2.x)) / det;
        Ok(c1 + d1 * s)
    };
    let section = match kind {
        SectionKind::Circle { r } => return arc_section_loop(c, centre, c1, c2, r, src),
        SectionKind::Conic { rho, .. } => {
            if !(rho > 0.0 && rho < 1.0) {
                return Err(KernelError::InvalidParameter(
                    "The conic's rho must lie between 0 and 1".into(),
                ));
            }
            let p = corner()?;
            Curve::Nurbs(std::sync::Arc::new(NurbsCurve::bezier(
                &[pt(c1), pt(p), pt(c2)],
                &[1.0, rho / (1.0 - rho), 1.0],
            )))
        }
        SectionKind::Curvature { near, far, .. } => {
            if !(near > 0.0 && near <= far && far <= 1.0) {
                return Err(KernelError::InvalidParameter(
                    "The curvature magnitude is out of range".into(),
                ));
            }
            let p = corner()?;
            let a = |q: P2, f: f64| q + (p - q) * f;
            let poles = [c1, a(c1, near), a(c1, far), a(c2, far), a(c2, near), c2].map(pt);
            Curve::Nurbs(std::sync::Arc::new(NurbsCurve::bezier(&poles, &[1.0; 6])))
        }
        SectionKind::Thumbweight { center, .. } => {
            let p = corner()?;
            let (u1, u2) = ((c1 - p).normalize(), (c2 - p).normalize());
            let theta = u1.dot(&u2).clamp(-1.0, 1.0).acos();
            let w = match center {
                Some(m) => super::gn_blend::center_w(theta, (c1 - p).norm(), m)?,
                None => super::gn_blend::equal_area_w(theta)?,
            };
            Curve::Nurbs(std::sync::Arc::new(super::gn_blend::section(
                pt(c1),
                pt(p),
                pt(c2),
                w,
            )?))
        }
        SectionKind::Chamfer { .. } | SectionKind::Asymmetric { .. } => {
            return Ok(section_loop(c, kind, src)?.0);
        }
    };
    Ok(finish(section, 0.0, 1.0, c1, c2, c, src)?.0)
}

/// The centre of the ball of radius `r` rolling on both faces in the plane through `p` square
/// to `tan` (inside both for a convex edge, outside for a concave one), and its contact points:
/// Newton on the signed distances from the exact surfaces, started from the faces' tangent
/// lines' answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ball_in_plane(
    f1: &Face,
    f2: &Face,
    p: &P3,
    tan: &V3,
    w1: &V3,
    w2: &V3,
    r: f64,
    convex: bool,
) -> Option<(P3, P3, P3)> {
    let s = if convex { -1.0 } else { 1.0 };
    let theta = w1.dot(w2).clamp(-1.0, 1.0).acos();
    if theta < tol::ANGULAR_POINT {
        return None;
    }
    let bis = (w1 + w2).normalize();
    let mut x = p + bis * (r / (theta / 2.0).sin());
    for _ in 0..60 {
        let (d1, g1, _) = out_dist(f1, &x);
        let (d2, g2, _) = out_dist(f2, &x);
        let m = nalgebra::Matrix3::from_rows(&[g1.transpose(), g2.transpose(), tan.transpose()]);
        let rhs = V3::new(s * r - d1, s * r - d2, -(x - p).dot(tan));
        let dx = m.try_inverse()? * rhs;
        x += dx;
        if dx.norm() < 1e-13 * (1.0 + x.coords.norm()) {
            break;
        }
    }
    let (d1, _, q1) = out_dist(f1, &x);
    let (d2, _, q2) = out_dist(f2, &x);
    let ok = (d1 - s * r).abs() < tol::REL * (1.0 + r)
        && (d2 - s * r).abs() < tol::REL * (1.0 + r)
        && (x - p).dot(tan).abs() < tol::REL * (1.0 + r);
    // The contacts on the faces' sides of the edge (not a far branch of a curved surface).
    let near = (q1 - p).dot(w1) > 0.0 && (q2 - p).dot(w2) > 0.0;
    (ok && near).then_some((x, q1, q2))
}

fn finish(
    section: Curve,
    t0: f64,
    t1: f64,
    c1: P2,
    c2: P2,
    c: &Corner2,
    src: Src,
) -> Result<(Vec<Piece>, P2, P2)> {
    let (t0, t1, rev) = if t1 >= t0 {
        (t0, t1, false)
    } else {
        (t1, t0, true)
    };
    let pt = |q: P2| P3::new(q.x, q.y, 0.0);
    let bis = (c.u1 + c.u2).normalize();
    let size = (c1.coords.norm()).max(c2.coords.norm());
    // The corner pushed out of the wedge, so no tool face lies on a body face.
    let pc = P2::origin() - bis * (size * 0.5 + 1e-3);
    let line = |a: P2, b: P2| {
        let d = b - a;
        let l = d.norm();
        Piece {
            c: Curve::Line {
                o: pt(a),
                d: V3::new(d.x / l, d.y / l, 0.0),
            },
            t0: 0.0,
            t1: l,
            rev: false,
            src: Src::Curve {
                region: u64::MAX,
                curve: u64::MAX,
            },
            more: vec![],
        }
    };
    let sec = Piece {
        c: section,
        t0,
        t1,
        rev,
        src,
        more: vec![],
    };
    let mut lp = vec![line(pc, c1), sec, line(c2, pc)];
    if super::profile::loop_area(&lp) < 0.0 {
        lp = super::profile::reverse_loop(&lp);
    }
    Ok((lp, c1, c2))
}

/// The faces on either side of an edge, with the coedges.
pub(crate) fn edge_sides(b: &Body, e: usize) -> Result<[(usize, bool); 2]> {
    let mut out = Vec::new();
    for (fi, f) in b.faces.iter().enumerate() {
        for l in &f.loops {
            for c in l {
                if c.edge == e {
                    out.push((fi, c.fwd));
                }
            }
        }
    }
    if out.len() != 2 || out[0].0 == out[1].0 {
        return Err(KernelError::InvalidParameter(
            "Only edges between two faces can be blended".into(),
        ));
    }
    Ok([out[0], out[1]])
}

/// The outward normal and the unit direction into the face, square to the edge, at the edge's
/// parameter t (the coedge's p-curve gives the face's uv there).
fn face_dirs(b: &Body, fi: usize, e: usize, fwd: bool, t: f64) -> (V3, V3) {
    let f = &b.faces[fi];
    let c = f
        .loops
        .iter()
        .flatten()
        .find(|c| c.edge == e && c.fwd == fwd)
        .unwrap();
    let uv = c.pc.point(t);
    let n = f.surf.normal(uv.x, uv.y) * if f.sense { 1.0 } else { -1.0 };
    let d = b.edges[e].curve.tangent(t).normalize() * if fwd { 1.0 } else { -1.0 };
    (n, n.cross(&d))
}

/// An edge's blend tool and whether it is removed (convex) or added (concave).
pub struct Tool {
    pub body: Body,
    pub src: Vec<Vec<FaceSrc>>,
    pub convex: bool,
    /// (corner point, faces' outward normals, ball centre) at each end, for corners.
    pub ends: [(P3, V3, V3); 2],
}

/// Builds the tool of one edge. `kind_at` gives the section for the edge's faces' angle
/// (normals φ apart) and which face is first.
pub fn edge_tool(
    b: &Body,
    input: BodyId,
    e: usize,
    kind: &dyn Fn(f64) -> SectionKind,
    swap: bool,
) -> Result<Tool> {
    edge_tool_range(b, input, e, kind, swap, (0.0, 1.0), (true, true))
}

/// The tool over the fraction `range` of the edge, extended past the ends where `extend` says.
pub fn edge_tool_range(
    b: &Body,
    input: BodyId,
    e: usize,
    kind: &dyn Fn(f64) -> SectionKind,
    swap: bool,
    range: (f64, f64),
    extend: (bool, bool),
) -> Result<Tool> {
    let ed = &b.edges[e];
    if ed.degenerate {
        return Err(KernelError::InvalidParameter(
            "A degenerate edge can't be blended".into(),
        ));
    }
    let [mut s1, mut s2] = edge_sides(b, e)?;
    if swap {
        std::mem::swap(&mut s1, &mut s2);
    }
    let tm = ed.mid_t();
    let (n1, w1) = face_dirs(b, s1.0, e, s1.1, tm);
    let (n2, w2) = face_dirs(b, s2.0, e, s2.1, tm);
    let convex = w2.dot(&n1) < 0.0;
    let phi = n1.dot(&n2).clamp(-1.0, 1.0).acos();
    let section = kind(phi);
    // (A chamfer by a distance and an angle: the angle and the faces' own leave a second
    // side to reach only where they come to less than a half turn.)
    if let SectionKind::Chamfer { d1, d2 } = section
        && !(d1 > 0.0 && d2 > 0.0 && d2.is_finite())
    {
        return Err(KernelError::InvalidParameter(
            "The chamfer's angle is too wide for the angle its faces meet at".into(),
        ));
    }
    let src = Src::Edge {
        body: input.0,
        edge: e as u64,
    };
    let (f1, f2) = (&b.faces[s1.0].surf, &b.faces[s2.0].surf);
    match (&ed.curve, f1, f2) {
        (Curve::Line { d, .. }, Surface::Plane { .. }, Surface::Plane { .. }) => {
            let t = d.normalize();
            // Section plane square to the edge at its start point.
            let p0 = ed.point(ed.t[0]);
            let x = w1;
            let y = t.cross(&x);
            let plane = Plane {
                origin: p0,
                x_dir: nalgebra::Unit::new_normalize(x),
                normal: nalgebra::Unit::new_normalize(t),
            };
            let to2 = |v: &V3| V2::new(v.dot(&x), v.dot(&y));
            let corner = Corner2 {
                u1: to2(&w1).normalize(),
                u2: to2(&w2).normalize(),
                convex,
            };
            let (lp, _, _) = section_loop(&corner, section, src)?;
            let len = (ed.t[1] - ed.t[0]) * d.norm();
            let size = lp
                .iter()
                .map(|p| p.start().coords.norm())
                .fold(0.0, f64::max);
            let ext = size * 2.0 + 1.0;
            let mf = MergedFace {
                outer: lp,
                holes: vec![],
                regions: vec![u64::MAX],
            };
            let kind_ = Prism { plane, dir: t };
            let s0 = range.0 * len - if extend.0 { ext } else { 0.0 };
            let s1 = range.1 * len + if extend.1 { ext } else { 0.0 };
            let built = sweep::sweep_full(&[mf], &[], &kind_, s0, s1, false, true)?;
            let src = tool_src(&built);
            let ends = corner_info(b, ed, &n1, &n2, &w1, &w2, section);
            Ok(Tool {
                body: built.body,
                src,
                convex,
                ends,
            })
        }
        (
            Curve::Circle {
                c, x: cx, y: cy, ..
            },
            _,
            _,
        ) => {
            // A rim: one face a plane square to the axis, the other a coaxial surface of
            // revolution; the section is the same all round, so the tool is a revolve.
            let axis_dir = cx.cross(cy).normalize();
            let coaxial = |s: &Surface| match s {
                Surface::Plane { f } => f.x.cross(&f.y).cross(&axis_dir).norm() < tol::ANGULAR,
                _ => s.axis().is_some_and(|(o, z)| {
                    z.cross(&axis_dir).norm() < tol::ANGULAR
                        && (o - c).cross(&axis_dir).norm() < 1e-7
                }),
            };
            if !coaxial(f1) || !coaxial(f2) {
                return edge_tool_general(b, input, e, kind, swap, range, extend);
            }
            let q = ed.point(ed.t[0]);
            let t = ed.curve.tangent(ed.t[0]).normalize();
            let (n1, w1) = face_dirs(b, s1.0, e, s1.1, ed.t[0]);
            let (n2, w2) = face_dirs(b, s2.0, e, s2.1, ed.t[0]);
            let _ = (n1, n2);
            // Meridian plane through q: x radial, normal along the tangent.
            let radial = (q - c).normalize();
            let plane = Plane {
                origin: q,
                x_dir: nalgebra::Unit::new_normalize(radial),
                normal: nalgebra::Unit::new_normalize(t),
            };
            let y = t.cross(&radial);
            let to2 = |v: &V3| V2::new(v.dot(&radial), v.dot(&y));
            let corner = Corner2 {
                u1: to2(&w1).normalize(),
                u2: to2(&w2).normalize(),
                convex,
            };
            // A face curved in the meridian plane (a sphere, a torus): the rolling ball's centre
            // solved on the exact surfaces, not on the faces' tangent lines at the edge.
            let curved = |s: &Surface| matches!(s, Surface::Sphere { .. } | Surface::Torus { .. });
            let lp = match section {
                // (A conic's, a curvature section's: between the same ball's contacts.)
                SectionKind::Circle { r }
                | SectionKind::Conic { r, .. }
                | SectionKind::Curvature { r, .. }
                | SectionKind::Thumbweight { r, .. }
                    if curved(f1) || curved(f2) =>
                {
                    let (fa, fb) = (&b.faces[s1.0], &b.faces[s2.0]);
                    let (centre, k1, k2) = ball_in_plane(fa, fb, &q, &t, &w1, &w2, r, convex)
                        .ok_or_else(|| KernelError::TooLarge {
                            op: "blend",
                            why: "the blend is too large for the faces at the edge".into(),
                        })?;
                    let p2 = |x: &P3| P2::new((x - q).dot(&radial), (x - q).dot(&y));
                    solved_section_loop(&corner, section, p2(&centre), p2(&k1), p2(&k2), src)?
                }
                // A chamfer that fills a concave edge beside a sphere: the region to add lies
                // between the faces and the chamfer's line, and the ball bulges into it, so the
                // wedge between the faces' tangents and the line stops short of where the line
                // meets the ball (and leaves a groove there). The tool's side on the ball is
                // the chord from the edge to that point instead: all of the gap is within it,
                // and the rest of it within the ball.
                SectionKind::Chamfer { d1, d2 }
                    if !convex
                        && (matches!(f1, Surface::Sphere { .. })
                            || matches!(f2, Surface::Sphere { .. })) =>
                {
                    let ends = [corner.u1 * d1, corner.u2 * d2];
                    let chord = |s: &Surface, k: usize| -> Option<V2> {
                        let Surface::Sphere { f, r } = s else {
                            return None;
                        };
                        // Where the line through the two ends meets the ball's circle in this
                        // plane, nearest this side's end.
                        let centre = to2(&(f.o - q));
                        let along = ends[1 - k] - ends[k];
                        let from = ends[k] - centre;
                        let (qa, qb, qc) = (
                            along.norm_squared(),
                            2.0 * from.dot(&along),
                            from.norm_squared() - r * r,
                        );
                        let disc = qb * qb - 4.0 * qa * qc;
                        if qa <= 0.0 || disc < 0.0 {
                            return None;
                        }
                        let roots = [
                            (-qb - disc.sqrt()) / (2.0 * qa),
                            (-qb + disc.sqrt()) / (2.0 * qa),
                        ];
                        let s = if roots[0].abs() <= roots[1].abs() {
                            roots[0]
                        } else {
                            roots[1]
                        };
                        Some(ends[k] + along * s)
                    };
                    let to = [
                        chord(f1, 0).unwrap_or(ends[0]),
                        chord(f2, 1).unwrap_or(ends[1]),
                    ];
                    let leaning = Corner2 {
                        u1: to[0].normalize(),
                        u2: to[1].normalize(),
                        convex,
                    };
                    let kind = SectionKind::Chamfer {
                        d1: to[0].norm(),
                        d2: to[1].norm(),
                    };
                    section_loop(&leaning, kind, src)?.0
                }
                _ => section_loop(&corner, section, src)?.0,
            };
            let mf = MergedFace {
                outer: lp,
                holes: vec![],
                regions: vec![u64::MAX],
            };
            // Revolve frame: z the axis, x towards the section.
            let f = Frame {
                o: *c,
                x: radial,
                y: axis_dir.cross(&radial),
                z: axis_dir,
            };
            let kind_ = Revolve { plane, f };
            let closed = ed.closed();
            let span = (ed.t[1] - ed.t[0]).abs();
            let whole_range = range.0 <= 0.0 && range.1 >= 1.0;
            let (s0, s1, whole) = if closed && whole_range {
                (0.0, TAU, true)
            } else {
                // The angles the edge turns about the axis, from q.
                let sgn = if t.dot(&f.y) > 0.0 { 1.0 } else { -1.0 };
                let room = if closed {
                    0.0
                } else {
                    (TAU - span) / 2.0 - 1e-3
                };
                let ext = 0.2f64.min(room).max(0.0);
                let (a, c) = (
                    range.0 * span - if extend.0 { ext } else { 0.0 },
                    range.1 * span + if extend.1 { ext } else { 0.0 },
                );
                if sgn > 0.0 {
                    (a, c, false)
                } else {
                    (-c, -a, false)
                }
            };
            let built = sweep::sweep_full(&[mf], &[], &kind_, s0, s1, whole, true)?;
            let src = tool_src(&built);
            let z = (q, V3::zeros(), V3::zeros());
            Ok(Tool {
                body: built.body,
                src,
                convex,
                ends: [z, z],
            })
        }
        _ => edge_tool_general(b, input, e, kind, swap, range, extend),
    }
}

fn tool_src(built: &super::build::Built) -> Vec<Vec<FaceSrc>> {
    let mut src = vec![Vec::new(); built.body.faces.len()];
    for (f, o) in &built.origins {
        if let Origin::FromEdge { .. } = o {
            src[*f].push(FaceSrc::New(*o));
        }
    }
    src
}

fn corner_info(
    b: &Body,
    ed: &super::topo::Edge,
    _n1: &V3,
    _n2: &V3,
    _w1: &V3,
    _w2: &V3,
    _s: SectionKind,
) -> [(P3, V3, V3); 2] {
    let p0 = b.verts[ed.v[0]].p;
    let p1 = b.verts[ed.v[1]].p;
    [
        (p0, V3::zeros(), V3::zeros()),
        (p1, V3::zeros(), V3::zeros()),
    ]
}

/// The corner tool at a vertex where three filleted edges between planes meet with the same
/// radius: the block between the faces and the ball centre, less the ball.
pub fn corner_tool(
    b: &Body,
    v: usize,
    r: f64,
    vertex_origin: Origin,
) -> Result<Option<(Body, Vec<Vec<FaceSrc>>)>> {
    // The planar faces around the vertex.
    let p = b.verts[v].p;
    let mut normals: Vec<V3> = Vec::new();
    for f in &b.faces {
        let touches = f
            .loops
            .iter()
            .flatten()
            .any(|c| b.edges[c.edge].v.contains(&v));
        if !touches {
            continue;
        }
        let Surface::Plane { f: fr } = &f.surf else {
            return Ok(None);
        };
        let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
        if !normals.iter().any(|m| m.dot(&n) > 1.0 - tol::ANGULAR) {
            normals.push(n);
        }
    }
    if normals.len() != 3 {
        return Ok(None);
    }
    // Ball centre: n_i·(c − p) = −r.
    let m = nalgebra::Matrix3::from_rows(&[
        normals[0].transpose(),
        normals[1].transpose(),
        normals[2].transpose(),
    ]);
    let Some(inv) = m.try_inverse() else {
        return Ok(None);
    };
    let c = p + inv * V3::new(-r, -r, -r);
    // The block: between the planes through c square to the three edges (where their fillets
    // stop, tangent to the ball) and planes pushed out past p. (At a right-angled corner these
    // are the faces' planes moved in by r.)
    let mut dirs: Vec<V3> = Vec::new();
    for ed in b.edges.iter().filter(|x| !x.degenerate && x.v.contains(&v)) {
        if !matches!(ed.curve, Curve::Line { .. }) {
            return Ok(None);
        }
        // Along the edge towards the vertex (from its ends: a line may run either way).
        let other = if ed.v[0] == v { ed.v[1] } else { ed.v[0] };
        let towards = (p - b.verts[other].p).normalize();
        if !dirs.iter().any(|m| m.dot(&towards) > 1.0 - tol::ANGULAR) {
            dirs.push(towards);
        }
    }
    if dirs.len() != 3 {
        return Ok(None);
    }
    // Only a convex corner is bounded by where its fillets stop; elsewhere the faces' planes
    // moved in by r (the same at a right-angled corner).
    if !vertex_convex(b, v) {
        dirs = normals.clone();
    }
    let dm = nalgebra::Matrix3::from_rows(&[
        dirs[0].transpose(),
        dirs[1].transpose(),
        dirs[2].transpose(),
    ]);
    let Some(dinv) = dm.try_inverse() else {
        return Ok(None);
    };
    let push = r * 0.5 + 1e-3;
    let corner = |s: [bool; 3]| -> P3 {
        // s[i]: on the outer plane (d·(x − p) = push) or the inner one (d·(x − c) = 0).
        let rhs = V3::new(
            if s[0] {
                dirs[0].dot(&p.coords) + push
            } else {
                dirs[0].dot(&c.coords)
            },
            if s[1] {
                dirs[1].dot(&p.coords) + push
            } else {
                dirs[1].dot(&c.coords)
            },
            if s[2] {
                dirs[2].dot(&p.coords) + push
            } else {
                dirs[2].dot(&c.coords)
            },
        );
        P3::from(dinv * rhs)
    };
    let block = hexahedron(&[
        corner([false, false, false]),
        corner([true, false, false]),
        corner([true, true, false]),
        corner([false, true, false]),
        corner([false, false, true]),
        corner([true, false, true]),
        corner([true, true, true]),
        corner([false, true, true]),
    ])?;
    // The ball's axis along one face normal and its seam away from the corner, so the octant's
    // boundary arcs are its equator and two meridians (exact p-curves).
    let d = p - c;
    let z = normals[0];
    let side = d - z * d.dot(&z);
    // A corner that isn't square: the poles and seam turned away from it instead.
    let square = dirs.iter().all(|a| {
        dirs.iter()
            .all(|b2| (a - b2).norm() < tol::ANGULAR || a.dot(b2).abs() < tol::ANGULAR)
    });
    let ball = if square && side.norm() > tol::ROUNDOFF {
        ball_frame(c, r, z, -side.normalize())?
    } else {
        ball_towards(c, r, d)?
    };
    let r = boolean_bodies(&block, &ball, BoolOp::Subtract).inspect_err(|x| {
        if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
            eprintln!(
                "corner tool at {p:?}: {x}; centre {c:?} r {r} dirs {dirs:?} square {square}"
            );
        }
    })?;
    let src = r
        .from
        .iter()
        .map(|s| {
            if s.iter().any(|(o, _)| *o == 1) {
                vec![FaceSrc::New(vertex_origin)]
            } else {
                vec![]
            }
        })
        .collect();
    Ok(Some((r.body, src)))
}

/// A solid ball; its seam and poles face away from the direction `away` (so a tool that keeps
/// the part of the sphere towards `away` has no seam or pole in it).
pub fn ball_body(c: P3, r: f64) -> Result<Body> {
    ball_towards(c, r, V3::z())
}

pub fn ball_towards(c: P3, r: f64, away: V3) -> Result<Body> {
    let d = away.normalize();
    ball_frame(c, r, any_perpendicular(&d), -d)
}

/// A ball with its axis along `z` and its seam (u = 0) towards `x` (square to z).
pub fn ball_frame(c: P3, r: f64, z: V3, x: V3) -> Result<Body> {
    let y = z.cross(&x);
    let plane = Plane {
        origin: c,
        x_dir: nalgebra::Unit::new_normalize(x),
        normal: nalgebra::Unit::new_normalize(-y),
    };
    let half = Region {
        outer: Loop {
            curves: vec![
                Curve2::Arc {
                    center: nalgebra::Point2::new(0.0, 0.0),
                    radius: r,
                    start_angle: -PI / 2.0,
                    sweep: PI,
                    source: None,
                },
                Curve2::Line {
                    a: nalgebra::Point2::new(0.0, r),
                    b: nalgebra::Point2::new(0.0, -r),
                    source: None,
                },
            ],
        },
        holes: vec![],
        source: None,
    };
    let prof = Profile::new(plane, vec![half]);
    let regions = super::profile::regions(&prof)?;
    let mf = super::profile::merge_regions(&regions)?;
    let kind = Revolve {
        plane,
        f: Frame { o: c, x, y, z },
    };
    let mut body = sweep::sweep_full(&mf, &[], &kind, 0.0, TAU, true, true)?.body;
    // (The half disk's diameter turns about itself: its line is no edge of the ball.)
    body.drop_unused_edges();
    Ok(body)
}

/// A hexahedron with planar faces from its 8 corners: 0–3 the bottom quad, 4–7 the top one
/// above them in order.
pub fn hexahedron(c: &[P3; 8]) -> Result<Body> {
    let mut b = Body::default();
    for p in c {
        b.add_vertex(*p);
    }
    // Orient so the bottom is counter-clockwise seen from below (outward) when the top is above.
    let quads: [[usize; 4]; 6] = [
        [0, 3, 2, 1],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [1, 2, 6, 5],
        [2, 3, 7, 6],
        [3, 0, 4, 7],
    ];
    let mut edges: std::collections::HashMap<(usize, usize), usize> = Default::default();
    let mut faces = Vec::new();
    for q in quads {
        let mut lp = Vec::new();
        let n = (c[q[1]] - c[q[0]]).cross(&(c[q[2]] - c[q[0]]));
        let f = Frame::from_xz(c[q[0]], c[q[1]] - c[q[0]], n);
        let surf = Surface::Plane { f };
        for i in 0..4 {
            let (a, bb) = (q[i], q[(i + 1) % 4]);
            let key = (a.min(bb), a.max(bb));
            let e = *edges.entry(key).or_insert_with(|| {
                let (line, len) = Curve::line(c[key.0], c[key.1]);
                b.add_edge(line, 0.0, len, key.0, key.1)
            });
            let fwd = a == key.0;
            let ed = &b.edges[e];
            let pc = super::pcurve::pcurve(&surf, &ed.curve, ed.t[0], ed.t[1], None);
            lp.push(super::topo::Coedge { edge: e, fwd, pc });
        }
        faces.push(super::topo::Face {
            surf,
            sense: true,
            loops: vec![lp],
        });
    }
    b.faces = faces;
    b.shells.push(super::topo::Shell {
        faces: (0..6).collect(),
        closed: true,
    });
    b.solids.push(super::topo::Solid { shells: vec![0] });
    // Outward: flip everything if the volume came out negative (the quads' signed volume,
    // each split in two triangles: they're planar).
    let volume: f64 = quads
        .iter()
        .map(|q| {
            c[q[0]].coords.dot(&c[q[1]].coords.cross(&c[q[2]].coords))
                + c[q[0]].coords.dot(&c[q[2]].coords.cross(&c[q[3]].coords))
        })
        .sum::<f64>()
        / 6.0;
    if volume < 0.0 {
        for f in &mut b.faces {
            Body::reverse_face(f);
        }
    }
    let _ = co_range;
    Ok(b)
}

/// Keeps the part of a tool on the side of the plane (through `o`, normal `n`) that `n`
/// points away from.
/// The face a planar face of `b` lies on, as (point, outward normal).
fn face_plane(b: &Body, fi: usize) -> Option<(P3, V3)> {
    let f = &b.faces[fi];
    let Surface::Plane { f: fr } = &f.surf else {
        return None;
    };
    Some((fr.o, fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 }))
}

/// The point on three planes (None when two are nearly parallel).
fn meet3(a: (P3, V3), b: (P3, V3), c: (P3, V3)) -> Option<P3> {
    let m = nalgebra::Matrix3::from_rows(&[a.1.transpose(), b.1.transpose(), c.1.transpose()]);
    let r = V3::new(
        a.1.dot(&a.0.coords),
        b.1.dot(&b.0.coords),
        c.1.dot(&c.0.coords),
    );
    let x = m.try_inverse()? * r;
    Some(P3::from(x))
}

/// The triangular corner face where the fill of concave edge `e` meets the cuts of `ca` and
/// `cb` at `v`: through the fill's face meeting each chamfer on that chamfer's other face (the
/// wall the fill leans on), and the chamfers' edges crossing on the face they share. As
/// (point, normal towards `v`: the side it cuts away).
fn corner_triangle(
    b: &Body,
    e: usize,
    ca: usize,
    cb: usize,
    v: usize,
    d1: f64,
    d2: f64,
) -> Option<(P3, V3)> {
    let shared = |x: usize, y: usize| -> Option<usize> {
        let (sx, sy) = (edge_sides(b, x).ok()?, edge_sides(b, y).ok()?);
        sx.iter()
            .map(|s| s.0)
            .find(|f| sy.iter().any(|t| t.0 == *f))
    };
    let fill = chamfer_plane(b, e, v, d1, d2)?;
    let (pa, pb) = (
        chamfer_plane(b, ca, v, d1, d2)?,
        chamfer_plane(b, cb, v, d1, d2)?,
    );
    let (wa, wb, top) = (
        face_plane(b, shared(e, ca)?)?,
        face_plane(b, shared(e, cb)?)?,
        face_plane(b, shared(ca, cb)?)?,
    );
    let p_a = meet3(pa, fill, wa)?;
    let p_b = meet3(pb, fill, wb)?;
    let q = meet3(pa, pb, top)?;
    let mut n = (p_b - p_a).cross(&(q - p_a));
    if n.norm() < tol::DEGENERATE {
        return None;
    }
    n = n.normalize();
    if n.dot(&(b.verts[v].p - p_a)) < 0.0 {
        n = -n;
    }
    Some((p_a, n))
}

/// The plane of a straight chamfer of edge `c` at its vertex `v`: through the points `d1` and
/// `d2` in from the edge on its two (flat) faces, with its normal pointing out of the material.
fn chamfer_plane(b: &Body, c: usize, v: usize, d1: f64, d2: f64) -> Option<(P3, V3)> {
    let ed = &b.edges[c];
    if !matches!(ed.curve, Curve::Line { .. }) {
        return None;
    }
    let [s1, s2] = edge_sides(b, c).ok()?;
    let p = b.verts[v].p;
    let t = ed.curve.tangent(ed.mid_t()).normalize();
    let side = |fi: usize, fwd: bool| -> Option<(V3, V3)> {
        let f = &b.faces[fi];
        let Surface::Plane { f: fr } = &f.surf else {
            return None;
        };
        let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
        // Into the face, square to the edge (material lies left of the coedge).
        let dir = t * if fwd { 1.0 } else { -1.0 };
        Some((n, n.cross(&dir).normalize()))
    };
    let ((n1, w1), (n2, w2)) = (side(s1.0, s1.1)?, side(s2.0, s2.1)?);
    let (q1, q2) = (p + w1 * d1, p + w2 * d2);
    let mut m = t.cross(&(q2 - q1)).normalize();
    if m.dot(&(n1 + n2)) < 0.0 {
        m = -m;
    }
    Some((q1, m))
}

/// Whether edge `e` is convex (the material's corner between its faces is under 180°), at
/// its middle.
pub(crate) fn edge_convex(b: &Body, e: usize) -> Option<bool> {
    let ed = &b.edges[e];
    if ed.degenerate {
        return None;
    }
    let [s1, s2] = edge_sides(b, e).ok()?;
    let p = ed.point(ed.mid_t());
    let (n1, n2) = (
        side_normal(b, e, s1, ed.mid_t(), &p),
        side_normal(b, e, s2, ed.mid_t(), &p),
    );
    let dir = ed.curve.tangent(ed.mid_t()).normalize() * if s1.1 { 1.0 } else { -1.0 };
    // Into face 1, square to the edge (material lies left of a coedge about the normal).
    let w1 = n1.cross(&dir);
    let c = w1.dot(&n2);
    if c.abs() < tol::ANGULAR {
        None
    } else {
        Some(c < 0.0)
    }
}

/// Whether the faces at edge `e` join smoothly all along it (their normals the same at every
/// sample): the edge marks no corner, and a blend there has nothing to take off or fill.
fn smooth_edge(b: &Body, e: usize) -> bool {
    smooth_within(b, e, tol::ANGULAR_POINT)
}

/// Whether the faces at edge `e` join smoothly all along it, their normals within `angle`.
pub(crate) fn smooth_within(b: &Body, e: usize, angle: f64) -> bool {
    let ed = &b.edges[e];
    let Ok([s1, s2]) = edge_sides(b, e) else {
        return false;
    };
    if ed.degenerate {
        return false;
    }
    (0..=8).all(|i| {
        let t = ed.t[0] + (ed.t[1] - ed.t[0]) * i as f64 / 8.0;
        let p = ed.point(t);
        let (n1, n2) = (side_normal(b, e, s1, t, &p), side_normal(b, e, s2, t, &p));
        n1.dot(&n2) > 0.0 && n1.cross(&n2).norm() < angle.sin()
    })
}

/// The outward normal of a face at an edge (`side`: the face and its coedge's direction, as
/// [`edge_sides`] gives it) at the edge's point `p` (its parameter `t`): from the nearest point
/// of the face's surface, projected from where the coedge's p-curve puts the edge in the face's
/// (u, v) rather than searched for over the whole surface (seconds in all over a body of many
/// B-spline faces).
fn side_normal(b: &Body, e: usize, (fi, fwd): (usize, bool), t: f64, p: &P3) -> V3 {
    let f = &b.faces[fi];
    let hint = f
        .loops
        .iter()
        .flatten()
        .find(|c| c.edge == e && c.fwd == fwd)
        .map(|c| {
            let uv = c.pc.point(t);
            (uv.x, uv.y)
        });
    let (u, v) = f.surf.project(p, hint);
    f.surf.normal(u, v) * if f.sense { 1.0 } else { -1.0 }
}

/// The picked edges less those whose faces join smoothly (OCCT's blends pass over them too);
/// when every one does, there is nothing to blend.
fn sharp_edges(b: &Body, edges: &[EdgeId]) -> Result<Vec<EdgeId>> {
    let kept: Vec<EdgeId> = edges
        .iter()
        .copied()
        .filter(|e| (e.0 as usize) >= b.edges.len() || !smooth_edge(b, e.0 as usize))
        .collect();
    if kept.is_empty() && !edges.is_empty() {
        return Err(KernelError::InvalidGeometry {
            op: "blend",
            why: "the faces at the edge are tangent: nothing to blend".into(),
        });
    }
    Ok(kept)
}

/// The picked edges less degenerate ones (a pole's, an apex's): OCCT's blends pass over them
/// (`BRepFilletAPI` adds no contour for one), and there's nothing to round there.
pub(crate) fn real_edges(b: &Body, edges: &[EdgeId]) -> Result<Vec<EdgeId>> {
    // (Nor a seam: one face's own edge on both sides, smooth, nothing there to blend; a pick of
    // every edge of a part has its cylinders' and spheres' seams.)
    let seam = |e: usize| {
        let mut on = b.faces.iter().filter_map(|f| {
            let n = f.loops.iter().flatten().filter(|c| c.edge == e).count();
            (n > 0).then_some(n)
        });
        matches!((on.next(), on.next()), (Some(2), None))
    };
    let kept: Vec<EdgeId> = edges
        .iter()
        .copied()
        .filter(|e| {
            b.edges
                .get(e.0 as usize)
                .is_none_or(|ed| !ed.degenerate && !seam(e.0 as usize))
        })
        .collect();
    if kept.is_empty() && !edges.is_empty() {
        return Err(KernelError::InvalidParameter(
            "A degenerate edge or a seam can't be blended".into(),
        ));
    }
    Ok(kept)
}

/// Whether the solid is convex round vertex `v`: every edge there convex.
fn vertex_convex(b: &Body, v: usize) -> bool {
    b.edges
        .iter()
        .enumerate()
        .filter(|(_, x)| !x.degenerate && x.v.contains(&v))
        .all(|(i, _)| edge_convex(b, i) == Some(true))
}

/// Whether the edge running `out` away from vertex `v` carries on smoothly there into another
/// edge (not `except`): a blend stopping at `v` then ends square, with no extension along it.
fn continues_smoothly(b: &Body, v: usize, out: V3, except: &[usize]) -> bool {
    b.edges.iter().enumerate().any(|(i, o)| {
        if except.contains(&i) || o.degenerate || !o.v.contains(&v) {
            return false;
        }
        let d = if o.v[0] == v {
            o.curve.tangent(o.t[0])
        } else {
            -o.curve.tangent(o.t[1])
        };
        d.norm() > 0.0 && d.normalize().dot(&out) > 1.0 - tol::ANGULAR_POINT
    })
}

/// Where to cut a blend tool's extension past the end of its edge (or chain) at vertex `v`,
/// heading `out` away from the edge, as (point, normal of the side cut away), given the faces
/// the blend runs between. A tool removing material (`convex`) is cut flush with a flat end face
/// it would otherwise dig into (one facing back along the edge: the floor a chamfered wall
/// stands on); a tool adding material is cut at an end face it would stick out of, else square
/// to the edge.
fn end_cut(b: &Body, v: usize, out: V3, sides: &[usize], convex: bool) -> Option<(P3, V3)> {
    let p = b.verts[v].p;
    let mut plane: Option<(P3, V3)> = None;
    for (fi, f) in b.faces.iter().enumerate() {
        if sides.contains(&fi)
            || !f
                .loops
                .iter()
                .flatten()
                .any(|c| b.edges[c.edge].v.contains(&v))
        {
            continue;
        }
        if let Surface::Plane { f: fr } = &f.surf {
            let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
            if convex && n.dot(&out) < -tol::ANGULAR_POINT {
                plane = Some((p, -n));
            } else if !convex && n.dot(&out) > tol::ANGULAR_POINT {
                plane = Some((p, n));
            }
        }
    }
    if convex {
        plane
    } else {
        Some(plane.unwrap_or((p, out)))
    }
}

/// Whether two curves are arcs of one circle.
fn same_circle(a: &Curve, b: &Curve) -> bool {
    let (
        Curve::Circle { c, x, y, r },
        Curve::Circle {
            c: c2,
            x: x2,
            y: y2,
            r: r2,
        },
    ) = (a, b)
    else {
        return false;
    };
    (c - c2).norm() < tol::point()
        && (r - r2).abs() < tol::point()
        && x.cross(y).cross(&x2.cross(y2)).norm() < tol::ANGULAR
}

/// The flat end faces edge `e` (an open circular arc) runs tangent to at its end `end`, curving
/// back inside them, as (point, outward normal): a fill is flush with such a wall along the edge
/// before its end, where a cut square to the edge would leave it sticking out. A side of the edge
/// falls away at a wall (they meet in a convex edge); a flat face the edge runs on into, as a
/// pocket's wall after its corner, is no wall.
fn tangent_walls(b: &Body, e: usize, end: usize, sides: &[usize]) -> Vec<(P3, V3)> {
    let ed = &b.edges[e];
    if ed.closed() || !matches!(ed.curve, Curve::Circle { .. }) {
        return Vec::new();
    }
    let v = ed.v[end];
    let p = b.verts[v].p;
    let along = ed.curve.tangent(ed.t[end]).normalize();
    let inside = ed.point(ed.mid_t()) - p;
    b.faces
        .iter()
        .enumerate()
        .filter(|(fi, f)| {
            !sides.contains(fi)
                && f.loops
                    .iter()
                    .flatten()
                    .any(|c| b.edges[c.edge].v.contains(&v))
        })
        .filter_map(|(_, f)| {
            let Surface::Plane { f: fr } = &f.surf else {
                return None;
            };
            let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
            let falls_away = f.loops.iter().flatten().any(|c| {
                b.edges[c.edge].v.contains(&v)
                    && edge_convex(b, c.edge) == Some(true)
                    && edge_sides(b, c.edge).is_ok_and(|s| s.iter().any(|s| sides.contains(&s.0)))
            });
            (falls_away
                && n.dot(&along).abs() < tol::ANGULAR_POINT
                && n.dot(&inside) < -tol::point())
            .then_some((p, n))
        })
        .collect()
}

fn trim_tool(tool: &Body, src: &[Vec<FaceSrc>], o: P3, n: V3) -> Result<(Body, Vec<Vec<FaceSrc>>)> {
    let bb = tool.bbox();
    let size = bb.diagonal() * 2.0 + (bb.center() - o).norm() * 2.0 + 10.0;
    let f = Frame::from_z(o, n);
    let plane = Plane {
        origin: o,
        x_dir: nalgebra::Unit::new_normalize(f.x),
        normal: nalgebra::Unit::new_normalize(n),
    };
    let p2 = |x: f64, y: f64| nalgebra::Point2::new(x, y);
    let l = |a, b| Curve2::Line { a, b, source: None };
    let sq = Region {
        outer: Loop {
            curves: vec![
                l(p2(-size, -size), p2(size, -size)),
                l(p2(size, -size), p2(size, size)),
                l(p2(size, size), p2(-size, size)),
                l(p2(-size, size), p2(-size, -size)),
            ],
        },
        holes: vec![],
        source: None,
    };
    let prof = Profile::new(plane, vec![sq]);
    let regions = super::profile::regions(&prof)?;
    let mf = super::profile::merge_regions(&regions)?;
    let kind = Prism { plane, dir: n };
    let hs = sweep::sweep(&plane, &mf, &kind, 0.0, size, false)?.body;
    let t = Tracked {
        body: tool.clone(),
        src: src.to_vec(),
    };
    let r = t.apply(&hs, &vec![Vec::new(); hs.faces.len()], BoolOp::Subtract)?;
    Ok((r.body, r.src))
}

/// The section kind for a fillet spec on an edge whose faces' normals are `phi` apart.
fn fillet_section(spec: &FilletSpec, phi: f64) -> SectionKind {
    let r = match spec.size {
        FilletSize::Radius(r) => r,
        FilletSize::Width(w) => w / (2.0 * (phi / 2.0).sin()),
        // Contacts `d` along faces at the interior angle θ = π − φ: the ball of d·tan(θ/2).
        FilletSize::Setback(d) => d / (phi / 2.0).tan(),
    };
    match spec.profile {
        FilletProfile::Circular => SectionKind::Circle { r },
        FilletProfile::Conic { rho } => SectionKind::Conic { r, rho },
        FilletProfile::Curvature { magnitude } => SectionKind::Curvature {
            r,
            near: magnitude / 2.0,
            far: magnitude,
        },
        // The middle of a quintic with poles at `near` and `far` lies (20 near + 40 far) / 64
        // of the way from the chord's middle to the corner.
        FilletProfile::CurvatureShoulder { shoulder } => {
            let far = (1.375 * shoulder).min(1.0);
            SectionKind::Curvature {
                r,
                near: (3.2 * shoulder - 2.0 * far).min(far),
                far,
            }
        }
        FilletProfile::Thumbweight { center } => SectionKind::Thumbweight { r, center },
        FilletProfile::Asymmetric { second, flip } => {
            if flip {
                SectionKind::Asymmetric { r1: second, r2: r }
            } else {
                SectionKind::Asymmetric { r1: r, r2: second }
            }
        }
    }
}

/// Blends the edges (each with its section) and the corners where three circular fillets of
/// one radius meet between planes.
pub fn blend(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeBlend],
    corners: bool,
) -> Result<OpResult> {
    // For measuring what local trimming covers: no tool at all.
    if crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
        return Err(KernelError::Unsupported(
            "the blend tool (CADRS_LOCAL_FILLET_ONLY is set)",
        ));
    }
    let b = std::sync::Arc::clone(k.get(body)?);
    let picked: Vec<usize> = edges.iter().map(|(e, _, _)| e.0 as usize).collect();
    for &e in &picked {
        if e >= b.edges.len() {
            return Err(KernelError::InvalidParameter(format!("unknown edge {e}")));
        }
    }
    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
        let ef = b.edge_faces();
        for &e in &picked {
            let ed = &b.edges[e];
            let kinds: Vec<String> = ef[e]
                .iter()
                .map(|&f| format!("{f}:{:?}", b.faces[f].surf.kind()))
                .collect();
            eprintln!(
                "blend edge {e}: {} convex {:?} faces {kinds:?}",
                format!("{:?}", ed.curve)
                    .chars()
                    .take(40)
                    .collect::<String>(),
                edge_convex(&b, e)
            );
        }
    }
    check_overlaps(&b, edges)?;
    // Picked edges at each vertex.
    let mut at_vertex: std::collections::HashMap<usize, Vec<usize>> = Default::default();
    for &e in &picked {
        let ed = &b.edges[e];
        for v in ed.v {
            at_vertex.entry(v).or_default().push(e);
        }
    }
    let mut cur = Tracked::of((*b).clone());
    let (mut cut_volume, mut fill_volume) = (0.0_f64, 0.0_f64);
    let mut radius_at: std::collections::HashMap<usize, f64> = Default::default();
    // Corner faces where a fill meets two cuts (by vertex): the plane, its normal towards the
    // material it cuts away. The cuts there stay above it.
    let mut corner_planes: std::collections::HashMap<usize, (P3, V3)> = Default::default();
    let mut corner_vertices: Vec<usize> = Vec::new();
    // Tangent chains of picked edges (two picked edges meeting tangentially at a vertex, and
    // nothing else picked there): one tool each.
    let tangent_out = |e: usize, v: usize| -> V3 {
        let ed = &b.edges[e];
        if ed.v[0] == v {
            -ed.curve.tangent(ed.t[0]).normalize()
        } else {
            ed.curve.tangent(ed.t[1]).normalize()
        }
    };
    let continues = |e: usize, v: usize| -> Option<usize> {
        let at = at_vertex.get(&v)?;
        let others: Vec<usize> = at.iter().copied().filter(|&o| o != e).collect();
        if others.len() != 1 {
            return None;
        }
        let o = others[0];
        // Tangent: this edge's direction out of v equals the other's direction into it.
        (tangent_out(e, v).dot(&-tangent_out(o, v)) > 1.0 - tol::ANGULAR_POINT).then_some(o)
    };
    let mut in_chain = vec![false; b.edges.len()];
    let mut chain_tools: Vec<(Vec<(usize, bool)>, usize)> = Vec::new(); // (chain, index of the spec)
    for (k, (e, _, _)) in edges.iter().enumerate() {
        let e = e.0 as usize;
        if in_chain[e] || b.edges[e].closed() {
            continue;
        }
        // Walk back to the chain's start, then forwards.
        let mut start = (e, true);
        let mut seen = vec![e];
        loop {
            let (ce, fwd) = start;
            let v = if fwd {
                b.edges[ce].v[0]
            } else {
                b.edges[ce].v[1]
            };
            let Some(o) = continues(ce, v) else { break };
            if seen.contains(&o) {
                break;
            }
            seen.push(o);
            let ofwd = b.edges[o].v[1] == v;
            start = (o, ofwd);
        }
        let mut chain = vec![start];
        loop {
            let (ce, fwd) = *chain.last().unwrap();
            let v = if fwd {
                b.edges[ce].v[1]
            } else {
                b.edges[ce].v[0]
            };
            let Some(o) = continues(ce, v) else { break };
            if chain.iter().any(|c| c.0 == o) {
                break;
            }
            chain.push((o, b.edges[o].v[0] == v));
        }
        // Only chains with an edge the exact tools can't take (the exact tools are better
        // wherever they apply).
        let exact = |e: usize| -> bool {
            let ed = &b.edges[e];
            let Ok([s1, s2]) = edge_sides(&b, e) else {
                return false;
            };
            let (f1, f2) = (&b.faces[s1.0].surf, &b.faces[s2.0].surf);
            match &ed.curve {
                Curve::Line { .. } => {
                    matches!(f1, Surface::Plane { .. }) && matches!(f2, Surface::Plane { .. })
                }
                Curve::Circle { c, x, y, .. } => {
                    let axis = x.cross(y).normalize();
                    let coax = |s: &Surface| match s {
                        Surface::Plane { f } => f.x.cross(&f.y).cross(&axis).norm() < tol::ANGULAR,
                        _ => s.axis().is_some_and(|(o, z)| {
                            z.cross(&axis).norm() < tol::ANGULAR
                                && (o - c).cross(&axis).norm() < 1e-7
                        }),
                    };
                    coax(f1) && coax(f2)
                }
                _ => false,
            }
        };
        if chain.len() > 1 && chain.iter().any(|c| !exact(c.0)) {
            for c in &chain {
                in_chain[c.0] = true;
            }
            chain_tools.push((chain, k));
        }
    }
    for (chain, k) in &chain_tools {
        let (_, kind, swap) = &edges[*k];
        for &(e, _) in chain {
            check_fits(&b, e, kind.as_ref())?;
        }
        // Exact strips on planes and cylinders where it applies, else the lofted tool.
        // The chain's open ends, each with the direction away from the chain.
        let (first, last) = (chain[0], chain[chain.len() - 1]);
        let start_v = if first.1 {
            b.edges[first.0].v[0]
        } else {
            b.edges[first.0].v[1]
        };
        let end_v = if last.1 {
            b.edges[last.0].v[1]
        } else {
            b.edges[last.0].v[0]
        };
        let away = |ce: (usize, bool), at_start: bool| -> V3 {
            let ed = &b.edges[ce.0];
            let t = if ce.1 == at_start { ed.t[0] } else { ed.t[1] };
            let along = ed.curve.tangent(t).normalize() * if ce.1 { 1.0 } else { -1.0 };
            if at_start { -along } else { along }
        };
        let in_this: Vec<usize> = chain.iter().map(|c| c.0).collect();
        let open = start_v != end_v;
        // Ends running on smoothly into edges left as they are stop square, unextended; a
        // closed chain (smooth all round) has no ends: its tool closes on itself.
        let extend = (
            open && !continues_smoothly(&b, start_v, away(first, true), &in_this),
            open && !continues_smoothly(&b, end_v, away(last, false), &in_this),
        );
        let tool = chain_tool(&b, body, chain, kind.as_ref(), *swap, (0.0, 1.0), extend)?;
        // A tool that didn't close into a solid has no inside to take away (its boolean only
        // spends minutes finding so).
        if !tool.body.is_solid() {
            return Err(KernelError::InvalidResult {
                op: "blend",
                why: "the blend's tool isn't a solid".into(),
            });
        }
        // A tool lies along its edges, within the body's reach: one many times the body's size
        // is sections gone astray (its boolean would run on for minutes over nothing real).
        if tool.body.bbox().diagonal() > 16.0 * b.bbox().diagonal() {
            return Err(KernelError::InvalidResult {
                op: "blend",
                why: "the blend's tool runs far outside the body".into(),
            });
        }
        let (mut tb, mut ts) = (tool.body, tool.src);
        // Cut the extensions at the end faces as for one edge.
        if open {
            for (ce, v, at_start, ext) in [
                (first, start_v, true, extend.0),
                (last, end_v, false, extend.1),
            ] {
                if !ext {
                    continue;
                }
                let out = away(ce, at_start);
                let sides: Vec<usize> = chain
                    .iter()
                    .flat_map(|c| {
                        edge_sides(&b, c.0)
                            .map(|s| [s[0].0, s[1].0])
                            .unwrap_or([usize::MAX; 2])
                    })
                    .collect();
                if let Some((o, n)) = end_cut(&b, v, out, &sides, tool.convex) {
                    let (nb, ns) = trim_tool(&tb, &ts, o, n)?;
                    tb = nb;
                    ts = ns;
                }
            }
        }
        let op = if tool.convex {
            BoolOp::Subtract
        } else {
            BoolOp::Union
        };
        cur = cur.apply(&tb, &ts, op)?;
    }
    // Fills (concave edges' blends, adding material) before cuts: the result is the solid with
    // the fills added, less the cuts (a chamfer along a top edge cuts the top of a fill in the
    // inside corner below it).
    let mut order: Vec<&EdgeBlend> = edges.iter().collect();
    order.sort_by_key(|(e, _, _)| edge_convex(&b, e.0 as usize) == Some(true));
    for (e, kind, swap) in order {
        if in_chain[e.0 as usize] {
            continue;
        }
        let e = e.0 as usize;
        let ed = b.edges[e].clone();
        // How each end meets the other picked edges there.
        let tangent_at = |end: usize| -> V3 {
            let tv = ed.curve.tangent(ed.t[end]).normalize();
            if end == 0 { -tv } else { tv } // away from the edge at this end
        };
        let other_dir = |o: usize, v: usize| -> V3 {
            let oe = &b.edges[o];
            if oe.v[0] == v {
                oe.curve.tangent(oe.t[0]).normalize()
            } else {
                -oe.curve.tangent(oe.t[1]).normalize()
            }
        };
        let mut extend = (true, true);
        // A closed edge smooth at its vertex (a closed spline rim) has no ends: its tool closes
        // on itself.
        if ed.closed() {
            let (t0, t1) = (ed.curve.tangent(ed.t[0]), ed.curve.tangent(ed.t[1]));
            if t0.normalize().dot(&t1.normalize()) > 1.0 - tol::ANGULAR {
                extend = (false, false);
            }
        }
        let mut plans: Vec<(usize, usize, Vec<usize>)> = Vec::new(); // (end, vertex, others)
        for (end, v) in ed.v.iter().enumerate() {
            if ed.closed() {
                continue;
            }
            // The other blended edges here of the same kind (a cut meets cuts, a fill fills): a
            // cut and a fill don't mitre, each ends as at a free end.
            let mine = edge_convex(&b, e);
            let others: Vec<usize> = at_vertex
                .get(v)
                .map(|x| {
                    x.iter()
                        .copied()
                        .filter(|&o| o != e && edge_convex(&b, o) == mine)
                        .collect()
                })
                .unwrap_or_default();
            // A tangent-continuing neighbour: no extension; the tools meet square to the edges.
            if others.len() == 1
                && tangent_at(end).dot(&other_dir(others[0], *v)) > 1.0 - tol::ANGULAR_FINE
            {
                if end == 0 {
                    extend.0 = false;
                } else {
                    extend.1 = false;
                }
                continue;
            }
            plans.push((end, *v, others));
        }
        // An end where the edge runs on smoothly into an edge left as it is: the blend stops
        // square there.
        for (end, v) in ed.v.iter().enumerate() {
            // (Blended neighbours are mitred instead.)
            let mut except = at_vertex.get(v).cloned().unwrap_or_default();
            except.push(e);
            if !ed.closed() && continues_smoothly(&b, *v, tangent_at(end), &except) {
                if end == 0 {
                    extend.0 = false;
                } else {
                    extend.1 = false;
                }
                plans.retain(|x| x.0 != end);
            }
        }
        // A fill ending at a wall tangent to its edge stops there, cut by the wall. (Any piece of
        // the arc may reach the wall at the far piece's end.)
        let mut walls: Vec<(P3, V3)> = Vec::new();
        let mut walled = [false; 2];
        if edge_convex(&b, e) == Some(false) {
            let sides = edge_sides(&b, e)?.map(|s| s.0);
            for &o in &picked {
                if o != e && !same_circle(&ed.curve, &b.edges[o].curve) {
                    continue;
                }
                for (end, at_wall) in walled.iter_mut().enumerate() {
                    let w = tangent_walls(&b, o, end, &sides);
                    if o == e && !w.is_empty() {
                        *at_wall = true;
                        if end == 0 {
                            extend.0 = false;
                        } else {
                            extend.1 = false;
                        }
                        plans.retain(|x| x.0 != end);
                    }
                    walls.extend(w);
                }
            }
        }
        let tool = edge_tool_range(&b, body, e, kind.as_ref(), *swap, (0.0, 1.0), extend)?;
        // The section's contact points must lie on the faces (the blend fits).
        check_fits(&b, e, kind.as_ref())?;
        let (mut tb, mut ts) = (tool.body, tool.src);
        for (end, v, others) in plans {
            let p = b.verts[v].p;
            let out = tangent_at(end);
            match others.len() {
                0 => {}
                1 => {
                    // Miter: the plane through p bisecting the two edges; its normal points to
                    // the other edge's side, which is cut away.
                    let od = other_dir(others[0], v);
                    let n = out + od;
                    if n.norm() < tol::ROUNDOFF {
                        continue;
                    }
                    // Chamfers where the solid is convex round the vertex: each tool, run on
                    // past it, already cuts exactly what its chamfer plane does there (the solid lies
                    // inside its faces' planes): no trim. Elsewhere each keeps its side of the
                    // plane bisecting the corner (an inside corner: the cuts meet in a valley).
                    if matches!(kind(PI / 2.0), SectionKind::Chamfer { .. }) && vertex_convex(&b, v)
                    {
                        continue;
                    }
                    // Rounds with no face in common (two edges of a vertex of four or more,
                    // the edges between them left as they are), of straight edges between
                    // flat faces, where the solid is convex round the vertex: likewise. The
                    // solid there lies inside each edge's two faces, so each tool run on past
                    // the vertex takes off what its round takes off alone, and the two rounds
                    // meet where their surfaces cross. The plane bisecting the edges at the
                    // vertex is not where that is (it is, where they share a face): trimmed
                    // at it, each tool left a flat end. (The tool must run on far enough to
                    // leave the solid: its extension, in `edge_tool_range`.)
                    let flat_sides = |e: usize| {
                        edge_sides(&b, e).ok().filter(|s| {
                            matches!(b.edges[e].curve, Curve::Line { .. })
                                && s.iter()
                                    .all(|x| matches!(b.faces[x.0].surf, Surface::Plane { .. }))
                        })
                    };
                    if let (Some(m), Some(o)) = (flat_sides(e), flat_sides(others[0]))
                        && !m.iter().any(|x| o.iter().any(|y| y.0 == x.0))
                        && vertex_convex(&b, v)
                    {
                        continue;
                    }
                    let (nb, ns) = trim_tool(&tb, &ts, p, n.normalize())?;
                    tb = nb;
                    ts = ns;
                }
                2 if corners && matches!(ed.curve, Curve::Line { .. }) => {
                    // Three fillets: stop square to the edge at the ball centre.
                    if let SectionKind::Circle { r } = kind(PI / 2.0) {
                        radius_at.insert(v, r);
                        if !corner_vertices.contains(&v) {
                            corner_vertices.push(v);
                        }
                        let c = ball_centre(&b, v, r).unwrap_or(p);
                        let along = (c - p).dot(&out);
                        let (nb, ns) = trim_tool(&tb, &ts, p + out * along, out)?;
                        tb = nb;
                        ts = ns;
                    }
                }
                _ => {}
            }
        }
        // A fill ending where chamfers cut. One cut: its plane runs on over the fill's end (the
        // chamfer face carries straight on across the corner). Two cuts (the top edges either
        // side of a filled inside corner): as Onshape, a triangular corner face closes the
        // corner, through the points where the fill's face meets each chamfer on its wall and
        // where the two chamfers' edges cross on the face they share. The fill stops under it,
        // and the cuts don't go below it there (see `corner_planes`).
        if !tool.convex
            && let SectionKind::Chamfer { d1, d2 } = kind(PI / 2.0)
        {
            for v in ed.v.iter() {
                let cuts: Vec<usize> = at_vertex
                    .get(v)
                    .map(|x| {
                        x.iter()
                            .copied()
                            .filter(|&o| o != e && edge_convex(&b, o) == Some(true))
                            .collect()
                    })
                    .unwrap_or_default();
                match cuts.len() {
                    1 => {
                        if let Some((o, n)) = chamfer_plane(&b, cuts[0], *v, d1, d2) {
                            let (nb, ns) = trim_tool(&tb, &ts, o, n)?;
                            tb = nb;
                            ts = ns;
                        }
                    }
                    2 => {
                        if let Some((o, n)) = corner_triangle(&b, e, cuts[0], cuts[1], *v, d1, d2) {
                            let (nb, ns) = trim_tool(&tb, &ts, o, n)?;
                            tb = nb;
                            ts = ns;
                            corner_planes.insert(*v, (o, n));
                        }
                    }
                    _ => {}
                }
            }
        }
        if tool.convex {
            for v in ed.v.iter() {
                if let Some(&(o, n)) = corner_planes.get(v) {
                    let (nb, ns) = trim_tool(&tb, &ts, o, -n)?;
                    tb = nb;
                    ts = ns;
                }
            }
        }
        // Its extensions end at the end faces: flush where a tool removing material would dig
        // into one, and where a tool adding material would stick out of one.
        let [s1, s2] = edge_sides(&b, e)?;
        for (end, v) in ed.v.iter().enumerate() {
            if ed.closed()
                || walled[end]
                || (tool.convex && ((end == 0 && !extend.0) || (end == 1 && !extend.1)))
            {
                continue;
            }
            // Ends meeting other blended edges were mitred above; only free ends here. (Fills
            // too: two fills meeting round a convex corner of the wall between them run on past
            // it to their mitre, as Onshape's do, the corner filled up to the lower of their two
            // faces; cut flush at the wall's plane, the corner was left empty.)
            let mine = edge_convex(&b, e);
            let others = at_vertex.get(v).map_or(0, |x| {
                x.iter()
                    .filter(|&&o| o != e && edge_convex(&b, o) == mine)
                    .count()
            });
            if others > 0 {
                continue;
            }
            // A cut ending where a fill runs (a chamfered top edge over a filled inside corner):
            // its corner, pushed out past its faces for a clean boolean, would bite the fill.
            let fill_here = at_vertex.get(v).is_some_and(|x| {
                x.iter()
                    .any(|&o| o != e && edge_convex(&b, o) == Some(!tool.convex))
            });
            if tool.convex && fill_here {
                for (fi, _) in [s1, s2] {
                    if let Surface::Plane { f: fr } = &b.faces[fi].surf {
                        let nf = fr.x.cross(&fr.y) * if b.faces[fi].sense { 1.0 } else { -1.0 };
                        let (nb, ns) = trim_tool(&tb, &ts, b.verts[*v].p, nf)?;
                        tb = nb;
                        ts = ns;
                    }
                }
            }
            let tv = ed.curve.tangent(ed.t[end]).normalize();
            let out = if end == 0 { -tv } else { tv };
            if let Some((o, n)) = end_cut(&b, *v, out, &[s1.0, s2.0], tool.convex) {
                let (nb, ns) = trim_tool(&tb, &ts, o, n)?;
                tb = nb;
                ts = ns;
            }
        }
        for (o, n) in walls {
            (tb, ts) = trim_tool(&tb, &ts, o, n)?;
        }
        let op = if tool.convex {
            cut_volume += super::mass::body_volume(&tb).abs();
            BoolOp::Subtract
        } else {
            fill_volume += super::mass::body_volume(&tb).abs();
            BoolOp::Union
        };
        cur = cur.apply(&tb, &ts, op)?;
    }
    for v in corner_vertices {
        let r = radius_at[&v];
        if let Some((tool, src)) = corner_tool(
            &b,
            v,
            r,
            Origin::FromVertex {
                body,
                vertex: VertexId(vertex_index(&b, v) as u64),
            },
        )? {
            cut_volume += super::mass::body_volume(&tool).abs();
            cur = cur.apply(&tool, &src, BoolOp::Subtract)?;
        }
    }
    // The tools cut away no more than they hold and fill no more: a result past that went
    // wrong in a boolean (a chamfer of a louvered loft's every edge left a sixth of it). (Before
    // the pieces the blend cuts off are dropped below, which takes their volume too.)
    let (before, after) = (
        super::mass::body_volume(&b),
        super::mass::body_volume(&cur.body),
    );
    let slack = 1e-6 * (before.abs() + cut_volume + fill_volume) + tol::point();
    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
        eprintln!("blend: volume {before} -> {after}; tools cut {cut_volume}, fill {fill_volume}");
    }
    if after < before - cut_volume - slack || after > before + fill_volume + slack {
        return Err(KernelError::InvalidResult {
            op: "blend",
            why: format!(
                "the blend changed the volume by {:.3e}, more than its tools hold ({cut_volume:.3e} cut, {fill_volume:.3e} filled)",
                after - before
            ),
        });
    }
    let cur = cur.with_solids_of_input(b.solids.len())?;
    // A solid must stay a solid (an open result means a tool went wrong).
    if !b.solids.is_empty() && cur.body.solids.is_empty() {
        return Err(KernelError::InvalidResult {
            op: "blend",
            why: "the blend left an open body".into(),
        });
    }
    // Every picked edge must be blended: one still on the result's boundary all along (its
    // tool trimmed away to nothing, or cut clear of it) was left as it was, and the result is
    // not the blend asked for.
    let after = super::classify::Classifier::lazy(&cur.body);
    for &e in &picked {
        let ed = &b.edges[e];
        let left = [0.25, 0.5, 0.75].into_iter().all(|w| {
            let p = ed.curve.point(ed.t[0] + (ed.t[1] - ed.t[0]) * w);
            after.classify(&p, tol::point()) == crate::PointClass::OnBoundary
        });
        if left {
            return Err(KernelError::InvalidResult {
                op: "blend",
                why: format!("the blend left edge {e} as it was"),
            });
        }
    }
    Ok(cur.into_result(k, body))
}

/// The index of a vertex among the vertices the kernel reports (those with edges).
pub(crate) fn vertex_index(b: &Body, v: usize) -> usize {
    let mut used = vec![false; b.verts.len()];
    for e in &b.edges {
        used[e.v[0]] = true;
        used[e.v[1]] = true;
    }
    used[..v].iter().filter(|x| **x).count()
}

fn ball_centre(b: &Body, v: usize, r: f64) -> Option<P3> {
    let p = b.verts[v].p;
    let mut normals: Vec<V3> = Vec::new();
    for f in &b.faces {
        if !f
            .loops
            .iter()
            .flatten()
            .any(|c| b.edges[c.edge].v.contains(&v))
        {
            continue;
        }
        let Surface::Plane { f: fr } = &f.surf else {
            return None;
        };
        let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
        if !normals.iter().any(|m| m.dot(&n) > 1.0 - tol::ANGULAR) {
            normals.push(n);
        }
    }
    if normals.len() != 3 {
        return None;
    }
    let m = nalgebra::Matrix3::from_rows(&[
        normals[0].transpose(),
        normals[1].transpose(),
        normals[2].transpose(),
    ]);
    Some(p + m.try_inverse()? * V3::new(-r, -r, -r))
}

/// Whether faces meeting at an edge with the angle `theta` between them (across the material
/// or the air) form a wedge narrow enough (under 60°) that a little curvature across the edge
/// moves a blend's contacts far from where `r / tan(theta / 2)` puts them.
fn narrow_wedge(theta: f64) -> bool {
    theta < std::f64::consts::FRAC_PI_3
}

/// Refuses a blend whose contact lines would leave the faces. A chamfer may (Onshape's does):
/// its tool, the wedge between the edge and its contact lines, cuts away only what is there,
/// so one wider than a wall is high runs on through the wall and out of the face beyond.
fn check_fits(b: &Body, e: usize, kind: &dyn Fn(f64) -> SectionKind) -> Result<()> {
    fits(b, e, kind, false, &[0.1, 0.3, 0.5, 0.7, 0.9])
}

/// Whether a variable fillet's ball fits the faces at each of its law's stations: at fraction
/// `t` of the edge, the contact lines of radius `r` on the faces.
fn law_fits(b: &Body, law: &FilletLaw) -> Result<()> {
    let e = law.edge.0 as usize;
    // The law's radius at fraction `t`, interpolated between its stations.
    let mut st = law.radii.clone();
    st.sort_by(|a, c| a.0.total_cmp(&c.0));
    let radius = |t: f64| -> f64 {
        match st.iter().position(|s| s.0 >= t) {
            Some(0) | None if st.len() == 1 => st[0].1,
            Some(0) => st[0].1,
            None => st[st.len() - 1].1,
            Some(i) => {
                let (a, c) = (st[i - 1], st[i]);
                let w = if c.0 > a.0 {
                    (t - a.0) / (c.0 - a.0)
                } else {
                    1.0
                };
                a.1 + (c.1 - a.1) * w
            }
        }
    };
    // Near each station, short of the edge's ends (where a face meeting the next at a slant
    // takes the contact off it, and the blends of the edges there meet instead); a law that
    // tapers to nothing has no ball to fit there.
    for &(t, _) in &st {
        let t = t.clamp(0.1, 0.9);
        let r = radius(t);
        if r > 0.0 {
            fits(b, e, &|_| SectionKind::Circle { r }, true, &[t])?;
        }
    }
    Ok(())
}

/// Whether chamfers of `d1` (on the edge's first face, [`edge_sides`]) and `d2` fit the faces at
/// each of `edges`: their contact lines on the faces. An error naming the first that doesn't.
pub(crate) fn chamfers_fit(b: &Body, edges: &[(usize, f64, f64)]) -> Result<()> {
    for &(e, d1, d2) in edges {
        fits(
            b,
            e,
            &|_| SectionKind::Chamfer { d1, d2 },
            true,
            &[0.1, 0.3, 0.5, 0.7, 0.9],
        )?;
    }
    Ok(())
}

/// [`check_fits`]; `strict`, a chamfer too (else it may run on past its faces).
fn fits(
    b: &Body,
    e: usize,
    kind: &dyn Fn(f64) -> SectionKind,
    strict: bool,
    fracs: &[f64],
) -> Result<()> {
    let ed = &b.edges[e];
    let [s1, s2] = edge_sides(b, e)?;
    let tm = ed.mid_t();
    let (n1, w1) = face_dirs(b, s1.0, e, s1.1, tm);
    let (n2, w2) = face_dirs(b, s2.0, e, s2.1, tm);
    let phi = n1.dot(&n2).clamp(-1.0, 1.0).acos();
    let theta = w1.dot(&w2).clamp(-1.0, 1.0).acos();
    let (a1, a2) = match kind(phi) {
        SectionKind::Circle { r }
        | SectionKind::Conic { r, .. }
        | SectionKind::Curvature { r, .. }
        | SectionKind::Thumbweight { r, .. } => (r / (theta / 2.0).tan(), r / (theta / 2.0).tan()),
        SectionKind::Chamfer { d1, d2 } => (d1, d2),
        SectionKind::Asymmetric { r1, r2 } => (r1 / (theta / 2.0).tan(), r2 / (theta / 2.0).tan()),
    };
    // The contact lines must reach the faces somewhere along the edge (a fillet running into a
    // hole beside the edge is the boolean's business, not a misfit).
    let narrow = narrow_wedge(theta);
    let mut fits = [false, false];
    for &frac in fracs {
        let tm = ed.t[0] + (ed.t[1] - ed.t[0]) * frac;
        let p = ed.point(tm);
        // (The faces' directions in from the edge at this point: round a curved edge they turn
        // with it, and the middle's would set a contact near an end off its face.)
        let (w1, w2) = (
            face_dirs(b, s1.0, e, s1.1, tm).1,
            face_dirs(b, s2.0, e, s2.1, tm).1,
        );
        let sides = [(s1, w1, a1), (s2, w2, a2)];
        if sides.iter().any(|&(_, _, a)| !(a > 0.0) || !a.is_finite()) {
            return Err(KernelError::InvalidParameter(
                "The blend's size must be positive".into(),
            ));
        }
        // Each contact point and where it projects onto its face's surface.
        let at = sides.map(|(s, w, a)| {
            let q = p + w * a;
            let surf = &b.faces[s.0].surf;
            let (u, v) = surf.project(&q, None);
            let on = (surf.eval(u, v) - q).norm() <= tol::REL_POINT * (1.0 + a);
            (u, v, on)
        });
        for (side, (s, _, _)) in sides.into_iter().enumerate() {
            let (u, v, on) = at[side];
            if !on || (narrow && !at[1 - side].2) {
                // A face curved across the edge: its contact point isn't on its surface; in a
                // narrow wedge the other's isn't where the faces' angle says either (a wall the
                // other face cuts at a slant, bending away from it). Leave the check to the blend.
                fits[side] = true;
                continue;
            }
            let f = &b.faces[s.0];
            let polys = super::classify::face_polygons(b, f);
            let inside = super::classify::periodic_candidates(&f.surf, u, v, &polys)
                .into_iter()
                .any(|uv| {
                    super::classify::in_face(&polys, &f.surf, uv, 1e-7)
                        != super::classify::InFace::Outside
                });
            if inside {
                fits[side] = true;
            }
        }
    }
    if !(fits[0] && fits[1]) && (strict || !matches!(kind(phi), SectionKind::Chamfer { .. })) {
        return Err(KernelError::TooLarge {
            op: "blend",
            why: "the blend is too large for the faces at the edge".into(),
        });
    }
    Ok(())
}

/// Blends of two edges that share a flat face but no vertex must not overlap on it: the strips
/// they take of it (from each edge into the face, as wide as its contact offset) may not meet.
/// (Edges nearer than the two offsets can blend away from each other: the corners either side
/// of a narrow hole.) Chamfers may: their wedges cut away together, meeting in a ridge.
fn check_overlaps(b: &Body, edges: &[EdgeBlend]) -> Result<()> {
    // Whether a point of the face lies inside the strip edge `e` takes of face `fi` (coedge
    // direction `fwd`), `w` wide: beside the edge, within the strip's width, short of its far
    // side by a hair (strips that only touch don't overlap).
    let in_strip = |e: usize, fi: usize, fwd: bool, w: f64, p: &P3| {
        let ed = &b.edges[e];
        let t = ed.curve.closest(p, ed.t[0], ed.t[1]);
        if t <= ed.t[0].min(ed.t[1]) || t >= ed.t[0].max(ed.t[1]) {
            return false;
        }
        let (n, into) = face_dirs(b, fi, e, fwd, t);
        let v = p - ed.point(t);
        let across = v.dot(&into);
        v.dot(&n).abs() < 1e-6 * (1.0 + w) && across > 1e-7 && across < w - 1e-7
    };
    // Points of the strip: across it at a few widths and on its far side (its contact line,
    // inside the other strip by however little they overlap), along it at a few places.
    let strip_points = |e: usize, fi: usize, fwd: bool, w: f64| -> Vec<P3> {
        let ed = &b.edges[e];
        let mut pts = Vec::new();
        for k in 1..16 {
            let t = ed.t[0] + (ed.t[1] - ed.t[0]) * k as f64 / 16.0;
            let (_, into) = face_dirs(b, fi, e, fwd, t);
            for s in [0.05, 0.25, 0.5, 0.75, 0.95, 1.0] {
                pts.push(ed.point(t) + into * (w * s));
            }
        }
        pts
    };
    // Per edge: (planar face, contact offset on it, coedge direction) for both sides.
    type Side = (usize, f64, bool);
    let mut info: Vec<(usize, [Side; 2])> = Vec::new();
    for (e, kind, _) in edges {
        let e = e.0 as usize;
        let Ok([s1, s2]) = edge_sides(b, e) else {
            continue;
        };
        let tm = b.edges[e].mid_t();
        let (n1, w1) = face_dirs(b, s1.0, e, s1.1, tm);
        let (n2, w2) = face_dirs(b, s2.0, e, s2.1, tm);
        let phi = n1.dot(&n2).clamp(-1.0, 1.0).acos();
        let theta = w1.dot(&w2).clamp(-1.0, 1.0).acos();
        let (a1, a2) = match kind(phi) {
            SectionKind::Circle { r }
            | SectionKind::Conic { r, .. }
            | SectionKind::Curvature { r, .. }
            | SectionKind::Thumbweight { r, .. } => {
                (r / (theta / 2.0).tan(), r / (theta / 2.0).tan())
            }
            SectionKind::Chamfer { .. } => continue,
            SectionKind::Asymmetric { r1, r2 } => {
                (r1 / (theta / 2.0).tan(), r2 / (theta / 2.0).tan())
            }
        };
        // Those offsets hold where both faces are flat across the edge. In a narrow wedge, a
        // face curved across it (a rounded wall a plane cuts at a slant) moves the contacts a
        // long way, so the other face's strip is as wide as the blend makes it: leave it to the
        // blend.
        let (a1, a2) = if narrow_wedge(theta) {
            let p = b.edges[e].point(tm);
            let flat = |s: usize, w: V3, a: f64| {
                let f = &b.faces[s];
                let q = p + w * a;
                let (u, v) = f.surf.project(&q, None);
                (f.surf.eval(u, v) - q).norm() <= tol::REL_POINT * (1.0 + a)
            };
            let (flat1, flat2) = (flat(s1.0, w1, a1), flat(s2.0, w2, a2));
            (
                if flat2 { a1 } else { f64::NAN },
                if flat1 { a2 } else { f64::NAN },
            )
        } else {
            (a1, a2)
        };
        info.push((e, [(s1.0, a1, s1.1), (s2.0, a2, s2.1)]));
    }
    for i in 0..info.len() {
        for j in i + 1..info.len() {
            let (ei, si) = info[i];
            let (ej, sj) = info[j];
            let (a, c) = (&b.edges[ei], &b.edges[ej]);
            if a.v.iter().any(|v| c.v.contains(v)) {
                continue;
            }
            for &(fi, ai, fwd_i) in &si {
                for &(fj, aj, fwd_j) in &sj {
                    if fi != fj
                        || !matches!(b.faces[fi].surf, Surface::Plane { .. })
                        || !(ai + aj).is_finite()
                    {
                        continue;
                    }
                    let mut d = f64::INFINITY;
                    for k in 0..=16 {
                        let p = a.point(a.t[0] + (a.t[1] - a.t[0]) * k as f64 / 16.0);
                        let t = c.curve.closest(&p, c.t[0], c.t[1]);
                        d = d.min((c.point(t) - p).norm());
                    }
                    if d < ai + aj - 1e-7
                        && (strip_points(ei, fi, fwd_i, ai)
                            .iter()
                            .any(|p| in_strip(ej, fj, fwd_j, aj, p))
                            || strip_points(ej, fj, fwd_j, aj)
                                .iter()
                                .any(|p| in_strip(ei, fi, fwd_i, ai, p)))
                    {
                        if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                            eprintln!(
                                "blend: edges {ei} and {ej} overlap on face {fi}: {d} apart, setbacks {ai} + {aj}"
                            );
                        }
                        return Err(KernelError::TooLarge { op: "blend", why: "the blends of two edges overlap: the size is too large for the face between them".into() });
                    }
                }
            }
        }
    }
    Ok(())
}

/// The kernel's fillet: every edge with its tangent chain (only the edges without
/// propagation).
/// Joins edges split for nothing ([`super::unify::merge_edges`]) and sizes the joined edges'
/// tolerances to their p-curves' true gaps (a joined edge's p-curves are the pieces' joined,
/// off it by as much as the pieces were off theirs).
fn merge_edges(b: &mut Body) {
    super::unify::merge_edges(b);
    b.fit_tolerances_searched(1e-4 * (1.0 + b.bbox().diagonal()));
}

/// The first defect of a local blend's result `out` of `input`: by the full check
/// ([`CheckLevel::Full`](super::topo::CheckLevel::Full)), or by the fast one where the input
/// itself doesn't pass the full one (its own defects carry over into the result).
fn local_problem(input: &Body, out: &Body) -> Option<String> {
    use super::topo::CheckLevel;
    // The full check on the faces the blend changed (the others are the input's, as they were),
    // the fast one everywhere; the input checked only when the result fails (its check computes
    // its volumes too). (None again for a result the local blend passed by the full check on
    // all its faces.)
    if super::fillet::fully_checked(out) {
        return None;
    }
    let full = out
        .check_changed(&changed_faces(input, out))
        .into_iter()
        .next()?;
    if input.check_with(CheckLevel::Full).is_empty() {
        return Some(full);
    }
    out.check_with(CheckLevel::Fast).into_iter().next()
}

/// Which faces of `out` aren't faces of `input` as they were: same surface, sense, loops,
/// vertices, edge ends and p-curves (bit for bit: a local operation copies the faces it leaves).
fn changed_faces(input: &Body, out: &Body) -> Vec<bool> {
    use std::hash::{Hash, Hasher};
    let print = |b: &Body, fi: usize| -> u64 {
        let f = &b.faces[fi];
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let mut put = |p: &P3| p.coords.iter().for_each(|x| x.to_bits().hash(&mut h));
        put(&f.surf.eval(0.31, 0.67));
        put(&f.surf.eval(-0.43, 1.29));
        let mut h2 = std::collections::hash_map::DefaultHasher::new();
        f.sense.hash(&mut h2);
        for l in &f.loops {
            l.len().hash(&mut h2);
            for c in l {
                let e = &b.edges[c.edge];
                let (t0, t1) = super::topo::co_range(e, c.fwd);
                let tm = 0.5 * (t0 + t1);
                for p in [b.verts[b.co_start(c)].p, e.point(tm)] {
                    p.coords.iter().for_each(|x| x.to_bits().hash(&mut h2));
                }
                for t in [t0, tm] {
                    let q = c.pc.point(t);
                    [q.x, q.y].iter().for_each(|x| x.to_bits().hash(&mut h2));
                }
                e.degenerate.hash(&mut h2);
            }
        }
        h.finish() ^ h2.finish().rotate_left(17)
    };
    let before: std::collections::HashSet<u64> =
        (0..input.faces.len()).map(|fi| print(input, fi)).collect();
    (0..out.faces.len())
        .map(|fi| !before.contains(&print(out, fi)))
        .collect()
}

/// Flat faces two of `edges` bound on opposite sides, parallel lines exactly two radii `r`
/// apart (the fillets on them meet across the face and consume it whole: a full round), when
/// two such faces meet: the width of one. A single full round builds as any fillet; rounds
/// meeting square at a corner between the same walls by [`full_round_corners`], others not.
fn consumed_face(b: &Body, edges: &[EdgeId], r: f64) -> Option<f64> {
    let consumed: Vec<(usize, f64)> = (0..b.faces.len())
        .filter_map(|f| consumed_width(b, f, edges, r).map(|w| (f, w)))
        .collect();
    let edges_of =
        |f: usize| -> Vec<usize> { b.faces[f].loops.iter().flatten().map(|c| c.edge).collect() };
    for (i, &(f, w)) in consumed.iter().enumerate() {
        let mine = edges_of(f);
        if consumed[i + 1..]
            .iter()
            .any(|&(g, _)| edges_of(g).iter().any(|e| mine.contains(e)))
        {
            return Some(w);
        }
    }
    None
}

/// The width of face `f` when it is flat and two of `edges` bound it on opposite sides exactly
/// two radii `r` apart.
fn consumed_width(b: &Body, f: usize, edges: &[EdgeId], r: f64) -> Option<f64> {
    let close = tol::point().max(tol::REL_POINT * r);
    let line = |e: usize| -> Option<(P3, V3)> {
        let ed = &b.edges[e];
        let Curve::Line { .. } = ed.curve else {
            return None;
        };
        let (p, q) = (ed.point(ed.t[0]), ed.point(ed.t[1]));
        let d = q - p;
        (d.norm() > tol::point()).then(|| (p, d / d.norm()))
    };
    let face = &b.faces[f];
    if !matches!(face.surf, Surface::Plane { .. }) {
        return None;
    }
    let on: Vec<(P3, V3)> = face
        .loops
        .iter()
        .flatten()
        .filter(|c| edges.contains(&EdgeId(c.edge as u64)))
        .filter_map(|c| line(c.edge))
        .collect();
    for (i, (p, d)) in on.iter().enumerate() {
        for (q, d2) in &on[i + 1..] {
            if d.cross(d2).norm() > tol::ANGULAR_POINT {
                continue;
            }
            let w = q - p;
            let width = (w - d * w.dot(d)).norm();
            if (width - 2.0 * r).abs() <= close {
                return Some(width);
            }
        }
    }
    None
}

/// A flat face a full round consumes whole: two picked straight edges along it, parallel and
/// exactly two radii apart, between flat walls square to it that face away from each other,
/// and two straight ends square to them closing it.
struct RoundFace {
    /// The face.
    face: usize,
    /// The picked edges along it.
    sides: [usize; 2],
    /// The walls: the faces across `sides`.
    walls: [usize; 2],
    /// Its outward normal.
    n: V3,
    /// The unit direction of the round's axis.
    d: V3,
    /// A point on the axis: halfway between the walls, a radius under the face.
    c: P3,
    /// Where its two ends lie along `d` from `c`, the lower first.
    span: [f64; 2],
    /// The edges ending it there.
    ends: [usize; 2],
}

/// Whether point `p` (on face `f`'s surface) lies on the face.
pub(super) fn on_face(b: &Body, f: usize, p: &P3) -> bool {
    let face = &b.faces[f];
    let polys = super::classify::face_polygons(b, face);
    let (u, v) = face.surf.project(p, None);
    super::classify::periodic_candidates(&face.surf, u, v, &polys)
        .into_iter()
        .any(|uv| {
            super::classify::in_face(&polys, &face.surf, uv, 1e-7)
                != super::classify::InFace::Outside
        })
}

/// Face `f` as a [`RoundFace`] of the `picked` edges' fillets of radius `r`, when it is one
/// (and its walls reach a radius under it all along, so the round cuts nothing beyond them).
fn round_face(b: &Body, f: usize, picked: &[usize], r: f64) -> Option<RoundFace> {
    let close = tol::point().max(tol::REL_POINT * r);
    let (_, n) = face_plane(b, f)?;
    let [lp] = &b.faces[f].loops[..] else {
        return None;
    };
    if lp.len() != 4 {
        return None;
    }
    let line = |e: usize| -> Option<(P3, V3)> {
        let ed = &b.edges[e];
        let Curve::Line { .. } = ed.curve else {
            return None;
        };
        let (p, q) = (ed.point(ed.t[0]), ed.point(ed.t[1]));
        let d = q - p;
        (d.norm() > tol::point()).then(|| (p, d / d.norm()))
    };
    // The picked pair of opposite edges two radii apart (one pair only: a square face of
    // side 2r with all four edges picked has no direction).
    let pairs: Vec<(usize, usize, P3, V3, P3)> = [(0, 2), (1, 3)]
        .into_iter()
        .filter_map(|(i, j)| {
            let (a, c) = (lp[i].edge, lp[j].edge);
            if !picked.contains(&a) || !picked.contains(&c) {
                return None;
            }
            let ((p, d), (q, d2)) = (line(a)?, line(c)?);
            let w = q - p;
            let across = w - d * w.dot(&d);
            (d.cross(&d2).norm() <= tol::ANGULAR_POINT && (across.norm() - 2.0 * r).abs() <= close)
                .then_some((i, j, p, d, p + across * 0.5))
        })
        .collect();
    let [(i, j, _, d, mid)] = pairs[..] else {
        return None;
    };
    let sides = [lp[i].edge, lp[j].edge];
    let ends = [lp[(i + 1) % 4].edge, lp[(j + 1) % 4].edge];
    // The walls: flat, facing away from each other, square to the face and the axis.
    let wall = |e: usize| -> Option<(usize, V3)> {
        let [s1, s2] = edge_sides(b, e).ok()?;
        let g = if s1.0 == f { s2.0 } else { s1.0 };
        let (_, m) = face_plane(b, g)?;
        (m.dot(&n).abs() < tol::ANGULAR && m.dot(&d).abs() < tol::ANGULAR).then_some((g, m))
    };
    let ((w0, m0), (w1, m1)) = (wall(sides[0])?, wall(sides[1])?);
    let c = mid - n * r;
    let (p0, p1) = (
        b.edges[sides[0]].point(b.edges[sides[0]].t[0]),
        b.edges[sides[1]].point(b.edges[sides[1]].t[0]),
    );
    if w0 == w1
        || m0.dot(&m1) > -1.0 + tol::ANGULAR
        || m0.dot(&(p0 - c)) <= 0.0
        || m1.dot(&(p1 - c)) <= 0.0
    {
        return None;
    }
    // The ends square to the axis: both vertices of each the same distance along it.
    let mut at = [0.0; 2];
    for (k, &e) in ends.iter().enumerate() {
        let ed = &b.edges[e];
        let (a, z) = (
            (b.verts[ed.v[0]].p - c).dot(&d),
            (b.verts[ed.v[1]].p - c).dot(&d),
        );
        if (a - z).abs() > close || line(e).is_none() {
            return None;
        }
        at[k] = a;
    }
    let (span, ends) = if at[0] <= at[1] {
        ([at[0], at[1]], ends)
    } else {
        ([at[1], at[0]], [ends[1], ends[0]])
    };
    if span[1] - span[0] <= close {
        return None;
    }
    // The walls reach a radius under the face all along it (the round's tangent lines lie on
    // them).
    for (w, m) in [(w0, m0), (w1, m1)] {
        for k in 0..=4 {
            let s = span[0] + (span[1] - span[0]) * (0.01 + 0.98 * k as f64 / 4.0);
            for h in [0.0, 0.5 * r] {
                if !on_face(b, w, &(c + d * s + m * r + n * h)) {
                    return None;
                }
            }
        }
    }
    Some(RoundFace {
        face: f,
        sides,
        walls: [w0, w1],
        n,
        d,
        c,
        span,
        ends,
    })
}

/// The section of a full round's tool in its plane (x across between the walls, y up out of
/// the face, the axis at the origin): the strip between the walls from the axis to half a
/// radius above the face, less the half disc of the round (curve source 1).
fn round_section(plane: Plane, r: f64) -> Result<Vec<MergedFace>> {
    let top = r * 1.5 + 1e-3;
    let p2 = |a: f64, c: f64| nalgebra::Point2::new(a, c);
    let l = |a, c| Curve2::Line {
        a,
        b: c,
        source: None,
    };
    let region = Region {
        outer: Loop {
            curves: vec![
                Curve2::Arc {
                    center: p2(0.0, 0.0),
                    radius: r,
                    start_angle: 0.0,
                    sweep: PI,
                    source: Some(1),
                },
                l(p2(-r, 0.0), p2(-r, top)),
                l(p2(-r, top), p2(r, top)),
                l(p2(r, top), p2(r, 0.0)),
            ],
        },
        holes: vec![],
        source: None,
    };
    super::profile::merge_regions(&super::profile::regions(&Profile::new(
        plane,
        vec![region],
    ))?)
}

/// The faces' sources of a full round's tool: the round's surface (swept by curve 1) `src`,
/// the rest none (they lie on the walls, past the face, or inside where tools meet).
fn round_src(built: &super::build::Built, src: &FaceSrc) -> Vec<Vec<FaceSrc>> {
    let mut out = vec![Vec::new(); built.body.faces.len()];
    for (f, o) in &built.origins {
        if let Origin::ProfileCurve { curve: 1, .. } = o {
            out[*f].push(src.clone());
        }
    }
    out
}

/// The tool of full round `rf` between `range` along its axis: its section swept straight.
fn round_prism(
    rf: &RoundFace,
    r: f64,
    range: [f64; 2],
    src: FaceSrc,
) -> Result<(Body, Vec<Vec<FaceSrc>>)> {
    // x = n × d across, so y = d × x is the face's normal.
    let x = rf.n.cross(&rf.d);
    let plane = Plane {
        origin: rf.c,
        x_dir: nalgebra::Unit::new_normalize(x),
        normal: nalgebra::Unit::new_normalize(rf.d),
    };
    let mf = round_section(plane, r)?;
    let built = sweep::sweep_full(
        &mf,
        &[],
        &Prism { plane, dir: rf.d },
        range[0],
        range[1],
        false,
        true,
    )?;
    let src = round_src(&built, &src);
    Ok((built.body, src))
}

/// The tool of the corner where a full round (face normal `n`, running `out` into the corner)
/// meets another turning down square to it, about the ball centre `centre`: the round's
/// section turned a quarter about the line through the centre across the walls, so the ball's
/// quarter sphere joins the two half cylinders.
fn round_corner(
    centre: P3,
    n: V3,
    out: V3,
    r: f64,
    src: FaceSrc,
) -> Result<(Body, Vec<Vec<FaceSrc>>)> {
    // The section plane holds the axis (z = n × out) and the start direction n: x = n
    // (radial, the section's y above), plane y = z (the section's x across).
    let z = n.cross(&out);
    let plane = Plane {
        origin: centre,
        x_dir: nalgebra::Unit::new_normalize(n),
        normal: nalgebra::Unit::new_normalize(-out),
    };
    // The same section as the straight tools', in (radial, across) coordinates: the strip
    // from the axis out to `top`, less the half disc (from (0, −r) round through (r, 0)).
    let top = r * 1.5 + 1e-3;
    let p2 = |a: f64, c: f64| nalgebra::Point2::new(a, c);
    let l = |a, c| Curve2::Line {
        a,
        b: c,
        source: None,
    };
    let region = Region {
        outer: Loop {
            curves: vec![
                Curve2::Arc {
                    center: p2(0.0, 0.0),
                    radius: r,
                    start_angle: -PI / 2.0,
                    sweep: PI,
                    source: Some(1),
                },
                l(p2(0.0, r), p2(top, r)),
                l(p2(top, r), p2(top, -r)),
                l(p2(top, -r), p2(0.0, -r)),
            ],
        },
        holes: vec![],
        source: None,
    };
    let mf = super::profile::merge_regions(&super::profile::regions(&Profile::new(
        plane,
        vec![region],
    ))?)?;
    let kind = Revolve {
        plane,
        f: Frame {
            o: centre,
            x: n,
            y: out,
            z,
        },
    };
    let built = sweep::sweep_full(&mf, &[], &kind, 0.0, PI / 2.0, false, true)?;
    let src = round_src(&built, &src);
    Ok((built.body, src))
}

/// Fillets making full rounds that meet at corners (two flat faces each consumed by the
/// fillets of its two long edges, joined at a picked edge square to both, between the same
/// walls): as the rolling ball, each face becomes a half cylinder and each corner the ball's
/// quarter sphere. The rounds and corners are cut by exact tools (the round's section swept
/// along its axis, stopped at the corner's ball centre; turned a quarter about the ball at the
/// corner), then the other picked edges are filleted on the result as usual (an edge where a
/// round ran into a wall is now the half circle there). `None` when no rounds meet so (or not
/// in a way these tools build).
fn full_round_corners(
    k: &mut NativeKernel,
    body: BodyId,
    all: &[EdgeId],
    spec: &FilletSpec,
    r: f64,
) -> Result<Option<OpResult>> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let picked: Vec<usize> = all
        .iter()
        .map(|e| e.0 as usize)
        .filter(|&e| e < b.edges.len())
        .collect();
    let rounds: Vec<RoundFace> = (0..b.faces.len())
        .filter_map(|f| round_face(&b, f, &picked, r))
        .collect();
    let close = tol::point().max(tol::REL_POINT * r);
    // Each round's tool's range along its axis, and the corners: (round, its end, the edge
    // there, the ball centre).
    let mut ranges: Vec<[f64; 2]> = Vec::new();
    let mut corners: Vec<(usize, usize, usize, P3)> = Vec::new();
    for (i, rf) in rounds.iter().enumerate() {
        let mut range = rf.span;
        for end in 0..2 {
            let e = rf.ends[end];
            let sign = if end == 0 { -1.0 } else { 1.0 };
            let out = rf.d * sign;
            let Ok([s1, s2]) = edge_sides(&b, e) else {
                return Ok(None);
            };
            let g = if s1.0 == rf.face { s2.0 } else { s1.0 };
            match rounds.iter().find(|o| o.face == g) {
                // Another round across a picked end edge: a corner, the other turning down
                // square to this one between the same walls; both stop at the ball centre.
                Some(o) if picked.contains(&e) => {
                    let same_walls = o.walls.iter().all(|w| rf.walls.contains(w));
                    if !same_walls
                        || o.n.dot(&out) < 1.0 - tol::ANGULAR
                        || rf.n.dot(&o.d).abs() < 1.0 - tol::ANGULAR
                    {
                        return Ok(None);
                    }
                    range[end] = rf.span[end] - sign * r;
                    let centre = rf.c + rf.d * range[end];
                    let off = centre - o.c;
                    if (off - o.d * off.dot(&o.d)).norm() > close {
                        return Ok(None);
                    }
                    if !corners.iter().any(|x| x.2 == e) {
                        corners.push((i, end, e, centre));
                    }
                }
                // Rounds crossing at an edge left sharp: not built.
                Some(_) => return Ok(None),
                // A free end at a flat face square to the axis: one the round runs out of
                // (convex) is passed by half a radius; at a wall it runs into (concave) the
                // tool stops flush.
                None => {
                    let Some((_, m)) = face_plane(&b, g) else {
                        return Ok(None);
                    };
                    if m.dot(&out).abs() < 1.0 - tol::ANGULAR {
                        return Ok(None);
                    }
                    if m.dot(&out) > 0.0 {
                        range[end] += sign * 0.5 * r;
                    }
                }
            }
        }
        ranges.push(range);
    }
    if corners.is_empty() {
        return Ok(None);
    }
    // The rounds' and corners' tools (each corner's tool meets its rounds' flush on their
    // ends), subtracted in as few booleans as keep the tools of one boolean apart: each tool
    // joins the first batch none of whose tools' boxes it comes near.
    let mut tools: Vec<(Body, Vec<Vec<FaceSrc>>)> = Vec::new();
    for (rf, range) in rounds.iter().zip(&ranges) {
        tools.push(round_prism(rf, r, *range, FaceSrc::Input(rf.face))?);
    }
    for &(i, end, e, centre) in &corners {
        let rf = &rounds[i];
        let out = if end == 0 { -rf.d } else { rf.d };
        tools.push(round_corner(
            centre,
            rf.n,
            out,
            r,
            FaceSrc::New(Origin::FromEdge {
                body,
                edge: EdgeId(e as u64),
            }),
        )?);
    }
    let gap = r * 0.1 + close;
    let mut batches: Vec<(Vec<super::math::Bbox>, Body, Vec<Vec<FaceSrc>>)> = Vec::new();
    for (tool, src) in tools {
        let bb = tool.bbox().grow(gap);
        match batches
            .iter_mut()
            .find(|(boxes, _, _)| boxes.iter().all(|x| !x.overlaps(&bb)))
        {
            Some((boxes, body, s)) => {
                boxes.push(bb);
                body.append(&tool);
                s.extend(src);
            }
            None => batches.push((vec![bb], tool, src)),
        }
    }
    let mut cur = Tracked::of((*b).clone());
    for (_, tool, src) in &batches {
        cur = cur.apply(tool, src, BoolOp::Subtract)?;
    }
    if cur.body.solids.len() != b.solids.len() {
        return Err(KernelError::InvalidResult {
            op: "fillet",
            why: "the full rounds split the solid".into(),
        });
    }
    let mid = cur.into_result(k, body);
    // The other picked edges, on the result: the edges between the faces continuing theirs,
    // within a radius of where they were.
    let consumed: Vec<usize> = rounds
        .iter()
        .flat_map(|rf| rf.sides)
        .chain(corners.iter().map(|x| x.2))
        .collect();
    let rest: Vec<usize> = picked
        .iter()
        .copied()
        .filter(|e| !consumed.contains(e))
        .collect();
    if rest.is_empty() {
        return Ok(Some(mid));
    }
    fillet_rest(k, body, &b, mid, &rest, spec, r, false).map(Some)
}

/// The picked edges `rest` of `b` (body `body`) filleted on `mid`, the result of a first stage
/// (which is released): the edges between the faces continuing theirs, within a radius of where
/// they were, along their tangent chains where `propagate`; the history back to the input.
#[allow(clippy::too_many_arguments)]
fn fillet_rest(
    k: &mut NativeKernel,
    body: BodyId,
    b: &Body,
    mid: OpResult,
    rest: &[usize],
    spec: &FilletSpec,
    r: f64,
    propagate: bool,
) -> Result<OpResult> {
    let close = tol::point().max(tol::REL_POINT * r);
    let mid_id = mid.bodies[0];
    let out = std::sync::Arc::clone(k.get(mid_id)?);
    let ef = out.edge_faces();
    let continues = |g: usize, f: usize| {
        mid.history
            .modified
            .iter()
            .any(|(x, i)| x.0 as usize == g && i.face.0 as usize == f)
    };
    // (new edge, the picked edge it continues)
    let mut back: Vec<(usize, usize)> = Vec::new();
    for &e in rest {
        let ed = &b.edges[e];
        let Ok([s1, s2]) = edge_sides(b, e) else {
            continue;
        };
        let (f1, f2) = (s1.0, s2.0);
        let found: Vec<usize> = (0..out.edges.len())
            .filter(|&x| {
                let [g1, g2] = ef[x][..] else { return false };
                let between = (continues(g1, f1) && continues(g2, f2))
                    || (continues(g1, f2) && continues(g2, f1));
                let oe = &out.edges[x];
                let p = oe.point(oe.mid_t());
                between
                    && !oe.degenerate
                    && (ed.point(ed.curve.closest(&p, ed.t[0], ed.t[1])) - p).norm() <= r + close
            })
            .collect();
        if found.is_empty() {
            k.release(mid_id);
            return Err(KernelError::InvalidResult {
                op: "fillet",
                why: format!("edge {e} is gone after the first stage"),
            });
        }
        back.extend(found.into_iter().map(|x| (x, e)));
    }
    let mapped: Vec<EdgeId> = back.iter().map(|&(x, _)| EdgeId(x as u64)).collect();
    let res = fillet(k, mid_id, &mapped, &FilletSpec { propagate, ..*spec });
    k.release(mid_id);
    let res = res?;
    // The history back to the input: through the first stage's faces, and the fillets' faces
    // from the picked edges they continue.
    let mut history = History::default();
    for (f, i) in &res.history.modified {
        for (g, x) in &mid.history.modified {
            if *g == i.face {
                history.modified.push((*f, *x));
            }
        }
        for (g, o) in &mid.history.generated {
            if *g == i.face {
                history.generated.push((*f, *o));
            }
        }
    }
    let from_edge = |x: usize| Origin::FromEdge {
        body,
        edge: EdgeId(
            back.iter()
                .find(|(m, _)| *m == x)
                .map_or(rest[0], |(_, e)| *e) as u64,
        ),
    };
    for (f, o) in &res.history.generated {
        let o = match o {
            Origin::FromEdge { edge, .. } => from_edge(edge.0 as usize),
            // A corner patch: from the edge whose fillet ends there.
            Origin::FromVertex { vertex, .. } => {
                let at = back.iter().find(|(m, _)| {
                    out.edges[*m]
                        .v
                        .iter()
                        .any(|&v| vertex_index(&out, v) == vertex.0 as usize)
                });
                from_edge(at.map_or(back[0].0, |(m, _)| *m))
            }
            o => *o,
        };
        history.generated.push((*f, o));
    }
    for i in 0..b.faces.len() {
        if !history.modified.iter().any(|(_, x)| x.face.0 as usize == i) {
            history.deleted.push(InputFace {
                body,
                face: FaceId(i as u64),
            });
        }
    }
    Ok(OpResult {
        bodies: res.bodies,
        history,
    })
}

/// Corners where one concave picked edge meets two convex ones, every edge at the vertex picked
/// (an L's inner corner with its top rim and its concave edge filleted alike): the concave edges
/// there first, then the rest, which run on tangentially round each concave fillet's end arc
/// (after springrep's order): every face exact, where filleted at once the corner is a patch.
fn concave_first(
    k: &mut NativeKernel,
    body: BodyId,
    all: &[EdgeId],
    spec: &FilletSpec,
    r: f64,
) -> Result<Option<OpResult>> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let picked: Vec<usize> = all
        .iter()
        .map(|e| e.0 as usize)
        .filter(|&e| e < b.edges.len())
        .collect();
    let convex: Vec<Option<bool>> = picked
        .iter()
        .map(|&e| super::fillet::edge_convexity(&b, e))
        .collect();
    let mut first: Vec<usize> = Vec::new();
    for v in 0..b.verts.len() {
        let degree = b
            .edges
            .iter()
            .filter(|ed| !ed.degenerate && ed.v.contains(&v))
            .count();
        let at: Vec<usize> = (0..picked.len())
            .filter(|&i| b.edges[picked[i]].v.contains(&v))
            .collect();
        if at.len() != 3 || degree != 3 {
            continue;
        }
        let concave: Vec<usize> = at
            .iter()
            .copied()
            .filter(|&i| convex[i] == Some(false))
            .collect();
        let convex_n = at.iter().filter(|&&i| convex[i] == Some(true)).count();
        if let ([i], 2) = (&concave[..], convex_n)
            && !first.contains(&picked[*i])
        {
            first.push(picked[*i]);
        }
    }
    if first.is_empty() {
        return Ok(None);
    }
    let ids: Vec<EdgeId> = first.iter().map(|&e| EdgeId(e as u64)).collect();
    let mid = fillet(
        k,
        body,
        &ids,
        &FilletSpec {
            propagate: false,
            ..*spec
        },
    )?;
    if mid.bodies.len() != 1 {
        for &x in &mid.bodies {
            k.release(x);
        }
        return Ok(None);
    }
    let rest: Vec<usize> = picked
        .iter()
        .copied()
        .filter(|e| !first.contains(e))
        .collect();
    if rest.is_empty() {
        return Ok(Some(mid));
    }
    fillet_rest(k, body, &b, mid, &rest, spec, r, true).map(Some)
}

pub fn fillet(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    spec: &FilletSpec,
) -> Result<OpResult> {
    let r = fillet_together(k, body, edges, spec);
    if r.is_err()
        && super::tol::rules().parasolid()
        && let Some(apart) = fillet_apart(k, body, edges, spec)
    {
        return Ok(apart);
    }
    r
}

/// Fillets of convex edges too large for the face between them, as Parasolid makes them: each
/// edge's fillet runs on past the other's and the two cut one another (a 0.5 mm wall's two
/// edges rounded 0.3 meet in a ridge). What every edge's own fillet leaves, intersected; `None`
/// where that isn't the answer (edges that share a vertex, a concave edge) or a step fails.
fn fillet_apart(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    spec: &FilletSpec,
) -> Option<OpResult> {
    let b = std::sync::Arc::clone(k.get(body).ok()?);
    let mut groups: Vec<Vec<EdgeId>> = Vec::new();
    for e in real_edges(&b, edges).ok()? {
        if groups.iter().flatten().any(|g| *g == e) {
            continue;
        }
        groups.push(if spec.propagate {
            k.tangent_chain(body, e).ok()?
        } else {
            vec![e]
        });
    }
    if groups.len() < 2 {
        return None;
    }
    let ends =
        |g: &[EdgeId]| -> Vec<usize> { g.iter().flat_map(|e| b.edges[e.0 as usize].v).collect() };
    for (i, g) in groups.iter().enumerate() {
        if !g
            .iter()
            .all(|e| edge_convex(&b, e.0 as usize) == Some(true))
        {
            return None;
        }
        let mine = ends(g);
        if groups[i + 1..]
            .iter()
            .any(|o| ends(o).iter().any(|v| mine.contains(v)))
        {
            return None;
        }
    }
    let mut parts: Vec<OpResult> = Vec::new();
    let release = |k: &mut NativeKernel, parts: &[OpResult]| {
        for p in parts {
            for id in &p.bodies {
                k.release(*id);
            }
        }
    };
    for g in &groups {
        match fillet_together(k, body, g, spec) {
            Ok(p) if p.bodies.len() == 1 => parts.push(p),
            _ => {
                release(k, &parts);
                return None;
            }
        }
    }
    let ids: Vec<BodyId> = parts.iter().map(|p| p.bodies[0]).collect();
    let cut = k.boolean(BoolOp::Intersect, ids[0], &ids[1..]);
    release(k, &parts);
    let cut = cut.ok().filter(|c| c.bodies.len() == 1)?;
    // The result's faces by what they were in `body`, through the fillet each came from.
    let mut history = History::default();
    for (face, from) in cut.history.modified {
        let Some(part) = parts.iter().find(|p| p.bodies[0] == from.body) else {
            continue;
        };
        if let Some((_, input)) = part.history.modified.iter().find(|(f, _)| *f == from.face) {
            history.modified.push((face, *input));
        } else if let Some((_, origin)) =
            part.history.generated.iter().find(|(f, _)| *f == from.face)
        {
            history.generated.push((face, *origin));
        }
    }
    history.generated.extend(cut.history.generated);
    for f in 0..b.faces.len() {
        let input = InputFace {
            body,
            face: FaceId(f as u64),
        };
        if !history.modified.iter().any(|(_, i)| *i == input) {
            history.deleted.push(input);
        }
    }
    Some(OpResult {
        bodies: cut.bodies,
        history,
    })
}

fn fillet_together(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    spec: &FilletSpec,
) -> Result<OpResult> {
    let (FilletSize::Radius(r) | FilletSize::Width(r) | FilletSize::Setback(r)) = spec.size;
    if !(r > 0.0) {
        return Err(KernelError::InvalidParameter(
            "The fillet's size must be positive".into(),
        ));
    }
    let edges = &real_edges(k.get(body)?, edges)?[..];
    let mut all: Vec<EdgeId> = Vec::new();
    let mut local_error: Option<KernelError> = None;
    for &e in edges {
        let chain = if spec.propagate {
            k.tangent_chain(body, e)?
        } else {
            vec![e]
        };
        for c in chain {
            if !all.contains(&c) {
                all.push(c);
            }
        }
    }
    // Section profiles other than circular: straight edges between flat faces, and rims (a
    // circle between faces about its axis, a plane square to it or a surface of revolution
    // about it), whose section is the same all round and whose tool is that section revolved.
    if !matches!(spec.profile, FilletProfile::Circular) {
        let b = k.get(body)?;
        for e in &all {
            let ed = &b.edges[e.0 as usize];
            let [s1, s2] = edge_sides(b, e.0 as usize)?;
            let flat = matches!(b.faces[s1.0].surf, Surface::Plane { .. })
                && matches!(b.faces[s2.0].surf, Surface::Plane { .. });
            let rim = match &ed.curve {
                Curve::Circle { c, x, y, .. } => {
                    let axis = x.cross(y).normalize();
                    let about = |s: &Surface| match s {
                        Surface::Plane { f } => f.x.cross(&f.y).cross(&axis).norm() < tol::ANGULAR,
                        _ => s.axis().is_some_and(|(o, z)| {
                            z.cross(&axis).norm() < tol::ANGULAR
                                && (o - c).cross(&axis).norm() < 1e-7
                        }),
                    };
                    about(&b.faces[s1.0].surf) && about(&b.faces[s2.0].surf)
                }
                _ => false,
            };
            if !(matches!(ed.curve, Curve::Line { .. }) && flat) && !rim {
                return Err(KernelError::InvalidParameter("Conic, curvature and asymmetric fillets work on straight edges between flat faces".into()));
            }
        }
    }
    // A circular section of constant radius: by local trimming (no boolean) where that applies.
    // A width: the radius whose contacts lie that far apart, on each edge whose faces meet at
    // one angle (normals φ apart: r = w / (2 sin(φ/2))).
    let b = std::sync::Arc::clone(k.get(body)?);
    // Full rounds meeting at corners: by their own exact tools, the other edges after.
    if let (FilletSize::Radius(r), FilletProfile::Circular) = (spec.size, spec.profile)
        && consumed_face(&b, &all, r).is_some()
    {
        match full_round_corners(k, body, &all, spec, r) {
            Ok(Some(res)) => {
                if !spec.allow_overflow {
                    check_overflow(k, body, &all, &res)?;
                }
                return Ok(res);
            }
            Ok(None) => {}
            Err(e) => {
                if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                    eprintln!("full rounds meeting at corners: {e}");
                }
            }
        }
    }
    // A concave edge at a corner of convex ones: it first, the convex ones round it after.
    if let (FilletSize::Radius(r), FilletProfile::Circular) = (spec.size, spec.profile) {
        match concave_first(k, body, &all, spec, r) {
            Ok(Some(res)) => {
                if !spec.allow_overflow {
                    check_overflow(k, body, &all, &res)?;
                }
                return Ok(res);
            }
            Ok(None) => {}
            Err(e) => {
                if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                    eprintln!("a concave edge first at a corner: {e}");
                }
            }
        }
    }
    // Narrow faces the ball bridges over: gone, the faces either side run on to meet, and that
    // edge filleted in place of the two.
    if let (FilletSize::Radius(r), FilletProfile::Circular) = (spec.size, spec.profile)
        && let Some((nb, edges)) = swallow_narrow_faces(&b, &all, r)?
    {
        let id = k.insert(nb);
        return fillet(
            k,
            id,
            &edges,
            &FilletSpec {
                propagate: false,
                ..*spec
            },
        );
    }
    // (Local trimming passes over edges whose faces join smoothly.)
    let sharp = sharp_edges(&b, &all)?;
    let laws: Option<Vec<super::fillet::RadiusLaw>> = sharp
        .iter()
        .map(|e| {
            let e = e.0 as usize;
            let r = match spec.size {
                FilletSize::Radius(r) => r,
                // (Where the faces' angle varies along the edge, a law of radii.)
                FilletSize::Width(w) => match super::fillet::chamfer_angle(&b, e) {
                    Some(th) => w / (2.0 * ((PI - th) / 2.0).sin()),
                    None => return Some((e, super::fillet::width_law(&b, e, w)?)),
                },
                // (Faces whose angle varies along the edge: left to the blend tool.)
                FilletSize::Setback(d) => d * (super::fillet::chamfer_angle(&b, e)? / 2.0).tan(),
            };
            Some((e, vec![(0.0, r), (1.0, r)]))
        })
        .collect();
    // The blend tool: a tool body swept along each edge, cut from the body or joined to it.
    let spec = *spec;
    let tool = |k: &mut NativeKernel| {
        let list: Vec<EdgeBlend> = all
            .iter()
            .map(|&e| {
                let f: Box<dyn Fn(f64) -> SectionKind> =
                    Box::new(move |phi| fillet_section(&spec, phi));
                (e, f, false)
            })
            .collect();
        let corners = matches!(spec.profile, FilletProfile::Circular)
            && matches!(spec.size, FilletSize::Radius(_));
        blend(k, body, &list, corners)
    };
    // (Its error, where it was tried already.)
    let mut tool_error: Option<KernelError> = None;
    if let Some(laws) = laws.filter(|_| {
        matches!(spec.profile, FilletProfile::Circular)
            && std::env::var_os("CADRS_NO_LOCAL_FILLET").is_none()
    }) {
        // The result's edges merge where the trimming split them for nothing (as every blend's
        // do): it must stay valid.
        // (Its input's volume as the caller measured it, for the closed forms' checks.)
        let known = k.known_volume(body);
        let run_local = || {
            super::mass::with_known_volume(&b, known, || {
                super::fillet::fillet_edges_laws(&b, body, &laws, false)
            })
            .and_then(|(out, src)| {
                // (The local result's edges are merged and its tolerances fitted already.)
                match local_problem(&b, &out) {
                    Some(e) => Err(KernelError::InvalidResult {
                        op: "fillet",
                        why: format!("the local fillet isn't valid: {e}"),
                    }),
                    None => Ok((out, src)),
                }
            })
        };
        // Rounds with no face in common meeting at a vertex, of straight edges between flat
        // faces, are left to the blend tool, which builds their corner exactly
        // ([`super::fillet::APART`]). Where it can't build the rest, the local fillet's
        // set-back corner there is better than no fillet.
        let mut local = super::fillet::leaving_apart(run_local);
        if matches!(&local, Err(KernelError::Unsupported(why)) if *why == super::fillet::APART) {
            match tool(k) {
                Ok(res) => {
                    if !spec.allow_overflow {
                        check_overflow(k, body, &all, &res)?;
                    }
                    return Ok(res);
                }
                Err(e) => {
                    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                        eprintln!("blend tool: {e}; the local fillet with a set-back corner");
                    }
                    tool_error = Some(e);
                    local = run_local();
                }
            }
        }
        match local {
            Ok((out, src)) => {
                let res = Tracked { body: out, src }.into_result(k, body);
                if !spec.allow_overflow {
                    check_overflow(k, body, &all, &res)?;
                }
                return Ok(res);
            }
            Err(e) => {
                // (No ball touches both faces at an edge's middle: a round too large for a
                // sliver, 2.5° between its faces. The tool built from such sections crosses
                // itself and cut six like slivers four ways; OCCT refuses them.)
                // (Nor where the ball's centre runs back along the edge: the tool folds too.)
                let no_ball = matches!(&e, KernelError::TooLarge { why, .. }
                    if why == super::fillet::NO_BALL || why == super::fillet::FOLDED);
                if no_ball || crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
                    return Err(e);
                }
                if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                    eprintln!("local fillet: {e}; falling back to the blend tool");
                }
                local_error = Some(e);
            }
        }
    }
    // A prism's upright edges with a conic section of a setback: built directly
    // ([`super::fillet_prism::prism_conic_uprights`]), each corner of the section a conic.
    if let (FilletSize::Setback(sb), FilletProfile::Conic { rho }) = (spec.size, spec.profile) {
        let es: Vec<usize> = all.iter().map(|e| e.0 as usize).collect();
        if let Some((out, src)) = super::fillet_prism::prism_conic_uprights(&b, body, &es, sb, rho)
        {
            let res = Tracked { body: out, src }.into_result(k, body);
            if !spec.allow_overflow {
                check_overflow(k, body, &all, &res)?;
            }
            return Ok(res);
        }
    }
    // (A failure of the tool names the local fillet's too: the stage that gave up first.)
    let named = |e: KernelError| match &local_error {
        Some(first) => e.after("the local fillet", first),
        None => e,
    };
    let res = match tool_error.map_or_else(|| tool(k), Err) {
        Ok(res) => res,
        // Neither method builds full rounds that meet at a corner: say so (OCCT's fillet does;
        // a slightly smaller radius leaves a strip of each face here).
        Err(e) => {
            let FilletSize::Radius(radius) = spec.size else {
                return Err(named(e));
            };
            return Err(consumed_face(&b, &all, radius).map_or_else(|| named(e), |width| KernelError::TooLarge {
                op: "fillet",
                why: format!(
                    "the R{radius} fillets make full rounds of two faces that meet (one {width:.3} mm wide, its \
                     opposite edges' fillets meeting across it): full rounds meeting at a corner aren't \
                     supported (a radius a little smaller works)"
                ),
            }));
        }
    };
    if !spec.allow_overflow {
        check_overflow(k, body, &all, &res)?;
    }
    Ok(res)
}

/// With Allow edge overflow off: a fillet face may only touch faces continuing the faces at its
/// edge or around the edge's end vertices.
fn check_overflow(k: &NativeKernel, body: BodyId, edges: &[EdgeId], r: &OpResult) -> Result<()> {
    let b = k.get(body)?;
    let out = k.get(r.bodies[0])?;
    let ef = out.edge_faces();
    for (f, o) in &r.history.generated {
        let Origin::FromEdge { edge, .. } = o else {
            continue;
        };
        let e = edge.0 as usize;
        // Allowed input faces: those at the edge and at its end vertices.
        let ed = &b.edges[e];
        let mut allowed: Vec<usize> = Vec::new();
        for (fi, face) in b.faces.iter().enumerate() {
            if face.loops.iter().flatten().any(|c| {
                c.edge == e
                    || b.edges[c.edge].v.contains(&ed.v[0])
                    || b.edges[c.edge].v.contains(&ed.v[1])
            }) {
                allowed.push(fi);
            }
        }
        let fi = f.0 as usize;
        for l in &out.faces[fi].loops {
            for c in l {
                for &g in &ef[c.edge] {
                    if g == fi {
                        continue;
                    }
                    let from: Vec<usize> = r
                        .history
                        .modified
                        .iter()
                        .filter(|(x, _)| x.0 as usize == g)
                        .map(|(_, i)| i.face.0 as usize)
                        .collect();
                    let fresh = r.history.generated.iter().any(|(x, _)| x.0 as usize == g);
                    if !fresh && !from.is_empty() && !from.iter().any(|x| allowed.contains(x)) {
                        return Err(KernelError::TooLarge {
                            op: "fillet",
                            why: "The fillet runs onto another face; turn on Allow edge overflow to let it".into(),
                        });
                    }
                }
            }
        }
        let _ = edges;
    }
    Ok(())
}

/// The kernel's chamfer.
pub fn chamfer(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    opts: &ChamferOpts,
) -> Result<OpResult> {
    let spec = opts.spec;
    let b = std::sync::Arc::clone(k.get(body)?);
    let edges = &real_edges(&b, edges)?[..];
    let opts = &match spec {
        ChamferSpec::EqualDistance(_) => opts.clone(),
        _ => first_on_named(&b, edges, chain_sides(&b, edges, opts)),
    };
    let mut local_error: Option<KernelError> = None;
    // (Local trimming passes over edges whose faces join smoothly.)
    let sharp = sharp_edges(&b, edges)?;
    // Equal distances: by local trimming, their contacts that far along the faces
    // ([`super::fillet::chamfer_equal_edges`]), cut straight across.
    if let (ChamferSpec::EqualDistance(d), ChamferMeasure::Offset) = (spec, opts.measurement)
        && d > 0.0
        && std::env::var_os("CADRS_NO_LOCAL_FILLET").is_none()
    {
        let sharp: Vec<usize> = sharp.iter().map(|e| e.0 as usize).collect();
        // Rims (whole circles between faces turned about their axes): each contact `d` from
        // the edge in a straight line, in closed form ([`super::rim_blend::rims_chamfer_at`]);
        // exact on a face curving across the rim, where the local chamfer's ball isn't.
        if !sharp.is_empty() && std::env::var_os("CADRS_NO_RIM_BLEND").is_none() {
            match super::rim_blend::rims_chamfer_at(&b, body, &sharp, d) {
                Ok((out, src)) => {
                    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                        eprintln!("chamfer: the rim's in closed form, {d} from the edge");
                    }
                    return Ok(Tracked { body: out, src }.into_result(k, body));
                }
                // A rim whose chamfer is wider than a face beside it (a countersink beside
                // a wall): the neighbouring faces trim it. The blend tool cuts it off with
                // a solid, so its trims are the boolean's exact curves; the local chamfer's
                // are looser, and has it only where the tool fails.
                Err(super::rim_blend::NotCut::LeavesFace) => {
                    if let Ok(r) = chamfer_tool(k, body, edges, opts) {
                        if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                            eprintln!("chamfer: a rim wider than its face, by the blend tool");
                        }
                        return Ok(r);
                    }
                }
                Err(super::rim_blend::NotCut::NoRim) => {}
            }
        }
        if let Some(local) = super::fillet::chamfer_equal_edges(&b, body, &sharp, d) {
            let local = local.and_then(|(out, src)| {
                // (The local result's edges are merged and its tolerances fitted already.)
                match local_problem(&b, &out) {
                    Some(e) => Err(KernelError::InvalidResult {
                        op: "chamfer",
                        why: format!("the local chamfer isn't valid: {e}"),
                    }),
                    None => Ok((out, src)),
                }
            });
            match local {
                Ok((out, src)) => return Ok(Tracked { body: out, src }.into_result(k, body)),
                Err(e) => {
                    if crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
                        return Err(e);
                    }
                    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                        eprintln!("local chamfer: {e}; falling back to the blend tool");
                    }
                    local_error = Some(e);
                }
            }
        }
    }
    // A distance and an angle where the second face curves across the edge (a ball's rim, a
    // cone's): the chamfer's line runs from the distance's point at the angle to where it meets
    // that face's own surface, which the section's triangle on the tangent planes misses.
    if let ChamferSpec::DistanceAngle { distance, angle } = spec
        && std::env::var_os("CADRS_NO_LOCAL_FILLET").is_none()
        && distance > 0.0
        && angle > 0.0
        && angle < PI
    {
        let mut prof = super::boolean::Prof::new();
        // (Each edge's offsets: one pair where its section is the same all along it, else
        // at stations along it.)
        let offsets: Option<Vec<super::fillet::OffsetsAlong>> = sharp
            .iter()
            .map(|&e| {
                let ei = e.0 as usize;
                if super::fillet::straight_across(&b, ei) {
                    return None;
                }
                let first = usize::from(opts.flip != opts.flipped.contains(&e));
                super::fillet::chamfer_offsets_angled_along(&b, ei, first, distance, angle)
                    .map(|k| (ei, k))
            })
            .collect();
        prof.mark("offsets");
        if let Some(offsets) = offsets {
            let made = super::fillet::chamfer_edges_offsets_along(&b, body, &offsets);
            prof.mark("blend");
            let local = made.and_then(|(out, src)| match local_problem(&b, &out) {
                Some(e) => Err(KernelError::InvalidResult {
                    op: "chamfer",
                    why: format!("the local chamfer isn't valid: {e}"),
                }),
                None => Ok((out, src)),
            });
            prof.mark("check");
            match local {
                Ok((out, src)) => {
                    let r = Tracked { body: out, src }.into_result(k, body);
                    prof.mark("result");
                    prof.report("angled chamfer");
                    return Ok(r);
                }
                Err(e) => {
                    if crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
                        return Err(e);
                    }
                    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                        eprintln!("local angled chamfer: {e}; falling back");
                    }
                }
            }
        }
    }
    // The other specs and measures: by local trimming too, each edge with its distances along
    // its two faces (tangent ones converted once the edge's rule is chosen, as below). Two
    // distances that differ only along edges whose faces run straight across them (flat ones,
    // or walls square to them); equal ones wherever the faces meet at one angle (as the
    // equal-distance chamfer above).
    if !matches!(
        (spec, opts.measurement),
        (ChamferSpec::EqualDistance(_), ChamferMeasure::Offset)
    ) && std::env::var_os("CADRS_NO_LOCAL_FILLET").is_none()
    {
        let dists: Option<Vec<(usize, [f64; 2])>> = sharp
            .iter()
            .map(|&e| {
                let ei = e.0 as usize;
                let ed = b.edges.get(ei)?;
                let sides = edge_sides(&b, ei).ok()?;
                let flip = opts.flip != opts.flipped.contains(&e);
                let (s0, s1) = if flip { (1, 0) } else { (0, 1) };
                let (d1, d2) = match spec {
                    ChamferSpec::EqualDistance(d) => (d, d),
                    ChamferSpec::TwoDistances(a, c) => (a, c),
                    ChamferSpec::DistanceAngle { distance, angle } => {
                        // As the blend tool's section: d₂ = d sin(a) / sin(π − a − θ).
                        let theta = super::fillet::chamfer_angle(&b, ei)?;
                        // (No second side where the two angles come to a half turn.)
                        if angle + theta >= PI - tol::ANGULAR {
                            return None;
                        }
                        (
                            distance,
                            distance * angle.sin() / (PI - angle - theta).sin(),
                        )
                    }
                };
                let flat = sides
                    .iter()
                    .all(|s| matches!(b.faces[s.0].surf, Surface::Plane { .. }))
                    && matches!(ed.curve, Curve::Line { .. });
                let mut d = [0.0; 2];
                d[s0] = d1;
                d[s1] = d2;
                // (Unequal on a curved face: where its section doesn't change along the edge.)
                (d1 > 0.0
                    && d2 > 0.0
                    && (flat
                        || d1 == d2
                        || super::fillet::straight_across(&b, ei)
                        || super::fillet::chamfer_offsets_along(&b, ei, d).is_some()))
                .then_some((ei, d))
            })
            .collect();
        if let Some(dists) = dists {
            let tangent = opts.measurement == ChamferMeasure::Tangent;
            let local = super::fillet::chamfer_edges_measured(&b, body, &dists, tangent).and_then(
                |(out, src)| {
                    // (The local result's edges are merged and its tolerances fitted already.)
                    match local_problem(&b, &out) {
                        Some(e) => Err(KernelError::InvalidResult {
                            op: "chamfer",
                            why: format!("the local chamfer isn't valid: {e}"),
                        }),
                        None => Ok((out, src)),
                    }
                },
            );
            match local {
                Ok((out, src)) => return Ok(Tracked { body: out, src }.into_result(k, body)),
                Err(e) => {
                    if crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
                        return Err(e);
                    }
                    if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                        eprintln!("local chamfer: {e}; falling back to the blend tool");
                    }
                    local_error = Some(e);
                }
            }
        }
    }
    chamfer_tool(k, body, edges, opts).map_err(|e| match &local_error {
        Some(first) => e.after("the local chamfer", first),
        None => e,
    })
}

/// Equal-distance chamfers, each edge at its own distance (`dists`: an edge and its distance),
/// by local trimming: where chamfers of unequal distances meet at a corner, their planes are
/// trimmed against each other there ([`super::fillet::chamfer_edges_measured`]).
pub fn chamfer_each(
    k: &mut NativeKernel,
    body: BodyId,
    dists: &[(usize, f64)],
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let ids: Vec<EdgeId> = dists.iter().map(|&(e, _)| EdgeId(e as u64)).collect();
    let sharp = sharp_edges(&b, &real_edges(&b, &ids)?)?;
    let edges: Vec<(usize, [f64; 2])> = dists
        .iter()
        .filter(|(e, _)| sharp.contains(&EdgeId(*e as u64)))
        .map(|&(e, d)| (e, [d, d]))
        .collect();
    let (out, src) = super::fillet::chamfer_edges_measured(&b, body, &edges, false)?;
    if let Some(e) = local_problem(&b, &out) {
        return Err(KernelError::InvalidResult {
            op: "chamfer",
            why: format!("the chamfer isn't valid: {e}"),
        });
    }
    Ok(Tracked { body: out, src }.into_result(k, body))
}

/// The chamfer `r` of `edges` of `body` with its corners cut flat ([`ChamferCorners::Flat`]): at
/// each vertex of `body` whose edges (three or more) are all chamfered, with an equal distance
/// `d`, and whose faces are flat, the plane through the points where the chamfers' lines on each
/// face meet (each `d` from both of its edges at the vertex, on the angle's bisector), when those
/// points lie in one plane, cuts away what lies beyond it toward the vertex: a disc on that plane
/// round the points, carried out past the vertex, subtracted; its face is the corner's face
/// ([`Origin::FromVertex`]). Other corners are left mitred.
pub fn flat_corners(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    opts: &ChamferOpts,
    r: OpResult,
) -> Result<OpResult> {
    let ChamferSpec::EqualDistance(d) = opts.spec else {
        return Ok(r);
    };
    let [out] = r.bodies.as_slice() else {
        return Ok(r);
    };
    let b = std::sync::Arc::clone(k.get(body)?);
    let chamfered: std::collections::HashSet<usize> = real_edges(&b, edges)?
        .iter()
        .map(|e| e.0 as usize)
        .collect();
    // (The part's own size, however small: no floor at a millimetre.)
    let size = b.bbox().diagonal().max(tol::point());
    let near = tol::REL_POINT * size;
    let mut tools: Vec<(Body, usize)> = Vec::new();
    for v in 0..b.verts.len() {
        let at: Vec<usize> = (0..b.edges.len())
            .filter(|&e| !b.edges[e].degenerate && b.edges[e].v.contains(&v))
            .collect();
        if at.len() < 3 || !at.iter().all(|e| chamfered.contains(e)) {
            continue;
        }
        let p = b.verts[v].p;
        // Each face at the vertex: its two edges there, their directions away from it.
        let mut pts: Vec<P3> = Vec::new();
        let mut ok = true;
        for (fi, f) in b.faces.iter().enumerate() {
            let _ = fi;
            let mut dirs: Vec<V3> = Vec::new();
            for c in f.loops.iter().flatten() {
                let e = &b.edges[c.edge];
                if e.degenerate || !e.v.contains(&v) {
                    continue;
                }
                let t = if e.v[0] == v { e.t[0] } else { e.t[1] };
                let tan = e.curve.tangent(t);
                let away = if e.v[0] == v { tan } else { -tan };
                if let Some(u) = away.try_normalize(tol::TINY)
                    && !dirs.iter().any(|w| (w - u).norm() < 1e-9)
                {
                    dirs.push(u);
                }
            }
            if dirs.is_empty() {
                continue;
            }
            if dirs.len() != 2 || !matches!(f.surf, Surface::Plane { .. }) {
                ok = false;
                break;
            }
            let theta = dirs[0].dot(&dirs[1]).clamp(-1.0, 1.0).acos();
            let Some(bis) = (dirs[0] + dirs[1]).try_normalize(tol::TINY) else {
                ok = false;
                break;
            };
            pts.push(p + bis * (d / (0.5 * theta).sin()));
        }
        if !ok || pts.len() < 3 {
            continue;
        }
        let c = P3::from(pts.iter().fold(V3::zeros(), |a, q| a + q.coords) / pts.len() as f64);
        let mut n = (pts[1] - pts[0]).cross(&(pts[2] - pts[0]));
        if n.norm() < tol::DEGENERATE {
            continue;
        }
        n = n.normalize();
        if (p - c).dot(&n) < 0.0 {
            n = -n;
        }
        let beyond = (p - c).dot(&n);
        if beyond <= near || pts.iter().any(|q| (q - c).dot(&n).abs() > near) {
            continue;
        }
        // The corner itself: the pyramid from the vertex (pushed half as far again out, past the
        // solid) down to the points, cut off by their plane. (A disc on the plane, wider than
        // the points, took the chamfers' flanks too where the corner is nearly flat: a seam of
        // a polyline extruded and every edge chamfered, CADEvolve 5532, lost 0.65 mm³ a corner
        // where Parasolid's chamfer, and the chamfers made one group at a time, lose nothing.)
        let Some(tool) = corner_pyramid(p + (p - c) * 0.5, &pts, c, n, near) else {
            continue;
        };
        tools.push((tool, v));
    }
    if tools.is_empty() {
        return Ok(r);
    }
    // The chamfer's faces with what they came from, then each corner cut.
    let ob = std::sync::Arc::clone(k.get(*out)?);
    let mut src: Vec<Vec<FaceSrc>> = vec![Vec::new(); ob.faces.len()];
    for (f, i) in &r.history.modified {
        if let Some(s) = src.get_mut(f.0 as usize) {
            s.push(FaceSrc::Input(i.face.0 as usize));
        }
    }
    for (f, o) in &r.history.generated {
        if let Some(s) = src.get_mut(f.0 as usize) {
            s.push(FaceSrc::New(*o));
        }
    }
    let mut cur = Tracked {
        body: (*ob).clone(),
        src,
    };
    for (tool, v) in tools {
        let mark = FaceSrc::New(Origin::FromVertex {
            body,
            vertex: VertexId(vertex_index(&b, v) as u64),
        });
        let tool_src = vec![vec![mark]; tool.faces.len()];
        let solids = cur.body.solids.len();
        cur = cur.apply(&tool, &tool_src, BoolOp::Subtract)?;
        // A corner's cut takes the corner only: a disc that reaches through a thin wall beyond
        // it (a louvered loft's every edge chamfered) cut the body into dozens of pieces.
        if cur.body.solids.len() > solids {
            k.release(*out);
            return Err(KernelError::InvalidResult {
                op: "chamfer",
                why: "a flat corner's cut reaches past its corner and splits the solid".into(),
            });
        }
    }
    k.release(*out);
    Ok(cur.into_result(k, body))
}

/// The solid pyramid from `apex` to the polygon of `pts` (in the plane through `c` square to
/// `n`, `n` toward the apex): the corner a flat corner's cut takes ([`flat_corners`]).
fn corner_pyramid(apex: P3, pts: &[P3], c: P3, n: V3, eps: f64) -> Option<Body> {
    let u = (pts[0] - c).try_normalize(tol::TINY)?;
    let w = n.cross(&u);
    let mut ring: Vec<P3> = pts.to_vec();
    ring.sort_by(|a, b| {
        let ang = |q: &P3| (q - c).dot(&w).atan2((q - c).dot(&u));
        ang(a).total_cmp(&ang(b))
    });
    let mut bb = super::math::Bbox::empty();
    bb.add(&apex);
    for q in &ring {
        bb.add(q);
    }
    let mut poly = super::polytope::Polytope::of_box(&bb.grow(1.0 + bb.diagonal()));
    // keep the apex's side of the points' plane
    if !poly.clip(c, -n, eps) {
        return None;
    }
    let inside = P3::from((apex.coords + c.coords) * 0.5);
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        let mut m = (a - apex).cross(&(b - apex)).try_normalize(tol::TINY)?;
        if m.dot(&(inside - apex)) > 0.0 {
            m = -m;
        }
        if !poly.clip(apex, m, eps) {
            return None;
        }
    }
    poly.body(eps)
}

/// `opts` with the first distance's side ([`ChamferSpec::TwoDistances`]) made explicit: the
/// face whose loop runs along the edge, for the first edge of each tangent chain (in the order
/// given: the picks first); along the chain, each edge's sides as the edge before it has them
/// where they meet (the face it shares with it, else the one facing the same way there). The
/// edges whose sides that swaps from their faces' order go into `flipped` (an edge flipped on
/// its own stays flipped against its chain).
fn chain_sides(b: &Body, edges: &[EdgeId], opts: &ChamferOpts) -> ChamferOpts {
    let ids: Vec<usize> = edges.iter().map(|e| e.0 as usize).collect();
    // Edge e's face on side `s` (in `edge_sides` order) and its outward normal at vertex v.
    let face_at = |e: usize, s: usize, v: usize| -> Option<(usize, V3)> {
        let ed = &b.edges[e];
        let (fi, fwd) = edge_sides(b, e).ok()?[s];
        let t = if ed.v[0] == v { ed.t[0] } else { ed.t[1] };
        Some((fi, face_dirs(b, fi, e, fwd, t).0))
    };
    let tangent = |x: usize, y: usize, v: usize| {
        let dir = |e: usize| {
            let ed = &b.edges[e];
            let t = if ed.v[0] == v { ed.t[0] } else { ed.t[1] };
            ed.curve.tangent(t).normalize()
        };
        dir(x).dot(&dir(y)).abs() >= crate::TANGENT_ANGLE.cos()
    };
    let mut swap: std::collections::HashMap<usize, bool> = Default::default();
    for &start in &ids {
        if swap.contains_key(&start) {
            continue;
        }
        let Ok([(_, fwd), _]) = edge_sides(b, start) else {
            continue;
        };
        swap.insert(start, !fwd);
        let mut todo = vec![start];
        while let Some(x) = todo.pop() {
            for &y in &ids {
                if swap.contains_key(&y) {
                    continue;
                }
                let Some(&v) = b.edges[x].v.iter().find(|v| b.edges[y].v.contains(v)) else {
                    continue;
                };
                if !tangent(x, y, v) {
                    continue;
                }
                let first = usize::from(swap[&x]);
                let (Some((fx, nx)), Some((f0, n0)), Some((f1, n1))) =
                    (face_at(x, first, v), face_at(y, 0, v), face_at(y, 1, v))
                else {
                    continue;
                };
                let s = if f0 == fx {
                    false
                } else if f1 == fx {
                    true
                } else {
                    n1.dot(&nx) > n0.dot(&nx)
                };
                swap.insert(y, s);
                todo.push(y);
            }
        }
    }
    let flipped = edges
        .iter()
        .copied()
        .filter(|e| swap.get(&(e.0 as usize)).copied().unwrap_or(false) != opts.flipped.contains(e))
        .collect();
    ChamferOpts {
        flipped,
        ..opts.clone()
    }
}

/// Each of `edges`' distances on its two faces (in [`edge_sides`]' order), as [`chamfer`] puts
/// them for `opts`, measured along the faces. None for an angle's chamfer.
pub(crate) fn chamfer_distances(
    b: &Body,
    edges: &[EdgeId],
    opts: &ChamferOpts,
) -> Option<Vec<(usize, [f64; 2])>> {
    let (d1, d2) = match opts.spec {
        ChamferSpec::EqualDistance(d) => {
            return Some(edges.iter().map(|e| (e.0 as usize, [d, d])).collect());
        }
        ChamferSpec::TwoDistances(a, c) => (a, c),
        ChamferSpec::DistanceAngle { .. } => return None,
    };
    let opts = first_on_named(b, edges, chain_sides(b, edges, opts));
    Some(
        edges
            .iter()
            .map(|&e| {
                let first = usize::from(opts.flip != opts.flipped.contains(&e));
                let mut d = [d2, d2];
                d[first] = d1;
                (e.0 as usize, d)
            })
            .collect(),
    )
}

/// Face `fi` of `out`, a B-spline strip, with each of its edges that runs along its iso-line
/// at either end of its range in u (both its ends on it, within a millionth of the range) made
/// that iso-line exactly: its curve the strip's iso curve, its p-curve on the strip the line
/// u = const, and on its other face the iso curve's mapped there.
fn iso_ends(out: &mut Body, fi: usize) {
    let Surface::Nurbs(n) = &out.faces[fi].surf else {
        return;
    };
    let (du, dv) = (n.du, n.dv);
    let (u0, u1) = (n.ku[du], n.ku[n.ku.len() - du - 1]);
    let (v0, v1) = (n.kv[dv], n.kv[n.kv.len() - dv - 1]);
    let span = (u1 - u0).abs().max(tol::TINY);
    let surf = out.faces[fi].surf.clone();
    let mut todo: Vec<(usize, f64)> = Vec::new();
    for c in out.faces[fi].loops.iter().flatten() {
        let e = &out.edges[c.edge];
        let (ta, tb) = super::topo::co_range(e, c.fwd);
        let (pa, pb) = (c.pc.point(ta), c.pc.point(tb));
        for ub in [u0, u1] {
            if (pa.x - ub).abs() <= 1e-6 * span && (pb.x - ub).abs() <= 1e-6 * span {
                todo.push((c.edge, ub));
            }
        }
    }
    for (ei, ub) in todo {
        let Some(iso) = surf.iso_u(ub) else {
            continue;
        };
        let e = out.edges[ei].clone();
        let (p0, p1) = (out.verts[e.v[0]].p, out.verts[e.v[1]].p);
        let (s0, s1) = (iso.closest(&p0, v0, v1), iso.closest(&p1, v0, v1));
        let size = (p1 - p0).norm().max(tol::point());
        if (iso.point(s0) - p0).norm() > 1e-7 * size
            || (iso.point(s1) - p1).norm() > 1e-7 * size
            || (s1 - s0).abs() <= tol::TINY
        {
            continue;
        }
        // (Run as the iso-line runs: the edge's ends swapped, and its uses turned, where it ran
        // the other way.)
        let swapped = s1 < s0;
        let edge = &mut out.edges[ei];
        edge.curve = iso.clone();
        edge.t = if swapped { [s1, s0] } else { [s0, s1] };
        if swapped {
            edge.v = [e.v[1], e.v[0]];
        }
        let t = edge.t;
        for (gi, f) in out.faces.iter_mut().enumerate() {
            let fsurf = f.surf.clone();
            for c in f.loops.iter_mut().flatten() {
                if c.edge != ei {
                    continue;
                }
                if swapped {
                    c.fwd = !c.fwd;
                }
                c.pc = if gi == fi {
                    Curve::Line {
                        o: P3::new(ub, 0.0, 0.0),
                        d: V3::new(0.0, 1.0, 0.0),
                    }
                } else {
                    super::pcurve::pcurve(&fsurf, &iso, t[0], t[1], None)
                };
            }
        }
    }
}

/// [`crate::Kernel::chamfer_variable`]: each law's distances along its edge, at each of its
/// laws' points (and between, where the offsets' ratio changes), turned into the offsets from
/// its two faces of the ball whose contacts lie those distances off the edge
/// ([`super::fillet::chamfer_offsets`]: closed in form where the faces run straight across the
/// edge and meet at one angle all along it), and the chamfer through those contacts made by
/// local trimming ([`super::fillet::chamfer_edges_offsets_along`]).
pub fn chamfer_variable(
    k: &mut NativeKernel,
    body: BodyId,
    laws: &[crate::ChamferLaw],
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    if laws.is_empty() {
        return Err(KernelError::InvalidParameter(
            "Select edges to chamfer".into(),
        ));
    }
    let bad = |why: &str| KernelError::InvalidParameter(why.to_string());
    // The law's distance at fraction t, linear between its points (constant past its ends).
    let at = |law: &[(f64, f64)], t: f64| -> Option<f64> {
        let mut pts: Vec<(f64, f64)> = law.to_vec();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let first = *pts.first()?;
        let last = *pts.last()?;
        if t <= first.0 {
            return Some(first.1);
        }
        if t >= last.0 {
            return Some(last.1);
        }
        pts.windows(2)
            .find(|w| t >= w[0].0 && t <= w[1].0)
            .map(|w| {
                let span = w[1].0 - w[0].0;
                if span <= 0.0 {
                    w[1].1
                } else {
                    w[0].1 + (w[1].1 - w[0].1) * (t - w[0].0) / span
                }
            })
    };
    let mut offsets: Vec<super::fillet::OffsetsAlong> = Vec::new();
    for law in laws {
        let [e] = real_edges(&b, &[law.edge])?[..] else {
            return Err(bad("A chamfer's edge isn't one of the body's"));
        };
        let ei = e.0 as usize;
        if law.first.is_empty()
            || law.second.is_empty()
            || law
                .first
                .iter()
                .chain(&law.second)
                .any(|&(t, d)| !(t.is_finite() && (-1e-12..=1.0 + 1e-12).contains(&t) && d > 0.0))
        {
            return Err(bad(
                "A variable chamfer's distances must be positive, at fractions of its edge",
            ));
        }
        let [(f0, _), (f1, _)] = edge_sides(&b, ei)?;
        // Which side the first distances are on.
        let first_side = match law.face {
            None => 0,
            Some(f) => {
                let fi = f.0 as usize;
                if fi == f0 {
                    0
                } else if fi == f1 {
                    1
                } else {
                    return Err(bad("A variable chamfer's face isn't beside its edge"));
                }
            }
        };
        // The stations: every point of either law, and the edge's ends; between them where the
        // offsets' ratio isn't constant, enough more that its linear interpolation holds.
        let mut ts: Vec<f64> = law
            .first
            .iter()
            .chain(&law.second)
            .map(|p| p.0.clamp(0.0, 1.0))
            .chain([0.0, 1.0])
            .collect();
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| (*a - *b).abs() <= 1e-12);
        let dist = |t: f64| -> Option<[f64; 2]> {
            let (a, c) = (at(&law.first, t)?, at(&law.second, t)?);
            Some(if first_side == 0 { [a, c] } else { [c, a] })
        };
        let offs = |t: f64| -> Result<[f64; 2]> {
            let d = dist(t).ok_or_else(|| bad("A variable chamfer's law is empty"))?;
            super::fillet::chamfer_offsets(&b, ei, d).ok_or(KernelError::Unsupported(
                "a variable chamfer on an edge whose faces don't meet at one angle along it",
            ))
        };
        if !super::fillet::straight_across(&b, ei) {
            return Err(KernelError::Unsupported(
                "a variable chamfer on an edge whose faces curve across it",
            ));
        }
        let mut along: Vec<(f64, [f64; 2])> = Vec::new();
        for w in ts.windows(2) {
            let (k0, k1) = (offs(w[0])?, offs(w[1])?);
            let ratio = |k: [f64; 2]| k[1] / k[0];
            // (The ratio's change between the two: where one offset holds, linear exactly.)
            let steady = (k0[0] - k1[0]).abs() <= 1e-12 * (1.0 + k0[0])
                || (k0[1] - k1[1]).abs() <= 1e-12 * (1.0 + k0[1])
                || (ratio(k0) - ratio(k1)).abs() <= 1e-12 * (1.0 + ratio(k0));
            let n = if steady { 1 } else { 16 };
            for i in 0..n {
                let t = w[0] + (w[1] - w[0]) * i as f64 / n as f64;
                along.push((t, offs(t)?));
            }
        }
        along.push((1.0, offs(1.0)?));
        offsets.push((ei, along));
    }
    let (mut out, src) = super::fillet::chamfer_edges_offsets_along(&b, body, &offsets)?;
    // The chamfer's ends where it stops at a face square to its edge: its section there, the
    // strip's iso-line at the end of its run along the edge, exactly (found as a crossing and
    // fitted, it is a curve off the strip by thousandths).
    for fi in 0..out.faces.len() {
        if src
            .get(fi)
            .is_some_and(|s| s.iter().any(|x| matches!(x, FaceSrc::New(_))))
        {
            iso_ends(&mut out, fi);
        }
    }
    if let Some(e) = local_problem(&b, &out) {
        return Err(KernelError::InvalidResult {
            op: "chamfer",
            why: format!("the variable chamfer isn't valid: {e}"),
        });
    }
    Ok(Tracked { body: out, src }.into_result(k, body))
}

/// `opts` (its sides explicit: [`chain_sides`]) with each edge that has one of its two faces
/// among [`ChamferOpts::first_on`] flipped, or not, so that its first distance lies on that
/// face.
fn first_on_named(b: &Body, edges: &[EdgeId], mut opts: ChamferOpts) -> ChamferOpts {
    if opts.first_on.is_empty() {
        return opts;
    }
    let named = |f: usize| opts.first_on.iter().any(|x| x.0 as usize == f);
    for &e in edges {
        let Ok([(f0, _), (f1, _)]) = edge_sides(b, e.0 as usize) else {
            continue;
        };
        if named(f0) == named(f1) {
            continue;
        }
        let want = usize::from(named(f1));
        let has = usize::from(opts.flip != opts.flipped.contains(&e));
        if want != has {
            match opts.flipped.iter().position(|x| *x == e) {
                Some(i) => {
                    opts.flipped.swap_remove(i);
                }
                None => opts.flipped.push(e),
            }
        }
    }
    opts
}

/// The chamfer by a tool and boolean alone (the sections solved on the exact faces, their
/// contacts the distances along the faces), as [`chamfer`] makes it where local trimming
/// doesn't.
pub fn chamfer_tool(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    opts: &ChamferOpts,
) -> Result<OpResult> {
    let spec = opts.spec;
    let b = std::sync::Arc::clone(k.get(body)?);
    let edges = &real_edges(&b, edges)?[..];
    let mut list: Vec<EdgeBlend> = Vec::new();
    // (Each edge's two distances along its faces' tangents, by face.)
    let mut rim: Vec<Option<[(usize, f64); 2]>> = Vec::new();
    for &e in edges {
        let flip = opts.flip != opts.flipped.contains(&e);
        let ei = e.0 as usize;
        // Tangent measurement: a face curving across the edge (a cylinder along a straight edge,
        // a sphere) of radius R takes the arc R·atan(d/R) round it on that side (its chord
        // 2R sin(atan(d/R)/2)).
        let chord = |side: usize, d: f64| -> f64 {
            if opts.measurement != ChamferMeasure::Tangent {
                return d;
            }
            let Ok(sides) = edge_sides(&b, ei) else {
                return d;
            };
            let f = &b.faces[sides[side].0];
            let ed = &b.edges[ei];
            let across = match (&f.surf, &ed.curve) {
                (Surface::Cylinder { f: fr, r }, Curve::Line { d: dl, .. })
                    if dl.normalize().cross(&fr.z).norm() < tol::ANGULAR =>
                {
                    Some(*r)
                }
                (Surface::Sphere { r, .. }, _) => Some(*r),
                _ => None,
            };
            // (The section's distance is along the face: the arc to the chord's end.)
            match across {
                Some(r) => r * (d / r).atan(),
                None => d,
            }
        };
        let (s0, s1) = if flip { (1usize, 0usize) } else { (0, 1) };
        // Tangent measurement on a sphere: the chamfer's section is a straight line drawn
        // between points told along the faces' tangents at the edge, so for it to meet the
        // sphere where the tangent distance d lands, at the angle atan(d/R) round it, the
        // line through the two faces' own points there is told by where it crosses each
        // tangent.
        let on_sphere = |tangent: [f64; 2]| -> Option<[f64; 2]> {
            if opts.measurement != ChamferMeasure::Tangent {
                return None;
            }
            let sides = edge_sides(&b, ei).ok()?;
            let ball = |k: usize| match &b.faces[sides[k].0].surf {
                Surface::Sphere { f, r } => Some((f.o, *r)),
                _ => None,
            };
            if ball(0).is_none() && ball(1).is_none() {
                return None;
            }
            let ed = &b.edges[ei];
            let tm = ed.mid_t();
            let p = ed.point(tm);
            let w = [0, 1].map(|k| face_dirs(&b, sides[k].0, ei, sides[k].1, tm).1);
            // Each face's point, from the edge's.
            let q = [0, 1].map(|k| match ball(k) {
                Some((o, r)) => {
                    let a = (tangent[k] / r).atan();
                    (o - p) * (1.0 - a.cos()) + w[k] * (r * a.sin())
                }
                None => w[k] * tangent[k],
            });
            // In the section's own (slanted) coordinates along the two tangents.
            let g = w[0].dot(&w[1]);
            let det = 1.0 - g * g;
            let along = |v: &V3| {
                let (x, y) = (v.dot(&w[0]), v.dot(&w[1]));
                ((x - g * y) / det, (y - g * x) / det)
            };
            let ((x0, y0), (x1, y1)) = (along(&q[0]), along(&q[1]));
            let crossing = [
                x0 - y0 * (x1 - x0) / (y1 - y0),
                y1 - x1 * (y1 - y0) / (x1 - x0),
            ];
            crossing
                .iter()
                .all(|c| c.is_finite() && *c > 0.0)
                .then_some(crossing)
        };
        let told = |a: f64, c: f64| -> (f64, f64) {
            let mut tangent = [0.0; 2];
            tangent[s0] = a;
            tangent[s1] = c;
            match on_sphere(tangent) {
                Some(x) => (x[s0], x[s1]),
                None => (chord(s0, a), chord(s1, c)),
            }
        };
        let kind: Box<dyn Fn(f64) -> SectionKind> = match spec {
            ChamferSpec::DistanceAngle { distance, angle } => Box::new(move |phi| {
                // The second distance from the angle at the first face: in the section triangle
                // with the faces' interior angle θ = π − φ, d2 = d sin(a) / sin(π − a − θ).
                let theta = PI - phi;
                let d2 = distance * angle.sin() / (PI - angle - theta).sin();
                SectionKind::Chamfer { d1: distance, d2 }
            }),
            ChamferSpec::EqualDistance(d) => {
                let (d1, d2) = told(d, d);
                rim.push(
                    edge_sides(&b, ei)
                        .ok()
                        .map(|s| [(s[s0].0, d1), (s[s1].0, d2)]),
                );
                Box::new(move |_| SectionKind::Chamfer { d1, d2 })
            }
            ChamferSpec::TwoDistances(a, c) => {
                let (d1, d2) = told(a, c);
                rim.push(
                    edge_sides(&b, ei)
                        .ok()
                        .map(|s| [(s[s0].0, d1), (s[s1].0, d2)]),
                );
                Box::new(move |_| SectionKind::Chamfer { d1, d2 })
            }
        };
        list.push((e, kind, flip));
    }
    // One rim (a whole circle, in one edge or several, between faces turned about its axis)
    // cut between the same two distances all round: in closed form, no tool made and no
    // boolean ([`super::rim_blend`]).
    if rim.len() == edges.len()
        && let Some(Some(told)) = rim.first().copied()
        && rim.iter().all(|r| {
            r.is_some_and(|r| {
                told.iter().all(|(f, d)| {
                    r.iter()
                        .any(|(g, x)| g == f && (x - d).abs() <= tol::REL_POINT * (1.0 + d))
                })
            })
        })
        && std::env::var_os("CADRS_NO_RIM_BLEND").is_none()
        && let Some((out, src)) = super::rim_blend::rim_chamfer_through(
            &b,
            body,
            &edges.iter().map(|e| e.0 as usize).collect::<Vec<_>>(),
            told,
        )
    {
        if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
            eprintln!("chamfer: the rim's in closed form");
        }
        return Ok(Tracked { body: out, src }.into_result(k, body));
    }
    blend(k, body, &list, false)
}

/// A picked straight convex edge on a flat face: the edge, the face, the other face, a point
/// and direction of its line, and the blend's size.
type FlatEdge = (usize, usize, P3, V3, f64);

/// A narrow face a fillet swallows (the API's definition of `fillet`): a flat face `N` two of
/// whose straight edges are picked, between `N` and flat faces `A` and `B`, too narrow for both
/// strips, so that a ball of radius `r` can't touch it (the strips' contacts on it, `r·tan(φ/2)`
/// in from each edge, φ the faces' turn there, reach past each other). The ball rests on `A` and
/// `B` alone and bridges over `N`: the result is `b` with `N` gone (`A` and `B` run on to meet,
/// [`super::defeature::delete_faces`]) and that edge filleted in place of the two. Returns that
/// body and the edges to fillet on it (`edges` found again, by their middles, with the new
/// edges in place of the pairs); `None` where no picked pair swallows its face.
/// After springrep's `swallowed_strip` (MIT), which rounds `A` to `B` instead.
fn swallow_narrow_faces(b: &Body, edges: &[EdgeId], r: f64) -> Result<Option<(Body, Vec<EdgeId>)>> {
    let normal = |f: usize| match &b.faces[f].surf {
        Surface::Plane { f: fr } => {
            Some(fr.x.cross(&fr.y).normalize() * if b.faces[f].sense { 1.0 } else { -1.0 })
        }
        _ => None,
    };
    let picked: Vec<usize> = edges.iter().map(|e| e.0 as usize).collect();
    let mut gone: Vec<usize> = Vec::new();
    let mut pairs: Vec<(usize, [usize; 2])> = Vec::new();
    // Per picked straight convex edge on a flat face: (edge, the face, the other face, its line).
    let mut by_face: std::collections::HashMap<usize, Vec<FlatEdge>> = Default::default();
    for &e in &picked {
        let ed = &b.edges[e];
        let Curve::Line { .. } = ed.curve else {
            continue;
        };
        let Ok([(f1, _), (f2, _)]) = edge_sides(b, e) else {
            continue;
        };
        let (Some(n1), Some(n2)) = (normal(f1), normal(f2)) else {
            continue;
        };
        if super::fillet::edge_convexity(b, e) != Some(true) {
            continue;
        }
        let (p, q) = (ed.point(ed.t[0]), ed.point(ed.t[1]));
        let d = (q - p).normalize();
        let turn = n1.dot(&n2).clamp(-1.0, 1.0).acos();
        let reach = r * (turn / 2.0).tan();
        by_face.entry(f1).or_default().push((e, f2, p, d, reach));
        by_face.entry(f2).or_default().push((e, f1, p, d, reach));
    }
    let mut faces: Vec<usize> = by_face.keys().copied().collect();
    faces.sort_unstable();
    for nf in faces {
        let on = &by_face[&nf];
        let edges_of_n = b.faces[nf].loops.iter().flatten().count();
        if on.len() != 2 || b.faces[nf].loops.len() != 1 || edges_of_n != 4 {
            continue;
        }
        let ((e1, a, p1, d1, r1), (e2, bf, p2, d2, r2)) = (on[0], on[1]);
        if a == bf || d1.cross(&d2).norm() > tol::ANGULAR {
            continue;
        }
        let off = p2 - p1;
        let width = (off - d1 * off.dot(&d1)).norm();
        if r1 + r2 > width + tol::REL * (1.0 + r) {
            gone.push(nf);
            pairs.push((nf, [e1, e2]));
            let _ = (a, bf);
        }
    }
    if gone.is_empty() {
        return Ok(None);
    }
    let (nb, from) = super::defeature::delete_faces(b, &gone)?;
    let paired: Vec<usize> = pairs.iter().flat_map(|x| x.1).collect();
    let nef = nb.edge_faces();
    let mut out: Vec<EdgeId> = Vec::new();
    for (nf, [e1, e2]) in &pairs {
        let other = |e: usize| {
            edge_sides(b, e)
                .ok()
                .and_then(|s| s.iter().map(|x| x.0).find(|f| f != nf))
        };
        let (Some(fa), Some(fb)) = (other(*e1), other(*e2)) else {
            return Ok(None);
        };
        let comes = |g: usize, f: usize| from.get(g).is_some_and(|x| x.contains(&f));
        let found = (0..nb.edges.len()).find(|&e| {
            let fs = &nef[e];
            fs.len() == 2
                && ((comes(fs[0], fa) && comes(fs[1], fb))
                    || (comes(fs[0], fb) && comes(fs[1], fa)))
        });
        let Some(e) = found else {
            return Ok(None);
        };
        out.push(EdgeId(e as u64));
    }
    // The other picked edges, by their middles.
    for &e in picked.iter().filter(|e| !paired.contains(e)) {
        let ed = &b.edges[e];
        let m = ed.point(ed.mid_t());
        let near = (0..nb.edges.len())
            .filter(|&x| !nb.edges[x].degenerate)
            .map(|x| (x, super::fillet::edge_distance(&nb, x, &m)))
            .min_by(|p, q| p.1.total_cmp(&q.1));
        match near {
            Some((x, d)) if d <= tol::point() * (1.0 + r) => {
                if !out.contains(&EdgeId(x as u64)) {
                    out.push(EdgeId(x as u64));
                }
            }
            _ => return Ok(None),
        }
    }
    Ok(Some((nb, out)))
}

/// Onshape's Full round: the middle face replaced by the round tangent to it and to the two flat
/// side faces, which stay where they are. All three faces are planes through one direction (the
/// round's axis); between parallel sides `w` apart the round is the half cylinder of radius `w/2`,
/// between sides that lean it is the arc of the circle touching all three planes' traces.
pub fn full_round(
    k: &mut NativeKernel,
    body: BodyId,
    side1: FaceId,
    center: FaceId,
    side2: FaceId,
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let plane_of = |f: FaceId| -> Result<(P3, V3)> {
        let face = b
            .faces
            .get(f.0 as usize)
            .ok_or_else(|| KernelError::InvalidParameter(format!("unknown {f:?}")))?;
        match &face.surf {
            Surface::Plane { f: fr } => Ok((
                fr.o,
                fr.x.cross(&fr.y) * if face.sense { 1.0 } else { -1.0 },
            )),
            _ => Err(KernelError::InvalidParameter(
                "A full round needs flat side and middle faces".into(),
            )),
        }
    };
    let (o1, n1) = plane_of(side1)?;
    let (o2, n2) = plane_of(side2)?;
    let (om, nm) = plane_of(center)?;
    // Each side face must reach the round's contact on it, else the round would cut through what
    // lies under it: its boundary's deepest point below the middle face, from points along its
    // edges.
    let depth = |f: FaceId| -> f64 {
        b.faces[f.0 as usize]
            .loops
            .iter()
            .flatten()
            .flat_map(|c| {
                let e = &b.edges[c.edge];
                (0..=8).map(move |i| e.point(e.t[0] + (e.t[1] - e.t[0]) * i as f64 / 8.0))
            })
            .map(|p| (om - p).dot(&nm))
            .fold(f64::NEG_INFINITY, f64::max)
    };
    let shallow = || {
        KernelError::InvalidParameter("The side faces are too shallow for the full round".into())
    };
    let (plane, region, along) = if n1.dot(&n2) <= -1.0 + tol::ANGULAR {
        if n1.dot(&nm).abs() > tol::ANGULAR {
            return Err(KernelError::InvalidParameter(
                "The middle face must be square to the parallel side faces".into(),
            ));
        }
        let r = (o2 - o1).dot(&n1).abs() / 2.0;
        if depth(side1).min(depth(side2)) < r - tol::REL * (1.0 + r) {
            return Err(shallow());
        }
        let (plane, region) = half_round_section(n1, nm, o1, o2, om, r);
        (plane, region, n1.cross(&nm).normalize())
    } else {
        let (n1, n2, nm) = (n1.normalize(), n2.normalize(), nm.normalize());
        // The three planes must run parallel to one direction, the round's axis.
        let a1 = n1.cross(&nm);
        if a1.norm() < tol::ANGULAR || n2.cross(&nm).norm() < tol::ANGULAR {
            return Err(KernelError::InvalidParameter(
                "A full round's side faces can't be parallel to its middle face".into(),
            ));
        }
        let along = a1.normalize();
        if n2.dot(&along).abs() > tol::ANGULAR || n1.dot(&n2) > 1.0 - tol::ANGULAR {
            return Err(KernelError::InvalidParameter(
                "A full round needs side faces parallel to one direction with the middle face, \
                 facing away from each other"
                    .into(),
            ));
        }
        let (plane, region, [t1, t2], r) =
            leaning_round_section([(o1, n1), (o2, n2), (om, nm)], along)?;
        let need = |t: P3| (om - t).dot(&nm) - tol::REL * (1.0 + r);
        if depth(side1) < need(t1) || depth(side2) < need(t2) {
            return Err(shallow());
        }
        (plane, region, along)
    };
    let prof = Profile::new(plane, vec![region]);
    let regions = super::profile::regions(&prof)?;
    let mf = super::profile::merge_regions(&regions)?;
    // Long enough to cover the body along the axis.
    let (lo, hi) = super::kernel::extent_along(&b, &plane.origin, &along);
    let dir = plane.normal.into_inner();
    let s = if dir.dot(&along) > 0.0 { 1.0 } else { -1.0 };
    let (lo, hi) = if s > 0.0 { (lo, hi) } else { (-hi, -lo) };
    let kind = Prism { plane, dir };
    let built = sweep::sweep_full(&mf, &[], &kind, lo - 1.0, hi + 1.0, false, true)?;
    let mut src = vec![Vec::new(); built.body.faces.len()];
    for (f, o) in &built.origins {
        if let Origin::ProfileCurve { curve: 1, .. } = o {
            src[*f].push(FaceSrc::Input(center.0 as usize));
        }
    }
    let cur = Tracked::of((*b).clone());
    let out = cur.apply(&built.body, &src, BoolOp::Subtract)?;
    Ok(out.into_result(k, body))
}

/// The section of a full round's tool between parallel sides (through `o1` and `o2`, the first
/// facing `n1`) under the middle face (through `om`, facing `nm`): the rectangle over the axis
/// less the half disc of radius `r`, in the plane square to the axis through it.
fn half_round_section(n1: V3, nm: V3, o1: P3, o2: P3, om: P3, r: f64) -> (Plane, Region) {
    // A point on the axis: on the middle plane, halfway between the side planes, then r down.
    let base = om + n1 * ((o1 - om).dot(&n1) + (o2 - om).dot(&n1)) * 0.5 - nm * r;
    let (x, y) = (n1, nm);
    let plane = Plane {
        origin: base,
        x_dir: nalgebra::Unit::new_normalize(x),
        normal: nalgebra::Unit::new_normalize(x.cross(&y)),
    };
    let ydir = plane.y_dir().into_inner();
    let up = if ydir.dot(&nm) > 0.0 { 1.0 } else { -1.0 };
    // Rectangle above the axis less the half disc: corners (±r, 0), (±r, r + δ) in (x, y·up).
    let delta = r * 0.5 + 1e-3;
    let p2 = |a: f64, c: f64| nalgebra::Point2::new(a, c * up);
    let l = |a, c| Curve2::Line {
        a,
        b: c,
        source: None,
    };
    let (start, sweep) = if up > 0.0 { (0.0, PI) } else { (0.0, -PI) };
    let region = Region {
        outer: Loop {
            curves: vec![
                Curve2::Arc {
                    center: p2(0.0, 0.0),
                    radius: r,
                    start_angle: start,
                    sweep,
                    source: Some(1),
                },
                l(p2(-r, 0.0), p2(-r, r + delta)),
                l(p2(-r, r + delta), p2(r, r + delta)),
                l(p2(r, r + delta), p2(r, 0.0)),
            ],
        },
        holes: vec![],
        source: None,
    };
    (plane, region)
}

/// The section of a full round's tool between sides that lean, `faces` the two sides' and the
/// middle face's planes (a point, the unit normal out of the material), all parallel to `along`:
/// the circle touching all three from inside, and the region between its arc over the middle
/// face and the sides' traces run past the middle plane. Also the contacts on the sides and the
/// radius.
fn leaning_round_section(faces: [(P3, V3); 3], along: V3) -> Result<(Plane, Region, [P3; 2], f64)> {
    let [(o1, n1), (o2, n2), (om, nm)] = faces;
    // The section square to the axis: x along u, y along w = along × u.
    let u = (nm - along * nm.dot(&along)).normalize();
    let w = along.cross(&u);
    // The circle's centre c = om + X·u + Y·w lies ρ within each plane, n·(c − o) = −ρ.
    let m = nalgebra::Matrix3::from_fn(|i, j| match j {
        0 => faces[i].1.dot(&u),
        1 => faces[i].1.dot(&w),
        _ => 1.0,
    });
    let rhs = nalgebra::Vector3::from_fn(|i, _| faces[i].1.dot(&(faces[i].0 - om)));
    let sol = m.lu().solve(&rhs).ok_or_else(|| {
        KernelError::InvalidParameter(
            "A full round's faces have no circle touching all three".into(),
        )
    })?;
    let r = sol[2];
    if !(r > tol::REL) {
        return Err(KernelError::InvalidParameter(
            "A full round's side faces open away from the middle face".into(),
        ));
    }
    let c = om + u * sol[0] + w * sol[1];
    let (t1, t2, tm) = (c + n1 * r, c + n2 * r, c + nm * r);
    let _ = (o1, o2);
    // The profile in the section through the centre, x along the first side's normal.
    let u = (n1 - along * n1.dot(&along)).normalize();
    let w = along.cross(&u);
    let to2 = |p: P3| nalgebra::Point2::new((p - c).dot(&u), (p - c).dot(&w));
    // Each side's trace runs from its contact out past the middle plane by `delta`.
    let past = |t: P3, n: V3, delta: f64| -> P3 {
        let mut d = along.cross(&n);
        if d.dot(&nm) < 0.0 {
            d = -d;
        }
        t + d * ((nm.dot(&(om - t)) + delta) / d.dot(&nm))
    };
    let mut delta = r * 0.5 + 1e-3;
    let (mut p1, mut p2) = (past(t1, n1, delta), past(t2, n2, delta));
    // Sides closing toward the middle: stay short of where their traces cross.
    while (p2 - p1).dot(&(t2 - t1)) <= 0.0 && delta > tol::REL {
        delta *= 0.5;
        (p1, p2) = (past(t1, n1, delta), past(t2, n2, delta));
    }
    let ang = |p: P3| {
        let q = to2(p);
        q.y.atan2(q.x)
    };
    let (s1, sm, s2) = (ang(t1), ang(tm), ang(t2));
    let tau = 2.0 * PI;
    let ccw = (s2 - s1).rem_euclid(tau);
    let sweep = if (sm - s1).rem_euclid(tau) < ccw {
        ccw
    } else {
        ccw - tau
    };
    let l = |a: P3, q: P3| Curve2::Line {
        a: to2(a),
        b: to2(q),
        source: None,
    };
    let plane = Plane {
        origin: c,
        x_dir: nalgebra::Unit::new_normalize(u),
        normal: nalgebra::Unit::new_normalize(along),
    };
    let region = Region {
        outer: Loop {
            curves: vec![
                Curve2::Arc {
                    center: nalgebra::Point2::origin(),
                    radius: r,
                    start_angle: s1,
                    sweep,
                    source: Some(1),
                },
                l(t2, p2),
                l(p2, p1),
                l(p1, t1),
            ],
        },
        holes: vec![],
        source: None,
    };
    Ok((plane, region, [t1, t2], r))
}

/// A partial fillet (PS14.6): the whole fillet's tool between the planes square to the edge at
/// the fractions `from` and `to`; at an end of the edge with no tangent neighbour the tool runs
/// past the vertex, as the whole fillet does.
pub fn fillet_partial(
    k: &mut NativeKernel,
    body: BodyId,
    edge: EdgeId,
    spec: &FilletSpec,
    from: f64,
    to: f64,
) -> Result<OpResult> {
    if !(0.0..=1.0).contains(&from) || !(0.0..=1.0).contains(&to) || to <= from + tol::ROUNDOFF {
        return Err(KernelError::InvalidParameter(
            "A partial fillet needs 0 ≤ from < to ≤ 1".into(),
        ));
    }
    let b = std::sync::Arc::clone(k.get(body)?);
    let e = edge.0 as usize;
    if e >= b.edges.len() {
        return Err(KernelError::InvalidParameter(format!("unknown {edge:?}")));
    }
    let chain = k.tangent_chain(body, edge)?;
    let ed = b.edges[e].clone();
    // An end at a vertex with a tangent neighbour stops square to the edge there.
    let tangent_at = |v: usize| {
        chain
            .iter()
            .any(|c| c.0 as usize != e && b.edges[c.0 as usize].v.contains(&v))
    };
    let extend = (
        from <= 0.0 && !tangent_at(ed.v[0]) && !ed.closed(),
        to >= 1.0 && !tangent_at(ed.v[1]) && !ed.closed(),
    );
    let spec = *spec;
    let kind = move |phi: f64| fillet_section(&spec, phi);
    check_fits(&b, e, &kind)?;
    let tool = edge_tool_range(&b, body, e, &kind, false, (from, to), extend)?;
    // The tool's caps (square to the edge at the bounds) become the fillet's end faces.
    let mut src = tool.src.clone();
    let mut caps = Vec::new();
    for (fi, f) in tool.body.faces.iter().enumerate() {
        if src[fi].is_empty()
            && let Surface::Plane { f: fr } = &f.surf
        {
            let n = fr.x.cross(&fr.y);
            let t = ed.curve.tangent(ed.mid_t()).normalize();
            if n.cross(&t).norm() < tol::ANGULAR_POINT || matches!(ed.curve, Curve::Circle { .. }) {
                caps.push(fi);
            }
        }
    }
    // Which cap is at the start: nearer the edge's start point.
    let p0 = ed.point(ed.t[0] + (ed.t[1] - ed.t[0]) * from);
    let mut caps_d: Vec<(usize, f64)> = caps
        .iter()
        .map(|&fi| (fi, (super::mass::face_area(&tool.body, fi).1 - p0).norm()))
        .collect();
    caps_d.sort_by(|a, c| a.1.total_cmp(&c.1));
    if let Some(&(f, _)) = caps_d.first()
        && !extend.0
    {
        src[f].push(FaceSrc::New(Origin::StartCap { region: 0 }));
    }
    if caps_d.len() > 1 {
        let f = caps_d.last().unwrap().0;
        if !extend.1 {
            src[f].push(FaceSrc::New(Origin::EndCap { region: 0 }));
        }
    }
    let cur = Tracked::of((*b).clone());
    let op = if tool.convex {
        BoolOp::Subtract
    } else {
        BoolOp::Union
    };
    let out = cur.apply(&tool.body, &src, op)?;
    Ok(out.into_result(k, body))
}

/// Fillets of a radius law each by local trimming alone (no tool and boolean): the edges'
/// strips and their corners, edges of different radii meeting in patched corners.
pub fn fillet_laws_local(
    k: &mut NativeKernel,
    body: BodyId,
    laws: &[FilletLaw],
    slopes: &[Vec<f64>],
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    if !laws
        .iter()
        .all(|l| (l.edge.0 as usize) < b.edges.len() && !l.radii.is_empty())
    {
        return Err(KernelError::InvalidParameter(
            "unknown edge or empty law".into(),
        ));
    }
    if crate::native::env_flag!("CADRS_NO_LOCAL_FILLET") {
        return Err(KernelError::Unsupported(
            "local fillets (CADRS_NO_LOCAL_FILLET is set)",
        ));
    }
    // (Each law's points in order, its slopes with them.)
    let (edges, slopes): (Vec<super::fillet::RadiusLaw>, Vec<super::fillet::Slopes>) = laws
        .iter()
        .enumerate()
        .map(|(j, l)| {
            let d: &[f64] = slopes.get(j).map_or(&[], |s| &s[..]);
            let smooth = d.len() == l.radii.len();
            let mut pts: Vec<(f64, f64, f64)> = l
                .radii
                .iter()
                .enumerate()
                .map(|(i, &(t, r))| (t, r, if smooth { d[i] } else { 0.0 }))
                .collect();
            pts.sort_by(|a, c| a.0.total_cmp(&c.0));
            (
                (l.edge.0 as usize, pts.iter().map(|x| (x.0, x.1)).collect()),
                smooth.then(|| pts.iter().map(|x| x.2).collect()),
            )
        })
        .unzip();
    let (out, src) = super::fillet::fillet_edges_laws_smooth(&b, body, &edges, &slopes)?;
    // (The local result's edges are merged and its tolerances fitted already.)
    if let Some(e) = local_problem(&b, &out) {
        return Err(KernelError::InvalidResult {
            op: "fillet",
            why: format!("the local fillet isn't valid: {e}"),
        });
    }
    Ok(Tracked { body: out, src }.into_result(k, body))
}

/// Chamfers of equal distance `d` (offsets along the faces) on `edges` by local trimming alone
/// (no tool and boolean), as [`chamfer`] makes them first.
pub fn chamfer_local(
    k: &mut NativeKernel,
    body: BodyId,
    edges: &[EdgeId],
    d: f64,
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let edges = &real_edges(&b, edges)?[..];
    let sharp = sharp_edges(&b, edges)?;
    let sharp: Vec<usize> = sharp.iter().map(|e| e.0 as usize).collect();
    let (out, src) = super::fillet::chamfer_equal_edges(&b, body, &sharp, d).ok_or(
        KernelError::Unsupported("a chamfer whose faces' angle can't be followed along its edge"),
    )??;
    if let Some(e) = local_problem(&b, &out) {
        return Err(KernelError::InvalidResult {
            op: "chamfer",
            why: format!("the local chamfer isn't valid: {e}"),
        });
    }
    Ok(Tracked { body: out, src }.into_result(k, body))
}

/// A variable fillet: circular sections whose radius follows a law along each edge, lofted
/// through sections at the law's points (and past the edge's ends).
pub fn fillet_variable(
    k: &mut NativeKernel,
    body: BodyId,
    laws: &[FilletLaw],
    slopes: &[Vec<f64>],
    _allow_overflow: bool,
) -> Result<OpResult> {
    let b = std::sync::Arc::clone(k.get(body)?);
    let real = real_edges(&b, &laws.iter().map(|l| l.edge).collect::<Vec<_>>())?;
    // (Each law's slopes with it, none where `slopes` runs out.)
    let (laws, slopes): (Vec<FilletLaw>, Vec<Vec<f64>>) = laws
        .iter()
        .enumerate()
        .filter(|(_, l)| real.contains(&l.edge))
        .map(|(i, l)| (l.clone(), slopes.get(i).cloned().unwrap_or_default()))
        .unzip();
    let (laws, slopes) = (&laws[..], &slopes[..]);
    // Each ball must fit the faces where the law sets its radius.
    for l in laws {
        law_fits(&b, l)?;
    }
    // By local trimming first (any edge and faces), then the tool for straight edges between
    // flat faces.
    let first = match fillet_laws_local(k, body, laws, slopes) {
        Ok(r) => return Ok(r),
        Err(e) => {
            if crate::native::env_flag!("CADRS_LOCAL_FILLET_ONLY") {
                return Err(e);
            }
            if crate::native::env_flag!("CADRS_BLEND_DEBUG") {
                eprintln!("local variable fillet: {e}; falling back to the blend tool");
            }
            e
        }
    };
    // (A failure of the tool names the local fillet's too: the stage that gave up first.)
    fillet_variable_tool(k, body, &b, laws, slopes).map_err(|e| e.after("the local fillet", &first))
}

/// [`fillet_variable`] by a lofted tool: straight edges between flat faces.
fn fillet_variable_tool(
    k: &mut NativeKernel,
    body: BodyId,
    b: &Body,
    laws: &[FilletLaw],
    slopes: &[Vec<f64>],
) -> Result<OpResult> {
    let mut cur = Tracked::of(b.clone());
    for (li, law) in laws.iter().enumerate() {
        let dr: &[f64] = slopes.get(li).map_or(&[], |s| &s[..]);
        let e = law.edge.0 as usize;
        if e >= b.edges.len() || law.radii.is_empty() {
            return Err(KernelError::InvalidParameter(
                "unknown edge or empty law".into(),
            ));
        }
        // A radius of zero closes the round to the corner: at an end of the edge only.
        let inner = |t: f64| t > tol::TINY && t < 1.0 - tol::TINY;
        if law
            .radii
            .iter()
            .any(|(t, r)| !(*r >= 0.0) || (*r == 0.0 && inner(*t)))
            || law.radii.iter().all(|(_, r)| *r == 0.0)
        {
            return Err(KernelError::InvalidParameter(
                "A fillet radius must be positive (zero only at an end of its edge)".into(),
            ));
        }
        let ed = b.edges[e].clone();
        let Curve::Line { d, .. } = &ed.curve else {
            return Err(KernelError::Unsupported("variable fillets of curved edges"));
        };
        let [s1, s2] = edge_sides(b, e)?;
        if !matches!(b.faces[s1.0].surf, Surface::Plane { .. })
            || !matches!(b.faces[s2.0].surf, Surface::Plane { .. })
        {
            return Err(KernelError::Unsupported(
                "variable fillets between curved faces",
            ));
        }
        let mut pts: Vec<(f64, f64)> = law.radii.clone();
        pts.sort_by(|a, c| a.0.total_cmp(&c.0));
        if pts.len() == 1 {
            pts = vec![(0.0, pts[0].1), (1.0, pts[0].1)];
        }
        if pts[0].0 > 0.0 {
            pts.insert(0, (0.0, pts[0].1));
        }
        if pts.last().unwrap().0 < 1.0 {
            let r = pts.last().unwrap().1;
            pts.push((1.0, r));
        }
        // A smooth law: its spline sampled finely (the loft passes through the sections).
        if dr.len() == law.radii.len() && law.radii.len() > 1 {
            let n = 16 * (pts.len() - 1);
            pts = (0..=n)
                .map(|i| {
                    let f = i as f64 / n as f64;
                    (f, law.radius_at_smooth(dr, f))
                })
                .collect();
        }
        let t = d.normalize();
        let len = (ed.t[1] - ed.t[0]) * d.norm();
        let p_start = ed.point(ed.t[0]);
        let (n1, w1) = face_dirs(b, s1.0, e, s1.1, ed.mid_t());
        let (n2, w2) = face_dirs(b, s2.0, e, s2.1, ed.mid_t());
        let convex = w2.dot(&n1) < 0.0;
        let _ = n2;
        let x = w1;
        let y = t.cross(&x);
        let to2 = |v: &V3| V2::new(v.dot(&x), v.dot(&y));
        let corner = Corner2 {
            u1: to2(&w1).normalize(),
            u2: to2(&w2).normalize(),
            convex,
        };
        let rmax = pts.iter().map(|p| p.1).fold(0.0, f64::max);
        let ext = rmax * 4.0 + 1.0;
        // Sections: the law's points, and one past each end with the end radius (none past an
        // end of radius zero: the round closes to the corner there, a point section).
        let mut stations: Vec<(f64, f64)> = Vec::new();
        if pts[0].1 > 0.0 {
            stations.push((-ext, pts[0].1));
        }
        stations.extend(pts.iter().map(|(f, r)| (f * len, *r)));
        if pts.last().unwrap().1 > 0.0 {
            stations.push((len + ext, pts.last().unwrap().1));
        }
        let mut sections = Vec::new();
        for (s, r) in &stations {
            let o = p_start + t * *s;
            let plane = Plane {
                origin: o,
                x_dir: nalgebra::Unit::new_normalize(x),
                normal: nalgebra::Unit::new_normalize(t),
            };
            if *r == 0.0 {
                sections.push((Vec::new(), plane));
                continue;
            }
            let (lp, _, _) = section_loop(
                &corner,
                SectionKind::Circle { r: *r },
                Src::Edge {
                    body: body.0,
                    edge: e as u64,
                },
            )?;
            sections.push((lp, plane));
        }
        let mut tk = NativeKernel::new();
        let built = super::loft_build::loft_pieces(&tk, &sections, 0)?;
        let lr = super::features::Tagged::from_built(built).into_result(&mut tk);
        let mut tool = (**tk.get(lr.bodies[0])?).clone();
        // The sides swept by the sections' straight pieces lie on the edge's faces: as planes,
        // the boolean sees them coincide.
        super::unify::planarize(&mut tool);
        // The face swept by the arcs is the fillet face.
        let mut src = vec![Vec::new(); tool.faces.len()];
        for (f, o) in &lr.history.generated {
            if let Origin::ProfileCurve { curve, .. } = o {
                // The arc is the second curve of each section loop.
                if *curve == unsourced_curve(0, 1)
                    || matches!(tool.faces[f.0 as usize].surf, Surface::Nurbs(_))
                        && is_arc_face(&tool, f.0 as usize)
                {
                    src[f.0 as usize].push(FaceSrc::New(Origin::FromEdge {
                        body,
                        edge: EdgeId(e as u64),
                    }));
                }
            }
        }
        cur = cur.apply(
            &tool,
            &src,
            if convex {
                BoolOp::Subtract
            } else {
                BoolOp::Union
            },
        )?;
    }
    if !b.solids.is_empty() && cur.body.solids.is_empty() {
        return Err(KernelError::InvalidResult {
            op: "fillet",
            why: "the fillet left an open body".into(),
        });
    }
    Ok(cur.into_result(k, body))
}

/// A loft face that isn't flat (the one the arcs swept).
fn is_arc_face(b: &Body, f: usize) -> bool {
    let face = &b.faces[f];
    let (u0, v0) = (0.5, 0.5);
    let d = face.surf.d2(u0, v0);
    d[3].norm() > tol::ROUNDOFF
}

/// The outward signed distance of a point from a face's surface.
pub(crate) fn out_dist(f: &Face, p: &P3) -> (f64, V3, P3) {
    let (u, v) = f.surf.project(p, None);
    let q = f.surf.eval(u, v);
    let n = f.surf.normal(u, v) * if f.sense { 1.0 } else { -1.0 };
    ((p - q).dot(&n), n, q)
}

/// A point on the face's surface `dist` along the face from `p`, in the plane through `p`
/// square to `t`, starting along `w` (marching along the section curve).
pub(crate) fn along_face(f: &Face, p: &P3, t: &V3, w: &V3, dist: f64) -> P3 {
    let steps = 64;
    let h = dist / steps as f64;
    let mut q = *p;
    let mut dir = *w;
    // (Each foot from the last: the march moves a sixty-fourth of the way at a time.)
    let mut foot: Option<(f64, f64)> = None;
    for _ in 0..steps {
        let mut x = q + dir * h;
        // Back onto the surface and into the plane.
        for _ in 0..4 {
            let (u, v) = f.surf.project(&x, foot);
            foot = Some((u, v));
            x = f.surf.eval(u, v);
            x -= t * (x - p).dot(t);
        }
        let step = x - q;
        if step.norm() > 1e-15 {
            dir = step.normalize();
        }
        q = x;
    }
    q
}

/// A blend tool for any edge between two faces: at samples along the edge (and past its ends)
/// the section is solved on the exact surfaces (the rolling ball's centre at r inside both faces
/// in the plane square to the edge, or the chamfer's contact points `d` along each face), and
/// the line–curve–line sections are lofted.
pub fn edge_tool_general(
    b: &Body,
    input: BodyId,
    e: usize,
    kind: &dyn Fn(f64) -> SectionKind,
    swap: bool,
    range: (f64, f64),
    extend: (bool, bool),
) -> Result<Tool> {
    chain_tool(b, input, &[(e, true)], kind, swap, range, extend)
}

/// One blend tool along a chain of edges (each run forwards or backwards), so a tangent chain's
/// blend is one smooth tool with no joints. On each edge the first face is the one whose loop
/// runs along the chain (swapped when `swap`); `range` and `extend` apply to the chain's ends.
pub fn chain_tool(
    b: &Body,
    input: BodyId,
    chain: &[(usize, bool)],
    kind: &dyn Fn(f64) -> SectionKind,
    swap: bool,
    range: (f64, f64),
    extend: (bool, bool),
) -> Result<Tool> {
    super::blend_chain::chain_tool(b, input, chain, kind, swap, range, extend)
}

/// The previous lofted chain tool (the contacts on the chain edges' own faces).
#[allow(dead_code)]
fn chain_tool_lofted(
    b: &Body,
    input: BodyId,
    chain: &[(usize, bool)],
    kind: &dyn Fn(f64) -> SectionKind,
    swap: bool,
    range: (f64, f64),
    extend: (bool, bool),
) -> Result<Tool> {
    // Faces of each edge: (first, second) with their coedge directions.
    let mut sides: Vec<[(usize, bool); 2]> = Vec::new();
    for &(e, fwd) in chain {
        let [a, c] = edge_sides(b, e)?;
        let (mut s1, mut s2) = if a.1 == fwd { (a, c) } else { (c, a) };
        if swap {
            std::mem::swap(&mut s1, &mut s2);
        }
        sides.push([s1, s2]);
    }
    let e0 = chain[0].0;
    let ed0 = &b.edges[e0];
    let tm = ed0.mid_t();
    let (n1m, _) = face_dirs(b, sides[0][0].0, e0, sides[0][0].1, tm);
    let (_, w2m) = face_dirs(b, sides[0][1].0, e0, sides[0][1].1, tm);
    let convex = w2m.dot(&n1m) < 0.0;
    let lens: Vec<f64> = chain
        .iter()
        .map(|&(e, _)| b.edges[e].curve.length(b.edges[e].t[0], b.edges[e].t[1]))
        .collect();
    let len: f64 = lens.iter().sum();
    // Stations: (edge index in the chain, fraction along it in the chain's direction).
    let size_guess0 = match kind(PI / 2.0) {
        SectionKind::Circle { r }
        | SectionKind::Conic { r, .. }
        | SectionKind::Curvature { r, .. }
        | SectionKind::Thumbweight { r, .. } => r,
        SectionKind::Chamfer { d1, d2 } => d1.max(d2),
        SectionKind::Asymmetric { r1, r2 } => r1.max(r2),
    };
    let ext_len = size_guess0 * 2.0 + 0.5;
    let mut stations: Vec<(usize, f64)> = Vec::new();
    let (ra, rb) = (range.0 * len, range.1 * len);
    let total_lo = ra - if extend.0 { ext_len } else { 0.0 };
    let total_hi = rb + if extend.1 { ext_len } else { 0.0 };
    let n_total = (((total_hi - total_lo) / 1.5).ceil() as usize).clamp(8, 160);
    let mut acc = 0.0;
    let starts: Vec<f64> = lens
        .iter()
        .map(|l| {
            let s0 = acc;
            acc += l;
            s0
        })
        .collect();
    for i in 0..=n_total {
        let s = total_lo + (total_hi - total_lo) * i as f64 / n_total as f64;
        // Which edge: clamp into the chain (extensions run on the end edges' curves).
        let mut k = starts.iter().rposition(|&st| st <= s).unwrap_or(0);
        if k >= chain.len() {
            k = chain.len() - 1;
        }
        let f = (s - starts[k]) / lens[k].max(tol::TINY);
        stations.push((k, f));
    }
    // Also a station exactly at each joint.
    for (k, &sj) in starts.iter().enumerate().take(chain.len()).skip(1) {
        if sj > total_lo && sj < total_hi {
            stations.push((k, 0.0));
        }
    }
    stations.sort_by(|a, c| {
        (starts[a.0] + a.1 * lens[a.0]).total_cmp(&(starts[c.0] + c.1 * lens[c.0]))
    });
    stations.dedup_by(|a, c| {
        ((starts[a.0] + a.1 * lens[a.0]) - (starts[c.0] + c.1 * lens[c.0])).abs() < tol::point()
    });
    let mut sections = Vec::new();
    for &(k, fr) in &stations {
        let (e, fwd) = chain[k];
        let ed = &b.edges[e];
        let [s1, s2] = sides[k];
        let (f1, f2) = (&b.faces[s1.0], &b.faces[s2.0]);
        {
            let fr = if fwd { fr } else { 1.0 - fr };
            let t = ed.t[0] + (ed.t[1] - ed.t[0]) * fr;
            let p = ed.curve.point(t);
            let tan = ed.curve.tangent(t).normalize() * if fwd { 1.0 } else { -1.0 };
            // The faces' outward normals and directions into them square to the edge at p (the
            // surfaces continue past the faces' boundaries for the extensions).
            let dirs = |f: &Face, co_fwd: bool| -> (V3, V3) {
                let (u, v) = f.surf.project(&p, None);
                let nrm = f.surf.normal(u, v) * if f.sense { 1.0 } else { -1.0 };
                let d = tan * if co_fwd == fwd { 1.0 } else { -1.0 };
                (nrm, nrm.cross(&d))
            };
            let (n1, w1) = dirs(f1, s1.1);
            let (n2, w2) = dirs(f2, s2.1);
            let phi = n1.dot(&n2).clamp(-1.0, 1.0).acos();
            let theta = w1.dot(&w2).clamp(-1.0, 1.0).acos();
            let section = kind(phi);
            let (c1, c2, curve): (P3, P3, Curve2Section) = match section {
            SectionKind::Circle { r } => {
                // Ball centre: r inside both faces (outside for a concave edge), in the plane.
                let s = if convex { -1.0 } else { 1.0 };
                let bis = (w1 + w2).normalize();
                let mut x = p + bis * (r / (theta / 2.0).sin());
                for _ in 0..50 {
                    let (d1, g1, _) = out_dist(f1, &x);
                    let (d2, g2, _) = out_dist(f2, &x);
                    // Solve d1 = s r, d2 = s r, (x − p)·tan = 0.
                    let m = nalgebra::Matrix3::from_rows(&[g1.transpose(), g2.transpose(), tan.transpose()]);
                    let rhs = V3::new(s * r - d1, s * r - d2, -(x - p).dot(&tan));
                    let Some(inv) = m.try_inverse() else { break };
                    let dx = inv * rhs;
                    x += dx;
                    if dx.norm() < 1e-13 {
                        break;
                    }
                }
                let (_, _, q1) = out_dist(f1, &x);
                let (_, _, q2) = out_dist(f2, &x);
                (q1, q2, Curve2Section::Arc(x, r))
            }
            SectionKind::Chamfer { d1, d2 } => (along_face(f1, &p, &tan, &w1, d1), along_face(f2, &p, &tan, &w2, d2), Curve2Section::Line),
            _ => return Err(KernelError::InvalidParameter("Conic, curvature and asymmetric fillets work on straight edges between flat faces".into())),
        };
            // The section's plane: through the contacts and the corner.
            let nrm = (c1 - p).cross(&(c2 - p));
            if nrm.norm() < tol::DEGENERATE {
                return Err(KernelError::InvalidGeometry {
                    op: "blend",
                    why: "the blend's section degenerates along the edge".into(),
                });
            }
            let nrm = nrm.normalize();
            let xd = (c1 - p).normalize();
            let plane = Plane {
                origin: p,
                x_dir: nalgebra::Unit::new_normalize(xd),
                normal: nalgebra::Unit::new_normalize(nrm),
            };
            let yd = plane.y_dir().into_inner();
            let to2 = |q: &P3| nalgebra::Point2::new((q - p).dot(&xd), (q - p).dot(&yd));
            let (q1, q2) = (to2(&c1), to2(&c2));
            let bis = (q1.coords.normalize() + q2.coords.normalize()).normalize();
            let size = q1.coords.norm().max(q2.coords.norm());
            let pc = nalgebra::Point2::origin() - bis * (size * 0.5 + 1e-3);
            let (mid, q1, q2): (Curve2, nalgebra::Point2<f64>, nalgebra::Point2<f64>) = match curve
            {
                Curve2Section::Line => (
                    Curve2::Line {
                        a: q1,
                        b: q2,
                        source: Some(1),
                    },
                    q1,
                    q2,
                ),
                Curve2Section::Arc(center, _r) => {
                    let cc = to2(&center);
                    let r = ((q1 - cc).norm() + (q2 - cc).norm()) * 0.5;
                    let a1 = (q1.y - cc.y).atan2(q1.x - cc.x);
                    let a2 = (q2.y - cc.y).atan2(q2.x - cc.x);
                    // The short way round.
                    let mut sw = a2 - a1;
                    while sw > PI {
                        sw -= TAU;
                    }
                    while sw < -PI {
                        sw += TAU;
                    }
                    let arc = Curve2::Arc {
                        center: cc,
                        radius: r,
                        start_angle: a1,
                        sweep: sw,
                        source: Some(1),
                    };
                    // The lines run to the arc's own ends.
                    let (s, e) = (arc.start(), arc.end());
                    (arc, s, e)
                }
            };
            let curves = [
                Curve2::Line {
                    a: pc,
                    b: q1,
                    source: Some(0),
                },
                mid,
                Curve2::Line {
                    a: q2,
                    b: pc,
                    source: Some(2),
                },
            ];
            // The same three pieces in the same order at every station (lofted as they are).
            let pieces: Vec<Piece> = curves
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    super::profile::piece_of(
                        c,
                        Src::Curve {
                            region: 0,
                            curve: i as u64,
                        },
                    )
                })
                .collect::<Result<_>>()?;
            sections.push((pieces, plane));
        }
    }
    let e = e0;
    let mut tk = NativeKernel::new();
    let built = super::loft_build::loft_pieces(&tk, &sections, 0)?;
    let lr = super::features::Tagged::from_built(built).into_result(&mut tk);
    let body = (**tk.get(lr.bodies[0])?).clone();
    let mut src = vec![Vec::new(); body.faces.len()];
    for (f, o) in &lr.history.generated {
        if let Origin::ProfileCurve { curve, .. } = o
            && *curve == unsourced_curve(0, 1)
        {
            src[f.0 as usize].push(FaceSrc::New(Origin::FromEdge {
                body: input,
                edge: EdgeId(e as u64),
            }));
        }
    }
    let z = (P3::origin(), V3::zeros(), V3::zeros());
    Ok(Tool {
        body,
        src,
        convex,
        ends: [z, z],
    })
}

#[derive(Debug, Clone, Copy)]
enum Curve2Section {
    Line,
    Arc(P3, f64),
}

#[cfg(test)]
mod tests {
    use crate::native::draw::Shape;
    use crate::native::kernel::NativeKernel;
    use crate::*;

    /// A full round whose side face doesn't reach the round's radius below the middle face is
    /// refused before any boolean (it would cut through what lies under the side).
    #[test]
    fn a_full_round_needs_deep_enough_sides() {
        let mut k = NativeKernel::new();
        let bx = k.box_(10.0, 20.0, 30.0).unwrap();
        let step = k.box_at(-1.0, -1.0, -1.0, 3.0, 22.0, 28.0).unwrap();
        let Shape::Body(b) = k.bcut(&bx, &step).unwrap() else {
            unreachable!()
        };
        let faces = k.faces(b).unwrap();
        let find = |n: [f64; 3], at: f64| -> FaceId {
            let n = nalgebra::Vector3::new(n[0], n[1], n[2]);
            faces
                .iter()
                .find(|f| {
                    f.plane.is_some_and(|pl| {
                        pl.normal.dot(&n) > 0.999999 && (pl.origin.coords.dot(&n) - at).abs() < 1e-9
                    })
                })
                .unwrap()
                .id
        };
        let (left, top, right) = (
            find([-1.0, 0.0, 0.0], 0.0),
            find([0.0, 0.0, 1.0], 30.0),
            find([1.0, 0.0, 0.0], 10.0),
        );
        let err = k.full_round(b, left, top, right).unwrap_err();
        assert!(err.to_string().contains("too shallow"), "{err}");
    }
}
