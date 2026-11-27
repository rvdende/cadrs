//! Prints the raw fields of the objects of one class (or one archive index) in a part's tree.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&a[1]).unwrap()).unwrap();
    let ar = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    if a[2] == "classes" {
        for (k, n) in &ar.classes {
            println!("{k} {n}");
        }
        return;
    }
    for o in &ar.objects {
        if o.class == a[2] || o.index.to_string() == a[2] {
            println!("#{} {} @{}..{}", o.index, o.class, o.at, o.end);
            for (k, v) in &o.fields {
                let s = format!("{v:?}");
                println!("  {k} = {}", &s[..s.len().min(160)]);
            }
        }
    }
}
