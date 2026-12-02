//! P3D.3: a document's persisted history (IR5.6, X7; shared with T7, T9, TD12).
//!
//! Every committed change of a document is appended to its [`HistoryLog`]: when and by whom,
//! the tab and feature it touched and what was done to it ("Conrod :: Edit : Sketch 2"), and a
//! [`Delta`] that turns the state before it into the state after it. Every
//! [`SNAPSHOT_EVERY`] entries a full copy of the document is kept as well, so any past state
//! is rebuilt from the nearest copy before it and at most that many deltas
//! ([`HistoryLog::state_at`]).
//!
//! - The log is **append-only**: undo, redo and Restore are changes like any other and add
//!   entries of their own. [`RestoreDocument`] is the command Restore runs (a whole-document
//!   step, so it is undone as one).
//! - Entry 0 is **Start**: the document as it was when the log began (created, opened for the
//!   first time with this version of cadrs, or the oldest state kept when it was last
//!   compacted), always with a full copy.
//! - It is stored next to the document, in `<store>/<id>/history.ron`
//!   ([`HistoryLog::save`], [`HistoryLog::load`]).
//! - **Versions** (P3D.3, T7, TD12.2): a [`Version`] is a named, immutable pointer to an entry
//!   (a name, an optional description, when and by whom). [`HistoryLog::create_version`] makes
//!   one at the current entry; [`HistoryLog::document_at_version`] is the document it stands
//!   for (Drawings' "Change to version" and views of a version use it). The log is
//!   append-only, so a version's state never changes.
//! - **Last healthy regeneration** (P3D.4, IR3.3): the rebuild notes, per feature, the last
//!   entry at which the feature regenerated without error ([`HistoryLog::note_healthy`]);
//!   "Edit healthy moment" shows the Part Studio at that entry.
//!
//! - **Workspaces** (P3E.4, TD12.4–TD12.7): Main and the **branches** made from a version
//!   ([`HistoryLog::branch`]). Each has its own changes (a [`Track`]); the log's own entries are
//!   the **current** workspace's (the one the document file holds), the others are kept aside
//!   until [`HistoryLog::switch_to`] swaps them in. A branch starts as an exact copy of its
//!   version, so its elements, features and part ids are the same as Main's. Versions belong to
//!   the workspace they were made in ([`Version::workspace`]). A log without branches (every
//!   log before P3E.4) is Main only and is written exactly as before.
//!
//! - **Closing the document compacts it** ([`HistoryLog::compact`]): the changes are for the
//!   History panel while the document is open; once it is closed only the entries versions
//!   point at and each workspace's last are kept, and the oldest of them becomes Start.
//!
//! Commands are applied through snapshots (see [`crate::command`]), not replayed, so a delta
//! is the element contents a change produced rather than the command: replaying a delta can
//! never come out differently from the original change.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::command::{Command, CommandError, Scope};
use crate::document::{Document, Element, ElementKind, Feature};
use crate::ids::{DocumentId, ElementId, FeatureId};
use crate::library::Timestamp;
use crate::store::{Store, StoreError};

mod compact;
mod workspaces;
pub(crate) mod writer;
use workspaces::Track;
pub use workspaces::{MAIN_NAME, Workspace, WorkspaceId};
pub use writer::flush as flush_saves;

/// A full copy of the document is kept every this many entries.
pub const SNAPSHOT_EVERY: usize = 16;

/// The file the log is stored in, in the document's directory.
pub const HISTORY_FILE: &str = "history.ron";

/// The current `history.ron` schema version: 2 stores a Part Studio's changes as
/// [`StudioPatch`]es (only the features that changed). Version 1 logs (whole elements only)
/// still read, and are rewritten as version 2 when loaded ([`HistoryLog::load_path`]).
pub const HISTORY_VERSION: u32 = 2;

/// What one change did to the document: the new contents of the elements it changed or
/// added, the new list of elements when that changed, and the rest of the document (name,
/// units, libraries, …) when that changed. A Part Studio that was there before is a
/// [`StudioPatch`] rather than a whole copy (its features are most of a document, and a change
/// usually touches one of them).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    /// The document without its elements, if anything but the elements changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<Box<Document>>,
    /// The ids of the elements in order, if elements were added, removed or reordered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<ElementId>>,
    /// The elements whose contents or name changed, and the new ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<Element>,
    /// The Part Studios that changed, as patches of their state before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub studios: Vec<StudioPatch>,
}

