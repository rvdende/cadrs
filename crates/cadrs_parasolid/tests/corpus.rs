//! Reads the SolidWorks test corpus of *SLDPRT format research* (blussyya) when it is on this
//! machine: `CADRS_SLDPRT_CORPUS`, else `~/work/ext/sldprt-research-dump`. Without it the tests
//! pass without checking anything (the parts are not ours to commit).

use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("CADRS_SLDPRT_CORPUS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("work/ext/sldprt-research-dump"))
        })?;
    dir.is_dir().then_some(dir)
}

/// The controlled models' folders (each with model.SLDPRT, model.x_t, model.x_b, model.step).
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
            if e.path().join("model.SLDPRT").is_file() {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn partition(sldprt: &Path) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(sldprt).map_err(|e| e.to_string())?;
    let doc = cadrs_sldprt::SwDocument::read(&bytes)?;
    let first = doc.active_partition()?.data;
    // The saved configuration's partition can hold no body: then another configuration's, else
    // the first section with faces in any stream (as solidworks-converters' readBody does).
    let has_faces =
        |d: &[u8]| cadrs_parasolid::parse(d).is_ok_and(|f| f.of_type(14).next().is_some());
    if has_faces(&first) {
        return Ok(first);
    }
    for (n, _) in doc.partition_streams() {
        if let Ok(p) = doc.partition(n)
            && has_faces(&p.data)
        {
            return Ok(p.data);
        }
    }
    for (name, data) in &doc.streams.streams {
        if name.ends_with("Partition") {
            continue;
        }
        for sec in cadrs_sldprt::container::embedded_sections(data) {
            if has_faces(&sec) {
                return Ok(sec);
            }
        }
    }
    Ok(first)
}

fn name(dir: &Path) -> String {
    let v = dir.parent().unwrap().file_name().unwrap().to_string_lossy();
    format!("{v}/{}", dir.file_name().unwrap().to_string_lossy())
}

#[test]
fn census() {
    let skip = [
        "ATTRIBUTE",
        "ATT_DEF_ID",
        "ATTRIB_DEF",
        "INT_VALUES",
        "REAL_VALUES",
        "CHAR_VALUES",
        "UNICODE_VALUES",
        "FIN",
        "LOOP",
        "POINT",
        "LIST",
        "POINTER_LIS_BLOCK",
        "KNOT_MULT",
        "KNOT_SET",
        "BSPLINE_VERTICES",
        "SHELL",
        "REGION",
        "VERTEX",
        "EDGE",
        "BODY",
    ];
    let mut failures = Vec::new();
    for dir in controlled() {
        for (kind, data) in [
            (
                "x_t",
                std::fs::read(dir.join("model.x_t")).map_err(|e| e.to_string()),
            ),
            (
                "x_b",
                std::fs::read(dir.join("model.x_b")).map_err(|e| e.to_string()),
            ),
            ("partition", partition(&dir.join("model.SLDPRT"))),
        ] {
            let r = data.and_then(|d| cadrs_parasolid::parse(&d));
            match r {
                Ok(f) => {
                    if kind == "partition" {
                        let c: Vec<String> = f
                            .census()
                            .into_iter()
                            .filter(|(k, _)| !skip.contains(&k.as_str()))
                            .map(|(k, v)| format!("{k}:{v}"))
                            .collect();
                        eprintln!("{}: {}", name(&dir), c.join(" "));
                    }
                }
                Err(e) => failures.push(format!("{} {kind}: {e}", name(&dir))),
            }
        }
    }
    for f in &failures {
        eprintln!("FAIL {f}");
    }
    assert!(failures.is_empty(), "{} failed", failures.len());
}

