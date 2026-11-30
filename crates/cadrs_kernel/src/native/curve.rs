//! Exact curves, used both as 3D edge curves and (with z = 0) as p-curves in a face's (u, v)
//! parameter plane.

use std::sync::Arc;

use super::math::*;
use super::nurbs::NurbsCurve;
use super::tol;

/// How many pieces [`Curve::closest`] samples its range in before Newton.
pub const CLOSEST_SAMPLES: usize = 64;

/// Spline samples ([`Curve::spline_samples`]) a thread made last, by curve and range: a traced
/// intersection curve of thousands of spans is asked for one closest point after another (each
/// point of a boolean's classification, each vertex put on it), and its samples, four or more to
/// a span, took most of a blend tool's boolean when made again for each.
type SampleCache = Vec<(std::sync::Weak<NurbsCurve>, u64, u64, Arc<Vec<(f64, P3)>>)>;

/// Entries [`cached_samples`] keeps on each thread.
const SAMPLE_CACHE: usize = 32;

thread_local! {
    static SAMPLES: std::cell::RefCell<SampleCache> = const { std::cell::RefCell::new(Vec::new()) };
}

/// `make()`, the samples of `n` over [lo, hi], from this thread's cache where it made them
/// before: the same samples, to the bit. (Each entry holds its curve weakly: while it does, no
/// other curve can be allocated where it was, so the address names the curve.)
fn cached_samples(
    n: &Arc<NurbsCurve>,
    lo: f64,
    hi: f64,
    make: impl FnOnce() -> Vec<(f64, P3)>,
) -> Arc<Vec<(f64, P3)>> {
    let (lb, hb) = (lo.to_bits(), hi.to_bits());
    let ptr = Arc::as_ptr(n);
    if let Some(hit) = SAMPLES.with(|c| {
        let mut c = c.borrow_mut();
        let i = c
            .iter()
            .position(|(w, a, b, _)| *a == lb && *b == hb && std::ptr::eq(w.as_ptr(), ptr))?;
        // (Most recent last.)
        let e = c.remove(i);
        let s = Arc::clone(&e.3);
        c.push(e);
        Some(s)
    }) {
        return hit;
    }
    let s = Arc::new(make());
    SAMPLES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= SAMPLE_CACHE {
            c.remove(0);
        }
        c.push((Arc::downgrade(n), lb, hb, Arc::clone(&s)));
    });
    s
}

/// An exact curve with its parametrization `t ↦ point`; an edge uses it over `[t0, t1]`.
#[derive(Debug, Clone, PartialEq)]
#[allow(
    missing_docs,
    reason = "the fields are the symbols of each variant's formula"
)]
pub enum Curve {
    /// `o + t·d` (`d` a unit vector for an edge's line, so t is a length).
    Line { o: P3, d: V3 },
    /// `c + r(cos t·x + sin t·y)`, x and y orthonormal.
    Circle { c: P3, x: V3, y: V3, r: f64 },
    /// `c + a cos t·x + b sin t·y`.
    Ellipse { c: P3, x: V3, y: V3, a: f64, b: f64 },
    /// A rational B-spline on its knot range.
    Nurbs(Arc<NurbsCurve>),
}

impl Curve {
    /// The line from `a` to `b` (unit direction) and the parameter of `b`, their distance.
    pub fn line(a: P3, b: P3) -> (Curve, f64) {
        let d = b - a;
        let l = d.norm();
        (Curve::Line { o: a, d: d / l }, l)
    }

    /// A B-spline curve.
    pub fn nurbs(c: NurbsCurve) -> Curve {
        Curve::Nurbs(Arc::new(c))
    }

    /// The point at `t`.
    pub fn point(&self, t: f64) -> P3 {
        match self {
            Curve::Line { o, d } => o + d * t,
            Curve::Circle { c, x, y, r } => c + (x * t.cos() + y * t.sin()) * *r,
            Curve::Ellipse { c, x, y, a, b } => c + x * (a * t.cos()) + y * (b * t.sin()),
            Curve::Nurbs(n) => n.point(t),
        }
    }

