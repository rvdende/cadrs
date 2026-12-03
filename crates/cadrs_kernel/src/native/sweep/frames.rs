//! Sweeps along general path curves (B-splines, ellipses, arcs the profile isn't square to,
//! curves out of a plane) with sampled frames: the profile is carried along the segment by
//! rotation-minimizing frames (double reflection; or no rotation, or a locked direction), each
//! profile piece is placed at sections along the segment and the sections are skinned (cubic
//! interpolation of the homogeneous poles, so conics stay exact in each section). The rails
//! (the paths of the profile's corners) are interpolated with the same parameters and degree,
//! so they are exactly the side surfaces' boundary iso-curves. The generic sweep builder
//! assembles the faces and caps.

use super::path::Seg;
use super::{Frames, SideGeo, SweepKind};
use crate::native::build::Built;
use crate::native::curve::Curve;
use crate::native::math::*;
use crate::native::nurbs::{H, NurbsCurve, NurbsSurface};
use crate::native::profile::{MergedFace, Piece};
use crate::native::surface::Surface;
use crate::native::tol;
use crate::*;
use std::sync::Arc;

/// Rotation-minimizing steps per segment (the frames between them are interpolated).
const FINE: usize = 256;

/// The most sections a run is skinned through.
const MAX_SECTIONS: usize = 1024;

/// How far (mm, per mm of the profile's reach from the path, plus one) the skinned sections may
/// stray from the true sweep between them: the gap a loop may have ([`crate::native::tol::LOOP_GAP`]).
const SECTION_TOL: f64 = crate::native::tol::LOOP_GAP;

/// The most a path's curvature may vary along it (max / min) for the profile to follow its
/// principal normal (Frenet frames, for threads); else frames are rotation-minimizing.
const FRENET_SPREAD: f64 = 2.0;

/// A sweep along a run of path segments meeting tangentially; s ∈ [0, 1] runs along them by
/// length.
pub struct PathSweep {
    plane: Plane,
    segs: Vec<Seg>,
    /// The segments' starts in s (and 1 at the end).
    cum: Vec<f64>,
    /// Each segment's length from its start at travel fractions i / [`ARC_STEPS`]: s runs along
    /// the path by length, so the sections' motion has no jump in speed where segments meet.
    arc: Vec<ArcTable>,
    /// The path point and frame rotation (relative to the start frame) at the fine steps.
    pts: Vec<P3>,
    rots: Vec<nalgebra::UnitQuaternion<f64>>,
    /// How the frame between the fine steps is found: exactly at s (a locked direction, or one
    /// more double-reflection step from the fine step before s), else by interpolating `rots`.
    exact: Option<ExactFrames>,
    /// The sections' parameters.
    v: Vec<f64>,
    deg: usize,
    /// How far the profile reaches from the path (for the section count).
    reach: f64,
    /// The helix the path follows (within its approximation), swept by its exact screw motion.
    helix: Option<Helix>,
    /// The helix's angle at the fine steps (unwrapped along the path).
    angles: Vec<f64>,
    /// A helix swept as its screw motion alone (no law): the helix's angles where the run
    /// starts and ends, s running evenly between them, and the sections' points given with
    /// their exact derivatives ([`hermite_quintic`]).
    screw: Option<(f64, f64)>,
    /// How the profile twists and scales along the path (in proportion to s).
    law: SweepLaw,
    /// Sections it passes through (a sweep through sections): where each is (s), and how the
    /// profile is scaled, turned and moved in its plane to be it there (`k`, turn, dx, dy, in
    /// the start plane's coordinates, applied before the path's motion), in order along the path;
    /// the profile blends between them. Empty: the profile as it is.
    blend: Vec<(f64, [f64; 4])>,
    /// An auxiliary spine the profile turns to face (FreeCAD's auxiliary pipe), else none.
    aux: Option<AuxSpine>,
}

/// An auxiliary spine: a second curve the profile turns to face as it goes, the profile's
/// frame holding the direction across the path toward the spine's matching point (at the same
/// fraction of its length, `curvilinear`, else where it crosses the plane square to the path).
#[derive(Debug, Clone)]
pub struct AuxSpine {
    segs: Vec<Seg>,
    cum: Vec<f64>,
    arc: Vec<ArcTable>,
    curvilinear: bool,
}

impl AuxSpine {
    /// The spine of connected `segs`, in the path's direction of travel (from the end nearer
    /// the path's start).
    pub fn new(mut segs: Vec<Seg>, path_start: P3, curvilinear: bool) -> Self {
        let (a, b) = (segs[0].start(), segs[segs.len() - 1].end());
        if (b - path_start).norm() < (a - path_start).norm() {
            segs.reverse();
            for g in &mut segs {
                g.rev = !g.rev;
            }
        }
        let arc: Vec<ArcTable> = segs.iter().map(ArcTable::new).collect();
        let total: f64 = arc.iter().map(ArcTable::total).sum();
        let mut at = 0.0;
        let mut cum: Vec<f64> = std::iter::once(0.0)
            .chain(arc.iter().map(|t| {
                at += t.total() / total;
                at
            }))
            .collect();
        if let Some(end) = cum.last_mut() {
            *end = 1.0;
        }
        Self {
            segs,
            cum,
            arc,
            curvilinear,
        }
    }

