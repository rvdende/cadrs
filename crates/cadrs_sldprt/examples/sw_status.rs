//! For one archive class: every top-level feature of it in the given parts, and whether it was
//! read (typed) or stepped over (and why). Also counts parts whose tree stops before any such
//! feature could be reached but that define the class.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let class = &a[1];
    let (mut typed, mut skipped, mut unreached) = (0, 0, 0);
    for path in &a[2..] {
        let Ok(b) = std::fs::read(path) else { continue };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(ar) = doc.feature_archive(cfg) else {
            continue;
        };
        let t = cadrs_sldprt::features::feature_tree(&ar);
        let name = std::path::Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .chars()
            .take(28)
            .collect::<String>();
        let mut any = false;
        for f in t.features.iter().filter(|f| &f.class == class) {
            any = true;
            match &f.skipped {
                None => typed += 1,
                Some(why) => {
                    skipped += 1;
                    println!("v{:?} {name:28} {:20} {}", doc.version(), f.name, why);
                }
            }
        }
        let stream = doc
            .streams
            .get(&format!("Config-{cfg}-ResolvedFeatures"))
            .unwrap_or(&[]);
        if !any && cadrs_sldprt::container::find_bytes(stream, class.as_bytes()) {
            unreached += 1;
            println!(
                "v{:?} {name:28} (not reached: {:?})",
                doc.version(),
                t.error
            );
        }
    }
    println!("{class}: {typed} read, {skipped} stepped over, {unreached} parts not reached");
}