    /// Point, first and second derivative.
    pub fn d2(&self, t: f64) -> (P3, V3, V3) {
        match self {
            Curve::Line { o, d } => (o + d * t, *d, V3::zeros()),
            Curve::Circle { c, x, y, r } => {
                let (s, co) = t.sin_cos();
                (
                    c + (x * co + y * s) * *r,
                    (y * co - x * s) * *r,
                    -(x * co + y * s) * *r,
                )
            }
            Curve::Ellipse { c, x, y, a, b } => {
                let (s, co) = t.sin_cos();
                (
                    c + x * (a * co) + y * (b * s),
                    y * (b * co) - x * (a * s),
                    -(x * (a * co) + y * (b * s)),
                )
            }
            Curve::Nurbs(n) => n.ders2(t),
        }
    }

    /// The first derivative at `t` (not normalized).
    pub fn tangent(&self, t: f64) -> V3 {
        self.d2(t).1
    }

    /// Whether the curve closes with period 2π (circles and ellipses).
    pub fn is_periodic(&self) -> bool {
        matches!(self, Curve::Circle { .. } | Curve::Ellipse { .. })
    }

    /// The natural parameter range, or None when unbounded/periodic.
    pub fn nurbs_range(&self) -> Option<(f64, f64)> {
        match self {
            Curve::Nurbs(n) => Some(n.range()),
            _ => None,
        }
    }

    /// The curve moved by `m`, with the same parametrization.
    pub fn transformed(&self, m: &Affine) -> Curve {
        match self {
            Curve::Line { o, d } => {
                let dd = m.vector(d);
                Curve::Line {
                    o: m.point(o),
                    d: dd,
                }
            }
            Curve::Circle { c, x, y, r } => {
                let s = m.scale();
                Curve::Circle {
                    c: m.point(c),
                    x: m.vector(x) / s,
                    y: m.vector(y) / s,
                    r: r * s,
                }
            }
            Curve::Ellipse { c, x, y, a, b } => {
                let s = m.scale();
                Curve::Ellipse {
                    c: m.point(c),
                    x: m.vector(x) / s,
                    y: m.vector(y) / s,
                    a: a * s,
                    b: b * s,
                }
            }
            Curve::Nurbs(n) => Curve::Nurbs(Arc::new(n.transformed(m))),
        }
    }

    /// Breakpoints for quadrature and sampling over [t0, t1]: pieces where the curve is smooth
    /// and turns at most a quarter turn.
    pub fn pieces(&self, t0: f64, t1: f64) -> Vec<f64> {
        let mut out = vec![t0];
        match self {
            Curve::Line { .. } => {}
            Curve::Circle { .. } | Curve::Ellipse { .. } => {
                let n = ((t1 - t0).abs() / (PI / 4.0)).ceil().max(1.0) as usize;
                for i in 1..n {
                    out.push(t0 + (t1 - t0) * i as f64 / n as f64);
                }
            }
            Curve::Nurbs(c) => out.extend(c.breaks_in(t0, t1, tol::ROUNDOFF_FINE)),
        }
        out.push(t1);
        out
    }

    /// Exact (to quadrature precision) length over [t0, t1].
    pub fn length(&self, t0: f64, t1: f64) -> f64 {
        match self {
            Curve::Line { d, .. } => d.norm() * (t1 - t0).abs(),
            Curve::Circle { r, .. } => r * (t1 - t0).abs(),
            _ => {
                let p = self.pieces(t0, t1);
                let mut s = 0.0;
                for w in p.windows(2) {
                    // Subdivide each piece adaptively by comparing two orders.
                    s += adaptive_len(self, w[0], w[1], 0);
                }
                s
            }
        }
    }

    /// Whether [`Self::length`] over [t0, t1] exceeds `l`: decided by a chord polygon when that
    /// alone exceeds `l` (with room for the integral's error; a polygon is never longer than
    /// its arc), else by the length itself.
    pub fn longer_than(&self, t0: f64, t1: f64, l: f64) -> bool {
        if let Curve::Nurbs(_) | Curve::Ellipse { .. } = self {
            const N: usize = 8;
            let mut poly = 0.0;
            let mut prev = self.point(t0);
            for i in 1..=N {
                let q = self.point(t0 + (t1 - t0) * i as f64 / N as f64);
                poly += (q - prev).norm();
                prev = q;
            }
            if poly > l * (1.0 + tol::REL_POINT) {
                return true;
            }
        }
        self.length(t0, t1) > l
    }

    /// Whether this curve over `own` runs along `other` over `range`: its points at the
    /// fractions `at` of its stretch each within `within` of the other's nearest. (Three
    /// places tell an edge lying along another from one that crosses or leaves it.)
    pub fn runs_along(
        &self,
        own: (f64, f64),
        other: &Curve,
        range: (f64, f64),
        at: [f64; 3],
        within: f64,
        strictly: bool,
    ) -> bool {
        at.iter().all(|f| {
            let p = self.point(own.0 + (own.1 - own.0) * f);
            let d = (other.point(other.closest(&p, range.0, range.1)) - p).norm();
            if strictly { d < within } else { d <= within }
        })
    }

