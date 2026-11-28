//! Dome (SolidWorks' Dome): a flat face of a solid replaced by a dome on its own boundary edges,
//! rising `height` at its apex (or sunk that deep into the solid), by changing the face's surface
//! and its loop alone (no boolean): the edges round the face stay where they are and keep their
//! other faces, so the dome meets the solid exactly along the old face's boundary.
//!
//! The dome's surface is exact:
//! - **A circular face**: the spherical cap of the height (an analytic sphere through the
//!   circle), or with `elliptical` half an ellipsoid of revolution whose semi-axes are the
//!   circle's radius and the height (a rational B-spline, upright at the rim).
//! - **A convex polygon, `continuous`**: the height over each point of the face is
//!   `height · Π dᵢ / max Π dᵢ`, dᵢ the point's distance to side i (collinear sides one side):
//!   a polynomial of degree n (the number of sides) in the face's plane coordinates, a single
//!   Bézier patch over the face's box, smooth everywhere, rising from every side and level at
//!   the corners, its apex at the polygon's analytic centre (where the product is greatest).
//! - **Any other face** whose boundary every ray from its area centroid crosses once (a polygon
//!   not `continuous`, a slot, an ellipse, ...): every boundary point b rises to the apex over the
//!   centroid c along the quarter ellipse c + (b − c) cos θ + h n sin θ, θ from 0 to π/2: the
//!   tensor product of the boundary (as one closed rational B-spline, its edges' exact curves
//!   joined) with that quarter ellipse, upright at the boundary and creased only where the
//!   boundary has corners (along the ellipses from them to the apex). On a circle this is the
//!   elliptical dome above.
//!
//! The polar surfaces (all but the polygon's) close round the boundary on a seam (the curve from
//! the boundary's first vertex up to the apex, used once each way) and end in a pole at the apex
//! (a degenerate edge), as a sphere's face does.

use std::sync::Arc;

use super::blend::Tracked;
use super::classify::{InFace, face_polygons, in_face, ray_hits};
use super::curve::Curve;
use super::kernel::NativeKernel;
use super::math::*;
use super::nurbs::{H, NurbsCurve, NurbsSurface, dehom, hom};
use super::pcurve::pcurve;
use super::surface::Surface;
use super::tol;
use super::topo::{Body, Coedge, Face, co_range};
use crate::{BodyId, DomeSpec, KernelError, OpResult, Result};

fn bad(why: &str) -> KernelError {
    KernelError::InvalidParameter(why.into())
}

/// A dome face: its surface, sense and loop, and the uv box it lies in.
type Built = (Surface, bool, Vec<Coedge>, ((f64, f64), (f64, f64)));

/// The most sides a continuous dome takes (its surface's degree).
const MAX_SIDES: usize = 16;

/// [`crate::Kernel::dome`].
pub fn dome(k: &mut NativeKernel, body: BodyId, spec: &DomeSpec) -> Result<OpResult> {
    let before = Arc::clone(k.get(body)?);
    let mut b: Body = (*before).clone();
    if !(spec.height > 0.0 && spec.height.is_finite()) {
        return Err(bad("The dome's height must be greater than zero"));
    }
    if spec.faces.is_empty() {
        return Err(bad("Select flat faces to dome"));
    }
    for (i, face) in spec.faces.iter().enumerate() {
        if spec.faces[..i].contains(face) {
            continue;
        }
        one(&before, &mut b, face.0 as usize, spec)?;
    }
    let issues = b.check();
    if !issues.is_empty() {
        return Err(KernelError::InvalidResult {
            op: "dome",
            why: issues.join("; "),
        });
    }
    Ok(Tracked::of(b).into_result(k, body))
}

