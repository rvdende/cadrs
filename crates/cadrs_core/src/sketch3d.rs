//! The 3D sketch (SolidWorks' 3D sketch): lines, arcs, circles and splines in model space, with
//! fixed points (no 3D constraint solver: dimensions and relations can come later). Like a Helix
//! it is a curve feature: shown in the Part Studio and usable as a sweep path
//! ([`crate::advanced::PathRef::Curve`]) or wherever a curve feature's curves are taken.
//!
//! Its curves are exact rational B-splines ([`Sketch3dCurve::pieces`]): a line of degree 1, an
//! arc or circle as rational quadratic pieces of at most a quarter turn, a spline through points
//! the natural C2 cubic spline by chord length, and a B-spline as given (an import's).

use serde::{Deserialize, Serialize};

use cadrs_kernel::Bspline3;
use nalgebra::{Point3, Vector3};

/// One curve of a 3D sketch (model space, mm).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Sketch3dCurve {
    /// The segment from `start` to `end`.
    Line { start: [f64; 3], end: [f64; 3] },
    /// The circular arc from `start` through `mid` to `end`.
    Arc {
        start: [f64; 3],
        mid: [f64; 3],
        end: [f64; 3],
    },
    /// The full circle about `center` square to `normal`.
    Circle {
        center: [f64; 3],
        normal: [f64; 3],
        radius: f64,
    },
    /// The natural cubic spline through `points` (C2, by chord length).
    Spline { points: Vec<[f64; 3]> },
    /// A (rational) B-spline as it is (from an imported file).
    Bspline(Bspline3),
}

impl Sketch3dCurve {
    /// Why the curve can't be made, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        let fin = |p: &[f64; 3]| p.iter().all(|x| x.is_finite());
        match self {
            Sketch3dCurve::Line { start, end } => {
                (!fin(start) || !fin(end) || dist(start, end) < 1e-9)
                    .then_some("A 3D sketch line needs two different points")
            }
            Sketch3dCurve::Arc { start, mid, end } => arc_frame(start, mid, end)
                .is_none()
                .then_some("A 3D sketch arc needs three points not in a line"),
            Sketch3dCurve::Circle {
                center,
                normal,
                radius,
            } => {
                (!fin(center) || !(radius.is_finite() && *radius > 0.0) || v(normal).norm() < 1e-12)
                    .then_some("A 3D sketch circle needs a centre, a normal and a radius")
            }
            Sketch3dCurve::Spline { points } => (points.len() < 2
                || points.iter().any(|p| !fin(p))
                || points.windows(2).any(|w| dist(&w[0], &w[1]) < 1e-9))
            .then_some("A 3D sketch spline needs two or more different points"),
            Sketch3dCurve::Bspline(b) => (b.poles.len() < 2
                || b.knots.len() != b.poles.len() + b.degree + 1
                || !(b.weights.is_empty() || b.weights.len() == b.poles.len()))
            .then_some("A 3D sketch B-spline's knots, poles and weights don't agree"),
        }
    }

    /// The curve as exact rational B-spline pieces, in order.
    pub fn pieces(&self) -> Vec<Bspline3> {
        match self {
            Sketch3dCurve::Line { start, end } => vec![Bspline3 {
                degree: 1,
                knots: vec![0.0, 0.0, 1.0, 1.0],
                poles: vec![Point3::from(*start), Point3::from(*end)],
                weights: Vec::new(),
            }],
            Sketch3dCurve::Arc { start, mid, end } => match arc_frame(start, mid, end) {
                Some((c, x, y, r, sweep)) => conic_pieces(c, x, y, r, sweep),
                None => Vec::new(),
            },
            Sketch3dCurve::Circle {
                center,
                normal,
                radius,
            } => {
                let n = v(normal).normalize();
                let x = any_perp(&n);
                let y = n.cross(&x);
                conic_pieces(v(center), x, y, *radius, std::f64::consts::TAU)
            }
            Sketch3dCurve::Spline { points } => natural_spline(points),
            Sketch3dCurve::Bspline(b) => vec![b.clone()],
        }
    }

    /// Its points as the dialog lists them.
    pub fn points(&self) -> Vec<[f64; 3]> {
        match self {
            Sketch3dCurve::Line { start, end } => vec![*start, *end],
            Sketch3dCurve::Arc { start, mid, end } => vec![*start, *mid, *end],
            Sketch3dCurve::Circle { center, .. } => vec![*center],
            Sketch3dCurve::Spline { points } => points.clone(),
            Sketch3dCurve::Bspline(b) => b.poles.iter().map(|p| [p.x, p.y, p.z]).collect(),
        }
    }

    /// Its kind's name ("Line", "Arc", ...).
    pub fn label(&self) -> &'static str {
        match self {
            Sketch3dCurve::Line { .. } => "Line",
            Sketch3dCurve::Arc { .. } => "Arc",
            Sketch3dCurve::Circle { .. } => "Circle",
            Sketch3dCurve::Spline { .. } => "Spline",
            Sketch3dCurve::Bspline(_) => "B-spline",
        }
    }
}