    /// The parameter of the point of the curve nearest `p`, in [t0, t1] (periodic curves:
    /// unwrapped into the range when possible).
    #[track_caller]
    pub fn closest(&self, p: &P3, t0: f64, t1: f64) -> f64 {
        match self {
            Curve::Line { o, d } => {
                // (Either way round; a line without a direction is its one point.)
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let dd = d.norm_squared();
                if dd > 0.0 {
                    ((p - o).dot(d) / dd).clamp(lo, hi)
                } else {
                    lo
                }
            }
            Curve::Circle { c, x, y, .. } => {
                let v = p - c;
                let a = v.dot(y).atan2(v.dot(x));
                clamp_periodic(a, t0, t1)
            }
            // A whole ellipse (or more of its parameter than a turn): the nearest of sixteen
            // points round it, polished, whatever the range's width; the range only names
            // the turn.
            Curve::Ellipse { .. } if (t1 - t0).abs() >= TAU - tol::ROUNDOFF_FINE => {
                const ROUND: usize = 16;
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let start = (0..ROUND)
                    .map(|i| TAU * i as f64 / ROUND as f64)
                    .min_by(|a, b| {
                        (self.point(*a) - p)
                            .norm_squared()
                            .total_cmp(&(self.point(*b) - p).norm_squared())
                    })
                    .unwrap_or(0.0);
                let t = self.closest_polished(p, f64::NEG_INFINITY, f64::INFINITY, start);
                wrap(t, lo, TAU).min(hi)
            }
            // A part of an ellipse: a sample a sixteenth of a turn (five at least), not
            // sixty-five whatever the arc.
            Curve::Ellipse { .. } => {
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let n = (((hi - lo) / (TAU / 16.0)).ceil() as usize).clamp(4, CLOSEST_SAMPLES);
                let start = (0..=n)
                    .map(|i| lo + (hi - lo) * i as f64 / n as f64)
                    .min_by(|a, b| {
                        (self.point(*a) - p)
                            .norm_squared()
                            .total_cmp(&(self.point(*b) - p).norm_squared())
                    })
                    .unwrap_or(lo);
                self.closest_polished(p, lo, hi, start)
            }
            // A spline: samples to a span, as many as a span's distance can have turns (twice
            // its degree, and two), fewer where there are many spans, never under four. (Not
            // sixty-five over the range whatever the curve: too many for a span or two, and
            // under one a span for a curve of more spans than that.)
            Curve::Nurbs(n) => {
                let (lo, hi) = (t0.min(t1), t0.max(t1));
                let samples = cached_samples(n, lo, hi, || self.spline_samples(lo, hi));
                self.closest_spline(p, lo, hi, &samples)
            }
        }
    }

    /// The samples [`Self::closest`] takes of a spline over [lo, hi] (as many to a span as a
    /// span's distance can have turns, fewer where there are many spans, never under four):
    /// taken once for many points with [`Self::closest_spline`] (a traced curve has thousands
    /// of spans, its samples tens of thousands a point otherwise).
    pub fn spline_samples(&self, lo: f64, hi: f64) -> Vec<(f64, P3)> {
        let Curve::Nurbs(n) = self else {
            return Vec::new();
        };
        let spans = 1 + n.breaks_in(lo, hi, 0.0).len();
        let each = (2 * n.degree + 2).min(CLOSEST_SAMPLES / spans).max(4);
        let mut samples: Vec<(f64, P3)> = Vec::new();
        let knots = self.pieces(lo, hi);
        for w in knots.windows(2) {
            for i in 0..each {
                let t = w[0] + (w[1] - w[0]) * i as f64 / each as f64;
                samples.push((t, self.point(t)));
            }
        }
        samples.push((hi, self.point(hi)));
        samples
    }

