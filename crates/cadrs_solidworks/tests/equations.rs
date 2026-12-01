//! A SolidWorks part with equations (a public part of the research corpus, local only): its
//! global variables become cadrs Variables that evaluate as SolidWorks' do.

use std::path::PathBuf;

fn sample() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("HOME")?)
        .join("work/ext/sldprt-research-dump/test files online");
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name()?.to_string_lossy().starts_with("f0b9a118") {
                return Some(p);
            }
        }
    }
    None
}

#[test]
fn global_variables_become_variables() {
    let Some(p) = sample() else { return };
    let bytes = std::fs::read(&p).unwrap();
    let i = cadrs_solidworks::import_part(&bytes, "standoff.sldprt", "test", 0).unwrap();
    let el = i
        .doc
        .elements
        .iter()
        .find(|e| {
            e.features()
                .iter()
                .any(|f| matches!(f.kind, cadrs_core::document::FeatureKind::Variable(_)))
        })
        .expect("a Part Studio with variables");
    let vars: Vec<(String, String, f64)> = el
        .features()
        .iter()
        .filter_map(|f| match &f.kind {
            cadrs_core::document::FeatureKind::Variable(v) => {
                Some((v.name.clone(), v.expr.clone(), v.value))
            }
            _ => None,
        })
        .collect();
    eprintln!("{vars:#?}");
    let get = |n: &str| vars.iter().find(|v| v.0 == n).map(|v| v.2);
    // SolidWorks: "H" = 0.866 * "Pitch", H = 0.3897 (Pitch 0.45).
    let (Some(h), Some(pitch)) = (get("H"), get("Pitch")) else {
        panic!("H and Pitch: {vars:?}");
    };
    assert!((h - 0.866 * pitch).abs() < 1e-9, "H {h}, Pitch {pitch}");
    assert!((h - 0.3897).abs() < 1e-4, "H {h}");
}
