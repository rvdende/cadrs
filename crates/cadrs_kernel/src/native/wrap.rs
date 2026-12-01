//! A sheet wrapped onto a cylindrical face (SolidWorks' Wrap, [`crate::Kernel::wrap_sheet`]):
//! planar regions rolled onto the cylinder, lengths kept: the region point (s, z) goes to the
//! cylinder's point `s / R` radians round from `start` and `z` along the axis.
//!
//! The sheet's faces lie on the face's own cylinder, their boundaries exact in the cylinder's
//! parameters: a line of a region is a line in (u, v) (a helix, or a circle or a ruling, on the
//! cylinder), an arc an ellipse arc (its u scaled by 1/R). The edges' space curves are cubic
//! B-splines through points of those (the rolled curves are transcendental: no rational curve
//! follows them exactly) a fraction of a micron off them, which the edges' tolerances record.

use super::curve::Curve;
use super::kernel::NativeKernel;
use super::math::*;
use super::nurbs::NurbsCurve;
use super::surface::Surface;
use super::topo::{Body, Coedge, Face, Shell};
use crate::*;

fn bad(why: &str) -> KernelError {
    KernelError::InvalidParameter(why.into())
}

/// One boundary curve of a region on the cylinder: its edge's parameter range, its p-curve on
/// that range, and whether the region's loop runs along it.
struct Piece {
    t: (f64, f64),
    pc: Curve,
    fwd: bool,
}

/// [`crate::Kernel::wrap_sheet`].
pub fn wrap_sheet(k: &mut NativeKernel, spec: &WrapSheetSpec) -> Result<OpResult> {
    let b = k.get(spec.body)?.clone();
    let fi = spec.face.0 as usize;
    let face = b
        .faces
        .get(fi)
        .ok_or_else(|| bad("The face to wrap onto doesn't exist"))?;
    let Surface::Cylinder { f, r } = &face.surf else {
        return Err(bad("A wrapped sheet goes on a cylindrical face"));
    };
    let (f, r) = (*f, *r);
    let a = spec
        .axis
        .try_normalize(1e-12)
        .ok_or_else(|| bad("The wrap's axis has no direction"))?;
    // The rolled plane's (s, z) in the cylinder's (u, v): u turns the way s runs (counter-
    // clockwise about `axis`), v along it.
    let sg = if f.z.dot(&a) >= 0.0 { 1.0 } else { -1.0 };
    let d0 = spec.start - f.o;
    let (u0, v0) = (d0.dot(&f.y).atan2(d0.dot(&f.x)), d0.dot(&f.z));
    let uv = |p: P2| P2::new(u0 + sg * p.x / r, v0 + sg * p.y);
    let surf = face.surf.clone();
    let on = |q: P2| surf.eval(q.x, q.y);

    let mut sheet = Body::default();
    let size = b.bbox().diagonal().max(1.0);
    let merge = 1e-7 * size;
    let vertex = |sheet: &mut Body, p: P3| -> usize {
        match (0..sheet.verts.len()).find(|&i| (sheet.verts[i].p - p).norm() <= merge) {
            Some(i) => i,
            None => sheet.add_vertex(p),
        }
    };
    for region in &spec.regions {
        let mut loops = Vec::new();
        for (hole, lp) in
            std::iter::once((false, &region.outer)).chain(region.holes.iter().map(|h| (true, h)))
        {
            // Outer loops counter-clockwise in the rolled plane, holes clockwise; the cylinder's
            // (u, v) keeps that turn, and a face against the surface's normal turns the other
            // way.
            let area: f64 = lp
                .curves
                .iter()
                .flat_map(|c| {
                    (0..32).map(move |i| {
                        let (p, q) = (
                            c.point_at(i as f64 / 32.0),
                            c.point_at((i + 1) as f64 / 32.0),
                        );
                        p.x * q.y - q.x * p.y
                    })
                })
                .sum();
            let want_ccw = !hole == face.sense;
            let flip = (area > 0.0) != want_ccw;
            let mut cos: Vec<Coedge> = Vec::new();
            for c in &lp.curves {
                let piece = piece_of(c, &uv, r, sg);
                // The edge's space curve: a cubic through the rolled points at its parameters.
                let (t0, t1) = piece.t;
                let n = samples(c, r);
                let params: Vec<f64> = (0..=n)
                    .map(|i| t0 + (t1 - t0) * i as f64 / n as f64)
                    .collect();
                let pts: Vec<P3> = params.iter().map(|&t| on(pc_point(&piece.pc, t))).collect();
                let curve = Curve::nurbs(NurbsCurve::interpolate(&pts, &params, 3, None, None));
                let (va, vb) = (vertex(&mut sheet, pts[0]), vertex(&mut sheet, pts[n]));
                let e = sheet.add_edge(curve, t0, t1, va, vb);
                cos.push(Coedge {
                    edge: e,
                    fwd: piece.fwd,
                    pc: piece.pc,
                });
            }
            if flip {
                cos.reverse();
                for c in &mut cos {
                    c.fwd = !c.fwd;
                }
            }
            loops.push(cos);
        }
        sheet.faces.push(Face {
            surf: face.surf.clone(),
            sense: face.sense,
            loops,
        });
    }
    if sheet.faces.is_empty() {
        return Err(bad("Nothing to wrap"));
    }
    sheet.shells.push(Shell {
        faces: (0..sheet.faces.len()).collect(),
        closed: false,
    });
    sheet.fit_tolerances(1e-4 * size);
    let issues = sheet.check();
    if !issues.is_empty() {
        return Err(KernelError::InvalidResult {
            op: "wrap",
            why: issues.join("; "),
        });
    }
    let n = sheet.faces.len();
    let id = k.insert(sheet);
    Ok(OpResult {
        bodies: vec![id],
        history: History {
            generated: (0..n)
                .map(|i| {
                    (
                        FaceId(i as u64),
                        Origin::StartCap {
                            region: spec.regions[i].source.unwrap_or(i as u64),
                        },
                    )
                })
                .collect(),
            ..Default::default()
        },
    })
}

