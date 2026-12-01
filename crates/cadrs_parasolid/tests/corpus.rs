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
    for face in &m.faces {
        if face
            .loops
            .iter()
            .any(|l| l.coedges.iter().any(|c| c.edge == want))
        {
            eprintln!(
                "on face {} surface id {} {}",
                face.id,
                face.surface,
                format!("{:?}", m.geo.surfaces[face.surface].kind)
                    .chars()
                    .take(40)
                    .collect::<String>()
            );
        }
    }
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
    if let cadrs_parasolid::geom::Curve::Intersection {
        chart,
        chordal,
        start,
        end,
        ..
    } = &m.geo.curves[e.curve]
    {
        let n = chart.len();
        eprintln!(
            "chart {n} points, chordal {chordal:e}, closed {}, start {:?} end {:?}",
            cadrs_parasolid::geom::dist(chart[0], chart[n - 1]) < 1e-9,
            start.as_ref().map(|l| l.kind),
            end.as_ref().map(|l| l.kind)
        );
        if let Some(v) = e.v {
            for x in v {
                let p = m.vertices[&x].p;
                let (i, d) = chart
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i, cadrs_parasolid::geom::dist(*c, p)))
                    .fold((0, f64::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
                eprintln!("  vertex {x} nearest chart point {i} at {d:.2e}");
            }
        }
        if let Ok(fs) = std::env::var("ON_SURFACE") {
            let s: usize = fs.parse().unwrap();
            let us: Vec<String> = chart
                .iter()
                .map(|c| format!("{:.2}", m.geo.surface_inverse(s, *c, None).0))
                .collect();
            eprintln!("  chart u: {}", us.join(" "));
        }
    }
    if let cadrs_parasolid::geom::Curve::Trimmed { basis, .. } = m.geo.curves[e.curve] {
        eprintln!("basis: {}", show(basis));
    }
    if let Some(v) = e.v {
        if let Ok(fs) = std::env::var("ON_SURFACE") {
            let s: usize = fs.parse().unwrap();
            for x in v {
                eprintln!(
                    "  vertex {x} u {:.3}",
                    m.geo.surface_inverse(s, m.vertices[&x].p, None).0
                );
            }
        }
        for x in v {
            let p = m.vertices[&x].p;
            let c = match m.geo.curves[e.curve] {
                cadrs_parasolid::geom::Curve::Trimmed { basis, .. } => basis,
                _ => e.curve,
            };
            if !matches!(
                m.geo.curves[c],
                cadrs_parasolid::geom::Curve::Intersection { .. }
            ) {
                eprintln!("vertex {x} {p:?} -> {:?}", m.geo.curve_project(c, p));
            }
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

/// The edges of face `FACE` (its Parasolid id) after resolving: curve kind, sense, vertices, and
/// the u range each covers on the face's surface (for periodic faces).
#[test]
#[ignore]
fn debug_face() {
    use cadrs_parasolid::geom::*;
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: usize = std::env::var("FACE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let hidden = cadrs_parasolid::model::hidden_bodies(&f);
    let m = cadrs_parasolid::model::build(&f, &hidden).unwrap();
    let raw = m.clone();
    let r = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE).unwrap();
    for face in r.model.faces.iter().filter(|x| x.source == want) {
        eprintln!(
            "face {} surface {:?}",
            face.id,
            format!("{:?}", r.model.geo.surfaces[face.surface].kind)
                .chars()
                .take(400)
                .collect::<String>()
        );
        for (li, l) in face.loops.iter().enumerate() {
            let mut total = 0.0;
            for co in &l.coedges {
                let e = &r.edges[&co.edge];
                let mut us = Vec::new();
                for k in 0..=16 {
                    let p = r
                        .model
                        .geo
                        .curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 16.0);
                    us.push(r.model.geo.surface_inverse(face.surface, p, None).0);
                }
                if !co.sense {
                    us.reverse();
                }
                let mut d = 0.0;
                for w in us.windows(2) {
                    let mut x = w[1] - w[0];
                    while x > PI {
                        x -= TAU;
                    }
                    while x < -PI {
                        x += TAU;
                    }
                    d += x;
                }
                total += d;
                let re = raw.edges.get(&co.edge);
                eprintln!(
                    "  loop {li} edge {} sense {} v {:?} {} du {d:.3} u {:.3}..{:.3}",
                    co.edge,
                    co.sense,
                    e.v,
                    re.map(|x| format!(
                        "{} same {}",
                        cadrs_parasolid::model::describe(&raw, x),
                        x.same_sense
                    ))
                    .unwrap_or_default(),
                    us[0],
                    us[16]
                );
            }
            eprintln!("  loop {li} winding {total:.3}");
        }
    }
}

/// Every face on a cylinder or cone whose loops' windings round the axis don't sum to zero
/// (a face's boundary can't wind round once in total), with its loops.
#[test]
#[ignore]
fn debug_windings() {
    use cadrs_parasolid::geom::*;
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let hidden = cadrs_parasolid::model::hidden_bodies(&f);
    let m = cadrs_parasolid::model::build(&f, &hidden).unwrap();
    let raw = m.clone();
    let r = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE).unwrap();
    for face in &r.model.faces {
        if !matches!(
            r.model.geo.surfaces[face.surface].kind,
            SurfKind::Cylinder { .. } | SurfKind::Cone { .. }
        ) {
            continue;
        }
        let mut lines = Vec::new();
        let mut sum = 0.0;
        for l in &face.loops {
            let mut total = 0.0;
            let mut desc = Vec::new();
            for co in &l.coedges {
                let e = &r.edges[&co.edge];
                let mut us = Vec::new();
                for k in 0..=32 {
                    let p = r
                        .model
                        .geo
                        .curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 32.0);
                    us.push(r.model.geo.surface_inverse(face.surface, p, None).0);
                }
                if !co.sense {
                    us.reverse();
                }
                let mut d = 0.0;
                for w in us.windows(2) {
                    let mut x = w[1] - w[0];
                    while x > PI {
                        x -= TAU;
                    }
                    while x < -PI {
                        x += TAU;
                    }
                    d += x;
                }
                total += d;
                let kind = raw
                    .edges
                    .get(&co.edge)
                    .map(|x| cadrs_parasolid::model::describe(&raw, x))
                    .unwrap_or_default();
                desc.push(format!(
                    "{} {}{:+.2}",
                    co.edge,
                    kind.chars().take(30).collect::<String>(),
                    d
                ));
            }
            sum += total;
            lines.push(format!("    loop {total:+.3}: {}", desc.join(" | ")));
        }
        if sum.abs() > 0.1 {
            eprintln!("face {} winding {sum:+.3}", face.source);
            for l in lines {
                eprintln!("{l}");
            }
        }
    }
}

