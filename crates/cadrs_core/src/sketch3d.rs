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
    /// The clamped uniform B-spline of `degree` (less with fewer points) with `points` its poles:
    /// it starts and ends at the first and last, and is pulled toward the others.
    Control { points: Vec<[f64; 3]>, degree: u8 },
    /// A path as a pen draws it: straight or cubic Bézier spans between `anchors`, shaped by
    /// their handles; `closed`, a last span returns to the first anchor.
    Path {
        anchors: Vec<Anchor>,
        #[serde(default)]
        closed: bool,
    },
}

/// A point a [`Sketch3dCurve::Path`] passes through, with the handles that shape the spans
/// either side of it.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Anchor {
    pub at: [f64; 3],
    /// The handle of the span that arrives, from `at` (zero: the span arrives straight).
    #[serde(default, skip_serializing_if = "is_origin")]
    pub before: [f64; 3],
    /// The handle of the span that leaves, from `at`.
    #[serde(default, skip_serializing_if = "is_origin")]
    pub after: [f64; 3],
    /// The handles stay in one line (the path is smooth through the anchor); false, they move
    /// apart (a crease).
    #[serde(default)]
    pub smooth: bool,
}

impl Anchor {
    /// A corner at `at`: the spans meet it straight.
    pub fn corner(at: [f64; 3]) -> Self {
        Self {
            at,
            ..Default::default()
        }
    }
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
            Sketch3dCurve::Control { points, degree } => {
                (points.len() < 2 || *degree == 0 || points.iter().any(|p| !fin(p)))
                    .then_some("A 3D sketch curve needs two or more control points")
            }
            Sketch3dCurve::Path { anchors, .. } => (anchors.len() < 2
                || anchors
                    .iter()
                    .any(|a| !fin(&a.at) || !fin(&a.before) || !fin(&a.after))
                || anchors.windows(2).any(|w| dist(&w[0].at, &w[1].at) < 1e-9))
            .then_some("A 3D sketch path needs two or more different points"),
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
            Sketch3dCurve::Control { points, degree } => vec![control_curve(points, *degree)],
            Sketch3dCurve::Path { anchors, closed } => path_pieces(anchors, *closed),
        }
    }

    /// Its two ends (none for a circle or a closed path).
    pub fn ends(&self) -> Option<([f64; 3], [f64; 3])> {
        match self {
            Sketch3dCurve::Circle { .. } | Sketch3dCurve::Path { closed: true, .. } => None,
            Sketch3dCurve::Path { anchors, .. } => Some((anchors.first()?.at, anchors.last()?.at)),
            _ => {
                let p = self.points();
                Some((*p.first()?, *p.last()?))
            }
        }
    }

    /// The point `i` of [`Self::points`], moved to `to`.
    pub fn set_point(&mut self, i: usize, to: [f64; 3]) {
        match self {
            Sketch3dCurve::Line { start, end } => match i {
                0 => *start = to,
                _ => *end = to,
            },
            Sketch3dCurve::Arc { start, mid, end } => match i {
                0 => *start = to,
                1 => *mid = to,
                _ => *end = to,
            },
            Sketch3dCurve::Circle { center, .. } => *center = to,
            Sketch3dCurve::Spline { points } | Sketch3dCurve::Control { points, .. } => {
                if let Some(p) = points.get_mut(i) {
                    *p = to;
                }
            }
            Sketch3dCurve::Bspline(b) => {
                if let Some(p) = b.poles.get_mut(i) {
                    *p = Point3::from(to);
                }
            }
            // (Three points an anchor: itself, the handle before and the handle after.)
            Sketch3dCurve::Path { anchors, .. } => {
                let Some(a) = anchors.get_mut(i / 3) else {
                    return;
                };
                let offset = sub(&to, &a.at);
                match i % 3 {
                    0 => a.at = to,
                    1 => {
                        a.before = offset;
                        if a.smooth {
                            a.after = opposite(&offset, &a.after);
                        }
                    }
                    _ => {
                        a.after = offset;
                        if a.smooth {
                            a.before = opposite(&offset, &a.before);
                        }
                    }
                }
            }
        }
    }

    /// Whether the point `i` of [`Self::points`] is a path's handle, not a point of the curve.
    pub fn is_handle(&self, i: usize) -> bool {
        matches!(self, Sketch3dCurve::Path { .. }) && i % 3 != 0
    }

    /// Points along the curve, `per` to a piece (for drawing and for finding it under a cursor).
    pub fn polyline(&self, per: usize) -> Vec<[f64; 3]> {
        let mut out = Vec::new();
        for piece in self.pieces() {
            let (t0, t1) = (piece.knots[piece.degree], piece.knots[piece.poles.len()]);
            let spans = piece.poles.len() - piece.degree;
            let n = per * spans;
            for k in 0..=n {
                if k == 0 && !out.is_empty() {
                    continue;
                }
                let p = eval(&piece, t0 + (t1 - t0) * k as f64 / n as f64);
                out.push([p.x, p.y, p.z]);
            }
        }
        out
    }

    /// Its points as the dialog lists them.
    pub fn points(&self) -> Vec<[f64; 3]> {
        match self {
            Sketch3dCurve::Line { start, end } => vec![*start, *end],
            Sketch3dCurve::Arc { start, mid, end } => vec![*start, *mid, *end],
            Sketch3dCurve::Circle { center, .. } => vec![*center],
            Sketch3dCurve::Spline { points } => points.clone(),
            Sketch3dCurve::Bspline(b) => b.poles.iter().map(|p| [p.x, p.y, p.z]).collect(),
            Sketch3dCurve::Control { points, .. } => points.clone(),
            Sketch3dCurve::Path { anchors, .. } => anchors
                .iter()
                .flat_map(|a| [a.at, add(&a.at, &a.before), add(&a.at, &a.after)])
                .collect(),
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
            Sketch3dCurve::Control { .. } => "Curve",
            Sketch3dCurve::Path { .. } => "Path",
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
    /// The surfaces filled between the curves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Sketch3dPanel>,
    /// Every loop of three or four curves is filled with a surface ([`Self::patches`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub surfaces: bool,
}

/// A surface of a 3D sketch: the patch its `sides` bound (indices into the sketch's curves, two
/// to four of them end to end round a loop).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Sketch3dPanel {
    pub sides: Vec<usize>,
}

