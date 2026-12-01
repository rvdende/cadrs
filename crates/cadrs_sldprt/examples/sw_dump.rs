//! Writes every stream of a SolidWorks document to files in a folder: `sw_dump <file> <dir>`.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read");
    let doc = cadrs_sldprt::SwDocument::read(&bytes).expect("parse");
    let dir = std::path::Path::new(&args[2]);
    for (k, v) in &doc.streams.streams {
        let p = dir.join(k.replace('/', "__"));
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(p, v).unwrap();
    }
}
