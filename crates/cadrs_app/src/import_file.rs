//! **Import…** (P3F.2; `essential-tips.md` T8, X5): STEP, IGES and BREP files, and other CAD
//! programs' files (SolidWorks, Fusion, Inventor, CATIA, …, which cadmpeg turns into STEP on a
//! thread of its own first: [`cadrs_core::import::readable`]), from the documents
//! page's **Create ▸ Import files…** (into a new document named after the file) and the tab
//! bar's **+ ▸ Import…** (new tabs in this document, one undo step). The tabs hold an ordinary
//! Import feature ([`cadrs_core::import::ImportFeature`], read with its assembly structure),
//! which the Part Studio's Import dialog ([`crate::import_dialog`]) edits like any other.
//!
//! Native `.cadrs` files on the documents page bypass geometry conversion and create an
//! editable library copy through [`crate::native_document`]; in a document their tabs come in
//! as new tabs with their features ([`crate::tab_clipboard::import_file`]).
//!
//! 1. The in-app file picker (`cadrs_ui::file_picker`) lists `.step`, `.stp`, `.iges` and
//!    `.igs` files and every native format cadmpeg reads
//!    ([`cadrs_core::import::native_extensions`]), starting in `$CADRS_IMPORT_DIR`, else the
//!    Downloads folder.
//! 2. The kernel reads the file on its thread ([`cadrs_core::rebuild::exchange::plan_import`]):
//!    a toast says so meanwhile.
//! 3. The **Import** dialog says what the file holds (its parts and instances) and asks how to
//!    bring it in (T8.1): **Part Studio (flatten)**, every part where the file puts it, in one
//!    Part Studio; or **Keep assembly structure**, each distinct part once in a Part Studio and
//!    an Assembly tab with an instance of it at each of the file's placements (only offered
//!    when the file is an assembly).
//! 4. Import makes the tabs ([`cadrs_core::import`]) and opens them; a toast says how many
//!    parts came in.
//!
//! Names: `import-picker…` (the picker), `import-reading` (the toast), `import-dialog`,
//! `import-summary`, `import-as-studio`, `import-as-assembly`, `import-y-up`, `import-ok`, `import-cancel`,
//! `import-toast`.

use std::path::PathBuf;

use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui_widgets::{Activate, observe};
use cadrs_core::import::{
    ImportAs, ImportFile, ImportFormat, ImportIds, ImportPlan, import_elements, imported_document,
};
use cadrs_core::rebuild::PendingJob;
use cadrs_core::{DocumentMeta, ElementKind};
use cadrs_ui::i18n::{Translated, tr, tr_with};
use cadrs_ui::prelude::*;
use cadrs_ui::{Button, DialogClose, Notification, show_notification};

use crate::{ActiveDocument, AppClock, AppState, DocumentStore, UserProfile};

pub struct ImportFilePlugin;

impl Plugin for ImportFilePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (on_file_picked, poll_converting, poll_reading, sync_choice),
        );
    }
}

/// Where an import goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportTarget {
    /// A new document (the documents page).
    NewDocument,
    /// New tabs of the open document.
    ActiveDocument,
    /// A new document of the library that is not opened: a bought-in part's file, say, brought
    /// in from an Other documents browser ([`crate::linked`], #265). It goes in the folder (or
    /// gets the label) the browser showed when Import file… was chosen, gets its first
    /// version, and the browser opens it at that version, ready to insert.
    Library(crate::linked::Owner, crate::linked::Location),
}

impl ImportTarget {
    /// The file picker's tag for it: what [`ImportTarget::of_tag`] reads back when the file is
    /// picked.
    fn tag(self) -> String {
        match self {
            ImportTarget::NewDocument => "import-new".into(),
            ImportTarget::ActiveDocument => "import-here".into(),
            ImportTarget::Library(owner, location) => {
                format!("import-library:{}:{}", owner.prefix(), location.code())
            }
        }
    }

    fn of_tag(tag: &str) -> Option<Self> {
        use crate::linked::{Location, Owner};
        match tag {
            "import-new" => Some(ImportTarget::NewDocument),
            "import-here" => Some(ImportTarget::ActiveDocument),
            _ => {
                let (owner, location) = tag.strip_prefix("import-library:")?.split_once(':')?;
                let owner = Owner::ALL.into_iter().find(|o| o.prefix() == owner)?;
                Some(ImportTarget::Library(owner, Location::of_code(location)?))
            }
        }
    }
}

