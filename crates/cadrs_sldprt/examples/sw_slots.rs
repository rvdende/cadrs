//! A part's feature-tree read, slot by slot: each top-level object's index, class and byte span
//! (the read's own `top_spans`), and the step-overs: where each feature's bytes went.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let a = doc.feature_archive(cfg).expect("no ResolvedFeatures");
    for &t in &a.top {
        let class = a.get(t).map_or("?", |o| o.class.as_str());
        let span = a.top_spans.get(&t);
        println!("slot {t} {class} {span:?}");
    }
    println!("top refs {:?}", a.top_refs);
    println!(
        "classes near 223: {:?}",
        a.classes
            .iter()
            .filter(|c| (220..226).contains(&c.0))
            .collect::<Vec<_>>()
    );
    for s in &a.skipped {
        println!("skip {s:?}");
    }
}
