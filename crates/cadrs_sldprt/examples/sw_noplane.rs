//! Scanned sketches with no plane found: their byte span and what the span holds near its end.
use cadrs_sldprt::features::{FeatureKind, SketchPlane};

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let a = doc.feature_archive(cfg).unwrap();
    let b = doc
        .streams
        .get(&format!("Config-{cfg}-ResolvedFeatures"))
        .unwrap();
    let t = cadrs_sldprt::features::feature_tree(&a);
    let planes: Vec<(u32, String)> = t
        .features
        .iter()
        .filter(|f| matches!(f.kind, FeatureKind::Plane(_)))
        .map(|f| (f.id, f.name.clone()))
        .collect();
    println!("planes {planes:?}");
    for f in &t.features {
        let FeatureKind::Sketch(s) = &f.kind else {
            continue;
        };
        if !s.scanned || matches!(s.plane, SketchPlane::Plane(_)) {
            continue;
        }
        let Some(sk) = a.skipped.iter().find(|k| k.name == f.name) else {
            continue;
        };
        let span = &b[sk.from..sk.to];
        let names: Vec<String> = [
            "moCompRefPlane_c",
            "moCompFace_c",
            "moFaceRefPlnData_c",
            "moRefPlane_c",
        ]
        .iter()
        .filter_map(|n| {
            cadrs_sldprt::container::find_bytes_at(span, n.as_bytes())
                .map(|i| format!("{n}@{}", sk.from + i))
        })
        .collect();
        println!("{} {}..{} {names:?}", f.name, sk.from, sk.to);
    }
}
