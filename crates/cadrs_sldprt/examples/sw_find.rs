//! Which streams of a document hold an ASCII string, and where: `sw_find <pattern> <files…>`.
fn main() {
    let mut args = std::env::args().skip(1);
    let pat = args.next().unwrap();
    for path in args {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        for (name, s) in &doc.streams.streams {
            let hits: Vec<usize> = s
                .windows(pat.len())
                .enumerate()
                .filter(|(_, w)| *w == pat.as_bytes())
                .map(|(i, _)| i)
                .take(4)
                .collect();
            if !hits.is_empty() {
                println!(
                    "{} {name} {hits:?}",
                    path.rsplit('/')
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(12)
                        .collect::<String>()
                );
            }
        }
    }
}