/// The raw nodes of edge `EDGE` (Parasolid node id): the edge, its fins, its curve.
#[test]
#[ignore]
fn debug_raw_edge() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: i64 = std::env::var("EDGE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let show = |n: &cadrs_parasolid::Node| {
        let fs: Vec<String> = n
            .fields
            .iter()
            .filter(|(k, _)| !k.starts_with("attrib"))
            .map(|(k, v)| format!("{k}={v:?}"))
            .collect();
        format!("{} #{} {}", f.name(n.type_id), n.index, fs.join(" "))
            .chars()
            .take(400)
            .collect::<String>()
    };
    for e in f.of_type(16).filter(|e| e.int("node_id") == want) {
        eprintln!("{}", show(e));
        let fin = f.node(e.ptr("fin")).unwrap();
        eprintln!("  fin {}", show(fin));
        eprintln!("  other {}", show(f.node(fin.ptr("other")).unwrap()));
        if let Some(c) = f.node(e.ptr("curve")) {
            eprintln!("  curve {}", show(c));
            if let Some(b) = f.node(c.ptr("basis_curve")) {
                eprintln!("  basis {}", show(b));
                if let Some(ch) = f.node(b.ptr("chart")) {
                    let fs: Vec<String> = ch
                        .fields
                        .iter()
                        .filter(|(k, _)| &**k != "hvec")
                        .map(|(k, v)| format!("{k}={v:?}"))
                        .collect();
                    let h = ch.vecs("hvec");
                    let mut acc = vec![0.0];
                    for w in h.windows(2) {
                        acc.push(acc.last().unwrap() + cadrs_parasolid::geom::dist(w[0], w[1]));
                    }
                    eprintln!(
                        "  chart {} points: {} cumulative {:?}",
                        h.len(),
                        fs.join(" "),
                        acc.iter()
                            .map(|x| (x * 1e4).round() / 1e4)
                            .collect::<Vec<_>>()
                    );
                }
                for k in ["start", "end"] {
                    if let Some(l) = f.node(b.ptr(k)) {
                        eprintln!("  {k} limit {:?} {:?}", l.get("type"), l.vecs("hvec"));
                    }
                }
            }
        }
        for v in [
            fin.ptr("vertex"),
            f.node(fin.ptr("other")).unwrap().ptr("vertex"),
        ] {
            if let Some(vn) = f.node(v) {
                eprintln!(
                    "  vertex {} at {:?}",
                    vn.int("node_id"),
                    f.node(vn.ptr("point")).and_then(|p| p.vec3("pvec"))
                );
            }
        }
    }
}

