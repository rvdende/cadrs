//! cadrs_app: the Bevy plugins that make up the application (states, landing screen, document
//! shell, viewport), built from `cadrs_ui` components.

// Bevy's `AsBindGroup` derive (`part_shading`) nests deeper than the default 128.
#![recursion_limit = "256"]

pub mod accept;
pub mod advanced;
pub mod advanced_dialog;
pub mod analysis;
pub mod app_icon;
pub mod app_menu;
pub mod appearance;
pub mod applied;
pub mod applied_dialog;
pub mod areas;
pub mod assembly;
pub mod awake;
pub mod bench;
pub mod boolean;
pub mod camera;
pub mod change_preview;
pub mod collab;
pub mod composite_ui;
pub mod compute;
pub mod config_table;
pub mod configuration_ui;
pub mod crash;
pub mod create_selection;
pub mod cursor;
pub mod cut_list;
pub mod debug_tools;
pub mod derived_ui;
pub mod direct_edit_ui;
#[cfg(test)]
mod docs_reference;
pub mod document;
pub mod dome_ui;
pub mod draft_ui;
pub mod drawing_area;
pub mod drawing_sections;
pub mod drop_import;
pub mod eda_area;
pub mod export_dialog;
pub mod export_image;
pub mod extrude;
pub mod extrude_dialog;
pub mod feature_flags;
pub mod feature_folders;
pub mod feature_list;
pub mod feature_menu;
pub mod file_drop;
pub mod flat_export_dialog;
pub mod flat_ui;
pub mod frame_profile;
pub mod frame_stats;
pub mod frame_ui;
pub mod gallery;
pub mod gear_ui;
pub mod gestures;
pub mod github;
pub mod ground_grid;
pub mod help;
pub mod hidden_edges;
pub mod hide_key;
pub mod history_panel;
pub mod identity;
pub mod image_dialog;
pub mod import_dialog;
pub mod import_file;
pub mod landing;
pub mod linked;
pub mod linked_exercises;
pub mod linked_session;
pub mod machine_form;
pub mod manipulator;
pub mod mass_props;
pub mod material_dialog;
pub mod sketch3d_mode;
pub mod sketch3d_ui;
pub mod solidworks_import;
pub mod wrap_ui;
// The MCP server listens on a port: not in the browser build (`tools/web`).
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp_assembly;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp_button;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp_config;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp_machine;
#[cfg(not(target_arch = "wasm32"))]
pub mod mcp_vars;
pub mod measure;
pub mod move_document;
pub mod native_document;
pub mod network;
pub mod node_view;
pub mod notifications;
pub mod part_batches;
pub mod part_folders;
pub mod part_numbering;
pub mod part_shading;
pub mod part_tree;
pub mod parts;
pub mod parts_list;
pub mod pattern;
pub mod pattern_dialog;
pub mod picture;
pub mod plane_display;
mod preferences_dialog;
pub mod preferences_ui;
pub mod properties_dialog;
pub mod publish_ui;
pub mod rebuild_indicator;
pub mod rebuild_rows;
pub mod reference_manager;
pub mod region_select;
pub mod rename_key;
pub mod render_area;
pub mod repair;
pub mod replace_reference;
pub mod revolve;
pub mod revolve_dialog;
pub mod rib_ui;
pub mod scale_ui;
pub mod script;
pub mod search_tools;
pub mod section_view;
pub mod selection_readout;
pub mod sheetmetal_features_ui;
pub mod sheetmetal_joint_ui;
pub mod sheetmetal_p3i9_ui;
pub mod sheetmetal_table;
pub mod sheetmetal_tools_ui;
pub mod sheetmetal_ui;
pub mod shortcuts;
pub mod side_panel;
pub mod simulation_area;
pub mod sketch;
pub mod sketch_constrain;
pub mod sketch_diagnostics;
pub mod sketch_dimension;
pub mod sketch_draw;
pub mod sketch_dxf;
pub mod sketch_edit_tools;
pub mod sketch_entity_tools;
pub mod sketch_glyphs;
pub mod sketch_links;
pub mod sketch_modify_tools;
pub mod sketch_pattern;
pub mod sketch_pattern_labels;
pub mod sketch_text;
pub mod sketch_tools;
pub mod social_area;
pub mod spacemouse;
pub mod suppress_variable;
pub mod surfacing_ui;
pub mod tab_clipboard;
pub mod tab_folders;
pub mod tab_preview;
pub mod thread_ui;
pub mod threads_ui;
pub mod thumbnail;
pub mod tool_demo;
pub mod tool_details;
pub mod tool_input;
pub mod top_bar;
pub mod transform_ui;
pub mod units_dialog;
pub mod update;
pub mod user_machines;
pub mod variable_studio_area;
pub mod variables_ui;
pub mod view_cube;
pub mod view_options;
pub mod viewport;
pub mod viewport_menu;
pub mod walk;
pub mod window_title;
pub mod workspaces;

use bevy::prelude::*;
use cadrs_core::{Document, DocumentMeta, Element, ElementId, History, Store, Timestamp};

/// Top-level screens.
#[derive(States, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AppState {
    /// The documents page.
    #[default]
    Landing,
    /// An open document (Part Studio / Assembly tabs).
    Document,
    /// Hidden: the `cadrs_ui` component gallery (`--scenario ui_gallery`).
    Gallery,
    /// An open organization document (a shop: `cadrs_app_social`'s `organization`).
    Organization,
}

impl AppState {
    /// Parses a state name as used by scenarios (`"landing"`, `"document"`, `"gallery"`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "landing" => Some(AppState::Landing),
            "document" => Some(AppState::Document),
            "gallery" => Some(AppState::Gallery),
            "organization" => Some(AppState::Organization),
            _ => None,
        }
    }
}

/// The state to start in, if not [`AppState::Landing`] (set by the harness from a scenario).
#[derive(Resource, Debug, Clone)]
pub struct StartState(pub String);

