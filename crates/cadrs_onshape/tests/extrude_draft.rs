//! An Onshape extrude's draft arrives as the cadrs extrude's draft (#446), leaning the way
//! Onshape's does.
//!
//! The fixture (`tests/fixtures/extrude_draft`) is an Onshape document drawn for this test: r 10 mm
//! circles on Top, each extruded 10 mm as a part of its own, with the draft the feature's name
//! says (5 degrees; the second end's, where it has one, 10 degrees), and a r 20 x 20 mm block with a
//! drafted cut. The volumes are Onshape's own (`massproperties`), in mm3. Its `document.json` and
//! `elements.json` are cut down to what the importer reads.

use cadrs_core::document::FeatureKind;
use cadrs_core::draft::ExtrudeDraft;
use cadrs_onshape::raw::RawDocument;
use cadrs_onshape::{Options, import_document};

/// What Onshape's parts measure, in the order they are made.
const ONSHAPE: [(&str, f64); 8] = [
    ("Plain", 3141.592653589794),
    ("Draft", 3424.461925063776),
    ("Draft opposite", 2874.754439852907),
    ("Draft two ends", 6566.05457865357),
    ("Draft two ends both", 7152.560758701215),
    ("Draft second only", 5761.796392780468),
    ("Draft symmetric", 6848.9238501275595),
    ("Draft remove", 21708.279303654574),
];

/// The extrudes cadrs can't draft as Onshape does: their two ends are drafted differently.
const ENDS_DIFFER: [&str; 3] = ["Draft two ends", "Draft two ends both", "Draft second only"];

struct Imported {
    /// Each extrude's draft and what the import said about it, by name.
    extrudes: Vec<(String, Option<ExtrudeDraft>, Vec<String>)>,
    /// The parts' volumes (mm3), in the order they are made.
    volumes: Vec<f64>,
}

fn imported() -> Imported {
    let raw = RawDocument {
        dir: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/extrude_draft"),
        id: "1878b21b1200c4068877962e".into(),
        name: "Extrude draft".into(),
    };
    let imported = import_document(&raw, "test", &Options::default());
    let notes = |name: &str| -> Vec<String> {
        imported
            .report
            .elements
            .iter()
            .flat_map(|e| e.features.iter())
            .filter(|f| f.name == name)
            .flat_map(|f| f.notes.clone())
            .collect()
    };
    let studio = imported
        .doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .expect("a Part Studio");
    let extrudes = studio
        .features()
        .iter()
        .filter_map(|f| match &f.kind {
            FeatureKind::Extrude(x) => Some((f.name.clone(), x.draft.clone(), notes(&f.name))),
            _ => None,
        })
        .collect();
    let build = cadrs_core::rebuild::Rebuilder::new().rebuild(studio.features());
    assert!(build.errors.is_empty(), "it rebuilds: {:?}", build.errors);
    Imported {
        extrudes,
        volumes: build.parts.iter().map(|p| p.solid.volume()).collect(),
    }
}

#[test]
fn a_draft_leans_the_way_onshape_s_does() {
    let got = imported();
    let draft = |name: &str| {
        let (_, draft, notes) = got
            .extrudes
            .iter()
            .find(|(n, ..)| n == name)
            .unwrap_or_else(|| panic!("{name} imported"));
        assert!(
            !notes.iter().any(|n| n.contains("draft")),
            "{name}: its draft imported: {notes:?}"
        );
        draft.clone()
    };
    assert_eq!(draft("Plain"), None);
    // Onshape's sides lean out; with its "Opposite direction", in. (cadrs's flip leans out.)
    for (name, out) in [
        ("Draft", true),
        ("Draft opposite", false),
        ("Draft symmetric", true),
        ("Draft remove", true),
    ] {
        let d = draft(name).unwrap_or_else(|| panic!("{name} has a draft"));
        assert!(
            (d.angle - 5.0).abs() < 1e-9,
            "{name}: 5 degrees, got {}",
            d.angle
        );
        assert_eq!(
            d.flip,
            out,
            "{name}: leans {}",
            if out { "out" } else { "in" }
        );
    }
}

#[test]
fn drafted_parts_measure_what_onshape_s_do() {
    let got = imported();
    assert_eq!(
        got.volumes.len(),
        ONSHAPE.len(),
        "a part for each of Onshape's"
    );
    for ((name, onshape), ours) in ONSHAPE.iter().zip(&got.volumes) {
        if ENDS_DIFFER.contains(name) {
            continue;
        }
        // (A mesh's volume: a cone's facets are a little inside it.)
        assert!(
            (ours - onshape).abs() < 0.01 * onshape,
            "{name}: Onshape's is {onshape:.1} mm3, ours {ours:.1}"
        );
    }
}

/// Onshape drafts each end by itself, cadrs both alike: an extrude whose ends differ says so
/// and comes without a draft, not with a wrong one.
#[test]
fn ends_drafted_differently_are_reported() {
    let got = imported();
    for name in ENDS_DIFFER {
        let (_, draft, notes) = got.extrudes.iter().find(|(n, ..)| n == name).unwrap();
        assert_eq!(*draft, None, "{name}");
        assert!(
            notes.iter().any(|n| n.contains("drafted differently")),
            "{name}: {notes:?}"
        );
    }
}
