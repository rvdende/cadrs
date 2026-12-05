//! The user's own machines (issue #343): a folder of machine files
//! ([`Machine::to_json`], one machine each, `<name>.machine.json`) that the Machine dialog
//! lists after the built-in catalogue, in every document. A file comes from the dialog's
//! *Save to my machines*, from someone else, or is written by hand.
//!
//! The folder is `$CADRS_USER_MACHINES`, else `<data dir>/cadrs/machines` (Linux:
//! `~/.local/share/cadrs/machines`); scenarios and headless runs use `machines/` in their
//! output folder. Until [`set_dir`] names one there is none, so tests see the built-in
//! catalogue alone.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

use cadrs_core::cam::cadrs_cam::machine::{Machine, catalog};

/// A machine file's name ends with this.
pub const SUFFIX: &str = ".machine.json";

struct State {
    dir: Option<PathBuf>,
    machines: Vec<(PathBuf, Machine)>,
}

static STATE: RwLock<State> = RwLock::new(State {
    dir: None,
    machines: Vec::new(),
});

/// The user's folder (see the module docs).
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("CADRS_USER_MACHINES")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            directories::BaseDirs::new().map(|d| d.data_dir().join("cadrs").join("machines"))
        })
}

/// Names the folder and reads it; returns the files that didn't read.
pub fn set_dir(dir: Option<PathBuf>) -> Vec<String> {
    STATE.write().unwrap().dir = dir;
    reload()
}

pub fn dir() -> Option<PathBuf> {
    STATE.read().unwrap().dir.clone()
}

/// Reads the folder again (a file was dropped into it); returns the files that didn't read.
pub fn reload() -> Vec<String> {
    let mut s = STATE.write().unwrap();
    let (machines, errors) = s.dir.as_deref().map(read_dir).unwrap_or_default();
    s.machines = machines;
    errors
}

/// The machines of a folder by file name, and the files that are no machine.
pub fn read_dir(dir: &Path) -> (Vec<(PathBuf, Machine)>, Vec<String>) {
    let Ok(entries) = cadrs_fs::read_dir(dir) else {
        return Default::default();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(SUFFIX))
        })
        .collect();
    paths.sort();
    let mut machines = Vec::new();
    let mut errors = Vec::new();
    for p in paths {
        match cadrs_fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| Machine::from_json(&t))
        {
            Ok(m) => machines.push((p, m)),
            Err(e) => errors.push(format!("{}: {e}", p.display())),
        }
    }
    (machines, errors)
}

/// The machines the user saved.
pub fn machines() -> Vec<Machine> {
    let s = STATE.read().unwrap();
    s.machines.iter().map(|(_, m)| m.clone()).collect()
}

/// The machines a dialog offers: the built-in catalogue, then the user's (a title once, the
/// built-in one's first).
pub fn catalogue() -> Vec<Machine> {
    let mut all = catalog();
    for m in machines() {
        if !all.iter().any(|x| x.title() == m.title()) {
            all.push(m);
        }
    }
    all
}

/// Whether a machine of this title is built in.
pub fn is_builtin(title: &str) -> bool {
    catalog().iter().any(|m| m.title() == title)
}

/// Whether a machine of this title is one the user saved.
pub fn is_saved(title: &str) -> bool {
    let s = STATE.read().unwrap();
    s.machines.iter().any(|(_, m)| m.title() == title)
}

/// A file name for a title: its letters and digits, the rest dashes.
fn file_stem(title: &str) -> String {
    let mut stem = String::new();
    for c in title.trim().chars() {
        if c.is_alphanumeric() {
            stem.push(c);
        } else if !stem.ends_with('-') {
            stem.push('-');
        }
    }
    let stem = stem.trim_matches('-');
    if stem.is_empty() {
        "machine".into()
    } else {
        stem.into()
    }
}

