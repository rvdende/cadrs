//! Extrudes whose bytes hold a contour chooser (its class's definition or tag) but whose
//! contours weren't read: by part.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let (mut with, mut unread) = (0, 0);
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let cfg = doc.active_config().unwrap_or(0);
        let Some(a) = doc.feature_archive(cfg) else {
            continue;
        };
        let Some(s) = doc.streams.get(&format!("Config-{cfg}-ResolvedFeatures")) else {
            continue;
        };
        let Some(t) = doc.feature_tree(cfg) else {
            continue;
        };
        let tag = a
            .classes
            .iter()
            .find(|(_, n)| n == "moContourChooser_c")
            .map(|(k, _)| [(*k & 0xff) as u8, 0x80 | (*k >> 8) as u8]);
        for i in &a.top {
            let Some(id) = a.get(*i).and_then(|o| o.u("id")) else {
                continue;
            };
            let Some(f) = t.features.iter().find(|f| u64::from(f.id) == id) else {
                continue;
            };
            let FeatureKind::Extrude(x) = &f.kind else {
                continue;
            };
            let Some(&(from, to)) = a.top_spans.get(i) else {
                continue;
            };
            let span = &s[from..to.min(s.len())];
            let def = span.windows(18).any(|w| w == b"moContourChooser_c");
            // by tag: the chooser's tag, a u16 count of contours (1..64), then a contour's
            // definition or tag
            let one = a
                .classes
                .iter()
                .find(|(_, n)| n == "moOneContour_c")
                .map(|(k, _)| [(*k & 0xff) as u8, 0x80 | (*k >> 8) as u8]);
            let tagged = tag.is_some_and(|t| {
                span.windows(6).any(|w| {
                    w[..2] == t
                        && (1..64).contains(&u16::from_le_bytes([w[2], w[3]]))
                        && (w[4..6] == [0xff, 0xff] || one.is_some_and(|o| w[4..6] == o))
                })
            });
            if def || tagged {
                with += 1;
                if x.contours.is_empty() {
                    unread += 1;
                    println!(
                        "{} {} skipped {}",
                        path.rsplit('/')
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(10)
                            .collect::<String>(),
                        f.name,
                        f.skipped.is_some()
                    );
                }
            }
        }
    }
    println!("extrudes with a chooser in their bytes: {with}; contours not read: {unread}");
}
