//! Face sketches: how many have the face's plane (origin, normal), decoded and scanned.
use cadrs_sldprt::features::{FeatureKind, SketchPlane};

fn main() {
    let (mut dec, mut dec_with, mut scan, mut scan_with) = (0, 0, 0, 0);
    let mut without = Vec::new();
    for path in std::env::args().skip(1) {
        let Ok(b) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = cadrs_sldprt::SwDocument::read(&b) else {
            continue;
        };
        let Some(t) = doc.active_feature_tree() else {
            continue;
        };
        for f in &t.features {
            let FeatureKind::Sketch(s) = &f.kind else {
                continue;
            };
            if !matches!(s.plane, SketchPlane::Face) {
                continue;
            }
            let with = s.origin.is_some() && s.normal.is_some();
            if s.scanned {
                scan += 1;
                scan_with += usize::from(with);
            } else {
                dec += 1;
                dec_with += usize::from(with);
                if !with {
                    without.push(format!(
                        "{} {}",
                        path.rsplit('/')
                            .next()
                            .unwrap_or("")
                            .chars()
                            .take(10)
                            .collect::<String>(),
                        f.name
                    ));
                }
            }
        }
    }
    println!(
        "decoded face sketches {dec}, with the face plane {dec_with}; scanned {scan}, with {scan_with}"
    );
    for w in without.iter().take(12) {
        println!("  without: {w}");
    }
}