/// Imports STEP with cadrs's kernel: per solid (volume mm³, face count).
fn import(step: &[u8]) -> Result<Vec<(f64, usize)>, String> {
    use cadrs_kernel::Kernel;
    let mut k = cadrs_kernel::DefaultKernel::new();
    let bodies = k.import_step(step).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for b in bodies {
        let v = k.mass_properties(b).map(|m| m.volume).unwrap_or(0.0);
        let f = k.faces(b).map_err(|e| e.to_string())?.len();
        out.push((v, f));
    }
    Ok(out)
}

/// Every controlled model's x_t, x_b and SLDPRT partition, written as STEP and imported by the
/// kernel, has the volume of SolidWorks' own STEP export imported the same way.
#[test]
fn controlled_volumes_match_solidworks_step() {
    let mut failures = Vec::new();
    let mut table = vec![format!(
        "{:<40} {:>9} {:>9} {:>13}",
        "part", "parasolid", "imported", "SW STEP imp."
    )];
    let mut checked = 0;
    for dir in controlled() {
        let Ok(reference) = std::fs::read(dir.join("model.step")) else {
            continue;
        };
        let want = match import(&reference) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("{}: SolidWorks' STEP doesn't import: {e}", name(&dir));
                continue;
            }
        };
        let want_v: f64 = want.iter().map(|w| w.0).sum();
        for (kind, data) in [
            (
                "x_t",
                std::fs::read(dir.join("model.x_t")).map_err(|e| e.to_string()),
            ),
            (
                "x_b",
                std::fs::read(dir.join("model.x_b")).map_err(|e| e.to_string()),
            ),
            ("partition", partition(&dir.join("model.SLDPRT"))),
        ] {
            checked += 1;
            let r = data
                .and_then(|d| cadrs_parasolid::transmit_to_step(&d))
                .and_then(|s| {
                    // Tolerant edges (no exact 3D curve) put the volume within the model's own
                    // tolerance only; SolidWorks' STEP is from the exact body.
                    let bar = if s.notes.iter().any(|n| n.contains("tolerant")) {
                        1e-4
                    } else {
                        1e-6
                    };
                    import(s.step.as_bytes()).map(|g| (g, bar))
                });
            match r {
                Ok((got, bar)) => {
                    if kind == "partition" {
                        let pf = partition(&dir.join("model.SLDPRT"))
                            .ok()
                            .and_then(|d| cadrs_parasolid::parse(&d).ok())
                            .map(|f| f.of_type(14).count())
                            .unwrap_or(0);
                        let imported: usize = got.iter().map(|g| g.1).sum();
                        let sw: usize = want.iter().map(|g| g.1).sum();
                        table.push(format!("{:<40} {pf:>9} {imported:>9} {sw:>13}", name(&dir)));
                        if pf != imported {
                            failures.push(format!(
                                "{} partition: {pf} Parasolid faces, {imported} imported",
                                name(&dir)
                            ));
                        }
                    }
                    let v: f64 = got.iter().map(|g| g.0).sum();
                    let rel = (v - want_v).abs() / want_v.abs().max(1e-9);
                    if got.len() != want.len() || rel > bar {
                        failures.push(format!(
                            "{} {kind}: {} solids {v:.6} mm³ ({:?} faces), SolidWorks {} solids {want_v:.6} ({:?} faces)",
                            name(&dir),
                            got.len(),
                            got.iter().map(|g| g.1).collect::<Vec<_>>(),
                            want.len(),
                            want.iter().map(|g| g.1).collect::<Vec<_>>()
                        ));
                    }
                }
                Err(e) => failures.push(format!("{} {kind}: {e}", name(&dir))),
            }
        }
    }
    for t in &table {
        eprintln!("{t}");
    }
    for f in &failures {
        eprintln!("FAIL {f}");
    }
    eprintln!("{} failures in {checked} conversions", failures.len());
    assert!(
        failures.is_empty(),
        "{} of {checked} failed",
        failures.len()
    );
}

