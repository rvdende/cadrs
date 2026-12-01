//! B-spline fits for the geometry STEP cannot hold: INTERSECTION curves, SP_CURVE edges off a
//! plane, and constant-radius rolling-ball blends. Everything is fitted to exact points computed
//! from the body's own defining data (Newton on the defining surfaces, the SP_CURVE's 2D
//! B-spline, the blend's spine and supports), and every fit reports its error: the largest
//! distance found from exact points to the fit.
//!
//! Ported from solidworks-converters `src/brep/fit.js` and `procedural.js` (Apache-2.0).

use std::collections::HashMap;

use crate::geom::*;
use crate::model::*;
use crate::resolve::Report;

type R<T> = Result<T, String>;

pub struct EdgeFit {
    /// Written through the chart's points: the exact curve couldn't be followed.
    pub from_chart: bool,
    pub curve: BCurve,
    pub t0: f64,
    pub t1: f64,
    pub error: f64,
}

// ---------------- interpolation ----------------

/// A curve of `degree` through `points` (any dimension) at `params` (increasing): global
/// interpolation (The NURBS Book A9.1), averaged knots, banded solve.
fn interp(
    points: &[Vec<f64>],
    params: &[f64],
    degree: usize,
) -> R<(usize, Vec<Vec<f64>>, Vec<f64>)> {
    let n = points.len() - 1;
    let p = degree.min(n);
    let dim = points[0].len();
    let mut knots = vec![params[0]; p + 1];
    for j in 1..=n.saturating_sub(p) {
        let s: f64 = params[j..j + p].iter().sum();
        knots.push(s / p as f64);
    }
    knots.extend(std::iter::repeat_n(params[n], p + 1));
    let w = 2 * p + 1;
    let mut rows = vec![vec![0.0; w]; n + 1];
    let mut rhs: Vec<Vec<f64>> = points.to_vec();
    for k in 0..=n {
        let sp = span_of(&knots, p, n + 1, params[k]);
        let b = basis_funs_pub(&knots, p, sp, params[k]);
        for (j, bj) in b.iter().enumerate() {
            let col = sp + j - p;
            let idx = col as isize - k as isize + p as isize;
            if idx < 0 || idx >= w as isize {
                if *bj != 0.0 {
                    return Err("interp: band".into());
                }
                continue;
            }
            rows[k][idx as usize] = *bj;
        }
    }
    for k in 0..=n {
        let piv = rows[k][p];
        if piv == 0.0 {
            return Err("interp: singular".into());
        }
        for i in k + 1..=n.min(k + p) {
            let a = rows[i][k + p - i];
            if a == 0.0 {
                continue;
            }
            let f = a / piv;
            for j in k..=n.min(k + p) {
                let v = rows[k][j + p - k];
                rows[i][j + p - i] -= f * v;
            }
            for d in 0..dim {
                let v = rhs[k][d];
                rhs[i][d] -= f * v;
            }
        }
    }
    let mut x: Vec<Vec<f64>> = vec![Vec::new(); n + 1];
    for k in (0..=n).rev() {
        let mut v = rhs[k].clone();
        for j in k + 1..=n.min(k + p) {
            for d in 0..dim {
                v[d] -= rows[k][j + p - k] * x[j][d];
            }
        }
        x[k] = v.iter().map(|c| c / rows[k][p]).collect();
    }
    Ok((p, x, knots))
}

