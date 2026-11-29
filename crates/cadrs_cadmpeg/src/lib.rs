//! Native CAD files turned into STEP by [cadmpeg](https://github.com/cadmpeg/cadmpeg), for Import.
//!
//! cadmpeg reads the files of other CAD programs (SolidWorks, Fusion, Inventor, CATIA, Creo, NX,
//! Solid Edge, Rhino, FreeCAD, …) into its neutral model and writes that as STEP. Import keeps
//! the STEP it wrote as the feature's file, so a rebuild reads it with cadrs's own STEP import
//! and doesn't need cadmpeg (nor change when cadmpeg does).
//!
//! cadmpeg is a program of its own, run for each file ([`to_step`]): not a library of the app,
//! whose builds it would double (it is about 3M lines), and a reader that crashes on a file
//! fails that Import, not the app. The release archives carry it beside cadrs; a checkout builds
//! it with `tools/cadmpeg/install.sh` (at the commit in `tools/cadmpeg/REV`). [`program`] says
//! where it is looked for. Without it, or in a page (which runs no programs), Import reads no
//! native files and offers none.
//!
//! The formats cadrs reads itself (STEP, IGES) stay with cadrs's readers; [`extensions`] lists
//! the others, as cadmpeg's `formats` names them.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The extensions cadrs reads without cadmpeg.
const OWN: &[&str] = &["step", "stp", "p21", "iges", "igs"];

/// The environment variable naming the cadmpeg executable; empty or `0` for none.
pub const ENV: &str = "CADRS_CADMPEG";

/// The cadmpeg executable Import runs: `$CADRS_CADMPEG`, else `cadmpeg` (`cadmpeg.exe`) beside
/// the running executable (an install, an unpacked release, `target/release/` of a checkout),
/// else in the folder above it (a test's `target/release/deps/`), else on `PATH`. None in a
/// page, and where there is none.
pub fn program() -> Option<&'static Path> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    PROGRAM.get_or_init(find).as_deref()
}

/// Whether Import has cadmpeg to read native files with.
pub fn available() -> bool {
    program().is_some()
}

#[cfg(target_arch = "wasm32")]
fn find() -> Option<PathBuf> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn find() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(ENV) {
        if p.is_empty() || p == "0" {
            return None;
        }
        let p = PathBuf::from(p);
        return cadrs_fs::is_file(&p).then_some(p);
    }
    let name = format!("cadmpeg{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().ok();
    let beside = exe.as_deref().and_then(Path::parent);
    let path = std::env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(beside.and_then(Path::parent))
        .map(Path::to_path_buf)
        .chain(std::env::split_paths(&path))
        .map(|d| d.join(&name))
        .find(|p| cadrs_fs::is_file(p))
}

/// A format cadmpeg reads: its id (`sldprt`, `f3d`, …) and extensions.
type Format = (&'static str, Vec<&'static str>);

/// The formats [`program`] reads, by `cadmpeg formats`, read once.
fn formats() -> &'static [Format] {
    static FORMATS: OnceLock<Vec<Format>> = OnceLock::new();
    FORMATS.get_or_init(|| {
        let Some(table) = program().and_then(|p| run(p, &["formats"]).ok()) else {
            return Vec::new();
        };
        if !table.status.success() {
            return Vec::new();
        }
        // Kept for the run: the pickers ask often, and the table is small.
        let table: &'static str = String::from_utf8_lossy(&table.stdout).into_owned().leak();
        parse_formats(table)
    })
}

/// The formats a `cadmpeg formats` table reads:
///
/// ```text
/// FORMAT     READ   WRITE  EXTENSIONS
/// fcstd      yes    yes    fcstd
/// f3d        yes    yes    f3d, f3z
/// ```
fn parse_formats(table: &str) -> Vec<(&str, Vec<&str>)> {
    let mut lines = table.lines();
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    if !header.trim_start().starts_with("FORMAT") {
        return Vec::new();
    }
    lines
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let (id, read, _write) = (words.next()?, words.next()?, words.next()?);
            let exts: Vec<&str> = words
                .flat_map(|w| w.split(','))
                .filter(|e| !e.is_empty())
                .collect();
            (read == "yes" && !exts.is_empty()).then_some((id, exts))
        })
        .collect()
}

