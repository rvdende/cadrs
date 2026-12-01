//! The names LocalBodies writes before its sections, and the tree's imported bodies/surfaces.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let n = doc.active_config().unwrap_or(0);
    let names: Vec<String> = doc
        .local_bodies(n)
        .into_iter()
        .map(|(n, _)| n.unwrap_or_default())
        .collect();
    println!("sections: {:?}", &names[..names.len().min(8)]);
    let t = doc.active_feature_tree().unwrap();
    let f: Vec<&str> = t
        .features
        .iter()
        .filter(|f| {
            matches!(
                f.kind,
                cadrs_sldprt::features::FeatureKind::ImportedBody
                    | cadrs_sldprt::features::FeatureKind::ImportedSurface
            )
        })
        .map(|f| f.name.as_str())
        .collect();
    println!("tree: {:?}", &f[..f.len().min(8)]);
}
