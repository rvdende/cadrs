//! Issue #409: a torus with a slot cut through one side, the slot filled by a new part (one cut
//! face extruded up to the other), and the two parts joined. The fixture is the reporter's
//! document (`tests/fixtures/issue409_torus_slot.ron`), which stops before the union: a slot
//! 38 mm wide through a torus whose hole is 40 mm across. The kernel's own tests have the
//! slots round it (`cadrs_kernel`'s `tests/issue_reports.rs`).

use cadrs_core::document::{BooleanFeature, BooleanKind, Feature, FeatureKind};
use cadrs_core::ids::FeatureId;

#[test]
fn the_part_filling_a_torus_slot_joins_the_torus() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/issue409_torus_slot.ron"
    );
    let doc = cadrs_core::Store::load_path(std::path::Path::new(path))
        .unwrap()
        .document;
    let studio = doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .unwrap();
    let mut features = studio.active_features();
    let apart = cadrs_core::rebuild::build(&features);
    assert!(apart.errors.is_empty(), "{:?}", apart.errors);
    assert_eq!(apart.parts.len(), 2, "the slotted torus and the fill");
    let (volume, area): (f64, f64) = apart
        .parts
        .iter()
        .map(|p| p.mass.as_ref().unwrap())
        .fold((0.0, 0.0), |(v, a), m| (v + m.volume, a + m.surface_area));
    // The fill is a prism 38 mm long, so one cut face is its volume over 38; four of them (two
    // a part) are inside the joined body.
    let cut = apart.parts[1].mass.as_ref().unwrap().volume / 38.0;

    // Either part picked first.
    for fill_first in [false, true] {
        let mut tools: Vec<_> = apart.parts.iter().map(|p| p.id).collect();
        if fill_first {
            tools.reverse();
        }
        let union = BooleanFeature {
            op: BooleanKind::Union,
            tools,
            targets: vec![],
            keep_tools: false,
            keep_remainder: false,
            offset: None,
        };
        features.push(Feature::new(
            FeatureId::new(),
            "Boolean 1",
            FeatureKind::Boolean(union),
        ));
        let joined = cadrs_core::rebuild::build(&features);
        features.pop();
        assert!(
            joined.errors.is_empty(),
            "fill first {fill_first}: {:?}",
            joined.errors
        );
        assert_eq!(joined.parts.len(), 1, "one part, fill first {fill_first}");
        let m = joined.parts[0].mass.as_ref().unwrap();
        assert!(
            (m.volume - volume).abs() < 1e-9 * volume,
            "volume {} of {volume}, fill first {fill_first}",
            m.volume
        );
        let want = area - 4.0 * cut;
        assert!(
            (m.surface_area - want).abs() < 1e-9 * want,
            "area {} of {want}, fill first {fill_first}",
            m.surface_area
        );
    }
}
