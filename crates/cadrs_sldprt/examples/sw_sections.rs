//! The Parasolid transmits embedded in a configuration's feature-tree stream: zlib members (78
//! 01/5e/9c/da) that inflate to `PS\0\0`, with their offset and description.
use std::io::Read;

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let cfg: Option<u32> = std::env::args().nth(2).and_then(|s| s.parse().ok());
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = cfg.or(doc.active_config()).unwrap_or(0);
    let b = doc
        .streams
        .get(&format!("Config-{cfg}-ResolvedFeatures"))
        .unwrap();
    let mut i = 0;
    while i + 2 < b.len() {
        if b[i] == 0x78 && matches!(b[i + 1], 0x01 | 0x5e | 0x9c | 0xda) {
            let mut out = Vec::new();
            let mut d = flate2::read::ZlibDecoder::new(&b[i..]);
            if d.by_ref().take(1 << 24).read_to_end(&mut out).is_ok() && out.starts_with(b"PS\0\0")
            {
                let used = d.total_in() as usize;
                let dl = u16::from_be_bytes([out[4], out[5]]) as usize;
                let desc = String::from_utf8_lossy(&out[6..6 + dl.min(out.len() - 6)]).into_owned();
                let pre: String = b[i.saturating_sub(12)..i]
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect();
                println!("@{i} +{used} -> {} bytes [{pre}] {desc:?}", out.len());
                i += used;
                continue;
            }
        }
        i += 1;
    }
}
