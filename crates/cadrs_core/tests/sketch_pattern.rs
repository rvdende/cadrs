//! Sketch patterns (#346) through the command layer: one undo step, extruded like any other
//! sketch geometry, and saved and read back with the document.
#![cfg(feature = "brep")]

use cadrs_core::commands::{AddFeature, AddSketch, EditSketch};
use cadrs_core::document::{Document, ExtrudeFeature, FeatureKind};
use cadrs_core::rebuild;
use cadrs_core::{FeatureId, History};
use cadrs_sketch::pattern::{PatternDirection, PatternKind};
use cadrs_sketch::{CurveRef, PlaneRef, PointRef, SketchOp, Vec2};

fn sketch_of(d: &Document, el: cadrs_core::ElementId, f: FeatureId) -> cadrs_sketch::Sketch {
    d.element(el)
        .unwrap()
        .feature(f)
        .unwrap()
        .sketch()
        .unwrap()
        .geometry
        .clone()
}

#[test]
fn a_bolt_circle_is_one_step_and_extrudes() {
    let mut d = Document::new("pattern");
    let el = d.elements[0].id;
    let mut h = History::default();
    let sk = FeatureId::new();
    h.execute(
        &mut d,
        &AddSketch {
            element: el,
            feature: sk,
            plane: Some(PlaneRef::Top),
        },
    )
    .unwrap();
    h.execute(
        &mut d,
        &EditSketch {
            element: el,
            feature: sk,
            op: SketchOp::AddCircle {
                center: Vec2::new(20.0, 0.0),
                radius: 3.0,
                construction: false,
            },
        },
    )
    .unwrap();
    let hole = sketch_of(&d, el, sk).curves.keys().next().unwrap();
    let steps = h.undo_len();
    h.execute(
        &mut d,
        &EditSketch {
            element: el,
            feature: sk,
            op: SketchOp::AddPattern {
                seeds: vec![hole],
                kind: PatternKind::Circular {
                    center: PointRef::Origin,
                    count: 3,
                    angle: 360.0,
                    equal_spacing: true,
                    flip: false,
                },
            },
        },
    )
    .unwrap();
    assert_eq!(h.undo_len(), steps + 1, "one undo step");
    assert_eq!(sketch_of(&d, el, sk).curves.len(), 3);

    // Extruded: three cylinders.
    h.execute(
        &mut d,
        &AddFeature {
            element: el,
            feature: FeatureId::new(),
            base_name: "Extrude".into(),
            kind: FeatureKind::Extrude(ExtrudeFeature {
                sketches: vec![sk],
                depth: 10.0,
                depth_expr: "10 mm".into(),
                ..ExtrudeFeature::default()
            }),
        },
    )
    .unwrap();
    let b = rebuild::build(d.element(el).unwrap().features());
    assert!(b.errors.is_empty(), "{:?}", b.errors);
    let volume: f64 = b.parts.iter().map(|p| p.mass.unwrap().volume).sum();
    let want = 3.0 * std::f64::consts::PI * 9.0 * 10.0;
    assert!((volume - want).abs() < 1e-6 * want, "{volume} vs {want}");

    // Saved and read back.
    let text = ron::to_string(&d).unwrap();
    let back: Document = ron::from_str(&text).unwrap();
    assert_eq!(sketch_of(&back, el, sk).patterns.len(), 1);
    assert_eq!(sketch_of(&back, el, sk), sketch_of(&d, el, sk));

    // Undone (the extrude, then the pattern): the seed alone.
    h.undo(&mut d);
    h.undo(&mut d);
    let g = sketch_of(&d, el, sk);
    assert_eq!(g.curves.len(), 1);
    assert!(g.patterns.is_empty());
}

#[test]
fn a_linear_grid_extrudes_every_copy() {
    let mut d = Document::new("grid");
    let el = d.elements[0].id;
    let mut h = History::default();
    let sk = FeatureId::new();
    h.execute(
        &mut d,
        &AddSketch {
            element: el,
            feature: sk,
            plane: Some(PlaneRef::Top),
        },
    )
    .unwrap();
    h.execute(
        &mut d,
        &EditSketch {
            element: el,
            feature: sk,
            op: SketchOp::AddPolyline {
                points: vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(10.0, 0.0),
                    Vec2::new(10.0, 5.0),
                    Vec2::new(0.0, 5.0),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
        },
    )
    .unwrap();
    let seeds: Vec<_> = sketch_of(&d, el, sk).curves.keys().collect();
    let dir = |axis, count, spacing| PatternDirection {
        axis,
        count,
        spacing,
        flip: false,
    };
    h.execute(
        &mut d,
        &EditSketch {
            element: el,
            feature: sk,
            op: SketchOp::AddPattern {
                seeds,
                kind: PatternKind::Linear {
                    first: dir(CurveRef::XAxis, 4, 20.0),
                    second: Some(dir(CurveRef::YAxis, 3, 10.0)),
                    centered: false,
                },
            },
        },
    )
    .unwrap();
    h.execute(
        &mut d,
        &AddFeature {
            element: el,
            feature: FeatureId::new(),
            base_name: "Extrude".into(),
            kind: FeatureKind::Extrude(ExtrudeFeature {
                sketches: vec![sk],
                depth: 2.0,
                depth_expr: "2 mm".into(),
                ..ExtrudeFeature::default()
            }),
        },
    )
    .unwrap();
    let b = rebuild::build(d.element(el).unwrap().features());
    assert!(b.errors.is_empty(), "{:?}", b.errors);
    let volume: f64 = b.parts.iter().map(|p| p.mass.unwrap().volume).sum();
    assert!((volume - 12.0 * 50.0 * 2.0).abs() < 1e-6, "{volume}");
}
