//! Each extrude's contours (curve ids) and, per contour, the lines and arcs of its sketch with
//! those curve ids (their end points, mm): `sw_contours <file>`.
use cadrs_sldprt::features::FeatureKind;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&a[1]).unwrap()).unwrap();
    let t = doc.feature_tree(doc.active_config().unwrap_or(0)).unwrap();
    for f in &t.features {
        let FeatureKind::Extrude(x) = &f.kind else {
            continue;
        };
        let Some(sk) = x.sketch.and_then(|id| {
            t.features.iter().find_map(|g| match &g.kind {
                FeatureKind::Sketch(s) if g.id == id => Some((g.name.clone(), s)),
                _ => None,
            })
        }) else {
            continue;
        };
        println!(
            "{} (sketch {}): {} contours",
            f.name,
            sk.0,
            x.contours.len()
        );
        let p = |i: usize| sk.1.points.get(i).map(|p| (p.x * 1e3, p.y * 1e3));
        for c in &x.contours {
            let mut parts = Vec::new();
            for l in &sk.1.lines {
                if c.contains(&l.curve) {
                    if let (Some(s), Some(e)) = (p(l.start), p(l.end)) {
                        parts.push(format!(
                            "L{}({:.2},{:.2})-({:.2},{:.2})",
                            l.curve, s.0, s.1, e.0, e.1
                        ));
                    }
                }
            }
            for r in &sk.1.arcs {
                if c.contains(&r.curve) {
                    parts.push(format!("A{}", r.curve));
                }
            }
            println!("  {c:?}: {}", parts.join(" "));
        }
    }
}
