//! Surfacing (Onshape's Thicken, Fill, sewing) and Simplify.
//!
//! - **Thicken**: each face (of a surface body, a picked face, a sketch region's face) swept
//!   along its normal (and the other way), the slabs united. Planar faces are swept exactly; a
//!   cylinder's band is the ring between the radii.
//! - **Fill**: the boundary chained into a closed loop; a planar loop is filled with its plane,
//!   four (or three) curves with a Coons patch (bilinearly blended boundaries, sampled and
//!   interpolated by a B-spline surface).
//! - **Sew**: the faces of surface bodies glued along coincident edges into one closed shell.
//! - **Simplify**: faces on the same surface and edges on the same curve merged.

use std::sync::Arc;

use super::build::fix_senses;
use super::curve::Curve;
use super::features::Tagged;
use super::kernel::NativeKernel;
use super::math::*;
use super::nurbs::{NurbsCurve, NurbsSurface};
use super::surface::Surface;
use super::sweep::path::{Seg, chain, path_segments};
use super::tol;
use super::topo::{Body, Coedge, Edge, Face, Shell};
use crate::*;

fn invalid(why: &str) -> KernelError {
    KernelError::InvalidParameter(why.into())
}

/// One face as a body of its own (a sheet).
fn face_body(b: &Body, f: usize) -> Body {
    super::kernel::subset(b, &[f], false)
}

/// A face swept `d` along its outward normal (negative: the other way).
fn slab(face: &Body, d: f64) -> Result<Body> {
    let f = &face.faces[0];
    match &f.surf {
        Surface::Plane { f: fr } => {
            let n = fr.x.cross(&fr.y) * if f.sense { 1.0 } else { -1.0 };
            let plane = Plane {
                origin: fr.o,
                x_dir: nalgebra::Unit::new_normalize(fr.x),
                normal: nalgebra::Unit::new_normalize(n),
            };
            let mut k = NativeKernel::new();
            let id = k.insert(face.clone());
            let mf = super::features::face_as_profile(
                &k,
                &Profile::new(plane, vec![]),
                &FaceInput {
                    body: id,
                    face: FaceId(0),
                    source: 0,
                },
            )?;
            let dir = if d >= 0.0 { n } else { -n };
            let kind = super::sweep::Prism { plane, dir };
            Ok(super::sweep::sweep_full(&[mf], &[], &kind, 0.0, d.abs(), false, true)?.body)
        }
        _ => super::offset::slab::face_slab(face, 0, d),
    }
}

pub fn thicken(k: &mut NativeKernel, spec: &ThickenSpec) -> Result<OpResult> {
    if !(spec.along >= 0.0 && spec.against >= 0.0 && spec.along + spec.against > tol::point()) {
        return Err(invalid("The thickness must be greater than zero"));
    }
    let mut sheets: Vec<Body> = Vec::new();
    for b in &spec.bodies {
        let body = k.get(*b)?;
        for f in 0..body.faces.len() {
            sheets.push(face_body(body, f));
        }
    }
    for fi in &spec.faces {
        let body = k.get(fi.body)?;
        if fi.face.0 as usize >= body.faces.len() {
            return Err(invalid("A face to thicken no longer exists"));
        }
        sheets.push(face_body(body, fi.face.0 as usize));
    }
    for p in &spec.profiles {
        let regions = super::profile::regions(p)?;
        let mf = super::profile::merge_regions(&regions)?;
        // The region's face: the start cap of a thin prism.
        let kind = super::sweep::Prism {
            plane: p.plane,
            dir: p.plane.normal.into_inner(),
        };
        let built = super::sweep::sweep_full(&mf, &[], &kind, 0.0, 1.0, false, true)?;
        for (f, o) in &built.origins {
            if let Origin::StartCap { .. } = o {
                let mut fb = face_body(&built.body, *f);
                // The cap faces down (outward of the prism); thicken along the plane's normal.
                Body::reverse_face(&mut fb.faces[0]);
                sheets.push(fb);
            }
        }
    }
    if sheets.is_empty() {
        return Err(invalid("Select surfaces or faces to thicken"));
    }
    // Faces that sew into one sheet with flat open ends: shelled as the solid they bound.
    if sheets.len() > 1
        && let Some(r) = thicken_sheet(k, &sheets, spec)
    {
        return Ok(r);
    }
    let mut acc: Option<Body> = None;
    for s in &sheets {
        // A whole band of a surface of revolution thickened both ways: one slab from one
        // side to the other, not two united.
        if spec.along > tol::ROUNDOFF
            && spec.against > tol::ROUNDOFF
            && let Some(sl) = super::offset::slab::band_slab(s, 0, -spec.against, spec.along)
        {
            acc = Some(match acc {
                None => sl,
                Some(a) => super::boolean::boolean_bodies(&a, &sl, BoolOp::Union)?.body,
            });
            continue;
        }
        for d in [spec.along, -spec.against] {
            if d.abs() < tol::ROUNDOFF {
                continue;
            }
            let sl = slab(s, d)?;
            acc = Some(match acc {
                None => sl,
                Some(a) => super::boolean::boolean_bodies(&a, &sl, BoolOp::Union)?.body,
            });
        }
    }
    let mut body = acc.ok_or_else(|| invalid("The thickness must be greater than zero"))?;
    // The gaps the faces' slabs leave where the sheet bends away from the side they go to,
    // filled: rounded, or mitred.
    if sheets.len() > 1 {
        for fill in crease_fills(k, &sheets, spec)? {
            body = super::boolean::boolean_bodies(&body, &fill, BoolOp::Union)?.body;
        }
    }
    let n = body.faces.len();
    let t = Tagged {
        body,
        tags: (0..n)
            .map(|i| {
                vec![Origin::ProfileCurve {
                    region: spec.source,
                    curve: i as u64,
                }]
            })
            .collect(),
    };
    Ok(t.into_result(k))
}

/// The strip that leaves a one-face sheet along `edge` of it: from the edge, `width` along the
/// face's own tangent there, away from the face. A face whose surface ends at the edge runs
/// on in it. Its surface faces as the face's does along the edge.
fn tangent_strip(sheet: &Body, edge: &super::topo::Edge, width: f64) -> Result<Body> {
    const STATIONS: usize = 32;
    let face = &sheet.faces[0];
    let unsupported = || KernelError::Unsupported("a mitred join at this face's edge");
    // Away from the face: against the way to its middle, from the edge's middle.
    let (middle, _) = face_normal(sheet, 0).ok_or_else(unsupported)?;
    let at = |t: f64| -> Option<(P3, V3, V3)> {
        let p = edge.curve.point(t);
        let (u, v) = face.surf.project(&p, None);
        let n = face.surf.normal(u, v).try_normalize(tol::TINY)?;
        let out = edge.curve.tangent(t).cross(&n).try_normalize(tol::TINY)?;
        Some((p, n, out))
    };
    let tm = 0.5 * (edge.t[0] + edge.t[1]);
    let (pm, nm, om) = at(tm).ok_or_else(unsupported)?;
    let away = if om.dot(&(middle - pm)) > 0.0 {
        -1.0
    } else {
        1.0
    };
    let params: Vec<f64> = (0..=STATIONS)
        .map(|i| edge.t[0] + (edge.t[1] - edge.t[0]) * i as f64 / STATIONS as f64)
        .collect();
    let mut near = Vec::new();
    let mut far = Vec::new();
    for &t in &params {
        let (p, _, out) = at(t).ok_or_else(unsupported)?;
        near.push(p);
        far.push(p + out * (away * width));
    }
    let curve = |pts: &[P3]| super::nurbs::NurbsCurve::interpolate(pts, &params, 3, None, None);
    let ruled = |a: &[P3], b: &[P3]| {
        Surface::Nurbs(std::sync::Arc::new(super::loft_build::skin(
            &[curve(a), curve(b)],
            &[0.0, 1.0],
        )))
    };
    // (Ruled from the edge out, or from out to the edge: whichever faces as the face does.)
    let mut surf = ruled(&near, &far);
    if surf.normal(tm, 0.5).dot(&nm) < 0.0 {
        surf = ruled(&far, &near);
    }
    super::face_build::face_from_surface(&surf, None)
}

/// Whether a surface is turned about the axis through `c` along `z`: a plane square to it, or
/// a cylinder, cone, sphere or torus about it. Its section in every half-plane through the
/// axis is then the same.
fn turned_about(s: &Surface, c: &P3, z: &V3) -> bool {
    let on_axis = |o: &P3| (o - c).cross(z).norm() <= tol::point();
    let along = |d: &V3| d.cross(z).norm() <= tol::ANGULAR * d.norm();
    match s {
        Surface::Plane { f } => along(&f.x.cross(&f.y)),
        Surface::Cylinder { f, .. } | Surface::Cone { f, .. } | Surface::Torus { f, .. } => {
            on_axis(&f.o) && along(&f.z)
        }
        Surface::Sphere { f, .. } => on_axis(&f.o),
        _ => false,
    }
}

