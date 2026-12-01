//! How the sketches of many parts were read: decoded or scanned, and for the scanned ones
//! whether a plane was found and how much geometry.
use cadrs_sldprt::features::{FeatureKind, SketchPlane};

fn main() {
    let (mut decoded, mut scanned, mut with_plane, mut with_rot, mut empty) = (0, 0, 0, 0, 0);
    let (mut lines, mut arcs) = (0, 0);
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
            if let FeatureKind::Sketch(s) = &f.kind {
                if !s.scanned {
                    decoded += 1;
                    continue;
                }
                scanned += 1;
                if matches!(s.plane, SketchPlane::Plane(_) | SketchPlane::Face) {
                    with_plane += 1;
                }
                if s.rotation.is_some() {
                    with_rot += 1;
                }
                if s.lines.is_empty() && s.arcs.is_empty() {
                    empty += 1;
                }
                lines += s.lines.len();
                arcs += s.arcs.len();
            }
        }
    }
    println!(
        "decoded {decoded}, scanned {scanned} (plane or face {with_plane}, rotation {with_rot}, no curves {empty}); scanned lines {lines}, arcs {arcs}"
    );
}