/// The dome on face `fi` of `b` (as it was in `before`, whose faces the dome must keep clear
/// of), in place.
fn one(before: &Body, b: &mut Body, fi: usize, spec: &DomeSpec) -> Result<()> {
    if fi >= b.faces.len() {
        return Err(bad("The face to dome doesn't exist"));
    }
    let face = b.faces[fi].clone();
    let Surface::Plane { f } = &face.surf else {
        return Err(bad("A dome goes on a flat face"));
    };
    if face.loops.len() != 1 {
        return Err(bad("A dome goes on a face without holes"));
    }
    // The face's outward normal, and its boundary (counter-clockwise about it).
    let n = if face.sense { f.z } else { -f.z };
    let lp = face.loops[0].clone();
    if signed_area(b, &lp, &n) <= 0.0 {
        return Err(KernelError::InvalidGeometry {
            op: "dome",
            why: "the face's boundary doesn't run counter-clockwise about its normal".into(),
        });
    }
    let h = if spec.reverse {
        -spec.height
    } else {
        spec.height
    };
    let circle = match &lp[..] {
        [c] => match &b.edges[c.edge].curve {
            Curve::Circle { c: cc, r, .. } if b.edges[c.edge].v[0] == b.edges[c.edge].v[1] => {
                Some((*cc, *r))
            }
            _ => None,
        },
        _ => None,
    };
    let (surf, sense, lp2, domain) = match circle {
        Some((cc, a)) if !spec.elliptical => sphere_cap(b, &lp, cc, a, n, h)?,
        Some((cc, _)) => radial(b, &lp, cc, n, h)?,
        None if spec.continuous => polygon(b, &lp, n, h)?,
        None => {
            let c = centroid(b, &lp, &n);
            radial(b, &lp, c, n, h)?
        }
    };
    b.faces[fi] = Face {
        surf,
        sense,
        loops: vec![lp2],
    };
    let size = b.bbox().diagonal().max(tol::ROUNDOFF);
    b.fit_tolerances(1e-6 * size);
    keeps_clear(before, fi, &b.faces[fi].surf, domain, &n, h)
}

/// Gauss–Legendre nodes and weights on [0, 1] (16 points).
fn gauss16() -> [(f64, f64); 16] {
    const X: [f64; 8] = [
        0.095_012_509_837_637_44,
        0.281_603_550_779_258_9,
        0.458_016_777_657_227_4,
        0.617_876_244_402_643_8,
        0.755_404_408_355_003,
        0.865_631_202_387_831_8,
        0.944_575_023_073_232_6,
        0.989_400_934_991_649_9,
    ];
    const W: [f64; 8] = [
        0.189_450_610_455_068_5,
        0.182_603_415_044_923_6,
        0.169_156_519_395_002_5,
        0.149_595_988_816_576_7,
        0.124_628_971_255_533_9,
        0.095_158_511_682_492_78,
        0.062_253_523_938_647_89,
        0.027_152_459_411_754_09,
    ];
    let mut out = [(0.0, 0.0); 16];
    for i in 0..8 {
        out[2 * i] = (0.5 - 0.5 * X[i], 0.5 * W[i]);
        out[2 * i + 1] = (0.5 + 0.5 * X[i], 0.5 * W[i]);
    }
    out
}

/// ∮ g(p, dp) along the loop's coedges (in travel), by Gauss–Legendre on each edge's curve in
/// pieces of at most a quarter turn (exact to rounding for lines and arcs).
fn loop_integral(b: &Body, lp: &[Coedge], g: &dyn Fn(&P3, &V3) -> f64) -> f64 {
    let gl = gauss16();
    let mut sum = 0.0;
    for c in lp {
        let e = &b.edges[c.edge];
        let (t0, t1) = co_range(e, c.fwd);
        let pieces = 8;
        for k in 0..pieces {
            let (a, z) = (
                t0 + (t1 - t0) * k as f64 / pieces as f64,
                t0 + (t1 - t0) * (k + 1) as f64 / pieces as f64,
            );
            for &(x, w) in &gl {
                let t = a + (z - a) * x;
                let (p, d, _) = e.curve.d2(t);
                sum += g(&p, &(d * (z - a))) * w;
            }
        }
    }
    sum
}

/// The loop's area about `n` (positive counter-clockwise): ½∮ n·(p × dp).
fn signed_area(b: &Body, lp: &[Coedge], n: &V3) -> f64 {
    0.5 * loop_integral(b, lp, &|p, dp| n.dot(&p.coords.cross(dp)))
}

/// The area centroid of the flat region the loop bounds (normal `n`), by Green's theorem in the
/// plane's coordinates about a point of it.
fn centroid(b: &Body, lp: &[Coedge], n: &V3) -> P3 {
    let o = b.verts[b.co_start(&lp[0])].p;
    let f = Frame::from_z(o, *n);
    let a = signed_area(b, lp, n);
    // ∮ x²/2 dy and −∮ y²/2 dx, in the plane's x and y.
    let mx = loop_integral(b, lp, &|p, dp| {
        let x = (p - o).dot(&f.x);
        0.5 * x * x * dp.dot(&f.y)
    });
    let my = -loop_integral(b, lp, &|p, dp| {
        let y = (p - o).dot(&f.y);
        0.5 * y * y * dp.dot(&f.x)
    });
    o + f.x * (mx / a) + f.y * (my / a)
}