/// The 3D sketch feature: its curves, and the points picked or typed so far for the next one
/// (the dialog's, kept with the feature so undo covers them).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Sketch3dFeature {
    pub curves: Vec<Sketch3dCurve>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<[f64; 3]>,
    /// The dialog's X, Y and Z fields: the point its Add point button adds to `pending`.
    #[serde(default, skip_serializing_if = "is_origin")]
    pub entry: [f64; 3],
}

fn is_origin(p: &[f64; 3]) -> bool {
    *p == [0.0; 3]
}

/// What the dialog's buttons make of the pending points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Make {
    /// A line between each two points in turn.
    Lines,
    /// An arc through each three (the last of one the first of the next).
    Arc,
    /// A spline through them all.
    Spline,
}

impl Sketch3dFeature {
    /// The pending points made into curves (`Err` says why they can't be); they are cleared.
    pub fn make(&mut self, how: Make) -> Result<(), &'static str> {
        let p = std::mem::take(&mut self.pending);
        let made: Vec<Sketch3dCurve> = match how {
            Make::Lines if p.len() >= 2 => p
                .windows(2)
                .map(|w| Sketch3dCurve::Line {
                    start: w[0],
                    end: w[1],
                })
                .collect(),
            Make::Arc if p.len() >= 3 && p.len() % 2 == 1 => p
                .windows(3)
                .step_by(2)
                .map(|w| Sketch3dCurve::Arc {
                    start: w[0],
                    mid: w[1],
                    end: w[2],
                })
                .collect(),
            Make::Spline if p.len() >= 2 => vec![Sketch3dCurve::Spline { points: p.clone() }],
            _ => {
                self.pending = p;
                return Err(match how {
                    Make::Lines => "A line takes two points",
                    Make::Arc => "An arc takes three points (start, middle, end)",
                    Make::Spline => "A spline takes two or more points",
                });
            }
        };
        if let Some(e) = made.iter().find_map(|c| c.problem()) {
            self.pending = p;
            return Err(e);
        }
        self.curves.extend(made);
        Ok(())
    }
}

impl Sketch3dFeature {
    pub fn problem(&self) -> Option<&'static str> {
        if self.curves.is_empty() {
            return Some("Add lines, arcs or splines to the 3D sketch");
        }
        self.curves.iter().find_map(|c| c.problem())
    }

    /// Every curve's pieces, in order.
    pub fn pieces(&self) -> Vec<Bspline3> {
        self.curves.iter().flat_map(|c| c.pieces()).collect()
    }
}

fn v(p: &[f64; 3]) -> Vector3<f64> {
    Vector3::new(p[0], p[1], p[2])
}

fn dist(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    (v(a) - v(b)).norm()
}

fn any_perp(n: &Vector3<f64>) -> Vector3<f64> {
    let a = if n.x.abs() < 0.9 {
        Vector3::x()
    } else {
        Vector3::y()
    };
    n.cross(&a).normalize()
}

