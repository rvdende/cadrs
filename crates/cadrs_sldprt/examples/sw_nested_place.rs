//! Placements found by signature in the bytes of each profile written inside another feature,
//! against the placement of the sketch it reuses.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let a = doc.feature_archive(cfg).unwrap();
    let b = doc
        .streams
        .get(&format!("Config-{cfg}-ResolvedFeatures"))
        .unwrap();
    for o in a.objects.iter().filter(|o| o.class == "moProfileFeature_c") {
        let sc = cadrs_sldprt::sketch_scan::scan_sketch(&b[o.at..o.end], &[], &Default::default());
        let sk = o
            .get("sketch")
            .and_then(|s| s.index())
            .and_then(|i| a.get(i));
        println!(
            "{:?} #{} {}..{} sketch-> {:?}: placement {:?} face_frame {:?}",
            o.s("name"),
            o.index,
            o.at,
            o.end,
            sk.map(|s| (&s.class, s.s("name"))),
            sc.placement,
            sc.face_frame.map(|f| (f.0, f.1))
        );
        if let Some(s) = sk.filter(|s| s.class == "sgSketch") {
            println!(
                "   own rot {:?} offset {:?} offset2 {:?}",
                s.list("rot")
                    .iter()
                    .map(|r| r
                        .as_list()
                        .iter()
                        .filter_map(|x| x.as_f64())
                        .collect::<Vec<_>>())
                    .collect::<Vec<_>>(),
                s.vec3("offset"),
                s.vec3("offset2")
            );
        }
    }
}