/// A file to open at start (`cadrs <path>`, `cadrs --open <path>`, a file manager's *Open
/// with*): a native document (`.cadrs`, or a bare `document.ron`) is imported into the store as
/// a new document; any other file goes where a drop on the documents page would put it
/// ([`drop_import`]), so a model (STEP, IGES, BREP, STL, GLB) becomes a new document.
#[derive(Resource, Debug, Clone)]
pub struct OpenAtStart(pub std::path::PathBuf);

/// The app's log filter: Bevy's, with the peer-to-peer networking (iroh, its gossip, its QUIC
/// layer noq) at errors only. They warn of what a peer network does all the time (an offline
/// peer's dial timing out, a stranger's connection refused, a path kept open), which reads as
/// trouble when it isn't. `RUST_LOG` overrides it (`RUST_LOG=info,iroh=warn` to see them); the
/// seed peer (`--public-seed`) keeps Bevy's filter, where they help.
pub fn log_filter() -> String {
    format!(
        "{}iroh=error,iroh_gossip=error,noq_proto=error",
        bevy::log::DEFAULT_FILTER
    )
}

/// The app's tracing layers (Bevy's `LogPlugin::custom_layer`): the frame profiler's and, in a
/// person's runs, the session's log file ([`crash::Session`]).
pub fn log_layers(app: &mut App) -> Option<bevy::log::BoxedLayer> {
    let mut layers: Vec<bevy::log::BoxedLayer> = Vec::new();
    layers.extend(frame_profile::profiler_layer(app));
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(s) = app.world().get_resource::<crash::Session>() {
        layers.push(s.log_layer());
    }
    Some(Box::new(layers))
}

/// The cadrs repository, for the app menu's GitHub and the top bar's (`github`).
pub const GITHUB: &str = "https://github.com/rvdende/cadrs";
/// The cadrs Discord server's invite (one that never expires), for the app menu's Discord.
pub const DISCORD: &str = "https://discord.gg/AmmqETBTKg";
/// The top of the README on GitHub, which links the downloads (the browser build's Download App).
pub const README: &str = "https://github.com/rvdende/cadrs#readme";

/// Opens `url` in the user's browser (in a page, a new tab).
pub fn open_url(url: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        use js_sys::wasm_bindgen::JsCast;
        let global = js_sys::global();
        let opened = js_sys::Reflect::get(&global, &"open".into())
            .ok()
            .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
            .map(|open| open.call2(&global, &url.into(), &"_blank".into()));
        if !matches!(opened, Some(Ok(_))) {
            warn!("cannot open {url}");
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut cmd = if cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "start", ""]);
            c
        } else if cfg!(target_os = "macos") {
            std::process::Command::new("open")
        } else {
            std::process::Command::new("xdg-open")
        };
        if let Err(e) = cmd.arg(url).spawn() {
            warn!("cannot open {url}: {e}");
        }
    }
}

/// Start in a document instead of on the documents page (`cadrs --quick-start`, the browser
/// build's `?quick-start`, which the site's embed uses): the one modified last, or a new
/// "Untitled document" when there is none, ready to draw in.
#[derive(Resource, Debug, Clone, Copy)]
pub struct QuickStart;

/// Where documents are stored. `main` sets it from `--data-dir`, `CADRS_DATA_DIR`, the
/// scenario's private data dir, or the platform default.
#[derive(Resource, Debug, Clone)]
pub struct DocumentStore(pub Store);

/// The current time. Scenarios pin it so dates in screenshots never change.
#[derive(Resource, Debug, Clone, Copy)]
pub struct AppClock {
    fixed: Option<Timestamp>,
    /// Seconds east of UTC used to display dates.
    pub utc_offset: i64,
}

impl AppClock {
    /// The system clock and the local timezone.
    pub fn system() -> Self {
        use chrono::Offset;
        Self {
            fixed: None,
            utc_offset: chrono::Local::now().offset().fix().local_minus_utc() as i64,
        }
    }

    /// A clock stuck at `now`, displaying UTC.
    pub fn fixed(now: Timestamp) -> Self {
        Self {
            fixed: Some(now),
            utc_offset: 0,
        }
    }

    pub fn now(&self) -> Timestamp {
        self.fixed.unwrap_or_else(|| {
            web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        })
    }

    /// A "Modified" column date.
    pub fn format(&self, ts: Timestamp) -> String {
        cadrs_core::time::format_modified(ts, self.now(), self.utc_offset)
    }
}

/// The local user. `id` is what documents store as owner; `display_name` is shown in the top
/// bar.
#[derive(Resource, Debug, Clone)]
pub struct UserProfile {
    pub id: String,
    pub display_name: String,
}

impl UserProfile {
    /// The OS user.
    pub fn system() -> Self {
        let id = std::env::var("USER")
            .or_else(|_| std::env::var("USERNAME"))
            .unwrap_or_else(|_| "user".into());
        let mut display_name = id.clone();
        if let Some(first) = display_name.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        Self { id, display_name }
    }

    /// How a user id is shown in the list: "me" for the local user (in the interface's language).
    pub fn display(&self, user: &str) -> String {
        if user == self.id {
            cadrs_ui::i18n::tr("shell-landing-me")
        } else {
            user.into()
        }
    }
}

/// The active document's workspace units (X1), kept in sync by
/// [`document::DocumentPlugin`]: dimension values, live labels, quick-dimension boxes and the
/// area readout are shown in them, and bare numbers typed into value boxes are read in them.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct WorkspaceUnits(pub cadrs_sketch::units::Units);

/// Where exports go instead of [`cadrs_core::export::default_dir`] (scenarios: their output
/// folder, so an exported BOM lands next to the screenshots).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct ExportDirOverride(pub Option<std::path::PathBuf>);

/// The folder an Export… dialog starts with: `$CADRS_EXPORT_DIR`, else [`ExportDirOverride`]
/// (every scenario and headless run sets it to its output folder, so they never write into the
/// user's Downloads), else the Downloads folder. Shown relative to the working directory when it
/// is under it.
/// Makes the app's kernel work known to the kernel process (in the app and in the kernel
/// process alike: [`cadrs_core::rebuild::task::register`]).
pub fn register_kernel_tasks() {
    cadrs_pcb::sync::register_tasks();
}

