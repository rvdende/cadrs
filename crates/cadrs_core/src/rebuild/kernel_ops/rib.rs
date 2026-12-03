//! Rebuilding the Rib feature (`crate::rib`). For each curve, a slab: the curve's wall run a
//! long way out of the plane (normal) or the strip across the plane from the curve (parallel),
//! less the parts; the rib is the piece of that left next to the curve, which the parts close
//! off. The pieces are fused and added to the parts.

use super::*;
use cadrs_kernel::{Curve2, Extent, Loop, PointClass, Profile, Region};
use cadrs_sketch::PlaneFrame;
use nalgebra::Point2;

use crate::rib::{RibDirection, RibFeature};

type V3 = [f64; 3];

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale3(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// One rib curve in its sketch's plane.
#[derive(Clone, Copy)]
enum RibCurve {
    Line(Vec2, Vec2),
    Arc(cadrs_sketch::geom::ArcGeom),
}

impl RibCurve {
    fn point(&self, t: f64) -> Vec2 {
        match *self {
            RibCurve::Line(a, b) => a + (b - a) * t,
            RibCurve::Arc(g) => {
                let a = g.start_angle + g.sweep * t;
                g.center + Vec2::new(a.cos(), a.sin()) * g.radius
            }
        }
    }
    /// The unit normal to its left at `t` (an arc counter-clockwise: towards its centre).
    fn left(&self, t: f64) -> Vec2 {
        match *self {
            RibCurve::Line(a, b) => {
                let d = (b - a).normalize();
                Vec2::new(-d.y, d.x)
            }
            RibCurve::Arc(g) => {
                let n = (g.center - self.point(t)).normalize();
                if g.sweep >= 0.0 { n } else { -n }
            }
        }
    }
}

/// A closed loop of lines through `pts`, counter-clockwise.
fn polygon(mut pts: Vec<Vec2>) -> Region {
    let area: f64 = (0..pts.len())
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum();
    if area < 0.0 {
        pts.reverse();
    }
    let p = |v: Vec2| Point2::new(v.x, v.y);
    Region {
        outer: Loop {
            curves: (0..pts.len())
                .map(|i| Curve2::Line {
                    a: p(pts[i]),
                    b: p(pts[(i + 1) % pts.len()]),
                    source: None,
                })
                .collect(),
        },
        holes: Vec::new(),
        source: None,
    }
}

/// The region between two concentric arcs of the same angles (radii `r0 < r1`; `r0` zero: a
/// sector), counter-clockwise.
fn annulus(c: Vec2, r0: f64, r1: f64, start: f64, sweep: f64) -> Region {
    let (start, sweep) = if sweep < 0.0 {
        (start + sweep, -sweep)
    } else {
        (start, sweep)
    };
    let p = |v: Vec2| Point2::new(v.x, v.y);
    let at = |r: f64, a: f64| c + Vec2::new(a.cos(), a.sin()) * r;
    let end = start + sweep;
    let mut curves = vec![
        Curve2::Arc {
            center: p(c),
            radius: r1,
            start_angle: start,
            sweep,
            source: None,
        },
        Curve2::Line {
            a: p(at(r1, end)),
            b: p(at(r0, end)),
            source: None,
        },
    ];
    if r0 > 1e-12 {
        curves.push(Curve2::Arc {
            center: p(c),
            radius: r0,
            start_angle: end,
            sweep: -sweep,
            source: None,
        });
    }
    curves.push(Curve2::Line {
        a: p(at(r0, start)),
        b: p(at(r1, start)),
        source: None,
    });
    Region {
        outer: Loop { curves },
        holes: Vec::new(),
        source: None,
    }
}

impl Rebuilder {
    pub(in crate::rebuild) fn rib(
        &mut self,
        id: FeatureId,
        x: &RibFeature,
        before: &[Feature],
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        // The parts it runs up to.
        let targets: Vec<BodyId> = state
            .parts
            .iter()
            .filter(|p| p.part.kind == PartKind::Solid)
            .filter(|p| x.parts.is_empty() || x.parts.contains(&p.part.id))
            .filter_map(|p| p.body)
            .collect();
        if targets.is_empty() {
            return Err("A rib needs a part to run up to".into());
        }
        // A length past everything: the parts' box and the curves.
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for b in &targets {
            let bb = self.kernel.bounding_box(*b).map_err(|e| e.to_string())?;
            for i in 0..3 {
                lo[i] = lo[i].min(bb.min[i]);
                hi[i] = hi[i].max(bb.max[i]);
            }
        }
        let mut curves: Vec<(RibCurve, PlaneFrame)> = Vec::new();
        for &(sketch, c) in &x.curves {
            let (g, frame) = super::advanced::sketch_of(before, sketch)
                .ok_or("The rib's sketch no longer exists")?;
            let curve = match g.curves.get(c).map(|c| &c.kind) {
                Some(CurveKind::Line { a, b }) => RibCurve::Line(g.pos(*a), g.pos(*b)),
                Some(CurveKind::Arc { .. }) => {
                    RibCurve::Arc(g.arc_geom(c).ok_or("A rib curve no longer exists")?)
                }
                Some(_) => return Err("A rib runs along lines and arcs".into()),
                None => return Err("A rib curve no longer exists".into()),
            };
            for t in [0.0, 1.0] {
                let p = frame.to_world(curve.point(t));
                for i in 0..3 {
                    lo[i] = lo[i].min(p[i]);
                    hi[i] = hi[i].max(p[i]);
                }
            }
            curves.push((curve, frame));
        }
        let far = 2.0 * (0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum::<f64>().sqrt() + 10.0;
        let op = id.0;
        let mut made: Vec<(BodyId, BodyNames)> = Vec::new();
        let mut fail = None;
        for (curve, frame) in curves {
            match self.rib_piece(state, op, x, curve, &frame, &targets, far) {
                Ok(m) => made.push(m),
                Err(e) => {
                    fail = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = fail {
            for (b, _) in &made {
                self.kernel.release(*b);
            }
            return Err(e);
        }
        let tool = self.fuse_made(op, "Rib", made)?;
        let merge = Merge {
            op: if x.merge {
                BooleanOp::Add
            } else {
                BooleanOp::New
            },
            merge_all: x.merge && x.parts.is_empty(),
            scope: &x.parts,
            scope_set: false,
            surface: false,
        };
        let geoms = state.geoms.clone();
        self.combine(id, &merge, tool, state, geoms)
    }

    /// The rib of one curve: its slab less the parts, the piece next to the curve. The side
    /// asked for, else the other when only that one meets the parts.
    #[allow(clippy::too_many_arguments)]
    fn rib_piece(
        &mut self,
        state: &State,
        op: cadrs_kernel::OpId,
        x: &RibFeature,
        curve: RibCurve,
        frame: &PlaneFrame,
        targets: &[BodyId],
        far: f64,
    ) -> Result<(BodyId, BodyNames), String> {
        let curve = match curve {
            RibCurve::Line(a, b) if x.extend => {
                let (a, b) = (
                    self.run_on(frame, b, a, targets, far),
                    self.run_on(frame, a, b, targets, far),
                );
                RibCurve::Line(a, b)
            }
            c => c,
        };
        let sides = if x.flip { [-1.0, 1.0] } else { [1.0, -1.0] };
        let mut last = String::new();
        for side in sides {
            match self.rib_side(state, op, x, curve, frame, targets, far, side) {
                Ok(Some(m)) => return Ok(m),
                Ok(None) => last = "The rib meets no part on either side of its curve".into(),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Where a line from `from` through `to` meets the parts past `to` (a little into them),
    /// else `to`. A point already in a part stays.
    fn run_on(
        &self,
        frame: &PlaneFrame,
        from: Vec2,
        to: Vec2,
        targets: &[BodyId],
        far: f64,
    ) -> Vec2 {
        let d = (to - from).normalize();
        let p = frame.to_world(to);
        let o = Point3::from(p);
        let dir3 = Vector3::from(add3(scale3(frame.u, d.x), scale3(frame.v, d.y)));
        let mut best: Option<f64> = None;
        for b in targets {
            if matches!(self.kernel.classify(*b, o, 1e-7), Ok(PointClass::Inside)) {
                return to;
            }
            if let Ok(hits) = self.kernel.ray_hits(*b, o, dir3)
                && let Some(h) = hits.iter().find(|h| h.t > 1e-9 && h.t < far)
            {
                best = Some(best.map_or(h.t, |t: f64| t.min(h.t)));
            }
        }
        match best {
            // A little past the face, so the slab overlaps the part there.
            Some(t) => to + d * (t + 1e-3),
            None => to,
        }
    }

    /// The rib of one curve run to one side (`side` 1: the plane's normal, or the curve's
    /// left; -1: the other), or `None` when that side meets no part.
    #[allow(clippy::too_many_arguments)]
    fn rib_side(
        &mut self,
        state: &State,
        op: cadrs_kernel::OpId,
        x: &RibFeature,
        curve: RibCurve,
        frame: &PlaneFrame,
        targets: &[BodyId],
        far: f64,
        side: f64,
    ) -> Result<Option<(BodyId, BodyNames)>, String> {
        let t = x.thickness;
        let n = frame.normal();
        let plane_at = |off: f64| {
            let mut f = *frame;
            f.origin = add3(frame.origin, scale3(n, off));
            super::advanced::kernel_plane(&f)
        };
        // The slab, a point in it beside the curve, and one at its far end.
        let eps = (t * 0.25).min(1e-2);
        let (profile, depth, near, end) = match x.direction {
            RibDirection::Parallel => {
                let region = match curve {
                    RibCurve::Line(a, b) => {
                        let s = curve.left(0.5) * side;
                        polygon(vec![a, b, b + s * far, a + s * far])
                    }
                    RibCurve::Arc(g) => {
                        // Left of a counter-clockwise arc is in towards its centre.
                        let inward = (g.sweep >= 0.0) == (side > 0.0);
                        if inward {
                            annulus(g.center, 0.0, g.radius, g.start_angle, g.sweep)
                        } else {
                            annulus(g.center, g.radius, g.radius + far, g.start_angle, g.sweep)
                        }
                    }
                };
                let s = curve.left(0.5) * side;
                let mid = curve.point(0.5);
                let far_end = match curve {
                    RibCurve::Arc(g) if (g.sweep >= 0.0) == (side > 0.0) => g.center + s * eps,
                    _ => mid + s * (far - eps),
                };
                (
                    Profile::new(plane_at(-t / 2.0), vec![region]),
                    t,
                    frame.to_world(mid + s * eps),
                    // A sector inward ends at the centre, which any part may close.
                    (!matches!(curve, RibCurve::Arc(g) if (g.sweep >= 0.0) == (side > 0.0)))
                        .then(|| frame.to_world(far_end)),
                )
            }
            RibDirection::Normal => {
                let region = match curve {
                    RibCurve::Line(a, b) => {
                        let l = curve.left(0.5) * (t / 2.0);
                        polygon(vec![a - l, b - l, b + l, a + l])
                    }
                    RibCurve::Arc(g) => {
                        if g.radius <= t / 2.0 {
                            return Err("The rib is thicker than its arc is wide".into());
                        }
                        annulus(
                            g.center,
                            g.radius - t / 2.0,
                            g.radius + t / 2.0,
                            g.start_angle,
                            g.sweep,
                        )
                    }
                };
                let base = if side > 0.0 { 0.0 } else { -far };
                let mid = frame.to_world(curve.point(0.5));
                (
                    Profile::new(plane_at(base), vec![region]),
                    far,
                    add3(mid, scale3(n, side * eps)),
                    Some(add3(mid, scale3(n, side * (far - eps)))),
                )
            }
        };
        let slab = self
            .kernel
            .extrude(&profile, Extent::Blind(depth))
            .map_err(|e| format!("Rib failed: {e}"))?;
        let cut = self
            .kernel
            .boolean(BoolOp::Subtract, slab.bodies[0], targets);
        self.kernel.release(slab.bodies[0]);
        let cut = match cut {
            Ok(c) => c,
            // Wholly inside the parts.
            Err(cadrs_kernel::KernelError::EmptyResult(_)) => return Ok(None),
            Err(e) => return Err(format!("Rib failed: {e}")),
        };
        let mut pieces: Vec<cadrs_kernel::OpResult> = Vec::new();
        for b in &cut.bodies {
            match self.kernel.split_solids(*b) {
                Ok(parts) => pieces.extend(parts),
                Err(e) => return Err(format!("Rib failed: {e}")),
            }
            self.kernel.release(*b);
        }
        let near = Point3::from(near);
        let mut found = None;
        for (i, p) in pieces.iter().enumerate() {
            if matches!(
                self.kernel.classify(p.bodies[0], near, 1e-7),
                Ok(PointClass::Inside)
            ) {
                found = Some(i);
                break;
            }
        }
        let keep = found.filter(|&i| {
            // A piece that reaches the slab's far end met no part.
            end.is_none_or(|e| {
                !matches!(
                    self.kernel
                        .classify(pieces[i].bodies[0], Point3::from(e), 1e-7),
                    Ok(PointClass::Inside)
                )
            })
        });
        let mut out = None;
        for (i, p) in pieces.iter().enumerate() {
            if Some(i) == keep {
                out = Some(
                    self.name_new(state, op, p)
                        .map_err(|e| format!("Rib failed: {e}"))?,
                );
            } else {
                for b in &p.bodies {
                    self.kernel.release(*b);
                }
            }
        }
        Ok(out)
    }
}