/// The solids filling the gaps between the slabs of a sheet's faces (each swept along its normal
/// by `spec.along`, and against it by `spec.against`) where two flat faces meet along a straight
/// crease and the sheet bends away from the side the slabs go to: the wedge between the slabs'
/// sides there, out to the cylinder of the thickness about the crease (rounded: the points that
/// near the crease), or to where the moved faces meet (`spec.sharp`: a mitre). Where the sheet
/// bends toward that side the slabs overlap, and their union trims them.
fn crease_fills(k: &mut NativeKernel, sheets: &[Body], spec: &ThickenSpec) -> Result<Vec<Body>> {
    let mut all = Body::default();
    let mut normals: Vec<V3> = Vec::new();
    for s in sheets {
        all.append(s);
        let Some((_, n)) = face_normal(s, 0) else {
            return Ok(Vec::new());
        };
        normals.push(n);
    }
    let Ok(sewn) = sew_faces(all, tol::point()) else {
        return Ok(Vec::new());
    };
    // Faces whose normals don't agree on a side of the sheet (a box's walls facing in and its
    // lid out) each go their own way, their slabs not joined.
    if sewn.faces.len() != sheets.len() {
        return Ok(Vec::new());
    }
    let agree = (0..sewn.faces.len())
        .filter(|&f| face_normal(&sewn, f).is_some_and(|(_, n)| n.dot(&normals[f]) > 0.0))
        .count();
    if agree != 0 && agree != sewn.faces.len() {
        return Ok(Vec::new());
    }
    let ef = sewn.edge_faces();
    let bb = sewn.bbox();
    let mut out = Vec::new();
    for (e, faces) in ef.iter().enumerate() {
        let &[f1, f2] = faces else {
            continue;
        };
        let edge = &sewn.edges[e];
        if f1 == f2 || edge.degenerate {
            continue;
        }
        let planar = |f: usize| matches!(sewn.faces[f].surf, Surface::Plane { .. });
        if !matches!(edge.curve, Curve::Line { .. }) || !planar(f1) || !planar(f2) {
            // A crease along a curve, or between curved faces: no fill is made for it. Where
            // the sheet bends away from a thickened side there (each face behind the other's
            // moving side, as below, at the crease's middle), the slabs would leave a notch
            // the offset fills: an error, not that body.
            let tm = 0.5 * (edge.t[0] + edge.t[1]);
            let (m, dir) = (edge.curve.point(tm), edge.curve.tangent(tm));
            let at = |f: usize| -> Option<(V3, V3)> {
                let face = &sheets[f].faces.first()?;
                let (u, v) = face.surf.project(&m, None);
                let n = (face.surf.normal(u, v) * if face.sense { 1.0 } else { -1.0 })
                    .try_normalize(tol::TINY)?;
                let (c, _) = face_normal(&sewn, f)?;
                let t = dir.cross(&n).try_normalize(tol::TINY)?;
                Some((n, if t.dot(&(c - m)) < 0.0 { -t } else { t }))
            };
            // A crease round a circle between faces turned about its axis (a floor and the
            // wall round it, a cone on a cylinder): the gap is the same all the way round, the
            // straight crease's kite or sector turned about the axis.
            if let Curve::Circle { c, x, y, .. } = &edge.curve
                && let Some(z) = x.cross(y).try_normalize(tol::TINY)
                && turned_about(&sewn.faces[f1].surf, c, &z)
                && turned_about(&sewn.faces[f2].surf, c, &z)
            {
                let (t0, t1) = (edge.t[0].min(edge.t[1]), edge.t[0].max(edge.t[1]));
                let a = edge.curve.point(t0);
                let dir = edge.curve.tangent(t0).normalize();
                // Each face's outward normal at the crease's start, and the way into it there.
                let beside = |f: usize| -> Option<(V3, V3)> {
                    let face = &sheets[f].faces.first()?;
                    // (A hair into the face: at the crease itself a cone's apex or a pole
                    // would have no normal.)
                    let (centre, _) = face_normal(&sewn, f)?;
                    let (u, v) = face.surf.project(&a, None);
                    let n = (face.surf.normal(u, v) * if face.sense { 1.0 } else { -1.0 })
                        .try_normalize(tol::TINY)?;
                    let t = dir.cross(&n).try_normalize(tol::TINY)?;
                    // (Into the face: towards its own side of the crease, told a quarter of
                    // the way to its middle.)
                    let towards = a + (centre - a) * 0.25;
                    let (u2, v2) = face.surf.project(&towards, None);
                    let inside = face.surf.eval(u2, v2) - a;
                    Some((n, if t.dot(&inside) < 0.0 { -t } else { t }))
                };
                if let (Some((n1, t1v)), Some((n2, t2v))) = (beside(f1), beside(f2)) {
                    for (d, sign) in [(spec.along, 1.0), (spec.against, -1.0)] {
                        if d < tol::ROUNDOFF {
                            continue;
                        }
                        let (m1, m2) = (n1 * sign, n2 * sign);
                        if m1.dot(&t2v) >= -tol::ANGULAR || m2.dot(&t1v) >= -tol::ANGULAR {
                            continue;
                        }
                        let px = m1;
                        let py = dir.cross(&px);
                        let at2 = |p: P3| nalgebra::Point2::new((p - a).dot(&px), (p - a).dot(&py));
                        let l = |p: P3, q: P3| Curve2::Line {
                            a: at2(p),
                            b: at2(q),
                            source: None,
                        };
                        let curves = if spec.sharp {
                            let corner = a + (m1 + m2) * (d / (1.0 + m1.dot(&m2)));
                            let pts = [a, a + m1 * d, corner, a + m2 * d];
                            (0..4).map(|i| l(pts[i], pts[(i + 1) % 4])).collect()
                        } else {
                            // The sector about the crease from one moved face to the other.
                            let to = m2.dot(&py).atan2(m2.dot(&px));
                            vec![
                                l(a, a + m1 * d),
                                Curve2::arc(nalgebra::Point2::origin(), d, 0.0, to),
                                l(a + m2 * d, a),
                            ]
                        };
                        let plane = Plane {
                            origin: a,
                            x_dir: nalgebra::Unit::new_normalize(px),
                            normal: nalgebra::Unit::new_normalize(dir),
                        };
                        let region = Region {
                            outer: Loop { curves },
                            holes: vec![],
                            source: None,
                        };
                        let axis = Axis {
                            origin: *c,
                            dir: nalgebra::Unit::new_normalize(z),
                        };
                        let id = k.revolve(&Profile::new(plane, vec![region]), axis, t1 - t0)?;
                        let body = k.get(id.bodies[0])?.as_ref().clone();
                        k.release(id.bodies[0]);
                        out.push(body);
                    }
                    continue;
                }
            }
            // Any other crease, rounded: the tube of the thickness round it, less what of it
            // lies behind the sheet (the two faces' slabs the other way hold all of that: a
            // point behind the sheet near the crease is over one face or the other). What is
            // left fills the gap between the slabs and lies in them elsewhere.
            // Mitred: what lies within the thickness of both faces' surfaces run on a little
            // past the crease (each face's slab, of the face made wider): the corner between
            // the two slabs, out to where their far sides meet. For surfaces that run on
            // (a spline doesn't, past its range).
            if spec.sharp
                && let (Some((n1, t1)), Some((n2, t2))) = (at(f1), at(f2))
            {
                let mut filled = true;
                let mut fills = Vec::new();
                for (d, sign) in [(spec.along, 1.0), (spec.against, -1.0)] {
                    if d < tol::ROUNDOFF
                        || (n1 * sign).dot(&t2) >= -tol::ANGULAR_POINT.sqrt()
                        || (n2 * sign).dot(&t1) >= -tol::ANGULAR_POINT.sqrt()
                    {
                        continue;
                    }
                    let wider = |f: usize| -> Result<Body> {
                        let face = &sheets[f].faces[0];
                        let ((u0, u1), (v0, v1)) = super::heal_split::face_uv_box(&sheets[f], 0)
                            .ok_or(KernelError::Unsupported("thickening a face with no extent"))?;
                        let (mu, mv) = face.surf.metric();
                        let (gu, gv) = (3.0 * d / mu.max(tol::TINY), 3.0 * d / mv.max(tol::TINY));
                        // (No wider than a turn of a surface that comes round.)
                        let span = |lo: f64, hi: f64, g: f64, round: bool| {
                            if round && hi - lo + 2.0 * g >= std::f64::consts::TAU {
                                (lo, lo + std::f64::consts::TAU)
                            } else {
                                (lo - g, hi + g)
                            }
                        };
                        let domain = (
                            span(u0, u1, gu, face.surf.u_periodic()),
                            span(v0, v1, gv, face.surf.v_periodic()),
                        );
                        let run_on = super::face_build::face_from_surface(&face.surf, Some(domain));
                        let mut ext = match run_on {
                            Ok(ext) => ext,
                            // A surface that doesn't run on past the crease (a B-spline, at
                            // the end of its range): the strip that leaves it there along
                            // its own tangent, three thicknesses wide.
                            Err(_) => tangent_strip(&sheets[f], edge, 3.0 * d)?,
                        };
                        if ext.faces[0].sense != face.sense {
                            super::topo::Body::reverse_face(&mut ext.faces[0]);
                        }
                        slab(&ext, sign * d)
                    };
                    // (And no farther along the crease than it runs: within the tube round
                    // it, whose ends are flat across its own.)
                    let fill = wider(f1).and_then(|a| {
                        let b = wider(f2)?;
                        let both = super::boolean::boolean_bodies(&a, &b, BoolOp::Intersect)?.body;
                        let tube = super::offset::round::edge_tube(&sewn, e, 3.0 * d)?;
                        Ok(super::boolean::boolean_bodies(&both, &tube, BoolOp::Intersect)?.body)
                    });
                    match fill {
                        Ok(fill) => fills.push(fill),
                        Err(_) => filled = false,
                    }
                }
                if filled {
                    out.extend(fills);
                    continue;
                }
            }
            if !spec.sharp
                && let (Some((n1, t1)), Some((n2, t2))) = (at(f1), at(f2))
            {
                let mut filled = true;
                let mut fills = Vec::new();
                for (d, sign) in [(spec.along, 1.0), (spec.against, -1.0)] {
                    if d < tol::ROUNDOFF
                        || (n1 * sign).dot(&t2) >= -tol::ANGULAR_POINT.sqrt()
                        || (n2 * sign).dot(&t1) >= -tol::ANGULAR_POINT.sqrt()
                    {
                        continue;
                    }
                    let fill = super::offset::round::edge_tube(&sewn, e, d).and_then(|tube| {
                        [f1, f2].into_iter().try_fold(tube, |acc, f| {
                            let behind = slab(&sheets[f], -sign * d)?;
                            Ok(
                                super::boolean::boolean_bodies(&acc, &behind, BoolOp::Subtract)?
                                    .body,
                            )
                        })
                    });
                    match fill {
                        Ok(fill) => fills.push(fill),
                        Err(_) => filled = false,
                    }
                }
                if filled {
                    out.extend(fills);
                    continue;
                }
            }
            if let (Some((n1, t1)), Some((n2, t2))) = (at(f1), at(f2)) {
                let away =
                    [(spec.along, 1.0), (spec.against, -1.0)]
                        .into_iter()
                        .any(|(d, sign)| {
                            d >= tol::ROUNDOFF
                                && (n1 * sign).dot(&t2) < -tol::ANGULAR_POINT.sqrt()
                                && (n2 * sign).dot(&t1) < -tol::ANGULAR_POINT.sqrt()
                        });
                if away {
                    return Err(KernelError::Unsupported(
                        "thickening a sheet across a curved crease that bends away from the thickened side",
                    ));
                }
            }
            continue;
        }
        // (Each face's own normal, which its slab follows; the sewn sheet's points.)
        let (Some((c1, _)), Some((c2, _))) = (face_normal(&sewn, f1), face_normal(&sewn, f2))
        else {
            continue;
        };
        let (n1, n2) = (normals[f1], normals[f2]);
        let (a, b) = (edge.curve.point(edge.t[0]), edge.curve.point(edge.t[1]));
        let len = (b - a).norm();
        if len <= tol::point() {
            continue;
        }
        let dir = (b - a) / len;
        let (n1, n2) = (n1.normalize(), n2.normalize());
        // Into each face, square to the crease.
        let into = |c: P3, n: V3| {
            let t = dir.cross(&n);
            if t.dot(&(c - a)) < 0.0 { -t } else { t }
        };
        let (t1, t2) = (into(c1, n1), into(c2, n2));
        for (d, sign) in [(spec.along, 1.0), (spec.against, -1.0)] {
            if d < tol::ROUNDOFF {
                continue;
            }
            let (m1, m2) = (n1 * sign, n2 * sign);
            // Bends away: each face lies behind the other's moving side.
            if m1.dot(&t2) >= -tol::ANGULAR || m2.dot(&t1) >= -tol::ANGULAR {
                continue;
            }
            let fill = if spec.sharp {
                // The kite a, a + d·m1, the mitre corner, a + d·m2, along the crease.
                let corner = a + (m1 + m2) * (d / (1.0 + m1.dot(&m2)));
                let x = m1;
                let y = dir.cross(&x);
                let at = |p: P3| nalgebra::Point2::new((p - a).dot(&x), (p - a).dot(&y));
                let pts = [a, a + m1 * d, corner, a + m2 * d];
                let l = |p: P3, q: P3| Curve2::Line {
                    a: at(p),
                    b: at(q),
                    source: None,
                };
                let plane = Plane {
                    origin: a,
                    x_dir: nalgebra::Unit::new_normalize(x),
                    normal: nalgebra::Unit::new_normalize(dir),
                };
                let region = Region {
                    outer: Loop {
                        curves: (0..4).map(|i| l(pts[i], pts[(i + 1) % 4])).collect(),
                    },
                    holes: vec![],
                    source: None,
                };
                let id = k.extrude(&Profile::new(plane, vec![region]), Extent::Blind(len))?;
                let body = k.get(id.bodies[0])?.as_ref().clone();
                k.release(id.bodies[0]);
                body
            } else {
                let id = k.primitive(&Primitive::Cylinder {
                    base: a,
                    axis: nalgebra::Unit::new_normalize(dir),
                    radius: d,
                    height: len,
                })?;
                let mut body = k.get(id.bodies[0])?.as_ref().clone();
                k.release(id.bodies[0]);
                for m in [m1, m2] {
                    let half = super::ops::half_space_box(a, m, &bb)?;
                    body = super::boolean::boolean_bodies(&body, &half, BoolOp::Intersect)?.body;
                }
                body
            };
            out.push(fill);
        }
    }
    Ok(out)
}

