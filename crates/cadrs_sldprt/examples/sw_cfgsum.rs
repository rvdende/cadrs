//! Each configuration's tree: whether it reads to the end, its features (kind, flags) and
//! extrude depths.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    for c in doc.configurations() {
        let Some(t) = doc.feature_tree(c.n) else {
            continue;
        };
        println!(
            "Config-{} {:?} error {:?} skipped {}",
            c.n, c.name, t.error, t.skipped
        );
        for f in &t.features {
            if matches!(
                f.kind,
                FeatureKind::Folder | FeatureKind::Plane(_) | FeatureKind::Material { .. }
            ) {
                continue;
            }
            let extra = match &f.kind {
                FeatureKind::Extrude(e) => format!(
                    "cut {} end {} depth {:?} from_face {}",
                    e.cut,
                    e.end,
                    e.depth.as_ref().map(|d| d.value),
                    e.from_face.is_some()
                ),
                k => format!("{k:?}").chars().take(40).collect::<String>(),
            };
            println!(
                "   [{}] {:24} {:#010x} mark {:?} {}",
                f.id, f.name, f.flags, f.mark, extra
            );
        }
    }
}
