//! A part's configuration archive: how far it reads, and the classes it defines by index.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let c = doc.config_archive(cfg).unwrap();
    println!(
        "version {:?} complete {} next {} error {:?}",
        doc.version(),
        c.complete,
        c.next,
        c.error
    );
    let mut v: Vec<_> = c.classes.iter().collect();
    v.sort();
    for (k, n) in v {
        print!("{k}:{n} ");
    }
    println!();
}
