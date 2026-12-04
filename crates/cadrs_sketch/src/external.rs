//! Geometry outside the sketch to snap, constrain and dimension to (`docs/IDEAS_TRACING.md`,
//! issue #509).
//!
//! A sketch on a part face has that plane's part edges as imprints, each linked to its edge
//! ([`crate::Imprint::link`]). [`External::of`] makes a copy of the sketch with those edges
//! added as construction curves, so inference ([`crate::infer`]) snaps to their ends, centres,
//! midpoints and bodies like to the sketch's own geometry. [`External::with`] adds further
//! references the same way: another sketch's curves and points and part edges and corners, as
//! they project onto the sketch plane (Onshape constrains to them without Use). The copy is
//! only for snapping and picking: the references are not in the sketch.
//!
//! [`External::commit`] turns an edit made against the copy into one for the sketch: the
//! outside geometry the new geometry touches is used first (construction, linked, fixed: it
//! follows its source), and constraints that refer to the copy's curves refer to the used ones
//! instead. A point that is a reference of its own (another sketch's point, a part corner) is
//! used as that point alone, not the curve it ends. [`External::fit_op`] does the same for a
//! constraint tool's picks, and [`External::dimension_uses`] for the Dimension tool.

use std::collections::HashMap;

use crate::constraint::{CurveSpec, PointSpec};
use crate::ops::SketchOp;
use crate::projection::Projected;
use crate::{ConstraintOf, CurveId, CurveKind, ImprintShape, Link, PointId, Sketch, Vec2};

/// A sketch with its snappable part edges added (see the module docs).
#[derive(Debug, Clone)]
pub struct External {
    /// The sketch and the edges, as construction curves.
    pub sketch: Sketch,
    /// The added curves: the shape to use and the edge it links to.
    curves: HashMap<CurveId, (Projected, Link)>,
    /// The added points that are references of their own (another sketch's point, a part
    /// corner): the link each is used by.
    points: HashMap<PointId, Link>,
}

fn projected(shape: ImprintShape) -> Projected {
    match shape {
        ImprintShape::Line(a, b) => Projected::Line(a, b),
        ImprintShape::Circle(c, r) => Projected::Circle(c, r),
        ImprintShape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            let at = |t: f64| center + Vec2::new(t.cos(), t.sin()) * radius;
            Projected::Arc {
                center,
                start: at(start_angle),
                end: at(start_angle + sweep),
            }
        }
        ImprintShape::Ellipse {
            center,
            major,
            minor,
        } => Projected::Ellipse {
            center,
            major,
            minor,
        },
    }
}

impl External {
    /// The sketch with the linked imprints it hasn't used yet; `None` when there are none.
    pub fn of(s: &Sketch) -> Option<Self> {
        Self::with(s, &[])
    }

    /// [`Self::of`], with `refs` too: geometry outside the sketch as it projects onto the
    /// sketch plane, each with its link. A point ([`Projected::Point`], with a link that
    /// [`Link::is_point`]) is added where no point is yet (the sketch's own points and the
    /// origin win); curves share the points at their ends. Links the sketch uses already are
    /// left out (the used geometry is in the sketch). `None` when nothing is added.
    pub fn with(s: &Sketch, refs: &[(Projected, Link)]) -> Option<Self> {
        let mut seen: std::collections::HashSet<Link> = s
            .constraints
            .values()
            .filter_map(|c| match *c {
                ConstraintOf::Use(_, l) | ConstraintOf::Pierce(_, l) => Some(l),
                _ => None,
            })
            .collect();
        let mut ext = Self {
            sketch: s.clone(),
            curves: HashMap::new(),
            points: HashMap::new(),
        };
        for im in &s.imprint {
            if let Some(link) = im.link
                && seen.insert(link)
            {
                ext.add_curve(projected(im.shape), link);
            }
        }
        // Points first, so the curves that end on them share them.
        for (shape, link) in refs {
            if let Projected::Point(at) = *shape
                && link.is_point()
                && !seen.contains(link)
                && at.length() > crate::MERGE_EPS
                && ext.sketch.point_at(at, crate::MERGE_EPS).is_none()
            {
                seen.insert(*link);
                let p = ext.sketch.add_point(at);
                ext.points.insert(p, *link);
            }
        }
        for (shape, link) in refs {
            if !matches!(shape, Projected::Point(_)) && !link.is_point() && seen.insert(*link) {
                ext.add_curve(shape.clone(), *link);
            }
        }
        (!ext.curves.is_empty() || !ext.points.is_empty()).then_some(ext)
    }