/// A face's normal at an interior point (oriented by its sense), with that point.
fn face_normal(b: &Body, f: usize) -> Option<(P3, V3)> {
    let (_, c) = super::mass::face_area(b, f);
    let face = &b.faces[f];
    let (u, v) = face.surf.project(&c, None);
    let n = face.surf.normal(u, v) * if face.sense { 1.0 } else { -1.0 };
    Some((face.surf.eval(u, v), n))
}

/// Thickens faces that sew into one connected sheet whose free edges close in flat loops: the
/// sheet capped across those loops bounds a solid, which is shelled (inwards or outwards, as
/// the faces' normals point) without its caps. None when that doesn't apply.
fn thicken_sheet(k: &mut NativeKernel, sheets: &[Body], spec: &ThickenSpec) -> Option<OpResult> {
    let mut all = Body::default();
    let mut normals: Vec<(P3, V3)> = Vec::new();
    for s in sheets {
        all.append(s);
        normals.push(face_normal(s, 0)?);
    }
    let sewn = sew_faces(all, tol::point()).ok()?;
    if sewn.faces.len() != sheets.len() {
        return None;
    }
    // One connected sheet.
    let ef = sewn.edge_faces();
    let mut comp = vec![usize::MAX; sewn.faces.len()];
    let mut stack = vec![0usize];
    comp[0] = 0;
    while let Some(f) = stack.pop() {
        for c in sewn.faces[f].loops.iter().flatten() {
            for &g in &ef[c.edge] {
                if comp[g] == usize::MAX {
                    comp[g] = 0;
                    stack.push(g);
                }
            }
        }
    }
    if comp.contains(&usize::MAX) {
        return None;
    }
    // Orienting may have flipped faces. Picked faces whose normals don't agree on a side of the
    // sheet (a box's walls facing out and its lid in) are each thickened along their own normal,
    // as OCCT did, by the slabs below.
    let agree: usize = (0..sewn.faces.len())
        .filter(|&f| face_normal(&sewn, f).is_some_and(|(_, n)| n.dot(&normals[f].1) > 0.0))
        .count();
    if agree != 0 && agree != sewn.faces.len() {
        return None;
    }
    let along_is_sewn = agree == sewn.faces.len();
    let n = sewn.faces.len();
    let id = k.insert(sewn);
    let tool = super::ops::face_tool(
        k,
        id,
        &(0..n as u64).map(FaceId).collect::<Vec<_>>(),
        spec.source,
    )
    .ok()?;
    let tid = tool.bodies[0];
    let caps: Vec<FaceId> = tool
        .history
        .generated
        .iter()
        .filter(|(_, o)| matches!(o, Origin::StartCap { .. }))
        .map(|(f, _)| *f)
        .collect();
    if caps.is_empty() {
        return None;
    }
    // Whether the sewn sheet's normals point out of the capped solid.
    let solid = k.get(tid).ok()?.clone();
    let sewn_b = k.get(id).ok()?.clone();
    let (p, nsheet) = face_normal(&sewn_b, 0)?;
    let fi = (0..solid.faces.len())
        .find(|&f| {
            !caps.contains(&FaceId(f as u64))
                && face_normal(&solid, f).is_some_and(|(q, _)| (q - p).norm() < tol::point())
        })
        .unwrap_or(0);
    let (_, nsolid) = face_normal(&solid, fi)?;
    let sheet_out = nsheet.dot(&nsolid) > 0.0;
    let along_out = sheet_out == along_is_sewn;
    let mut parts: Vec<BodyId> = Vec::new();
    for (d, out) in [(spec.along, along_out), (spec.against, !along_out)] {
        if d < tol::ROUNDOFF {
            continue;
        }
        let r = super::offset::round::shell(
            k,
            tid,
            &ShellSpec {
                remove: caps.clone(),
                thickness: d,
                outward: out,
                hollow: false,
                sharp: spec.sharp,
                nothing_hollowed: Default::default(),
            },
        )
        .map_err(|e| {
            if crate::native::env_flag!("CADRS_SHELL_DEBUG") {
                eprintln!("thicken: the capped sheet's shell: {e}");
            }
            e
        })
        .ok()?;
        parts.push(r.bodies[0]);
    }
    let body = match parts.as_slice() {
        [a] => k.get(*a).ok()?.as_ref().clone(),
        [a, b] => {
            super::boolean::boolean_bodies(k.get(*a).ok()?, k.get(*b).ok()?, BoolOp::Union)
                .ok()?
                .body
        }
        _ => return None,
    };
    if body.solids.len() != 1 {
        return None;
    }
    let nf = body.faces.len();
    let t = Tagged {
        body,
        tags: (0..nf)
            .map(|i| {
                vec![Origin::ProfileCurve {
                    region: spec.source,
                    curve: i as u64,
                }]
            })
            .collect(),
    };
    Some(t.into_result(k))
}

/// The best plane through points, when they lie in one (within 1e-6 of the size).
fn best_plane(pts: &[P3]) -> Option<(P3, V3)> {
    let c = P3::from(pts.iter().fold(V3::zeros(), |a, p| a + p.coords) / pts.len() as f64);
    let mut n = V3::zeros();
    for i in 0..pts.len() {
        n += (pts[i] - c).cross(&(pts[(i + 1) % pts.len()] - c));
    }
    if n.norm() < tol::DEGENERATE {
        return None;
    }
    let n = n.normalize();
    let size = pts.iter().map(|p| (p - c).norm()).fold(0.0, f64::max);
    pts.iter()
        .all(|p| (p - c).dot(&n).abs() < tol::REL_POINT * (1.0 + size))
        .then_some((c, n))
}

pub fn fill(k: &mut NativeKernel, spec: &FillSpec) -> Result<OpResult> {
    let pcs: Vec<PathCurve> = spec
        .curves
        .iter()
        .map(|c| match c {
            FillCurve::Edge { body, edge } => PathCurve::Edge {
                body: *body,
                edge: *edge,
            },
            FillCurve::Sketch { plane, curve } => PathCurve::Sketch {
                plane: *plane,
                curve: curve.clone(),
            },
        })
        .collect();
    if pcs.is_empty() {
        return Err(invalid("Select edges or curves to fill"));
    }
    let segs = path_segments(k, &pcs)?;
    let (path, closed) =
        chain(segs).map_err(|_| invalid("The boundary must be one chain of connected curves"))?;
    if !closed {
        return Err(invalid("The boundary is not closed"));
    }
    let samples: Vec<Vec<P3>> = path
        .iter()
        .map(|s| (0..=32).map(|i| point_at(s, i as f64 / 32.0)).collect())
        .collect();
    let pts: Vec<P3> = samples
        .iter()
        .flat_map(|v| v[..v.len() - 1].iter().copied())
        .collect();
    let body = match best_plane(&pts) {
        Some((c, n)) => planar_face(&path, c, n)?,
        None => coons(&path)?,
    };
    let n = body.faces.len();
    let t = Tagged {
        body,
        tags: (0..n)
            .map(|_| {
                vec![Origin::StartCap {
                    region: spec.source,
                }]
            })
            .collect(),
    };
    Ok(t.into_result(k))
}

fn point_at(s: &Seg, f: f64) -> P3 {
    let t = if s.rev {
        s.t1 + (s.t0 - s.t1) * f
    } else {
        s.t0 + (s.t1 - s.t0) * f
    };
    s.c.point(t)
}

/// A planar sheet bounded by the chained segments.
fn planar_face(path: &[Seg], c: P3, n: V3) -> Result<Body> {
    let fr = Frame::from_z(c, n);
    let surf = Surface::Plane { f: fr };
    let mut b = Body::default();
    let vs: Vec<usize> = path.iter().map(|s| b.add_vertex(s.start())).collect();
    let k = path.len();
    let mut lp = Vec::new();
    for (i, s) in path.iter().enumerate() {
        let (v0, v1) = (vs[i], vs[(i + 1) % k]);
        let (a, bb) = if s.rev { (v1, v0) } else { (v0, v1) };
        let e = b.add_edge(s.c.clone(), s.t0, s.t1, a, bb);
        let pc = super::pcurve::pcurve(&surf, &s.c, s.t0, s.t1, None);
        lp.push(Coedge {
            edge: e,
            fwd: !s.rev,
            pc,
        });
    }
    b.faces.push(Face {
        surf,
        sense: true,
        loops: vec![lp],
    });
    fix_senses(&mut b, 0..1);
    // Outward along the plane's normal by convention: flip if the loop ran the other way.
    if !b.faces[0].sense {
        Body::reverse_face(&mut b.faces[0]);
    }
    b.shells.push(Shell {
        faces: vec![0],
        closed: false,
    });
    Ok(b)
}