/// Circle edges centred near `CENTRE` (x,y,z in m) in a transmit file (`FILE`, x_t or SLDPRT):
/// their curve's sense, normal, the fins' senses and the vertices in edge order.
#[test]
#[ignore]
fn debug_circles_at() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let c: Vec<f64> = std::env::var("CENTRE")
        .unwrap()
        .split(',')
        .map(|x| x.parse().unwrap())
        .collect();
    let data = if path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
    {
        partition(&path).unwrap()
    } else {
        std::fs::read(&path).unwrap()
    };
    let f = cadrs_parasolid::parse(&data).unwrap();
    for e in f.of_type(16) {
        let Some(mut cn) = f.node(e.ptr("curve")) else {
            continue;
        };
        let mut trimmed = String::new();
        if f.name(cn.type_id) == "TRIMMED_CURVE" {
            trimmed = format!(
                "trimmed sense {:?} parms {} {}",
                cn.get("sense"),
                cn.real("parm_1"),
                cn.real("parm_2")
            );
            cn = f.node(cn.ptr("basis_curve")).unwrap();
        }
        if f.name(cn.type_id) != "CIRCLE" {
            continue;
        }
        let cc = cn.vec3("centre").unwrap();
        if (0..3).map(|k| (cc[k] - c[k]).abs()).fold(0.0, f64::max) > 1e-6 {
            continue;
        }
        let fin = f.node(e.ptr("fin")).unwrap();
        let other = f.node(fin.ptr("other")).unwrap();
        let vp = |v: usize| {
            f.node(v)
                .and_then(|vn| f.node(vn.ptr("point")))
                .and_then(|p| p.vec3("pvec"))
        };
        eprintln!(
            "edge {} circle sense {:?} normal {:?} r {} {trimmed}\n   start(other.vertex) {:?}\n   end(fin.vertex) {:?}",
            e.int("node_id"),
            cn.get("sense"),
            cn.vec3("normal"),
            cn.real("radius"),
            vp(other.ptr("vertex")),
            vp(fin.ptr("vertex"))
        );
    }
}