    /// Adds a reference curve to the copy (kinds inference can snap to; others are left out).
    fn add_curve(&mut self, shape: Projected, link: Link) {
        if shape.degenerate() {
            return;
        }
        let sketch = &mut self.sketch;
        // Edges meeting at a vertex share its point (one snap target there).
        let kind = match shape {
            Projected::Line(a, b) => CurveKind::Line {
                a: sketch.ensure_point(a),
                b: sketch.ensure_point(b),
            },
            Projected::Circle(c, radius) => CurveKind::Circle {
                center: sketch.ensure_point(c),
                radius,
            },
            Projected::Arc { center, start, end } => CurveKind::Arc {
                center: sketch.ensure_point(center),
                start: sketch.ensure_point(start),
                end: sketch.ensure_point(end),
            },
            // (Its major point is a handle of its own, not a snap target shared.)
            Projected::Ellipse {
                center,
                major,
                minor,
            } => CurveKind::Ellipse {
                center: sketch.ensure_point(center),
                major: sketch.add_point(major),
                minor,
            },
            _ => return,
        };
        let id = sketch.curves.insert(crate::Curve {
            kind,
            construction: true,
        });
        self.curves.insert(id, (shape, link));
    }

    /// True for a curve that is a part edge (not in the sketch).
    pub fn is_edge(&self, c: CurveId) -> bool {
        self.curves.contains_key(&c)
    }