/// A boundary curve as one Bézier curve along its way round (its poles, start to end), where
/// it is one: a straight line, or a single polynomial span of a B-spline.
fn bezier_poles(s: &Seg) -> Option<Vec<P3>> {
    let mut poles = match &s.c {
        Curve::Line { .. } => vec![s.c.point(s.t0), s.c.point(s.t1)],
        Curve::Nurbs(n) if !n.is_rational() => {
            let (lo, hi) = (s.t0.min(s.t1), s.t0.max(s.t1));
            let span = n.restricted(lo, hi);
            if span.cps.len() != span.degree + 1 {
                return None;
            }
            let mut poles: Vec<P3> = span.cps.iter().map(super::nurbs::dehom).collect();
            if s.t0 > s.t1 {
                poles.reverse();
            }
            poles
        }
        _ => return None,
    };
    if s.rev {
        poles.reverse();
    }
    Some(poles)
}

/// A Bézier curve's poles at degree `n` (not below its own): the same curve.
fn bezier_raised(mut poles: Vec<P3>, n: usize) -> Vec<P3> {
    while poles.len() <= n {
        let d = poles.len() - 1;
        let mut up = Vec::with_capacity(d + 2);
        up.push(poles[0]);
        for i in 1..=d {
            let a = i as f64 / (d + 1) as f64;
            up.push(P3::from(
                poles[i - 1].coords * a + poles[i].coords * (1.0 - a),
            ));
        }
        up.push(poles[d]);
        poles = up;
    }
    poles
}

/// The bilinearly blended Coons patch of four polynomial curves (straight lines, single Bézier
/// spans) in closed form: the two ruled surfaces between opposite sides, less the bilinear
/// patch of the corners, are Bézier patches of the sides' degrees, and so is their sum, pole by
/// pole. Four lines give the bilinear patch of four poles; the patch fitted through sampled
/// points in general has hundreds. None for other curves (arcs, splines of several spans) or
/// sides that don't meet at the corners.
fn coons_of_polynomials(path: &[Seg]) -> Option<NurbsSurface> {
    let [s0, s1, s2, s3] = path else { return None };
    // c0(u) at v = 0, c1(v) at u = 1, c2(u) at v = 1 and c3(v) at u = 0 (the last two run
    // backwards round the boundary).
    let (c0, c1) = (bezier_poles(s0)?, bezier_poles(s1)?);
    let (mut c2, mut c3) = (bezier_poles(s2)?, bezier_poles(s3)?);
    c2.reverse();
    c3.reverse();
    let (p, q) = (c0.len().max(c2.len()) - 1, c1.len().max(c3.len()) - 1);
    if p > 9 || q > 9 {
        return None;
    }
    let (c0, c2) = (bezier_raised(c0, p), bezier_raised(c2, p));
    let (c1, c3) = (bezier_raised(c1, q), bezier_raised(c3, q));
    let (p00, p10, p01, p11) = (c0[0], c0[p], c2[0], c2[p]);
    let size = (p11 - p00).norm().max((p10 - p01).norm());
    let meet = |a: &P3, b: &P3| (a - b).norm() <= tol::REL_POINT * (1.0 + size);
    if !(meet(&c3[0], &p00) && meet(&c3[q], &p01) && meet(&c1[0], &p10) && meet(&c1[q], &p11)) {
        return None;
    }
    let cps = (0..=p)
        .map(|i| {
            let u = i as f64 / p as f64;
            (0..=q)
                .map(|j| {
                    let v = j as f64 / q as f64;
                    let across = c0[i].coords * (1.0 - v) + c2[i].coords * v;
                    let along = c3[j].coords * (1.0 - u) + c1[j].coords * u;
                    let corners = p00.coords * ((1.0 - u) * (1.0 - v))
                        + p10.coords * (u * (1.0 - v))
                        + p01.coords * ((1.0 - u) * v)
                        + p11.coords * (u * v);
                    super::nurbs::hom(&P3::from(across + along - corners), 1.0)
                })
                .collect()
        })
        .collect();
    let clamped = |d: usize| [vec![0.0; d + 1], vec![1.0; d + 1]].concat();
    Some(NurbsSurface {
        screw: None,
        du: p,
        dv: q,
        ku: clamped(p),
        kv: clamped(q),
        cps,
    })
}

/// A Coons patch through four (or three) boundary curves.
fn coons(path: &[Seg]) -> Result<Body> {
    let m = path.len();
    if m != 4 && m != 3 {
        return Err(invalid(
            "Fill takes a planar boundary or four (or three) curves",
        ));
    }
    let side = |i: usize, s: f64| -> P3 { point_at(&path[i], s) };
    // c0(u) bottom, c1(v) right, c2(u) top reversed, c3(v) left reversed; with three curves the
    // fourth collapses to the first curve's start.
    let c0 = |u: f64| side(0, u);
    let c1 = |v: f64| side(1, v);
    let c2 = |u: f64| side(2, 1.0 - u);
    let c3 = |v: f64| {
        if m == 4 {
            side(3, 1.0 - v)
        } else {
            side(0, 0.0)
        }
    };
    let (p00, p10, p11, p01) = (c0(0.0), c0(1.0), c2(1.0), c2(0.0));
    let s = |u: f64, v: f64| -> P3 {
        let a = c0(u).coords * (1.0 - v) + c2(u).coords * v;
        let b = c3(v).coords * (1.0 - u) + c1(v).coords * u;
        let c = p00.coords * ((1.0 - u) * (1.0 - v))
            + p10.coords * (u * (1.0 - v))
            + p11.coords * (u * v)
            + p01.coords * ((1.0 - u) * v);
        P3::from(a + b - c)
    };
    let surf = match coons_of_polynomials(path) {
        Some(exact) => exact,
        None => {
            let n = 24;
            let params: Vec<f64> = (0..=n).map(|i| i as f64 / n as f64).collect();
            let rows: Vec<NurbsCurve> = params
                .iter()
                .map(|&v| {
                    NurbsCurve::interpolate(
                        &params.iter().map(|&u| s(u, v)).collect::<Vec<_>>(),
                        &params,
                        3,
                        None,
                        None,
                    )
                })
                .collect();
            // Columns through the rows' poles (all rows share their knots).
            let ncp = rows[0].cps.len();
            let mut cols: Vec<Vec<super::nurbs::H>> = Vec::new();
            let mut kv = Vec::new();
            for i in 0..ncp {
                let col: Vec<P3> = rows
                    .iter()
                    .map(|r| super::nurbs::dehom(&r.cps[i]))
                    .collect();
                let c = NurbsCurve::interpolate(&col, &params, 3, None, None);
                kv = c.knots.clone();
                cols.push(c.cps);
            }
            NurbsSurface {
                screw: None,
                du: 3,
                dv: 3,
                ku: rows[0].knots.clone(),
                kv,
                cps: cols,
            }
        }
    };
    Ok(patch_body(surf, [p00, p10, p11, p01], m == 4))
}

/// A sheet of one face on `surf` (over the unit square), its edges the surface's boundary
/// curves between `corners` (at u, v = 0 0, 1 0, 1 1, 0 1); with three sides the u = 0 side is
/// the point of the first corner.
fn patch_body(surf: NurbsSurface, corners: [P3; 4], four: bool) -> Body {
    let [p00, p10, p11, p01] = corners;
    let m = if four { 4 } else { 3 };
    // Edges: the surface's boundary iso-curves (exact on the patch).
    let iso_u = |at_v1: bool| NurbsCurve {
        degree: surf.du,
        knots: surf.ku.clone(),
        cps: surf
            .cps
            .iter()
            .map(|c| if at_v1 { c[c.len() - 1] } else { c[0] })
            .collect(),
    };
    let iso_v = |at_u1: bool| NurbsCurve {
        degree: surf.dv,
        knots: surf.kv.clone(),
        cps: if at_u1 {
            surf.cps[surf.cps.len() - 1].clone()
        } else {
            surf.cps[0].clone()
        },
    };
    let mut b = Body::default();
    let v00 = b.add_vertex(p00);
    let v10 = b.add_vertex(p10);
    let v11 = b.add_vertex(p11);
    let v01 = if m == 4 { b.add_vertex(p01) } else { v00 };
    let line2 = |o: P2, d: V2| Curve::Line {
        o: P3::new(o.x, o.y, 0.0),
        d: V3::new(d.x, d.y, 0.0),
    };
    let e0 = b.add_edge(Curve::Nurbs(Arc::new(iso_u(false))), 0.0, 1.0, v00, v10);
    let e1 = b.add_edge(Curve::Nurbs(Arc::new(iso_v(true))), 0.0, 1.0, v10, v11);
    let e2 = b.add_edge(Curve::Nurbs(Arc::new(iso_u(true))), 0.0, 1.0, v01, v11);
    let mut lp = vec![
        Coedge {
            edge: e0,
            fwd: true,
            pc: line2(P2::new(0.0, 0.0), V2::new(1.0, 0.0)),
        },
        Coedge {
            edge: e1,
            fwd: true,
            pc: line2(P2::new(1.0, 0.0), V2::new(0.0, 1.0)),
        },
        Coedge {
            edge: e2,
            fwd: false,
            pc: line2(P2::new(0.0, 1.0), V2::new(1.0, 0.0)),
        },
    ];
    if m == 4 {
        let e3 = b.add_edge(Curve::Nurbs(Arc::new(iso_v(false))), 0.0, 1.0, v00, v01);
        lp.push(Coedge {
            edge: e3,
            fwd: false,
            pc: line2(P2::new(0.0, 0.0), V2::new(0.0, 1.0)),
        });
    } else {
        let e3 = b.add_degenerate(p00, 0.0, 1.0, v00);
        lp.push(Coedge {
            edge: e3,
            fwd: false,
            pc: line2(P2::new(0.0, 0.0), V2::new(0.0, 1.0)),
        });
    }
    b.faces.push(Face {
        surf: Surface::Nurbs(Arc::new(surf)),
        sense: true,
        loops: vec![lp],
    });
    b.shells.push(Shell {
        faces: vec![0],
        closed: false,
    });
    b
}

