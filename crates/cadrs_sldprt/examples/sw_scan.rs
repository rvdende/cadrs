//! The record scan of each sketch a read stepped over.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let a = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    for k in &a.skipped {
        if k.class.contains("Pattern") {
            println!(
                "{} {} patterns {:?} count {:?}",
                k.class, k.name, k.pattern_features, k.pattern_count
            );
        }
        if k.axis.is_some() || k.class == "moRefAxis_c" {
            println!("{} axis {:?}", k.name, k.axis);
        }
        if let Some(s) = &k.sketch {
            println!("{} {}..{}: {:?}", k.name, k.from, k.to, s);
        }
    }
}
