//! A decoded sketch's segment records: order, id and the rest, to tell which number curves are
//! named by elsewhere.
fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap();
    let want = args.next().unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let a = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    for o in a
        .objects
        .iter()
        .filter(|o| o.class == "moProfileFeature_c" && o.s("name") == Some(want.as_str()))
    {
        let Some(sk) = o
            .get("sketch")
            .and_then(|s| s.index())
            .and_then(|i| a.get(i))
        else {
            continue;
        };
        for k in ["lines", "arcs"] {
            let v: Vec<String> = sk
                .list(k)
                .iter()
                .map(|l| {
                    let l = l.as_list();
                    format!(
                        "{}/{}",
                        l.first().and_then(|x| x.as_u64()).unwrap_or(0),
                        l.get(1).and_then(|x| x.as_i64()).unwrap_or(0)
                    )
                })
                .collect();
            println!("{k} (order/id): {}", v.join(" "));
        }
    }
}
