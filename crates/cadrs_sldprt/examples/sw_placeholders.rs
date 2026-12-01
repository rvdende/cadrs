//! Features listed from a name alone (their class not read): by KeyWords element and type.
fn main() {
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
        let kw = doc.keywords();
        for f in &t.features {
            if !(f.class.is_empty() || f.class.starts_with('(')) {
                continue;
            }
            let k = kw.iter().find(|k| k.name == f.name);
            let kind = format!("{:?}", f.kind);
            let kind = kind.split(['(', ' ', '{']).next().unwrap_or("").to_string();
            println!(
                "{kind}\t{}\t{}\t{}\t{}\tmark {:?}\t{}",
                k.map_or("-", |k| k.element.as_str()),
                k.map_or("-", |k| k.kind.as_str()),
                f.name,
                f.id,
                f.mark,
                path.rsplit('/')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(10)
                    .collect::<String>()
            );
        }
    }
}