/// The change to a Part Studio: its features that changed or were added, their order when that
/// changed, and the rest of the element (name, parts, appearances, folders, …) when that changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudioPatch {
    pub id: ElementId,
    /// The element with no features, if anything but its features changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<Box<Element>>,
    /// The ids of the features in order, if features were added, removed or reordered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<Vec<FeatureId>>,
    /// The features whose contents changed, and the new ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<Feature>,
}

impl StudioPatch {
    /// The change from Part Studio `before` to Part Studio `after` (same id).
    fn between(before: &Element, after: &Element) -> Self {
        let shell = (shell_of(before) != shell_of(after)).then(|| Box::new(shell_of(after)));
        let ids = |e: &Element| e.features().iter().map(|f| f.id).collect::<Vec<_>>();
        let order = (ids(before) != ids(after)).then(|| ids(after));
        // Each feature before by its id (the first with it).
        let mut was: std::collections::HashMap<FeatureId, &Feature> = Default::default();
        for f in before.features() {
            was.entry(f.id).or_insert(f);
        }
        let features = after
            .features()
            .iter()
            .filter(|f| was.get(&f.id).copied() != Some(*f))
            .cloned()
            .collect();
        Self {
            id: after.id,
            shell,
            order,
            features,
        }
    }

    /// Applies the change to `element` (the Part Studio it was made from).
    fn apply(&self, element: &mut Element) {
        let mut old = element
            .features_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        if let Some(shell) = &self.shell {
            *element = (**shell).clone();
        }
        let order = self
            .order
            .clone()
            .unwrap_or_else(|| old.iter().map(|f| f.id).collect());
        let mut features = Vec::with_capacity(order.len());
        for id in order {
            if let Some(f) = self.features.iter().find(|f| f.id == id) {
                features.push(f.clone());
            } else if let Some(i) = old.iter().position(|f| f.id == id) {
                features.push(old.swap_remove(i));
            }
        }
        if let Some(fs) = element.features_mut() {
            *fs = features;
        }
    }
}

/// A Part Studio without its features.
fn shell_of(e: &Element) -> Element {
    // (Field by field, the features left out rather than copied and dropped: a Part Studio's
    // features are most of a document. Every field named, so a new one isn't missed.)
    let Element {
        id,
        name,
        kind,
        assembly,
        contexts,
        open_context,
        simulation,
        named_views,
        studio_variables,
        configuration,
        configured_sources,
    } = e;
    let kind = match kind {
        ElementKind::PartStudio {
            features: _,
            parts,
            part_folders,
            sketch_visibility,
            hidden_planes,
            appearances,
            curve_appearances,
            folders,
            suppressed,
            rollback,
            node_layout,
        } => ElementKind::PartStudio {
            features: Vec::new(),
            node_layout: node_layout.clone(),
            parts: parts.clone(),
            part_folders: part_folders.clone(),
            sketch_visibility: sketch_visibility.clone(),
            hidden_planes: *hidden_planes,
            appearances: appearances.clone(),
            curve_appearances: curve_appearances.clone(),
            folders: folders.clone(),
            suppressed: suppressed.clone(),
            rollback: *rollback,
        },
        other => other.clone(),
    };
    Element {
        id: *id,
        name: name.clone(),
        kind,
        assembly: assembly.clone(),
        contexts: contexts.clone(),
        open_context: *open_context,
        simulation: simulation.clone(),
        named_views: named_views.clone(),
        studio_variables: studio_variables.clone(),
        configuration: configuration.clone(),
        configured_sources: configured_sources.clone(),
    }
}

fn is_studio(e: &Element) -> bool {
    matches!(e.kind, ElementKind::PartStudio { .. })
}

impl Delta {
    /// The change from `before` to `after`.
    pub fn between(before: &Document, after: &Document) -> Self {
        let head = (head_of(before) != head_of(after)).then(|| Box::new(head_of(after)));
        let ids = |d: &Document| d.elements.iter().map(|e| e.id).collect::<Vec<_>>();
        let order = (ids(before) != ids(after)).then(|| ids(after));
        let mut elements = Vec::new();
        let mut studios = Vec::new();
        for e in &after.elements {
            match before.elements.iter().find(|b| b.id == e.id) {
                Some(b) if b == e => {}
                Some(b) if is_studio(b) && is_studio(e) => studios.push(StudioPatch::between(b, e)),
                _ => elements.push(e.clone()),
            }
        }
        Self {
            head,
            order,
            elements,
            studios,
        }
    }

