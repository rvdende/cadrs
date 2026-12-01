//! Over many parts: each one's version, whether its feature tree reads to the end, where it
//! stops and how many features it stepped over. `SW_MIN`/`SW_MAX` keep versions in a range.
fn main() {
    let min: u32 = std::env::var("SW_MIN")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let max: u32 = std::env::var("SW_MAX")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(u32::MAX);
    let (mut n, mut whole) = (0, 0);
    let mut why: std::collections::BTreeMap<String, usize> = Default::default();
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let v = doc.version().unwrap_or(0);
        if v < min || v > max {
            continue;
        }
        let Some(t) = doc.active_feature_tree() else {
            continue;
        };
        n += 1;
        let name: String = std::path::Path::new(&path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .chars()
            .take(34)
            .collect();
        match &t.error {
            None => {
                whole += 1;
                println!("v{v:5} {name:34} whole, {} stepped over", t.skipped);
            }
            Some(e) => {
                let short: String = e.chars().take(110).collect();
                println!(
                    "v{v:5} {name:34} STOP {} feats, {} stepped: {short}",
                    t.features.len(),
                    t.skipped
                );
                let k: String = e
                    .split(" at ")
                    .next()
                    .unwrap_or(e)
                    .chars()
                    .filter(|c| !c.is_ascii_digit())
                    .take(60)
                    .collect();
                *why.entry(k).or_default() += 1;
            }
        }
    }
    println!("{whole} of {n} read to the end");
    for (k, c) in why {
        println!("  {c:3} × {k}");
    }
}
