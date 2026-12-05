//! Intersections: surface–surface (analytic cases exactly, the rest by the numeric engine of
//! [`super::ssi_numeric`]: subdivision with a loop test for every branch, then marching on both
//! surfaces), curve–surface and curve–curve.

use std::sync::Arc;

use super::curve::Curve;
use super::math::*;
use super::nurbs::NurbsCurve;
use super::surface::Surface;
use super::tol;

/// A piece of an intersection curve.
#[derive(Debug, Clone)]
pub struct IntCurve {
    pub c: Curve,
    pub t0: f64,
    pub t1: f64,
    pub closed: bool,
    /// For a traced curve, its p-curves on the two surfaces, fitted with the 3D curve from the
    /// tracer's (u, v) (z = 0; for either surface, None where they don't follow the curve). A
    /// consumer checks one against its surface and the curve before taking it
    /// ([`pcurve_from`]): a curve changed since (trimmed, rebuilt) leaves them behind.
    pub pcs: Option<Arc<[Option<Curve>; 2]>>,
}

/// The p-curve on `s` among `ic`'s fitted ones that puts `s` on the curve (within 1e-7 of its
/// size at 9 points over [t0, t1]), if any.
pub fn pcurve_from(
    pcs: &[Option<Curve>; 2],
    s: &Surface,
    c: &Curve,
    t0: f64,
    t1: f64,
) -> Option<Curve> {
    let size = 1.0 + c.point(t0).coords.amax().max(c.point(t1).coords.amax());
    pcs.iter()
        .flatten()
        .find(|pc| {
            (0..=8).all(|k| {
                let t = t0 + (t1 - t0) * k as f64 / 8.0;
                let q = pc.point(t);
                (s.eval(q.x, q.y) - c.point(t)).norm() <= 1e-7 * size
            })
        })
        .cloned()
}