    /// True if it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.head.is_none()
            && self.order.is_none()
            && self.elements.is_empty()
            && self.studios.is_empty()
    }

    /// Applies the change to `doc` (the state it was made from).
    pub fn apply(&self, doc: &mut Document) {
        if let Some(h) = &self.head {
            let elements = std::mem::take(&mut doc.elements);
            *doc = (**h).clone();
            doc.elements = elements;
        }
        let order: Vec<ElementId> = self
            .order
            .clone()
            .unwrap_or_else(|| doc.elements.iter().map(|e| e.id).collect());
        let mut old: Vec<Element> = std::mem::take(&mut doc.elements);
        for id in order {
            if let Some(e) = self.elements.iter().find(|e| e.id == id) {
                doc.elements.push(e.clone());
            } else if let Some(i) = old.iter().position(|e| e.id == id) {
                let mut e = old.swap_remove(i);
                if let Some(p) = self.studios.iter().find(|p| p.id == id) {
                    p.apply(&mut e);
                }
                doc.elements.push(e);
            }
        }
    }
}

/// The document without its elements.
fn head_of(doc: &Document) -> Document {
    // (Field by field, the elements left out rather than copied and dropped. Every field named,
    // so a new one isn't missed.)
    let Document {
        id,
        name,
        elements: _,
        units,
        custom_colors,
        material_libraries,
        standard_content,
        configured,
        properties,
        linked,
        moved,
        tab_tree,
    } = doc;
    Document {
        id: *id,
        name: name.clone(),
        elements: Vec::new(),
        units: *units,
        custom_colors: custom_colors.clone(),
        material_libraries: material_libraries.clone(),
        standard_content: standard_content.clone(),
        configured: configured.clone(),
        properties: properties.clone(),
        linked: linked.clone(),
        moved: moved.clone(),
        tab_tree: tab_tree.clone(),
    }
}

/// A stable hash of a document's contents (its RON text), to check a rebuilt state.
pub fn document_hash(doc: &Document) -> u64 {
    // The text's bytes hashed as they are written (`cadrs_kernel::naming::stable_hash` of
    // them), without the text being kept: a big assembly's is hundreds of megabytes.
    struct Hashed(u64);
    impl std::fmt::Write for Hashed {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            for b in s.bytes() {
                self.0 ^= b as u64;
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
            Ok(())
        }
    }
    let mut hashed = Hashed(0xcbf2_9ce4_8422_2325);
    match ron::Options::default().to_writer(&mut hashed, doc) {
        Ok(()) => hashed.0,
        Err(_) => cadrs_kernel::naming::stable_hash(b""),
    }
}

/// An entry's [`document_hash`], worked out on another thread when the entry is recorded (a big
/// document's text takes tens of milliseconds to make, too long for the frame of an edit):
/// [`Self::get`] waits for it. Saved and compared as the number.
#[derive(Clone)]
pub struct EntryHash(Arc<std::sync::OnceLock<u64>>);

impl EntryHash {
    /// A hash known already.
    pub fn of(hash: u64) -> Self {
        Self(Arc::new(std::sync::OnceLock::from(hash)))
    }

    /// `doc`'s, worked out on a thread of its own (in a page, at once).
    fn later(doc: Arc<Document>) -> Self {
        let cell: Arc<std::sync::OnceLock<u64>> = Arc::default();
        let (to, of) = (cell.clone(), doc.clone());
        if crate::background::spawn("history-hash", move || {
            let _ = to.set(document_hash(&of));
        })
        .is_err()
        {
            let _ = cell.set(document_hash(&doc));
        }
        Self(cell)
    }

    /// The hash (waiting for it, if it is still being worked out).
    pub fn get(&self) -> u64 {
        *self.0.wait()
    }
}

impl PartialEq for EntryHash {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl std::fmt::Debug for EntryHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

impl Serialize for EntryHash {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(self.get())
    }
}

impl<'de> Deserialize<'de> for EntryHash {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        u64::deserialize(d).map(Self::of)
    }
}

/// One change in the log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub time: Timestamp,
    pub user: String,
    /// The tab it changed (the first, if several) and its name then.
    #[serde(default)]
    pub element: Option<ElementId>,
    #[serde(default)]
    pub element_name: String,
    /// "Insert", "Edit", "Delete", "Rename", "Undo", "Redo", "Restore", … ("Start" for entry 0).
    pub action: String,
    /// The feature it changed, if one, and its name then.
    #[serde(default)]
    pub feature: Option<FeatureId>,
    #[serde(default)]
    pub feature_name: String,
    /// What the history panel shows: "Conrod :: Edit : Sketch 2".
    pub label: String,
    /// [`document_hash`] of the state after it.
    pub hash: EntryHash,
    /// Shared by copies of the log (a copy is made for every save in the background).
    pub delta: Arc<Delta>,
}

