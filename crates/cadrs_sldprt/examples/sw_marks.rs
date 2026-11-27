//! Partition marks: decoded against scanned (they must agree), and how many features have one.
fn main() {
    let (mut agree, mut disagree, mut with, mut without) = (0, 0, 0, 0);
    let mut stepped: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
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
        let Some(t) = doc.feature_tree(cfg) else {
            continue;
        };
        for f in t.features.iter().filter(|f| f.skipped.is_some()) {
            let k = format!("{:?}", f.kind);
            let mut k = k.split(['(', ' ', '{']).next().unwrap_or("").to_string();
            if k == "Unknown" {
                k = format!("Unknown {}", f.class);
            }
            if let cadrs_sldprt::features::FeatureKind::Extrude(x) = &f.kind
                && x.end_unknown
            {
                k += " (end unknown)";
            }
            let e = stepped.entry(k).or_default();
            e.0 += 1;
            if f.mark.is_some() {
                e.1 += 1;
            }
        }
        for (f, &i) in t.features.iter().zip(&a.top) {
            let decoded = ["spec", "data"]
                .iter()
                .filter_map(|k| a.get(i)?.get(k)?.index())
                .filter_map(|j| a.get(j))
                .find(|d| d.class == "moPMarkRecord_c")
                .and_then(|d| d.u("version"));
            if let (Some(d), Some(s)) = (decoded, a.top_marks.get(&i)) {
                if d as u32 == *s {
                    agree += 1;
                } else {
                    disagree += 1;
                    println!(
                        "{} {}: decoded {d} scanned {s}",
                        path.rsplit('/').next().unwrap_or(""),
                        f.name
                    );
                }
            }
            let modelling = !matches!(
                f.kind,
                cadrs_sldprt::features::FeatureKind::Folder
                    | cadrs_sldprt::features::FeatureKind::Material { .. }
                    | cadrs_sldprt::features::FeatureKind::Plane(_)
                    | cadrs_sldprt::features::FeatureKind::Origin
                    | cadrs_sldprt::features::FeatureKind::Sketch(_)
            ) && !f.class.contains("Folder")
                && !f.class.starts_with("moRef");
            if modelling {
                if f.mark.is_some() {
                    with += 1
                } else {
                    without += 1;
                    if std::env::var_os("SW_MARKS_LIST").is_some() {
                        println!(
                            "NOMARK {} skipped {} {}",
                            f.class,
                            f.skipped.is_some(),
                            path.rsplit('/').next().unwrap_or("")
                        );
                    }
                }
            }
        }
    }
    for (k, (n, m)) in &stepped {
        println!("stepped over: {k}: {n} ({m} with a mark)");
    }
    println!(
        "decoded vs scanned: {agree} agree, {disagree} disagree; modelling features with a mark {with}, without {without}"
    );
}
