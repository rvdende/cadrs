//! Where a feature-tree read stops: the features stepped over, the objects still being read at
//! the stop, the last ones finished before it, and the bytes around it.
//!
//! `SW_SKIP=k` looks at the k-th feature stepped over instead of the final stop; `SW_BEFORE=n`
//! sets how many bytes before the stop are shown (96).
use cadrs_sldprt::archive::{ArchiveError, Val};

fn at(e: &ArchiveError) -> usize {
    match e {
        ArchiveError::UnknownClass { at, .. }
        | ArchiveError::NoReader { at, .. }
        | ArchiveError::Other { at, .. }
        | ArchiveError::TopRef { at, .. } => *at,
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let n: usize = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(8);
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = std::env::var("SW_CFG")
        .ok()
        .and_then(|s| s.parse().ok())
        .or(doc.active_config())
        .unwrap_or(0);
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
    for (k, sk) in a.skipped.iter().enumerate() {
        println!(
            "  skip {k}: #{} {} {:?} {}..{} +{} : {}",
            sk.index, sk.class, sk.name, sk.from, sk.to, sk.delta, sk.error
        );
    }
    let pick = std::env::var("SW_SKIP")
        .ok()
        .and_then(|s| s.parse::<usize>().ok());
    let err = match pick {
        Some(k) => a.skipped.get(k).map(|s| s.error.clone()),
        None => a.error.clone(),
    };
    let Some(err) = err else { return };
    let stop = at(&err);
    println!("stop: {err}");
    // objects whose read began before the stop and never finished
    let open: Vec<String> = a
        .objects
        .iter()
        .filter(|o| o.end == o.at && o.at <= stop)
        .map(|o| format!("{}@{}", o.class, o.at))
        .collect();
    println!("  being read: {}", open.join(" > "));
    let mut done: Vec<_> = a
        .objects
        .iter()
        .filter(|o| o.end > o.at && o.end <= stop)
        .collect();
    done.sort_by_key(|o| o.end);
    for o in done
        .into_iter()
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
    let before = std::env::var("SW_BEFORE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(96);
    let from = stop.saturating_sub(before);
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
