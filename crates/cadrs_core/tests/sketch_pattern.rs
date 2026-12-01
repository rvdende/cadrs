//! #346: a sketch Pattern (linear and circular) in the Part Studio sketch, built through the
//! command layer the way the Pattern tool does it. The pattern ops are given as data (JSON,
//! the form an assistant sends them in), the issue's acceptance criteria checked one by one:
//!
//! 1. a rectangle + circle patterned 4 × 3 along a direction line; changing the count, the
//!    spacing or the direction makes the copies again;
//! 2. a hole patterned round a bolt circle, 3 instances; the count and angle change it;
//! 3. editing the seed (its dimensions) moves and resizes every copy;
//! 4. the pattern is one undo step, and can be edited and deleted;
//! 5. it survives saving and reopening the document.

use cadrs_core::commands::{AddSketch, EditSketch};
use cadrs_core::{Document, ElementId, FeatureId, History};
use cadrs_sketch::{
    CurveId, CurveKind, Dimension, DimensionId, DimensionKind, PlaneRef, Sketch, SketchOp, Vec2,
};
use serde_json::{Value, json};

struct Build {
    doc: Document,
    history: History,
    element: ElementId,
    feature: FeatureId,
}

impl Build {
    fn new() -> Self {
        let mut doc = Document::new("Sketch pattern");
        let mut history = History::default();
        let element = doc.elements[0].id;
        let feature = FeatureId::new();
        history
            .execute(
                &mut doc,
                &AddSketch {
                    element,
                    feature,
                    plane: Some(PlaneRef::Top),
                },
            )
            .unwrap();
        Self {
            doc,
            history,
            element,
            feature,
        }
    }

    fn s(&self) -> &Sketch {
        &self
            .doc
            .element(self.element)
            .unwrap()
            .feature(self.feature)
            .unwrap()
            .sketch()
            .unwrap()
            .geometry
    }

    fn op(&mut self, op: SketchOp) {
        let label = op.label();
        self.history
            .execute(
                &mut self.doc,
                &EditSketch {
                    element: self.element,
                    feature: self.feature,
                    op,
                },
            )
            .unwrap_or_else(|e| panic!("{label}: {e}"));
    }

    /// An op given as data, as an assistant (or the Pattern tool) sends it.
    fn json(&mut self, op: Value) {
        let op: SketchOp = serde_json::from_value(op.clone())
            .unwrap_or_else(|e| panic!("the sketch has no such edit ({e}): {op}"));
        self.op(op);
    }

    /// Adds curves and returns the new ones.
    fn add(&mut self, op: SketchOp) -> Vec<CurveId> {
        let before: Vec<CurveId> = self.s().curves.keys().collect();
        self.op(op);
        self.s()
            .curves
            .keys()
            .filter(|k| !before.contains(k))
            .collect()
    }

    fn dimension(&mut self, kind: DimensionKind, value: f64) -> DimensionId {
        let before: Vec<DimensionId> = self.s().dimensions.keys().collect();
        self.op(SketchOp::SetDimension {
            dimension: Dimension::new(kind, value, 5.0),
            moves: vec![],
            radii: vec![],
        });
        self.s()
            .dimensions
            .keys()
            .find(|k| !before.contains(k))
            .unwrap()
    }

    /// Drags a point to `to` as the app does: solved with the point pinned there, then the
    /// result committed.
    fn drag(&mut self, p: cadrs_sketch::PointId, to: Vec2) {
        let mut live = self.s().clone();
        let ok = cadrs_sketch::solve::drag(
            &mut live,
            &cadrs_sketch::solve::Drag::Points(vec![(p, to)]),
            &Default::default(),
        );
        assert!(ok, "the drag failed");
        let points = live.points.iter().map(|(k, q)| (k, q.pos)).collect();
        let radii = live
            .curves
            .iter()
            .filter_map(|(k, c)| c.kind.scalar().map(|r| (k, r)))
            .collect();
        self.op(SketchOp::SetGeometry { points, radii });
    }