    /// Its point at fraction `u` of its length.
    fn point(&self, u: f64) -> P3 {
        let u = u.clamp(0.0, 1.0);
        let k = self
            .cum
            .partition_point(|c| *c <= u)
            .saturating_sub(1)
            .min(self.segs.len() - 1);
        let (a, b) = (self.cum[k], self.cum[k + 1]);
        let f = if b > a {
            ((u - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let f = self.arc[k].frac_at(f * self.arc[k].total());
        self.segs[k].c.point(travel_t(&self.segs[k], f))
    }

    /// The direction across the path (at `p`, along `t`, fraction `s` of it) toward the spine.
    fn toward(&self, p: &P3, t: &V3, s: f64) -> Option<V3> {
        let a = if self.curvilinear {
            self.point(s)
        } else {
            // Where the spine crosses the plane through p square to t: the crossing nearest p.
            let g = |u: f64| (self.point(u) - p).dot(t);
            let n = 128;
            let mut best: Option<(f64, f64)> = None;
            for i in 0..n {
                let (mut lo, mut hi) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
                let (glo, ghi) = (g(lo), g(hi));
                if glo * ghi > 0.0 {
                    continue;
                }
                let mut gl = glo;
                for _ in 0..60 {
                    let m = 0.5 * (lo + hi);
                    let gm = g(m);
                    if gm * gl <= 0.0 {
                        hi = m;
                    } else {
                        (lo, gl) = (m, gm);
                    }
                }
                let u = 0.5 * (lo + hi);
                let d = (self.point(u) - p).norm();
                if best.is_none_or(|(_, bd)| d < bd) {
                    best = Some((u, d));
                }
            }
            // (none: the spine's end nearest the plane)
            let u = best.map_or_else(
                || {
                    if g(0.0).abs() <= g(1.0).abs() {
                        0.0
                    } else {
                        1.0
                    }
                },
                |(u, _)| u,
            );
            self.point(u)
        };
        let r = (a - p) - t * (a - p).dot(t);
        (r.norm() > tol::TINY).then_some(r)
    }
}

/// A section of a sweep through sections: its faces, in its plane's coordinates.
pub type SweepSection = (Vec<MergedFace>, Plane);

/// Frames found exactly at any s, so the profile's motion is smooth between the fine steps (a
/// rotation interpolated between them turns at a rate that jumps at each step: the rails then
/// have kinks no cubic through sections finer than the steps follows).
struct ExactFrames {
    /// The locked direction, or None for rotation-minimizing frames.
    lock: Option<V3>,
    /// The frames face the sweep's auxiliary spine.
    aux: bool,
    /// The frames hold the locked direction itself, turning only about it
    /// ([`SweepControl::LockBinormal`]).
    tilt: bool,
    /// The reference vectors and tangents at the fine steps (rotation-minimizing).
    refs: Vec<V3>,
    tans: Vec<V3>,
    /// The start frame's inverse.
    start: nalgebra::Rotation3<f64>,
}

impl ExactFrames {
    /// The frame at s (point `p` of the path there, after fine step `i`) relative to the start's.
    fn frame(
        &self,
        sweep: &PathSweep,
        i: usize,
        p: &P3,
        s: f64,
    ) -> Option<nalgebra::Rotation3<f64>> {
        let t = sweep.dir(s);
        if self.aux {
            let a = sweep.aux.as_ref()?;
            let r = a.toward(p, &t, s)?;
            return Some(frame_of(&t, &r) * self.start);
        }
        if let (Some(d), true) = (self.lock, self.tilt) {
            let across = t - d * d.dot(&t);
            return (across.norm() > tol::ANGULAR).then(|| frame_of(&across, &d) * self.start);
        }
        let r = match self.lock {
            Some(d) => d - t * d.dot(&t),
            // One double-reflection step (Wang, Jüttler, Zheng & Liu 2008, Table 1) from the fine
            // step before s: it reaches the next step's frame exactly at it, and for a planar path
            // it is exact everywhere.
            None => {
                let (r0, t0) = (self.refs[i], self.tans[i]);
                let v1 = p - sweep.pts[i];
                let c1 = v1.norm_squared();
                if c1 < 1e-24 {
                    r0
                } else {
                    let rl = r0 - v1 * (2.0 / c1) * v1.dot(&r0);
                    let tl = t0 - v1 * (2.0 / c1) * v1.dot(&t0);
                    let v2 = t - tl;
                    let c2 = v2.norm_squared();
                    if c2 < 1e-24 {
                        rl
                    } else {
                        rl - v2 * (2.0 / c2) * v2.dot(&rl)
                    }
                }
            }
        };
        (r.norm() > tol::ANGULAR).then(|| frame_of(&t, &r) * self.start)
    }
}

/// A helix: axis through `o` along unit `a`, radius `r`, rising `c` per radian, `e1`/`e2`
/// square to `a`; angle `th0` where the path starts.
#[derive(Debug, Clone, Copy)]
pub struct Helix {
    o: P3,
    a: V3,
    e1: V3,
    e2: V3,
    r: f64,
    c: f64,
    th0: f64,
    /// A spiral on a cone: how much its radius grows per radian, `r` its radius at the angle
    /// `tr` (a helix: nothing, and `r` everywhere).
    k: f64,
    tr: f64,
}

impl Helix {
    /// The helix about the axis through `o` along the unit `a`, of radius `r` from it, its point
    /// at angle θ (from `e1` toward `e2`, square to `a` and each other) rising `c` θ along `a`,
    /// starting at θ = `th0`.
    pub fn new(o: P3, a: V3, e1: V3, e2: V3, r: f64, c: f64, th0: f64) -> Self {
        Helix {
            o,
            a,
            e1,
            e2,
            r,
            c,
            th0,
            k: 0.0,
            tr: 0.0,
        }
    }

    /// The helix or spiral `h` describes.
    pub fn of(h: &crate::Helix) -> Self {
        let a = h.axis.dir.into_inner();
        let e1 = (h.x.into_inner() - a * h.x.dot(&a)).normalize();
        let turn = TAU * h.turns;
        let c = h.height / turn;
        Helix {
            // (Its height is nothing at the angle it starts at.)
            o: h.axis.origin - a * (c * h.start_angle),
            a,
            e1,
            e2: a.cross(&e1),
            r: h.r0,
            c,
            th0: h.start_angle,
            k: (h.r1 - h.r0) / turn,
            tr: h.start_angle,
        }
    }

    /// The unit direction out from the axis at the angle `th`.
    fn out(&self, th: f64) -> V3 {
        self.e1 * th.cos() + self.e2 * th.sin()
    }
    /// The radius at the angle `th`.
    fn radius(&self, th: f64) -> f64 {
        self.r + self.k * (th - self.tr)
    }
    fn point(&self, th: f64) -> P3 {
        self.o + self.out(th) * self.radius(th) + self.a * (self.c * th)
    }
    fn tangent(&self, th: f64) -> V3 {
        ((-self.e1 * th.sin() + self.e2 * th.cos()) * self.radius(th)
            + self.out(th) * self.k
            + self.a * self.c)
            .normalize()
    }
    /// The angle of a point near the helix, unwrapped next to `near`.
    fn angle(&self, p: &P3, near: f64) -> f64 {
        let w = p - self.o;
        let a = w.dot(&self.e2).atan2(w.dot(&self.e1));
        a + ((near - a) / TAU).round() * TAU
    }
    /// The angle of a point on the helix, its turn told by its height (when the helix rises).
    fn angle_of(&self, p: &P3, near: f64) -> f64 {
        let w = p - self.o;
        let a = w.dot(&self.e2).atan2(w.dot(&self.e1));
        let guess = if self.c.abs() > tol::DEGENERATE {
            w.dot(&self.a) / self.c
        } else {
            near
        };
        a + ((guess - a) / TAU).round() * TAU
    }
    /// The screw motion that turns the helix by `phi` along itself from the angle `th0` (a
    /// spiral's also moving out from the axis as its radius grows).
    fn screw(&self, phi: f64) -> Affine {
        let m = nalgebra::Rotation3::from_axis_angle(&nalgebra::Unit::new_normalize(self.a), phi)
            .into_inner();
        Affine {
            m,
            t: self.o.coords - m * self.o.coords
                + self.a * (self.c * phi)
                + self.out(self.th0 + phi) * (self.k * phi),
        }
    }
}

/// The conical spiral points lie on within `tol` (radius and height both linear in the angle
/// about an axis): its axis first guessed from the tangents (square to their differences), then
/// every parameter (the axis's direction and place, the radius at the start and its growth a
/// radian, the rise a radian) refined by Gauss–Newton over the points, and the result checked
/// at every point.
pub(crate) fn spiral_through(pts: &[P3], tans: &[V3], tol: f64) -> Option<crate::Helix> {
    use nalgebra::{DMatrix, DVector, SymmetricEigen};
    let n = pts.len();
    if n < 16 {
        return None;
    }
    let mean = tans.iter().sum::<V3>() / n as f64;
    let mut m = nalgebra::Matrix3::zeros();
    for t in tans {
        let d = t - mean;
        m += d * d.transpose();
    }
    let e = SymmetricEigen::new(m);
    let (imin, _) = e
        .eigenvalues
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))?;
    let mut a0 = e.eigenvectors.column(imin).into_owned().normalize();
    if mean.dot(&a0) < 0.0 {
        a0 = -a0;
    }
    let ex = gp_x(&a0);
    let ey = a0.cross(&ex);
    // The centre: the points' mean across the axis (whole turns balance about it).
    let c0 = pts.iter().map(|p| p.coords).sum::<V3>() / n as f64;
    let c0 = c0 - a0 * c0.dot(&a0);
    // Parameters: tilt of the axis (two), its point across it (two), r0, k, rise c, z0.
    let model = |q: &[f64]| -> Option<(V3, V3, V3, V3)> {
        let a = (a0 + ex * q[0] + ey * q[1]).normalize();
        let x = (ex - a * ex.dot(&a)).normalize();
        let y = a.cross(&x);
        let c = c0 + ex * q[2] + ey * q[3];
        Some((a, x, y, c))
    };
    let angles = |a: V3, x: V3, y: V3, c: V3| -> Vec<f64> {
        let mut out = Vec::with_capacity(n);
        let mut prev: Option<f64> = None;
        for p in pts {
            let w = p.coords - c;
            let mut t = w.dot(&y).atan2(w.dot(&x));
            if let Some(pv) = prev {
                t += ((pv - t) / std::f64::consts::TAU).round() * std::f64::consts::TAU;
            }
            out.push(t);
            prev = Some(t);
        }
        let _ = a;
        out
    };
    // Residuals at q: each point against the spiral at its own angle.
    let resid = |q: &[f64], th: &[f64]| -> Option<DVector<f64>> {
        let (a, x, y, c) = model(q)?;
        let mut r = DVector::zeros(3 * n);
        for (i, p) in pts.iter().enumerate() {
            let t = th[i] - th[0];
            let rho = q[4] + q[5] * t;
            let want = c + a * (q[7] + q[6] * t) + (x * th[i].cos() + y * th[i].sin()) * rho;
            let d = p.coords - want;
            r[3 * i] = d.x;
            r[3 * i + 1] = d.y;
            r[3 * i + 2] = d.z;
        }
        Some(r)
    };
    // A start: radius and height linear in the angle about the guessed axis.
    let (a, x, y, c) = model(&[0.0; 8])?;
    let th = angles(a, x, y, c);
    let span = th[n - 1] - th[0];
    if span.abs() < 1.0 {
        return None;
    }
    let rho0 = {
        let w = pts[0].coords - c;
        (w - a * w.dot(&a)).norm()
    };
    let rho1 = {
        let w = pts[n - 1].coords - c;
        (w - a * w.dot(&a)).norm()
    };
    let z0 = (pts[0].coords - c).dot(&a);
    let z1 = (pts[n - 1].coords - c).dot(&a);
    let mut q = vec![
        0.0,
        0.0,
        0.0,
        0.0,
        rho0,
        (rho1 - rho0) / span,
        (z1 - z0) / span,
        z0,
    ];
    for _ in 0..30 {
        let (a, x, y, c) = model(&q)?;
        let th = angles(a, x, y, c);
        let r = resid(&q, &th)?;
        let mut jac = DMatrix::zeros(3 * n, 8);
        for j in 0..8 {
            let h = 1e-7 * (1.0 + q[j].abs());
            let mut qp = q.clone();
            qp[j] += h;
            let rp = resid(&qp, &th)?;
            jac.set_column(j, &((rp - &r) / h));
        }
        let step = (jac.transpose() * &jac)
            .lu()
            .solve(&(-(jac.transpose() * &r)))?;
        for j in 0..8 {
            q[j] += step[j];
        }
        if step.norm() < 1e-14 * (1.0 + q.iter().map(|v| v.abs()).fold(0.0, f64::max)) {
            break;
        }
    }
    let (a, x, y, c) = model(&q)?;
    let th = angles(a, x, y, c);
    let r = resid(&q, &th)?;
    if (0..n).any(|i| V3::new(r[3 * i], r[3 * i + 1], r[3 * i + 2]).norm() > tol) {
        return None;
    }
    let span = th[n - 1] - th[0];
    let rise = q[6] * span;
    if rise.abs() <= tol {
        return None;
    }
    let up = rise > 0.0;
    let dir = if up { a } else { -a };
    let start_out = x * th[0].cos() + y * th[0].sin();
    Some(crate::Helix {
        axis: crate::Axis {
            origin: P3::from(c + a * q[7]),
            dir: nalgebra::Unit::new_normalize(dir),
        },
        x: nalgebra::Unit::new_normalize(start_out),
        r0: q[4],
        r1: q[4] + q[5] * span,
        height: rise.abs(),
        turns: span / std::f64::consts::TAU * if up { 1.0 } else { -1.0 },
        start_angle: 0.0,
    })
}

/// A unit direction square to `n` (as OCCT's gp_Ax3 picks one: the spiral fit's first frame).
fn gp_x(n: &V3) -> V3 {
    let (a, b, c) = (n.x, n.y, n.z);
    let (aa, ba, ca) = (a.abs(), b.abs(), c.abs());
    let x = if ba <= aa && ba <= ca {
        if aa > ca {
            V3::new(-c, 0.0, a)
        } else {
            V3::new(c, 0.0, -a)
        }
    } else if aa <= ba && aa <= ca {
        if ba > ca {
            V3::new(0.0, -c, b)
        } else {
            V3::new(0.0, c, -b)
        }
    } else if aa > ba {
        V3::new(-b, a, 0.0)
    } else {
        V3::new(b, -a, 0.0)
    };
    x.normalize()
}

/// The helix or conical spiral points (with their unit tangents) lie on within `tol`, as the
/// public kind running from the first point to the last (its axis pointing the way it rises):
/// [`crate::Helix::through`]. None when they don't lie on one, or it doesn't rise.
pub(crate) fn helix_through(pts: &[P3], tans: &[V3], tol: f64) -> Option<crate::Helix> {
    let h = fit_helix(pts, tans, None, tol)?;
    let t0 = h.angle_of(&pts[0], h.th0);
    let mut t1 = t0;
    for p in &pts[1..] {
        t1 = h.angle(p, t1);
    }
    let rise = h.c * (t1 - t0);
    if rise.abs() <= tol || (t1 - t0).abs() < 1e-3 {
        return None;
    }
    // Every point on it, the fit's tolerance kept to.
    if pts.iter().any(|p| {
        let t = h.angle_of(p, 0.5 * (t0 + t1));
        (h.point(t) - p).norm() > tol
    }) {
        return None;
    }
    let up = rise > 0.0;
    let dir = if up { h.a } else { -h.a };
    Some(crate::Helix {
        axis: crate::Axis {
            origin: h.o + h.a * (h.c * t0),
            dir: nalgebra::Unit::new_normalize(dir),
        },
        x: nalgebra::Unit::new_normalize(h.out(t0)),
        r0: h.radius(t0),
        r1: h.radius(t1),
        height: rise.abs(),
        turns: (t1 - t0) / TAU * if up { 1.0 } else { -1.0 },
        start_angle: 0.0,
    })
}

/// The helix a chain of path segments follows (within its approximation), if any.
pub fn fit_helix_segs(segs: &[Seg]) -> Option<Helix> {
    let mut pts = Vec::new();
    let mut tans = Vec::new();
    for g in segs {
        for i in 0..64 {
            let f = i as f64 / 64.0;
            pts.push(g.c.point(travel_t(g, f)));
            tans.push(g.dir(f));
        }
    }
    let last = segs.last()?;
    pts.push(last.end());
    tans.push(last.dir(1.0));
    let size = pts.iter().map(|p| (p - pts[0]).norm()).fold(0.0, f64::max);
    // The segments' ends: a Bézier approximation of a helix passes through it there and strays
    // between (a rational arc's height isn't linear in its angle), so its rise is fitted there.
    let nodes: Vec<usize> = (0..=segs.len()).map(|k| k * 64).collect();
    let h = fit_helix(&pts, &tans, Some(&nodes), 1e-4 * (1.0 + size));
    if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
        eprintln!("helix fit over {} segments: {h:?}", segs.len());
    }
    h
}

