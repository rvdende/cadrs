//! Rational B-spline curves and surfaces (Piegl & Tiller, "The NURBS Book").
//!
//! Control points are stored homogeneous: `[w·x, w·y, w·z, w]`. 2D curves (p-curves) use z = 0.

use super::math::*;
use super::tol;
use nalgebra::{DMatrix, DVector, Vector4};

pub type H = Vector4<f64>;

pub fn hom(p: &P3, w: f64) -> H {
    H::new(p.x * w, p.y * w, p.z * w, w)
}

pub fn dehom(h: &H) -> P3 {
    P3::new(h.x / h.w, h.y / h.w, h.z / h.w)
}

/// The knot span index of `u` (A2.1): `knots[span] <= u < knots[span + 1]`, clamped to the last
/// non-empty span at the end.
pub fn find_span(n: usize, p: usize, u: f64, knots: &[f64]) -> usize {
    // n: number of control points − 1
    if u >= knots[n + 1] {
        // last non-degenerate span
        let mut k = n;
        while k > p && knots[k] >= knots[n + 1] {
            k -= 1;
        }
        return k;
    }
    if u <= knots[p] {
        let mut k = p;
        while k < n && knots[k + 1] <= knots[p] {
            k += 1;
        }
        return k;
    }
    let (mut lo, mut hi) = (p, n + 1);
    // (First where evenly spaced knots would have it, which is where most are: the halving
    // below then has nothing to do, and from anywhere else it ends at the same span.)
    let share = (u - knots[p]) / (knots[n + 1] - knots[p]);
    let mut mid = (p + (share * (n + 1 - p) as f64) as usize).clamp(lo, hi - 1);
    while u < knots[mid] || u >= knots[mid + 1] {
        if u < knots[mid] {
            hi = mid;
        } else {
            lo = mid;
        }
        mid = (lo + hi) / 2;
    }
    mid
}

/// The non-zero basis functions and their derivatives up to `d` at `u` (A2.3):
/// `ders[k][j]` is the k-th derivative of N_{span−p+j, p}.
/// The `p + 1` basis functions' `d`-th derivatives at `u` in `span`, for a row of an
/// interpolation's system ([`basis_row_fixed`] without allocating where it can).
fn basis_row(span: usize, u: f64, p: usize, d: usize, knots: &[f64]) -> Vec<f64> {
    basis_ders(span, u, p, d, knots).swap_remove(d)
}

/// [`basis_row`] into an array of [`MAXP`] + 1 (None past that degree, or for a second
/// derivative).
fn basis_row_fixed(
    span: usize,
    u: f64,
    p: usize,
    d: usize,
    knots: &[f64],
) -> Option<[f64; MAXP + 1]> {
    (p <= MAXP && d <= 1).then(|| {
        let b = basis1(span, u, p, d == 1, knots);
        if d == 1 { b.d } else { b.v }
    })
}

