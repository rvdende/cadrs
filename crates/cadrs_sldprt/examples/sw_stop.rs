//! Where a feature-tree read stops: the last objects read (class, span, scalar fields) and the
//! bytes from the last object's start to past the stop.
use cadrs_sldprt::archive::{ArchiveError, Val};

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let n: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(8);
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let b = doc
        .streams
        .get(&format!("Config-{cfg}-ResolvedFeatures"))
        .unwrap()
        .to_vec();
    let a = doc.feature_archive(cfg).unwrap();
    println!(
        "version {:?} start {} objects {} error {:?}",
        doc.version(),
        a.start,
        a.objects.len(),
        a.error
    );
    let stop = match &a.error {
        Some(
            ArchiveError::UnknownClass { at, .. }
            | ArchiveError::NoReader { at, .. }
            | ArchiveError::Other { at, .. }
            | ArchiveError::TopRef { at, .. },
        ) => *at,
        None => return,
    };
    for o in a
        .objects
        .iter()
        .rev()
        .take(n)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let sc: Vec<String> = o
            .fields
            .iter()
            .filter(|(_, v)| matches!(v, Val::U(_) | Val::I(_) | Val::F(_) | Val::S(_)))
            .map(|(k, v)| format!("{k}={v:?}"))
            .collect();
        println!(
            "  #{} {} @{}..{} {}",
            o.index,
            o.class,
            o.at,
            o.end,
            sc.join(" ")
        );
    }
    let from = a
        .objects
        .last()
        .map(|o| o.at)
        .unwrap_or(0)
        .min(stop)
        .saturating_sub(16);
    let to = (stop + 160).min(b.len());
    for (i, c) in b[from..to].chunks(32).enumerate() {
        let hex: String = c.iter().map(|x| format!("{x:02x}")).collect();
        let asc: String = c
            .iter()
            .map(|&x| {
                if (32..127).contains(&x) {
                    x as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("{:7} {hex:64} {asc}", from + i * 32);
    }
}
