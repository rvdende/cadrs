//! Rebuilds a feature list dumped by the importer (`CADRS_ONSHAPE_DUMP=<file>`), one more
//! feature at a time, printing how long each step takes: finds the feature a hanging rebuild
//! is stuck on.
//!
//! `cargo run -p cadrs_onshape --example rebuild_dump -- <file.ron> [first step]`

use cadrs_core::document::Feature;

fn main() {
    // As the importer rebuilds: by Onshape's rules.
    cadrs_kernel::native::tol::use_rules(cadrs_kernel::native::tol::KernelRules::Onshape);
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("a dumped feature list");
    let first: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let text = std::fs::read_to_string(&path).expect("readable");
    let features: Vec<Feature> = ron::from_str(&text).expect("a feature list");
    // `CADRS_DUMP_FEATURE=<step>`: that feature as cadrs has it, and nothing rebuilt.
    if let Some(n) = std::env::var("CADRS_DUMP_FEATURE")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
    {
        eprintln!("{:#?}", features[n - 1]);
        return;
    }
    for n in first..=features.len() {
        let f = &features[n - 1];
        eprint!("{n:3} {:<24} ", f.name);
        let started = std::time::Instant::now();
        let b = cadrs_core::rebuild::build(&features[..n]);
        let err = b
            .errors
            .iter()
            .find(|(id, _)| *id == f.id)
            .map(|(_, e)| e.as_str())
            .unwrap_or("");
        let warning = b
            .warnings
            .iter()
            .find(|(id, _)| *id == f.id)
            .map(|(_, e)| format!("(warning: {e})"))
            .unwrap_or_default();
        eprintln!(
            "{:8.3} s  {} parts  {err}{warning}",
            started.elapsed().as_secs_f64(),
            b.parts.len()
        );
        if std::env::var_os("CADRS_DUMP_PARTS").is_some() {
            for p in &b.parts {
                eprintln!(
                    "      part {:.1} mm³ {:.1} mm² {} faces {:?}",
                    p.mass.as_ref().map_or(0.0, |m| m.volume),
                    p.mass.as_ref().map_or(0.0, |m| m.surface_area),
                    p.solid.faces.len(),
                    p.solid.bounds()
                );
            }
        }
        // `CADRS_DUMP_FACES=<x|y|z>=<mm>`: the flat faces in that plane, each with its name
        // and its loops' boxes.
        if let Some((axis, at)) = std::env::var("CADRS_DUMP_FACES").ok().and_then(|v| {
            let (a, b) = v.split_once('=')?;
            Some(("xyz".find(a)?, b.parse::<f64>().ok()?))
        }) {
            for p in &b.parts {
                for face in &p.solid.faces {
                    let Some(pl) = face.plane else { continue };
                    let n = pl.normal();
                    if n[axis].abs() < 0.999 || (pl.origin[axis] - at).abs() > 1e-6 {
                        continue;
                    }
                    eprintln!(
                        "      face {:?} split {}",
                        face.name.origin, face.name.split
                    );
                    for l in &face.loops {
                        let lo = (0..3).map(|k| l.iter().map(|q| q[k]).fold(f64::MAX, f64::min));
                        let hi = (0..3).map(|k| l.iter().map(|q| q[k]).fold(f64::MIN, f64::max));
                        eprintln!(
                            "         loop of {} {:.1?} {:.1?}",
                            l.len(),
                            lo.collect::<Vec<_>>(),
                            hi.collect::<Vec<_>>()
                        );
                    }
                }
            }
        }
        // `CADRS_DUMP_FACES=all`: every face's name and box (flat or not).
        if std::env::var("CADRS_DUMP_FACES").is_ok_and(|v| v == "all") {
            for (i, p) in b.parts.iter().enumerate() {
                for face in &p.solid.faces {
                    let pts = || face.loops.iter().flatten();
                    let lo = (0..3).map(|k| pts().map(|q| q[k]).fold(f64::MAX, f64::min));
                    let hi = (0..3).map(|k| pts().map(|q| q[k]).fold(f64::MIN, f64::max));
                    eprintln!(
                        "      part {i} face {:?} split {} {} {:.1?} {:.1?}",
                        face.name.origin,
                        face.name.split,
                        if face.plane.is_some() {
                            "flat"
                        } else {
                            "curved"
                        },
                        lo.collect::<Vec<_>>(),
                        hi.collect::<Vec<_>>()
                    );
                }
            }
        }
        // A mate connector's frame (origin, X, Z), with the parts.
        if std::env::var_os("CADRS_DUMP_PARTS").is_some()
            && let Some(c) = b.connectors.get(&f.id)
        {
            eprintln!(
                "      frame at {:?} x {:?} z {:?}",
                c.origin,
                c.u,
                c.normal()
            );
        }
        if let Some(c) = b.contacts.get(&f.id) {
            eprintln!("      contacts {c:?}");
        }
    }
}
