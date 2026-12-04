//! Issue #456: Publish geometry, and a Derived feature bringing a package in with one pick.
//!
//! The source: block A, 10 × 20 × 30 at the origin (6000 mm³; its top face 10 × 20 = 200 mm²),
//! plate B, 10 × 10 × 5 at x 20..30 (500 mm³, area 2(100 + 50 + 50) = 400 mm²), and a mate
//! connector at (5, 5, 30). The package: B, A's top face, one of A's 30 mm vertical edges, A's
//! sketch and the connector. So its part's volume is 500 mm³ and its area 400 + 200 mm².
#![cfg(feature = "brep")]

use cadrs_core::Document;
use cadrs_core::command::History;
use cadrs_core::commands::{AddExtrude, AddFeature, AddSketch, EditSketch};
use cadrs_core::derived::{DerivedFeature, DerivedSelection};
use cadrs_core::document::{EdgeRef, ExtrudeFeature, FaceRef, Feature, FeatureKind};
use cadrs_core::ids::{ElementId, FeatureId, PartId};
use cadrs_core::mate::{ConnectorOrigin, ConnectorRef, MateConnectorFeature};
use cadrs_core::publish::PublishFeature;
use cadrs_core::surfacing::CurveGeom;
use cadrs_sketch::{PlaneRef, SketchOp, Vec2};

fn fid(n: u128) -> FeatureId {
    FeatureId::from_u128(0x4560_0000 + n)
}

const CONNECTOR: u128 = 50;
const PUBLISH: u128 = 60;

#[track_caller]
fn close(what: &str, got: f64, want: f64) {
    assert!((got - want).abs() < 1e-6, "{what}: got {got}, want {want}");
}