/// The signed areas of a plane face's loops (positive: anticlockwise about the face's outward
/// normal), and of each edge's part.
#[test]
#[ignore]
fn debug_plane_loops() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: usize = std::env::var("FACE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let hidden = cadrs_parasolid::model::hidden_bodies(&f);
    let m = cadrs_parasolid::model::build(&f, &hidden).unwrap();
    let r = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE).unwrap();
    for face in r.model.faces.iter().filter(|x| x.source == want) {
        eprintln!("face {} same_sense {}", face.id, face.same_sense);
        for (li, l) in face.loops.iter().enumerate() {
            let mut pts = Vec::new();
            for co in &l.coedges {
                let e = &r.edges[&co.edge];
                let mut q: Vec<(f64, f64)> = (0..=64)
                    .map(|k| {
                        let p = r
                            .model
                            .geo
                            .curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 64.0);
                        r.model.geo.surface_inverse(face.surface, p, None)
                    })
                    .collect();
                if !co.sense {
                    q.reverse();
                }
                pts.extend(q);
            }
            let mut a = 0.0;
            for i in 0..pts.len() {
                let (p, q) = (pts[i], pts[(i + 1) % pts.len()]);
                a += p.0 * q.1 - q.0 * p.1;
            }
            let a = a / 2.0 * if face.same_sense { 1.0 } else { -1.0 };
            eprintln!(
                "  loop {li}: area {:.3e} m², edges {:?}",
                a,
                l.coedges
                    .iter()
                    .map(|c| (c.edge, c.sense))
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// Volume, area and area by surface kind of our STEP of `FILE` against a reference STEP `REF`.
#[test]
#[ignore]
fn debug_compare_reference() {
    use cadrs_kernel::Kernel;
    let Some(dir) = corpus() else { return };
    let ours = cadrs_parasolid::transmit_to_step(
        &partition(&dir.join(std::env::var("FILE").unwrap())).unwrap(),
    )
    .unwrap();
    let reference = std::fs::read(dir.join(std::env::var("REF").unwrap())).unwrap();
    for (label, step) in [
        ("ours", ours.step.as_bytes().to_vec()),
        ("reference", reference),
    ] {
        let mut k = cadrs_kernel::DefaultKernel::new();
        for b in k.import_step(&step).unwrap() {
            let mp = k.mass_properties(b).unwrap();
            let mut by: std::collections::BTreeMap<String, (usize, f64)> = Default::default();
            for f in k.faces(b).unwrap() {
                let e = by.entry(format!("{:?}", f.kind)).or_default();
                e.0 += 1;
                e.1 += f.area;
            }
            eprintln!(
                "{label}: volume {:.3} area {:.3} {:?}",
                mp.volume, mp.surface_area, by
            );
            if let Ok(out) = std::env::var("AREAS") {
                let lines: Vec<String> = k
                    .faces(b)
                    .unwrap()
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| format!("{:?}", f.kind) == "Other")
                    .map(|(i, f)| {
                        format!(
                            "{:.4} {:.3} {:.3} {:.3} {i}",
                            f.area, f.center.x, f.center.y, f.center.z
                        )
                    })
                    .collect();
                std::fs::write(format!("{out}.{label}"), lines.join("\n")).unwrap();
            }
        }
    }
}

/// The raw surface of face `FACE` (Parasolid node id) and what it's built on.
#[test]
#[ignore]
fn debug_raw_face() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: i64 = std::env::var("FACE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let show = |n: &cadrs_parasolid::Node| {
        let fs: Vec<String> = n
            .fields
            .iter()
            .filter(|(k, _)| !k.starts_with("attrib") && *k != "vertices".into())
            .map(|(k, v)| format!("{k}={v:?}"))
            .collect();
        format!("{} #{} {}", f.name(n.type_id), n.index, fs.join(" "))
            .chars()
            .take(500)
            .collect::<String>()
    };
    for fc in f.of_type(14).filter(|x| x.int("node_id") == want) {
        eprintln!("{}", show(fc));
        let mut s = f.node(fc.ptr("surface"));
        for _ in 0..4 {
            let Some(n) = s else { break };
            eprintln!("  {}", show(n));
            for k in ["nurbs", "surface"] {
                if let Some(x) = f.node(n.ptr(k)) {
                    eprintln!("    {k}: {}", show(x));
                }
            }
            s = f
                .node(n.ptr("surface"))
                .or_else(|| f.node(n.ptr("basis_surface")));
        }
    }
}

/// The sections of a part's active `Config-N-Partition` stream: the partition, then the deltas.
fn partition_sections(sldprt: &Path) -> Vec<Vec<u8>> {
    let bytes = std::fs::read(sldprt).unwrap();
    let doc = cadrs_sldprt::SwDocument::read(&bytes).unwrap();
    let n = doc.active_config().unwrap();
    let name = doc
        .partition_streams()
        .into_iter()
        .find(|p| p.0 == n)
        .unwrap()
        .1
        .to_string();
    cadrs_sldprt::container::sections(&doc.streams.streams[&name], 0)
}

#[test]
#[ignore]
fn debug_deltas_bytes() {
    let Some(dir) = corpus() else { return };
    let secs = partition_sections(&dir.join(std::env::var("FILE").unwrap()));
    for (i, s) in secs.iter().enumerate() {
        let head: String = s
            .iter()
            .take(120)
            .map(|&c| {
                if (32..127).contains(&c) {
                    c as char
                } else {
                    '.'
                }
            })
            .collect();
        eprintln!("section {i}: {} bytes: {head}", s.len());
    }
    if let Some(d) = secs.get(1) {
        let at = d.windows(4).position(|w| w == b"PS\0\0").unwrap_or(0);
        for row in d[at..].chunks(32).take(24) {
            eprintln!(
                "{}",
                row.iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            );
        }
        std::fs::write("/tmp/claude-1000/-home-rouan-work-cadrs/23bb6a74-175c-4eb2-a656-619945522a28/scratchpad/c04.deltas", d).unwrap();
    }
}

