//! Imports the controlled parts of the *SLDPRT format research* corpus (blussyya), when it is on
//! this machine (`CADRS_SLDPRT_CORPUS`, else `~/work/ext/sldprt-research-dump`; without it the
//! tests pass without checking anything: the parts are not ours to commit).
//!
//! The scoreboard: every part's exact body imports, and the replayed history builds it.

use std::path::PathBuf;

fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("CADRS_SLDPRT_CORPUS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("work/ext/sldprt-research-dump"))
        })?;
    dir.is_dir().then_some(dir)
}

fn controlled() -> Vec<PathBuf> {
    let Some(dir) = corpus() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for version in ["SW2011", "SW2022"] {
        let Ok(rd) = std::fs::read_dir(dir.join("test files new").join(version)) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path().join("model.SLDPRT");
            if p.is_file() {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn label(p: &std::path::Path) -> String {
    let c: Vec<_> = p.components().rev().skip(1).take(2).collect();
    format!(
        "{}/{}",
        c[1].as_os_str().to_string_lossy(),
        c[0].as_os_str().to_string_lossy()
    )
}

/// Every controlled part imports its exact body and its history rebuilds it.
#[test]
fn controlled_parts_import() {
    let parts = controlled();
    let (mut exact, mut matched) = (0, 0);
    let mut failures = Vec::new();
    for p in &parts {
        let bytes = std::fs::read(p).unwrap();
        let name = label(p);
        match cadrs_solidworks::import_part(&bytes, &name, "test", 0) {
            Ok(i) => {
                eprint!("{}", i.report);
                if i.report.exact.is_some() {
                    exact += 1;
                } else {
                    failures.push(format!("{name}: no exact body"));
                }
                if i.report.matches && i.report.stand_ins() == 0 {
                    matched += 1;
                } else if i.report.matches {
                    failures.push(format!("{name}: SolidWorks' body stands in for a feature"));
                } else {
                    failures.push(format!("{name}: the history does not build the part"));
                }
            }
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    eprintln!(
        "{} parts: {exact} exact bodies, {matched} histories build the part",
        parts.len()
    );
    assert!(failures.is_empty(), "{failures:#?}");
}