/// A file being read on the kernel thread.
/// A native CAD file being turned into STEP by cadmpeg ([`cadrs_core::import::readable`]) on a
/// thread of its own, before the kernel reads it.
#[derive(Component)]
struct Converting {
    target: ImportTarget,
    file_name: String,
    pending: cadrs_core::import::PendingConversion,
}

#[derive(Component)]
struct Reading {
    pending: PendingJob<Result<ImportPlan, String>>,
    file: ReadFile,
}

/// A file read: where it goes, its name and its text.
#[derive(Debug, Clone)]
struct ReadFile {
    target: ImportTarget,
    file_name: String,
    /// The file's bytes (binary for Parasolid `.x_b` and SolidWorks files).
    data: std::sync::Arc<Vec<u8>>,
}

/// The Import dialog: the file, what it holds, and the choice.
#[derive(Component, Debug, Clone)]
struct ImportDialog {
    file: ReadFile,
    plan: ImportPlan,
    how: ImportAs,
}

#[derive(Component, Debug, Clone, Copy)]
struct ChoiceButton(ImportAs);

/// Where the picker starts: `$CADRS_IMPORT_DIR`, else the user's Downloads folder, else their
/// Documents, else the working folder. The folders come from the system (issue #136: Windows
/// has no `$HOME`, so the picker had opened in the app's own folder).
fn start_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("CADRS_IMPORT_DIR").filter(|d| !d.is_empty()) {
        return d.into();
    }
    // The Downloads folder (as exports use), not $CADRS_EXPORT_DIR.
    let user = directories::UserDirs::new();
    let user = user.as_ref();
    user.and_then(|u| u.download_dir())
        .or_else(|| user.and_then(|u| u.document_dir()))
        .map(|d| d.to_path_buf())
        .filter(|d| cadrs_fs::is_dir(d))
        .or_else(|| user.map(|u| u.home_dir().to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

/// Opens the file picker for an import to `target`.
pub fn start(world: &mut World, target: ImportTarget) {
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    // A cadrs file: a new document there, new tabs with their features here. (Not into the
    // library from a browser: that takes the files the kernel reads.)
    let mut groups = Vec::new();
    if !matches!(target, ImportTarget::Library(..)) {
        groups.push(cadrs_ui::FileGroup::new("cadrs", &["cadrs"]));
    }
    // A new document also takes an STL or GLB mesh (P3E.1, TD3.1: the documents page's Import
    // files…).
    groups.extend(picker_groups(matches!(target, ImportTarget::NewDocument)));
    cadrs_ui::open_file_picker_grouped(
        &mut commands,
        &theme,
        "import-picker",
        &tr("common-import"),
        &target.tag(),
        start_dir(),
        groups,
    );
    world.flush();
}

/// The import pickers' file types, by kind: STEP, IGES and BREP, the meshes (STL, GLB) when
/// `meshes`, then the other CAD programs' files by program (which cadmpeg turns into STEP), so
/// the system dialog's type list names each instead of one long line of extensions.
pub(crate) fn picker_groups(meshes: bool) -> Vec<cadrs_ui::FileGroup> {
    use cadrs_ui::FileGroup;
    let mut out = vec![
        FileGroup::new("STEP", &["step", "stp"]),
        FileGroup::new("IGES", &["iges", "igs"]),
        FileGroup::new("BREP", &["brep", "brp"]),
    ];
    if meshes {
        out.push(FileGroup::new("STL", &["stl"]));
        out.push(FileGroup::new("glTF", &["glb"]));
        out.push(FileGroup::new("3MF", &["3mf"]));
    }
    out.push(FileGroup::new(
        "Parasolid",
        &["x_t", "x_b", "xmt_txt", "xmt_bin"],
    ));
    for (name, exts) in cadrs_core::import::native_groups() {
        out.push(FileGroup::new(name, &exts));
    }
    // A SolidWorks assembly (a new document of its own, its parts beside it).
    if meshes {
        out.push(FileGroup::new("SolidWorks assembly", &["sldasm"]));
    }
    out
}

fn on_file_picked(
    mut msgs: MessageReader<cadrs_ui::FilePicked>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    for m in msgs.read() {
        let Some(target) = ImportTarget::of_tag(&m.tag) else {
            continue;
        };
        if m.path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cadrs"))
            && !matches!(target, ImportTarget::Library(..))
        {
            let path = m.path.clone();
            commands.queue(move |w: &mut World| match target {
                ImportTarget::NewDocument => crate::native_document::import(w, &path),
                ImportTarget::ActiveDocument => crate::tab_clipboard::import_file(w, &path),
                ImportTarget::Library(..) => {}
            });
            continue;
        }
        // A SolidWorks part as a new document: its feature history (`cadrs_solidworks`).
        if matches!(target, ImportTarget::NewDocument) && crate::solidworks_import::is_part(&m.path)
        {
            let path = m.path.clone();
            commands
                .queue(move |w: &mut World| crate::solidworks_import::import_document(w, &path));
            continue;
        }
        // An STL or GLB mesh as a new document: the documents page's undoable import (P3E.1).
        if matches!(target, ImportTarget::NewDocument)
            && ImportFormat::of_path(&m.path).is_some_and(ImportFormat::is_mesh)
        {
            let path = m.path.clone();
            commands.queue(move |w: &mut World| crate::landing::import_mesh_document(w, &path));
            continue;
        }
        read(&mut commands, &theme, target, &m.path);
    }
}

/// Reads a STEP, IGES or BREP file for an import to `target` (picked, or dropped on the window): the
/// kernel reads it on its thread, then the Import dialog asks how to bring it in.
pub fn read(commands: &mut Commands, theme: &Theme, target: ImportTarget, path: &std::path::Path) {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some(format) = ImportFormat::of_path(path).filter(|f| f.kernel().is_some()) else {
        show_notification(
            commands,
            theme,
            Notification::warning(tr_with("io-import-only-exchange", &[("name", &file_name)]))
                .name("import-toast"),
        );
        return;
    };
    let bytes = match cadrs_fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            show_notification(
                commands,
                theme,
                Notification::warning(format!("{file_name}: {e}")).name("import-toast"),
            );
            return;
        }
    };
    if cadrs_core::import::is_native(&file_name) {
        // Another CAD program's file: cadmpeg turns it into STEP first, off this thread.
        let pending = cadrs_core::import::PendingConversion::start(&file_name, bytes);
        show_notification(
            commands,
            theme,
            Notification::info(tr_with("io-import-converting", &[("name", &file_name)]))
                .seconds(4.0)
                .name("import-reading"),
        );
        commands.spawn((
            Name::new("import-converting"),
            Converting {
                target,
                file_name,
                pending,
            },
        ));
        return;
    }
    plan(commands, theme, target, file_name, bytes, format);
}

