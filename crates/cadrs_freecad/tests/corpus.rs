//! Every document of the corpus (`tests/corpus/<FreeCAD version>/*.FCStd`, made by
//! `tools/freecad/make_corpus.sh`) imported: none may fail to read, and the report says how
//! much of each history builds what FreeCAD stored. `CADRS_FREECAD_STRICT=1` also fails on any
//! object standing in as FreeCAD's shape.

use std::path::PathBuf;

use cadrs_freecad::Outcome;

fn corpus() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let mut out = Vec::new();
    for v in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(v.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("fcstd"))
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[test]
#[ignore = "slow: imports the whole corpus (cargo test -r -p cadrs_freecad --test corpus -- --ignored)"]
fn corpus_imports() {
    let strict = std::env::var_os("CADRS_FREECAD_STRICT").is_some();
    let files = corpus();
    assert!(
        !files.is_empty(),
        "no corpus: run tools/freecad/make_corpus.sh"
    );
    let mut failed = Vec::new();
    let mut builds = 0;
    let (mut standing, mut total) = (0, 0);
    for p in &files {
        let bytes = std::fs::read(p).unwrap();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        match cadrs_freecad::import(&name, &bytes) {
            Ok(i) => {
                print!("{}", i.report.text());
                let s = i.report.count(|o| matches!(o, Outcome::Failed(_)));
                standing += s;
                total += i.report.rows.len();
                if i.report.matches() {
                    builds += 1;
                } else if strict {
                    failed.push(format!("{name}: the history does not build the design"));
                }
            }
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    println!(
        "{builds} of {} documents built exactly; {standing} of {total} objects stand in as FreeCAD's shape",
        files.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A plain pad: its sketch and extrude built, and FreeCAD's shape matched.
#[test]
fn pad_builds() {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/1.1.4/pd_pad.FCStd");
    let Ok(bytes) = std::fs::read(&p) else {
        eprintln!("no corpus; skipped");
        return;
    };
    let i = cadrs_freecad::import("pd_pad.FCStd", &bytes).unwrap();
    println!("{}", i.report.text());
    assert!(i.report.matches(), "{}", i.report.text());
}