/// How near two points are one (mm): curves that end there are joined, and move together.
pub const WELD: f64 = 1e-6;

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
    /// A curve with them as its control points (cubic, less with fewer than four).
    Control,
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
            Make::Control if p.len() >= 2 => vec![Sketch3dCurve::Control {
                points: p.clone(),
                degree: 3,
            }],
            _ => {
                self.pending = p;
                return Err(match how {
                    Make::Lines => "A line takes two points",
                    Make::Arc => "An arc takes three points (start, middle, end)",
                    Make::Spline => "A spline takes two or more points",
                    Make::Control => "A curve takes two or more control points",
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

    /// Every point that can be dragged: (curve, its point, where).
    pub fn handles(&self) -> Vec<(usize, usize, [f64; 3])> {
        self.curves
            .iter()
            .enumerate()
            .flat_map(|(c, curve)| {
                let points = curve.points();
                // (A handle of no length is not there to be taken.)
                let hidden = move |i: usize, p: &[f64; 3]| {
                    curve.is_handle(i) && dist(p, &points_at(curve, i)) <= WELD
                };
                points
                    .into_iter()
                    .enumerate()
                    .filter(move |(i, p)| !hidden(*i, p))
                    .map(move |(i, p)| (c, i, p))
            })
            .collect()
    }

    /// Moves every point at `from` to `to`, so curves joined there stay joined.
    pub fn move_points(&mut self, from: [f64; 3], to: [f64; 3]) {
        for (c, i, p) in self.handles() {
            if dist(&p, &from) <= WELD && !self.curves[c].is_handle(i) {
                self.curves[c].set_point(i, to);
            }
        }
    }

    /// Makes `p`, on the curve's span after its point `after`, a point curves can join at: a
    /// path gains an anchor there (its shape kept), a line becomes two. The point's place, or
    /// None for curves that have no such point (arcs, splines).
    pub fn land_on(&mut self, curve: usize, after: usize, p: [f64; 3]) -> Option<[f64; 3]> {
        match self.curves.get(curve)? {
            Sketch3dCurve::Path { .. } => {
                if !self.insert_point(curve, after, p) {
                    return None;
                }
                match &self.curves[curve] {
                    Sketch3dCurve::Path { anchors, .. } => anchors.get(after + 1).map(|a| a.at),
                    _ => None,
                }
            }
            Sketch3dCurve::Line { start, end } => {
                let (start, end) = (*start, *end);
                if dist(&start, &p) <= WELD || dist(&end, &p) <= WELD {
                    return None;
                }
                self.curves[curve] = Sketch3dCurve::Line { start, end: p };
                self.curves
                    .insert(curve + 1, Sketch3dCurve::Line { start: p, end });
                Some(p)
            }
            _ => None,
        }
    }

    /// A point put into a spline or control curve, after its point `after` (a path's anchor
    /// `after`, where its span is split without changing its shape). False for other curves.
    pub fn insert_point(&mut self, curve: usize, after: usize, p: [f64; 3]) -> bool {
        match self.curves.get_mut(curve) {
            Some(Sketch3dCurve::Path { anchors, closed }) => {
                let n = anchors.len();
                let next = (after + 1) % n;
                if after >= n || (after + 1 == n && !*closed) {
                    return false;
                }
                let (a, b) = (anchors[after], anchors[next]);
                let poles = span_poles(&a, &b);
                // The span's point nearest `p`, by its samples.
                let at = |t: f64| cubic(&poles, t);
                let coarse = (1..64)
                    .map(|k| k as f64 / 64.0)
                    .min_by(|x, y| dist(&at(*x), &p).total_cmp(&dist(&at(*y), &p)))
                    .unwrap_or(0.5);
                // Then exactly: the nearest between the samples either side (golden section).
                let (mut lo, mut hi) = (coarse - 1.0 / 64.0, coarse + 1.0 / 64.0);
                let g = 0.5 * (5f64.sqrt() - 1.0);
                for _ in 0..60 {
                    let (m0, m1) = (hi - g * (hi - lo), lo + g * (hi - lo));
                    if dist(&at(m0), &p) < dist(&at(m1), &p) {
                        hi = m1;
                    } else {
                        lo = m0;
                    }
                }
                let t = (0.5 * (lo + hi)).clamp(1e-6, 1.0 - 1e-6);
                let l = |a: &[f64; 3], b: &[f64; 3]| -> [f64; 3] {
                    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
                };
                // De Casteljau: the two halves' poles.
                let (q0, q1, q2) = (
                    l(&poles[0], &poles[1]),
                    l(&poles[1], &poles[2]),
                    l(&poles[2], &poles[3]),
                );
                let (r0, r1) = (l(&q0, &q1), l(&q1, &q2));
                let mid = l(&r0, &r1);
                let straight = a.after == [0.0; 3] && b.before == [0.0; 3];
                let new = if straight {
                    Anchor::corner(mid)
                } else {
                    anchors[after].after = sub(&q0, &a.at);
                    anchors[next].before = sub(&q2, &b.at);
                    Anchor {
                        at: mid,
                        before: sub(&r0, &mid),
                        after: sub(&r1, &mid),
                        smooth: true,
                    }
                };
                anchors.insert(after + 1, new);
                true
            }
            Some(Sketch3dCurve::Spline { points } | Sketch3dCurve::Control { points, .. })
                if after < points.len() =>
            {
                points.insert(after + 1, p);
                true
            }
            _ => false,
        }
    }

    /// Takes a point out of a spline, control curve or path (a path's handle is laid flat); a
    /// curve that can't lose one goes whole.
    pub fn remove_point(&mut self, curve: usize, point: usize) {
        match self.curves.get_mut(curve) {
            Some(Sketch3dCurve::Path { anchors, .. }) if point / 3 < anchors.len() => {
                let a = &mut anchors[point / 3];
                match point % 3 {
                    1 => a.before = [0.0; 3],
                    2 => a.after = [0.0; 3],
                    _ if anchors.len() > 2 => {
                        anchors.remove(point / 3);
                    }
                    _ => self.remove_curve(curve),
                }
            }
            Some(Sketch3dCurve::Spline { points } | Sketch3dCurve::Control { points, .. })
                if points.len() > 2 && point < points.len() =>
            {
                points.remove(point);
            }
            Some(_) => self.remove_curve(curve),
            None => {}
        }
    }

    /// Removes a curve, and the panels it bounds.
    pub fn remove_curve(&mut self, curve: usize) {
        if curve >= self.curves.len() {
            return;
        }
        self.curves.remove(curve);
        self.panels.retain(|p| !p.sides.contains(&curve));
        for side in self.panels.iter_mut().flat_map(|p| p.sides.iter_mut()) {
            if *side > curve {
                *side -= 1;
            }
        }
    }

    /// `sides` in order round their loop, each with whether it runs backwards; `Err` says why
    /// they bound no panel.
    pub fn panel_loop(&self, sides: &[usize]) -> Result<Vec<(usize, bool)>, &'static str> {
        if !(2..=4).contains(&sides.len()) {
            return Err("A panel takes two, three or four curves round its edge");
        }
        let ends = |c: usize| self.curves.get(c).and_then(Sketch3dCurve::ends);
        let mut left: Vec<usize> = sides[1..].to_vec();
        let (start, mut at) = ends(sides[0]).ok_or("A circle can't be a panel's side")?;
        let mut out = vec![(sides[0], false)];
        while !left.is_empty() {
            let next = left.iter().enumerate().find_map(|(k, &c)| {
                let (a, b) = ends(c)?;
                if dist(&a, &at) <= WELD {
                    Some((k, c, false, b))
                } else if dist(&b, &at) <= WELD {
                    Some((k, c, true, a))
                } else {
                    None
                }
            });
            let (k, c, reversed, end) = next.ok_or("A panel's curves must meet end to end")?;
            left.remove(k);
            out.push((c, reversed));
            at = end;
        }
        if dist(&at, &start) > WELD {
            return Err("A panel's curves must close a loop");
        }
        Ok(out)
    }

    /// A panel between `sides`, unless there is one already.
    pub fn add_panel(&mut self, sides: &[usize]) -> Result<(), &'static str> {
        let sides: Vec<usize> = self
            .panel_loop(sides)?
            .into_iter()
            .map(|(c, _)| c)
            .collect();
        let same = |p: &Sketch3dPanel| {
            p.sides.len() == sides.len() && sides.iter().all(|s| p.sides.contains(s))
        };
        if !self.panels.iter().any(same) {
            self.panels.push(Sketch3dPanel { sides });
        }
        Ok(())
    }
}