/// The public parts (third-party, on this machine only): how many convert and import, and why
/// the rest don't. Reports; doesn't fail.
#[test]
fn online_parts_report() {
    let Some(dir) = corpus() else { return };
    let mut files = Vec::new();
    let mut stack = vec![dir.join("test files online")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                if !p.ends_with("not-a-part") {
                    stack.push(p);
                }
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
            {
                files.push(p);
            }
        }
    }
    files.sort();
    let only = std::env::var("ONLY").ok();
    let limit: u64 = std::env::var("LIMIT_SECS")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(60);
    let (mut converted, mut imported) = (0, 0);
    let mut why: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    // Each part on a thread of its own, `WORKERS` (8) at a time, given up after `limit` seconds.
    let files: Vec<PathBuf> = files
        .into_iter()
        .filter(|p| {
            only.as_ref()
                .is_none_or(|o| p.to_string_lossy().contains(o.as_str()))
        })
        .collect();
    let total = files.len();
    let (tx, rx) = std::sync::mpsc::channel();
    let queue = std::sync::Arc::new(std::sync::Mutex::new(files));
    let workers: usize = std::env::var("WORKERS")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(8);
    for _ in 0..workers {
        let (tx, queue) = (tx.clone(), queue.clone());
        std::thread::spawn(move || {
            loop {
                let Some(p) = queue.lock().unwrap().pop() else {
                    break;
                };
                let (tx2, rx2) = std::sync::mpsc::channel();
                let p2 = p.clone();
                std::thread::spawn(move || {
                    let started = std::time::Instant::now();
                    let r = partition(&p2).and_then(|d| cadrs_parasolid::transmit_to_step(&d));
                    let conv = started.elapsed().as_secs_f64();
                    let imp = r.as_ref().ok().map(|s| import(s.step.as_bytes()));
                    let secs = (conv, started.elapsed().as_secs_f64() - conv);
                    let _ = tx2.send((r.map(|s| s.notes), imp, secs));
                });
                let got = rx2.recv_timeout(std::time::Duration::from_secs(limit)).ok();
                let _ = tx.send((p, got));
            }
        });
    }
    drop(tx);
    for (p, got) in rx.iter().take(total) {
        let short = p.file_name().unwrap().to_string_lossy().into_owned();
        let Some((r, imp, secs)) = got else {
            why.entry(format!("timeout ({limit} s)"))
                .or_default()
                .push(short);
            continue;
        };
        match (r, imp) {
            (Ok(notes), Some(Ok(b))) if !b.is_empty() => {
                converted += 1;
                imported += 1;
                if std::env::var_os("VERBOSE").is_some() {
                    eprintln!(
                        "ok {short} convert {:.2}s import {:.2}s {} bodies {notes:?}",
                        secs.0,
                        secs.1,
                        b.len()
                    );
                }
            }
            (Ok(_), Some(Ok(_))) => {
                converted += 1;
                why.entry("import: no solids".into())
                    .or_default()
                    .push(short)
            }
            (Ok(_), Some(Err(e))) => {
                converted += 1;
                let k: String = e.chars().filter(|c| !c.is_ascii_digit()).take(60).collect();
                why.entry(format!("import: {k}"))
                    .or_default()
                    .push(format!("{short}: {e}"))
            }
            (Ok(_), None) => unreachable!(),
            (Err(e), _) => {
                let k: String = e.chars().filter(|c| !c.is_ascii_digit()).take(60).collect();
                why.entry(k).or_default().push(format!("{short}: {e}"));
            }
        }
    }
    let files = vec![(); total];
    eprintln!(
        "online: {converted} of {} convert, {imported} import",
        files.len()
    );
    for (k, v) in &why {
        eprintln!("  {} × {k}", v.len());
        for x in v.iter().take(4) {
            eprintln!("      {x}");
        }
    }
}