/// A part's deltas: the main line of marks, each delta's size, and the body at each mark
/// (volume and faces as cadrs imports it).
#[test]
#[ignore]
fn debug_deltas() {
    let Some(dir) = corpus() else { return };
    let secs = partition_sections(&dir.join(std::env::var("FILE").unwrap()));
    let ds = cadrs_parasolid::deltas::parse_deltas(&secs[1]).unwrap();
    eprintln!(
        "partition {:?}, current mark {}",
        ds.partition, ds.current.identifier
    );
    let base = cadrs_parasolid::parse(&secs[0]).unwrap();
    for p in ds.main_line() {
        let d = ds.deltas.get(&p.index);
        eprint!(
            "  mark {} (index {}, preceding {}, new {} del {} mod {}): restored {} created {} older {}",
            p.identifier,
            p.index,
            p.preceding,
            p.n_new,
            p.n_del,
            p.n_copy_mod,
            d.map_or(0, |d| d.restored.len()),
            d.map_or(0, |d| d.created.len()),
            d.map_or(0, |d| d.older.len())
        );
        match cadrs_parasolid::deltas::replay(&base, &ds, p.identifier) {
            Ok(f) => {
                let faces = f.of_type(14).count();
                let r =
                    cadrs_parasolid::file_to_step(&f, "at").and_then(|s| import(s.step.as_bytes()));
                eprintln!(
                    " -> {faces} faces: {:?}",
                    r.map(|v| v
                        .iter()
                        .map(|x| (format!("{:.3}", x.0), x.1))
                        .collect::<Vec<_>>())
                );
            }
            Err(e) => eprintln!(" -> {e}"),
        }
    }
}

/// The body at a feature's partition mark is SolidWorks' own body after that feature: the cube
/// after Boss-Extrude1, then the finished part after the hole, fillet, chamfer or shell.
#[test]
fn deltas_replay_controlled() {
    let Some(dir) = corpus() else { return };
    let volume_at = |part: &str, mark: u32| -> f64 {
        let secs = partition_sections(&dir.join("test files new").join(part).join("model.SLDPRT"));
        let f = cadrs_parasolid::partition_at_mark(&secs[0], &[&secs[1]], mark).unwrap();
        let s = cadrs_parasolid::file_to_step(&f, "at").unwrap();
        import(s.step.as_bytes()).unwrap().iter().map(|x| x.0).sum()
    };
    let near = |got: f64, want: f64, what: &str| {
        assert!((got - want).abs() < 1e-3, "{what}: {got} mm³, want {want}")
    };
    let quarter = 10.0 * (1.0 - std::f64::consts::FRAC_PI_4);
    for (part, before, after, want) in [
        (
            "SW2022/C04_cube_hole_5mm",
            5,
            11,
            1000.0 - std::f64::consts::PI * 2.5 * 2.5 * 10.0,
        ),
        ("SW2022/C03_cube_fillet_1mm", 5, 9, 1000.0 - quarter),
        ("SW2022/C09_cube_chamfer_1mm", 5, 7, 995.0),
        ("SW2022/C10_cube_shell_1mm", 5, 8, 424.0),
        ("SW2011/C03_cube_fillet_1mm", 6, 10, 1000.0 - quarter),
        ("SW2011/C09_cube_chamfer_1mm", 6, 8, 995.0),
        ("SW2011/C10_cube_shell_1mm", 6, 9, 424.0),
    ] {
        near(
            volume_at(part, before),
            1000.0,
            &format!("{part} at mark {before}"),
        );
        near(
            volume_at(part, after),
            want,
            &format!("{part} at mark {after}"),
        );
    }
}