/// A B-spline run the other way.
fn reversed(b: &Bspline3) -> Bspline3 {
    let (lo, hi) = (b.knots[0], b.knots[b.knots.len() - 1]);
    Bspline3 {
        degree: b.degree,
        knots: b.knots.iter().rev().map(|k| lo + hi - k).collect(),
        poles: b.poles.iter().rev().copied().collect(),
        weights: b.weights.iter().rev().copied().collect(),
    }
}

/// Stretches of the net end to end: each, and whether it is run backwards.
type Walk = Vec<(usize, bool)>;

/// A stretch of a curve between two points where curves join.
struct Stretch {
    /// The joins at its ends (indices into the net's nodes).
    ends: (usize, usize),
    pieces: Vec<Bspline3>,
    /// The curve of the sketch it is a stretch of.
    curve: usize,
}

/// A curve of the net end to end: the joins along it and the stretches between them.
struct NetLine {
    nodes: Vec<usize>,
    stretches: Vec<usize>,
}

impl NetLine {
    /// Its joins in order, or the other way round.
    fn nodes(&self, flip: bool) -> Vec<usize> {
        let mut n = self.nodes.clone();
        if flip {
            n.reverse();
        }
        n
    }

    /// Its pieces from join `i` to the next, run in the direction asked for.
    fn stretch(&self, net: &[Stretch], flip: bool, i: usize) -> Vec<Bspline3> {
        if flip {
            let s = self.stretches[self.stretches.len() - 1 - i];
            net[s].pieces.iter().rev().map(reversed).collect()
        } else {
            net[self.stretches[i]].pieces.clone()
        }
    }
}

/// A grid found in the net: its curves' pieces, and the net's stretches it takes up.
struct FoundGrid {
    rows: Vec<Vec<Vec<Bspline3>>>,
    columns: Vec<Vec<Vec<Bspline3>>>,
    stretches: Vec<usize>,
}

impl Sketch3dFeature {
    /// The sketch's curves as a net: each curve from end to end, a path cut at the anchors
    /// where another curve joins it.
    fn net(&self) -> Vec<Stretch> {
        // Every place a curve can join another: its ends, and a path's anchors.
        let stations: Vec<Vec<[f64; 3]>> = self
            .curves
            .iter()
            .map(|c| match c {
                Sketch3dCurve::Path { anchors, .. } => anchors.iter().map(|a| a.at).collect(),
                c => c.ends().map_or_else(Vec::new, |(a, b)| vec![a, b]),
            })
            .collect();
        let mut nodes: Vec<[f64; 3]> = Vec::new();
        let mut node = |p: &[f64; 3]| -> usize {
            nodes
                .iter()
                .position(|n| dist(n, p) <= WELD)
                .unwrap_or_else(|| {
                    nodes.push(*p);
                    nodes.len() - 1
                })
        };
        let shared = |c: usize, p: &[f64; 3]| {
            stations
                .iter()
                .enumerate()
                .any(|(o, s)| o != c && s.iter().any(|q| dist(q, p) <= WELD))
        };
        let mut out = Vec::new();
        for (c, curve) in self.curves.iter().enumerate() {
            let pieces = curve.pieces();
            match curve {
                Sketch3dCurve::Path { anchors, closed } => {
                    let n = anchors.len();
                    if pieces.is_empty() {
                        continue;
                    }
                    // The anchors the path is cut at: its ends, and where others join it.
                    let cut: Vec<usize> = (0..n)
                        .filter(|&i| {
                            (!closed && (i == 0 || i + 1 == n)) || shared(c, &anchors[i].at)
                        })
                        .collect();
                    let spans = pieces.len();
                    let stretch = |from: usize, to: usize| -> Vec<Bspline3> {
                        let count = (to + spans - from - 1) % spans + 1;
                        (0..count)
                            .map(|k| pieces[(from + k) % spans].clone())
                            .collect()
                    };
                    let mut pairs: Vec<(usize, usize)> =
                        cut.windows(2).map(|w| (w[0], w[1])).collect();
                    if *closed && cut.len() >= 2 {
                        pairs.push((cut[cut.len() - 1], cut[0]));
                    }
                    for (from, to) in pairs {
                        out.push(Stretch {
                            ends: (node(&anchors[from].at), node(&anchors[to].at)),
                            pieces: stretch(from, to),
                            curve: c,
                        });
                    }
                }
                curve => {
                    if let Some((a, b)) = curve.ends()
                        && !pieces.is_empty()
                    {
                        out.push(Stretch {
                            ends: (node(&a), node(&b)),
                            pieces,
                            curve: c,
                        });
                    }
                }
            }
        }
        out
    }

    /// The loops of three or four stretches of the net, each a patch's sides in order round
    /// it (a side's pieces end to end, run the way the loop goes). A loop of four with a curve
    /// across it is its two triangles instead.
    pub fn patches(&self) -> Vec<Vec<Vec<Bspline3>>> {
        Self::loops(&self.net(), &[])
    }

    /// The sketch's surfaces: its grids of curves (rows and columns that all cross, each to be
    /// one surface through them all), and the loops outside them as [`Self::patches`] gives.
    #[allow(clippy::type_complexity)]
    pub fn surfaces(
        &self,
    ) -> (
        Vec<(Vec<Vec<Vec<Bspline3>>>, Vec<Vec<Vec<Bspline3>>>)>,
        Vec<Vec<Vec<Bspline3>>>,
    ) {
        let net = self.net();
        let grids = Self::grids(&net);
        let taken: Vec<&[usize]> = grids.iter().map(|g| g.stretches.as_slice()).collect();
        let patches = Self::loops(&net, &taken);
        (
            grids.into_iter().map(|g| (g.rows, g.columns)).collect(),
            patches,
        )
    }

