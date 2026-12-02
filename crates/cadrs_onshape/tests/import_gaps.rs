//! What an Onshape import used to lose (#446): variables, an extrude up to a vertex and with a
//! start offset to one, a full round fillet, a feature pattern, a solid loft to a point and
//! Enclose.
//!
//! The fixture (`tests/fixtures/import_gaps`) is an Onshape Part Studio drawn for this test:
//!
//! - `#side` = 30 mm, `#count` = 3 and `#tall` = `#side/3`;
//! - **Box**: a 30 x 20 rectangle (its length dimensioned `#side`) extruded `#tall*2`, then
//!   **Round**, a full round fillet over its top between its two long sides;
//! - **Post**: a r 5 circle extruded up to a top corner of the box (20 mm);
//! - **Raised**: a r 5 circle extruded 5 mm from a start offset up to that corner;
//! - **Peg**: a r 3 x 10 mm cylinder, and **Pegs**, a linear pattern of that feature, `#count`
//!   of them `#side/2` apart along the box's first edge;
//! - **Pyramid**: a solid loft from a 20 x 20 square to a point 30 mm above its edge;
//! - **Enclosed**: three surfaces (**Tube**, a square extruded as a surface, and **Floor** and
//!   **Lid**, a line each extruded across its ends) made the 20 mm cube they close.
//!
//! The volumes are Onshape's own (`massproperties`), in mm3. Its `document.json` and
//! `elements.json` are cut down to what the importer reads.

use cadrs_core::document::{EndType, Feature, FeatureKind};
use cadrs_onshape::raw::RawDocument;
use cadrs_onshape::{Options, import_document};

/// What Onshape's parts measure, in the order they are made.
const ONSHAPE: [(&str, f64); 8] = [
    ("Box, rounded", 10712.388980384689),
    ("Post", 1570.7963267948971),
    ("Raised", 392.69908169872497),
    ("Peg", 282.7433388230814),
    ("Peg 2", 282.7433388230814),
    ("Peg 3", 282.7433388230814),
    ("Pyramid", 4000.0),
    ("Enclosed", 7999.999999999996),
];

struct Imported {
    features: Vec<Feature>,
    /// What the import said about each feature, by name.
    notes: Vec<(String, Vec<String>)>,
    build: cadrs_core::rebuild::Build,
}

impl Imported {
    fn feature(&self, name: &str) -> &Feature {
        self.features
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} imported"))
    }

    /// Nothing said about the feature: it came whole.
    fn whole(&self, name: &str) {
        let notes: Vec<&String> = self
            .notes
            .iter()
            .filter(|(n, _)| n == name)
            .flat_map(|(_, n)| n)
            .collect();
        assert!(notes.is_empty(), "{name} came whole: {notes:?}");
    }
}

fn imported() -> Imported {
    let raw = RawDocument {
        dir: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import_gaps"),
        id: "1878b21b1200c4068877962e".into(),
        name: "Import gaps".into(),
    };
    let imported = import_document(&raw, "test", &Options::default());
    let studio = imported
        .doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .expect("a Part Studio");
    let build = cadrs_core::rebuild::Rebuilder::new().rebuild(studio.features());
    assert!(build.errors.is_empty(), "it rebuilds: {:?}", build.errors);
    Imported {
        features: studio.features().to_vec(),
        notes: imported
            .report
            .elements
            .iter()
            .flat_map(|e| e.features.iter())
            .map(|f| (f.name.clone(), f.notes.clone()))
            .collect(),
        build,
    }
}

#[test]
fn the_parts_measure_what_onshape_s_do() {
    let got = imported();
    let volumes: Vec<f64> = got.build.parts.iter().map(|p| p.solid.volume()).collect();
    assert_eq!(volumes.len(), ONSHAPE.len(), "a part for each of Onshape's");
    for ((name, onshape), ours) in ONSHAPE.iter().zip(&volumes) {
        // (A mesh's volume: a cylinder's facets are a little inside it.)
        assert!(
            (ours - onshape).abs() < 0.01 * onshape,
            "{name}: Onshape's is {onshape:.1} mm3, ours {ours:.1}"
        );
    }
}

#[test]
fn variables_come_as_variables_and_fields_follow_them() {
    let got = imported();
    let variable = |name: &str| match &got.feature(name).kind {
        FeatureKind::Variable(v) => (v.name.clone(), v.expr.clone(), v.value),
        other => panic!("{name} is a variable, not {other:?}"),
    };
    assert_eq!(variable("#side"), ("side".into(), "30 mm".into(), 30.0));
    assert_eq!(variable("#count"), ("count".into(), "3".into(), 3.0));
    assert_eq!(variable("#tall"), ("tall".into(), "#side/3".into(), 10.0));
    for name in ["#side", "#count", "#tall"] {
        got.whole(name);
    }
    // The box's depth is Onshape's expression, and the pattern's count and distance.
    let FeatureKind::Extrude(box_) = &got.feature("Box").kind else {
        panic!("Box is an extrude");
    };
    assert_eq!((box_.depth_expr.as_str(), box_.depth), ("#tall*2", 20.0));
    let FeatureKind::Pattern(pegs) = &got.feature("Pegs").kind else {
        panic!("Pegs is a pattern");
    };
    let text = format!("{pegs:?}");
    assert!(text.contains("\"#side/2\""), "the distance: {text}");
    assert!(text.contains("\"#count\""), "the count: {text}");
    // The sketch's dimension too.
    let FeatureKind::Sketch(s) = &got.feature("Sketch box").kind else {
        panic!("Sketch box is a sketch");
    };
    assert!(
        s.geometry.expressions.iter().any(|(_, e)| e == "#side"),
        "the length dimension follows #side: {:?}",
        s.geometry.expressions
    );
}

#[test]
fn extrude_ends_at_a_vertex() {
    let got = imported();
    let FeatureKind::Extrude(post) = &got.feature("Post").kind else {
        panic!("Post is an extrude");
    };
    assert_eq!(post.end, EndType::UpToVertex);
    got.whole("Post");
    // A start offset up to a vertex is a blind one to its height, said so.
    let FeatureKind::Extrude(raised) = &got.feature("Raised").kind else {
        panic!("Raised is an extrude");
    };
    assert_eq!(raised.start_offset.as_ref().map(|o| o.value), Some(20.0));
}

#[test]
fn enclose_makes_the_solid_its_surfaces_close() {
    let got = imported();
    got.whole("Enclosed");
    let FeatureKind::Enclose(x) = &got.feature("Enclosed").kind else {
        panic!("Enclosed is an Enclose");
    };
    assert_eq!(x.parts.len(), 3, "the tube, the floor and the lid");
    assert!(!x.keep_tools);
    // The surfaces are used up: only solids are left.
    assert!(
        got.build
            .parts
            .iter()
            .all(|p| p.kind == cadrs_core::PartKind::Solid)
    );
}

#[test]
fn full_round_pattern_and_loft_come_whole() {
    let got = imported();
    for name in ["Round", "Pegs", "Pyramid"] {
        got.whole(name);
    }
    let FeatureKind::Fillet(round) = &got.feature("Round").kind else {
        panic!("Round is a fillet");
    };
    assert!(format!("{round:?}").contains("FullRound"), "{round:?}");
    let FeatureKind::Loft(loft) = &got.feature("Pyramid").kind else {
        panic!("Pyramid is a loft");
    };
    assert!(
        matches!(
            loft.profiles.last(),
            Some(cadrs_core::advanced::LoftProfile::SketchPoint { .. })
        ),
        "its last profile is the point: {:?}",
        loft.profiles
    );
}