/// The boundary as one closed curve on u ∈ [0, 1] (the coedges' exact curves in travel, each
/// over its share of the length, joined at C0 knots), and each coedge's range of u.
fn boundary(b: &Body, lp: &[Coedge]) -> Result<(NurbsCurve, Vec<(f64, f64)>)> {
    let mut pieces: Vec<NurbsCurve> = Vec::new();
    let mut lens = Vec::new();
    for c in lp {
        let e = &b.edges[c.edge];
        let mut nc = e.curve.to_nurbs(e.t[0], e.t[1]);
        if !c.fwd {
            nc = nc.reversed();
        }
        pieces.push(nc);
        lens.push(e.curve.length(e.t[0], e.t[1]));
    }
    let deg = pieces.iter().map(|p| p.degree).max().unwrap_or(1).max(2);
    for p in &mut pieces {
        while p.degree < deg {
            *p = p.elevated();
        }
    }
    let total: f64 = lens.iter().sum();
    if !(total > 0.0) {
        return Err(bad("The face to dome has no boundary"));
    }
    let mut ranges = Vec::new();
    let mut at = 0.0;
    let mut joined: Option<NurbsCurve> = None;
    for (p, l) in pieces.iter().zip(&lens) {
        let next = if ranges.len() + 1 == lens.len() {
            1.0
        } else {
            at + l / total
        };
        ranges.push((at, next));
        let p = p.reparam(at, next);
        joined = Some(match joined {
            None => p,
            Some(j) => j.joined(&p),
        });
        at = next;
    }
    Ok((joined.expect("a coedge"), ranges))
}

/// The p-curves of the boundary's coedges on a polar surface whose boundary row v = 0 is the
/// boundary curve over the coedges' `ranges` of u: lines exactly, by the edge's parameter (the
/// boundary's pieces follow their lines' parameters linearly), other curves fitted.
fn boundary_pcurves(
    b: &Body,
    s: &Surface,
    lp: &[Coedge],
    ranges: &[(f64, f64)],
    v: f64,
) -> Vec<Curve> {
    lp.iter()
        .zip(ranges)
        .map(|(c, &(ua, ub))| {
            let e = &b.edges[c.edge];
            let (t0, t1) = (e.t[0], e.t[1]);
            match &e.curve {
                Curve::Line { .. } => {
                    // u at t: ua at the coedge's start, ub at its end.
                    let k = (ub - ua) / (t1 - t0);
                    let (o, d) = if c.fwd {
                        (ua - t0 * k, k)
                    } else {
                        (ua + t1 * k, -k)
                    };
                    Curve::Line {
                        o: P3::new(o, v, 0.0),
                        d: V3::new(d, 0.0, 0.0),
                    }
                }
                curve => pcurve(s, curve, t0, t1, Some(P2::new(0.5 * (ua + ub), v))),
            }
        })
        .collect()
}

/// The loop of a polar face on `s` over u0..u1, whose row v = `v_b` is the boundary (its
/// coedges `lp` with p-curves `pcs`, running from u0 to u1), u0 and u1 one seam (`seam`, the
/// surface's curve at u0 on the range of v between `v_b` and `v_p`) and v = `v_p` a pole at
/// `apex`.
#[allow(clippy::too_many_arguments)]
fn polar_loop(
    b: &mut Body,
    lp: &[Coedge],
    pcs: Vec<Curve>,
    (u0, u1): (f64, f64),
    v_b: f64,
    v_p: f64,
    seam: Curve,
    apex: P3,
) -> Vec<Coedge> {
    let rim = b.co_start(&lp[0]);
    let top = b.add_vertex(apex);
    let up = v_p > v_b;
    let seam = if up {
        b.add_edge(seam, v_b, v_p, rim, top)
    } else {
        b.add_edge(seam, v_p, v_b, top, rim)
    };
    let pole = b.add_degenerate(apex, u0, u1, top);
    let line = |o: (f64, f64), d: (f64, f64)| Curve::Line {
        o: P3::new(o.0, o.1, 0.0),
        d: V3::new(d.0, d.1, 0.0),
    };
    let mut out: Vec<Coedge> = lp
        .iter()
        .zip(pcs)
        .map(|(c, pc)| Coedge {
            edge: c.edge,
            fwd: c.fwd,
            pc,
        })
        .collect();
    out.push(Coedge {
        edge: seam,
        fwd: up,
        pc: line((u1, 0.0), (0.0, 1.0)),
    });
    out.push(Coedge {
        edge: pole,
        fwd: false,
        pc: line((0.0, v_p), (1.0, 0.0)),
    });
    out.push(Coedge {
        edge: seam,
        fwd: !up,
        pc: line((u0, 0.0), (0.0, 1.0)),
    });
    out
}

