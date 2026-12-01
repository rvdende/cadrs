//! How many objects of the given classes the feature archives read, over many parts.
fn main() {
    let mut args = std::env::args().skip(1);
    let names: Vec<String> = args
        .next()
        .unwrap()
        .split(',')
        .map(str::to_string)
        .collect();
    let mut counts = vec![(0usize, 0usize); names.len()];
    for path in args {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let Some(a) = doc.feature_archive(doc.active_config().unwrap_or(0)) else {
            continue;
        };
        let Some(s) = doc.streams.get(&format!(
            "Config-{}-ResolvedFeatures",
            doc.active_config().unwrap_or(0)
        )) else {
            continue;
        };
        for (k, n) in names.iter().enumerate() {
            counts[k].0 += a.objects.iter().filter(|o| &o.class == n).count();
            counts[k].1 += s.windows(n.len()).filter(|w| *w == n.as_bytes()).count();
        }
    }
    for (n, (read, defs)) in names.iter().zip(counts) {
        println!("{n}: {read} read, {defs} definitions in the streams");
    }
}
