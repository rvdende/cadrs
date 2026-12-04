//! The Rib feature (`cadrs_core::rib`) through the document's commands: a gusset in an
//! L-bracket's corner (parallel to its sketch's plane, drawn to the walls and drawn short of
//! them) and a wall from a plane down to a plate (normal to it), with volumes from the kernel.
#![cfg(feature = "brep")]

use cadrs_core::commands::{AddExtrude, AddFeature, AddSketch, EditSketch, SetExtrude};
use cadrs_core::document::{Document, ExtrudeFeature, FeatureKind};
use cadrs_core::rib::{RibDirection, RibFeature};
use cadrs_core::{ElementId, Feature, FeatureId, History, Part, rebuild};
use cadrs_sketch::{FeaturePlane, PlaneFrame, PlaneRef, Sketch, SketchOp, Vec2};

struct Studio {
    d: Document,
    h: History,
    el: ElementId,
}

impl Studio {
    fn new() -> Self {
        let d = Document::new("Rib");
        let el = d.elements[0].id;
        Self {
            d,
            h: History::default(),
            el,
        }
    }

    fn features(&self) -> Vec<Feature> {
        self.d.element(self.el).unwrap().features().to_vec()
    }

    fn g(&self, f: FeatureId) -> Sketch {
        self.d
            .element(self.el)
            .unwrap()
            .feature(f)
            .unwrap()
            .sketch()
            .unwrap()
            .geometry
            .clone()
    }

    fn sketch(&mut self, plane: PlaneRef, ops: Vec<SketchOp>) -> FeatureId {
        let f = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddSketch {
                    element: self.el,
                    feature: f,
                    plane: Some(plane),
                },
            )
            .unwrap();
        for op in ops {
            self.h
                .execute(
                    &mut self.d,
                    &EditSketch {
                        element: self.el,
                        feature: f,
                        op,
                    },
                )
                .unwrap();
        }
        f
    }

    fn extrude(&mut self, e: ExtrudeFeature) -> FeatureId {
        let f = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddExtrude {
                    element: self.el,
                    feature: f,
                    extrude: ExtrudeFeature::default(),
                },
            )
            .unwrap();
        self.h
            .execute(
                &mut self.d,
                &SetExtrude {
                    element: self.el,
                    feature: f,
                    extrude: e,
                    label: "Extrude".into(),
                },
            )
            .unwrap();
        f
    }

    fn add(&mut self, base: &str, kind: FeatureKind) -> FeatureId {
        let feature = FeatureId::new();
        self.h
            .execute(
                &mut self.d,
                &AddFeature {
                    element: self.el,
                    feature,
                    base_name: base.into(),
                    kind,
                },
            )
            .unwrap();
        feature
    }

    fn build(&self) -> std::sync::Arc<rebuild::Build> {
        let b = rebuild::build(&self.features());
        assert!(b.errors.is_empty(), "rebuild errors: {:?}", b.errors);
        b
    }

    fn parts(&self) -> Vec<Part> {
        self.build().parts.clone()
    }
}

fn volume(p: &Part) -> f64 {
    p.mass.as_ref().expect("kernel mass").volume
}

fn close(a: f64, b: f64, rel: f64) -> bool {
    (a - b).abs() <= rel * b.abs().max(1e-9)
}

fn polyline(points: &[(f64, f64)], closed: bool) -> SketchOp {
    SketchOp::AddPolyline {
        points: points.iter().map(|&(x, y)| Vec2::new(x, y)).collect(),
        closed,
        construction: false,
        label: "Add line",
    }
}

/// An L-bracket on Front: a 40 × 5 foot and a 5 × 40 wall, 20 deep, symmetric about Front.
fn bracket(st: &mut Studio) {
    let s = st.sketch(
        PlaneRef::Front,
        vec![polyline(
            &[
                (0.0, 0.0),
                (40.0, 0.0),
                (40.0, 5.0),
                (5.0, 5.0),
                (5.0, 40.0),
                (0.0, 40.0),
            ],
            true,
        )],
    );
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 20.0,
        depth_expr: "20 mm".into(),
        symmetric: true,
        ..Default::default()
    });
}

/// A rib of the sketch's one line.
fn rib_of(st: &Studio, sketch: FeatureId, direction: RibDirection, flip: bool) -> FeatureKind {
    let g = st.g(sketch);
    let (line, _) = g.curves.iter().next().unwrap();
    FeatureKind::Rib(RibFeature {
        curves: vec![(sketch, line)],
        thickness: 4.0,
        thickness_expr: "4 mm".into(),
        direction,
        flip,
        ..Default::default()
    })
}

/// The gusset of a line across the bracket's corner: the triangle between the line and the
/// corner (legs of 20, 200 mm²), 4 thick, added to the bracket.
fn gusset(from: (f64, f64), to: (f64, f64), flip: bool) {
    let mut st = Studio::new();
    bracket(&mut st);
    let before = volume(&st.parts()[0]);
    let s = st.sketch(PlaneRef::Front, vec![polyline(&[from, to], false)]);
    st.add("Rib", rib_of(&st, s, RibDirection::Parallel, flip));
    let parts = st.parts();
    assert_eq!(parts.len(), 1, "the rib is added to the bracket");
    let added = volume(&parts[0]) - before;
    assert!(close(added, 800.0, 1e-6), "added {added} mm³, not 800");
}

#[test]
fn a_parallel_rib_fills_the_corner_between_its_line_and_the_part() {
    // Drawn either way, the side towards the corner is the one that meets the part.
    gusset((5.0, 25.0), (25.0, 5.0), false);
    gusset((5.0, 25.0), (25.0, 5.0), true);
    gusset((25.0, 5.0), (5.0, 25.0), false);
}

#[test]
fn a_parallel_rib_runs_a_short_line_on_to_the_walls() {
    gusset((10.0, 20.0), (20.0, 10.0), false);
}

#[test]
fn a_normal_rib_runs_from_its_plane_down_to_the_part() {
    let mut st = Studio::new();
    let s = st.sketch(
        PlaneRef::Top,
        vec![polyline(
            &[(-20.0, -20.0), (20.0, -20.0), (20.0, 20.0), (-20.0, 20.0)],
            true,
        )],
    );
    st.extrude(ExtrudeFeature {
        sketches: vec![s],
        depth: 5.0,
        depth_expr: "5 mm".into(),
        ..Default::default()
    });
    let before = volume(&st.parts()[0]);
    let frame = PlaneFrame {
        origin: [0.0, 0.0, 20.0],
        u: [1.0, 0.0, 0.0],
        v: [0.0, 1.0, 0.0],
    };
    let pf = st.add(
        "Plane",
        FeatureKind::Plane(cadrs_core::plane::PlaneFeature {
            entities: vec![cadrs_core::plane::PlaneEntity::Plane(PlaneRef::Top)],
            offset: 20.0,
            offset_expr: "20 mm".into(),
            ..Default::default()
        }),
    );
    let line = st.sketch(
        PlaneRef::Feature(FeaturePlane::new(pf.0, frame)),
        vec![polyline(&[(-10.0, 0.0), (10.0, 0.0)], false)],
    );
    // Asked to run up, it runs down: up meets nothing.
    st.add("Rib", rib_of(&st, line, RibDirection::Normal, false));
    let parts = st.parts();
    assert_eq!(parts.len(), 1);
    // 20 long, 4 thick, from z = 20 down to the plate's top at 5: 15 high. Extend runs the
    // line's ends on along it, but they meet nothing there.
    let added = volume(&parts[0]) - before;
    assert!(close(added, 20.0 * 4.0 * 15.0, 1e-6), "added {added} mm³");
}
