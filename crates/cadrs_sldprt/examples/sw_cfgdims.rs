//! Every dimension of every configuration's tree, side by side (feature, dimension: value per
//! configuration), where they differ.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfgs = doc.configurations();
    let trees: Vec<_> = cfgs.iter().map(|c| doc.feature_tree(c.n)).collect();
    let mut rows: std::collections::BTreeMap<(u32, String, String), Vec<String>> =
        Default::default();
    for (k, t) in trees.iter().enumerate() {
        let Some(t) = t else { continue };
        for f in &t.features {
            let s = format!("{:?}", f.kind);
            for (i, _) in s.match_indices("Dimension { name: \"") {
                let rest = &s[i + 18..];
                let name = rest.split('"').next().unwrap_or("").to_string();
                let v = rest
                    .split("value: ")
                    .nth(1)
                    .and_then(|r| r.split([' ', '}']).next())
                    .unwrap_or("");
                let e = rows
                    .entry((f.id, f.name.clone(), name))
                    .or_insert_with(|| vec!["-".into(); cfgs.len()]);
                e[k] = v.to_string();
            }
        }
    }
    println!(
        "configs: {:?}",
        cfgs.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    for ((id, f, d), v) in rows {
        let set: std::collections::BTreeSet<&String> = v.iter().filter(|x| *x != "-").collect();
        if set.len() > 1 {
            println!("  [{id}] {f} {d}: {}", v.join(" | "));
        }
    }
}