    /// [`Self::closest`] of a spline over [lo, hi] from its [`Self::spline_samples`] there:
    /// the same point, to the bit.
    pub fn closest_spline(&self, p: &P3, lo: f64, hi: f64, at: &[(f64, P3)]) -> f64 {
        let samples: Vec<(f64, f64)> = at
            .iter()
            .map(|(t, q)| (*t, (q - p).norm_squared()))
            .collect();
        // Polished from the nearest sample, and from the next nearest local minimum of
        // the samples' distances where there is one within a few times the nearest's:
        // a closed curve's two ends are one point, the nearest sample at either end
        // alike, while the curve's nearest point lies just before the other end.
        let best = samples
            .iter()
            .copied()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((lo, 0.0));
        let t = self.closest_polished(p, lo, hi, best.0);
        let mut out = (t, (self.point(t) - p).norm_squared());
        let n = samples.len();
        for i in 0..n {
            let d = samples[i].1;
            let minimum =
                (i == 0 || samples[i - 1].1 >= d) && (i + 1 == n || samples[i + 1].1 >= d);
            if !minimum || samples[i].0 == best.0 || d > 4.0 * best.1 + 1e-300 {
                continue;
            }
            let t = self.closest_polished(p, lo, hi, samples[i].0);
            let e = (self.point(t) - p).norm_squared();
            if e < out.1 {
                out = (t, e);
            }
        }
        out.0
    }

    /// Samples over [t0, t1] (none for lines and circles) to give [`Self::closest_from`] when
    /// projecting many points onto one range: taken once, where [`Self::closest`] takes its
    /// own each call.
    pub fn closest_samples(&self, t0: f64, t1: f64) -> [P3; CLOSEST_SAMPLES + 1] {
        let mut out = [P3::origin(); CLOSEST_SAMPLES + 1];
        if !matches!(self, Curve::Line { .. } | Curve::Circle { .. }) {
            for (i, q) in out.iter_mut().enumerate() {
                *q = self.point(t0 + (t1 - t0) * i as f64 / CLOSEST_SAMPLES as f64);
            }
        }
        out
    }

    /// [`Self::closest`] from samples over [t0, t1] taken already ([`Self::closest_samples`]
    /// of the same range): the same nearest point (lines and circles to the bit; the others
    /// start from these samples, not `closest`'s own, and are polished the same).
    pub fn closest_from(&self, p: &P3, t0: f64, t1: f64, samples: &[P3]) -> f64 {
        match self {
            Curve::Line { .. } | Curve::Circle { .. } => self.closest(p, t0, t1),
            _ => {
                // Sample then Newton.
                let n = CLOSEST_SAMPLES;
                let mut best = (f64::INFINITY, t0);
                for (i, q) in samples.iter().enumerate().take(n + 1) {
                    let t = t0 + (t1 - t0) * i as f64 / n as f64;
                    let d = (q - p).norm_squared();
                    if d < best.0 {
                        best = (d, t);
                    }
                }
                self.closest_polished(p, t0, t1, best.1)
            }
        }
    }

    /// The parameter of the point nearest `p` from `start`, by Newton's method on the
    /// distance's slope, kept between `t0` and `t1`.
    fn closest_polished(&self, p: &P3, t0: f64, t1: f64, start: f64) -> f64 {
        let mut t = start;
        for _ in 0..30 {
            let (q, d1, d2) = self.d2(t);
            let r = q - p;
            let f = r.dot(&d1);
            let df = d1.norm_squared() + r.dot(&d2);
            // (Where the distance curves downwards, a Newton step runs to its largest: a
            // step down its slope instead, the tangent's length a unit.)
            let df = if df > tol::TINY {
                df
            } else {
                d1.norm_squared()
            };
            if df < tol::TINY {
                break;
            }
            let nt = (t - f / df).clamp(t0, t1);
            if (nt - t).abs() < 1e-15 * (1.0 + t.abs()) {
                t = nt;
                break;
            }
            t = nt;
        }
        t
    }

