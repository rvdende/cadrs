//! The extrudes a read stepped over and what was found of their end conditions.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(a) = doc.feature_archive(cfg) else {
            continue;
        };
        let Some(t) = doc.feature_tree(cfg) else {
            continue;
        };
        for k in a
            .skipped
            .iter()
            .filter(|k| k.class == "moExtrusion_c" || k.class == "moICE_c")
        {
            let f = t.features.iter().find(|f| f.name == k.name);
            let e = k.extrude_end.as_ref();
            println!(
                "{:10} {:20} flags {:#x} typed {} end {:?} depth {:?} from {:?}",
                path.rsplit('/')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect::<String>(),
                k.name.chars().take(20).collect::<String>(),
                f.map_or(0, |f| f.flags),
                f.is_some_and(|f| matches!(
                    f.kind,
                    cadrs_sldprt::features::FeatureKind::Extrude(_)
                )),
                e.map(|e| (e.x0[16], e.x0[20], e.x0[2], e.x0[10])),
                e.and_then(|e| e.depth.as_ref().map(|d| d.value)),
                e.and_then(|e| e.from_type),
            );
            if let Some(e) = e {
                println!(
                    "    x0 {}",
                    e.x0.iter().map(|b| format!("{b:02x}")).collect::<String>()
                );
            }
            if let Some(r) = e.and_then(|e| e.depth_ref.as_ref()).and_then(|r| r.index()) {
                let o = a.get(r);
                println!(
                    "    ref {r}: {:?}",
                    o.map(|o| (&o.class, o.fields.iter().map(|f| f.0).collect::<Vec<_>>()))
                );
            }
        }
    }
}
