//! Every object of a part's feature-tree read (the one the step-over planner kept): index,
//! class and byte range, one a line; for finding the bytes a read stepped over.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let a = doc.feature_archive(cfg).expect("no ResolvedFeatures");
    for (i, o) in a.objects.iter().enumerate() {
        println!("{i} {} {} {}", o.class, o.at, o.end);
    }
}