/// `a` and `b` over [0, 1] with one degree and one knot vector (the same curves).
fn compatible(a: &NurbsCurve, b: &NurbsCurve) -> (NurbsCurve, NurbsCurve) {
    let (mut a, mut b) = (a.reparam(0.0, 1.0), b.reparam(0.0, 1.0));
    while a.degree < b.degree {
        a = a.elevated();
    }
    while b.degree < a.degree {
        b = b.elevated();
    }
    // Each curve takes the other's inner knots it lacks, as often as the other has them.
    let inner = |c: &NurbsCurve| -> Vec<f64> {
        c.knots[c.degree + 1..c.knots.len() - c.degree - 1].to_vec()
    };
    let same = |x: f64, y: f64| (x - y).abs() < 1e-9;
    let give = |from: &NurbsCurve, mut to: NurbsCurve| {
        let mut done: Vec<f64> = Vec::new();
        for u in inner(from) {
            if done.iter().any(|d| same(*d, u)) {
                continue;
            }
            done.push(u);
            let want = inner(from).iter().filter(|k| same(**k, u)).count();
            let have: Vec<f64> = inner(&to).into_iter().filter(|k| same(*k, u)).collect();
            // (At the knot's own value where the curve has it already.)
            let at = have.first().copied().unwrap_or(u);
            for _ in have.len()..want {
                to = to.insert_knot(at);
            }
        }
        to
    };
    let a2 = give(&b, a.clone());
    let b2 = give(&a2, b);
    (a2, b2)
}

/// The bilinearly blended Coons patch of four polynomial B-spline curves, exactly: with
/// opposite sides on one knot vector, the two ruled surfaces and the bilinear patch of the
/// corners are B-spline surfaces on those knots (the bilinear one by its values at the
/// Greville abscissae), and so is their sum, pole by pole. `c0(u)` at v = 0, `c1(v)` at u = 1,
/// `c2(u)` at v = 1 and `c3(v)` at u = 0, each over [0, 1].
fn coons_of_bsplines(
    c0: &NurbsCurve,
    c1: &NurbsCurve,
    c2: &NurbsCurve,
    c3: &NurbsCurve,
) -> NurbsSurface {
    let (c0, c2) = compatible(c0, c2);
    let (c1, c3) = compatible(c1, c3);
    let greville = |c: &NurbsCurve| -> Vec<f64> {
        (0..c.cps.len())
            .map(|i| c.knots[i + 1..=i + c.degree].iter().sum::<f64>() / c.degree as f64)
            .collect()
    };
    let (us, vs) = (greville(&c0), greville(&c1));
    let (nu, nv) = (c0.cps.len(), c1.cps.len());
    let (p00, p10, p01, p11) = (c0.cps[0], c0.cps[nu - 1], c2.cps[0], c2.cps[nu - 1]);
    let cps = (0..nu)
        .map(|i| {
            let u = us[i];
            (0..nv)
                .map(|j| {
                    let v = vs[j];
                    c0.cps[i] * (1.0 - v) + c2.cps[i] * v + c3.cps[j] * (1.0 - u) + c1.cps[j] * u
                        - (p00 * ((1.0 - u) * (1.0 - v))
                            + p10 * (u * (1.0 - v))
                            + p01 * ((1.0 - u) * v)
                            + p11 * (u * v))
                })
                .collect()
        })
        .collect();
    NurbsSurface {
        screw: None,
        du: c0.degree,
        dv: c1.degree,
        ku: c0.knots,
        kv: c1.knots,
        cps,
    }
}

/// A side as a polynomial B-spline: itself, or (an arc, a circle's piece) the cubic through 33
/// of its points, the same for every patch it bounds.
fn polynomial_side(b: &Bspline3) -> Result<NurbsCurve> {
    let c = NurbsCurve::from_bspline(b)?;
    if !c.is_rational() {
        return Ok(c);
    }
    let (t0, t1) = c.range();
    let params: Vec<f64> = (0..=32).map(|i| i as f64 / 32.0).collect();
    let pts: Vec<P3> = params.iter().map(|f| c.point(t0 + (t1 - t0) * f)).collect();
    Ok(NurbsCurve::interpolate(&pts, &params, 3, None, None))
}

/// A side's pieces as one curve: all raised to the highest degree among them and joined.
fn side_curve(pieces: &[Bspline3]) -> Result<NurbsCurve> {
    let mut curves: Vec<NurbsCurve> = pieces.iter().map(polynomial_side).collect::<Result<_>>()?;
    let degree = curves
        .iter()
        .map(|c| c.degree)
        .max()
        .ok_or_else(|| invalid("A side has no curve"))?;
    for c in &mut curves {
        while c.degree < degree {
            *c = c.elevated();
        }
    }
    let mut whole = curves[0].reparam(0.0, 1.0);
    for next in &curves[1..] {
        whole = whole.joined(&next.reparam(0.0, 1.0));
    }
    Ok(whole)
}

/// A curve's inner knots, each with how often it occurs.
fn inner_knots(c: &NurbsCurve) -> Vec<(f64, usize)> {
    let mut out: Vec<(f64, usize)> = Vec::new();
    for &k in &c.knots[c.degree + 1..c.knots.len() - c.degree - 1] {
        match out.last_mut() {
            Some((u, n)) if (*u - k).abs() < 1e-9 => *n += 1,
            _ => out.push((k, 1)),
        }
    }
    out
}

/// The curves at degree `degree` (not below their own) on one knot vector: the same curves.
fn unified(curves: Vec<NurbsCurve>, degree: usize) -> Vec<NurbsCurve> {
    let curves: Vec<NurbsCurve> = curves
        .into_iter()
        .map(|mut c| {
            while c.degree < degree {
                c = c.elevated();
            }
            c
        })
        .collect();
    // Every knot as often as the curve that has it most.
    let mut all: Vec<(f64, usize)> = Vec::new();
    for c in &curves {
        for (u, n) in inner_knots(c) {
            match all.iter_mut().find(|(k, _)| (*k - u).abs() < 1e-9) {
                Some((_, most)) => *most = (*most).max(n),
                None => all.push((u, n)),
            }
        }
    }
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    curves
        .into_iter()
        .map(|mut c| {
            for &(u, n) in &all {
                let have = inner_knots(&c)
                    .into_iter()
                    .find(|(k, _)| (*k - u).abs() < 1e-9);
                // (At the knot's own value where the curve has it already.)
                let (at, count) = have.unwrap_or((u, 0));
                for _ in count..n {
                    c = c.insert_knot(at);
                }
            }
            c
        })
        .collect()
}

/// A grid line as one curve: stretch `i` over [i, i + 1].
fn grid_line(stretches: &[Vec<Bspline3>]) -> Result<NurbsCurve> {
    let curves: Vec<NurbsCurve> = stretches
        .iter()
        .map(|pieces| side_curve(pieces).map(|c| c.reparam(0.0, 1.0)))
        .collect::<Result<_>>()?;
    let degree = curves.iter().map(|c| c.degree).max().unwrap_or(1);
    let mut whole: Option<NurbsCurve> = None;
    for mut c in curves {
        while c.degree < degree {
            c = c.elevated();
        }
        whole = Some(match whole {
            Some(w) => w.joined(&c),
            None => c,
        });
    }
    whole.ok_or_else(|| invalid("A grid line has no curve"))
}

/// A net of poles `[i][j]` with its u direction (the curves `i -> poles[i][j]`, one for each
/// `j`) taken to `degree` and the knots of `like`.
struct Net {
    du: usize,
    ku: Vec<f64>,
    dv: usize,
    kv: Vec<f64>,
    cps: Vec<Vec<super::nurbs::H>>,
}

impl Net {
    fn swapped(self) -> Net {
        let (nu, nv) = (self.cps.len(), self.cps[0].len());
        Net {
            du: self.dv,
            ku: self.kv,
            dv: self.du,
            kv: self.ku,
            cps: (0..nv)
                .map(|j| (0..nu).map(|i| self.cps[i][j]).collect())
                .collect(),
        }
    }

    /// Its u direction on the degree and knots that `unified` gives it with `other`'s.
    fn unified_u(self, other: &Net) -> Net {
        let degree = self.du.max(other.du);
        let nv = self.cps[0].len();
        let like = NurbsCurve {
            degree: other.du,
            knots: other.ku.clone(),
            cps: other.cps.iter().map(|c| c[0]).collect(),
        };
        let mut cols: Vec<Vec<super::nurbs::H>> = Vec::new();
        let mut ku = Vec::new();
        for j in 0..nv {
            let c = NurbsCurve {
                degree: self.du,
                knots: self.ku.clone(),
                cps: self.cps.iter().map(|c| c[j]).collect(),
            };
            let c = unified(vec![c, like.clone()], degree).swap_remove(0);
            ku = c.knots;
            cols.push(c.cps);
        }
        Net {
            du: degree,
            ku,
            dv: self.dv,
            kv: self.kv,
            cps: (0..cols[0].len())
                .map(|i| (0..nv).map(|j| cols[j][i]).collect())
                .collect(),
        }
    }
}

/// The curves through `lines[r]`'s poles `k`, for each `k`, at the parameters 0, 1, 2…: the
/// net of poles `[k][i]` and the interpolation's degree and knots.
fn across(lines: &[Vec<super::nurbs::H>]) -> Result<(Vec<Vec<super::nurbs::H>>, usize, Vec<f64>)> {
    let params: Vec<f64> = (0..lines.len()).map(|r| r as f64).collect();
    let degree = 3.min(lines.len() - 1);
    let mut knots = Vec::new();
    let mut cps = Vec::new();
    for k in 0..lines[0].len() {
        let pts: Vec<P3> = lines.iter().map(|l| super::nurbs::dehom(&l[k])).collect();
        let c = NurbsCurve::interpolate(&pts, &params, degree, None, None);
        if c.degree != degree || c.cps.len() != lines.len() {
            return Err(invalid("The grid's curves could not be blended"));
        }
        knots = c.knots;
        cps.push(c.cps);
    }
    Ok((cps, degree, knots))
}