/// The spherical cap of height |h| on the circle of radius `a` about `cc` (up along `n`, or
/// down for h < 0): the sphere of radius (a² + h²)/2|h| through the circle.
fn sphere_cap(b: &mut Body, lp: &[Coedge], cc: P3, a: f64, n: V3, h: f64) -> Result<Built> {
    let up = h > 0.0;
    let hh = h.abs();
    let r = (a * a + hh * hh) / (2.0 * hh);
    // The centre, |h| − r from the face toward the apex; the rim's latitude.
    let side = if up { 1.0 } else { -1.0 };
    let o = cc + n * (side * (hh - r));
    let lat = ((r - hh) / r).clamp(-1.0, 1.0).asin();
    let (v_b, v_p) = if up {
        (lat, std::f64::consts::FRAC_PI_2)
    } else {
        (-lat, -std::f64::consts::FRAC_PI_2)
    };
    let start = b.verts[b.co_start(&lp[0])].p;
    let fr = Frame::from_xz(o, start - cc, n);
    let s = Surface::Sphere { f: fr, r };
    let e = &b.edges[lp[0].edge];
    let pc = pcurve(
        &s,
        &e.curve,
        e.t[0],
        e.t[1],
        Some(P2::new(std::f64::consts::PI, v_b)),
    );
    let seam = Curve::Circle {
        c: o,
        x: fr.x,
        y: fr.z,
        r,
    };
    let apex = cc + n * h;
    let lp2 = polar_loop(
        b,
        lp,
        vec![pc],
        (0.0, std::f64::consts::TAU),
        v_b,
        v_p,
        seam,
        apex,
    );
    // Outward is the sphere's normal on a dome, toward its centre in an indent.
    Ok((
        s,
        up,
        lp2,
        ((0.0, std::f64::consts::TAU), (v_b.min(v_p), v_b.max(v_p))),
    ))
}

/// The radial dome: every boundary point b to the apex c + h n along c + (b − c) cos θ +
/// h n sin θ (the quarter ellipse as a rational quadratic in v).
fn radial(b: &mut Body, lp: &[Coedge], c: P3, n: V3, h: f64) -> Result<Built> {
    let (curve, ranges) = boundary(b, lp)?;
    // Every ray from c crosses the boundary once: it turns steadily about c.
    let (ua, ub) = curve.range();
    for i in 0..=2000 {
        let u = ua + (ub - ua) * i as f64 / 2000.0;
        let ds = curve.ders(u, 1);
        let p = P3::from(ds[0]);
        let turn = n.dot(&(p - c).cross(&ds[1]));
        if !(turn > 0.0) && ds[1].norm() > tol::ROUNDOFF {
            return Err(bad(
                "A dome on this face needs every point of its boundary in sight of its centre \
                 (a face that is no more than star-shaped about its centroid)",
            ));
        }
    }
    let w = std::f64::consts::FRAC_1_SQRT_2;
    let prof = [(1.0, 0.0, 1.0), (1.0, 1.0, w), (0.0, 1.0, 1.0)];
    let cps: Vec<Vec<H>> = curve
        .cps
        .iter()
        .map(|q| {
            let bp = dehom(q);
            prof.iter()
                .map(|&(al, be, wj)| hom(&(c + (bp - c) * al + n * (h * be)), q.w * wj))
                .collect()
        })
        .collect();
    let ns = NurbsSurface::new(
        curve.degree,
        2,
        curve.knots.clone(),
        vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        cps,
    )?;
    let seam = Curve::nurbs(ns.iso_u_curve(0.0));
    let s = Surface::Nurbs(Arc::new(ns));
    let pcs = boundary_pcurves(b, &s, lp, &ranges, 0.0);
    let lp2 = polar_loop(b, lp, pcs, (0.0, 1.0), 0.0, 1.0, seam, c + n * h);
    // (Su × Sv is outward on a dome and an indent alike: up off the solid, or up into the
    // indent's hollow.)
    Ok((s, true, lp2, ((0.0, 1.0), (0.0, 1.0))))
}

