//! Prints a part's design table (parameters, and each configuration's row).
fn main() {
    for path in std::env::args().skip(1) {
        let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
        match doc.design_table() {
            None => println!("{path}: no design table"),
            Some(t) => {
                println!("{path}: {:?} parameters {:?}", t.title, t.parameters);
                for (name, values) in &t.rows {
                    println!("  {name:12} {values:?}");
                }
            }
        }
    }
}