/// A version's id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VersionId(pub uuid::Uuid);

impl VersionId {
    pub fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

impl Default for VersionId {
    fn default() -> Self {
        Self::new()
    }
}

/// A named, immutable pointer to a history entry (P3D.3). Its fields are read through its
/// methods: nothing changes a version once made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Version {
    id: VersionId,
    name: String,
    #[serde(default)]
    description: String,
    entry: usize,
    time: Timestamp,
    user: String,
    /// Made by Update all references in an intermediate document (P3G.2, ER4.5, ER4.7), not by
    /// the user.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    auto: bool,
    /// The workspace it was made in (P3E.4; Main for every version before).
    #[serde(default, skip_serializing_if = "WorkspaceId::is_main")]
    workspace: WorkspaceId,
}

impl Version {
    /// The workspace it was made in (P3E.4): its entry is one of that workspace's.
    pub fn workspace(&self) -> WorkspaceId {
        self.workspace
    }
    /// Made automatically by Update all references (ER4.7).
    pub fn auto(&self) -> bool {
        self.auto
    }
    pub fn id(&self) -> VersionId {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn description(&self) -> &str {
        &self.description
    }
    /// The history entry it points at.
    pub fn entry(&self) -> usize {
        self.entry
    }
    pub fn time(&self) -> Timestamp {
        self.time
    }
    pub fn user(&self) -> &str {
        &self.user
    }
}

/// A feature's last healthy regeneration: the entry after which it last built without error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthyMark {
    pub element: ElementId,
    pub feature: FeatureId,
    pub entry: usize,
}

/// A document's history (see the module docs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryLog {
    pub version: u32,
    pub document: DocumentId,
    /// Recorded entries never change (their RON is kept for the next save, see [`RonCache`]).
    pub entries: Vec<LogEntry>,
    /// Full copies: (entry index, the state after it). Entry 0 always has one.
    snapshots: Vec<(usize, Arc<Document>)>,
    #[serde(default)]
    pub healthy: Vec<HealthyMark>,
    /// The versions, oldest first.
    #[serde(default)]
    versions: Vec<Version>,
    /// P3E.4: the workspace whose changes `entries` are (and whose state the document file
    /// holds); Main unless a branch was last opened.
    #[serde(default, skip_serializing_if = "WorkspaceId::is_main")]
    current: WorkspaceId,
    /// P3E.4: the branches, oldest first (Main is implied).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    workspaces: Vec<Workspace>,
    /// P3E.4: the changes of every workspace but the current one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parked: Vec<Track>,
    /// The current state (the last entry's), kept so appending doesn't rebuild it.
    #[serde(skip)]
    head: Option<Arc<Document>>,
    /// Read from an older schema and rewritten in memory: save it to keep the new form.
    #[serde(skip)]
    upgraded: bool,
    /// The RON of the entries and full copies already written (see [`RonCache`]).
    #[serde(skip)]
    ron: RonCache,
}

/// The RON text of each entry and full copy the log was last saved with, so saving a long log
/// only serializes what changed since: entries and full copies never change once recorded, and
/// serializing them all again took 1.6 s for a 200 MB log on every change. Each piece is kept
/// with the key of its entry (its time, hash and label) and only reused while that entry is
/// still there (a workspace switch swaps them all).
#[derive(Default)]
struct RonCache(Arc<Mutex<RonPieces>>);

#[derive(Default)]
struct RonPieces {
    entries: Vec<(EntryKey, Box<ron::value::RawValue>)>,
    snapshots: Vec<((usize, EntryKey), Box<ron::value::RawValue>)>,
}

#[derive(PartialEq)]
struct EntryKey(Timestamp, u64, String);

impl EntryKey {
    fn of(e: &LogEntry) -> Self {
        Self(e.time, e.hash.get(), e.label.clone())
    }
}

impl RonCache {
    /// The same cache, for a copy of the log that is saved in its place.
    fn shared(&self) -> Self {
        Self(self.0.clone())
    }
}

/// A copy starts empty (it fills on its first save): its entries may be changed in place.
/// Every log's cache is equal.
impl Clone for RonCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for RonCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for RonCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RonCache")
    }
}

