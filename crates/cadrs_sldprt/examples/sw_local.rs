//! LocalBodies sections against the imported bodies and surfaces of the tree: how many, how
//! many sections are named, and how many of the tree's bodies find their section by name.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let Some(t) = doc.active_feature_tree() else {
            continue;
        };
        let n = doc.active_config().unwrap_or(0);
        let named = doc.local_bodies(n);
        let names: Vec<&str> = named.iter().filter_map(|(n, _)| n.as_deref()).collect();
        let imported: Vec<_> = t
            .features
            .iter()
            .filter(|f| {
                matches!(
                    f.kind,
                    FeatureKind::ImportedBody | FeatureKind::ImportedSurface
                )
            })
            .collect();
        let _ = &names;
        let matched = imported
            .iter()
            .filter(|f| !doc.local_bodies_of(n, &f.name).is_empty())
            .count();
        if !named.is_empty() || !imported.is_empty() {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                named.len(),
                names.len(),
                imported.len(),
                matched,
                path.rsplit('/').next().unwrap_or("")
            );
        }
    }
}