pub fn export_dir(world: &World) -> Option<std::path::PathBuf> {
    let env = std::env::var_os("CADRS_EXPORT_DIR")
        .filter(|d| !d.is_empty())
        .map(std::path::PathBuf::from);
    let dir = env
        .or_else(|| {
            world
                .get_resource::<ExportDirOverride>()
                .and_then(|d| d.0.clone())
        })
        .or_else(cadrs_core::export::default_dir)?;
    // "scenarios/../target/…" read as "target/…".
    let mut clean = std::path::PathBuf::new();
    for c in dir.components() {
        match c {
            std::path::Component::ParentDir if clean.file_name().is_some() => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            other => clean.push(other),
        }
    }
    let rel = std::env::current_dir().ok().and_then(|cwd| {
        clean
            .strip_prefix(&cwd)
            .ok()
            .map(std::path::Path::to_path_buf)
    });
    Some(rel.filter(|r| !r.as_os_str().is_empty()).unwrap_or(clean))
}

/// The open document and its undo history. Every edit goes through
/// [`ActiveDocument::execute`].
#[derive(Resource, Debug, Clone)]
pub struct ActiveDocument {
    pub doc: Document,
    pub history: History,
    /// The selected tab.
    pub active: Option<ElementId>,
    /// Metadata when the document lives in the [`DocumentStore`]; `None` for scratch documents.
    pub meta: Option<DocumentMeta>,
    /// The document as last saved, to detect changes (shared with its save in the background).
    saved: std::sync::Arc<Document>,
    /// The document as it was opened (a new thumbnail is rendered only if it changed).
    opened: Document,
    /// Render a thumbnail when closing even if nothing changed (a document just created).
    pub fresh: bool,
    last_active_index: usize,
    /// The tab that was active before each undo step (parallel to the undo stack), so undoing
    /// a delete or a create brings back the tab the user was on.
    undo_active: Vec<Option<ElementId>>,
    /// The tab that was active before each undone step (parallel to the redo stack).
    redo_active: Vec<Option<ElementId>>,
    /// P3G.3 (DV1.9): set while a linked document is open read-only at a version
    /// ([`linked_session`]): what is shown ("V1 of Block source"). Every command, undo and redo
    /// is refused.
    pub read_only: Option<String>,
    /// How many edits were refused while read-only (the session says so each time).
    pub refused: u32,
    /// Who made the last change that came from someone else ([`Self::apply_remote`]), until
    /// the History panel records it as theirs.
    pub remote_author: Option<String>,
    /// Tabs someone else has open for themselves (`collab::locks`), with their name: commands
    /// on them are refused.
    pub locked_tabs: Vec<(ElementId, String)>,
    /// Set when a command was refused for that, to say so.
    pub lock_refused: Option<String>,
    /// The sketches on parts the last command left, regenerating in the background
    /// ([`Self::settle_regeneration`]).
    regenerating: Vec<Regenerating>,
}

/// A Part Studio's sketches on parts a command left as they were
/// ([`cadrs_core::parts::defer_regeneration`]: their regeneration rebuilds features, which the
/// command doesn't wait for), regenerating in the background: put in the document, in that
/// command's undo step, when done. Every edit, undo, redo and save waits for them first, so the
/// steps hold sketches as regenerated.
#[derive(Debug, Clone)]
struct Regenerating {
    element: ElementId,
    /// The history's revision after the command (`None`: it made no undo step).
    revision: Option<u64>,
    /// The features as the command left them.
    before: std::sync::Arc<[cadrs_core::Feature]>,
    /// The features regenerated, when done.
    after: std::sync::Arc<(
        std::sync::Mutex<Option<Vec<cadrs_core::Feature>>>,
        std::sync::Condvar,
    )>,
}

/// The background half of [`Regenerating`]: `features` regenerated against `context`, into
/// `after`.
fn regenerate_into(
    features: &[cadrs_core::Feature],
    context: &cadrs_core::parts::ContextSolids,
    after: &(
        std::sync::Mutex<Option<Vec<cadrs_core::Feature>>>,
        std::sync::Condvar,
    ),
) {
    // (One that panics leaves the sketches as they were.)
    let features = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut features = features.to_vec();
        cadrs_core::parts::regenerate_with(&mut features, context);
        features
    }))
    .unwrap_or_else(|_| features.to_vec());
    let (done, ready) = after;
    if let Ok(mut d) = done.lock() {
        *d = Some(features);
    }
    ready.notify_all();
}

/// P3E.4: a workspace's undo and redo stacks, kept while another workspace is open.
#[derive(Default)]
pub struct WorkspaceUndo {
    history: History,
    undo_active: Vec<Option<ElementId>>,
    redo_active: Vec<Option<ElementId>>,
}

/// Why an edit of a read-only document is refused.
pub const READ_ONLY: &str = "This version is open read-only: it can't be edited";

impl ActiveDocument {
    /// A scratch document that is not saved.
    pub fn new(mut doc: Document) -> Self {
        // Curves drawn twice (a DXF imported before such copies were left out, #337) become
        // one, so deleting one in the sketch doesn't leave the other behind.
        let removed = cadrs_core::duplicate_curves::remove(&mut doc);
        if removed > 0 {
            info!("removed {removed} duplicate sketch curve(s) on open");
        }
        // Its sketches as regenerated when it was last edited: an edit regenerates only those
        // whose features above (or they themselves) change.
        cadrs_core::parts::note_regenerated(&doc);
        // The Variable Studios' values, in case the file's copies in its Part Studios and
        // Assemblies are stale (a tab pasted from another document, an older file), then
        // Derived features take their sources' snapshots (neither is an edit).
        cadrs_core::variable_studio::propagate(&mut doc, None);
        cadrs_core::derived::resolve_document(&mut doc);
        cadrs_core::configuration::refresh_copies(&mut doc);
        Self {
            saved: std::sync::Arc::new(doc.clone()),
            opened: doc.clone(),
            fresh: false,
            active: doc.elements.first().map(|e| e.id),
            doc,
            history: History::default(),
            meta: None,
            last_active_index: 0,
            undo_active: Vec::new(),
            redo_active: Vec::new(),
            read_only: None,
            refused: 0,
            remote_author: None,
            locked_tabs: Vec::new(),
            lock_refused: None,
            regenerating: Vec::new(),
        }
    }