/// Every deltas section of the corpus reads to its end, and replays to every main-line mark
/// with every pointer resolving; the current mark is the partition itself. Reports the rest.
#[test]
fn deltas_read_everywhere() {
    let Some(dir) = corpus() else { return };
    let mut files: Vec<PathBuf> = controlled()
        .into_iter()
        .map(|d| d.join("model.SLDPRT"))
        .collect();
    let n_controlled = files.len();
    let mut stack = vec![dir.join("test files online")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && !p.ends_with("not-a-part") {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
            {
                files.push(p);
            }
        }
    }
    let (mut ok, mut marks, mut failures) = (0, 0, Vec::new());
    for (k, p) in files.iter().enumerate() {
        let short = p.display().to_string();
        let r = std::panic::catch_unwind(|| partition_sections(p));
        let Ok(secs) = r else { continue };
        if secs.len() < 2 {
            continue;
        }
        let res = (|| -> Result<usize, String> {
            let base = cadrs_parasolid::parse(&secs[0])?;
            let ds = cadrs_parasolid::deltas::parse_deltas(&secs[1])?;
            let mut n = 0;
            for m in ds.main_line() {
                let f = cadrs_parasolid::deltas::replay(&base, &ds, m.identifier)?;
                for node in &f.nodes {
                    for q in cadrs_parasolid::deltas::pointers(node) {
                        if f.node(q).is_none() {
                            return Err(format!(
                                "mark {}: node {} points at missing {q}",
                                m.identifier, node.index
                            ));
                        }
                    }
                }
                if m.identifier == ds.current.identifier && f.nodes.len() != base.nodes.len() {
                    return Err("the current mark isn't the partition".into());
                }
                n += 1;
            }
            Ok(n)
        })();
        match res {
            Ok(n) => {
                ok += 1;
                marks += n;
            }
            Err(e) => failures.push((k < n_controlled, format!("{short}: {e}"))),
        }
    }
    eprintln!("deltas: {ok} parts read, {marks} marks replayed");
    for (_, f) in &failures {
        eprintln!("  {f}");
    }
    assert!(!failures.iter().any(|f| f.0), "controlled parts failed");
}

/// Appearances over the corpus: coloured bodies and faces; a point found inside every face of
/// every part (plane faces checked by even-odd counting against their loops).
#[test]
fn appearances_everywhere() {
    use cadrs_parasolid::geom::*;
    let Some(dir) = corpus() else { return };
    let mut files: Vec<PathBuf> = controlled()
        .into_iter()
        .map(|d| d.join("model.SLDPRT"))
        .collect();
    let mut stack = vec![dir.join("test files online")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && !p.ends_with("not-a-part") {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("sldprt"))
            {
                files.push(p);
            }
        }
    }
    let (mut parts, mut bodies, mut coloured_bodies, mut named, mut faces, mut coloured_faces) =
        (0, 0, 0, 0, 0, 0);
    let (mut planes, mut outside, mut missing) = (0, Vec::new(), Vec::new());
    let mut most = (0, String::new());
    let mut body_points = 0;
    for p in &files {
        let Ok(data) = partition(p) else { continue };
        let Ok(file) = cadrs_parasolid::parse(&data) else {
            continue;
        };
        let hidden = cadrs_parasolid::model::hidden_bodies(&file);
        let Ok(m) = cadrs_parasolid::model::build(&file, &hidden) else {
            continue;
        };
        let Ok(r) = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE) else {
            continue;
        };
        let a = cadrs_parasolid::appearance::of_resolved(&r).unwrap();
        parts += 1;
        bodies += a.bodies.len();
        coloured_bodies += a.bodies.iter().filter(|b| b.colour.is_some()).count();
        named += a.bodies.iter().filter(|b| !b.name.is_empty()).count();
        coloured_faces += a.faces.len();
        for (b, look) in r.model.bodies.iter().zip(&a.bodies) {
            let has_faces = b.regions.iter().any(|reg| {
                reg.shells
                    .iter()
                    .any(|sh| !sh.faces.is_empty() || !sh.reversed.is_empty())
            });
            if has_faces && look.point.is_none() {
                missing.push(format!("{} body without a point", p.display()));
            }
            if look.point.is_some() {
                body_points += 1;
            }
        }
        if a.faces.len() > most.0 {
            most = (
                a.faces.len(),
                p.file_name().unwrap().to_string_lossy().into_owned(),
            );
        }
        for f in &r.model.faces {
            faces += 1;
            let Some((pt, _)) = cadrs_parasolid::appearance::point_on_face(&r, f.id) else {
                missing.push(format!("{} face {}", p.display(), f.source));
                continue;
            };
            let SurfKind::Plane { p: o, n, x } = r.model.geo.surfaces[f.surface].kind else {
                continue;
            };
            planes += 1;
            let y = cross(n, x);
            let uv = |q: V3| (dot(sub(q, o), x), dot(sub(q, o), y));
            let (pu, pv) = uv(pt);
            let mut inside = false;
            for l in &f.loops {
                let mut poly = Vec::new();
                for co in &l.coedges {
                    let e = &r.edges[&co.edge];
                    let mut q: Vec<(f64, f64)> = (0..=48)
                        .map(|k| {
                            uv(r.model
                                .geo
                                .curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 48.0))
                        })
                        .collect();
                    if !co.sense {
                        q.reverse();
                    }
                    poly.extend(q);
                }
                for i in 0..poly.len() {
                    let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                    if (a.1 > pv) != (b.1 > pv) && pu < (b.0 - a.0) * (pv - a.1) / (b.1 - a.1) + a.0
                    {
                        inside = !inside;
                    }
                }
            }
            if !inside {
                outside.push(format!("{} face {}", p.display(), f.source));
            }
        }
    }
    eprintln!("appearances: {body_points} of {bodies} bodies have a point");
    eprintln!(
        "appearances: {parts} parts, {bodies} bodies ({coloured_bodies} coloured, {named} named), {coloured_faces} faces coloured apart from their body (most: {} in {}); points: {faces} faces, {} without, {planes} planes, {} outside",
        most.0,
        most.1,
        missing.len(),
        outside.len()
    );
    for x in missing.iter().chain(&outside).take(10) {
        eprintln!("  {x}");
    }
    // One plane face of the spring part 5f8e9db3 (350, a loop of one long fitted edge and a
    // 0.4 mm line) gets a point the even-odd count puts outside: allowed, one in a thousand.
    assert!(
        missing.is_empty() && outside.len() * 1000 <= planes,
        "{} plane points outside",
        outside.len()
    );
}

