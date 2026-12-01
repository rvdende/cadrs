//! The feature trees of the controlled parts of *SLDPRT format research* (blussyya), checked
//! against what each part is and against the KeyWords index SolidWorks writes beside the tree.
//! Without the corpus (`CADRS_SLDPRT_CORPUS`, else `~/work/ext/sldprt-research-dump`) the tests
//! pass without checking anything (the parts are not ours to commit).

use std::path::PathBuf;

use cadrs_sldprt::SwDocument;
use cadrs_sldprt::features::{Feature, FeatureKind, FeatureTree, Sketch};

fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("CADRS_SLDPRT_CORPUS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("work/ext/sldprt-research-dump"))
        })?;
    dir.is_dir().then_some(dir)
}

/// (version, model name, document) of every controlled part.
fn controlled() -> Vec<(String, String, SwDocument)> {
    let Some(dir) = corpus() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for version in ["SW2011", "SW2022"] {
        let Ok(rd) = std::fs::read_dir(dir.join("test files new").join(version)) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path().join("model.SLDPRT");
            if let Ok(b) = std::fs::read(&p) {
                let name = e.file_name().to_string_lossy().into_owned();
                let doc =
                    SwDocument::read(&b).unwrap_or_else(|err| panic!("{version}/{name}: {err}"));
                out.push((version.to_string(), name, doc));
            }
        }
    }
    out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    out
}

fn find<'a>(t: &'a FeatureTree, name: &str) -> &'a Feature {
    t.features
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no feature {name}"))
}

fn sketch<'a>(t: &'a FeatureTree, name: &str) -> &'a Sketch {
    match &find(t, name).kind {
        FeatureKind::Sketch(s) => s,
        k => panic!("{name} is {k:?}"),
    }
}

/// An arc in mm: centre, radius, whether it is a full circle.
type Arc = ([f64; 2], f64, bool);