    /// A stored document.
    pub fn stored(doc: Document, meta: DocumentMeta) -> Self {
        Self {
            meta: Some(meta),
            ..Self::new(doc)
        }
    }

    pub fn execute(
        &mut self,
        cmd: &dyn cadrs_core::Command,
    ) -> Result<(), cadrs_core::CommandError> {
        if self.read_only.is_some() {
            self.refused += 1;
            return Err(cadrs_core::CommandError::Invalid(READ_ONLY.into()));
        }
        // A tab someone else has open for themselves (`collab::locks`).
        if let cadrs_core::Scope::Element(id) | cadrs_core::Scope::ElementName(id) = cmd.scope()
            && let Some((_, name)) = self.locked_tabs.iter().find(|(e, _)| *e == id)
        {
            self.lock_refused = Some(name.clone());
            return Err(cadrs_core::CommandError::Invalid(format!(
                "{name} has this tab open"
            )));
        }
        self.settle_regeneration();
        self.remember_active_index();
        let before = self.active;
        let (undo0, redo0) = (self.history.undo_len(), self.history.redo_len());
        let r = self.history.execute(&mut self.doc, cmd);
        // Recorded if the undo stack grew or the redo stack was cleared (at the limit the
        // oldest step is dropped, so the length alone can stay the same).
        let recorded = r.is_ok()
            && (self.history.undo_len() != undo0 || (redo0 > 0 && self.history.redo_len() == 0));
        if recorded {
            self.undo_active.push(before);
            self.redo_active.clear();
            let keep = self.history.undo_len();
            if self.undo_active.len() > keep {
                let extra = self.undo_active.len() - keep;
                self.undo_active.drain(..extra);
            }
            // MC2.5: a pending assembly context is created by the first command that references
            // it, in that command's undo step.
            if let Some((studio, context)) =
                cadrs_core::assembly::context::pending_to_commit(&self.doc)
                && self
                    .history
                    .execute(
                        &mut self.doc,
                        &cadrs_core::assembly::context::AddContext { studio, context },
                    )
                    .is_ok()
            {
                // The document has it now (deleting it later must not bring it back).
                cadrs_core::assembly::context::set_pending(self.doc.id, studio, None);
                self.history.squash_element_since(
                    undo0.min(self.history.undo_len()),
                    studio,
                    cmd.label(),
                );
                let keep = self.history.undo_len();
                while self.undo_active.len() < keep {
                    self.undo_active.push(before);
                }
                self.undo_active.truncate(keep);
            }
        }
        self.regenerate_left(recorded);
        self.fix_active();
        r
    }

    /// Joins the last undo step into step `onto` before it ([`History::join_last`]): what
    /// followed from an edit elsewhere (a drawing updated after a driving dimension) undoes
    /// with it.
    pub fn join_last(&mut self, onto: u64) -> bool {
        if !self.history.join_last(onto) {
            return false;
        }
        // The tab to go back to is the earlier step's.
        self.undo_active.pop();
        true
    }

    /// Regenerates in the background the sketches the command just applied left
    /// ([`Regenerating`]), unless that takes no time at all.
    fn regenerate_left(&mut self, recorded: bool) {
        for (element, context) in cadrs_core::parts::take_deferred() {
            let Some(el) = self.doc.element(element) else {
                continue;
            };
            // (After the Variable Studios' variables, as every rebuild of the list sees them.)
            let before: std::sync::Arc<[cadrs_core::Feature]> = el.features_to_build().into();
            let after: std::sync::Arc<(
                std::sync::Mutex<Option<Vec<cadrs_core::Feature>>>,
                std::sync::Condvar,
            )> = Default::default();
            // (No thread to be had: regenerated here and now, as before.)
            let job = (before.clone(), context.clone(), after.clone());
            if cadrs_core::background::spawn("regenerate-sketches", move || {
                regenerate_into(&job.0, &job.1, &job.2);
            })
            .is_err()
            {
                regenerate_into(&before, &context, &after);
            }
            self.regenerating.retain(|r| r.element != element);
            self.regenerating.push(Regenerating {
                element,
                revision: recorded.then(|| self.history.revision()),
                before,
                after,
            });
        }
        // A quick regeneration (sketches on faces near the end of a list built already) goes
        // in at once, as if the command had waited for it.
        self.settle_within(std::time::Duration::from_millis(4));
    }

    /// Whether `element`'s sketches are regenerating in the background ([`Regenerating`]): its
    /// parts are rebuilt once they are in.
    pub fn regenerating(&self, element: ElementId) -> bool {
        self.regenerating.iter().any(|r| r.element == element)
    }

    /// Whether any sketches are regenerating in the background ([`Regenerating`]).
    pub fn is_regenerating(&self) -> bool {
        !self.regenerating.is_empty()
    }

    /// Puts in the document the sketches regenerated in the background that are done
    /// ([`Regenerating`]). Whether any regeneration finished (the document may have changed).
    pub fn take_regenerated(&mut self) -> bool {
        self.settle_within(std::time::Duration::ZERO)
    }

    /// Waits for the sketches regenerating in the background and puts them in the document
    /// ([`Regenerating`]): before anything else changes it.
    pub fn settle_regeneration(&mut self) {
        self.settle_within(std::time::Duration::MAX);
    }

