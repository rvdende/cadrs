//! Prints a SolidWorks part's feature-tree archive: every object, indented by nesting.
use cadrs_sldprt::archive::{Archive, Val};

fn show(a: &Archive, v: &Val, depth: usize, seen: &mut std::collections::HashSet<u32>) {
    let pad = "  ".repeat(depth);
    match v {
        Val::Obj(i) => {
            let Some(o) = a.get(*i) else {
                println!("{pad}#{i} (not here)");
                return;
            };
            if !seen.insert(*i) {
                println!("{pad}#{i} {} (again)", o.class);
                return;
            }
            let scalars: Vec<String> = o
                .fields
                .iter()
                .filter(|(_, v)| !matches!(v, Val::Obj(_) | Val::List(_) | Val::Bytes(_)))
                .map(|(k, v)| format!("{k}={}", short(v)))
                .collect();
            println!(
                "{pad}#{i} {} @{}..{} {}",
                o.class,
                o.at,
                o.end,
                scalars.join(" ")
            );
            for (k, v) in &o.fields {
                match v {
                    Val::Obj(_) => {
                        println!("{pad}  .{k}:");
                        show(a, v, depth + 2, seen);
                    }
                    Val::List(l)
                        if l.iter()
                            .any(|x| matches!(x, Val::Obj(_) | Val::List(_) | Val::Ref(_))) =>
                    {
                        println!("{pad}  .{k}: [{}]", l.len());
                        for x in l {
                            show(a, x, depth + 2, seen);
                        }
                    }
                    Val::List(l) => println!(
                        "{pad}  .{k} = [{}]",
                        l.iter().map(short).collect::<Vec<_>>().join(", ")
                    ),
                    Val::Bytes(b) => println!(
                        "{pad}  .{k} = {}",
                        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
                    ),
                    _ => {}
                }
            }
        }
        Val::List(l) => println!(
            "{pad}[{}]",
            l.iter().map(short).collect::<Vec<_>>().join(", ")
        ),
        v => println!("{pad}{}", short(v)),
    }
}

fn short(v: &Val) -> String {
    match v {
        Val::Null => "null".into(),
        Val::U(x) => x.to_string(),
        Val::I(x) => x.to_string(),
        Val::F(x) => format!("{x}"),
        Val::S(s) => format!("{s:?}"),
        Val::Obj(i) => format!("obj#{i}"),
        Val::Ref(i) => format!("ref#{i}"),
        Val::List(l) => format!("[{}]", l.iter().map(short).collect::<Vec<_>>().join(", ")),
        Val::Bytes(b) => format!("{}b", b.len()),
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&std::fs::read(&path).unwrap()).unwrap();
    let cfg = doc.active_config().unwrap_or(0);
    let a = doc.feature_archive(cfg).expect("no ResolvedFeatures");
    println!(
        "start {} legacy {} objects {} error {:?}",
        a.start,
        a.legacy,
        a.objects.len(),
        a.error
    );
    let mut seen = Default::default();
    for &t in &a.top {
        show(&a, &Val::Obj(t), 0, &mut seen);
    }
}