/// The real (non-construction) geometry of a sketch, in mm: lines as end points, and arcs.
fn outline(s: &Sketch) -> (Vec<[f64; 4]>, Vec<Arc>) {
    let p = |i: usize| [s.points[i].x * 1000.0, s.points[i].y * 1000.0];
    let lines = s
        .lines
        .iter()
        .filter(|l| !l.construction)
        .map(|l| {
            let (a, b) = (p(l.start), p(l.end));
            [a[0], a[1], b[0], b[1]]
        })
        .collect();
    let arcs = s
        .arcs
        .iter()
        .filter(|a| !a.construction)
        .map(|a| {
            let (c, st) = (p(a.centre), p(a.start));
            (
                c,
                ((st[0] - c[0]).powi(2) + (st[1] - c[1]).powi(2)).sqrt(),
                a.start == a.end,
            )
        })
        .collect();
    (lines, arcs)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// The bounding box of a sketch's real lines, in mm.
fn line_box(s: &Sketch) -> [f64; 4] {
    let (lines, _) = outline(s);
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for l in lines {
        for (x, y) in [(l[0], l[1]), (l[2], l[3])] {
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    b
}

fn depth(t: &FeatureTree, name: &str) -> f64 {
    match &find(t, name).kind {
        FeatureKind::Extrude(e) => e
            .depth
            .as_ref()
            .map(|d| d.value * 1000.0)
            .unwrap_or(f64::NAN),
        k => panic!("{name} is {k:?}"),
    }
}

/// The value of a KeyWords dimension in metres or radians (`10` mm, `R1`, `45°`).
fn keyword_value(s: &str) -> Option<f64> {
    let s = s.trim().trim_start_matches('R');
    if let Some(d) = s.strip_suffix('°') {
        return d.parse::<f64>().ok().map(f64::to_radians);
    }
    s.parse::<f64>().ok().map(|mm| mm / 1000.0)
}

#[test]
fn controlled_trees_read_to_the_end() {
    let parts = controlled();
    for (v, name, doc) in &parts {
        let t = doc
            .active_feature_tree()
            .unwrap_or_else(|| panic!("{v}/{name}: no tree"));
        assert!(t.error.is_none(), "{v}/{name}: {:?}", t.error);
        assert_eq!(t.legacy, v == "SW2011", "{v}/{name}");
        for plane in ["Front Plane", "Top Plane", "Right Plane"] {
            assert!(
                matches!(find(&t, plane).kind, FeatureKind::Plane(_)),
                "{v}/{name}: {plane}"
            );
        }
        assert!(
            t.features
                .iter()
                .any(|f| matches!(f.kind, FeatureKind::Origin)),
            "{v}/{name}"
        );
        let unknown: Vec<&str> = t
            .features
            .iter()
            .filter(|f| matches!(f.kind, FeatureKind::Unknown))
            .map(|f| f.class.as_str())
            .collect();
        assert!(unknown.is_empty(), "{v}/{name}: untyped {unknown:?}");
    }
    eprintln!("{} controlled trees read", parts.len());
}

/// Every feature KeyWords lists is in the tree under its id, with the same dimension values.
#[test]
fn controlled_trees_match_keywords() {
    let mut checked = 0;
    for (v, name, doc) in &controlled() {
        let t = doc.active_feature_tree().unwrap();
        for k in doc.keywords() {
            if k.element == "Configuration" {
                continue;
            }
            let Some(f) = t.features.iter().find(|f| f.id == k.id) else {
                // features inside folders and children aren't top-level
                continue;
            };
            assert_eq!(f.name, k.name, "{v}/{name} id {}", k.id);
            for (dn, dv) in &k.dimensions {
                let want = keyword_value(dv).unwrap_or_else(|| panic!("{v}/{name}: {dn}={dv}"));
                let got = feature_dims(f);
                assert!(
                    got.iter().any(|(n, x)| n == dn && (x - want).abs() < 1e-9),
                    "{v}/{name} {}: {dn}={dv}, read {got:?}",
                    f.name
                );
                checked += 1;
            }
        }
    }
    eprintln!("{checked} KeyWords dimensions match");
}

fn feature_dims(f: &Feature) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let mut add = |d: &Option<cadrs_sldprt::features::Dimension>| {
        if let Some(d) = d {
            out.push((d.name.clone(), d.value));
        }
    };
    match &f.kind {
        FeatureKind::Extrude(e) => {
            add(&e.depth);
            add(&e.depth2);
        }
        FeatureKind::Revolve(r) => {
            add(&r.angle);
            add(&r.angle2);
        }
        FeatureKind::Fillet(x) => add(&x.dimension),
        FeatureKind::Chamfer(c) => {
            add(&c.distance);
            add(&c.second);
        }
        FeatureKind::Shell(s) => add(&s.thickness),
        FeatureKind::Plane(p) => add(&p.offset),
        _ => {}
    }
    out
}

/// The parts as built: sketches, depths and the features in each.
#[test]
fn controlled_models_are_what_they_are_named() {
    for (v, name, doc) in &controlled() {
        let t = doc.active_feature_tree().unwrap();
        let at = format!("{v}/{name}");
        let id = &name[..3];
        match id {
            "C00" | "C22" | "C23" | "C24" => {
                assert_eq!(
                    line_box(sketch(&t, "Sketch1")),
                    [0.0, 0.0, 10.0, 10.0],
                    "{at}"
                );
                assert!(close(depth(&t, "Boss-Extrude1"), 10.0), "{at}");
            }
            "C01" => {
                assert_eq!(
                    line_box(sketch(&t, "Sketch1")),
                    [0.0, 0.0, 20.0, 20.0],
                    "{at}"
                );
                assert!(close(depth(&t, "Boss-Extrude1"), 20.0), "{at}");
            }
            "C02" => assert_eq!(
                line_box(sketch(&t, "Sketch1")),
                [50.0, 50.0, 60.0, 60.0],
                "{at}"
            ),
            "C04" | "C05" | "C11" | "C06" | "C26" => {
                let r = match id {
                    "C05" => 1.5,
                    "C11" => 2.0,
                    _ => 2.5,
                };
                let centre = if id == "C06" { [7.0, 5.0] } else { [5.0, 5.0] };
                let (_, arcs) = outline(sketch(&t, "Sketch2"));
                assert_eq!(arcs.len(), 1, "{at}");
                assert!(close(arcs[0].1, r) && arcs[0].2, "{at}: {arcs:?}");
                assert!(
                    close(arcs[0].0[0], centre[0]) && close(arcs[0].0[1], centre[1]),
                    "{at}: {arcs:?}"
                );
                let cut = t
                    .features
                    .iter()
                    .find(|f| f.name.starts_with("Cut-Extrude"))
                    .expect("cut");
                match &cut.kind {
                    FeatureKind::Extrude(e) => {
                        assert!(e.cut && e.end == 1 && e.depth.is_none(), "{at}: {e:?}");
                        assert_eq!(e.sketch, Some(find(&t, "Sketch2").id), "{at}");
                        assert!(!e.scope.is_empty(), "{at}");
                    }
                    k => panic!("{at}: {k:?}"),
                }
            }
            "C07" | "C08" => {
                let radii: Vec<f64> = t
                    .features
                    .iter()
                    .filter_map(|f| match &f.kind {
                        FeatureKind::Sketch(s) => Some(outline(s).1),
                        _ => None,
                    })
                    .flatten()
                    .map(|a| a.1)
                    .collect();
                let want: &[f64] = if id == "C07" {
                    &[2.5, 2.5]
                } else {
                    &[2.5, 1.5]
                };
                assert_eq!(radii.len(), 2, "{at}: {radii:?}");
                assert!(
                    radii.iter().zip(want).all(|(a, b)| close(*a, *b)),
                    "{at}: {radii:?}"
                );
            }
            "C03" | "C12" | "C21" => {
                let f = t.features.iter().find_map(|f| match &f.kind {
                    FeatureKind::Fillet(x) => Some(x),
                    _ => None,
                });
                let f = f.unwrap_or_else(|| panic!("{at}: no fillet"));
                assert!(close(f.radius, 0.001), "{at}: {f:?}");
                assert_eq!(f.edges.len(), 1, "{at}");
                assert!(!f.edges[0].chains[0].is_empty(), "{at}");
            }
            "C09" => match &find(&t, "Chamfer1").kind {
                FeatureKind::Chamfer(c) => {
                    assert!(close(c.distance.as_ref().unwrap().value, 0.001), "{at}");
                    assert!(
                        close(
                            c.second.as_ref().unwrap().value,
                            std::f64::consts::FRAC_PI_4
                        ),
                        "{at}"
                    );
                    assert_eq!(c.edges.len(), 1, "{at}");
                }
                k => panic!("{at}: {k:?}"),
            },
            "C10" => match &find(&t, "Shell1").kind {
                FeatureKind::Shell(s) => {
                    assert!(close(s.thickness.as_ref().unwrap().value, 0.001), "{at}");
                    assert_eq!(s.faces.len(), 1, "{at}");
                }
                k => panic!("{at}: {k:?}"),
            },
            "C13" | "C14" | "C15" | "C17" | "C25" => {
                let r = t.features.iter().find_map(|f| match &f.kind {
                    FeatureKind::Revolve(r) => Some(r),
                    _ => None,
                });
                let r = r.unwrap_or_else(|| panic!("{at}: no revolve"));
                let angle = r.angle.as_ref().unwrap().value.to_degrees();
                let want = if id == "C17" { 90.0 } else { 360.0 };
                assert!(close(angle, want), "{at}: {angle}");
                assert!(r.axis.is_some() && r.sketch.is_some(), "{at}: {r:?}");
            }
            "C16" => match &find(&t, "Loft1").kind {
                FeatureKind::Loft(l) => assert_eq!(l.profiles.len(), 2, "{at}"),
                k => panic!("{at}: {k:?}"),
            },
            "C18" => {
                let s = t.features.iter().find_map(|f| match &f.kind {
                    FeatureKind::SplitLine(s) => Some(s),
                    _ => None,
                });
                assert!(
                    s.is_some_and(|s| s.sketch.is_some() && !s.faces.is_empty()),
                    "{at}: {s:?}"
                );
            }
            "C19" => {
                let (lines, arcs) = outline(sketch(&t, "Sketch1"));
                assert_eq!((lines.len(), arcs.len()), (1, 1), "{at}");
                assert!(close(arcs[0].1, 5.0) && !arcs[0].2, "{at}");
            }
            "C20" => {
                let e = t.features.iter().find_map(|f| match &f.kind {
                    FeatureKind::Extrude(e) => Some(e),
                    _ => None,
                });
                let e = e.unwrap();
                assert!(e.both_directions && e.depth2.is_some(), "{at}: {e:?}");
                // both cylinders are bosses, though the second is a moICE_c with op 102 as cuts are
                for f in &t.features {
                    if let FeatureKind::Extrude(e) = &f.kind {
                        assert!(!e.cut, "{at}: {} read as a cut", f.name);
                    }
                }
            }
            _ => panic!("{at}: no expectation"),
        }
    }
}

/// The public parts (third-party, local only): how many trees read to the end, and what stops
/// the rest. Reports; doesn't fail.
#[test]
fn online_trees_report() {
    let Some(dir) = corpus() else { return };
    let mut files = Vec::new();
    let mut stack = vec![dir.join("test files online")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
            {
                files.push(p);
            }
        }
    }
    files.sort();
    let (mut parts, mut complete, mut no_tree, mut skips, mut with_skips) = (0, 0, 0, 0, 0);
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    let mut skip_classes: std::collections::BTreeMap<String, usize> = Default::default();
    let (mut modelling, mut with_modelling, mut imported) = (0, 0, 0);
    let mut stops: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut untyped: std::collections::BTreeMap<String, usize> = Default::default();
    for p in &files {
        let Ok(doc) = std::fs::read(p)
            .map_err(|e| e.to_string())
            .and_then(|b| SwDocument::read(&b))
        else {
            continue;
        };
        parts += 1;
        let cfg = doc.active_config().unwrap_or(0);
        let Some(a) = doc.feature_archive(cfg) else {
            no_tree += 1;
            continue;
        };
        let t = cadrs_sldprt::features::feature_tree(&a);
        skips += t.skipped;
        for k in &a.skipped {
            let why = match &k.error {
                cadrs_sldprt::archive::ArchiveError::NoReader { class, .. } => {
                    format!("no reader {class}")
                }
                e => e
                    .to_string()
                    .split(" at byte")
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(40)
                    .collect(),
            };
            *skip_classes
                .entry(format!("{} <- {why}", k.class))
                .or_default() += 1;
        }
        if a.error.is_none() && t.skipped > 0 {
            with_skips += 1;
        }
        for f in &t.features {
            let k = format!("{:?}", f.kind);
            let k = k.split(['(', ' ', '{']).next().unwrap_or("").to_string();
            *kinds.entry(k).or_default() += 1;
        }
        let n = t
            .features
            .iter()
            .filter(|f| {
                !matches!(
                    f.kind,
                    FeatureKind::Folder
                        | FeatureKind::Material { .. }
                        | FeatureKind::Plane(_)
                        | FeatureKind::Origin
                        | FeatureKind::Unknown
                )
            })
            .count();
        modelling += n;
        with_modelling += usize::from(n > 0);
        imported += usize::from(
            t.features
                .iter()
                .any(|f| matches!(f.kind, FeatureKind::ImportedBody)),
        );
        for f in &t.features {
            if matches!(f.kind, FeatureKind::Unknown) {
                *untyped.entry(f.class.clone()).or_default() += 1;
            }
        }
        match &a.error {
            None => complete += 1,
            Some(e) => {
                let key = match e {
                    cadrs_sldprt::archive::ArchiveError::NoReader { class, .. } => {
                        format!("no reader: {class}")
                    }
                    cadrs_sldprt::archive::ArchiveError::UnknownClass { .. } => {
                        "unknown class index".into()
                    }
                    cadrs_sldprt::archive::ArchiveError::TopRef { .. } => {
                        "top-level reference".into()
                    }
                    cadrs_sldprt::archive::ArchiveError::Other { message, .. } => {
                        format!("other: {}", message.split(" (").next().unwrap_or(message))
                    }
                };
                let year = p
                    .parent()
                    .and_then(|d| d.file_name())
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let file = format!(
                    "{year}/{} v{:?}",
                    p.file_name().unwrap().to_string_lossy(),
                    doc.version()
                );
                stops.entry(key).or_default().push(format!(
                    "{file} ({} features before, {e})",
                    t.features.len()
                ));
            }
        }
    }
    eprintln!(
        "online: {complete} of {parts} trees read to the end ({with_skips} of them stepping over features; {no_tree} without a tree); {skips} features stepped over"
    );
    eprintln!("  features by kind: {kinds:?}");
    let mut sc: Vec<_> = skip_classes.into_iter().collect();
    sc.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (k, n) in sc.iter().take(40) {
        eprintln!("  skipped {n:3} {k}");
    }
    eprintln!(
        "  {modelling} modelling features typed before the reads stopped, in {with_modelling} parts; \
         {imported} parts start with an imported body"
    );
    let mut by: Vec<_> = stops.into_iter().collect();
    by.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (k, v) in by {
        eprintln!("  {:3} {k}", v.len());
        let mut years: std::collections::BTreeMap<&str, usize> = Default::default();
        for f in &v {
            *years.entry(f.split('/').next().unwrap_or("")).or_default() += 1;
        }
        eprintln!("        by year {years:?}");
        let mut versions: std::collections::BTreeMap<&str, usize> = Default::default();
        for f in &v {
            *versions
                .entry(
                    f.split(" v")
                        .nth(1)
                        .and_then(|x| x.split(' ').next())
                        .unwrap_or(""),
                )
                .or_default() += 1;
        }
        eprintln!("        by version {versions:?}");
        for f in v.iter().take(2) {
            eprintln!("        {f}");
        }
    }
    eprintln!("  untyped features in what was read: {untyped:?}");
}

/// Each controlled part's configuration archive reads to the end, and ends where the feature
/// tree starts (the first index a modern tree states, the one recovered for 2011).
#[test]
fn controlled_config_archives_end_where_the_tree_starts() {
    for (v, name, doc) in &controlled() {
        let c = doc
            .config_archive(0)
            .unwrap_or_else(|| panic!("{v}/{name}: no Config-0"));
        assert!(c.complete, "{v}/{name}: {:?}", c.error);
        let a = doc.feature_archive(0).unwrap();
        assert_eq!(c.next, a.start, "{v}/{name}");
    }
}

/// The public parts' configuration archives: how many read to the end. Reports only.
#[test]
fn online_config_archives_report() {
    let Some(dir) = corpus() else { return };
    let mut stack = vec![dir.join("test files online")];
    let (mut n, mut ok, mut agree) = (0, 0, 0);
    let mut stops: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let Ok(doc) = std::fs::read(&p)
                .map_err(|e| e.to_string())
                .and_then(|b| SwDocument::read(&b))
            else {
                continue;
            };
            let cfg = doc.active_config().unwrap_or(0);
            let Some(c) = doc.config_archive(cfg) else {
                continue;
            };
            n += 1;
            if c.complete {
                ok += 1;
                if doc.feature_archive(cfg).is_some_and(|a| a.start == c.next) {
                    agree += 1;
                }
            } else {
                let key = match &c.error {
                    Some(cadrs_sldprt::archive::ArchiveError::NoReader { class, .. }) => {
                        format!("no reader: {class}")
                    }
                    Some(e) => format!("{}", e)
                        .split(" at byte")
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    None => "?".into(),
                };
                stops.entry(key).or_default().push(format!(
                    "v{:?} {}",
                    doc.version(),
                    p.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    eprintln!(
        "config archives: {ok} of {n} read to the end, {agree} end at the tree's first index"
    );
    let mut by: Vec<_> = stops.into_iter().collect();
    by.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (k, v) in by.iter().take(25) {
        eprintln!("  {:3} {k}   e.g. {}", v.len(), v[0]);
    }
}

/// Every controlled part has one configuration, active; the 2022 ones name it "Default" (from
/// the XML, the 2011 ones from the configuration manager).
#[test]
fn controlled_configurations() {
    for (v, name, doc) in &controlled() {
        let c = doc.configurations();
        assert_eq!(c.len(), 1, "{v}/{name}: {c:?}");
        assert!(c[0].active, "{v}/{name}: {c:?}");
        if v == "SW2022" {
            assert_eq!(c[0].name, "Default", "{v}/{name}");
        }
    }
}

/// Every equation manager of the public parts reads whole: as many lines as its count, each a
/// comment, a global variable or a dimension.
#[test]
fn online_equations_read_whole() {
    let Some(dir) = corpus() else { return };
    let mut stack = vec![dir.join("test files online")];
    let (mut managers, mut lines) = (0, 0);
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let Ok(b) = std::fs::read(&p) else { continue };
            let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
                continue;
            };
            let Some(eq) = doc.equations(doc.active_config().unwrap_or(0)) else {
                continue;
            };
            assert_eq!(eq.lines.len(), eq.count, "{}", p.display());
            managers += 1;
            lines += eq.count;
        }
    }
    eprintln!("online: {managers} equation managers, {lines} lines");
}

/// The controlled parts have SolidWorks' default appearance: its colour, opaque.
#[test]
fn controlled_appearances() {
    for (v, name, doc) in &controlled() {
        let a = doc
            .appearance(doc.active_config().unwrap_or(0))
            .unwrap_or_else(|| panic!("{v}/{name}: no appearance"));
        assert_eq!(a.lighting[4], 0.0, "{v}/{name}: {a:?}");
    }
}
