//! cq2fs's CadQuery cases, as the FeatureScript it wrote for Onshape, run here and held to
//! what Onshape (Parasolid) answered for the same script.

use std::path::{Path, PathBuf};

use cadrs_featurescript::{Value, run};
use serde_json::Value as Json;

fn cases() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../cadrs_cq2fs/cases/cadevolve");
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("case.fs").exists() && p.join("parasolid.json").exists())
        .collect();
    out.sort_by_key(|p| {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        name.split('_')
            .next()
            .unwrap()
            .parse::<u32>()
            .unwrap_or(u32::MAX)
    });
    out
}

fn number(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

/// `Ok` where the run matches Onshape's answer; otherwise what differs.
fn check(dir: &Path) -> Result<(), String> {
    let want: Json =
        serde_json::from_str(&std::fs::read_to_string(dir.join("parasolid.json")).unwrap())
            .unwrap();
    // What Onshape refuses to build says nothing of what the shape should be.
    if want["status"].as_str() == Some("error") {
        return Ok(());
    }
    let source = std::fs::read_to_string(dir.join("case.fs")).unwrap();
    let out = run(&source).map_err(|e| format!("didn't run: {e}"))?;
    let Value::Map(cases, _) = &out.value else {
        return Err(format!("returned {}", out.value.kind()));
    };
    let got = cases.values().next().ok_or("returned no case")?;
    let status = got.get("status").map(Value::to_string).unwrap_or_default();
    let want_status = want["status"].as_str().unwrap_or("");
    if status != want_status {
        let err = got.get("err").map(Value::to_string).unwrap_or_default();
        return Err(format!("status {status} (Onshape: {want_status}) {err}"));
    }
    if status != "ok" {
        return Ok(());
    }
    let mut wrong = Vec::new();
    // The first step whose volume or count of solids differs: where to look.
    if let (Some(Value::Array(log, _)), Some(theirs)) = (got.get("log"), want["log"].as_array()) {
        for (mine, theirs) in log.iter().zip(theirs) {
            let (Some(m), t) = (mine.get("msg"), &theirs["msg"]) else {
                continue;
            };
            let (v, s) = (number(m.get("vol")), number(m.get("solids")));
            let differs = match (v, t["vol"].as_f64()) {
                // (Onshape's volumes along the way are at its default accuracy.)
                (Some(a), Some(b)) => (a - b).abs() > 1e-4 * b.abs().max(1.0),
                _ => false,
            } || s != t["solids"].as_f64();
            if differs {
                wrong.push(format!(
                    "first at step {} {}: vol {v:?} solids {s:?} (Onshape: {} {})",
                    theirs["id"], theirs["op"], t["vol"], t["solids"]
                ));
                break;
            }
        }
    }
    let first = wrong.len();
    for (key, rel) in [("vol", 1e-6), ("area", 1e-6)] {
        let (Some(a), Some(b)) = (number(got.get(key)), want[key].as_f64()) else {
            wrong.push(format!("{key} missing"));
            continue;
        };
        if (a - b).abs() > rel * b.abs().max(1.0) {
            wrong.push(format!("{key} {a:.6} (Onshape: {b:.6})"));
        }
    }
    for key in ["solids", "faces", "edges", "vertices"] {
        let (a, b) = (number(got.get(key)), want[key].as_f64());
        if a != b {
            wrong.push(format!("{key} {a:?} (Onshape: {b:?})"));
        }
    }
    if let (Some(Value::Array(a, _)), Some(b)) = (got.get("bbox"), want["bbox"].as_array()) {
        let size = b
            .iter()
            .filter_map(Json::as_f64)
            .fold(1.0, |m: f64, x| m.max(x.abs()));
        for (x, y) in a.iter().zip(b) {
            let (Value::Num(x), Some(y)) = (x, y.as_f64()) else {
                continue;
            };
            if (x - y).abs() > 1e-6 * size {
                wrong.push(format!("bbox {a:?} (Onshape: {b:?})"));
                break;
            }
        }
    }
    if wrong.len() == first {
        Ok(())
    } else {
        Err(wrong.join("; "))
    }
}

/// The cases that don't match, by name: `tests/cadevolve_failing.txt` and
/// `tests/cadevolve_adjudicated.txt`.
fn known_failures() -> Vec<String> {
    let read = |name: &str| {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join(name),
        )
        .unwrap_or_default()
    };
    // Those not right yet, and those where cadrs is the exact side and stays as it is.
    (read("cadevolve_failing.txt") + &read("cadevolve_adjudicated.txt"))
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .filter(|l| !l.starts_with('#'))
        .collect()
}

fn number_of(dir: &Path) -> u32 {
    let name = dir.file_name().unwrap().to_string_lossy().into_owned();
    name.split('_').next().unwrap().parse().unwrap_or(u32::MAX)
}

/// The first, plain cases: a part or two each, quick enough for every run.
#[test]
fn the_plain_cadquery_cases_match_onshape() {
    run_cases(|n| n < 50);
}

/// Every case matches Onshape but those listed as failing, and each of those still fails
/// (`CADEVOLVE_WHY=1` prints why; `CADEVOLVE_ONLY=<number>` runs one).
#[test]
#[ignore = "slow"]
fn the_cadquery_cases_match_onshape() {
    run_cases(|_| true);
}

fn run_cases(wanted: impl Fn(u32) -> bool) {
    let known = known_failures();
    let only = std::env::var("CADEVOLVE_ONLY").ok();
    let why = std::env::var("CADEVOLVE_WHY").is_ok();
    let all: Vec<PathBuf> = cases()
        .into_iter()
        .filter(|p| wanted(number_of(p)))
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            only.as_ref()
                .is_none_or(|o| name.split('_').next() == Some(o.as_str()))
        })
        .collect();
    assert!(!all.is_empty(), "no cases found");
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(all.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads {
            // The interpreter recurses with the script: a deep stack for the runtime's nesting.
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn_scoped(s, || {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(dir) = all.get(i) else { break };
                        let r = std::panic::catch_unwind(|| check(dir))
                            .unwrap_or_else(|_| Err("panicked".into()));
                        results.lock().unwrap().push((i, r));
                    }
                })
                .unwrap();
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    let (mut broke, mut fixed, mut passed) = (Vec::new(), Vec::new(), 0);
    for (i, r) in &results {
        let name = all[*i].file_name().unwrap().to_string_lossy().into_owned();
        let listed = known.contains(&name);
        match r {
            Ok(()) => {
                passed += 1;
                if listed {
                    fixed.push(name);
                }
            }
            Err(e) => {
                if why || !listed {
                    println!("{name}: {e}");
                }
                if !listed {
                    broke.push(name);
                }
            }
        }
    }
    println!("{passed} of {} match Onshape", results.len());
    if only.is_none() {
        assert!(broke.is_empty(), "no longer match: {broke:?}");
        assert!(
            fixed.is_empty(),
            "match now, take them off the list: {fixed:?}"
        );
    }
}
