//! Rebuilds a saved document's Part Studios and prints their errors:
//! `CADRS_DOC=<document dir or document.ron> cargo test -r -p cadrs_core --test core debug_document:: -- --ignored --nocapture`
//! (with `CADRS_DUMP_DIR` to dump the failing kernel operations' inputs, `CADRS_DOC_UNION=1` to
//! join the parts it ends with (`=rev`: the last part picked first), `CADRS_DOC_FACES=1` to list their faces).

#[test]
#[ignore]
fn debug_rebuild_document() {
    let Ok(path) = std::env::var("CADRS_DOC") else {
        return;
    };
    let mut p = std::path::PathBuf::from(path);
    if p.is_dir() {
        p.push("document.ron");
    }
    let file = cadrs_core::store::Store::load_path(&p).unwrap();
    for el in &file.document.elements {
        if el.features().is_empty() {
            continue;
        }
        // As the app builds it: with the Variable Studios' variables the list names first.
        let mut features = el.active_features();
        // `CADRS_DOC_UNION=1`: with a Boolean joining every part the list ends with (a report
        // that says "then union the parts").
        if std::env::var("CADRS_DOC_UNION").is_ok() {
            use cadrs_core::document::{BooleanFeature, BooleanKind, Feature, FeatureKind};
            let built = cadrs_core::rebuild::build(&features);
            let union = BooleanFeature {
                op: BooleanKind::Union,
                tools: if std::env::var("CADRS_DOC_UNION").as_deref() == Ok("rev") {
                    built.parts.iter().rev().map(|p| p.id).collect()
                } else {
                    built.parts.iter().map(|p| p.id).collect()
                },
                targets: vec![],
                keep_tools: false,
                keep_remainder: false,
                offset: None,
            };
            features.push(Feature::new(
                cadrs_core::ids::FeatureId::new(),
                "Union of all",
                FeatureKind::Boolean(union),
            ));
        }
        let features = &features;
        let b = cadrs_core::rebuild::build(features);
        println!("{}: {} parts in {:?}", el.name, b.parts.len(), b.elapsed);
        for part in &b.parts {
            let m = part.mass.as_ref();
            println!(
                "  {}: {} faces, volume {:?}, area {:?}",
                part.name,
                part.solid.faces.len(),
                m.map(|m| m.volume),
                m.map(|m| m.surface_area)
            );
        }
        if std::env::var("CADRS_DOC_FACES").is_ok() {
            for part in &b.parts {
                for (i, f) in part.solid.faces.iter().enumerate() {
                    println!("  face {i} {:?} at {:?}", f.name, part.solid.face_point(i));
                }
            }
        }
        for (f, e) in &b.errors {
            let name = features
                .iter()
                .find(|x| x.id == *f)
                .map_or("?", |x| x.name.as_str());
            println!("  ERROR {name}: {e}");
        }
    }
}