/// A Bernstein polynomial in (s, t) on [0, 1]²: its degrees and coefficients `c[i][j]`.
struct Bern {
    m: usize,
    n: usize,
    c: Vec<Vec<f64>>,
}

fn binom(n: usize, k: usize) -> f64 {
    (0..k).fold(1.0, |acc, i| acc * (n - i) as f64 / (i + 1) as f64)
}

impl Bern {
    /// The affine a + b s + c t, of degree (1, 1).
    fn affine(a: f64, b: f64, c: f64) -> Self {
        Bern {
            m: 1,
            n: 1,
            c: vec![vec![a, a + c], vec![a + b, a + b + c]],
        }
    }

    fn times(&self, o: &Bern) -> Bern {
        let (m, n) = (self.m + o.m, self.n + o.n);
        let mut c = vec![vec![0.0; n + 1]; m + 1];
        for i in 0..=self.m {
            for j in 0..=self.n {
                for k in 0..=o.m {
                    for l in 0..=o.n {
                        c[i + k][j + l] +=
                            self.c[i][j] * o.c[k][l] * binom(self.m, i) * binom(o.m, k)
                                / binom(m, i + k)
                                * binom(self.n, j)
                                * binom(o.n, l)
                                / binom(n, j + l);
                    }
                }
            }
        }
        Bern { m, n, c }
    }
}

/// The continuous dome on a convex polygon: height h · Π dᵢ / max Π dᵢ over the face.
fn polygon(b: &Body, lp: &[Coedge], n: V3, h: f64) -> Result<Built> {
    let only_lines = "A continuous dome goes on a convex polygon (a face of straight edges)";
    if lp
        .iter()
        .any(|c| !matches!(b.edges[c.edge].curve, Curve::Line { .. }))
    {
        return Err(bad(only_lines));
    }
    let o = b.verts[b.co_start(&lp[0])].p;
    let e0 = &b.edges[lp[0].edge];
    let dir0 = e0.curve.tangent(e0.t[0]) * if lp[0].fwd { 1.0 } else { -1.0 };
    let fr = Frame::from_xz(o, dir0, n);
    let at = |p: &P3| P2::new((p - o).dot(&fr.x), (p - o).dot(&fr.y));
    // The corners in order, collinear sides merged into one.
    let pts: Vec<P2> = lp.iter().map(|c| at(&b.verts[b.co_start(c)].p)).collect();
    let k = pts.len();
    let mut corners: Vec<P2> = Vec::new();
    for i in 0..k {
        let (a, p, q) = (pts[(i + k - 1) % k], pts[i], pts[(i + 1) % k]);
        let (u, v) = (p - a, q - p);
        let cross = u.x * v.y - u.y * v.x;
        if cross < -tol::REL * u.norm() * v.norm() {
            return Err(bad(only_lines));
        }
        if cross > tol::REL * u.norm() * v.norm() {
            corners.push(p);
        }
    }
    if corners.len() < 3 {
        return Err(bad(only_lines));
    }
    if corners.len() > MAX_SIDES {
        return Err(bad("A continuous dome takes a polygon of at most 16 sides"));
    }
    let m = corners.len();
    // Each side's inward unit normal and offset: dᵢ(p) = nᵢ·(p − cᵢ).
    let sides: Vec<(V2, P2)> = (0..m)
        .map(|i| {
            let d = (corners[(i + 1) % m] - corners[i]).normalize();
            (V2::new(-d.y, d.x), corners[i])
        })
        .collect();
    let dist = |p: &P2| -> Vec<f64> { sides.iter().map(|(nn, c)| nn.dot(&(p - c))).collect() };
    // The analytic centre (the greatest product): Newton on Σ log dᵢ from the corners' mean.
    let mut p = P2::from(corners.iter().map(|c| c.coords).sum::<V2>() / m as f64);
    for _ in 0..60 {
        let d = dist(&p);
        let mut g = V2::zeros();
        let mut hm = nalgebra::Matrix2::<f64>::zeros();
        for ((nn, _), di) in sides.iter().zip(&d) {
            g += nn / *di;
            hm -= nn * nn.transpose() / (di * di);
        }
        let Some(inv) = hm.try_inverse() else { break };
        let mut step = -(inv * g);
        // Kept inside: halved until every distance stays positive.
        while dist(&(p + step)).iter().any(|x| *x <= 0.0) {
            step *= 0.5;
        }
        p += step;
        if step.norm() < 1e-15 * (1.0 + p.coords.norm()) {
            break;
        }
    }
    let top: f64 = dist(&p).iter().product();
    // The face's box, and the product in Bernstein form over it.
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for c in &corners {
        x0 = x0.min(c.x);
        x1 = x1.max(c.x);
        y0 = y0.min(c.y);
        y1 = y1.max(c.y);
    }
    let (wx, wy) = (x1 - x0, y1 - y0);
    let mut prod = Bern {
        m: 0,
        n: 0,
        c: vec![vec![1.0]],
    };
    for (nn, c) in &sides {
        // dᵢ at (x0 + wx s, y0 + wy t).
        let a = nn.x * (x0 - c.x) + nn.y * (y0 - c.y);
        prod = prod.times(&Bern::affine(a, nn.x * wx, nn.y * wy));
    }
    let scale = h / top;
    let cps: Vec<Vec<H>> = (0..=m)
        .map(|i| {
            (0..=m)
                .map(|j| {
                    let q = o
                        + fr.x * (x0 + wx * i as f64 / m as f64)
                        + fr.y * (y0 + wy * j as f64 / m as f64)
                        + n * (scale * prod.c[i][j]);
                    hom(&q, 1.0)
                })
                .collect()
        })
        .collect();
    let knots: Vec<f64> = [vec![0.0; m + 1], vec![1.0; m + 1]].concat();
    let ns = NurbsSurface::new(m, m, knots.clone(), knots, cps)?;
    let s = Surface::Nurbs(Arc::new(ns));
    // Exact p-curves: the plane's coordinates scaled into the box.
    let lp2 = lp
        .iter()
        .map(|c| {
            let e = &b.edges[c.edge];
            let Curve::Line { o: lo, d } = &e.curve else {
                unreachable!("lines only")
            };
            let q = at(lo);
            Coedge {
                edge: c.edge,
                fwd: c.fwd,
                pc: Curve::Line {
                    o: P3::new((q.x - x0) / wx, (q.y - y0) / wy, 0.0),
                    d: V3::new(d.dot(&fr.x) / wx, d.dot(&fr.y) / wy, 0.0),
                },
            }
        })
        .collect();
    Ok((s, true, lp2, ((0.0, 1.0), (0.0, 1.0))))
}

