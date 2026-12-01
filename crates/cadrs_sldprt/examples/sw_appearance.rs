//! Each document's appearance in its saved configuration.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let a = doc.appearance(doc.active_config().unwrap_or(0));
        println!(
            "{:?}  {}",
            a.map(|a| (a.colour, a.material, a.texture, a.lighting[4])),
            path.rsplit('/').next().unwrap_or("")
        );
    }
}