#[test]
#[ignore]
fn debug_one() {
    let Some(dir) = corpus() else { return };
    let p = std::env::var("FILE").unwrap();
    let path = dir.join(p);
    let d = if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
    {
        partition(&path).unwrap()
    } else {
        std::fs::read(&path).unwrap()
    };
    let t = std::time::Instant::now();
    let s = cadrs_parasolid::transmit_to_step(&d).unwrap();
    eprintln!("{:.2}s {:?}", t.elapsed().as_secs_f64(), s.notes);
    let t = std::time::Instant::now();
    eprintln!("names {:?}", s.names);
    if let Ok(rm) = cadrs_kernel::native::step::read(s.step.as_bytes()) {
        for w in rm.warnings.iter().take(20) {
            eprintln!("warning: {w}");
        }
        for p in &rm.parts {
            let mut colours: Vec<_> = p.colors.iter().flatten().collect();
            let n = colours.len();
            colours.sort_by_key(|c| format!("{c:?}"));
            colours.dedup();
            eprintln!(
                "read part {:?}: {} faces coloured, colours {:?}",
                p.name,
                n,
                colours.iter().take(4).collect::<Vec<_>>()
            );
        }
    }
    {
        use cadrs_kernel::Kernel;
        let mut k = cadrs_kernel::DefaultKernel::new();
        for b in k.import_step(s.step.as_bytes()).unwrap() {
            eprintln!(
                "body: mass {:?} class {:?} solids {:?} box {:?}",
                k.mass_properties(b).map(|m| m.volume),
                k.body_class(b),
                k.solid_count(b),
                k.bounding_box(b)
            );
        }
    }
    let i = import(s.step.as_bytes());
    eprintln!("import {:.2}s {:?}", t.elapsed().as_secs_f64(), i);
    if let Ok(out) = std::env::var("OUT") {
        std::fs::write(out, &s.step).unwrap();
    }
}

#[test]
#[ignore]
fn debug_compare_c16() {
    let Some(dir) = corpus() else { return };
    let d = dir.join("test files new/SW2022/C16_loft_spline");
    let a = cadrs_parasolid::parse(&std::fs::read(d.join("model.x_t")).unwrap()).unwrap();
    let b = cadrs_parasolid::parse(&partition(&d.join("model.SLDPRT")).unwrap()).unwrap();
    let surfs = |f: &cadrs_parasolid::XtFile| -> Vec<Vec<f64>> {
        f.of_type(126)
            .map(|n| f.node(n.ptr("bspline_vertices")).unwrap().reals("vertices"))
            .collect()
    };
    let (sa, sb) = (surfs(&a), surfs(&b));
    for (x, y) in sa.iter().zip(&sb) {
        let m = x
            .iter()
            .zip(y)
            .map(|(p, q)| (p - q).abs())
            .fold(0.0, f64::max);
        eprintln!("surface: {} vs {} values, max diff {m:e}", x.len(), y.len());
    }
    let curves = |f: &cadrs_parasolid::XtFile| -> Vec<(String, usize)> {
        f.of_type(16)
            .map(|e| {
                let c = f
                    .node(e.ptr("curve"))
                    .map(|c| f.name(c.type_id).to_string())
                    .unwrap_or("-".into());
                (c, e.int("node_id") as usize)
            })
            .collect()
    };
    eprintln!("x_t edges {:?}", curves(&a));
    for e in a.of_type(16) {
        let fins: Vec<String> = [e.ptr("fin"), a.node(e.ptr("fin")).unwrap().ptr("other")]
            .iter()
            .map(|&f| {
                let fin = a.node(f).unwrap();
                let c = a
                    .node(fin.ptr("curve"))
                    .map(|c| a.name(c.type_id).to_string())
                    .unwrap_or("-".into());
                let face = a
                    .node(a.node(fin.ptr("loop")).unwrap().ptr("face"))
                    .unwrap();
                let s = a.node(face.ptr("surface")).unwrap();
                format!("{c} on {}", a.name(s.type_id))
            })
            .collect();
        eprintln!(
            "edge {} tol {:?}: {:?}",
            e.int("node_id"),
            e.get("tolerance"),
            fins
        );
    }
    eprintln!("partition edges {:?}", curves(&b));
}

