//! A part's configurations, and each feature's node flags in every configuration's tree (to
//! find what differs: suppression).
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfgs = doc.configurations();
    for c in &cfgs {
        println!(
            "Config-{} {:?}{}",
            c.n,
            c.name,
            if c.active { " (active)" } else { "" }
        );
    }
    let trees: Vec<_> = cfgs.iter().map(|c| doc.feature_tree(c.n)).collect();
    let archives: Vec<_> = cfgs.iter().map(|c| doc.feature_archive(c.n)).collect();
    // each top feature's node: state and the 54-byte tail
    let node_of = |k: usize, id: u32, name: &str| -> Option<String> {
        let a = archives[k].as_ref()?;
        let o = a
            .top
            .iter()
            .filter_map(|&i| a.get(i))
            .find(|o| o.u("id") == Some(id as u64) && o.s("name") == Some(name))?;
        let n = o.obj("node").and_then(|i| a.get(i)).unwrap_or(o);
        let tail: String = n
            .get("tail")
            .map(|t| t.as_bytes().iter().map(|b| format!("{b:02x}")).collect())
            .unwrap_or_default();
        Some(format!("state {:?} tail {tail}", n.u("state")))
    };
    let Some(first) = trees.iter().flatten().next() else {
        return;
    };
    for f in &first.features {
        let flags: Vec<String> = trees
            .iter()
            .map(|t| {
                t.as_ref()
                    .and_then(|t| t.features.iter().find(|g| g.id == f.id && g.name == f.name))
                    .map(|g| format!("{:#010x}", g.flags))
                    .unwrap_or_else(|| "-".into())
            })
            .collect();
        let nodes: Vec<String> = (0..cfgs.len())
            .map(|k| node_of(k, f.id, &f.name).unwrap_or_else(|| "-".into()))
            .collect();
        let differ = flags.windows(2).any(|w| w[0] != w[1])
            || nodes
                .iter()
                .filter(|n| *n != "-")
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| w[0] != w[1]);
        if differ || std::env::args().any(|a| a == "--all") {
            println!("  [{}] {:30} {}", f.id, f.name, flags.join(" "));
            for (k, n) in nodes.iter().enumerate() {
                println!("      Config-{}: {n}", cfgs[k].n);
            }
        }
    }
}
