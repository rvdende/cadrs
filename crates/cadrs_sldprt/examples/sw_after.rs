//! Hex of a part's feature-tree stream after the end of the node of the first object of a class.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (class, n) = (&a[1], a[2].parse::<usize>().unwrap());
    for path in &a[3..] {
        let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(path).unwrap()).unwrap();
        let cfg = doc.active_config().unwrap_or(0);
        let b = doc
            .streams
            .get(&format!("Config-{cfg}-ResolvedFeatures"))
            .unwrap();
        let ar = doc.feature_archive(cfg).unwrap();
        let Some(o) = ar.objects.iter().find(|o| &o.class == class) else {
            continue;
        };
        // the end of its node (or its own end)
        let from = o
            .obj("node")
            .and_then(|i| ar.get(i))
            .map(|n| n.end)
            .unwrap_or(o.end);
        let to = (from + n).min(b.len());
        let hex: String = b[from..to].iter().map(|x| format!("{x:02x}")).collect();
        let name = std::path::Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy();
        println!(
            "v{:?} {:30.30} start {} @{from} len {}\n  {hex}",
            doc.version(),
            name,
            ar.start,
            b.len() - from
        );
    }
}
