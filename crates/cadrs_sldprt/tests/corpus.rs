//! Reads the SolidWorks test corpus of *SLDPRT format research* (blussyya), when it is on this
//! machine: `CADRS_SLDPRT_CORPUS`, else `~/work/ext/sldprt-research-dump`. Without it the tests
//! pass without checking anything (the parts are not ours to commit).

use std::path::PathBuf;

pub fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("CADRS_SLDPRT_CORPUS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("work/ext/sldprt-research-dump"))
        })?;
    dir.is_dir().then_some(dir)
}

/// The controlled parts (built for the research, with SolidWorks' own exports beside them).
pub fn controlled() -> Vec<PathBuf> {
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

#[test]
fn every_controlled_part_has_a_partition() {
    let parts = controlled();
    for p in &parts {
        let bytes = std::fs::read(p).unwrap();
        let doc = cadrs_sldprt::SwDocument::read(&bytes)
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let part = doc
            .active_partition()
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let head = String::from_utf8_lossy(&part.data[..part.data.len().min(80)]).into_owned();
        assert!(head.contains("TRANSMIT FILE"), "{}: {head:?}", p.display());
    }
    eprintln!("{} controlled parts read", parts.len());
}

/// The public parts (third-party, local only): how many read to a partition. Reports, doesn't
/// fail, so a stranger file can't break the build.
#[test]
fn online_parts_report() {
    let Some(dir) = corpus() else { return };
    let mut files = Vec::new();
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
    let (mut ok, mut failed) = (0, Vec::new());
    for p in &files {
        let r = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| {
            let doc = cadrs_sldprt::SwDocument::read(&b)?;
            doc.active_partition().map(|_| ())
        });
        match r {
            Ok(()) => ok += 1,
            Err(e) => failed.push(format!("{}: {e}", p.display())),
        }
    }
    eprintln!("online: {ok} of {} read to a partition", files.len());
    for f in &failed {
        eprintln!("  {f}");
    }
}
