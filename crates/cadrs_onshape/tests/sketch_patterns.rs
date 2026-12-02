//! Onshape sketch patterns arrive as cadrs sketch patterns (#346), not as loose copies.
//!
//! The fixture (`tests/fixtures/sketch_patterns`) is an Onshape document drawn for this test:
//! Sketch 1 has a circle and a line patterned 3 times round the origin with Onshape's circular
//! sketch pattern, Sketch 2 one circle the same way from another place. Its `document.json` and
//! `elements.json` are cut down to what the importer reads.

use cadrs_onshape::raw::RawDocument;
use cadrs_onshape::{Options, import_document};
use cadrs_sketch::pattern::PatternKind;
use cadrs_sketch::{CurveKind, Sketch, Vec2};

fn sketches() -> Vec<(String, Sketch, Vec<String>)> {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sketch_patterns");
    let raw = RawDocument {
        dir,
        id: "1878b21b1200c4068877962e".into(),
        name: "Sketch patterns".into(),
    };
    let imported = import_document(&raw, "test", &Options::default());
    let notes: Vec<String> = imported
        .report
        .elements
        .iter()
        .flat_map(|e| e.features.iter().flat_map(|f| f.notes.clone()))
        .collect();
    let studio = imported
        .doc
        .elements
        .iter()
        .find(|e| !e.features().is_empty())
        .expect("a Part Studio");
    studio
        .features()
        .iter()
        .filter_map(|f| Some((f.name.clone(), f.sketch()?.geometry.clone(), notes.clone())))
        .collect()
}

/// Where the curves of a kind are (a circle by its centre, a line by its midpoint), sorted.
fn places(s: &Sketch, circles: bool) -> Vec<Vec2> {
    let mut out: Vec<Vec2> = s
        .curves
        .values()
        .filter(|c| !c.construction)
        .filter_map(|c| match c.kind {
            CurveKind::Circle { center, .. } if circles => Some(s.pos(center)),
            CurveKind::Line { a, b } if !circles => Some((s.pos(a) + s.pos(b)) * 0.5),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    out
}

#[test]
fn an_onshape_circular_sketch_pattern_arrives_as_a_pattern() {
    let all = sketches();
    assert_eq!(all.len(), 2, "two sketches");
    for (name, s, notes) in &all {
        assert!(
            !notes.iter().any(|n| n.contains("pattern")),
            "{name}: nothing about the pattern dropped: {notes:?}"
        );
        assert_eq!(s.patterns.len(), 1, "{name}: one native pattern");
        let p = s.patterns.values().next().unwrap();
        let PatternKind::Circular {
            count,
            angle,
            equal_spacing,
            ..
        } = p.kind
        else {
            panic!("{name}: a circular pattern, not {:?}", p.kind);
        };
        assert_eq!(count, 3, "{name}: three instances");
        assert!(equal_spacing, "{name}: spread over its angle");
        assert!(
            (angle.abs() - 360.0).abs() < 1e-6,
            "{name}: a full turn: {angle}"
        );
        assert_eq!(p.instances.len(), 2, "{name}: two copies");
        // The copies' curves are the pattern's, and stand where Onshape solved them: three
        // circles 120° apart round the centre.
        let circles = places(s, true);
        assert_eq!(circles.len(), 3, "{name}: {circles:?}");
        let r = circles[0].length();
        assert!(r > 1.0, "{name}: round the origin, not on it");
        for c in &circles {
            assert!(
                (c.length() - r).abs() < 1e-6,
                "{name}: on one circle: {circles:?}"
            );
        }
        let copies: Vec<_> = p.copies().collect();
        assert_eq!(copies.len(), 2 * p.curves.len(), "{name}");
    }
    // Sketch 1's lines turn with it.
    let (_, s1, _) = &all[0];
    let lines = places(s1, false);
    assert_eq!(lines.len(), 3, "{lines:?}");
    let r = lines[0].length();
    for l in &lines {
        assert!((l.length() - r).abs() < 1e-6, "{lines:?}");
    }
}

#[test]
fn an_imported_circular_pattern_follows_its_seed() {
    let all = sketches();
    let (_, mut s, _) = all.into_iter().next().unwrap();
    let id = *s.patterns.keys().collect::<Vec<_>>().first().unwrap();
    let seed = s.patterns[id].curves[0];
    let CurveKind::Circle { radius, .. } = s.curves[seed].kind else {
        panic!("the seed's first curve is the circle");
    };
    if let Some(c) = s.curves.get_mut(seed) {
        c.kind = CurveKind::Circle {
            center: match c.kind {
                CurveKind::Circle { center, .. } => center,
                _ => unreachable!(),
            },
            radius: radius * 2.0,
        };
    }
    cadrs_sketch::solve::solve(&mut s);
    for inst in &s.patterns[id].instances {
        let CurveKind::Circle { radius: r, .. } = s.curves[inst.curves[0]].kind else {
            panic!("a copied circle");
        };
        assert!((r - radius * 2.0).abs() < 1e-6, "the copy follows: {r}");
    }
}
