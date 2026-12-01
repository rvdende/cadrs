//! Scanned against decoded sketches: per line, the construction flag both give (they must
//! agree), with the scan's raw fields, to fit the rule.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let (mut agree, mut disagree) = (0, 0);
    let (mut ids_agree, mut ids_disagree) = (0, 0);
    let (mut arc_agree, mut arc_disagree) = (0, 0);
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
            let ids: Vec<(i32, u32)> = sc
                .segments
                .iter()
                .zip(&sc.segment_ids)
                .filter(|(g, _)| g.3.is_none())
                .map(|(_, x)| *x)
                .collect();
            for (l, (id, curve)) in sk.lines.iter().zip(&ids) {
                if l.id == *id && l.curve == *curve {
                    ids_agree += 1;
                } else {
                    ids_disagree += 1;
                }
            }
            let arcs: Vec<bool> = sc
                .segments
                .iter()
                .filter(|g| g.3.is_some())
                .map(|g| g.2)
                .collect();
            if arcs.len() == sk.arcs.len() {
                for (a, c) in sk.arcs.iter().zip(&arcs) {
                    if a.construction == *c {
                        arc_agree += 1;
                    } else {
                        arc_disagree += 1;
                    }
                }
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
    println!("decoded vs scanned id and curve: {ids_agree} agree, {ids_disagree} disagree");
    println!("decoded vs scanned arc construction: {arc_agree} agree, {arc_disagree} disagree");
}
