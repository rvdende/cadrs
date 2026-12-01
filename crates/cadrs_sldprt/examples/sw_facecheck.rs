//! Decoded face sketches: their face plane against the one the scan finds in their bytes.
use cadrs_sldprt::features::{FeatureKind, SketchPlane};

fn main() {
    let (mut agree, mut disagree, mut none) = (0, 0, 0);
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
        for i in &a.top {
            let Some(id) = a.get(*i).and_then(|o| o.u("id")) else {
                continue;
            };
            let Some(f) = t.features.iter().find(|f| u64::from(f.id) == id) else {
                continue;
            };
            let FeatureKind::Sketch(sk) = &f.kind else {
                continue;
            };
            if sk.scanned || !matches!(sk.plane, SketchPlane::Face) {
                continue;
            }
            let (Some(o), Some(n)) = (sk.origin, sk.normal) else {
                continue;
            };
            let Some(&(from, to)) = a.top_spans.get(i) else {
                continue;
            };
            let sc = cadrs_sldprt::sketch_scan::scan_sketch(&s[from..to], &[], &Default::default());
            match sc.face_frame {
                None => none += 1,
                Some((so, sn, _)) => {
                    // the same plane: parallel normals, the origins' difference in it
                    let dot = n[0] * sn[0] + n[1] * sn[1] + n[2] * sn[2];
                    let d = [so[0] - o[0], so[1] - o[1], so[2] - o[2]];
                    let off = d[0] * n[0] + d[1] * n[1] + d[2] * n[2];
                    if (dot.abs() - 1.0).abs() < 1e-9 && off.abs() < 1e-9 {
                        agree += 1;
                    } else {
                        disagree += 1;
                        println!(
                            "{} {}: decoded {o:?} {n:?} scanned {so:?} {sn:?}",
                            path.rsplit('/').next().unwrap_or(""),
                            f.name
                        );
                    }
                }
            }
        }
    }
    println!(
        "decoded face planes vs scanned: {agree} agree, {disagree} disagree, {none} not found"
    );
}
