//! Scanned against decoded sketches: per line, the construction flag both give (they must
//! agree), with the scan's raw fields, to fit the rule.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let (mut agree, mut disagree) = (0, 0);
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
        let t = cadrs_sldprt::features::feature_tree(&a);
        for (f, i) in t.features.iter().zip(&a.top) {
            let FeatureKind::Sketch(sk) = &f.kind else {
                continue;
            };
            if sk.scanned {
                continue;
            }
            let Some(&(from, to)) = a.top_spans.get(i) else {
                continue;
            };
            let sc = cadrs_sldprt::sketch_scan::scan_sketch(&s[from..to], &[], &Default::default());
            let lines: Vec<bool> = sc
                .segments
                .iter()
                .filter(|g| g.3.is_none())
                .map(|g| g.2)
                .collect();
            if lines.len() != sk.lines.len() {
                continue;
            }
            for (l, c) in sk.lines.iter().zip(&lines) {
                if l.construction == *c {
                    agree += 1;
                } else {
                    disagree += 1;
                }
            }
        }
    }
    println!("decoded vs scanned construction: {agree} agree, {disagree} disagree");
}
