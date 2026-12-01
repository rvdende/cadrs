//! A chooser's place against its feature's object, and its first edge's object.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let a = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    for o in a
        .objects
        .iter()
        .filter(|o| o.class == "moContourChooser_c" && !o.list("contours").is_empty())
    {
        let owner = a
            .top
            .iter()
            .filter_map(|i| a.get(*i))
            .find(|t| t.at <= o.at && o.at < t.end);
        println!(
            "chooser at {} end {}; owner {:?}",
            o.at,
            o.end,
            owner.map(|t| (&t.class, t.at, t.end))
        );
        let c = o.list("contours")[0]
            .index()
            .and_then(|i| a.get(i))
            .unwrap();
        let e = c
            .list("edges")
            .first()
            .and_then(|e| e.index())
            .and_then(|i| a.get(i));
        if let Some(e) = e {
            println!(
                "  edge {} fields {:?}",
                e.class,
                e.fields.iter().map(|f| f.0).collect::<Vec<_>>()
            );
            for m in e
                .list("more_reps")
                .iter()
                .filter_map(|x| x.index())
                .filter_map(|i| a.get(i))
                .take(4)
            {
                println!(
                    "  more {} {:?}",
                    m.class,
                    m.fields
                        .iter()
                        .map(|f| (
                            f.0,
                            format!("{:?}", f.1).chars().take(30).collect::<String>()
                        ))
                        .collect::<Vec<_>>()
                );
            }
            println!(
                "  more_reps raw {:?}",
                e.get("more_reps")
                    .map(|v| format!("{v:?}").chars().take(200).collect::<String>())
            );
            if let Some(r) = e.get("rep").and_then(|r| r.index()).and_then(|i| a.get(i)) {
                println!(
                    "  rep {} fields {:?}",
                    r.class,
                    r.fields
                        .iter()
                        .map(|f| (
                            f.0,
                            format!("{:?}", f.1).chars().take(30).collect::<String>()
                        ))
                        .collect::<Vec<_>>()
                );
            }
        }
    }
}
