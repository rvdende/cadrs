//! Where the equation manager (`moRelMgr_c`) is in each document's `Config-N` streams, and its
//! relation count.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        for name in doc.streams.names() {
            let leaf = name.rsplit('/').next().unwrap_or(name);
            if !(leaf.starts_with("Config-") && leaf[7..].chars().all(|c| c.is_ascii_digit())) {
                continue;
            }
            let s = doc.streams.get(name).unwrap();
            let pat = b"moRelMgr_c";
            let mut from = 0;
            while let Some(i) = s[from..].windows(pat.len()).position(|w| w == pat) {
                let at = from + i + pat.len();
                let n = s.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]]));
                if n.is_some_and(|n| n > 0) {
                    let tail: String = s[at..(at + 48).min(s.len())]
                        .iter()
                        .map(|x| format!("{x:02x}"))
                        .collect();
                    println!(
                        "{n:?} {leaf} @{at} {tail} {}",
                        path.rsplit('/').next().unwrap_or("")
                    );
                }
                from = at;
            }
        }
    }
}