    /// The ids of the sketch's patterns, as data (`{"idx", "version"}`), oldest first.
    fn patterns(&self) -> Vec<Value> {
        let v = serde_json::to_value(self.s()).unwrap();
        let Some(slots) = v.get("patterns").and_then(|p| p.as_array()) else {
            return Vec::new();
        };
        slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot["value"].is_null())
            .map(|(i, slot)| json!({ "idx": i, "version": slot["version"] }))
            .collect()
    }
}

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

/// Every circle's centre and radius, sorted.
fn circles(s: &Sketch) -> Vec<(f64, f64, f64)> {
    let mut out: Vec<(f64, f64, f64)> = s
        .curves
        .values()
        .filter_map(|c| match c.kind {
            CurveKind::Circle { center, radius } => {
                let p = s.pos(center);
                Some((round(p.x), round(p.y), round(radius)))
            }
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

fn round(x: f64) -> f64 {
    let r = (x * 1000.0).round() / 1000.0;
    if r == 0.0 { 0.0 } else { r }
}

/// The lengths of the non-construction lines, sorted.
fn line_lengths(s: &Sketch) -> Vec<f64> {
    let mut out: Vec<f64> = s
        .curves
        .iter()
        .filter(|(_, c)| !c.construction)
        .filter_map(|(k, _)| s.line_length(k))
        .map(round)
        .collect();
    out.sort_by(|a, b| a.partial_cmp(b).unwrap());
    out
}

fn regions(s: &Sketch) -> usize {
    cadrs_sketch::region::regions(s).len()
}

#[test]
fn linear_sketch_pattern_4_by_3() {
    let mut b = Build::new();
    // The seed: a 10 × 6 rectangle with a hole in it.
    let rect = b.add(SketchOp::AddPolyline {
        points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 6.0), v(0.0, 6.0)],
        closed: true,
        construction: false,
        label: "Add rectangle",
    });
    let hole = b.add(SketchOp::AddCircle {
        center: v(5.0, 3.0),
        radius: 2.0,
        construction: false,
    })[0];
    // A construction line as the first direction (along X, below the seed).
    let dir = b.add(SketchOp::AddPolyline {
        points: vec![v(0.0, -10.0), v(20.0, -10.0)],
        closed: false,
        construction: true,
        label: "Add line",
    })[0];
    let bottom = rect
        .iter()
        .copied()
        .find(|k| {
            let CurveKind::Line { a, b: e } = b.s().curves[*k].kind else {
                return false;
            };
            b.s().pos(a).y.abs() < 1e-9 && b.s().pos(e).y.abs() < 1e-9
        })
        .unwrap();
    let CurveKind::Line { a: p0, b: p1 } = b.s().curves[bottom].kind else {
        unreachable!()
    };
    let radius = b.dimension(DimensionKind::Radius { curve: hole }, 2.0);
    let width = b.dimension(DimensionKind::Horizontal { a: p0, b: p1 }, 10.0);
    assert_eq!(regions(b.s()), 2);
    let undo_before = b.history.undo_len();

    // 4 × 3: along the line 15 apart, up the sketch's Y axis 10 apart.
    let seed: Vec<CurveId> = rect.iter().copied().chain([hole]).collect();
    b.json(json!({
        "type": "add_pattern",
        "kind": {
            "type": "linear",
            "first": { "axis": { "Curve": dir }, "spacing": 15.0, "count": 4 },
            "second": { "axis": "YAxis", "spacing": 10.0, "count": 3 },
        },
        "curves": seed,
    }));
    let s = b.s();
    // Twelve rectangles with their holes (and the direction line).
    assert_eq!(s.curves.len(), 12 * 5 + 1);
    let mut want = Vec::new();
    for i in 0..4 {
        for j in 0..3 {
            want.push((5.0 + 15.0 * i as f64, 3.0 + 10.0 * j as f64, 2.0));
        }
    }
    want.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(circles(s), want);
    // Each instance closes: a frame round each hole, and the hole.
    assert_eq!(regions(s), 24);
    assert_eq!(b.patterns().len(), 1);
    // The copies are tied to the seed: nothing in them is left free that is fixed in it.
    let report = cadrs_sketch::solve::analyze(s);
    assert!(!report.has_conflicts(), "the pattern conflicts");

    // One undo step.
    assert_eq!(b.history.undo_len(), undo_before + 1);
    assert_eq!(b.history.undo_label(), Some("Linear pattern"));
    b.history.undo(&mut b.doc).unwrap();
    assert_eq!(b.s().curves.len(), 6);
    assert!(b.patterns().is_empty());
    b.history.redo(&mut b.doc).unwrap();
    assert_eq!(b.s().curves.len(), 61);

    // Editing the seed moves and resizes every copy: the hole to r 1.5, the rectangle 12 wide.
    b.op(SketchOp::SetDimensionValue {
        id: radius,
        value: 1.5,
    });
    b.op(SketchOp::SetDimensionValue {
        id: width,
        value: 12.0,
    });
    let s = b.s();
    let c = circles(s);
    assert_eq!(c.len(), 12);
    assert!(c.iter().all(|(_, _, r)| *r == 1.5), "{c:?}");
    let seed_len = |k: CurveId| round(s.line_length(k).unwrap());
    let seed_lengths: Vec<f64> = rect.iter().map(|k| seed_len(*k)).collect();
    let lengths = line_lengths(s);
    for l in &seed_lengths {
        assert_eq!(
            lengths.iter().filter(|x| *x == l).count() % 12,
            0,
            "every copy has the seed's sides: {lengths:?}"
        );
    }
    assert!(seed_lengths.contains(&12.0));
    // The copies still step 15 along the line from the seed's hole.
    let seed_centre = match s.curves[hole].kind {
        CurveKind::Circle { center, .. } => s.pos(center),
        _ => unreachable!(),
    };
    assert!(
        c.iter().any(|(x, y, _)| *x == round(seed_centre.x + 45.0)
            && *y == round(seed_centre.y + 20.0)),
        "{c:?}"
    );

    // Saved and opened again, the pattern is still there and still works.
    let saved = ron::to_string(&b.doc).unwrap();
    b.doc = ron::from_str(&saved).unwrap();
    b.history = History::default();
    assert_eq!(b.patterns().len(), 1);
    assert_eq!(b.s().curves.len(), 61);
    b.op(SketchOp::SetDimensionValue {
        id: radius,
        value: 1.0,
    });
    assert!(circles(b.s()).iter().all(|(_, _, r)| *r == 1.0));

    // Changing the count, the spacing and the direction makes the copies again.
    let id = b.patterns()[0].clone();
    b.json(json!({
        "type": "edit_pattern",
        "id": id,
        "kind": {
            "type": "linear",
            "first": { "axis": "XAxis", "spacing": 20.0, "count": 2 },
            "second": { "axis": "YAxis", "spacing": -8.0, "count": 2 },
        },
    }));
    let s = b.s();
    assert_eq!(s.curves.len(), 4 * 5 + 1);
    let seed_centre = match s.curves[hole].kind {
        CurveKind::Circle { center, .. } => s.pos(center),
        _ => unreachable!(),
    };
    let (x, y) = (seed_centre.x, seed_centre.y);
    let mut want = vec![
        (round(x), round(y), 1.0),
        (round(x + 20.0), round(y), 1.0),
        (round(x), round(y - 8.0), 1.0),
        (round(x + 20.0), round(y - 8.0), 1.0),
    ];
    want.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(circles(s), want);
    assert_eq!(b.history.undo_label(), Some("Edit pattern"));

    // Turning the direction line turns the pattern.
    b.json(json!({
        "type": "edit_pattern",
        "id": id,
        "kind": {
            "type": "linear",
            "first": { "axis": { "Curve": dir }, "spacing": 20.0, "count": 3 },
        },
    }));
    let CurveKind::Line {
        a: dir_start,
        b: dir_end,
    } = b.s().curves[dir].kind
    else {
        unreachable!()
    };
    // (Its start held, so the drag turns it rather than sliding it along.)
    b.op(SketchOp::AddConstraint {
        constraints: vec![cadrs_sketch::ConstraintOf::FixPoint(
            cadrs_sketch::PointRef::Point(dir_start),
        )],
        label: "Fix",
    });
    b.drag(dir_end, v(0.0, 10.0));
    let s = b.s();
    let seed_centre = match s.curves[hole].kind {
        CurveKind::Circle { center, .. } => s.pos(center),
        _ => unreachable!(),
    };
    let c = circles(s);
    assert_eq!(c.len(), 3);
    // Along the line as it now runs, which has turned from X towards Y.
    let CurveKind::Line { a: d0, b: d1 } = s.curves[dir].kind else {
        unreachable!()
    };
    let u = (s.pos(d1) - s.pos(d0)).normalize();
    assert!(u.y > 0.5, "the direction line did not turn: {u:?}");
    for k in 0..3 {
        let want = (
            round(seed_centre.x + 20.0 * k as f64 * u.x),
            round(seed_centre.y + 20.0 * k as f64 * u.y),
        );
        assert!(
            c.iter().any(|(x, y, _)| (*x, *y) == want),
            "no copy at {want:?}: {c:?}"
        );
    }

    // Deleting the pattern removes the copies and keeps the seed.
    b.json(json!({ "type": "delete_pattern", "id": id }));
    assert_eq!(b.s().curves.len(), 6);
    assert!(b.patterns().is_empty());
    assert_eq!(regions(b.s()), 2);
}

#[test]
fn circular_sketch_pattern_on_a_bolt_circle() {
    let mut b = Build::new();
    // The bolt circle (construction) and one hole on it.
    b.add(SketchOp::AddCircle {
        center: v(0.0, 0.0),
        radius: 20.0,
        construction: true,
    });
    let hole = b.add(SketchOp::AddCircle {
        center: v(20.0, 0.0),
        radius: 3.0,
        construction: false,
    })[0];
    let radius = b.dimension(DimensionKind::Radius { curve: hole }, 3.0);
    b.json(json!({
        "type": "add_pattern",
        "kind": { "type": "circular", "center": "Origin", "count": 3, "angle": 360.0 },
        "curves": [hole],
    }));
    assert_eq!(b.history.undo_label(), Some("Circular pattern"));
    let at = |deg: f64, r: f64| {
        let a = deg.to_radians();
        (round(20.0 * a.cos()), round(20.0 * a.sin()), r)
    };
    let holes = |s: &Sketch| {
        circles(s)
            .into_iter()
            .filter(|c| c.2 != 20.0)
            .collect::<Vec<_>>()
    };
    let sorted = |mut v: Vec<(f64, f64, f64)>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v
    };
    assert_eq!(
        holes(b.s()),
        sorted(vec![at(0.0, 3.0), at(120.0, 3.0), at(240.0, 3.0)])
    );

    // The seed's size reaches every hole.
    b.op(SketchOp::SetDimensionValue {
        id: radius,
        value: 2.5,
    });
    assert_eq!(
        holes(b.s()),
        sorted(vec![at(0.0, 2.5), at(120.0, 2.5), at(240.0, 2.5)])
    );

    // Six over half a turn: 0°, 36°, … 180°.
    let id = b.patterns()[0].clone();
    b.json(json!({
        "type": "edit_pattern",
        "id": id,
        "kind": { "type": "circular", "center": "Origin", "count": 6, "angle": 180.0 },
    }));
    assert_eq!(
        holes(b.s()),
        sorted((0..6).map(|i| at(36.0 * i as f64, 2.5)).collect())
    );

    // Moving the seed round the circle carries the others with it.
    let CurveKind::Circle { center, .. } = b.s().curves[hole].kind else {
        unreachable!()
    };
    b.drag(center, v(0.0, 20.0));
    assert_eq!(
        holes(b.s()),
        sorted((0..6).map(|i| at(90.0 + 36.0 * i as f64, 2.5)).collect())
    );

    // Saved and opened again.
    let saved = ron::to_string(&b.doc).unwrap();
    let doc: Document = ron::from_str(&saved).unwrap();
    b.doc = doc;
    assert_eq!(b.patterns().len(), 1);
    assert_eq!(holes(b.s()).len(), 6);
}
