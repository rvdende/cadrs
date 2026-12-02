//! Onshape sketch patterns arrive as cadrs sketch patterns (#346), not as loose copies.
//!
//! The fixture (`tests/fixtures/sketch_patterns`) is an Onshape document drawn for this test:
//! Sketch 1 has a circle and a line patterned 3 times round the origin with Onshape's circular
//! sketch pattern, Sketch 2 one circle the same way from another place, Sketch 3 a rectangle
//! patterned 3 times 25 mm apart with its linear sketch pattern. Its `document.json` and
//! `elements.json` are cut down to what the importer reads.

use cadrs_onshape::raw::RawDocument;
use cadrs_onshape::{Options, import_document};
use cadrs_sketch::pattern::PatternKind;
use cadrs_sketch::{CurveKind, Sketch, Vec2};

fn fixture() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sketch_patterns")
}

fn sketches() -> Vec<(String, Sketch, Vec<String>)> {
    sketches_in(fixture())
}

fn sketches_in(dir: std::path::PathBuf) -> Vec<(String, Sketch, Vec<String>)> {
    let raw = RawDocument {
        dir,
        id: "1878b21b1200c4068877962e".into(),
        name: "Sketch patterns".into(),
    };
    let imported = import_document(&raw, "test", &Options::default());
    // What the import says about each feature, by name.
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
    studio
        .features()
        .iter()
        .filter_map(|f| Some((f.name.clone(), f.sketch()?.geometry.clone(), notes(&f.name))))
        .collect()
}

/// Nothing about the sketch's patterns was dropped, and its geometry is where Onshape solved
/// it.
fn imported_whole(name: &str, notes: &[String]) {
    assert!(
        !notes.iter().any(|n| n.to_lowercase().contains("pattern")),
        "{name}: nothing about the pattern dropped: {notes:?}"
    );
    assert!(
        !notes.iter().any(|n| n.contains("moved")),
        "{name}: the geometry stays where Onshape solved it: {notes:?}"
    );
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
    assert_eq!(all.len(), 3, "three sketches");
    for (name, s, notes) in &all[..2] {
        imported_whole(name, notes);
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
        let now = match s.curves[seed].kind {
            CurveKind::Circle { radius, .. } => radius,
            _ => 0.0,
        };
        // (Nothing holds the seed's radius, so the solve settles it between the old and the
        // new; the copies keep up with it.)
        assert!(
            (now - radius).abs() > 1.0,
            "the seed grew: {radius} → {now}"
        );
        assert!(
            (r - now).abs() < 1e-6,
            "the copy follows: {r}, the seed {now}"
        );
    }
}

#[test]
fn an_onshape_linear_sketch_pattern_arrives_as_a_pattern() {
    let all = sketches();
    let (name, s, notes) = &all[2];
    imported_whole(name, notes);
    assert_eq!(s.patterns.len(), 1, "{name}: one native pattern");
    let p = s.patterns.values().next().unwrap();
    let PatternKind::Linear { first, second } = p.kind else {
        panic!("{name}: a linear pattern, not {:?}", p.kind);
    };
    assert_eq!(first.count, 3);
    assert!(second.is_none_or(|d| d.count == 1), "{second:?}");
    assert!(
        (first.spacing.abs() - 25.0).abs() < 1e-6,
        "25 mm: {}",
        first.spacing
    );
    assert_eq!(p.curves.len(), 4, "the rectangle's four lines");
    assert_eq!(p.instances.len(), 2);
    // Three rectangles, each 25 mm on from the last.
    assert_eq!(places(s, false).len(), 12, "three rectangles");
    let middle = |curves: &[cadrs_sketch::CurveId]| -> Vec2 {
        let mut sum = Vec2::ZERO;
        for c in curves {
            if let CurveKind::Line { a, b } = s.curves[*c].kind {
                sum += (s.pos(a) + s.pos(b)) * 0.5;
            }
        }
        sum / curves.len() as f64
    };
    let seed = middle(&p.curves);
    for inst in &p.instances {
        let d = middle(&inst.curves).distance(seed);
        assert!(
            (d - 25.0 * inst.i as f64).abs() < 1e-6,
            "instance {}: {d} mm",
            inst.i
        );
    }
}