/// Keeps `machine` in the folder: over the file of a machine of its title, else in a new one.
pub fn save(machine: &Machine) -> Result<PathBuf, String> {
    let mut s = STATE.write().unwrap();
    let dir = s.dir.clone().ok_or("there is no folder for machines")?;
    cadrs_fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let title = machine.title();
    let at = s.machines.iter().position(|(_, m)| m.title() == title);
    let path = match at {
        Some(i) => s.machines[i].0.clone(),
        None => {
            let stem = file_stem(&title);
            (1..)
                .map(|n| match n {
                    1 => dir.join(format!("{stem}{SUFFIX}")),
                    n => dir.join(format!("{stem}-{n}{SUFFIX}")),
                })
                .find(|p| !cadrs_fs::exists(p))
                .expect("an unused name")
        }
    };
    // (Without the axes of an assembly it may have come from: those belong to that document.)
    let mut kept = machine.clone();
    kept.chain = None;
    cadrs_fs::write(&path, kept.to_json()).map_err(|e| e.to_string())?;
    match at {
        Some(i) => s.machines[i].1 = kept,
        None => s.machines.push((path.clone(), kept)),
    }
    Ok(path)
}

/// Deletes the saved machine of this title; whether there was one.
pub fn remove(title: &str) -> Result<bool, String> {
    let mut s = STATE.write().unwrap();
    let Some(i) = s.machines.iter().position(|(_, m)| m.title() == title) else {
        return Ok(false);
    };
    cadrs_fs::remove_file(&s.machines[i].0).map_err(|e| e.to_string())?;
    s.machines.remove(i);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder of this test's own.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cadrs-machines-{name}-{}", std::process::id()));
        let _ = cadrs_fs::remove_dir_all(&dir);
        cadrs_fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tm1p() -> Machine {
        let mut m = catalog().remove(0);
        m.builder = "Haas".into();
        m.model = "TM-1P".into();
        m.travel = [762.0, 305.0, 406.0];
        m
    }

    #[test]
    fn a_folder_of_machine_files_reads() {
        let dir = scratch("read");
        cadrs_fs::write(dir.join("tm1p.machine.json"), tm1p().to_json()).unwrap();
        cadrs_fs::write(dir.join("broken.machine.json"), "{}").unwrap();
        cadrs_fs::write(dir.join("notes.txt"), "not a machine").unwrap();
        let (machines, errors) = read_dir(&dir);
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].1, tm1p());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("broken.machine.json"), "{errors:?}");
        // No folder: no machines, and nothing to complain about.
        assert!(read_dir(&dir.join("missing")).0.is_empty());
        let _ = cadrs_fs::remove_dir_all(&dir);
    }

    /// The one test that names the folder (it is the process's).
    #[test]
    fn a_saved_machine_is_in_the_catalogue_until_removed() {
        let dir = scratch("save");
        let folder = dir.join("machines");
        assert!(set_dir(Some(folder.clone())).is_empty());
        assert_eq!(catalogue(), catalog());

        let path = save(&tm1p()).unwrap();
        assert_eq!(path, folder.join("Haas-TM-1P.machine.json"));
        assert!(is_saved("Haas TM-1P") && !is_builtin("Haas TM-1P"));
        assert_eq!(catalogue().last(), Some(&tm1p()));
        assert_eq!(catalogue().len(), catalog().len() + 1);

        // Saved again, changed: the same file, the one machine.
        let mut faster = tm1p();
        faster.rapid_rate = 30_000.0;
        assert_eq!(save(&faster).unwrap(), path);
        assert_eq!(catalogue().len(), catalog().len() + 1);

        // A new run reads what this one wrote.
        assert!(set_dir(Some(folder.clone())).is_empty());
        assert_eq!(catalogue().last(), Some(&faster));

        // A built-in machine's title stays the built-in machine.
        let first = catalog().remove(0);
        let mut other = first.clone();
        other.travel = [1.0, 2.0, 3.0];
        save(&other).unwrap();
        assert_eq!(catalogue()[0], first);
        assert_eq!(catalogue().len(), catalog().len() + 1);

        assert!(remove("Haas TM-1P").unwrap());
        assert!(!remove("Haas TM-1P").unwrap());
        assert!(!cadrs_fs::exists(&path));
        assert_eq!(catalogue(), catalog());
        set_dir(None);
        let _ = cadrs_fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_names_are_plain() {
        assert_eq!(file_stem("Haas TM-1P"), "Haas-TM-1P");
        assert_eq!(
            file_stem("  3-axis mill — Fanuc / 2 "),
            "3-axis-mill-Fanuc-2"
        );
        assert_eq!(file_stem("///"), "machine");
    }
}
