//! The reps of each edge of a feature's contour chooser (by the chooser's position).
fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap();
    let at: usize = args.next().unwrap().parse().unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let a = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    let c = a
        .objects
        .iter()
        .find(|o| o.class == "moContourChooser_c" && o.at == at)
        .unwrap();
    for k in c
        .list("contours")
        .iter()
        .filter_map(|k| k.index())
        .filter_map(|i| a.get(i))
    {
        for e in k
            .list("edges")
            .iter()
            .filter_map(|e| e.index())
            .filter_map(|i| a.get(i))
        {
            let reps: Vec<String> = e
                .list("more_reps")
                .iter()
                .chain(e.get("rep"))
                .filter_map(|r| r.index())
                .filter_map(|i| a.get(i))
                .map(|r| format!("{}({:?})", r.class, r.u("entity").or(r.u("a"))))
                .collect();
            println!("edge: {}", reps.join(" "));
        }
        println!("--");
    }
}
