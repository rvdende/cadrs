//! Profile features written inside other top-level features (derived sketches): their fields.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let a = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    for &t in &a.top {
        let Some(top) = a.get(t) else { continue };
        for o in a.objects.iter().filter(|o| {
            o.class == "moProfileFeature_c" && o.index != t && top.at <= o.at && o.at < top.end
        }) {
            println!(
                "in {} {:?}: profile #{} id {:?} name {:?}",
                top.class,
                top.s("name"),
                o.index,
                o.u("id"),
                o.s("name")
            );
            for (k, v) in &o.fields {
                let d = match v {
                    cadrs_sldprt::archive::Val::Obj(i) | cadrs_sldprt::archive::Val::Ref(i) => {
                        format!(
                            "{v:?} -> {}",
                            a.get(*i).map_or("?".to_string(), |x| format!(
                                "{} {:?}",
                                x.class,
                                x.s("name")
                            ))
                        )
                    }
                    _ => format!("{v:?}").chars().take(60).collect(),
                };
                println!("   {k}: {d}");
            }
        }
    }
}
