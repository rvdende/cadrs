//! The bytes after each `moLengthUserUnits_c` definition in a document's `Config-N` streams.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()) else {
            continue;
        };
        println!(
            "xml {:?} config {:?} {path}",
            doc.length_unit_xml(),
            doc.length_unit_config()
        );
        if std::env::var_os("SW_UNITS_DUMP").is_none() {
            continue;
        }
        for name in doc.streams.names() {
            let leaf = name.rsplit('/').next().unwrap_or(name);
            if !(leaf.starts_with("Config-") && leaf[7..].chars().all(|c| c.is_ascii_digit())) {
                continue;
            }
            let b = doc.streams.get(name).unwrap();
            let pat = b"moLengthUserUnits_c";
            if let Some(i) = b.windows(pat.len()).position(|w| w == pat) {
                let s = &b[i + pat.len()..(i + pat.len() + 96).min(b.len())];
                println!(
                    "  {leaf} @{i}: {}",
                    s.iter()
                        .map(|x| format!("{x:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
        }
    }
}