/// A block [x0, x1] × [y0, y1] × [0, depth]: sketch `fid(2n)`, extrude `fid(2n + 1)`.
fn block(
    doc: &mut Document,
    h: &mut History,
    el: ElementId,
    n: u128,
    r: [f64; 4],
    depth: f64,
) -> PartId {
    let (sk, ex) = (fid(2 * n), fid(2 * n + 1));
    let [x0, y0, x1, y1] = r;
    h.execute(
        doc,
        &AddSketch {
            element: el,
            feature: sk,
            plane: Some(PlaneRef::Top),
        },
    )
    .unwrap();
    h.execute(
        doc,
        &EditSketch {
            element: el,
            feature: sk,
            op: SketchOp::AddPolyline {
                points: vec![
                    Vec2::new(x0, y0),
                    Vec2::new(x1, y0),
                    Vec2::new(x1, y1),
                    Vec2::new(x0, y1),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
        },
    )
    .unwrap();
    h.execute(
        doc,
        &AddExtrude {
            element: el,
            feature: ex,
            extrude: ExtrudeFeature {
                sketches: vec![sk],
                depth,
                depth_expr: format!("{depth} mm"),
                ..ExtrudeFeature::default()
            },
        },
    )
    .unwrap();
    PartId::new(ex, 0)
}

fn add(doc: &mut Document, h: &mut History, el: ElementId, n: u128, base: &str, kind: FeatureKind) {
    h.execute(
        doc,
        &AddFeature {
            element: el,
            feature: fid(n),
            base_name: base.into(),
            kind,
        },
    )
    .unwrap();
}

fn connector(offset: [f64; 3]) -> FeatureKind {
    FeatureKind::MateConnector(MateConnectorFeature {
        origin: Some(ConnectorOrigin::Origin),
        offset,
        offset_expr: offset.map(|x| format!("{x} mm")),
        ..MateConnectorFeature::default()
    })
}

fn build(doc: &Document, el: ElementId) -> std::sync::Arc<cadrs_core::rebuild::Build> {
    cadrs_core::rebuild::build(&doc.element(el).unwrap().active_features())
}

/// The source studio with blocks A and B and the connector; returns (doc, history, el, A, B).
fn source() -> (Document, History, ElementId, PartId, PartId) {
    let mut doc = Document::new("Publish");
    let mut h = History::default();
    let el = doc.elements[0].id;
    let a = block(&mut doc, &mut h, el, 1, [0.0, 0.0, 10.0, 20.0], 30.0);
    let b = block(&mut doc, &mut h, el, 2, [20.0, 0.0, 30.0, 10.0], 5.0);
    add(
        &mut doc,
        &mut h,
        el,
        CONNECTOR,
        "Mate connector",
        connector([5.0, 5.0, 30.0]),
    );
    (doc, h, el, a, b)
}

/// Every reference kind: B, A's top face, a vertical edge of A, A's sketch, the connector.
fn package(doc: &Document, el: ElementId, a: PartId, b: PartId) -> PublishFeature {
    let built = build(doc, el);
    let solid = &built.part(a).unwrap().solid;
    let top = solid
        .faces
        .iter()
        .find(|f| f.plane.is_some_and(|p| (p.origin[2] - 30.0).abs() < 1e-9))
        .expect("A's top face");
    let seed = top.loops[0][0];
    let edge = solid
        .edges
        .iter()
        .find(|e| {
            let (p, q) = (e.points[0], *e.points.last().unwrap());
            (p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9 && (p[2] - q[2]).abs() > 29.0
        })
        .expect("a vertical edge of A");
    let mid = edge.points[edge.points.len() / 2];
    PublishFeature {
        name: "PUB-front".into(),
        faces: vec![FaceRef {
            part: a,
            face: top.name,
            seed,
        }],
        parts: vec![b],
        edges: vec![EdgeRef {
            part: a,
            edge: edge.name,
            seed: mid,
        }],
        sketches: vec![fid(2)],
        connectors: vec![fid(CONNECTOR)],
    }
}

#[test]
fn a_package_is_one_part_beside_what_it_copies() {
    let (mut doc, mut h, el, a, b) = source();
    let p = package(&doc, el, a, b);
    add(
        &mut doc,
        &mut h,
        el,
        PUBLISH,
        "Publish geometry",
        FeatureKind::Publish(p),
    );
    assert_eq!(
        doc.element(el).unwrap().feature(fid(PUBLISH)).unwrap().name,
        "Publish geometry 1"
    );
    let built = build(&doc, el);
    assert!(built.errors.is_empty(), "{:?}", built.errors);
    // A and B are untouched; the package is a third part.
    assert_eq!(built.parts.len(), 3);
    close("A", built.part(a).unwrap().mass.unwrap().volume, 6000.0);
    close("B", built.part(b).unwrap().mass.unwrap().volume, 500.0);
    assert_eq!(built.published.len(), 1);
    let pubd = &built.published[0];
    assert_eq!(pubd.name, "PUB-front");
    assert_eq!(pubd.sketches, vec![fid(2)]);
    assert_eq!(pubd.connectors, vec![fid(CONNECTOR)]);
    assert!(pubd.curve);
    let part = built.part(pubd.part.expect("it has a part")).unwrap();
    assert_eq!(part.name, "PUB-front");
    let m = part.mass.unwrap();
    close("package volume", m.volume, 500.0);
    close("package area", m.surface_area, 400.0 + 200.0);
    // Its faces are its own (none shares a name with A's or B's).
    let theirs: Vec<_> = [a, b]
        .iter()
        .flat_map(|p| built.part(*p).unwrap().solid.faces.iter().map(|f| f.name))
        .collect();
    assert!(part.solid.faces.iter().all(|f| !theirs.contains(&f.name)));
    // See-through in the package colour.
    assert!(
        part.solid
            .looks
            .iter()
            .all(|(_, l)| *l == cadrs_core::publish::look())
    );
    assert_eq!(part.solid.looks.len(), part.solid.faces.len());
    // The edge: a 30 mm straight curve.
    let Some(CurveGeom::Bspline(pieces)) = built.curves.get(&fid(PUBLISH)) else {
        panic!("no curve");
    };
    assert_eq!(pieces.len(), 1);
    let (s, e) = (pieces[0].poles[0], *pieces[0].poles.last().unwrap());
    close("edge length", (e - s).norm(), 30.0);
    // A package doesn't take a "Part N": the next new part is Part 3.
    block(&mut doc, &mut h, el, 3, [40.0, 0.0, 50.0, 10.0], 5.0);
    let built = build(&doc, el);
    assert!(
        built.parts.iter().any(|p| p.name == "Part 3"),
        "{:?}",
        built.parts.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
}

#[test]
fn an_empty_package_is_a_problem_and_a_part_less_one_builds() {
    assert!(PublishFeature::default().problem().is_some());
    let (mut doc, mut h, el, _, _) = source();
    add(
        &mut doc,
        &mut h,
        el,
        PUBLISH,
        "Publish geometry",
        FeatureKind::Publish(PublishFeature {
            connectors: vec![fid(CONNECTOR)],
            ..Default::default()
        }),
    );
    let built = build(&doc, el);
    assert!(built.errors.is_empty(), "{:?}", built.errors);
    assert_eq!(built.parts.len(), 2, "no part for a package of a connector");
    assert_eq!(built.published[0].name, "Published 1");
    assert_eq!(built.published[0].part, None);
}

#[test]
fn a_derived_feature_brings_the_whole_package_in_with_one_pick() {
    let (mut doc, mut h, el, a, b) = source();
    let p = package(&doc, el, a, b);
    add(
        &mut doc,
        &mut h,
        el,
        PUBLISH,
        "Publish geometry",
        FeatureKind::Publish(p),
    );
    let studio = doc.element(el).unwrap().active_features();
    // The host: a connector at (0, 0, 100) and a Derived feature picking only the package,
    // placed there.
    let loc = fid(70);
    let derived = fid(71);
    let mut d = DerivedFeature::new(None, el);
    d.studio = studio;
    d.source_name = "System skeleton".into();
    d.selection = DerivedSelection {
        all: false,
        packages: vec![fid(PUBLISH)],
        ..Default::default()
    };
    d.locations = vec![ConnectorRef::Feature(loc)];
    let host = vec![
        Feature {
            id: loc,
            name: "Mate connector 1".into(),
            kind: connector([0.0, 0.0, 100.0]),
            suppress_by: None,
        },
        Feature {
            id: derived,
            name: "Derived 1".into(),
            kind: FeatureKind::Derived(Box::new(d)),
            suppress_by: None,
        },
    ];
    let built = cadrs_core::rebuild::build(&host);
    assert!(built.errors.is_empty(), "{:?}", built.errors);
    assert!(built.warnings.is_empty(), "{:?}", built.warnings);
    // Only the package's part: not A, not B.
    assert_eq!(built.parts.len(), 1);
    let part = &built.parts[0];
    assert_eq!(part.name, "PUB-front");
    close("volume", part.mass.unwrap().volume, 500.0);
    close("moved up", part.solid.bounds().unwrap().0[2], 100.0);
    // It keeps its look.
    assert!(!part.solid.looks.is_empty());
    assert!(
        part.solid
            .looks
            .iter()
            .all(|(_, l)| *l == cadrs_core::publish::look())
    );
    assert!(
        part.solid
            .looks
            .iter()
            .all(|(n, _)| part.solid.faces.iter().any(|f| f.name == *n))
    );
    let out = &built.derived[&derived];
    assert_eq!(out.sketches.len(), 1, "the package's sketch");
    assert_eq!(out.connectors.len(), 1, "the package's connector");
    assert_eq!(out.curves.len(), 1, "the package's edges");
    assert_eq!(out.curves[0].1, "PUB-front");
    // The connector and the curve moved with it.
    let c = built.connectors[&out.connectors[0].0];
    close("connector z", c.origin[2], 130.0);
    let Some(CurveGeom::Bspline(pieces)) = built.curves.get(&out.curves[0].0) else {
        panic!("no derived curve");
    };
    let zs: Vec<f64> = [pieces[0].poles[0], *pieces[0].poles.last().unwrap()]
        .iter()
        .map(|p| p.z)
        .collect();
    close("curve bottom", zs[0].min(zs[1]), 100.0);
    close("curve top", zs[0].max(zs[1]), 130.0);
}

#[test]
fn what_is_built_after_a_package_leaves_it_alone() {
    let (mut doc, mut h, el, a, b) = source();
    let p = package(&doc, el, a, b);
    add(
        &mut doc,
        &mut h,
        el,
        PUBLISH,
        "Publish geometry",
        FeatureKind::Publish(p),
    );
    // An Add block over B (and over the package's copy of B): it joins B, not the package.
    block(&mut doc, &mut h, el, 3, [20.0, 0.0, 30.0, 10.0], 8.0);
    let mut features = doc.element(el).unwrap().active_features();
    for f in &mut features {
        if let (true, FeatureKind::Extrude(x)) = (f.id == fid(7), &mut f.kind) {
            x.op = cadrs_core::document::BooleanOp::Add;
        }
    }
    let built = cadrs_core::rebuild::build(&features);
    assert!(built.errors.is_empty(), "{:?}", built.errors);
    assert_eq!(built.parts.len(), 3);
    let pubd = &built.published[0];
    let part = built
        .part(pubd.part.expect("the package's part is still there"))
        .unwrap();
    close("package volume", part.mass.unwrap().volume, 500.0);
    close(
        "B grown",
        built.part(b).unwrap().mass.unwrap().volume,
        800.0,
    );
}
