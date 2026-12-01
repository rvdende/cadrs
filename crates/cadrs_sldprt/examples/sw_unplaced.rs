//! Sketches still without a plane, or untyped, per part.
use cadrs_sldprt::features::{FeatureKind, SketchPlane};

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
        let name = path
            .rsplit('/')
            .next()
            .unwrap_or("")
            .chars()
            .take(12)
            .collect::<String>();
        for f in &t.features {
            match &f.kind {
                FeatureKind::Sketch(s) if matches!(s.plane, SketchPlane::Unknown) => {
                    println!(
                        "{name} UNPLACED {} {} scanned {} points {}",
                        f.id,
                        f.name,
                        s.scanned,
                        s.points.len()
                    )
                }
                FeatureKind::Unknown if f.class == "moProfileFeature_c" => {
                    println!(
                        "{name} UNTYPED {} {} {}",
                        f.id,
                        f.name,
                        f.skipped.as_deref().unwrap_or("")
                    )
                }
                _ => {}
            }
        }
    }
}
