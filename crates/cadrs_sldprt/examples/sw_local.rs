//! LocalBodies sections against the imported bodies and surfaces of the tree.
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
        let name = format!("Config-{n}-FeatureBodies/LocalBodies");
        let sections = doc
            .streams
            .streams
            .iter()
            .find(|(k, _)| k.ends_with(&name))
            .map_or(0, |(_, v)| {
                cadrs_sldprt::container::embedded_sections(v).len()
            });
        let bodies = t
            .features
            .iter()
            .filter(|f| matches!(f.kind, FeatureKind::ImportedBody))
            .count();
        let surfaces = t
            .features
            .iter()
            .filter(|f| matches!(f.kind, FeatureKind::ImportedSurface))
            .count();
        if sections + bodies + surfaces > 0 {
            println!(
                "sections {sections:3} bodies {bodies:3} surfaces {surfaces:3}  {}",
                path.rsplit('/').next().unwrap_or("")
            );
        }
    }
}
