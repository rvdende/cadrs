//! Curves and surfaces of a body, and their evaluation (all lengths in metres).
//!
//! Parameterisations (the STEP ones, so pcurves carry over):
//! - circle `c + r(cos t x + sin t y)`, `y = n × x`; ellipse the same with `r1` on x, `r2` on y
//! - plane `(u, v)` along `x` and `n × x`; cylinder `u` the angle from `x` about `a`, `v` along
//!   `a`; cone radius `r` at `p` growing by `tan(angle)` along `+a`, `v` along the generator;
//!   sphere `u` longitude, `v` latitude; torus `u` round `a`, `v` round the tube
//! - swept `curve(u) + v d`; spun `curve(v)` turned by `u` about `(c, a)`; offset
//!   `basis(u, v) + d · normal`
//!
//! The natural normal is `∂u × ∂v`: `n` on a plane, outward on the analytic solids of
//! revolution. Ported from solidworks-converters `src/geom/eval.js` (Apache-2.0).

pub type V3 = [f64; 3];

#[inline]
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
pub fn mul(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
#[inline]
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
#[inline]
pub fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}
#[inline]
pub fn unit(a: V3) -> V3 {
    let m = norm(a);
    if m > 0.0 { mul(a, 1.0 / m) } else { [0.0; 3] }
}
#[inline]
pub fn dist(a: V3, b: V3) -> f64 {
    norm(sub(a, b))
}
/// Rodrigues rotation of `q` about unit axis `a` by `t`.
pub fn rotate(q: V3, a: V3, t: f64) -> V3 {
    let (s, c) = t.sin_cos();
    add(
        add(mul(q, c), mul(cross(a, q), s)),
        mul(a, dot(a, q) * (1.0 - c)),
    )
}

pub const TAU: f64 = std::f64::consts::TAU;
pub const PI: f64 = std::f64::consts::PI;

pub fn modp(x: f64, m: f64) -> f64 {
    ((x % m) + m) % m
}

/// A B-spline curve (3D, or 2D with z = 0 for a pcurve).
#[derive(Debug, Clone)]
pub struct BCurve {
    pub degree: usize,
    pub ctrl: Vec<V3>,
    pub weights: Option<Vec<f64>>,
    pub knots: Vec<f64>,
    pub closed: bool,
    pub periodic: bool,
    pub dim: usize,
}

/// A B-spline surface, `ctrl[u][v]`.
#[derive(Debug, Clone)]
pub struct BSurf {
    pub du: usize,
    pub dv: usize,
    pub ctrl: Vec<Vec<V3>>,
    pub weights: Option<Vec<Vec<f64>>>,
    pub ku: Vec<f64>,
    pub kv: Vec<f64>,
    pub u_periodic: bool,
    pub v_periodic: bool,
    pub u_closed: bool,
    pub v_closed: bool,
    /// The grid a foot search starts from, computed once: (u, v, point).
    pub grid: std::sync::OnceLock<Vec<(f64, f64, V3)>>,
}

impl BSurf {
    fn wraps_u(&self) -> bool {
        self.u_periodic || self.u_closed
    }
    fn wraps_v(&self) -> bool {
        self.v_periodic || self.v_closed
    }
    pub fn range(&self) -> [[f64; 2]; 2] {
        [
            [self.ku[self.du], self.ku[self.ctrl.len()]],
            [self.kv[self.dv], self.kv[self.ctrl[0].len()]],
        ]
    }
}

pub type CurveId = usize;
pub type SurfId = usize;

/// The end of an intersection curve.
#[derive(Debug, Clone)]
pub struct Limit {
    pub kind: char,
    pub hvec: Vec<V3>,
}

#[derive(Debug, Clone)]
pub enum Curve {
    Line {
        p: V3,
        d: V3,
    },
    Circle {
        c: V3,
        n: V3,
        x: V3,
        r: f64,
    },
    Ellipse {
        c: V3,
        n: V3,
        x: V3,
        r1: f64,
        r2: f64,
    },
    BSpline(BCurve),
    /// A parameter range of `basis`, which runs with the curve when `basis_sense` is +1.
    Trimmed {
        basis: CurveId,
        basis_sense: f64,
        t0: f64,
        t1: f64,
    },
    /// `surface(c2(t))`, c2 a 2D B-spline in the surface's (u, v).
    SpCurve {
        surface: SurfId,
        c2: BCurve,
        tolerance: f64,
    },
    /// Where two surfaces meet, through the chart's points.
    Intersection {
        surfaces: [SurfId; 2],
        chart: Vec<V3>,
        chordal: f64,
        start: Option<Limit>,
        end: Option<Limit>,
    },
}

#[derive(Debug, Clone)]
pub enum SurfKind {
    Plane {
        p: V3,
        n: V3,
        x: V3,
    },
    Cylinder {
        p: V3,
        a: V3,
        x: V3,
        r: f64,
    },
    Cone {
        p: V3,
        a: V3,
        x: V3,
        r: f64,
        angle: f64,
    },
    Sphere {
        c: V3,
        a: V3,
        x: V3,
        r: f64,
    },
    Torus {
        c: V3,
        a: V3,
        x: V3,
        big: f64,
        r: f64,
    },
    BSpline(BSurf),
    Swept {
        curve: CurveId,
        d: V3,
    },
    Spun {
        curve: CurveId,
        c: V3,
        a: V3,
    },
    Offset {
        basis: SurfId,
        d: f64,
    },
    /// A rolling-ball blend between two surfaces along `spine`.
    Blend {
        blend_type: char,
        surfaces: [SurfId; 2],
        senses: [f64; 2],
        spine: CurveId,
        spine_sense: f64,
        range: [f64; 2],
        start: Option<Limit>,
        end: Option<Limit>,
    },
    BlendBound {
        boundary: i64,
        blend: SurfId,
    },
}