pub fn basis_ders(span: usize, u: f64, p: usize, d: usize, knots: &[f64]) -> Vec<Vec<f64>> {
    let mut ndu = vec![vec![0.0; p + 1]; p + 1];
    let mut left = vec![0.0; p + 1];
    let mut right = vec![0.0; p + 1];
    ndu[0][0] = 1.0;
    for j in 1..=p {
        left[j] = u - knots[span + 1 - j];
        right[j] = knots[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            ndu[j][r] = right[r + 1] + left[j - r];
            let temp = if ndu[j][r] == 0.0 {
                0.0
            } else {
                ndu[r][j - 1] / ndu[j][r]
            };
            ndu[r][j] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        ndu[j][j] = saved;
    }
    let d = d.min(p);
    let mut ders = vec![vec![0.0; p + 1]; d + 1];
    for j in 0..=p {
        ders[0][j] = ndu[j][p];
    }
    let mut a = vec![vec![0.0; p + 1]; 2];
    for r in 0..=p {
        let (mut s1, mut s2) = (0usize, 1usize);
        a[0][0] = 1.0;
        for k in 1..=d {
            let mut dd = 0.0;
            let rk = r as isize - k as isize;
            let pk = p as isize - k as isize;
            if r >= k {
                a[s2][0] = a[s1][0] / ndu[(pk + 1) as usize][rk as usize];
                dd = a[s2][0] * ndu[rk as usize][pk as usize];
            }
            let j1 = if rk >= -1 { 1 } else { (-rk) as usize };
            let j2 = if (r as isize - 1) <= pk { k - 1 } else { p - r };
            for j in j1..=j2 {
                let idx = (rk + j as isize) as usize;
                a[s2][j] = (a[s1][j] - a[s1][j - 1]) / ndu[(pk + 1) as usize][idx];
                dd += a[s2][j] * ndu[idx][pk as usize];
            }
            if r as isize <= pk {
                a[s2][k] = -a[s1][k - 1] / ndu[(pk + 1) as usize][r];
                dd += a[s2][k] * ndu[r][pk as usize];
            }
            ders[k][r] = dd;
            std::mem::swap(&mut s1, &mut s2);
        }
    }
    let mut rr = p as f64;
    for (k, row) in ders.iter_mut().enumerate().skip(1) {
        for x in row.iter_mut() {
            *x *= rr;
        }
        rr *= (p - k) as f64;
    }
    // Pad the derivatives above the degree with zeros.
    ders
}

/// The largest degree the evaluators take without allocating (higher ones take
/// [`basis_ders`]'s vectors).
const MAXP: usize = 7;
/// The highest derivative they take without allocating.
const MAXD: usize = 2;
/// The largest degree [`Basis`] takes in fixed arrays of its own width ([`Wide`]): the high
/// degrees of lofts and blends' fits, evaluated millions of times by projections.
const WIDEP: usize = 15;

/// Basis values and derivatives in a fixed array: `[k][j]`, the k-th derivative of the j-th
/// non-zero function.
type Fixed = [[f64; MAXP + 1]; MAXD + 1];

/// [`basis_ders`] in fixed arrays, for `p <= MAXP` and `d <= MAXD`: the same arithmetic in the
/// same order, so the same values to the bit, without its dozen allocations (the evaluators run
/// millions of times in mass properties and meshing). Monomorphized per degree (`N` = p + 1)
/// so its tables are just as large as they need to be.
fn basis_ders_fixed(span: usize, u: f64, p: usize, d: usize, knots: &[f64]) -> Fixed {
    match p {
        0 => basis_ders_n::<1, { MAXP + 1 }>(span, u, d, knots),
        1 => basis_ders_n::<2, { MAXP + 1 }>(span, u, d, knots),
        2 => basis_ders_n::<3, { MAXP + 1 }>(span, u, d, knots),
        3 => basis_ders_n::<4, { MAXP + 1 }>(span, u, d, knots),
        4 => basis_ders_n::<5, { MAXP + 1 }>(span, u, d, knots),
        5 => basis_ders_n::<6, { MAXP + 1 }>(span, u, d, knots),
        6 => basis_ders_n::<7, { MAXP + 1 }>(span, u, d, knots),
        _ => basis_ders_n::<8, { MAXP + 1 }>(span, u, d, knots),
    }
}

/// [`basis_ders_fixed`] for `MAXP < p <= WIDEP`.
type Wide = [[f64; WIDEP + 1]; MAXD + 1];

fn basis_ders_wide(span: usize, u: f64, p: usize, d: usize, knots: &[f64]) -> Wide {
    match p {
        8 => basis_ders_n::<9, { WIDEP + 1 }>(span, u, d, knots),
        9 => basis_ders_n::<10, { WIDEP + 1 }>(span, u, d, knots),
        10 => basis_ders_n::<11, { WIDEP + 1 }>(span, u, d, knots),
        11 => basis_ders_n::<12, { WIDEP + 1 }>(span, u, d, knots),
        12 => basis_ders_n::<13, { WIDEP + 1 }>(span, u, d, knots),
        13 => basis_ders_n::<14, { WIDEP + 1 }>(span, u, d, knots),
        14 => basis_ders_n::<15, { WIDEP + 1 }>(span, u, d, knots),
        _ => basis_ders_n::<16, { WIDEP + 1 }>(span, u, d, knots),
    }
}

/// A2.3 for degree `N - 1`, into rows `W` wide (`W >= N`).
fn basis_ders_n<const N: usize, const W: usize>(
    span: usize,
    u: f64,
    d: usize,
    knots: &[f64],
) -> [[f64; W]; MAXD + 1] {
    let p = N - 1;
    let mut ndu = [[0.0; N]; N];
    let mut left = [0.0; N];
    let mut right = [0.0; N];
    ndu[0][0] = 1.0;
    for j in 1..=p {
        left[j] = u - knots[span + 1 - j];
        right[j] = knots[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            ndu[j][r] = right[r + 1] + left[j - r];
            let temp = if ndu[j][r] == 0.0 {
                0.0
            } else {
                ndu[r][j - 1] / ndu[j][r]
            };
            ndu[r][j] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        ndu[j][j] = saved;
    }
    let d = d.min(p);
    let mut ders = [[0.0; W]; MAXD + 1];
    for j in 0..=p {
        ders[0][j] = ndu[j][p];
    }
    let mut a = [[0.0; N]; 2];
    for r in 0..=p {
        let (mut s1, mut s2) = (0usize, 1usize);
        a[0][0] = 1.0;
        for k in 1..=d {
            let mut dd = 0.0;
            let rk = r as isize - k as isize;
            let pk = p as isize - k as isize;
            if r >= k {
                a[s2][0] = a[s1][0] / ndu[(pk + 1) as usize][rk as usize];
                dd = a[s2][0] * ndu[rk as usize][pk as usize];
            }
            let j1 = if rk >= -1 { 1 } else { (-rk) as usize };
            let j2 = if (r as isize - 1) <= pk { k - 1 } else { p - r };
            for j in j1..=j2 {
                let idx = (rk + j as isize) as usize;
                a[s2][j] = (a[s1][j] - a[s1][j - 1]) / ndu[(pk + 1) as usize][idx];
                dd += a[s2][j] * ndu[idx][pk as usize];
            }
            if r as isize <= pk {
                a[s2][k] = -a[s1][k - 1] / ndu[(pk + 1) as usize][r];
                dd += a[s2][k] * ndu[r][pk as usize];
            }
            ders[k][r] = dd;
            std::mem::swap(&mut s1, &mut s2);
        }
    }
    let mut rr = p as f64;
    for (k, row) in ders.iter_mut().enumerate().take(d + 1).skip(1) {
        for x in row.iter_mut().take(p + 1) {
            *x *= rr;
        }
        rr *= (p - k) as f64;
    }
    ders
}

/// Values and first derivatives of the non-zero basis functions, for `p < W` (`W` is
/// `MAXP + 1`, or `WIDEP + 1` for the high degrees of lofts and blends' fits): the hot
/// evaluators' case (points and first derivatives) in two short arrays.
#[derive(Clone, Copy)]
struct B1<const W: usize = { MAXP + 1 }> {
    v: [f64; W],
    d: [f64; W],
}

/// [`basis1`] for `p <= WIDEP`.
fn basis1_wide(span: usize, u: f64, p: usize, deriv: bool, knots: &[f64]) -> B1<{ WIDEP + 1 }> {
    match p {
        0 => basis1_n::<1, { WIDEP + 1 }>(span, u, deriv, knots),
        1 => basis1_n::<2, { WIDEP + 1 }>(span, u, deriv, knots),
        2 => basis1_n::<3, { WIDEP + 1 }>(span, u, deriv, knots),
        3 => basis1_n::<4, { WIDEP + 1 }>(span, u, deriv, knots),
        4 => basis1_n::<5, { WIDEP + 1 }>(span, u, deriv, knots),
        5 => basis1_n::<6, { WIDEP + 1 }>(span, u, deriv, knots),
        6 => basis1_n::<7, { WIDEP + 1 }>(span, u, deriv, knots),
        7 => basis1_n::<8, { WIDEP + 1 }>(span, u, deriv, knots),
        8 => basis1_n::<9, { WIDEP + 1 }>(span, u, deriv, knots),
        9 => basis1_n::<10, { WIDEP + 1 }>(span, u, deriv, knots),
        10 => basis1_n::<11, { WIDEP + 1 }>(span, u, deriv, knots),
        11 => basis1_n::<12, { WIDEP + 1 }>(span, u, deriv, knots),
        12 => basis1_n::<13, { WIDEP + 1 }>(span, u, deriv, knots),
        13 => basis1_n::<14, { WIDEP + 1 }>(span, u, deriv, knots),
        14 => basis1_n::<15, { WIDEP + 1 }>(span, u, deriv, knots),
        _ => basis1_n::<16, { WIDEP + 1 }>(span, u, deriv, knots),
    }
}

/// [`basis_ders`] with `d` = 0 or 1 (`deriv`) as a [`B1`]: A2.3's arithmetic for those rows,
/// so the same values to the bit.
fn basis1(span: usize, u: f64, p: usize, deriv: bool, knots: &[f64]) -> B1 {
    match p {
        0 => basis1_n::<1, { MAXP + 1 }>(span, u, deriv, knots),
        1 => basis1_n::<2, { MAXP + 1 }>(span, u, deriv, knots),
        2 => basis1_n::<3, { MAXP + 1 }>(span, u, deriv, knots),
        3 => basis1_n::<4, { MAXP + 1 }>(span, u, deriv, knots),
        4 => basis1_n::<5, { MAXP + 1 }>(span, u, deriv, knots),
        5 => basis1_n::<6, { MAXP + 1 }>(span, u, deriv, knots),
        6 => basis1_n::<7, { MAXP + 1 }>(span, u, deriv, knots),
        _ => basis1_n::<8, { MAXP + 1 }>(span, u, deriv, knots),
    }
}

#[inline]
fn basis1_n<const N: usize, const W: usize>(
    span: usize,
    u: f64,
    deriv: bool,
    knots: &[f64],
) -> B1<W> {
    let p = N - 1;
    let mut ndu = [[0.0; N]; N];
    let mut left = [0.0; N];
    let mut right = [0.0; N];
    ndu[0][0] = 1.0;
    for j in 1..=p {
        left[j] = u - knots[span + 1 - j];
        right[j] = knots[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            ndu[j][r] = right[r + 1] + left[j - r];
            let temp = if ndu[j][r] == 0.0 {
                0.0
            } else {
                ndu[r][j - 1] / ndu[j][r]
            };
            ndu[r][j] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        ndu[j][j] = saved;
    }
    let mut out = B1 {
        v: [0.0; W],
        d: [0.0; W],
    };
    for j in 0..=p {
        out.v[j] = ndu[j][p];
    }
    if deriv && p >= 1 {
        // A2.3's k = 1 row: (1 / ndu[p][r−1])·ndu[r−1][p−1] + (−1 / ndu[p][r])·ndu[r][p−1], times p.
        for r in 0..=p {
            let mut dd = 0.0;
            if r >= 1 {
                let a = 1.0 / ndu[p][r - 1];
                dd = a * ndu[r - 1][p - 1];
            }
            if r < p {
                let a = -1.0 / ndu[p][r];
                dd += a * ndu[r][p - 1];
            }
            out.d[r] = dd * p as f64;
        }
    }
    out
}

/// Basis values by derivative order and index, from either evaluator.
trait BasisAt {
    fn at(&self, k: usize, j: usize) -> f64;
}

impl<const W: usize> BasisAt for B1<W> {
    #[inline]
    fn at(&self, k: usize, j: usize) -> f64 {
        if k == 0 { self.v[j] } else { self.d[j] }
    }
}

/// Basis function values and derivatives, in fixed arrays when the degree allows.
enum Basis {
    Fixed(Fixed),
    Wide(Wide),
    Heap(Vec<Vec<f64>>),
}

impl BasisAt for Basis {
    #[inline]
    fn at(&self, k: usize, j: usize) -> f64 {
        Basis::at(self, k, j)
    }
}

impl Basis {
    fn new(span: usize, u: f64, p: usize, d: usize, knots: &[f64]) -> Self {
        if p <= MAXP && d <= MAXD {
            Basis::Fixed(basis_ders_fixed(span, u, p, d, knots))
        } else if p <= WIDEP && d <= MAXD {
            Basis::Wide(basis_ders_wide(span, u, p, d, knots))
        } else {
            Basis::Heap(basis_ders(span, u, p, d, knots))
        }
    }

    /// The k-th derivative of the j-th non-zero function.
    #[inline]
    fn at(&self, k: usize, j: usize) -> f64 {
        match self {
            Basis::Fixed(b) => b[k][j],
            Basis::Wide(b) => b[k][j],
            Basis::Heap(b) => b[k][j],
        }
    }
}

/// A rational B-spline curve. Build one from outside data with the checked [`NurbsCurve::new`].
#[derive(Debug, Clone, PartialEq)]
pub struct NurbsCurve {
    /// The degree p.
    pub degree: usize,
    /// The knot vector: non-decreasing, `cps.len() + degree + 1` of them.
    pub knots: Vec<f64>,
    /// The control points, homogeneous (`[w·x, w·y, w·z, w]`).
    pub cps: Vec<H>,
}

fn binom(n: usize, k: usize) -> f64 {
    let mut r = 1.0;
    for i in 0..k {
        r = r * (n - i) as f64 / (i + 1) as f64;
    }
    r
}

/// Why a knot vector, degree and control points don't make a B-spline: `None` when they do.
/// `n` control points of degree `p` need `n + p + 1` finite non-decreasing knots, `n > p`, a
/// non-empty range `knots[p] < knots[n]`, and finite control points with positive weights.
/// (Knots repeated more than `p + 1` times are allowed: some files have them, and the
/// evaluators take them.)
fn knots_issue(p: usize, knots: &[f64], cps: &[H]) -> Option<String> {
    let n = cps.len();
    if p == 0 {
        return Some("a B-spline needs degree 1 or more".into());
    }
    if n <= p {
        return Some(format!(
            "a degree {p} B-spline needs at least {} control points, not {n}",
            p + 1
        ));
    }
    if knots.len() != n + p + 1 {
        return Some(format!(
            "{n} control points of degree {p} need {} knots, not {}",
            n + p + 1,
            knots.len()
        ));
    }
    if knots.iter().any(|k| !k.is_finite()) {
        return Some("a knot isn't a finite number".into());
    }
    if knots.windows(2).any(|w| w[1] < w[0]) {
        return Some("the knots decrease".into());
    }
    if knots[n] <= knots[p] {
        return Some("the knots leave an empty parameter range".into());
    }
    if cps.iter().any(|c| !c.iter().all(|x| x.is_finite())) {
        return Some("a control point isn't finite".into());
    }
    if let Some(c) = cps.iter().find(|c| c.w <= 0.0) {
        return Some(format!("a weight {} isn't positive", c.w));
    }
    None
}

impl NurbsCurve {
    /// A B-spline curve checked to be well formed (see [`NurbsCurve::validate`]): the constructor
    /// for data from outside the kernel (files, scripts), where the fields could disagree.
    pub fn new(degree: usize, knots: Vec<f64>, cps: Vec<H>) -> crate::Result<Self> {
        let c = Self { degree, knots, cps };
        c.validate()?;
        Ok(c)
    }

    /// Checks that the knots, degree and control points make a B-spline (the evaluators index
    /// by them unchecked): `n + p + 1` finite non-decreasing knots for `n > p` control points, a
    /// non-empty range, finite control points and positive weights.
    pub fn validate(&self) -> crate::Result<()> {
        match knots_issue(self.degree, &self.knots, &self.cps) {
            Some(why) => Err(crate::KernelError::InvalidInput(why)),
            None => Ok(()),
        }
    }

    /// A (rational) Bézier curve from its poles and weights, on [0, 1], checked: at least two
    /// poles, as many weights, all finite and the weights positive.
    pub fn try_bezier(poles: &[P3], weights: &[f64]) -> crate::Result<Self> {
        if poles.len() < 2 || weights.len() != poles.len() {
            return Err(crate::KernelError::InvalidInput(format!(
                "a Bézier curve needs two or more poles and a weight for each ({} poles, {} weights)",
                poles.len(),
                weights.len()
            )));
        }
        let c = Self::bezier(poles, weights);
        c.validate()?;
        Ok(c)
    }

    /// A (rational) Bézier curve from its poles and weights, on [0, 1]: for poles the kernel
    /// made itself; [`NurbsCurve::try_bezier`] checks poles from outside.
    ///
    /// # Panics
    /// With no poles, or fewer weights than poles.
    pub fn bezier(poles: &[P3], weights: &[f64]) -> Self {
        assert!(
            !poles.is_empty() && weights.len() >= poles.len(),
            "a Bézier curve needs poles and a weight for each"
        );
        let p = poles.len() - 1;
        let mut knots = vec![0.0; p + 1];
        knots.extend(vec![1.0; p + 1]);
        Self {
            degree: p,
            knots,
            cps: poles.iter().zip(weights).map(|(q, w)| hom(q, *w)).collect(),
        }
    }

    /// The parameter range: the knots `[p]` and `[n]` (n the number of control points).
    pub fn range(&self) -> (f64, f64) {
        (self.knots[self.degree], self.knots[self.cps.len()])
    }

    /// Whether the weights differ (else the curve is polynomial).
    pub fn is_rational(&self) -> bool {
        let w0 = self.cps[0].w;
        self.cps.iter().any(|c| (c.w - w0).abs() > 1e-14)
    }

    /// Homogeneous derivatives up to `d` (A3.2).
    fn hders(&self, u: f64, d: usize) -> Vec<H> {
        if d <= MAXD {
            return self.hders_fixed(u, d)[..=d].to_vec();
        }
        let n = self.cps.len() - 1;
        let p = self.degree;
        let span = find_span(n, p, u, &self.knots);
        let nd = basis_ders(span, u, p, d, &self.knots);
        let mut out = vec![H::zeros(); d + 1];
        for k in 0..=d.min(p) {
            for j in 0..=p {
                out[k] += self.cps[span - p + j] * nd[k][j];
            }
        }
        out
    }

    /// [`Self::hders`] for `d <= MAXD`, in an array (entries above `d` zero).
    fn hders_fixed(&self, u: f64, d: usize) -> [H; MAXD + 1] {
        let n = self.cps.len() - 1;
        let p = self.degree;
        let span = find_span(n, p, u, &self.knots);
        if d <= 1 && p <= MAXP {
            return self.hders_with(span, d, &basis1(span, u, p, d == 1, &self.knots));
        }
        if d <= 1 && p <= WIDEP {
            return self.hders_with(span, d, &basis1_wide(span, u, p, d == 1, &self.knots));
        }
        self.hders_with(span, d, &Basis::new(span, u, p, d, &self.knots))
    }

    fn hders_with(&self, span: usize, d: usize, nd: &impl BasisAt) -> [H; MAXD + 1] {
        let p = self.degree;
        let mut out = [H::zeros(); MAXD + 1];
        for (k, o) in out.iter_mut().enumerate().take(d.min(p) + 1) {
            for j in 0..=p {
                *o += self.cps[span - p + j] * nd.at(k, j);
            }
        }
        out
    }

    /// Point and derivatives up to `d` of the rational curve (A4.2).
    pub fn ders(&self, u: f64, d: usize) -> Vec<V3> {
        let h = self.hders(u, d);
        let mut ck: Vec<V3> = Vec::with_capacity(d + 1);
        for k in 0..=d {
            let mut v = h[k].xyz();
            for i in 1..=k {
                v -= ck[k - i] * (binom(k, i) * h[i].w);
            }
            ck.push(v / h[0].w);
        }
        ck
    }

    /// The point at `u`.
    pub fn point(&self, u: f64) -> P3 {
        dehom(&self.hders_fixed(u, 0)[0])
    }

    /// Point, first and second derivative (as [`Self::ders`] with `d` = 2, without allocating).
    pub fn ders2(&self, u: f64) -> (P3, V3, V3) {
        let h = self.hders_fixed(u, 2);
        let c0 = h[0].xyz() / h[0].w;
        let c1 = (h[1].xyz() - c0 * (binom(1, 1) * h[1].w)) / h[0].w;
        let mut v = h[2].xyz();
        v -= c1 * (binom(2, 1) * h[1].w);
        v -= c0 * (binom(2, 2) * h[2].w);
        (P3::from(c0), c1, v / h[0].w)
    }

    /// The curve moved by `m`.
    pub fn transformed(&self, m: &Affine) -> Self {
        Self {
            degree: self.degree,
            knots: self.knots.clone(),
            cps: self
                .cps
                .iter()
                .map(|c| hom(&m.point(&dehom(c)), c.w))
                .collect(),
        }
    }

    /// The curve of a [`crate::Bspline3`] (its poles weighted), checked.
    ///
    /// # Errors
    /// `InvalidInput` when its knots, degree and poles don't make a B-spline.
    pub fn from_bspline(b: &crate::Bspline3) -> crate::Result<Self> {
        let cps = b
            .poles
            .iter()
            .enumerate()
            .map(|(i, p)| hom(p, b.weights.get(i).copied().unwrap_or(1.0)))
            .collect();
        Self::new(b.degree, b.knots.clone(), cps)
    }

    /// As a [`crate::Bspline3`].
    pub fn to_bspline(&self) -> crate::Bspline3 {
        crate::Bspline3 {
            degree: self.degree,
            knots: self.knots.clone(),
            poles: self.cps.iter().map(dehom).collect(),
            weights: if self.is_rational() {
                self.cps.iter().map(|c| c.w).collect()
            } else {
                Vec::new()
            },
        }
    }

    /// The same curve run backwards, on the mirrored parameter range.
    pub fn reversed(&self) -> Self {
        let (k0, k1) = (self.knots[0], self.knots[self.knots.len() - 1]);
        Self {
            degree: self.degree,
            knots: self.knots.iter().rev().map(|k| k0 + k1 - k).collect(),
            cps: self.cps.iter().rev().copied().collect(),
        }
    }

    /// Interior knot values (distinct), for splitting quadrature.
    pub fn breaks(&self) -> Vec<f64> {
        let (a, b) = self.range();
        let mut v: Vec<f64> = vec![a];
        let mut prev = a;
        for &k in &self.knots {
            if k > a + 1e-14 && k < b - 1e-14 && (k - prev).abs() > 1e-14 {
                v.push(k);
                prev = k;
            }
        }
        v.push(b);
        v
    }

    /// The distinct knots of [`Self::breaks`] strictly between `lo + margin` and `hi - margin`,
    /// found by bisection: a curve of thousands of spans asked about one of them walks those
    /// knots only, not all (a traced curve's points each checked against its own span took most
    /// of a boolean in walking the whole knot vector for every one).
    pub fn breaks_in(&self, lo: f64, hi: f64, margin: f64) -> Vec<f64> {
        let (a, b) = self.range();
        let k = &self.knots;
        let start = k.partition_point(|&x| x <= lo + margin);
        let mut out = Vec::new();
        for i in start..k.len() {
            let x = k[i];
            if x >= hi - margin {
                break;
            }
            // (As `breaks` keeps them: inside the range, each once.)
            let fresh = i == 0 || (x - k[i - 1]).abs() > 1e-14;
            if x > a + 1e-14 && x < b - 1e-14 && fresh {
                out.push(x);
            }
        }
        out
    }

    /// Re-parametrizes the knots linearly to [a, b].
    pub fn reparam(&self, a: f64, b: f64) -> Self {
        let (a0, b0) = self.range();
        let s = (b - a) / (b0 - a0);
        Self {
            degree: self.degree,
            knots: self.knots.iter().map(|k| a + (k - a0) * s).collect(),
            cps: self.cps.clone(),
        }
    }

    /// Global interpolation (A9.1) of degree `p` through `pts` at parameters `params`, with
    /// optional end derivatives. Non-rational.
    /// The closed curve of degree `p` through `pts` (the first not repeated at the end) at
    /// `params`, with `params[m]` (one more than the points) the parameter where it closes: a
    /// periodic B-spline (C^(p-1) at the closure too), returned clamped on
    /// \[params\[0\], params\[m\]\]. None when the system is singular.
    pub fn interpolate_periodic(pts: &[P3], params: &[f64], p: usize) -> Option<Self> {
        let m = pts.len();
        if m < 2 || params.len() != m + 1 || p == 0 {
            return None;
        }
        let period = params[m] - params[0];
        // The parameters repeated a period either way, as many as the degree needs.
        let t = |k: isize| -> f64 {
            let q = k.div_euclid(m as isize);
            let r = k.rem_euclid(m as isize) as usize;
            params[r] + q as f64 * period
        };
        let ncp = m + 2 * p;
        let knots: Vec<f64> = (0..ncp + p + 1)
            .map(|i| t(i as isize - p as isize))
            .collect();
        // Row k: the basis functions at params[k], at their columns before wrapping.
        let mut rows: Vec<Vec<(usize, f64)>> = Vec::with_capacity(m);
        for &u in &params[..m] {
            let span = find_span(ncp - 1, p, u, &knots);
            let nb = basis_ders(span, u, p, 0, &knots);
            rows.push((0..=p).map(|j| (span - p + j, nb[0][j])).collect());
        }
        let rhs: [Vec<f64>; 3] = [0, 1, 2].map(|c| pts.iter().map(|q| q[c]).collect());
        let sol = match cyclic_band_solve(m, &rows, &rhs) {
            Some(x) => x,
            None => {
                let mut a = DMatrix::<f64>::zeros(m, m);
                for (k, row) in rows.iter().enumerate() {
                    for &(c, v) in row {
                        a[(k, c % m)] += v;
                    }
                }
                let lu = a.lu();
                let mut out: [Vec<f64>; 3] = Default::default();
                for (c, o) in out.iter_mut().enumerate() {
                    let b = DVector::from_column_slice(&rhs[c]);
                    *o = lu.solve(&b)?.iter().copied().collect();
                }
                out
            }
        };
        let cps: Vec<H> = (0..ncp)
            .map(|i| H::new(sol[0][i % m], sol[1][i % m], sol[2][i % m], 1.0))
            .collect();
        let mut c = Self {
            degree: p,
            knots,
            cps,
        };
        // Clamp: knots of multiplicity p at both ends of the period, then cut.
        let (lo, hi) = (params[0], params[m]);
        let eps = tol::REL_FINE * (1.0 + period.abs());
        let mult = |c: &Self, u: f64| c.knots.iter().filter(|k| (*k - u).abs() <= eps).count();
        while mult(&c, lo) < p {
            c = c.insert_knot(lo);
        }
        while mult(&c, hi) < p {
            c = c.insert_knot(hi);
        }
        let a = c.knots.iter().position(|k| (k - lo).abs() <= eps)?;
        let b = c.knots.iter().rposition(|k| (k - hi).abs() <= eps)?;
        let mut knots = vec![lo];
        knots.extend(c.knots[a..=b].iter().map(|k| k.clamp(lo, hi)));
        knots.push(hi);
        let cps = c.cps[a - 1..=b - p].to_vec();
        Some(Self {
            degree: p,
            knots,
            cps,
        })
    }

    /// The degree-`p` curve through `pts` at `params` (increasing; repeats are dropped), with the
    /// end derivatives `d0` and `d1` when given; degree one when that system can't be solved.
    pub fn interpolate(
        pts: &[P3],
        params: &[f64],
        p: usize,
        d0: Option<V3>,
        d1: Option<V3>,
    ) -> Self {
        // Parameters must increase strictly: drop points whose parameter repeats.
        let mut keep: Vec<usize> = Vec::with_capacity(pts.len());
        for i in 0..pts.len() {
            if keep
                .last()
                .is_none_or(|&j| params[i] > params[j] + 1e-14 * (1.0 + params[j].abs()))
            {
                keep.push(i);
            }
        }
        if keep.len() < pts.len() {
            let pts2: Vec<P3> = keep.iter().map(|&i| pts[i]).collect();
            let par2: Vec<f64> = keep.iter().map(|&i| params[i]).collect();
            return Self::interpolate(&pts2, &par2, p, d0, d1);
        }
        if pts.len() == 1 {
            return Self {
                degree: 1,
                knots: vec![params[0], params[0], params[0] + 1.0, params[0] + 1.0],
                cps: vec![hom(&pts[0], 1.0), hom(&pts[0], 1.0)],
            };
        }
        match Self::try_interpolate(pts, params, p, d0, d1) {
            Some(c) => c,
            None if p > 1 || d0.is_some() || d1.is_some() => {
                Self::interpolate(pts, params, 1, None, None)
            }
            None => {
                // Degree one through the points always works.
                let mut knots = vec![params[0]];
                knots.extend_from_slice(params);
                knots.push(*params.last().unwrap());
                Self {
                    degree: 1,
                    knots,
                    cps: pts.iter().map(|q| hom(q, 1.0)).collect(),
                }
            }
        }
    }

    /// [`Self::interpolate`] of several rows of points at the same parameters, as one system
    /// solved for all of them: the curves' common knots and each row's poles, the same to the
    /// bit as each interpolated by itself (a surface skinned through sections is a row for each
    /// pole of its section). With `ends`, each row's derivatives at its first and its last
    /// point too. None where a row by itself would go another way: parameters that repeat, too
    /// few points for the banded system, or one that can't be solved.
    pub fn interpolate_all(
        rows: &[Vec<P3>],
        params: &[f64],
        p: usize,
        ends: Option<(&[V3], &[V3])>,
    ) -> Option<(Vec<f64>, Vec<Vec<P3>>)> {
        let n_pts = params.len();
        let rising = params
            .windows(2)
            .all(|w| w[1] > w[0] + 1e-14 * (1.0 + w[0].abs()));
        if n_pts <= 24 || !rising || rows.is_empty() || rows.iter().any(|r| r.len() != n_pts) {
            return None;
        }
        if ends.is_some_and(|(a, b)| a.len() != rows.len() || b.len() != rows.len()) {
            return None;
        }
        let extra = if ends.is_some() { 2 } else { 0 };
        // (Poles, degree and knots as [`Self::try_interpolate`]'s: knots by averaging, the
        // end parameters once more each for the derivatives there.)
        let n = n_pts + extra;
        let p = p.min(n - 1);
        let mut ext: Vec<f64> = Vec::with_capacity(n);
        if ends.is_some() {
            ext.push(params[0]);
        }
        ext.extend_from_slice(params);
        if ends.is_some() {
            ext.push(params[n_pts - 1]);
        }
        let mut knots = vec![params[0]; p + 1];
        for j in 1..n - p {
            let s: f64 = (j..j + p).map(|i| ext[i.min(ext.len() - 1)]).sum();
            knots.push(s / p as f64);
        }
        knots.extend(vec![params[n_pts - 1]; p + 1]);
        let mut band = Band::new(n, p + 2);
        let mut outside = false;
        let mut put = |row: usize, u: f64, d: usize| {
            let span = find_span(n - 1, p, u, &knots);
            let fixed = basis_row_fixed(span, u, p, d, &knots);
            let slow;
            let row_of: &[f64] = match &fixed {
                Some(f) => &f[..=p],
                None => {
                    slow = basis_row(span, u, p, d, &knots);
                    &slow
                }
            };
            for (j, &b) in row_of.iter().enumerate() {
                outside |= !band.set(row, span - p + j, b);
            }
        };
        // (The rows in that order too: a point, the first one's derivative after it, the last
        // one's after it.)
        let mut at: Vec<usize> = Vec::with_capacity(n_pts);
        let mut row = 0;
        for (i, &u) in params.iter().enumerate() {
            put(row, u, 0);
            at.push(row);
            row += 1;
            if ends.is_some() && (i == 0 || i == n_pts - 1) {
                put(row, u, 1);
                row += 1;
            }
        }
        if outside {
            return None;
        }
        let mut rhs = DMatrix::<f64>::zeros(n, 3 * rows.len());
        for (k, r) in rows.iter().enumerate() {
            for (i, q) in r.iter().enumerate() {
                rhs[(at[i], 3 * k)] = q.x;
                rhs[(at[i], 3 * k + 1)] = q.y;
                rhs[(at[i], 3 * k + 2)] = q.z;
            }
            if let Some((d0, d1)) = ends {
                for (i, d) in [(at[0] + 1, d0[k]), (at[n_pts - 1] + 1, d1[k])] {
                    rhs[(i, 3 * k)] = d.x;
                    rhs[(i, 3 * k + 1)] = d.y;
                    rhs[(i, 3 * k + 2)] = d.z;
                }
            }
        }
        let sol = band.solve(rhs)?;
        if sol.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let poles = (0..rows.len())
            .map(|k| {
                (0..n)
                    .map(|i| P3::new(sol[(i, 3 * k)], sol[(i, 3 * k + 1)], sol[(i, 3 * k + 2)]))
                    .collect()
            })
            .collect();
        Some((knots, poles))
    }

    fn try_interpolate(
        pts: &[P3],
        params: &[f64],
        p: usize,
        d0: Option<V3>,
        d1: Option<V3>,
    ) -> Option<Self> {
        let n_pts = pts.len();
        let extra = d0.is_some() as usize + d1.is_some() as usize;
        let n = n_pts + extra; // number of control points
        let p = p.min(n - 1);
        // Knots by averaging (with derivative ends: Piegl & Tiller 9.2.2).
        let mut knots = vec![params[0]; p + 1];
        let m = n + p + 1;
        let inner = m - 2 * (p + 1);
        // Parameter list extended for derivative ends.
        let mut ext: Vec<f64> = Vec::new();
        if d0.is_some() {
            ext.push(params[0]);
        }
        ext.extend_from_slice(params);
        if d1.is_some() {
            ext.push(params[n_pts - 1]);
        }
        for j in 1..=inner {
            let s: f64 = (j..j + p).map(|i| ext[i.min(ext.len() - 1)]).sum();
            knots.push(s / p as f64);
        }
        knots.extend(vec![params[n_pts - 1]; p + 1]);
        // Large systems straight into band storage (a dense n × n matrix would not fit).
        let banded = n > 24;
        let bw = p + 2;
        let mut a = DMatrix::<f64>::zeros(if banded { 0 } else { n }, if banded { 0 } else { n });
        let mut band = Band::new(if banded { n } else { 0 }, bw);
        let mut outside = false;
        let mut rhs = DMatrix::<f64>::zeros(n, 3);
        let mut row = 0;
        let mut put = |a: &mut DMatrix<f64>, row: usize, u: f64, d: usize| {
            let span = find_span(n - 1, p, u, &knots);
            let fixed = basis_row_fixed(span, u, p, d, &knots);
            let slow;
            let row_of: &[f64] = match &fixed {
                Some(f) => &f[..=p],
                None => {
                    slow = basis_row(span, u, p, d, &knots);
                    &slow
                }
            };
            for (j, &b) in row_of.iter().enumerate() {
                if banded {
                    outside |= !band.set(row, span - p + j, b);
                } else {
                    a[(row, span - p + j)] = b;
                }
            }
        };
        for (i, q) in pts.iter().enumerate() {
            put(&mut a, row, params[i], 0);
            rhs[(row, 0)] = q.x;
            rhs[(row, 1)] = q.y;
            rhs[(row, 2)] = q.z;
            row += 1;
            if i == 0
                && let Some(d) = d0
            {
                put(&mut a, row, params[0], 1);
                rhs[(row, 0)] = d.x;
                rhs[(row, 1)] = d.y;
                rhs[(row, 2)] = d.z;
                row += 1;
            }
            if i == n_pts - 1
                && let Some(d) = d1
            {
                put(&mut a, row, params[n_pts - 1], 1);
                rhs[(row, 0)] = d.x;
                rhs[(row, 1)] = d.y;
                rhs[(row, 2)] = d.z;
                row += 1;
            }
        }
        drop(put);
        let sol = if banded {
            if outside {
                return None;
            }
            band.solve(rhs)?
        } else {
            a.lu().solve(&rhs)?
        };
        if sol.iter().any(|x| !x.is_finite()) {
            return None;
        }
        let cps = (0..n)
            .map(|i| H::new(sol[(i, 0)], sol[(i, 1)], sol[(i, 2)], 1.0))
            .collect();
        Some(Self {
            degree: p,
            knots,
            cps,
        })
    }

    /// Interpolation (degree `p`) through points at parameters, with optional first and second
    /// derivatives at both ends. Non-rational. Falls back to fewer conditions when singular.
    pub fn interpolate_ext(
        pts: &[P3],
        params: &[f64],
        p: usize,
        d1: [Option<V3>; 2],
        d2: [Option<V3>; 2],
    ) -> Self {
        if d2[0].is_none() && d2[1].is_none() {
            return Self::interpolate(pts, params, p, d1[0], d1[1]);
        }
        let n_pts = pts.len();
        let s0 = d1[0].is_some() as usize + d2[0].is_some() as usize;
        let s1 = d1[1].is_some() as usize + d2[1].is_some() as usize;
        let n = n_pts + s0 + s1;
        let p = p.min(n - 1).max(1);
        let mut ext: Vec<f64> = vec![params[0]; s0];
        ext.extend_from_slice(params);
        ext.extend(vec![params[n_pts - 1]; s1]);
        let mut knots = vec![params[0]; p + 1];
        let inner = n - p - 1;
        for j in 1..=inner {
            let s: f64 = (j..j + p).map(|i| ext[i.min(ext.len() - 1)]).sum();
            knots.push(s / p as f64);
        }
        knots.extend(vec![params[n_pts - 1]; p + 1]);
        // Large systems straight into band storage (a dense n × n matrix would not fit).
        let banded = n > 24;
        let bw = p + 2;
        let mut a = DMatrix::<f64>::zeros(if banded { 0 } else { n }, if banded { 0 } else { n });
        let mut band = Band::new(if banded { n } else { 0 }, bw);
        let mut outside = false;
        let mut rhs = DMatrix::<f64>::zeros(n, 3);
        let mut row = 0;
        let mut put = |a: &mut DMatrix<f64>, rhs: &mut DMatrix<f64>, u: f64, d: usize, v: V3| {
            let span = find_span(n - 1, p, u, &knots);
            let nd = basis_ders(span, u, p, d, &knots);
            if d < nd.len() {
                for j in 0..=p {
                    if banded {
                        outside |= !band.set(row, span - p + j, nd[d][j]);
                    } else {
                        a[(row, span - p + j)] = nd[d][j];
                    }
                }
            }
            rhs[(row, 0)] = v.x;
            rhs[(row, 1)] = v.y;
            rhs[(row, 2)] = v.z;
            row += 1;
        };
        for (i, q) in pts.iter().enumerate() {
            put(&mut a, &mut rhs, params[i], 0, q.coords);
            if i == 0 {
                if let Some(d) = d1[0] {
                    put(&mut a, &mut rhs, params[0], 1, d);
                }
                if let Some(d) = d2[0] {
                    put(&mut a, &mut rhs, params[0], 2, d);
                }
            }
            if i == n_pts - 1 {
                if let Some(d) = d1[1] {
                    put(&mut a, &mut rhs, params[n_pts - 1], 1, d);
                }
                if let Some(d) = d2[1] {
                    put(&mut a, &mut rhs, params[n_pts - 1], 2, d);
                }
            }
        }
        drop(put);
        let sol = if banded {
            if outside { None } else { band.solve(rhs) }
        } else {
            a.lu().solve(&rhs)
        };
        match sol {
            Some(sol) if sol.iter().all(|x| x.is_finite()) => {
                let cps = (0..n)
                    .map(|i| H::new(sol[(i, 0)], sol[(i, 1)], sol[(i, 2)], 1.0))
                    .collect();
                Self {
                    degree: p,
                    knots,
                    cps,
                }
            }
            _ => Self::interpolate(pts, params, p, d1[0], d1[1]),
        }
    }

    /// Chord-length parameters in [0, 1].
    pub fn chord_params(pts: &[P3]) -> Vec<f64> {
        let mut t = vec![0.0];
        let mut s = 0.0;
        for w in pts.windows(2) {
            s += (w[1] - w[0]).norm().sqrt().max(tol::DEGENERATE);
            t.push(s);
        }
        t.iter().map(|x| x / s).collect()
    }

    /// Splits at `u` into two curves (knot insertion to full multiplicity).
    ///
    /// # Errors
    /// `InvalidParameter` when `u` isn't strictly inside the curve's range (or isn't a number,
    /// as a corrupt file's curves can give).
    /// The curve over `t0..t1` (within [`tol::ROUNDOFF_FINE`] of an end, to that end): split
    /// at each end inside, as [`Self::split`] does the whole curve, from the spans about the
    /// range alone. A knot inserted moves only the poles of the spans about it, so the poles
    /// are the ones a split of the whole curve makes; a long curve's short piece (an edge's
    /// box) costs its few spans, not the whole curve copied at each knot inserted.
    pub fn piece(&self, t0: f64, t1: f64) -> Self {
        let (a, b) = self.range();
        let (cut0, cut1) = (t0 > a + tol::ROUNDOFF_FINE, t1 < b - tol::ROUNDOFF_FINE);
        let (p, n) = (self.degree, self.cps.len() - 1);
        // The spans s0..=s1: the last starting before t0 to the first ending after t1, the
        // ends strictly inside them (else the whole curve's first or last). Only for a range
        // inside the curve (a split outside it fails, the curve kept whole).
        let window = (t0 < b && t1 > a && t0 <= t1).then(|| {
            let s0 = if cut0 {
                (p..=n).rev().find(|&s| self.knots[s] < t0).unwrap_or(p)
            } else {
                p
            };
            // (A second split at or before the first's point fails: all after it kept.)
            let s1 = if cut1 && t1 > if cut0 { t0 } else { a } {
                (s0..=n).find(|&s| self.knots[s + 1] > t1).unwrap_or(n)
            } else {
                n
            };
            (s0, s1)
        });
        let mut c = match window {
            Some((s0, s1)) if (s0, s1) != (p, n) => Self {
                degree: p,
                knots: self.knots[s0 - p..=s1 + p + 1].to_vec(),
                cps: self.cps[s0 - p..=s1].to_vec(),
            },
            _ => self.clone(),
        };
        if cut0 && let Ok((_, r)) = c.split(t0) {
            c = r;
        }
        if cut1 && let Ok((l, _)) = c.split(t1) {
            c = l;
        }
        c
    }

    /// This curve with as many of its inner knots removed as leave it within `tol` of every
    /// one of `sites` (parameters and the points wanted there, in order of parameter): Piegl
    /// and Tiller's knot removal (A5.8), a knot at a time, sweep after sweep until none goes.
    /// A knot's removal moves the poles round it and drops one; how far the curve moves by it
    /// is bounded by one pole's move, which rules most out before any site is looked at.
    /// (Not what an intersection curve is fitted by: over 728 traced curves of the tests it
    /// left 4 % fewer poles than keeping every traced point the cubic needs, in a quarter of
    /// 0.1 s, and the curve's two p-curves would have to lose the same knots.)
    pub fn without_knots(&self, tol: f64, sites: &[(f64, P3)]) -> Self {
        let p = self.degree;
        let ord = p + 1;
        let (mut knots, mut cps) = (self.knots.clone(), self.cps.clone());
        let point = |knots: &[f64], cps: &[H], u: f64| -> P3 {
            let span = find_span(cps.len() - 1, p, u, knots);
            let mut d: Vec<H> = (0..=p).map(|j| cps[span - p + j]).collect();
            for r in 1..=p {
                for j in (r..=p).rev() {
                    let i = span - p + j;
                    let den = knots[i + ord - r] - knots[i];
                    let a = if den > 0.0 { (u - knots[i]) / den } else { 0.0 };
                    d[j] = d[j - 1] * (1.0 - a) + d[j] * a;
                }
            }
            P3::new(d[p][0] / d[p][3], d[p][1] / d[p][3], d[p][2] / d[p][3])
        };
        let mut temp: Vec<H> = Vec::new();
        loop {
            let mut removed = false;
            let mut r = ord;
            while r + ord < knots.len() {
                // (The last of a repeated knot, and how many times it is there.)
                if knots[r + 1] == knots[r] && r + 1 + ord < knots.len() {
                    r += 1;
                    continue;
                }
                let s = (0..=r).rev().take_while(|&k| knots[k] == knots[r]).count();
                let u = knots[r];
                let (first, last) = (r - p, r - s);
                if last < first {
                    r += 1;
                    continue;
                }
                let off = first - 1;
                temp.clear();
                temp.resize(last - off + 2, H::zeros());
                temp[0] = cps[off];
                temp[last + 1 - off] = cps[last + 1];
                let (mut i, mut j, mut ii, mut jj) = (first, last, 1, last - off);
                while j > i {
                    let ai = (u - knots[i]) / (knots[i + ord] - knots[i]);
                    let aj = (u - knots[j]) / (knots[j + ord] - knots[j]);
                    temp[ii] = (cps[i] - temp[ii - 1] * (1.0 - ai)) / ai;
                    temp[jj] = (cps[j] - temp[jj + 1] * aj) / (1.0 - aj);
                    i += 1;
                    ii += 1;
                    j -= 1;
                    jj -= 1;
                }
                let moved = if j < i {
                    (temp[ii - 1] - temp[jj + 1]).norm()
                } else {
                    let ai = (u - knots[i]) / (knots[i + ord] - knots[i]);
                    (cps[i] - (temp[ii + 1] * ai + temp[ii - 1] * (1.0 - ai))).norm()
                };
                if !(moved <= tol) {
                    r += 1;
                    continue;
                }
                // Tried: the poles as they would be, and the sites they bear on.
                let (from, to) = (knots[first], knots[last + ord]);
                let mut new_cps = cps.clone();
                let (mut i, mut j) = (first, last);
                while j > i {
                    new_cps[i] = temp[i - off];
                    new_cps[j] = temp[j - off];
                    i += 1;
                    j -= 1;
                }
                new_cps.remove((2 * r - s - p) / 2);
                let mut new_knots = knots.clone();
                new_knots.remove(r);
                let lo = sites.partition_point(|x| x.0 < from);
                let hi = sites.partition_point(|x| x.0 <= to);
                let near = sites[lo..hi]
                    .iter()
                    .all(|(t, q)| (point(&new_knots, &new_cps, *t) - q).norm() <= tol);
                if near {
                    (knots, cps) = (new_knots, new_cps);
                    removed = true;
                    // (Not the next knot in this sweep: its neighbours go in turn.)
                    r += 1;
                } else {
                    r += 1;
                }
            }
            if !removed {
                break;
            }
        }
        Self {
            degree: p,
            knots,
            cps,
        }
    }

    /// The curve's two parts either side of `u` (inside its range), each the same curve over
    /// its own stretch.
    pub fn split(&self, u: f64) -> crate::Result<(Self, Self)> {
        let (a, b) = self.range();
        let outside = || {
            crate::KernelError::InvalidParameter(format!(
                "a B-spline split at {u}, outside its range {a}..{b}"
            ))
        };
        if !(u > a && u < b) {
            return Err(outside());
        }
        let p = self.degree;
        let mult = self
            .knots
            .iter()
            .filter(|k| (**k - u).abs() < 1e-14)
            .count();
        // Away from a knot, in one pass: only the degree's poles and one about `u` change, by
        // de Boor's triangle (its left edge the left part's last poles, its right edge the
        // right part's first), where inserting the knot again and again copied every pole
        // each time.
        if mult == 0 {
            let k = find_span(self.cps.len() - 1, p, u, &self.knots);
            let mut d: Vec<H> = self.cps[k - p..=k].to_vec();
            let mut left: Vec<H> = Vec::with_capacity(k + 1);
            left.extend_from_slice(&self.cps[..k - p]);
            left.push(d[0]);
            let mut right: Vec<H> = vec![d[p]];
            for r in 1..=p {
                for j in (r..=p).rev() {
                    let lo = self.knots[k - p + j];
                    let a = (u - lo) / (self.knots[k + 1 + j - r] - lo);
                    d[j] = d[j] * a + d[j - 1] * (1.0 - a);
                }
                left.push(d[r]);
                right.push(d[p]);
            }
            right.reverse();
            right.extend_from_slice(&self.cps[k + 1..]);
            let mut lk = self.knots[..=k].to_vec();
            lk.extend(std::iter::repeat_n(u, p + 1));
            let mut rk = vec![u; p + 1];
            rk.extend_from_slice(&self.knots[k + 1..]);
            return Ok((
                Self {
                    degree: p,
                    knots: lk,
                    cps: left,
                },
                Self {
                    degree: p,
                    knots: rk,
                    cps: right,
                },
            ));
        }
        let mut c = self.clone();
        for _ in mult..p + 1 {
            c = c.insert_knot(u);
        }
        let idx = c
            .knots
            .iter()
            .position(|k| (*k - u).abs() < 1e-14)
            .ok_or_else(outside)?;
        // knots[idx..idx+p+1] == u: the left curve's poles end at idx − 1, the right's start at
        // idx (both the point at u).
        let left = Self {
            degree: p,
            knots: c.knots[..idx + p + 1].to_vec(),
            cps: c.cps[..idx].to_vec(),
        };
        let right = Self {
            degree: p,
            knots: c.knots[idx..].to_vec(),
            cps: c.cps[idx..].to_vec(),
        };
        Ok((left, right))
    }

    /// This curve followed by `next` (which starts where this one ends, same degree): a C0
    /// joint, `next` reparametrised to carry on from this curve's end and its weights scaled
    /// to match at the joint.
    pub fn joined(&self, next: &Self) -> Self {
        let p = self.degree;
        let (_, end) = self.range();
        let (start, _) = next.range();
        let s = self.cps[self.cps.len() - 1].w / next.cps[0].w;
        let mut knots = self.knots[..self.knots.len() - 1].to_vec();
        knots.extend(next.knots[p + 1..].iter().map(|k| k - start + end));
        let mut cps = self.cps.clone();
        cps.extend(next.cps[1..].iter().map(|c| c * s));
        Self {
            degree: p,
            knots,
            cps,
        }
    }

    /// A closed curve restarted at `u`: from `u` to its end, then from its start back to `u`.
    ///
    /// # Errors
    /// `InvalidParameter` when `u` isn't a number.
    pub fn restarted(&self, u: f64) -> crate::Result<Self> {
        let (a, b) = self.range();
        if !u.is_finite() {
            return Err(crate::KernelError::InvalidParameter(format!(
                "a closed B-spline restarted at {u}"
            )));
        }
        // (A start a rounding error from an end is that end: splitting there leaves an empty
        // piece.)
        if u <= a + tol::REL_FINE * (b - a) || u >= b - tol::REL_FINE * (b - a) {
            return Ok(self.clone());
        }
        let (l, r) = self.split(u)?;
        if l.cps.is_empty() || r.cps.is_empty() {
            return Ok(self.clone());
        }
        Ok(r.joined(&l))
    }

    /// The curve's Bézier segments (Piegl and Tiller's A5.6, DecomposeCurve): for each span
    /// between distinct knots its ends and its p + 1 homogeneous control points, in order. One
    /// pass over the curve, where splitting it at each span's ends copies it whole each time.
    pub fn bezier_segments(&self) -> Vec<(f64, f64, Vec<H>)> {
        // (A5.6 walks clamped knots: a periodic curve's uniform knots run past its domain.)
        if !self.is_clamped() {
            return self.clamped().bezier_segments();
        }
        let p = self.degree;
        let (u, pw) = (&self.knots, &self.cps);
        let n = pw.len() - 1;
        let m = n + p + 1;
        let mut out: Vec<(f64, f64, Vec<H>)> = Vec::new();
        let (mut a, mut b) = (p, p + 1);
        let mut q: Vec<H> = pw[..=p].to_vec();
        let mut next: Vec<H> = vec![H::zeros(); p + 1];
        let mut alphas = vec![0.0; p + 1];
        // (Knots a rounding error apart are one knot: a curve read from a file may end on knots
        // that differ in their last digits, and its last span must not be taken for one more.)
        let same = tol::REL_FINE * (u[m] - u[0]).abs();
        while b < m {
            let i = b;
            while b < m && (u[b + 1] - u[b]).abs() <= same {
                b += 1;
            }
            let mult = b - i + 1;
            if mult < p {
                let numer = u[b] - u[a];
                for j in (mult + 1..=p).rev() {
                    alphas[j - mult - 1] = numer / (u[a + j] - u[a]);
                }
                let r = p - mult;
                for j in 1..=r {
                    let (save, s) = (r - j, mult + j);
                    for k in (s..=p).rev() {
                        let al = alphas[k - s];
                        q[k] = q[k] * al + q[k - 1] * (1.0 - al);
                    }
                    if b < m {
                        next[save] = q[p];
                    }
                }
            }
            out.push((u[a], u[b], q.clone()));
            if b < m {
                for k in p.saturating_sub(mult)..=p {
                    // (No pole past the last: knots that end short of a full clamp.)
                    next[k] = pw[(b + k).saturating_sub(p).min(n)];
                }
                q.clone_from(&next);
                a = b;
                b += 1;
            }
        }
        out
    }

    /// Whether the first and the last `p + 1` knots are each one value, so that the curve starts
    /// on its first pole and ends on its last.
    pub fn is_clamped(&self) -> bool {
        let (p, u) = (self.degree, &self.knots);
        let m = u.len() - 1;
        u[..=p].iter().all(|&k| k == u[0]) && u[m - p..].iter().all(|&k| k == u[m])
    }

    /// The same curve over the same domain with clamped knots: each end of the domain inserted
    /// until it is a knot `p` times (A5.1), the poles and knots past it dropped. The knots outside
    /// the domain of an unclamped curve, a periodic one's say, do not shape it inside.
    pub fn clamped(&self) -> Self {
        if self.is_clamped() {
            return self.clone();
        }
        let p = self.degree;
        let (lo, hi) = self.range();
        let mut c = self.clone();
        for t in [lo, hi] {
            while c.knots.iter().filter(|&&k| k == t).count() < p {
                c = c.insert_knot(t);
            }
        }
        // The last knot at `lo` is `k`: the curve starts on pole `k − p`. The first knot at `hi`
        // is `j`: it ends on pole `j − 1`.
        let k = c.knots.iter().rposition(|&x| x == lo).unwrap_or(p);
        let j = c.knots.iter().position(|&x| x == hi).unwrap_or(c.cps.len());
        let (first, last) = (k.saturating_sub(p), j.saturating_sub(1));
        let mut knots = vec![lo];
        knots.extend_from_slice(&c.knots[first + 1..=last + p]);
        knots.push(hi);
        Self {
            degree: p,
            knots,
            cps: c.cps[first..=last].to_vec(),
        }
    }

    /// Inserts the knot `u` once (A5.1).
    pub fn insert_knot(&self, u: f64) -> Self {
        let p = self.degree;
        let n = self.cps.len() - 1;
        let k = find_span(n, p, u, &self.knots);
        let mut knots = self.knots[..=k].to_vec();
        knots.push(u);
        knots.extend_from_slice(&self.knots[k + 1..]);
        let mut cps = Vec::with_capacity(self.cps.len() + 1);
        for i in 0..=n + 1 {
            if i + p <= k {
                cps.push(self.cps[i]);
            } else if i > k {
                cps.push(self.cps[i - 1]);
            } else {
                let a = (u - self.knots[i]) / (self.knots[i + p] - self.knots[i]);
                cps.push(self.cps[i] * a + self.cps[i - 1] * (1.0 - a));
            }
        }
        Self {
            degree: p,
            knots,
            cps,
        }
    }

    /// The same curve one degree higher (exact): each span raised as a Bézier segment, the
    /// spans joined again at knots of full multiplicity.
    pub fn elevated(&self) -> Self {
        let p = self.degree;
        let (a, b) = self.range();
        let eps = tol::REL_FINE * (1.0 + a.abs().max(b.abs()));
        let mut c = self.clone();
        let inner: Vec<f64> = {
            let mut v: Vec<f64> = Vec::new();
            for &k in &self.knots[p + 1..self.knots.len() - p - 1] {
                if v.last().is_none_or(|l| (k - l).abs() > eps) {
                    v.push(k);
                }
            }
            v
        };
        for &u in &inner {
            while c.knots.iter().filter(|k| (**k - u).abs() <= eps).count() < p {
                c = c.insert_knot(u);
            }
        }
        // Each span's poles end at its first knot's last occurrence.
        let starts: Vec<f64> = std::iter::once(a).chain(inner.iter().copied()).collect();
        let mut cps: Vec<H> = Vec::new();
        for (sgi, &u) in starts.iter().enumerate() {
            let r = c
                .knots
                .iter()
                .rposition(|k| (*k - u).abs() <= eps)
                .unwrap_or(p)
                .min(c.cps.len() - 1)
                .max(p);
            let seg = &c.cps[r - p..=r];
            let up: Vec<H> = (0..=p + 1)
                .map(|i| {
                    let t = i as f64 / (p + 1) as f64;
                    let prev = if i > 0 { seg[i - 1] * t } else { H::zeros() };
                    let cur = if i <= p {
                        seg[i] * (1.0 - t)
                    } else {
                        H::zeros()
                    };
                    prev + cur
                })
                .collect();
            cps.extend(if sgi == 0 { &up[..] } else { &up[1..] });
        }
        let mut knots = vec![a; p + 2];
        for &u in &inner {
            knots.extend(std::iter::repeat_n(u, p + 1));
        }
        knots.extend(std::iter::repeat_n(b, p + 2));
        Self {
            degree: p + 1,
            knots,
            cps,
        }
    }

    /// Degree elevation by repeated knot refinement is not needed yet; this raises the degree of
    /// a Bézier segment-wise curve by converting each span (only used for loft compatibility).
    pub fn elevate_bezier(&self) -> Self {
        // Valid for single-span (Bézier) curves only.
        let p = self.degree;
        let q = &self.cps;
        let mut out = Vec::with_capacity(p + 2);
        out.push(q[0]);
        for i in 1..=p {
            let a = i as f64 / (p + 1) as f64;
            out.push(q[i - 1] * a + q[i] * (1.0 - a));
        }
        out.push(q[p]);
        let (a, b) = self.range();
        let mut knots = vec![a; p + 2];
        knots.extend(vec![b; p + 2]);
        Self {
            degree: p + 1,
            knots,
            cps: out,
        }
    }
}

/// A rational B-spline surface. Build one from outside data with the checked
/// [`NurbsSurface::new`].
#[derive(Debug, Clone, PartialEq)]
pub struct NurbsSurface {
    /// The degree in u.
    pub du: usize,
    /// The degree in v.
    pub dv: usize,
    /// The knots in u.
    pub ku: Vec<f64>,
    /// The knots in v.
    pub kv: Vec<f64>,
    /// `cps[i][j]`: i along u, j along v.
    pub cps: Vec<Vec<H>>,
    /// The steady screw that swept it, where one did ([`ScrewSheet`]): kept for the
    /// intersections it gives in closed form. None for any other surface, and dropped by
    /// anything that changes its parameters or shape but a similarity.
    pub screw: Option<ScrewSheet>,
}

/// How a B-spline surface was swept by a steady screw: `v` the turn (`rate` radians a unit of
/// it) about the axis through `o` along the unit `z` (right-handed), rising `lift` along `z` a
/// radian, and `u` the swept curve's own parameter. Each curve of constant u is then the screw's path of a point of the
/// curve, as its sections interpolate it, the same as the rail of that point
/// ([`crate::native::sweep::Screw`]): so where the surface meets one the screw leaves on itself
/// (a cylinder about its axis), the meeting is such curves (after springrep's orbits, MIT OR
/// Apache-2.0, https://github.com/springcraft-ai/springrep).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrewSheet {
    pub o: P3,
    pub z: V3,
    pub lift: f64,
    pub rate: f64,
}

impl ScrewSheet {
    /// The screw seen after the similarity `m` (its turn the other way under a reflection);
    /// None for any other map.
    pub fn transformed(&self, m: &Affine) -> Option<Self> {
        let g = m.m.transpose() * m.m;
        let s2 = g[(0, 0)];
        if !(s2 > 0.0) || (g - nalgebra::Matrix3::identity() * s2).abs().max() > 1e-12 * s2 {
            return None;
        }
        let scale = s2.sqrt();
        let flip = if m.m.determinant() < 0.0 { -1.0 } else { 1.0 };
        Some(ScrewSheet {
            o: m.point(&self.o),
            z: (m.m * self.z).normalize() * flip,
            lift: self.lift * scale * flip,
            rate: self.rate,
        })
    }
}

impl NurbsCurve {
    /// The part of the curve over [a, b] (clamped to its range).
    pub fn restricted(&self, a: f64, b: f64) -> Self {
        let (lo, hi) = self.range();
        let (a, b) = (a.max(lo), b.min(hi));
        let mut c = self.clone();
        if a > lo
            && a < hi
            && let Ok((_, r)) = c.split(a)
        {
            c = r;
        }
        if b < hi
            && b > a
            && let Ok((l, _)) = c.split(b)
        {
            c = l;
        }
        c
    }
}

impl NurbsSurface {
    /// A B-spline surface checked to be well formed (see [`NurbsSurface::validate`]).
    pub fn new(
        du: usize,
        dv: usize,
        ku: Vec<f64>,
        kv: Vec<f64>,
        cps: Vec<Vec<H>>,
    ) -> crate::Result<Self> {
        let s = Self {
            screw: None,
            du,
            dv,
            ku,
            kv,
            cps,
        };
        s.validate()?;
        Ok(s)
    }

    /// The surface of a [`crate::BsplineSurface`] (its poles weighted), checked.
    ///
    /// # Errors
    /// `InvalidInput` when its net isn't rectangular, or its knots, degrees and poles don't make
    /// a B-spline.
    pub fn from_bspline(b: &crate::BsplineSurface) -> crate::Result<Self> {
        let cps = b
            .poles
            .iter()
            .enumerate()
            .map(|(i, row)| {
                row.iter()
                    .enumerate()
                    .map(|(j, p)| {
                        let w = b
                            .weights
                            .get(i)
                            .and_then(|r| r.get(j))
                            .copied()
                            .unwrap_or(1.0);
                        hom(p, w)
                    })
                    .collect()
            })
            .collect();
        Self::new(
            b.degree_u,
            b.degree_v,
            b.knots_u.clone(),
            b.knots_v.clone(),
            cps,
        )
    }

    /// Checks that the net is rectangular and each direction's knots, degree and control points
    /// make a B-spline (as [`NurbsCurve::validate`]).
    pub fn validate(&self) -> crate::Result<()> {
        let bad = |why: String| Err(crate::KernelError::InvalidInput(why));
        let Some(first) = self.cps.first().filter(|r| !r.is_empty()) else {
            return bad("a B-spline surface needs control points".into());
        };
        if self.cps.iter().any(|r| r.len() != first.len()) {
            return bad("the B-spline surface's rows of control points differ in length".into());
        }
        let col: Vec<H> = self.cps.iter().map(|r| r[0]).collect();
        if let Some(why) = knots_issue(self.du, &self.ku, &col) {
            return bad(format!("along u: {why}"));
        }
        for r in &self.cps {
            if let Some(why) = knots_issue(self.dv, &self.kv, r) {
                return bad(format!("along v: {why}"));
            }
        }
        Ok(())
    }

    /// The patch over u × v (each clamped to the surface's range): each row's curve cut there in
    /// v, then each column's in u, the parameters kept (a point at (u, v) on it is the surface's
    /// at (u, v)).
    pub fn restricted(&self, u: (f64, f64), v: (f64, f64)) -> Self {
        let (ku, kv, cps) = self.cut_net(u, v);
        Self {
            // (The same surface over less of its parameters: the same screw swept it.)
            screw: self.screw,
            du: self.du,
            dv: self.dv,
            ku,
            kv,
            cps,
        }
    }

    /// The control net of the patch over u × v (each row's and then each column's curve cut
    /// there): its points' hull holds that part of the surface.
    pub fn sub_net(&self, u: (f64, f64), v: (f64, f64)) -> Vec<Vec<H>> {
        self.cut_net(u, v).2
    }

    /// [`Self::restricted`]'s knots and net. Only the poles the patch hangs on are cut (the
    /// rows and columns whose basis reaches it, and a span more each way so that a cut falls
    /// inside them as it does inside the whole): the same sums as cutting every row and column
    /// whole, for the patch's share of the work.
    fn cut_net(&self, u: (f64, f64), v: (f64, f64)) -> (Vec<f64>, Vec<f64>, Vec<Vec<H>>) {
        let (i0, i1) = window(&self.ku, self.du, self.cps.len(), u);
        let (j0, j1) = window(&self.kv, self.dv, self.cps[0].len(), v);
        let mut kv = Vec::new();
        let rows: Vec<Vec<H>> = self.cps[i0..=i1]
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let c = NurbsCurve {
                    degree: self.dv,
                    knots: self.kv[j0..=j1 + self.dv + 1].to_vec(),
                    cps: r[j0..=j1].to_vec(),
                }
                .restricted(v.0, v.1);
                if i == 0 {
                    kv = c.knots;
                }
                c.cps
            })
            .collect();
        let nv = rows[0].len();
        let mut ku = Vec::new();
        let cols: Vec<Vec<H>> = (0..nv)
            .map(|j| {
                let c = NurbsCurve {
                    degree: self.du,
                    knots: self.ku[i0..=i1 + self.du + 1].to_vec(),
                    cps: rows.iter().map(|r| r[j]).collect(),
                }
                .restricted(u.0, u.1);
                if j == 0 {
                    ku = c.knots;
                }
                c.cps
            })
            .collect();
        let nu = cols[0].len();
        let cps = (0..nu)
            .map(|i| (0..nv).map(|j| cols[j][i]).collect())
            .collect();
        (ku, kv, cps)
    }

    /// The parameter ranges in u and in v.
    pub fn range(&self) -> ((f64, f64), (f64, f64)) {
        let nu = self.cps.len();
        let nv = self.cps[0].len();
        (
            (self.ku[self.du], self.ku[nu]),
            (self.kv[self.dv], self.kv[nv]),
        )
    }

    /// Point and first and second derivatives: [S, Su, Sv, Suu, Suv, Svv] (A4.4).
    pub fn ders2(&self, u: f64, v: f64) -> [V3; 6] {
        let s = self.ders_upto::<2>(u, v);
        [s[0][0], s[1][0], s[0][1], s[2][0], s[1][1], s[0][2]]
    }

    /// Point and first derivatives (S, Su, Sv): [`Self::ders2`]'s, to the bit, for less.
    pub fn ders1(&self, u: f64, v: f64) -> (P3, V3, V3) {
        let s = self.ders_upto::<1>(u, v);
        (P3::from(s[0][0]), s[1][0], s[0][1])
    }

    /// The derivatives S_kl for k + l <= N <= 2 (A4.4), the others zero.
    fn ders_upto<const N: usize>(&self, u: f64, v: f64) -> [[V3; 3]; 3] {
        let nu = self.cps.len() - 1;
        let nv = self.cps[0].len() - 1;
        let su = find_span(nu, self.du, u, &self.ku);
        let sv = find_span(nv, self.dv, v, &self.kv);
        if N <= 1 && self.du <= MAXP && self.dv <= MAXP {
            let bu = basis1(su, u, self.du, N == 1, &self.ku);
            let bv = basis1(sv, v, self.dv, N == 1, &self.kv);
            return self.rational::<N>(&self.homogeneous::<N>(su, sv, &bu, &bv));
        }
        if N <= 1 && self.du <= WIDEP && self.dv <= WIDEP {
            let bu = basis1_wide(su, u, self.du, N == 1, &self.ku);
            let bv = basis1_wide(sv, v, self.dv, N == 1, &self.kv);
            return self.rational::<N>(&self.homogeneous::<N>(su, sv, &bu, &bv));
        }
        let bu = Basis::new(su, u, self.du, N, &self.ku);
        let bv = Basis::new(sv, v, self.dv, N, &self.kv);
        self.rational::<N>(&self.homogeneous::<N>(su, sv, &bu, &bv))
    }

    /// The homogeneous derivatives A_kl for k + l <= N (A4.4's first half).
    fn homogeneous<const N: usize>(
        &self,
        su: usize,
        sv: usize,
        bu: &impl BasisAt,
        bv: &impl BasisAt,
    ) -> [[H; 3]; 3] {
        // Homogeneous derivatives A[k][l].
        let mut a = [[H::zeros(); 3]; 3];
        let mut fixed = [H::zeros(); MAXP + 1];
        let mut wide;
        let mut heap = Vec::new();
        let temp: &mut [H] = if self.dv <= MAXP {
            &mut fixed[..=self.dv]
        } else if self.dv <= WIDEP {
            wide = [H::zeros(); WIDEP + 1];
            &mut wide[..=self.dv]
        } else {
            heap.resize(self.dv + 1, H::zeros());
            &mut heap
        };
        for (k, ak) in a.iter_mut().enumerate().take(N.min(self.du) + 1) {
            temp.fill(H::zeros());
            for (s, t) in temp.iter_mut().enumerate() {
                for r in 0..=self.du {
                    *t += self.cps[su - self.du + r][sv - self.dv + s] * bu.at(k, r);
                }
            }
            for (l, akl) in ak.iter_mut().enumerate().take((N - k).min(self.dv) + 1) {
                for (s, t) in temp.iter().enumerate() {
                    *akl += t * bv.at(l, s);
                }
            }
        }
        a
    }

    /// The rational derivatives S_kl from the homogeneous ones (A4.4's second half).
    fn rational<const N: usize>(&self, a: &[[H; 3]; 3]) -> [[V3; 3]; 3] {
        let mut s = [[V3::zeros(); 3]; 3];
        for k in 0..=N {
            for l in 0..=(N - k) {
                let mut v = a[k][l].xyz();
                for j in 1..=l {
                    v -= s[k][l - j] * (binom(l, j) * a[0][j].w);
                }
                for i in 1..=k {
                    v -= s[k - i][l] * (binom(k, i) * a[i][0].w);
                    let mut v2 = V3::zeros();
                    for j in 1..=l {
                        v2 += s[k - i][l - j] * (binom(l, j) * a[i][j].w);
                    }
                    v -= v2 * binom(k, i);
                }
                s[k][l] = v / a[0][0].w;
            }
        }
        s
    }

    /// The point at (u, v).
    pub fn point(&self, u: f64, v: f64) -> P3 {
        P3::from(self.ders_upto::<0>(u, v)[0][0])
    }

    /// The points at each (u, v) of `us` × `vs`, row by row (every v for each u), each as
    /// [`Self::point`] makes it, to the bit: a row's sums along u are taken once per control
    /// column it uses rather than once per point (a projection's search grid, up to 97 × 97).
    pub fn grid(&self, us: &[f64], vs: &[f64]) -> Vec<P3> {
        // (The bases [`Self::ders_upto`] takes for a point.)
        if self.du <= MAXP && self.dv <= MAXP {
            self.grid_with(
                us,
                vs,
                |s, u| basis1(s, u, self.du, false, &self.ku),
                |s, v| basis1(s, v, self.dv, false, &self.kv),
            )
        } else if self.du <= WIDEP && self.dv <= WIDEP {
            self.grid_with(
                us,
                vs,
                |s, u| basis1_wide(s, u, self.du, false, &self.ku),
                |s, v| basis1_wide(s, v, self.dv, false, &self.kv),
            )
        } else {
            self.grid_with(
                us,
                vs,
                |s, u| Basis::new(s, u, self.du, 0, &self.ku),
                |s, v| Basis::new(s, v, self.dv, 0, &self.kv),
            )
        }
    }

    /// [`Self::grid`] with the bases `basis_u` and `basis_v` make (by span and parameter): the
    /// sums of [`Self::homogeneous`] for no derivative, in its order.
    fn grid_with<A: BasisAt, B: BasisAt>(
        &self,
        us: &[f64],
        vs: &[f64],
        basis_u: impl Fn(usize, f64) -> A,
        basis_v: impl Fn(usize, f64) -> B,
    ) -> Vec<P3> {
        let nu = self.cps.len() - 1;
        let nv = self.cps[0].len() - 1;
        let at_v: Vec<(usize, B)> = vs
            .iter()
            .map(|&v| {
                let sv = find_span(nv, self.dv, v, &self.kv);
                (sv, basis_v(sv, v))
            })
            .collect();
        let mut out = Vec::with_capacity(us.len() * vs.len());
        // A row's control columns contracted along u, as its points need them.
        let mut column: Vec<Option<H>> = vec![None; nv + 1];
        for &u in us {
            let su = find_span(nu, self.du, u, &self.ku);
            let bu = basis_u(su, u);
            column.fill(None);
            for (sv, bv) in &at_v {
                let mut a = H::zeros();
                for s in 0..=self.dv {
                    let c = sv - self.dv + s;
                    let t = *column[c].get_or_insert_with(|| {
                        let mut t = H::zeros();
                        for r in 0..=self.du {
                            t += self.cps[su - self.du + r][c] * bu.at(0, r);
                        }
                        t
                    });
                    a += t * bv.at(0, s);
                }
                out.push(P3::from(a.xyz() / a.w));
            }
        }
        out
    }

    /// The curve of the surface at one u, along v: its poles the surface's rows of poles
    /// weighed by u's basis functions (in homogeneous form, so a rational surface's too).
    pub fn iso_u_curve(&self, u: f64) -> NurbsCurve {
        let n = self.cps.len() - 1;
        let u = u.clamp(self.ku[self.du], self.ku[n + 1]);
        let span = find_span(n, self.du, u, &self.ku);
        let basis = basis_ders(span, u, self.du, 0, &self.ku);
        let cps = (0..self.cps[0].len())
            .map(|j| {
                (0..=self.du).fold(H::zeros(), |acc, k| {
                    acc + self.cps[span - self.du + k][j] * basis[0][k]
                })
            })
            .collect();
        NurbsCurve {
            degree: self.dv,
            knots: self.kv.clone(),
            cps,
        }
    }

    /// The curve of the surface at one v, along u ([`Self::iso_u_curve`] the other way).
    pub fn iso_v_curve(&self, v: f64) -> NurbsCurve {
        let m = self.cps[0].len() - 1;
        let v = v.clamp(self.kv[self.dv], self.kv[m + 1]);
        let span = find_span(m, self.dv, v, &self.kv);
        let basis = basis_ders(span, v, self.dv, 0, &self.kv);
        let cps = self
            .cps
            .iter()
            .map(|row| {
                (0..=self.dv).fold(H::zeros(), |acc, k| {
                    acc + row[span - self.dv + k] * basis[0][k]
                })
            })
            .collect();
        NurbsCurve {
            degree: self.du,
            knots: self.ku.clone(),
            cps,
        }
    }

    /// The iso-curve at `v` for evaluating many points along u in [u0, u1] (mass properties'
    /// inner integrals): the control points of S(·, v) and ∂S/∂v(·, v), contracted along v once.
    pub fn iso_v(&self, v: f64, u0: f64, u1: f64) -> IsoV<'_> {
        let nu = self.cps.len() - 1;
        let nv = self.cps[0].len() - 1;
        let sv = find_span(nv, self.dv, v, &self.kv);
        let bv = Basis::new(sv, v, self.dv, 1, &self.kv);
        let (a, b) = (u0.min(u1), u0.max(u1));
        let lo = find_span(nu, self.du, a, &self.ku) - self.du;
        let hi = find_span(nu, self.du, b, &self.ku);
        let mut q = Vec::with_capacity(hi + 1 - lo);
        let mut qv = Vec::with_capacity(hi + 1 - lo);
        for row in &self.cps[lo..=hi] {
            let (mut h, mut hv) = (H::zeros(), H::zeros());
            for (s, c) in row[sv - self.dv..=sv].iter().enumerate() {
                h += c * bv.at(0, s);
                hv += c * bv.at(1, s);
            }
            q.push(h);
            qv.push(hv);
        }
        IsoV {
            s: self,
            v,
            lo,
            q,
            qv,
        }
    }

    /// The surface moved by `m`.
    pub fn transformed(&self, m: &Affine) -> Self {
        Self {
            screw: self.screw.and_then(|w| w.transformed(m)),
            du: self.du,
            dv: self.dv,
            ku: self.ku.clone(),
            kv: self.kv.clone(),
            cps: self
                .cps
                .iter()
                .map(|row| row.iter().map(|c| hom(&m.point(&dehom(c)), c.w)).collect())
                .collect(),
        }
    }

    /// Distinct knot values in u and v inside the range.
    pub fn breaks(&self) -> (Vec<f64>, Vec<f64>) {
        let b = |k: &[f64], lo: f64, hi: f64| {
            let mut v = vec![lo];
            let mut prev = lo;
            for &x in k {
                if x > lo + 1e-14 && x < hi - 1e-14 && (x - prev).abs() > 1e-14 {
                    v.push(x);
                    prev = x;
                }
            }
            v.push(hi);
            v
        };
        let ((u0, u1), (v0, v1)) = self.range();
        (b(&self.ku, u0, u1), b(&self.kv, v0, v1))
    }

    /// A ruled or interpolated surface through compatible curves (same degree and knots), the
    /// curves along u, interpolated along v at `params` with degree `q` (lofts).
    pub fn through_curves(
        curves: &[NurbsCurve],
        params: &[f64],
        q: usize,
        d0: Option<Vec<V3>>,
        d1: Option<Vec<V3>>,
    ) -> Self {
        let ncp = curves[0].cps.len();
        let mut cols: Vec<NurbsCurve> = Vec::new();
        for i in 0..ncp {
            let pts: Vec<P3> = curves.iter().map(|c| dehom(&c.cps[i])).collect();
            let a = d0.as_ref().map(|d| d[i]);
            let b = d1.as_ref().map(|d| d[i]);
            cols.push(NurbsCurve::interpolate(&pts, params, q, a, b));
        }
        let cps: Vec<Vec<H>> = (0..ncp).map(|i| cols[i].cps.clone()).collect();
        Self {
            screw: None,
            du: curves[0].degree,
            dv: cols[0].degree,
            ku: curves[0].knots.clone(),
            kv: cols[0].knots.clone(),
            cps,
        }
    }
}

