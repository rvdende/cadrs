//! FreeCAD sketches (`Sketcher::SketchObject`) as cadrs sketches: the same geometry on the same
//! plane (the sketch's own frame, so its coordinates, its H and V axes and its root point are
//! cadrs's), then its constraints and its dimensions, each dimension's expression naming the
//! cadrs variables. A constraint or dimension that would move the geometry FreeCAD solved is
//! left out (and counted), never the geometry.

use std::collections::HashMap;

use cadrs_core::commands::{AddSketch, EditSketch};
use cadrs_core::ids::FeatureId;
use cadrs_sketch::constraint::{ConstraintOf, CurveRef, Orient, PointRef};
use cadrs_sketch::{
    CurveId, CurveKind, Dimension, DimensionId, DimensionKind, PointId, Sketch as CSketch,
    SketchOp, Vec2,
};

use crate::geom::{Frame, bezier_pieces};
use crate::reader::Object;
use crate::reader::sketch::{ConstraintType, Curve, GeoRef, Geometry, PointPos, Sketch, internal};
use crate::studio::run;
use crate::{Importer, Outcome};

/// A FreeCAD sketch drawn in cadrs.
#[derive(Debug, Clone)]
pub(crate) struct Drawn {
    pub feature: FeatureId,
    /// The sketch's frame in model space (its cadrs plane's frame too).
    pub frame: Frame,
    /// Each FreeCAD geometry's curve (GeoId: own from 0, external from −3), its first piece for
    /// one drawn in pieces.
    pub curves: HashMap<i32, CurveId>,
    /// Each FreeCAD point (GeoId, position 1 start, 2 end, 3 centre).
    pub points: HashMap<(i32, u8), PointId>,
    /// The non-construction circles' and arcs' centres, and the non-construction points (where
    /// a Hole drills).
    pub centers: Vec<PointId>,
    /// FreeCAD's `Axis<n>`: the construction lines, in order.
    pub axes: Vec<CurveId>,
}

/// The geometry of a cadrs sketch feature.
pub(crate) fn sketch_of(imp: &Importer, f: FeatureId) -> Option<CSketch> {
    imp.s
        .doc
        .element(imp.el)?
        .feature(f)?
        .sketch()
        .map(|s| s.geometry.clone())
}

pub(crate) fn v2(p: [f64; 2]) -> Vec2 {
    Vec2::new(p[0], p[1])
}

/// Where a sketch's points are and its circles' radii: what a constraint must not change.
fn snapshot(s: &CSketch) -> Vec<(PointId, Vec2)> {
    s.points.iter().map(|(k, p)| (k, p.pos)).collect()
}

fn radii(s: &CSketch) -> Vec<(CurveId, f64)> {
    s.curves
        .iter()
        .filter_map(|(k, c)| match c.kind {
            CurveKind::Circle { radius, .. } => Some((k, radius)),
            _ => None,
        })
        .collect()
}

/// Whether `after` keeps the points and radii of `before` (within `tol` mm).
fn kept(before: &[(PointId, Vec2)], rb: &[(CurveId, f64)], after: &CSketch, tol: f64) -> bool {
    before.iter().all(|(k, p)| {
        after
            .points
            .get(*k)
            .is_some_and(|q| q.pos.distance(*p) <= tol)
    }) && rb
        .iter()
        .all(|(k, r)| match after.curves.get(*k).map(|c| c.kind) {
            Some(CurveKind::Circle { radius, .. }) => (radius - r).abs() <= tol,
            _ => true,
        })
}

const DRIFT: f64 = 1e-5;

/// A constraint's translation.
enum Item {
    Constraints(Vec<cadrs_sketch::constraint::Constraint>),
    Dimension(DimensionKind, Option<f64>, bool),
    /// Not translated (why).
    No(String),
    /// Nothing to add (a coincidence cadrs's shared points already make).
    Nothing,
}