    /// Puts in the regenerations done within `wait` (each). Whether any was.
    fn settle_within(&mut self, wait: std::time::Duration) -> bool {
        let mut any = false;
        let mut i = 0;
        while i < self.regenerating.len() {
            let cell = self.regenerating[i].after.clone();
            let (done, ready) = &*cell;
            // (Waited for only when not done: in a page it ran on this thread, and waiting
            // with a timeout reads the clock, which a page hasn't.)
            let after = done.lock().map_err(drop).and_then(|d| {
                let mut d = if d.is_some() || wait.is_zero() {
                    d
                } else if wait == std::time::Duration::MAX {
                    ready.wait_while(d, |d| d.is_none()).map_err(drop)?
                } else {
                    ready
                        .wait_timeout_while(d, wait, |d| d.is_none())
                        .map_err(drop)?
                        .0
                };
                Ok(d.take())
            });
            // (A poisoned lock: the sketches stay as the command left them.)
            let Ok(after) = after else {
                self.regenerating.remove(i);
                continue;
            };
            let Some(after) = after else {
                i += 1;
                continue;
            };
            let r = self.regenerating.remove(i);
            any = true;
            if cadrs_core::parts::take_regenerated(&mut self.doc, r.element, &r.before, &after)
                && let Some(revision) = r.revision
                && self.history.amend_last(&self.doc, revision)
            {
                // (The others the command left go in the same step.)
                let now = self.history.revision();
                for o in &mut self.regenerating {
                    if o.revision == Some(revision) {
                        o.revision = Some(now);
                    }
                }
            }
        }
        any
    }

    /// A change someone else made, editing together ([`collab`]): `doc` is the document with
    /// it. The undo and redo steps take it in, so undoing one's own edits afterwards leaves
    /// theirs; the History panel records it as `author`'s. Not refused while read-only (a
    /// view-only copy follows the owner's).
    pub fn apply_remote(&mut self, doc: Document, author: &str) {
        self.settle_regeneration();
        if doc == self.doc {
            return;
        }
        let change = cadrs_core::collab::sync::Change::between(&self.doc, &doc);
        self.history.rebase(&change);
        self.doc = doc;
        self.remote_author = Some(author.to_string());
        self.fix_active();
    }

    /// Undoes the last command. Returns its label.
    pub fn undo(&mut self) -> Option<String> {
        if self.read_only.is_some() {
            self.refused += 1;
            return None;
        }
        self.settle_regeneration();
        self.remember_active_index();
        let current = self.active;
        let r = self.history.undo(&mut self.doc);
        if r.is_some() {
            if let Some(Some(before)) = self.undo_active.pop()
                && self.doc.element(before).is_some()
            {
                self.active = Some(before);
            }
            self.redo_active.push(current);
        }
        self.fix_active();
        r
    }

    /// Redoes the last undone command. Returns its label.
    pub fn redo(&mut self) -> Option<String> {
        if self.read_only.is_some() {
            self.refused += 1;
            return None;
        }
        self.settle_regeneration();
        self.remember_active_index();
        let current = self.active;
        let r = self.history.redo(&mut self.doc);
        if r.is_some() {
            if let Some(Some(after)) = self.redo_active.pop()
                && self.doc.element(after).is_some()
            {
                self.active = Some(after);
            }
            self.undo_active.push(current);
        }
        self.fix_active();
        r
    }

    /// Merges the undo steps above the first `mark` into one called `label` (see
    /// [`History::squash_since`]), keeping the per-step active tabs in step.
    pub fn squash_since(&mut self, mark: usize, label: impl Into<String>) -> bool {
        let first = self.undo_active.get(mark).copied().flatten();
        if !self.history.squash_since(mark, label) {
            return false;
        }
        self.undo_active.truncate(mark);
        if self.history.undo_len() > mark {
            self.undo_active.push(first.or(self.active));
        }
        self.redo_active.clear();
        true
    }

    /// Merges the steps above `mark` that edit `element`'s contents into one step called
    /// `label` (see [`History::squash_element_since`]); other steps (renames, new tabs) stay.
    pub fn squash_element_since(
        &mut self,
        mark: usize,
        element: ElementId,
        label: impl Into<String>,
    ) {
        let (idx, pushed) = self.history.squash_element_since(mark, element, label);
        let first = idx
            .first()
            .and_then(|i| self.undo_active.get(*i).copied().flatten());
        for i in idx.iter().rev() {
            if *i < self.undo_active.len() {
                self.undo_active.remove(*i);
            }
        }
        if pushed {
            self.undo_active.push(first.or(self.active));
        }
        self.redo_active.clear();
    }

    /// Reverts and forgets the steps above `mark` that edit `element`'s contents (see
    /// [`History::discard_element_since`]); other steps stay.
    pub fn discard_element_since(&mut self, mark: usize, element: ElementId) {
        let idx = self
            .history
            .discard_element_since(&mut self.doc, mark, element);
        for i in idx.iter().rev() {
            if *i < self.undo_active.len() {
                self.undo_active.remove(*i);
            }
        }
        self.redo_active.clear();
        self.fix_active();
    }

    /// Drops the undo steps above the first `mark` (the document already reverted them) and
    /// the redo stack.
    pub fn discard_since(&mut self, mark: usize) {
        self.history.discard_since(mark);
        self.undo_active.truncate(mark);
        self.redo_active.clear();
    }

    /// The selected tab.
    pub fn active_element(&self) -> Option<&Element> {
        self.active
            .and_then(|id| self.doc.element(id))
            .or_else(|| self.doc.elements.first())
    }

    /// Selects `id` if it exists.
    pub fn set_active(&mut self, id: ElementId) {
        if self.doc.element(id).is_some() && self.active != Some(id) {
            self.active = Some(id);
        }
    }

    /// If the active tab went away (deleted, or its creation undone), selects the tab that took
    /// its place, like Onshape.
    fn fix_active(&mut self) {
        if self.active.is_some_and(|id| self.doc.element(id).is_some()) {
            return;
        }
        let i = self
            .last_active_index
            .min(self.doc.elements.len().saturating_sub(1));
        self.active = self.doc.elements.get(i).map(|e| e.id);
    }

    /// Remembers the active tab's position, so [`Self::fix_active`] can pick its neighbor.
    fn remember_active_index(&mut self) {
        if let Some(i) = self.active.and_then(|id| self.doc.element_index(id)) {
            self.last_active_index = i;
        }
    }