/// The surface through every curve of a grid (Gordon's): the surface through the rows, plus
/// the one through the columns, less the one through the crossings alone, each blended across
/// with the same cubic interpolation, on common knots.
fn gordon(grid: &CurveGrid) -> Result<NurbsSurface> {
    let (m, k) = (grid.rows.len(), grid.columns.len());
    if m < 2
        || k < 2
        || grid.rows.iter().any(|r| r.len() != k - 1)
        || grid.columns.iter().any(|c| c.len() != m - 1)
    {
        return Err(invalid("A grid takes rows and columns that all cross"));
    }
    let line_set = |lines: &[Vec<Vec<Bspline3>>]| -> Result<Vec<NurbsCurve>> {
        let curves: Vec<NurbsCurve> = lines.iter().map(|l| grid_line(l)).collect::<Result<_>>()?;
        let degree = curves.iter().map(|c| c.degree).max().unwrap_or(1);
        Ok(unified(curves, degree))
    };
    let rows = line_set(&grid.rows)?;
    let columns = line_set(&grid.columns)?;
    // Through the rows: u along a row, v across them.
    let (cps, dv, kv) = across(&rows.iter().map(|c| c.cps.clone()).collect::<Vec<_>>())?;
    let s1 = Net {
        du: rows[0].degree,
        ku: rows[0].knots.clone(),
        dv,
        kv: kv.clone(),
        cps,
    };
    // Through the columns: v along a column, u across them.
    let (cps, du, ku) = across(&columns.iter().map(|c| c.cps.clone()).collect::<Vec<_>>())?;
    let s2 = Net {
        du: columns[0].degree,
        ku: columns[0].knots.clone(),
        dv: du,
        kv: ku.clone(),
        cps,
    }
    .swapped();
    // Through the crossings: row r's point at column j is its curve's at u = j.
    let crossings: Vec<Vec<super::nurbs::H>> = rows
        .iter()
        .map(|c| {
            (0..k)
                .map(|j| super::nurbs::hom(&c.point(j as f64), 1.0))
                .collect()
        })
        .collect();
    // (Along u for each row, then across the rows.)
    let along: Vec<Vec<super::nurbs::H>> = {
        let by_column: Vec<Vec<super::nurbs::H>> = (0..k)
            .map(|j| crossings.iter().map(|r| r[j]).collect())
            .collect();
        let (cps, ..) = across(&by_column)?;
        // `cps[r][i]`: row r's poles along u.
        cps
    };
    let (cps, ..) = across(&along)?;
    let t = Net {
        du,
        ku,
        dv,
        kv,
        cps,
    };
    // All three on the same degrees and knots, both ways.
    let both = |a: Net, b: &Net, c: &Net| -> Net {
        let a = a.unified_u(b).unified_u(c);
        a.swapped()
            .unified_u(&swapped_ref(b))
            .unified_u(&swapped_ref(c))
            .swapped()
    };
    let n1 = both(clone_net(&s1), &s2, &t);
    let n2 = both(clone_net(&s2), &s1, &t);
    let n3 = both(clone_net(&t), &s1, &s2);
    if n1.ku.len() != n2.ku.len()
        || n1.ku.len() != n3.ku.len()
        || n1.kv.len() != n2.kv.len()
        || n1.kv.len() != n3.kv.len()
    {
        return Err(invalid("The grid's surfaces did not line up"));
    }
    let cps = (0..n1.cps.len())
        .map(|i| {
            (0..n1.cps[0].len())
                .map(|j| {
                    let mut h = n1.cps[i][j] + n2.cps[i][j] - n3.cps[i][j];
                    h.w = 1.0;
                    h
                })
                .collect()
        })
        .collect();
    let unit = |knots: &[f64]| -> Vec<f64> {
        let (lo, hi) = (knots[0], knots[knots.len() - 1]);
        knots.iter().map(|x| (x - lo) / (hi - lo)).collect()
    };
    Ok(NurbsSurface {
        screw: None,
        du: n1.du,
        dv: n1.dv,
        ku: unit(&n1.ku),
        kv: unit(&n1.kv),
        cps,
    })
}

fn clone_net(n: &Net) -> Net {
    Net {
        du: n.du,
        ku: n.ku.clone(),
        dv: n.dv,
        kv: n.kv.clone(),
        cps: n.cps.clone(),
    }
}

fn swapped_ref(n: &Net) -> Net {
    clone_net(n).swapped()
}

