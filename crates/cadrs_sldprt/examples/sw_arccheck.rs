//! Arcs of a part's sketches whose start and end lie at different distances from the centre
//! (a scan that paired the wrong points): `sw_arccheck <file> [sketch name]`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&a[1]).unwrap()).unwrap();
    let t = doc.feature_tree(doc.active_config().unwrap_or(0)).unwrap();
    for f in &t.features {
        if a.get(2).is_some_and(|n| *n != f.name) {
            continue;
        }
        let cadrs_sldprt::features::FeatureKind::Sketch(s) = &f.kind else {
            continue;
        };
        let p = |i: usize| s.points.get(i).map(|p| (p.x, p.y, p.id));
        let mut bad = 0;
        for arc in &s.arcs {
            let (Some(st), Some(en), Some(c)) = (p(arc.start), p(arc.end), p(arc.centre)) else {
                println!("{}: arc {} indexes a missing point", f.name, arc.id);
                bad += 1;
                continue;
            };
            let r1 = (st.0 - c.0).hypot(st.1 - c.1);
            let r2 = (en.0 - c.0).hypot(en.1 - c.1);
            if (r1 - r2).abs() > 1e-6 {
                bad += 1;
                // the shift of the point indices that would make it a true arc
                let fits: Vec<i64> = (-6i64..=6)
                    .filter(|&k| {
                        let q = |i: usize| p((i as i64 + k).max(0) as usize);
                        let (Some(st), Some(en), Some(c)) =
                            (q(arc.start), q(arc.end), q(arc.centre))
                        else {
                            return false;
                        };
                        let r1 = (st.0 - c.0).hypot(st.1 - c.1);
                        let r2 = (en.0 - c.0).hypot(en.1 - c.1);
                        (r1 - r2).abs() < 1e-6 && r1 > 1e-9
                    })
                    .collect();
                print!(
                    "[indices {} {} {} fit shifts {fits:?}] ",
                    arc.start, arc.end, arc.centre
                );
                println!(
                    "{}: arc {} curve {} start #{} r {:.4} end #{} r {:.4} centre #{} ({:.4}, {:.4})",
                    f.name,
                    arc.id,
                    arc.curve,
                    st.2,
                    r1 * 1e3,
                    en.2,
                    r2 * 1e3,
                    c.2,
                    c.0,
                    c.1
                );
            }
        }
        for l in &s.lines {
            if p(l.start).is_none() || p(l.end).is_none() {
                println!("{}: line {} indexes a missing point", f.name, l.id);
                bad += 1;
            }
        }
        println!(
            "{}: {} points, {} lines, {} arcs, {} bad",
            f.name,
            s.points.len(),
            s.lines.len(),
            s.arcs.len(),
            bad
        );
    }
}