    /// Parameters along [t0, t1] dividing the curve so the chord deviates at most `defl` and
    /// the tangent turns at most `ang` per step. Includes both ends.
    pub fn sample_params(&self, t0: f64, t1: f64, defl: f64, ang: f64) -> Vec<f64> {
        match self {
            Curve::Line { .. } => vec![t0, t1],
            Curve::Circle { r, .. } => {
                let step = arc_step(*r, defl, ang);
                let n = ((t1 - t0).abs() / step).ceil().max(1.0) as usize;
                (0..=n)
                    .map(|i| t0 + (t1 - t0) * i as f64 / n as f64)
                    .collect()
            }
            _ => {
                // Bound the curvature on each piece by sampling.
                let pieces = self.pieces(t0, t1);
                let mut out = vec![t0];
                for w in pieces.windows(2) {
                    let (a, b) = (w[0], w[1]);
                    let m = 16;
                    let mut kmax: f64 = 0.0;
                    let mut speed: f64 = 0.0;
                    for i in 0..=m {
                        let t = a + (b - a) * i as f64 / m as f64;
                        let (_, d1, d2) = self.d2(t);
                        let s = d1.norm();
                        speed = speed.max(s);
                        if s > tol::TINY {
                            kmax = kmax.max(d1.cross(&d2).norm() / (s * s * s));
                        }
                    }
                    let len = self.length(a, b);
                    let n = if kmax < tol::ROUNDOFF_FINE {
                        1
                    } else {
                        let step = arc_step(1.0 / kmax, defl, ang);
                        ((len * kmax / step).ceil() as usize).max(1)
                    };
                    let n = n.max(if speed > 0.0 { 2 } else { 1 }).min(4096);
                    for i in 1..=n {
                        out.push(a + (b - a) * i as f64 / n as f64);
                    }
                }
                out
            }
        }
    }

