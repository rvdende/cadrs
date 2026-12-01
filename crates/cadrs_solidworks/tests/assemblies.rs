//! SolidWorks assemblies with mates, when the sample assemblies are on this machine
//! (`CADRS_SW_ASSEMBLIES`, else `~/work/ext/sw-assemblies`; third-party files, never committed:
//! without them the test passes without checking anything).
//!
//! Each assembly imports with its mates, and solving them keeps every instance where
//! SolidWorks placed it.

use std::path::{Path, PathBuf};

use cadrs_core::assembly::connector::{ConnectorFrame, MateConnector};
use cadrs_core::assembly::solver::{self, SolveOptions};
use cadrs_core::document::ElementKind;

fn samples() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("CADRS_SW_ASSEMBLIES")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("work/ext/sw-assemblies"))
        })
        .filter(|d| d.is_dir())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldasm"))
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn frame_of(c: &MateConnector) -> ConnectorFrame {
    c.local_frame(None)
}

fn import(path: &Path) -> cadrs_solidworks::Imported {
    let bytes = std::fs::read(path).unwrap();
    let dir = path.parent().unwrap().to_path_buf();
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let resolve = |n: &str| cadrs_solidworks::assembly::find_beside(&dir, n);
    cadrs_solidworks::assembly::import_assembly(&bytes, &name, &resolve, "test", 0)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

#[test]
fn assemblies_import_with_mates_that_hold() {
    let mut total = 0;
    for path in samples() {
        let imported = import(&path);
        let doc = &imported.doc;
        let asm = doc
            .elements
            .iter()
            .find_map(|e| match &e.kind {
                ElementKind::Assembly => Some(&e.assembly),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{}: no assembly tab", path.display()));
        let mates = asm.mates.iter().filter(|m| m.mate().is_some()).count();
        total += mates;
        eprintln!(
            "{}: {} instances, {} mates ({} fixed)",
            path.file_name().unwrap().to_string_lossy(),
            asm.instances.len(),
            mates,
            asm.instances.iter().filter(|i| i.fixed).count()
        );
        for m in &asm.mates {
            if let Some(x) = m.mate() {
                eprintln!("    {} → {:?} limits {:?}", m.name, x.mate_type, x.limits);
            }
        }
        // Every sample with its parts at hand has mates that move something.
        if asm.instances.len() > 1 {
            assert!(mates > 0, "{}: no mates replayed", path.display());
        }
        for n in &imported.report.notes {
            eprintln!("    note: {n}");
        }
        // Solving keeps every instance where it is.
        let s = solver::solve(asm, &frame_of, &SolveOptions::default());
        assert!(s.converged, "{}: residual {:e}", path.display(), s.residual);
        for (id, pose) in &s.poses {
            let before = asm.instance(*id).unwrap().pose;
            let moved = (0..3)
                .map(|k| (pose.translation[k] - before.translation[k]).abs())
                .fold(0.0, f64::max);
            let turned = (0..3)
                .flat_map(|i| (0..3).map(move |j| (i, j)))
                .map(|(i, j)| (pose.rotation[i][j] - before.rotation[i][j]).abs())
                .fold(0.0, f64::max);
            assert!(
                moved < 1e-3 && turned < 1e-6,
                "{}: an instance moved {moved} mm, turned {turned}",
                path.display()
            );
        }
        let broken = solver::unsatisfied(asm, &frame_of);
        assert!(
            broken.is_empty(),
            "{}: mates that don't hold: {broken:?}",
            path.display()
        );
    }
    eprintln!("{total} mates in all");
}