    /// The grids of the net: a curve, the curves that cross it at each of its joins (all with
    /// as many joins, crossing it at the same one), and for each of their joins one curve
    /// through exactly those. Two cells or more: a single cell is a patch.
    fn grids(net: &[Stretch]) -> Vec<FoundGrid> {
        // The net's curves, each with its joins in order (not those that come back on themselves).
        let mut lines: Vec<NetLine> = Vec::new();
        let mut by_curve: Vec<(usize, usize)> = Vec::new();
        for (i, s) in net.iter().enumerate() {
            match by_curve.iter().find(|(c, _)| *c == s.curve) {
                Some((_, l)) => {
                    lines[*l].nodes.push(s.ends.1);
                    lines[*l].stretches.push(i);
                }
                None => {
                    by_curve.push((s.curve, lines.len()));
                    lines.push(NetLine {
                        nodes: vec![s.ends.0, s.ends.1],
                        stretches: vec![i],
                    });
                }
            }
        }
        let simple = |l: &NetLine| {
            l.nodes
                .iter()
                .enumerate()
                .all(|(i, n)| !l.nodes[..i].contains(n))
        };
        let mut used = vec![false; lines.len()];
        let mut found = Vec::new();
        for a0 in 0..lines.len() {
            if used[a0] || !simple(&lines[a0]) {
                continue;
            }
            let across = lines[a0].nodes.clone();
            let k = across.len();
            // A column through each of its joins, all alike; the first one decides how.
            let fits = |b: usize, flip: bool, node: usize, m: usize, r0: usize| {
                let n = lines[b].nodes(flip);
                b != a0 && simple(&lines[b]) && n.len() == m && n[r0] == node
            };
            let mut grid = None;
            'first: for b0 in 0..lines.len() {
                for flip0 in [false, true] {
                    let n0 = lines[b0].nodes(flip0);
                    let Some(r0) = n0.iter().position(|n| *n == across[0]) else {
                        continue;
                    };
                    let m = n0.len();
                    if b0 == a0 || used[b0] || !simple(&lines[b0]) || (k - 1) * (m - 1) < 2 {
                        continue;
                    }
                    let mut columns = vec![(b0, flip0)];
                    for node in &across[1..] {
                        let next = (0..lines.len()).flat_map(|b| [(b, false), (b, true)]).find(
                            |(b, flip)| {
                                !used[*b]
                                    && !columns.iter().any(|(c, _)| c == b)
                                    && fits(*b, *flip, *node, m, r0)
                            },
                        );
                        match next {
                            Some(c) => columns.push(c),
                            None => break,
                        }
                    }
                    if columns.len() != k {
                        continue;
                    }
                    // A row through each of the columns' joins.
                    let mut rows = Vec::new();
                    for r in 0..m {
                        let want: Vec<usize> = columns
                            .iter()
                            .map(|(b, flip)| lines[*b].nodes(*flip)[r])
                            .collect();
                        let row = (0..lines.len()).flat_map(|a| [(a, false), (a, true)]).find(
                            |(a, flip)| {
                                !used[*a]
                                    && !columns.iter().any(|(c, _)| c == a)
                                    && lines[*a].nodes(*flip) == want
                            },
                        );
                        match row {
                            Some(row) => rows.push(row),
                            None => break,
                        }
                    }
                    if rows.len() == m {
                        grid = Some((rows, columns));
                        break 'first;
                    }
                }
            }
            let Some((rows, columns)) = grid else {
                continue;
            };
            let pieces = |set: &[(usize, bool)], n: usize| -> Vec<Vec<Vec<Bspline3>>> {
                set.iter()
                    .map(|(l, flip)| (0..n).map(|i| lines[*l].stretch(net, *flip, i)).collect())
                    .collect()
            };
            let mut stretches = Vec::new();
            for (l, _) in rows.iter().chain(&columns) {
                used[*l] = true;
                stretches.extend(lines[*l].stretches.iter().copied());
            }
            found.push(FoundGrid {
                rows: pieces(&rows, k - 1),
                columns: pieces(&columns, rows.len() - 1),
                stretches,
            });
        }
        found
    }

    /// The loops of three or four stretches of `net`, but those all within one of `taken`.
    fn loops(net: &[Stretch], taken: &[&[usize]]) -> Vec<Vec<Vec<Bspline3>>> {
        let joined = |a: usize, b: usize| net.iter().any(|s| s.ends == (a, b) || s.ends == (b, a));
        // Each stretch from a node: (the stretch, run backwards, the node it reaches).
        let from = |n: usize| -> Vec<(usize, bool, usize)> {
            net.iter()
                .enumerate()
                .filter(|(_, s)| s.ends.0 != s.ends.1)
                .filter_map(|(i, s)| {
                    if s.ends.0 == n {
                        Some((i, false, s.ends.1))
                    } else if s.ends.1 == n {
                        Some((i, true, s.ends.0))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let mut found: Vec<Vec<(usize, bool)>> = Vec::new();
        let mut seen: Vec<Vec<usize>> = Vec::new();
        let nodes = net
            .iter()
            .flat_map(|s| [s.ends.0, s.ends.1])
            .max()
            .map_or(0, |m| m + 1);
        for start in 0..nodes {
            // Walks of three and four stretches that come back, through other nodes.
            let mut stack: Vec<(Walk, Vec<usize>)> = vec![(Vec::new(), vec![start])];
            while let Some((walk, visited)) = stack.pop() {
                let at = visited[visited.len() - 1];
                for (edge, back, to) in from(at) {
                    if walk.iter().any(|(e, _)| *e == edge) {
                        continue;
                    }
                    let mut next = walk.clone();
                    next.push((edge, back));
                    if to == start {
                        if next.len() < 3 {
                            continue;
                        }
                        let mut key: Vec<usize> = next.iter().map(|(e, _)| *e).collect();
                        key.sort_unstable();
                        let crossed = next.len() == 4
                            && (joined(visited[0], visited[2]) || joined(visited[1], visited[3]));
                        let within = taken.iter().any(|t| key.iter().all(|e| t.contains(e)));
                        if !crossed && !within && !seen.contains(&key) {
                            seen.push(key);
                            found.push(next);
                        }
                    } else if next.len() < 4 && !visited.contains(&to) {
                        let mut v = visited.clone();
                        v.push(to);
                        stack.push((next, v));
                    }
                }
            }
        }
        found
            .into_iter()
            .map(|sides| {
                sides
                    .into_iter()
                    .map(|(edge, back)| {
                        let pieces = &net[edge].pieces;
                        if back {
                            pieces.iter().rev().map(reversed).collect()
                        } else {
                            pieces.clone()
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

/// How the points at `at` are joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// The curves pass through in one direction.
    Smooth,
    /// Each curve keeps its own direction: a crease.
    Corner,
}

impl Sketch3dFeature {
    /// The direction each curve leaves `at` in, where one ends there: (curve, at its start,
    /// unit direction, whether the curve can turn its end).
    fn departures(&self, at: &[f64; 3]) -> Vec<(usize, bool, [f64; 3], bool)> {
        let mut out = Vec::new();
        for (c, curve) in self.curves.iter().enumerate() {
            let Some((a, b)) = curve.ends() else { continue };
            let pieces = curve.pieces();
            let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
                continue;
            };
            let free = matches!(
                curve,
                Sketch3dCurve::Path { .. } | Sketch3dCurve::Control { .. }
            );
            let unit = |v: [f64; 3]| {
                let n = dist(&v, &[0.0; 3]);
                (n > 1e-12).then(|| v.map(|x| x / n))
            };
            // (The first pole off the end gives the direction, whatever the parametrisation.)
            let away = |poles: &mut dyn Iterator<Item = &Point3<f64>>, from: &[f64; 3]| {
                poles
                    .map(|p| [p.x - from[0], p.y - from[1], p.z - from[2]])
                    .find_map(unit)
            };
            if dist(&a, at) <= WELD
                && let Some(d) = away(&mut first.poles.iter().skip(1), &a)
            {
                out.push((c, true, d, free));
            }
            if dist(&b, at) <= WELD
                && let Some(d) = away(&mut last.poles.iter().rev().skip(1), &b)
            {
                out.push((c, false, d, free));
            }
        }
        out
    }

    /// Turns the end of curve `c` at its start or end to leave in `dir` (a path's handle, a
    /// control curve's next point), keeping how far the handle reaches.
    fn turn_end(&mut self, c: usize, start: bool, dir: [f64; 3]) {
        match &mut self.curves[c] {
            Sketch3dCurve::Path { anchors, .. } => {
                let n = anchors.len();
                let (i, j) = if start { (0, 1) } else { (n - 1, n - 2) };
                let reach = {
                    let h = if start {
                        anchors[i].after
                    } else {
                        anchors[i].before
                    };
                    let len = dist(&h, &[0.0; 3]);
                    if len > 1e-9 {
                        len
                    } else {
                        dist(&anchors[i].at, &anchors[j].at) / 3.0
                    }
                };
                let handle = dir.map(|x| x * reach);
                if start {
                    anchors[i].after = handle;
                } else {
                    anchors[i].before = handle;
                }
            }
            Sketch3dCurve::Control { points, .. } if points.len() > 2 => {
                let n = points.len();
                let (i, j) = if start { (0, 1) } else { (n - 1, n - 2) };
                let reach = dist(&points[i], &points[j]);
                points[j] = std::array::from_fn(|k| points[i][k] + dir[k] * reach);
            }
            _ => {}
        }
    }

    /// True if two curves end at `at` turning more than 60° from one into the other: a corner of
    /// a net, which smoothing many points at once leaves alone.
    pub fn ends_turn_at(&self, at: [f64; 3]) -> bool {
        let unit = |d: &[f64; 3]| {
            let len = dist(d, &[0.0; 3]).max(1e-12);
            d.map(|x| x / len)
        };
        match &self.departures(&at)[..] {
            [a, b] => {
                let (u, w) = (unit(&a.2), unit(&b.2));
                (0..3).map(|k| u[k] * w[k]).sum::<f64>() > -0.5
            }
            _ => false,
        }
    }

    /// Joins what meets at `at` smoothly or as a corner: a path's anchor there, and two curves
    /// that end there. True if anything changed.
    pub fn join(&mut self, at: [f64; 3], how: Join) -> bool {
        let before = self.clone();
        for curve in &mut self.curves {
            let Sketch3dCurve::Path { anchors, closed } = curve else {
                continue;
            };
            let n = anchors.len();
            for i in 0..n {
                if dist(&anchors[i].at, &at) > WELD {
                    continue;
                }
                let inner = *closed || (i > 0 && i + 1 < n);
                match how {
                    Join::Smooth if inner => {
                        let (prev, next) = (anchors[(i + n - 1) % n].at, anchors[(i + 1) % n].at);
                        let a = &mut anchors[i];
                        // Along the chord of its neighbours, a third of the way to each.
                        let chord = sub(&next, &prev);
                        let len = dist(&chord, &[0.0; 3]).max(1e-12);
                        let dir = chord.map(|x| x / len);
                        let reach = |h: &[f64; 3], to: &[f64; 3]| {
                            let l = dist(h, &[0.0; 3]);
                            if l > 1e-9 { l } else { dist(&a.at, to) / 3.0 }
                        };
                        let (rb, ra) = (reach(&a.before, &prev), reach(&a.after, &next));
                        a.before = dir.map(|x| -x * rb);
                        a.after = dir.map(|x| x * ra);
                        a.smooth = true;
                    }
                    Join::Corner => {
                        let a = &mut anchors[i];
                        if a.smooth {
                            a.smooth = false;
                        } else {
                            // (A second time: the spans straight into the corner.)
                            a.before = [0.0; 3];
                            a.after = [0.0; 3];
                        }
                    }
                    _ => {}
                }
            }
        }
        if how == Join::Smooth {
            let ends = self.departures(&at);
            if let [a, b] = ends[..] {
                // Opposite directions: the ends that can turn follow the one that can't, or
                // both meet halfway.
                let dir = match (a.3, b.3) {
                    (true, false) => b.2.map(|x| -x),
                    (false, true) => a.2,
                    _ => {
                        let d: [f64; 3] = std::array::from_fn(|k| a.2[k] - b.2[k]);
                        let len = dist(&d, &[0.0; 3]);
                        if len > 1e-9 { d.map(|x| x / len) } else { a.2 }
                    }
                };
                if a.3 {
                    self.turn_end(a.0, a.1, dir);
                }
                if b.3 {
                    self.turn_end(b.0, b.1, dir.map(|x| -x));
                }
            }
            self.square_ends(at);
        }
        *self != before
    }

    /// A path that ends at `at` on a flat path passing through leaves square to that path's
    /// plane: sections off a centre line meet their mirror images smoothly.
    fn square_ends(&mut self, at: [f64; 3]) {
        let mut through = Vec::new();
        let mut ending = Vec::new();
        for (c, curve) in self.curves.iter().enumerate() {
            let Sketch3dCurve::Path { anchors, closed } = curve else {
                continue;
            };
            let n = anchors.len();
            for (i, a) in anchors.iter().enumerate() {
                if dist(&a.at, &at) > WELD {
                    continue;
                }
                if *closed || (i > 0 && i + 1 < n) {
                    through.push(flat_normal(anchors));
                } else if n >= 2 {
                    let next = anchors[if i == 0 { 1 } else { n - 2 }].at;
                    ending.push((c, i == 0, sub(&next, &at)));
                }
            }
        }
        let [Some(normal)] = through[..] else { return };
        for (c, start, to) in ending {
            let side: f64 = (0..3).map(|k| normal[k] * to[k]).sum();
            if side.abs() > 1e-9 {
                self.turn_end(c, start, normal.map(|x| x * side.signum()));
            }
        }
    }
}

/// The unit normal of the plane a path's anchors and handles lie in; none for a straight path
/// or one that leaves a plane.
fn flat_normal(anchors: &[Anchor]) -> Option<[f64; 3]> {
    let points: Vec<[f64; 3]> = anchors
        .iter()
        .flat_map(|a| [a.at, add(&a.at, &a.before), add(&a.at, &a.after)])
        .collect();
    let origin = *points.first()?;
    let cross = |a: &[f64; 3], b: &[f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let far = points
        .iter()
        .map(|p| sub(p, &origin))
        .max_by(|a, b| dist(a, &[0.0; 3]).total_cmp(&dist(b, &[0.0; 3])))?;
    let size = dist(&far, &[0.0; 3]);
    let normal = points
        .iter()
        .map(|p| cross(&far, &sub(p, &origin)))
        .max_by(|a, b| dist(a, &[0.0; 3]).total_cmp(&dist(b, &[0.0; 3])))?;
    let len = dist(&normal, &[0.0; 3]);
    if len < 1e-6 * size * size {
        return None;
    }
    let normal = normal.map(|x| x / len);
    points
        .iter()
        .all(|p| {
            let d = sub(p, &origin);
            (0..3).map(|k| d[k] * normal[k]).sum::<f64>().abs() < 1e-6 * size
        })
        .then_some(normal)
}

fn add(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}

fn sub(a: &[f64; 3], b: &[f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

/// `keep`'s length the other way from `dir` (a smooth anchor's second handle).
fn opposite(dir: &[f64; 3], keep: &[f64; 3]) -> [f64; 3] {
    let (d, k) = (dist(dir, &[0.0; 3]), dist(keep, &[0.0; 3]));
    if d < 1e-12 {
        return *keep;
    }
    dir.map(|x| -x / d * k)
}

/// The anchor a path's point `i` belongs to (the point itself for other curves).
fn points_at(curve: &Sketch3dCurve, i: usize) -> [f64; 3] {
    match curve {
        Sketch3dCurve::Path { anchors, .. } => anchors[i / 3].at,
        _ => [f64::NAN; 3],
    }
}

/// The four poles of the path's span from `a` to `b`: a handle of no length points a third of
/// the way along the chord.
fn span_poles(a: &Anchor, b: &Anchor) -> [[f64; 3]; 4] {
    let third = |from: &[f64; 3], to: &[f64; 3]| -> [f64; 3] {
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) / 3.0)
    };
    let p1 = if a.after == [0.0; 3] {
        third(&a.at, &b.at)
    } else {
        add(&a.at, &a.after)
    };
    let p2 = if b.before == [0.0; 3] {
        third(&b.at, &a.at)
    } else {
        add(&b.at, &b.before)
    };
    [a.at, p1, p2, b.at]
}

fn cubic(p: &[[f64; 3]; 4], t: f64) -> [f64; 3] {
    let s = 1.0 - t;
    let w = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    std::array::from_fn(|i| (0..4).map(|k| p[k][i] * w[k]).sum())
}

/// A path's spans: a line where both handles have no length, else a cubic Bézier.
fn path_pieces(anchors: &[Anchor], closed: bool) -> Vec<Bspline3> {
    let n = anchors.len();
    let spans = if closed && n > 2 {
        n
    } else {
        n.saturating_sub(1)
    };
    (0..spans)
        .map(|i| {
            let (a, b) = (&anchors[i], &anchors[(i + 1) % n]);
            if a.after == [0.0; 3] && b.before == [0.0; 3] {
                Bspline3 {
                    degree: 1,
                    knots: vec![0.0, 0.0, 1.0, 1.0],
                    poles: vec![Point3::from(a.at), Point3::from(b.at)],
                    weights: Vec::new(),
                }
            } else {
                Bspline3 {
                    degree: 3,
                    knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
                    poles: span_poles(a, b).iter().map(|p| Point3::from(*p)).collect(),
                    weights: Vec::new(),
                }
            }
        })
        .collect()
}

/// The clamped uniform B-spline with `points` its poles.
fn control_curve(points: &[[f64; 3]], degree: u8) -> Bspline3 {
    let n = points.len();
    let d = (degree as usize).clamp(1, n.saturating_sub(1).max(1));
    let spans = n.saturating_sub(d).max(1);
    let mut knots = vec![0.0; d + 1];
    knots.extend((1..spans).map(|k| k as f64 / spans as f64));
    knots.extend(std::iter::repeat_n(1.0, d + 1));
    Bspline3 {
        degree: d,
        knots,
        poles: points.iter().map(|p| Point3::from(*p)).collect(),
        weights: Vec::new(),
    }
}

/// The point of a (rational) B-spline at `t`, by de Boor.
pub fn eval(b: &Bspline3, t: f64) -> Point3<f64> {
    let (d, n) = (b.degree, b.poles.len());
    let t = t.clamp(b.knots[d], b.knots[n]);
    // The span [knots[k], knots[k + 1]) that holds t (the last one at the end).
    let k = (d..n)
        .rev()
        .find(|&k| b.knots[k] <= t && b.knots[k] < b.knots[k + 1])
        .unwrap_or(d);
    let w = |i: usize| b.weights.get(i).copied().unwrap_or(1.0);
    let mut h: Vec<(Vector3<f64>, f64)> = (0..=d)
        .map(|j| (b.poles[k - d + j].coords * w(k - d + j), w(k - d + j)))
        .collect();
    for r in 1..=d {
        for j in (r..=d).rev() {
            let i = k - d + j;
            let span = b.knots[i + d - r + 1] - b.knots[i];
            let a = if span > 0.0 {
                (t - b.knots[i]) / span
            } else {
                0.0
            };
            h[j] = (
                h[j - 1].0 * (1.0 - a) + h[j].0 * a,
                h[j - 1].1 * (1.0 - a) + h[j].1 * a,
            );
        }
    }
    Point3::from(h[d].0 / h[d].1)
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
    fn a_control_curve_ends_at_its_end_points() {
        let pts = vec![
            [0.0, 0.0, 0.0],
            [10.0, 20.0, 0.0],
            [20.0, 20.0, 5.0],
            [30.0, 0.0, 5.0],
            [40.0, -5.0, 0.0],
        ];
        let c = Sketch3dCurve::Control {
            points: pts.clone(),
            degree: 3,
        };
        assert!(c.problem().is_none());
        let line = c.polyline(8);
        assert_eq!(line.len(), 17);
        assert!(dist(&line[0], &pts[0]) < 1e-12 && dist(&line[16], &pts[4]) < 1e-12);
        // Two points make a line of it.
        let two = Sketch3dCurve::Control {
            points: pts[..2].to_vec(),
            degree: 3,
        };
        assert_eq!(two.pieces()[0].degree, 1);
        // The same curve as its Bézier form, where it is one.
        let four = Sketch3dCurve::Control {
            points: pts[..4].to_vec(),
            degree: 3,
        };
        let piece = &four.pieces()[0];
        assert!((super::eval(piece, 0.3).coords - eval(piece, 0.3)).norm() < 1e-12);
    }

    #[test]
    fn a_path_is_shaped_by_its_handles_and_joins_smoothly() {
        let mut path = Sketch3dCurve::Path {
            anchors: vec![
                Anchor::corner([0.0, 0.0, 0.0]),
                Anchor {
                    at: [10.0, 10.0, 0.0],
                    before: [-4.0, 0.0, 0.0],
                    after: [4.0, 0.0, 2.0],
                    smooth: true,
                },
                Anchor::corner([20.0, 0.0, 5.0]),
            ],
            closed: false,
        };
        assert!(path.problem().is_none());
        assert_eq!(path.pieces().len(), 2);
        assert_eq!(path.ends().unwrap().1, [20.0, 0.0, 5.0]);
        // A smooth anchor's handles stay in one line, each its own length.
        path.set_point(5, [10.0, 13.0, 0.0]);
        let Sketch3dCurve::Path { anchors, .. } = &path else {
            unreachable!()
        };
        assert_eq!(anchors[1].after, [0.0, 3.0, 0.0]);
        assert!(dist(&anchors[1].before, &[0.0, -4.0, 0.0]) < 1e-12);

        // A point put into a span leaves the curve where it was.
        let mut s = Sketch3dFeature {
            curves: vec![path],
            ..Default::default()
        };
        let was = s.curves[0].polyline(16);
        let on = was[5];
        assert!(s.insert_point(0, 0, on));
        let Sketch3dCurve::Path { anchors, .. } = &s.curves[0] else {
            unreachable!()
        };
        assert_eq!(anchors.len(), 4);
        assert!(dist(&anchors[1].at, &on) < 0.05);
        for p in &was {
            let near = s.curves[0]
                .polyline(2048)
                .iter()
                .map(|q| dist(p, q))
                .fold(f64::MAX, f64::min);
            assert!(near < 0.05, "{near}");
        }

        // A line and a path that end at one point: Smooth turns the path's end into the line's
        // direction; Corner on an anchor frees, then flattens, its handles.
        let mut s = Sketch3dFeature {
            curves: vec![
                Sketch3dCurve::Line {
                    start: [-10.0, 0.0, 0.0],
                    end: [0.0, 0.0, 0.0],
                },
                Sketch3dCurve::Path {
                    anchors: vec![
                        Anchor::corner([0.0, 0.0, 0.0]),
                        Anchor::corner([10.0, 10.0, 0.0]),
                        Anchor::corner([20.0, 10.0, 0.0]),
                    ],
                    closed: false,
                },
            ],
            ..Default::default()
        };
        assert!(s.join([0.0; 3], Join::Smooth));
        let Sketch3dCurve::Path { anchors, .. } = &s.curves[1] else {
            unreachable!()
        };
        assert!(anchors[0].after[0] > 1.0 && anchors[0].after[1].abs() < 1e-12);
        assert!(s.join([10.0, 10.0, 0.0], Join::Smooth));
        let Sketch3dCurve::Path { anchors, .. } = &s.curves[1] else {
            unreachable!()
        };
        assert!(anchors[1].smooth && anchors[1].before[0] < 0.0 && anchors[1].after[0] > 0.0);
        assert!(s.join([10.0, 10.0, 0.0], Join::Corner));
        assert!(s.join([10.0, 10.0, 0.0], Join::Corner));
        let Sketch3dCurve::Path { anchors, .. } = &s.curves[1] else {
            unreachable!()
        };
        assert_eq!(anchors[1].after, [0.0; 3]);
    }

    #[test]
    fn rows_and_columns_that_all_cross_are_a_grid() {
        // Three paths along x crossed by three along y, and a triangle off one corner: one
        // grid of 3 × 3 curves (its four cells no longer patches) and the triangle.
        let through = |ps: [[f64; 3]; 3]| Sketch3dCurve::Path {
            anchors: ps.iter().map(|p| Anchor::corner(*p)).collect(),
            closed: false,
        };
        let line = |start, end| Sketch3dCurve::Line { start, end };
        let at = |i: usize, j: usize| [i as f64 * 10.0, j as f64 * 10.0, 0.0];
        let mut curves: Vec<Sketch3dCurve> = (0..3)
            .map(|j| through([at(0, j), at(1, j), at(2, j)]))
            .collect();
        // (One column drawn the other way.)
        curves.push(through([at(0, 0), at(0, 1), at(0, 2)]));
        curves.push(through([at(1, 2), at(1, 1), at(1, 0)]));
        curves.push(through([at(2, 0), at(2, 1), at(2, 2)]));
        let tip = [-10.0, 0.0, 0.0];
        curves.push(line(at(0, 0), tip));
        curves.push(line(tip, at(0, 1)));
        let s = Sketch3dFeature {
            curves,
            ..Default::default()
        };
        assert_eq!(s.patches().len(), 5);
        let (grids, patches) = s.surfaces();
        assert_eq!(grids.len(), 1);
        assert_eq!(patches.len(), 1);
        let (rows, columns) = &grids[0];
        assert_eq!((rows.len(), columns.len()), (3, 3));
        // Row r starts where column 0's stretch r starts, and runs to the next column.
        for r in 0..2 {
            let corner = columns[0][r][0].poles[0];
            assert!((rows[r][0][0].poles[0] - corner).norm() < 1e-12);
            let next = columns[1][r][0].poles[0];
            assert!((rows[r][0].last().unwrap().poles.last().unwrap() - next).norm() < 1e-12);
        }
    }

    #[test]
    fn two_ends_at_a_right_angle_are_a_corner_of_a_net() {
        // Two lines' ends meet square at the origin, and in line at (10, 0, 0).
        let line = |start, end| Sketch3dCurve::Line { start, end };
        let s = Sketch3dFeature {
            curves: vec![
                line([0.0, 0.0, 0.0], [10.0, 0.0, 0.0]),
                line([0.0, 0.0, 0.0], [0.0, 10.0, 0.0]),
                line([10.0, 0.0, 0.0], [20.0, 1.0, 0.0]),
            ],
            ..Default::default()
        };
        assert!(s.ends_turn_at([0.0, 0.0, 0.0]));
        assert!(!s.ends_turn_at([10.0, 0.0, 0.0]));
    }

    #[test]
    fn a_section_smoothed_onto_a_flat_centre_line_leaves_it_square() {
        // A centre line bent in the plane y = 0, and a section from its middle point out and
        // down: smoothed there, the section's handle is along −y only.
        let corner = Anchor::corner;
        let mut s = Sketch3dFeature {
            curves: vec![
                Sketch3dCurve::Path {
                    anchors: vec![
                        corner([0.0, 0.0, 0.0]),
                        corner([10.0, 0.0, 5.0]),
                        corner([20.0, 0.0, 0.0]),
                    ],
                    closed: false,
                },
                Sketch3dCurve::Path {
                    anchors: vec![corner([10.0, 0.0, 5.0]), corner([10.0, -9.0, 2.0])],
                    closed: false,
                },
            ],
            ..Default::default()
        };
        assert!(s.join([10.0, 0.0, 5.0], Join::Smooth));
        let Sketch3dCurve::Path { anchors, .. } = &s.curves[1] else {
            panic!("a path");
        };
        let h = anchors[0].after;
        assert!(
            h[0].abs() < 1e-12 && h[2].abs() < 1e-12 && h[1] < -1.0,
            "{h:?}"
        );
    }

    #[test]
    fn a_point_lands_on_a_path_where_it_was_put() {
        // A straight 120 mm path gains an anchor at x = 37.3, not at the nearest of 64 samples.
        let mut s = Sketch3dFeature {
            curves: vec![Sketch3dCurve::Path {
                anchors: vec![
                    Anchor::corner([0.0, 0.0, 0.0]),
                    Anchor::corner([120.0, 0.0, 0.0]),
                ],
                closed: false,
            }],
            ..Default::default()
        };
        let p = s.land_on(0, 0, [37.3, 0.0, 0.0]).unwrap();
        assert!(dist(&p, &[37.3, 0.0, 0.0]) < 1e-6, "landed at {p:?}");
    }

    #[test]
    fn a_point_landed_on_a_curve_is_a_join() {
        // A rib drawn from a rail's middle to another's: both rails gain a point, and the
        // rectangle becomes two patches.
        let line = |start, end| Sketch3dCurve::Line { start, end };
        let mut s = Sketch3dFeature {
            curves: vec![
                line([0.0, 0.0, 0.0], [20.0, 0.0, 0.0]),
                Sketch3dCurve::Path {
                    anchors: vec![
                        Anchor::corner([20.0, 0.0, 0.0]),
                        Anchor::corner([20.0, 10.0, 0.0]),
                        Anchor::corner([0.0, 10.0, 0.0]),
                        Anchor::corner([0.0, 0.0, 0.0]),
                    ],
                    closed: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(s.patches().len(), 0);
        let a = s.land_on(0, 0, [10.0, 0.0, 0.0]).unwrap();
        // (The line became two, so the path is now the third curve.)
        let b = s.land_on(2, 1, [10.0, 10.0, 0.0]).unwrap();
        assert!(dist(&b, &[10.0, 10.0, 0.0]) < 0.2);
        s.curves.push(line(a, b));
        assert_eq!(s.patches().len(), 2);
    }

    #[test]
    fn loops_of_the_net_are_patches() {
        let line = |start, end| Sketch3dCurve::Line { start, end };
        let (a, b, c, d) = (
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 2.0],
            [0.0, 10.0, 2.0],
        );
        let mut s = Sketch3dFeature {
            curves: vec![line(a, b), line(c, b), line(c, d), line(d, a)],
            ..Default::default()
        };
        // One loop of four: each side starts where the one before ends.
        let patches = s.patches();
        assert_eq!(patches.len(), 1);
        let sides = &patches[0];
        assert_eq!(sides.len(), 4);
        for i in 0..4 {
            let end = sides[i].last().unwrap().poles.last().unwrap();
            let start = sides[(i + 1) % 4][0].poles[0];
            assert!((end - start).norm() < 1e-12);
        }
        // A curve across it: two triangles, not the four-sided loop.
        s.curves.push(line(a, c));
        let patches = s.patches();
        assert_eq!(patches.len(), 2);
        assert!(patches.iter().all(|p| p.len() == 3));
        // A path along two sides is cut at the corner another curve joins.
        let s = Sketch3dFeature {
            curves: vec![
                Sketch3dCurve::Path {
                    anchors: vec![Anchor::corner(a), Anchor::corner(b), Anchor::corner(c)],
                    closed: false,
                },
                line(c, d),
                line(d, a),
                line(b, d),
            ],
            ..Default::default()
        };
        let patches = s.patches();
        assert_eq!(patches.len(), 2);
        assert!(patches.iter().all(|p| p.len() == 3));
    }

    #[test]
    fn joined_curves_move_together_and_bound_panels() {
        let (a, b, c, d) = (
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 2.0],
            [0.0, 10.0, 2.0],
        );
        let line = |start, end| Sketch3dCurve::Line { start, end };
        let mut s = Sketch3dFeature {
            curves: vec![line(a, b), line(c, b), line(c, d), line(d, a), line(a, c)],
            ..Default::default()
        };
        // Sides in any order and direction; a loop that doesn't close is refused.
        assert_eq!(
            s.panel_loop(&[0, 2, 1, 3]).unwrap(),
            [(0, false), (1, true), (2, false), (3, false)]
        );
        assert!(s.panel_loop(&[0, 1, 2]).is_err());
        s.add_panel(&[0, 1, 4]).unwrap();
        s.add_panel(&[3, 2, 4]).unwrap();
        s.add_panel(&[4, 1, 0]).unwrap();
        assert_eq!(s.panels.len(), 2);
        // The corner the three curves share moves as one.
        let up = [10.0, 10.0, 8.0];
        s.move_points(c, up);
        assert_eq!(s.curves[1].ends().unwrap().0, up);
        assert_eq!(s.curves[2].ends().unwrap().0, up);
        assert_eq!(s.curves[4].ends().unwrap().1, up);
        assert!(s.panel_loop(&[0, 1, 4]).is_ok());
        // Without a side its panel goes, and the other's sides are renumbered.
        s.remove_curve(0);
        assert_eq!(
            s.panels,
            [Sketch3dPanel {
                sides: vec![2, 3, 1]
            }]
        );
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