    /// [`Curve::sample_params`] for a mesh's edges, whose segments are refined to the chord and
    /// the faces' normals afterwards: a B-spline's samples as its pieces need them by their
    /// curvature (bounded from 16 points on each), spread along the curve between its corners
    /// (knots as many as its degree, always samples), not two or more on every piece. A fitted
    /// intersection curve of 450 pieces had 900 samples where a few dozen meet the chord.
    pub fn mesh_params(&self, t0: f64, t1: f64, defl: f64, ang: f64) -> Vec<f64> {
        let pieces = self.pieces(t0, t1);
        // (Few pieces: each sampled as before, two or more each; a closed face's seam, one
        // straight piece, takes a sample between its ends.)
        let Curve::Nurbs(c) = self else {
            return self.sample_params(t0, t1, defl, ang);
        };
        if pieces.len() <= 9 {
            return self.sample_params(t0, t1, defl, ang);
        }
        let need: Vec<f64> = pieces
            .windows(2)
            .map(|w| {
                let (a, b) = (w[0], w[1]);
                let m = 16;
                let mut kmax: f64 = 0.0;
                for i in 0..=m {
                    let t = a + (b - a) * i as f64 / m as f64;
                    let (_, d1, d2) = self.d2(t);
                    let s = d1.norm();
                    if s > tol::TINY {
                        kmax = kmax.max(d1.cross(&d2).norm() / (s * s * s));
                    }
                }
                if kmax < tol::ROUNDOFF_FINE {
                    0.0
                } else {
                    self.length(a, b) * kmax / arc_step(1.0 / kmax, defl, ang)
                }
            })
            .collect();
        let corner = |t: f64| {
            c.knots
                .iter()
                .filter(|&&k| (k - t).abs() <= tol::ROUNDOFF_FINE)
                .count()
                >= c.degree
        };
        let mut out = vec![t0];
        let mut start = 0;
        for end in 1..pieces.len() {
            if end + 1 < pieces.len() && !corner(pieces[end]) {
                continue;
            }
            // The run of pieces start..end: as many segments as their needs add up to, two at
            // least, at equal shares of the need.
            let total: f64 = need[start..end].iter().sum();
            let n = (total.ceil() as usize).clamp(2, 1 << 20);
            let (mut j, mut below) = (start, 0.0);
            for k in 1..n {
                let target = total * k as f64 / n as f64;
                while j + 1 < end && below + need[j] < target {
                    below += need[j];
                    j += 1;
                }
                // (A straight run: its pieces' ends evenly.)
                let f = if total <= 0.0 {
                    let x = (end - start) as f64 * k as f64 / n as f64;
                    j = start + (x.floor() as usize).min(end - start - 1);
                    x - (j - start) as f64
                } else if need[j] > 0.0 {
                    ((target - below) / need[j]).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                out.push(pieces[j] + (pieces[j + 1] - pieces[j]) * f);
            }
            out.push(pieces[end]);
            start = end;
        }
        out
    }

    /// The same geometry with t ↦ −t (line, circle, ellipse) or a reversed NURBS; returns the new
    /// curve and the map of the old range [t0, t1] onto the new one.
    pub fn reversed(&self, t0: f64, t1: f64) -> (Curve, f64, f64) {
        match self {
            Curve::Line { o, d } => (Curve::Line { o: *o, d: -d }, -t1, -t0),
            Curve::Circle { c, x, y, r } => (
                Curve::Circle {
                    c: *c,
                    x: *x,
                    y: -y,
                    r: *r,
                },
                -t1,
                -t0,
            ),
            Curve::Ellipse { c, x, y, a, b } => (
                Curve::Ellipse {
                    c: *c,
                    x: *x,
                    y: -y,
                    a: *a,
                    b: *b,
                },
                -t1,
                -t0,
            ),
            Curve::Nurbs(n) => {
                let k0 = n.knots[0];
                let k1 = n.knots[n.knots.len() - 1];
                (
                    Curve::Nurbs(Arc::new(n.reversed())),
                    k0 + k1 - t1,
                    k0 + k1 - t0,
                )
            }
        }
    }

    /// A NURBS curve exactly representing this curve on [t0, t1] (circles and ellipses as
    /// rational quadratics), parametrized on [t0, t1] (not arc-length equivalent for conics).
    pub fn to_nurbs(&self, t0: f64, t1: f64) -> NurbsCurve {
        match self {
            Curve::Line { .. } => {
                NurbsCurve::bezier(&[self.point(t0), self.point(t1)], &[1.0, 1.0]).reparam(t0, t1)
            }
            Curve::Circle { c, x, y, r } => conic_nurbs(*c, x * *r, y * *r, t0, t1),
            Curve::Ellipse { c, x, y, a, b } => conic_nurbs(*c, x * *a, y * *b, t0, t1),
            Curve::Nurbs(n) => n.piece(t0, t1),
        }
    }

    /// [`Self::to_nurbs`] of a B-spline the old way, the whole curve split (to check
    /// [`NurbsCurve::piece`] against).
    #[cfg(test)]
    fn to_nurbs_whole(&self, t0: f64, t1: f64) -> NurbsCurve {
        match self {
            Curve::Nurbs(n) => {
                let (a, b) = n.range();
                let mut c = (**n).clone();
                if t0 > a + tol::ROUNDOFF_FINE
                    && let Ok((_, r)) = c.split(t0)
                {
                    c = r;
                }
                if t1 < b - tol::ROUNDOFF_FINE
                    && let Ok((l, _)) = c.split(t1)
                {
                    c = l;
                }
                c
            }
            _ => self.to_nurbs(t0, t1),
        }
    }
}

fn adaptive_len(c: &Curve, a: f64, b: f64, depth: usize) -> f64 {
    let f = |t: f64| c.tangent(t).norm();
    let g8 = integrate(a, b, 1, &GAUSS8, f);
    let g16 = integrate(a, b, 1, &GAUSS16, f);
    // (Below the rounding noise of the curve's coordinates the two rules can't agree better: a
    // short B-spline far from the origin would otherwise subdivide to the depth limit.)
    let noise = 1e3 * f64::EPSILON * c.point(0.5 * (a + b)).coords.norm();
    if (g8 - g16).abs() < (1e-13 * g16.abs().max(tol::ROUNDOFF)).max(noise) || depth > 12 {
        g16
    } else {
        let m = (a + b) * 0.5;
        adaptive_len(c, a, m, depth + 1) + adaptive_len(c, m, b, depth + 1)
    }
}

/// The angle step for an arc of radius r to stay within `defl` and `ang`.
/// The angle step along an arc of radius r: within `defl` of it, and the chords turning by at
/// most half of `ang` (the mesh's area then stays within ~3e-4 of the exact one at 5°).
pub fn arc_step(r: f64, defl: f64, ang: f64) -> f64 {
    let d = if defl < r {
        2.0 * (1.0 - defl / r).acos()
    } else {
        PI / 2.0
    };
    d.min(ang * 0.5).max(1e-3)
}

/// Puts an angle into the range [t0, t1] modulo 2π when it fits, else the nearer end.
pub fn clamp_periodic(a: f64, t0: f64, t1: f64) -> f64 {
    let a = wrap(a, t0, TAU);
    if a <= t1 + tol::ROUNDOFF_FINE {
        return a.min(t1);
    }
    // Outside: nearest end (angularly).
    let d0 = (a - (t0 + TAU)).abs();
    let d1 = (a - t1).abs();
    if d0 < d1 { t0 } else { t1 }
}

/// A rational quadratic B-spline for `c + cos t·x + sin t·y` on [t0, t1], parametrized on
/// [t0, t1] by angle at the arc joints.
pub(crate) fn conic_nurbs(c: P3, x: V3, y: V3, t0: f64, t1: f64) -> NurbsCurve {
    let sweep = t1 - t0;
    let n = ((sweep.abs() / (PI / 2.0)).ceil() as usize).max(1);
    let dt = sweep / n as f64;
    let w = (dt / 2.0).cos();
    let pt = |t: f64| c + x * t.cos() + y * t.sin();
    let mut cps = Vec::new();
    let mut knots = vec![t0; 3];
    for i in 0..n {
        let a = t0 + dt * i as f64;
        let b = a + dt;
        let m = (a + b) / 2.0;
        if i == 0 {
            cps.push(super::nurbs::hom(&pt(a), 1.0));
        }
        let mid = c + (x * m.cos() + y * m.sin()) / w;
        cps.push(super::nurbs::hom(&mid, w));
        cps.push(super::nurbs::hom(&pt(b), 1.0));
        if i + 1 < n {
            knots.push(b);
            knots.push(b);
        }
    }
    knots.extend([t1; 3]);
    NurbsCurve {
        degree: 2,
        knots,
        cps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A B-spline's piece from the spans about its range ([`NurbsCurve::piece`]) is the whole
    /// curve's split there, to the bit: curves of degrees 1 to 5, rational and not, with
    /// repeated inner knots, cut at random points, at knots, a hair from them and from the ends,
    /// and outside the curve.
    #[test]
    fn a_piece_of_a_b_spline_is_the_whole_curve_split() {
        use super::super::nurbs::{H, NurbsCurve};
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut cases = 0;
        for p in 1..=5usize {
            for rational in [false, true] {
                for _ in 0..12 {
                    let n = p + 1 + (rnd() * 20.0) as usize;
                    let mut inner: Vec<f64> = (0..n - p).map(|_| rnd() * 10.0).collect();
                    inner.sort_by(f64::total_cmp);
                    // (Some knots doubled, up to the degree.)
                    for i in 1..inner.len() {
                        if p > 1 && rnd() < 0.2 {
                            inner[i] = inner[i - 1];
                        }
                    }
                    let mut knots = vec![0.0; p + 1];
                    knots.extend(inner.iter().map(|k| k.clamp(1e-3, 10.0 - 1e-3)));
                    knots.extend(vec![10.0; p + 1]);
                    let cps: Vec<H> = (0..=n)
                        .map(|_| {
                            let w = if rational { 0.5 + rnd() } else { 1.0 };
                            H::new(rnd() * w, rnd() * w, rnd() * w, w)
                        })
                        .collect();
                    let c = Curve::Nurbs(std::sync::Arc::new(NurbsCurve {
                        degree: p,
                        knots: knots.clone(),
                        cps,
                    }));
                    let mut at: Vec<f64> = vec![0.0, 10.0, 1e-13, 10.0 - 1e-13, -1.0, 11.0];
                    for k in &knots {
                        at.extend([*k, k + 1e-13, k - 1e-13, k + 1e-9]);
                    }
                    for _ in 0..8 {
                        at.push(rnd() * 10.0);
                    }
                    for &t0 in &at {
                        for &t1 in &at {
                            if t0 > t1 && rnd() < 0.9 {
                                continue;
                            }
                            let (new, old) = (c.to_nurbs(t0, t1), c.to_nurbs_whole(t0, t1));
                            assert_eq!(
                                (new.knots, new.cps),
                                (old.knots, old.cps),
                                "degree {p}, {t0}..{t1}"
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert!(cases > 10_000, "{cases}");
    }

    /// A mesh's samples of a B-spline of many pieces (a fitted circle, 200 of them) follow its
    /// curvature, not its pieces: far fewer than two a piece, its ends kept, the gaps even.
    #[test]
    fn mesh_samples_of_a_curve_of_many_pieces() {
        let n = 200;
        let pts: Vec<P3> = (0..=n)
            .map(|i| {
                let a = PI * i as f64 / n as f64;
                P3::new(5.0 * a.cos(), 5.0 * a.sin(), 0.0)
            })
            .collect();
        let params: Vec<f64> = (0..=n).map(|i| i as f64 / n as f64).collect();
        let c = Curve::Nurbs(std::sync::Arc::new(
            super::super::nurbs::NurbsCurve::interpolate(&pts, &params, 3, None, None),
        ));
        let (old, new) = (
            c.sample_params(0.0, 1.0, 0.01, 0.3),
            c.mesh_params(0.0, 1.0, 0.01, 0.3),
        );
        assert!(old.len() > n, "{} samples before", old.len());
        // (Half a turn of radius 5 within 0.01 and 0.3 rad: about 11 segments.)
        assert!(new.len() < 40 && new.len() > 8, "{} samples", new.len());
        assert_eq!((new[0], *new.last().unwrap()), (0.0, 1.0));
        let gaps: Vec<f64> = new.windows(2).map(|w| w[1] - w[0]).collect();
        let (lo, hi) = gaps
            .iter()
            .fold((f64::INFINITY, 0.0f64), |(a, b), &g| (a.min(g), b.max(g)));
        assert!(hi < 1.5 * lo, "gaps {lo}..{hi}");
    }

    /// Projections from samples taken once answer as [`Curve::closest`], and the chord bound
    /// of [`Curve::longer_than`] as the length, on a wavy B-spline, an ellipse and a line.
    #[test]
    fn presampled_closest_and_length_bound_match() {
        let poles: Vec<P3> = (0..9)
            .map(|i| {
                P3::new(
                    i as f64,
                    (i as f64 * 1.3).sin() * 2.0,
                    (i as f64 * 0.7).cos(),
                )
            })
            .collect();
        let curves = [
            Curve::nurbs(NurbsCurve::interpolate(
                &poles,
                &(0..9).map(|i| i as f64 / 8.0).collect::<Vec<_>>(),
                3,
                None,
                None,
            )),
            Curve::Ellipse {
                c: P3::new(1.0, 2.0, 3.0),
                x: V3::x(),
                y: V3::z(),
                a: 5.0,
                b: 2.0,
            },
            Curve::Line {
                o: P3::origin(),
                d: V3::new(0.6, 0.8, 0.0),
            },
        ];
        for c in &curves {
            for (t0, t1) in [(0.0, 1.0), (0.2, 0.65), (0.0, 0.001)] {
                let samples = c.closest_samples(t0, t1);
                for k in 0..50 {
                    let p = P3::new(
                        -2.0 + 0.23 * k as f64,
                        3.0 - 0.17 * k as f64,
                        (k as f64).sin(),
                    );
                    let (own, given) =
                        (c.closest(&p, t0, t1), c.closest_from(&p, t0, t1, &samples));
                    if matches!(c, Curve::Line { .. }) {
                        assert_eq!(own.to_bits(), given.to_bits());
                    }
                    let (d0, d1) = ((c.point(own) - p).norm(), (c.point(given) - p).norm());
                    assert!((d0 - d1).abs() < 1e-9, "{d0} against {d1}");
                }
                for l in [1e-4, 1e-3, 0.5, 3.0, 50.0] {
                    assert_eq!(
                        c.longer_than(t0, t1, l),
                        c.length(t0, t1) > l,
                        "{c:?} {t0} {t1} {l}"
                    );
                }
            }
        }
    }

    #[test]
    fn circle_length_and_closest() {
        let c = Curve::Circle {
            c: P3::origin(),
            x: V3::x(),
            y: V3::y(),
            r: 10.0,
        };
        assert!((c.length(0.0, TAU) - TAU * 10.0).abs() < 1e-12);
        let t = c.closest(&P3::new(0.0, -5.0, 1.0), 0.0, TAU);
        assert!((t - 1.5 * PI).abs() < 1e-12);
    }

    #[test]
    fn ellipse_length() {
        let e = Curve::Ellipse {
            c: P3::origin(),
            x: V3::x(),
            y: V3::y(),
            a: 30.0,
            b: 20.0,
        };
        // Ramanujan II approximation is accurate to ~1e-9 relative here.
        let (a, b) = (30.0f64, 20.0f64);
        let h = ((a - b) / (a + b)).powi(2);
        let ram = PI * (a + b) * (1.0 + 3.0 * h / (10.0 + (4.0 - 3.0 * h).sqrt()));
        assert!((e.length(0.0, TAU) - ram).abs() < 1e-6);
    }

    #[test]
    fn conic_nurbs_matches() {
        let c = Curve::Circle {
            c: P3::new(1.0, 2.0, 3.0),
            x: V3::x(),
            y: V3::z(),
            r: 4.0,
        };
        let n = c.to_nurbs(0.3, 5.0);
        for i in 0..=20 {
            let t = 0.3 + 4.7 * i as f64 / 20.0;
            let p = n.point(t);
            assert!(((p - P3::new(1.0, 2.0, 3.0)).norm() - 4.0).abs() < 1e-12);
        }
        assert!((n.point(0.3) - c.point(0.3)).norm() < 1e-12);
        assert!((n.point(5.0) - c.point(5.0)).norm() < 1e-12);
    }
}
