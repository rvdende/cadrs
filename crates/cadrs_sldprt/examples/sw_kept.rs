//! The objects a read kept from stretches it stepped over (indices from 0x7e00_0000), with
//! their fields: `sw_kept <file>`.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&a[1]).unwrap()).unwrap();
    let ar = doc
        .feature_archive(doc.active_config().unwrap_or(0))
        .unwrap();
    for o in ar
        .objects
        .iter()
        .filter(|o| (0x7e00_0000..0x7f00_0000).contains(&o.index))
    {
        println!("#{:#x} {} @{}..{}", o.index, o.class, o.at, o.end);
        for (k, v) in &o.fields {
            let s = format!("{v:?}");
            println!("  {k} = {}", &s[..s.len().min(160)]);
        }
    }
}
