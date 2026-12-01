//! A profile's sketch object: each field, and the length of each list.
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
        println!("{} {}..{}", sk.class, sk.at, sk.end);
        for (k, v) in &sk.fields {
            match v {
                // (`SW_FULL=1`: every item)
                cadrs_sldprt::archive::Val::List(l) if std::env::var_os("SW_FULL").is_some() => {
                    println!("  {k}: list of {}", l.len());
                    for x in l {
                        println!("    {x:?}");
                    }
                }
                cadrs_sldprt::archive::Val::List(l) => println!("  {k}: list of {}", l.len()),
                _ => println!(
                    "  {k}: {}",
                    format!("{v:?}").chars().take(60).collect::<String>()
                ),
            }
        }
    }
}