impl Importer<'_> {
    /// Draws FreeCAD sketch `name` (once): its cadrs feature.
    pub(crate) fn sketch(&mut self, name: &str) -> Result<FeatureId, String> {
        if let Some(d) = self.drawn.get(name) {
            return Ok(d.feature);
        }
        let (id, outcome) = self.draw_sketch(name)?;
        self.row(name, outcome);
        Ok(id)
    }

    fn draw_sketch(&mut self, name: &str) -> Result<(FeatureId, Outcome), String> {
        let doc = self.doc;
        let o: &Object = doc.object(name).ok_or("the sketch is not in the file")?;
        let sk = Sketch::of(o);
        let frame = Frame::of(&self.global(name));
        let label = o.label().to_string();
        let plane = self.plane_for(&frame, &label, self.attached_plane(o))?;
        let feature = FeatureId::new();
        run(
            &mut self.s,
            &AddSketch {
                element: self.el,
                feature,
                plane: Some(plane),
            },
        )?;
        self.rename(feature, &label);
        let mut d = Drawn {
            feature,
            frame,
            curves: HashMap::new(),
            points: HashMap::new(),
            centers: Vec::new(),
            axes: Vec::new(),
        };
        let mut notes: Vec<String> = Vec::new();
        let mut approximated = 0usize;
        let mut left = 0usize;
        for (i, g) in sk.geometry.iter().enumerate() {
            if g.internal != internal::NONE {
                // (an ellipse's axes, a B-spline's control polygon: FreeCAD's helpers, which
                // cadrs's curves carry themselves)
                continue;
            }
            match self.draw(&mut d, i as i32, g, g.construction) {
                Ok(true) => approximated += 1,
                Ok(false) => {}
                Err(_) => left += 1,
            }
        }
        // External geometry (projected edges of other features): drawn where FreeCAD
        // projected it, as construction geometry.
        let mut external = 0usize;
        for (k, g) in sk.external.iter().enumerate() {
            if let Some(g) = g {
                let geo = crate::reader::sketch::FIRST_EXTERNAL - k as i32;
                if self.draw(&mut d, geo, g, true).is_ok() {
                    external += 1;
                }
            }
        }
        if external > 0 {
            notes.push(format!(
                "{external} external edges drawn as construction geometry where FreeCAD projected them"
            ));
        }
        if approximated > 0 {
            notes.push(format!(
                "{approximated} curves (hyperbolas, rational or high-degree splines) drawn as splines through them"
            ));
        }
        if left > 0 {
            notes.push(format!("{left} curves not drawn"));
        }
        self.drawn.insert(name.to_string(), d.clone());
        let (skipped, mismatched) = self.constrain(name, o, &sk, &d);
        if !skipped.is_empty() {
            let mut why: Vec<(String, usize)> = Vec::new();
            for r in &skipped {
                match why.iter_mut().find(|(w, _)| w == r) {
                    Some((_, n)) => *n += 1,
                    None => why.push((r.clone(), 1)),
                }
            }
            let why: Vec<String> = why
                .into_iter()
                .map(|(w, n)| if n > 1 { format!("{n} × {w}") } else { w })
                .collect();
            notes.push(format!(
                "{} constraints left out: {}",
                skipped.len(),
                why.join(", ")
            ));
        }
        if mismatched > 0 {
            notes.push(format!(
                "{mismatched} dimensions show what the geometry measures, not FreeCAD's value"
            ));
        }
        // (the sketch's own stored shape is its curves: nothing to compare a sketch by)
        let outcome = if left > 0 {
            Outcome::Partial(notes.join("; "))
        } else if notes.is_empty() {
            Outcome::Built
        } else {
            Outcome::Partial(notes.join("; "))
        };
        Ok((feature, outcome))
    }

    /// The datum plane a sketch is attached to, when the import built it.
    fn attached_plane(&self, o: &Object) -> Option<cadrs_sketch::PlaneRef> {
        let l = o.link("AttachmentSupport").or_else(|| o.link("Support"))?;
        self.planes.get(&l.object).copied()
    }

    /// The new curve of an edit to sketch `f`, None when it made none.
    pub(crate) fn add_curve(
        &mut self,
        f: FeatureId,
        op: SketchOp,
    ) -> Result<Option<CurveId>, String> {
        let before: std::collections::HashSet<CurveId> = sketch_of(self, f)
            .map(|g| g.curves.keys().collect())
            .unwrap_or_default();
        run(
            &mut self.s,
            &EditSketch {
                element: self.el,
                feature: f,
                op,
            },
        )?;
        Ok(sketch_of(self, f).and_then(|g| g.curves.keys().find(|c| !before.contains(c))))
    }

    pub(crate) fn edit(&mut self, f: FeatureId, op: SketchOp) -> Result<(), String> {
        run(
            &mut self.s,
            &EditSketch {
                element: self.el,
                feature: f,
                op,
            },
        )
    }

    /// Draws one geometry: Ok(true) when it is drawn approximately (through points).
    fn draw(
        &mut self,
        d: &mut Drawn,
        geo: i32,
        g: &Geometry,
        construction: bool,
    ) -> Result<bool, String> {
        let f = d.feature;
        let own_point = |imp: &Importer, f: FeatureId, p: [f64; 2]| -> Option<PointId> {
            sketch_of(imp, f)?.point_at(v2(p), cadrs_sketch::MERGE_EPS)
        };
        let mut approx = false;
        match &g.curve {
            Curve::Point { at } => {
                self.edit(f, SketchOp::AddPoint { pos: v2(*at) })?;
                let p = own_point(self, f, *at).ok_or("the point was not drawn")?;
                for k in 1..=3 {
                    d.points.insert((geo, k), p);
                }
                if !construction && geo >= 0 {
                    d.centers.push(p);
                }
            }
            Curve::Line { start, end } => {
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddPolyline {
                            points: vec![v2(*start), v2(*end)],
                            closed: false,
                            construction,
                            label: "Add line",
                        },
                    )?
                    .ok_or("the line was not drawn")?;
                d.curves.insert(geo, c);
                if let Some((a, b)) = sketch_of(self, f).and_then(|s| s.curve_ends(c)) {
                    d.points.insert((geo, 1), a);
                    d.points.insert((geo, 2), b);
                }
                if construction && geo >= 0 {
                    d.axes.push(c);
                }
            }
            Curve::Circle { center, radius } => {
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddCircle {
                            center: v2(*center),
                            radius: *radius,
                            construction,
                        },
                    )?
                    .ok_or("the circle was not drawn")?;
                d.curves.insert(geo, c);
                if let Some(CurveKind::Circle { center, .. }) =
                    sketch_of(self, f).and_then(|s| s.curves.get(c).map(|x| x.kind))
                {
                    d.points.insert((geo, 3), center);
                    if !construction && geo >= 0 {
                        d.centers.push(center);
                    }
                }
            }
            Curve::Arc { center, .. } => {
                let (s, e) = (
                    g.curve
                        .point(PointPos::Start)
                        .ok_or("an arc without ends")?,
                    g.curve.point(PointPos::End).ok_or("an arc without ends")?,
                );
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddArc {
                            center: v2(*center),
                            start: v2(s),
                            end: v2(e),
                            construction,
                        },
                    )?
                    .ok_or("the arc was not drawn")?;
                d.curves.insert(geo, c);
                if let Some(CurveKind::Arc { center, start, end }) =
                    sketch_of(self, f).and_then(|s| s.curves.get(c).map(|x| x.kind))
                {
                    d.points.insert((geo, 1), start);
                    d.points.insert((geo, 2), end);
                    d.points.insert((geo, 3), center);
                    if !construction && geo >= 0 {
                        d.centers.push(center);
                    }
                }
            }
            Curve::Ellipse {
                center,
                major,
                minor,
                frame,
            } => {
                let m = frame.place(*center, *major, 0.0);
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddEllipse {
                            center: v2(*center),
                            major: v2(m),
                            minor: *minor,
                            construction,
                        },
                    )?
                    .ok_or("the ellipse was not drawn")?;
                d.curves.insert(geo, c);
                if let Some(CurveKind::Ellipse { center, .. }) =
                    sketch_of(self, f).and_then(|s| s.curves.get(c).map(|x| x.kind))
                {
                    d.points.insert((geo, 3), center);
                }
            }
            Curve::ArcOfEllipse {
                center,
                major,
                minor,
                frame,
                ..
            } => {
                let m = frame.place(*center, *major, 0.0);
                let (s, e) = (
                    g.curve
                        .point(PointPos::Start)
                        .ok_or("an arc without ends")?,
                    g.curve.point(PointPos::End).ok_or("an arc without ends")?,
                );
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddEllipseArc {
                            center: v2(*center),
                            major: v2(m),
                            minor: *minor,
                            start: v2(s),
                            end: v2(e),
                            construction,
                        },
                    )?
                    .ok_or("the elliptical arc was not drawn")?;
                d.curves.insert(geo, c);
                if let Some(CurveKind::EllipseArc {
                    center, start, end, ..
                }) = sketch_of(self, f).and_then(|s| s.curves.get(c).map(|x| x.kind))
                {
                    d.points.insert((geo, 1), start);
                    d.points.insert((geo, 2), end);
                    d.points.insert((geo, 3), center);
                }
            }
            Curve::ArcOfParabola {
                vertex,
                focal,
                frame,
                start,
                end,
            } => {
                // Exactly a quadratic Bézier, raised to cubic: x = t²/4f, y = t.
                let (t0, t1) = (*start, *end);
                let q = |u: f64, v: f64| v2(frame.place(*vertex, u, v));
                let p0 = (t0 * t0 / (4.0 * focal), t0);
                let p2 = (t1 * t1 / (4.0 * focal), t1);
                let p1 = (t0 * t1 / (4.0 * focal), (t0 + t1) / 2.0);
                let c1 = (
                    p0.0 + 2.0 / 3.0 * (p1.0 - p0.0),
                    p0.1 + 2.0 / 3.0 * (p1.1 - p0.1),
                );
                let c2 = (
                    p2.0 + 2.0 / 3.0 * (p1.0 - p2.0),
                    p2.1 + 2.0 / 3.0 * (p1.1 - p2.1),
                );
                let pts = [q(p0.0, p0.1), q(c1.0, c1.1), q(c2.0, c2.1), q(p2.0, p2.1)];
                self.bezier_curve(d, geo, f, &[pts], construction)?;
                // (FreeCAD's ends, counter-clockwise: the Bézier's ends are its own)
            }
            Curve::ArcOfHyperbola { start, end, .. } => {
                let pts: Vec<Vec2> = (0..=16)
                    .filter_map(|k| {
                        let t = start + (end - start) * f64::from(k) / 16.0;
                        g.curve.at(t).map(v2)
                    })
                    .collect();
                self.spline_through(d, geo, f, pts, construction)?;
                approx = true;
            }
            Curve::BSpline(b) => {
                let flat = b.flat().ok_or("a B-spline whose knots don't fit")?;
                let rational = flat.weights.iter().any(|w| (w - 1.0).abs() > 1e-12);
                let pts: Vec<Vec2> = flat.poles.iter().map(|p| v2(*p)).collect();
                let pieces = (!rational)
                    .then(|| bezier_pieces(flat.degree, &flat.knots, &pts))
                    .flatten()
                    .filter(|p| !p.is_empty());
                match pieces {
                    Some(pieces) => self.bezier_curve(d, geo, f, &pieces, construction)?,
                    None => {
                        let (lo, hi) = flat.domain();
                        let n = (8 * flat.poles.len()).clamp(16, 128);
                        let pts: Vec<Vec2> = (0..=n)
                            .map(|k| v2(flat.point(lo + (hi - lo) * k as f64 / n as f64)))
                            .collect();
                        self.spline_through(d, geo, f, pts, construction)?;
                        approx = true;
                    }
                }
            }
            Curve::Bezier { poles, weights } => {
                let rational = weights.iter().any(|w| (w - 1.0).abs() > 1e-12);
                let p: Vec<Vec2> = poles.iter().map(|x| v2(*x)).collect();
                let cubic = match (rational, p.len()) {
                    (false, 4) => Some([p[0], p[1], p[2], p[3]]),
                    (false, 3) => {
                        let l = |a: Vec2, b: Vec2, s: f64| {
                            Vec2::new(a.x + (b.x - a.x) * s, a.y + (b.y - a.y) * s)
                        };
                        Some([
                            p[0],
                            l(p[0], p[1], 2.0 / 3.0),
                            l(p[2], p[1], 2.0 / 3.0),
                            p[2],
                        ])
                    }
                    (false, 2) => {
                        let l = |a: Vec2, b: Vec2, s: f64| {
                            Vec2::new(a.x + (b.x - a.x) * s, a.y + (b.y - a.y) * s)
                        };
                        Some([
                            p[0],
                            l(p[0], p[1], 1.0 / 3.0),
                            l(p[0], p[1], 2.0 / 3.0),
                            p[1],
                        ])
                    }
                    _ => None,
                };
                match cubic {
                    Some(c) => self.bezier_curve(d, geo, f, &[c], construction)?,
                    None => {
                        // (de Casteljau, rational: through points)
                        let w: Vec<f64> = if weights.len() == p.len() {
                            weights.clone()
                        } else {
                            vec![1.0; p.len()]
                        };
                        let at = |t: f64| -> Vec2 {
                            let mut q: Vec<[f64; 3]> = p
                                .iter()
                                .zip(&w)
                                .map(|(x, w)| [x.x * w, x.y * w, *w])
                                .collect();
                            for r in 1..q.len() {
                                for j in 0..q.len() - r {
                                    q[j] = std::array::from_fn(|c| {
                                        (1.0 - t) * q[j][c] + t * q[j + 1][c]
                                    });
                                }
                            }
                            Vec2::new(q[0][0] / q[0][2], q[0][1] / q[0][2])
                        };
                        let pts: Vec<Vec2> = (0..=32).map(|k| at(f64::from(k) / 32.0)).collect();
                        self.spline_through(d, geo, f, pts, construction)?;
                        approx = true;
                    }
                }
            }
            Curve::Other { type_name } => return Err(format!("{type_name} is not drawn")),
        }
        Ok(approx)
    }

    /// A curve as cubic Bézier pieces joined end to end: its ends FreeCAD's start and end.
    fn bezier_curve(
        &mut self,
        d: &mut Drawn,
        geo: i32,
        f: FeatureId,
        pieces: &[[Vec2; 4]],
        construction: bool,
    ) -> Result<(), String> {
        let mut first = None;
        let mut last = None;
        for points in pieces {
            let c = self
                .add_curve(
                    f,
                    SketchOp::AddBezier {
                        points: *points,
                        construction,
                    },
                )?
                .ok_or("a Bézier piece was not drawn")?;
            first.get_or_insert(c);
            last = Some(c);
        }
        let (Some(first), Some(last)) = (first, last) else {
            return Err("no pieces".into());
        };
        d.curves.insert(geo, first);
        let s = sketch_of(self, f).ok_or("no sketch")?;
        if let Some((a, _)) = s.curve_ends(first) {
            d.points.insert((geo, 1), a);
        }
        if let Some((_, b)) = s.curve_ends(last) {
            d.points.insert((geo, 2), b);
        }
        Ok(())
    }

    /// A curve cadrs has no exact counterpart for: the spline through its points.
    fn spline_through(
        &mut self,
        d: &mut Drawn,
        geo: i32,
        f: FeatureId,
        points: Vec<Vec2>,
        construction: bool,
    ) -> Result<(), String> {
        let periodic = points.len() > 2 && points[0].distance(points[points.len() - 1]) < 1e-9;
        let mut points = points;
        if periodic {
            points.pop();
        }
        let c = self
            .add_curve(
                f,
                SketchOp::AddSpline {
                    points,
                    periodic,
                    start_tangent: None,
                    end_tangent: None,
                    construction,
                },
            )?
            .ok_or("the spline was not drawn")?;
        d.curves.insert(geo, c);
        if let Some((a, b)) = sketch_of(self, f).and_then(|s| s.curve_ends(c)) {
            d.points.insert((geo, 1), a);
            d.points.insert((geo, 2), b);
        }
        Ok(())
    }

    /// The sketch's constraints and dimensions, each kept only where it keeps the geometry:
    /// how many were left out, and how many dimensions show another value than FreeCAD's.
    fn constrain(
        &mut self,
        name: &str,
        o: &Object,
        sk: &Sketch,
        d: &Drawn,
    ) -> (Vec<String>, usize) {
        let f = d.feature;
        let mut skipped: Vec<String> = Vec::new();
        let kind_of = |i: usize| {
            sk.constraints
                .get(i)
                .map_or("a constraint".to_string(), |c| c.kind.name())
        };
        let mut mismatched = 0usize;
        let pr = |g: GeoRef| -> Option<PointRef> {
            if g.geo == crate::reader::sketch::H_AXIS && g.pos == PointPos::Start {
                return Some(PointRef::Origin);
            }
            d.points
                .get(&(g.geo, g.pos.index()))
                .map(|&p| PointRef::Point(p))
        };
        let cr = |g: GeoRef| -> Option<CurveRef> {
            match g.geo {
                crate::reader::sketch::H_AXIS => Some(CurveRef::XAxis),
                crate::reader::sketch::V_AXIS => Some(CurveRef::YAxis),
                n => d.curves.get(&n).map(|&c| CurveRef::Curve(c)),
            }
        };
        let geometry = sketch_of(self, f).unwrap_or_default();
        let ends = |c: CurveRef| -> Option<(PointId, PointId)> {
            match c {
                CurveRef::Curve(c) => geometry.curve_ends(c),
                _ => None,
            }
        };
        let is_line = |c: CurveRef| -> bool {
            match c {
                CurveRef::Curve(c) => matches!(
                    geometry.curves.get(c).map(|x| x.kind),
                    Some(CurveKind::Line { .. })
                ),
                _ => true,
            }
        };
        let is_round = |c: CurveRef| -> Option<CurveId> {
            match c {
                CurveRef::Curve(c) => matches!(
                    geometry.curves.get(c).map(|x| x.kind),
                    Some(CurveKind::Circle { .. } | CurveKind::Arc { .. })
                )
                .then_some(c),
                _ => None,
            }
        };
        use ConstraintOf as C;
        let mut items: Vec<(usize, Item)> = Vec::new();
        for (idx, c) in sk.constraints.iter().enumerate() {
            if !c.active {
                continue;
            }
            let (a, b, t) = (c.first, c.second, c.third);
            let set = |g: GeoRef| !g.is_undef();
            let point_or_curve = |g: GeoRef| g.pos != PointPos::None;
            let item = match c.kind {
                ConstraintType::Coincident => match (pr(a), pr(b)) {
                    (Some(x), Some(y)) if x == y => Item::Nothing,
                    (Some(x), Some(y)) => Item::Constraints(vec![C::Coincident(x, y)]),
                    _ => Item::No("a coincidence of points not drawn".into()),
                },
                ConstraintType::Horizontal | ConstraintType::Vertical => {
                    let orient = if set(b) && point_or_curve(a) {
                        pr(a).zip(pr(b)).map(|(x, y)| Orient::Points(x, y))
                    } else {
                        cr(a).map(Orient::Line)
                    };
                    match orient {
                        Some(o) if c.kind == ConstraintType::Horizontal => {
                            Item::Constraints(vec![C::Horizontal(o)])
                        }
                        Some(o) => Item::Constraints(vec![C::Vertical(o)]),
                        None => Item::No("its geometry is not drawn".into()),
                    }
                }
                ConstraintType::Parallel => match (cr(a), cr(b)) {
                    (Some(x), Some(y)) => Item::Constraints(vec![C::Parallel(x, y)]),
                    _ => Item::No("its geometry is not drawn".into()),
                },
                ConstraintType::Perpendicular | ConstraintType::Tangent => {
                    if set(t) {
                        Item::No("an angle via a point".into())
                    } else {
                        match (cr(a), cr(b)) {
                            (Some(x), Some(y)) => {
                                let mut v = vec![if c.kind == ConstraintType::Tangent {
                                    C::Tangent(x, y)
                                } else {
                                    C::Perpendicular(x, y)
                                }];
                                // (at their ends, or a point of one on the other)
                                match (point_or_curve(a), point_or_curve(b)) {
                                    (true, true) => {
                                        if let (Some(p), Some(q)) = (pr(a), pr(b))
                                            && p != q
                                        {
                                            v.push(C::Coincident(p, q));
                                        }
                                    }
                                    (true, false) => {
                                        if let Some(p) = pr(a) {
                                            v.push(C::PointOnCurve(p, y));
                                        }
                                    }
                                    (false, true) => {
                                        if let Some(q) = pr(b) {
                                            v.push(C::PointOnCurve(q, x));
                                        }
                                    }
                                    (false, false) => {}
                                }
                                Item::Constraints(v)
                            }
                            _ => Item::No("its geometry is not drawn".into()),
                        }
                    }
                }
                ConstraintType::Equal => match (cr(a), cr(b)) {
                    (Some(x), Some(y)) => Item::Constraints(vec![C::Equal(x, y)]),
                    _ => Item::No("its geometry is not drawn".into()),
                },
                ConstraintType::PointOnObject => match (pr(a), cr(b)) {
                    (Some(p), Some(x)) => Item::Constraints(vec![C::PointOnCurve(p, x)]),
                    _ => Item::No("its geometry is not drawn".into()),
                },
                ConstraintType::Symmetric => match (pr(a), pr(b)) {
                    (Some(p), Some(q)) if !point_or_curve(t) => match cr(t) {
                        Some(l) => Item::Constraints(vec![C::SymmetricPoints(p, q, l)]),
                        None => Item::No("its axis is not drawn".into()),
                    },
                    (Some(p), Some(q)) => match pr(t) {
                        Some(m) => Item::Constraints(vec![C::Center(m, p, q)]),
                        None => Item::No("its centre is not drawn".into()),
                    },
                    _ => Item::No("its points are not drawn".into()),
                },
                ConstraintType::Block => match cr(a) {
                    Some(x) => Item::Constraints(vec![C::FixCurve(x)]),
                    None => Item::No("its geometry is not drawn".into()),
                },
                ConstraintType::InternalAlignment => Item::Nothing,
                ConstraintType::Radius | ConstraintType::Diameter => match cr(a).and_then(is_round)
                {
                    Some(curve) => Item::Dimension(
                        if c.kind == ConstraintType::Radius {
                            DimensionKind::Radius { curve }
                        } else {
                            DimensionKind::Diameter { curve }
                        },
                        Some(c.value),
                        c.driving,
                    ),
                    None => Item::No("a radius of a curve that isn't a circle or an arc".into()),
                },
                ConstraintType::Distance => {
                    let k = match (point_or_curve(a), set(b), point_or_curve(b)) {
                        // a line's length
                        (false, false, _) => cr(a)
                            .and_then(ends)
                            .map(|(p, q)| DimensionKind::Aligned { a: p, b: q }),
                        (true, true, true) => match (pr(a), pr(b)) {
                            (Some(PointRef::Point(p)), Some(PointRef::Point(q))) => {
                                Some(DimensionKind::Aligned { a: p, b: q })
                            }
                            (Some(PointRef::Origin), Some(PointRef::Point(q)))
                            | (Some(PointRef::Point(q)), Some(PointRef::Origin)) => {
                                Some(DimensionKind::OriginAligned { p: q })
                            }
                            _ => None,
                        },
                        (true, true, false) => match (pr(a), cr(b)) {
                            (Some(p), Some(l)) if is_line(l) => {
                                Some(DimensionKind::PointLine { p, line: l })
                            }
                            (Some(p), Some(l)) => {
                                is_round(l).map(|circle| DimensionKind::PointCircle {
                                    p,
                                    circle,
                                    far: false,
                                })
                            }
                            _ => None,
                        },
                        (false, true, false) => match (cr(a), cr(b)) {
                            (Some(x), Some(y)) => match (is_round(x), is_round(y)) {
                                (Some(p), Some(q)) => Some(DimensionKind::CircleCircle {
                                    a: p,
                                    b: q,
                                    far_a: false,
                                    far_b: false,
                                    axis: None,
                                }),
                                (None, Some(q)) => Some(DimensionKind::LineCircle {
                                    line: x,
                                    circle: q,
                                    far: false,
                                }),
                                (Some(p), None) => Some(DimensionKind::LineCircle {
                                    line: y,
                                    circle: p,
                                    far: false,
                                }),
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    match k {
                        Some(k) => Item::Dimension(k, Some(c.value), c.driving),
                        None => {
                            Item::No("a distance between geometry cadrs doesn't dimension".into())
                        }
                    }
                }
                ConstraintType::DistanceX | ConstraintType::DistanceY => {
                    let horizontal = c.kind == ConstraintType::DistanceX;
                    let pair = if !point_or_curve(a) {
                        cr(a)
                            .and_then(ends)
                            .map(|(p, q)| (PointRef::Point(p), PointRef::Point(q)))
                    } else if set(b) {
                        pr(a).zip(pr(b))
                    } else {
                        pr(a).map(|p| (PointRef::Origin, p))
                    };
                    let k = match pair {
                        Some((PointRef::Point(p), PointRef::Point(q))) => Some(if horizontal {
                            DimensionKind::Horizontal { a: p, b: q }
                        } else {
                            DimensionKind::Vertical { a: p, b: q }
                        }),
                        // (from the origin: the distance from the other axis)
                        Some((PointRef::Origin, p)) | Some((p, PointRef::Origin)) => {
                            Some(DimensionKind::PointLine {
                                p,
                                line: if horizontal {
                                    CurveRef::YAxis
                                } else {
                                    CurveRef::XAxis
                                },
                            })
                        }
                        _ => None,
                    };
                    match k {
                        Some(k) => Item::Dimension(k, Some(c.value.abs()), c.driving),
                        None => Item::No("its points are not drawn".into()),
                    }
                }
                ConstraintType::Angle => {
                    if set(t) || point_or_curve(a) {
                        Item::No("an angle via a point, or an arc's sweep".into())
                    } else {
                        let pair = if set(b) {
                            cr(a).zip(cr(b))
                        } else {
                            cr(a).map(|x| (CurveRef::XAxis, x))
                        };
                        match pair {
                            Some((x, y)) => Item::Dimension(
                                DimensionKind::Angle {
                                    a: x,
                                    b: y,
                                    flip_a: false,
                                    flip_b: false,
                                    ccw: None,
                                },
                                Some(c.value.to_degrees()),
                                c.driving,
                            ),
                            None => Item::No("its lines are not drawn".into()),
                        }
                    }
                }
                ConstraintType::SnellsLaw
                | ConstraintType::Weight
                | ConstraintType::Group
                | ConstraintType::Text
                | ConstraintType::None
                | ConstraintType::Other(_) => {
                    Item::No(format!("{} has no cadrs counterpart", c.kind.name()))
                }
            };
            items.push((idx, item));
        }
        // The constraints together, else one at a time; each kept only where it keeps the
        // geometry where FreeCAD solved it.
        let constraints: Vec<(usize, Vec<_>)> = items
            .iter()
            .filter_map(|(i, x)| match x {
                Item::Constraints(v) => Some((*i, v.clone())),
                _ => None,
            })
            .collect();
        let all: Vec<_> = constraints.iter().flat_map(|(_, v)| v.clone()).collect();
        if !all.is_empty() && !self.constraint_kept(f, all) {
            for (i, v) in &constraints {
                if !self.constraint_kept(f, v.clone()) {
                    skipped.push(format!("{} would move what FreeCAD solved", kind_of(*i)));
                }
            }
        }
        for (i, x) in &items {
            if let Item::No(why) = x {
                skipped.push(format!("{} ({why})", kind_of(*i)));
            }
        }
        // The dimensions, one at a time, at FreeCAD's value where the geometry measures it.
        for (idx, x) in items {
            let Item::Dimension(kind, want, driving) = x else {
                continue;
            };
            match self.dimension(name, o, sk, f, idx, kind, want, driving) {
                Some(true) => {}
                Some(false) => mismatched += 1,
                None => skipped.push(format!("{} would move what FreeCAD solved", kind_of(idx))),
            }
        }
        (skipped, mismatched)
    }

    /// Adds `constraints` to sketch `f`, kept only when the geometry stays where it was.
    fn constraint_kept(
        &mut self,
        f: FeatureId,
        constraints: Vec<cadrs_sketch::constraint::Constraint>,
    ) -> bool {
        let Some(before) = sketch_of(self, f) else {
            return false;
        };
        let (pts, rs) = (snapshot(&before), radii(&before));
        if self
            .edit(
                f,
                SketchOp::AddConstraint {
                    constraints,
                    label: "Constraint",
                },
            )
            .is_err()
        {
            return false;
        }
        if sketch_of(self, f).is_some_and(|after| kept(&pts, &rs, &after, DRIFT)) {
            return true;
        }
        self.s.undo();
        false
    }

    /// Adds a dimension: Some(true) at FreeCAD's value, Some(false) at what the geometry
    /// measures (FreeCAD's reading of it differs), None when it would move the geometry.
    #[allow(clippy::too_many_arguments)]
    fn dimension(
        &mut self,
        name: &str,
        o: &Object,
        sk: &Sketch,
        f: FeatureId,
        idx: usize,
        kind: DimensionKind,
        want: Option<f64>,
        driving: bool,
    ) -> Option<bool> {
        let before = sketch_of(self, f)?;
        // (an angle's rays: the flips whose angle is FreeCAD's)
        let kinds: Vec<DimensionKind> = match kind {
            DimensionKind::Angle { a, b, .. } => {
                [(false, false), (true, false), (false, true), (true, true)]
                    .into_iter()
                    .map(|(fa, fb)| DimensionKind::Angle {
                        a,
                        b,
                        flip_a: fa,
                        flip_b: fb,
                        ccw: None,
                    })
                    .collect()
            }
            k => vec![k],
        };
        let measured: Vec<(DimensionKind, f64)> = kinds
            .iter()
            .filter_map(|k| cadrs_sketch::dimension::measure(&before, *k).map(|v| (*k, v)))
            .collect();
        let (kind, value, exact) = match want {
            Some(w) => match measured
                .iter()
                .find(|(_, v)| (v - w).abs() <= 1e-6 * w.abs().max(1.0))
            {
                Some((k, v)) => (*k, *v, true),
                None => {
                    let (k, v) = *measured.first()?;
                    (k, v, false)
                }
            },
            None => {
                let (k, v) = *measured.first()?;
                (k, v, true)
            }
        };
        let (pts, rs) = (snapshot(&before), radii(&before));
        let keys: std::collections::HashSet<DimensionId> = before.dimensions.keys().collect();
        let mut dim = Dimension::new(kind, value, 8.0);
        dim.driven = !driving;
        self.edit(
            f,
            SketchOp::SetDimension {
                dimension: dim,
                moves: Vec::new(),
                radii: Vec::new(),
            },
        )
        .ok()?;
        let after = sketch_of(self, f)?;
        if !kept(&pts, &rs, &after, DRIFT) {
            self.s.undo();
            return None;
        }
        let id = after.dimensions.keys().find(|k| !keys.contains(k))?;
        // Its expression: the variable made for it (other expressions name it), else its own.
        let e = self
            .params
            .constraint_var(name, idx)
            .map(|v| format!("#{v}"))
            .or_else(|| {
                let c = sk.constraints.get(idx)?;
                let path = if c.name.is_empty() {
                    format!("Constraints[{idx}]")
                } else {
                    format!("Constraints.{}", c.name)
                };
                match self.params.bound(self.doc, o, &path) {
                    Some(Ok(e)) => Some(e),
                    Some(Err(text)) => {
                        self.report.notes.push(format!(
                            "{}: \"{text}\" has no cadrs counterpart: its value taken",
                            o.label()
                        ));
                        None
                    }
                    None => None,
                }
            });
        if let Some(e) = e
            && driving
        {
            let _ = self.edit(f, SketchOp::SetDimensionExpr { id, expr: Some(e) });
            // (the expression's value must keep the geometry too)
            if !sketch_of(self, f).is_some_and(|s| kept(&pts, &rs, &s, 1e-4)) {
                self.s.undo();
            }
        }
        Some(exact)
    }
}