#[test]
#[ignore]
fn debug_bodies() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    for b in f.of_type(12) {
        let mut regs = Vec::new();
        let mut r = b.ptr("region");
        while r != 0 {
            let rn = f.node(r).unwrap();
            regs.push(format!("{:?} shell {}", rn.get("type"), rn.ptr("shell")));
            r = rn.ptr("next");
        }
        eprintln!(
            "body {} type {:?} regions {regs:?}",
            b.index,
            b.get("body_type")
        );
    }
    eprintln!("hidden {:?}", cadrs_parasolid::model::hidden_bodies(&f));
    eprintln!("{:?}", f.census());
}

#[test]
#[ignore]
fn debug_edge() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: usize = std::env::var("EDGE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let m = cadrs_parasolid::model::build(&f, &Default::default()).unwrap();
    let e = &m.edges[&want];
    eprintln!(
        "edge {want}: v {:?} same {} tolerant {} tol {}",
        e.v, e.same_sense, e.tolerant, e.tolerance
    );
    let show = |c: usize| match &m.geo.curves[c] {
        cadrs_parasolid::geom::Curve::BSpline(b) => format!(
            "bspline deg {} n {} range {:?} closed {} periodic {} start {:?} end {:?}",
            b.degree,
            b.ctrl.len(),
            b.range(),
            b.closed,
            b.periodic,
            b.eval(b.range()[0]).0,
            b.eval(b.range()[1]).0
        ),
        other => format!("{other:?}").chars().take(300).collect(),
    };
    eprintln!("curve: {}", show(e.curve));
    if let cadrs_parasolid::geom::Curve::Trimmed { basis, .. } = m.geo.curves[e.curve] {
        eprintln!("basis: {}", show(basis));
    }
    if let Some(v) = e.v {
        for x in v {
            let p = m.vertices[&x].p;
            let c = match m.geo.curves[e.curve] {
                cadrs_parasolid::geom::Curve::Trimmed { basis, .. } => basis,
                _ => e.curve,
            };
            eprintln!("vertex {x} {p:?} -> {:?}", m.geo.curve_project(c, p));
        }
    }
}

/// Attribute definitions over the corpus: name, owner types, field kinds, how many and an example.
#[test]
#[ignore]
fn debug_attributes() {
    let Some(dir) = corpus() else { return };
    let mut files: Vec<PathBuf> = controlled()
        .into_iter()
        .map(|d| d.join("model.SLDPRT"))
        .collect();
    let mut stack = vec![dir.join("test files online")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
            {
                files.push(p);
            }
        }
    }
    let mut seen: std::collections::BTreeMap<String, (usize, String)> = Default::default();
    for p in files {
        let Ok(d) = partition(&p) else { continue };
        let Ok(f) = cadrs_parasolid::parse(&d) else {
            continue;
        };
        for a in f.of_type(81) {
            let def = f.node(a.ptr("definition"));
            let name = def
                .and_then(|d| f.node(d.ptr("identifier")))
                .and_then(|i| i.get("string").string())
                .unwrap_or_default();
            let owner = f
                .node(a.ptr("owner"))
                .map(|o| f.name(o.type_id).to_string())
                .unwrap_or_default();
            let vals: Vec<String> = a
                .ptrs("fields")
                .into_iter()
                .filter_map(|i| f.node(i))
                .map(|n| {
                    format!(
                        "{}={:?}",
                        f.name(n.type_id),
                        n.fields.iter().map(|x| &x.1).collect::<Vec<_>>()
                    )
                    .chars()
                    .take(80)
                    .collect()
                })
                .collect();
            let key = format!("{name} on {owner}");
            let e = seen.entry(key).or_insert((0, vals.join(" ")));
            e.0 += 1;
        }
    }
    for (k, (n, ex)) in seen {
        eprintln!("{n:>7} {k}: {ex}");
    }
}