    /// P3E.4: opens another workspace's state `doc` with its own undo and redo `undo` (empty
    /// the first time), and returns this workspace's. The active tab stays if it's there. The
    /// document file follows on the next save.
    pub fn switch_workspace(&mut self, doc: Document, undo: WorkspaceUndo) -> WorkspaceUndo {
        self.settle_regeneration();
        self.remember_active_index();
        let old = WorkspaceUndo {
            history: std::mem::replace(&mut self.history, undo.history),
            undo_active: std::mem::replace(&mut self.undo_active, undo.undo_active),
            redo_active: std::mem::replace(&mut self.redo_active, undo.redo_active),
        };
        self.doc = doc;
        self.fix_active();
        old
    }

    /// Saves the document and its metadata now (a workspace switch: the file holds the open
    /// workspace and the metadata its name), without touching the modified time.
    pub fn save_now(&mut self, store: &Store) -> Result<(), cadrs_core::StoreError> {
        self.settle_regeneration();
        let Some(meta) = &self.meta else {
            return Ok(());
        };
        store.save(&self.doc, meta)?;
        self.saved = std::sync::Arc::new(self.doc.clone());
        Ok(())
    }

    /// True if the document changed since it was opened.
    pub fn changed_since_open(&self) -> bool {
        self.doc != self.opened
    }

    /// True if `doc` (read from the store) is the document as this session last loaded or saved
    /// it; false when it was changed elsewhere since (a re-import while it was open).
    pub fn is_last_saved(&self, doc: &Document) -> bool {
        *self.saved == *doc
    }

    /// True if the document changed since it was last saved.
    pub fn is_dirty(&self) -> bool {
        self.meta.is_some() && self.doc != *self.saved
    }

    /// Saves the document if it changed since the last save.
    pub fn save_if_changed(
        &mut self,
        store: &Store,
        now: Timestamp,
        user: &str,
    ) -> Result<(), cadrs_core::StoreError> {
        self.settle_regeneration();
        let Some(meta) = &mut self.meta else {
            return Ok(());
        };
        if self.doc == *self.saved {
            return Ok(());
        }
        meta.modified = now;
        meta.modified_by = user.to_string();
        store.save(&self.doc, meta)?;
        self.saved = std::sync::Arc::new(self.doc.clone());
        Ok(())
    }

    /// [`Self::save_if_changed`] written in the background ([`Store::save_in_background`]):
    /// only a copy of the document made here (a big document's text took a frame a tenth of a
    /// second). Errors are printed.
    pub fn save_if_changed_in_background(&mut self, store: &Store, now: Timestamp, user: &str) {
        self.settle_regeneration();
        let Some(meta) = &mut self.meta else {
            return;
        };
        if self.doc == *self.saved {
            return;
        }
        meta.modified = now;
        meta.modified_by = user.to_string();
        self.saved = std::sync::Arc::new(self.doc.clone());
        store.save_in_background(self.saved.clone(), meta.clone());
    }
}

pub struct CadrsAppPlugin;