/// A copy of the fixture with `edit` applied to Sketch `sketch`'s pattern constraint's
/// parameters, imported.
fn with_pattern_parameters(
    tag: &str,
    sketch: &str,
    edit: impl Fn(&mut serde_json::Value),
) -> Vec<(String, Sketch, Vec<String>)> {
    let dir = std::env::temp_dir().join(format!("cadrs_onshape_{tag}_{}", std::process::id()));
    let el = "9ea32dd52e490dfe12be5efd";
    std::fs::create_dir_all(dir.join(el)).unwrap();
    for f in [
        "document.json",
        "elements.json",
        &format!("{el}/sketches.json"),
    ] {
        std::fs::copy(fixture().join(f), dir.join(f)).unwrap();
    }
    let text = std::fs::read_to_string(fixture().join(el).join("features.json")).unwrap();
    let mut features: serde_json::Value = serde_json::from_str(&text).unwrap();
    let feature = features["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == sketch)
        .unwrap();
    for c in feature["constraints"].as_array_mut().unwrap() {
        if c["constraintType"]
            .as_str()
            .is_some_and(|t| t.ends_with("_PATTERN"))
        {
            for p in c["parameters"].as_array_mut().unwrap() {
                edit(p);
            }
        }
    }
    std::fs::write(dir.join(el).join("features.json"), features.to_string()).unwrap();
    let all = sketches_in(dir.clone());
    let _ = std::fs::remove_dir_all(&dir);
    all
}

/// A count given by a variable (`#n`, which the importer does not evaluate here) is read off
/// the instances: still a pattern of three, circular and linear.
#[test]
fn a_pattern_counted_by_a_variable_arrives_as_a_pattern() {
    for (sketch, i) in [("Sketch 1", 0), ("Sketch 3", 2)] {
        let all = with_pattern_parameters("count_var", sketch, |p| {
            if p["parameterId"] == "patternc1" {
                p["expression"] = serde_json::Value::String("#n".into());
            }
        });
        let (name, s, notes) = &all[i];
        imported_whole(name, notes);
        let p = s.patterns.values().next().expect("a native pattern");
        let count = match p.kind {
            PatternKind::Circular { count, .. } => count,
            PatternKind::Linear { first, .. } => first.count,
        };
        assert_eq!(count, 3, "{name}");
        assert_eq!(p.instances.len(), 2, "{name}");
    }
}

/// An open circular pattern (Onshape's `openPattern`: its instances spread over a part of a
/// turn) keeps its span: the fixture's Sketch 2 marked open, its three instances 120° apart
/// are a 240° pattern.
#[test]
fn an_open_onshape_circular_pattern_keeps_its_span() {
    let all = with_pattern_parameters("open_pattern", "Sketch 2", |p| {
        if p["parameterId"] == "openPattern" {
            p["value"] = serde_json::Value::Bool(true);
        }
    });
    let (name, s, notes) = &all[1];
    imported_whole(name, notes);
    let p = s.patterns.values().next().expect("a native pattern");
    let PatternKind::Circular {
        count,
        angle,
        equal_spacing,
        ..
    } = p.kind
    else {
        panic!("{:?}", p.kind);
    };
    assert_eq!(count, 3);
    assert!(equal_spacing);
    assert!((angle.abs() - 240.0).abs() < 1e-6, "{angle}");
    // The copies stay where Onshape put them.
    assert_eq!(places(s, true).len(), 3);
}

/// A copy of the fixture with `edit` applied to Sketch `sketch`'s constraints, imported.
fn with_constraints(
    tag: &str,
    sketch: &str,
    edit: impl Fn(&mut Vec<serde_json::Value>),
) -> Vec<(String, Sketch, Vec<String>)> {
    let dir = std::env::temp_dir().join(format!("cadrs_onshape_{tag}_{}", std::process::id()));
    let el = "9ea32dd52e490dfe12be5efd";
    std::fs::create_dir_all(dir.join(el)).unwrap();
    for f in [
        "document.json",
        "elements.json",
        &format!("{el}/sketches.json"),
    ] {
        std::fs::copy(fixture().join(f), dir.join(f)).unwrap();
    }
    let text = std::fs::read_to_string(fixture().join(el).join("features.json")).unwrap();
    let mut features: serde_json::Value = serde_json::from_str(&text).unwrap();
    let feature = features["features"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|f| f["name"] == sketch)
        .unwrap();
    edit(feature["constraints"].as_array_mut().unwrap());
    std::fs::write(dir.join(el).join("features.json"), features.to_string()).unwrap();
    let all = sketches_in(dir.clone());
    let _ = std::fs::remove_dir_all(&dir);
    all
}

/// The sketch's pattern constraint.
fn pattern_constraint(constraints: &[serde_json::Value]) -> serde_json::Value {
    constraints
        .iter()
        .find(|c| {
            c["constraintType"]
                .as_str()
                .is_some_and(|t| t.ends_with("_PATTERN"))
        })
        .unwrap()
        .clone()
}

/// Every curve Onshape drew is there (`curves` of them, construction lines aside), and every curve a native pattern names exists (#435:
/// making one pattern native deleted curves another needed, and nothing put them back).
fn nothing_lost(name: &str, s: &Sketch, curves: usize, notes: &[String]) {
    let drawn = s.curves.values().filter(|c| !c.construction).count();
    assert_eq!(drawn, curves, "{name}: its curves ({notes:?})");
    for p in s.patterns.values() {
        for c in p
            .curves
            .iter()
            .chain(p.instances.iter().flat_map(|i| &i.curves))
        {
            assert!(
                s.curves.contains_key(*c),
                "{name}: a pattern's curve is gone"
            );
        }
    }
    assert!(
        !notes
            .iter()
            .any(|n| n.contains("nothing to pattern") || n.contains("was not made")),
        "{name}: {notes:?}"
    );
}

/// #435: two Onshape patterns with the same seed. Neither is made native (one's copies would
/// be the other's): the copies stay as geometry, all of them.
#[test]
fn patterns_that_share_a_seed_keep_their_copies() {
    let all = with_constraints("shared_seed", "Sketch 2", |constraints| {
        let mut twin = pattern_constraint(constraints);
        twin["entityId"] = "Twin.pattern".into();
        constraints.push(twin);
    });
    let (name, s, notes) = all.iter().find(|(n, ..)| n == "Sketch 2").unwrap();
    // Three circles: the seed and its two copies.
    nothing_lost(name, s, 3, notes);
    assert!(s.patterns.is_empty(), "{name}: neither is native");
}

/// #435: a chain of Onshape patterns, the second's seeds the first's copies. Neither is made
/// native, and every copy stays.
#[test]
fn a_pattern_of_another_pattern_s_copies_keeps_them() {
    let all = with_constraints("chained", "Sketch 3", |constraints| {
        let mut chain = pattern_constraint(constraints);
        chain["entityId"] = "Chain.pattern".into();
        let params = chain["parameters"].as_array_mut().unwrap();
        // Its seeds are the first pattern's first copies, its copies the second ones.
        params.retain(|p| {
            !p["parameterId"]
                .as_str()
                .is_some_and(|id| id.starts_with("localInstance") && id.ends_with(",0,0"))
        });
        for p in params.iter_mut() {
            let Some(id) = p["parameterId"].as_str().map(str::to_string) else {
                continue;
            };
            if let Some(g) = id.strip_suffix(",1,0") {
                p["parameterId"] = format!("{g},0,0").into();
            } else if let Some(g) = id.strip_suffix(",2,0") {
                p["parameterId"] = format!("{g},1,0").into();
            } else if id == "patternc1" || id == "previouspatternc1" {
                p["expression"] = "2.0".into();
            }
        }
        constraints.push(chain);
    });
    let (name, s, notes) = all.iter().find(|(n, ..)| n == "Sketch 3").unwrap();
    // Three rectangles of four lines: the seed and its two copies.
    nothing_lost(name, s, 12, notes);
    assert!(s.patterns.is_empty(), "{name}: neither is native");
}