/// A native file cadmpeg has turned into STEP: read on as a STEP file.
fn poll_converting(q: Query<(Entity, &Converting)>, theme: Res<Theme>, mut commands: Commands) {
    for (e, c) in &q {
        let Some(result) = c.pending.poll() else {
            continue;
        };
        commands.entity(e).despawn();
        match result {
            Ok(step) => plan(
                &mut commands,
                &theme,
                c.target,
                c.file_name.clone(),
                step,
                ImportFormat::Step,
            ),
            Err(why) => {
                show_notification(
                    &mut commands,
                    &theme,
                    Notification::warning(tr_with(
                        "io-import-of-failed",
                        &[("name", &c.file_name), ("error", &why)],
                    ))
                    .name("import-toast"),
                );
            }
        }
    }
}

/// Has the kernel read `bytes` (the file `file_name`) on its thread, for the Import dialog.
fn plan(
    commands: &mut Commands,
    theme: &Theme,
    target: ImportTarget,
    file_name: String,
    bytes: Vec<u8>,
    format: ImportFormat,
) {
    // (Bytes: Parasolid .x_b and SolidWorks files are binary.)
    let data = std::sync::Arc::new(bytes);
    let pending = cadrs_core::rebuild::exchange::plan_import(format, data.to_vec());
    show_notification(
        commands,
        theme,
        Notification::info(tr_with("io-import-reading", &[("name", &file_name)]))
            .seconds(4.0)
            .name("import-reading"),
    );
    commands.spawn((
        Name::new("import-running"),
        Reading {
            pending,
            file: ReadFile {
                target,
                file_name,
                data,
            },
        },
    ));
}