impl Plugin for CadrsAppPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<DocumentStore>() {
            let root = std::env::var_os("CADRS_DATA_DIR")
                .map(std::path::PathBuf::from)
                .or_else(Store::default_root)
                .unwrap_or_else(|| std::path::PathBuf::from("cadrs-documents"));
            app.insert_resource(DocumentStore(Store::new(root)));
        }
        if !app.world().contains_resource::<AppClock>() {
            app.insert_resource(AppClock::system());
        }
        if !app.world().contains_resource::<UserProfile>() {
            app.insert_resource(UserProfile::system());
        }
        // Feature flags on for this run (`CADRS_FEATURE_FLAGS`), besides a scenario's.
        let env = feature_flags::RunFeatureFlags::from_env().0;
        let mut run = app
            .world_mut()
            .get_resource_or_insert_with(feature_flags::RunFeatureFlags::default);
        run.0.social |= env.social;
        app.init_state::<AppState>()
            .add_sub_state::<sketch::PartStudioMode>()
            .add_plugins((
                sketch::SketchPlugin,
                sketch_tools::SketchToolsPlugin,
                sketch_draw::SketchDrawPlugin,
                sketch_constrain::SketchConstrainPlugin,
                sketch_dimension::SketchDimensionPlugin,
                viewport::ViewportPlugin,
                view_cube::ViewCubePlugin,
                thumbnail::ThumbnailPlugin,
                landing::LandingPlugin,
                document::DocumentPlugin,
                gallery::GalleryPlugin,
                tool_input::ToolInputPlugin,
                cursor::AppCursorPlugin,
                shortcuts::ShortcutsPlugin,
                script::ScriptPlugin,
            ))
            .add_plugins(sketch3d_mode::Sketch3dModePlugin)
            .add_plugins((
                spacemouse::SpaceMousePlugin,
                walk::WalkPlugin,
                awake::AwakePlugin,
                help::HelpPlugin,
            ))
            .add_plugins(top_bar::TopBarPlugin)
            .add_plugins(part_folders::PartFoldersPlugin)
            .add_plugins((
                rebuild_indicator::RebuildIndicatorPlugin,
                rebuild_rows::RebuildRowsPlugin,
                accept::AcceptPlugin,
                frame_stats::FrameStatsPlugin,
                frame_profile::FrameProfilePlugin,
                debug_tools::DebugToolsPlugin,
                collab::CollabPlugin,
                update::UpdatePlugin,
                github::GitHubPlugin,
                notifications::NotificationsPlugin,
                network::NetworkPlugin,
                compute::ComputePlugin,
                identity::IdentityPlugin,
                app_menu::AppMenuPlugin,
                crash::CrashPlugin,
            ))
            .add_plugins((
                parts::PartsPlugin,
                parts_list::PartsListPlugin,
                boolean::BooleanPlugin,
                composite_ui::CompositeUiPlugin,
                mass_props::MassPropsPlugin,
                extrude::ExtrudePlugin,
                revolve::RevolvePlugin,
                region_select::RegionSelectPlugin,
                selection_readout::SelectionReadoutPlugin,
                sketch_edit_tools::SketchEditToolsPlugin,
                sketch_entity_tools::SketchEntityToolsPlugin,
                sketch_modify_tools::SketchModifyToolsPlugin,
                sketch_links::SketchLinksPlugin,
                sketch_text::SketchTextPlugin,
                viewport_menu::ViewportMenuPlugin,
            ))
            .add_plugins((
                sketch_diagnostics::SketchDiagnosticsPlugin,
                feature_menu::FeatureMenuPlugin,
                sketch_pattern::SketchPatternPlugin,
                sketch_pattern_labels::SketchPatternLabelsPlugin,
            ))
            // P3I.6: the flat pattern export and the sketch's Insert DXF or DWG.
            .add_plugins((
                flat_export_dialog::FlatExportDialogPlugin,
                sketch_dxf::SketchDxfPlugin,
                flat_ui::FlatUiPlugin,
            ))
            .add_plugins((
                history_panel::HistoryPlugin,
                workspaces::WorkspacesPlugin,
                repair::RepairPlugin,
                replace_reference::ReplaceReferencePlugin,
                configuration_ui::ConfigurationPlugin,
                config_table::ConfigTablePlugin,
            ))
            .add_plugins((
                appearance::AppearancePlugin,
                side_panel::SidePanelPlugin,
                cut_list::CutListPlugin,
                material_dialog::MaterialDialogPlugin,
                applied::AppliedPlugin,
                sheetmetal_features_ui::SheetMetalFeaturesPlugin,
                feature_folders::FeatureFoldersPlugin,
                feature_list::FeatureListPlugin,
                search_tools::SearchToolsPlugin,
                plane_display::PlaneDisplayPlugin,
                create_selection::CreateSelectionPlugin,
                pattern::PatternPlugin,
                export_dialog::ExportDialogPlugin,
                assembly::AssemblyPlugin,
                properties_dialog::PropertiesDialogPlugin,
            ))
            .add_plugins((
                linked::LinkedPlugin,
                reference_manager::ReferenceManagerPlugin,
                linked_session::LinkedSessionPlugin,
                move_document::MoveDocumentPlugin,
                derived_ui::DerivedPlugin,
            ))
            .add_plugins((
                measure::MeasurePlugin,
                view_options::ViewOptionsPlugin,
                section_view::SectionViewPlugin,
                drawing_sections::DrawingSectionsPlugin,
                hidden_edges::HiddenEdgesPlugin,
                sheetmetal_p3i9_ui::Sm9Plugin,
            ))
            // P3I.3: the Sheet metal table and flat view, and the Modify joint dialog.
            .add_plugins((
                sheetmetal_table::SheetMetalTablePlugin,
                sheetmetal_joint_ui::ModifyJointUiPlugin,
            ))
            .add_plugins(sheetmetal_tools_ui::SheetMetalToolsPlugin)
            .add_plugins((
                tab_folders::TabFoldersPlugin,
                tab_preview::TabPreviewPlugin,
                analysis::AnalysisPlugin,
                preferences_ui::PreferencesPlugin,
                gestures::GesturesPlugin,
                manipulator::ManipulatorPlugin,
            ))
            .add_plugins((
                variables_ui::VariablesPlugin,
                node_view::NodeViewPlugin,
                hide_key::HideKeyPlugin,
                rename_key::RenameKeyPlugin,
                tool_demo::ToolDemoPlugin,
                scale_ui::ScalePlugin,
                threads_ui::ThreadsPlugin,
                export_image::ExportImagePlugin,
                machine_form::MachineFormPlugin,
            ))
            .add_plugins(native_document::NativeDocumentPlugin)
            .add_plugins(tab_clipboard::TabClipboardPlugin)
            .add_plugins((
                import_dialog::ImportDialogPlugin,
                import_file::ImportFilePlugin,
                solidworks_import::SolidWorksImportPlugin,
                picture::PicturePlugin,
                file_drop::FileDropPlugin,
                drop_import::DropImportPlugin,
                image_dialog::ImageDialogPlugin,
                app_icon::AppIconPlugin,
                window_title::WindowTitlePlugin,
            ))
            .init_resource::<ExportDirOverride>()
            .init_resource::<areas::Areas>()
            .init_resource::<drawing_area::DrawingShown>()
            .init_resource::<eda_area::Eda2d>()
            .init_resource::<eda_area::EdaUi>()
            .init_resource::<eda_area::EdaPointer>()
            .init_resource::<eda_area::EdaShown>()
            .init_resource::<eda_area::BoardEditing>()
            // A long menu that has to be capped keeps clear of the tab strip (Final part 3:
            // `course_asm_triad` 08, `course_asm_std_bulk_edit` 02).
            .insert_resource(cadrs_ui::menu::MenuInsets {
                top: 0.0,
                bottom: cadrs_ui::Theme::default().tab_bar_height,
            })
            .add_systems(
                Startup,
                (
                    apply_start_state,
                    flush_deleted,
                    set_document_loader,
                    open_at_start.after(apply_start_state),
                    quick_start.after(open_at_start),
                ),
            );
        #[cfg(not(target_arch = "wasm32"))]
        app.add_plugins((mcp::McpPlugin, mcp_button::McpButtonPlugin));
    }

    fn finish(&self, app: &mut App) {
        no_fixed_timestep(app);
    }
}

/// Gizmo groups without the fixed timestep, which is off ([`no_fixed_timestep`]).
pub trait GizmoGroups {
    /// Like `init_gizmo_group`, without the systems that carry the group's gizmos over from the
    /// fixed timestep's schedules (one a frame for each of 70 groups, carrying nothing).
    fn gizmo_group<C: bevy::gizmos::config::GizmoConfigGroup>(&mut self) -> &mut Self;
}

