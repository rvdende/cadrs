//! Each configuration's features with the node's suppression word (and its 12-byte field).
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    for c in doc.configurations() {
        let Some(a) = doc.feature_archive(c.n) else {
            continue;
        };
        println!("Config-{} {:?}", c.n, c.name);
        for &i in &a.top {
            let Some(o) = a.get(i) else { continue };
            let n = o.obj("node").and_then(|j| a.get(j)).unwrap_or(o);
            let e: String = n
                .get("e")
                .map(|v| v.as_bytes().iter().map(|b| format!("{b:02x}")).collect())
                .unwrap_or_default();
            if n.u("suppressed").is_some_and(|x| x != 0) || std::env::args().any(|x| x == "--all") {
                println!(
                    "   {:24} {:28} suppressed {:?} e {e}",
                    o.class,
                    o.s("name").unwrap_or(""),
                    n.u("suppressed")
                );
            }
        }
    }
}