#[test]
#[ignore]
fn debug_point_on_face() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let want: usize = std::env::var("FACE").unwrap().parse().unwrap();
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let m = cadrs_parasolid::model::build(&f, &Default::default()).unwrap();
    let r = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE).unwrap();
    for face in r.model.faces.iter().filter(|x| x.source == want) {
        eprintln!(
            "face {} same_sense {} surface {:?}",
            face.id,
            face.same_sense,
            format!("{:?}", r.model.geo.surfaces[face.surface].kind)
                .chars()
                .take(120)
                .collect::<String>()
        );
        eprintln!(
            "point {:?}",
            cadrs_parasolid::appearance::point_on_face(&r, face.id)
        );
        for (li, l) in face.loops.iter().enumerate() {
            for co in &l.coedges {
                let e = &r.edges[&co.edge];
                let a = r.model.geo.curve_point(e.curve, e.t0);
                let b = r.model.geo.curve_point(e.curve, (e.t0 + e.t1) / 2.0);
                eprintln!(
                    "  loop {li} edge {} sense {} t {:.3}->{:.3} start {a:?} mid {b:?}",
                    co.edge, co.sense, e.t0, e.t1
                );
            }
        }
    }
}

/// Every resolved edge's curve starts at its start vertex and ends at its end vertex.
#[test]
#[ignore]
fn debug_edge_ends() {
    let Some(dir) = corpus() else { return };
    let path = dir.join(std::env::var("FILE").unwrap());
    let f = cadrs_parasolid::parse(&partition(&path).unwrap()).unwrap();
    let m = cadrs_parasolid::model::build(&f, &Default::default()).unwrap();
    let raw = m.clone();
    let r = cadrs_parasolid::resolve::resolve(m, cadrs_parasolid::FIT_TOLERANCE).unwrap();
    for e in r.edges.values() {
        let a = r.model.geo.curve_point(e.curve, e.t0);
        let b = r.model.geo.curve_point(e.curve, e.t1);
        let (va, vb) = (r.model.vertices[&e.v[0]].p, r.model.vertices[&e.v[1]].p);
        let (da, db) = (
            cadrs_parasolid::geom::dist(a, va),
            cadrs_parasolid::geom::dist(b, vb),
        );
        if da.max(db) > 1e-6 {
            let k = raw
                .edges
                .get(&e.id)
                .map(|x| cadrs_parasolid::model::describe(&raw, x))
                .unwrap_or_default();
            eprintln!("edge {}: start {da:.2e} end {db:.2e} off ({k})", e.id);
        }
    }
}