/// Refuses a dome that runs into the rest of the solid: over sample points of the face, the
/// solid as it was must leave room for it, |z| along the normal from the face (up for a dome,
/// down for an indent), before its next face.
fn keeps_clear(
    before: &Body,
    fi: usize,
    dome: &Surface,
    ((u0, u1), (v0, v1)): ((f64, f64), (f64, f64)),
    n: &V3,
    h: f64,
) -> Result<()> {
    let polys: Vec<Vec<Vec<P2>>> = before
        .faces
        .iter()
        .map(|f| face_polygons(before, f))
        .collect();
    let size = before.bbox().diagonal().max(tol::ROUNDOFF);
    let flat = &before.faces[fi].surf;
    let Surface::Plane { f: pf } = flat else {
        return Ok(());
    };
    let plane = pf.o;
    let dir = if h > 0.0 { *n } else { -*n };
    for i in 0..=12 {
        for j in 1..12 {
            let (u, v) = (
                u0 + (u1 - u0) * i as f64 / 12.0,
                v0 + (v1 - v0) * j as f64 / 12.0,
            );
            let p = dome.eval(u, v);
            let z = (p - plane).dot(n);
            if z.abs() <= 1e-6 * size {
                continue;
            }
            let foot = p - n * z;
            // (A point of the polygon's patch outside the face isn't the dome's.)
            let uv = P2::new((foot - pf.o).dot(&pf.x), (foot - pf.o).dot(&pf.y));
            if !matches!(in_face(&polys[fi], flat, uv, 1e-9 * size), InFace::Inside) {
                continue;
            }
            let room = ray_hits(before, &polys, &foot, &dir)
                .into_iter()
                .filter(|(t, f, _)| *f != fi && *t > 1e-9 * size)
                .map(|(t, _, _)| t)
                .fold(f64::INFINITY, f64::min);
            if room < z.abs() - 1e-6 * size {
                return Err(bad(if h > 0.0 {
                    "The dome runs into the part; reduce its height"
                } else {
                    "The indent breaks through the part; reduce its height"
                }));
            }
        }
    }
    Ok(())
}