#[derive(Debug, Clone)]
pub struct Surface {
    pub kind: SurfKind,
    /// −1 when the file's surface sense is `-` (the face's outward side is then reversed once).
    pub sense: f64,
    /// The Parasolid node id (for reports), 0 for made ones.
    pub node: i64,
    /// A B-spline we fitted (its parameterisation is ours).
    pub fitted: bool,
}

/// Every curve and surface of a body, by id.
#[derive(Debug, Clone, Default)]
pub struct Geo {
    pub curves: Vec<Curve>,
    pub surfaces: Vec<Surface>,
}

/// A point with first derivatives.
#[derive(Debug, Clone, Copy)]
pub struct SurfPt {
    pub p: V3,
    pub du: V3,
    pub dv: V3,
}

// ---------------- B-splines ----------------

fn span(knots: &[f64], degree: usize, n: usize, mut t: f64) -> usize {
    let (lo, hi) = (knots[degree], knots[n]);
    if t >= hi {
        t = hi;
    }
    if t <= lo {
        t = lo;
    }
    if t == hi {
        let mut k = n - 1;
        while k > degree && knots[k] == knots[k + 1] {
            k -= 1;
        }
        return k;
    }
    let (mut a, mut b) = (degree, n);
    while b - a > 1 {
        let m = (a + b) / 2;
        if t < knots[m] { b = m } else { a = m }
    }
    a
}

/// The highest B-spline degree read (Parasolid's limit is lower); basis arrays live on the stack.
pub const MAX_DEGREE: usize = 32;
/// Basis arrays: `M` = degree + 1 at most (8 for the usual degrees, 33 for any).
const SMALL: usize = 8;
const BIG: usize = MAX_DEGREE + 1;

