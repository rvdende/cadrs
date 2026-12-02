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

/// The same document at its third feature, the slot cut: the torus's silhouette (the outline
/// the view draws round a curved face) is drawn where the face is and not on across the slot.
/// It was: the lines round the hole ran on into the slot from both its sides.
#[test]
fn a_slotted_torus_has_no_silhouette_across_its_slot() {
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
    let features = studio.active_features();
    // Sketch 1 and Revolve 1: the whole torus. Its grid has nothing to leave out.
    let whole = cadrs_core::rebuild::build(&features[..2]);
    let torus = &whole.parts[0].solid;
    assert!(!torus.grids.is_empty());
    assert!(torus.grids.iter().all(|g| g.cover.is_none()));
    // With Sketch 2 and Extrude 1, the slot: |x| < 19, y > 0.
    let cut = cadrs_core::rebuild::build(&features[..4]);
    assert!(cut.errors.is_empty(), "{:?}", cut.errors);
    let ring = &cut.parts[0].solid;
    assert!(ring.grids.iter().any(|g| g.cover.is_some()));
    let norm = |v: [f64; 3]| {
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        v.map(|x| x / l)
    };
    // Views from all round and above, the report's among them.
    let views = [
        [1.0, -1.0, 1.0],
        [-1.0, -1.0, 1.0],
        [1.0, 1.0, 1.0],
        [-1.0, 1.0, 0.6],
        [0.0, -1.0, 0.4],
        [0.3, 1.0, 2.0],
        [0.05, 0.02, 1.0],
    ];
    for back in views.map(norm) {
        let lines = |s: &cadrs_core::Solid| -> Vec<[[f64; 3]; 2]> {
            s.grids
                .iter()
                .flat_map(|g| g.silhouette(back))
                .map(|[a, b]| [a.0, b.0])
                .collect()
        };
        let (was, now) = (lines(torus), lines(ring));
        // Inside the slot by more than a sample of the grid's cover (a cell is up to 3.5 mm
        // across the meridians, sampled 8 times).
        let inside = |p: [f64; 3]| p[0].abs() < 19.0 - 0.6 && p[1] > 0.0;
        let stray = now.iter().flatten().filter(|p| inside(**p)).count();
        assert_eq!(stray, 0, "silhouette in the slot, seen from {back:?}");
        // What the whole torus draws outside the slot is all still drawn: the same length.
        let length = |l: &[[[f64; 3]; 2]], keep: &dyn Fn([f64; 3]) -> bool| -> f64 {
            l.iter()
                .filter(|[a, b]| keep(*a) && keep(*b))
                .map(|[a, b]| {
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
                })
                .sum()
        };
        let clear = |p: [f64; 3]| p[0].abs() > 19.0 + 0.6 || p[1] < 0.0;
        let (before, after) = (length(&was, &clear), length(&now, &clear));
        assert!(before > 100.0, "the torus has an outline from {back:?}");
        assert!(
            (before - after).abs() < 1e-6 * before,
            "outline outside the slot {after} of {before}, seen from {back:?}"
        );
        // And it runs up to the cut: to within a sample of x = ±19 on both sides, wherever
        // the whole torus's outline crossed the cut.
        for side in [-1.0, 1.0] {
            let crossed = was
                .iter()
                .any(|[a, b]| a[1] > 0.0 && (a[0] - side * 19.0) * (b[0] - side * 19.0) <= 0.0);
            if !crossed {
                continue;
            }
            let reach = now
                .iter()
                .flatten()
                .filter(|p| p[1] > 0.0 && p[0] * side > 0.0)
                .map(|p| (p[0].abs() - 19.0).abs())
                .fold(f64::INFINITY, f64::min);
            assert!(
                reach < 0.6,
                "the outline stops {reach} short of the cut, from {back:?}"
            );
        }
    }
}