/// The circle through three points: its centre, x axis (toward `a`), y axis (so the arc runs
/// counter-clockwise from x through `m`), radius and the angle from `a` to `b` through `m`.
/// A circle's frame: centre, x and y axes, radius, and an arc's sweep.
type ArcFrame = (Vector3<f64>, Vector3<f64>, Vector3<f64>, f64, f64);

fn arc_frame(a: &[f64; 3], m: &[f64; 3], b: &[f64; 3]) -> Option<ArcFrame> {
    let (pa, pm, pb) = (v(a), v(m), v(b));
    let (u, w) = (pm - pa, pb - pa);
    let n = u.cross(&w);
    let nn = n.norm_squared();
    let scale = u.norm().max(w.norm());
    // (Also refused: a NaN.)
    if nn.sqrt().partial_cmp(&(1e-9 * scale * scale)) != Some(std::cmp::Ordering::Greater) {
        return None;
    }
    // The circumcentre of the triangle.
    let c = pa + (w.cross(&n) * u.norm_squared() + n.cross(&u) * w.norm_squared()) / (2.0 * nn);
    let r = (pa - c).norm();
    let x = (pa - c) / r;
    let y = n.normalize().cross(&x);
    let ang = |p: Vector3<f64>| {
        let q = p - c;
        q.dot(&y).atan2(q.dot(&x)).rem_euclid(std::f64::consts::TAU)
    };
    Some((c, x, y, r, ang(pb)))
}

/// The arc c + r(cos t x + sin t y), t from 0 to `sweep`, as rational quadratic pieces of at
/// most a quarter turn.
fn conic_pieces(
    c: Vector3<f64>,
    x: Vector3<f64>,
    y: Vector3<f64>,
    r: f64,
    sweep: f64,
) -> Vec<Bspline3> {
    let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2).ceil() as usize).max(1);
    let d = sweep / n as f64;
    let at = |t: f64, s: f64| Point3::from(c + (x * t.cos() + y * t.sin()) * s);
    (0..n)
        .map(|i| {
            let (t0, t1) = (d * i as f64, d * (i + 1) as f64);
            let h = 0.5 * (t1 - t0);
            Bspline3 {
                degree: 2,
                knots: vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                poles: vec![at(t0, r), at(t0 + h, r / h.cos()), at(t1, r)],
                weights: vec![1.0, h.cos(), 1.0],
            }
        })
        .collect()
}

/// The natural cubic spline through `pts` (two or more) as one cubic B-spline, its knots the
/// points' chord lengths (each of multiplicity 3: the pieces joined; C2 all the same).
pub fn spline_through(pts: &[[f64; 3]]) -> Bspline3 {
    let pieces = natural_spline(pts);
    let mut knots = vec![0.0; 4];
    let mut poles = Vec::new();
    let mut at = 0.0;
    for (i, p) in pieces.iter().enumerate() {
        if i == 0 {
            poles.push(p.poles[0]);
        }
        poles.extend_from_slice(&p.poles[1..]);
        at += (p.poles[3] - p.poles[0]).norm().max(1e-12);
        let mult = if i + 1 == pieces.len() { 4 } else { 3 };
        knots.extend(std::iter::repeat_n(at, mult));
    }
    Bspline3 {
        degree: 3,
        knots,
        poles,
        weights: Vec::new(),
    }
}