fn poll_reading(q: Query<(Entity, &Reading)>, theme: Res<Theme>, mut commands: Commands) {
    for (e, r) in &q {
        let Some(result) = r.pending.poll() else {
            continue;
        };
        commands.entity(e).despawn();
        match result.unwrap_or_else(|| Err(tr("io-import-kernel-stopped"))) {
            Ok(plan) => {
                let file = r.file.clone();
                commands.queue(move |w: &mut World| open_dialog(w, file, plan));
            }
            Err(why) => {
                show_notification(
                    &mut commands,
                    &theme,
                    Notification::warning(tr_with(
                        "io-import-of-failed",
                        &[("name", &r.file.file_name), ("error", &why.to_string())],
                    ))
                    .name("import-toast"),
                );
            }
        }
    }
}

fn open_dialog(world: &mut World, file: ReadFile, plan: ImportPlan) {
    let theme = world.resource::<Theme>().clone();
    let assembly = plan.is_assembly();
    let how = if assembly {
        ImportAs::Assembly
    } else {
        ImportAs::PartStudio
    };
    let distinct = plan.parts.len();
    let summary = if assembly {
        let instances = plan.occurrences.len();
        let key = match (distinct == 1, instances == 1) {
            (true, true) => "io-import-summary-assembly-1-1",
            (true, false) => "io-import-summary-assembly-1-n",
            (false, true) => "io-import-summary-assembly-n-1",
            (false, false) => "io-import-summary-assembly-n-n",
        };
        tr_with(
            key,
            &[
                ("format", plan.format.label()),
                ("parts", &distinct.to_string()),
                ("instances", &instances.to_string()),
            ],
        )
    } else {
        let parts = plan.part_count(cadrs_core::import::ImportMode::Flatten);
        tr_with(
            if parts == 1 {
                "io-import-summary-one-part"
            } else {
                "io-import-summary-parts"
            },
            &[
                ("format", plan.format.label()),
                ("parts", &parts.to_string()),
            ],
        )
    };
    let stem = cadrs_core::import::stem(&file.file_name);
    let into = match file.target {
        ImportTarget::NewDocument => tr_with("io-import-into-new", &[("name", &stem)]),
        ImportTarget::ActiveDocument => tr("io-import-into-tabs"),
        ImportTarget::Library(_, location) => match crate::linked::location_name(world, location) {
            Some(place) => tr_with(
                "io-import-into-library-in",
                &[("name", &stem), ("place", &place)],
            ),
            None => tr_with("io-import-into-library", &[("name", &stem)]),
        },
    };
    let names: Vec<String> = plan
        .parts
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if p.name.trim().is_empty() {
                format!("Part {}", i + 1)
            } else {
                p.name.clone()
            }
        })
        .collect();
    let file_name = file.file_name.clone();
    let (tb, tf) = (theme.clone(), theme.clone());
    let mut commands = world.commands();
    commands.spawn((
        Dialog::new("import-dialog")
            .title(tr("common-import"))
            .width(520.0)
            .body(move |b| {
                let t = &tb;
                b.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    margin: UiRect::bottom(Val::Px(4.0)),
                    ..default()
                })
                .with_children(|r| {
                    r.spawn(cadrs_ui::icon::icon("file-import", 18.0, t.foreground));
                    r.spawn((
                        Name::new("import-file-name"),
                        t.text(file_name, t.font_base, FontWeight::BOLD, t.foreground),
                    ));
                });
                b.spawn((
                    Name::new("import-summary"),
                    t.text(summary, t.font_base, FontWeight::NORMAL, t.foreground),
                ));
                // The parts, as the file names them.
                let shown: Vec<String> = names.iter().take(6).cloned().collect();
                let more = names.len().saturating_sub(shown.len());
                let list = shown.join(", ");
                let parts = if more > 0 {
                    tr_with(
                        "io-import-parts-list-more",
                        &[("list", &list), ("more", &more.to_string())],
                    )
                } else {
                    tr_with("io-import-parts-list", &[("list", &list)])
                };
                b.spawn((
                    Name::new("import-parts"),
                    t.text(parts, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
                    Node {
                        margin: UiRect::bottom(Val::Px(10.0)),
                        ..default()
                    },
                ));
                b.spawn((
                    t.text(
                        tr("io-import-as"),
                        t.font_base,
                        FontWeight::BOLD,
                        t.foreground,
                    ),
                    Translated("io-import-as"),
                ));
                b.spawn(Node {
                    column_gap: Val::Px(6.0),
                    margin: UiRect::vertical(Val::Px(4.0)),
                    ..default()
                })
                .with_children(|r| {
                    for (name, text, choice, tip, disabled) in [
                        (
                            "import-as-studio",
                            tr("io-import-as-studio"),
                            ImportAs::PartStudio,
                            tr("io-import-as-studio-tip"),
                            false,
                        ),
                        (
                            "import-as-assembly",
                            tr("io-import-as-assembly"),
                            ImportAs::Assembly,
                            tr(if assembly {
                                "io-import-as-assembly-tip"
                            } else {
                                "io-import-not-assembly"
                            }),
                            !assembly,
                        ),
                    ] {
                        r.spawn((
                            Button::new(name)
                                .label(text)
                                .outline()
                                .selected(choice == how)
                                .disabled(disabled)
                                .tooltip(tip)
                                .build(t),
                            ChoiceButton(choice),
                            observe(move |_: On<Activate>, mut q: Query<&mut ImportDialog>| {
                                for mut d in &mut q {
                                    d.how = choice;
                                }
                            }),
                        ))
                        .insert(cadrs_ui::Visuals {
                            background: cadrs_ui::StateColors::new(
                                t.background,
                                t.list_hover,
                                t.list_active,
                                t.background,
                            )
                            .with_selected(Color::srgb_u8(0xdd, 0xea, 0xfb)),
                            border: cadrs_ui::StateColors::all(Color::srgb_u8(0xc8, 0xc8, 0xc8))
                                .with_selected(Color::srgb_u8(0x1f, 0x7a, 0xe0)),
                            foreground: cadrs_ui::StateColors::new(
                                t.foreground,
                                t.foreground,
                                t.foreground,
                                t.disabled_foreground,
                            )
                            .with_selected(Color::srgb_u8(0x14, 0x5c, 0xb8)),
                            focus_ring: t.focus_ring,
                        });
                    }
                });
                // P3F.2 judge: a file made Y axis up (as many tools write) is turned so its +Y is
                // up here (+Z).
                b.spawn(
                    cadrs_ui::Checkbox::new("import-y-up")
                        .label(tr("io-import-y-up"))
                        .height(24.0)
                        .build(t),
                );
                b.spawn((
                    Name::new("import-into"),
                    t.text(into, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
                    Node {
                        margin: UiRect::top(Val::Px(6.0)),
                        ..default()
                    },
                ));
            })
            .footer(move |f| {
                let t = &tf;
                f.spawn((
                    Button::new("import-ok")
                        .label(tr("common-import"))
                        .primary()
                        .build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(run_import);
                    }),
                ));
                f.spawn((
                    Button::new("import-cancel")
                        .label(tr("common-cancel"))
                        .build(t),
                    observe(
                        |_: On<Activate>,
                         q: Query<Entity, With<ImportDialog>>,
                         mut commands: Commands| {
                            for e in &q {
                                commands.trigger(DialogClose { entity: e });
                            }
                        },
                    ),
                ));
            })
            .build(&theme),
        ImportDialog { file, plan, how },
    ));
    world.flush();
}