/// The eigenvalues of a symmetric 3 × 3 matrix, least first, in closed form (Smith's: the
/// matrix shifted by its mean eigenvalue and scaled, whose determinant gives the angle).
fn symmetric_eigenvalues(m: &nalgebra::Matrix3<f64>) -> [f64; 3] {
    let p1 = m[(0, 1)].powi(2) + m[(0, 2)].powi(2) + m[(1, 2)].powi(2);
    let q = m.trace() / 3.0;
    let p2 = (m[(0, 0)] - q).powi(2) + (m[(1, 1)] - q).powi(2) + (m[(2, 2)] - q).powi(2) + 2.0 * p1;
    if !(p2 > 0.0) {
        return [q; 3];
    }
    let p = (p2 / 6.0).sqrt();
    let b = (m - nalgebra::Matrix3::identity() * q) / p;
    let r = (b.determinant() / 2.0).clamp(-1.0, 1.0);
    let phi = r.acos() / 3.0;
    let hi = q + 2.0 * p * phi.cos();
    let lo = q + 2.0 * p * (phi + 2.0 * PI / 3.0).cos();
    [lo, 3.0 * q - hi - lo, hi]
}

/// The helix through points of a path (with their travel fractions), when they all lie on one
/// within `tol` (an approximated helix: Bézier pieces through points of it). Its rise is fitted
/// to the points `nodes` names, where the approximation meets the helix, else to them all.
fn fit_helix(pts: &[P3], tans: &[V3], nodes: Option<&[usize]>, tol: f64) -> Option<Helix> {
    let n = pts.len();
    if n < 8 {
        return None;
    }
    // Each point weighs the stretch of path about it (half at the two ends, as the trapezoid
    // rule weighs them): a run of whole turns, sampled with both ends, otherwise counts its first
    // angle twice and tilts the axis it finds (10⁻⁵ over a turn, 10⁻⁴ of radius at its top).
    let w = |i: usize| if i == 0 || i + 1 == n { 0.5 } else { 1.0 };
    let total: f64 = (0..n).map(w).sum();
    // The axis: the tangents make one angle with it, so it is square to their differences.
    let mean = tans
        .iter()
        .enumerate()
        .fold(V3::zeros(), |acc, (i, t)| acc + t * w(i))
        / total;
    let mut m = nalgebra::Matrix3::zeros();
    for (i, t) in tans.iter().enumerate() {
        let d = t - mean;
        m += d * d.transpose() * w(i);
    }
    // Its eigenvalues in closed form (not an iteration, whose result moved with the build: an
    // axis 10⁻⁸ of a turn off one build, and a helix missed the next), and the axis the
    // eigenvector of the least: M − λI has rank 2, and its null vector is the largest cross
    // product of two of its rows, polished by a step of inverse iteration.
    let eigen = symmetric_eigenvalues(&m);
    let lam = eigen[0];
    let shifted = m - nalgebra::Matrix3::identity() * lam;
    let rows = [
        shifted.row(0).transpose(),
        shifted.row(1).transpose(),
        shifted.row(2).transpose(),
    ];
    let null = [
        rows[0].cross(&rows[1]),
        rows[1].cross(&rows[2]),
        rows[2].cross(&rows[0]),
    ]
    .into_iter()
    .max_by(|x, y| x.norm_squared().total_cmp(&y.norm_squared()))
    .unwrap();
    let mut a = null.try_normalize(tol::TINY).map(|n| {
        // (Shifted a hair off λ, so the solve is regular; the null direction dominates.)
        let off = (m - nalgebra::Matrix3::identity() * (lam - 1e-9 * (1.0 + m.norm())))
            .lu()
            .solve(&n);
        off.and_then(|x| x.try_normalize(tol::TINY)).unwrap_or(n)
    })?;
    // The tangents must turn round it (not a straight line or a plane curve's single direction).
    if eigen
        .iter()
        .filter(|e| **e > tol::REL_POINT * n as f64)
        .count()
        < 2
    {
        return None;
    }
    if mean.dot(&a) < 0.0 {
        a = -a;
    }
    // The circle of the points projected square to the axis.
    let fr = Frame::from_z(P3::origin(), a);
    let mut mm = nalgebra::Matrix3::zeros();
    let mut rhs = V3::zeros();
    for (i, p) in pts.iter().enumerate() {
        let (x, y) = (p.coords.dot(&fr.x), p.coords.dot(&fr.y));
        let row = V3::new(x, y, 1.0);
        mm += row * row.transpose() * w(i);
        rhs += row * (x * x + y * y) * w(i);
    }
    let sol = mm.lu().solve(&rhs)?;
    let (cx, cy) = (sol.x / 2.0, sol.y / 2.0);
    let r = (sol.z + cx * cx + cy * cy).sqrt();
    if !(r.is_finite() && r > tol::ROUNDOFF) {
        return None;
    }
    let o0 = P3::from(fr.x * cx + fr.y * cy);
    let h0 = Helix {
        o: o0,
        a,
        e1: fr.x,
        e2: fr.y,
        r,
        k: 0.0,
        tr: 0.0,
        c: 0.0,
        th0: 0.0,
    };
    // Angles (unwrapped) and heights: z = c θ + z0 by least squares.
    let mut ths = Vec::with_capacity(n);
    let mut prev = h0.angle(&pts[0], 0.0);
    for p in pts {
        prev = h0.angle(p, prev);
        ths.push(prev);
    }
    let zs: Vec<f64> = pts.iter().map(|p| (p - o0).dot(&a)).collect();
    let fit: Vec<(usize, f64)> = match nodes {
        Some(k) if k.len() >= 2 && k.iter().all(|&i| i < n) => {
            k.iter().map(|&i| (i, 1.0)).collect()
        }
        _ => (0..n).map(|i| (i, w(i))).collect(),
    };
    let wsum: f64 = fit.iter().map(|f| f.1).sum();
    let (st, sz) = (
        fit.iter().map(|&(i, wi)| ths[i] * wi).sum::<f64>() / wsum,
        fit.iter().map(|&(i, wi)| zs[i] * wi).sum::<f64>() / wsum,
    );
    let (mut num, mut den) = (0.0, 0.0);
    for &(i, wi) in &fit {
        let (t, z) = (ths[i], zs[i]);
        num += (t - st) * (z - sz) * wi;
        den += (t - st) * (t - st) * wi;
    }
    if den < tol::DEGENERATE {
        return None;
    }
    let c = num / den;
    let z0 = sz - c * st;
    let o = o0 + a * z0;
    let h = Helix {
        o,
        a,
        e1: fr.x,
        e2: fr.y,
        r,
        k: 0.0,
        tr: 0.0,
        c,
        th0: ths[0],
    };
    for (p, t) in pts.iter().zip(&ths) {
        if (h.point(*t) - p).norm() > tol {
            return None;
        }
    }
    Some(h)
}

fn frame_of(t: &V3, r: &V3) -> nalgebra::Rotation3<f64> {
    let t = t.normalize();
    let r = (r - t * r.dot(&t)).normalize();
    nalgebra::Rotation3::from_matrix_unchecked(nalgebra::Matrix3::from_columns(&[
        t,
        r,
        t.cross(&r),
    ]))
}

/// Any unit vector square to `t`.
fn square_to(t: &V3) -> V3 {
    let a = if t.x.abs() < 0.9 { V3::x() } else { V3::y() };
    t.cross(&a).normalize()
}