/// The (lowercase) extensions of the native files cadmpeg reads for Import, other than those
/// cadrs reads itself, in cadmpeg's order. None without cadmpeg.
pub fn extensions() -> Vec<&'static str> {
    extensions_of(formats())
}

fn extensions_of<'a>(formats: &[(&'a str, Vec<&'a str>)]) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for (_, exts) in formats {
        for &e in exts {
            // The neutral CADIR document isn't a CAD program's file.
            if OWN.contains(&e) || matches!(e, "cadir" | "json") || out.contains(&e) {
                continue;
            }
            out.push(e);
        }
    }
    out
}

/// The native formats for a file picker's filters, by program: its name ("SolidWorks") and its
/// extensions, in cadmpeg's order. Formats that share their extensions are one group (Creo and
/// NX `.prt`: "Creo / NX").
pub fn groups() -> Vec<(String, Vec<&'static str>)> {
    groups_of(formats())
}

fn groups_of<'a>(formats: &[(&'a str, Vec<&'a str>)]) -> Vec<(String, Vec<&'a str>)> {
    let all = extensions_of(formats);
    let mut out: Vec<(String, Vec<&str>)> = Vec::new();
    for (id, exts) in formats {
        let exts: Vec<&str> = exts.iter().copied().filter(|e| all.contains(e)).collect();
        if exts.is_empty() {
            continue;
        }
        let name = program_name(id);
        if let Some(g) = out.iter_mut().find(|g| g.1 == exts) {
            g.0 = format!("{} / {name}", g.0);
        } else {
            out.push((name, exts));
        }
    }
    out
}

/// The program (or format) a cadmpeg format id is the files of; the id itself for one cadrs
/// doesn't know yet.
fn program_name(id: &str) -> String {
    match id {
        "fcstd" => "FreeCAD",
        "f3d" => "Fusion",
        "inventor" => "Inventor",
        "solidedge" => "Solid Edge",
        "ironcad" => "IronCAD",
        "sldprt" => "SolidWorks",
        "catia" => "CATIA V5",
        "creo" => "Creo",
        "nx" => "NX",
        "rhino" => "Rhino",
        "sat" => "ACIS",
        "pvz" => "Creo View",
        "edrawings" => "eDrawings",
        "usd" => "OpenUSD",
        "onshape" => "Onshape bundle",
        other => return other.to_string(),
    }
    .to_string()
}

/// Whether cadmpeg reads a file with this name for Import (by its extension).
pub fn reads(file_name: &str) -> bool {
    Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions().contains(&e.to_ascii_lowercase().as_str()))
}

/// A file turned into STEP.
#[derive(Debug, Clone)]
pub struct Converted {
    /// The STEP file's bytes.
    pub step: Vec<u8>,
    /// cadmpeg's name for the format it read ("sldprt", "f3d", …).
    pub format: String,
}

/// Reads a native CAD file with cadmpeg and writes it as STEP. The error says why it couldn't
/// (no cadmpeg, the format not recognized, a decode or export failure), for a toast.
pub fn to_step(file_name: &str, bytes: &[u8]) -> Result<Converted, String> {
    let program = program().ok_or_else(|| {
        format!("{file_name}: reading it needs cadmpeg, which isn't beside cadrs")
    })?;
    // cadmpeg reads a file, not its input (it seeks): one of its own in the temporary folder,
    // under the file's extension, which settles a format its contents leave open.
    let input = TempFile::new(file_name, bytes).map_err(|e| format!("{file_name}: {e}"))?;
    let path = input.0.to_string_lossy().into_owned();
    // The STEP comes on its output and the report on its errors. What its check finds is
    // cadrs's STEP import's to judge, as when cadmpeg was a library of the app: at
    // tools/cadmpeg/REV it writes the file anyway unless asked not to (`--reject-errors`; its
    // releases have had it the other way, `--allow-errors`: check it when REV moves).
    let out = run(program, &["convert", &path, "--to", "step"])
        .map_err(|e| format!("{file_name}: cannot run cadmpeg: {e}"))?;
    let report = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(format!("{file_name}: {}", failure(&report)));
    }
    if out.stdout.is_empty() {
        return Err(format!("{file_name}: cadmpeg found no geometry to import"));
    }
    Ok(Converted {
        step: out.stdout,
        format: format_of(&report).unwrap_or_default(),
    })
}

/// Runs cadmpeg with `args` to the end, its output and errors read. No console window on
/// Windows, where cadrs runs without one.
fn run(program: &Path, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c.output()
}