/// Solves a banded system A·X = B (|i − j| ≤ `bw` outside the band is zero) by Gaussian
/// elimination with partial pivoting inside the band: O(n·bw²) instead of O(n³). B-spline
/// collocation matrices are banded (and totally positive).
pub fn banded_solve(a: &DMatrix<f64>, b: &DMatrix<f64>, bw: usize) -> Option<DMatrix<f64>> {
    let n = a.nrows();
    let mut band = Band::new(n, bw);
    for i in 0..n {
        for j in i.saturating_sub(bw)..(i + 2 * bw + 1).min(n) {
            band.set(i, j, a[(i, j)]);
        }
        // Entries just outside the stored band must be zero (B-spline collocation rows are
        // local; checking every entry would make the solve O(n²)).
        for j in [i.wrapping_sub(bw + 1), i + 2 * bw + 1] {
            if j < n && a[(i, j)] != 0.0 {
                return a.clone().lu().solve(b);
            }
        }
    }
    band.solve(b.clone())
}

/// A square matrix in band storage: row i keeps columns [i − bw, i + 2bw] (room for the
/// fill-in of partial pivoting).
pub struct Band {
    n: usize,
    bw: usize,
    band: Vec<f64>,
}

impl Band {
    pub fn new(n: usize, bw: usize) -> Self {
        Self {
            n,
            bw,
            band: vec![0.0; n * (3 * bw + 1)],
        }
    }
    fn at(&self, i: usize, j: usize) -> Option<usize> {
        let w = 3 * self.bw + 1;
        let k = j as isize + self.bw as isize - i as isize;
        (k >= 0 && (k as usize) < w).then(|| i * w + k as usize)
    }
    /// Sets an entry; false when it lies outside the band.
    pub fn set(&mut self, i: usize, j: usize, v: f64) -> bool {
        match self.at(i, j) {
            Some(k) => {
                self.band[k] = v;
                true
            }
            None => v == 0.0,
        }
    }
    /// Solves A·X = B by Gaussian elimination with partial pivoting inside the band.
    pub fn solve(self, b: DMatrix<f64>) -> Option<DMatrix<f64>> {
        let (n, bw) = (self.n, self.bw);
        let m = b.ncols();
        let Band {
            band: mut band_v, ..
        } = self;
        let me = Band {
            n,
            bw,
            band: Vec::new(),
        };
        let at = |i: usize, j: usize| me.at(i, j);
        let band = &mut band_v;
        let mut x = b.clone();
        for c in 0..n {
            // Pivot among rows c..c+bw.
            let last = (c + bw + 1).min(n);
            let mut piv = c;
            let mut best = 0.0;
            for r in c..last {
                let v = at(r, c).map(|k| band[k].abs()).unwrap_or(0.0);
                if v > best {
                    best = v;
                    piv = r;
                }
            }
            if best < tol::TINY {
                return None;
            }
            if piv != c {
                for j in c.saturating_sub(bw)..(c + 2 * bw + 1).min(n) {
                    let (ka, kb) = (at(c, j), at(piv, j));
                    match (ka, kb) {
                        (Some(ka), Some(kb)) => band.swap(ka, kb),
                        (Some(ka), None) => band[ka] = 0.0,
                        (None, Some(kb)) => {
                            if band[kb] != 0.0 {
                                return None;
                            }
                        }
                        (None, None) => {}
                    }
                }
                x.swap_rows(c, piv);
            }
            let d = band[at(c, c).unwrap()];
            for r in c + 1..last {
                let Some(krc) = at(r, c) else { continue };
                let f = band[krc] / d;
                if f == 0.0 {
                    continue;
                }
                for j in c..(c + 2 * bw + 1).min(n) {
                    if let (Some(kr), Some(kc)) = (at(r, j), at(c, j)) {
                        band[kr] -= f * band[kc];
                    }
                }
                for col in 0..m {
                    let v = x[(c, col)];
                    x[(r, col)] -= f * v;
                }
            }
        }
        // Back substitution.
        for c in (0..n).rev() {
            let d = band[at(c, c).unwrap()];
            for col in 0..m {
                let mut s = x[(c, col)];
                for j in c + 1..(c + 2 * bw + 1).min(n) {
                    if let Some(k) = at(c, j) {
                        s -= band[k] * x[(j, col)];
                    }
                }
                x[(c, col)] = s / d;
            }
        }
        Some(x)
    }
}

