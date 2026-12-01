//! Writes one stream of a SolidWorks document to stdout, raw: `sw_raw <file> <stream>`.
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read");
    let doc = cadrs_sldprt::SwDocument::read(&bytes).expect("parse");
    let s = doc.streams.get(&args[2]).expect("no such stream");
    std::io::stdout().write_all(s).expect("write");
}