/// The natural cubic spline through `pts` by chord length, as cubic Bézier pieces.
fn natural_spline(pts: &[[f64; 3]]) -> Vec<Bspline3> {
    let n = pts.len();
    if n < 2 {
        return Vec::new();
    }
    let p: Vec<Vector3<f64>> = pts.iter().map(v).collect();
    let h: Vec<f64> = p.windows(2).map(|w| (w[1] - w[0]).norm()).collect();
    // Second derivatives m (zero at the ends): the tridiagonal system, by the Thomas algorithm.
    let mut m = vec![Vector3::zeros(); n];
    if n > 2 {
        let k = n - 2;
        let (mut a, mut b, mut c, mut d) = (
            vec![0.0; k],
            vec![0.0; k],
            vec![0.0; k],
            vec![Vector3::zeros(); k],
        );
        for i in 0..k {
            let (h0, h1) = (h[i], h[i + 1]);
            a[i] = h0;
            b[i] = 2.0 * (h0 + h1);
            c[i] = h1;
            d[i] = ((p[i + 2] - p[i + 1]) / h1 - (p[i + 1] - p[i]) / h0) * 6.0;
        }
        for i in 1..k {
            let f = a[i] / b[i - 1];
            b[i] -= f * c[i - 1];
            d[i] = d[i] - d[i - 1] * f;
        }
        m[k] = d[k - 1] / b[k - 1];
        for i in (0..k - 1).rev() {
            m[i + 1] = (d[i] - m[i + 2] * c[i]) / b[i];
        }
    }
    (0..n - 1)
        .map(|i| {
            let hi = h[i];
            let s = (p[i + 1] - p[i]) / hi;
            let d0 = s - (m[i] * 2.0 + m[i + 1]) * (hi / 6.0);
            let d1 = s + (m[i] + m[i + 1] * 2.0) * (hi / 6.0);
            Bspline3 {
                degree: 3,
                knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                poles: vec![
                    Point3::from(p[i]),
                    Point3::from(p[i] + d0 * (hi / 3.0)),
                    Point3::from(p[i + 1] - d1 * (hi / 3.0)),
                    Point3::from(p[i + 1]),
                ],
                weights: Vec::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(b: &Bspline3, t: f64) -> Vector3<f64> {
        // De Boor-free: these are single Bézier pieces.
        let n = b.poles.len() - 1;
        let w = |i: usize| b.weights.get(i).copied().unwrap_or(1.0);
        let binom =
            |n: usize, k: usize| (0..k).fold(1.0, |a, i| a * (n - i) as f64 / (i + 1) as f64);
        let (mut num, mut den) = (Vector3::zeros(), 0.0);
        for (i, p) in b.poles.iter().enumerate() {
            let bi = binom(n, i) * t.powi(i as i32) * (1.0 - t).powi((n - i) as i32) * w(i);
            num += p.coords * bi;
            den += bi;
        }
        num / den
    }

    #[test]
    fn an_arc_through_three_points_stays_on_its_circle() {
        let arc = Sketch3dCurve::Arc {
            start: [10.0, 0.0, 0.0],
            mid: [0.0, 10.0, 5.0],
            end: [-10.0, 0.0, 10.0],
        };
        let (c, x, y, r, sweep) =
            arc_frame(&[10.0, 0.0, 0.0], &[0.0, 10.0, 5.0], &[-10.0, 0.0, 10.0]).unwrap();
        assert!(sweep > 0.0 && sweep < std::f64::consts::TAU);
        let _ = (x, y);
        for p in arc.pieces() {
            for k in 0..=10 {
                let q = eval(&p, k as f64 / 10.0);
                assert!(((q - c).norm() - r).abs() < 1e-9);
            }
        }
        let pieces = arc.pieces();
        let end = eval(pieces.last().unwrap(), 1.0);
        assert!((end - Vector3::new(-10.0, 0.0, 10.0)).norm() < 1e-9);
    }

    #[test]
    fn a_spline_passes_through_its_points_smoothly() {
        let pts = [
            [0.0, 0.0, 0.0],
            [10.0, 5.0, 0.0],
            [20.0, 0.0, 5.0],
            [30.0, 5.0, 5.0],
        ];
        let s = Sketch3dCurve::Spline {
            points: pts.to_vec(),
        };
        let pieces = s.pieces();
        assert_eq!(pieces.len(), 3);
        for (i, p) in pieces.iter().enumerate() {
            assert!((eval(p, 0.0) - v(&pts[i])).norm() < 1e-12);
            assert!((eval(p, 1.0) - v(&pts[i + 1])).norm() < 1e-12);
        }
        // C1 at the joins: the tangent poles line up (by length).
        for w in pieces.windows(2) {
            let (a, b) = (&w[0].poles, &w[1].poles);
            let d0 = (a[3] - a[2]).normalize();
            let d1 = (b[1] - b[0]).normalize();
            assert!((d0 - d1).norm() < 1e-9);
        }
    }
}
