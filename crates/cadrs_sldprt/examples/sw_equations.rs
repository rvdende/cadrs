//! A document's equations (its saved configuration's equation manager).
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(e) = doc.equations(cfg) else {
            continue;
        };
        println!(
            "{} (Config-{cfg}): {} lines",
            path.rsplit('/').next().unwrap_or(""),
            e.lines.len()
        );
        for l in &e.lines {
            println!(
                "  {:?} = {:?}{}",
                l.target,
                l.expression,
                l.comment
                    .as_ref()
                    .map(|c| format!("  '{c}"))
                    .unwrap_or_default()
            );
        }
        if !e.values.is_empty() {
            println!("  values {:?}", e.values);
        }
    }
}