impl PathSweep {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plane: Plane,
        segs: &[Seg],
        frames: Frames,
        reach: f64,
        helix: Option<Helix>,
        law: SweepLaw,
        blend: Vec<(f64, [f64; 4])>,
        aux: Option<AuxSpine>,
    ) -> Result<Self> {
        let control = frames.control();
        let any_spread = frames == Frames::Frenet;
        let arc: Vec<ArcTable> = segs.iter().map(ArcTable::new).collect();
        let lens: Vec<f64> = arc.iter().map(ArcTable::total).collect();
        let total: f64 = lens.iter().sum();
        let mut at = 0.0;
        let mut cum: Vec<f64> = std::iter::once(0.0)
            .chain(lens.iter().map(|l| {
                at += l / total;
                at
            }))
            .collect();
        if let Some(end) = cum.last_mut() {
            *end = 1.0;
        }
        let fine = FINE * segs.len();
        let mut me = Self {
            plane,
            segs: segs.to_vec(),
            cum,
            arc,
            pts: vec![],
            rots: vec![],
            exact: None,
            v: vec![],
            deg: 3,
            reach,
            helix: None,
            angles: vec![],
            screw: None,
            law,
            blend,
            aux,
        };
        let pts: Vec<P3> = (0..=fine).map(|i| me.at(i as f64 / fine as f64)).collect();
        let tans: Vec<V3> = (0..=fine).map(|i| me.dir(i as f64 / fine as f64)).collect();
        if tans.iter().any(|t| !t.iter().all(|x| x.is_finite())) {
            return Err(KernelError::InvalidParameter(
                "The sweep path has a point with no direction".into(),
            ));
        }
        let mut frames: Vec<nalgebra::Rotation3<f64>> = Vec::with_capacity(fine + 1);
        // A helix (within its Bézier approximation): the exact screw motion, of the helix the
        // caller fitted to the whole chain (so neighbouring pieces share it), else this run's.
        // (A path given as a helix: that one, whatever a fit of the path would say.)
        let helix = match control {
            SweepControl::Helix(h) => Some(Helix::of(&h)),
            _ => helix,
        };
        if matches!(control, SweepControl::None | SweepControl::Helix(_)) {
            me.helix = match helix {
                Some(h) => {
                    let th0 = h.angle_of(&pts[0], h.th0);
                    if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
                        let end = &pts[fine];
                        eprintln!(
                            "run of {} segments: th0 {th0} (end angle {}), start {:?}",
                            segs.len(),
                            h.angle_of(end, th0),
                            pts[0]
                        );
                    }
                    Some(Helix { th0, ..h })
                }
                None => {
                    let size = pts.iter().map(|p| (p - pts[0]).norm()).fold(0.0, f64::max);
                    fit_helix(&pts, &tans, None, 1e-4 * (1.0 + size))
                }
            };
        }
        if let Some(h) = me.helix {
            let mut th = h.th0;
            me.angles = (0..=fine)
                .map(|i| {
                    th = h.angle(&me.path_at(i as f64 / fine as f64), th);
                    th
                })
                .collect();
        }
        if me.helix.is_some()
            && me.plain()
            && std::env::var_os("CADRS_SWEEP_SCREW").is_none_or(|v| v != "0")
        {
            me.screw = Some((me.angles[0], me.angles[fine]));
        }
        let (pts, tans) = match me.helix {
            Some(_) => {
                let p: Vec<P3> = (0..=fine).map(|i| me.at(i as f64 / fine as f64)).collect();
                let t: Vec<V3> = (0..=fine).map(|i| me.dir(i as f64 / fine as f64)).collect();
                (p, t)
            }
            None => (pts, tans),
        };
        if let Some(a) = me.aux.clone() {
            me.exact = Some(ExactFrames {
                lock: None,
                tilt: false,
                aux: true,
                refs: Vec::new(),
                tans: Vec::new(),
                start: nalgebra::Rotation3::identity(),
            });
            for (i, (p, t)) in pts.iter().zip(&tans).enumerate() {
                let r = a.toward(p, t, i as f64 / fine as f64).ok_or_else(|| {
                    KernelError::InvalidParameter(
                        "The sweep's auxiliary spine meets its path".into(),
                    )
                })?;
                frames.push(frame_of(t, &r));
            }
        } else {
            match (control, me.helix) {
                (SweepControl::Helix(_), None) => {
                    return Err(KernelError::InvalidParameter(
                        "The sweep's helix has no turn".into(),
                    ));
                }
                (SweepControl::None | SweepControl::Helix(_), Some(h)) => {
                    let mut prev = h.th0;
                    for p in &pts {
                        prev = h.angle(p, prev);
                        frames.push(nalgebra::Rotation3::from_axis_angle(
                            &nalgebra::Unit::new_normalize(h.a),
                            prev - h.th0,
                        ));
                    }
                }
                (SweepControl::KeepOrientation, _) => {}
                (SweepControl::LockBinormal(d), _) => {
                    let d = d.into_inner();
                    me.exact = Some(ExactFrames {
                        lock: Some(d),
                        tilt: true,
                        aux: false,
                        refs: Vec::new(),
                        tans: Vec::new(),
                        start: nalgebra::Rotation3::identity(),
                    });
                    for t in &tans {
                        let across = t - d * d.dot(t);
                        if across.norm() < tol::ANGULAR {
                            return Err(KernelError::InvalidParameter(
                                "The sweep path runs along the locked direction".into(),
                            ));
                        }
                        frames.push(frame_of(&across, &d));
                    }
                }
                (SweepControl::LockDirection(d), _) => {
                    me.exact = Some(ExactFrames {
                        lock: Some(d.into_inner()),
                        tilt: false,
                        aux: false,
                        refs: Vec::new(),
                        tans: Vec::new(),
                        start: nalgebra::Rotation3::identity(),
                    });
                    for t in &tans {
                        let r = d.into_inner() - t * d.dot(t);
                        if r.norm() < tol::ANGULAR {
                            return Err(KernelError::InvalidParameter(
                                "The sweep path runs along the locked direction".into(),
                            ));
                        }
                        frames.push(frame_of(t, &r));
                    }
                }
                (SweepControl::None, None) => match me.frenet(&tans, any_spread) {
                    // A path that bends everywhere (a helix): its principal normal, so the profile
                    // keeps its place relative to the curve (a thread stays on its cylinder).
                    Some(normals) => {
                        for (t, n) in tans.iter().zip(normals) {
                            frames.push(frame_of(t, &n));
                        }
                    }
                    None => {
                        // Double reflection (Wang, Jüttler, Zheng & Liu 2008).
                        let mut r = square_to(&tans[0]);
                        frames.push(frame_of(&tans[0], &r));
                        for i in 0..fine {
                            let v1 = pts[i + 1] - pts[i];
                            let c1 = v1.norm_squared();
                            if c1 < 1e-24 {
                                frames.push(frame_of(&tans[i + 1], &r));
                                continue;
                            }
                            let rl = r - v1 * (2.0 / c1) * v1.dot(&r);
                            let tl = tans[i] - v1 * (2.0 / c1) * v1.dot(&tans[i]);
                            let v2 = tans[i + 1] - tl;
                            let c2 = v2.norm_squared();
                            r = if c2 < 1e-24 {
                                rl
                            } else {
                                rl - v2 * (2.0 / c2) * v2.dot(&rl)
                            };
                            frames.push(frame_of(&tans[i + 1], &r));
                        }
                        let refs = frames
                            .iter()
                            .map(|f| f.matrix().column(1).into_owned())
                            .collect();
                        me.exact = Some(ExactFrames {
                            lock: None,
                            tilt: false,
                            aux: false,
                            refs,
                            tans: tans.clone(),
                            start: nalgebra::Rotation3::identity(),
                        });
                    }
                },
            }
        }
        let rots: Vec<nalgebra::UnitQuaternion<f64>> = if frames.is_empty() {
            vec![nalgebra::UnitQuaternion::identity(); fine + 1]
        } else {
            let f0 = frames[0].inverse();
            if let Some(x) = me.exact.as_mut() {
                x.start = f0;
            }
            frames
                .iter()
                .map(|f| nalgebra::UnitQuaternion::from_rotation_matrix(&(f * f0)))
                .collect()
        };
        // A screw: sections evenly along it, as far apart as a quintic through each two's
        // points and first and second derivatives strays less than `SCREW_TOL` between them
        // (the rail of a point r from the axis strays r·h⁶/46080 over a turn of h).
        if let (Some((a, z)), Some(h)) = (me.screw, me.helix) {
            let far = h.radius(a).abs().max(h.radius(z).abs()) + me.profile_reach();
            let most = (46080.0 * SCREW_TOL * (1.0 + me.profile_reach()) / far.max(tol::TINY))
                .powf(1.0 / 6.0);
            let n = (((z - a).abs() / most).ceil() as usize).clamp(1, MAX_SECTIONS);
            me.v = (0..=n).map(|i| i as f64 / n as f64).collect();
            me.pts = pts;
            me.rots = rots;
            return Ok(me);
        }
        // Sections spaced by the local bend (research/algorithms/offsets_sweeps_import.md card 1):
        // cubic interpolation of a rail of curvature κ (the path's, grown by the profile's reach)
        // through sections h apart strays about h⁴κ³/384 from it, so a stretch of the path needs
        // ds·(κ³/384·tol)^¼ sections to hold `tol`, and at least one per π/24 it turns or twists.
        // The sections are spread by that density (cumulated over the fine steps), not evenly: one
        // tight bend on a long run no longer sets the spacing of all of it.
        let reach = me.profile_reach();
        let tol = SECTION_TOL * (1.0 + reach);
        let mut density = Vec::with_capacity(fine + 1);
        density.push(0.0);
        for i in 0..fine {
            let ds = (pts[i + 1] - pts[i]).norm();
            let bend = tans[i].angle(&tans[i + 1]);
            let by_err = if ds > tol::ROUNDOFF_FINE {
                let k = bend / ds;
                let k_rail = k * (1.0 + reach * k);
                if k_rail > tol::ROUNDOFF_FINE {
                    ds / (384.0 * tol / k_rail.powi(3)).powf(0.25)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            // (A law's twist turns the profile too, and its scale moves the profile's far
            // points as a turn of that many radians would.)
            let law_turn =
                (me.law.twist.abs() + (me.law.scale - 1.0).abs() + me.blend_spread()) / fine as f64;
            let by_turn = (rots[i].angle_to(&rots[i + 1]) + bend + law_turn) / (PI / 24.0);
            density.push(density[i] + by_err.max(by_turn));
        }
        // Eight sections on top, spread evenly, so no stretch goes without (a straight one between
        // bends would otherwise be one interval long beside short ones).
        let even = 8.0;
        let total = density[fine] + even;
        let n = total.ceil().clamp(8.0, MAX_SECTIONS as f64) as usize;
        let mut v = Vec::with_capacity(n + 1);
        v.push(0.0);
        let mut i = 0;
        for k in 1..n {
            let target = total * k as f64 / n as f64;
            let at = |j: usize| density[j] + even * j as f64 / fine as f64;
            while i + 1 < fine && at(i + 1) < target {
                i += 1;
            }
            let (a, b) = (at(i), at(i + 1));
            let f = if b > a {
                ((target - a) / (b - a)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            v.push((i as f64 + f) / fine as f64);
        }
        v.push(1.0);
        me.pts = pts;
        me.rots = rots;
        // The estimate assumes rails parametrized by length; a path whose speed varies along its
        // parameter (a B-spline's) bends them in s more. Check the rails of the profile's reach
        // midway between the sections and add a section in each interval that strays more than
        // `tol` until they hold (each halving cuts the cubic's error about 16 times, 4 where the
        // curvature jumps; a pass that cuts the worst less than 2 times is following frames that
        // aren't smooth, where more sections only cost, so the refinement stops there and keeps
        // the sections before it). Neighbouring intervals differ at most twofold: the
        // interpolating cubic overshoots in a long interval beside short ones.
        graded(&mut v);
        let mut errs = me.rail_errors(&v);
        loop {
            let worst = errs.iter().copied().fold(0.0, f64::max);
            if worst <= tol {
                break;
            }
            let mut more = Vec::with_capacity(2 * v.len());
            more.push(v[0]);
            for (w, e) in v.windows(2).zip(&errs) {
                if *e > tol {
                    more.push(0.5 * (w[0] + w[1]));
                }
                more.push(w[1]);
            }
            graded(&mut more);
            if more.len() > MAX_SECTIONS + 1 {
                break;
            }
            let e = me.rail_errors(&more);
            if e.iter().copied().fold(0.0, f64::max) > worst / 2.0 {
                break;
            }
            (v, errs) = (more, e);
        }
        me.v = v;
        Ok(me)
    }

    /// How far the cubic interpolation through sections at `v` strays from the true sweep midway
    /// between each two of them: the path point's rail, and the rails of points `reach` from it
    /// in the profile's plane along the path (how far the profile tilts off square to the
    /// path; a turn within its plane only twists the sampled frames, which are approximate
    /// anyway).
    fn rail_errors(&self, v: &[f64]) -> Vec<f64> {
        let (x, y) = (
            self.plane.x_dir.into_inner(),
            self.plane.y_dir().into_inner(),
        );
        let p0 = self.pts[0];
        let r = self.reach.max(tol::ROUNDOFF);
        let deg = self.deg.min(v.len() - 1);
        let mut worst = vec![0.0f64; v.len() - 1];
        for (k, q) in [p0, p0 + x * r, p0 - x * r, p0 + y * r, p0 - y * r]
            .into_iter()
            .enumerate()
        {
            let at: Vec<P3> = v.iter().map(|&s| self.motion(s).point(&q)).collect();
            let rail = NurbsCurve::interpolate(&at, v, deg, None, None);
            for (w, e) in v.windows(2).zip(worst.iter_mut()) {
                let m = 0.5 * (w[0] + w[1]);
                let d = rail.point(m) - self.motion(m).point(&q);
                // (A law twists and scales the profile as it goes: its rails' every stray
                // counts, not only along the path.)
                *e = e.max(if k == 0 || !self.plain() {
                    d.norm()
                } else {
                    d.dot(&self.dir(m)).abs()
                });
            }
        }
        worst
    }

    /// How far the profile reaches from the path's start (an upper bound, from the profile
    /// plane's frame: set by the caller through `reach`).
    fn profile_reach(&self) -> f64 {
        self.reach
    }

    /// The principal normals at the fine steps when the path bends about as much everywhere
    /// along it (its curvature never drops near zero or, unless `any_spread`, varies more than
    /// [`FRENET_SPREAD`], and the normal turns smoothly), else None.
    fn frenet(&self, tans: &[V3], any_spread: bool) -> Option<Vec<V3>> {
        let fine = tans.len() - 1;
        let mut size = 0.0f64;
        for g in &self.segs {
            size = size.max((g.end() - g.start()).norm()).max(g.length() / TAU);
        }
        let mut out: Vec<V3> = Vec::with_capacity(fine + 1);
        let (mut kmin, mut kmax) = (f64::INFINITY, 0.0f64);
        for i in 0..=fine {
            let (k, f) = self.seg_at(i as f64 / fine as f64);
            let g = &self.segs[k];
            let (_, d1, d2) = g.c.d2(travel_t(g, f));
            let l2 = d1.norm_squared();
            if l2 < tol::TINY {
                return None;
            }
            let kn = (d2 - d1 * (d1.dot(&d2) / l2)) / l2;
            if kn.norm() * size.max(tol::ROUNDOFF) < 1e-3 {
                return None;
            }
            (kmin, kmax) = (kmin.min(kn.norm()), kmax.max(kn.norm()));
            let n = kn.normalize();
            if out.last().is_some_and(|m: &V3| m.dot(&n) < 0.5) {
                return None;
            }
            out.push(n);
        }
        // Only a path that bends about as much everywhere (a thread's): where the curvature
        // drops the principal normal spins, and the profile would twist with it.
        (any_spread || kmax <= FRENET_SPREAD * kmin).then_some(out)
    }

    /// The segment and its travel fraction at s (s by length along the run).
    fn seg_at(&self, s: f64) -> (usize, f64) {
        let s = s.clamp(0.0, 1.0);
        let k = self
            .cum
            .partition_point(|c| *c <= s)
            .saturating_sub(1)
            .min(self.segs.len() - 1);
        let (a, b) = (self.cum[k], self.cum[k + 1]);
        let frac = if b > a {
            ((s - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (k, self.arc[k].frac_at(frac * self.arc[k].total()))
    }
    fn path_at(&self, s: f64) -> P3 {
        let (k, f) = self.seg_at(s);
        self.segs[k].c.point(travel_t(&self.segs[k], f))
    }
    /// The helix's angle at s (from the path's point there).
    fn helix_angle(&self, h: &Helix, s: f64) -> f64 {
        let s = s.clamp(0.0, 1.0);
        if let Some((a, z)) = self.screw {
            return a + (z - a) * s;
        }
        // Unwrapped next to the angle at the fine step before s.
        let fine = self.angles.len().saturating_sub(1);
        if fine == 0 {
            return h.angle(&self.path_at(s), h.th0);
        }
        let i = ((s * fine as f64).floor() as usize).min(fine);
        h.angle(&self.path_at(s), self.angles[i])
    }
    fn at(&self, s: f64) -> P3 {
        match &self.helix {
            Some(h) => h.point(self.helix_angle(h, s)),
            None => self.path_at(s),
        }
    }
    fn dir(&self, s: f64) -> V3 {
        match &self.helix {
            Some(h) => {
                let (k, f) = self.seg_at(s);
                let t = h.tangent(self.helix_angle(h, s));
                // In the direction of travel.
                if t.dot(&self.segs[k].dir(f)) < 0.0 {
                    -t
                } else {
                    t
                }
            }
            None => {
                let (k, f) = self.seg_at(s);
                self.segs[k].dir(f)
            }
        }
    }

    /// The motion of the profile from the start of the segment to s: rigid, then twisted and
    /// scaled about the path's point by the law.
    fn motion(&self, s: f64) -> Affine {
        let rigid = self.rigid(s);
        if self.plain() {
            return rigid;
        }
        let p = rigid.point(&self.pts[0]);
        let a = match self.blend_at(s) {
            Some(b) => Affine {
                m: rigid.m * b.m,
                t: rigid.m * b.t + rigid.t,
            },
            None => rigid,
        };
        if self.law.is_identity() {
            return a;
        }
        let s = s.clamp(0.0, 1.0);
        let k = 1.0 + (self.law.scale - 1.0) * s;
        // (A spiral law's twist: in proportion to the logarithm of the size.)
        let turned = if self.law.spiral && self.law.scale != 1.0 {
            k.ln() / self.law.scale.ln()
        } else {
            s
        };
        let turn = nalgebra::Rotation3::from_axis_angle(
            &nalgebra::Unit::new_normalize(self.dir(s)),
            self.law.twist * turned,
        )
        .into_inner();
        let kr = turn * k;
        Affine {
            m: kr * a.m,
            t: kr * a.t + p.coords - kr * p.coords,
        }
    }

    /// Neither a law nor sections: the profile only moves.
    fn plain(&self) -> bool {
        self.law.is_identity() && self.blend.is_empty()
    }

    /// How much the sections change the profile, as radians of turn (for the section count).
    fn blend_spread(&self) -> f64 {
        let reach = self.reach.max(tol::TINY);
        self.blend
            .windows(2)
            .map(|w| {
                let (a, b) = (w[0].1, w[1].1);
                (b[0] - a[0]).abs()
                    + (b[1] - a[1]).abs()
                    + ((b[2] - a[2]).hypot(b[3] - a[3]) / reach).min(1.0)
            })
            .sum()
    }

    /// The sections' map at s: the profile scaled, turned and moved in its start plane (the
    /// sections' values interpolated along s: the polynomial through up to four of them, as
    /// OpenCASCADE's pipe shell does, a natural cubic through more).
    fn blend_at(&self, s: f64) -> Option<Affine> {
        if self.blend.is_empty() {
            return None;
        }
        let xs: Vec<f64> = self.blend.iter().map(|b| b.0).collect();
        let s = s.clamp(xs[0], *xs.last().expect("one"));
        let v: Vec<f64> = (0..4)
            .map(|c| {
                let ys: Vec<f64> = self.blend.iter().map(|b| b.1[c]).collect();
                if xs.len() <= 4 {
                    lagrange(&xs, &ys, s)
                } else {
                    natural_cubic(&xs, &ys, s)
                }
            })
            .collect();
        let (k, turn, d) = (v[0], v[1], V3::new(v[2], v[3], 0.0));
        let base = crate::native::build::plane_map(&self.plane, &V3::zeros(), 0.0);
        let (c, sn) = (turn.cos(), turn.sin());
        let s3 = nalgebra::Matrix3::new(k * c, -k * sn, 0.0, k * sn, k * c, 0.0, 0.0, 0.0, k);
        let m = base.m * s3 * base.m.transpose();
        Some(Affine {
            m,
            t: base.t + base.m * d - m * base.t,
        })
    }

    /// Where along the path each section lies, and the similarity of the profile (`faces`, in
    /// the start plane) that is the section there, carried back to the start by the path's
    /// motion: the profile first, at s = 0.
    fn sections_blend(
        &self,
        faces: &[MergedFace],
        sections: &[SweepSection],
    ) -> Result<Vec<(f64, [f64; 4])>> {
        let base = crate::native::build::plane_map(&self.plane, &V3::zeros(), 0.0);
        let mut out = vec![(0.0, [1.0, 0.0, 0.0, 0.0])];
        for (sf, sp) in sections {
            let centre = super::path::profile_center(sf, &[], sp);
            // The path's point nearest the section's centre: the closest fine step, then halved.
            let fine = 400;
            let d = |s: f64| (self.path_at(s) - centre).norm();
            let mut best = (0..=fine)
                .map(|i| i as f64 / fine as f64)
                .min_by(|a, b| d(*a).total_cmp(&d(*b)))
                .unwrap_or(0.0);
            let mut h = 1.0 / fine as f64;
            for _ in 0..40 {
                for c in [best - h, best + h] {
                    let c = c.clamp(0.0, 1.0);
                    if d(c) < d(best) {
                        best = c;
                    }
                }
                h *= 0.5;
            }
            let r = self.rigid(best);
            let sm = crate::native::build::plane_map(sp, &V3::zeros(), 0.0);
            // A point of the section, back in the profile's start plane's coordinates.
            let back = |q: P2| -> P2 {
                let w = sm.point(&P3::new(q.x, q.y, 0.0));
                let w0 = r.m.transpose() * (w.coords - r.t);
                let l = base.m.transpose() * (w0 - base.t);
                P2::new(l.x, l.y)
            };
            let sim = fit_similarity(faces, sf, back).ok_or(KernelError::Unsupported(
                "a sweep section that isn't the profile scaled, turned or moved in its plane",
            ))?;
            if best <= out.last().expect("one").0 + 1e-9 {
                if best < 1e-9 && out.len() == 1 {
                    // (a section where the profile is: it must be the profile)
                    continue;
                }
                return Err(KernelError::InvalidParameter(
                    "The sweep's sections must lie along the path in order".into(),
                ));
            }
            out.push((best, sim));
        }
        Ok(out)
    }

    /// The rigid motion of the profile from the start of the segment to s.
    fn rigid(&self, s: f64) -> Affine {
        if let Some(h) = &self.helix {
            return h.screw(self.helix_angle(h, s) - h.th0);
        }
        let fine = self.pts.len() - 1;
        let x = s.clamp(0.0, 1.0) * fine as f64;
        let i = (x.floor() as usize).min(fine - 1);
        let f = x - i as f64;
        let p = self.at(s);
        let m = match self.exact.as_ref().and_then(|e| e.frame(self, i, &p, s)) {
            Some(r) => r.into_inner(),
            None => self.rots[i]
                .slerp(&self.rots[i + 1], f)
                .to_rotation_matrix()
                .into_inner(),
        };
        Affine {
            m,
            t: p.coords - m * self.pts[0].coords,
        }
    }

    /// The profile's plane where the segment ends.
    pub fn end_plane(&self) -> Plane {
        let m = self.motion(1.0);
        Plane {
            origin: m.point(&self.plane.origin),
            x_dir: nalgebra::Unit::new_normalize(m.vector(&self.plane.x_dir)),
            normal: nalgebra::Unit::new_normalize(m.vector(&self.plane.normal)),
        }
    }

    /// A screw's sections of a pole (homogeneous: its point times its weight, and the weight),
    /// each with its first and second derivatives in s.
    fn screw_jets(&self, at: &[H]) -> Option<Vec<[H; 3]>> {
        let ((a, z), h) = (self.screw?, self.helix?);
        let turn = z - a;
        Some(
            at.iter()
                .zip(&self.v)
                .map(|(y, s)| {
                    // (A spiral's radius grows as it turns: out from the axis at its angle.)
                    let out = h.out(a + turn * s) * (h.k * y.w);
                    let x = V3::new(y.x, y.y, y.z) - h.o.coords * y.w;
                    let d1 = (h.a.cross(&x) + h.a * (h.c * y.w) + out) * turn;
                    let d2 = (h.a.cross(&h.a.cross(&x)) + h.a.cross(&out) * 2.0) * (turn * turn);
                    [
                        *y,
                        H::new(d1.x, d1.y, d1.z, 0.0),
                        H::new(d2.x, d2.y, d2.z, 0.0),
                    ]
                })
                .collect(),
        )
    }

    fn rail_nurbs(&self, q: P2) -> NurbsCurve {
        let pts: Vec<P3> = self
            .v
            .iter()
            .map(|&s| self.place(s).point(&P3::new(q.x, q.y, 0.0)))
            .collect();
        let hom: Vec<H> = pts.iter().map(|p| H::new(p.x, p.y, p.z, 1.0)).collect();
        if let Some(jets) = self.screw_jets(&hom) {
            let (knots, cps) = hermite_quintic(&self.v, &jets);
            return NurbsCurve {
                degree: 5,
                knots,
                cps,
            };
        }
        NurbsCurve::interpolate(&pts, &self.v, self.deg.min(pts.len() - 1), None, None)
    }

    /// The side surface of a piece: its NURBS placed at the sections, skinned.
    fn skin(&self, piece: &Piece) -> NurbsSurface {
        let n0 = piece.c.to_nurbs(piece.t0, piece.t1);
        let curves: Vec<NurbsCurve> = self
            .v
            .iter()
            .map(|&s| n0.transformed(&self.place(s)))
            .collect();
        let ncp = n0.cps.len();
        if self.screw.is_some() {
            let mut cols: Vec<Vec<H>> = Vec::with_capacity(ncp);
            let mut kv = Vec::new();
            for i in 0..ncp {
                let at: Vec<H> = curves.iter().map(|c| c.cps[i]).collect();
                let jets = self.screw_jets(&at).expect("a screw has its jets");
                let (knots, cps) = hermite_quintic(&self.v, &jets);
                kv = knots;
                cols.push(cps);
            }
            // (A helix's, not a spiral's: its screw rigid. v runs the turn from the screw's
            // start angle.)
            let screw = match (self.screw, self.helix) {
                (Some((a, z)), Some(h)) if h.k == 0.0 => Some(crate::native::nurbs::ScrewSheet {
                    o: h.o,
                    z: h.a.normalize(),
                    lift: h.c,
                    rate: z - a,
                }),
                _ => None,
            };
            return NurbsSurface {
                screw,
                du: n0.degree,
                dv: 5,
                ku: n0.knots.clone(),
                kv,
                cps: cols,
            };
        }
        let q = self.deg.min(curves.len() - 1);
        let mut cols: Vec<Vec<H>> = Vec::with_capacity(ncp);
        let mut kv = Vec::new();
        for i in 0..ncp {
            let xyz: Vec<P3> = curves
                .iter()
                .map(|c| P3::new(c.cps[i].x, c.cps[i].y, c.cps[i].z))
                .collect();
            let a = NurbsCurve::interpolate(&xyz, &self.v, q, None, None);
            let w = n0.cps[i].w;
            kv = a.knots.clone();
            cols.push(
                a.cps
                    .iter()
                    .map(|p| H::new(p.x, p.y, p.z, p.w * w))
                    .collect(),
            );
        }
        NurbsSurface {
            screw: None,
            du: n0.degree,
            dv: q,
            ku: n0.knots.clone(),
            kv,
            cps: cols,
        }
    }
}

/// The polynomial through (`xs`, `ys`) at `x`.
fn lagrange(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    (0..xs.len())
        .map(|i| {
            let w: f64 = (0..xs.len())
                .filter(|&j| j != i)
                .map(|j| (x - xs[j]) / (xs[i] - xs[j]))
                .product();
            ys[i] * w
        })
        .sum()
}

/// The natural cubic spline through (`xs`, `ys`) at `x` (`xs` rising): straight between two.
fn natural_cubic(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    let n = xs.len();
    if n == 1 {
        return ys[0];
    }
    let i = (0..n - 1).find(|&i| x <= xs[i + 1]).unwrap_or(n - 2);
    if n == 2 {
        let f = (x - xs[0]) / (xs[1] - xs[0]);
        return ys[0] + (ys[1] - ys[0]) * f;
    }
    // Second derivatives (zero at the ends), by the tridiagonal sweep.
    let h: Vec<f64> = xs.windows(2).map(|w| w[1] - w[0]).collect();
    let mut m = vec![0.0; n];
    let (mut c, mut d) = (vec![0.0; n], vec![0.0; n]);
    for j in 1..n - 1 {
        let a = h[j - 1];
        let b = 2.0 * (h[j - 1] + h[j]);
        let cc = h[j];
        let r = 6.0 * ((ys[j + 1] - ys[j]) / h[j] - (ys[j] - ys[j - 1]) / h[j - 1]);
        let den = b - a * c[j - 1];
        c[j] = cc / den;
        d[j] = (r - a * d[j - 1]) / den;
    }
    for j in (1..n - 1).rev() {
        m[j] = d[j] - c[j] * m[j + 1];
    }
    let (a, b) = (xs[i + 1] - x, x - xs[i]);
    let hi = h[i];
    m[i] * a.powi(3) / (6.0 * hi)
        + m[i + 1] * b.powi(3) / (6.0 * hi)
        + (ys[i] / hi - m[i] * hi / 6.0) * a
        + (ys[i + 1] / hi - m[i + 1] * hi / 6.0) * b
}

/// The similarity q ↦ k·R(turn)·q + d (as `[k, turn, dx, dy]`) taking the profile `faces` onto
/// the section `sf` (its points through `back`): a lone circle by its centre and radius, else
/// loop by loop, piece by piece (the section's loops may start at another piece).
fn fit_similarity(
    faces: &[MergedFace],
    sf: &[MergedFace],
    back: impl Fn(P2) -> P2,
) -> Option<[f64; 4]> {
    let loops = |f: &[MergedFace]| -> Vec<Vec<Piece>> {
        f.iter()
            .flat_map(|x| std::iter::once(x.outer.clone()).chain(x.holes.iter().cloned()))
            .collect()
    };
    let (a, b) = (loops(faces), loops(sf));
    if a.len() != b.len() || a.iter().zip(&b).any(|(x, y)| x.len() != y.len()) {
        return None;
    }
    let circle = |l: &Vec<Piece>| match (&l[..], l.first().map(|p| &p.c)) {
        ([p], Some(Curve::Circle { c, r, .. }))
            if (p.te() - p.ts()).abs() > std::f64::consts::TAU - 1e-3 =>
        {
            Some((P2::new(c.x, c.y), *r))
        }
        _ => None,
    };
    if let ([la], [lb]) = (&a[..], &b[..])
        && let (Some((c0, r0)), Some((c1, _))) = (circle(la), circle(lb))
    {
        // (the section's radius: from its centre to a point of it, both carried back)
        let cb = back(c1);
        let rb = (back(lb[0].at(0.0)) - cb).norm();
        let k = rb / r0;
        return Some([k, 0.0, cb.x - k * c0.x, cb.y - k * c0.y]);
    }
    let fr = [0.0, 0.25, 0.5, 0.75];
    let size = a
        .iter()
        .flatten()
        .flat_map(|p| fr.iter().map(move |f| p.at(*f).coords.norm()))
        .fold(1.0, f64::max);
    let mut best: Option<([f64; 4], f64)> = None;
    // Each of the section's first loop's starts (the others' must line up as they are).
    for shift in 0..b[0].len() {
        let mut ps: Vec<(P2, P2)> = Vec::new();
        for (li, (la, lb)) in a.iter().zip(&b).enumerate() {
            let n = lb.len();
            for (i, p) in la.iter().enumerate() {
                let q = &lb[if li == 0 { (i + shift) % n } else { i }];
                for f in fr {
                    ps.push((p.at(f), back(q.at(f))));
                }
            }
        }
        let m = ps.len() as f64;
        let (pc, qc) = ps
            .iter()
            .fold((V2::zeros(), V2::zeros()), |(x, y), (p, q)| {
                (x + p.coords / m, y + q.coords / m)
            });
        // q − qc = a·(p − pc), a complex: a = Σ conj(p)·q / Σ |p|².
        let (mut re, mut im, mut nn) = (0.0, 0.0, 0.0);
        for (p, q) in &ps {
            let (p, q) = (p.coords - pc, q.coords - qc);
            re += p.x * q.x + p.y * q.y;
            im += p.x * q.y - p.y * q.x;
            nn += p.norm_squared();
        }
        if nn < 1e-24 {
            return None;
        }
        let (ar, ai) = (re / nn, im / nn);
        let map = |p: P2| V2::new(ar * p.x - ai * p.y, ai * p.x + ar * p.y);
        let d = qc - map(P2::from(pc));
        let worst = ps
            .iter()
            .map(|(p, q)| (map(*p) + d - q.coords).norm())
            .fold(0.0, f64::max);
        if best.is_none_or(|(_, w)| worst < w) {
            best = Some(([ar.hypot(ai), ai.atan2(ar), d.x, d.y], worst));
        }
    }
    best.filter(|(_, w)| *w <= 1e-6 * size).map(|(s, _)| s)
}

/// The quintic B-spline through points at `sites` with their first and second derivatives
/// there (`jets`: point, first, second), twice differentiable at each site: (its knots, its
/// poles). Each span is the quintic its two ends' jets fix, so two such curves that end and
/// start at one point with one jet run on from each other as smoothly.
fn hermite_quintic(sites: &[f64], jets: &[[H; 3]]) -> (Vec<f64>, Vec<H>) {
    let m = sites.len() - 1;
    // A span's six Bézier points.
    let bezier = |i: usize| -> [H; 6] {
        let h = sites[i + 1] - sites[i];
        let ([a, a1, a2], [b, b1, b2]) = (jets[i], jets[i + 1]);
        [
            a,
            a + a1 * (h / 5.0),
            a + a1 * (2.0 * h / 5.0) + a2 * (h * h / 20.0),
            b - b1 * (2.0 * h / 5.0) + b2 * (h * h / 20.0),
            b - b1 * (h / 5.0),
            b,
        ]
    };
    let mut knots = vec![sites[0]; 6];
    for &t in &sites[1..m] {
        knots.extend([t; 3]);
    }
    knots.extend([sites[m]; 6]);
    let first = bezier(0);
    let mut cps = vec![first[0], first[1], first[2]];
    for i in 0..m {
        let b = bezier(i);
        cps.push(b[3]);
        if i + 1 < m {
            // The pole between two spans: the first span's polynomial read past its end (its
            // blossom at the site three times and the sites either side).
            let k = (sites[i + 2] - sites[i]) / (sites[i + 1] - sites[i]);
            cps.push(b[3] * (1.0 - k) + b[4] * k);
            cps.push(bezier(i + 1)[2]);
        } else {
            cps.push(b[4]);
            cps.push(b[5]);
        }
    }
    (knots, cps)
}

/// How far (mm, per mm of the profile's reach from the path, plus one) a screw's sides and
/// rails may stray from the true helicoids and helices between their sections.
const SCREW_TOL: f64 = 1e-9;

/// Splits section intervals in halves until each is at most twice as long as its neighbours (or
/// there are [`MAX_SECTIONS`]).
fn graded(v: &mut Vec<f64>) {
    loop {
        let n = v.len() - 1;
        let h = |k: usize| v[k + 1] - v[k];
        let mut out = Vec::with_capacity(v.len() + 8);
        out.push(v[0]);
        for k in 0..n {
            let left = if k > 0 { h(k - 1) } else { f64::INFINITY };
            let right = if k + 1 < n { h(k + 1) } else { f64::INFINITY };
            if h(k) > 2.0 * left.min(right) {
                out.push(0.5 * (v[k] + v[k + 1]));
            }
            out.push(v[k + 1]);
        }
        let done = out.len() == v.len() || out.len() > MAX_SECTIONS + 1;
        if out.len() <= MAX_SECTIONS + 1 {
            *v = out;
        }
        if done {
            return;
        }
    }
}

/// Steps of a segment's length table.
const ARC_STEPS: usize = 64;

/// How fast a segment's point moves with its travel fraction.
fn speed(seg: &Seg, f: f64) -> f64 {
    seg.c.d2(travel_t(seg, f)).1.norm() * (seg.t1 - seg.t0)
}

/// A segment's length from its start to fraction `f1` from fraction `f0` (8-point Gauss).
fn length_between(seg: &Seg, f0: f64, f1: f64) -> f64 {
    let (m, r) = ((f0 + f1) * 0.5, (f1 - f0) * 0.5);
    GAUSS8
        .x
        .iter()
        .zip(GAUSS8.w)
        .map(|(x, w)| w * speed(seg, m + r * x))
        .sum::<f64>()
        * r
}

/// A segment's length table: its length from its start and its speed at travel fractions
/// i / [`ARC_STEPS`] (lengths by 8-point Gauss over each step), computed once per segment.
#[derive(Debug, Clone)]
struct ArcTable {
    len: Vec<f64>,
    speed: Vec<f64>,
}

impl ArcTable {
    fn new(seg: &Seg) -> Self {
        let mut len = vec![0.0];
        for i in 0..ARC_STEPS {
            let (f0, f1) = (
                i as f64 / ARC_STEPS as f64,
                (i + 1) as f64 / ARC_STEPS as f64,
            );
            len.push(len[i] + length_between(seg, f0, f1));
        }
        let speed = (0..=ARC_STEPS)
            .map(|i| speed(seg, i as f64 / ARC_STEPS as f64))
            .collect();
        Self { len, speed }
    }

    fn total(&self) -> f64 {
        self.len[ARC_STEPS]
    }

    /// The travel fraction where the segment has run `len`: the cubic Hermite interpolation of
    /// the fraction against length through the table (the fraction's slope is 1 / speed), so
    /// the motion stays smooth, O(h⁴) from the exact inverse and with no curve evaluations.
    fn frac_at(&self, len: f64) -> f64 {
        let i = self
            .len
            .partition_point(|l| *l <= len)
            .saturating_sub(1)
            .min(ARC_STEPS - 1);
        let (la, lb) = (self.len[i], self.len[i + 1]);
        let h = lb - la;
        let (fa, fb) = (
            i as f64 / ARC_STEPS as f64,
            (i + 1) as f64 / ARC_STEPS as f64,
        );
        if !(h > tol::TINY) {
            return fa;
        }
        let x = ((len - la) / h).clamp(0.0, 1.0);
        let slope = |v: f64| if v > tol::TINY { h / v } else { fb - fa };
        let (ma, mb) = (slope(self.speed[i]), slope(self.speed[i + 1]));
        let (x2, x3) = (x * x, x * x * x);
        let f = (2.0 * x3 - 3.0 * x2 + 1.0) * fa
            + (x3 - 2.0 * x2 + x) * ma
            + (-2.0 * x3 + 3.0 * x2) * fb
            + (x3 - x2) * mb;
        f.clamp(fa, fb)
    }
}

/// The curve parameter at travel fraction s of a segment.
fn travel_t(seg: &Seg, s: f64) -> f64 {
    if seg.rev {
        seg.t1 + (seg.t0 - seg.t1) * s
    } else {
        seg.t0 + (seg.t1 - seg.t0) * s
    }
}

impl SweepKind for PathSweep {
    fn place(&self, s: f64) -> Affine {
        let base = crate::native::build::plane_map(&self.plane, &V3::zeros(), 0.0);
        let m = self.motion(s);
        Affine {
            m: m.m * base.m,
            t: m.m * base.t + m.t,
        }
    }
    fn rail(&self, q: P2) -> Option<Curve> {
        Some(Curve::Nurbs(Arc::new(self.rail_nurbs(q))))
    }
    fn side(&self, piece: &Piece, _c3: &Curve) -> Option<SideGeo> {
        let sk = self.skin(piece);
        let (ua, ub) = (sk.ku[0], sk.ku[sk.ku.len() - 1]);
        // The surface's u runs from the piece's t0 to its t1.
        let n0 = piece.c.to_nurbs(piece.t0, piece.t1);
        let (ua, ub) = if (n0.point(n0.range().0) - piece.c.point(piece.t0)).norm()
            <= (n0.point(n0.range().0) - piece.c.point(piece.t1)).norm()
        {
            (ua, ub)
        } else {
            (ub, ua)
        };
        let linear = n0.degree == 1 && !n0.is_rational() && n0.cps.len() == 2;
        let surf = Surface::Nurbs(Arc::new(sk));
        let c = piece.c.clone();
        let (t0, t1) = (piece.t0, piece.t1);
        let n0c = n0.clone();
        Some(SideGeo {
            surf,
            along: Box::new(move |s| {
                let v = if s < 0.5 { 0.0 } else { 1.0 };
                if linear {
                    let k = (ub - ua) / (t1 - t0);
                    return super::line2(P2::new(ua - t0 * k, v), V2::new(k, 0.0));
                }
                iso_pcurve(&n0c, &c, t0, t1, ua, ub, v)
            }),
            across: Box::new(move |t| {
                let u = if (t - t0).abs() <= (t - t1).abs() {
                    ua
                } else {
                    ub
                };
                super::line2(P2::new(u, 0.0), V2::new(0.0, 1.0))
            }),
        })
    }
    fn up(&self) -> bool {
        // Which way the profile leaves its plane at the start.
        let d = self.pts[1] - self.pts[0];
        d.dot(&self.plane.normal) > 0.0
    }
}

/// The p-curve of a profile piece's iso-line v of its skin: u(t) the parameter of the piece's
/// own B-spline `n0` (the skin's u) at the piece's point c(t), u(t0) = ua and u(t1) = ub (a whole
/// circle's ends are its seam), interpolated until it maps onto the piece within 1e-12.
///
/// Where `n0` is at most C1 (an inner knot of multiplicity p − 1 or more, such as the double
/// knots between a rational circle's quarters), u(t)'s second derivative jumps too, and one
/// smooth fit through it converges only as h² there: thousands of points, still short of the
/// tolerance after every round. So u(t) is fitted span by span between those knots, each span
/// smooth, and the spans joined there (C0 knots, the same u at the same t on both sides). Each
/// span is a quintic (its error falls as h⁶: a cubic's, as h⁴, wanted hundreds of points a
/// quarter circle for 1e-12, a quintic's about 60), with u′ at its ends where that is exact.
pub(crate) fn iso_pcurve(
    n0: &NurbsCurve,
    c: &Curve,
    t0: f64,
    t1: f64,
    ua: f64,
    ub: f64,
    v: f64,
) -> Curve {
    let joints = iso_joints(n0, c, t0, t1, ua, ub);
    if joints.is_empty() {
        return Curve::Nurbs(Arc::new(iso_pcurve_span(n0, c, t0, t1, ua, ub, v)));
    }
    let mut ends = vec![(t0, ua)];
    ends.extend(joints);
    ends.push((t1, ub));
    let spans: Vec<NurbsCurve> = ends
        .windows(2)
        .map(|w| iso_pcurve_span(n0, c, w[0].0, w[1].0, w[0].1, w[1].1, v))
        .collect();
    // (A span that fell back to a lower degree: raised to match the others.)
    let p = spans.iter().map(|s| s.degree).max().unwrap_or(1);
    let joined = spans
        .into_iter()
        .map(|s| (s.degree..p).fold(s, |s, _| s.elevated()))
        .reduce(|acc, s| acc.joined(&s))
        .expect("two ends make a span");
    Curve::Nurbs(Arc::new(joined))
}

/// The inner points (t, u) of [`iso_pcurve`]'s range where `n0` is at most C1, in order from t0
/// to t1: u its knot there, t the piece's parameter of the same point. Empty when they don't run
/// the same way in both (then the curve is fitted whole).
fn iso_joints(n0: &NurbsCurve, c: &Curve, t0: f64, t1: f64, ua: f64, ub: f64) -> Vec<(f64, f64)> {
    let p = n0.degree;
    if p == 0 {
        return Vec::new();
    }
    let (lo, hi) = (ua.min(ub), ua.max(ub));
    let eps = tol::REL_FINE * (1.0 + lo.abs().max(hi.abs()));
    let mut out: Vec<(f64, f64)> = Vec::new();
    let k = &n0.knots;
    let mut i = 0;
    while i < k.len() {
        let mut j = i + 1;
        while j < k.len() && k[j] - k[i] <= eps {
            j += 1;
        }
        let (u, mult) = (k[i], j - i);
        if u > lo + eps && u < hi - eps && mult + 1 >= p {
            let t = c.closest(&n0.point(u), t0.min(t1), t0.max(t1));
            out.push((t, u));
        }
        i = j;
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    if t1 < t0 {
        out.reverse();
    }
    // Strictly from t0 to t1 and from ua to ub, else no joints.
    let st = (t1 - t0).signum();
    let su = (ub - ua).signum();
    let mut prev = (t0, ua);
    for &(t, u) in out.iter().chain(std::iter::once(&(t1, ub))) {
        if (t - prev.0) * st <= 0.0 || (u - prev.1) * su <= 0.0 {
            return Vec::new();
        }
        prev = (t, u);
    }
    out
}

/// [`iso_pcurve`] over a range where u(t) is smooth.
fn iso_pcurve_span(
    n0: &NurbsCurve,
    c: &Curve,
    t0: f64,
    t1: f64,
    ua: f64,
    ub: f64,
    v: f64,
) -> NurbsCurve {
    let invert = |t: f64, guess: f64| -> f64 {
        let p = c.point(t);
        let (lo, hi) = (ua.min(ub), ua.max(ub));
        let mut u = guess.clamp(lo, hi);
        for _ in 0..40 {
            let d = n0.ders(u, 2);
            let (q, d1, d2) = (P3::from(d[0]), d[1], d[2]);
            let r = q - p;
            let f = r.dot(&d1);
            let df = d1.norm_squared() + r.dot(&d2);
            if df.abs() < tol::TINY {
                break;
            }
            let step = f / df;
            u = (u - step).clamp(lo, hi);
            if step.abs() < 1e-15 * (1.0 + u.abs()) {
                break;
            }
        }
        u
    };
    // The samples (t, u): the ends given, the rest inverted from a guess (the chord's at first,
    // the fit's so far for those added), each found once.
    let mut ts: Vec<f64> = (0..=32).map(|i| t0 + (t1 - t0) * i as f64 / 32.0).collect();
    let n = ts.len();
    let mut us: Vec<f64> = ts
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            if i == 0 {
                ua
            } else if i + 1 == n {
                ub
            } else {
                invert(t, ua + (ub - ua) * (t - t0) / (t1 - t0))
            }
        })
        .collect();
    // (u′ at both ends when it is known exactly: the fit's error was largest there.)
    let (d0, d1) = match iso_end_rates(n0, c, t0, t1, ua, ub) {
        Some((r0, r1)) => (Some(V3::new(r0, 0.0, 0.0)), Some(V3::new(r1, 0.0, 0.0))),
        None => (None, None),
    };
    let fit_of = |ts: &[f64], us: &[f64]| {
        let pts: Vec<P3> = us.iter().map(|&u| P3::new(u, v, 0.0)).collect();
        NurbsCurve::interpolate(&pts, ts, 5, d0, d1)
    };
    for _ in 0..10 {
        let fit = fit_of(&ts, &us);
        let mut ins: Vec<(f64, f64)> = Vec::new();
        for k in 0..ts.len() - 1 {
            let tm = 0.5 * (ts[k] + ts[k + 1]);
            let q = fit.point(tm);
            if (n0.point(q.x) - c.point(tm)).norm()
                > tol::REL_FINE * (1.0 + c.point(tm).coords.norm())
            {
                ins.push((tm, invert(tm, q.x)));
            }
        }
        if ins.is_empty() || ts.len() > 4096 {
            return fit;
        }
        let mut both: Vec<(f64, f64)> = ts.iter().copied().zip(us.iter().copied()).collect();
        both.extend(ins);
        both.sort_by(|a, b| a.0.total_cmp(&b.0));
        ts = both.iter().map(|x| x.0).collect();
        us = both.iter().map(|x| x.1).collect();
    }
    fit_of(&ts, &us)
}

/// u′(t) at [`iso_pcurve_span`]'s ends, from c′(t) = n0′(u)·u′(t) with `n0`'s derivatives
/// taken inside the span (its own part of `n0`, cut at the span's ends): None where `c`'s may
/// not be (a B-spline piece can turn a corner where the span ends), or `n0` stops there.
fn iso_end_rates(
    n0: &NurbsCurve,
    c: &Curve,
    t0: f64,
    t1: f64,
    ua: f64,
    ub: f64,
) -> Option<(f64, f64)> {
    if matches!(c, Curve::Nurbs(_)) {
        return None;
    }
    let (lo, hi) = (ua.min(ub), ua.max(ub));
    let (a, b) = n0.range();
    let eps = tol::REL_FINE * (1.0 + a.abs().max(b.abs()));
    let mut sub = std::borrow::Cow::Borrowed(n0);
    if lo > a + eps {
        sub = std::borrow::Cow::Owned(sub.split(lo).ok()?.1);
    }
    if hi < b - eps {
        sub = std::borrow::Cow::Owned(sub.split(hi).ok()?.0);
    }
    let rate = |t: f64, u: f64| {
        let nd = sub.ders(u, 1)[1];
        let n2 = nd.norm_squared();
        (n2 > tol::TINY && n2.is_finite()).then(|| c.tangent(t).dot(&nd) / n2)
    };
    Some((rate(t0, ua)?, rate(t1, ub)?))
}

/// Sweeps the profile along a run of tangent-continuous segments; the profile's plane where it
/// ends.
pub fn sweep_seg(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    segs: &[Seg],
    frames: Frames,
    solid: bool,
    helix: Option<Helix>,
) -> Result<(Built, Plane)> {
    sweep_seg_with(
        faces,
        chains,
        plane,
        segs,
        frames,
        solid,
        helix,
        SweepLaw::default(),
        &[],
        None,
    )
}

/// [`sweep_seg`] twisting and scaling the profile by `law` along the segments.
pub fn sweep_seg_law(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    segs: &[Seg],
    frames: Frames,
    solid: bool,
    law: SweepLaw,
) -> Result<(Built, Plane)> {
    sweep_seg_with(
        faces,
        chains,
        plane,
        segs,
        frames,
        solid,
        None,
        law,
        &[],
        None,
    )
}

/// [`sweep_seg`] through `sections` along the segments (a sweep through sections: see
/// [`PathSweep::sections_blend`]).
#[allow(clippy::too_many_arguments)]
pub fn sweep_seg_sections(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    segs: &[Seg],
    frames: Frames,
    solid: bool,
    sections: &[SweepSection],
    aux: Option<&AuxSpine>,
) -> Result<(Built, Plane)> {
    sweep_seg_with(
        faces,
        chains,
        plane,
        segs,
        frames,
        solid,
        None,
        SweepLaw::default(),
        sections,
        aux,
    )
}

#[allow(clippy::too_many_arguments)]
fn sweep_seg_with(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    segs: &[Seg],
    frames: Frames,
    solid: bool,
    helix: Option<Helix>,
    law: SweepLaw,
    sections: &[SweepSection],
    aux: Option<&AuxSpine>,
) -> Result<(Built, Plane)> {
    // The profile's reach from the path's start.
    let m = crate::native::build::plane_map(&plane, &V3::zeros(), 0.0);
    let start = segs[0].start();
    let mut reach: f64 = 0.0;
    for p in faces
        .iter()
        .flat_map(|f| std::iter::once(&f.outer).chain(f.holes.iter()))
        .flatten()
        .chain(chains.iter().flatten())
    {
        for k in 0..=4 {
            let q = p.at(k as f64 / 4.0);
            reach = reach.max((m.point(&P3::new(q.x, q.y, 0.0)) - start).norm());
        }
    }
    let t0 = web_time::Instant::now();
    let blend = if sections.is_empty() {
        Vec::new()
    } else {
        PathSweep::new(
            plane,
            segs,
            frames,
            reach,
            None,
            law,
            Vec::new(),
            aux.cloned(),
        )?
        .sections_blend(faces, sections)?
    };
    let kind = PathSweep::new(plane, segs, frames, reach, helix, law, blend, aux.cloned())?;
    let t1 = t0.elapsed();
    if (kind.pts[1] - kind.pts[0]).dot(&plane.normal).abs()
        < tol::REL * (kind.pts[1] - kind.pts[0]).norm().max(tol::TINY)
    {
        return Err(KernelError::InvalidParameter(
            "The sweep path runs in the profile's plane".into(),
        ));
    }
    let mut b = super::sweep_full(faces, chains, &kind, 0.0, 1.0, false, solid)?;
    let t2 = t0.elapsed();
    // Sides that came out flat or on a cylinder (a profile edge along a helix's axis) as those
    // surfaces, so booleans see them coincide with faces of the same surface.
    crate::native::unify::planarize(&mut b.body);
    crate::native::unify::cylindrize(&mut b.body);
    if crate::native::env_flag!("CADRS_PROFILE") {
        eprintln!(
            "[profile] sweep piece: frames {t1:?}, faces {:?}, recognise {:?} ({} sections)",
            t2 - t1,
            t0.elapsed() - t2,
            kind.v.len()
        );
    }
    Ok((b, kind.end_plane()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    /// A helix drawn as Helix features draw one (rational quadratic arcs, the height rising
    /// with each arc's parameter, so it strays from the helix between their ends), one whole turn
    /// from its start: the helix fitted to it is the true one, axis, radius and rise
    /// (brep-bench's twisted-thin-blade, swept by a fit 10⁻⁵ off, came out 3·10⁻⁶ too big).
    #[test]
    fn a_turn_of_helix_arcs_fits_the_true_helix() {
        use std::f64::consts::TAU;
        let (r, pitch, start) = (20.0f64.hypot(0.2), 60.0, 0.2f64.atan2(20.0));
        let n = 16;
        let at = |t: f64, r: f64, z: f64| P3::new(r * t.cos(), r * t.sin(), z);
        let segs: Vec<Seg> = (0..n)
            .map(|i| {
                let (s0, s1) = (i as f64 / n as f64, (i + 1) as f64 / n as f64);
                let (t0, t1) = (start + TAU * s0, start + TAU * s1);
                let half = (t1 - t0) / 2.0;
                let (z0, z1) = (pitch * s0, pitch * s1);
                let poles = [
                    at(t0, r, z0),
                    at(t0 + half, r / half.cos(), (z0 + z1) / 2.0),
                    at(t1, r, z1),
                ];
                let c = Curve::nurbs(crate::native::nurbs::NurbsCurve::bezier(
                    &poles,
                    &[1.0, half.cos(), 1.0],
                ));
                Seg {
                    c,
                    t0: 0.0,
                    t1: 1.0,
                    rev: false,
                }
            })
            .collect();
        let h = fit_helix_segs(&segs).expect("a helix");
        assert!(h.a.z > 1.0 - 1e-15, "axis {:?}", h.a);
        assert!(
            h.o.x.abs() < 1e-12 && h.o.y.abs() < 1e-12,
            "centre {:?}",
            h.o
        );
        assert!((h.r - r).abs() < 1e-12, "radius {} against {r}", h.r);
        let rise = pitch / TAU;
        assert!(
            (h.c - rise).abs() < 1e-12 * rise,
            "rise {} against {rise}",
            h.c
        );
    }

    /// A quarter ellipse, bending tightly at one end and hardly at the other: the sections gather
    /// where it bends (spaced by the local curvature; spaced by the tightest bend everywhere, it
    /// took about 950), and the rails between them stay within the section tolerance.
    #[test]
    fn sections_gather_where_the_path_bends() {
        let ellipse = Curve::Ellipse {
            c: P3::origin(),
            x: V3::x(),
            y: V3::y(),
            a: 40.0,
            b: 8.0,
        };
        let seg = Seg {
            c: ellipse,
            t0: 0.0,
            t1: FRAC_PI_2,
            rev: false,
        };
        let plane = Plane {
            origin: P3::new(40.0, 0.0, 0.0),
            x_dir: nalgebra::Unit::new_normalize(V3::x()),
            normal: nalgebra::Unit::new_normalize(V3::y()),
        };
        let sweep = PathSweep::new(
            plane,
            &[seg],
            Frames::Control(SweepControl::None),
            1.0,
            None,
            SweepLaw::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        let n = sweep.v.len() - 1;
        assert!((8..300).contains(&n), "{n} sections");
        // Its first fifth (by length) bends the most and holds most of the sections.
        let tight = sweep.v.iter().filter(|&&s| s < 0.2).count();
        assert!(tight * 2 > n, "{tight} of {n} sections where it bends most");
        let tol = SECTION_TOL * 2.0;
        let worst = sweep.rail_errors(&sweep.v).into_iter().fold(0.0, f64::max);
        assert!(worst <= tol, "rails stray {worst:e} (tolerance {tol:e})");
    }
}
