//! Prints an assembly's mates: `sw_mates <file.sldasm> [config]`.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read");
    let doc = cadrs_sldprt::SwDocument::read(&bytes).expect("parse");
    let config = args.get(2).and_then(|c| c.parse().ok()).unwrap_or(0);
    for m in doc.mates(config) {
        println!(
            "{} {:?} class {:?} value {:?} max {:?}",
            m.name, m.kind, m.class, m.value, m.max
        );
        println!("    components {:?} origins {:?}", m.components, m.origins);
        for s in &m.surfaces {
            println!("    {s:?}");
        }
    }
}
