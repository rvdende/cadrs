//! Which top-level features hold the contour choosers read, and what a contour's edges are.
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let Some(a) = doc.feature_archive(doc.active_config().unwrap_or(0)) else {
            continue;
        };
        for o in a.objects.iter().filter(|o| o.class == "moContourChooser_c") {
            let owner = a
                .top
                .iter()
                .filter_map(|i| a.top_spans.get(i).map(|s| (i, s)))
                .find(|(_, (f, t))| *f <= o.at && o.at < *t)
                .and_then(|(i, _)| a.get(*i));
            let contours = o.list("contours").len();
            let edge_classes: Vec<String> = o
                .list("contours")
                .iter()
                .filter_map(|c| c.index().and_then(|i| a.get(i)))
                .flat_map(|c| {
                    c.list("edges")
                        .iter()
                        .filter_map(|e| e.index().and_then(|i| a.get(i)))
                        .map(|e| e.class.clone())
                        .collect::<Vec<_>>()
                })
                .collect();
            println!(
                "{} in {:?} {:?}: {contours} contours, edges {:?}",
                path.rsplit('/')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect::<String>(),
                owner.map(|w| w.class.as_str()),
                owner.and_then(|w| w.s("name")),
                &edge_classes[..edge_classes.len().min(4)]
            );
        }
    }
}