/// Solves a dense square system (used by fits).
pub fn solve(a: DMatrix<f64>, b: DVector<f64>) -> Option<DVector<f64>> {
    a.lu().solve(&b)
}

/// The poles (first and last) of a B-spline of `n` poles and degree `p` on `knots` that the part
/// over `range` hangs on, and those of a span more each way where there are more: the curve
/// they make by themselves is the whole one there, and a cut at either end of the range falls
/// strictly inside it unless that end is the whole curve's own.
fn window(knots: &[f64], p: usize, n: usize, range: (f64, f64)) -> (usize, usize) {
    let (lo, hi) = (knots[p], knots[n]);
    let (a, b) = (range.0.max(lo), range.1.min(hi));
    let mut i0 = find_span(n - 1, p, a, knots) - p;
    while i0 > 0 && knots[i0 + p] >= a {
        i0 -= 1;
    }
    let mut i1 = find_span(n - 1, p, b.max(a), knots);
    while i1 < n - 1 && knots[i1 + 1] <= b {
        i1 += 1;
    }
    (i0, i1)
}

/// A B-spline surface's basis along u at a rule's points on each of a run of its spans
/// ([`NurbsSurface::span_rule`]): integrals along u at many a v cross the same spans at the
/// same points, where [`IsoV::d1_on`] then costs a point its sums alone.
pub struct SpanRule {
    /// The spans' ends, ascending: span `i` runs from `breaks[i]` to `breaks[i + 1]`.
    breaks: Vec<f64>,
    /// Each span's knot span.
    spans: Vec<usize>,
    /// The bases, `n` a span.
    at: Vec<B1>,
    n: usize,
}