/// The chosen option shows selected.
fn sync_choice(
    q: Query<&ImportDialog, Changed<ImportDialog>>,
    q_buttons: Query<(Entity, &ChoiceButton, Has<cadrs_ui::Selected>)>,
    mut commands: Commands,
) {
    let Some(d) = q.iter().next() else { return };
    for (e, b, sel) in &q_buttons {
        if (b.0 == d.how) != sel {
            if sel {
                commands.entity(e).try_remove::<cadrs_ui::Selected>();
            } else {
                commands.entity(e).try_insert(cadrs_ui::Selected);
            }
        }
    }
}

/// Import: makes the tabs (a new document, or one undo step here) and opens them.
fn run_import(world: &mut World) {
    let mut q = world.query::<(Entity, &ImportDialog)>();
    let Some((dialog, d)) = q.iter(world).next().map(|(e, d)| (e, d.clone())) else {
        return;
    };
    let y_up = {
        let mut q = world.query::<(&Name, &cadrs_ui::CheckboxState)>();
        q.iter(world)
            .any(|(n, s)| n.as_str() == "import-y-up" && s.checked)
    };
    world.trigger(DialogClose { entity: dialog });
    let theme = world.resource::<Theme>().clone();
    let mode = match d.how {
        ImportAs::PartStudio => cadrs_core::import::ImportMode::Flatten,
        ImportAs::Assembly => cadrs_core::import::ImportMode::Parts,
    };
    let parts = d.plan.part_count(mode);
    let message = match d.file.target {
        ImportTarget::NewDocument => {
            let mut doc = imported_document(
                &d.plan,
                &d.file.file_name,
                d.file.data.to_vec(),
                d.how,
                ImportIds::fresh(),
            );
            if y_up {
                cadrs_core::import::file_is_y_up(&mut doc.elements);
            }
            let store = world.resource::<DocumentStore>().0.clone();
            let now = world.resource::<AppClock>().now();
            let user = world.resource::<UserProfile>().id.clone();
            let mut meta = DocumentMeta::new(&user, now);
            meta.last_opened = Some(now);
            match store.create(&doc, &meta) {
                Ok(_) => {
                    let show = doc
                        .elements
                        .iter()
                        .find(|e| e.assembly_model().is_some())
                        .or(doc.elements.first())
                        .map(|e| e.id);
                    let mut active = ActiveDocument::stored(doc, meta);
                    active.fresh = true;
                    if let Some(id) = show {
                        active.set_active(id);
                    }
                    world.insert_resource(active);
                    world
                        .resource_mut::<NextState<AppState>>()
                        .set(AppState::Document);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            }
        }
        ImportTarget::Library(owner, location) => {
            let mut doc = imported_document(
                &d.plan,
                &d.file.file_name,
                d.file.data.to_vec(),
                d.how,
                ImportIds::fresh(),
            );
            if y_up {
                cadrs_core::import::file_is_y_up(&mut doc.elements);
            }
            crate::linked::add_to_library(world, owner, location, doc)
        }
        ImportTarget::ActiveDocument => match world.get_resource_mut::<ActiveDocument>() {
            Some(mut doc) => {
                let mut els = import_elements(
                    &doc.doc,
                    &d.plan,
                    &d.file.file_name,
                    d.file.data.to_vec(),
                    d.how,
                    ImportIds::fresh(),
                );
                if y_up {
                    cadrs_core::import::file_is_y_up(&mut els);
                }
                let show = els
                    .iter()
                    .find(|e| !matches!(e.kind, ElementKind::PartStudio { .. }))
                    .or(els.first())
                    .map(|e| e.id);
                let r = doc
                    .execute(&ImportFile {
                        file_name: d.file.file_name.clone(),
                        elements: els,
                    })
                    .map_err(|e| e.to_string());
                if let (Ok(()), Some(id)) = (&r, show) {
                    doc.set_active(id);
                }
                r
            }
            None => Err(tr("io-import-no-document")),
        },
    };
    let note = match message {
        Ok(()) => Notification::info(tr_with(
            if parts == 1 {
                "io-import-done-one-part"
            } else {
                "io-import-done-parts"
            },
            &[("name", &d.file.file_name), ("count", &parts.to_string())],
        ))
        .seconds(6.0),
        Err(why) => Notification::warning(tr_with(
            "io-import-of-failed",
            &[("name", &d.file.file_name), ("error", &why)],
        )),
    };
    let mut commands = world.commands();
    show_notification(&mut commands, &theme, note.name("import-toast"));
    world.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linked::Owner;

    /// A picked file finds its way back to the import that asked for it: each browser's own,
    /// with the place the browser was at (#265).
    #[test]
    fn a_picker_tag_names_its_target() {
        use crate::linked::Location;
        let folder = cadrs_core::FolderId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0f01);
        let label = cadrs_core::LabelId::from_u128(7);
        let places = [
            Location::Top,
            Location::Mine,
            Location::Recent,
            Location::Created,
            Location::Folder(folder),
            Location::Label(label),
        ];
        let mut targets = vec![ImportTarget::NewDocument, ImportTarget::ActiveDocument];
        for owner in Owner::ALL {
            targets.extend(places.map(|p| ImportTarget::Library(owner, p)));
        }
        for t in &targets {
            assert_eq!(ImportTarget::of_tag(&t.tag()), Some(*t));
            assert_eq!(targets.iter().filter(|o| o.tag() == t.tag()).count(), 1);
        }
        for other in [
            "landing-import",
            "import-library:",
            "import-library:nobody:top",
        ] {
            assert_eq!(ImportTarget::of_tag(other), None, "{other}");
        }
        assert_eq!(
            ImportTarget::of_tag("import-library:insert-other:folder=not-an-id"),
            None
        );
        // The browsers that take a document's parts offer Import file…; the others don't.
        assert!(Owner::Insert.imports() && Owner::InsertView.imports() && Owner::Derived.imports());
        assert!(!Owner::Move.imports() && !Owner::VariableStudio.imports());
    }
}