impl GizmoGroups for App {
    fn gizmo_group<C: bevy::gizmos::config::GizmoConfigGroup>(&mut self) -> &mut Self {
        use bevy::ecs::schedule::ScheduleCleanupPolicy::RemoveSystemsOnly;
        use bevy::gizmos::{clear_gizmo_context, collect_requested_gizmos, propagate_gizmos};
        use bevy::time::Fixed;
        self.init_gizmo_group::<C>();
        let _ = self.remove_systems_in_set(Last, propagate_gizmos::<C, Fixed>, RemoveSystemsOnly);
        let _ = self.remove_systems_in_set(
            FixedFirst,
            clear_gizmo_context::<C, Fixed>,
            RemoveSystemsOnly,
        );
        let _ = self.remove_systems_in_set(
            FixedLast,
            collect_requested_gizmos::<C, Fixed>,
            RemoveSystemsOnly,
        );
        self
    }
}

/// Turns Bevy's fixed timestep off: nothing of ours runs on it, yet every frame ran two systems
/// per gizmo group (over 140) to set their buffers aside around it, and it ran its schedules
/// whenever its step came round.
fn no_fixed_timestep(app: &mut App) {
    use bevy::app::RunFixedMainLoopSystems as Fixed;
    use bevy::ecs::schedule::ScheduleCleanupPolicy;
    for set in [
        Fixed::BeforeFixedMainLoop,
        Fixed::FixedMainLoop,
        Fixed::AfterFixedMainLoop,
    ] {
        // (Not there in tests without Bevy's time plugin.)
        let _ = app.remove_systems_in_set(
            RunFixedMainLoop,
            set,
            ScheduleCleanupPolicy::RemoveSystemsOnly,
        );
    }
    // Messages are kept until a fixed step has run, for its systems to see them; with none,
    // they go after two frames.
    if let Some(mut r) = app
        .world_mut()
        .get_resource_mut::<bevy::ecs::message::MessageRegistry>()
    {
        r.should_update = bevy::ecs::message::ShouldUpdateMessages::Always;
    }
}

/// Permanently deleted documents are kept aside during a session so undo works; they are
/// removed for good the next time the app starts.
/// Derived features load other documents from the store (Onshape import).
fn set_document_loader(store: Res<DocumentStore>) {
    cadrs_core::derived::set_document_loader(Some(cadrs_core::derived::store_loader(
        store.0.clone(),
    )));
    cadrs_core::rebuild::process::set_documents(Some(store.0.root().to_path_buf()));
}

fn flush_deleted(store: Res<DocumentStore>) {
    if let Err(e) = store.0.flush_deleted() {
        warn!("cannot remove deleted documents: {e}");
    }
}

fn open_at_start(world: &mut World) {
    if let Some(OpenAtStart(path)) = world.remove_resource::<OpenAtStart>() {
        // Anything that isn't a model, drawing or picture is taken for a native document (a
        // `.cadrs` export, or a store's bare `document.ron`), as it always was.
        match drop_import::DropKind::of_path(&path) {
            Some(drop_import::DropKind::Native) | None => native_document::import(world, &path),
            Some(_) => drop_import::dropped(world, vec![path]),
        }
    }
}

fn quick_start(world: &mut World) {
    // A scenario's start, or a document opened by name, comes first.
    if world.remove_resource::<QuickStart>().is_none()
        || world.contains_resource::<StartState>()
        || world.contains_resource::<ActiveDocument>()
    {
        return;
    }
    landing::quick_start(world);
}

fn apply_start_state(
    start: Option<Res<StartState>>,
    mut next: ResMut<NextState<AppState>>,
    mut commands: Commands,
) {
    let Some(start) = start else {
        return;
    };
    match AppState::from_name(&start.0) {
        Some(AppState::Document) => {
            commands.insert_resource(ActiveDocument::new(Document::new("Untitled document")));
            next.set(AppState::Document);
        }
        Some(s) => next.set(s),
        None => warn!("unknown start state {:?}", start.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::commands::{AddElement, DeleteElement, NewElementKind};

    #[test]
    fn undoing_a_tab_delete_reactivates_the_tab() {
        let mut d = ActiveDocument::new(Document::new("Doc"));
        let asm = d.doc.elements[1].id;
        d.set_active(asm);
        d.execute(&DeleteElement { id: asm }).unwrap();
        assert_ne!(d.active, Some(asm));
        d.undo();
        assert_eq!(d.active, Some(asm));
        // Redo deletes it again and moves to its neighbor.
        d.redo();
        assert!(d.active.is_some() && d.active != Some(asm));
    }

    /// P3G.3 (DV1.9): a linked document opened read-only refuses every edit, undo and redo, and
    /// counts the refusals; the document is unchanged.
    #[test]
    fn a_read_only_document_refuses_edits() {
        let mut d = ActiveDocument::new(Document::new("Doc"));
        let ps = d.doc.elements[0].id;
        d.read_only = Some("V1 of Doc".into());
        let before = d.doc.clone();
        let r = d.execute(&AddElement {
            id: ElementId::new(),
            kind: NewElementKind::Assembly,
            name: None,
            after: Some(ps),
        });
        assert_eq!(r.unwrap_err().to_string(), READ_ONLY);
        assert!(d.execute(&DeleteElement { id: ps }).is_err());
        assert_eq!(d.undo(), None);
        assert_eq!(d.redo(), None);
        assert_eq!(d.refused, 4);
        assert_eq!(d.doc, before, "unchanged");
        assert!(!d.is_dirty());
        // Switching tabs is allowed.
        let asm = d.doc.elements[1].id;
        d.set_active(asm);
        assert_eq!(d.active, Some(asm));
    }

    #[test]
    fn undoing_a_create_goes_back_to_the_previous_tab() {
        let mut d = ActiveDocument::new(Document::new("Doc"));
        let ps = d.doc.elements[0].id;
        let id = ElementId::new();
        d.execute(&AddElement {
            id,
            kind: NewElementKind::Assembly,
            name: None,
            after: Some(ps),
        })
        .unwrap();
        d.set_active(id);
        d.undo();
        assert_eq!(d.active, Some(ps));
        d.redo();
        assert_eq!(d.active, Some(id));
    }
}
