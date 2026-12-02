//! A SolidWorks part as a new document, with its feature history (`cadrs_solidworks`); and
//! a Fusion or FreeCAD part the same way, from the design history cadmpeg reads (`cadrs_cadir`).
//!
//! The import replays the part's features and rebuilds them, which takes a while: it runs on
//! its own thread, and [`poll_imports`] stores the document when it is done. Into an open
//! document a `.sldprt` comes in as an Import feature (the saved body), like any other file.

use bevy::prelude::*;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::{Notification, show_notification};

use crate::{AppClock, UserProfile};

pub struct SolidWorksImportPlugin;

impl Plugin for SolidWorksImportPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (poll_imports, sync_importer));
    }
}

/// Whether `path` is a SolidWorks part or assembly (by its extension).
/// A part only while cadrs's own importer reads them (Preferences › Import): with cadmpeg's, a
/// part is a plain Import of its body.
pub fn is_part(path: &std::path::Path) -> bool {
    let ours = cadrs_core::import::solidworks_importer()
        != cadrs_core::import::SolidWorksImporter::Cadmpeg;
    path.extension().is_some_and(|e| {
        (ours && e.eq_ignore_ascii_case("sldprt")) || e.eq_ignore_ascii_case("sldasm")
    }) || is_cadir_part(path)
}

/// Whether `path` is a Fusion or FreeCAD part, whose history cadrs imports (FreeCAD's through
/// `cadrs_freecad`, Fusion's through CADIR).
pub fn is_cadir_part(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("f3d") || e.eq_ignore_ascii_case("fcstd"))
}

/// Whether `path` is a FreeCAD document.
pub fn is_freecad(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fcstd"))
}

/// Whether `path` is a SolidWorks assembly.
pub fn is_assembly(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sldasm"))
}

/// An imported document, its report and whether its history rebuilds the saved body.
struct Done {
    doc: cadrs_core::document::Document,
    meta: cadrs_core::library::DocumentMeta,
    report: String,
    matches: bool,
}

type Outcome = Result<Done, String>;

/// An import running on its own thread.
#[derive(Component)]
struct Running {
    file_name: String,
    rx: std::sync::Mutex<std::sync::mpsc::Receiver<Outcome>>,
}

/// Starts importing the SolidWorks part at `path` as a new document.
pub fn import_document(world: &mut World, path: &std::path::Path) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "part.sldprt".into());
    let theme = world.resource::<cadrs_ui::Theme>().clone();
    let bytes = match cadrs_fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            let mut commands = world.commands();
            show_notification(
                &mut commands,
                &theme,
                Notification::warning(format!("{file_name}: {e}")).name("import-toast"),
            );
            world.flush();
            return;
        }
    };
    let now = world.resource::<AppClock>().now();
    let user = world.resource::<UserProfile>().id.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let name = file_name.clone();
    let assembly = is_assembly(path);
    let cadir = is_cadir_part(path);
    let freecad = is_freecad(path);
    let dir = path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let _ = cadrs_core::background::spawn("solidworks-import", move || {
        let sw = |i: cadrs_solidworks::Imported| Done {
            report: i.report.to_string(),
            matches: i.report.matches,
            doc: i.doc,
            meta: i.meta,
        };
        let out = if freecad {
            // (the files its links point to, beside it)
            let linked = |rel: &str| cadrs_fs::read(dir.join(rel)).ok();
            cadrs_freecad::import_with(&name, &bytes, &linked).map(|i| Done {
                report: i.report.text(),
                matches: i.report.matches(),
                doc: i.doc,
                meta: cadrs_core::library::DocumentMeta::new(&user, now),
            })
        } else if cadir {
            cadrs_cadir::import(&name, &bytes).map(|i| Done {
                report: i.report.text(),
                matches: i.report.matches(),
                doc: i.doc,
                meta: cadrs_core::library::DocumentMeta::new(&user, now),
            })
        } else if assembly {
            // The parts' files beside the assembly.
            let resolve = |n: &str| {
                let p = dir.join(n);
                cadrs_fs::read(&p).ok().or_else(|| {
                    let lower = n.to_lowercase();
                    cadrs_fs::read_dir(&dir).ok()?.flatten().find_map(|e| {
                        let f = e.file_name().to_string_lossy().to_lowercase();
                        (f == lower)
                            .then(|| cadrs_fs::read(e.path()).ok())
                            .flatten()
                    })
                })
            };
            cadrs_solidworks::assembly::import_assembly(&bytes, &name, &resolve, &user, now).map(sw)
        } else {
            cadrs_solidworks::import_part(&bytes, &name, &user, now).map(sw)
        };
        let _ = tx.send(out);
    });
    let mut commands = world.commands();
    show_notification(
        &mut commands,
        &theme,
        Notification::info(tr_with("io-import-reading", &[("name", &file_name)]))
            .seconds(4.0)
            .name("import-reading"),
    );
    commands.spawn((
        Name::new("solidworks-import-running"),
        Running {
            file_name,
            rx: std::sync::Mutex::new(rx),
        },
    ));
    world.flush();
}

fn poll_imports(world: &mut World) {
    let mut done = Vec::new();
    let mut q = world.query::<(Entity, &Running)>();
    for (e, job) in q.iter(world) {
        let outcome = match job.rx.lock().map(|rx| rx.try_recv()) {
            Ok(Ok(o)) => o,
            Ok(Err(std::sync::mpsc::TryRecvError::Empty)) => continue,
            _ => Err(tr("io-import-kernel-stopped")),
        };
        done.push((e, job.file_name.clone(), outcome));
    }
    for (e, file_name, outcome) in done {
        world.despawn(e);
        match outcome {
            Ok(imported) => {
                for line in imported.report.lines() {
                    info!("{line}");
                }
                let partial = !imported.matches;
                crate::landing::add_imported_document(
                    world,
                    imported.doc,
                    imported.meta,
                    &file_name,
                );
                if partial {
                    let theme = world.resource::<cadrs_ui::Theme>().clone();
                    let mut commands = world.commands();
                    show_notification(
                        &mut commands,
                        &theme,
                        Notification::info(tr_with(
                            if is_cadir_part(std::path::Path::new(&file_name)) {
                                "io-import-history-partial"
                            } else {
                                "io-import-solidworks-partial"
                            },
                            &[("name", &file_name)],
                        ))
                        .seconds(8.0)
                        .name("import-toast"),
                    );
                    world.flush();
                }
            }
            Err(why) => {
                let theme = world.resource::<cadrs_ui::Theme>().clone();
                let mut commands = world.commands();
                show_notification(
                    &mut commands,
                    &theme,
                    Notification::warning(tr_with(
                        "io-import-of-failed",
                        &[("name", &file_name), ("error", &why)],
                    ))
                    .name("import-toast"),
                );
                world.flush();
            }
        }
    }
}

/// Preferences › Import › SolidWorks importer, for the import code (`cadrs_core::import`).
fn sync_importer(prefs: Option<Res<crate::preferences_ui::LocalPreferences>>) {
    if let Some(p) = prefs
        && p.is_changed()
    {
        cadrs_core::import::set_solidworks_importer(p.0.solidworks_importer);
    }
}