/// The intersection of two surfaces near the box `bb` (the overlap of the two faces' boxes),
/// given the uv boxes of the faces for the numeric fallback: the crossing curves, the curves
/// along which the surfaces touch, the boundary of a region where they coincide, and isolated
/// points of contact as curves of no length (t0 = t1).
pub fn surface_surface(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Vec<IntCurve> {
    let r = surface_surface_full(a, ua, b, ub, bb);
    if crate::native::env_flag!("CADRS_SSI_DEBUG") {
        eprintln!(
            "surface_surface: {} crossing (length {:.4}), {} tangent, {} coincident, points {:?}",
            r.curves.len(),
            r.curves.iter().map(|c| c.c.length(c.t0, c.t1)).sum::<f64>(),
            r.tangent.len(),
            r.coincident.len(),
            r.points
        );
        for c in &r.tangent {
            eprintln!(
                "  tangent {:?} .. {:?} length {}",
                c.c.point(c.t0),
                c.c.point(c.t1),
                c.c.length(c.t0, c.t1)
            );
        }
    }
    // (A point of contact as a curve of no length.)
    let points = r.points.into_iter().map(|p| IntCurve {
        c: Curve::Line { o: p, d: V3::x() },
        t0: 0.0,
        t1: 0.0,
        closed: false,
        pcs: None,
    });
    r.curves
        .into_iter()
        .chain(r.tangent)
        .chain(r.coincident)
        .chain(points)
        .collect()
}

/// A surface–surface intersection in parts.
#[derive(Debug, Clone, Default)]
pub struct Ssi {
    /// Curves where the surfaces cross.
    pub curves: Vec<IntCurve>,
    /// Curves along which they touch without crossing (numeric cases; the closed forms give
    /// theirs in `curves`).
    pub tangent: Vec<IntCurve>,
    /// Points on the crossing curves where the surfaces are tangent (branch points and touching
    /// points, where curves meet): each curve passing one runs through it.
    pub singular: Vec<P3>,
    /// The boundary of the region where the surfaces coincide (over their boxes): the sides of
    /// either box lying on the other surface inside its box. (Booleans treat coincident faces
    /// apart.)
    pub coincident: Vec<IntCurve>,
    /// Isolated points where the surfaces touch.
    pub points: Vec<P3>,
    /// The work it took, deterministic for the inputs: the numeric engine's cell pairs searched
    /// and points traced (1 for a closed form). What a boolean's work budget counts.
    pub work: u64,
}

impl Ssi {
    /// The intersection of the same two surfaces taken the other way round: each curve's two
    /// p-curves swapped.
    fn swapped(&self) -> Ssi {
        let swap = |cs: &[IntCurve]| -> Vec<IntCurve> {
            cs.iter()
                .map(|c| IntCurve {
                    pcs: c
                        .pcs
                        .as_ref()
                        .map(|p| Arc::new([p[1].clone(), p[0].clone()])),
                    ..c.clone()
                })
                .collect()
        };
        Ssi {
            curves: swap(&self.curves),
            tangent: swap(&self.tangent),
            coincident: swap(&self.coincident),
            ..self.clone()
        }
    }
}

/// How near two surfaces must be to coincide (within a part in 10⁹ of the problem's size,
/// and at least [`super::tol::CONFUSION`]).
fn coincidence_tol(bb: &Bbox) -> f64 {
    super::tol::CONFUSION.max(tol::REL * bb.diagonal())
}

/// Whether `a` and `b` are one surface within `tc` over the box `bb` ([`Surface::same_domain`]):
/// planes also only when they stay within `tc` of each other across the box, as two at an
/// angle θ do when θ times its size is under it (`same_domain`'s parallel test, on the cosine,
/// passes planes 4·10⁻⁵ apart: a plane crossing a cube's top at a slope of 10⁻⁶ isn't its top).
fn coincide(a: &Surface, b: &Surface, tc: f64, bb: &Bbox) -> bool {
    if a.same_domain(b, tc).is_none() {
        return false;
    }
    match (a, b) {
        (Surface::Plane { f: fa }, Surface::Plane { f: fb }) => {
            let (na, nb) = (fa.x.cross(&fa.y), fb.x.cross(&fb.y));
            na.cross(&nb).norm() * bb.diagonal() <= tc
        }
        _ => true,
    }
}

/// [`surface_surface`] in parts.
pub fn surface_surface_full(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Ssi {
    surface_surface_tol(a, ua, b, ub, bb, super::boolean::vtol())
}

/// [`surface_surface`] where it has a closed form (coincident surfaces' region, a plane and an
/// extrusion, the analytic pairs), else `None`: the curves the numeric engine would trace (fitted
/// B-splines) not traced, for a caller that only takes exact ones.
pub(crate) fn surface_surface_closed(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Option<Vec<IntCurve>> {
    let tc = coincidence_tol(bb);
    let closed = coincide(a, b, tc, bb)
        || plane_extrusion(a, b, ub, bb).is_some()
        || plane_extrusion(b, a, ua, bb).is_some()
        || extrusion_along(a, ua, b, ub, bb).is_some()
        || extrusion_along(b, ub, a, ua, bb).is_some()
        || plane_nurbs_extrusion(a, b, ub, bb).is_some()
        || plane_nurbs_extrusion(b, a, ua, bb).is_some()
        || ball_in_tube(a, b, super::boolean::vtol()).is_some()
        || ball_in_tube(b, a, super::boolean::vtol()).is_some()
        || analytic(a, b, bb, super::boolean::vtol()).is_some()
        || analytic(b, a, bb, super::boolean::vtol()).is_some();
    closed.then(|| surface_surface(a, ua, b, ub, bb))
}

/// [`surface_surface_full`] for a boolean merging points within `tol`: surfaces touching
/// within it touch (two spheres meet in a point, not a circle that small).
pub fn surface_surface_tol(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
    tol: f64,
) -> Ssi {
    if let Some(r) = closed_forms(a, ua, b, ub, bb, tol) {
        return r;
    }
    traced(a, ua, b, ub, bb)
}

/// [`surface_surface_tol`] where the pair has a closed form (coincident surfaces' region, the
/// extrusion and analytic pairs, a shared circle), else `None`.
fn closed_forms(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
    tol: f64,
) -> Option<Ssi> {
    let closed = |curves| Ssi {
        curves,
        work: 1,
        ..Ssi::default()
    };
    let tc = coincidence_tol(bb);
    if coincide(a, b, tc, bb) {
        return Some(Ssi {
            coincident: super::ssi_coincident::region_boundary(a, ua, b, ub, tc),
            ..Ssi::default()
        });
    }
    if let Some(r) = plane_extrusion(a, b, ub, bb) {
        return Some(closed(r));
    }
    if let Some(r) = plane_extrusion(b, a, ua, bb) {
        return Some(closed(r));
    }
    if let Some(r) = extrusion_along(a, ua, b, ub, bb) {
        return Some(closed(r));
    }
    if let Some(r) = extrusion_along(b, ub, a, ua, bb) {
        return Some(closed(r));
    }
    if let Some(r) =
        plane_nurbs_extrusion(a, b, ub, bb).or_else(|| plane_nurbs_extrusion(b, a, ua, bb))
    {
        return Some(r);
    }
    if let Some(r) = ball_in_tube(a, b, tol).or_else(|| ball_in_tube(b, a, tol)) {
        return Some(r);
    }
    if let Some(r) = analytic(a, b, bb, tol) {
        return Some(closed(r));
    }
    if let Some(r) = analytic(b, a, bb, tol) {
        return Some(closed(r));
    }
    if let Some(r) = shared_circle(a, ua, b, bb).or_else(|| shared_circle(b, ub, a, bb)) {
        return Some(closed(r));
    }
    if let Some(r) = screw_screw(a, b, bb) {
        return Some(closed(r));
    }
    if let Some(r) = screw_cylinder(a, b, bb) {
        return Some(closed(r));
    }
    if let Some(r) = screw_cylinder(b, a, bb) {
        // (Its p-curves the other way round: a's first.)
        let swapped = r
            .into_iter()
            .map(|mut c| {
                c.pcs = c.pcs.map(|p| Arc::new([p[1].clone(), p[0].clone()]));
                c
            })
            .collect();
        return Some(closed(swapped));
    }
    None
}

/// A B-spline surface a steady screw swept ([`super::nurbs::ScrewSheet`]: v its turn) and a
/// cylinder about the screw's axis, which the screw carries onto itself: a point the two share
/// stays shared along the screw, so they meet in the screw's paths of the points where the
/// sheet's first curve (at the start of its turn) meets the cylinder, each the sheet's whole
/// turn long. Each path is the sheet's curve of constant u there, on the sheet a line of its
/// parameters, and on the cylinder the helix of the screw, a line of its parameters too. (After
/// springrep's orbits, MIT OR Apache-2.0, https://github.com/springcraft-ai/springrep.) `a`'s
/// p-curve first. None for any other pair, or where the first curve lies on the cylinder or
/// touches it (the pair is traced).
fn screw_cylinder(a: &Surface, b: &Surface, bb: &Bbox) -> Option<Vec<IntCurve>> {
    let (Surface::Nurbs(ns), Surface::Cylinder { f, r }) = (a, b) else {
        return None;
    };
    let w = ns.screw?;
    let size = bb.diagonal().max(*r).max(tol::point());
    let z = f.z.normalize();
    let off = f.o - w.o;
    if z.cross(&w.z).norm() > tol::ANGULAR || (off - w.z * off.dot(&w.z)).norm() > 1e-9 * size {
        return None;
    }
    let ((u0, u1), (v0, v1)) = ns.range();
    let first = Curve::Nurbs(Arc::new(ns.iso_v_curve(v0)));
    // (Off the cylinder by its radial distance, its sign the side.)
    let gap = |t: f64| {
        let q = first.point(t) - f.o;
        (q - z * q.dot(&z)).norm() - r
    };
    // The first curve on the cylinder over a stretch: the pair is traced.
    let near = 1e-7 * size;
    if (0..=16)
        .filter(|i| gap(u0 + (u1 - u0) * *i as f64 / 16.0).abs() <= near)
        .count()
        > 2
    {
        return None;
    }
    let roots = curve_surface(&first, u0, u1, b);
    let sigma = if z.dot(&w.z) > 0.0 { 1.0 } else { -1.0 };
    let line = |ox: f64, oy: f64, dx: f64, dy: f64| Curve::Line {
        o: P3::new(ox, oy, 0.0),
        d: V3::new(dx, dy, 0.0),
    };
    let mut out = Vec::new();
    for &t in &roots {
        // Crossing, not touching: the first curve's distance from the axis changes there.
        let h = 1e-6 * (u1 - u0);
        let (ga, gb) = (gap((t - h).max(u0)), gap((t + h).min(u1)));
        if !(ga * gb < 0.0) {
            return None;
        }
        let p0 = first.point(t) - f.o;
        let (theta0, h0) = (p0.dot(&f.y).atan2(p0.dot(&f.x)), p0.dot(&z));
        // (Turned `rate` a unit of v, and risen `lift` a radian of that.)
        let (k, rise) = (sigma * w.rate, sigma * w.lift * w.rate);
        let c = Curve::Nurbs(Arc::new(ns.iso_u_curve(t)));
        out.push(IntCurve {
            c,
            t0: v0,
            t1: v1,
            closed: false,
            pcs: Some(Arc::new([
                Some(line(t, 0.0, 0.0, 1.0)),
                Some(line(theta0 - k * v0, h0 - rise * v0, k, rise)),
            ])),
        });
    }
    Some(out)
}

/// Two B-spline surfaces swept by one steady screw ([`super::nurbs::ScrewSheet`]: the same
/// axis and lead, a thread's passes cut one beside another): the screw carries each onto
/// itself, so a point they share stays shared along it, and they meet in the screw's paths of
/// the points where their first curves meet once both are carried round the axis onto one
/// half-plane, a point of either there its distance from the axis and its height less the
/// lead times its angle (the same for every point of its path, whole leads apart). Each
/// path is a curve of constant u on both, as far as both turn. None for any other pair, or
/// where the two curves touch or run along one another there (the pair is traced).
fn screw_screw(a: &Surface, b: &Surface, bb: &Bbox) -> Option<Vec<IntCurve>> {
    let (Surface::Nurbs(na), Surface::Nurbs(nb)) = (a, b) else {
        return None;
    };
    if crate::native::env_flag!("CADRS_SSI_DEBUG") {
        eprintln!(
            "screw × screw: tags {:?} and {:?}",
            na.screw.is_some(),
            nb.screw.is_some()
        );
    }
    let (wa, wb) = (na.screw?, nb.screw?);
    let size = bb.diagonal().max(tol::point());
    let z = wa.z.normalize();
    let sigma = if z.dot(&wb.z) > 0.0 { 1.0 } else { -1.0 };
    let off = wb.o - wa.o;
    let ((ua0, ua1), (va0, va1)) = na.range();
    let ((ub0, ub1), (vb0, vb1)) = nb.range();
    // (How far each turns, about `z`.)
    let (ta, tb) = (wa.rate * (va1 - va0), sigma * wb.rate * (vb1 - vb0));
    let lift = wa.lift;
    let near = 1e-9 * size;
    if z.cross(&wb.z).norm() > tol::ANGULAR
        || (off - z * off.dot(&z)).norm() > near
        || lift.abs() < tol::DEGENERATE
        || (lift - wb.lift).abs() * ta.abs().max(tb.abs()) > near
    {
        return None;
    }
    let x = Frame::from_z(wa.o, z).x.normalize();
    let y = z.cross(&x);
    let ca = Curve::Nurbs(Arc::new(na.iso_v_curve(va0)));
    let cb = Curve::Nurbs(Arc::new(nb.iso_v_curve(vb0)));
    // A point's distance from the axis, its angle about it and its height along it.
    let polar = |p: P3| {
        let q = p - wa.o;
        let (px, py) = (q.dot(&x), q.dot(&y));
        (px.hypot(py), py.atan2(px), q.dot(&z))
    };
    // A curve in the half-plane: its points' distances and heights less the lead times their
    // angles, the angle followed along the curve.
    const N: usize = 96;
    let trace = |c: &Curve, u0: f64, u1: f64| -> Option<Vec<(f64, f64, f64)>> {
        let mut out = Vec::with_capacity(N + 1);
        let mut last: Option<f64> = None;
        for i in 0..=N {
            let u = u0 + (u1 - u0) * i as f64 / N as f64;
            let (rho, mut phi, h) = polar(c.point(u));
            if rho < 1e-6 * size {
                return None;
            }
            if let Some(l) = last {
                phi += ((l - phi) / TAU).round() * TAU;
            }
            last = Some(phi);
            out.push((u, rho, h - lift * phi));
        }
        Some(out)
    };
    let (pa, pb) = (trace(&ca, ua0, ua1)?, trace(&cb, ub0, ub1)?);
    let period = TAU * lift.abs();
    let span = |p: &[(f64, f64, f64)]| {
        p.iter()
            .fold((f64::MAX, f64::MIN), |m, q| (m.0.min(q.2), m.1.max(q.2)))
    };
    let (ga, gb) = (span(&pa), span(&pb));
    let (k0, k1) = (
        ((ga.0 - gb.1) / period).floor() as i64,
        ((ga.1 - gb.0) / period).ceil() as i64,
    );
    if k1 - k0 > 64 {
        return None;
    }
    // The point of a curve at u, as (distance, height less lead × angle near `g`).
    let at = |c: &Curve, u: f64, g: f64| {
        let (rho, phi, h) = polar(c.point(u));
        let raw = h - lift * phi;
        (rho, raw + ((g - raw) / period).round() * period)
    };
    let line = |ox: f64, oy: f64, dx: f64, dy: f64| Curve::Line {
        o: P3::new(ox, oy, 0.0),
        d: V3::new(dx, dy, 0.0),
    };
    let mut out = Vec::new();
    let mut found: Vec<(f64, f64)> = Vec::new();
    for k in k0..=k1 {
        let shift = k as f64 * period;
        for i in 0..N {
            let (a0, a1) = (pa[i], pa[i + 1]);
            for j in 0..N {
                let (b0, b1) = (
                    (pb[j].1, pb[j].2 + shift),
                    (pb[j + 1].1, pb[j + 1].2 + shift),
                );
                // The two chords' crossing.
                let (dax, day) = (a1.1 - a0.1, a1.2 - a0.2);
                let (dbx, dby) = (b1.0 - b0.0, b1.1 - b0.1);
                let den = dax * dby - day * dbx;
                let (ex, ey) = (b0.0 - a0.1, b0.1 - a0.2);
                let reach = 0.05;
                if den.abs() < tol::TINY {
                    continue;
                }
                let (p, q) = ((ex * dby - ey * dbx) / den, (ex * day - ey * dax) / den);
                if !(-reach..=1.0 + reach).contains(&p) || !(-reach..=1.0 + reach).contains(&q) {
                    continue;
                }
                // Refined on the curves themselves (Newton, in the two parameters).
                let mut s = a0.0 + (a1.0 - a0.0) * p;
                let mut t = pb[j].0 + (pb[j + 1].0 - pb[j].0) * q;
                let g = a0.2 + day * p;
                let f = |s: f64, t: f64| {
                    let (ra, ha) = at(&ca, s, g);
                    let (rb, hb) = at(&cb, t, g);
                    (ra - rb, ha - hb)
                };
                let mut ok = false;
                for _ in 0..30 {
                    let (f0, f1) = f(s, t);
                    if f0.hypot(f1) < 1e-13 * size {
                        ok = true;
                        break;
                    }
                    let (hs, ht) = (1e-6 * (ua1 - ua0), 1e-6 * (ub1 - ub0));
                    let (fs0, fs1) = f(s + hs, t);
                    let (ft0, ft1) = f(s, t + ht);
                    let (j00, j10) = ((fs0 - f0) / hs, (fs1 - f1) / hs);
                    let (j01, j11) = ((ft0 - f0) / ht, (ft1 - f1) / ht);
                    let det = j00 * j11 - j01 * j10;
                    if det.abs() < tol::TINY {
                        break;
                    }
                    s -= (f0 * j11 - f1 * j01) / det;
                    t -= (f1 * j00 - f0 * j10) / det;
                }
                let inside = |v: f64, lo: f64, hi: f64| {
                    v >= lo - 1e-9 * (hi - lo) && v <= hi + 1e-9 * (hi - lo)
                };
                if !ok || !inside(s, ua0, ua1) || !inside(t, ub0, ub1) {
                    continue;
                }
                let (s, t) = (s.clamp(ua0, ua1), t.clamp(ub0, ub1));
                if found.iter().any(|(fs, ft)| {
                    (fs - s).abs() < 1e-7 * (ua1 - ua0) && (ft - t).abs() < 1e-7 * (ub1 - ub0)
                }) {
                    continue;
                }
                // Crossing, not touching: the curves' tangents there aren't parallel.
                let h = 1e-5;
                let tangent = |c: &Curve, u: f64, u0: f64, u1: f64| {
                    let d = h * (u1 - u0);
                    let (lo, hi) = ((u - d).max(u0), (u + d).min(u1));
                    let (p, q) = (at(c, lo, g), at(c, hi, g));
                    ((q.0 - p.0) / (hi - lo), (q.1 - p.1) / (hi - lo))
                };
                let (da, db) = (tangent(&ca, s, ua0, ua1), tangent(&cb, t, ub0, ub1));
                let (la, lb) = (da.0.hypot(da.1), db.0.hypot(db.1));
                if la < tol::TINY
                    || lb < tol::TINY
                    || (da.0 * db.1 - da.1 * db.0).abs() < 1e-6 * la * lb
                {
                    return None;
                }
                found.push((s, t));
                // b's point there is a's turned on by `delta` (the heights then agree).
                let (ha, hb) = (polar(ca.point(s)).2, polar(cb.point(t)).2);
                let delta = (ha - hb) / lift;
                // a's turn where both are: a's own [0, ta], and b's [0, tb] less delta.
                let order = |p: f64, q: f64| (p.min(q), p.max(q));
                let (a_lo, a_hi) = order(0.0, ta);
                let (b_lo, b_hi) = order(-delta, tb - delta);
                let (lo, hi) = (a_lo.max(b_lo), a_hi.min(b_hi));
                if hi - lo <= 1e-12 * (1.0 + ta.abs()) {
                    continue;
                }
                // (As a's v: `rate` radians a unit of it.)
                let (v_lo, v_hi) = order(va0 + lo / wa.rate, va0 + hi / wa.rate);
                let rb = sigma * wb.rate;
                out.push(IntCurve {
                    c: Curve::Nurbs(Arc::new(na.iso_u_curve(s))),
                    t0: v_lo,
                    t1: v_hi,
                    closed: false,
                    pcs: Some(Arc::new([
                        Some(line(s, 0.0, 0.0, 1.0)),
                        Some(line(
                            t,
                            vb0 + (delta - wa.rate * va0) / rb,
                            0.0,
                            wa.rate / rb,
                        )),
                    ])),
                });
            }
        }
    }
    if crate::native::env_flag!("CADRS_SSI_DEBUG") {
        eprintln!("screw × screw: {} crossings, leads {k0}..{k1}", out.len());
    }
    // Curves that come within a hair of one another where no crossing was found touch, or run
    // along one another (two passes at one depth, their floors one surface): traced.
    let touch = 1e-7 * size;
    for k in k0..=k1 {
        let shift = k as f64 * period;
        for (i, a0) in pa.iter().enumerate() {
            let close = pb.windows(2).any(|w| {
                let (b0, b1) = ((w[0].1, w[0].2 + shift), (w[1].1, w[1].2 + shift));
                let (dx, dy) = (b1.0 - b0.0, b1.1 - b0.1);
                let l2 = dx * dx + dy * dy;
                let f = if l2 > 0.0 {
                    (((a0.1 - b0.0) * dx + (a0.2 - b0.1) * dy) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (a0.1 - b0.0 - dx * f).hypot(a0.2 - b0.1 - dy * f) <= touch
            });
            let _ = i;
            if close
                && !found
                    .iter()
                    .any(|(s, _)| (s - a0.0).abs() <= 1.5 * (ua1 - ua0) / N as f64)
            {
                return None;
            }
        }
    }
    Some(out)
}

/// [`surface_surface_tol`] for a pair without a closed form: a graph over one parameter of
/// one of them, else the numeric engine's traced curves.
fn traced(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Ssi {
    // Kept by its inputs (two generations of at most this many): a split's two booleans, an
    // operation asked again, trace the same pair over the same boxes.
    const KEPT: usize = 256;
    #[derive(Default)]
    struct Kept {
        new: rustc_hash::FxHashMap<u128, Ssi>,
        old: rustc_hash::FxHashMap<u128, Ssi>,
    }
    static KEPT_SSI: std::sync::LazyLock<std::sync::Mutex<Kept>> = std::sync::LazyLock::new(|| {
        // (Emptied by [`crate::native::clear_caches`].)
        super::par::kept_cache(|| {
            *KEPT_SSI.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        });
        Default::default()
    });
    let key_of =
        |a: &Surface, ua: &((f64, f64), (f64, f64)), b: &Surface, ub: &((f64, f64), (f64, f64))| {
            let mut h = super::fingerprint::Key128::new();
            h.surface(a);
            h.surface(b);
            h.f64s(&[
                ua.0.0, ua.0.1, ua.1.0, ua.1.1, ub.0.0, ub.0.1, ub.1.0, ub.1.1,
            ]);
            h.f64s(&[bb.min.x, bb.min.y, bb.min.z, bb.max.x, bb.max.y, bb.max.z]);
            h.key()
        };
    let key = key_of(a, &ua, b, &ub);
    // The pair the other way round (b ∩ a after a ∩ b) is the same curves, each one's two
    // p-curves swapped (which way a curve runs is the consumer's to settle either way).
    let swapped = key_of(b, &ub, a, &ua);
    {
        let mut k = KEPT_SSI.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = k.new.get(&key).cloned() {
            return r;
        }
        if let Some(r) = k.old.remove(&key) {
            k.new.insert(key, r.clone());
            return r;
        }
        if let Some(r) = k.new.get(&swapped).or_else(|| k.old.get(&swapped)) {
            return r.swapped();
        }
    }
    let r = traced_anew(a, ua, b, ub, bb);
    let mut k = KEPT_SSI.lock().unwrap_or_else(|e| e.into_inner());
    if k.new.len() >= KEPT {
        let new = std::mem::take(&mut k.new);
        super::par::discard(std::mem::replace(&mut k.old, new));
    }
    k.new.insert(key, r.clone());
    r
}

/// [`traced`] without its keeping.
fn traced_anew(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Ssi {
    // A graph over one parameter of one of the two: exact points with nothing traced.
    for (p, up, q) in [(a, ua, b), (b, ub, a)] {
        if let Some(polys) = super::ssi_graph::graph(p, up, q, bb) {
            let work = 1 + polys.iter().map(|c| c.0.len()).sum::<usize>() as u64;
            let curves = polys
                .into_iter()
                .filter(|(pts, _)| pts.len() >= 2)
                .map(|(pts, closed)| fit_curve(p, q, pts, closed, &[]))
                .collect();
            return Ssi {
                curves,
                work,
                ..Ssi::default()
            };
        }
    }
    // Two surfaces with distance functions that keep apart all through the box meet nowhere
    // in it.
    if !may_meet(a, b, bb) {
        return Ssi {
            work: 1,
            ..Ssi::default()
        };
    }
    // Numeric, over the surface without an implicit form first (its points' parameters are
    // the ones the fit refines on).
    let implicit = |s: &Surface| s.signed_distance(&P3::origin()).is_some();
    if implicit(a) && !implicit(b) {
        return numeric(b, ub, a, ua, bb);
    }
    numeric(a, ua, b, ub, bb)
}

/// A sphere centred on a torus's core circle, no larger than its tube: every point of it lies
/// no farther from the core than the sphere's radius, so one as wide as the tube touches it
/// along the meridian circle through its centre only (a ball rolled to a groove's end), and one
/// narrower meets it nowhere. (Wider ones cross it: the numeric engine.)
fn ball_in_tube(a: &Surface, b: &Surface, tol: f64) -> Option<Ssi> {
    let (Surface::Sphere { f: fs, r }, Surface::Torus { f, rmaj, rmin }) = (a, b) else {
        return None;
    };
    let z = f.z.normalize();
    let w = fs.o - f.o;
    let h = w.dot(&z);
    let radial = w - z * h;
    let rho = radial.norm();
    if h.abs() > tol || (rho - rmaj).abs() > tol || *r > rmin + tol || rho <= tol {
        return None;
    }
    let mut out = Ssi {
        work: 1,
        ..Ssi::default()
    };
    if *r >= rmin - tol {
        out.tangent.push(IntCurve {
            c: Curve::Circle {
                c: fs.o,
                x: radial / rho,
                y: z,
                r: *rmin,
            },
            t0: 0.0,
            t1: TAU,
            closed: true,
            pcs: None,
        });
    }
    Some(out)
}

/// A B-spline surface that is an extrusion: of degree 1 one way with two rows, the second the
/// first moved by one vector with the same weights. Its base curve (the first row), the vector,
/// and whether the extrusion runs along u (else along v), with the surface's own range that way.
fn nurbs_extrusion(s: &Surface) -> Option<(Curve, V3, bool, (f64, f64))> {
    use super::nurbs::{NurbsCurve, dehom};
    let Surface::Nurbs(n) = s else {
        return None;
    };
    let rows: [Vec<super::nurbs::H>; 2];
    let (along_u, knots, degree, range);
    if n.du == 1 && n.cps.len() == 2 {
        rows = [n.cps[0].clone(), n.cps[1].clone()];
        (along_u, knots, degree) = (true, n.kv.clone(), n.dv);
        range = (n.ku[1], n.ku[2]);
    } else if n.dv == 1 && n.cps.iter().all(|r| r.len() == 2) {
        rows = [
            n.cps.iter().map(|r| r[0]).collect(),
            n.cps.iter().map(|r| r[1]).collect(),
        ];
        (along_u, knots, degree) = (false, n.ku.clone(), n.du);
        range = (n.kv[1], n.kv[2]);
    } else {
        return None;
    }
    if !(range.1 > range.0) || rows[0].len() != rows[1].len() || rows[0].is_empty() {
        return None;
    }
    let d = dehom(&rows[1][0]) - dehom(&rows[0][0]);
    let size = rows[0]
        .iter()
        .map(|h| dehom(h).coords.norm())
        .fold(d.norm(), f64::max);
    let same = rows[0].iter().zip(&rows[1]).all(|(a, b)| {
        (a.w - b.w).abs() <= 1e-14 * a.w.abs()
            && ((dehom(b) - dehom(a)) - d).norm() <= tol::REL_FINE * (1.0 + size)
    });
    if !same || d.norm() <= tol::point() {
        return None;
    }
    let c = NurbsCurve::new(degree, knots, rows[0].clone()).ok()?;
    Some((Curve::Nurbs(Arc::new(c)), d, along_u, range))
}

/// A plane and a B-spline surface that is an extrusion ([`nurbs_extrusion`]): as the plane and
/// that extrusion ([`plane_extrusion`]), exactly, the base curve meeting the plane. A plane along
/// the extrusion meets it in rulings; one through a point where the base curve only touches the
/// plane (a vault's crown on the plane across its top) is a curve of touching, not crossing.
fn plane_nurbs_extrusion(
    p: &Surface,
    e: &Surface,
    ue: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Option<Ssi> {
    let Surface::Plane { f } = p else {
        return None;
    };
    let (c, d, along_u, (r0, r1)) = nurbs_extrusion(e)?;
    // The extrusion's (curve, height) box: the surface's other parameter, and its own scaled to
    // the vector's 0..1.
    let (cr, er) = if along_u { (ue.1, ue.0) } else { (ue.0, ue.1) };
    let er = ((er.0 - r0) / (r1 - r0), (er.1 - r0) / (r1 - r0));
    let ext = Surface::Extrusion { c: c.clone(), d };
    let n = f.x.cross(&f.y);
    if n.dot(&d).abs() >= tol::REL_FINE * d.norm() {
        let curves = plane_extrusion(p, &ext, (cr, er), bb)?;
        return Some(Ssi {
            curves,
            work: 1,
            ..Ssi::default()
        });
    }
    let pad = (cr.1 - cr.0).abs() * tol::REL_POINT;
    let (lo, hi) = match c.nurbs_range() {
        Some((a, b)) => ((cr.0 - pad).max(a), (cr.1 + pad).min(b)),
        None => (cr.0 - pad, cr.1 + pad),
    };
    let bbig = bb.grow(bb.diagonal() * 0.01 + tol::point());
    let off = |t: f64| n.dot(&(c.point(t) - f.o));
    let h = 1e-6 * (hi - lo).abs().max(1e-12);
    let mut out = Ssi {
        work: 1,
        ..Ssi::default()
    };
    for t in curve_surface(&c, lo, hi, p) {
        let Some(line) = bound_line(c.point(t), d.normalize(), &bbig) else {
            continue;
        };
        let (a, b) = (off((t - h).max(lo)), off((t + h).min(hi)));
        if a * b < 0.0 || t - h < lo || t + h > hi {
            out.curves.push(line);
        } else {
            out.tangent.push(line);
        }
    }
    Some(out)
}

/// An extrusion and a surface unchanged along the extrusion's direction (a cylinder about a
/// parallel axis, another extrusion along it): the rulings through the points where the
/// extrusion's base curve meets the other surface (a swept planar region's side against a
/// drum it is cut from).
fn extrusion_along(
    e: &Surface,
    ue: ((f64, f64), (f64, f64)),
    s: &Surface,
    us: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Option<Vec<IntCurve>> {
    let Surface::Extrusion { c, d } = e else {
        return None;
    };
    let dn = d.normalize();
    let parallel = match s {
        Surface::Cylinder { f, .. } => f.z.normalize().cross(&dn).norm() < tol::ANGULAR_FINE,
        Surface::Extrusion { d: d2, .. } => d2.normalize().cross(&dn).norm() < tol::ANGULAR_FINE,
        _ => false,
    };
    if !parallel {
        return None;
    }
    let (u0, u1) = ue.0;
    let pad = (u1 - u0).abs() * tol::REL_POINT;
    let (lo, hi) = match c.nurbs_range() {
        Some((a, b)) => ((u0 - pad).max(a), (u1 + pad).min(b)),
        None => (u0 - pad, u1 + pad),
    };
    let bbig = bb.grow(bb.diagonal() * 0.01 + tol::point());
    let roots = curve_surface(c, lo, hi, s);
    // (No crossing, or one where the curve only touches the surface: the numeric engine, which
    // finds the points of contact.)
    let touching = |t: f64| {
        let h = 1e-6 * (hi - lo).abs().max(1e-12);
        match (
            s.signed_distance(&c.point(t - h)),
            s.signed_distance(&c.point(t + h)),
        ) {
            (Some(a), Some(b)) => a.signum() == b.signum(),
            _ => false,
        }
    };
    if crate::native::env_flag!("CADRS_SSI_DEBUG") {
        eprintln!(
            "extrusion along: {} roots {:?}, touching {:?}, d {:?}, s {:?}",
            roots.len(),
            roots,
            roots.iter().map(|&t| touching(t)).collect::<Vec<_>>(),
            dn,
            s.kind()
        );
    }
    if roots.is_empty() || roots.iter().any(|&t| touching(t)) {
        return None;
    }
    // Each ruling over where both patches run along it: the extrusion's v (λ = v |d|) and the
    // other's own height along the direction.
    let (dl, (ev0, ev1)) = (d.norm(), ue.1);
    let span_of = |p0: &P3| -> Option<(f64, f64)> {
        let (mut lo, mut hi) = (ev0.min(ev1) * dl, ev0.max(ev1) * dl);
        let (w0, w1) = (us.1.0.min(us.1.1), us.1.0.max(us.1.1));
        let (a, b) = match s {
            Surface::Cylinder { f, .. } => {
                let z = f.z.normalize();
                let k = dn.dot(&z);
                let h0 = (p0 - f.o).dot(&z);
                ((w0 - h0) / k, (w1 - h0) / k)
            }
            Surface::Extrusion { c: c2, d: d2 } => {
                let k = dn.dot(&d2.normalize()) / d2.norm();
                // Its point c2(u) + d2 v: v from where the ruling meets its base curve's plane
                // square to d2 (the projection of p0 on the base curve's line along d2).
                let base = c2.point(0.5 * (us.0.0 + us.0.1));
                let h0 = (p0 - base).dot(&d2.normalize()) / d2.norm();
                ((w0 - h0) / k, (w1 - h0) / k)
            }
            _ => return None,
        };
        lo = lo.max(a.min(b));
        hi = hi.min(a.max(b));
        (hi - lo > tol::point()).then_some((lo, hi))
    };
    let mut out = Vec::new();
    for t in roots {
        // Polished where the surface has a signed distance (a cylinder): Newton along the curve.
        let mut t = t;
        if s.signed_distance(&c.point(t)).is_some() {
            for _ in 0..20 {
                let f = s.signed_distance(&c.point(t)).unwrap_or(0.0);
                // (The distance's slope along the curve: its gradient on the tangent.)
                let (at, tangent, _) = c.d2(t);
                let df = match sdist_gradient(s, &at, &mut None) {
                    Some(n) => n.dot(&tangent),
                    None => {
                        let h = 1e-7 * (1.0 + t.abs());
                        (s.signed_distance(&c.point(t + h)).unwrap_or(0.0)
                            - s.signed_distance(&c.point(t - h)).unwrap_or(0.0))
                            / (2.0 * h)
                    }
                };
                if df.abs() < 1e-300 {
                    break;
                }
                let step = f / df;
                t = (t - step).clamp(lo, hi);
                if step.abs() < 1e-15 * (1.0 + t.abs()) {
                    break;
                }
            }
        }
        // Against another extrusion along the same direction: the two base curves' crossing in
        // the plane square to it, by Newton in both parameters (a copy moved a few microns
        // crosses at a hair of an angle, where one curve's root against the other's surface
        // is placed by its samples only).
        if let Surface::Extrusion { c: c2, .. } = s {
            let e1 = if dn.x.abs() < 0.9 { V3::x() } else { V3::y() };
            let e1 = (e1 - dn * e1.dot(&dn)).normalize();
            let e2 = dn.cross(&e1);
            let flat = |v: &V3| (v.dot(&e1), v.dot(&e2));
            let (s0, s1) = c2.nurbs_range().unwrap_or((us.0.0, us.0.1));
            let mut w = c2.closest(&c.point(t), s0, s1);
            for _ in 0..30 {
                let (pa, ta, _) = c.d2(t);
                let (pb, tb, _) = c2.d2(w);
                let (fx, fy) = flat(&(pa - pb));
                let ((ax, ay), (bx, by)) = (flat(&ta), flat(&tb));
                // [ta, −tb] (dt, dw) = −f
                let det = ax * -by - (-bx) * ay;
                if det.abs() < 1e-300 {
                    break;
                }
                let dt = (-fx * -by - (-bx) * -fy) / det;
                let dw = (ax * -fy - (-fx) * ay) / det;
                t = (t + dt).clamp(lo, hi);
                w = (w + dw).clamp(s0, s1);
                if dt.abs() < 1e-15 * (1.0 + t.abs()) && dw.abs() < 1e-15 * (1.0 + w.abs()) {
                    break;
                }
            }
        }
        let p0 = c.point(t);
        // (Where the patches only touch along it, a point: the numeric engine's.)
        let (l0, l1) = span_of(&p0)?;
        let _ = &bbig;
        out.push(IntCurve {
            c: Curve::Line { o: p0, d: dn },
            t0: l0,
            t1: l1,
            closed: false,
            pcs: None,
        });
    }
    Some(out)
}

/// A plane and an extrusion: rulings where the plane contains the direction, otherwise the
/// base curve projected along the direction onto the plane (an affine image: exact).
fn plane_extrusion(
    p: &Surface,
    e: &Surface,
    ue: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Option<Vec<IntCurve>> {
    let (Surface::Plane { f }, Surface::Extrusion { c, d }) = (p, e) else {
        return None;
    };
    let n = f.x.cross(&f.y);
    let (u0, u1) = ue.0;
    let pad = (u1 - u0).abs() * tol::REL_POINT;
    let (u0, u1) = (u0 - pad, u1 + pad);
    let dn = n.dot(d);
    // (Containing the direction to within a point over the patches' extent: projecting along
    // it would throw the curve out by the inverse of that sliver of an angle.)
    if dn.abs() < tol::REL_FINE * d.norm() || dn.abs() * bb.diagonal() < tol::point() * d.norm() {
        // Rulings through the points where the base curve meets the plane.
        let pl = Surface::Plane { f: *f };
        let bbig = bb.grow(bb.diagonal() * 0.01 + tol::point());
        let mut out = Vec::new();
        let (lo, hi) = match c.nurbs_range() {
            Some((a, b)) => (u0.max(a), u1.min(b)),
            None => (u0, u1),
        };
        for t in curve_surface(c, lo, hi, &pl) {
            out.extend(bound_line(c.point(t), d.normalize(), &bbig));
        }
        return Some(out);
    }
    // x ↦ x − d (n·(x − o)) / (n·d): the projection along d onto the plane.
    let m = nalgebra::Matrix3::identity() - d * n.transpose() / dn;
    let aff = Affine {
        m,
        t: d * (n.dot(&f.o.coords) / dn),
    };
    let (lo, hi) = match c.nurbs_range() {
        Some((a, b)) => (u0.max(a), u1.min(b)),
        None => (u0, u1),
    };
    // A whole turn of a circle or ellipse: exactly one, from the face's own start, unpadded (a
    // padded turn overshoots its start, and the closed curve then misses the seam's vertex by
    // the pad times the radius).
    let (lo, hi) = if c.is_periodic() && (ue.0.1 - ue.0.0).abs() >= TAU - tol::ANGULAR {
        (ue.0.0, ue.0.0 + TAU)
    } else {
        (lo, hi)
    };
    if hi <= lo {
        return Some(vec![]);
    }
    let curve = match c {
        Curve::Line { o, d: dl } => {
            let o2 = aff.point(o);
            let d2 = m * dl;
            Curve::Line { o: o2, d: d2 }
        }
        Curve::Circle { .. } | Curve::Ellipse { .. } => {
            Curve::Nurbs(Arc::new(c.to_nurbs(lo, hi).transformed(&aff)))
        }
        Curve::Nurbs(nc) => Curve::Nurbs(Arc::new(nc.transformed(&aff))),
    };
    // Closed: a whole circle, or a closed B-spline over its whole range (its ends one point).
    let whole_spline = c.nurbs_range().is_some_and(|(a, b)| {
        lo <= a + tol::REL_POINT * (b - a).abs()
            && hi >= b - tol::REL_POINT * (b - a).abs()
            && (c.point(a) - c.point(b)).norm() <= tol::point()
    });
    let closed = (c.is_periodic() && (hi - lo) >= TAU - tol::ANGULAR) || whole_spline;
    Some(vec![IntCurve {
        c: curve,
        t0: lo,
        t1: hi,
        closed,
        pcs: None,
    }])
}

/// A plane and a cone meet in a conic: in the cone's frame, with g(u) = n_x cos u + n_y sin u,
/// the plane n·X = c gives v = (c − r g)/(s g + n_z k) (s, k the sine and cosine of the half
/// angle), so X·D = (A cos u, A sin u, k(c − r g)) with D = s g + n_z k and A = r n_z k + s c:
/// with the half-angle substitution a rational quadratic in t, exact as rational Bézier pieces.
/// The pieces cover the parts of the curve inside `bb`. None when the plane passes through the
/// apex (A = 0: lines, handled elsewhere or numerically).
fn plane_cone(fp: &Frame, fc: &Frame, r: f64, ang: f64, bb: &Bbox) -> Option<Vec<IntCurve>> {
    use super::nurbs::{H, NurbsCurve};
    let n = plane_n(fp);
    let nl = V3::new(n.dot(&fc.x), n.dot(&fc.y), n.dot(&fc.z));
    let c = n.dot(&(fp.o - fc.o));
    let (s, k) = ang.sin_cos();
    let q = nl.z * k;
    let a = r * q + s * c;
    if a.abs() < tol::REL * (1.0 + r.abs() + c.abs()) {
        return None;
    }
    let local_point = |u: f64| -> Option<P3> {
        let g = nl.x * u.cos() + nl.y * u.sin();
        let d = s * g + q;
        if d.abs() < 1e-14 {
            return None;
        }
        let v = (c - r * g) / d;
        let rho = r + s * v;
        // The cone's own sheet only (radius r + v sin a ≥ 0): the other nappe of the double
        // cone the conic lies on is no part of the surface (a cone past 90°, nearly flat,
        // has it a hair away).
        if rho < -tol::ROUNDOFF * (1.0 + r.abs()) {
            return None;
        }
        Some(fc.o + (fc.x * u.cos() + fc.y * u.sin()) * rho + fc.z * (k * v))
    };
    let inside = |u: f64| local_point(u).is_some_and(|p| bb.contains(&p));
    // Runs of u inside the box: an even sampling, and the u where the conic passes each box
    // corner's height along the axis (a conic of a plane nearly along the axis is huge, its
    // part in the box a sliver of u between even samples).
    let m = 360;
    let mut us: Vec<f64> = (0..m).map(|i| TAU * i as f64 / m as f64).collect();
    let (gr, phi) = (nl.x.hypot(nl.y), nl.y.atan2(nl.x));
    if k.abs() > tol::ANGULAR_FINE && gr > tol::ANGULAR_FINE {
        for kx in 0..8 {
            let corner = P3::new(
                if kx & 1 == 0 { bb.min.x } else { bb.max.x },
                if kx & 2 == 0 { bb.min.y } else { bb.max.y },
                if kx & 4 == 0 { bb.min.z } else { bb.max.z },
            );
            let v = (corner - fc.o).dot(&fc.z) / k;
            // v(u) = (c − r g) / (s g + q) at that v: g = (c − v q) / (v s + r), g = gr cos(u − φ).
            let den = v * s + r;
            if den.abs() < tol::TINY {
                continue;
            }
            let g = (c - v * q) / den;
            if g.abs() <= gr {
                let w = (g / gr).acos();
                for u in [phi + w, phi - w] {
                    let u = u.rem_euclid(TAU);
                    // Either side of it too (the conic's part in the box may be thinner than
                    // the even step).
                    us.extend([
                        u,
                        (u - tol::REL_POINT).rem_euclid(TAU),
                        (u + tol::REL_POINT).rem_euclid(TAU),
                    ]);
                }
            }
        }
    }
    // Exactly where the conic crosses each side of the box, and its asymptotes (D = 0): on
    // e·X = h, (e·o − h)·D + A (e·x cos u + e·y sin u) + k (e·z)(c − r g) = 0 is
    // α cos u + β sin u + γ = 0. Between neighbouring crossings the conic is wholly in or out
    // of the box, so a sample between each two finds every run, however thin (a plane a little
    // off the axis meets a cone's patch in a sliver of u, bounded by the box's sides).
    let mut cross = |al: f64, be: f64, ga: f64| {
        let rr = al.hypot(be);
        if rr < tol::TINY || ga.abs() > rr {
            return;
        }
        let (ph, w) = (be.atan2(al), (-ga / rr).clamp(-1.0, 1.0).acos());
        us.extend([(ph + w).rem_euclid(TAU), (ph - w).rem_euclid(TAU)]);
    };
    for j in 0..3 {
        let e = V3::ith(j, 1.0);
        let (ex, ey, ez) = (fc.x.dot(&e), fc.y.dot(&e), fc.z.dot(&e));
        for h in [bb.min[j], bb.max[j]] {
            let oe = fc.o[j] - h;
            cross(
                oe * s * nl.x + a * ex - k * ez * r * nl.x,
                oe * s * nl.y + a * ey - k * ez * r * nl.y,
                oe * q + k * ez * c,
            );
        }
    }
    cross(s * nl.x, s * nl.y, q);
    us.sort_by(f64::total_cmp);
    us.dedup_by(|a, b| (*a - *b).abs() < tol::REL_FINE);
    let mids: Vec<f64> = us
        .iter()
        .zip(us.iter().skip(1).chain(std::iter::once(&(us[0] + TAU))))
        .map(|(x, y)| (0.5 * (x + y)).rem_euclid(TAU))
        .collect();
    us.extend(mids);
    us.sort_by(f64::total_cmp);
    us.dedup_by(|a, b| (*a - *b).abs() < tol::REL_FINE);
    let m = us.len();
    let ins: Vec<bool> = us.iter().map(|&u| inside(u)).collect();
    if !ins.iter().any(|x| *x) {
        return Some(vec![]);
    }
    let edge_of = |a: f64, b: f64| -> f64 {
        // The boundary between an inside `a` and an outside `b`.
        super::math::bisect(a, b, &inside).0
    };
    // The sample `i` steps on from `start`, unwrapped past 2π.
    let at = |start: usize, i: usize| us[(start + i) % m] + if start + i >= m { TAU } else { 0.0 };
    let mut runs: Vec<(f64, f64, bool)> = Vec::new();
    match (0..m).find(|&i| !ins[i]) {
        None => runs.push((0.0, TAU, true)),
        Some(start) => {
            let mut i = 0;
            while i < m {
                if ins[(start + i) % m] {
                    let mut e = i;
                    while e + 1 < m && ins[(start + e + 1) % m] {
                        e += 1;
                    }
                    // Samples before and after the run are outside (the run starts after the
                    // outside sample `start`, and ends before one).
                    let ua = edge_of(at(start, i), at(start, i - 1));
                    let ub = edge_of(at(start, e), at(start, e + 1));
                    runs.push((ua, ub, false));
                    i = e + 1;
                } else {
                    i += 1;
                }
            }
        }
    }
    let to_world = |h: &nalgebra::Vector4<f64>| -> H {
        let p = fc.o.coords * h.w + fc.x * h.x + fc.y * h.y + fc.z * h.z;
        H::new(p.x, p.y, p.z, h.w)
    };
    // One rational quadratic Bézier piece on [ua, ub] (|ub − ua| < π), homogeneous, local.
    let piece = |ua: f64, ub: f64| -> [nalgebra::Vector4<f64>; 3] {
        let um = 0.5 * (ua + ub);
        let tt = (0.25 * (ub - ua)).tan();
        let (cm, sm) = (um.cos(), um.sin());
        let at = |tau: f64| -> nalgebra::Vector4<f64> {
            let t = -tt + 2.0 * tt * tau;
            let (c1, s1, one) = (1.0 - t * t, 2.0 * t, 1.0 + t * t);
            let cu = cm * c1 - sm * s1;
            let su = sm * c1 + cm * s1;
            let g = nl.x * cu + nl.y * su;
            nalgebra::Vector4::new(a * cu, a * su, k * (c * one - r * g), s * g + q * one)
        };
        let (p0, pm, p1) = (at(0.0), at(0.5), at(1.0));
        [p0, pm * 2.0 - (p0 + p1) * 0.5, p1]
    };
    let mut out = Vec::new();
    for (ua, ub, closed) in runs {
        if ub - ua < tol::ROUNDOFF {
            continue;
        }
        // Pieces of at most π/4 whose weights share one sign.
        let mut spans: Vec<(f64, f64)> = Vec::new();
        let n0 = ((ub - ua) / (PI / 4.0)).ceil().max(1.0) as usize;
        let mut stack: Vec<(f64, f64)> = (0..n0)
            .rev()
            .map(|i| {
                (
                    ua + (ub - ua) * i as f64 / n0 as f64,
                    ua + (ub - ua) * (i + 1) as f64 / n0 as f64,
                )
            })
            .collect();
        while let Some((x, y)) = stack.pop() {
            let b = piece(x, y);
            let pos = b.iter().all(|h| h.w > tol::TINY);
            let neg = b.iter().all(|h| h.w < -tol::TINY);
            if pos || neg || y - x < tol::point() {
                spans.push((x, y));
            } else {
                let mid = 0.5 * (x + y);
                stack.push((mid, y));
                stack.push((x, mid));
            }
        }
        let mut cps: Vec<H> = Vec::new();
        let mut knots = vec![0.0; 3];
        for (i, &(x, y)) in spans.iter().enumerate() {
            let mut b = piece(x, y);
            if b[0].w < 0.0 {
                for h in b.iter_mut() {
                    *h = -*h;
                }
            }
            if let Some(last) = cps.last() {
                let f = last.w / b[0].w;
                for h in b.iter_mut() {
                    *h *= f;
                }
                cps.push(to_world(&b[1]));
                cps.push(to_world(&b[2]));
            } else {
                cps.extend(b.iter().map(to_world));
            }
            let kv = (i + 1) as f64;
            if i + 1 < spans.len() {
                knots.extend([kv, kv]);
            } else {
                knots.extend([kv; 3]);
            }
        }
        let nc = NurbsCurve {
            degree: 2,
            knots,
            cps,
        };
        let (t0, t1) = nc.range();
        out.push(IntCurve {
            c: Curve::Nurbs(std::sync::Arc::new(nc)),
            t0,
            t1,
            closed,
            pcs: None,
        });
    }
    Some(out)
}

fn bound_line(o: P3, d: V3, bb: &Bbox) -> Option<IntCurve> {
    // Clip the line to the box (slabs).
    let (mut t0, mut t1) = (f64::NEG_INFINITY, f64::INFINITY);
    for k in 0..3 {
        let (lo, hi) = (bb.min[k], bb.max[k]);
        if d[k].abs() < 1e-14 {
            if o[k] < lo - tol::ROUNDOFF || o[k] > hi + tol::ROUNDOFF {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo - o[k]) / d[k], (hi - o[k]) / d[k]);
        let (a, b) = if a < b { (a, b) } else { (b, a) };
        t0 = t0.max(a);
        t1 = t1.min(b);
    }
    if t1 - t0 < tol::ROUNDOFF {
        return None;
    }
    Some(IntCurve {
        c: Curve::Line { o, d },
        t0,
        t1,
        closed: false,
        pcs: None,
    })
}

fn circle(c: P3, n: V3, r: f64) -> IntCurve {
    let f = Frame::from_z(c, n);
    IntCurve {
        c: Curve::Circle {
            c,
            x: f.x,
            y: f.y,
            r,
        },
        t0: 0.0,
        t1: TAU,
        closed: true,
        pcs: None,
    }
}

/// A cone and a cone or cylinder whose axes cross at a point as far from the one's side as from
/// the other's (both lie round the ball about that point: a cone turned about a line through
/// its axis and where it was, a cone bored square by a drill it fits) meet in two conics, not
/// a quartic. About the crossing P a cone of axis z, its apex h back along it, is
/// |x − P|² − ρ² = π(x)² / cos² a with π(x) = (x − P)·z + h sin² a, the plane of the circle
/// where it touches the ball (a cylinder the same with a = 0 and π through P), so on both
/// π₁ / cos a₁ = ± π₂ / cos a₂: two planes, each cutting the cone in a conic. The conics cross
/// where the two surfaces touch, which a marcher takes thousands of points to pass. None for
/// any other pair.
fn round_a_common_sphere(
    a: &Surface,
    b: &Surface,
    bb: &Bbox,
    run_tol: f64,
) -> Option<Vec<IntCurve>> {
    let (cone, other) = match (a, b) {
        (Surface::Cone { .. }, Surface::Cone { .. } | Surface::Cylinder { .. }) => (a, b),
        (Surface::Cylinder { .. }, Surface::Cone { .. }) => (b, a),
        _ => return None,
    };
    let (o1, z1) = cone.axis()?;
    let (o2, z2) = other.axis()?;
    let (z1, z2) = (z1.normalize(), z2.normalize());
    let size = bb.diagonal().max(tol::point());
    // Where the axes cross.
    let w = o2 - o1;
    let n = z1.cross(&z2);
    let nn = n.norm_squared();
    if nn < tol::ANGULAR * tol::ANGULAR || w.dot(&n).abs() / nn.sqrt() > tol::REL * size {
        return None;
    }
    let p = o1 + z1 * (w.cross(&z2).dot(&n) / nn);
    // Of each: cos a, the offset of its circle's plane from P along its axis, and the ball's
    // radius it lies round.
    let about = |s: &Surface, z: &V3| -> Option<(f64, f64, f64)> {
        match s {
            Surface::Cone { f, r, a } => {
                let (sn, cs) = a.sin_cos();
                if sn.abs() < tol::ANGULAR_FINE || cs.abs() < tol::ANGULAR_FINE {
                    return None;
                }
                let apex = f.o - f.z * (r * cs / sn);
                let h = (p - apex).dot(z);
                Some((cs, h * sn * sn, (h * sn).abs()))
            }
            Surface::Cylinder { r, .. } => Some((1.0, 0.0, *r)),
            _ => None,
        }
    };
    let (c1, k1, rho1) = about(cone, &z1)?;
    let (c2, k2, rho2) = about(other, &z2)?;
    if (rho1 - rho2).abs() > tol::REL * (rho1 + rho2 + size) {
        return None;
    }
    let mut out = Vec::new();
    for sign in [-1.0, 1.0] {
        let m = z1 / c1 + z2 * (sign / c2);
        let len = m.norm();
        if len < tol::ANGULAR {
            return None;
        }
        let offset = (k1 / c1 + sign * k2 / c2) / len;
        let normal = m / len;
        let plane = Surface::Plane {
            f: Frame::from_z(p - normal * offset, normal),
        };
        out.extend(analytic(&plane, cone, bb, run_tol)?);
    }
    Some(out)
}

/// The corners of a patch that is straight both ways (degree 1 by 1, four poles of one
/// weight): at (s, t) in the unit square it is P₀₀ + s (P₁₀ − P₀₀) + t (P₀₁ − P₀₀) + s t D,
/// D = P₁₁ − P₁₀ − P₀₁ + P₀₀. None for any other B-spline.
fn bilinear_corners(n: &super::nurbs::NurbsSurface) -> Option<[P3; 4]> {
    if n.du != 1 || n.dv != 1 || n.cps.len() != 2 || n.cps[0].len() != 2 || n.cps[1].len() != 2 {
        return None;
    }
    let w = n.cps[0][0].w;
    if !(w > 0.0) || n.cps.iter().flatten().any(|h| (h.w - w).abs() > 1e-14 * w) {
        return None;
    }
    let p = |i: usize, j: usize| super::nurbs::dehom(&n.cps[i][j]);
    Some([p(0, 0), p(1, 0), p(0, 1), p(1, 1)])
}

/// A plane and a patch straight both ways: on the patch the plane's distance is
/// α + β s + γ t + δ s t, nil along t = −(α + β s) / (γ + δ s), a conic drawn exactly as a
/// rational quadratic in s (a parabola where δ is nil), or two of the patch's own rulings
/// where the plane touches it at a saddle point (α δ = β γ: (s − s₀)(t − t₀) = 0), or one
/// where the plane holds a ruling. None for another B-spline, or a plane holding the patch.
fn plane_bilinear(fp: &Frame, n: &super::nurbs::NurbsSurface) -> Option<Vec<IntCurve>> {
    use super::nurbs::{H, NurbsCurve};
    let [p00, p10, p01, p11] = bilinear_corners(n)?;
    let nrm = plane_n(fp);
    let off = |p: &P3| nrm.dot(&(p - fp.o));
    let (d00, d10, d01, d11) = (off(&p00), off(&p10), off(&p01), off(&p11));
    let (al, be, ga, de) = (d00, d10 - d00, d01 - d00, d11 - d10 - d01 + d00);
    let size = (p10 - p00)
        .norm()
        .max((p01 - p00).norm())
        .max((p11 - p00).norm())
        .max(tol::point());
    let nil = 1e-12 * size;
    if [al, be, ga, de].iter().all(|x| x.abs() <= nil) {
        return None;
    }
    let at = |s: f64, t: f64| -> P3 {
        P3::from(
            p00.coords * ((1.0 - s) * (1.0 - t))
                + p10.coords * (s * (1.0 - t))
                + p01.coords * ((1.0 - s) * t)
                + p11.coords * (s * t),
        )
    };
    let ruling = |a: P3, b: P3| -> Option<IntCurve> {
        let d = b - a;
        let len = d.norm();
        (len > tol::ROUNDOFF).then(|| IntCurve {
            c: Curve::Line { o: a, d: d / len },
            t0: 0.0,
            t1: len,
            closed: false,
            pcs: None,
        })
    };
    let inside = |x: f64| (-1e-12..=1.0 + 1e-12).contains(&x);
    let mut out = Vec::new();
    // A saddle touched, or a ruling held: the patch's own lines.
    if de.abs() > nil && (al * de - be * ga).abs() <= nil * (de.abs() + be.abs() + ga.abs()) {
        let (s0, t0) = (-ga / de, -be / de);
        if inside(s0) {
            out.extend(ruling(at(s0, 0.0), at(s0, 1.0)));
        }
        if inside(t0) {
            out.extend(ruling(at(0.0, t0), at(1.0, t0)));
        }
        return Some(out);
    }
    if de.abs() <= nil && ga.abs() <= nil {
        // (Nil along a line of constant s.)
        let s0 = -al / be;
        if inside(s0) {
            out.extend(ruling(at(s0, 0.0), at(s0, 1.0)));
        }
        return Some(out);
    }
    // t along s, and the stretches of s in the patch where t is in it too, clear of the pole.
    let t_of = |s: f64| -(al + be * s) / (ga + de * s);
    let mut cuts = vec![0.0, 1.0];
    let mut cut = |num: f64, den: f64| {
        if den.abs() > nil {
            cuts.push(num / den);
        }
    };
    cut(-ga, de);
    cut(-al, be);
    cut(-(al + ga), be + de);
    cuts.retain(|c| (0.0..=1.0).contains(c));
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for w in cuts.windows(2) {
        let t = t_of(0.5 * (w[0] + w[1]));
        if !(t.is_finite() && (0.0..=1.0).contains(&t)) {
            continue;
        }
        match spans.last_mut() {
            Some(last) if (last.1 - w[0]).abs() < 1e-12 => last.1 = w[1],
            _ => spans.push((w[0], w[1])),
        }
    }
    for (sa, sb) in spans {
        if sb - sa < 1e-9 {
            continue;
        }
        // The curve's homogeneous point at s: the patch's point at (s, t(s)) times γ + δ s, a
        // quadratic in s, so three of its values are its Bézier points.
        let hom_at = |s: f64| -> H {
            let w = ga + de * s;
            let (tn, sn) = (-(al + be * s), s);
            // P(s, t) w with t w = tn: P₀₀ w + s w (P₁₀ − P₀₀) + tn (P₀₁ − P₀₀) + s tn D.
            let p = p00.coords * w
                + (p10 - p00) * (sn * w)
                + (p01 - p00) * tn
                + (p11.coords - p10.coords - p01.coords + p00.coords) * (sn * tn);
            H::new(p.x, p.y, p.z, w)
        };
        let (mut h0, mut hm, mut h1) = (hom_at(sa), hom_at(0.5 * (sa + sb)), hom_at(sb));
        if h0.w < 0.0 || h1.w < 0.0 {
            (h0, hm, h1) = (-h0, -hm, -h1);
        }
        let mid = hm * 2.0 - (h0 + h1) * 0.5;
        if !(h0.w > 0.0 && h1.w > 0.0 && mid.w > 0.0) {
            // (Up to the pole: the marcher's.)
            return None;
        }
        let c = NurbsCurve::new(2, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], vec![h0, mid, h1]).ok()?;
        out.push(IntCurve {
            c: Curve::Nurbs(Arc::new(c)),
            t0: 0.0,
            t1: 1.0,
            closed: false,
            pcs: None,
        });
    }
    Some(out)
}

/// A cylinder and a patch straight both ways, where every ruling of the cylinder crosses the
/// patch once (a drum topped by a saddle): the loop of those crossings, each exact (seen
/// along the axis the patch is a quadrilateral, and a point's place in it the root of a
/// quadratic), fitted round the cylinder as [`cylinder_loops`] fits its own. None where some
/// ruling misses the patch or crosses it twice.
fn cylinder_bilinear(fc: &Frame, r: f64, n: &super::nurbs::NurbsSurface) -> Option<Vec<IntCurve>> {
    let [p00, p10, p01, p11] = bilinear_corners(n)?;
    let (x, z) = (fc.x.normalize(), fc.z.normalize());
    let y = z.cross(&x);
    let flat = |v: V3| (v.dot(&x), v.dot(&y));
    let cross = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 - a.1 * b.0;
    let (a0, e, f, g) = (
        flat(p00 - fc.o),
        flat(p10 - p00),
        flat(p01 - p00),
        flat(p11.coords - p10.coords - p01.coords + p00.coords),
    );
    // Where the ruling at θ crosses: its place (s, t) in the patch, if it has just one.
    let place = |th: f64| -> Option<(f64, f64)> {
        let h = (r * th.cos() - a0.0, r * th.sin() - a0.1);
        // h = s e + t f + s t g: crossed with e + t g, a quadratic in t.
        let (k2, k1, k0) = (cross(f, g), cross(f, e) - cross(h, g), -cross(h, e));
        let scale = k2.abs() + k1.abs() + k0.abs();
        let ts: Vec<f64> = if k2.abs() <= 1e-13 * scale {
            if k1.abs() <= 1e-13 * scale {
                return None;
            }
            vec![-k0 / k1]
        } else {
            let disc = k1 * k1 - 4.0 * k2 * k0;
            if disc < 0.0 {
                return None;
            }
            let q = -0.5 * (k1 + k1.signum() * disc.sqrt());
            let q = if k1 == 0.0 { 0.5 * disc.sqrt() } else { q };
            vec![q / k2, if q != 0.0 { k0 / q } else { f64::NAN }]
        };
        let mut found = None;
        for t in ts {
            let d = (e.0 + t * g.0, e.1 + t * g.1);
            let len = d.0 * d.0 + d.1 * d.1;
            if !(t.is_finite() && len > 0.0) {
                continue;
            }
            let s = ((h.0 - t * f.0) * d.0 + (h.1 - t * f.1) * d.1) / len;
            if (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&t) {
                if found.is_some() {
                    return None;
                }
                found = Some((s, t));
            }
        }
        found
    };
    const N: usize = 256;
    if (0..N).any(|i| place(TAU * i as f64 / N as f64).is_none()) {
        return None;
    }
    let at = |th: f64| -> P3 {
        // (Between the samples a place may fail by a hair at the patch's edge: the nearest.)
        let (s, t) = place(th).unwrap_or_else(|| {
            let i = (th / TAU * N as f64).round();
            place(TAU * i / N as f64).unwrap_or((0.5, 0.5))
        });
        P3::from(
            p00.coords * ((1.0 - s) * (1.0 - t))
                + p10.coords * (s * (1.0 - t))
                + p01.coords * ((1.0 - s) * t)
                + p11.coords * (s * t),
        )
    };
    let fit_tol = (0.1 * tol::point()).max(1e-10 * r);
    let mut ts: Vec<f64> = (0..64).map(|i| TAU * i as f64 / 64.0).collect();
    let mut fit = None;
    for _ in 0..14 {
        let mut params = ts.clone();
        params.push(TAU);
        let pts: Vec<P3> = ts.iter().map(|&t| at(t)).collect();
        let c = super::nurbs::NurbsCurve::interpolate_periodic(&pts, &params, 3)?;
        let mut next = Vec::with_capacity(ts.len() * 2);
        let mut fine = true;
        for k in 0..ts.len() {
            let (t0, t1) = (params[k], params[k + 1]);
            next.push(t0);
            let tm = 0.5 * (t0 + t1);
            if (c.point(tm) - at(tm)).norm() > fit_tol {
                next.push(tm);
                fine = false;
            }
        }
        fit = Some(c);
        if fine {
            break;
        }
        ts = next;
    }
    Some(vec![IntCurve {
        c: Curve::Nurbs(Arc::new(fit?)),
        t0: 0.0,
        t1: TAU,
        closed: true,
        pcs: None,
    }])
}

/// Two cylinders of one radius whose axes cross (a Steinmetz pair, a cross-drilled hole) meet
/// in two ellipses: a point as far from both axes has w·z₁ = ±w·z₂ (w from the axes' crossing),
/// so it lies in one of the two planes through the crossing square to z₁ ∓ z₂, and each plane cuts
/// the first cylinder in an ellipse about the crossing, its minor axis r square to the axis and
/// its major axis r / |n·z₁|. The two ellipses cross where the cylinders touch. None for other
/// pairs (the quartic is marched).
fn equal_cylinders_crossing(
    f1: &Frame,
    r1: f64,
    f2: &Frame,
    r2: f64,
    bb: &Bbox,
) -> Option<Vec<IntCurve>> {
    let size = bb.diagonal().max(r1 + r2);
    if (r1 - r2).abs() > tol::REL * (r1 + r2) {
        return None;
    }
    let (z1, z2) = (f1.z.normalize(), f2.z.normalize());
    // The axes' nearest points; they must meet.
    let w = f2.o - f1.o;
    let n = z1.cross(&z2);
    let nn = n.norm_squared();
    if nn < tol::ANGULAR * tol::ANGULAR {
        return None;
    }
    if (w.dot(&n)).abs() / nn.sqrt() > tol::REL * size {
        return None;
    }
    let s = w.cross(&z2).dot(&n) / nn;
    let o = f1.o + z1 * s;
    let r = 0.5 * (r1 + r2);
    let mut out = Vec::new();
    for m in [z1 - z2, z1 + z2] {
        let Some(nrm) = m.try_normalize(tol::ANGULAR) else {
            continue;
        };
        let c = nrm.dot(&z1).abs();
        if c < tol::ANGULAR {
            continue;
        }
        let x = nrm.cross(&z1).normalize();
        let y = nrm.cross(&x);
        out.push(IntCurve {
            c: Curve::Ellipse {
                c: o,
                x,
                y,
                a: r,
                b: r / c,
            },
            t0: 0.0,
            t1: TAU,
            closed: true,
            pcs: None,
        });
    }
    Some(out)
}

/// Two cylinders whose axes cross at an angle, where every generator of the first (at angle θ
/// round it) meets the second twice: the two loops `s±(θ)` along the generators, each closed in
/// θ, exact at every θ (the generator's meeting with the second is a quadratic in s). Fitted by
/// θ as cubics through exact points, halved until within a tenth of the point tolerance. None
/// where some generator misses the second or touches it (the loops join: the numeric engine's),
/// equal cylinders a hair off meeting (their loops a hair apart where they nearly touch).
fn cylinder_loops(f1: &Frame, r1: f64, f2: &Frame, r2: f64) -> Option<Vec<IntCurve>> {
    // (Equal radii only, the pair whose loops nearly meet at two points at once: a fillet's
    // cylinder crossing a smaller round near touching it is the numeric engine's, quicker by far.)
    if (r1 - r2).abs() > 1e-6 * (r1 + r2) {
        return None;
    }
    let (z1, z2) = (f1.z.normalize(), f2.z.normalize());
    let (x1, y1) = (f1.x.normalize(), z1.cross(&f1.x.normalize()));
    let perp = |v: V3| v - z2 * v.dot(&z2);
    let zp = perp(z1);
    let a = zp.norm_squared();
    if a < tol::ANGULAR {
        return None;
    }
    // The quadratic a s² + 2 b s + c = 0 along the generator at θ, and its discriminant.
    let quad = |t: f64| {
        let q = perp(f1.o + (x1 * t.cos() + y1 * t.sin()) * r1 - f2.o);
        let b = q.dot(&zp);
        (b, b * b - a * (q.norm_squared() - r2 * r2))
    };
    // (A tenth of the point tolerance, or a ten-billionth of the cylinders' size: a cylinder
    // 37 m across fitted to 1e-7 took tens of thousands of points.)
    let fit_tol = (0.1 * tol::point()).max(1e-10 * (r1 + r2));
    const N: usize = 2048;
    let discs: Vec<f64> = (0..N).map(|i| quad(TAU * i as f64 / N as f64).1).collect();
    let point = |t: f64, root: f64| {
        let (b, _) = quad(t);
        f1.o + (x1 * t.cos() + y1 * t.sin()) * r1 + z1 * ((-b + root) / a)
    };
    // Each loop as a closed curve in a parameter ψ, from its exact point at each ψ: cubics
    // through them, halved until within a tenth of the point tolerance.
    let fitted = |at: &dyn Fn(f64) -> P3| -> Option<IntCurve> {
        let mut ts: Vec<f64> = (0..64).map(|i| TAU * i as f64 / 64.0).collect();
        let mut fit = None;
        for _ in 0..14 {
            let mut params = ts.clone();
            params.push(TAU);
            let pts: Vec<P3> = ts.iter().map(|&t| at(t)).collect();
            let c = NurbsCurve::interpolate_periodic(&pts, &params, 3)?;
            let mut next = Vec::with_capacity(ts.len() * 2);
            let mut fine = true;
            for k in 0..ts.len() {
                let (t0, t1) = (params[k], params[k + 1]);
                next.push(t0);
                let tm = 0.5 * (t0 + t1);
                if (c.point(tm) - at(tm)).norm() > fit_tol {
                    next.push(tm);
                    fine = false;
                }
            }
            fit = Some(c);
            if fine {
                break;
            }
            ts = next;
        }
        Some(IntCurve {
            c: Curve::Nurbs(std::sync::Arc::new(fit?)),
            t0: 0.0,
            t1: TAU,
            closed: true,
            pcs: None,
        })
    };
    let room = 1e-12 * a * r2 * r2;
    // Only near touching: where some generator comes within a hair of touching the second
    // cylinder (the loops nearly meet there, two equal cylinders a hair off crossing), which the
    // numeric engine follows badly; elsewhere it is faster and as good.
    // (A turn of the discriminant near nought: a local extremum, not where it changes sign,
    // which every pair whose generators partly miss has.)
    let near = (0..N)
        .filter(|&i| {
            let (l, m, r) = (discs[(i + N - 1) % N], discs[i], discs[(i + 1) % N]);
            let extremum = (m - l) * (r - m) <= 0.0;
            let no_crossing = l.signum() == m.signum() && m.signum() == r.signum();
            extremum && no_crossing
        })
        .map(|i| discs[i].abs())
        .fold(f64::INFINITY, f64::min);
    // Near touching only: some generator within a hair of touching the second cylinder (the
    // fit costs more than the numeric engine's march where nothing is near), and not touching
    // (a turn of the discriminant at nought: the loops join there, the numeric engine's).
    let closest = discs.iter().map(|d| d.abs()).fold(f64::INFINITY, f64::min);
    if closest > 1e-4 * a * r2 * r2 || near < 1e-10 * a * r2 * r2 {
        return None;
    }
    let mut out = Vec::new();
    if discs.iter().all(|&d| d > room) {
        // Every generator meets it twice: two loops all the way round, s±(θ).
        for sign in [1.0, -1.0] {
            out.push(fitted(&|t: f64| {
                point(t, sign * quad(t).1.max(0.0).sqrt())
            })?);
        }
        return Some(out);
    }
    // Else each stretch of θ where the generators meet it: one loop, out along s+ and back along
    // s−, the two joined where the generator touches (the discriminant's roots α < β). In
    // θ = c + h cos ψ the root √disc ∝ sin ψ near the ends, so s = (−b + √disc·sgn sin ψ) / a is
    // smooth round the whole loop.
    let root = |mut lo: f64, mut hi: f64| {
        // Bisection on the sign change between lo (≤ 0) and hi (> 0), to the last bit.
        for _ in 0..200 {
            let m = 0.5 * (lo + hi);
            if m <= lo.min(hi) || m >= lo.max(hi) {
                break;
            }
            if quad(m).1 > 0.0 {
                hi = m;
            } else {
                lo = m;
            }
        }
        hi
    };
    let step = TAU / N as f64;
    let start = discs.iter().position(|&d| d <= 0.0)?;
    let mut k = 0;
    while k < N {
        let i = (start + k) % N;
        let j = (i + 1) % N;
        if discs[i] <= 0.0 && discs[j] > 0.0 {
            // A stretch begins between i and j; find where it ends.
            let t_in = start as f64 * step + k as f64 * step;
            let alpha = root(t_in, t_in + step);
            let mut m = k + 1;
            while m < N && discs[(start + m) % N] > 0.0 {
                m += 1;
            }
            let t_out = start as f64 * step + m as f64 * step;
            let beta = root(t_out, t_out - step);
            let (c, h) = (0.5 * (alpha + beta), 0.5 * (beta - alpha));
            if h <= 0.0 {
                return None;
            }
            out.push(fitted(&|psi: f64| {
                let t = c + h * psi.cos();
                let sq = quad(t).1.max(0.0).sqrt();
                point(t, if psi.sin() >= 0.0 { sq } else { -sq })
            })?);
            k = m;
        } else {
            k += 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A cone's apex: where its radius r + v sin a is 0, at v = −r / sin a along its generators
/// (its point o + ρ·r + v·(ρ sin a + z cos a)).
fn cone_apex(f: &Frame, r: f64, a: f64) -> P3 {
    f.o - f.z * (r / a.sin() * a.cos())
}

fn plane_n(f: &Frame) -> V3 {
    f.x.cross(&f.y)
}

/// Closed forms. `None` when the pair isn't handled here (try the other order, then numeric).
fn analytic(a: &Surface, b: &Surface, bb: &Bbox, run_tol: f64) -> Option<Vec<IntCurve>> {
    let bbig = bb.grow(bb.diagonal() * 0.01 + tol::point());
    if !crate::native::env_flag!("CADRS_NO_COMMON_SPHERE")
        && let Some(curves) = round_a_common_sphere(a, b, bb, run_tol)
    {
        return Some(curves);
    }
    // A patch between two straight sides (a loft's wall, a saddle) is a quadric: a plane cuts
    // it in a conic, and a cylinder whose rulings each cross it once in a loop known ruling
    // by ruling.
    if !crate::native::env_flag!("CADRS_NO_BILINEAR") {
        let cut = match (a, b) {
            (Surface::Plane { f }, Surface::Nurbs(n))
            | (Surface::Nurbs(n), Surface::Plane { f }) => plane_bilinear(f, n),
            (Surface::Cylinder { f, r }, Surface::Nurbs(n))
            | (Surface::Nurbs(n), Surface::Cylinder { f, r }) => cylinder_bilinear(f, *r, n),
            _ => None,
        };
        if cut.is_some() {
            return cut;
        }
    }
    match (a, b) {
        (Surface::Plane { f: fa }, Surface::Plane { f: fb }) => {
            let (na, nb) = (plane_n(fa), plane_n(fb));
            let d = na.cross(&nb);
            if d.norm() < tol::DEGENERATE {
                return Some(vec![]);
            }
            // A point on both planes: the box centre dropped onto plane a, then moved in it,
            // square to the line, onto plane b. (The closed form's 1 − (na·nb)² loses all its
            // digits to cancellation for planes 10⁻⁶ from parallel and put the line 10⁻³ off;
            // this step is the point's distance from b over sin θ, both computed directly.)
            let c = bb.center();
            let p0 = c - na * (c - fa.o).dot(&na);
            let w = d.cross(&na);
            let p = p0 + w * ((fb.o - p0).dot(&nb) / w.dot(&nb));
            let d = d.normalize();
            Some(bound_line(p, d, &bbig).into_iter().collect())
        }
        (Surface::Plane { f: fp }, Surface::Cylinder { f: fc, r }) => {
            let n = plane_n(fp);
            let z = fc.z;
            let cz = n.dot(&z);
            if (1.0 - cz.abs()) < tol::ANGULAR_FINE {
                // Square to the axis: a circle.
                let t = (fp.o - fc.o).dot(&n) / cz;
                let c = fc.o + z * t;
                return Some(vec![IntCurve {
                    c: Curve::Circle {
                        c,
                        x: fc.x,
                        y: fc.y,
                        r: *r,
                    },
                    t0: 0.0,
                    t1: TAU,
                    closed: true,
                    pcs: None,
                }]);
            }
            // Nearly parallel (single-precision data tilt a plane by 1e-8): the ellipse is huge
            // and its parts in the region are straight to second order in the tilt; each is the
            // chord between where the plane cuts the cross-section circles at the region's
            // lowest and highest points along the axis.
            if cz.abs() >= tol::ANGULAR_FINE && cz.abs() * bbig.diagonal() < 1e-3 {
                let corners: Vec<P3> = (0..8)
                    .map(|k| {
                        P3::new(
                            if k & 1 == 0 { bbig.min.x } else { bbig.max.x },
                            if k & 2 == 0 { bbig.min.y } else { bbig.max.y },
                            if k & 4 == 0 { bbig.min.z } else { bbig.max.z },
                        )
                    })
                    .collect();
                let hs: Vec<f64> = corners.iter().map(|c| (c - fc.o).dot(&z)).collect();
                let (h0, h1) = (
                    hs.iter().copied().fold(f64::INFINITY, f64::min),
                    hs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                );
                // At height h: the cross-section's centre, the plane's line in it (direction
                // w = z × n, offset d from the centre), and its two crossings.
                let cuts = |h: f64| -> Option<[P3; 2]> {
                    let c = fc.o + z * h;
                    let d = (c - fp.o).dot(&n);
                    // The plane's trace in the section plane: n projected square to z.
                    let np = (n - z * n.dot(&z)).try_normalize(tol::DEGENERATE)?;
                    let dd = d / n.dot(&np);
                    if dd.abs() > *r + 1e-7 * r.max(tol::point()) {
                        return None;
                    }
                    let w = z.cross(&np).normalize();
                    let k = (r * r - dd * dd).max(0.0).sqrt();
                    let foot = c - np * dd;
                    Some([foot + w * k, foot - w * k])
                };
                if let (Some(a), Some(b)) = (cuts(h0), cuts(h1)) {
                    let mut out = Vec::new();
                    let tangent = (a[0] - a[1]).norm() < 1e-7 * r.max(tol::point());
                    for i in 0..if tangent { 1 } else { 2 } {
                        if let Some(d) = (b[i] - a[i]).try_normalize(tol::DEGENERATE) {
                            out.extend(bound_line(a[i], d, &bbig));
                        }
                    }
                    return Some(out);
                }
            }
            // Parallel to the axis: lines where the plane cuts the circle.
            if cz.abs() < tol::ANGULAR_FINE {
                let d = (fc.o - fp.o).dot(&n); // signed distance of the axis from the plane
                // (A plane touching within the tangency tolerance, outside as well as inside,
                // meets the cylinder along one line.)
                if d.abs() > r + 1e-7 * r.max(tol::point()) {
                    return Some(vec![]);
                }
                let foot = fc.o - n * d;
                let w = z.cross(&n).normalize();
                let h = (r * r - d * d).max(0.0).sqrt();
                let mut out = Vec::new();
                // Tangent (to within a tenth of the boolean's tolerance in distance; the two lines
                // of a plane 1e-16 inside are still 1.5e-8 apart): one line.
                if h < tol::ROUNDOFF || r - d.abs() < 1e-7 * r.max(tol::point()) {
                    out.extend(bound_line(foot, z, &bbig));
                } else {
                    out.extend(bound_line(foot + w * h, z, &bbig));
                    out.extend(bound_line(foot - w * h, z, &bbig));
                }
                return Some(out);
            }
            // Oblique: an ellipse centred where the axis meets the plane.
            let t = (fp.o - fc.o).dot(&n) / cz;
            let c = fc.o + z * t;
            let minor = z.cross(&n).normalize(); // in the plane, square to the axis
            let major = n.cross(&minor).normalize(); // in the plane, along the tilt
            let a_len = r / cz.abs();
            // A plane almost along the axis: the ellipse is far bigger than the region the faces
            // span (parameters on it are ill-conditioned there); its part in the box as exact
            // rational pieces instead (a cylinder is a cone of half angle 0).
            if a_len > 4.0 * bbig.diagonal() {
                return plane_cone(fp, fc, *r, 0.0, &bbig);
            }
            Some(vec![IntCurve {
                c: Curve::Ellipse {
                    c,
                    x: major,
                    y: minor,
                    a: a_len,
                    b: *r,
                },
                t0: 0.0,
                t1: TAU,
                closed: true,
                pcs: None,
            }])
        }
        (Surface::Plane { f: fp }, Surface::Sphere { f: fs, r }) => {
            let n = plane_n(fp);
            let d = (fs.o - fp.o).dot(&n);
            if d.abs() >= *r - tol::ROUNDOFF_FINE {
                return Some(vec![]);
            }
            Some(vec![circle(fs.o - n * d, n, (r * r - d * d).sqrt())])
        }
        (Surface::Plane { f: fp }, Surface::Cone { f: fc, r, a: ang }) => {
            let n = plane_n(fp);
            let cz = n.dot(&fc.z);
            if (1.0 - cz.abs()) < tol::ANGULAR_FINE {
                // Square to the axis: v = height / cos a; radius r + v sin a.
                let h = (fp.o - fc.o).dot(&fc.z);
                let v = h / ang.cos();
                let rr = r + v * ang.sin();
                if rr <= tol::ROUNDOFF_FINE {
                    return Some(vec![]);
                }
                let c = fc.o + fc.z * h;
                return Some(vec![IntCurve {
                    c: Curve::Circle {
                        c,
                        x: fc.x,
                        y: fc.y,
                        r: rr,
                    },
                    t0: 0.0,
                    t1: TAU,
                    closed: true,
                    pcs: None,
                }]);
            }
            // Through the apex: the rulings in the plane, none (the apex alone), one (the plane
            // tangent along it) or two. A ruling at angle u runs from the apex along
            // (x cos u + y sin u) sin a + z cos a (the way the radius r + v sin a grows), in the
            // plane where sin a (n·x cos u + n·y sin u) + cos a (n·z) = 0. (The general conic
            // below has no curve here, and the marcher takes long over a tangent ruling.)
            let (s, k) = ang.sin_cos();
            let nl = V3::new(n.dot(&fc.x), n.dot(&fc.y), cz);
            let c = n.dot(&(fp.o - fc.o));
            if (r * nl.z * k + s * c).abs() < tol::REL * (1.0 + r.abs() + c.abs())
                && s.abs() > tol::ANGULAR_FINE
            {
                let apex = fc.o - fc.z * (r * k / s);
                let m = nl.x.hypot(nl.y);
                let g = -k * nl.z / s;
                let rulings: Vec<f64> = if m < tol::ANGULAR_FINE {
                    vec![]
                } else {
                    let phi = nl.y.atan2(nl.x);
                    let x = g / m;
                    if (x.abs() - 1.0).abs() < 1e-9 {
                        vec![if x > 0.0 { phi } else { phi + PI }]
                    } else if x.abs() < 1.0 {
                        let w = x.acos();
                        vec![phi + w, phi - w]
                    } else {
                        vec![]
                    }
                };
                // (Along a ruling the radius grows as v does when sin a > 0, else as it falls.)
                let sense = if s > 0.0 { 1.0 } else { -1.0 };
                let mut out = Vec::new();
                for u in rulings {
                    let d = ((fc.x * u.cos() + fc.y * u.sin()) * s + fc.z * k) * sense;
                    if let Some(mut l) = bound_line(apex, d.normalize(), &bbig) {
                        l.t0 = l.t0.max(0.0);
                        if l.t1 > l.t0 + tol::ROUNDOFF {
                            out.push(l);
                        }
                    }
                }
                return Some(out);
            }
            plane_cone(fp, fc, *r, *ang, &bbig)
        }
        (Surface::Plane { f: fp }, Surface::Torus { f: ft, rmaj, rmin }) => {
            let n = plane_n(fp);
            let cz = n.dot(&ft.z);
            if (1.0 - cz.abs()) < tol::ANGULAR_FINE {
                let h = (fp.o - ft.o).dot(&ft.z);
                let tol = tol::REL * (1.0 + rmaj + rmin);
                if h.abs() > *rmin + tol {
                    return Some(vec![]);
                }
                let c = ft.o + ft.z * h;
                if h.abs() >= *rmin - tol {
                    // Tangent (a blend's plane): the circle the tube touches it along.
                    return Some(vec![IntCurve {
                        c: Curve::Circle {
                            c,
                            x: ft.x,
                            y: ft.y,
                            r: *rmaj,
                        },
                        t0: 0.0,
                        t1: TAU,
                        closed: true,
                        pcs: None,
                    }]);
                }
                let w = (rmin * rmin - h * h).sqrt();
                return Some(vec![
                    IntCurve {
                        c: Curve::Circle {
                            c,
                            x: ft.x,
                            y: ft.y,
                            r: rmaj + w,
                        },
                        t0: 0.0,
                        t1: TAU,
                        closed: true,
                        pcs: None,
                    },
                    IntCurve {
                        c: Curve::Circle {
                            c,
                            x: ft.x,
                            y: ft.y,
                            r: rmaj - w,
                        },
                        t0: 0.0,
                        t1: TAU,
                        closed: true,
                        pcs: None,
                    },
                ]);
            }
            if cz.abs() < tol::ANGULAR_FINE && (ft.o - fp.o).dot(&n).abs() < tol::ROUNDOFF {
                // A plane through the axis: two meridian circles.
                let w = ft.z.cross(&n).normalize();
                return Some(vec![
                    IntCurve {
                        c: Curve::Circle {
                            c: ft.o + w * *rmaj,
                            x: w,
                            y: ft.z,
                            r: *rmin,
                        },
                        t0: 0.0,
                        t1: TAU,
                        closed: true,
                        pcs: None,
                    },
                    IntCurve {
                        c: Curve::Circle {
                            c: ft.o - w * *rmaj,
                            x: -w,
                            y: ft.z,
                            r: *rmin,
                        },
                        t0: 0.0,
                        t1: TAU,
                        closed: true,
                        pcs: None,
                    },
                ]);
            }
            None
        }
        (Surface::Cylinder { f: f1, r: r1 }, Surface::Cylinder { f: f2, r: r2 }) => {
            if f1.z.cross(&f2.z).norm() > tol::ANGULAR_FINE {
                return equal_cylinders_crossing(f1, *r1, f2, *r2, bb).or_else(|| {
                    if crate::native::env_flag!("CADRS_NO_CYLINDER_LOOPS") {
                        return None;
                    }
                    cylinder_loops(f1, *r1, f2, *r2).or_else(|| cylinder_loops(f2, *r2, f1, *r1))
                });
            }
            // Parallel axes: lines.
            let d = f2.o - f1.o;
            let d = d - f1.z * d.dot(&f1.z);
            let l = d.norm();
            if l < tol::DEGENERATE {
                return Some(vec![]); // coaxial: no curve (or the same surface)
            }
            let tol = tol::REL * (1.0 + r1 + r2);
            if l > r1 + r2 + tol || l < (r1 - r2).abs() - tol {
                return Some(vec![]);
            }
            let x = (l * l + r1 * r1 - r2 * r2) / (2.0 * l);
            let h = (r1 * r1 - x * x).max(0.0).sqrt();
            let ex = d / l;
            let ey = f1.z.cross(&ex);
            let base = f1.o + ex * x;
            let mut out = Vec::new();
            let tangent = (l - (r1 + r2)).abs() <= tol || (l - (r1 - r2).abs()).abs() <= tol;
            if tangent || h < tol::ROUNDOFF {
                out.extend(bound_line(base, f1.z, &bbig));
            } else {
                out.extend(bound_line(base + ey * h, f1.z, &bbig));
                out.extend(bound_line(base - ey * h, f1.z, &bbig));
            }
            Some(out)
        }
        (Surface::Sphere { f: f1, r: r1 }, Surface::Sphere { f: f2, r: r2 }) => {
            let d = f2.o - f1.o;
            let l = d.norm();
            // Touching within the run's tolerance or a relative 1e-7 (a gap or overlap that
            // small): a point of tangency, not a circle (one of radius √(2rδ) would cut a sliver cap).
            let tol = run_tol.max(1e-7 * (r1 + r2));
            if l < tol::DEGENERATE || l > r1 + r2 - tol || l < (r1 - r2).abs() + tol {
                return Some(vec![]);
            }
            let x = (l * l + r1 * r1 - r2 * r2) / (2.0 * l);
            Some(vec![circle(
                f1.o + d / l * x,
                d / l,
                (r1 * r1 - x * x).max(0.0).sqrt(),
            )])
        }
        (
            Surface::Cone {
                f: f1,
                r: r1,
                a: a1,
            },
            Surface::Cone {
                f: f2,
                r: r2,
                a: a2,
            },
        ) if f1.z.normalize().cross(&f2.z.normalize()).norm() > tol::ANGULAR_FINE
            && a1.sin().abs() > tol::ANGULAR
            && a2.sin().abs() > tol::ANGULAR
            && (cone_apex(f1, *r1, *a1) - cone_apex(f2, *r2, *a2)).norm()
                < tol::ROUNDOFF.max(tol::REL * bb.diagonal()) =>
        {
            // Two cones with one apex and different axes meet in lines through it: the
            // directions d at the half-angle a1 to the first axis and a2 to the second (either
            // nappe), d·z1 = ±cos a1 and d·z2 = ±cos a2 (a fit of them crowds its knots toward
            // the apex, where marching loses its way).
            let apex = cone_apex(f1, *r1, *a1);
            let (z1, z2) = (f1.z.normalize(), f2.z.normalize());
            let (c1, c2) = (a1.cos(), a2.cos());
            let k = z1.dot(&z2);
            let w = z1.cross(&z2);
            let s2 = 1.0 - k * k;
            let mut out = Vec::new();
            for sign in [1.0, -1.0] {
                let (p, q) = (c1, sign * c2);
                let (al, be) = ((p - k * q) / s2, (q - k * p) / s2);
                let g2 = (1.0 - (al * al + be * be + 2.0 * al * be * k)) / s2;
                if g2 < -tol::ANGULAR_FINE {
                    continue;
                }
                let g = g2.max(0.0).sqrt();
                let gs: &[f64] = if g < tol::ANGULAR_FINE {
                    &[0.0]
                } else {
                    &[g, -g]
                };
                for &gg in gs {
                    let d = (z1 * al + z2 * be + w * gg).normalize();
                    out.extend(bound_line(apex, d, &bbig));
                }
            }
            Some(out)
        }
        _ => {
            // Coaxial surfaces of revolution: circles where the meridians cross. A sphere is
            // symmetric about any axis through its centre.
            let (Some((mut oa, mut za)), Some((ob, zb))) = (a.axis(), b.axis()) else {
                return None;
            };
            if let Surface::Sphere { f, .. } = a {
                let w = f.o - ob;
                if (w - zb * w.dot(&zb)).norm() < tol::ROUNDOFF {
                    oa = ob;
                    za = zb;
                }
            }
            let (ob, zb) = if let Surface::Sphere { f, .. } = b {
                let w = f.o - oa;
                if (w - za * w.dot(&za)).norm() < tol::ROUNDOFF {
                    (oa, za)
                } else {
                    (ob, zb)
                }
            } else {
                (ob, zb)
            };
            if !matches!(
                a,
                Surface::Cylinder { .. }
                    | Surface::Cone { .. }
                    | Surface::Sphere { .. }
                    | Surface::Torus { .. }
            ) {
                return None;
            }
            if !matches!(
                b,
                Surface::Cylinder { .. }
                    | Surface::Cone { .. }
                    | Surface::Sphere { .. }
                    | Surface::Torus { .. }
            ) {
                return None;
            }
            if za.cross(&zb).norm() > tol::ANGULAR_FINE {
                return None;
            }
            let w = ob - oa;
            if (w - za * w.dot(&za)).norm() > tol::ROUNDOFF {
                return None;
            }
            Some(coaxial(a, b, &oa, &za, bb))
        }
    }
}

/// The meridian of an analytic surface of revolution about (o, z) in the (ρ, h) half plane:
/// a line (cylinder, cone, plane square to the axis) or a circle (sphere, torus).
#[derive(Debug, Clone, Copy)]
enum Meridian {
    /// Points p + s·d.
    Line {
        p: (f64, f64),
        d: (f64, f64),
    },
    Circle {
        c: (f64, f64),
        r: f64,
    },
}

fn meridian(s: &Surface, o: &P3, z: &V3) -> Option<Meridian> {
    let h_of = |p: &P3| (p - o).dot(z);
    Some(match s {
        Surface::Cylinder { r, .. } => Meridian::Line {
            p: (*r, 0.0),
            d: (0.0, 1.0),
        },
        Surface::Cone { f, r, a } => {
            let s = f.z.dot(z).signum();
            Meridian::Line {
                p: (*r, h_of(&f.o)),
                d: (a.sin(), a.cos() * s),
            }
        }
        Surface::Sphere { f, r } => Meridian::Circle {
            c: (0.0, h_of(&f.o)),
            r: *r,
        },
        Surface::Torus { f, rmaj, rmin } => Meridian::Circle {
            c: (*rmaj, h_of(&f.o)),
            r: *rmin,
        },
        Surface::Plane { f } => {
            let n = f.x.cross(&f.y);
            if n.cross(z).norm() > tol::ANGULAR_FINE {
                return None;
            }
            Meridian::Line {
                p: (0.0, h_of(&f.o)),
                d: (1.0, 0.0),
            }
        }
        _ => return None,
    })
}

/// Intersections of two meridians (ρ, h), tangencies included (within `tol`).
fn meridian_points(a: Meridian, b: Meridian, tol: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    match (a, b) {
        (Meridian::Line { p: p1, d: d1 }, Meridian::Line { p: p2, d: d2 }) => {
            let den = d1.0 * d2.1 - d1.1 * d2.0;
            if den.abs() < 1e-14 {
                return out;
            }
            let (wx, wy) = (p2.0 - p1.0, p2.1 - p1.1);
            let s = (wx * d2.1 - wy * d2.0) / den;
            out.push((p1.0 + d1.0 * s, p1.1 + d1.1 * s));
        }
        (Meridian::Line { p, d }, Meridian::Circle { c, r })
        | (Meridian::Circle { c, r }, Meridian::Line { p, d }) => {
            let l = (d.0 * d.0 + d.1 * d.1).sqrt();
            let (dx, dy) = (d.0 / l, d.1 / l);
            let (wx, wy) = (p.0 - c.0, p.1 - c.1);
            let b = wx * dx + wy * dy;
            let cc = wx * wx + wy * wy - r * r;
            let disc = b * b - cc;
            if disc < -2.0 * r * tol {
                return out;
            }
            if disc.abs() <= 2.0 * r * tol {
                let s = -b;
                out.push((p.0 + dx * s, p.1 + dy * s));
            } else {
                let q = disc.sqrt();
                for s in [-b - q, -b + q] {
                    out.push((p.0 + dx * s, p.1 + dy * s));
                }
            }
        }
        (Meridian::Circle { c: c1, r: r1 }, Meridian::Circle { c: c2, r: r2 }) => {
            let (dx, dy) = (c2.0 - c1.0, c2.1 - c1.1);
            let d = (dx * dx + dy * dy).sqrt();
            if d < 1e-14 {
                return out;
            }
            if d > r1 + r2 + tol || d < (r1 - r2).abs() - tol {
                return out;
            }
            let x = (d * d + r1 * r1 - r2 * r2) / (2.0 * d);
            let h2 = r1 * r1 - x * x;
            let (ex, ey) = (dx / d, dy / d);
            let base = (c1.0 + ex * x, c1.1 + ey * x);
            if h2 <= (r1 * tol * 2.0).max(1e-18) {
                out.push(base);
            } else {
                let h = h2.sqrt();
                out.push((base.0 - ey * h, base.1 + ex * h));
                out.push((base.0 + ey * h, base.1 - ex * h));
            }
        }
    }
    out
}

fn coaxial(a: &Surface, b: &Surface, o: &P3, z: &V3, bb: &Bbox) -> Vec<IntCurve> {
    let (Some(ma), Some(mb)) = (meridian(a, o, z), meridian(b, o, z)) else {
        return vec![];
    };
    let f = Frame::from_z(*o, *z);
    let _ = bb;
    meridian_points(ma, mb, 1e-7)
        .into_iter()
        .filter(|(r, _)| *r > tol::ROUNDOFF)
        .map(|(r, h)| IntCurve {
            c: Curve::Circle {
                c: o + z * h,
                x: f.x,
                y: f.y,
                r,
            },
            t0: 0.0,
            t1: TAU,
            closed: true,
            pcs: None,
        })
        .collect()
}

/// The signed distance to `s` by projection from a hint (`hint` is updated with the foot's uv).
pub fn sdist_hint(s: &Surface, p: &P3, hint: &mut Option<(f64, f64)>) -> f64 {
    if let Some(d) = s.signed_distance(p) {
        return d;
    }
    let (mut u, mut v) = s.project(p, *hint);
    let (mut q, mut su, mut sv) = s.d1(u, v);
    // A hinted Newton may stall on the wrong side of a fold or on the domain's edge: when the
    // foot isn't square to the surface, check against a projection from a coarse grid.
    let r = p - q;
    // (Along a direction the foot is at the end of, with the point farther out that way, the
    // foot is the surface's nearest there: nothing to be square to. Not where the surface
    // closes on itself (its other end the same point), which a foot at its seam may only be
    // stuck at.)
    let ((u0, u1), (v0, v1)) = s.param_box();
    let along = |x: f64, (lo, hi): (f64, f64), d: &V3, across: &dyn Fn(f64) -> P3| -> f64 {
        let pull = r.dot(d) / d.norm().max(tol::TINY);
        let at = 1e-12 * (hi - lo).abs();
        let (low, high) = (x <= lo + at && pull <= 0.0, x >= hi - at && pull >= 0.0);
        let open = (low || high)
            && (across(if low { hi } else { lo }) - q).norm()
                > tol::CONFUSION * (1.0 + q.coords.norm());
        if open { 0.0 } else { pull.abs() }
    };
    let tang =
        along(u, (u0, u1), &su, &|x| s.eval(x, v)) + along(v, (v0, v1), &sv, &|x| s.eval(u, x));
    if hint.is_some() && tang > 1e-7 * (1.0 + r.norm()) {
        let (u2, v2) = s.project_coarse(p, 8);
        let (q2, su2, sv2) = s.d1(u2, v2);
        if (p - q2).norm() < r.norm() - tol::ROUNDOFF_FINE {
            (u, v, q, su, sv) = (u2, v2, q2, su2, sv2);
        }
    }
    let n = su.cross(&sv);
    let l = n.norm();
    *hint = Some((u, v));
    if l < tol::TINY {
        return (p - q).norm();
    }
    (p - q).dot(&(n / l))
}

/// The signed distance to `s` (by projection when it has no implicit form).
pub fn sdist(s: &Surface, p: &P3) -> f64 {
    if let Some(d) = s.signed_distance(p) {
        return d;
    }
    let (u, v) = s.project(p, None);
    let (q, su, sv) = s.d1(u, v);
    let n = su.cross(&sv);
    let l = n.norm();
    if l < tol::TINY {
        return (p - q).norm();
    }
    (p - q).dot(&(n / l))
}

/// A circle carried along a line (`e`, a slanted cylinder) and a cylinder or another carried
/// circle through that same circle (a tool's swept side against the tool where the move
/// starts, or against the next move's): with x from the circle's centre, n its plane's normal
/// and eᵢ = dᵢ/(n·dᵢ), the surfaces are |x − (n·x)eᵢ|² = r², whose difference is
/// (n·x)·((n·x)(|e₁|² − |e₂|²) − 2x·(e₁ − e₂)). So they meet in the circle and in the plane
/// through its centre square to n(|e₁|² − |e₂|²) − 2(e₁ − e₂), which cuts `e` in an ellipse; the
/// two cross where the surfaces touch.
fn shared_circle(
    e: &Surface,
    ue: ((f64, f64), (f64, f64)),
    o: &Surface,
    bb: &Bbox,
) -> Option<Vec<IntCurve>> {
    let Surface::Extrusion {
        c: base @ Curve::Circle { c, x, y, r },
        d,
    } = e
    else {
        return None;
    };
    let n = x.cross(y);
    let rel = 1e-9 * (1.0 + r.abs());
    // The other's direction, where it holds the circle: its sections square to n are circles
    // of this radius, and this one's centre is on the line of their centres.
    let d2 = match o {
        Surface::Cylinder { f, r: r2 } => ((r2 - r).abs() <= rel
            && f.z.cross(&n).norm() <= 1e-9
            && (c - f.o).cross(&f.z).norm() <= rel)
            .then_some(f.z)?,
        Surface::Extrusion {
            c:
                Curve::Circle {
                    c: c2,
                    x: x2,
                    y: y2,
                    r: r2,
                },
            d: d2,
        } => ((r2 - r).abs() <= rel
            && x2.cross(y2).cross(&n).norm() <= 1e-9
            && (c - c2).cross(d2).norm() <= rel * d2.norm())
        .then_some(*d2)?,
        _ => return None,
    };
    let (nd1, nd2) = (n.dot(d), n.dot(&d2));
    if nd1.abs() < 1e-6 * d.norm() || nd2.abs() < 1e-6 * d2.norm() {
        return None;
    }
    let (e1, e2) = (d / nd1, d2 / nd2);
    let m = n * (e1.norm_squared() - e2.norm_squared()) - (e1 - e2) * 2.0;
    // (One direction: the same surface.)
    let m = m.try_normalize(1e-9)?;
    let plane = Surface::Plane {
        f: Frame::from_z(*c, m),
    };
    let mut out = plane_extrusion(&plane, e, ue, bb)?;
    let (u0, u1) = ue.0;
    let whole = !(u1 - u0).is_finite() || u1 - u0 >= TAU - tol::ANGULAR;
    let (t0, t1) = if whole { (0.0, TAU) } else { (u0, u1) };
    out.push(IntCurve {
        c: base.clone(),
        t0,
        t1,
        closed: whole,
        pcs: None,
    });
    Some(out)
}

/// Whether `a` and `b` may meet inside `bb`: false only where both have a distance function
/// (a plane, a cylinder, a sphere, a torus: |distance| changes no faster than the point moves)
/// and every part of the box, halved along its longest side until one of the two is farther
/// from a part's middle than its corners are, is clear of one of them. Parts still near both
/// after 192 halvings, or smaller than a 256th of the box, may hold a crossing.
fn may_meet(a: &Surface, b: &Surface, bb: &Bbox) -> bool {
    let measured = |s: &Surface| {
        matches!(
            s,
            Surface::Plane { .. }
                | Surface::Cylinder { .. }
                | Surface::Sphere { .. }
                | Surface::Torus { .. }
        )
    };
    if !measured(a) || !measured(b) || bb.is_empty() {
        return true;
    }
    let pad = 1e-6 + 1e-9 * bb.diagonal();
    let least = bb.diagonal() / 256.0;
    let mut budget = 192;
    let mut parts = vec![(bb.min, bb.max)];
    while let Some((lo, hi)) = parts.pop() {
        let c = lo + (hi - lo) * 0.5;
        let d = hi - lo;
        let reach = 0.5 * d.norm() + pad;
        let clear = |s: &Surface| s.signed_distance(&c).is_some_and(|x| x.abs() > reach);
        if clear(a) || clear(b) {
            continue;
        }
        if budget == 0 || d.norm() <= least {
            return true;
        }
        budget -= 1;
        let k = d.imax();
        let (mut mid_hi, mut mid_lo) = (hi, lo);
        mid_hi[k] = c[k];
        mid_lo[k] = c[k];
        parts.push((lo, mid_hi));
        parts.push((mid_lo, hi));
    }
    false
}

/// A face's (u, v) box for the numeric engine: one that isn't finite (a face without
/// p-curves) falls back on the surface's own, and a B-spline's is kept within its range (one
/// evaluated past its ends is a continuation the face isn't on).
fn numeric_box(s: &Surface, x: ((f64, f64), (f64, f64))) -> super::ssi_numeric::UvBox {
    let ok = [x.0.0, x.0.1, x.1.0, x.1.1].iter().all(|v| v.is_finite())
        && x.0.1 > x.0.0
        && x.1.1 > x.1.0;
    let ((u0, u1), (v0, v1)) = if ok { x } else { s.param_box() };
    let ((pu0, pu1), (pv0, pv1)) = s.param_box();
    let clamp = |(a, b): (f64, f64), (lo, hi): (f64, f64), periodic: bool| {
        if periodic {
            (a.max(-1e4), b.min(1e4))
        } else {
            (a.max(lo).max(-1e4), b.min(hi).min(1e4))
        }
    };
    let (u0, u1) = clamp((u0, u1), (pu0, pu1), s.u_periodic());
    let (v0, v1) = clamp((v0, v1), (pv0, pv1), s.v_periodic());
    super::ssi_numeric::UvBox::new((u0, u1), (v0, v1))
}

/// Points of the curves where two surfaces cross in the box (each traced curve's own points,
/// a closed form's sampled), without fitting curves through them: for a check that only asks
/// whether the faces cross somewhere. Touching points and coincident regions are not crossings
/// and are left out.
pub(crate) fn crossing_points(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
    per_curve: usize,
) -> Vec<Vec<P3>> {
    let sampled = |curves: Vec<IntCurve>| -> Vec<Vec<P3>> {
        curves
            .into_iter()
            .filter(|c| c.t1 > c.t0)
            .map(|c| {
                (0..per_curve)
                    .map(|k| {
                        c.c.point(c.t0 + (c.t1 - c.t0) * (k as f64 + 0.5) / per_curve as f64)
                    })
                    .collect()
            })
            .collect()
    };
    if let Some(r) = closed_forms(a, ua, b, ub, bb, super::boolean::vtol()) {
        return sampled(r.curves);
    }
    let tc = coincidence_tol(bb);
    if super::ssi_coincident::lies_on(a, ua, b, tc) || super::ssi_coincident::lies_on(b, ub, a, tc)
    {
        return Vec::new();
    }
    for (p, up, q) in [(a, ua, b), (b, ub, a)] {
        if let Some(polys) = super::ssi_graph::graph(p, up, q, bb) {
            return polys
                .into_iter()
                .map(|(pts, _)| pts.iter().map(|x| x.p).collect())
                .collect();
        }
    }
    if !may_meet(a, b, bb) {
        return Vec::new();
    }
    let (res, _) =
        super::ssi_numeric::intersect_stats(a, numeric_box(a, ua), b, numeric_box(b, ub), bb);
    res.curves
        .into_iter()
        .filter(|c| !c.tangent)
        .map(|c| c.pts.iter().map(|x| x.p).collect())
        .collect()
}

/// The intersection by the numeric engine ([`super::ssi_numeric`]): its traced curves fitted
/// with B-splines through exact points (tangent curves through the touching points found).
fn numeric(
    a: &Surface,
    ua: ((f64, f64), (f64, f64)),
    b: &Surface,
    ub: ((f64, f64), (f64, f64)),
    bb: &Bbox,
) -> Ssi {
    use super::ssi_numeric::intersect_stats;
    let uvbox = numeric_box;
    // One surface lying all on the other (a copy with another domain, or another form of it):
    // no crossing to search for, only the shared region's boundary.
    let tc = coincidence_tol(bb);
    if super::ssi_coincident::lies_on(a, ua, b, tc) || super::ssi_coincident::lies_on(b, ub, a, tc)
    {
        return Ssi {
            coincident: super::ssi_coincident::region_boundary(a, ua, b, ub, tc),
            ..Ssi::default()
        };
    }
    let (box_a, box_b) = (uvbox(a, ua), uvbox(b, ub));
    let (res, stats) = intersect_stats(a, box_a, b, box_b, bb);
    let mut work = (stats.pairs + res.curves.iter().map(|c| c.pts.len()).sum::<usize>()) as u64;
    let (ta, tb) = ((box_a.u, box_a.v), (box_b.u, box_b.v));
    let res_singular: Vec<P3> = res.singular.iter().map(|q| q.p).collect();
    let h = bb.diagonal().max(tol::ROUNDOFF) / 96.0;
    let mut polys: Vec<(Vec<super::ssi_numeric::Pt>, bool)> = Vec::new();
    let mut tangents: Vec<(Vec<P3>, bool)> = Vec::new();
    for c in res.curves {
        if c.tangent {
            tangents.push((c.pts.iter().map(|p| p.p).collect(), c.closed));
        } else {
            polys.push((c.pts, c.closed));
        }
    }
    // A side of either box lying on the other surface, the two crossing there: the intersection
    // runs along it exactly, where a march stays inside the box only by rounding (and so comes
    // in pieces). The side is the curve; traced points along it go.
    let mut side_curves: Vec<IntCurve> = Vec::new();
    let mut side_ends: Vec<P3> = Vec::new();
    if !res.coincident {
        let (sides, w) = super::ssi_coincident::crossing_sides(a, ta, b, tb, tc);
        work += w;
        if !sides.is_empty() {
            let near = (10.0 * tc).max(1e-7 * bb.diagonal());
            polys = off_sides(polys, &sides, a, b, near, &mut side_ends);
            side_curves = sides.into_iter().map(|s| s.curve).collect();
        }
    }
    // A curve traced twice (from seeds the first march didn't pass): the copy goes.
    let on = |q: &super::ssi_numeric::Pt, line: &[super::ssi_numeric::Pt], closed: bool| {
        let n = line.len();
        (0..if closed { n } else { n - 1 })
            .any(|k| seg_dist3(&q.p, &line[k].p, &line[(k + 1) % n].p) < h * 0.25)
    };
    let mut keep = vec![true; polys.len()];
    for j in 0..polys.len() {
        for i in 0..j {
            if keep[i]
                && polys[i].0.len() >= 2
                && polys[j].0.iter().all(|q| on(q, &polys[i].0, polys[i].1))
            {
                keep[j] = false;
                break;
            }
        }
    }
    let mut k = 0;
    polys.retain(|_| {
        k += 1;
        keep[k - 1]
    });
    let dbg = crate::native::env_flag!("CADRS_SSI_DEBUG");
    if dbg {
        eprintln!(
            "numeric: {} polylines before joining: {:?}",
            polys.len(),
            polys
                .iter()
                .map(|(p, c)| (p.len(), *c, p[0].p, p[p.len() - 1].p))
                .collect::<Vec<_>>()
        );
    }
    join_polylines(&mut polys, h * 1e-3, |q| q.p);
    // Crossings on both sides of a periodic seam are one point in space: a polyline made only of
    // such (all its points at one place) is no curve.
    polys.retain(|(p, _)| p.iter().any(|q| (q.p - p[0].p).norm() > h * 1e-3));
    if dbg {
        eprintln!(
            "numeric: {} after: {:?}",
            polys.len(),
            polys.iter().map(|(p, c)| (p.len(), *c)).collect::<Vec<_>>()
        );
    }
    let mut curves: Vec<IntCurve> = polys
        .into_iter()
        .filter(|(p, _)| p.len() >= 2)
        .map(|(p, closed)| fit_curve(a, b, p, closed, &side_ends))
        .collect();
    curves.extend(side_curves);
    let tangent: Vec<IntCurve> = tangents
        .into_iter()
        .filter_map(|(p, closed)| fit_points(p, closed))
        .collect();
    // Where the surfaces coincide over an area: its boundary, the sides of either box on the
    // other surface and where the two part inside a's box.
    let coincident = if res.coincident {
        // (Within ten times the coincidence tolerance: surfaces made to coincide often differ by
        // about that much along their sides, and a region's edge traced at their noise is
        // noise.)
        let tr = 10.0 * tc;
        let mut c = super::ssi_coincident::region_boundary(a, ta, b, tb, tr);
        let (inner, w) = super::ssi_coincident::interior_boundary(a, ta, b, tb, tr, &c);
        work += w;
        c.extend(inner);
        c
    } else {
        Vec::new()
    };
    // (Where the surfaces coincide, touching points chain along the region's edge: its
    // boundary stands for them.)
    let tangent = if res.coincident { Vec::new() } else { tangent };
    let points = res.points.iter().map(|q| q.p).collect();
    Ssi {
        curves,
        tangent,
        singular: res_singular,
        coincident,
        points,
        work,
    }
}

/// The traced polylines without their points along the sides (each within `near` of its side):
/// the runs between, each ended on the side where it leaves it (those ends added to `ends`). A
/// run that stays within twenty times `near` of a side all along is the side's rounding, not a
/// branch: it goes too.
fn off_sides(
    polys: Vec<(Vec<super::ssi_numeric::Pt>, bool)>,
    sides: &[super::ssi_coincident::Side],
    a: &Surface,
    b: &Surface,
    near: f64,
    ends: &mut Vec<P3>,
) -> Vec<(Vec<super::ssi_numeric::Pt>, bool)> {
    use super::ssi_numeric::Pt;
    // The nearest side's point at the same parameter along it, and how far.
    let to_side = |q: &Pt| -> Option<(f64, Pt)> {
        sides
            .iter()
            .filter_map(|sd| {
                let (s, o, uv, ouv) = if sd.on_a {
                    (a, b, q.a, q.b)
                } else {
                    (b, a, q.b, q.a)
                };
                let (along, periodic) = if sd.fix_u {
                    (uv.1, s.v_periodic())
                } else {
                    (uv.0, s.u_periodic())
                };
                let (lo, hi) = (sd.range.0.min(sd.range.1), sd.range.0.max(sd.range.1));
                let e = tol::DIFF_STEP * (hi - lo);
                let t = if periodic {
                    wrap(along, lo - e, TAU)
                } else {
                    along
                };
                if t < lo - e || t > hi + e {
                    return None;
                }
                let t = t.clamp(lo, hi);
                let own = if sd.fix_u { (sd.val, t) } else { (t, sd.val) };
                let p = s.eval(own.0, own.1);
                let other = o.project(&p, Some(ouv));
                let pt = if sd.on_a {
                    Pt {
                        p,
                        a: own,
                        b: other,
                    }
                } else {
                    Pt {
                        p,
                        a: other,
                        b: own,
                    }
                };
                Some(((p - q.p).norm(), pt))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0))
    };
    let mut out = Vec::new();
    for (mut pts, closed) in polys {
        let near_side: Vec<Option<(f64, Pt)>> = pts.iter().map(to_side).collect();
        let mut flags: Vec<bool> = near_side
            .iter()
            .map(|x| x.as_ref().is_some_and(|x| x.0 <= near))
            .collect();
        if !flags.iter().any(|&f| f) {
            out.push((pts, closed));
            continue;
        }
        let mut feet: Vec<Option<Pt>> = near_side.iter().map(|x| x.as_ref().map(|x| x.1)).collect();
        let mut dist: Vec<f64> = near_side
            .iter()
            .map(|x| x.as_ref().map_or(f64::INFINITY, |x| x.0))
            .collect();
        if closed {
            // Opened at a point on a side (and back to it).
            let k = flags.iter().position(|&f| f).unwrap_or(0);
            pts.rotate_left(k);
            flags.rotate_left(k);
            feet.rotate_left(k);
            dist.rotate_left(k);
            pts.push(pts[0]);
            flags.push(true);
            feet.push(feet[0]);
            dist.push(dist[0]);
        }
        let n = pts.len();
        let mut k = 0;
        while k < n {
            if flags[k] {
                k += 1;
                continue;
            }
            let mut e = k;
            while e + 1 < n && !flags[e + 1] {
                e += 1;
            }
            if dist[k..=e].iter().any(|&d| d > 20.0 * near) {
                // Where the run meets the side the two branches come together (the surfaces
                // touch there) and its last points, within twenty times `near`, may follow
                // either: the run ends at the side's point by its last point beyond them.
                let (mut s0, mut s1) = (k, e);
                if k > 0 {
                    while s0 < s1 && dist[s0] <= 20.0 * near {
                        s0 += 1;
                    }
                }
                if e + 1 < n {
                    while s1 > s0 && dist[s1] <= 20.0 * near {
                        s1 -= 1;
                    }
                }
                let mut run: Vec<Pt> = Vec::with_capacity(s1 - s0 + 3);
                if k > 0 {
                    run.extend(feet[s0].or(feet[k - 1]));
                }
                run.extend_from_slice(&pts[s0..=s1]);
                if e + 1 < n {
                    run.extend(feet[s1].or(feet[e + 1]));
                }
                for (i, j) in [(k > 0, 0), (e + 1 < n, run.len() - 1)] {
                    if i {
                        ends.push(run[j].p);
                    }
                }
                if run.len() >= 2 {
                    out.push((run, false));
                }
            }
            k = e + 1;
        }
    }
    out
}

/// A cubic B-spline through points as they are (a tangent curve's touching points, which
/// refinement can't sharpen: the surfaces' distance has no sign change there).
fn fit_points(mut pts: Vec<P3>, closed: bool) -> Option<IntCurve> {
    if closed {
        pts.push(pts[0]);
    }
    pts.dedup_by(|x, y| (*x - *y).norm() < tol::ROUNDOFF);
    if pts.len() < 2 {
        return None;
    }
    let t = chord(&pts);
    let c = NurbsCurve::interpolate(&pts, &t, 3.min(pts.len() - 1), None, None);
    let n = c.range();
    Some(IntCurve {
        c: Curve::Nurbs(Arc::new(c)),
        t0: n.0,
        t1: n.1,
        closed,
        pcs: None,
    })
}

/// A point on both surfaces near a's (u, v): Newton on a's parameters for sd_b = 0, with the
/// point's (u, v) on `a`.
/// The gradient of [`sdist_hint`] at `p`: the unit normal the distance is measured along (a
/// plane's, the direction from a cylinder's or cone's axis, a sphere's centre or a torus's
/// core circle through the point, else the surface's normal at the point's foot). `None`
/// where there is none (the point on the axis, the centre or the core; a foot at a pole).
pub fn sdist_gradient(s: &Surface, p: &P3, hint: &mut Option<(f64, f64)>) -> Option<V3> {
    let radial = |f: &Frame| {
        let w = p - f.o;
        (w - f.z * w.dot(&f.z)).try_normalize(tol::TINY)
    };
    match s {
        Surface::Plane { f } => Some(f.x.cross(&f.y)),
        Surface::Cylinder { f, .. } => radial(f),
        Surface::Cone { f, a, .. } => {
            let (sa, ca) = a.sin_cos();
            Some(radial(f)? * ca - f.z * sa)
        }
        Surface::Sphere { f, .. } => (p - f.o).try_normalize(tol::TINY),
        Surface::Torus { f, rmaj, rmin } if rmin < rmaj => {
            let core = f.o + radial(f)? * *rmaj;
            (p - core).try_normalize(tol::TINY)
        }
        _ if s.signed_distance(p).is_some() => None,
        _ => {
            let (u, v) = match hint {
                Some(h) => *h,
                None => s.project(p, None),
            };
            let (_, su, sv) = s.d1(u, v);
            su.cross(&sv).try_normalize(tol::TINY)
        }
    }
}

pub fn refine_point_uv(a: &Surface, b: &Surface, uv: P2) -> (P3, P2) {
    let (mut u, mut v) = (uv.x, uv.y);
    let e = 1e-7;
    let mut hint: Option<(f64, f64)> = if b.signed_distance(&P3::origin()).is_some() {
        None
    } else {
        Some(b.project(&a.eval(u, v), None))
    };
    for _ in 0..30 {
        let p = a.eval(u, v);
        let g0 = sdist_hint(b, &p, &mut hint);
        if g0.abs() < 1e-13 {
            break;
        }
        let (_, su, sv) = a.d1(u, v);
        // ∇g = n_b·(Su, Sv) with n_b the distance's gradient (differenced only where it has
        // none to write down).
        let (gu, gv) = match sdist_gradient(b, &p, &mut hint) {
            Some(n) => (n.dot(&su), n.dot(&sv)),
            None => {
                let (mut h1, mut h2, mut h3, mut h4) = (hint, hint, hint, hint);
                (
                    (sdist_hint(b, &(p + su * e), &mut h1) - sdist_hint(b, &(p - su * e), &mut h2))
                        / (2.0 * e),
                    (sdist_hint(b, &(p + sv * e), &mut h3) - sdist_hint(b, &(p - sv * e), &mut h4))
                        / (2.0 * e),
                )
            }
        };
        let l = gu * gu + gv * gv;
        if l < tol::TINY {
            break;
        }
        u -= g0 * gu / l;
        v -= g0 * gv / l;
    }
    (a.eval(u, v), P2::new(u, v))
}

/// Distance from p to the segment ab.
fn seg_dist3(p: &P3, a: &P3, b: &P3) -> f64 {
    let d = b - a;
    let l = d.norm_squared();
    let t = if l < tol::TINY {
        0.0
    } else {
        ((p - a).dot(&d) / l).clamp(0.0, 1.0)
    };
    (a + d * t - p).norm()
}

/// Joins polylines whose ends meet (within `tol`; `at` gives a point's position), and closes
/// those whose own ends meet.
fn join_polylines<T: Clone>(polys: &mut Vec<(Vec<T>, bool)>, tol: f64, at: impl Fn(&T) -> P3) {
    let mut changed = true;
    while changed {
        changed = false;
        'outer: for i in 0..polys.len() {
            if polys[i].1 {
                continue;
            }
            for j in 0..polys.len() {
                if i == j || polys[j].1 {
                    continue;
                }
                let (Some(ai), Some(bi), Some(aj), Some(bj)) = (
                    polys[i].0.first().map(&at),
                    polys[i].0.last().map(&at),
                    polys[j].0.first().map(&at),
                    polys[j].0.last().map(&at),
                ) else {
                    continue;
                };
                // The direction a polyline leaves by at its end (or start): two pieces join only
                // where they run on smoothly (not at a kink: two generators of a cone through
                // its apex are two curves).
                let out_dir = |p: &[T], end: bool| -> V3 {
                    let n = p.len();
                    if n < 2 {
                        return V3::zeros();
                    }
                    let (x, y) = if end {
                        (at(&p[n - 2]), at(&p[n - 1]))
                    } else {
                        (at(&p[1]), at(&p[0]))
                    };
                    (y - x).try_normalize(tol::TINY).unwrap_or_else(V3::zeros)
                };
                let smooth = |ei: bool, ej: bool| {
                    out_dir(&polys[i].0, ei).dot(&out_dir(&polys[j].0, ej)) < -0.85
                };
                let mut pj = polys[j].0.clone();
                let mut pi = polys[i].0.clone();
                let (bi_aj, bi_bj, ai_bj, ai_aj) = (
                    (bi - aj).norm() < tol && smooth(true, false),
                    (bi - bj).norm() < tol && smooth(true, true),
                    (ai - bj).norm() < tol && smooth(false, true),
                    (ai - aj).norm() < tol && smooth(false, false),
                );
                let joined = if bi_aj {
                    pi.extend(pj.drain(1..));
                    true
                } else if bi_bj {
                    pj.reverse();
                    pi.extend(pj.drain(1..));
                    true
                } else if ai_bj {
                    pj.extend(pi.drain(1..));
                    pi = pj.clone();
                    true
                } else if ai_aj {
                    pj.reverse();
                    pj.extend(pi.drain(1..));
                    pi = pj.clone();
                    true
                } else {
                    false
                };
                if joined {
                    let closed = pi.len() > 2 && (at(&pi[0]) - at(&pi[pi.len() - 1])).norm() < tol;
                    if closed {
                        pi.pop();
                    }
                    polys[i] = (pi, closed);
                    polys.remove(j);
                    changed = true;
                    break 'outer;
                }
            }
        }
        // Close single polylines whose ends meet.
        for p in polys.iter_mut() {
            if !p.1 && p.0.len() > 2 && (at(&p.0[0]) - at(&p.0[p.0.len() - 1])).norm() < tol {
                p.0.pop();
                p.1 = true;
            }
        }
    }
}

/// Fits a cubic B-spline through exact points of a traced curve, adding points of both
/// surfaces (refined on the plane square to the chord) where the fit strays from the
/// intersection by more than 1e-9 (relative on a big curve). An end among `fixed` (where the
/// curve meets a side the intersection runs along: two branches there, a refined point may
/// land on either) keeps its first span as it is.
fn fit_curve(
    a: &Surface,
    b: &Surface,
    mut pts: Vec<super::ssi_numeric::Pt>,
    closed: bool,
    fixed: &[P3],
) -> IntCurve {
    if closed {
        pts.push(pts[0]);
    }
    pts.dedup_by(|x, y| (x.p - y.p).norm() < tol::ROUNDOFF);
    // Angles continuous along the curve (joined pieces may differ by turns), so that the
    // parameters of neighbours average to a start between them.
    for k in 1..pts.len() {
        let prev = pts[k - 1];
        let q = &mut pts[k];
        if a.u_periodic() {
            q.a.0 = unwrap_near(q.a.0, prev.a.0, TAU);
        }
        if a.v_periodic() {
            q.a.1 = unwrap_near(q.a.1, prev.a.1, TAU);
        }
        if b.u_periodic() {
            q.b.0 = unwrap_near(q.b.0, prev.b.0, TAU);
        }
        if b.v_periodic() {
            q.b.1 = unwrap_near(q.b.1, prev.b.1, TAU);
        }
    }
    let fit = |pts: &[super::ssi_numeric::Pt], sharp: bool| {
        let xs: Vec<P3> = pts.iter().map(|q| q.p).collect();
        let t = if sharp { centripetal(&xs) } else { chord(&xs) };
        (
            NurbsCurve::interpolate(&xs, &t, 3.min(xs.len() - 1), None, None),
            t,
        )
    };
    // How near the fit keeps to the intersection: 1e-9, or 2e-10 of the curve's size on a big
    // model (a fit to 1e-9 over a metre takes thousands of points, all carried downstream).
    let tol = {
        let mut bb = Bbox::empty();
        pts.iter().for_each(|q| bb.add(&q.p));
        1e-9f64.max(2e-10 * bb.diagonal())
    };
    let is_fixed = |q: &super::ssi_numeric::Pt| fixed.contains(&q.p);
    let fixed_ends = [
        !closed && pts.first().is_some_and(is_fixed),
        !closed && pts.last().is_some_and(is_fixed),
    ];
    // As few of the traced points as the fit needs (the tracer steps as finely as following the
    // curve takes; each point kept is a pole on every face the curve bounds and every sweep of
    // it): each one left out within `tol` of the fit.
    let mut pts = thinned(pts, tol, fixed_ends);
    // By the chords, six rounds at most. Where the fit still keeps more than SWING off the
    // intersection after them (a hairpin: two branches meeting within a face, round which a cubic
    // by the chords rings ever wider as points crowd in), six more by centripetal parameters, on
    // from the points found so far (all exact); the better of the two fits kept.
    const SWING: f64 = 1e-5;
    let mut sharp = false;
    let mut rounds = 0;
    // (How far the last round's fit kept off the intersection, where it was refined.)
    let mut worst = 0.0f64;
    let mut by_chords: Option<(Vec<super::ssi_numeric::Pt>, f64)> = None;
    let many = !crate::native::env_flag!("CADRS_FIT_HALVING");
    // (The most points a fit may come to: a round that would take it past them is not made.
    // A crease no cubic follows triples the points a round for the same distance off, to
    // 120 000 on a cone's sweep, each a Newton solve on both surfaces.)
    const MOST: usize = 20000;
    while rounds < 6 || (!sharp && worst > SWING && !crate::native::env_flag!("CADRS_FIT_CHORDS")) {
        if rounds == 6 {
            by_chords = Some((pts.clone(), worst));
            (sharp, rounds) = (true, 0);
        }
        rounds += 1;
        let (c, t) = fit(&pts, sharp);
        let last = pts.len() - 2;
        worst = 0.0;
        // (A span off by `off` takes (off/tol)^¼ pieces, a cubic's error falling as the fourth
        // power of its span: all its points at once, not a halving a round.)
        let spans: Vec<usize> = (0..pts.len() - 1).collect();
        let found: Vec<Vec<(usize, super::ssi_numeric::Pt, f64)>> = super::par::map(&spans, |&k| {
            if (k == 0 && fixed_ends[0]) || (k == last && fixed_ends[1]) {
                return Vec::new();
            }
            let q = c.point((t[k] + t[k + 1]) / 2.0);
            let chord = (pts[k + 1].p - pts[k].p).norm();
            if chord <= tol::point() {
                return Vec::new();
            }
            // A point between the span's ends is theirs however far the fit swung off it, as
            // a cubic does round a hairpin where two branches meet: within its chord of both,
            // or between them in the parameters of the surface the curve was traced over and
            // within three chords of both (a hairpin's tip lies out beyond both ends in space,
            // its parameters between; the parameters alone are no bound near a cone's apex).
            let between = |x: &super::ssi_numeric::Pt| {
                let near = (x.p - pts[k].p).norm() <= chord && (x.p - pts[k + 1].p).norm() <= chord;
                let within = |x: f64, lo: f64, hi: f64| {
                    let pad = 1e-9 * (1.0 + lo.abs().max(hi.abs()));
                    x >= lo.min(hi) - pad && x <= lo.max(hi) + pad
                };
                let (p0, p1) = (pts[k].a, pts[k + 1].a);
                let un = |x: f64, on: bool| if on { unwrap_near(x, p0.0, TAU) } else { x };
                let vn = |x: f64, on: bool| if on { unwrap_near(x, p0.1, TAU) } else { x };
                let (up, vp) = (a.u_periodic(), a.v_periodic());
                let reach = (x.p - pts[k].p).norm().max((x.p - pts[k + 1].p).norm());
                near || (reach <= 3.0 * chord
                    && within(un(x.a.0, up), p0.0, un(p1.0, up))
                    && within(vn(x.a.1, vp), p0.1, vn(p1.1, vp)))
            };
            let exact = super::ssi_numeric::refine_between(a, b, &pts[k], &pts[k + 1], &q)
                .filter(|x| (x.p - q).norm() < 0.5 * chord || between(x));
            if crate::native::env_flag!("CADRS_FIT_DEBUG")
                && a.distance(&q).max(b.distance(&q)) > 1e-6
            {
                eprintln!(
                    "fit: span {k} of {}: the fit off by {:.1e} on a chord of {chord:.1e}, {}",
                    pts.len(),
                    a.distance(&q).max(b.distance(&q)),
                    if exact.is_some() {
                        "refined"
                    } else {
                        "no point"
                    }
                );
            }
            let Some(exact) = exact else {
                return Vec::new();
            };
            let off = (exact.p - q).norm();
            if off <= tol {
                return Vec::new();
            }
            // (One point, the middle, where the fit swung off the span: a hairpin's.)
            let m = if many && off < 0.5 * chord {
                ((off / tol).powf(0.25).ceil() as usize).clamp(2, 16)
            } else {
                2
            };
            if m == 2 {
                return vec![(k + 1, exact, off)];
            }
            let mut got = Vec::with_capacity(m - 1);
            for j in 1..m {
                let f = j as f64 / m as f64;
                let qj = c.point(t[k] + (t[k + 1] - t[k]) * f);
                match super::ssi_numeric::refine_at(a, b, &pts[k], &pts[k + 1], &qj, f) {
                    // (Near where the fit puts it, as the middle's must be, and in order
                    // along the span, each strictly past the last: not on a neighbouring
                    // turn of a helix.)
                    Some(p)
                        if (p.p - qj).norm() < 0.5 * chord / m as f64
                            && got.last().is_none_or(
                                |(_, l, _): &(usize, super::ssi_numeric::Pt, f64)| {
                                    (p.p - pts[k].p).dot(&(pts[k + 1].p - pts[k].p))
                                        > (l.p - pts[k].p).dot(&(pts[k + 1].p - pts[k].p))
                                },
                            ) =>
                    {
                        got.push((k + 1, p, off))
                    }
                    _ => return vec![(k + 1, exact, off)],
                }
            }
            got
        });
        let ins: Vec<(usize, super::ssi_numeric::Pt)> = found
            .into_iter()
            .flatten()
            .map(|(k, p, off)| {
                worst = worst.max(off);
                (k, p)
            })
            .collect();
        if crate::native::env_flag!("CADRS_SSI_DEBUG") {
            eprintln!(
                "fit round {rounds} (centripetal {sharp}): {} points, {} to insert, {worst:.1e} off",
                pts.len(),
                ins.len()
            );
        }
        if ins.is_empty() || pts.len() + ins.len() > MOST {
            let n = c.range();
            let pcs = uv_fits(a, b, &pts, &t, &c, 4.0 * tol);
            return IntCurve {
                c: Curve::Nurbs(Arc::new(c)),
                t0: n.0,
                t1: n.1,
                closed,
                pcs,
            };
        }
        for (k, p) in ins.into_iter().rev() {
            pts.insert(k, p);
        }
    }
    if let Some((p, _)) = by_chords.filter(|(_, w)| *w <= worst) {
        (pts, sharp) = (p, false);
    }
    let (c, t) = fit(&pts, sharp);
    let n = c.range();
    let pcs = uv_fits(a, b, &pts, &t, &c, 4.0 * tol);
    IntCurve {
        c: Curve::Nurbs(Arc::new(c)),
        t0: n.0,
        t1: n.1,
        closed,
        pcs,
    }
}

/// The traced points `pts` (exact points of the intersection) a cubic through which keeps within
/// `tol` of every one of them: every eighth to start with (and the ends, and the second and
/// second-last where `fixed` keeps the first and last spans), then, in each span a left-out point
/// strays from by more than `tol`, the one straying most, until none does.
fn thinned(
    pts: Vec<super::ssi_numeric::Pt>,
    tol: f64,
    fixed: [bool; 2],
) -> Vec<super::ssi_numeric::Pt> {
    let n = pts.len();
    if n <= 16 {
        return pts;
    }
    let mut keep = vec![false; n];
    for i in (0..n).step_by(8) {
        keep[i] = true;
    }
    keep[n - 1] = true;
    if fixed[0] {
        keep[1] = true;
    }
    if fixed[1] {
        keep[n - 2] = true;
    }
    loop {
        let idx: Vec<usize> = (0..n).filter(|&i| keep[i]).collect();
        let xs: Vec<P3> = idx.iter().map(|&i| pts[i].p).collect();
        let t = chord(&xs);
        let c = Curve::Nurbs(Arc::new(NurbsCurve::interpolate(
            &xs,
            &t,
            3.min(xs.len() - 1),
            None,
            None,
        )));
        let spans: Vec<usize> = (0..idx.len() - 1).collect();
        let add: Vec<usize> = super::par::map(&spans, |&w| {
            let (i, j) = (idx[w], idx[w + 1]);
            (i + 1..j)
                .map(|k| {
                    // The curve's point nearest the left-out one: Newton from where it
                    // falls between its kept neighbours by count (the tracer's points
                    // are spread evenly), the sampled search only where that leaves the
                    // span or meets a stretch curving the wrong way.
                    let (t0, t1) = (t[w], t[w + 1]);
                    let mut s = t0 + (t1 - t0) * (k - i) as f64 / (j - i) as f64;
                    let mut found = false;
                    for _ in 0..8 {
                        let (q, d1, d2) = c.d2(s);
                        let r = q - pts[k].p;
                        let df = d1.norm_squared() + r.dot(&d2);
                        if !(df > 0.0) {
                            break;
                        }
                        let step = r.dot(&d1) / df;
                        let ns = s - step;
                        if !(ns >= t0 && ns <= t1) {
                            break;
                        }
                        s = ns;
                        if step.abs() <= 1e-12 * (t1 - t0) {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        s = c.closest(&pts[k].p, t0, t1);
                    }
                    ((c.point(s) - pts[k].p).norm(), k)
                })
                .filter(|&(d, _)| d > tol)
                .max_by(|x, y| x.0.total_cmp(&y.0))
                .map(|(_, k)| k)
        })
        .into_iter()
        .flatten()
        .collect();
        if add.is_empty() {
            return idx.into_iter().map(|i| pts[i]).collect();
        }
        for k in add {
            keep[k] = true;
        }
    }
}

/// The p-curves of a fitted intersection curve `c` on `a` and `b`: the tracer's (u, v) on each
/// interpolated with the 3D points' parameters `t` (one knot vector for all three, so they share
/// the curve's parameter; research/algorithms/intersection_solvers.md card 1, OCCT's
/// `GeomInt_WLApprox`). Each is kept when its surface point stays within `tol` of the curve
/// midway along every span, and none runs through a pole of its surface (where the tracer's
/// free coordinate is arbitrary); else None for it (its consumers project).
fn uv_fits(
    a: &Surface,
    b: &Surface,
    pts: &[super::ssi_numeric::Pt],
    t: &[f64],
    c: &NurbsCurve,
    tol: f64,
) -> Option<Arc<[Option<Curve>; 2]>> {
    if pts.len() < 2 {
        return None;
    }
    let deg = 3.min(pts.len() - 1);
    let one = |s: &Surface, uv: &dyn Fn(&super::ssi_numeric::Pt) -> (f64, f64)| -> Option<Curve> {
        let qs: Vec<P3> = pts
            .iter()
            .map(|q| {
                let (u, v) = uv(q);
                P3::new(u, v, 0.0)
            })
            .collect();
        // (At a pole or an apex the surface's derivatives along one direction vanish.)
        let pole = qs.iter().any(|q| {
            let (_, su, sv) = s.d1(q.x, q.y);
            su.norm() < tol::DEGENERATE || sv.norm() < tol::DEGENERATE
        });
        if pole {
            return None;
        }
        let pc = NurbsCurve::interpolate(&qs, t, deg, None, None);
        let ok = t.windows(2).all(|w| {
            let tm = 0.5 * (w[0] + w[1]);
            let q = pc.point(tm);
            (s.eval(q.x, q.y) - c.point(tm)).norm() <= tol
        });
        ok.then(|| Curve::Nurbs(Arc::new(pc)))
    };
    let pcs = [one(a, &|q| q.a), one(b, &|q| q.b)];
    pcs.iter().any(Option::is_some).then(|| Arc::new(pcs))
}

fn chord(pts: &[P3]) -> Vec<f64> {
    let mut t = vec![0.0];
    for w in pts.windows(2) {
        t.push(t.last().unwrap() + (w[1] - w[0]).norm());
    }
    t
}

/// Centripetal parameters of points (by the square roots of the chords): a cubic through them
/// keeps close round a sharp turn, where by the chords it swings wide.
fn centripetal(pts: &[P3]) -> Vec<f64> {
    let mut t = vec![0.0];
    for w in pts.windows(2) {
        t.push(t.last().unwrap() + (w[1] - w[0]).norm().sqrt());
    }
    t
}

/// Parameters in [t0, t1] where the curve meets the surface (sign changes of the distance,
/// and touching points), refined.
pub fn curve_surface(c: &Curve, t0: f64, t1: f64, s: &Surface) -> Vec<f64> {
    if let Some(ts) = line_extrusion(c, t0, t1, s) {
        return ts;
    }
    // A circle or an ellipse against a plane: A cos t + B sin t + C = 0, tangency included.
    if let (Curve::Circle { .. } | Curve::Ellipse { .. }, Surface::Plane { f }) = (c, s) {
        let n = f.x.cross(&f.y);
        let (cc, ax, ay) = match c {
            Curve::Circle { c, x, y, r } => (*c, x * *r, y * *r),
            Curve::Ellipse { c, x, y, a, b } => (*c, x * *a, y * *b),
            _ => unreachable!(),
        };
        let (a, b, k) = (n.dot(&ax), n.dot(&ay), n.dot(&(cc - f.o)));
        let r = (a * a + b * b).sqrt();
        if r < 1e-14 {
            return vec![]; // in a plane parallel to it
        }
        let phi = b.atan2(a);
        let q = -k / r;
        let mut ts = Vec::new();
        if q.abs() > 1.0 + tol::ANGULAR_FINE {
            return ts;
        }
        if (q.abs() - 1.0).abs() <= tol::ANGULAR_FINE * 4.0 || (1.0 - q * q) * r * r < 1e-20 {
            ts.push(if q > 0.0 { phi } else { phi + PI });
        } else {
            let d = q.clamp(-1.0, 1.0).acos();
            ts.push(phi + d);
            ts.push(phi - d);
        }
        let mut out: Vec<f64> = Vec::new();
        for t in ts {
            // (Every period of the range: a curve may wind round several times.)
            let k0 = (((t0 - t) / TAU).floor() as i64).min(-2);
            let k1 = (((t1 - t) / TAU).ceil() as i64).max(2);
            for k in k0..=k1 {
                let tt = t + TAU * k as f64;
                if tt >= t0 - tol::ROUNDOFF_FINE
                    && tt <= t1 + tol::ROUNDOFF_FINE
                    && !out.iter().any(|x| (x - tt).abs() < tol::ROUNDOFF_FINE)
                {
                    out.push(tt.clamp(t0, t1));
                }
            }
        }
        out.sort_by(f64::total_cmp);
        drop_seam_twin(c, t0, t1, &mut out);
        return out;
    }
    if let Some(out) = conic_on_round(c, t0, t1, s) {
        return out;
    }
    // Exact cases.
    let mut searched: Vec<f64> = Vec::new();
    if let Curve::Line { o, d } = c {
        let ts: Vec<f64> = super::classify::ray_surface(s, o, d, t0 - 1.0, t1 + 1.0)
            .into_iter()
            .map(|(t, _, _)| t)
            .collect();
        if s.signed_distance(&P3::origin()).is_some()
            && !matches!(
                s,
                Surface::Torus { .. }
                    | Surface::Revolution { .. }
                    | Surface::Extrusion { .. }
                    | Surface::Nurbs(_)
            )
        {
            return ts
                .into_iter()
                .map(|t| touching_root(c, s, t))
                .filter(|t| *t >= t0 - tol::ROUNDOFF && *t <= t1 + tol::ROUNDOFF)
                .map(|t| t.clamp(t0, t1))
                .collect();
        }
        // On these the line's hits come from a search over the surface (refined by Newton):
        // they join the sampled sign changes below, which a few samples along a line can step
        // over (two crossings of a revolved arc's patch between two samples).
        searched = ts
            .into_iter()
            .filter(|t| {
                *t >= t0 - tol::ROUNDOFF
                    && *t <= t1 + tol::ROUNDOFF
                    && s.distance(&c.point(*t)) <= tol::CONFUSION
            })
            .map(|t| t.clamp(t0, t1))
            .collect();
    }
    let n = match c {
        Curve::Line { .. } => 8,
        Curve::Circle { .. } | Curve::Ellipse { .. } => {
            (((t1 - t0) / (PI / 32.0)).ceil() as usize).max(8)
        }
        // (Eight a pole of the stretch asked about, not of the whole curve: an edge is often a
        // short piece of a long one.)
        Curve::Nurbs(nc) => {
            let whole = nc.knots[nc.knots.len() - 1 - nc.degree] - nc.knots[nc.degree];
            let part = ((t1 - t0).abs() / whole.max(tol::TINY)).min(1.0);
            ((nc.cps.len() as f64 * 8.0 * part).ceil() as usize).clamp(16, 2000)
        }
    };
    // The signed distance, its projection hinted (on B-spline and other non-implicit surfaces
    // a fresh projection is a global search): along the samples from the previous one, inside
    // a bracket from the bracket's own sample.
    let implicit = s.signed_distance(&P3::origin()).is_some();
    // A circle carried along a line is a quadric: a point is on it where its foot along the
    // line in the circle's plane is the radius from the centre. That (less the radius) is
    // the function sampled there, smooth and one-signed each side: a distance by projection
    // jumps between the surface's two sides where the curve passes between them, a sign
    // change with no crossing (a root 0.15 off the surface, the true one missed).
    type Implicit = Box<dyn Fn(&P3) -> f64 + Sync>;
    let quadric: Option<Implicit> = match s {
        Surface::Extrusion {
            c: Curve::Circle { c: o, x, y, r },
            d,
        } if !crate::native::env_flag!("CADRS_NO_QUADRIC_ROOTS") => {
            let n = x.cross(y);
            let nd = n.dot(d);
            (nd.abs() > 1e-9 * d.norm()).then(|| {
                let (o, d, r) = (*o, *d, *r);
                Box::new(move |p: &P3| {
                    let w = p - o;
                    (w - d * (n.dot(&w) / nd)).norm() - r
                }) as Implicit
            })
        }
        // (An ellipse carried along a line likewise: its foot's place between the centre and
        // the ellipse, less one, at the scale of the smaller axis.)
        Surface::Extrusion {
            c: Curve::Ellipse { c: o, x, y, a, b },
            d,
        } if !crate::native::env_flag!("CADRS_NO_QUADRIC_ROOTS") => {
            let n = x.cross(y);
            let nd = n.dot(d);
            (nd.abs() > 1e-9 * d.norm()).then(|| {
                let (o, d, x, y, a, b) = (*o, *d, *x, *y, *a, *b);
                Box::new(move |p: &P3| {
                    let w = p - o;
                    let w = w - d * (n.dot(&w) / nd);
                    ((w.dot(&x) / a).hypot(w.dot(&y) / b) - 1.0) * a.min(b)
                }) as Implicit
            })
        }
        _ => None,
    };
    // A long curve past a narrow one of these (a ball's meridian through a slot half a
    // millimetre wide) is sampled no farther apart than a quarter of its width: both
    // crossings between two samples change no sign.
    let n = match s {
        Surface::Extrusion {
            c: Curve::Circle { r: w, .. },
            ..
        } if quadric.is_some() => (*w, n),
        Surface::Extrusion {
            c: Curve::Ellipse { a, b, .. },
            ..
        } if quadric.is_some() => (a.min(*b), n),
        _ => (0.0, n),
    };
    let n = if n.0 > 0.0 {
        let chords: f64 = (0..8)
            .map(|i| {
                let at = |i: usize| c.point(t0 + (t1 - t0) * i as f64 / 8.0);
                (at(i + 1) - at(i)).norm()
            })
            .sum();
        n.1.max(((chords / (n.0 * 0.5)).ceil() as usize).min(4096))
    } else {
        n.1
    };
    // (At the point already made where there is one.)
    let fp = |p: &P3, hint: &mut Option<(f64, f64)>| -> f64 {
        if let Some(q) = &quadric {
            q(p)
        } else if implicit {
            sdist(s, p)
        } else {
            sdist_hint(s, p, hint)
        }
    };
    let fh = |t: f64, hint: &mut Option<(f64, f64)>| -> f64 { fp(&c.point(t), hint) };
    let mut out: Vec<f64> = Vec::new();
    let mut hints: Vec<Option<(f64, f64)>> = Vec::with_capacity(n + 1);
    let mut h: Option<(f64, f64)> = None;
    let mut vals = Vec::with_capacity(n + 1);
    // (The stretch's length, by its samples' chords: what its fixed thresholds below are
    // scaled by where it is under a millimetre.)
    let mut length = 0.0;
    let mut last: Option<P3> = None;
    for i in 0..=n {
        let t = t0 + (t1 - t0) * i as f64 / n as f64;
        let p = c.point(t);
        let v = fp(&p, &mut h);
        vals.push((t, v));
        hints.push(h);
        length += last.map_or(0.0, |q| (p - q).norm());
        last = Some(p);
    }
    let (on, near) = (1e-10 * tol::small(length), 1e-3 * tol::small(length));
    // On an exact distance (1-Lipschitz in space), two samples of one sign can still have a
    // crossing pair between them where the curve runs no farther between them than their
    // distances add up to: the samples refined there, halving, until that is ruled out (a
    // sphere's meridian 50 long through a cylinder of radius 1.25 it barely clips: two
    // crossings 1.4 apart, between samples 4.9 apart).
    if implicit {
        let mut refined: Vec<(f64, f64)> = Vec::with_capacity(vals.len());
        // (Intervals to look into: their end samples (t, distance, point) and depth.)
        type Sample = (f64, f64, P3);
        let mut stack: Vec<(Sample, Sample, u32)> = Vec::new();
        // (A budget: a curve along the surface is near it everywhere, its stretches found below.)
        let mut budget = 4096usize;
        let mut pa = c.point(vals[0].0);
        for w in vals.windows(2) {
            refined.push(w[0]);
            let pb = c.point(w[1].0);
            stack.push(((w[0].0, w[0].1, pa), (w[1].0, w[1].1, pb), 0));
            pa = pb;
            let mut extra: Vec<(f64, f64)> = Vec::new();
            while let Some((a, b, depth)) = stack.pop() {
                let reach = (b.2 - a.2).norm() * 1.1;
                // (Not near a touch: both samples well off the surface; a midpoint that comes
                // near it is the touching search's below.)
                let near = 1e-6 * (1.0 + a.2.coords.norm());
                if budget == 0
                    || a.1.signum() != b.1.signum()
                    || a.1.abs() + b.1.abs() > reach
                    || a.1.abs().min(b.1.abs()) < near
                    || depth >= 24
                    || reach < tol::ROUNDOFF
                {
                    continue;
                }
                budget -= 1;
                let m = 0.5 * (a.0 + b.0);
                let pm = c.point(m);
                let mid = (m, sdist(s, &pm), pm);
                extra.push((mid.0, mid.1));
                stack.push((a, mid, depth + 1));
                stack.push((mid, b, depth + 1));
            }
            extra.sort_by(|x, y| x.0.total_cmp(&y.0));
            refined.extend(extra);
        }
        if let Some(&last) = vals.last() {
            refined.push(last);
        }
        vals = refined;
    }
    let mut prev: (f64, f64);
    let f = |t: f64| -> f64 {
        // Hinted from the nearest sample.
        let i = (((t - t0) / (t1 - t0)) * n as f64)
            .round()
            .clamp(0.0, n as f64) as usize;
        let mut hh = hints[i];
        fh(t, &mut hh)
    };
    for i in 0..vals.len() {
        let (t, ft) = vals[i];
        // A sample on the surface, unless it is inside the zone round a point of touch (the
        // samples either side off it on one side): the touch's minimum is found below, and the
        // sample would be a second vertex a hair from it.
        let touch_zone = i > 0
            && i + 1 < vals.len()
            && vals[i - 1].1.abs() >= on
            && vals[i + 1].1.abs() >= on
            && vals[i - 1].1.signum() == vals[i + 1].1.signum();
        if ft.abs() < on && !touch_zone {
            out.push(t);
        }
        if i > 0 {
            prev = vals[i - 1];
            if prev.1.abs() >= on && ft.abs() >= on && prev.1.signum() != ft.signum() {
                out.push(super::math::root_from(&f, prev, (t, ft)));
            }
        }
        // Touching: a local minimum of |f| near zero between samples.
        if i > 0 && i + 1 < vals.len() {
            let (fa, fb, fc) = (vals[i - 1].1.abs(), ft.abs(), vals[i + 1].1.abs());
            if fb < fa && fb < fc && fb < near && vals[i - 1].1.signum() == vals[i + 1].1.signum() {
                // Golden-section minimize |f|.
                let m = super::math::minimize(|t| f(t).abs(), vals[i - 1].0, vals[i + 1].0);
                if f(m).abs() < tol::ROUNDOFF {
                    out.push(m);
                }
            }
        }
    }
    for t in searched {
        let p = c.point(t);
        if !out
            .iter()
            .any(|&x| (c.point(x) - p).norm() <= tol::CONFUSION)
        {
            out.push(t);
        }
    }
    // Stretches where the curve lies on the surface (three samples or more in a row within a
    // hair of it: an edge along a face it is tangent to): the distance's noise there gives no
    // crossings, only the stretch's ends do.
    let scale = 1.0
        + vals
            .iter()
            .map(|(t, _)| c.point(*t).coords.norm())
            .fold(0.0, f64::max);
    let on: Vec<bool> = vals.iter().map(|(_, v)| v.abs() <= 1e-8 * scale).collect();
    let mut i = 0;
    while i < on.len() {
        if !on[i] {
            i += 1;
            continue;
        }
        let mut e = i;
        while e + 1 < on.len() && on[e + 1] {
            e += 1;
        }
        if e >= i + 2 {
            let (lo, hi) = (vals[i].0, vals[e].0);
            out.retain(|t| *t <= lo || *t >= hi);
            out.extend([lo, hi]);
        }
        i = e + 1;
    }
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < tol::ROUNDOFF);
    drop_seam_twin(c, t0, t1, &mut out);
    out
}

/// Where a circle or an ellipse meets a sphere, a cylinder, a cone or (a circle only) a torus,
/// in closed form. Each of those surfaces is where a polynomial g of the point is zero (a
/// cylinder's ρ² − r²; a torus's (|q|² + R² − r²)² − 4R²ρ²), and along the conic g is a
/// trigonometric polynomial of degree two, a₀ + a₁ cos t + b₁ sin t + a₂ cos 2t + b₂ sin 2t:
/// had exactly from eight samples, and by w = tan(t/2) a quartic in w, whose roots are the
/// crossings and whose derivative's roots are where the conic may touch the surface. `None`
/// for other pairs, and where g is zero all along (the conic lies on the surface: its
/// stretches are the search's).
fn conic_on_round(c: &Curve, t0: f64, t1: f64, s: &Surface) -> Option<Vec<f64>> {
    let circle = matches!(c, Curve::Circle { .. });
    if !circle && !matches!(c, Curve::Ellipse { .. }) {
        return None;
    }
    // g at a point, and its size where the point is off the surface by its own size.
    // (g at a point in the surface's frame, and its size there.)
    type Implicit = Box<dyn Fn(&V3) -> (f64, f64)>;
    let (frame, g): (&Frame, Implicit) = match s {
        Surface::Sphere { f, r } => {
            let r2 = r * r;
            (
                f,
                Box::new(move |l| (l.norm_squared() - r2, l.norm_squared() + r2)),
            )
        }
        Surface::Cylinder { f, r } => {
            let r2 = r * r;
            (
                f,
                Box::new(move |l| (l.x * l.x + l.y * l.y - r2, l.norm_squared() + r2)),
            )
        }
        Surface::Cone { f, r, a } => {
            let (r, k) = (*r, a.tan());
            (
                f,
                Box::new(move |l| {
                    let m = r + l.z * k;
                    (l.x * l.x + l.y * l.y - m * m, l.norm_squared() + m * m)
                }),
            )
        }
        Surface::Torus { f, rmaj, rmin } if circle => {
            let (big, small) = (rmaj * rmaj, rmin * rmin);
            (
                f,
                Box::new(move |l| {
                    let q = l.norm_squared();
                    let m = q + big - small;
                    (
                        m * m - 4.0 * big * (l.x * l.x + l.y * l.y),
                        (q + big + small).powi(2),
                    )
                }),
            )
        }
        _ => return None,
    };
    const N: usize = 8;
    let mut coef = [0.0f64; 5];
    let mut natural: f64 = 0.0;
    let mut at_most = (0.0f64, 0.0f64);
    for i in 0..N {
        let t = TAU * i as f64 / N as f64;
        let (v, n) = g(&frame.local(&c.point(t)));
        natural = natural.max(n);
        if v.abs() >= at_most.0 {
            at_most = (v.abs(), t);
        }
        let w = 2.0 / N as f64;
        coef[0] += v / N as f64;
        coef[1] += v * t.cos() * w;
        coef[2] += v * t.sin() * w;
        coef[3] += v * (2.0 * t).cos() * w;
        coef[4] += v * (2.0 * t).sin() * w;
    }
    if coef.iter().all(|x| x.abs() <= 1e-11 * natural) {
        return None;
    }
    // Turned so that the parameter the tangent's half angle sends to infinity (π) is where g
    // is largest: no root is lost there, and the quartic's leading coefficient is its largest.
    let turn = at_most.1 - PI;
    let (c1, s1) = (turn.cos(), turn.sin());
    let (c2, s2) = ((2.0 * turn).cos(), (2.0 * turn).sin());
    let (a0, a1, b1) = (
        coef[0],
        coef[1] * c1 + coef[2] * s1,
        coef[2] * c1 - coef[1] * s1,
    );
    let (a2, b2) = (coef[3] * c2 + coef[4] * s2, coef[4] * c2 - coef[3] * s2);
    let quartic = [
        a0 + a1 + a2,
        2.0 * b1 + 4.0 * b2,
        2.0 * a0 - 6.0 * a2,
        2.0 * b1 - 4.0 * b2,
        a0 - a1 + a2,
    ];
    let lead = quartic[4];
    if !(lead.abs() > 1e-11 * natural) {
        return None;
    }
    let bound = 1.0
        + quartic[..4]
            .iter()
            .fold(0.0f64, |m, x| m.max((x / lead).abs()));
    let back = |w: f64| 2.0 * w.atan() + turn;
    let dist = |t: f64| sdist(s, &c.point(t));
    let slope = |t: f64| {
        let (p, d1, _) = c.d2(t);
        s.signed_distance_gradient(&p).map(|n| n.dot(&d1))
    };
    let scale = 1.0
        + (0..N).fold(0.0f64, |m, i| {
            m.max(c.point(TAU * i as f64 / N as f64).coords.norm())
        });
    // The crossings: the quartic's roots, each settled on the surface's own distance (the
    // quartic is also zero on a cone's other half, which the distance isn't).
    let mut ts: Vec<f64> = Vec::new();
    for w in super::math::poly_roots(&quartic, -bound, bound) {
        let mut t = back(w);
        let mut f = dist(t);
        for _ in 0..4 {
            let Some(m) = slope(t).filter(|m| m.abs() > tol::TINY) else {
                break;
            };
            // (A hair's step only: at a shallow crossing a longer one lands on the next.)
            let nt = t - f / m;
            let nf = dist(nt);
            if !(nf.abs() < f.abs()) || (nt - t).abs() > 1e-6 {
                break;
            }
            (t, f) = (nt, nf);
        }
        if f.abs() <= tol::CONFUSION {
            ts.push(t);
        }
    }
    // The touches: where g turns without crossing zero, on the surface.
    let turning: Vec<f64> = (1..5).map(|k| quartic[k] * k as f64).collect();
    for w in super::math::poly_roots(&turning, -bound, bound) {
        let t = touching_root(c, s, back(w));
        if dist(t).abs() < tol::ROUNDOFF {
            ts.push(t);
        }
    }
    ts.sort_by(f64::total_cmp);
    // Where the conic touches the surface g's root is double (fourfold where it touches a
    // ruling's own tangent plane along the ruling), and rounding splits it into roots a
    // square root (a fourth root) of the rounding apart, or loses it: roots with the conic
    // on the surface all the way between them are one contact.
    let on = |a: f64, b: f64| (a - b).abs() < 0.1 && dist(0.5 * (a + b)).abs() <= tol::ROUNDOFF;
    let mut contacts: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < ts.len() {
        let mut e = i;
        while e + 1 < ts.len() && on(ts[e], ts[e + 1]) {
            e += 1;
        }
        // (Settled where the distance is stationary, if it is a touch: a crossing stays.)
        contacts.push(touching_root(c, s, 0.5 * (ts[i] + ts[e])));
        i = e + 1;
    }
    let (lo, hi) = (t0.min(t1), t0.max(t1));
    // A conic that runs along the surface within a hair for a stretch (three of the search's
    // samples in a row) lies on it there as far as a boolean can tell: the stretch's ends are
    // the search's to find, not points of g's.
    let n = (((hi - lo) / (PI / 32.0)).ceil() as usize).max(8);
    let mut run = 0;
    for i in 0..=n {
        if dist(lo + (hi - lo) * i as f64 / n as f64).abs() <= 1e-8 * scale {
            run += 1;
            if run >= 3 {
                return None;
            }
        } else {
            run = 0;
        }
    }
    // Every turn of the range the contacts fall in; one that the range's end is the same
    // contact as (the end on the surface, and the conic between) is the end.
    let ends_on = [lo, hi].map(|e| dist(e).abs() <= tol::ROUNDOFF);
    let mut out: Vec<f64> = Vec::new();
    for t in contacts {
        let k0 = ((lo - t) / TAU).floor() as i64 - 1;
        let k1 = ((hi - t) / TAU).ceil() as i64 + 1;
        for k in k0..=k1 {
            let mut tt = t + TAU * k as f64;
            for (e, at) in [lo, hi].into_iter().zip(ends_on) {
                if at && on(tt, e) {
                    tt = e;
                }
            }
            if tt >= lo - tol::ROUNDOFF_FINE
                && tt <= hi + tol::ROUNDOFF_FINE
                && !out.iter().any(|x| (x - tt).abs() < tol::ROUNDOFF_FINE)
            {
                out.push(tt.clamp(lo, hi));
            }
        }
    }
    out.sort_by(f64::total_cmp);
    drop_seam_twin(c, t0, t1, &mut out);
    Some(out)
}

/// On a curve closed over [t0, t1] (a full circle), a crossing at its seam is one point: found
/// at both t0 and t1, the copy at t1 goes.
fn drop_seam_twin(c: &Curve, t0: f64, t1: f64, out: &mut Vec<f64>) {
    let (Some(&first), Some(&last)) = (out.first(), out.last()) else {
        return;
    };
    let span = (t1 - t0).abs();
    if out.len() > 1
        && (first - t0).abs() <= tol::ROUNDOFF * (1.0 + span)
        && (last - t1).abs() <= tol::ROUNDOFF * (1.0 + span)
        && (c.point(t0) - c.point(t1)).norm() <= tol::ROUNDOFF * (1.0 + c.point(t0).coords.norm())
    {
        out.pop();
    }
}

/// A root `t` of a line meeting a surface, polished where the line touches it: a double root of
/// the closed form is only good to the square root of the rounding error (a line tangent to a
/// cylinder: 3e-8 along it), while the touching point is where the signed distance is
/// stationary, found by Newton on its derivative.
fn touching_root(c: &Curve, s: &Surface, t: f64) -> f64 {
    let f = |x: f64| s.signed_distance(&c.point(x));
    if f(t).is_none() {
        return t;
    }
    let speed = c.d2(t).1.norm().max(tol::TINY);
    let h = 1e-5 / speed;
    // (The distance's slope along the curve in closed form, the surface's normal at the foot
    // along the curve's tangent; only the slope's own rate is differenced.)
    let slope = |x: f64| {
        let (p, d1, _) = c.d2(x);
        s.signed_distance_gradient(&p).map_or(0.0, |n| n.dot(&d1))
    };
    if slope(t).abs() > 1e-3 * speed {
        return t;
    }
    let mut x = t;
    for _ in 0..20 {
        let g = slope(x);
        let g2 = (slope(x + h) - slope(x - h)) / (2.0 * h);
        if g2.abs() < tol::TINY {
            break;
        }
        let dx = -g / g2;
        x += dx;
        if dx.abs() < 1e-15 * (1.0 + x.abs()) {
            break;
        }
    }
    let (ft, fx) = (
        f(t).unwrap_or(f64::INFINITY).abs(),
        f(x).unwrap_or(f64::INFINITY).abs(),
    );
    if x.is_finite() && (x - t).abs() * speed < tol::point() && fx <= ft + tol::ROUNDOFF_FINE {
        x
    } else {
        t
    }
}

/// Points where two bounded curves meet (within `tol`): (t on a, t on b). Lines and circles in
/// closed form; when those find nothing (a near miss off the plane or past an end, or an
/// overlap: its ends), and for other curves, by subdivision ([`super::ssi_cci`]).
pub fn curve_curve(
    a: &Curve,
    a0: f64,
    a1: f64,
    b: &Curve,
    b0: f64,
    b1: f64,
    tol: f64,
) -> Vec<(f64, f64)> {
    let closed_form = |c: &Curve| matches!(c, Curve::Line { .. } | Curve::Circle { .. });
    if closed_form(a) && closed_form(b) {
        let r = curve_curve_closed(a, a0, a1, b, b0, b1, tol);
        if !r.is_empty() {
            return r;
        }
        // Two segments nowhere within the tolerance of each other: nothing for the general
        // search to find either (it ran for every pair of a boolean's edges that missed).
        if let (Curve::Line { o: oa, d: da }, Curve::Line { o: ob, d: db }) = (a, b) {
            if segment_gap((oa, da, a0, a1), (ob, db, b0, b1)) > 2.0 * tol {
                return Vec::new();
            }
            // Else they come closest at an end of one (parallel, or crossing past an end): the
            // ends within the tolerance of the other, as the general search ends with (after
            // halving the pieces about them down to a millionth: milliseconds a pair, for lines
            // meeting at a shallow angle).
            if da.norm_squared() > 0.0 && db.norm_squared() > 0.0 {
                return overlap_ends(a, (a0, a1), b, (b0, b1), tol);
            }
        }
    }
    super::ssi_cci::curve_curve(a, a0, a1, b, b0, b1, tol)
}

/// Two curved edges that are one curve over the whole of either (an exact curve and a fit of it,
/// which weaves across it a hundred times within a tolerance or two): the overlap's ends, as
/// [`curve_curve`] gives an overlap. None unless every one of a run of points along one lies
/// within `loose` of the other.
pub fn coincident_ends(
    a: &Curve,
    ra: (f64, f64),
    b: &Curve,
    rb: (f64, f64),
    loose: f64,
) -> Option<Vec<(f64, f64)>> {
    if matches!(a, Curve::Line { .. }) || matches!(b, Curve::Line { .. }) {
        return None;
    }
    let (ra, rb) = (
        (ra.0.min(ra.1), ra.0.max(ra.1)),
        (rb.0.min(rb.1), rb.0.max(rb.1)),
    );
    // (From the middle out: curves that only cross part at once.)
    let lies = |c: &Curve, rc: (f64, f64), o: &Curve, ro: (f64, f64)| {
        const N: usize = 32;
        (0..=N)
            .map(|i| {
                if i % 2 == 0 {
                    N / 2 + i / 2
                } else {
                    N / 2 - i.div_ceil(2)
                }
            })
            .all(|i| {
                let p = c.point(rc.0 + (rc.1 - rc.0) * i as f64 / N as f64);
                (o.point(o.closest(&p, ro.0, ro.1)) - p).norm() <= loose
            })
    };
    (lies(a, ra, b, rb) || lies(b, rb, a, ra)).then(|| overlap_ends(a, ra, b, rb, loose))
}

/// Where two segments come within `tol` at an end: each one's ends lying on the other, one point to
/// each place, along `a`.
fn overlap_ends(a: &Curve, ra: (f64, f64), b: &Curve, rb: (f64, f64), tol: f64) -> Vec<(f64, f64)> {
    let (ra, rb) = (
        (ra.0.min(ra.1), ra.0.max(ra.1)),
        (rb.0.min(rb.1), rb.0.max(rb.1)),
    );
    let mut out: Vec<(f64, f64)> = Vec::new();
    for ta in [ra.0, ra.1] {
        let p = a.point(ta);
        let tb = b.closest(&p, rb.0, rb.1);
        if (b.point(tb) - p).norm() <= tol {
            out.push((ta, tb));
        }
    }
    for tb in [rb.0, rb.1] {
        let q = b.point(tb);
        let ta = a.closest(&q, ra.0, ra.1);
        if (a.point(ta) - q).norm() <= tol {
            out.push((ta, tb));
        }
    }
    let mut uniq: Vec<(f64, f64, P3)> = Vec::new();
    for (s, t) in out {
        let p = a.point(s);
        if !uniq.iter().any(|(_, _, q)| (q - p).norm() <= tol) {
            uniq.push((s, t, p));
        }
    }
    uniq.sort_by(|x, y| x.0.total_cmp(&y.0));
    uniq.into_iter().map(|(s, t, _)| (s, t)).collect()
}

/// The least distance between two segments, each a line's `o + d·t` over `t0..t1`: their
/// lines' closest points if within both, else the least from an end of one to the other.
fn segment_gap(a: (&P3, &V3, f64, f64), b: (&P3, &V3, f64, f64)) -> f64 {
    let (a, b) = (
        (a.0, a.1, a.2.min(a.3), a.2.max(a.3)),
        (b.0, b.1, b.2.min(b.3), b.2.max(b.3)),
    );
    let at = |(o, d, _, _): (&P3, &V3, f64, f64), t: f64| o + d * t;
    // From a point to a segment.
    let to = |p: P3, (o, d, t0, t1): (&P3, &V3, f64, f64)| {
        let dd = d.dot(d);
        let t = if dd > 0.0 {
            ((p - o).dot(d) / dd).clamp(t0, t1)
        } else {
            t0
        };
        (p - (o + d * t)).norm()
    };
    let mut gap = to(at(a, a.2), b)
        .min(to(at(a, a.3), b))
        .min(to(at(b, b.2), a))
        .min(to(at(b, b.3), a));
    let (da, db) = (a.1, b.1);
    let w = a.0 - b.0;
    let (aa, bb, cc) = (da.dot(da), da.dot(db), db.dot(db));
    let den = aa * cc - bb * bb;
    if den > 1e-14 * aa * cc {
        let (dd, ee) = (da.dot(&w), db.dot(&w));
        let s = (bb * ee - cc * dd) / den;
        let t = (aa * ee - bb * dd) / den;
        if (a.2..=a.3).contains(&s) && (b.2..=b.3).contains(&t) {
            gap = gap.min((at(a, s) - at(b, t)).norm());
        }
    }
    gap
}

/// [`curve_curve`] for lines and circles in closed form.
fn curve_curve_closed(
    a: &Curve,
    a0: f64,
    a1: f64,
    b: &Curve,
    b0: f64,
    b1: f64,
    tol: f64,
) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    // Line–line in closed form.
    if let (Curve::Line { o: oa, d: da }, Curve::Line { o: ob, d: db }) = (a, b) {
        let w = oa - ob;
        let (aa, bb, cc) = (da.dot(da), da.dot(db), db.dot(db));
        let (dd, ee) = (da.dot(&w), db.dot(&w));
        let den = aa * cc - bb * bb;
        if den.abs() < 1e-14 * aa * cc {
            return out; // parallel: overlaps are found from the end points
        }
        let s = (bb * ee - cc * dd) / den;
        let t = (aa * ee - bb * dd) / den;
        if s >= a0 - tol::ROUNDOFF
            && s <= a1 + tol::ROUNDOFF
            && t >= b0 - tol::ROUNDOFF
            && t <= b1 + tol::ROUNDOFF
        {
            let (p, q) = (a.point(s), b.point(t));
            if (p - q).norm() < tol {
                out.push((s.clamp(a0, a1), t.clamp(b0, b1)));
            }
        }
        return out;
    }
    // A line and a circle in closed form (either order).
    let line_circle =
        |l: &Curve, l0: f64, l1: f64, c: &Curve, c0: f64, c1: f64| -> Option<Vec<(f64, f64)>> {
            let (Curve::Line { o, d }, Curve::Circle { c: cc, x, y, r }) = (l, c) else {
                return None;
            };
            let n = x.cross(y);
            let dd = d.norm();
            let du = d / dd;
            let mut hits: Vec<P3> = Vec::new();
            if du.dot(&n).abs() < tol::ANGULAR_FINE {
                // In a plane parallel to the circle's: only meets it in the circle's plane.
                if (o - cc).dot(&n).abs() > tol {
                    return Some(vec![]);
                }
                let w = o - cc;
                let b = w.dot(&du);
                let disc = b * b - (w.norm_squared() - r * r);
                if disc < -2.0 * r * tol {
                    return Some(vec![]);
                }
                if disc.abs() <= 2.0 * r * tol * 1e-3 || disc <= 0.0 {
                    hits.push(o + du * (-b));
                } else {
                    let q = disc.sqrt();
                    hits.push(o + du * (-b - q));
                    hits.push(o + du * (-b + q));
                }
            } else {
                let s = (cc - o).dot(&n) / du.dot(&n);
                hits.push(o + du * s);
            }
            let mut out = Vec::new();
            for p in hits {
                let w = p - cc;
                if (w.norm() - r).abs() > tol {
                    continue;
                }
                let tl = (p - o).dot(d) / (dd * dd);
                let ang = w.dot(y).atan2(w.dot(x));
                let tc = super::curve::clamp_periodic(ang, c0, c1);
                if tl >= l0 - tol::ROUNDOFF
                    && tl <= l1 + tol::ROUNDOFF
                    && (c.point(tc) - p).norm() < tol
                {
                    out.push((tl.clamp(l0, l1), tc));
                }
            }
            Some(out)
        };
    if let Some(r) = line_circle(a, a0, a1, b, b0, b1) {
        return r;
    }
    if let Some(r) = line_circle(b, b0, b1, a, a0, a1) {
        return r.into_iter().map(|(x, y)| (y, x)).collect();
    }
    // Two circles in closed form.
    if let (
        &Curve::Circle {
            c: ca,
            x: xa,
            y: ya,
            r: ra,
        },
        &Curve::Circle {
            c: cb,
            x: xb,
            y: yb,
            r: rb,
        },
    ) = (a, b)
    {
        let (na, nb) = (xa.cross(&ya), xb.cross(&yb));
        let mut hits: Vec<P3> = Vec::new();
        if na.cross(&nb).norm() < tol::ANGULAR_FINE {
            // Parallel planes: they meet only in one plane.
            if (cb - ca).dot(&na).abs() > tol {
                return out;
            }
            let d = cb - ca;
            let d = d - na * d.dot(&na);
            let dl = d.norm();
            if dl < tol && (ra - rb).abs() < tol {
                return out; // the same circle: overlaps are found from the end points
            }
            if dl < tol::TINY || dl > ra + rb + tol || dl < (ra - rb).abs() - tol {
                return out;
            }
            // Radical line: distance along d from ca.
            let u = d / dl;
            let x = ((dl * dl + ra * ra - rb * rb) / (2.0 * dl)).clamp(-ra, ra);
            let h2 = ra * ra - x * x;
            let w = na.cross(&u);
            if h2 <= (ra * tol * 1e-3).max(0.0) {
                hits.push(ca + u * x);
            } else {
                let h = h2.sqrt();
                hits.push(ca + u * x + w * h);
                hits.push(ca + u * x - w * h);
            }
        } else {
            // A's points on B's plane: the line where the planes meet, through circle A.
            let dir = na.cross(&nb).normalize();
            // A point on both planes.
            let (da, db) = (na.dot(&ca.coords), nb.dot(&cb.coords));
            let m =
                nalgebra::Matrix3::from_rows(&[na.transpose(), nb.transpose(), dir.transpose()]);
            let Some(inv) = m.try_inverse() else {
                return out;
            };
            let o = P3::from(inv * V3::new(da, db, dir.dot(&ca.coords)));
            let w = o - ca;
            let bq = w.dot(&dir);
            let disc = bq * bq - (w.norm_squared() - ra * ra);
            if disc < -2.0 * ra * tol {
                return out;
            }
            if disc <= 0.0 {
                hits.push(o - dir * bq);
            } else {
                let q = disc.sqrt();
                hits.push(o + dir * (-bq - q));
                hits.push(o + dir * (-bq + q));
            }
        }
        for p in hits {
            let (wa, wb) = (p - ca, p - cb);
            if (wa.norm() - ra).abs() > tol || (wb.norm() - rb).abs() > tol {
                continue;
            }
            let ta = super::curve::clamp_periodic(wa.dot(&ya).atan2(wa.dot(&xa)), a0, a1);
            let tb = super::curve::clamp_periodic(wb.dot(&yb).atan2(wb.dot(&xb)), b0, b1);
            if (a.point(ta) - p).norm() < tol && (b.point(tb) - p).norm() < tol {
                out.push((ta, tb));
            }
        }
        return out;
    }
    out
}

/// A line against an extrusion of a B-spline (a G2 blend's tool face): seen along the
/// extrusion, the line is a line in the plane and the surface its profile, so the crossings are
/// where the profile meets that line, a root search in one parameter. None for any other pair,
/// a line along the extrusion (on the surface or nowhere near: the general search decides).
fn line_extrusion(c: &Curve, t0: f64, t1: f64, s: &Surface) -> Option<Vec<f64>> {
    if crate::native::env_flag!("CADRS_NO_LINE_EXTRUSION") {
        return None;
    }
    let (Curve::Line { o, d: ld }, Surface::Extrusion { c: pc, d: ed }) = (c, s) else {
        return None;
    };
    let Curve::Nurbs(n) = pc else { return None };
    let e = ed.normalize();
    let lp = ld - e * ld.dot(&e);
    let l2 = lp.norm_squared();
    if l2 <= 1e-12 * ld.norm_squared() {
        return None;
    }
    // The signed distance in the plane square to the extrusion from the line to the profile
    // point at u, along the normal of the projected line.
    let nrm = e.cross(&lp).normalize();
    let g = |u: f64| (pc.point(u) - o).dot(&nrm);
    let (u0, u1) = n.range();
    let spans = n.knots.windows(2).filter(|w| w[1] > w[0]).count().max(1);
    let m = (16 * spans * n.degree.max(1)).max(64);
    let at = |k: usize| u0 + (u1 - u0) * k as f64 / m as f64;
    let vals: Vec<f64> = (0..=m).map(|k| g(at(k))).collect();
    let scale = 1.0 + o.coords.norm() + ld.norm() * (t0.abs().max(t1.abs()));
    let mut us: Vec<f64> = Vec::new();
    let refine = |mut a: f64, mut b: f64, mut ga: f64| {
        for _ in 0..80 {
            let mid = 0.5 * (a + b);
            let gm = g(mid);
            if (gm < 0.0) == (ga < 0.0) {
                a = mid;
                ga = gm;
            } else {
                b = mid;
            }
            if b - a <= 1e-15 * (1.0 + b.abs()) {
                break;
            }
        }
        0.5 * (a + b)
    };
    for k in 0..m {
        let (ga, gb) = (vals[k], vals[k + 1]);
        if ga == 0.0 {
            us.push(at(k));
        } else if (ga < 0.0) != (gb < 0.0) && gb != 0.0 {
            us.push(refine(at(k), at(k + 1), ga));
        } else if k > 0 && ga.abs() < vals[k - 1].abs() && ga.abs() <= gb.abs() {
            // A touch with no change of sign: the line resting on the profile there.
            let (mut a, mut b) = (at(k - 1), at(k + 1));
            for _ in 0..80 {
                let (x1, x2) = (a + (b - a) * 0.382, a + (b - a) * 0.618);
                if g(x1).abs() < g(x2).abs() {
                    b = x2;
                } else {
                    a = x1;
                }
            }
            let u = 0.5 * (a + b);
            if g(u).abs() <= tol::ROUNDOFF * scale {
                us.push(u);
            }
        }
    }
    if vals[m] == 0.0 {
        us.push(u1);
    }
    // Each profile point's place along the line.
    let mut ts: Vec<f64> = us
        .into_iter()
        .map(|u| {
            let w = pc.point(u) - o;
            (w - e * w.dot(&e)).dot(&lp) / l2
        })
        .filter(|t| *t >= t0 - tol::ROUNDOFF * scale && *t <= t1 + tol::ROUNDOFF * scale)
        .map(|t| t.clamp(t0.min(t1), t0.max(t1)))
        .collect();
    ts.sort_by(|a, b| a.total_cmp(b));
    ts.dedup_by(|a, b| (*a - *b).abs() <= tol::ROUNDOFF * scale);
    Some(ts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A saddle (the patch z = 10 + xy/8 between four corners) cut by planes and by a drum
    /// about z, in closed form: every point of every curve on both surfaces. Level through its
    /// saddle point, two of its own rulings; level above, a hyperbola's two arcs; aslant, arcs
    /// of a conic; the drum of radius 8, one loop round it, and none for a drum wider than the
    /// patch.
    #[test]
    fn a_saddle_is_cut_in_closed_form() {
        use crate::native::nurbs::{H, NurbsSurface};
        let pole = |x: f64, y: f64| H::new(x, y, 10.0 + x * y / 8.0, 1.0);
        let patch = NurbsSurface {
            screw: None,
            du: 1,
            dv: 1,
            ku: vec![0.0, 0.0, 1.0, 1.0],
            kv: vec![0.0, 0.0, 1.0, 1.0],
            cps: vec![
                vec![pole(-10.0, -10.0), pole(-10.0, 10.0)],
                vec![pole(10.0, -10.0), pole(10.0, 10.0)],
            ],
        };
        let saddle = Surface::Nurbs(Arc::new(patch.clone()));
        // (The conics to rounding; the loop round the drum to its fit's tenth of a point
        // tolerance.)
        let on_both = |curves: &[IntCurve], other: &Surface| {
            let near = if curves.iter().any(|c| c.closed) {
                1e-7
            } else {
                1e-11
            };
            for c in curves {
                for i in 0..=24 {
                    let p = c.c.point(c.t0 + (c.t1 - c.t0) * i as f64 / 24.0);
                    assert!(
                        (p.z - (10.0 + p.x * p.y / 8.0)).abs() < near,
                        "off the saddle at {p:?}"
                    );
                    let d = sdist(other, &p).abs();
                    assert!(d < 1e-7, "{d:e} off the other surface at {p:?}");
                }
            }
        };
        let level = |h: f64| Frame::from_z(P3::new(0.0, 0.0, h), V3::z());
        let through = plane_bilinear(&level(10.0), &patch).expect("two rulings");
        assert_eq!(through.len(), 2);
        assert!(through.iter().all(|c| matches!(c.c, Curve::Line { .. })));
        on_both(&through, &Surface::Plane { f: level(10.0) });
        let above = plane_bilinear(&level(12.0), &patch).expect("a hyperbola");
        assert_eq!(above.len(), 2);
        on_both(&above, &Surface::Plane { f: level(12.0) });
        let aslant = Frame::from_z(P3::new(1.0, 2.0, 11.0), V3::new(0.3, -0.2, 1.0).normalize());
        let cut = plane_bilinear(&aslant, &patch).expect("a conic");
        assert!(!cut.is_empty());
        on_both(&cut, &Surface::Plane { f: aslant });
        let drum = Frame::world();
        let round = cylinder_bilinear(&drum, 8.0, &patch).expect("a loop");
        assert!(round.len() == 1 && round[0].closed);
        on_both(&round, &Surface::Cylinder { f: drum, r: 8.0 });
        assert!(cylinder_bilinear(&drum, 20.0, &patch).is_none());
        // (And by the entry the boolean calls.)
        let bb = {
            let mut bb = Bbox::empty();
            bb.add(&P3::new(-10.0, -10.0, -5.0));
            bb.add(&P3::new(10.0, 10.0, 25.0));
            bb
        };
        assert!(analytic(&saddle, &Surface::Cylinder { f: drum, r: 8.0 }, &bb, 1e-7).is_some());
    }

    /// A cone and its copy turned about a line through its axis, and a cylinder it fits
    /// crossing that axis, lie round one ball and meet in two conics: closed curves in closed
    /// form, every point of them on both surfaces.
    #[test]
    fn surfaces_round_a_common_sphere_meet_in_conics() {
        let w = V3::new(30f64.to_radians().cos(), 0.0, 30f64.to_radians().sin());
        let a = 25f64.to_radians();
        let cone = |turn: f64| {
            let q = nalgebra::Rotation3::from_axis_angle(&V3::z_axis(), turn);
            Surface::Cone {
                f: Frame::from_z(P3::from(q * (w * -2.0)), q * w),
                r: 0.0,
                a,
            }
        };
        let drill = Surface::Cylinder {
            f: Frame::from_z(P3::new(0.0, -5.0, 0.0), V3::y()),
            r: 2.0 * a.sin(),
        };
        let mut bb = Bbox::empty();
        bb.add(&P3::new(-6.0, -6.0, -6.0));
        bb.add(&P3::new(6.0, 6.0, 6.0));
        for other in [cone(70f64.to_radians()), cone(150f64.to_radians()), drill] {
            let first = cone(0.0);
            let curves = round_a_common_sphere(&first, &other, &bb, 1e-7).expect("two conics");
            assert!(curves.len() >= 2, "{} curves", curves.len());
            for c in &curves {
                for i in 0..=32 {
                    let p = c.c.point(c.t0 + (c.t1 - c.t0) * i as f64 / 32.0);
                    for s in [&first, &other] {
                        let d = sdist(s, &p).abs();
                        assert!(d < 1e-9, "{d:e} off a surface at {p:?}");
                    }
                }
            }
        }
        // Not where the cone doesn't fit the cylinder, nor where the axes pass each other.
        let loose = Surface::Cylinder {
            f: Frame::from_z(P3::new(0.0, -5.0, 0.0), V3::y()),
            r: 1.0,
        };
        assert!(round_a_common_sphere(&cone(0.0), &loose, &bb, 1e-7).is_none());
        let past = Surface::Cylinder {
            f: Frame::from_z(P3::new(0.0, -5.0, 0.3), V3::y()),
            r: 2.0 * a.sin(),
        };
        assert!(round_a_common_sphere(&cone(0.0), &past, &bb, 1e-7).is_none());
    }

    /// A circle against a cylinder, a sphere, a cone and a torus in closed form: where it
    /// crosses, where it only touches (a double root), and where it touches a ruling's own
    /// tangent plane along the ruling (a fourfold one), each to the rounding error.
    #[test]
    fn a_circle_meets_round_surfaces_in_closed_form() {
        let circle = |c: P3, x: V3, y: V3, r: f64| Curve::Circle { c, x, y, r };
        // Through a cylinder about z of radius 5, a circle of radius 12 in the plane z = 1
        // about (13, 0): they cross where ρ = 5.
        let cyl = Surface::Cylinder {
            f: Frame::world(),
            r: 5.0,
        };
        let c = circle(P3::new(13.0, 0.0, 1.0), V3::x(), V3::y(), 12.0);
        let ts = curve_surface(&c, 0.0, TAU, &cyl);
        assert_eq!(ts.len(), 2, "{ts:?}");
        for t in &ts {
            assert!((sdist(&cyl, &c.point(*t))).abs() < 1e-13, "{t}");
        }
        // The same circle about (17, 0) touches it at (5, 0, 1), where t = π.
        let c = circle(P3::new(17.0, 0.0, 1.0), V3::x(), V3::y(), 12.0);
        let ts = curve_surface(&c, 0.0, TAU, &cyl);
        assert_eq!(ts.len(), 1, "{ts:?}");
        assert!((ts[0] - PI).abs() < 1e-12, "{}", ts[0]);
        // A circle in the cylinder's tangent plane x = 5, through (5, 0, 0) along the ruling
        // there: it touches the ruling, the cylinder to the fourth order.
        let c = circle(P3::new(5.0, 6.0, 0.0), V3::y(), V3::z(), 6.0);
        let ts = curve_surface(&c, 0.0, TAU, &cyl);
        assert_eq!(ts.len(), 1, "{ts:?}");
        // (A fourfold root holds to the fourth root of the rounding only.)
        assert!(
            (c.point(ts[0]) - P3::new(5.0, 0.0, 0.0)).norm() < 1e-6,
            "{}",
            ts[0]
        );
        // A sphere of radius 5 about the origin and a circle of radius 5 about (6, 0, 0).
        let ball = Surface::Sphere {
            f: Frame::world(),
            r: 5.0,
        };
        let c = circle(P3::new(6.0, 0.0, 0.0), V3::x(), V3::y(), 5.0);
        let ts = curve_surface(&c, 0.0, TAU, &ball);
        assert_eq!(ts.len(), 2, "{ts:?}");
        for t in &ts {
            assert!(((c.point(*t) - P3::origin()).norm() - 5.0).abs() < 1e-13);
        }
        // A torus (major 6, minor 2) and the circle of radius 6 in its bottom plane about
        // (6, 0): the plane touches the torus along its bottom circle, which this one crosses
        // twice, touching the torus at both.
        let torus = Surface::Torus {
            f: Frame::world(),
            rmaj: 6.0,
            rmin: 2.0,
        };
        let c = circle(P3::new(6.0, 0.0, -2.0), V3::x(), V3::y(), 6.0);
        let ts = curve_surface(&c, 0.0, TAU, &torus);
        assert_eq!(ts.len(), 2, "{ts:?}");
        for t in &ts {
            let p = c.point(*t);
            assert!((p.x.hypot(p.y) - 6.0).abs() < 1e-7, "{p:?}");
        }
    }

    /// Lines the closed form misses (parallel, or crossing past an end) give what the general
    /// search gives: the same places, within the tolerance, and nothing where they're apart;
    /// besides, the end two segments on one line share (which the search, halving them about
    /// it, misses: a boolean's split there is no split).
    #[test]
    fn lines_missed_in_closed_form_as_the_general_search() {
        let line = |o: [f64; 3], d: [f64; 3]| Curve::Line {
            o: P3::new(o[0], o[1], o[2]),
            d: V3::new(d[0], d[1], d[2]).normalize(),
        };
        let tol = 5e-7;
        let cases = [
            // One on the other, overlapping over half their lengths.
            (
                line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
                line([5.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
            ),
            // End to end on one line.
            (
                line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
                line([10.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 4.0),
            ),
            // One starting a hair past the other's end, at a shallow angle.
            (
                line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
                line([10.0 + 1e-8, 0.0, 0.0], [1.0, 3.4e-4, 0.0]),
                (0.0, 5.0),
            ),
            // Parallel, apart.
            (
                line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
                line([0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
            ),
            // Crossing past an end, apart.
            (
                line([0.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                (0.0, 10.0),
                line([12.0, -1.0, 0.0], [0.0, 1.0, 0.0]),
                (0.0, 2.0),
            ),
        ];
        for (i, (a, (a0, a1), b, (b0, b1))) in cases.iter().enumerate() {
            let fast = curve_curve(a, *a0, *a1, b, *b0, *b1, tol);
            let slow = super::super::ssi_cci::curve_curve(a, *a0, *a1, b, *b0, *b1, tol);
            let at = |r: &[(f64, f64)]| -> Vec<P3> { r.iter().map(|&(s, _)| a.point(s)).collect() };
            let (pf, ps) = (at(&fast), at(&slow));
            // Each place of either near one of the other's (the general search may give a
            // place twice, a few micrometres apart within an overlap).
            let shared_end =
                |&(s, t): &(f64, f64)| [*a0, *a1].contains(&s) && [*b0, *b1].contains(&t);
            for (p, r) in pf.iter().zip(&fast) {
                assert!(
                    ps.iter().any(|q| (p - q).norm() < 1e-2) || shared_end(r),
                    "case {i}: {fast:?} vs {slow:?}"
                );
            }
            for q in &ps {
                assert!(
                    pf.iter().any(|p| (p - q).norm() < 1e-2),
                    "case {i}: {fast:?} vs {slow:?}"
                );
            }
            for &(s, t) in &fast {
                assert!(
                    (a.point(s) - b.point(t)).norm() <= tol,
                    "case {i}: {fast:?}"
                );
            }
        }
    }

    /// Planes through a cone's apex: tangent along a ruling (one line), through two rulings, and
    /// meeting it at the apex alone, for a cone opening up (45°) and one past 90° (−135°, as an
    /// exporter writes a countersink); the lines on both surfaces, found in closed form (the
    /// marcher took ~40 ms over the tangent one).
    #[test]
    fn plane_through_a_cone_apex() {
        let bb = Bbox {
            min: P3::new(-10.0, -10.0, -10.0),
            max: P3::new(10.0, 10.0, 10.0),
        };
        for ang in [PI / 4.0, -3.0 * PI / 4.0] {
            // Radius 2 at the frame's origin: the apex 2 along the axis the way the radius falls.
            let cone = Surface::Cone {
                f: Frame::world(),
                r: 2.0,
                a: ang,
            };
            let apex = P3::new(0.0, 0.0, -2.0 * ang.cos() / ang.sin());
            for (tilt, want) in [(PI / 4.0, 1), (0.0, 2), (0.3, 2), (1.2, 0)] {
                let n = V3::new(tilt.cos(), 0.0, tilt.sin());
                let plane = Surface::Plane {
                    f: Frame::from_z(apex, n),
                };
                let r = surface_surface_tol(
                    &plane,
                    ((-20.0, 20.0), (-20.0, 20.0)),
                    &cone,
                    ((0.0, TAU), (-20.0, 20.0)),
                    &bb,
                    tol::point(),
                );
                let curves: Vec<&IntCurve> = r.curves.iter().chain(&r.tangent).collect();
                assert_eq!(
                    curves.len(),
                    want,
                    "angle {ang}, tilt {tilt}: {} curves",
                    curves.len()
                );
                assert_eq!(r.work, 1, "angle {ang}, tilt {tilt}: marched");
                for c in curves {
                    for i in 0..=8 {
                        let p = c.c.point(c.t0 + (c.t1 - c.t0) * i as f64 / 8.0);
                        assert!(
                            plane.distance(&p) < 1e-9 && cone.distance(&p) < 1e-9,
                            "angle {ang}, tilt {tilt}: {p:?} off"
                        );
                    }
                }
            }
        }
    }

    /// A sphere's meridian (radius 50) through a cylinder of radius 1.25 it barely clips: the
    /// two crossings 1.4 apart lie between samples 4.9 apart, of one sign (nightlight sphere: the
    /// sphere's seam edge was left whole through a hole the cylinder cut, and the hole's loop
    /// crossed the face's outer loop in (u, v)).
    #[test]
    fn circle_clipping_a_thin_cylinder() {
        let c = Curve::Circle {
            c: P3::new(0.0, 0.0, 34.0),
            x: V3::new(1.0, 0.0, 0.0),
            y: V3::new(0.0, 0.0, 1.0),
            r: 50.0,
        };
        let (x, z) = (
            V3::new(0.6156614753256583, 0.0, -0.788010753606722),
            V3::new(-0.788010753606722, 0.0, -0.6156614753256583),
        );
        let cyl = Surface::Cylinder {
            f: Frame {
                o: P3::new(44.71834918036447, -1.0471735180964408, 59.600854680724225),
                x,
                y: V3::new(0.0, -1.0, 0.0),
                z,
            },
            r: 1.25,
        };
        let ts = curve_surface(&c, 0.0, PI / 2.0, &cyl);
        assert_eq!(ts.len(), 2, "{ts:?}");
        for t in ts {
            assert!(
                cyl.distance(&c.point(t)) < 1e-9,
                "{t}: {:e} off",
                cyl.distance(&c.point(t))
            );
        }
    }

    /// A full circle crossing a plane at its seam (t = 0 and t = 2π, one point): one root, in
    /// closed form and by the search (a cylinder through the seam).
    #[test]
    fn full_circle_crossing_at_its_seam() {
        let c = Curve::Circle {
            c: P3::origin(),
            x: V3::x(),
            y: V3::y(),
            r: 2.0,
        };
        let plane = Surface::Plane {
            f: Frame::from_z(P3::new(2.0, 0.0, 0.0), V3::x()),
        };
        assert_eq!(curve_surface(&c, 0.0, TAU, &plane), vec![0.0]);
        let cyl = Surface::Cylinder {
            f: Frame::from_z(P3::new(2.0, 0.0, 0.0), V3::z()),
            r: 0.5,
        };
        let ts = curve_surface(&c, 0.0, TAU, &cyl);
        assert_eq!(ts.len(), 2, "{ts:?}");
    }

    /// A spline band running 7e-5 off a cylinder all along (a thread's root on its tube, the
    /// sweep's approximation a hair inside): no intersection, found without cutting the pair
    /// down to the smallest cells (the distance is all but constant over the band, which its
    /// second differences show).
    #[test]
    fn band_a_hair_off_a_cylinder() {
        let f = Frame::world();
        let cyl = Surface::Cylinder { f, r: 18.375 };
        let band = Surface::Nurbs(Arc::new(
            Surface::Cylinder {
                f,
                r: 18.375 - 7e-5,
            }
            .to_nurbs((0.0, 1.2), (-3.0, -1.0)),
        ));
        let bb = Bbox {
            min: P3::new(-20.0, -20.0, -4.0),
            max: P3::new(20.0, 20.0, 0.0),
        };
        let r = surface_surface_tol(
            &band,
            ((0.0, 1.2), (-3.0, -1.0)),
            &cyl,
            ((0.0, TAU), (-5.0, 1.0)),
            &bb,
            tol::point(),
        );
        assert!(
            r.curves.is_empty() && r.coincident.is_empty(),
            "{} curves, {} coincident",
            r.curves.len(),
            r.coincident.len()
        );
        assert!(r.work < 20_000, "{} cell pairs", r.work);
    }

    /// A spline plate pierced by a thin cylinder whose axis runs between the plate's samples:
    /// the distance to the cylinder kinks at its axis, so the samples' second differences
    /// don't bound it there, and the pair must not be culled on them (tube adapter: a small
    /// hole lost, the boolean left open).
    #[test]
    fn thin_cylinder_through_a_spline_plate() {
        let f = Frame::world();
        let plate = Surface::Nurbs(Arc::new(
            Surface::Plane { f }.to_nurbs((-10.0, 10.0), (-10.0, 10.0)),
        ));
        let bb = Bbox {
            min: P3::new(-11.0, -11.0, -2.0),
            max: P3::new(11.0, 11.0, 2.0),
        };
        for (x, y) in [
            (1.3, 0.7),
            (0.3125, 0.3125),
            (5.3125, -2.8125),
            (-0.15625, 0.46875),
        ] {
            let cyl = Surface::Cylinder {
                f: Frame {
                    o: P3::new(x, y, 0.0),
                    ..f
                },
                r: 0.02,
            };
            let r = surface_surface_tol(
                &plate,
                ((-10.0, 10.0), (-10.0, 10.0)),
                &cyl,
                ((0.0, TAU), (-1.0, 1.0)),
                &bb,
                tol::point(),
            );
            assert_eq!(
                r.curves.len(),
                1,
                "axis at ({x}, {y}): {} curves",
                r.curves.len()
            );
        }
    }

    /// A line through a patch of a surface of revolution (no implicit distance) between two of
    /// its samples: both crossings, from the search over the surface.
    #[test]
    fn line_crosses_a_revolved_patch_twice_close_together() {
        let m = Curve::Circle {
            c: P3::new(5.0, 0.0, 0.0),
            x: V3::x(),
            y: V3::z(),
            r: 1.0,
        };
        let s = Surface::Revolution {
            f: Frame::world(),
            m,
        };
        let line = Curve::Line {
            o: P3::new(0.0, 0.0, 0.99),
            d: V3::x(),
        };
        let ts = curve_surface(&line, 0.0, 4.9, &s);
        assert_eq!(ts.len(), 1, "{ts:?}");
        let ts = curve_surface(&line, 0.0, 10.0, &s);
        let near: Vec<f64> = ts
            .iter()
            .copied()
            .filter(|t| (t - 5.0).abs() < 1.0)
            .collect();
        assert_eq!(near.len(), 2, "{ts:?}");
        for t in near {
            assert!(s.distance(&line.point(t)) < 1e-9);
        }
    }

    /// Plane sections of a cone (ellipse, parabola, hyperbola): every point of the exact conic
    /// lies on both surfaces.
    #[test]
    fn plane_cone_conics_lie_on_both() {
        let fc = Frame {
            o: P3::new(1.0, -2.0, 0.5),
            x: V3::x(),
            y: V3::y(),
            z: V3::z(),
        };
        let (r, a) = (3.0, -0.4);
        let bb = Bbox {
            min: P3::new(-40.0, -40.0, -40.0),
            max: P3::new(40.0, 40.0, 40.0),
        };
        for (n, o) in [
            (V3::new(0.2, 0.1, 1.0), P3::new(0.0, 0.0, 1.0)),
            (V3::new(0.0, 1.0, 0.0), P3::new(0.0, -1.5, 0.0)),
            (
                V3::new((PI / 2.0 - 0.4).cos(), 0.0, (PI / 2.0 - 0.4).sin()),
                P3::new(2.0, 0.0, 0.0),
            ),
            (V3::new(1.0, 0.3, 0.6), P3::new(1.5, -2.0, 1.0)),
        ] {
            let fp = Frame::from_z(o, n.normalize());
            let curves = plane_cone(&fp, &fc, r, a, &bb).unwrap();
            assert!(!curves.is_empty(), "{n:?}");
            for ic in &curves {
                for i in 0..=200 {
                    let t = ic.t0 + (ic.t1 - ic.t0) * i as f64 / 200.0;
                    let p = ic.c.point(t);
                    assert!(
                        (p - fp.o).dot(&n.normalize()).abs() < 1e-9,
                        "off the plane {n:?}"
                    );
                    // Either nappe: (±ρ − r)·cos a = z·sin a.
                    let l = fc.local(&p);
                    let rho = l.x.hypot(l.y);
                    let off = [1.0, -1.0]
                        .map(|sg: f64| ((sg * rho - r) * a.cos() - l.z * a.sin()).abs())
                        .into_iter()
                        .fold(f64::INFINITY, f64::min);
                    assert!(off < 1e-9, "off the cone {n:?}: {off}");
                }
            }
        }
    }
}
