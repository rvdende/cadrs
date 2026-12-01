//! Planes: the decoded frame against the frame found by signature in the plane's bytes
//! (they must agree); and the stepped-over planes the signature places.
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let (mut agree, mut disagree, mut none, mut stepped, mut placed) = (0, 0, 0, 0, 0);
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
            let Some(f) = t
                .features
                .iter()
                .find(|f| u64::from(f.id) == id && f.class == "moRefPlane_c")
            else {
                continue;
            };
            if f.class != "moRefPlane_c" {
                continue;
            }
            let Some(&(from, to)) = a.top_spans.get(i) else {
                continue;
            };
            let scan = cadrs_sldprt::sketch_scan::scan_plane(&s[from..to]);
            match (&f.kind, scan) {
                (FeatureKind::Plane(p), Some((o, n, _))) if f.skipped.is_none() => {
                    let d = |a: [f64; 3], b: [f64; 3]| {
                        (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f64::max)
                    };
                    if d(p.origin, o) < 1e-9 && d(p.normal, n) < 1e-9 {
                        agree += 1;
                    } else {
                        disagree += 1;
                        println!(
                            "{} {}: decoded {:?} {:?} scanned {o:?} {n:?}",
                            path.rsplit('/').next().unwrap_or(""),
                            f.name,
                            p.origin,
                            p.normal
                        );
                    }
                }
                (_, None) if f.skipped.is_none() => none += 1,
                (_, s) if f.skipped.is_some() => {
                    stepped += 1;
                    if s.is_some() {
                        placed += 1;
                    }
                }
                _ => {}
            }
        }
    }
    println!(
        "decoded planes: scan agrees {agree}, disagrees {disagree}, finds none {none}; stepped-over planes {stepped}, scan places {placed}"
    );
}