impl SpanRule {
    /// The span that runs from `lo` to `hi` exactly, if one does.
    pub fn span(&self, lo: f64, hi: f64) -> Option<usize> {
        let i = self.breaks.binary_search_by(|b| b.total_cmp(&lo)).ok()?;
        (self.breaks.get(i + 1) == Some(&hi)).then_some(i)
    }
}

impl NurbsSurface {
    /// The u basis at the points `m + r·x` (m a span's middle, r half its length, `x` a
    /// rule's points on [−1, 1]) of each span between `breaks` (distinct knots in a row,
    /// ascending). None for a degree the short arrays don't hold, or fewer than two breaks.
    pub fn span_rule(&self, breaks: &[f64], x: &[f64]) -> Option<SpanRule> {
        if self.du > MAXP || breaks.len() < 2 {
            return None;
        }
        let nu = self.cps.len() - 1;
        let mut spans = Vec::with_capacity(breaks.len() - 1);
        let mut at = Vec::with_capacity((breaks.len() - 1) * x.len());
        for w in breaks.windows(2) {
            let (m, r) = ((w[0] + w[1]) * 0.5, (w[1] - w[0]) * 0.5);
            let su = find_span(nu, self.du, m, &self.ku);
            spans.push(su);
            for x in x {
                at.push(basis1(su, m + r * x, self.du, true, &self.ku));
            }
        }
        Some(SpanRule {
            breaks: breaks.to_vec(),
            spans,
            at,
            n: x.len(),
        })
    }
}

