//! Driving dimensions: a size measured on a drawing is traced back to the sketch dimension or
//! extrude depth that makes it (`cadrs_core::drawing_drive`), and typing a new one changes the
//! part. A 30 × 20 plate, extruded 10: the faces swept by its two short sides measure 30 (the
//! sketch's horizontal dimension), its two caps 10 (the extrude's depth).
#![cfg(feature = "brep")]

use cadrs_core::commands::{AddSketch, EditSketch};
use cadrs_core::document::{Document, Element};
use cadrs_core::drawing_drive::{self as drive, Driver, Lookup, Measured};
use cadrs_core::samples::drawing_bracket as bracket;
use cadrs_core::samples::gear_cover::{DocHistory, Studio};
use cadrs_core::{ElementId, FeatureId, History};
use cadrs_kernel::naming::{FaceName, FaceOrigin};
use cadrs_sketch::{Dimension, DimensionKind, PlaneRef, SketchOp, Vec2};

struct Plate {
    doc: Document,
    history: History,
    el: ElementId,
    sketch: FeatureId,
}

fn plate() -> Plate {
    plate_of(30.0, 20.0, false)
}

/// A `w` × `h` plate on Top, extruded 10, its width dimensioned (and its height too).
fn plate_of(w: f64, h: f64, height_too: bool) -> Plate {
    let mut doc = Document::empty("Drive");
    let e = Element::part_studio("Part Studio 1");
    let el = e.id;
    doc.elements.push(e);
    let mut history = History::default();
    let sketch = FeatureId::new();
    {
        let mut s = DocHistory(&mut doc, &mut history);
        s.run(&AddSketch {
            element: el,
            feature: sketch,
            plane: Some(PlaneRef::Top),
        })
        .unwrap();
        s.run(&EditSketch {
            element: el,
            feature: sketch,
            op: SketchOp::AddPolyline {
                points: vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(w, 0.0),
                    Vec2::new(w, h),
                    Vec2::new(0.0, h),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
        })
        .unwrap();
        let g = s
            .document()
            .element(el)
            .and_then(|e| e.feature(sketch))
            .and_then(|f| f.sketch())
            .unwrap()
            .geometry
            .clone();
        // The bottom edge's ends: its length is the plate's width.
        let (a, b) = g
            .curves
            .keys()
            .filter_map(|c| g.curve_ends(c))
            .find(|(a, b)| g.pos(*a).y.abs() < 1e-9 && g.pos(*b).y.abs() < 1e-9)
            .unwrap();
        s.run(&EditSketch {
            element: el,
            feature: sketch,
            op: SketchOp::SetDimension {
                dimension: Dimension::new(DimensionKind::Horizontal { a, b }, w, -5.0),
                moves: vec![],
                radii: vec![],
            },
        })
        .unwrap();
        if height_too {
            // The left side's ends: its length is the plate's height.
            let (a, b) = g
                .curves
                .keys()
                .filter_map(|c| g.curve_ends(c))
                .find(|(a, b)| g.pos(*a).x.abs() < 1e-9 && g.pos(*b).x.abs() < 1e-9)
                .unwrap();
            s.run(&EditSketch {
                element: el,
                feature: sketch,
                op: SketchOp::SetDimension {
                    dimension: Dimension::new(DimensionKind::Vertical { a, b }, h, -5.0),
                    moves: vec![],
                    radii: vec![],
                },
            })
            .unwrap();
        }
        bracket::extrude(
            &mut s,
            el,
            sketch,
            FeatureId::new(),
            &[Vec2::new(w / 2.0, h / 2.0)],
            |e| {
                e.depth = 10.0;
                e.depth_expr = "10 mm".into();
            },
        )
        .unwrap();
    }
    Plate {
        doc,
        history,
        el,
        sketch,
    }
}

/// The plate's faces whose plane is perpendicular to `axis` (0 x, 1 y, 2 z of the model).
fn faces_across(p: &Plate, axis: usize) -> Vec<FaceName> {
    let build = cadrs_core::rebuild::build(p.doc.element(p.el).unwrap().features());
    let part = build.parts.first().expect("the plate builds");
    part.solid
        .faces
        .iter()
        .filter(|f| {
            f.plane
                .as_ref()
                .is_some_and(|pl| pl.normal()[axis].abs() > 0.99)
        })
        .map(|f| f.name)
        .collect()
}

#[test]
fn a_width_measured_on_a_drawing_is_its_sketch_dimension() {
    let p = plate();
    let ends = faces_across(&p, 0);
    assert_eq!(ends.len(), 2);
    assert!(
        ends.iter()
            .all(|f| matches!(f.origin, FaceOrigin::Side { .. }))
    );
    let Lookup::Found(driver, name) = drive::find(&p.doc, p.el, &ends, Measured::Length, 30.0)
    else {
        panic!("the width's dimension is found");
    };
    assert!(
        matches!(driver, Driver::SketchDimension { sketch, factor, .. } if sketch == p.sketch && factor == 1.0)
    );
    assert_eq!(name, "Sketch 1");
    // A size nothing makes is not guessed.
    assert_eq!(
        drive::find(&p.doc, p.el, &ends, Measured::Length, 31.0),
        Lookup::NotFound
    );
}

#[test]
fn a_thickness_measured_between_the_caps_is_the_extrude_depth_and_typing_it_changes_the_part() {
    let mut p = plate();
    let caps = faces_across(&p, 2);
    assert_eq!(caps.len(), 2);
    let Lookup::Found(driver, name) = drive::find(&p.doc, p.el, &caps, Measured::Length, 10.0)
    else {
        panic!("the extrude's depth is found");
    };
    assert!(matches!(driver, Driver::ExtrudeDepth { .. }), "{driver:?}");
    assert!(name.starts_with("Extrude"), "{name}");
    let cmd = drive::command(&p.doc, driver, 12.5).unwrap();
    p.history.execute(&mut p.doc, cmd.as_ref()).unwrap();
    // The part is now 12.5 thick, and that is one undo step.
    let thick = |p: &Plate| {
        let build = cadrs_core::rebuild::build(p.doc.element(p.el).unwrap().features());
        let b = build.parts[0].solid.bounds().unwrap();
        b.1[2] - b.0[2]
    };
    assert!((thick(&p) - 12.5).abs() < 1e-6, "{}", thick(&p));
    assert!(p.history.undo(&mut p.doc).is_some());
    assert!((thick(&p) - 10.0).abs() < 1e-6);

    // The width typed: the sketch's dimension changes and the plate with it.
    let ends = faces_across(&p, 0);
    let Lookup::Found(driver, _) = drive::find(&p.doc, p.el, &ends, Measured::Length, 30.0) else {
        panic!("the width's dimension is found");
    };
    let cmd = drive::command(&p.doc, driver, 42.0).unwrap();
    p.history.execute(&mut p.doc, cmd.as_ref()).unwrap();
    let ends = faces_across(&p, 0);
    assert_eq!(
        drive::find(&p.doc, p.el, &ends, Measured::Length, 42.0),
        Lookup::Found(driver, "Sketch 1".into())
    );
}

#[test]
fn a_square_s_width_is_its_width_dimension_not_its_height() {
    let p = plate_of(40.0, 40.0, true);
    let ends = faces_across(&p, 0);
    let Lookup::Found(Driver::SketchDimension { id, .. }, _) =
        drive::find(&p.doc, p.el, &ends, Measured::Length, 40.0)
    else {
        panic!(
            "the width is found: {:?}",
            drive::find(&p.doc, p.el, &ends, Measured::Length, 40.0)
        );
    };
    let g = &p
        .doc
        .element(p.el)
        .and_then(|e| e.feature(p.sketch))
        .and_then(|f| f.sketch())
        .unwrap()
        .geometry;
    assert!(matches!(
        g.dimensions[id].kind,
        DimensionKind::Horizontal { .. }
    ));
    // Between the caps the plate is 10 thick; a 40 there would only happen to be the size of
    // the sketch's dimensions, which reach neither cap: not a driver.
    let caps = faces_across(&p, 2);
    assert_eq!(
        drive::find(&p.doc, p.el, &caps, Measured::Length, 40.0),
        Lookup::NotFound
    );
}

/// A driving dimension and the drawing update it brings are one undo step
/// (`History::join_last`): one undo puts back the part and the drawing as they were.
#[test]
fn the_drawing_update_after_a_drive_undoes_with_it() {
    let mut p = plate();
    let t = cadrs_drawing::template::builtin("ANSI_A_INCH.dwt").unwrap();
    let drawing = Element::drawing("Drawing 1", cadrs_drawing::Drawing::from_template(&t, None));
    let dr = drawing.id;
    p.doc.elements.push(drawing);
    let caps = faces_across(&p, 2);
    let Lookup::Found(driver, _) = drive::find(&p.doc, p.el, &caps, Measured::Length, 10.0) else {
        panic!("the extrude's depth is found");
    };
    let part_before = p.doc.element(p.el).unwrap().clone();
    let drawing_before = p.doc.element(dr).unwrap().clone();
    let steps = p.history.undo_len();
    let cmd = drive::command(&p.doc, driver, 12.5).unwrap();
    p.history.execute(&mut p.doc, cmd.as_ref()).unwrap();
    let step = p.history.last_step().unwrap();
    let title = cadrs_drawing::title_block::TitleProps {
        drawn_by: Some("updated".into()),
        ..Default::default()
    };
    p.history
        .execute(
            &mut p.doc,
            &cadrs_core::commands::EditDrawing {
                element: dr,
                op: cadrs_drawing::DrawingOp::SetTitle(title),
            },
        )
        .unwrap();
    // Only onto the change's own step (not one that came in between).
    assert!(!p.history.join_last(step + 1_000_000));
    assert!(p.history.join_last(step));
    assert_eq!(p.history.last_step(), Some(step));
    assert_eq!(p.history.undo_len(), steps + 1);
    let part_after = p.doc.element(p.el).unwrap().clone();
    let drawing_after = p.doc.element(dr).unwrap().clone();
    assert!(p.history.has_step(step));
    assert!(p.history.undo(&mut p.doc).is_some());
    assert_eq!(p.doc.element(p.el).unwrap(), &part_before);
    assert_eq!(p.doc.element(dr).unwrap(), &drawing_before);
    // Undone, the change is no longer a step (the app stops waiting for its update).
    assert!(!p.history.has_step(step));
    assert!(p.history.redo(&mut p.doc).is_some());
    assert!(p.history.has_step(step));
    assert_eq!(p.doc.element(p.el).unwrap(), &part_after);
    assert_eq!(p.doc.element(dr).unwrap(), &drawing_after);
}

/// What can't be changed from a drawing is refused, named: a size from a variable, and a size
/// two values could make.
#[test]
fn a_size_from_a_variable_or_two_values_is_refused() {
    use cadrs_core::document::FeatureKind;
    let mut p = plate();
    let caps = faces_across(&p, 2);
    let ends = faces_across(&p, 0);
    let features = p.doc.element_mut(p.el).unwrap().features_mut().unwrap();
    for f in features.iter_mut() {
        match &mut f.kind {
            // The depth from a variable.
            FeatureKind::Extrude(x) => x.depth_expr = "#thickness".into(),
            // The width dimensioned twice over.
            FeatureKind::Sketch(k) => {
                let d = *k.geometry.dimensions.values().next().unwrap();
                k.geometry.dimensions.insert(d);
            }
            _ => {}
        }
    }
    assert_eq!(
        drive::find(&p.doc, p.el, &caps, Measured::Length, 10.0),
        Lookup::Variable("#thickness".into())
    );
    assert_eq!(
        drive::find(&p.doc, p.el, &ends, Measured::Length, 30.0),
        Lookup::Ambiguous(vec!["Sketch 1".into()])
    );
}

/// A plate's two halves extruded one by one from the regions of one sketch: its width,
/// measured between the ends the two extrudes made, is the sketch's one width dimension
/// (found once, not twice over).
#[test]
fn a_width_across_two_extrudes_of_one_sketch_is_its_dimension() {
    let (w, h) = (30.0, 20.0);
    let mut doc = Document::empty("Drive");
    let e = Element::part_studio("Part Studio 1");
    let el = e.id;
    doc.elements.push(e);
    let mut history = History::default();
    let sketch = FeatureId::new();
    {
        let mut s = DocHistory(&mut doc, &mut history);
        s.run(&AddSketch {
            element: el,
            feature: sketch,
            plane: Some(PlaneRef::Top),
        })
        .unwrap();
        for (points, closed) in [
            (
                vec![
                    Vec2::new(0.0, 0.0),
                    Vec2::new(w, 0.0),
                    Vec2::new(w, h),
                    Vec2::new(0.0, h),
                ],
                true,
            ),
            (vec![Vec2::new(w / 2.0, 0.0), Vec2::new(w / 2.0, h)], false),
        ] {
            s.run(&EditSketch {
                element: el,
                feature: sketch,
                op: SketchOp::AddPolyline {
                    points,
                    closed,
                    construction: false,
                    label: "Add line",
                },
            })
            .unwrap();
        }
        let g = s
            .document()
            .element(el)
            .and_then(|e| e.feature(sketch))
            .and_then(|f| f.sketch())
            .unwrap()
            .geometry
            .clone();
        // The plate's width: between the bottom left corner and the bottom right one.
        let at = |x: f64, y: f64| {
            g.points
                .keys()
                .find(|p| (g.pos(*p).x - x).abs() < 1e-9 && (g.pos(*p).y - y).abs() < 1e-9)
                .unwrap()
        };
        s.run(&EditSketch {
            element: el,
            feature: sketch,
            op: SketchOp::SetDimension {
                dimension: Dimension::new(
                    DimensionKind::Horizontal {
                        a: at(0.0, 0.0),
                        b: at(w, 0.0),
                    },
                    w,
                    -5.0,
                ),
                moves: vec![],
                radii: vec![],
            },
        })
        .unwrap();
        for seed in [
            Vec2::new(w / 4.0, h / 2.0),
            Vec2::new(3.0 * w / 4.0, h / 2.0),
        ] {
            bracket::extrude(&mut s, el, sketch, FeatureId::new(), &[seed], |e| {
                e.depth = 10.0;
                e.depth_expr = "10 mm".into();
            })
            .unwrap();
        }
    }
    // The plate's two ends (x = 0 and x = w), whichever part each is on.
    let build = cadrs_core::rebuild::build(doc.element(el).unwrap().features());
    let ends: Vec<FaceName> = build
        .parts
        .iter()
        .flat_map(|p| p.solid.faces.iter())
        .filter(|f| {
            f.plane.as_ref().is_some_and(|pl| {
                pl.normal()[0].abs() > 0.99
                    && (pl.origin[0].abs() < 1e-6 || (pl.origin[0] - w).abs() < 1e-6)
            })
        })
        .map(|f| f.name)
        .collect();
    let ops: std::collections::BTreeSet<_> = ends.iter().map(|n| n.op).collect();
    assert_eq!(ops.len(), 2, "each end from its own extrude: {ends:?}");
    assert!(matches!(
        drive::find(&doc, el, &ends, Measured::Length, w),
        Lookup::Found(Driver::SketchDimension { .. }, _)
    ));
}