/// What a failed run's errors say, for a toast: its `error:` line without the list of every
/// format it reads, else its last line.
fn failure(report: &str) -> String {
    let line = report
        .lines()
        .find_map(|l| l.trim().strip_prefix("error:"))
        .or_else(|| report.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("cadmpeg failed");
    let line = line.split("; supported:").next().unwrap_or(line).trim();
    line.to_string()
}

/// The format a conversion's report says it read: `decode report (sldprt): …`.
fn format_of(report: &str) -> Option<String> {
    let rest = report
        .lines()
        .find_map(|l| l.strip_prefix("decode report ("))?;
    Some(rest.split(')').next()?.to_string())
}

/// A file in the temporary folder, removed when dropped.
struct TempFile(PathBuf);

impl TempFile {
    fn new(file_name: &str, bytes: &[u8]) -> std::io::Result<Self> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let ext = Path::new(file_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("bin");
        let p = std::env::temp_dir().join(format!("cadrs-import-{}-{n}.{ext}", std::process::id()));
        cadrs_fs::write(&p, bytes)?;
        Ok(Self(p))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = cadrs_fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cadmpeg formats` at tools/cadmpeg/REV.
    const TABLE: &str = include_str!("../tests/formats.txt");

    #[test]
    fn the_picker_lists_the_native_formats_not_steps_or_iges() {
        let f = parse_formats(TABLE);
        let e = extensions_of(&f);
        for native in ["sldprt", "f3d", "ipt", "catpart", "3dm", "fcstd"] {
            assert!(e.contains(&native), "{native} missing from {e:?}");
        }
        for own in OWN {
            assert!(!e.contains(own), "{own} is cadrs's own");
        }
        assert!(!e.contains(&"cadir"), "{e:?}");
        let g = groups_of(&f);
        assert!(g.iter().any(|(n, e)| n == "SolidWorks" && e == &["sldprt"]));
        assert!(
            g.iter().any(|(n, e)| n == "Creo / NX" && e == &["prt"]),
            "{g:?}"
        );
        // Every extension is in one group.
        let mut all: Vec<&str> = g.iter().flat_map(|(_, e)| e.clone()).collect();
        all.sort();
        let mut want = e.clone();
        want.sort();
        assert_eq!(all, want);
    }

    #[test]
    fn a_table_that_is_not_one_reads_as_no_formats() {
        assert!(parse_formats("").is_empty());
        assert!(parse_formats("error: no such command").is_empty());
    }

    #[test]
    fn a_failure_reads_as_its_error_line() {
        let report = "error: unrecognized format for junk.sldprt; supported: FCStd, f3d; use \
                      --input-format to override detection\n";
        assert_eq!(failure(report), "unrecognized format for junk.sldprt");
        assert_eq!(
            failure("thread 'main' panicked\n\n"),
            "thread 'main' panicked"
        );
        assert_eq!(failure(""), "cadmpeg failed");
    }

    #[test]
    fn the_report_names_the_format_read() {
        let report = "decode report (sldprt): depth=full, geometry_transferred=true\n";
        assert_eq!(format_of(report).as_deref(), Some("sldprt"));
        assert_eq!(format_of("nothing"), None);
    }

    /// The whole way, when there is a cadmpeg (`tools/cadmpeg/install.sh`; CI sets
    /// `CADRS_REQUIRE_CADMPEG`, so it can't skip there).
    #[test]
    fn a_solidworks_part_converts_to_step() {
        if !available() {
            assert!(
                std::env::var_os("CADRS_REQUIRE_CADMPEG").is_none(),
                "no cadmpeg: tools/cadmpeg/install.sh"
            );
            eprintln!("no cadmpeg: skipped");
            return;
        }
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/cadmpeg/plane_front_blind.SLDPRT"
        );
        let c = to_step("plane_front_blind.SLDPRT", &cadrs_fs::read(path).unwrap()).unwrap();
        assert_eq!(c.format, "sldprt");
        assert!(String::from_utf8_lossy(&c.step[..64]).contains("ISO-10303-21"));
        assert!(reads("Bracket.SLDPRT") && !reads("bracket.step"));
        let e = to_step("junk.sldprt", b"not a part").unwrap_err();
        assert!(e.starts_with("junk.sldprt: "), "{e}");
    }
}