/// A B-spline surface's knot cells as polynomials: each cell's Taylor coefficients at its middle
/// (homogeneous), so that many points of one cell (mass properties' inner integrals) cost a few
/// Horner sums each, with no span search or basis ([`NurbsSurface::cells`]).
pub struct Cells {
    du: usize,
    dv: usize,
    /// The distinct knots each way, the ends too: cell (i, j) spans `ub[i]..ub[i + 1]` by
    /// `vb[j]..vb[j + 1]`.
    ub: Vec<f64>,
    vb: Vec<f64>,
    /// Cell (i, j)'s coefficient of (u − um)^a (v − vm)^b at `((i·nv + j)·(du + 1) + a)·(dv + 1) + b`.
    c: Vec<H>,
}

/// A cell's row at one v ([`Cells::row`]): polynomials in u − um, of S and of ∂S/∂v.
pub struct CellRow {
    um: f64,
    lo: f64,
    hi: f64,
    a: [H; MAXP + 1],
    av: [H; MAXP + 1],
    p: usize,
}

impl Cells {
    /// The cell index along v at `v` (as [`find_span`] picks the span: the one starting at or
    /// before it, the last at the end).
    pub fn col(&self, v: f64) -> usize {
        self.vb
            .partition_point(|b| *b <= v)
            .saturating_sub(1)
            .min(self.vb.len() - 2)
    }

    /// The row of cell column `j` at `v` along the u-cell holding `u0..u1` (both in it, but for
    /// rounding at its knots or beyond the surface's ends), or None where they straddle a knot.
    pub fn row(&self, j: usize, v: f64, u0: f64, u1: f64) -> Option<CellRow> {
        let nu = self.ub.len() - 1;
        let (lo, hi) = (u0.min(u1), u0.max(u1));
        let mid = 0.5 * (lo + hi);
        let i = self
            .ub
            .partition_point(|b| *b <= mid)
            .saturating_sub(1)
            .min(nu - 1);
        let (a0, a1) = (self.ub[i], self.ub[i + 1]);
        let slack = 1e-12 * (1.0 + a0.abs().max(a1.abs()));
        if (lo < a0 - slack && i > 0) || (hi > a1 + slack && i + 1 < nu) {
            return None;
        }
        let nv = self.vb.len() - 1;
        let (du, dv) = (self.du, self.dv);
        let t = v - 0.5 * (self.vb[j] + self.vb[j + 1]);
        let base = (i * nv + j) * (du + 1) * (dv + 1);
        let mut a = [H::zeros(); MAXP + 1];
        let mut av = [H::zeros(); MAXP + 1];
        for k in 0..=du {
            let c = &self.c[base + k * (dv + 1)..base + (k + 1) * (dv + 1)];
            let (mut x, mut xv) = (c[dv], H::zeros());
            for b in (0..dv).rev() {
                xv = xv * t + x;
                x = x * t + c[b];
            }
            a[k] = x;
            av[k] = xv;
        }
        Some(CellRow {
            um: 0.5 * (a0 + a1),
            lo: a0,
            hi: a1,
            a,
            av,
            p: du,
        })
    }
}

impl CellRow {
    /// Whether `u0..u1` lies in this row's cell (to rounding).
    pub fn holds(&self, u0: f64, u1: f64) -> bool {
        let slack = 1e-12 * (1.0 + self.lo.abs().max(self.hi.abs()));
        u0.min(u1) >= self.lo - slack && u0.max(u1) <= self.hi + slack
    }

    /// Point and first derivatives (S, Su, Sv) at u.
    #[inline]
    pub fn d1(&self, u: f64) -> (P3, V3, V3) {
        let t = u - self.um;
        let p = self.p;
        let (mut a, mut au, mut av) = (self.a[p], H::zeros(), self.av[p]);
        for k in (0..p).rev() {
            au = au * t + a;
            a = a * t + self.a[k];
            av = av * t + self.av[k];
        }
        let q = a.xyz() / a.w;
        let du = (au.xyz() - q * au.w) / a.w;
        let dv = (av.xyz() - q * av.w) / a.w;
        (P3::from(q), du, dv)
    }
}

impl NurbsSurface {
    /// The surface's knot cells as polynomials ([`Cells`]): None for a degree over the short
    /// arrays', or a net of cells too large to be worth it.
    pub fn cells(&self) -> Option<Cells> {
        let (du, dv) = (self.du, self.dv);
        if du > MAXP || dv > MAXP {
            return None;
        }
        let (ub, vb) = self.breaks();
        if ub.len() < 2 || vb.len() < 2 {
            return None;
        }
        let (nu, nv) = (ub.len() - 1, vb.len() - 1);
        if nu * nv * (du + 1) * (dv + 1) > 1 << 18 {
            return None;
        }
        // Each span's basis derivatives at its middle over k!: the Taylor coefficients.
        let taylor = |b: &[f64], p: usize, k: &[f64], n: usize| -> Vec<(usize, Vec<Vec<f64>>)> {
            b.windows(2)
                .map(|w| {
                    let m = 0.5 * (w[0] + w[1]);
                    let s = find_span(n, p, m, k);
                    let mut d = basis_ders(s, m, p, p, k);
                    let mut f = 1.0;
                    for (i, row) in d.iter_mut().enumerate() {
                        if i > 0 {
                            f /= i as f64;
                        }
                        row.iter_mut().for_each(|x| *x *= f);
                    }
                    (s, d)
                })
                .collect()
        };
        let tu = taylor(&ub, du, &self.ku, self.cps.len() - 1);
        let tv = taylor(&vb, dv, &self.kv, self.cps[0].len() - 1);
        let mut c = vec![H::zeros(); nu * nv * (du + 1) * (dv + 1)];
        let mut net = vec![H::zeros(); (du + 1) * (dv + 1)];
        for (i, (su, bu)) in tu.iter().enumerate() {
            for (j, (sv, bv)) in tv.iter().enumerate() {
                // Along v first: net[x][b] = Σ_y P[x][y] V[b][y].
                for x in 0..=du {
                    let row = &self.cps[su - du + x][sv - dv..=*sv];
                    for b in 0..=dv {
                        net[x * (dv + 1) + b] = row
                            .iter()
                            .zip(&bv[b])
                            .fold(H::zeros(), |acc, (p, w)| acc + p * *w);
                    }
                }
                let base = (i * nv + j) * (du + 1) * (dv + 1);
                for a in 0..=du {
                    for b in 0..=dv {
                        c[base + a * (dv + 1) + b] = (0..=du)
                            .fold(H::zeros(), |acc, x| acc + net[x * (dv + 1) + b] * bu[a][x]);
                    }
                }
            }
        }
        Some(Cells { du, dv, ub, vb, c })
    }
}

/// A B-spline surface along u at one v ([`NurbsSurface::iso_v`]).
pub struct IsoV<'a> {
    s: &'a NurbsSurface,
    v: f64,
    /// The first control row held.
    lo: usize,
    q: Vec<H>,
    qv: Vec<H>,
}

impl IsoV<'_> {
    /// Point and first derivatives (S, Su, Sv) at (u, v): [`NurbsSurface::ders1`]'s to
    /// rounding (the sums taken in the other order); outside the u range it was made for, that.
    pub fn d1(&self, u: f64) -> (P3, V3, V3) {
        let s = self.s;
        let su = find_span(s.cps.len() - 1, s.du, u, &s.ku);
        if su - s.du < self.lo || su >= self.lo + self.q.len() {
            return s.ders1(u, self.v);
        }
        if s.du <= MAXP {
            self.d1_with(su, &basis1(su, u, s.du, true, &s.ku))
        } else if s.du <= WIDEP {
            self.d1_with(su, &basis1_wide(su, u, s.du, true, &s.ku))
        } else {
            self.d1_with(su, &Basis::new(su, u, s.du, 1, &s.ku))
        }
    }

    /// [`Self::d1`] at point `k` of span `span` of `rule`, from the basis it holds there: the
    /// same sums, so the same values to the bit. None where the span is outside the u range
    /// this was made for.
    pub fn d1_on(&self, rule: &SpanRule, span: usize, k: usize) -> Option<(P3, V3, V3)> {
        let su = rule.spans[span];
        if su - self.s.du < self.lo || su >= self.lo + self.q.len() {
            return None;
        }
        Some(self.d1_with(su, &rule.at[span * rule.n + k]))
    }

    fn d1_with(&self, su: usize, bu: &impl BasisAt) -> (P3, V3, V3) {
        let s = self.s;
        let (mut a, mut au, mut av) = (H::zeros(), H::zeros(), H::zeros());
        for r in 0..=s.du {
            let i = su - s.du + r - self.lo;
            a += self.q[i] * bu.at(0, r);
            au += self.q[i] * bu.at(1, r);
            av += self.qv[i] * bu.at(0, r);
        }
        let p = a.xyz() / a.w;
        let du = (au.xyz() - p * au.w) / a.w;
        let dv = (av.xyz() - p * av.w) / a.w;
        (P3::from(p), du, dv)
    }
}