/// A sheet of one face on a grid's surface (over the unit square), its boundary an edge for
/// each stretch between crossings (`nu` along u, `nv` along v), so neighbours sew on.
fn grid_body(surf: NurbsSurface, nu: usize, nv: usize) -> Body {
    let surf = Arc::new(surf);
    let line2 = |o: P2, d: V2| Curve::Line {
        o: P3::new(o.x, o.y, 0.0),
        d: V3::new(d.x, d.y, 0.0),
    };
    let mut b = Body::default();
    let mut lp = Vec::new();
    // The four sides: the surface's curve, its p-curve, how many stretches, and whether the
    // loop runs it forwards.
    let sides = [
        (
            surf.iso_v_curve(0.0),
            line2(P2::new(0.0, 0.0), V2::new(1.0, 0.0)),
            nu,
            true,
        ),
        (
            surf.iso_u_curve(1.0),
            line2(P2::new(1.0, 0.0), V2::new(0.0, 1.0)),
            nv,
            true,
        ),
        (
            surf.iso_v_curve(1.0),
            line2(P2::new(0.0, 1.0), V2::new(1.0, 0.0)),
            nu,
            false,
        ),
        (
            surf.iso_u_curve(0.0),
            line2(P2::new(0.0, 0.0), V2::new(0.0, 1.0)),
            nv,
            false,
        ),
    ];
    let mut verts: Vec<(P3, usize)> = Vec::new();
    let mut vertex = |b: &mut Body, p: P3| -> usize {
        if let Some((_, v)) = verts.iter().find(|(q, _)| (q - p).norm() < 1e-9) {
            return *v;
        }
        let v = b.add_vertex(p);
        verts.push((p, v));
        v
    };
    for (curve, pc, n, fwd) in sides {
        let curve = Arc::new(curve);
        let order: Vec<usize> = if fwd {
            (0..n).collect()
        } else {
            (0..n).rev().collect()
        };
        for i in order {
            let (t0, t1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
            let (v0, v1) = (
                vertex(&mut b, curve.point(t0)),
                vertex(&mut b, curve.point(t1)),
            );
            let e = b.add_edge(Curve::Nurbs(curve.clone()), t0, t1, v0, v1);
            lp.push(Coedge {
                edge: e,
                fwd,
                pc: pc.clone(),
            });
        }
    }
    b.faces.push(Face {
        surf: Surface::Nurbs(surf),
        sense: true,
        loops: vec![lp],
    });
    b.shells.push(Shell {
        faces: vec![0],
        closed: false,
    });
    b
}

/// The patches of a net of curves ([`CurvePatchesSpec`]), sewn along the sides they share.
pub fn curve_patches(k: &mut NativeKernel, spec: &CurvePatchesSpec) -> Result<OpResult> {
    let mut all = Body::default();
    for sides in &spec.patches {
        if !(3..=4).contains(&sides.len()) {
            return Err(invalid("A patch takes three or four curves round its edge"));
        }
        let c: Vec<NurbsCurve> = sides
            .iter()
            .map(|pieces| side_curve(pieces))
            .collect::<Result<_>>()?;
        let end = |c: &NurbsCurve, last: bool| {
            super::nurbs::dehom(&c.cps[if last { c.cps.len() - 1 } else { 0 }])
        };
        let (p00, p10) = (end(&c[0], false), end(&c[0], true));
        let (p11, p01) = (end(&c[2], false), end(&c[2], true));
        let c2 = c[2].reversed();
        let c3 = match c.get(3) {
            Some(side) => side.reversed(),
            // (The fourth side is the first corner: every pole there.)
            None => NurbsCurve {
                degree: 1,
                knots: vec![0.0, 0.0, 1.0, 1.0],
                cps: vec![super::nurbs::hom(&p00, 1.0); 2],
            },
        };
        let four = c.len() == 4;
        let p01 = if four { p01 } else { p00 };
        let surf = coons_of_bsplines(&c[0], &c[1], &c2, &c3);
        all.append(&patch_body(surf, [p00, p10, p11, p01], four));
    }
    for grid in &spec.grids {
        let surf = gordon(grid)?;
        all.append(&grid_body(
            surf,
            grid.columns.len() - 1,
            grid.rows.len() - 1,
        ));
    }
    if all.faces.is_empty() {
        return Err(invalid("No curves close a patch"));
    }
    let body = sew_faces(all, spec.tolerance)?;
    let n = body.faces.len();
    let t = Tagged {
        body,
        tags: (0..n)
            .map(|i| {
                vec![Origin::ProfileCurve {
                    region: spec.source,
                    curve: i as u64,
                }]
            })
            .collect(),
    };
    Ok(t.into_result(k))
}

/// Glues the faces of the bodies along coincident edges into one closed solid.
pub fn sew(k: &mut NativeKernel, bodies: &[BodyId], tol: f64) -> Result<OpResult> {
    let mut b = Body::default();
    for id in bodies {
        b.append(k.get(*id)?);
    }
    let b = sewn_solid(b, tol)?;
    let n = b.faces.len();
    let t = Tagged {
        body: b,
        tags: (0..n)
            .map(|i| {
                vec![Origin::ProfileCurve {
                    region: u64::MAX,
                    curve: i as u64,
                }]
            })
            .collect(),
    };
    Ok(t.into_result(k))
}

/// The faces of `b` sewn along their coincident edges (within `tol`) into solids, kept in their
/// order and turned to face out: [`sew`]'s body. Errors when they don't close or enclose nothing.
pub fn sewn_solid(b: Body, tol: f64) -> Result<Body> {
    let mut b = sew_faces(b, tol)?;
    b.shells.clear();
    b.solids.clear();
    super::boolean::assemble_shells(&mut b)?;
    if b.solids.is_empty() {
        return Err(invalid("The surfaces don't close"));
    }
    // (Which way it faces and whether it encloses anything: its volume's sign, roughly where
    // that is plain.)
    let mut v = super::mass::volume_for_sign(&b);
    if v < 0.0 {
        for f in &mut b.faces {
            Body::reverse_face(f);
        }
        v = -v;
    }
    if v < tol::ROUNDOFF {
        return Err(invalid("The surfaces don't enclose a volume"));
    }
    Ok(b)
}

/// Sheets joined along their coincident edges into one (Onshape's Add of surfaces): each face
/// continues its input face.
pub fn sew_sheets(k: &mut NativeKernel, bodies: &[BodyId], tol: f64) -> Result<OpResult> {
    let mut b = Body::default();
    let mut from = Vec::new();
    for id in bodies {
        let src = k.get(*id)?;
        from.extend((0..src.faces.len()).map(|f| InputFace {
            body: *id,
            face: FaceId(f as u64),
        }));
        b.append(src);
    }
    let b = sew_faces(b, tol)?;
    let history = History {
        modified: from
            .into_iter()
            .enumerate()
            .map(|(i, f)| (FaceId(i as u64), f))
            .collect(),
        ..History::default()
    };
    let id = k.insert(b);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// Faces sewn into one sheet: coincident vertices and edges merged, the faces oriented
/// consistently (the sheet may stay open), one shell per edge-connected piece and no solids;
/// p-curves off their edges refitted and the tolerances fitted to the gaps left.
pub fn sew_faces(mut b: Body, tol: f64) -> Result<Body> {
    let tol = tol.max(1e-7);
    // Merge coincident vertices.
    let nv = b.verts.len();
    let mut vmap: Vec<usize> = (0..nv).collect();
    let point_box = |p: &P3, r: f64| {
        let mut bb = Bbox::empty();
        bb.add(p);
        bb.grow(r)
    };
    let vtree = super::bvh::Bvh::new(b.verts.iter().map(|v| point_box(&v.p, 0.0)).collect());
    for i in 0..nv {
        if vmap[i] != i {
            continue;
        }
        let mut near = vtree.query(&point_box(&b.verts[i].p, tol));
        near.sort_unstable();
        for j in near.into_iter().filter(|&j| j > i) {
            if vmap[j] == j && (b.verts[i].p - b.verts[j].p).norm() < tol {
                vmap[j] = i;
            }
        }
    }
    for e in &mut b.edges {
        e.v = [vmap[e.v[0]], vmap[e.v[1]]];
    }
    // T-junctions: a free edge with another free edge's vertex lying on it (one face's long
    // edge against two of its neighbour's) is split there, at that vertex.
    for _ in 0..10_000 {
        let ef = b.edge_faces();
        let free: Vec<usize> = (0..b.edges.len())
            .filter(|&e| ef[e].len() == 1 && !b.edges[e].degenerate)
            .collect();
        let mut ends: Vec<usize> = free.iter().flat_map(|&e| b.edges[e].v).collect();
        ends.sort_unstable();
        ends.dedup();
        let mut hit = None;
        let etree = super::bvh::Bvh::new(
            ends.iter()
                .map(|&w| point_box(&b.verts[w].p, 0.0))
                .collect(),
        );
        'find: for &e in &free {
            let ed = &b.edges[e];
            let (lo, hi) = (ed.t[0].min(ed.t[1]), ed.t[0].max(ed.t[1]));
            let mut near = etree.query(&super::boolean::curve_bbox(&ed.curve, lo, hi).grow(tol));
            near.sort_unstable();
            for w in near.into_iter().map(|k| ends[k]) {
                if ed.v.contains(&w) {
                    continue;
                }
                let p = b.verts[w].p;
                let t = ed.curve.closest(&p, lo, hi);
                let q = ed.curve.point(t);
                if (q - p).norm() < tol
                    && (q - ed.point(ed.t[0])).norm() > tol
                    && (q - ed.point(ed.t[1])).norm() > tol
                {
                    hit = Some((e, t, w));
                    break 'find;
                }
            }
        }
        let Some((e, t, w)) = hit else { break };
        split_edge_at(&mut b, e, t, w);
    }
    // Merge coincident edges (same ends and middle), re-parametrizing the p-curves.
    // Pairs only (an edge bounds two faces at most), closest first: an edge between two
    // vertices that several edges join takes the one that runs along it.
    let ne = b.edges.len();
    let mut emap: Vec<(usize, bool)> = (0..ne).map(|i| (i, true)).collect();
    let mut uses = vec![0usize; ne];
    for c in b.faces.iter().flat_map(|f| f.loops.iter().flatten()) {
        uses[c.edge] += 1;
    }
    let mut cands: Vec<(f64, usize, usize, bool)> = Vec::new();
    for i in 0..ne {
        if b.edges[i].degenerate || uses[i] >= 2 {
            continue;
        }
        for j in i + 1..ne {
            if b.edges[j].degenerate || uses[i] + uses[j] > 2 {
                continue;
            }
            let (a, c) = (&b.edges[i], &b.edges[j]);
            let same = a.v == c.v || a.v == [c.v[1], c.v[0]];
            if !same {
                continue;
            }
            // The farthest of a few points of one from the other.
            let mut dmax: f64 = 0.0;
            for f in [0.25, 0.5, 0.75] {
                let m = c.point(c.t[0] + (c.t[1] - c.t[0]) * f);
                let t = a.curve.closest(&m, a.t[0], a.t[1]);
                dmax = dmax.max((a.curve.point(t) - m).norm());
            }
            if dmax < tol {
                let m = c.point(c.mid_t());
                let t = a.curve.closest(&m, a.t[0], a.t[1]);
                let fwd = if a.v[0] != a.v[1] {
                    a.v == c.v
                } else {
                    a.curve.tangent(t).dot(&c.curve.tangent(c.mid_t())) > 0.0
                };
                cands.push((dmax, i, j, fwd));
            }
        }
    }
    cands.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut taken = vec![false; ne];
    for (_, i, j, fwd) in cands {
        if taken[i] || taken[j] {
            continue;
        }
        taken[i] = true;
        taken[j] = true;
        emap[j] = (i, fwd);
    }
    // Each coedge of an edge that gave way takes the edge that stands, with a p-curve of it:
    // every one on its own, side by side (a swept solid's dozens of faces sewn, a p-curve
    // fitted for each of their seams).
    let mut remapped: Vec<(usize, usize, usize)> = Vec::new();
    for (fi, f) in b.faces.iter().enumerate() {
        for (li, l) in f.loops.iter().enumerate() {
            for (ci, c) in l.iter().enumerate() {
                if emap[c.edge].0 != c.edge {
                    remapped.push((fi, li, ci));
                }
            }
        }
    }
    let coedges: Vec<Coedge> = {
        let b = &b;
        let emap = &emap;
        super::par::map(&remapped, |&(fi, li, ci)| {
            let surf = &b.faces[fi].surf;
            {
                let c = b.faces[fi].loops[li][ci].clone();
                let (x, same) = emap[c.edge];
                let ed = b.edges[x].clone();
                let fwd = if same { c.fwd } else { !c.fwd };
                let old = b.edges[c.edge].clone();
                let (ot0, _) = super::topo::co_range(&old, c.fwd);
                let sp = c.pc.point(ot0);
                // The face's own p-curve stands where the edge it gives way to is the same
                // curve at the same parameters (two pieces' copies of one swept edge): no
                // projection of the edge onto the face again, a point at a time.
                let alike = same
                    && !std::env::var("CADRS_SEW_REUSE").is_ok_and(|v| v == "0")
                    && (old.t[0] - ed.t[0]).abs() <= 1e-12 * (1.0 + ed.t[0].abs())
                    && (old.t[1] - ed.t[1]).abs() <= 1e-12 * (1.0 + ed.t[1].abs())
                    && (0..=16).all(|i| {
                        let t = ed.t[0] + (ed.t[1] - ed.t[0]) * i as f64 / 16.0;
                        (old.curve.point(t) - ed.curve.point(t)).norm()
                            <= 1e-10 * (1.0 + ed.curve.point(t).coords.norm())
                    });
                let mut pc = if alike {
                    c.pc.clone()
                } else {
                    super::pcurve::pcurve(surf, &ed.curve, ed.t[0], ed.t[1], None)
                };
                // Where the edge's projection onto the face ends far, in the face's own (u, v),
                // from where the face's own p-curve did (a face that comes to a point there, a
                // pole any v of which is that point; or one that folds over itself, the
                // projection landing on the wrong leaf), the face's own p-curve stands, told by
                // the new edge's parameter: each of the edge's points at the old edge's nearest
                // point's (u, v).
                if !alike && !surf.u_periodic() && !surf.v_periodic() {
                    let (ot0, ot1) = super::topo::co_range(&old, c.fwd);
                    let (nt0, nt1) = super::topo::co_range(&ed, fwd);
                    let (mu, mv) = surf.metric();
                    let off = |p: P3, q: P3| ((p.x - q.x) * mu).abs().max(((p.y - q.y) * mv).abs());
                    // (Or strays from the edge between its ends.)
                    let apart = (1..8)
                        .map(|k| {
                            let t = ed.t[0] + (ed.t[1] - ed.t[0]) * k as f64 / 8.0;
                            let q = pc.point(t);
                            (surf.eval(q.x, q.y) - ed.curve.point(t)).norm()
                        })
                        .fold(0.0, f64::max);
                    let strays = off(c.pc.point(ot0), pc.point(nt0))
                        .max(off(c.pc.point(ot1), pc.point(nt1)))
                        .max(apart);
                    if strays > 10.0 * tol {
                        let (lo, hi) = (old.t[0].min(old.t[1]), old.t[0].max(old.t[1]));
                        let (a, z) = (ed.t[0].min(ed.t[1]), ed.t[0].max(ed.t[1]));
                        let n = 48;
                        let params: Vec<f64> =
                            (0..=n).map(|k| a + (z - a) * k as f64 / n as f64).collect();
                        // (Its ends the old p-curve's own.)
                        let ends = if (a - nt0).abs() <= (a - nt1).abs() {
                            (ot0, ot1)
                        } else {
                            (ot1, ot0)
                        };
                        let pts: Vec<P3> = params
                            .iter()
                            .enumerate()
                            .map(|(k, &t)| {
                                if k == 0 {
                                    c.pc.point(ends.0)
                                } else if k == n {
                                    c.pc.point(ends.1)
                                } else {
                                    c.pc.point(old.curve.closest(&ed.curve.point(t), lo, hi))
                                }
                            })
                            .collect();
                        pc = Curve::Nurbs(std::sync::Arc::new(
                            super::nurbs::NurbsCurve::interpolate(&pts, &params, 3, None, None),
                        ));
                        if crate::native::env_flag!("CADRS_SEW_TRACE") {
                            let after = (0..=64)
                                .map(|k| {
                                    let t = ed.t[0] + (ed.t[1] - ed.t[0]) * k as f64 / 64.0;
                                    let q = pc.point(t);
                                    (surf.eval(q.x, q.y) - ed.curve.point(t)).norm()
                                })
                                .fold(0.0, f64::max);
                            eprintln!(
                                "sew: face {fi}'s p-curve of edge {} (for its own edge {}) strayed {strays:.3e}; kept as its own, now {after:.3e} from the edge",
                                x, c.edge
                            );
                        }
                    }
                }
                let (nt0, _) = super::topo::co_range(&ed, fwd);
                let q = pc.point(nt0);
                let du = if surf.u_periodic() {
                    ((sp.x - q.x) / TAU).round() * TAU
                } else {
                    0.0
                };
                let dv = if surf.v_periodic() {
                    ((sp.y - q.y) / TAU).round() * TAU
                } else {
                    0.0
                };
                if du != 0.0 || dv != 0.0 {
                    pc = pc.transformed(&Affine::translation(V3::new(du, dv, 0.0)));
                }
                Coedge { edge: x, fwd, pc }
            }
        })
    };
    for ((fi, li, ci), c) in remapped.into_iter().zip(coedges) {
        b.faces[fi].loops[li][ci] = c;
    }
    super::unify::compact(&mut b);
    // Orient the faces consistently: across every shared edge the two uses run opposite ways.
    orient(&mut b)?;
    // One shell per piece of faces joined through shared edges (the input's shells no longer
    // say what is joined, and a read model may list a face twice), closed when it uses each
    // edge once each way. No solids: a caller that wants them assembles them.
    let all: Vec<usize> = (0..b.faces.len()).collect();
    let pieces = b.face_components(&all);
    b.shells = pieces
        .into_iter()
        .map(|faces| {
            let mut uses: std::collections::HashMap<usize, (u32, u32)> =
                std::collections::HashMap::new();
            for c in faces
                .iter()
                .flat_map(|&f| b.faces[f].loops.iter().flatten())
            {
                let u = uses.entry(c.edge).or_default();
                if c.fwd {
                    u.0 += 1;
                } else {
                    u.1 += 1;
                }
            }
            let closed = uses
                .iter()
                .all(|(&e, &u)| u == (1, 1) || b.edges[e].degenerate);
            Shell { faces, closed }
        })
        .collect();
    b.solids.clear();
    // Sewn within `tol`: the merged vertices and edges carry the gaps they close. Then OCCT's
    // SameParameter step (`BRepBuilderAPI_Sewing::SameParameterShape`, on by default): a
    // p-curve that strays from its edge further than that is projected again where that
    // strays less, and the tolerances grow (within `tol`) to the gaps left, searched for along
    // each edge rather than sampled.
    b.fit_tolerances(tol);
    super::heal::refit_pcurves(&mut b, 0.0);
    b.fit_tolerances_searched(tol);
    Ok(b)
}

/// Flips faces so each shared edge is used once each way (breadth first from face 0).
pub(crate) fn orient(b: &mut Body) -> Result<()> {
    let nf = b.faces.len();
    let ef = b.edge_faces();
    let mut done = vec![false; nf];
    for start in 0..nf {
        if done[start] {
            continue;
        }
        done[start] = true;
        let mut queue = vec![start];
        while let Some(f) = queue.pop() {
            let uses: Vec<(usize, bool)> = b.faces[f]
                .loops
                .iter()
                .flatten()
                .map(|c| (c.edge, c.fwd))
                .collect();
            for (e, fwd) in uses {
                for &g in &ef[e] {
                    if g == f || done[g] {
                        continue;
                    }
                    let gfwd = b.faces[g]
                        .loops
                        .iter()
                        .flatten()
                        .find(|c| c.edge == e)
                        .map(|c| c.fwd)
                        .unwrap_or(!fwd);
                    if gfwd == fwd {
                        Body::reverse_face(&mut b.faces[g]);
                    }
                    done[g] = true;
                    queue.push(g);
                }
            }
        }
    }
    Ok(())
}

/// Simplify: faces on the same surface and edges on one curve merged.
pub fn simplify(k: &mut NativeKernel, body: BodyId) -> Result<OpResult> {
    let mut b = (**k.get(body)?).clone();
    let n = b.faces.len();
    let from: Vec<Vec<(usize, usize)>> = (0..n).map(|i| vec![(0, i)]).collect();
    let from = super::unify::unify_faces(&mut b, from, &|_, _| true);
    super::unify::merge_edges(&mut b);
    super::boolean::assemble_shells(&mut b)?;
    if b.solids.len() != 1 {
        return Err(KernelError::InvalidResult {
            op: "simplify",
            why: "the simplified body is not a valid solid".into(),
        });
    }
    let mut history = History::default();
    for (i, srcs) in from.iter().enumerate() {
        for &(_, f) in srcs {
            history.modified.push((
                FaceId(i as u64),
                InputFace {
                    body,
                    face: FaceId(f as u64),
                },
            ));
        }
    }
    let id = k.insert(b);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// Delete face (defeaturing): faces whose whole boundary runs along inner loops of the faces
/// left (a hole's wall, a boss's sides and top, a pocket) go, and with them those loops: the
/// surrounding faces close over the gap.
pub fn delete_faces(k: &mut NativeKernel, body: BodyId, remove: &[FaceId]) -> Result<OpResult> {
    if remove.is_empty() {
        return Err(invalid("Select the faces to delete"));
    }
    let b = std::sync::Arc::clone(k.get(body)?);
    let gone: Vec<usize> = remove.iter().map(|f| f.0 as usize).collect();
    if gone.iter().any(|&f| f >= b.faces.len()) {
        return Err(KernelError::InvalidParameter("unknown face".into()));
    }
    // A sheet's faces are taken away, leaving the hole open (Onshape's Leave open).
    if b.solids.is_empty() {
        return delete_sheet_faces(k, body, (*b).clone(), &gone);
    }
    let ef = b.edge_faces();
    // A face goes whole: with the faces that carry on its surface across an edge (a round
    // made in two strips where its rim was two edges).
    let mut gone = gone;
    // (The deleted faces, and below the edges round them, also as masks: asked of every edge.)
    let mut is_gone = super::topo::Mask::of(b.faces.len(), &gone);
    let tc = tol::CONFUSION.max(tol::REL * b.bbox().diagonal());
    let mut at = 0;
    while at < gone.len() {
        let f = gone[at];
        at += 1;
        for c in b.faces[f].loops.iter().flatten() {
            for &g in &ef[c.edge] {
                if !is_gone.contains(&g)
                    && b.faces[g]
                        .surf
                        .same_domain(&b.faces[f].surf, tc)
                        .is_some_and(|same| same == (b.faces[g].sense == b.faces[f].sense))
                {
                    gone.push(g);
                    is_gone.insert(g);
                }
            }
        }
    }
    // Edges between a deleted face and a kept one.
    let boundary: Vec<usize> = (0..b.edges.len())
        .filter(|&e| {
            ef[e].iter().any(|f| is_gone.contains(f)) && ef[e].iter().any(|f| !is_gone.contains(f))
        })
        .collect();
    let on_boundary = super::topo::Mask::of(b.edges.len(), &boundary);
    // Faces closed off by whole inner loops of the faces left (a hole's wall, a boss) go with
    // those loops; any others have the faces round them run on to meet
    // ([`super::defeature`]).
    let whole_inner = (0..b.faces.len())
        .filter(|f| !is_gone.contains(f))
        .all(|fi| {
            b.faces[fi].loops.iter().enumerate().all(|(li, l)| {
                let touches = l.iter().any(|c| on_boundary.contains(&c.edge));
                !touches || (li != 0 && l.iter().all(|c| on_boundary.contains(&c.edge)))
            })
        });
    if !whole_inner {
        let (out, from) = super::defeature::delete_faces(&b, &gone)?;
        let mut history = History::default();
        for (i, srcs) in from.iter().enumerate() {
            for &f in srcs {
                history.modified.push((
                    FaceId(i as u64),
                    InputFace {
                        body,
                        face: FaceId(f as u64),
                    },
                ));
            }
        }
        for f in &gone {
            history.deleted.push(InputFace {
                body,
                face: FaceId(*f as u64),
            });
        }
        let id = k.insert(out);
        return Ok(OpResult {
            bodies: vec![id],
            history,
        });
    }
    let mut out = (*b).clone();
    for fi in 0..out.faces.len() {
        if is_gone.contains(&fi) {
            continue;
        }
        out.faces[fi]
            .loops
            .retain(|l| !l.iter().any(|c| on_boundary.contains(&c.edge)));
    }
    let keep: Vec<usize> = (0..out.faces.len())
        .filter(|f| !is_gone.contains(f))
        .collect();
    out.faces = keep.iter().map(|&f| out.faces[f].clone()).collect();
    super::unify::compact(&mut out);
    out.shells.clear();
    out.solids.clear();
    super::boolean::assemble_shells(&mut out)?;
    if out.solids.len() != 1 {
        return Err(KernelError::InvalidResult {
            op: "delete face",
            why: "the faces can't be deleted: the healed body is not a valid solid".into(),
        });
    }
    let mut history = History::default();
    for (i, f) in keep.iter().enumerate() {
        history.modified.push((
            FaceId(i as u64),
            InputFace {
                body,
                face: FaceId(*f as u64),
            },
        ));
    }
    for f in &gone {
        history.deleted.push(InputFace {
            body,
            face: FaceId(*f as u64),
        });
    }
    let id = k.insert(out);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// [`delete_faces`] of a sheet: the faces gone, the rest as they were (their shells
/// re-gathered: the sheet may fall apart).
fn delete_sheet_faces(
    k: &mut NativeKernel,
    body: BodyId,
    mut out: Body,
    gone: &[usize],
) -> Result<OpResult> {
    let keep: Vec<usize> = (0..out.faces.len()).filter(|f| !gone.contains(f)).collect();
    if keep.is_empty() {
        return Err(KernelError::EmptyResult(
            "deleting every face leaves nothing".into(),
        ));
    }
    out.faces = keep.iter().map(|&f| out.faces[f].clone()).collect();
    super::unify::compact(&mut out);
    out.shells.clear();
    out.solids.clear();
    super::boolean::assemble_shells(&mut out)?;
    out.solids.clear();
    for s in &mut out.shells {
        s.closed = false;
    }
    let mut history = History::default();
    for (i, f) in keep.iter().enumerate() {
        history.modified.push((
            FaceId(i as u64),
            InputFace {
                body,
                face: FaceId(*f as u64),
            },
        ));
    }
    for f in gone {
        history.deleted.push(InputFace {
            body,
            face: FaceId(*f as u64),
        });
    }
    let id = k.insert(out);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// Splits edge `e` at parameter `t` at the existing vertex `w`, in every face using it.
pub(crate) fn split_edge_at(b: &mut Body, e: usize, t: f64, w: usize) {
    let old = b.edges[e].clone();
    b.edges[e] = Edge {
        t: [old.t[0], t],
        v: [old.v[0], w],
        ..old.clone()
    };
    b.edges.push(Edge {
        t: [t, old.t[1]],
        v: [w, old.v[1]],
        ..old
    });
    let e2 = b.edges.len() - 1;
    for f in &mut b.faces {
        for l in &mut f.loops {
            let mut nl = Vec::with_capacity(l.len() + 1);
            for c in l.drain(..) {
                if c.edge == e {
                    let second = Coedge {
                        edge: e2,
                        fwd: c.fwd,
                        pc: c.pc.clone(),
                    };
                    if c.fwd {
                        nl.push(c);
                        nl.push(second);
                    } else {
                        nl.push(second);
                        nl.push(c);
                    }
                } else {
                    nl.push(c);
                }
            }
            *l = nl;
        }
    }
}