    /// The part edges through a point of the copy.
    fn edges_at(&self, p: PointId) -> impl Iterator<Item = CurveId> + '_ {
        self.curves
            .keys()
            .copied()
            .filter(move |k| self.sketch.curve_points(*k).contains(&p))
    }

    /// What to use for a point of the copy that is not one of the sketch's: the point itself
    /// when it is a reference of its own (another sketch's point, a part corner), else a part
    /// edge that ends there. `None` for the sketch's own points.
    fn source(&self, base: &Sketch, p: PointId) -> Option<(Projected, Link)> {
        if base.points.contains_key(p) || !self.sketch.points.contains_key(p) {
            return None;
        }
        if let Some(link) = self.points.get(&p) {
            return Some((Projected::Point(self.sketch.pos(p)), *link));
        }
        self.curves.get(&self.edges_at(p).next()?).cloned()
    }

    /// True for a point or curve of the copy that is outside the sketch.
    pub fn is_outside(&self, base: &Sketch, e: crate::SketchEntity) -> bool {
        match e {
            crate::SketchEntity::Point(p) => self.source(base, p).is_some(),
            crate::SketchEntity::Curve(c) => self.is_edge(c),
            _ => false,
        }
    }

    /// The point of `used` (the sketch with its source used) that the copy's outside point `p`
    /// is.
    fn used_point(&self, used: &Sketch, p: PointId) -> Option<PointId> {
        if let Some(link) = self.points.get(&p) {
            return used.linked_point(*link);
        }
        let at = self.sketch.pos(p);
        self.edges_at(p).find_map(|e| {
            let k = used.linked_curve(self.curves.get(&e)?.1)?;
            used.curve_points(k)
                .into_iter()
                .find(|q| used.pos(*q).distance(at) <= crate::MERGE_EPS)
        })
    }

    /// What a constraint tool does with picks made on the copy
    /// ([`crate::constraint::fit_op`]): the outside geometry among them is used first
    /// (construction, linked), and the constraints refer to the used geometry, as one edit of
    /// `base`, the sketch the copy was made from. `at` places part vertices picked as links.
    pub fn fit_op(
        &self,
        base: &Sketch,
        kind: crate::ConstraintKind,
        sel: &[crate::SketchEntity],
        at: impl Fn(Link) -> Option<Vec2>,
    ) -> crate::constraint::FitOp {
        use crate::SketchEntity as E;
        use crate::constraint::FitOp;
        let mut items: Vec<(Projected, Link)> = Vec::new();
        let mut outside = false;
        for e in sel {
            let item = match *e {
                E::Curve(c) if self.is_edge(c) => self.curves.get(&c).cloned(),
                E::Point(p) => self.source(base, p),
                E::Link(l) if base.linked_point(l).is_none() => match at(l) {
                    Some(p) => Some((Projected::Point(p), l)),
                    None => return FitOp::Invalid,
                },
                _ => None,
            };
            outside |= self.is_outside(base, *e);
            if let Some(item) = item
                && !items.iter().any(|(_, l)| *l == item.1)
            {
                items.push(item);
            }
        }
        if !outside {
            return crate::constraint::fit_op(kind, base, sel, at);
        }
        crate::constraint::fit_using(kind, base, items, |used| {
            sel.iter()
                .map(|e| match *e {
                    E::Curve(c) if self.is_edge(c) => {
                        used.linked_curve(self.curves.get(&c)?.1).map(E::Curve)
                    }
                    E::Point(p) if self.source(base, p).is_some() => {
                        self.used_point(used, p).map(E::Point)
                    }
                    e => Some(e),
                })
                .collect()
        })
    }

    /// The edit `op`, made against [`Self::sketch`], for `base` (the sketch the copy was made
    /// from): the part edges it touches are used first, and its constraints refer to them.
    /// Anything else is returned as it is.
    pub fn commit(&self, base: &Sketch, op: SketchOp) -> SketchOp {
        // Which edges it touches: try it on the copy (without solving).
        let mut trial = self.sketch.clone();
        let mut needed: Vec<(Projected, Link)> = Vec::new();
        let need = |item: Option<(Projected, Link)>, needed: &mut Vec<(Projected, Link)>| {
            if let Some(item) = item
                && !needed.iter().any(|(_, l)| *l == item.1)
            {
                needed.push(item);
            }
        };
        // A point placed on an edge's point is that point (the edge's, once used).
        let mut on_edge_points: Vec<Vec2> = Vec::new();
        visit(&op, &mut |o| {
            if let SketchOp::AddPoint { pos } = o
                && let Some(p) = self.sketch.point_at(*pos, crate::MERGE_EPS)
                && let Some(item) = self.source(base, p)
            {
                on_edge_points.push(*pos);
                need(Some(item), &mut needed);
            }
        });
        let op = if on_edge_points.is_empty() {
            op
        } else {
            without_points(op, &on_edge_points)
        };
        if op.apply_raw(&mut trial).is_ok() {
            for k in trial.curves.keys() {
                if self.sketch.curves.contains_key(k) {
                    continue;
                }
                for p in trial.curve_points(k) {
                    need(self.source(base, p), &mut needed);
                }
            }
            for (k, c) in &trial.constraints {
                if self.sketch.constraints.contains_key(k) {
                    continue;
                }
                for r in c.curves() {
                    if let crate::CurveRef::Curve(e) = r {
                        need(self.curves.get(&e).cloned(), &mut needed);
                    }
                }
                for r in c.points() {
                    if let crate::PointRef::Point(p) = r {
                        need(self.source(base, p), &mut needed);
                    }
                }
            }
        }
        if needed.is_empty() {
            return op;
        }
        let items = needed;
        let op = self.rewrite(base, op);
        match op {
            SketchOp::Batch(ops) if ops.is_empty() => SketchOp::UseConstruction { items },
            SketchOp::Batch(mut ops) => {
                ops.insert(0, SketchOp::UseConstruction { items });
                SketchOp::Batch(ops)
            }
            op => SketchOp::Batch(vec![SketchOp::UseConstruction { items }, op]),
        }
    }

    /// The part edges a dimension made against [`Self::sketch`] measures, or whose ends it
    /// measures from, to use (construction, linked) before it goes into `base`, the sketch the
    /// copy was made from. Empty when it measures only the sketch's own geometry.
    pub fn dimension_uses(
        &self,
        base: &Sketch,
        d: &crate::DimensionKind,
    ) -> Vec<(Projected, Link)> {
        let mut items: Vec<(Projected, Link)> = Vec::new();
        let found = d
            .curves()
            .into_iter()
            .filter_map(|c| self.curves.get(&c).cloned())
            .chain(d.points().into_iter().filter_map(|p| self.source(base, p)));
        for item in found {
            if !items.iter().any(|(_, l)| *l == item.1) {
                items.push(item);
            }
        }
        items
    }

    /// A dimension made against [`Self::sketch`], for `used`: `base` (the sketch the copy was
    /// made from) after the edges of [`Self::dimension_uses`] were used. Part edges become the
    /// used curves linked to them, and their ends the used curves' points there. `None` if an
    /// edge it measures wasn't used.
    pub fn relinked_dimension(
        &self,
        base: &Sketch,
        used: &Sketch,
        d: crate::DimensionKind,
    ) -> Option<crate::DimensionKind> {
        let cv = |c: CurveId| {
            if !self.is_edge(c) {
                return Some(c);
            }
            used.linked_curve(self.curves.get(&c)?.1)
        };
        let pt = |p: PointId| {
            if self.source(base, p).is_none() {
                return Some(p);
            }
            self.used_point(used, p)
        };
        d.map_ids(pt, cv)
    }

    /// `op` with its constraints' references to outside geometry by link (the points of a
    /// used edge by where they are).
    fn rewrite(&self, base: &Sketch, op: SketchOp) -> SketchOp {
        match op {
            SketchOp::Batch(ops) => {
                SketchOp::Batch(ops.into_iter().map(|o| self.rewrite(base, o)).collect())
            }
            SketchOp::AddConstraints(specs) => SketchOp::AddConstraints(
                specs
                    .into_iter()
                    .map(|c| {
                        c.map(
                            |r| {
                                Some(match r {
                                    PointSpec::Point(p) if self.source(base, p).is_some() => {
                                        match self.points.get(&p) {
                                            Some(link) => PointSpec::Linked(*link),
                                            None => PointSpec::At(self.sketch.pos(p)),
                                        }
                                    }
                                    r => r,
                                })
                            },
                            |r| {
                                Some(match r {
                                    CurveSpec::Id(k) => match self.curves.get(&k) {
                                        Some((_, link)) => CurveSpec::Linked(*link),
                                        None => r,
                                    },
                                    r => r,
                                })
                            },
                        )
                        .unwrap_or(c)
                    })
                    .collect(),
            ),
            op => op,
        }
    }
}

