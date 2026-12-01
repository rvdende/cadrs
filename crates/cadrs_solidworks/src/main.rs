//! `cadrs-solidworks`: imports SolidWorks parts as cadrs documents.
//!
//! ```text
//! cadrs-solidworks <part.sldprt|assembly.sldasm>… [-o <dir>] [--store] [--data-dir <dir>]
//! ```
//!
//! Prints each part's report: which features were replayed and whether the replayed history
//! builds the body SolidWorks saved. `-o <dir>` writes `<dir>/<name>.cadrs` files; `--store`
//! puts the documents in the app's document store (or `--data-dir`'s).

use std::path::PathBuf;
use std::process::ExitCode;

use cadrs_core::Store;

fn main() -> ExitCode {
    let mut files = Vec::new();
    let mut out_dir: Option<PathBuf> = None;
    let mut store = false;
    let mut data_dir = std::env::var_os("CADRS_DATA_DIR")
        .map(PathBuf::from)
        .or_else(Store::default_root);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-o" => out_dir = args.next().map(PathBuf::from),
            "--store" => store = true,
            "--data-dir" => data_dir = args.next().map(PathBuf::from),
            "-h" | "--help" => {
                eprintln!(
                    "cadrs-solidworks <part.sldprt|assembly.sldasm>… [-o <dir>] [--store] [--data-dir <dir>]"
                );
                return ExitCode::SUCCESS;
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".into());
    let now = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let mut failed = false;
    for path in &files {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("part.sldprt");
        let is_assembly = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sldasm"));
        let dir = path.parent().map(PathBuf::from).unwrap_or_default();
        let imported = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| {
                if is_assembly {
                    let resolve = |name: &str| cadrs_solidworks::assembly::find_beside(&dir, name);
                    cadrs_solidworks::assembly::import_assembly(&b, name, &resolve, &user, now)
                } else {
                    cadrs_solidworks::import_part(&b, name, &user, now)
                }
            });
        let imported = match imported {
            Ok(i) => i,
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                failed = true;
                continue;
            }
        };
        print!("{}", imported.report);
        let st = data_dir.as_ref().map(Store::new);
        if let (Some(dir), Some(st)) = (&out_dir, &st) {
            let file = dir.join(format!("{}.cadrs", imported.doc.name));
            match cadrs_core::native::export(&file, &imported.doc, &imported.meta, st) {
                Ok(()) => println!("  wrote {}", file.display()),
                Err(e) => {
                    eprintln!("  {}: {e}", file.display());
                    failed = true;
                }
            }
        }
        if store {
            match &st {
                Some(st) => match st.save(&imported.doc, &imported.meta) {
                    Ok(()) => println!("  saved to the document store"),
                    Err(e) => {
                        eprintln!("  saving: {e}");
                        failed = true;
                    }
                },
                None => eprintln!("  no document store: pass --data-dir"),
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