/// [`HistoryLog`] as it is written, with its entries and full copies as RON already made:
/// the same fields, in the same order and with the same rules, so the file is the same.
#[derive(Serialize)]
struct LogRon<'a> {
    version: u32,
    document: DocumentId,
    entries: Vec<&'a ron::value::RawValue>,
    snapshots: Vec<(usize, &'a ron::value::RawValue)>,
    healthy: &'a [HealthyMark],
    versions: &'a [Version],
    #[serde(skip_serializing_if = "WorkspaceId::is_main")]
    current: WorkspaceId,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    workspaces: &'a [Workspace],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    parked: &'a [Track],
}

/// How a change was made, for its action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A command (its undo label, "Insert Sketch 1", "Edit Extrude 5", …).
    Command(String),
    Undo(String),
    Redo(String),
    /// Restore to an earlier entry (its label).
    Restore(String),
    /// P3E.4: a merge from another workspace (its name).
    Merge(String),
}

impl HistoryLog {
    /// A new log whose Start entry is `doc`.
    pub fn start(doc: &Document, time: Timestamp, user: &str) -> Self {
        let entry = LogEntry {
            time,
            user: user.to_string(),
            element: None,
            element_name: String::new(),
            action: "Start".into(),
            feature: None,
            feature_name: String::new(),
            label: "Start".into(),
            hash: EntryHash::of(0),
            delta: Arc::default(),
        };
        let at = Arc::new(doc.clone());
        // (Its hash on another thread, as every entry's: a big document's text takes seconds.)
        let entry = LogEntry {
            hash: EntryHash::later(at.clone()),
            ..entry
        };
        Self {
            version: HISTORY_VERSION,
            document: doc.id,
            entries: vec![entry],
            snapshots: vec![(0, at.clone())],
            healthy: Vec::new(),
            versions: Vec::new(),
            current: WorkspaceId::MAIN,
            workspaces: Vec::new(),
            parked: Vec::new(),
            head: Some(at),
            upgraded: false,
            ron: RonCache::default(),
        }
    }

    /// The number of entries (Start included).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Never true: a log always has its Start entry.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The index of the last entry (the current state's).
    pub fn head_index(&self) -> usize {
        self.entries.len().saturating_sub(1)
    }

    /// The current state (the last entry's).
    pub fn head(&mut self) -> &Document {
        if self.head.is_none() {
            let last = self.head_index();
            let state = self.state_at(last).unwrap_or_else(|| Document::empty(""));
            self.head = Some(Arc::new(state));
        }
        self.head.as_deref().expect("set above")
    }

    /// Appends the change from the current state to `doc`, if there is one. Returns the new
    /// entry's index.
    pub fn record(
        &mut self,
        doc: &Document,
        origin: Origin,
        time: Timestamp,
        user: &str,
    ) -> Option<usize> {
        // (The state before taken, not copied: the new one takes its place.)
        self.head();
        let before = self.head.take().expect("set above");
        let delta = Delta::between(&before, doc);
        if delta.is_empty() {
            self.head = Some(before);
            return None;
        }
        let what = describe(&before, doc);
        let (action, label) = match &origin {
            Origin::Command(l) => (what.action.clone(), what.label(&what.action, l)),
            // What was undone or redone, by its command's name ("Conrod :: Undo : Insert
            // Sketch 3", "Conrod :: Undo : Restore to …").
            Origin::Undo(l) | Origin::Redo(l) => {
                let action = if matches!(origin, Origin::Undo(_)) {
                    "Undo"
                } else {
                    "Redo"
                };
                let label = match (what.element.is_some(), l.is_empty()) {
                    (true, false) => format!("{} :: {action} : {l}", what.element_name),
                    (false, false) => format!("{action} : {l}"),
                    _ => what.label(action, l),
                };
                (action.to_string(), label)
            }
            Origin::Restore(l) => ("Restore".to_string(), format!("Restore : {l}")),
            Origin::Merge(l) => ("Merge".to_string(), format!("Merge from {l}")),
        };
        let now = Arc::new(doc.clone());
        self.entries.push(LogEntry {
            time,
            user: user.to_string(),
            element: what.element,
            element_name: what.element_name.clone(),
            action,
            feature: what.feature,
            feature_name: what.feature_name.clone(),
            label,
            hash: EntryHash::later(now.clone()),
            delta: Arc::new(delta),
        });
        let i = self.head_index();
        if i.is_multiple_of(SNAPSHOT_EVERY) {
            self.snapshots.push((i, now.clone()));
        }
        self.head = Some(now);
        Some(i)
    }