/// How many points the space curve goes through: a few per degree of the cylinder its rolled
/// length spans, more round tight arcs.
fn samples(c: &Curve2, r: f64) -> usize {
    let mut len = 0.0;
    let mut p = c.point_at(0.0);
    for i in 1..=64 {
        let q = c.point_at(i as f64 / 64.0);
        len += (q - p).norm();
        p = q;
    }
    let tight = match c {
        Curve2::Arc { radius, .. } | Curve2::Circle { radius, .. } => radius.abs().min(r),
        Curve2::Line { .. } => r,
        _ => r / 4.0,
    };
    ((len / (tight * 2f64.to_radians())).ceil() as usize).clamp(16, 20_000)
}

/// A p-curve's point at t.
fn pc_point(pc: &Curve, t: f64) -> P2 {
    let p = pc.point(t);
    P2::new(p.x, p.y)
}

/// A region curve's p-curve on the cylinder: exact for lines and arcs (their own parameters:
/// the line's 0 to 1, the arc's angle), else the p-curve of its rolled points (by 0 to 1).
fn piece_of(c: &Curve2, uv: &dyn Fn(P2) -> P2, r: f64, sg: f64) -> Piece {
    let p3 = |q: P2| P3::new(q.x, q.y, 0.0);
    match *c {
        Curve2::Line { a, b, .. } => {
            let (qa, qb) = (uv(a), uv(b));
            Piece {
                t: (0.0, 1.0),
                pc: Curve::Line {
                    o: p3(qa),
                    d: V3::new(qb.x - qa.x, qb.y - qa.y, 0.0),
                },
                fwd: true,
            }
        }
        Curve2::Arc {
            center,
            radius,
            start_angle,
            sweep,
            ..
        } => {
            let pc = Curve::Ellipse {
                c: p3(uv(center)),
                x: V3::new(sg, 0.0, 0.0),
                y: V3::new(0.0, sg, 0.0),
                a: radius / r,
                b: radius,
            };
            let (t0, t1) = (start_angle, start_angle + sweep);
            Piece {
                t: (t0.min(t1), t0.max(t1)),
                pc,
                fwd: sweep >= 0.0,
            }
        }
        // (Its own way round: the loop's turn decides the travel.)
        Curve2::Circle { center, radius, .. } => Piece {
            t: (0.0, std::f64::consts::TAU),
            pc: Curve::Ellipse {
                c: p3(uv(center)),
                x: V3::new(sg, 0.0, 0.0),
                y: V3::new(0.0, sg, 0.0),
                a: radius.abs() / r,
                b: radius.abs(),
            },
            fwd: true,
        },
        _ => {
            // A B-spline p-curve through the rolled points (by the curve's 0 to 1).
            let n = 256;
            let params: Vec<f64> = (0..=n).map(|i| i as f64 / n as f64).collect();
            let pts: Vec<P3> = params.iter().map(|&t| p3(uv(c.point_at(t)))).collect();
            Piece {
                t: (0.0, 1.0),
                pc: Curve::nurbs(NurbsCurve::interpolate(&pts, &params, 3, None, None)),
                fwd: true,
            }
        }
    }
}