fn span_of(knots: &[f64], degree: usize, n: usize, t: f64) -> usize {
    // as geom's span (kept private there)
    let (lo, hi) = (knots[degree], knots[n]);
    let t = t.clamp(lo, hi);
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

fn basis_funs_pub(knots: &[f64], p: usize, k: usize, t: f64) -> Vec<f64> {
    let mut n = vec![0.0; p + 1];
    let mut left = vec![0.0; p + 1];
    let mut right = vec![0.0; p + 1];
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

fn chord_params(pts: &[V3]) -> Vec<f64> {
    let mut l = vec![0.0];
    for i in 1..pts.len() {
        l.push(l[i - 1] + dist(pts[i], pts[i - 1]));
    }
    let t = *l.last().unwrap();
    let t = if t > 0.0 { t } else { 1.0 };
    l.iter().map(|x| x / t).collect()
}

fn cubic_through(pts: &[V3], params: &[f64]) -> R<BCurve> {
    let rows: Vec<Vec<f64>> = pts.iter().map(|p| p.to_vec()).collect();
    let (degree, ctrl, knots) = interp(&rows, params, 3)?;
    Ok(BCurve {
        degree,
        ctrl: ctrl.into_iter().map(|c| [c[0], c[1], c[2]]).collect(),
        weights: None,
        knots,
        closed: false,
        periodic: false,
        dim: 3,
    })
}

/// The parameter of the point of `c` nearest `q`, starting at `t`.
fn nearest_param(c: &BCurve, q: V3, mut t: f64) -> f64 {
    let [a, b] = c.range();
    for _ in 0..40 {
        let (p, d) = c.eval(t);
        let dd = dot(d, d);
        if dd == 0.0 {
            break;
        }
        let nt = (t + dot(sub(q, p), d) / dd).clamp(a, b);
        if (nt - t).abs() < 1e-16 {
            break;
        }
        t = nt;
    }
    t
}

struct Fitted {
    curve: BCurve,
    error: f64,
}

type PointFn<'a> = dyn FnMut(f64) -> R<Option<V3>> + 'a;

/// Adaptive fit of the exact point function `f` over parameters starting at `ss`: interpolate,
/// measure at mid-parameters, add points where the fit is off by more than `tol`, repeat; then a
/// dense pass. `fixed` gives the points at `ss` when already known; `ends` pins the ends.
fn fit_points(
    f0: &mut PointFn,
    ss: &[f64],
    tol: f64,
    fixed: Option<&[V3]>,
    ends: Option<[V3; 2]>,
) -> R<Fitted> {
    // Every round measures every interval again at the same parameters: the exact points are
    // computed once each.
    let mut memo: HashMap<u64, Option<V3>> = HashMap::new();
    let mut f = |x: f64| -> R<Option<V3>> {
        if let Some(q) = memo.get(&x.to_bits()) {
            return Ok(*q);
        }
        let q = f0(x)?;
        memo.insert(x.to_bits(), q);
        Ok(q)
    };
    let mut s = ss.to_vec();
    let mut pts: Vec<V3> = Vec::with_capacity(s.len());
    for (i, &x) in s.iter().enumerate() {
        match fixed.and_then(|fx| fx.get(i)) {
            Some(p) => pts.push(*p),
            None => pts.push(f(x)?.ok_or("fit: no point at a sample")?),
        }
    }
    let mut end_gap: f64 = 0.0;
    if let Some([a, b]) = ends {
        let last = pts.len() - 1;
        end_gap = end_gap.max(dist(pts[0], a)).max(dist(pts[last], b));
        pts[0] = a;
        pts[last] = b;
    }
    const CHEAP: [f64; 3] = [0.5, 0.25, 0.75];
    const DENSE: [f64; 8] = [0.1, 0.2, 0.3, 0.4, 0.6, 0.7, 0.8, 0.9];
    let mut curve = cubic_through(&pts, &chord_params(&pts))?;
    let mut error: f64;
    let (mut dense, mut cheap_err, mut dense_done) = (false, 0.0f64, false);
    let (mut best, mut stalled) = (f64::INFINITY, 0);
    for _round in 0..24 {
        let t = chord_params(&pts);
        if !dense {
            curve = cubic_through(&pts, &t)?;
        }
        let mut bad = Vec::new();
        error = 0.0;
        for i in 0..s.len() - 1 {
            let mut e: f64 = 0.0;
            let fr: &[f64] = if dense { &DENSE } else { &CHEAP };
            for &fx in fr {
                let Some(q) = f(s[i] + (s[i + 1] - s[i]) * fx)? else {
                    continue;
                };
                let u = nearest_param(&curve, q, t[i] + (t[i + 1] - t[i]) * fx);
                e = e.max(dist(q, curve.eval(u).0));
            }
            error = error.max(e);
            if e > tol {
                bad.push(i);
            }
        }
        if dense {
            error = error.max(cheap_err);
            dense_done = true;
        } else {
            cheap_err = error;
            dense_done = false;
            // Stalled: the exact points themselves are only this good (a support that is a fit
            // of its own); more points won't bring the error down.
            if error > 0.7 * best {
                stalled += 1;
            } else {
                stalled = 0;
            }
            best = best.min(error);
        }
        if s.len() > 20000 || stalled >= 3 {
            break;
        }
        if bad.is_empty() {
            if dense {
                return Ok(Fitted {
                    curve,
                    error: error.max(end_gap),
                });
            }
            dense = true;
            continue;
        }
        dense = false;
        let (mut ns, mut np) = (Vec::new(), Vec::new());
        let mut is_bad = vec![false; s.len()];
        for &i in &bad {
            is_bad[i] = true;
        }
        for i in 0..s.len() {
            ns.push(s[i]);
            np.push(pts[i]);
            if is_bad[i] {
                let m = (s[i] + s[i + 1]) / 2.0;
                if let Some(q) = f(m)? {
                    ns.push(m);
                    np.push(q);
                }
            }
        }
        s = ns;
        pts = np;
    }
    // Out of rounds: measure the last curve both ways.
    let _ = dense_done;
    let t = chord_params(&pts);
    curve = cubic_through(&pts, &t)?;
    error = 0.0;
    for i in 0..s.len() - 1 {
        for &fx in CHEAP.iter().chain(DENSE.iter()) {
            let Some(q) = f(s[i] + (s[i + 1] - s[i]) * fx)? else {
                continue;
            };
            let u = nearest_param(&curve, q, t[i] + (t[i + 1] - t[i]) * fx);
            error = error.max(dist(q, curve.eval(u).0));
        }
    }
    Ok(Fitted {
        curve,
        error: error.max(end_gap),
    })
}

// ---------------- exact points ----------------

#[derive(Clone, Copy)]
enum Near {
    Uv(f64, f64),
    T(f64),
}

type Cache = HashMap<SurfId, Near>;

#[derive(Clone, Copy)]
struct Foot {
    q: V3,
    n: V3,
    d: f64,
}

/// What evaluation needs besides the geometry: each blend's evaluable spine.
pub struct Ctx<'a> {
    pub g: &'a Geo,
    pub spines: &'a HashMap<SurfId, (CurveId, f64)>,
}

fn periodic(g: &Geo, c: CurveId) -> bool {
    match g.curves[c] {
        Curve::Circle { .. } | Curve::Ellipse { .. } => true,
        Curve::Trimmed { basis, .. } => periodic(g, basis),
        _ => false,
    }
}

/// The spine parameter nearest x (unwrapped near `reference` on a periodic spine).
fn spine_param(g: &Geo, sp: CurveId, x: V3, reference: Option<f64>) -> f64 {
    let mut t = match &g.curves[sp] {
        Curve::BSpline(b) => {
            nearest_param(b, x, reference.unwrap_or_else(|| g.curve_project(sp, x).0))
        }
        _ => g.curve_project(sp, x).0,
    };
    if let Some(r) = reference
        && periodic(g, sp)
    {
        while t - r > PI {
            t -= TAU;
        }
        while r - t > PI {
            t += TAU;
        }
    }
    t
}

fn const_radius(range: [f64; 2]) -> bool {
    (range[0].abs() - range[1].abs()).abs() < 1e-12
}

impl Ctx<'_> {
    /// The foot of `p` on `s`, seeded by the previous foot on the same surface.
    fn foot(&self, s: SurfId, p: V3, cache: &mut Cache) -> R<Foot> {
        if let SurfKind::Blend { range, .. } = self.g.surfaces[s].kind
            && const_radius(range)
        {
            // A constant-radius blend is a pipe round its spine: its foot is exact.
            let (sp, _) = *self.spines.get(&s).ok_or("blend without a spine")?;
            let reference = match cache.get(&s) {
                Some(Near::T(t)) => Some(*t),
                _ => None,
            };
            let t = match reference {
                Some(r) => spine_param(self.g, sp, p, Some(r)),
                None => self.g.curve_project(sp, p).0,
            };
            let c = self.g.curve_point(sp, t);
            let v = sub(p, c);
            let rho = norm(v);
            cache.insert(s, Near::T(t));
            if rho == 0.0 {
                return Err("blend: point on the spine".into());
            }
            let n = mul(v, 1.0 / rho);
            let r = range[0].abs();
            return Ok(Foot {
                q: add(c, mul(n, r)),
                n,
                d: rho - r,
            });
        }
        if matches!(
            self.g.surfaces[s].kind,
            SurfKind::Blend { .. } | SurfKind::BlendBound { .. }
        ) {
            return Err("foot on a variable blend".into());
        }
        if let SurfKind::Offset { basis, .. } = self.g.surfaces[s].kind
            && matches!(
                self.g.surfaces[basis].kind,
                SurfKind::Blend { .. } | SurfKind::BlendBound { .. }
            )
        {
            return Err("offset of a blend".into());
        }
        let near = match cache.get(&s) {
            Some(Near::Uv(u, v)) => Some((*u, *v)),
            _ => None,
        };
        let (u, v) = self.g.surface_inverse(s, p, near);
        let e = self.g.surface_eval(s, u, v);
        cache.insert(s, Near::Uv(u, v));
        let n = unit(cross(e.du, e.dv));
        Ok(Foot {
            q: e.p,
            n,
            d: dot(sub(p, e.p), n),
        })
    }

    /// The point on S1 ∩ S2 in the plane through `g0` normal to `t` (Newton on the three
    /// equations; damped least squares where the surfaces touch).
    fn corrector(
        &self,
        s1: SurfId,
        s2: SurfId,
        g0: V3,
        t: V3,
        cache: &mut Cache,
        force_lm: bool,
    ) -> R<V3> {
        const FOOT_BAR: f64 = 1e-8;
        let foot_off = |f: &Foot, x: V3| norm(sub(sub(x, f.q), mul(f.n, f.d)));
        let mut x = g0;
        let mut lm = force_lm;
        let (mut step, mut miss, mut off) = (f64::INFINITY, f64::INFINITY, 0.0f64);
        let iters = if lm { 400 } else { 40 };
        for _ in 0..iters {
            let a = self.foot(s1, x, cache)?;
            let b = self.foot(s2, x, cache)?;
            off = foot_off(&a, x).max(foot_off(&b, x));
            let f = [a.d, b.d, dot(sub(x, g0), t)];
            let det = dot(a.n, cross(b.n, t));
            if lm || det.abs() < 1e-8 {
                lm = true;
                let e1 = unit(cross(
                    t,
                    if t[0].abs() < 0.9 {
                        [1.0, 0.0, 0.0]
                    } else {
                        [0.0, 1.0, 0.0]
                    },
                ));
                let e2 = cross(t, e1);
                let j = [[dot(a.n, e1), dot(a.n, e2)], [dot(b.n, e1), dot(b.n, e2)]];
                let mu = 1e-12;
                let a11 = j[0][0] * j[0][0] + j[1][0] * j[1][0] + mu;
                let a12 = j[0][0] * j[0][1] + j[1][0] * j[1][1];
                let a22 = j[0][1] * j[0][1] + j[1][1] * j[1][1] + mu;
                let g1 = j[0][0] * f[0] + j[1][0] * f[1];
                let g2 = j[0][1] * f[0] + j[1][1] * f[1];
                let dd = a11 * a22 - a12 * a12;
                let x1 = (a22 * g1 - a12 * g2) / dd;
                let x2 = (a11 * g2 - a12 * g1) / dd;
                let d = add(add(mul(e1, -x1), mul(e2, -x2)), mul(t, -f[2]));
                x = add(x, d);
                if norm(d) < 1e-16 + 1e-15 * norm(x) {
                    break;
                }
                continue;
            }
            let c0 = cross(b.n, t);
            let c1 = cross(t, a.n);
            let c2 = cross(a.n, b.n);
            let d = mul(
                add(add(mul(c0, f[0]), mul(c1, f[1])), mul(c2, f[2])),
                -1.0 / det,
            );
            x = add(x, d);
            step = norm(d);
            miss = a.d.abs().max(b.d.abs());
            if step < 1e-16 + 1e-15 * norm(x) {
                break;
            }
        }
        if lm {
            let a = self.foot(s1, x, cache)?;
            let b = self.foot(s2, x, cache)?;
            let m = a.d.abs().max(b.d.abs());
            if m > 1e-8 {
                return Err(format!(
                    "intersection: surfaces tangent, no common point ({m:.1e} m)"
                ));
            }
            off = foot_off(&a, x).max(foot_off(&b, x));
        }
        if !lm && (step > FOOT_BAR || miss > FOOT_BAR) {
            return self.corrector(s1, s2, g0, t, cache, true);
        }
        if off > FOOT_BAR {
            return Err(format!(
                "intersection: no foot settled ({off:.1e} m off its normal)"
            ));
        }
        Ok(x)
    }

    fn singular(&self, s1: SurfId, s2: SurfId, x: V3) -> bool {
        let mut c = Cache::new();
        match (self.foot(s1, x, &mut c), self.foot(s2, x, &mut c)) {
            (Ok(a), Ok(b)) => a.d.abs().max(b.d.abs()) < 1e-9 && norm(cross(a.n, b.n)) < 1e-6,
            _ => false,
        }
    }

    fn tangent_at(&self, s1: SurfId, s2: SurfId, x: V3, cache: &mut Cache) -> R<V3> {
        let a = self.foot(s1, x, cache)?;
        let b = self.foot(s2, x, cache)?;
        Ok(unit(cross(a.n, b.n)))
    }

    /// March along S1 ∩ S2 from A towards B (or once round, for a ring).
    #[allow(clippy::too_many_arguments)]
    fn march(
        &self,
        s1: SurfId,
        s2: SurfId,
        a: V3,
        b: V3,
        dir0: V3,
        scale: f64,
        ring: bool,
    ) -> R<Vec<V3>> {
        let mut cache = Cache::new();
        let (mut x, mut t);
        if self.singular(s1, s2, a) {
            x = a;
            t = unit(dir0);
        } else {
            x = self.corrector(s1, s2, a, unit(dir0), &mut cache, false)?;
            t = self.tangent_at(s1, s2, x, &mut cache)?;
            if dot(t, dir0) < 0.0 {
                t = mul(t, -1.0);
            }
        }
        let mut pts = vec![x];
        let mut h = scale / 16.0;
        let mut travelled = 0.0;
        let (mut off_b, mut bc) = (0.0, b);
        if !ring && let Ok(q) = self.corrector(s1, s2, b, t, &mut Cache::new(), false) {
            off_b = dist(b, q);
            if off_b > 1e-7 {
                bc = q;
            } else {
                off_b = 0.0;
            }
        }
        for _ in 0..100_000 {
            if !ring && dot(sub(b, x), t) <= h * 1.2 && dist(b, x) <= h * 1.5 + off_b {
                pts.push(bc);
                return Ok(pts);
            }
            if ring && travelled > 3.0 * h && dist(x, a) <= h * 1.2 {
                pts.push(pts[0]);
                return Ok(pts);
            }
            let (mut y, mut t2);
            loop {
                y = self.corrector(s1, s2, add(x, mul(t, h)), t, &mut cache, false)?;
                t2 = self.tangent_at(s1, s2, y, &mut cache)?;
                if dot(t2, t) < 0.0 {
                    t2 = mul(t2, -1.0);
                }
                if dot(t2, t) > (4.0f64).to_radians().cos() || h < scale * 1e-6 {
                    break;
                }
                h /= 2.0;
            }
            travelled += dist(x, y);
            let smooth = dot(t2, t) > (1.0f64).to_radians().cos();
            x = y;
            t = t2;
            pts.push(x);
            if smooth {
                h = (h * 1.5).min(scale / 16.0);
            }
        }
        Err("intersection: march did not reach the end".into())
    }

    /// Exact points from A to B along the chart between them; `None` when the chart is too
    /// coarse to follow.
    #[allow(clippy::too_many_arguments)]
    fn chart_march(
        &self,
        s1: SurfId,
        s2: SurfId,
        a: V3,
        b: V3,
        chart: &[V3],
        forward: Option<bool>,
        ring: bool,
    ) -> R<Option<Vec<V3>>> {
        match self.chart_poly(s1, s2, a, b, chart, forward, ring) {
            Ok(p) => Ok(p),
            Err(e) if e.contains("chart too coarse") => Ok(None),
            Err(e) => Err(e),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn chart_poly(
        &self,
        s1: SurfId,
        s2: SurfId,
        a: V3,
        b: V3,
        chart: &[V3],
        forward: Option<bool>,
        ring: bool,
    ) -> R<Option<Vec<V3>>> {
        let Some(way) = chart_way(chart, a, b, forward, ring) else {
            return Ok(None);
        };
        let mut cache = Cache::new();
        let mut poly = vec![a];
        let n = 16;
        for i in 0..way.len() - 1 {
            let (p, q) = (way[i], way[i + 1]);
            let l = dist(p, q);
            if l < 1e-12 {
                continue;
            }
            let t = unit(sub(q, p));
            let (mut prev, mut prev_s) = (p, 0.0);
            for k in 1..=n {
                let x = if k == n {
                    q
                } else {
                    self.corrector(
                        s1,
                        s2,
                        add(p, mul(sub(q, p), k as f64 / n as f64)),
                        t,
                        &mut cache,
                        false,
                    )
                    .map_err(|e| format!("intersection: chart too coarse to follow ({e})"))?
                };
                let sx = dot(sub(x, p), t);
                if sx.partial_cmp(&prev_s) != Some(std::cmp::Ordering::Greater)
                    || dist(x, prev) > 3.0 * l / n as f64
                {
                    return Err("intersection: chart too coarse to follow".into());
                }
                poly.push(x);
                prev = x;
                prev_s = sx;
            }
        }
        Ok(Some(poly))
    }

    /// The exact point at fraction s of a polyline of exact points (Newton in the plane normal
    /// to the chord), and the polyline's fractions.
    fn poly_fn<'b>(
        &'b self,
        s1: SurfId,
        s2: SurfId,
        poly: &'b [V3],
    ) -> (Vec<f64>, Box<PointFn<'b>>) {
        let mut l = vec![0.0];
        for i in 1..poly.len() {
            l.push(l[i - 1] + dist(poly[i], poly[i - 1]));
        }
        let tot = *l.last().unwrap();
        let tot = if tot > 0.0 { tot } else { 1.0 };
        let ss: Vec<f64> = l.iter().map(|x| x / tot).collect();
        let touch: Vec<V3> = [0, poly.len() - 1]
            .into_iter()
            .filter(|&i| {
                let mut c = Cache::new();
                match (
                    self.foot(s1, poly[i], &mut c),
                    self.foot(s2, poly[i], &mut c),
                ) {
                    (Ok(a), Ok(b)) => norm(cross(a.n, b.n)) < 1e-3,
                    _ => false,
                }
            })
            .map(|i| poly[i])
            .collect();
        let mut feet: Vec<Cache> = Vec::new();
        let mut run = Cache::new();
        let f = move |s: f64| -> R<Option<V3>> {
            let x = s * tot;
            let mut i = 1;
            while i < l.len() - 1 && l[i] < x {
                i += 1;
            }
            let (a, b) = (poly[i - 1], poly[i]);
            let seg = l[i] - l[i - 1];
            let fr = (x - l[i - 1]) / if seg != 0.0 { seg } else { 1.0 };
            if fr <= 0.0 {
                return Ok(Some(a));
            }
            if fr >= 1.0 {
                return Ok(Some(b));
            }
            while feet.len() < i {
                let p = poly[feet.len()];
                let _ = self.foot(s1, p, &mut run);
                let _ = self.foot(s2, p, &mut run);
                feet.push(run.clone());
            }
            let mut seed = feet[i - 1].clone();
            let g = add(a, mul(sub(b, a), fr));
            let next_to_touch = touch
                .iter()
                .any(|t| dist(*t, a) == 0.0 || dist(*t, b) == 0.0);
            let x = match self.corrector(s1, s2, g, unit(sub(b, a)), &mut seed, false) {
                Ok(x) => x,
                // beside an end where the surfaces touch: no point of this curve given there
                Err(_) if next_to_touch => return Ok(None),
                Err(e) => return Err(e),
            };
            // A point of the curve between two of its points is within the chord's sagitta of it
            // (an eighth of the chord for any reasonable bend): further, the corrector landed on
            // another branch (two branches cross where the surfaces touch).
            if dist(x, g) > dist(a, b).max(1e-12) / 4.0 {
                return Ok(None);
            }
            for p in [a, b] {
                if touch.iter().any(|t| dist(*t, p) == 0.0) && dist(x, p) > 2.0 * dist(g, p) + 1e-12
                {
                    return Ok(None);
                }
            }
            Ok(Some(x))
        };
        (ss, Box::new(f))
    }

    fn contact(&self, surfaces: [SurfId; 2], i: usize, x: V3, cache: &mut Cache) -> R<V3> {
        let s = surfaces[i];
        if let SurfKind::Blend { range, .. } = self.g.surfaces[s].kind
            && range[0].abs() < 1e-12
            && range[1].abs() < 1e-12
        {
            let (k, _) = self.spines[&s];
            let t = self.g.curve_project(k, x).0;
            return Ok(self.g.curve_point(k, t));
        }
        Ok(self.foot(s, x, cache)?.q)
    }
}

/// The way from A to B along a chart: A, the chart points between, B. A and B are placed on the
/// chart's polyline by projection (segment and fraction), so two vertices both close to one
/// chart point still fall on either side of it. `forward` (when given) is whether the way runs
/// in the chart's own order (an edge does when it runs along its curve); on a closed curve
/// (`ring`: its chart's ends, or its start and end limits, are one point) the way then wraps
/// round past the end, so the two edges of a ring between the same two vertices take different
/// halves, and an edge round nearly the whole ring takes the long way. Without `forward`, the
/// way runs from A's position to B's in index order. `None` when the chart can't be followed.
fn chart_way(chart: &[V3], a: V3, b: V3, forward: Option<bool>, ring: bool) -> Option<Vec<V3>> {
    let n = chart.len();
    if n < 2 {
        return None;
    }
    let explicit = dist(chart[0], chart[n - 1]) < 1e-9;
    let closed = ring || explicit;
    // the polyline's points: on a closed curve without a repeated end, the closing segment too
    let mut pts: Vec<V3> = chart.to_vec();
    if closed && !explicit {
        pts.push(chart[0]);
    }
    let segs = pts.len() - 1;
    let pos = |q: V3| {
        let mut best = (0.0, f64::INFINITY);
        for k in 0..segs {
            let (p0, p1) = (pts[k], pts[k + 1]);
            let d = sub(p1, p0);
            let l2 = dot(d, d);
            let f = if l2 > 0.0 {
                (dot(sub(q, p0), d) / l2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let x = dist(q, add(p0, mul(d, f)));
            if x < best.1 {
                best = (k as f64 + f, x);
            }
        }
        best.0
    };
    let (pa, pb) = (pos(a), pos(b));
    let total = segs as f64;
    let same_place = dist(a, b) < 1e-12;
    let fwd = match forward {
        Some(f) => f,
        None => {
            if same_place {
                // a closed spine from its limit round to itself
                if !closed {
                    return None;
                }
                true
            } else {
                pb >= pa
            }
        }
    };
    // the polyline points strictly between, in travel order
    let mut mids: Vec<V3> = Vec::new();
    let span = if fwd {
        let d = pb - pa;
        if d > 0.0 {
            d
        } else if closed {
            d + total
        } else {
            return None;
        }
    } else {
        let d = pa - pb;
        if d > 0.0 {
            d
        } else if closed {
            d + total
        } else {
            return None;
        }
    };
    let span = if same_place && closed { total } else { span };
    // walk the integer positions passed
    let wrap = |x: f64| if closed { x.rem_euclid(total) } else { x };
    let step = if fwd { 1.0 } else { -1.0 };
    let mut k = if fwd {
        pa.floor() + 1.0
    } else {
        pa.ceil() - 1.0
    };
    let mut gone = (k - pa).abs();
    while gone < span - 1e-12 {
        let idx = wrap(k).round() as usize;
        if idx < pts.len() {
            mids.push(pts[idx]);
        }
        k += step;
        gone = (k - pa).abs();
        if mids.len() > pts.len() + 1 {
            return None;
        }
    }
    let mut way = vec![a];
    way.extend(mids);
    way.push(b);
    way.dedup_by(|x, y| dist(*x, *y) < 1e-12);
    (way.len() >= 2 && !(way.len() == 2 && dist(way[0], way[1]) < 1e-12)).then_some(way)
}

/// Whether an intersection curve is a closed ring: its start and end limits are one point.
fn ring_of(g: &Geo, c: CurveId) -> bool {
    match &g.curves[c] {
        Curve::Intersection {
            start: Some(a),
            end: Some(b),
            ..
        } => match (a.hvec.first(), b.hvec.first()) {
            (Some(x), Some(y)) => dist(*x, *y) < 1e-9,
            _ => false,
        },
        _ => false,
    }
}

fn nearest_chart(chart: &[V3], q: V3) -> usize {
    let mut best = (0, f64::INFINITY);
    for (i, x) in chart.iter().enumerate() {
        let d = dist(*x, q);
        if d < best.1 {
            best = (i, d);
        }
    }
    best.0
}

// ---------------- spines and blends ----------------

/// Every blend's evaluable spine: exact curves as they are, an intersection spine fitted tightly.
pub fn fit_spines(m: &mut Model, tol: f64) -> R<HashMap<SurfId, (CurveId, f64)>> {
    let mut spines: HashMap<SurfId, (CurveId, f64)> = HashMap::new();
    let blends: Vec<SurfId> = (0..m.geo.surfaces.len())
        .filter(|&s| matches!(m.geo.surfaces[s].kind, SurfKind::Blend { .. }))
        .collect();
    let basis = |m: &Model, b: SurfId| {
        let SurfKind::Blend { spine, .. } = m.geo.surfaces[b].kind else {
            unreachable!()
        };
        match m.geo.curves[spine] {
            Curve::Trimmed { basis, .. } => basis,
            _ => spine,
        }
    };
    // Exact spines as they are.
    for &b in &blends {
        let c = basis(m, b);
        if matches!(
            m.geo.curves[c],
            Curve::Line { .. } | Curve::Circle { .. } | Curve::Ellipse { .. } | Curve::BSpline(_)
        ) {
            spines.insert(b, (c, 0.0));
        } else if !matches!(m.geo.curves[c], Curve::Intersection { .. }) {
            return Err(format!(
                "blend: spine {:?}",
                std::mem::discriminant(&m.geo.curves[c])
            ));
        }
    }
    // Intersection spines fitted in parallel; a spine on a blend needs that blend's spine
    // first, so a few passes.
    enum Got {
        Fit(BCurve, f64),
        Wait,
    }
    for _pass in 0..8 {
        let todo: Vec<SurfId> = blends
            .iter()
            .copied()
            .filter(|b| !spines.contains_key(b))
            .collect();
        if todo.is_empty() {
            break;
        }
        let results = {
            let (g, sp) = (&m.geo, &spines);
            let mm = &*m;
            crate::par::map(&todo, |&b| -> R<Got> {
                let c = basis(mm, b);
                let Curve::Intersection {
                    surfaces,
                    chart,
                    start,
                    end,
                    chordal,
                } = &g.curves[c]
                else {
                    unreachable!()
                };
                let (Some(st), Some(en)) = (start, end) else {
                    return Err("blend: intersection spine without limits".into());
                };
                let (a, z) = (st.hvec[0], en.hvec[0]);
                let ctx = Ctx { g, spines: sp };
                let attempt = (|| -> R<Fitted> {
                    let cd = if chart.len() > 1 {
                        sub(chart[1], chart[0])
                    } else {
                        sub(z, a)
                    };
                    let scale: f64 = chart.windows(2).map(|w| dist(w[0], w[1])).sum();
                    let poly = match ctx.chart_march(
                        surfaces[0],
                        surfaces[1],
                        a,
                        z,
                        chart,
                        None,
                        dist(a, z) < 1e-9,
                    )? {
                        Some(p) => p,
                        None => {
                            ctx.march(surfaces[0], surfaces[1], a, z, cd, scale.max(1e-6), false)?
                        }
                    };
                    // A spine's limit point can sit a little off the intersection (the spine
                    // runs on past where the offsets meet): the polyline ends on the curve.
                    let mut poly = poly;
                    let n = poly.len();
                    if n > 2 {
                        for k in [0, n - 1] {
                            let (p, q) = (poly[k], poly[if k > 0 { k - 1 } else { 1 }]);
                            if ctx.singular(surfaces[0], surfaces[1], p) {
                                continue;
                            }
                            // corrected in the plane through the end normal to the last step:
                            // the curve's own point there, still ahead of the step before
                            if let Ok(x) = ctx.corrector(
                                surfaces[0],
                                surfaces[1],
                                p,
                                unit(sub(p, q)),
                                &mut Cache::new(),
                                false,
                            ) && dist(x, p) > tol / 10.0
                                && dist(x, p) < 1e-4
                                && dot(sub(x, q), sub(p, q)) > 0.0
                            {
                                poly[k] = x;
                            }
                        }
                    }
                    let (ss, mut f) = ctx.poly_fn(surfaces[0], surfaces[1], &poly);
                    fit_points(&mut *f, &ss, tol / 10.0, Some(&poly), None)
                })();
                match attempt {
                    Ok(r) => Ok(Got::Fit(r.curve, r.error)),
                    Err(e) if e.contains("blend without a spine") => Ok(Got::Wait),
                    // The exact spine can't be followed (a touching end, a foot that won't
                    // settle): Parasolid's chart, within its chordal error.
                    Err(e) => {
                        let fake = Edge {
                            id: 0,
                            v: None,
                            curve: c,
                            same_sense: true,
                            tolerance: 0.0,
                            pcurves: Vec::new(),
                            tolerant: false,
                        };
                        match chart_edge(
                            &fake,
                            chart,
                            Some((a, z)),
                            *chordal,
                            None,
                            dist(a, z) < 1e-9,
                        ) {
                            Some((curve, _, _, err)) => Ok(Got::Fit(curve, err)),
                            None => Err(format!("blend spine: {e}")),
                        }
                    }
                }
            })
        };
        let mut progress = false;
        for (b, r) in todo.into_iter().zip(results) {
            if let Got::Fit(curve, err) = r? {
                let id = m.geo.add_curve(Curve::BSpline(curve));
                spines.insert(b, (id, err));
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }
    Ok(spines)
}

/// A rolling-ball blend face as a rational B-spline surface: cubic along the spine, each section
/// the exact circular arc (a rational quadratic). Returns the surface, its error and the spine
/// range it covers.
fn blend_surface(
    ctx: &Ctx,
    b: SurfId,
    face: &Face,
    m: &Model,
    tol: f64,
) -> R<(BSurf, f64, [f64; 2])> {
    let SurfKind::Blend {
        blend_type,
        surfaces,
        range,
        start,
        end,
        ..
    } = ctx.g.surfaces[b].kind.clone()
    else {
        return Err("not a blend".into());
    };
    if blend_type != 'R' && blend_type != 'E' {
        return Err(format!("blend: type {blend_type}"));
    }
    let r = range[0].abs();
    if !const_radius(range) {
        return Err("blend: variable or chamfer blend".into());
    }
    let (sp, sp_err) = *ctx.spines.get(&b).ok_or("blend without a spine")?;
    let g = ctx.g;
    let mut cache = Cache::new();
    let mut pts = Vec::new();
    for l in &face.loops {
        for co in &l.coedges {
            let e = &m.edges[&co.edge];
            if let Some(v) = e.v {
                pts.push(m.vertices[&v[0]].p);
                pts.push(m.vertices[&v[1]].p);
            }
            let mut c = e.curve;
            if let Curve::Trimmed { basis, .. } = g.curves[c] {
                c = basis;
            }
            match &g.curves[c] {
                Curve::Intersection { chart, .. } => {
                    for q in chart {
                        let t = g.curve_project(sp, *q).0;
                        if (dist(*q, g.curve_point(sp, t)) - r).abs() < r * 0.5 {
                            pts.push(*q);
                        }
                    }
                }
                Curve::SpCurve { .. } => {}
                _ => {
                    if let Some(v) = e.v {
                        let a = g.curve_project(c, m.vertices[&v[0]].p).0;
                        let z = g.curve_project(c, m.vertices[&v[1]].p).0;
                        let mut dz = z - a;
                        if periodic(g, c) {
                            dz = if e.same_sense {
                                modp(dz, TAU)
                            } else {
                                -modp(-dz, TAU)
                            };
                        }
                        for k in 1..8 {
                            pts.push(g.curve_point(c, a + dz * k as f64 / 8.0));
                        }
                    }
                }
            }
        }
    }
    if pts.is_empty() {
        return Err("blend face without a boundary".into());
    }
    let reference = g.curve_project(sp, pts[0]).0;
    let off = |q: V3, t: f64| (dist(q, g.curve_point(sp, t)) - r).abs();
    let ts: Vec<f64> = pts
        .iter()
        .map(|&q| {
            let t = spine_param(g, sp, q, Some(reference));
            if periodic(g, sp) {
                return t;
            }
            let gl = g.curve_project(sp, q).0;
            if off(q, gl) < off(q, t) - 1e-9 { gl } else { t }
        })
        .collect();
    let mut t0 = ts.iter().copied().fold(f64::INFINITY, f64::min);
    let mut t1 = ts.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let span = t1 - t0;
    let lims: Vec<f64> = [start, end]
        .into_iter()
        .flatten()
        .filter(|x| x.kind == 'T' && !x.hvec.is_empty())
        .map(|x| spine_param(g, sp, x.hvec[0], Some(reference)))
        .collect();
    t0 -= span * 0.02;
    t1 += span * 0.02;
    for x in lims {
        if (x - t0).abs() < span * 0.05 {
            t0 = t0.max(x);
        }
        if (x - t1).abs() < span * 0.05 {
            t1 = t1.min(x);
        }
    }
    if !periodic(g, sp) {
        let [a, z] = g.curve_range(sp);
        t0 = t0.max(a);
        t1 = t1.min(z);
    }
    // A face all the way round a closed spine (a fillet round a boss): exactly one turn, and
    // the surface closed in u, so its ring loops wind round it.
    let [slo, shi] = g.curve_range(sp);
    let closed_bspline = matches!(g.curves[sp], Curve::BSpline(_))
        && dist(g.curve_point(sp, slo), g.curve_point(sp, shi)) < 1e-9;
    let rings = face
        .loops
        .iter()
        .any(|l| l.coedges.len() == 1 && m.edges[&l.coedges[0].edge].v.is_none());
    let full_turn = (periodic(g, sp) && span > 0.75 * TAU)
        || (closed_bspline && (rings || span > 0.75 * (shi - slo)));
    if full_turn {
        if periodic(g, sp) {
            t0 = reference - PI;
            t1 = reference + PI;
        } else {
            t0 = slo;
            t1 = shi;
        }
    }
    let mut segs = 1;
    let section = |t: f64, segs: usize, cache: &mut Cache| -> R<(f64, Vec<[f64; 4]>)> {
        let c = g.curve_point(sp, t);
        let p1 = ctx.contact(surfaces, 0, c, cache)?;
        let p2 = ctx.contact(surfaces, 1, c, cache)?;
        let (a1, a2) = (sub(p1, c), sub(p2, c));
        let den = norm(a1) * norm(a2);
        let th = (dot(a1, a2) / if den > 0.0 { den } else { 1.0 })
            .clamp(-1.0, 1.0)
            .acos();
        let h = |p: V3, w: f64| [p[0] * w, p[1] * w, p[2] * w, w];
        if segs == 1 {
            let w = (th / 2.0).cos();
            let bis = unit(add(a1, a2));
            let mid = if norm(add(a1, a2)) < 1e-15 {
                p1
            } else {
                add(c, mul(bis, r / w))
            };
            return Ok((th, vec![h(p1, 1.0), h(mid, w), h(p2, 1.0)]));
        }
        let bis = unit(add(a1, a2));
        let q = add(c, mul(bis, r));
        let w = (th / 4.0).cos();
        let m1 = add(c, mul(unit(add(a1, mul(bis, r))), r / w));
        let m2 = add(c, mul(unit(add(a2, mul(bis, r))), r / w));
        Ok((
            th,
            vec![h(p1, 1.0), h(m1, w), h(q, 1.0), h(m2, w), h(p2, 1.0)],
        ))
    };
    let mut max_th: f64 = 0.0;
    for k in 0..=16 {
        max_th = max_th.max(section(t0 + (t1 - t0) * k as f64 / 16.0, 1, &mut cache)?.0);
    }
    if max_th > 2.2 {
        segs = 2;
    }
    if max_th > 3.1 {
        return Err(format!("blend: section arc of {max_th} rad"));
    }
    let mut us: Vec<f64> = (0..=8).map(|k| t0 + (t1 - t0) * k as f64 / 8.0).collect();
    let kv = if segs == 1 {
        vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0]
    } else {
        vec![0.0, 0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 1.0]
    };
    let mut secs: Vec<Vec<[f64; 4]>> = Vec::new();
    for &u in &us {
        secs.push(section(u, segs, &mut cache)?.1);
    }
    let mut surf = None;
    let mut error = f64::INFINITY;
    for _round in 0..14 {
        let params: Vec<f64> = us.iter().map(|u| (u - t0) / (t1 - t0)).collect();
        let rows = secs[0].len();
        let mut cols = Vec::new();
        for j in 0..rows {
            let pts: Vec<Vec<f64>> = secs.iter().map(|s| s[j].to_vec()).collect();
            cols.push(interp(&pts, &params, 3)?);
        }
        let ku = cols[0].2.clone();
        let nu = cols[0].1.len();
        let mut ctrl = Vec::new();
        let mut weights = Vec::new();
        for i in 0..nu {
            let mut row = Vec::new();
            let mut wrow = Vec::new();
            for col in &cols {
                let h = &col.1[i];
                row.push([h[0] / h[3], h[1] / h[3], h[2] / h[3]]);
                wrow.push(h[3]);
            }
            ctrl.push(row);
            weights.push(wrow);
        }
        let s = BSurf {
            du: 3,
            dv: 2,
            ctrl,
            weights: Some(weights),
            ku,
            kv: kv.clone(),
            u_periodic: false,
            v_periodic: false,
            u_closed: full_turn,
            v_closed: false,
            grid: Default::default(),
        };
        let mut bad = Vec::new();
        error = 0.0;
        for i in 0..us.len() - 1 {
            let mut e: f64 = 0.0;
            for fr in [0.5, 0.25, 0.75] {
                for v in [0.0, 0.2, 0.4, 0.5, 0.6, 0.8, 1.0] {
                    let x = s.eval(params[i] + (params[i + 1] - params[i]) * fr, v).p;
                    let t = spine_param(g, sp, x, Some(us[i]));
                    e = e.max((dist(x, g.curve_point(sp, t)) - r).abs());
                }
            }
            error = error.max(e);
            if e > tol {
                bad.push(i);
            }
        }
        surf = Some(s);
        if bad.is_empty() || us.len() > 4000 {
            break;
        }
        let (mut nu2, mut ns) = (Vec::new(), Vec::new());
        for i in 0..us.len() {
            nu2.push(us[i]);
            ns.push(secs[i].clone());
            if bad.contains(&i) {
                let mid = (us[i] + us[i + 1]) / 2.0;
                nu2.push(mid);
                ns.push(section(mid, segs, &mut cache)?.1);
            }
        }
        us = nu2;
        secs = ns;
    }
    Ok((surf.unwrap(), error.max(sp_err), [t0, t1]))
}

/// Fits every blend face; each face on a blend gets its own fit (a blend can carry several
/// faces over different spine ranges). Records the fits in `fits`.
pub fn fit_blend_faces(
    m: &mut Model,
    tol: f64,
    report: &mut Report,
    fits: &mut BlendFits,
) -> R<()> {
    let has_blend = m.faces.iter().any(|f| {
        matches!(m.geo.surfaces[f.surface].kind, SurfKind::Blend { .. } | SurfKind::BlendBound { .. })
    }) || m.edges.values().any(|e| {
        matches!(&m.geo.curves[e.curve], Curve::Intersection { surfaces, .. }
            if surfaces.iter().any(|s| matches!(m.geo.surfaces[*s].kind, SurfKind::Blend { .. } | SurfKind::BlendBound { .. })))
    });
    if !has_blend {
        return Ok(());
    }
    fits.spines = fit_spines(m, tol)?;
    let mut made = Vec::new();
    let mut on_blends = Vec::new();
    for (i, f) in m.faces.iter().enumerate() {
        match m.geo.surfaces[f.surface].kind {
            SurfKind::Blend { .. } => on_blends.push(i),
            SurfKind::BlendBound { .. } => {
                return Err(format!("face {} lies on a blend boundary surface", f.id));
            }
            _ => {}
        }
    }
    let results = {
        let mm = &*m;
        let ctx = Ctx {
            g: &mm.geo,
            spines: &fits.spines,
        };
        crate::par::map(&on_blends, |&i| {
            let f = &mm.faces[i];
            blend_surface(&ctx, f.surface, f, mm, tol).map_err(|e| format!("face {}: {e}", f.id))
        })
    };
    for (i, r) in on_blends.into_iter().zip(results) {
        let (surf, err, range) = r?;
        if std::env::var_os("CADRS_PS_PROFILE").is_some() && err > 1e-6 {
            let s = m.faces[i].surface;
            if let SurfKind::Blend {
                range: rr,
                spine,
                surfaces,
                ..
            } = &m.geo.surfaces[s].kind
            {
                let sp = fits.spines.get(&s);
                let kinds: Vec<String> = surfaces
                    .iter()
                    .map(|&q| {
                        format!("{:?}", m.geo.surfaces[q].kind)
                            .chars()
                            .take_while(|c| c.is_alphanumeric())
                            .collect()
                    })
                    .collect();
                eprintln!(
                    "blend face {} (surface {s}) error {err:.2e}: radius {rr:?}, spine {} (fit error {:?}), supports {kinds:?}, spine range {range:?}, u knots {}",
                    m.faces[i].id,
                    format!("{:?}", m.geo.curves[*spine])
                        .chars()
                        .take(12)
                        .collect::<String>(),
                    sp.map(|x| x.1),
                    surf.ku.len()
                );
            }
        }
        report.fitted_surfaces += 1;
        if err > report.max_error {
            report.max_error = err;
            report.worst = format!("face {}", m.faces[i].id);
        }
        made.push((i, m.faces[i].surface, surf, range));
    }
    for (i, raw, surf, range) in made {
        let id = m.geo.add_surface(Surface {
            kind: SurfKind::BSpline(surf),
            sense: 1.0,
            node: 0,
            fitted: true,
        });
        fits.u_range.insert(id, range);
        fits.by_face.insert(m.faces[i].id, (raw, id));
        m.faces[i].surface = id;
    }
    Ok(())
}

/// The blend fits made for one model.
#[derive(Default)]
pub struct BlendFits {
    pub spines: HashMap<SurfId, (CurveId, f64)>,
    /// face id → (raw blend, its fit)
    pub by_face: HashMap<usize, (SurfId, SurfId)>,
    /// fitted surface → the spine range it covers
    pub u_range: HashMap<SurfId, [f64; 2]>,
}

impl BlendFits {
    /// The fit of raw surface `q` for an edge: the fit of the face on `q` the edge bounds.
    fn fitted(&self, m: &Model, q: SurfId, edge: usize) -> SurfId {
        for f in &m.faces {
            if let Some(&(raw, fit)) = self.by_face.get(&f.id)
                && raw == q
                && f.loops
                    .iter()
                    .any(|l| l.coedges.iter().any(|c| c.edge == edge))
            {
                return fit;
            }
        }
        self.by_face
            .values()
            .find(|(raw, _)| *raw == q)
            .map(|x| x.1)
            .unwrap_or(q)
    }
}

// ---------------- edges ----------------

/// Fits an INTERSECTION or SP_CURVE edge as a cubic B-spline through its vertices.
pub fn edge_curve(m: &Model, e: &Edge, c: CurveId, tol: f64, fits: &BlendFits) -> R<EdgeFit> {
    let p0 = e.v.map(|v| m.vertices[&v[0]].p);
    let p1 = e.v.map(|v| m.vertices[&v[1]].p);
    let vtol =
        e.v.map(|v| [m.vertices[&v[0]].tolerance, m.vertices[&v[1]].tolerance])
            .unwrap_or([0.0; 2]);
    let ctx = Ctx {
        g: &m.geo,
        spines: &fits.spines,
    };
    let mut from_chart = false;
    let (curve, t0, t1, error) = match m.geo.curves[c].clone() {
        Curve::SpCurve {
            surface,
            c2,
            tolerance,
        } => {
            let s = fits.fitted(m, surface, e.id);
            let mut r = spcurve_edge(
                &ctx,
                e,
                s,
                &c2,
                tolerance,
                p0.zip(p1),
                tol,
                vtol,
                fits.u_range.get(&s).copied(),
            );
            // On a fitted blend the 2D curve is in Parasolid's (u, v): when it misses, fit a fin
            // on a surface evaluated exactly instead.
            if m.geo.surfaces[s].fitted && r.as_ref().map_or(true, |x| x.3 > tol) {
                for pc in &e.pcurves {
                    let mut k = pc.curve;
                    if let Curve::Trimmed { basis, .. } = m.geo.curves[k] {
                        k = basis;
                    }
                    let Curve::SpCurve {
                        surface: s2,
                        c2: c22,
                        tolerance: t2,
                    } = m.geo.curves[k].clone()
                    else {
                        continue;
                    };
                    if blendish(&m.geo, s2) {
                        continue;
                    }
                    if let Ok(alt) =
                        spcurve_edge(&ctx, e, s2, &c22, t2, p0.zip(p1), tol, vtol, None)
                        && r.as_ref().map_or(true, |x| alt.3 < x.3)
                    {
                        r = Ok(alt);
                    }
                }
            }
            r?
        }
        Curve::Intersection {
            surfaces, chart, ..
        } => {
            let bb = surfaces
                .iter()
                .position(|s| matches!(m.geo.surfaces[*s].kind, SurfKind::BlendBound { .. }));
            if let Some(i) = bb {
                contact_edge(
                    &ctx,
                    e,
                    surfaces,
                    i,
                    &chart,
                    p0.zip(p1),
                    tol,
                    ring_of(&m.geo, c),
                )?
            } else if let Some(x) = swept_plane_edge(&ctx, e, surfaces, &chart, p0.zip(p1)) {
                x
            } else {
                match intersection_edge(
                    &ctx,
                    e,
                    surfaces,
                    &chart,
                    p0.zip(p1),
                    tol,
                    ring_of(&m.geo, c),
                ) {
                    Ok(x) => x,
                    // The exact curve can't be followed (a foot that won't settle near a
                    // tangency): Parasolid's own chart, within its chordal error, pinned to the
                    // vertices.
                    Err(err) => {
                        from_chart = true;
                        chart_edge(
                            e,
                            &chart,
                            p0.zip(p1),
                            chordal_of(&m.geo, c),
                            Some(e.same_sense),
                            ring_of(&m.geo, c),
                        )
                        .ok_or_else(|| format!("{err}; and its chart can't stand in"))?
                    }
                }
            }
        }
        _ => return Err(format!("edge {}: no fit for its curve", e.id)),
    };
    Ok(EdgeFit {
        from_chart,
        curve,
        t0,
        t1,
        error,
    })
}

fn chordal_of(g: &Geo, c: CurveId) -> f64 {
    match &g.curves[c] {
        Curve::Intersection { chordal, .. } => *chordal,
        _ => 0.0,
    }
}

/// A cubic through the chart points between the edge's vertices (or all of them for a ring),
/// pinned to the vertices. Its error is the chart's own chordal error.
fn chart_edge(
    e: &Edge,
    chart: &[V3],
    ends: Option<(V3, V3)>,
    chordal: f64,
    forward: Option<bool>,
    ring: bool,
) -> Option<Out> {
    if chart.len() < 2 {
        return None;
    }
    let mut pts: Vec<V3> = match ends {
        None if e.same_sense => chart.to_vec(),
        None => chart.iter().rev().copied().collect(),
        Some((a, b)) => chart_way(chart, a, b, forward, ring).unwrap_or_else(|| vec![a, b]),
    };
    pts.dedup_by(|x, y| dist(*x, *y) < 1e-12);
    if pts.len() < 2 {
        return None;
    }
    let curve = cubic_through(&pts, &chord_params(&pts)).ok()?;
    let [lo, hi] = curve.range();
    Some((curve, lo, hi, chordal.max(1e-7)))
}

fn blendish(g: &Geo, s: SurfId) -> bool {
    match g.surfaces[s].kind {
        SurfKind::Blend { .. } | SurfKind::BlendBound { .. } => true,
        SurfKind::Offset { basis, .. } => blendish(g, basis),
        _ => false,
    }
}

type Out = (BCurve, f64, f64, f64);

fn finish(r: Fitted, forward: bool) -> Out {
    let [a, b] = r.curve.range();
    if forward {
        (r.curve, a, b, r.error)
    } else {
        (r.curve, b, a, r.error)
    }
}

/// A swept B-spline surface cut by a plane is its profile projected along the sweep onto the
/// plane: an affine map, so an exact B-spline.
fn swept_plane_edge(
    ctx: &Ctx,
    e: &Edge,
    surfaces: [SurfId; 2],
    chart: &[V3],
    ends: Option<(V3, V3)>,
) -> Option<Out> {
    let g = ctx.g;
    let sw = surfaces
        .iter()
        .position(|s| matches!(g.surfaces[*s].kind, SurfKind::Swept { .. }))?;
    let SurfKind::Swept { curve, d } = g.surfaces[surfaces[sw]].kind else {
        return None;
    };
    let SurfKind::Plane { p, n, .. } = g.surfaces[surfaces[1 - sw]].kind else {
        return None;
    };
    let Curve::BSpline(bc) = &g.curves[curve] else {
        return None;
    };
    let dn = dot(d, n);
    if dn.abs() < 1e-9 || chart.len() < 2 {
        return None;
    }
    let mut proj = bc.clone();
    for q in &mut proj.ctrl {
        *q = add(*q, mul(d, dot(sub(p, *q), n) / dn));
    }
    let [lo, hi] = proj.range();
    let way = |q: V3| {
        let i = nearest_chart(chart, q);
        let dd = if i < chart.len() - 1 {
            sub(chart[i + 1], chart[i])
        } else {
            sub(chart[i], chart[i - 1])
        };
        if e.same_sense { dd } else { mul(dd, -1.0) }
    };
    let project = |q: V3| {
        let mut best = (lo, f64::INFINITY);
        let n = (proj.ctrl.len() * 16).max(64);
        for i in 0..=n {
            let t = lo + (hi - lo) * i as f64 / n as f64;
            let dd = dist(q, proj.eval(t).0);
            if dd < best.1 {
                best = (t, dd);
            }
        }
        let t = nearest_param(&proj, q, best.0);
        (t, dist(q, proj.eval(t).0))
    };
    match ends {
        None => {
            let (t, dd) = project(chart[0]);
            if dd > 1e-7 {
                return None;
            }
            let fwd = dot(proj.eval(t).1, way(chart[0])) > 0.0;
            Some(if fwd {
                (proj, lo, hi, dd)
            } else {
                (proj, hi, lo, dd)
            })
        }
        Some((p0, p1)) => {
            let (a, da) = project(p0);
            let (b, db) = project(p1);
            if da.max(db) > 1e-7 {
                return None;
            }
            let fwd = dot(proj.eval(a).1, way(p0)) > 0.0;
            if fwd != (b > a) {
                return None;
            }
            Some((proj, a, b, da.max(db)))
        }
    }
}

fn intersection_edge(
    ctx: &Ctx,
    e: &Edge,
    s: [SurfId; 2],
    chart: &[V3],
    ends: Option<(V3, V3)>,
    tol: f64,
    closed_curve: bool,
) -> R<Out> {
    if chart.len() < 2 {
        return Err(format!("edge {}: intersection without a chart", e.id));
    }
    let ring = ends.is_none();
    let (a, b) = ends.unwrap_or((chart[0], chart[0]));
    let ia = nearest_chart(chart, a);
    let cd = if ia < chart.len() - 1 {
        sub(chart[ia + 1], chart[ia])
    } else {
        sub(chart[ia], chart[ia - 1])
    };
    let dir = if e.same_sense { cd } else { mul(cd, -1.0) };
    let mut scale: f64 = chart.windows(2).map(|w| dist(w[0], w[1])).sum();
    if !ring {
        scale = scale.min(4.0 * dist(a, b)).max(dist(a, b));
    }
    let scale = if scale > 0.0 { scale } else { 1e-3 };
    let sa = !ring && ctx.singular(s[0], s[1], a);
    let sb = !ring && ctx.singular(s[0], s[1], b);
    let mut poly = None;
    if !ring {
        poly = ctx.chart_march(s[0], s[1], a, b, chart, Some(e.same_sense), closed_curve)?;
    }
    let mut poly = match poly {
        Some(p) => p,
        None if sa && !sb => {
            let ib = nearest_chart(chart, b);
            let cb = if ib > 0 {
                sub(chart[ib], chart[ib - 1])
            } else {
                sub(chart[ib + 1], chart[ib])
            };
            let mut p = ctx.march(
                s[0],
                s[1],
                b,
                a,
                if e.same_sense { mul(cb, -1.0) } else { cb },
                scale,
                false,
            )?;
            p.reverse();
            p
        }
        None => ctx.march(s[0], s[1], a, b, dir, scale, ring)?,
    };
    if !ring {
        let n = poly.len();
        for k in [0, n - 1] {
            let p = poly[k];
            let q = poly[if k > 0 { k - 1 } else { 1 }];
            if ctx.singular(s[0], s[1], p) {
                continue;
            }
            if let Ok(x) = ctx.corrector(s[0], s[1], p, unit(sub(p, q)), &mut Cache::new(), false)
                && dist(x, p) > tol
                && dist(x, p) < dist(p, q) / 4.0
            {
                poly[k] = x;
            }
        }
    }
    let (ss, mut f) = ctx.poly_fn(s[0], s[1], &poly);
    let r = fit_points(&mut *f, &ss, tol, Some(&poly), None)?;
    Ok(finish(r, true))
}

/// The ends a fit is pinned to: a vertex within its tolerance of the curve but off by more than
/// the fit bar keeps its tolerance and the curve ends on its own point.
fn ends_for(
    f: &mut PointFn,
    s0: f64,
    s1: f64,
    ends: Option<[V3; 2]>,
    tol: f64,
    tols: Option<[f64; 2]>,
) -> R<Option<[V3; 2]>> {
    let Some(mut out) = ends else { return Ok(None) };
    for (i, x) in [s0, s1].into_iter().enumerate() {
        if let Some(q) = f(x)? {
            let gap = dist(q, out[i]);
            if gap > tol && gap <= tols.map_or(0.0, |t| t[i]) {
                out[i] = q;
            }
        }
    }
    Ok(Some(out))
}

fn nearest01(f: &dyn Fn(f64) -> V3, q: V3, mut t: f64, mut h: f64) -> f64 {
    let mut bd = dist(f(t), q);
    for _ in 0..50 {
        for x in [t - h, t + h] {
            if !(0.0..=1.0).contains(&x) {
                continue;
            }
            let d = dist(f(x), q);
            if d < bd {
                bd = d;
                t = x;
            }
        }
        h /= 2.0;
    }
    t
}

/// The contact curve of a blend with one of its supports: the feet of the spine on the support.
#[allow(clippy::too_many_arguments)]
fn contact_edge(
    ctx: &Ctx,
    e: &Edge,
    s: [SurfId; 2],
    bb_at: usize,
    chart: &[V3],
    ends: Option<(V3, V3)>,
    tol: f64,
    ring: bool,
) -> R<Out> {
    let g = ctx.g;
    let SurfKind::BlendBound { boundary, blend } = g.surfaces[s[bb_at]].kind else {
        unreachable!()
    };
    let support = s[1 - bb_at];
    let SurfKind::Blend {
        surfaces: supports, ..
    } = g.surfaces[blend].kind
    else {
        return Err("blend boundary without a blend".into());
    };
    let same_geometry = |a: SurfId, b: SurfId| {
        format!("{:?}", g.surfaces[a].kind) == format!("{:?}", g.surfaces[b].kind)
    };
    // The support this contact is with: the surface itself when it is one of the blend's
    // supports.
    let (sp0, _) = *ctx.spines.get(&blend).ok_or("blend without a spine")?;
    // Else the side whose contact passes through the edge's own point (a vertex, or the chart's
    // first point for a ring): the edge's surface can be a node of its own with geometry of its
    // own (head_back's edges 824 and 826, BLEND_BOUND boundaries 1 and 0, would both match
    // support 0 by the boundary).
    let by_point = || -> Option<usize> {
        let p = ends.map(|(a, _)| a).or_else(|| chart.first().copied())?;
        let t = g.curve_project(sp0, p).0;
        let c = g.curve_point(sp0, t);
        let d: Vec<f64> = (0..2)
            .map(|k| {
                ctx.contact(supports, k, c, &mut Cache::new())
                    .map(|q| dist(q, p))
                    .unwrap_or(f64::INFINITY)
            })
            .collect();
        (d[0].min(d[1]).is_finite() && (d[0] - d[1]).abs() > 1e-9)
            .then(|| if d[0] < d[1] { 0 } else { 1 })
    };
    let i = supports
        .iter()
        .position(|&x| x == support)
        .or_else(by_point)
        .or_else(|| supports.iter().position(|&x| same_geometry(x, support)))
        .unwrap_or((boundary - 1).clamp(0, 1) as usize);
    let (sp, _) = *ctx.spines.get(&blend).ok_or("blend without a spine")?;
    let cache = std::cell::RefCell::new(Cache::new());
    let point = |t: f64| -> R<V3> {
        ctx.contact(supports, i, g.curve_point(sp, t), &mut cache.borrow_mut())
    };
    let [lo, hi] = g.curve_range(sp);
    let param_of = |p: V3| -> R<f64> {
        let k = 400;
        let mut best = (lo, f64::INFINITY);
        for j in 0..=k {
            let t = lo + (hi - lo) * j as f64 / k as f64;
            let d = dist(point(t)?, p);
            if d < best.1 {
                best = (t, d);
            }
        }
        let (mut a, mut z) = (
            (best.0 - (hi - lo) / k as f64).max(lo),
            (best.0 + (hi - lo) / k as f64).min(hi),
        );
        for _ in 0..100 {
            let m1 = a + (z - a) * 0.382;
            let m2 = a + (z - a) * 0.618;
            if dist(point(m1)?, p) < dist(point(m2)?, p) {
                z = m2;
            } else {
                a = m1;
            }
        }
        Ok((a + z) / 2.0)
    };
    let mut f = |t: f64| point(t).map(Some);
    match ends {
        None => {
            if dist(point(lo)?, point(hi)?) > tol {
                return Err("blend boundary: closed contact curve on an open spine".into());
            }
            let ss: Vec<f64> = (0..=32).map(|k| lo + (hi - lo) * k as f64 / 32.0).collect();
            let p = point(lo)?;
            let r = fit_points(&mut f, &ss, tol, None, Some([p, p]))?;
            if chart.len() < 2 {
                return Ok(finish(r, true));
            }
            let want = mul(
                sub(chart[1], chart[0]),
                if e.same_sense { 1.0 } else { -1.0 },
            );
            let t = param_of(chart[0])?;
            let h = (hi - lo) * 1e-4;
            let fwd = dot(sub(point((t + h).min(hi))?, point((t - h).max(lo))?), want) > 0.0;
            Ok(finish(r, fwd))
        }
        Some((p0, p1)) => {
            let (ta, tb) = (param_of(p0)?, param_of(p1)?);
            // A closed spine (a ring round a cone or cylinder): the contact runs from A to B one
            // way or the other round it. The edge's chart says which: the way through its
            // middle point.
            let period = hi - lo;
            let closed = dist(point(lo)?, point(hi)?) <= tol.max(1e-9) && period.is_finite();
            let way = closed
                .then(|| chart_way(chart, p0, p1, Some(e.same_sense), ring))
                .flatten();
            if let Some(way) = way.filter(|w| w.len() > 2) {
                let tm = param_of(way[way.len() / 2])?;
                let ahead = |t: f64| (t - ta).rem_euclid(period);
                let forward = ahead(tm) < ahead(tb);
                let span = if forward {
                    ahead(tb)
                } else {
                    -(ta - tb).rem_euclid(period)
                };
                let span = if span == 0.0 {
                    if forward { period } else { -period }
                } else {
                    span
                };
                let wrap = |t: f64| lo + (t - lo).rem_euclid(period);
                let mut g = |x: f64| -> R<Option<V3>> { point(wrap(ta + span * x)).map(Some) };
                let ss: Vec<f64> = (0..=16).map(|k| k as f64 / 16.0).collect();
                let end_of = |p: V3, t: f64| -> R<V3> {
                    let q = point(t)?;
                    Ok(if dist(p, q) <= tol { p } else { q })
                };
                let (q0, q1) = (end_of(p0, ta)?, end_of(p1, tb)?);
                let r = fit_points(&mut g, &ss, tol, None, Some([q0, q1]))?;
                return Ok(finish(r, true));
            }
            let (a, z) = (ta.min(tb), ta.max(tb));
            let ss: Vec<f64> = (0..=16).map(|k| a + (z - a) * k as f64 / 16.0).collect();
            let end_of = |p: V3, t: f64| -> R<V3> {
                let q = point(t)?;
                Ok(if dist(p, q) <= tol { p } else { q })
            };
            let (q0, q1) = (end_of(p0, ta)?, end_of(p1, tb)?);
            let r = fit_points(
                &mut f,
                &ss,
                tol,
                None,
                Some(if ta < tb { [q0, q1] } else { [q1, q0] }),
            )?;
            Ok(finish(r, ta <= tb))
        }
    }
}

/// An SP_CURVE edge: the surface's image of its 2D B-spline, fitted.
#[allow(clippy::too_many_arguments)]
fn spcurve_edge(
    ctx: &Ctx,
    e: &Edge,
    s: SurfId,
    c2: &BCurve,
    _tolerance: f64,
    ends: Option<(V3, V3)>,
    tol: f64,
    vtol: [f64; 2],
    u_range: Option<[f64; 2]>,
) -> R<Out> {
    let g = ctx.g;
    let at = |t: f64| {
        let (q, _) = c2.eval(t);
        g.surface_eval(s, q[0], q[1]).p
    };
    let [r0, r1] = c2.range();
    let project = |p: V3| {
        let n = (c2.ctrl.len() * 16).max(64);
        let mut best = (r0, f64::INFINITY);
        for i in 0..=n {
            let t = r0 + (r1 - r0) * i as f64 / n as f64;
            let d = dist(p, at(t));
            if d < best.1 {
                best = (t, d);
            }
        }
        // golden refinement around the best sample
        let (mut a, mut z) = (
            (best.0 - (r1 - r0) / n as f64).max(r0),
            (best.0 + (r1 - r0) / n as f64).min(r1),
        );
        for _ in 0..80 {
            let m1 = a + (z - a) * 0.382;
            let m2 = a + (z - a) * 0.618;
            if dist(at(m1), p) < dist(at(m2), p) {
                z = m2;
            } else {
                a = m1;
            }
        }
        (a + z) / 2.0
    };
    let (mut ta, mut tb) = match ends {
        Some((p0, p1)) => (project(p0), project(p1)),
        None => (r0, r1),
    };
    if (ta - tb).abs() <= 1e-12 {
        let (a, b) = (r0, r1);
        match ends {
            Some((p0, p1)) if dist(at(a), p0) > dist(at(a), p1) => {
                ta = b;
                tb = a;
            }
            _ => {
                ta = a;
                tb = b;
            }
        }
    }
    let (lo, hi) = (ta.min(tb), ta.max(tb));
    let n = (c2.ctrl.len() * 2).max(8);
    let ss: Vec<f64> = (0..=n)
        .map(|i| lo + (hi - lo) * i as f64 / n as f64)
        .collect();
    let mut f = |t: f64| -> R<Option<V3>> { Ok(Some(at(t))) };
    let pinned = ends.map(|(p0, p1)| if ta < tb { [p0, p1] } else { [p1, p0] });
    let et = e.tolerance;
    let tols = [et.max(vtol[0]), et.max(vtol[1])];
    let end_tols = if ta < tb { tols } else { [tols[1], tols[0]] };
    let mut out: Option<Out> = None;
    let mut first_err = None;
    match ends_for(
        &mut f,
        lo,
        hi,
        pinned,
        tol,
        if u_range.is_some() {
            None
        } else {
            Some(end_tols)
        },
    )
    .and_then(|en| fit_points(&mut f, &ss, tol, None, en))
    {
        Ok(r) => out = Some(finish(r, ta <= tb)),
        Err(err) => first_err = Some(err),
    }
    if out.as_ref().is_none_or(|o| o.3 > tol)
        && u_range.is_some()
        && let Some((p0, p1)) = ends
    {
        match reanchor(g, s, c2, p0, p1, n, tol, tols) {
            Ok(Some(alt)) if out.as_ref().is_none_or(|o| alt.3 <= o.3) => out = Some(alt),
            Err(err) if first_err.is_none() => first_err = Some(err),
            _ => {}
        }
    }
    if out.is_none()
        && let Some([a, b]) = pinned
        && dist(a, b) < (64.0 * tol).max(1e-9)
    {
        out = Some((
            BCurve {
                degree: 1,
                ctrl: vec![a, b],
                weights: None,
                knots: vec![0.0, 0.0, 1.0, 1.0],
                closed: false,
                periodic: false,
                dim: 3,
            },
            0.0,
            1.0,
            0.0,
        ));
    }
    out.ok_or_else(|| first_err.unwrap_or_else(|| format!("fit: SP-curve edge {}", e.id)))
}

/// Re-anchors an SP_CURVE on a fitted blend by its vertices: the section (constant u) or
/// boundary curve (constant v) through both vertices is the curve.
#[allow(clippy::too_many_arguments)]
fn reanchor(
    g: &Geo,
    s: SurfId,
    c2: &BCurve,
    p0: V3,
    p1: V3,
    n: usize,
    tol: f64,
    tols: [f64; 2],
) -> R<Option<Out>> {
    let [d, z] = c2.range();
    let m = 24;
    let (mut us, mut vs) = (Vec::new(), Vec::new());
    for i in 0..=m {
        let q = c2.eval(d + (z - d) * i as f64 / m as f64).0;
        us.push(q[0]);
        vs.push(q[1]);
    }
    let fmin = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let fmax = |v: &[f64]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (umin, umax, vmin, vmax) = (fmin(&us), fmax(&us), fmin(&vs), fmax(&vs));
    let ev = |u: f64, v: f64| g.surface_eval(s, u, v).p;
    let k = 32usize;
    let nearest = |row: &[V3], q: V3| {
        row.iter()
            .map(|x| dist(*x, q))
            .fold(f64::INFINITY, f64::min)
    };
    let ss: Vec<f64> = (0..=n).map(|i| i as f64 / n as f64).collect();
    if umax - umin < 1e-3 {
        let score = |t: f64| {
            let row: Vec<V3> = (0..=k).map(|j| ev(t, j as f64 / k as f64)).collect();
            nearest(&row, p0) + nearest(&row, p1)
        };
        let (mut bt, mut bs) = (0.0, f64::INFINITY);
        for i in 0..=64 {
            let sc = score(i as f64 / 64.0);
            if sc < bs {
                bs = sc;
                bt = i as f64 / 64.0;
            }
        }
        let mut h = 1.0 / 64.0;
        for _ in 0..40 {
            let (a, b) = ((bt - h / 2.0f64).max(0.0), (bt + h / 2.0f64).min(1.0));
            let (s1, s2) = (score(a), score(b));
            if s1 < bs {
                bs = s1;
                bt = a;
            } else if s2 < bs {
                bs = s2;
                bt = b;
            }
            h /= 2.0;
        }
        let anchor = |q: V3| {
            let (mut ja, mut dq) = (0usize, f64::INFINITY);
            for j in 0..=k {
                let sc = dist(ev(bt, j as f64 / k as f64), q);
                if sc < dq {
                    dq = sc;
                    ja = j;
                }
            }
            let (mut bv, mut bq) = (ja as f64 / k as f64, dq);
            let half = (k as f64 / 2.0).ceil() as i64;
            for w in -half..=half {
                let v = (ja as f64 / k as f64 + w as f64 / (k * k) as f64).clamp(0.0, 1.0);
                let sc = dist(ev(bt, v), q);
                if sc < bq {
                    bq = sc;
                    bv = v;
                }
            }
            nearest01(&|v| ev(bt, v), q, bv, 1.0 / (k * k) as f64)
        };
        let (va, vb) = (anchor(p0), anchor(p1));
        let start_v = c2.eval(d).0[1];
        let fwd = if (start_v - vmin) * (vmax - vmin) >= 0.0 {
            va <= vb
        } else {
            vb <= va
        };
        let (a0, a1) = (va.min(vb), va.max(vb));
        let ends = if fwd { [p0, p1] } else { [p1, p0] };
        let mut f = |x: f64| -> R<Option<V3>> { Ok(Some(ev(bt, a0 + (a1 - a0) * x))) };
        let en = ends_for(
            &mut f,
            0.0,
            1.0,
            Some(ends),
            tol,
            Some(if fwd { tols } else { [tols[1], tols[0]] }),
        )?;
        let r = fit_points(&mut f, &ss, tol, None, en)?;
        return Ok(Some(finish(r, fwd)));
    }
    if vmax - vmin < 1e-3 {
        let mut vc = if vmin.abs() <= vmax.abs() { vmin } else { vmax };
        if vc.min(1.0 - vc) < 1e-2 {
            let off = |w: f64| {
                let mut sum = 0.0;
                for q in [p0, p1] {
                    let mut b = f64::INFINITY;
                    for i in 0..=256 {
                        b = b.min(dist(ev(i as f64 / 256.0, w), q));
                    }
                    sum += b;
                }
                sum
            };
            vc = if off(0.0) <= off(1.0) { 0.0 } else { 1.0 };
        }
        let anchor = |q: V3| {
            let (mut bt2, mut dq) = (0.0, f64::INFINITY);
            for i in 0..=256 {
                let sc = dist(ev(i as f64 / 256.0, vc), q);
                if sc < dq {
                    dq = sc;
                    bt2 = i as f64 / 256.0;
                }
            }
            let (mut bvv, mut bq) = (bt2, dq);
            for w in -8..=8 {
                let t = (bt2 + w as f64 / 2048.0).clamp(0.0, 1.0);
                let sc = dist(ev(t, vc), q);
                if sc < bq {
                    bq = sc;
                    bvv = t;
                }
            }
            nearest01(&|t| ev(t, vc), q, bvv, 1.0 / 2048.0)
        };
        let (ta, tb) = (anchor(p0), anchor(p1));
        let fwd = if ta != tb {
            ta < tb
        } else {
            us[0] < (umin + umax) / 2.0
        };
        let (b0, b1) = (ta.min(tb), ta.max(tb));
        let ends = if fwd { [p0, p1] } else { [p1, p0] };
        let mut f = |x: f64| -> R<Option<V3>> { Ok(Some(ev(b0 + (b1 - b0) * x, vc))) };
        let en = ends_for(
            &mut f,
            0.0,
            1.0,
            Some(ends),
            tol,
            Some(if fwd { tols } else { [tols[1], tols[0]] }),
        )?;
        let r = fit_points(&mut f, &ss, tol, None, en)?;
        return Ok(Some(finish(r, fwd)));
    }
    Ok(None)
}

/// A fitted blend's parameterisation is ours, so its face sense is too: the blend meets its
/// supports tangentially, so agree with the neighbour whose normal is most nearly parallel.
pub fn orient_fitted_faces(
    m: &mut Model,
    edges: &std::collections::BTreeMap<usize, crate::resolve::REdge>,
) -> R<()> {
    let g = &m.geo;
    let mut senses = Vec::new();
    for (i, f) in m.faces.iter().enumerate() {
        if !g.surfaces[f.surface].fitted {
            continue;
        }
        let (mut best, mut bd) = (None, -1.0);
        for l in &f.loops {
            for co in &l.coedges {
                let e = &edges[&co.edge];
                let x = g.curve_point(e.curve, (e.t0 + e.t1) / 2.0);
                for h in &m.faces {
                    if std::ptr::eq(h, f) || g.surfaces[h.surface].fitted {
                        continue;
                    }
                    if !h
                        .loops
                        .iter()
                        .any(|l| l.coedges.iter().any(|c| c.edge == e.id))
                    {
                        continue;
                    }
                    let (u, v) = g.surface_inverse(h.surface, x, None);
                    let ng = mul(
                        g.surface_normal(h.surface, u, v),
                        if h.same_sense { 1.0 } else { -1.0 },
                    );
                    let (fu, fv) = g.surface_inverse(f.surface, x, None);
                    let nf = g.surface_normal(f.surface, fu, fv);
                    let d = dot(ng, nf);
                    if d.abs() > bd {
                        bd = d.abs();
                        best = Some(d);
                    }
                }
            }
        }
        let best =
            best.ok_or_else(|| format!("blend face {} has no neighbour to orient it by", f.id))?;
        senses.push((i, best > 0.0));
    }
    for (i, s) in senses {
        m.faces[i].same_sense = s;
    }
    Ok(())
}

// ---------------- offset surfaces ----------------

/// The bar for a fitted offset face (m): 0.1 µm. At 1e-8 m a sculpted 1 mm offset takes
/// 500 × 300 control points and the import's mass properties take seconds; a tenth of a micron
/// is still far inside any model's own tolerance.
pub const OFFSET_TOLERANCE: f64 = 1e-7;

/// A tensor-product cubic through `f` on a grid over `[u0, u1] × [v0, v1]`, in that same
/// parameterisation (so the surface's orientation and the edges on it carry over). The grid is
/// refined where the surface strays from `f` at the mid-points by more than `tol`. Returns the
/// surface and the largest error found.
fn fit_patch(
    f: &(dyn Fn(f64, f64) -> V3 + Sync),
    [u0, u1]: [f64; 2],
    [v0, v1]: [f64; 2],
    start: [usize; 2],
    tol: f64,
) -> R<(BSurf, f64)> {
    let lin = |a: f64, b: f64, n: usize| {
        (0..=n)
            .map(|i| a + (b - a) * i as f64 / n as f64)
            .collect::<Vec<_>>()
    };
    let mut us = lin(u0, u1, start[0].max(4));
    let mut vs = lin(v0, v1, start[1].max(4));
    let norm01 =
        |xs: &[f64], a: f64, b: f64| xs.iter().map(|x| (x - a) / (b - a)).collect::<Vec<_>>();
    let mut last = None;
    for _round in 0..10 {
        let (pu, pv) = (norm01(&us, u0, u1), norm01(&vs, v0, v1));
        // rows along v, then the rows' control points along u
        let mut rows = Vec::with_capacity(us.len());
        let mut kv = Vec::new();
        for &u in &us {
            let pts: Vec<Vec<f64>> = vs.iter().map(|&v| f(u, v).to_vec()).collect();
            let (_, ctrl, k) = interp(&pts, &pv, 3)?;
            kv = k;
            rows.push(ctrl);
        }
        let nv = rows[0].len();
        let mut cols = Vec::with_capacity(nv);
        let mut ku = Vec::new();
        for j in 0..nv {
            let pts: Vec<Vec<f64>> = rows.iter().map(|r| r[j].clone()).collect();
            let (_, ctrl, k) = interp(&pts, &pu, 3)?;
            ku = k;
            cols.push(ctrl);
        }
        let nu = cols[0].len();
        let ctrl: Vec<Vec<V3>> = (0..nu)
            .map(|i| {
                (0..nv)
                    .map(|j| [cols[j][i][0], cols[j][i][1], cols[j][i][2]])
                    .collect()
            })
            .collect();
        let s = BSurf {
            du: ku.iter().take_while(|&&k| k == ku[0]).count() - 1,
            dv: kv.iter().take_while(|&&k| k == kv[0]).count() - 1,
            ctrl,
            weights: None,
            ku,
            kv,
            u_periodic: false,
            v_periodic: false,
            u_closed: false,
            v_closed: false,
            grid: Default::default(),
        };
        // the error at the mid-points of every cell and side
        let (mut bad_u, mut bad_v) = (vec![false; us.len()], vec![false; vs.len()]);
        let mut err: f64 = 0.0;
        for i in 0..us.len() {
            for j in 0..vs.len() {
                let mids: [(f64, f64, bool, bool); 3] = [
                    (
                        if i + 1 < us.len() {
                            (us[i] + us[i + 1]) / 2.0
                        } else {
                            f64::NAN
                        },
                        vs[j],
                        true,
                        false,
                    ),
                    (
                        us[i],
                        if j + 1 < vs.len() {
                            (vs[j] + vs[j + 1]) / 2.0
                        } else {
                            f64::NAN
                        },
                        false,
                        true,
                    ),
                    (
                        if i + 1 < us.len() {
                            (us[i] + us[i + 1]) / 2.0
                        } else {
                            f64::NAN
                        },
                        if j + 1 < vs.len() {
                            (vs[j] + vs[j + 1]) / 2.0
                        } else {
                            f64::NAN
                        },
                        true,
                        true,
                    ),
                ];
                for (u, v, in_u, in_v) in mids {
                    if u.is_nan() || v.is_nan() {
                        continue;
                    }
                    let e = dist(
                        f(u, v),
                        s.eval((u - u0) / (u1 - u0), (v - v0) / (v1 - v0)).p,
                    );
                    err = err.max(e);
                    if e > tol {
                        if in_u {
                            bad_u[i] = true;
                        }
                        if in_v {
                            bad_v[j] = true;
                        }
                    }
                }
            }
        }
        let done = !bad_u.contains(&true) && !bad_v.contains(&true);
        last = Some((s, err));
        if done || us.len() > 300 || vs.len() > 300 {
            break;
        }
        let refine = |xs: &[f64], bad: &[bool]| {
            let mut out = Vec::new();
            for i in 0..xs.len() {
                out.push(xs[i]);
                if bad[i] && i + 1 < xs.len() {
                    out.push((xs[i] + xs[i + 1]) / 2.0);
                }
            }
            out
        };
        us = refine(&us, &bad_u);
        vs = refine(&vs, &bad_v);
    }
    let (mut s, err) = last.ok_or("offset: no fit")?;
    // the surface was built on [0, 1]²: back to the basis's own parameters
    for k in &mut s.ku {
        *k = u0 + (u1 - u0) * *k;
    }
    for k in &mut s.kv {
        *k = v0 + (v1 - v0) * *k;
    }
    Ok((s, err))
}

/// Faces on offsets of B-spline, swept or spun surfaces (which cadrs's STEP reader doesn't
/// take as OFFSET_SURFACE) get a B-spline fitted over their own patch of the offset, in the
/// offset's parameters. Edges keep the exact offset.
pub fn fit_offset_faces(
    m: &mut Model,
    edges: &std::collections::BTreeMap<usize, crate::resolve::REdge>,
    tol: f64,
    report: &mut Report,
) -> R<()> {
    let todo: Vec<usize> = (0..m.faces.len())
        .filter(|&i| {
            matches!(
                m.geo.surfaces[m.faces[i].surface].kind,
                SurfKind::Offset { .. }
            )
        })
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    let results = {
        let mm = &*m;
        crate::par::map(&todo, |&i| -> R<(BSurf, f64)> {
            let f = &mm.faces[i];
            let g = &mm.geo;
            let s = f.surface;
            // the face's patch: its boundary's parameters, a little wider
            let mut pts = Vec::new();
            for l in &f.loops {
                for co in &l.coedges {
                    let e = &edges[&co.edge];
                    for k in 0..=8 {
                        pts.push(g.curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 8.0));
                    }
                }
            }
            let mut near = None;
            let mut uv = Vec::with_capacity(pts.len());
            for p in &pts {
                let x = g.surface_inverse(s, *p, near);
                near = Some(x);
                uv.push(x);
            }
            let (mut ur, mut vr) = (
                [f64::INFINITY, f64::NEG_INFINITY],
                [f64::INFINITY, f64::NEG_INFINITY],
            );
            for (u, v) in &uv {
                ur = [ur[0].min(*u), ur[1].max(*u)];
                vr = [vr[0].min(*v), vr[1].max(*v)];
            }
            if !ur[0].is_finite() || !vr[0].is_finite() {
                return Err(format!("offset face {}: no boundary to fit over", f.id));
            }
            // A spun basis wraps in u: a face across its seam takes the whole turn.
            let SurfKind::Offset { basis, .. } = g.surfaces[s].kind else {
                unreachable!()
            };
            if matches!(g.surfaces[basis].kind, SurfKind::Spun { .. }) && ur[1] - ur[0] > PI {
                ur = [-PI, PI];
            }
            let (du, dv) = (
                (ur[1] - ur[0]).max(1e-9) * 0.02,
                (vr[1] - vr[0]).max(1e-9) * 0.02,
            );
            let mut ur = [ur[0] - du, ur[1] + du];
            let mut vr = [vr[0] - dv, vr[1] + dv];
            // Not past a B-spline basis's knot range: its tangent extension meets it with a kink
            // no cubic follows. A basis closed in a direction: exactly its one period there, the
            // fit closed too, so a face across its seam keeps its region.
            let mut closed = [false; 2];
            if let SurfKind::BSpline(b) = &g.surfaces[basis].kind {
                let [[a0, a1], [b0, b1]] = b.range();
                if b.u_periodic || b.u_closed {
                    ur = [a0, a1];
                    closed[0] = true;
                } else {
                    ur = [ur[0].max(a0), ur[1].min(a1)];
                }
                if b.v_periodic || b.v_closed {
                    vr = [b0, b1];
                    closed[1] = true;
                } else {
                    vr = [vr[0].max(b0), vr[1].min(b1)];
                }
            }
            let start = match &g.surfaces[basis].kind {
                SurfKind::BSpline(b) => [b.ctrl.len() * 2, b.ctrl[0].len() * 2],
                _ => [16, 16],
            };
            let eval = |u: f64, v: f64| g.surface_eval(s, u, v).p;
            let (mut surf, err) = fit_patch(
                &eval,
                ur,
                vr,
                [start[0].min(64), start[1].min(64)],
                OFFSET_TOLERANCE.max(tol),
            )?;
            surf.u_closed = closed[0];
            surf.v_closed = closed[1];
            Ok((surf, err))
        })
    };
    for (i, r) in todo.into_iter().zip(results) {
        let (surf, err) = r?;
        if std::env::var_os("CADRS_PS_PROFILE").is_some() {
            eprintln!(
                "offset face {}: {}×{} control points, error {err:.1e}",
                m.faces[i].id,
                surf.ctrl.len(),
                surf.ctrl[0].len()
            );
        }
        report.fitted_surfaces += 1;
        if err > report.max_error {
            report.max_error = err;
            report.worst = format!("face {} (offset)", m.faces[i].id);
        }
        let sense = m.geo.surfaces[m.faces[i].surface].sense;
        let id = m.geo.add_surface(Surface {
            kind: SurfKind::BSpline(surf),
            sense,
            node: 0,
            fitted: false,
        });
        m.faces[i].surface = id;
    }
    Ok(())
}