    /// The document as it was after entry `k`: the nearest full copy at or before it with the
    /// deltas after that applied.
    pub fn state_at(&self, k: usize) -> Option<Document> {
        if k >= self.entries.len() {
            return None;
        }
        if k == self.head_index()
            && let Some(h) = &self.head
        {
            return Some((**h).clone());
        }
        track_state_at(&self.entries, &self.snapshots, k)
    }

    /// The indices of the entries with a full copy.
    pub fn snapshot_indices(&self) -> Vec<usize> {
        self.snapshots.iter().map(|(i, _)| *i).collect()
    }

    /// Makes a version of the current state: `name` (trimmed; "V<n>" when empty) and an
    /// optional `description`. Returns its id.
    pub fn create_version(
        &mut self,
        name: &str,
        description: &str,
        time: Timestamp,
        user: &str,
    ) -> VersionId {
        self.create_version_with_id(VersionId::new(), name, description, time, user)
    }

    /// [`Self::create_version`] with a given id (P3G.5: the stand-in fixtures' versions have
    /// fixed ids, so they regenerate exactly).
    pub fn create_version_with_id(
        &mut self,
        id: VersionId,
        name: &str,
        description: &str,
        time: Timestamp,
        user: &str,
    ) -> VersionId {
        let name = match name.trim() {
            "" => self.next_version_name(),
            n => n.to_string(),
        };
        self.versions.push(Version {
            id,
            name,
            description: description.trim().to_string(),
            entry: self.head_index(),
            time,
            user: user.to_string(),
            auto: false,
            workspace: self.current,
        });
        id
    }

    /// Makes an **auto version** (P3G.2, ER4.5): as [`Self::create_version`], marked as made by
    /// Update all references. Like every version it can't be removed (ER4.8).
    pub fn create_auto_version(
        &mut self,
        description: &str,
        time: Timestamp,
        user: &str,
    ) -> VersionId {
        let id = self.create_version("", description, time, user);
        if let Some(v) = self.versions.last_mut() {
            v.auto = true;
        }
        id
    }

    /// The default name of the next version: "V1", "V2", …
    pub fn next_version_name(&self) -> String {
        format!("V{}", self.versions.len() + 1)
    }

    /// Every version, oldest first.
    pub fn versions(&self) -> &[Version] {
        &self.versions
    }

    pub fn version(&self, id: VersionId) -> Option<&Version> {
        self.versions.iter().find(|v| v.id == id)
    }

    /// The document as it was at version `id`.
    pub fn document_at_version(&self, id: VersionId) -> Option<Document> {
        let v = self.version(id)?;
        self.workspace_state_at(v.workspace, v.entry)
    }

    /// Notes that `features` of `element` regenerated without error in the current state.
    pub fn note_healthy(
        &mut self,
        element: ElementId,
        features: impl IntoIterator<Item = FeatureId>,
    ) {
        let entry = self.head_index();
        for feature in features {
            match self
                .healthy
                .iter_mut()
                .find(|m| m.element == element && m.feature == feature)
            {
                Some(m) => m.entry = entry,
                None => self.healthy.push(HealthyMark {
                    element,
                    feature,
                    entry,
                }),
            }
        }
    }

    /// The entry of `feature`'s last healthy regeneration, if it ever had one.
    pub fn last_healthy(&self, element: ElementId, feature: FeatureId) -> Option<usize> {
        self.healthy
            .iter()
            .find(|m| m.element == element && m.feature == feature)
            .map(|m| m.entry)
            .filter(|e| *e < self.entries.len())
    }

    /// `<store>/<id>/history.ron`.
    pub fn path(store: &Store, id: DocumentId) -> PathBuf {
        store.doc_dir(id).join(HISTORY_FILE)
    }

    /// Writes the log next to its document.
    pub fn save(&self, store: &Store) -> Result<(), StoreError> {
        self.save_path(&Self::path(store, self.document))
    }

    /// Writes the log to `path`, after the saves still being written in the background.
    pub fn save_path(&self, path: &Path) -> Result<(), StoreError> {
        writer::flush();
        let text = self
            .to_ron()
            .map_err(|e| StoreError::Parse(e.to_string()))?;
        writer::write(path, &text)
    }

    /// Writes the log next to its document on another thread, in order with every other save
    /// of a log ([`Self::save`] and [`Self::load`] wait for it; [`flush_saves`] before the
    /// process ends). A long log takes a while to write (100 ms for 200 MB, more the first
    /// time), so the app saves this way after each change. Errors are printed.
    pub fn save_in_background(&self, store: &Store) {
        let mut log = self.clone();
        log.head = None;
        log.ron = self.ron.shared();
        writer::queue(Self::path(store, self.document), move || log.to_ron());
    }

