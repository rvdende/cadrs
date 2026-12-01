//! Lists a SolidWorks document's streams; with a stream name, prints it (text) or hexdumps it.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).expect("read");
    let doc = cadrs_sldprt::SwDocument::read(&bytes).expect("parse");
    match args.get(2) {
        None => {
            for (k, v) in &doc.streams.streams {
                println!("{:8} {k}", v.len());
            }
        }
        Some(name) => {
            let s = doc.streams.get(name).expect("no such stream");
            if args.get(3).map(String::as_str) == Some("text") {
                println!("{}", String::from_utf8_lossy(s));
            } else {
                for (i, c) in s
                    .chunks(32)
                    .enumerate()
                    .take(args.get(3).and_then(|n| n.parse().ok()).unwrap_or(64))
                {
                    let hex: String = c.iter().map(|b| format!("{b:02x}")).collect();
                    let asc: String = c
                        .iter()
                        .map(|&b| {
                            if (32..127).contains(&b) {
                                b as char
                            } else {
                                '.'
                            }
                        })
                        .collect();
                    println!("{:6} {hex:64} {asc}", i * 32);
                }
            }
        }
    }
}