/// Nonzero basis functions of degree p on span k (The NURBS Book A2.2).
fn basis_funs<const M: usize>(knots: &[f64], p: usize, k: usize, t: f64) -> [f64; M] {
    let mut n = [0.0; M];
    let mut left = [0.0; M];
    let mut right = [0.0; M];
    n[0] = 1.0;
    for j in 1..=p {
        left[j] = t - knots[k + 1 - j];
        right[j] = knots[k + j] - t;
        let mut saved = 0.0;
        for r in 0..j {
            let den = right[r + 1] + left[j - r];
            let temp = if den != 0.0 { n[r] / den } else { 0.0 };
            n[r] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        n[j] = saved;
    }
    n
}

/// Basis values and first derivatives for functions k−p … k.
fn basis<const M: usize>(knots: &[f64], p: usize, k: usize, t: f64) -> ([f64; M], [f64; M]) {
    let b = basis_funs::<M>(knots, p, k, t);
    let mut d = [0.0; M];
    if p == 0 {
        return (b, d);
    }
    let m = basis_funs::<M>(knots, p - 1, k, t);
    for j in 0..=p {
        let i = k + j - p;
        let mut x = 0.0;
        if j >= 1 {
            let den = knots[i + p] - knots[i];
            if den != 0.0 {
                x += m[j - 1] / den;
            }
        }
        if j < p {
            let den = knots[i + p + 1] - knots[i + 1];
            if den != 0.0 {
                x -= m[j] / den;
            }
        }
        d[j] = p as f64 * x;
    }
    (b, d)
}

/// Basis values with first and second derivatives for functions k−p … k (The NURBS Book A2.3).
fn ders2<const M: usize>(knots: &[f64], p: usize, k: usize, t: f64) -> [[f64; M]; 3] {
    let mut ndu = [[0.0f64; M]; M];
    let mut left = [0.0; M];
    let mut right = [0.0; M];
    ndu[0][0] = 1.0;
    for j in 1..=p {
        left[j] = t - knots[k + 1 - j];
        right[j] = knots[k + j] - t;
        let mut saved = 0.0;
        for r in 0..j {
            ndu[j][r] = right[r + 1] + left[j - r];
            let temp = if ndu[j][r] != 0.0 {
                ndu[r][j - 1] / ndu[j][r]
            } else {
                0.0
            };
            ndu[r][j] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        ndu[j][j] = saved;
    }
    let mut out = [[0.0; M]; 3];
    for j in 0..=p {
        out[0][j] = ndu[j][p];
    }
    let n = 2.min(p);
    let mut a = [[0.0f64; M]; 2];
    for r in 0..=p {
        let (mut s1, mut s2) = (0usize, 1usize);
        a[0][0] = 1.0;
        for kk in 1..=n {
            let mut d = 0.0;
            let rk = r as isize - kk as isize;
            let pk = p - kk;
            if r >= kk {
                let den = ndu[pk + 1][rk as usize];
                a[s2][0] = if den != 0.0 { a[s1][0] / den } else { 0.0 };
                d = a[s2][0] * ndu[rk as usize][pk];
            }
            let j1 = if rk >= -1 { 1 } else { (-rk) as usize };
            let j2 = if r as isize - 1 <= pk as isize {
                kk - 1
            } else {
                p - r
            };
            for j in j1..=j2 {
                let den = ndu[pk + 1][(rk + j as isize) as usize];
                a[s2][j] = if den != 0.0 {
                    (a[s1][j] - a[s1][j - 1]) / den
                } else {
                    0.0
                };
                d += a[s2][j] * ndu[(rk + j as isize) as usize][pk];
            }
            if r <= pk {
                let den = ndu[pk + 1][r];
                a[s2][kk] = if den != 0.0 {
                    -a[s1][kk - 1] / den
                } else {
                    0.0
                };
                d += a[s2][kk] * ndu[r][pk];
            }
            out[kk][r] = d;
            std::mem::swap(&mut s1, &mut s2);
        }
    }
    let mut f = p as f64;
    for (kk, row) in out.iter_mut().enumerate().take(n + 1).skip(1) {
        for x in row.iter_mut().take(p + 1) {
            *x *= f;
        }
        f *= (p - kk) as f64;
    }
    out
}

/// A surface point with first and second derivatives.
#[derive(Debug, Clone, Copy)]
pub struct SurfD2 {
    pub p: V3,
    pub du: V3,
    pub dv: V3,
    pub duu: V3,
    pub duv: V3,
    pub dvv: V3,
}

impl BCurve {
    pub fn range(&self) -> [f64; 2] {
        [self.knots[self.degree], self.knots[self.ctrl.len()]]
    }
    /// Point and derivative.
    pub fn eval(&self, t: f64) -> (V3, V3) {
        if self.degree < SMALL {
            self.eval_m::<SMALL>(t)
        } else {
            self.eval_m::<BIG>(t)
        }
    }
    fn eval_m<const M: usize>(&self, t: f64) -> (V3, V3) {
        let n = self.ctrl.len();
        let k = span(&self.knots, self.degree, n, t);
        let (b, d) = basis::<M>(&self.knots, self.degree, k, t);
        let (mut p, mut dp, mut w, mut dw) = ([0.0; 3], [0.0; 3], 0.0, 0.0);
        for j in 0..=self.degree {
            let i = k + j - self.degree;
            let wi = self.weights.as_ref().map_or(1.0, |w| w[i]);
            p = add(p, mul(self.ctrl[i], b[j] * wi));
            dp = add(dp, mul(self.ctrl[i], d[j] * wi));
            w += b[j] * wi;
            dw += d[j] * wi;
        }
        let p = mul(p, 1.0 / w);
        (p, mul(sub(dp, mul(p, dw)), 1.0 / w))
    }
    pub fn is_open(&self) -> bool {
        !self.closed && !self.periodic
    }
}

impl BSurf {
    fn core(&self, u: f64, v: f64) -> SurfPt {
        if self.du.max(self.dv) < SMALL {
            self.core_m::<SMALL>(u, v)
        } else {
            self.core_m::<BIG>(u, v)
        }
    }
    fn core_m<const M: usize>(&self, u: f64, v: f64) -> SurfPt {
        let (nu, nv) = (self.ctrl.len(), self.ctrl[0].len());
        let (ku, kv) = (
            span(&self.ku, self.du, nu, u),
            span(&self.kv, self.dv, nv, v),
        );
        let (bu, du) = basis::<M>(&self.ku, self.du, ku, u);
        let (bv, dv) = basis::<M>(&self.kv, self.dv, kv, v);
        let (mut p, mut pu, mut pv, mut w, mut wu, mut wv) =
            ([0.0; 3], [0.0; 3], [0.0; 3], 0.0, 0.0, 0.0);
        for a in 0..=self.du {
            for b in 0..=self.dv {
                let (i, j) = (ku + a - self.du, kv + b - self.dv);
                let wt = self.weights.as_ref().map_or(1.0, |w| w[i][j]);
                let q = self.ctrl[i][j];
                let f = bu[a] * bv[b] * wt;
                let fu = du[a] * bv[b] * wt;
                let fv = bu[a] * dv[b] * wt;
                p = add(p, mul(q, f));
                pu = add(pu, mul(q, fu));
                pv = add(pv, mul(q, fv));
                w += f;
                wu += fu;
                wv += fv;
            }
        }
        let p = mul(p, 1.0 / w);
        SurfPt {
            p,
            du: mul(sub(pu, mul(p, wu)), 1.0 / w),
            dv: mul(sub(pv, mul(p, wv)), 1.0 / w),
        }
    }
    /// Point with first and second derivatives inside the knot range (rational by the quotient
    /// rule on S = A / w).
    pub fn core_d2(&self, u: f64, v: f64) -> SurfD2 {
        if self.du.max(self.dv) < SMALL {
            self.core_d2_m::<SMALL>(u, v)
        } else {
            self.core_d2_m::<BIG>(u, v)
        }
    }
    #[allow(clippy::needless_range_loop)]
    fn core_d2_m<const M: usize>(&self, u: f64, v: f64) -> SurfD2 {
        let (nu, nv) = (self.ctrl.len(), self.ctrl[0].len());
        let (ku, kv) = (
            span(&self.ku, self.du, nu, u),
            span(&self.kv, self.dv, nv, v),
        );
        let bu = ders2::<M>(&self.ku, self.du, ku, u);
        let bv = ders2::<M>(&self.kv, self.dv, kv, v);
        // A (homogeneous) and w with derivatives: index [du order][dv order]
        let mut a = [[[0.0f64; 3]; 3]; 3];
        let mut w = [[0.0f64; 3]; 3];
        for i in 0..=self.du {
            for j in 0..=self.dv {
                let (ci, cj) = (ku + i - self.du, kv + j - self.dv);
                let wt = self.weights.as_ref().map_or(1.0, |w| w[ci][cj]);
                let q = self.ctrl[ci][cj];
                for (x, y) in [(0, 0), (1, 0), (0, 1), (2, 0), (1, 1), (0, 2)] {
                    let f = bu[x][i] * bv[y][j] * wt;
                    a[x][y] = add(a[x][y], mul(q, f));
                    w[x][y] += f;
                }
            }
        }
        let iw = 1.0 / w[0][0];
        let p = mul(a[0][0], iw);
        let su = mul(sub(a[1][0], mul(p, w[1][0])), iw);
        let sv = mul(sub(a[0][1], mul(p, w[0][1])), iw);
        let suu = mul(
            sub(sub(a[2][0], mul(su, 2.0 * w[1][0])), mul(p, w[2][0])),
            iw,
        );
        let svv = mul(
            sub(sub(a[0][2], mul(sv, 2.0 * w[0][1])), mul(p, w[0][2])),
            iw,
        );
        let suv = mul(
            sub(
                sub(sub(a[1][1], mul(su, w[0][1])), mul(sv, w[1][0])),
                mul(p, w[1][1]),
            ),
            iw,
        );
        SurfD2 {
            p,
            du: su,
            dv: sv,
            duu: suu,
            duv: suv,
            dvv: svv,
        }
    }

    /// Past its knot range the surface carries on along its edge tangent:
    /// `S(uc, vc) + (u − uc) Su + (v − vc) Sv`, with the derivatives of that extension.
    pub fn eval(&self, u: f64, v: f64) -> SurfPt {
        let [[u0, u1], [v0, v1]] = self.range();
        let uc = if self.wraps_u() { u } else { u.clamp(u0, u1) };
        let vc = if self.wraps_v() { v } else { v.clamp(v0, v1) };
        if uc == u && vc == v {
            return self.core(u, v);
        }
        let e = self.core_d2(uc, vc);
        let (a, b) = (u - uc, v - vc);
        let mut du = e.du;
        let mut dv = e.dv;
        if b != 0.0 && a == 0.0 {
            du = add(e.du, mul(e.duv, b));
        }
        if a != 0.0 && b == 0.0 {
            dv = add(e.dv, mul(e.duv, a));
        }
        SurfPt {
            p: add(e.p, add(mul(e.du, a), mul(e.dv, b))),
            du,
            dv,
        }
    }

    /// [`Self::eval`] with second derivatives (those of the extension past the range, to first
    /// order).
    pub fn eval_d2(&self, u: f64, v: f64) -> SurfD2 {
        let [[u0, u1], [v0, v1]] = self.range();
        let uc = if self.wraps_u() { u } else { u.clamp(u0, u1) };
        let vc = if self.wraps_v() { v } else { v.clamp(v0, v1) };
        let e = self.core_d2(uc, vc);
        if uc == u && vc == v {
            return e;
        }
        let (a, b) = (u - uc, v - vc);
        let first = self.eval(u, v);
        let z = [0.0; 3];
        SurfD2 {
            p: first.p,
            du: first.du,
            dv: first.dv,
            duu: if a == 0.0 { e.duu } else { z },
            duv: if a != 0.0 && b != 0.0 { z } else { e.duv },
            dvv: if b == 0.0 { e.dvv } else { z },
        }
    }

    fn keep_in(lo: f64, hi: f64, x: f64, wrap: bool) -> f64 {
        if !wrap {
            return x.clamp(lo, hi);
        }
        lo + modp(x - lo, hi - lo)
    }
    /// Gauss-Newton foot from (u, v): (u, v, distance, whether it settled).
    fn project_from(&self, p: V3, mut u: f64, mut v: f64) -> (f64, f64, f64, bool) {
        let [[u0, u1], [v0, v1]] = self.range();
        let mut settled = false;
        for _ in 0..60 {
            let e = self.eval(u, v);
            let r = sub(p, e.p);
            let lam = 1e-12 * (dot(e.du, e.du) + dot(e.dv, e.dv));
            let a = dot(e.du, e.du) + lam;
            let b = dot(e.du, e.dv);
            let c = dot(e.dv, e.dv) + lam;
            let det = a * c - b * b;
            if det == 0.0 {
                break;
            }
            let (x, y) = (dot(r, e.du), dot(r, e.dv));
            let (su, sv) = ((c * x - b * y) / det, (a * y - b * x) / det);
            let nu = Self::keep_in(u0, u1, u + su, self.wraps_u());
            let nv = Self::keep_in(v0, v1, v + sv, self.wraps_v());
            let done = su.abs() < 1e-16 && sv.abs() < 1e-16;
            // the clamped step: at a knot-range edge the foot stops there
            let moved = norm(add(mul(e.du, nu - u), mul(e.dv, nv - v)));
            u = nu;
            v = nv;
            if done || norm(add(mul(e.du, su), mul(e.dv, sv))) < 1e-14 || moved < 1e-15 {
                settled = true;
                break;
            }
        }
        (u, v, dist(p, self.eval(u, v).p), settled)
    }
    /// Whether (u, v) is at or past an edge of the knot range (in a direction that doesn't wrap).
    pub fn at_edge(&self, u: f64, v: f64) -> bool {
        let [[u0, u1], [v0, v1]] = self.range();
        (!self.wraps_u() && (u <= u0 || u >= u1)) || (!self.wraps_v() && (v <= v0 || v >= v1))
    }

    /// The foot of `p` on the surface carried on past its edges along its tangent (an offset
    /// can reach out there): Newton with the curvature term from (u, v), unclamped, then plain
    /// Gauss-Newton to finish across an edge. `None` when it doesn't settle.
    pub fn project_free(&self, p: V3, mut u: f64, mut v: f64) -> Option<(f64, f64)> {
        let [[u0, u1], [v0, v1]] = self.range();
        let _ = (u0, u1, v0, v1);
        for _ in 0..30 {
            let e = self.eval_d2(u, v);
            let r = sub(p, e.p);
            let (mut a, mut b, mut c) = (dot(e.du, e.du), dot(e.du, e.dv), dot(e.dv, e.dv));
            let (ruu, ruv, rvv) = (dot(r, e.duu), dot(r, e.duv), dot(r, e.dvv));
            if a - ruu > 0.0 && (a - ruu) * (c - rvv) - (b - ruv).powi(2) > 0.0 {
                a -= ruu;
                b -= ruv;
                c -= rvv;
            }
            let det = a * c - b * b;
            if det == 0.0 {
                return None;
            }
            let (x, y) = (dot(r, e.du), dot(r, e.dv));
            let (su, sv) = ((c * x - b * y) / det, (a * y - b * x) / det);
            u += su;
            v += sv;
            if norm(add(mul(e.du, su), mul(e.dv, sv))) < 1e-14 {
                return Some((u, v));
            }
        }
        for _ in 0..400 {
            let e = self.eval(u, v);
            let r = sub(p, e.p);
            let (a, b, c) = (dot(e.du, e.du), dot(e.du, e.dv), dot(e.dv, e.dv));
            let det = a * c - b * b;
            if det == 0.0 {
                return None;
            }
            let (x, y) = (dot(r, e.du), dot(r, e.dv));
            let (su, sv) = ((c * x - b * y) / det, (a * y - b * x) / det);
            u += su;
            v += sv;
            if norm(add(mul(e.du, su), mul(e.dv, sv))) < 1e-14 {
                return Some((u, v));
            }
        }
        None
    }

    /// The foot of `p`: Newton from the eight best grid points (or from `near`).
    pub fn project(&self, p: V3, near: Option<(f64, f64)>) -> (f64, f64) {
        // Seeded (the previous foot along a curve): Newton from there, if it settles.
        if let Some((u, v)) = near {
            let r = self.project_from(p, u, v);
            if r.3 {
                return (r.0, r.1);
            }
        }
        let [[u0, u1], [v0, v1]] = self.range();
        let grid = self.grid.get_or_init(|| {
            let g = (self.ctrl.len() * 4).max(24);
            let h = (self.ctrl[0].len() * 4).max(24);
            let mut out = Vec::with_capacity((g + 1) * (h + 1));
            for i in 0..=g {
                for j in 0..=h {
                    let u = u0 + (u1 - u0) * i as f64 / g as f64;
                    let v = v0 + (v1 - v0) * j as f64 / h as f64;
                    out.push((u, v, self.eval(u, v).p));
                }
            }
            out
        });
        let mut top: Vec<(f64, f64, f64)> = Vec::with_capacity(9);
        for &(u, v, q) in grid {
            let d = dist(p, q);
            if top.len() < 8 || d < top[top.len() - 1].2 {
                top.push((u, v, d));
                top.sort_by(|a, b| a.2.total_cmp(&b.2));
                top.truncate(8);
            }
        }
        let mut best = (u0, v0, f64::INFINITY);
        for t in top {
            let r = self.project_from(p, t.0, t.1);
            if r.2 < best.2 {
                best = (r.0, r.1, r.2);
            }
            if best.2 < 1e-12 {
                break;
            }
        }
        (best.0, best.1)
    }
}

// ---------------- curves ----------------

impl Geo {
    pub fn add_curve(&mut self, c: Curve) -> CurveId {
        self.curves.push(c);
        self.curves.len() - 1
    }
    pub fn add_surface(&mut self, s: Surface) -> SurfId {
        self.surfaces.push(s);
        self.surfaces.len() - 1
    }

    pub fn curve_point(&self, c: CurveId, t: f64) -> V3 {
        self.curve_eval(c, t).0
    }

    /// Point and tangent.
    pub fn curve_eval(&self, c: CurveId, t: f64) -> (V3, V3) {
        match &self.curves[c] {
            Curve::Line { p, d } => (add(*p, mul(*d, t)), *d),
            Curve::Circle { c, n, x, r } => {
                let y = cross(*n, *x);
                let (s, co) = t.sin_cos();
                (
                    add(*c, add(mul(*x, r * co), mul(y, r * s))),
                    add(mul(*x, -r * s), mul(y, r * co)),
                )
            }
            Curve::Ellipse { c, n, x, r1, r2 } => {
                let y = cross(*n, *x);
                let (s, co) = t.sin_cos();
                (
                    add(*c, add(mul(*x, r1 * co), mul(y, r2 * s))),
                    add(mul(*x, -r1 * s), mul(y, r2 * co)),
                )
            }
            Curve::BSpline(b) => b.eval(t),
            Curve::Trimmed { basis, .. } => self.curve_eval(*basis, t),
            Curve::SpCurve { surface, c2, .. } => {
                let (q, d) = c2.eval(t);
                let e = self.surface_eval(*surface, q[0], q[1]);
                (e.p, add(mul(e.du, d[0]), mul(e.dv, d[1])))
            }
            Curve::Intersection { .. } => {
                panic!("an intersection curve is evaluated through its fit")
            }
        }
    }

    pub fn curve_range(&self, c: CurveId) -> [f64; 2] {
        match &self.curves[c] {
            Curve::Line { .. } => [f64::NEG_INFINITY, f64::INFINITY],
            Curve::Circle { .. } | Curve::Ellipse { .. } => [0.0, TAU],
            Curve::BSpline(b) => b.range(),
            Curve::Trimmed { t0, t1, .. } => [*t0, *t1],
            Curve::SpCurve { c2, .. } => c2.range(),
            Curve::Intersection { .. } => [0.0, 1.0],
        }
    }

    /// The parameter of the point on `c` nearest `p`, and the distance. Periodic curves give
    /// t in [0, 2π).
    pub fn curve_project(&self, c: CurveId, p: V3) -> (f64, f64) {
        match &self.curves[c] {
            Curve::Trimmed { basis, .. } => return self.curve_project(*basis, p),
            Curve::Line { p: o, d } => {
                let t = dot(sub(p, *o), *d);
                return (t, dist(p, self.curve_point(c, t)));
            }
            Curve::Circle { c: o, n, x, .. } => {
                let y = cross(*n, *x);
                let q = sub(p, *o);
                let mut t = dot(q, y).atan2(dot(q, *x));
                if t < 0.0 {
                    t += TAU;
                }
                return (t, dist(p, self.curve_point(c, t)));
            }
            _ => {}
        }
        let [a, b] = self.curve_range(c);
        let ellipse = matches!(self.curves[c], Curve::Ellipse { .. });
        let n = match &self.curves[c] {
            Curve::BSpline(bc) => (bc.ctrl.len() * 16).max(64),
            Curve::SpCurve { c2, .. } => (c2.ctrl.len() * 16).max(64),
            _ => 256,
        };
        let mut best = (a, f64::INFINITY);
        for i in 0..=n {
            let t = a + (b - a) * i as f64 / n as f64;
            let d = dist(p, self.curve_point(c, t));
            if d < best.1 {
                best = (t, d);
            }
        }
        let mut t = best.0;
        for _ in 0..50 {
            let h = (b - a) * 1e-7;
            let (cp, d1) = self.curve_eval(c, t);
            let (hi, lo) = ((t + h).min(b), (t - h).max(a));
            let d2 = mul(
                sub(self.curve_eval(c, hi).1, self.curve_eval(c, lo).1),
                1.0 / (hi - lo),
            );
            let f = dot(sub(cp, p), d1);
            let fp = dot(d1, d1) + dot(sub(cp, p), d2);
            if fp == 0.0 {
                break;
            }
            let mut nt = t - f / fp;
            nt = if ellipse {
                modp(nt, TAU)
            } else {
                nt.clamp(a, b)
            };
            let done = (nt - t).abs() < 1e-15 * (1.0 + t.abs());
            t = nt;
            if done {
                break;
            }
        }
        let d = dist(p, self.curve_point(c, t));
        if d <= best.1 { (t, d) } else { best }
    }

    // ---------------- surfaces ----------------

    pub fn surface_eval(&self, s: SurfId, u: f64, v: f64) -> SurfPt {
        match &self.surfaces[s].kind {
            SurfKind::Plane { p, n, x } => {
                let y = cross(*n, *x);
                SurfPt {
                    p: add(*p, add(mul(*x, u), mul(y, v))),
                    du: *x,
                    dv: y,
                }
            }
            SurfKind::Cylinder { p, a, x, r } => {
                let y = cross(*a, *x);
                let (sn, c) = u.sin_cos();
                let rr = add(mul(*x, c), mul(y, sn));
                SurfPt {
                    p: add(*p, add(mul(rr, *r), mul(*a, v))),
                    du: mul(add(mul(*x, -sn), mul(y, c)), *r),
                    dv: *a,
                }
            }
            SurfKind::Cone { p, a, x, r, angle } => {
                let y = cross(*a, *x);
                let (sn, c) = u.sin_cos();
                let rr = add(mul(*x, c), mul(y, sn));
                let (sa, ca) = angle.sin_cos();
                let rho = r + v * sa;
                SurfPt {
                    p: add(*p, add(mul(rr, rho), mul(*a, v * ca))),
                    du: mul(add(mul(*x, -sn), mul(y, c)), rho),
                    dv: add(mul(rr, sa), mul(*a, ca)),
                }
            }
            SurfKind::Sphere { c, a, x, r } => {
                let y = cross(*a, *x);
                let (sn, co) = u.sin_cos();
                let rr = add(mul(*x, co), mul(y, sn));
                let (sv, cv) = v.sin_cos();
                SurfPt {
                    p: add(*c, add(mul(rr, r * cv), mul(*a, r * sv))),
                    du: mul(add(mul(*x, -sn), mul(y, co)), r * cv),
                    dv: add(mul(rr, -r * sv), mul(*a, r * cv)),
                }
            }
            SurfKind::Torus { c, a, x, big, r } => {
                let y = cross(*a, *x);
                let (sn, co) = u.sin_cos();
                let rr = add(mul(*x, co), mul(y, sn));
                let (sv, cv) = v.sin_cos();
                let rho = big + r * cv;
                SurfPt {
                    p: add(*c, add(mul(rr, rho), mul(*a, r * sv))),
                    du: mul(add(mul(*x, -sn), mul(y, co)), rho),
                    dv: add(mul(rr, -r * sv), mul(*a, r * cv)),
                }
            }
            SurfKind::BSpline(b) => b.eval(u, v),
            SurfKind::Swept { curve, d } => {
                let (p, t) = match &self.curves[*curve] {
                    Curve::BSpline(b) if b.is_open() => {
                        let [a, bb] = b.range();
                        let uc = u.clamp(a, bb);
                        let (p, t) = b.eval(uc);
                        (add(p, mul(t, u - uc)), t)
                    }
                    _ => self.curve_eval(*curve, u),
                };
                SurfPt {
                    p: add(p, mul(*d, v)),
                    du: t,
                    dv: *d,
                }
            }
            SurfKind::Spun { curve, c, a } => {
                let (q, dq) = self.curve_eval(*curve, v);
                let p = add(*c, rotate(sub(q, *c), *a, u));
                SurfPt {
                    p,
                    du: cross(*a, sub(p, *c)),
                    dv: rotate(dq, *a, u),
                }
            }
            SurfKind::Offset { basis, d } => {
                let d = if self.surfaces[*basis].sense < 0.0 {
                    -d
                } else {
                    *d
                };
                let at = |u: f64, v: f64| {
                    let f = self.surface_eval(*basis, u, v);
                    add(f.p, mul(unit(cross(f.du, f.dv)), d))
                };
                let h = 1e-6;
                SurfPt {
                    p: at(u, v),
                    du: mul(sub(at(u + h, v), at(u - h, v)), 1.0 / (2.0 * h)),
                    dv: mul(sub(at(u, v + h), at(u, v - h)), 1.0 / (2.0 * h)),
                }
            }
            SurfKind::Blend { .. } | SurfKind::BlendBound { .. } => {
                panic!("a blend surface is evaluated through its fit")
            }
        }
    }

    pub fn surface_normal(&self, s: SurfId, u: f64, v: f64) -> V3 {
        let e = self.surface_eval(s, u, v);
        unit(cross(e.du, e.dv))
    }

    /// The (u, v) of the point on `s` nearest `p`; closed form on the analytic surfaces (u in
    /// (−π, π]).
    pub fn surface_inverse(&self, s: SurfId, p: V3, near: Option<(f64, f64)>) -> (f64, f64) {
        match &self.surfaces[s].kind {
            SurfKind::Plane { p: o, n, x } => {
                let q = sub(p, *o);
                (dot(q, *x), dot(q, cross(*n, *x)))
            }
            SurfKind::Cylinder { p: o, a, x, .. } => {
                let q = sub(p, *o);
                let y = cross(*a, *x);
                (dot(q, y).atan2(dot(q, *x)), dot(q, *a))
            }
            SurfKind::Cone {
                p: o,
                a,
                x,
                r,
                angle,
            } => {
                let q = sub(p, *o);
                let y = cross(*a, *x);
                let u = dot(q, y).atan2(dot(q, *x));
                let rr = add(mul(*x, u.cos()), mul(y, u.sin()));
                let g = add(mul(rr, angle.sin()), mul(*a, angle.cos()));
                (u, dot(sub(q, mul(rr, *r)), g))
            }
            SurfKind::Sphere { c, a, x, .. } => {
                let q = sub(p, *c);
                let y = cross(*a, *x);
                let h = dot(q, *a);
                let rho = dot(q, *x).hypot(dot(q, y));
                (dot(q, y).atan2(dot(q, *x)), h.atan2(rho))
            }
            SurfKind::Torus { c, a, x, big, .. } => {
                let q = sub(p, *c);
                let y = cross(*a, *x);
                let u = dot(q, y).atan2(dot(q, *x));
                let rr = add(mul(*x, u.cos()), mul(y, u.sin()));
                let w = sub(q, mul(rr, *big));
                (u, dot(w, *a).atan2(dot(w, rr)))
            }
            // A foot clamped to the knot range is only a first-order foot on the surface's
            // tangent extension: followed on out without the clamp.
            SurfKind::BSpline(b) => {
                let (u, v) = b.project(p, near);
                if b.at_edge(u, v) {
                    return b.project_free(p, u, v).unwrap_or((u, v));
                }
                (u, v)
            }
            // The nearest points on an offset and on its basis share (u, v); an offset can reach
            // past its basis's edge.
            SurfKind::Offset { basis, .. } => {
                if let SurfKind::BSpline(b) = &self.surfaces[*basis].kind {
                    if let Some((u, v)) = near
                        && let Some(x) = b.project_free(p, u, v)
                    {
                        return x;
                    }
                    let (u, v) = b.project(p, near);
                    if b.at_edge(u, v) {
                        return b.project_free(p, u, v).unwrap_or((u, v));
                    }
                    return (u, v);
                }
                self.surface_inverse(*basis, p, near)
            }
            _ => self.generic_inverse(s, p, near),
        }
    }

    fn generic_inverse(&self, s: SurfId, p: V3, near: Option<(f64, f64)>) -> (f64, f64) {
        let (mut u, mut v) = (0.0, 0.0);
        if let Some(n) = near {
            (u, v) = n;
        } else {
            match &self.surfaces[s].kind {
                SurfKind::Swept { curve, d } => {
                    let [a, b] = self.curve_range(*curve);
                    let mut best = f64::INFINITY;
                    for i in 0..=256 {
                        let t = a + (b - a) * i as f64 / 256.0;
                        let c = self.curve_point(*curve, t);
                        let q = sub(p, c);
                        let flat = sub(q, mul(*d, dot(q, *d)));
                        let dd = norm(flat);
                        if dd < best {
                            best = dd;
                            u = t;
                            v = dot(q, *d);
                        }
                    }
                }
                SurfKind::Spun { curve, c, a } => {
                    let q = sub(p, *c);
                    let along = dot(q, *a);
                    let rho = norm(sub(q, mul(*a, along)));
                    let [lo, hi] = self.curve_range(*curve);
                    let mut best = f64::INFINITY;
                    for i in 0..=256 {
                        let t = lo + (hi - lo) * i as f64 / 256.0;
                        let k = sub(self.curve_point(*curve, t), *c);
                        let ka = dot(k, *a);
                        let kr = norm(sub(k, mul(*a, ka)));
                        let dd = (ka - along).hypot(kr - rho);
                        if dd < best {
                            best = dd;
                            v = t;
                        }
                    }
                    let c0 = sub(self.curve_point(*curve, v), *c);
                    let r0 = unit(sub(c0, mul(*a, dot(c0, *a))));
                    let r1 = unit(sub(q, mul(*a, along)));
                    u = dot(cross(r0, r1), *a).atan2(dot(r0, r1));
                }
                _ => {}
            }
        }
        for _ in 0..60 {
            let e = self.surface_eval(s, u, v);
            let r = sub(p, e.p);
            let (a, b, c) = (dot(e.du, e.du), dot(e.du, e.dv), dot(e.dv, e.dv));
            let det = a * c - b * b;
            if det == 0.0 {
                break;
            }
            let (x, y) = (dot(r, e.du), dot(r, e.dv));
            let (nu, nv) = (u + (c * x - b * y) / det, v + (a * y - b * x) / det);
            let done = (nu - u).abs() < 1e-15 * (1.0 + u.abs())
                && (nv - v).abs() < 1e-15 * (1.0 + v.abs());
            u = nu;
            v = nv;
            if done {
                break;
            }
        }
        (u, v)
    }

    /// Signed distance from `s` along its natural normal.
    pub fn surface_distance(&self, s: SurfId, p: V3) -> f64 {
        match &self.surfaces[s].kind {
            SurfKind::Plane { p: o, n, .. } => dot(sub(p, *o), *n),
            SurfKind::Cylinder { p: o, a, r, .. } => {
                let q = sub(p, *o);
                norm(sub(q, mul(*a, dot(q, *a)))) - r
            }
            SurfKind::Sphere { c, r, .. } => dist(p, *c) - r,
            _ => {
                let (u, v) = self.surface_inverse(s, p, None);
                let e = self.surface_eval(s, u, v);
                let n = unit(cross(e.du, e.dv));
                let q = sub(p, e.p);
                let d = norm(q);
                if d == 0.0 {
                    0.0
                } else {
                    dot(q, n).signum() * d
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The analytic second derivatives agree with differences of the first ones.
    #[test]
    fn second_derivatives_match_differences() {
        let ctrl: Vec<Vec<V3>> = (0..5)
            .map(|i| {
                (0..4)
                    .map(|j| [i as f64, j as f64, ((i * 7 + j * 3) % 5) as f64 * 0.3])
                    .collect()
            })
            .collect();
        let weights = Some(
            (0..5)
                .map(|i| {
                    (0..4)
                        .map(|j| 1.0 + 0.1 * ((i + 2 * j) % 3) as f64)
                        .collect()
                })
                .collect(),
        );
        let s = BSurf {
            du: 3,
            dv: 2,
            ctrl,
            weights,
            ku: vec![0.0, 0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0, 1.0],
            kv: vec![0.0, 0.0, 0.0, 0.6, 1.0, 1.0, 1.0],
            u_periodic: false,
            v_periodic: false,
            u_closed: false,
            v_closed: false,
            grid: Default::default(),
        };
        let h = 1e-6;
        for (u, v) in [(0.2, 0.3), (0.55, 0.8), (0.9, 0.1)] {
            let e = s.core_d2(u, v);
            let f = s.core(u, v);
            assert!(dist(e.p, f.p) < 1e-12 && dist(e.du, f.du) < 1e-9 && dist(e.dv, f.dv) < 1e-9);
            let (u1, u0) = (s.core(u + h, v), s.core(u - h, v));
            let (v1, v0) = (s.core(u, v + h), s.core(u, v - h));
            assert!(dist(e.duu, mul(sub(u1.du, u0.du), 0.5 / h)) < 1e-4, "duu");
            assert!(dist(e.dvv, mul(sub(v1.dv, v0.dv), 0.5 / h)) < 1e-4, "dvv");
            assert!(dist(e.duv, mul(sub(u1.dv, u0.dv), 0.5 / h)) < 1e-4, "duv");
        }
    }
}