    /// The log as RON, the same as `ron::to_string(self)`, serializing only the entries and full
    /// copies the last call didn't (see [`RonCache`]).
    pub fn to_ron(&self) -> Result<String, ron::Error> {
        let mut pieces = self.ron.0.lock().unwrap_or_else(|e| e.into_inner());
        let RonPieces { entries, snapshots } = &mut *pieces;
        entries.truncate(self.entries.len());
        for (i, e) in self.entries.iter().enumerate() {
            let key = EntryKey::of(e);
            if entries.get(i).is_some_and(|(k, _)| *k == key) {
                continue;
            }
            let raw = ron::value::RawValue::from_rust(e)?;
            entries.truncate(i);
            entries.push((key, raw));
        }
        snapshots.truncate(self.snapshots.len());
        for (i, (at, doc)) in self.snapshots.iter().enumerate() {
            let key = (*at, EntryKey::of(&self.entries[*at]));
            if snapshots.get(i).is_some_and(|(k, _)| *k == key) {
                continue;
            }
            let raw = ron::value::RawValue::from_rust(doc)?;
            snapshots.truncate(i);
            snapshots.push((key, raw));
        }
        ron::to_string(&LogRon {
            version: self.version,
            document: self.document,
            entries: entries.iter().map(|(_, r)| &**r).collect(),
            snapshots: snapshots.iter().map(|((at, _), r)| (*at, &**r)).collect(),
            healthy: &self.healthy,
            versions: &self.versions,
            current: self.current,
            workspaces: &self.workspaces,
            parked: &self.parked,
        })
    }

    /// Reads the log of document `id`, if it has one.
    pub fn load(store: &Store, id: DocumentId) -> Result<Option<Self>, StoreError> {
        // (A first log may still be on its way.)
        writer::flush();
        let path = Self::path(store, id);
        if !cadrs_fs::is_file(&path) {
            return Ok(None);
        }
        Self::load_path(&path).map(Some)
    }

    /// Reads a log file (after the saves still being written in the background).
    pub fn load_path(path: &Path) -> Result<Self, StoreError> {
        writer::flush();
        let text = cadrs_fs::read_to_string(path)?;
        let mut log: Self = ron::from_str(&text).map_err(|e| StoreError::Parse(e.to_string()))?;
        if log.version > HISTORY_VERSION {
            return Err(StoreError::UnsupportedVersion(log.version));
        }
        if log.entries.is_empty() || !log.snapshots.iter().any(|(i, _)| *i == 0) {
            return Err(StoreError::Parse("a history needs its Start entry".into()));
        }
        if log.version < HISTORY_VERSION {
            log.upgrade();
        }
        Ok(log)
    }

    /// True if it was read from an older schema and rewritten ([`Self::upgrade`]): saving it
    /// keeps the new form.
    pub fn upgraded(&self) -> bool {
        self.upgraded
    }

    /// Rewrites a version 1 log's deltas in the current form (Part Studios as
    /// [`StudioPatch`]es). Every new delta must give exactly the state the old one gave, and
    /// the states must match the full copies (a past state is rebuilt from the nearest one);
    /// otherwise the log is left as it was (still readable, only larger).
    fn upgrade(&mut self) {
        let Some(mut before) = self.state_at(0) else {
            return;
        };
        let mut deltas = Vec::with_capacity(self.entries.len());
        for k in 1..self.entries.len() {
            let mut after = before.clone();
            self.entries[k].delta.apply(&mut after);
            let delta = Delta::between(&before, &after);
            let mut check = before.clone();
            delta.apply(&mut check);
            let snapshot = self.snapshots.iter().find(|(i, _)| *i == k).map(|(_, d)| d);
            if check != after || snapshot.is_some_and(|d| **d != after) {
                return;
            }
            deltas.push(delta);
            before = after;
        }
        for (e, d) in self.entries[1..].iter_mut().zip(deltas) {
            e.delta = Arc::new(d);
        }
        self.version = HISTORY_VERSION;
        self.head = Some(Arc::new(before));
        self.upgraded = true;
    }

    /// Makes the log end at `doc`: opened with a log whose last state isn't the document (it
    /// was changed without one), the difference becomes an entry of its own.
    pub fn catch_up(&mut self, doc: &Document, time: Timestamp, user: &str) {
        self.record(doc, Origin::Command(String::new()), time, user);
    }
}

