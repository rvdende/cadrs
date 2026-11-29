//! A SolidWorks part with configurations (a local sample, when on this machine: VEX-CAD's steel
//! angle, five configurations by its number of holes): its configuration table, and each row
//! rebuilding the body SolidWorks saved for it.

use std::path::PathBuf;

fn sample() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("HOME")?).join(
        "work/ext/sw-assemblies/vex/Structure/0.25in Pitch Structure/Steel 0.25in Pitch Angle.SLDPRT",
    );
    p.is_file().then_some(p)
}

#[test]
fn configurations_rebuild_their_saved_bodies() {
    let Some(p) = sample() else { return };
    let bytes = std::fs::read(&p).unwrap();
    let i = cadrs_solidworks::import_part(&bytes, "angle.sldprt", "test", 0).unwrap();
    eprint!("{}", i.report);
    let el = i
        .doc
        .elements
        .iter()
        .find(|e| e.configuration().is_some())
        .expect("a configured Part Studio");
    let c = el.configuration().unwrap();
    let input = &c.inputs[0];
    let cadrs_core::configuration::InputKind::List { rows, .. } = &input.kind else {
        panic!("a List input");
    };
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["30", "25", "14", "6", "1"]);
    // The cut's depth and its suppression vary: two columns, a Boolean one among them.
    assert_eq!(input.params.len(), 2, "{:?}", input.params);
    assert!(input.params.iter().any(|p| matches!(
        p.target,
        cadrs_core::configuration::ParamTarget::Suppressed { .. }
    )));
    // "30", as saved: the cut suppressed, the whole angle.
    assert!(
        i.report.matches,
        "the saved configuration rebuilds its body"
    );
    // Every sketch solves without conflicts.
    for f in el.features() {
        if let Some(sk) = f.sketch() {
            assert!(
                !cadrs_sketch::solve::analyze(&sk.geometry).has_conflicts(),
                "{}",
                f.name
            );
        }
    }
    let rows_ok = i
        .report
        .notes
        .iter()
        .filter(|n| n.contains("configurations rebuild") || n.starts_with("every configuration"))
        .find_map(|n| {
            if n.starts_with("every configuration") {
                Some(rows.len())
            } else {
                n.split(" of ").next()?.parse::<usize>().ok()
            }
        })
        .expect("the rows were checked");
    assert_eq!(rows_ok, rows.len(), "every row rebuilds its saved body");
}
