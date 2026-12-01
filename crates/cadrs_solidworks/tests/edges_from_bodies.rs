//! A fillet's or chamfer's edges found from SolidWorks' body after it (its partition at the
//! feature's rollback mark), as the replay does where the tree doesn't name them: with the names
//! ignored (`CADRS_SW_NO_EDGE_NAMES`, this test's own process), the controlled fillet and chamfer
//! parts still rebuild their saved bodies.

use std::path::PathBuf;

#[test]
fn fillets_and_chamfers_from_the_body_after_them() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = PathBuf::from(home).join("work/ext/sldprt-research-dump/test files new");
    if !dir.is_dir() {
        return;
    }
    // SAFETY: set before any thread of this test binary reads it (one test here).
    unsafe { std::env::set_var("CADRS_SW_NO_EDGE_NAMES", "1") };
    for v in ["SW2011", "SW2022"] {
        for m in [
            "C03_cube_fillet_1mm",
            "C09_cube_chamfer_1mm",
            "C12_cube_fillet_1mm_edge2",
            "C21_cylinder_fillet",
        ] {
            let p = dir.join(v).join(m).join("model.SLDPRT");
            let bytes = std::fs::read(&p).unwrap();
            let i = cadrs_solidworks::import_part(&bytes, m, "test", 0).unwrap();
            assert!(i.report.matches, "{v}/{m}:\n{}", i.report);
            assert!(
                i.report.features.iter().any(|f| f
                    .notes
                    .iter()
                    .any(|n| n.contains("found from SolidWorks' body"))),
                "{v}/{m}: its edges came from the body after it"
            );
        }
    }
}