/// The document as it was after entry `k` of a workspace's changes: the nearest full copy at or
/// before it with the deltas after that applied.
fn track_state_at(
    entries: &[LogEntry],
    snapshots: &[(usize, Arc<Document>)],
    k: usize,
) -> Option<Document> {
    if k >= entries.len() {
        return None;
    }
    let (at, snap) = snapshots
        .iter()
        .filter(|(i, _)| *i <= k)
        .max_by_key(|(i, _)| *i)?;
    let mut doc = (**snap).clone();
    for e in &entries[at + 1..=k] {
        e.delta.apply(&mut doc);
    }
    Some(doc)
}

/// The tab, feature and action a change is about, worked out from the states either side.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Described {
    pub element: Option<ElementId>,
    pub element_name: String,
    pub feature: Option<FeatureId>,
    pub feature_name: String,
    pub action: String,
}

impl Described {
    /// "Conrod :: Edit : Sketch 2"; with only a tab "Conrod :: Rename", with neither the
    /// command's own label.
    fn label(&self, action: &str, command: &str) -> String {
        match (self.element.is_some(), self.feature.is_some()) {
            (true, true) => format!("{} :: {action} : {}", self.element_name, self.feature_name),
            // A tab's own settings: the command says what ("Conrod :: Rename part to Conrod").
            (true, false) if action == "Edit" && !command.is_empty() => {
                format!("{} :: {command}", self.element_name)
            }
            (true, false) => format!("{} :: {action}", self.element_name),
            _ if !command.is_empty() && action != "Undo" && action != "Redo" => command.to_string(),
            _ => action.to_string(),
        }
    }
}

/// What changed between two states: a tab added, deleted or renamed, or in the first tab
/// whose contents changed, a feature inserted, deleted or edited (in that order of preference;
/// the first in list order), else the tab's own settings.
pub fn describe(before: &Document, after: &Document) -> Described {
    for e in &after.elements {
        if before.elements.iter().all(|b| b.id != e.id) {
            return Described {
                element: Some(e.id),
                element_name: e.name.clone(),
                action: "Insert".into(),
                ..Described::default()
            };
        }
    }
    for b in &before.elements {
        if after.elements.iter().all(|e| e.id != b.id) {
            return Described {
                element: Some(b.id),
                element_name: b.name.clone(),
                action: "Delete".into(),
                ..Described::default()
            };
        }
    }
    for e in &after.elements {
        let Some(b) = before.elements.iter().find(|b| b.id == e.id) else {
            continue;
        };
        if b == e {
            continue;
        }
        let mut d = Described {
            element: Some(e.id),
            element_name: e.name.clone(),
            ..Described::default()
        };
        if b.name != e.name
            && (Element {
                name: e.name.clone(),
                ..b.clone()
            }) == *e
        {
            d.action = "Rename".into();
            return d;
        }
        let (fb, fa) = (b.features(), e.features());
        let feature = |f: &crate::document::Feature, action: &str, d: &mut Described| {
            d.feature = Some(f.id);
            d.feature_name = f.name.clone();
            d.action = action.into();
        };
        if let Some(f) = fa.iter().find(|f| fb.iter().all(|x| x.id != f.id)) {
            feature(f, "Insert", &mut d);
        } else if let Some(f) = fb.iter().find(|f| fa.iter().all(|x| x.id != f.id)) {
            feature(f, "Delete", &mut d);
        } else if let Some(f) = fa
            .iter()
            .find(|f| fb.iter().find(|x| x.id == f.id) != Some(*f))
        {
            let renamed = fb.iter().find(|x| x.id == f.id).is_some_and(|x| {
                crate::document::Feature {
                    name: f.name.clone(),
                    ..x.clone()
                } == *f
            });
            feature(f, if renamed { "Rename" } else { "Edit" }, &mut d);
        } else {
            d.action = "Edit".into();
        }
        return d;
    }
    Described {
        action: "Edit".into(),
        ..Described::default()
    }
}

/// Restore (IR5.6): puts the whole document back as it was at an earlier entry. One undo step.
#[derive(Debug, Clone)]
pub struct RestoreDocument {
    pub state: Box<Document>,
    /// The entry restored to ("Conrod :: Edit : Sketch 2").
    pub entry: String,
}

impl Command for RestoreDocument {
    fn label(&self) -> String {
        format!("Restore to {}", self.entry)
    }
    fn scope(&self) -> Scope {
        Scope::Whole
    }
    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let id = doc.id;
        *doc = (*self.state).clone();
        doc.id = id;
        Ok(())
    }
}