/// The solutions of the cyclic system `A x = b` for each of `rhs`, row k of A holding the
/// entries `rows[k]` at their columns modulo m (a periodic interpolation's: a band that wraps
/// round the corners). The columns are turned so the band lies along the diagonal, the band
/// solved by elimination (O(m·w²)), and the corners put back as a correction of their small
/// rank (Woodbury). None where a pivot vanishes or the answer isn't finite (a dense solve then).
fn cyclic_band_solve(
    m: usize,
    rows: &[Vec<(usize, f64)>],
    rhs: &[Vec<f64>; 3],
) -> Option<[Vec<f64>; 3]> {
    if m < 8 {
        return None;
    }
    // The band's offsets from the diagonal, before turning: its middle is the turn.
    let (mut lo, mut hi) = (isize::MAX, isize::MIN);
    for (k, row) in rows.iter().enumerate() {
        for &(c, v) in row {
            if v != 0.0 {
                let d = c as isize - k as isize;
                lo = lo.min(d);
                hi = hi.max(d);
            }
        }
    }
    if lo > hi {
        return None;
    }
    let shift = (lo + hi).div_euclid(2);
    let (l, u) = ((shift - lo) as usize, (hi - shift) as usize);
    if l + u + 1 >= m / 2 {
        return None;
    }
    let w = l + u + 1;
    // The band (row k, column k − l + i at band[k][i]) and the entries that wrap.
    let mut band = vec![vec![0.0; w]; m];
    let mut wrap: Vec<(usize, usize, f64)> = Vec::new();
    for (k, row) in rows.iter().enumerate() {
        for &(c, v) in row.iter().filter(|e| e.1 != 0.0) {
            let j = c as isize - shift;
            let jm = j.rem_euclid(m as isize) as usize;
            if j >= 0 && (j as usize) < m {
                band[k][(jm + l) - k] += v;
            } else {
                wrap.push((k, jm, v));
            }
        }
    }
    // Banded LU without pivoting (the band's middle is its largest entry: an interpolation's
    // matrix is totally positive).
    for k in 0..m {
        let piv = band[k][l];
        if !(piv.abs() > 1e-300) {
            return None;
        }
        for r in k + 1..(k + l + 1).min(m) {
            // Entry (r, k) is band[r][k + l − r].
            let f = band[r][k + l - r] / piv;
            if f == 0.0 {
                continue;
            }
            band[r][k + l - r] = f;
            for c in k + 1..(k + u + 1).min(m) {
                let v = band[k][c + l - k];
                band[r][c + l - r] -= f * v;
            }
        }
    }
    let solve = |b: &mut [f64]| {
        for r in 0..m {
            let mut s = b[r];
            for k in r.saturating_sub(l)..r {
                s -= band[r][k + l - r] * b[k];
            }
            b[r] = s;
        }
        for r in (0..m).rev() {
            let mut s = b[r];
            for c in r + 1..(r + u + 1).min(m) {
                s -= band[r][c + l - r] * b[c];
            }
            b[r] = s / band[r][l];
        }
    };
    // The wrapped entries: A = B + Σ e_row · a · e_colᵀ = B + U Vᵀ, one column of U per
    // distinct wrapped column.
    let mut cols: Vec<usize> = wrap.iter().map(|w| w.1).collect();
    cols.sort_unstable();
    cols.dedup();
    let r = cols.len();
    let mut z: Vec<Vec<f64>> = cols
        .iter()
        .map(|&c| {
            let mut uc = vec![0.0; m];
            for &(k, j, v) in &wrap {
                if j == c {
                    uc[k] += v;
                }
            }
            solve(&mut uc);
            uc
        })
        .collect();
    // (I + Vᵀ Z), r × r.
    let mut cap = DMatrix::<f64>::identity(r, r);
    for (i, &ci) in cols.iter().enumerate() {
        for (j, zj) in z.iter().enumerate() {
            cap[(i, j)] += zj[ci];
        }
    }
    let lu = cap.lu();
    let mut out: [Vec<f64>; 3] = Default::default();
    for (o, b) in out.iter_mut().zip(rhs) {
        let mut y = b.clone();
        solve(&mut y);
        if r > 0 {
            let vy = DVector::from_iterator(r, cols.iter().map(|&c| y[c]));
            let wv = lu.solve(&vy)?;
            for (j, zj) in z.iter_mut().enumerate() {
                for (yi, zi) in y.iter_mut().zip(zj.iter()) {
                    *yi -= zi * wv[j];
                }
            }
        }
        if !y.iter().all(|x| x.is_finite()) {
            return None;
        }
        // Back to the columns before turning: entry j is control point (j + shift) mod m.
        let mut x = vec![0.0; m];
        for (j, v) in y.into_iter().enumerate() {
            x[(j as isize + shift).rem_euclid(m as isize) as usize] = v;
        }
        *o = x;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A periodic cubic (uniform knots, its first three poles repeated at its end) clamped is the
    /// same curve over the same domain, and its Bézier segments cover the domain alone.
    #[test]
    fn a_periodic_curve_clamped_is_the_same_curve() {
        let ring: Vec<P3> = (0..12)
            .map(|i| {
                let a = i as f64 * std::f64::consts::TAU / 12.0;
                let r = if i % 2 == 0 { 3.0 } else { 2.0 };
                P3::new(r * a.cos(), r * a.sin(), 0.0)
            })
            .collect();
        let cps: Vec<H> = ring.iter().chain(&ring[..3]).map(|p| hom(p, 1.0)).collect();
        let knots: Vec<f64> = (0..cps.len() + 4).map(|i| i as f64).collect();
        let c = NurbsCurve::new(3, knots, cps).unwrap();
        assert!(!c.is_clamped());
        let k = c.clamped();
        assert!(k.is_clamped());
        assert_eq!(k.range(), c.range());
        let (lo, hi) = c.range();
        for i in 0..=100 {
            let u = lo + (hi - lo) * i as f64 / 100.0;
            assert!((k.point(u) - c.point(u)).norm() < 1e-12, "at {u}");
        }
        let segs = c.bezier_segments();
        assert_eq!(segs.len(), 12);
        assert_eq!((segs[0].0, segs[11].1), (lo, hi));
    }

    /// A helix's cubic through 400 of its points keeps within 1e-7 of them with most of its
    /// knots removed, its ends where they were.
    #[test]
    fn knots_removed_to_a_tolerance() {
        let at = |t: f64| P3::new(10.0 * (3.0 * t).cos(), 10.0 * (3.0 * t).sin(), 4.0 * t);
        let ts: Vec<f64> = (0..400).map(|i| i as f64 / 399.0).collect();
        let pts: Vec<P3> = ts.iter().map(|&t| at(t)).collect();
        let c = NurbsCurve::interpolate(&pts, &ts, 3, None, None);
        let sites: Vec<(f64, P3)> = ts.iter().copied().zip(pts.iter().copied()).collect();
        let light = c.without_knots(1e-7, &sites);
        assert!(
            light.cps.len() < c.cps.len() / 3,
            "{} poles of {}",
            light.cps.len(),
            c.cps.len()
        );
        assert_eq!(light.knots.len(), light.cps.len() + 4);
        for (t, q) in &sites {
            assert!((light.point(*t) - q).norm() <= 1e-7);
        }
        assert!((light.point(0.0) - pts[0]).norm() < 1e-12);
        assert!((light.point(1.0) - pts[399]).norm() < 1e-12);
        // Between the sites too: the curve it was, nearly.
        for i in 0..2000 {
            let t = i as f64 / 1999.0;
            assert!((light.point(t) - c.point(t)).norm() < 1e-6);
        }
    }

    /// A curve split in one pass has the poles and knots splitting it by inserting the knot
    /// again and again gives, to the bit: a cubic and a quintic, rational too, at places
    /// across their spans.
    #[test]
    fn a_split_in_one_pass_is_the_split_by_insertion() {
        let by_insertion = |c: &NurbsCurve, u: f64| {
            let p = c.degree;
            let mut x = c.clone();
            for _ in 0..p + 1 {
                x = x.insert_knot(u);
            }
            let idx = x.knots.iter().position(|k| *k == u).unwrap();
            (
                (x.knots[..idx + p + 1].to_vec(), x.cps[..idx].to_vec()),
                (x.knots[idx..].to_vec(), x.cps[idx..].to_vec()),
            )
        };
        for (p, n) in [(3usize, 9usize), (5, 12), (2, 4)] {
            let mut knots = vec![0.0; p + 1];
            knots.extend((1..n - p).map(|i| i as f64 * 0.37));
            knots.extend(vec![(n - p) as f64 * 0.37; p + 1]);
            let cps: Vec<H> = (0..n)
                .map(|i| {
                    let t = i as f64;
                    let w = 1.0 + 0.3 * (t * 1.7).sin();
                    H::new(w * t.cos() * 3.0, w * (t * 0.7).sin() * 2.0, w * t * 0.1, w)
                })
                .collect();
            let c = NurbsCurve {
                degree: p,
                knots,
                cps,
            };
            let (a, b) = c.range();
            for i in 1..40 {
                let u = a + (b - a) * (i as f64 + 0.123) / 40.0;
                if c.knots.iter().any(|k| (*k - u).abs() < 1e-14) {
                    continue;
                }
                let (l, r) = c.split(u).unwrap();
                let (wl, wr) = by_insertion(&c, u);
                assert_eq!((l.knots, l.cps), wl, "degree {p} at {u}");
                assert_eq!((r.knots, r.cps), wr, "degree {p} at {u}");
            }
        }
    }

    /// A patch cut from the poles it hangs on is the patch cut from every row and column whole,
    /// to the bit: ranges inside spans, on knots (single and double) and at the surface's ends.
    #[test]
    fn a_patch_cut_from_its_own_poles_is_the_one_cut_whole() {
        let knots = |inner: &[f64], p: usize, end: f64| -> Vec<f64> {
            vec![0.0; p + 1]
                .into_iter()
                .chain(inner.iter().copied())
                .chain(vec![end; p + 1])
                .collect()
        };
        let (du, dv) = (3, 5);
        let ku = knots(&[0.5, 1.1, 1.1, 1.9, 2.6, 3.3, 4.0, 4.4], du, 5.0);
        let kv = knots(&[0.3, 0.9, 1.4, 2.2, 2.2, 2.9, 3.1], dv, 4.0);
        let (nu, nv) = (ku.len() - du - 1, kv.len() - dv - 1);
        let cps: Vec<Vec<H>> = (0..nu)
            .map(|i| {
                (0..nv)
                    .map(|j| {
                        let (x, y) = (i as f64, j as f64);
                        let w = 1.0 + 0.2 * ((x * 1.3 + y * 0.7).sin()).abs();
                        H::new(x * w, y * w, (x * 0.8).sin() * (y * 0.6).cos() * w, w)
                    })
                    .collect()
            })
            .collect();
        let s = NurbsSurface {
            screw: None,
            du,
            dv,
            ku,
            kv,
            cps,
        };
        // Every row cut whole in v, then every column whole in u.
        let whole = |u: (f64, f64), v: (f64, f64)| {
            let mut kv = Vec::new();
            let rows: Vec<Vec<H>> = s
                .cps
                .iter()
                .map(|r| {
                    let c = NurbsCurve {
                        degree: s.dv,
                        knots: s.kv.clone(),
                        cps: r.clone(),
                    }
                    .restricted(v.0, v.1);
                    kv = c.knots;
                    c.cps
                })
                .collect();
            let mut ku = Vec::new();
            let cols: Vec<Vec<H>> = (0..rows[0].len())
                .map(|j| {
                    let c = NurbsCurve {
                        degree: s.du,
                        knots: s.ku.clone(),
                        cps: rows.iter().map(|r| r[j]).collect(),
                    }
                    .restricted(u.0, u.1);
                    ku = c.knots;
                    c.cps
                })
                .collect();
            let cps: Vec<Vec<H>> = (0..cols[0].len())
                .map(|i| cols.iter().map(|c| c[i]).collect())
                .collect();
            (ku, kv, cps)
        };
        let us = [
            (0.0, 5.0),
            (0.7, 0.9),
            (0.5, 1.1),
            (1.1, 1.9),
            (0.2, 4.7),
            (2.6, 5.0),
            (0.0, 0.5),
            (3.0, 3.1),
            (-1.0, 2.0),
        ];
        let vs = [
            (0.0, 4.0),
            (1.0, 1.2),
            (0.9, 2.2),
            (2.2, 2.9),
            (0.1, 3.9),
            (3.1, 4.0),
            (0.0, 0.3),
            (2.0, 6.0),
        ];
        for &u in &us {
            for &v in &vs {
                let (ku, kv, cps) = whole(u, v);
                let cut = s.restricted(u, v);
                assert_eq!(cut.ku, ku, "u {u:?} v {v:?}");
                assert_eq!(cut.kv, kv, "u {u:?} v {v:?}");
                assert_eq!(cut.cps, cps, "u {u:?} v {v:?}");
                assert_eq!(s.sub_net(u, v), cps);
            }
        }
    }

    /// Each span's Bézier segment from one pass (A5.6) is the span split off the curve: a
    /// rational quartic of interior knots single and double, its ends and control points.
    #[test]
    fn bezier_segments_are_the_spans_split_off() {
        let knots = vec![0.0; 5]
            .into_iter()
            .chain([0.7, 1.3, 1.3, 2.0, 2.4])
            .chain(vec![3.0; 5])
            .collect::<Vec<_>>();
        let n = knots.len() - 5;
        let cps: Vec<H> = (0..n)
            .map(|i| {
                let t = i as f64;
                let w = 1.0 + 0.3 * (t * 1.7).sin().abs();
                H::new((t * 0.9).cos() * w, (t * 1.3).sin() * w, t * 0.4 * w, w)
            })
            .collect();
        let c = NurbsCurve::new(4, knots, cps).unwrap();
        let segs = c.bezier_segments();
        assert_eq!(segs.len(), 5);
        for (a, b, q) in &segs {
            let piece = c.restricted(*a, *b);
            assert_eq!(q.len(), 5);
            for (x, y) in q.iter().zip(&piece.cps) {
                assert!((dehom(x) - dehom(y)).norm() < 1e-12 && (x.w - y.w).abs() < 1e-12);
            }
            let bez = NurbsCurve::new(4, [vec![*a; 5], vec![*b; 5]].concat(), q.clone()).unwrap();
            let m = 0.37 * a + 0.63 * b;
            assert!((bez.point(m) - c.point(m)).norm() < 1e-12);
        }
    }

    /// An unclamped curve (a periodic cubic's uniform knots, as a closed spline outline has)
    /// splits into the Bézier segments of its range, each the curve there.
    #[test]
    fn bezier_segments_of_an_unclamped_curve() {
        let knots: Vec<f64> = (0..18).map(f64::from).collect();
        let cps: Vec<H> = (0..14)
            .map(|i| {
                let t = i as f64 * std::f64::consts::TAU / 11.0;
                hom(&P3::new(3.0 * t.cos(), 4.0 * t.sin(), 0.0), 1.0)
            })
            .collect();
        let c = NurbsCurve::new(3, knots, cps).unwrap();
        let (lo, hi) = c.range();
        assert!(!c.is_clamped());
        let clamped = c.clamped();
        assert_eq!(clamped.range(), (lo, hi));
        let segs = c.bezier_segments();
        assert_eq!(segs.len(), 11);
        assert_eq!((segs[0].0, segs[10].1), (lo, hi));
        for (a, b, q) in &segs {
            let bez = NurbsCurve::new(3, [vec![*a; 4], vec![*b; 4]].concat(), q.clone()).unwrap();
            for s in [0.0, 0.37, 1.0] {
                let t = a + (b - a) * s;
                assert!((bez.point(t) - c.point(t)).norm() < 1e-12);
                assert!((clamped.point(t) - c.point(t)).norm() < 1e-12);
            }
        }
    }

    /// A curve whose last knots differ in their last digit (as a file's may) has the segments
    /// of the curve that ends on one knot there, and no span between the two.
    #[test]
    fn bezier_segments_take_knots_a_rounding_apart_as_one() {
        let end = 3.0f64;
        let near = f64::from_bits(end.to_bits() - 1);
        let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 2.0, near, end, end, end];
        let cps: Vec<H> = (0..6)
            .map(|i| {
                hom(
                    &P3::new(i as f64, (i as f64 * 1.1).sin(), 0.3 * i as f64),
                    1.0,
                )
            })
            .collect();
        let c = NurbsCurve::new(3, knots, cps).unwrap();
        let segs = c.bezier_segments();
        assert_eq!(segs.len(), 3);
        for (a, b, q) in &segs {
            let bez = NurbsCurve::new(3, [vec![*a; 4], vec![*b; 4]].concat(), q.clone()).unwrap();
            for s in [0.0, 0.37, 1.0] {
                let t = (a + (b - a) * s).min(near);
                assert!((bez.point(t) - c.point(t)).norm() < 1e-12);
            }
        }
    }

    /// [`NurbsSurface::grid`] gives each point [`NurbsSurface::point`] does, to the bit: a
    /// rational surface of low degree, one past `MAXP` and one past `WIDEP`.
    #[test]
    fn grid_points_as_one_by_one() {
        for (du, dv, nu, nv) in [(3, 2, 7, 5), (MAXP + 2, 3, 12, 6), (WIDEP + 1, 2, 30, 4)] {
            let cps: Vec<Vec<H>> = (0..nu)
                .map(|i| {
                    (0..nv)
                        .map(|j| {
                            let w = 1.0 + 0.3 * ((i * 7 + j * 3) % 5) as f64;
                            let (x, y) = (i as f64 * 1.3, j as f64 * 0.7);
                            let z = (x * 0.9).sin() + (y * 1.7).cos();
                            H::new(x * w, y * w, z * w, w)
                        })
                        .collect()
                })
                .collect();
            let knots = |n: usize, p: usize| -> Vec<f64> {
                let inner = n - p - 1;
                let mut k = vec![0.0; p + 1];
                k.extend(
                    (1..=inner).map(|i| i as f64 / (inner + 1) as f64 + 0.01 * (i % 3) as f64),
                );
                k.extend(vec![1.0; p + 1]);
                k
            };
            let s = NurbsSurface {
                screw: None,
                du,
                dv,
                ku: knots(nu, du),
                kv: knots(nv, dv),
                cps,
            };
            let us: Vec<f64> = (0..=13).map(|i| i as f64 / 13.0).collect();
            let vs: Vec<f64> = (0..=9).map(|j| (j as f64 / 9.0).powi(2)).collect();
            let g = s.grid(&us, &vs);
            let mut k = 0;
            for &u in &us {
                for &v in &vs {
                    let p = s.point(u, v);
                    assert_eq!(g[k].coords.map(f64::to_bits), p.coords.map(f64::to_bits));
                    k += 1;
                }
            }
        }
    }

    /// The allocation-free evaluators (`Basis`, `ders_upto`, `hders_fixed`) give the values of
    /// A2.3/A4.4 computed with [`basis_ders`]'s vectors, to the bit, for rational surfaces and a
    /// curve of low degree, of degrees above `MAXP` (the wide arrays) and above `WIDEP` (the
    /// vector path).
    #[test]
    fn fixed_evaluators_match_the_allocating_ones() {
        fn reference(s: &NurbsSurface, u: f64, v: f64) -> [V3; 6] {
            let su = find_span(s.cps.len() - 1, s.du, u, &s.ku);
            let sv = find_span(s.cps[0].len() - 1, s.dv, v, &s.kv);
            let bu = basis_ders(su, u, s.du, 2, &s.ku);
            let bv = basis_ders(sv, v, s.dv, 2, &s.kv);
            let mut a = [[H::zeros(); 3]; 3];
            for k in 0..=2usize.min(s.du) {
                let mut temp = vec![H::zeros(); s.dv + 1];
                for (j, t) in temp.iter_mut().enumerate() {
                    for r in 0..=s.du {
                        *t += s.cps[su - s.du + r][sv - s.dv + j] * bu[k][r];
                    }
                }
                for l in 0..=(2 - k).min(s.dv) {
                    for (j, t) in temp.iter().enumerate() {
                        a[k][l] += t * bv[l][j];
                    }
                }
            }
            let mut d = [[V3::zeros(); 3]; 3];
            for k in 0..=2 {
                for l in 0..=(2 - k) {
                    let mut x = a[k][l].xyz();
                    for j in 1..=l {
                        x -= d[k][l - j] * (binom(l, j) * a[0][j].w);
                    }
                    for i in 1..=k {
                        x -= d[k - i][l] * (binom(k, i) * a[i][0].w);
                        let mut x2 = V3::zeros();
                        for j in 1..=l {
                            x2 += d[k - i][l - j] * (binom(l, j) * a[i][j].w);
                        }
                        x -= x2 * binom(k, i);
                    }
                    d[k][l] = x / a[0][0].w;
                }
            }
            [d[0][0], d[1][0], d[0][1], d[2][0], d[1][1], d[0][2]]
        }
        let clamped = |p: usize, inner: &[f64]| {
            let mut k = vec![0.0; p + 1];
            k.extend_from_slice(inner);
            k.extend(vec![1.0; p + 1]);
            k
        };
        // (Degrees up to `MAXP`, up to `WIDEP`, and above: the three evaluators' paths.)
        for (du, dv) in [(2, 3), (3, 1), (13, 2), (2, 12), (17, 9)] {
            let (nu, nv) = (du + 4, dv + 3);
            let cps: Vec<Vec<H>> = (0..nu)
                .map(|i| {
                    (0..nv)
                        .map(|j| {
                            let w = 1.0 + 0.3 * ((i * 7 + j * 3) % 5) as f64;
                            hom(&P3::new(i as f64, j as f64, ((i * j) as f64).sin()), w)
                        })
                        .collect()
                })
                .collect();
            let s = NurbsSurface {
                screw: None,
                du,
                dv,
                ku: clamped(du, &[0.2, 0.55, 0.7]),
                kv: clamped(dv, &[0.4, 0.6]),
                cps,
            };
            for (u, v) in [
                (0.0, 0.0),
                (0.13, 0.77),
                (0.55, 0.4),
                (0.91, 0.05),
                (1.0, 1.0),
            ] {
                let r = reference(&s, u, v);
                assert_eq!(s.ders2(u, v), r);
                assert_eq!(s.ders1(u, v), (P3::from(r[0]), r[1], r[2]));
                assert_eq!(s.point(u, v), P3::from(r[0]));
                // Along an iso-curve: the same to rounding, also past the range it was made for.
                let iso = s.iso_v(v, 0.1, 0.6);
                for uu in [0.1, 0.35, 0.6, 0.95] {
                    let (p, du, dv) = iso.d1(uu);
                    let (q, qu, qv) = s.ders1(uu, v);
                    let tol = |a: &V3, b: &V3| (a - b).norm() <= 1e-12 * (1.0 + b.norm());
                    assert!(
                        tol(&p.coords, &q.coords) && tol(&du, &qu) && tol(&dv, &qv),
                        "{du} vs {qu}"
                    );
                }
            }
            let c = NurbsCurve {
                degree: du,
                knots: clamped(du, &[0.2, 0.55, 0.7]),
                cps: s.cps.iter().map(|row| row[1]).collect(),
            };
            for t in [0.0, 0.3, 0.55, 0.99, 1.0] {
                // A3.2 with the vectors, then A4.2.
                let span = find_span(c.cps.len() - 1, c.degree, t, &c.knots);
                let nd = basis_ders(span, t, c.degree, 2, &c.knots);
                let mut h = [H::zeros(); 3];
                for (k, hk) in h.iter_mut().enumerate().take(2.min(c.degree) + 1) {
                    for j in 0..=c.degree {
                        *hk += c.cps[span - c.degree + j] * nd[k][j];
                    }
                }
                let c0 = h[0].xyz() / h[0].w;
                let c1 = (h[1].xyz() - c0 * (binom(1, 1) * h[1].w)) / h[0].w;
                let c2 = (h[2].xyz() - c1 * (binom(2, 1) * h[1].w) - c0 * (binom(2, 2) * h[2].w))
                    / h[0].w;
                assert_eq!(c.ders2(t), (P3::from(c0), c1, c2));
                assert_eq!(c.ders(t, 2), vec![c0, c1, c2]);
                assert_eq!(c.point(t), dehom(&h[0]));
            }
        }
    }

    #[test]
    fn split_halves_are_valid_curves() {
        let c = NurbsCurve::interpolate(
            &[
                P3::new(0.0, 0.0, 0.0),
                P3::new(1.0, 2.0, 0.0),
                P3::new(3.0, 1.0, 1.0),
                P3::new(4.0, 3.0, 0.0),
                P3::new(6.0, 0.0, 2.0),
            ],
            &[0.0, 0.2, 0.5, 0.7, 1.0],
            3,
            None,
            None,
        );
        for u in [0.3, 0.5] {
            let (l, r) = c.split(u).unwrap();
            for h in [&l, &r] {
                assert_eq!(h.knots.len(), h.cps.len() + h.degree + 1);
            }
            assert_eq!((l.range(), r.range()), ((0.0, u), (u, 1.0)));
            for i in 0..=20 {
                let t = u * i as f64 / 20.0;
                assert!((l.point(t) - c.point(t)).norm() < 1e-12);
                let t = u + (1.0 - u) * i as f64 / 20.0;
                assert!((r.point(t) - c.point(t)).norm() < 1e-12);
            }
        }
    }

    #[test]
    fn elevation_keeps_the_curve() {
        let c = NurbsCurve::interpolate(
            &[
                P3::new(0.0, 0.0, 0.0),
                P3::new(1.0, 2.0, 0.0),
                P3::new(3.0, 1.0, 1.0),
                P3::new(4.0, 3.0, 0.0),
                P3::new(6.0, 0.0, 2.0),
            ],
            &[0.0, 0.2, 0.5, 0.7, 1.0],
            2,
            None,
            None,
        );
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let arc = NurbsCurve::bezier(
            &[
                P3::new(1.0, 0.0, 0.0),
                P3::new(1.0, 1.0, 0.0),
                P3::new(0.0, 1.0, 0.0),
            ],
            &[1.0, w, 1.0],
        );
        for c in [c, arc] {
            let e = c.elevated();
            assert_eq!(e.degree, c.degree + 1);
            assert_eq!(e.knots.len(), e.cps.len() + e.degree + 1);
            for i in 0..=40 {
                let u = i as f64 / 40.0;
                assert!((e.point(u) - c.point(u)).norm() < 1e-12, "{u}");
            }
        }
    }

    /// Many points (the cyclic band solve, not the dense one), unevenly spaced and of odd
    /// degrees (an even one has no curve through its knots): the curve passes through each and
    /// closes.
    #[test]
    fn periodic_interpolation_of_many_points_passes_through_them() {
        for p in [1usize, 3, 5] {
            let m = 300;
            let mut params = vec![0.0];
            for k in 0..m {
                params.push(params[k] + 1.0 + 0.7 * ((k * 7919 % 13) as f64 / 13.0));
            }
            let pts: Vec<P3> = (0..m)
                .map(|k| {
                    let a = std::f64::consts::TAU * params[k] / params[m];
                    P3::new(
                        a.cos() * (3.0 + (5.0 * a).sin()),
                        a.sin() * 2.0,
                        (3.0 * a).cos(),
                    )
                })
                .collect();
            let c = NurbsCurve::interpolate_periodic(&pts, &params, p).unwrap();
            for k in 0..m {
                assert!(
                    (c.point(params[k]) - pts[k]).norm() < 1e-9,
                    "degree {p} point {k}"
                );
            }
            assert!(
                (c.point(params[m]) - pts[0]).norm() < 1e-9,
                "degree {p} closes"
            );
        }
    }

    #[test]
    fn periodic_interpolation_closes_smoothly() {
        let pts = [
            P3::new(1.0, 0.0, 0.0),
            P3::new(0.0, 2.0, 0.5),
            P3::new(-1.5, 0.0, 0.0),
            P3::new(0.0, -1.0, -0.5),
        ];
        let params = [0.0, 0.2, 0.55, 0.8, 1.0];
        let c = NurbsCurve::interpolate_periodic(&pts, &params, 3).unwrap();
        assert_eq!(c.range(), (0.0, 1.0));
        for (q, u) in pts.iter().zip(params) {
            assert!((c.point(u) - q).norm() < 1e-9, "{u}");
        }
        assert!((c.point(1.0) - pts[0]).norm() < 1e-9);
        let (d0, d1) = (c.ders(0.0, 2), c.ders(1.0, 2));
        assert!(
            (d0[1] - d1[1]).norm() < 1e-8 && (d0[2] - d1[2]).norm() < 1e-7,
            "{d0:?} {d1:?}"
        );
    }

    #[test]
    fn quarter_circle_is_exact() {
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let c = NurbsCurve::bezier(
            &[
                P3::new(1.0, 0.0, 0.0),
                P3::new(1.0, 1.0, 0.0),
                P3::new(0.0, 1.0, 0.0),
            ],
            &[1.0, w, 1.0],
        );
        for i in 0..=10 {
            let p = c.point(i as f64 / 10.0);
            assert!((p.coords.norm() - 1.0).abs() < 1e-14);
        }
        let d = c.ders(0.0, 2);
        assert!(d[1].x.abs() < 1e-14 && d[1].y > 0.0);
    }

    #[test]
    fn interpolation_passes_through_points() {
        let pts: Vec<P3> = (0..7)
            .map(|i| P3::new(i as f64, (i as f64).sin(), 0.0))
            .collect();
        let t = NurbsCurve::chord_params(&pts);
        let c = NurbsCurve::interpolate(&pts, &t, 3, None, None);
        for (p, u) in pts.iter().zip(&t) {
            assert!((c.point(*u) - p).norm() < 1e-12);
        }
        let c = NurbsCurve::interpolate(&pts, &t, 3, Some(V3::x()), Some(V3::y()));
        for (p, u) in pts.iter().zip(&t) {
            assert!((c.point(*u) - p).norm() < 1e-12);
        }
        assert!((c.ders(0.0, 1)[1] - V3::x()).norm() < 1e-10);
    }

    #[test]
    fn a_sub_net_holds_its_patch() {
        let pts: Vec<Vec<P3>> = (0..5)
            .map(|i| {
                (0..4)
                    .map(|j| P3::new(i as f64, j as f64, ((i * 7 + j * 3) % 5) as f64))
                    .collect()
            })
            .collect();
        let cps: Vec<Vec<H>> = pts
            .iter()
            .map(|r| r.iter().map(|p| H::new(p.x, p.y, p.z, 1.0)).collect())
            .collect();
        let s = NurbsSurface {
            screw: None,
            du: 3,
            dv: 2,
            ku: vec![0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0],
            kv: vec![0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0],
            cps,
        };
        let (u, v) = ((0.2, 0.7), (0.1, 0.55));
        let net = s.sub_net(u, v);
        let mut lo = V3::repeat(f64::MAX);
        let mut hi = V3::repeat(f64::MIN);
        for h in net.iter().flatten() {
            let p = V3::new(h.x / h.w, h.y / h.w, h.z / h.w);
            lo = lo.inf(&p);
            hi = hi.sup(&p);
        }
        let whole: f64 = (0..5)
            .map(|i| pts[i].iter().map(|p| p.z).fold(f64::MIN, f64::max))
            .fold(f64::MIN, f64::max);
        for i in 0..=20 {
            for j in 0..=20 {
                let q = s.ders2(
                    u.0 + (u.1 - u.0) * i as f64 / 20.0,
                    v.0 + (v.1 - v.0) * j as f64 / 20.0,
                )[0];
                assert!(
                    q.x >= lo.x - 1e-12
                        && q.x <= hi.x + 1e-12
                        && q.y >= lo.y - 1e-12
                        && q.y <= hi.y + 1e-12
                        && q.z >= lo.z - 1e-12
                        && q.z <= hi.z + 1e-12
                );
            }
        }
        // Tighter than the whole net.
        assert!((hi.x - lo.x) < 4.0 && (hi.y - lo.y) < 3.0 && hi.z <= whole);
    }

    #[test]
    fn restarting_a_closed_curve_keeps_its_points() {
        // A closed rational quadratic: the unit circle as four quarter arcs.
        let r = std::f64::consts::FRAC_1_SQRT_2;
        let pts = [
            (1.0, 0.0, 1.0),
            (1.0, 1.0, r),
            (0.0, 1.0, 1.0),
            (-1.0, 1.0, r),
            (-1.0, 0.0, 1.0),
            (-1.0, -1.0, r),
            (0.0, -1.0, 1.0),
            (1.0, -1.0, r),
            (1.0, 0.0, 1.0),
        ];
        let c = NurbsCurve {
            degree: 2,
            knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 4.0],
            cps: pts
                .iter()
                .map(|&(x, y, w)| H::new(x * w, y * w, 0.0, w))
                .collect(),
        };
        let d = c.restarted(1.3).unwrap();
        assert_eq!(d.knots.len(), d.cps.len() + d.degree + 1);
        assert_eq!(d.range(), (1.3, 5.3));
        assert!((d.point(1.3) - c.point(1.3)).norm() < 1e-12);
        for i in 0..=40 {
            let t = 1.3 + 4.0 * i as f64 / 40.0;
            let q = d.point(t);
            assert!((q.coords.norm() - 1.0).abs() < 1e-12);
            let want = if t <= 4.0 {
                c.point(t)
            } else {
                c.point(t - 4.0)
            };
            assert!((q - want).norm() < 1e-12, "{t}");
        }
    }

    #[test]
    fn split_keeps_shape() {
        let c = NurbsCurve::bezier(
            &[
                P3::new(0.0, 0.0, 0.0),
                P3::new(0.0, 10.0, 0.0),
                P3::new(20.0, 10.0, 0.0),
                P3::new(20.0, 0.0, 0.0),
            ],
            &[1.0; 4],
        );
        let (a, b) = c.split(0.3).unwrap();
        assert!((a.point(0.15) - c.point(0.15)).norm() < 1e-12);
        assert!((b.point(0.8) - c.point(0.8)).norm() < 1e-12);
    }

    #[test]
    fn bilinear_surface_derivatives() {
        let s = NurbsSurface {
            screw: None,
            du: 1,
            dv: 1,
            ku: vec![0.0, 0.0, 1.0, 1.0],
            kv: vec![0.0, 0.0, 1.0, 1.0],
            cps: vec![
                vec![
                    hom(&P3::new(0.0, 0.0, 0.0), 1.0),
                    hom(&P3::new(0.0, 1.0, 0.0), 1.0),
                ],
                vec![
                    hom(&P3::new(1.0, 0.0, 0.0), 1.0),
                    hom(&P3::new(1.0, 1.0, 1.0), 1.0),
                ],
            ],
        };
        let d = s.ders2(0.5, 0.5);
        assert!((d[0] - V3::new(0.5, 0.5, 0.25)).norm() < 1e-14);
        assert!((d[1] - V3::new(1.0, 0.0, 0.5)).norm() < 1e-14);
        assert!((d[4] - V3::new(0.0, 0.0, 1.0)).norm() < 1e-14);
    }

    /// Malformed knots, degrees, weights and coordinates are errors from the checked
    /// constructors (regression: `range` indexed `knots[cps.len()]` unchecked, and `bezier`
    /// underflowed on no poles).
    #[test]
    fn checked_constructors_refuse_malformed_splines() {
        let cps = |n: usize| {
            (0..n)
                .map(|i| H::new(i as f64, 0.0, 0.0, 1.0))
                .collect::<Vec<_>>()
        };
        assert!(NurbsCurve::new(2, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], cps(3)).is_ok());
        // OCCT blend complex_e7: as many knots as poles.
        assert!(NurbsCurve::new(2, vec![0.0, 0.0, 1.0, 1.0], cps(4)).is_err());
        assert!(NurbsCurve::new(0, vec![0.0, 1.0], cps(1)).is_err());
        assert!(NurbsCurve::new(3, vec![0.0; 7], cps(3)).is_err());
        assert!(NurbsCurve::new(1, vec![0.0, 0.0, 1.0, 0.5, 1.0], cps(3)).is_err());
        assert!(NurbsCurve::new(1, vec![0.0, 0.0, 0.0, 0.0], cps(2)).is_err());
        assert!(NurbsCurve::new(1, vec![0.0, f64::NAN, 1.0, 1.0], cps(2)).is_err());
        let mut w = cps(2);
        w[1].w = 0.0;
        assert!(NurbsCurve::new(1, vec![0.0, 0.0, 1.0, 1.0], w.clone()).is_err());
        w[1] = H::new(f64::INFINITY, 0.0, 0.0, 1.0);
        assert!(NurbsCurve::new(1, vec![0.0, 0.0, 1.0, 1.0], w).is_err());
        assert!(NurbsCurve::try_bezier(&[], &[]).is_err());
        assert!(NurbsCurve::try_bezier(&[P3::origin()], &[1.0]).is_err());
        assert!(NurbsCurve::try_bezier(&[P3::origin(), P3::new(1.0, 0.0, 0.0)], &[1.0]).is_err());
        assert!(
            NurbsCurve::try_bezier(&[P3::origin(), P3::new(1.0, 0.0, 0.0)], &[1.0, -1.0]).is_err()
        );
        assert_eq!(
            NurbsCurve::try_bezier(&[P3::origin(), P3::new(1.0, 0.0, 0.0)], &[1.0, 1.0])
                .map(|c| c.range()),
            Ok((0.0, 1.0))
        );
        let k = vec![0.0, 0.0, 1.0, 1.0];
        assert!(NurbsSurface::new(1, 1, k.clone(), k.clone(), vec![cps(2), cps(2)]).is_ok());
        assert!(NurbsSurface::new(1, 1, k.clone(), k.clone(), vec![cps(2), cps(3)]).is_err());
        assert!(NurbsSurface::new(1, 1, k.clone(), k.clone(), vec![]).is_err());
        assert!(NurbsSurface::new(0, 0, vec![], vec![], vec![vec![]]).is_err());
        assert!(NurbsSurface::new(1, 2, k.clone(), k, vec![cps(2), cps(2)]).is_err());
    }
}