/// Calls `f` for `op` and the edits inside it.
fn visit(op: &SketchOp, f: &mut impl FnMut(&SketchOp)) {
    f(op);
    if let SketchOp::Batch(ops) = op {
        for o in ops {
            visit(o, f);
        }
    }
}

/// `op` without its points added at `at` (the used edges bring them).
fn without_points(op: SketchOp, at: &[Vec2]) -> SketchOp {
    match op {
        SketchOp::Batch(ops) => SketchOp::Batch(
            ops.into_iter()
                .filter(|o| !matches!(o, SketchOp::AddPoint { pos } if at.contains(pos)))
                .map(|o| without_points(o, at))
                .collect(),
        ),
        SketchOp::AddPoint { pos } if at.contains(&pos) => SketchOp::Batch(Vec::new()),
        op => op,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeName, FaceName, Imprint, synthetic_curve};

    fn link(i: u32) -> Link {
        let f = FaceName::new(
            uuid::Uuid::nil(),
            crate::FaceOrigin::Cap {
                region: 0,
                end: false,
            },
        );
        Link::Edge {
            feature: uuid::Uuid::nil(),
            edge: EdgeName::new(f, f, i),
        }
    }

    /// A sketch on a 40 × 40 face with a hole of radius 5 at (20, 20).
    fn face() -> Sketch {
        let mut s = Sketch::new();
        let c = [
            Vec2::new(0.0, 0.0),
            Vec2::new(40.0, 0.0),
            Vec2::new(40.0, 40.0),
            Vec2::new(0.0, 40.0),
        ];
        s.imprint = (0..4)
            .map(|i| Imprint {
                id: synthetic_curve(1, i as u32),
                shape: ImprintShape::Line(c[i], c[(i + 1) % 4]),
                link: Some(link(i as u32)),
            })
            .collect();
        s.imprint.push(Imprint {
            id: synthetic_curve(1, 4),
            shape: ImprintShape::Circle(Vec2::new(20.0, 20.0), 5.0),
            link: Some(link(4)),
        });
        s
    }

    fn uses(s: &Sketch) -> usize {
        s.constraints
            .values()
            .filter(|c| matches!(c, ConstraintOf::Use(..)))
            .count()
    }

    #[test]
    fn a_line_tangent_to_an_imprinted_ellipse_uses_it() {
        // A face's elliptical edge (a cylinder cut at a slant): 12 along y, 10 across.
        let mut base = Sketch::new();
        base.imprint.push(Imprint {
            id: synthetic_curve(1, 0),
            shape: ImprintShape::Ellipse {
                center: Vec2::new(0.0, 0.0),
                major: Vec2::new(0.0, 12.0),
                minor: 10.0,
            },
            link: Some(link(0)),
        });
        let ext = External::of(&base).unwrap();
        let ellipse = ext
            .curves
            .iter()
            .find(|(_, (p, _))| matches!(p, Projected::Ellipse { .. }))
            .map(|(k, _)| *k)
            .unwrap();
        // A line up from the end of its minor axis, on it and tangent to it, without a Use.
        let (a, b) = (Vec2::new(10.0, 0.0), Vec2::new(10.0, 30.0));
        let op = SketchOp::Batch(vec![
            SketchOp::AddPolyline {
                points: vec![a, b],
                closed: false,
                construction: false,
                label: "Add line",
            },
            SketchOp::AddConstraints(vec![
                ConstraintOf::PointOnCurve(PointSpec::At(a), CurveSpec::Id(ellipse)),
                ConstraintOf::Tangent(CurveSpec::Between(a, b), CurveSpec::Id(ellipse)),
            ]),
        ]);
        let mut s = base.clone();
        ext.commit(&base, op).apply(&mut s).unwrap();
        // The ellipse is used (construction, linked) and both constraints refer to it.
        assert_eq!(uses(&s), 1);
        let used = s
            .curves
            .iter()
            .find(|(_, c)| matches!(c.kind, CurveKind::Ellipse { .. }))
            .map(|(k, c)| (k, c.construction))
            .unwrap();
        assert!(used.1);
        let on_it = |c: &ConstraintOf<_, _>| -> bool {
            format!("{c:?}").contains(&format!("{:?}", used.0))
        };
        assert_eq!(
            s.constraints
                .values()
                .filter(|c| matches!(
                    c,
                    ConstraintOf::PointOnCurve(..) | ConstraintOf::Tangent(..)
                ) && on_it(c))
                .count(),
            2
        );
    }

    #[test]
    fn a_line_from_a_hole_centre_to_a_corner_uses_both_edges() {
        let base = face();
        let ext = External::of(&base).unwrap();
        // The corner is shared by two edges: one snap point.
        assert_eq!(ext.sketch.curves.len(), 5);
        assert_eq!(ext.sketch.points.len(), 5);
        let op = SketchOp::AddPolyline {
            points: vec![Vec2::new(20.0, 20.0), Vec2::new(40.0, 40.0)],
            closed: false,
            construction: false,
            label: "Add line",
        };
        let op = ext.commit(&base, op);
        assert_eq!(op.label(), "Add line");
        let mut s = base.clone();
        op.apply(&mut s).unwrap();
        // The circle and one edge at the corner, both construction; the line shares their
        // points, which the links fix.
        assert_eq!(uses(&s), 2);
        assert_eq!(s.curves.values().filter(|c| c.construction).count(), 2);
        let line = s.curves.values().find(|c| !c.construction).unwrap();
        let CurveKind::Line { a, b } = line.kind else {
            panic!()
        };
        assert_eq!(s.curves_at(a).count(), 2);
        assert_eq!(s.curves_at(b).count(), 2);
        // Used edges are no longer offered.
        assert_eq!(External::of(&s).unwrap().curves.len(), 3);
    }

    #[test]
    fn a_point_on_an_edge_refers_to_the_used_edge() {
        let base = face();
        let ext = External::of(&base).unwrap();
        let circle = ext
            .curves
            .iter()
            .find(|(_, (p, _))| matches!(p, Projected::Circle(..)))
            .map(|(k, _)| *k)
            .unwrap();
        let op = SketchOp::Batch(vec![
            SketchOp::AddPoint {
                pos: Vec2::new(25.0, 20.0),
            },
            SketchOp::AddConstraints(vec![ConstraintOf::PointOnCurve(
                PointSpec::At(Vec2::new(25.0, 20.0)),
                CurveSpec::Id(circle),
            )]),
        ]);
        let mut s = base.clone();
        ext.commit(&base, op).apply(&mut s).unwrap();
        assert_eq!(uses(&s), 1);
        assert!(
            s.constraints
                .values()
                .any(|c| matches!(c, ConstraintOf::PointOnCurve(..)))
        );
    }

    #[test]
    fn a_point_at_a_hole_centre_is_the_used_circle_centre() {
        let base = face();
        let ext = External::of(&base).unwrap();
        let mut s = base.clone();
        ext.commit(
            &base,
            SketchOp::AddPoint {
                pos: Vec2::new(20.0, 20.0),
            },
        )
        .apply(&mut s)
        .unwrap();
        assert_eq!(uses(&s), 1);
        assert_eq!(s.points.len(), 1);
    }

    #[test]
    fn a_point_level_with_a_corner_uses_an_edge_there() {
        let base = face();
        let ext = External::of(&base).unwrap();
        let (here, corner) = (Vec2::new(60.0, 40.0), Vec2::new(40.0, 40.0));
        let op = SketchOp::Batch(vec![
            SketchOp::AddPoint { pos: here },
            SketchOp::AddConstraints(vec![ConstraintOf::Horizontal(crate::Orient::Points(
                PointSpec::At(here),
                PointSpec::At(corner),
            ))]),
        ]);
        let mut s = base.clone();
        ext.commit(&base, op).apply(&mut s).unwrap();
        assert_eq!(uses(&s), 1);
        assert!(
            s.constraints
                .values()
                .any(|c| matches!(c, ConstraintOf::Horizontal(_)))
        );
    }

    #[test]
    fn geometry_away_from_the_edges_is_left_alone() {
        let base = face();
        let ext = External::of(&base).unwrap();
        let op = SketchOp::AddCircle {
            center: Vec2::new(10.0, 10.0),
            radius: 2.0,
            construction: false,
        };
        assert_eq!(ext.commit(&base, op.clone()), op);
    }

    /// The Dimension tool on a face: a distance from a sketch line to the face's top edge uses
    /// the edge first (construction, linked) and measures to it; a sketch-only dimension uses
    /// nothing.
    #[test]
    fn a_dimension_to_a_face_edge_uses_the_edge() {
        use crate::{CurveRef, Dimension, DimensionKind, PointRef};
        let mut base = face();
        let line = base.add_line(Vec2::new(5.0, 30.0), Vec2::new(25.0, 30.0));
        let ext = External::of(&base).unwrap();
        // The top edge, (40, 40) to (0, 40), in the copy.
        let top = ext
            .sketch
            .curves
            .keys()
            .find(|k| {
                ext.is_edge(*k)
                    && ext.sketch.curve_ends(*k).is_some_and(|(a, b)| {
                        ext.sketch.pos(a).y == 40.0 && ext.sketch.pos(b).y == 40.0
                    })
            })
            .unwrap();
        let Some(CurveKind::Line { a, .. }) = base.curves.get(line).map(|c| c.kind) else {
            unreachable!()
        };
        let d = DimensionKind::PointLine {
            p: PointRef::Point(a),
            line: CurveRef::Curve(top),
        };
        let items = ext.dimension_uses(&base, &d);
        assert_eq!(items.len(), 1);
        let mut s = base.clone();
        SketchOp::UseConstruction { items }.apply(&mut s).unwrap();
        let kind = ext
            .relinked_dimension(&base, &s, d)
            .expect("the edge was used");
        let DimensionKind::PointLine {
            p,
            line: CurveRef::Curve(k),
        } = kind
        else {
            panic!("{kind:?}")
        };
        assert_eq!(p, PointRef::Point(a));
        assert!(s.is_projected(k) && s.curves[k].construction);
        // Setting it moves the sketch line (the edge is fixed): 4 below the top.
        SketchOp::SetDimension {
            dimension: Dimension::new(kind, 4.0, 3.0),
            moves: vec![],
            radii: vec![],
        }
        .apply(&mut s)
        .unwrap();
        assert!((s.pos(a).y - 36.0).abs() < 1e-6, "{:?}", s.pos(a));
        // Between the sketch's own points: nothing to use.
        let Some(CurveKind::Line { a, b }) = base.curves.get(line).map(|c| c.kind) else {
            unreachable!()
        };
        assert!(
            ext.dimension_uses(&base, &DimensionKind::Aligned { a, b })
                .is_empty()
        );
        // From a face corner (an edge's end): that edge is used and the corner is its point.
        let corner = ext
            .sketch
            .point_at(Vec2::new(0.0, 40.0), crate::MERGE_EPS)
            .unwrap();
        let d = DimensionKind::Horizontal { a: corner, b: a };
        let items = ext.dimension_uses(&base, &d);
        assert_eq!(items.len(), 1);
        let mut s = base.clone();
        SketchOp::UseConstruction { items }.apply(&mut s).unwrap();
        let DimensionKind::Horizontal { a: c, .. } = ext.relinked_dimension(&base, &s, d).unwrap()
        else {
            unreachable!()
        };
        assert!(s.point_is_linked(c) && s.pos(c).distance(Vec2::new(0.0, 40.0)) < 1e-9);
    }

    /// Another sketch's line from (30, 0) to (30, 20), as references: its two points and the
    /// line itself (issue #509).
    fn other_line() -> (Vec<(Projected, Link)>, [Link; 3]) {
        let mut other = Sketch::new();
        let c = other.add_line(Vec2::new(30.0, 0.0), Vec2::new(30.0, 20.0));
        let Some(CurveKind::Line { a, b }) = other.curves.get(c).map(|c| c.kind) else {
            unreachable!()
        };
        let feature = uuid::Uuid::from_u128(7);
        let point = |point| Link::SketchPoint { feature, point };
        let curve = Link::SketchCurve { feature, curve: c };
        (
            vec![
                (Projected::Point(other.pos(a)), point(a)),
                (Projected::Point(other.pos(b)), point(b)),
                (Projected::Line(other.pos(a), other.pos(b)), curve),
            ],
            [point(a), point(b), curve],
        )
    }

    /// Coincident between a point of the sketch and another sketch's end point: the other
    /// point is used on its own (a point held by its link, no curve), and the sketch's point
    /// goes there.
    #[test]
    fn coincident_to_another_sketchs_point_uses_the_point_alone() {
        use crate::{ConstraintKind, SketchEntity, constraint::FitOp};
        let (refs, [_, top, _]) = other_line();
        let mut base = Sketch::new();
        let line = base.add_line(Vec2::new(0.0, 0.0), Vec2::new(10.0, 5.0));
        let Some(CurveKind::Line { b, .. }) = base.curves.get(line).map(|c| c.kind) else {
            unreachable!()
        };
        let ext = External::with(&base, &refs).unwrap();
        // The line's ends are the two reference points.
        assert_eq!(ext.sketch.points.len(), base.points.len() + 2);
        let outside = ext
            .sketch
            .point_at(Vec2::new(30.0, 20.0), crate::MERGE_EPS)
            .unwrap();
        assert!(ext.is_outside(&base, SketchEntity::Point(outside)));
        let sel = [SketchEntity::Point(b), SketchEntity::Point(outside)];
        // The first pick alone waits for the second.
        assert_eq!(
            ext.fit_op(&base, ConstraintKind::Coincident, &sel[1..], |_| None),
            FitOp::Partial
        );
        let FitOp::Complete(op) = ext.fit_op(&base, ConstraintKind::Coincident, &sel, |_| None)
        else {
            panic!("two points fit Coincident");
        };
        let mut s = base.clone();
        op.apply(&mut s).unwrap();
        assert_eq!(uses(&s), 0);
        assert_eq!(s.curves.len(), 1);
        let p = s
            .linked_point(top)
            .expect("the other sketch's point is used");
        assert!(s.is_used_vertex(p));
        assert!(s.pos(b).distance(Vec2::new(30.0, 20.0)) < 1e-9);
        // Used: no longer offered.
        let again = External::with(&s, &refs).unwrap();
        assert_eq!(again.points.len(), 1);
    }

    /// Parallel to another sketch's line, picked directly: the line is used (construction,
    /// linked) and the constraint refers to it.
    #[test]
    fn parallel_to_another_sketchs_line_uses_it() {
        use crate::{ConstraintKind, SketchEntity, constraint::FitOp};
        let (refs, [.., curve]) = other_line();
        let mut base = Sketch::new();
        let line = base.add_line(Vec2::new(0.0, 0.0), Vec2::new(10.0, 5.0));
        let ext = External::with(&base, &refs).unwrap();
        let outside = ext.curves.keys().copied().next().unwrap();
        let sel = [SketchEntity::Curve(line), SketchEntity::Curve(outside)];
        let FitOp::Complete(op) = ext.fit_op(&base, ConstraintKind::Parallel, &sel, |_| None)
        else {
            panic!("two lines fit Parallel");
        };
        let mut s = base.clone();
        op.apply(&mut s).unwrap();
        let used = s
            .linked_curve(curve)
            .expect("the other sketch's line is used");
        assert!(s.curves[used].construction);
        assert!(s.constraints.values().any(|c| matches!(
            *c,
            ConstraintOf::Parallel(crate::CurveRef::Curve(a), crate::CurveRef::Curve(b))
                if (a, b) == (line, used) || (a, b) == (used, line)
        )));
        let Some(CurveKind::Line { a, b }) = s.curves.get(line).map(|c| c.kind) else {
            unreachable!()
        };
        assert!(
            (s.pos(a).x - s.pos(b).x).abs() < 1e-6,
            "the line is upright"
        );
    }

    /// A line drawn from another sketch's end point starts on that point, used alone; a
    /// dimension to it uses it too.
    #[test]
    fn a_line_and_a_dimension_from_another_sketchs_point_use_the_point() {
        use crate::DimensionKind;
        let (refs, [bottom, top, _]) = other_line();
        let base = Sketch::new();
        let ext = External::with(&base, &refs).unwrap();
        let op = SketchOp::AddPolyline {
            points: vec![Vec2::new(30.0, 0.0), Vec2::new(10.0, 10.0)],
            closed: false,
            construction: false,
            label: "Add line",
        };
        let mut s = base.clone();
        ext.commit(&base, op).apply(&mut s).unwrap();
        assert_eq!(uses(&s), 0);
        assert_eq!(s.curves.len(), 1);
        let p = s.linked_point(bottom).expect("the point is used");
        assert_eq!(s.curves_at(p).count(), 1, "the line starts on it");
        // A dimension from the line's free end to the other outside point.
        let ext = External::with(&s, &refs).unwrap();
        let free = s.point_at(Vec2::new(10.0, 10.0), crate::MERGE_EPS).unwrap();
        let outside = ext
            .sketch
            .point_at(Vec2::new(30.0, 20.0), crate::MERGE_EPS)
            .unwrap();
        let d = DimensionKind::Horizontal {
            a: free,
            b: outside,
        };
        let items = ext.dimension_uses(&s, &d);
        assert_eq!(items.len(), 1);
        let mut used = s.clone();
        SketchOp::UseConstruction { items }
            .apply(&mut used)
            .unwrap();
        let DimensionKind::Horizontal { b, .. } = ext.relinked_dimension(&s, &used, d).unwrap()
        else {
            unreachable!()
        };
        assert_eq!(used.linked_point(top), Some(b));
    }
}
