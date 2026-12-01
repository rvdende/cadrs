//! A document's StockBodies stream: its named sections.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    for (name, s) in &doc.streams.streams {
        if name.ends_with("StockBodies") {
            let secs = cadrs_sldprt::container::named_sections(s);
            println!("{name}: {} sections", secs.len());
            for (n, b) in &secs {
                println!(
                    "  {:?}: {} bytes, starts {:?}",
                    n,
                    b.len(),
                    String::from_utf8_lossy(&b[..b.len().min(40)])
                );
            }
        }
    }
}
