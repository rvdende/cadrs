//! How far each part's `Config-N` archive (the classes its feature tree inherits) reads.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(c) = doc.config_archive(cfg) else {
            continue;
        };
        let name = std::path::Path::new(&path)
            .file_name()
            .unwrap()
            .to_string_lossy();
        println!(
            "{:<40} complete {} reliable {} classes {} start {} error {:?}",
            name.chars().take(40).collect::<String>(),
            c.complete,
            c.reliable,
            c.classes.len(),
            c.start,
            c.error
        );
    }
}
