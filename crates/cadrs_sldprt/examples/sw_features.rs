//! Prints a SolidWorks part's typed feature tree (`--all` includes folders).
use cadrs_sldprt::features::FeatureKind;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let all = args.iter().any(|a| a == "--all");
    for path in args[1..].iter().filter(|a| !a.starts_with("--")) {
        let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(path).unwrap()).unwrap();
        let Some(tree) = doc.active_feature_tree() else {
            println!("{path}: no feature tree");
            continue;
        };
        println!("{path}: legacy {} error {:?}", tree.legacy, tree.error);
        for f in &tree.features {
            if !all && matches!(f.kind, FeatureKind::Folder) {
                continue;
            }
            println!(
                "  [{}] {} ({}) flags {:#x} children {:?}",
                f.id, f.name, f.class, f.flags, f.children
            );
            println!("      {:?}", f.kind);
        }
        for k in doc.keywords() {
            if !k.dimensions.is_empty() {
                println!("  keyword [{}] {} {:?}", k.id, k.name, k.dimensions);
            }
        }
    }
}
