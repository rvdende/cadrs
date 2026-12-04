//! P3G.4: the **Derived** feature's dialog and its place in the Feature list
//! (`derived-and-linking.md` DV3, DV1.5, ER1.1; the model is [`cadrs_core::derived`]).
//!
//! - **Opening.** The toolbar's **Derived** inserts "Derived N" and opens its dialog;
//!   double-click or Edit… reopens it
//!   (DV3.6). Every change is one command ([`cadrs_core::derived::SetDerived`]); ✓ squashes them
//!   into one undo step, ✕ takes them all back.
//! - **Source** (DV3.3 step 1, ER1.1): tabs **Current document | Other documents**. The Current
//!   document lists this document's other Part Studios at the workspace (live, DV3.4), and its
//!   header's version graph picks a version of this document instead. Other documents is the
//!   P3G.1 browser (search, locations, a document at its newest version, the version graph for
//!   an older one, Create version when it has none). A picked Part Studio becomes the source
//!   card (name, document and version, the link icon) with **Change**.
//! - **Configuration**: a configured workspace Part Studio is derived in the configuration
//!   picked under the source card (a list per List input, a checkbox per Checkbox), at first
//!   the one the studio shows.
//! - **Derive** (step 2): *Part Studio* (everything) or each part, sketch, plane and mate
//!   connector of the source, ticked one by one.
//! - **Locations** (step 3): mate connectors of this Part Studio, or its origin, picked in the
//!   view or the Feature list; empty: one copy at the origin.
//! - **Placement** (step 4): **Base origin** | **Base mate connector** (one of the source's).
//! - **Include mate connectors**, **Include properties** (steps 5, 6).
//! - Rules (DV3.7, DV1.5): deriving this Part Studio itself, one Part Studio twice, or a
//!   circular chain is refused with a red toast and nothing changes.
//! - **Feature list** (DV3.5, ER X2): a Derived row has the linked icon (plain, update, pinned,
//!   unreachable) for a version reference and a chevron: open, its children list what it brought
//!   in (parts with their eye, sketches with theirs, planes, mate connectors). Its menu adds
//!   **Open linked document**, **Update linked document…**, **Pin / Unpin reference** (DV1.9,
//!   ER2.4, ER5).
//!
//! Stand-in icon (see `docs/icon-migration.md`): Derived is `file-import`.

use cadrs_ui::ShortcutKey;
use cadrs_ui::i18n::{Translated, tr, tr_with};
use std::collections::HashSet;

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui_widgets::Activate;
use cadrs_core::derived::{
    self, AddDerived, DerivedBoard, DerivedFeature, DerivedPlacement, DerivedSelection, SetDerived,
};
use cadrs_core::external::{RefAt, SourceRef};
use cadrs_core::mate::{ConnectorOrigin, ConnectorRef};
use cadrs_core::pcb::BoardId;
use cadrs_core::pcb::board3d::{BoardAnchor, BoardSeat, BoardView, ComponentFilter};
use cadrs_core::{ElementId, ElementKind, Feature, FeatureId, FeatureKind, PartId};
use cadrs_ui::prelude::*;
use cadrs_ui::{
    CheckboxChange, FeatureDialogAccept, FeatureDialogCancel, FeatureDialogState, OpenedHeader,
    OptionRow, SelectionList, SelectionListActivate, SelectionListRemove, TabStrip, TabStripSelect,
    VersionGraphSelect,
};

use crate::history_panel::DocLog;
use crate::linked::{self, Browse, GraphPick, Opened, Owner, VersionTarget};
use crate::viewport::{Pick, PickRequest, ViewportArea};
use crate::{ActiveDocument, AppState};

pub struct DerivedPlugin;

impl Plugin for DerivedPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DerivedOpen>()
            .init_resource::<ComponentsOpen>()
            .init_resource::<DerivedFoldersClosed>()
            .add_observer(on_board_view_segment)
            .add_systems(
                Update,
                (
                    derived_picks,
                    derived_keys,
                    read_search,
                    sync_dialog,
                    sync_source_list,
                )
                    .chain()
                    .before(crate::parts::PartsSet)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(OnExit(AppState::Document), |world: &mut World| {
                if world.contains_resource::<DerivedSession>() {
                    finish(world);
                }
            })
            .add_observer(on_accept)
            .add_observer(on_cancel)
            .add_observer(on_tab)
            .add_observer(on_check)
            .add_observer(on_config_select)
            .add_observer(on_button)
            .add_observer(on_graph_pick)
            .add_observer(on_list_activate)
            .add_observer(on_list_remove)
            .add_observer(on_child_eye)
            .add_observer(on_components_disclosure)
            .add_observer(on_folder_disclosure);
    }
}

/// What a click in the view or the Feature list gives while the dialog is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickTarget {
    #[default]
    Locations,
    /// A Custom feature's parts to merge with.
    Merge,
    None,
}

/// A ticked entity of the source (the Derive list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityKey {
    Part(PartId),
    Sketch(FeatureId),
    Plane(FeatureId),
    Connector(FeatureId),
    /// A Publish geometry package (issue #456): its part, curve, sketches and connectors.
    Package(FeatureId),
    /// A derived board's component (ticked: it comes in).
    Footprint(uuid::Uuid),
}

/// The Derived feature whose dialog is open.
#[derive(Resource, Debug, Clone)]
pub struct DerivedSession {
    pub element: ElementId,
    pub feature: FeatureId,
    pub is_new: bool,
    pub mark: usize,
    pub before: Option<Feature>,
    /// The source picker shows (no source yet, or Change).
    pub picking: bool,
    /// 0: Current document, 1: Other documents.
    pub source_tab: usize,
    /// Other documents.
    pub browse: Browse,
    /// Current document: the version graph is open; the version read (`None`: the workspace).
    pub current_graph: bool,
    pub current: Option<Opened>,
    pub picks: PickTarget,
}

/// Derived rows open in the Feature list (their children shown), by feature.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct DerivedOpen(pub HashSet<FeatureId>);

#[derive(Component)]
struct DerivedDialog;

/// The body, rebuilt when what it shows changes.
#[derive(Component)]
struct DerivedBody;

/// A Part Studio row of the source picker, or a PCB Studio board's (with its board).
#[derive(Component, Debug, Clone, Copy)]
struct StudioPick(SourceRef, Option<BoardId>);

/// A row of the Derive list.
#[derive(Component, Debug, Clone, Copy)]
struct EntityRow(EntityKey);

/// A source mate connector offered as the base.
#[derive(Component, Debug, Clone, Copy)]
struct BasePick(ConnectorRef);

/// A footprint offered as the board's point on the location.
#[derive(Component, Debug, Clone, Copy)]
struct AnchorPick(uuid::Uuid);

// ---------------------------------------------------------------------------------------------
// Session

fn close_other_sessions(world: &mut World) {
    if world.contains_resource::<crate::extrude::ExtrudeSession>() {
        crate::extrude::finish_session(world);
    }
    if world.contains_resource::<crate::sketch::SketchSession>() {
        crate::sketch::finish_session(world);
    }
    if world.contains_resource::<crate::boolean::BooleanSession>() {
        crate::boolean::finish(world);
    }
}

/// Inserts "Derived N" in the active Part Studio and opens its dialog on the source picker.
pub fn begin_derived(world: &mut World) {
    if world.contains_resource::<DerivedSession>() {
        return;
    }
    close_other_sessions(world);
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return;
    };
    let Some(element) = doc
        .active_element()
        .filter(|e| matches!(e.kind, ElementKind::PartStudio { .. }))
        .map(|e| e.id)
    else {
        return;
    };
    let feature = FeatureId::new();
    let mark = doc.history.undo_len();
    if let Err(e) = doc.execute(&AddDerived {
        element,
        feature,
        derived: DerivedFeature::default(),
        links: Vec::new(),
    }) {
        let m = e.to_string();
        linked::toast(world, m);
        return;
    }
    start(world, element, feature, true, mark, None);
}

/// Inserts "Custom feature N" in the active Part Studio and opens its dialog on the source
/// picker (#476): a Derived of the Part Studio that defines the feature, merged with parts of
/// this one (Union, Subtract, Intersect).
pub fn begin_custom(world: &mut World) {
    if world.contains_resource::<DerivedSession>() {
        return;
    }
    close_other_sessions(world);
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return;
    };
    let Some(element) = doc
        .active_element()
        .filter(|e| matches!(e.kind, ElementKind::PartStudio { .. }))
        .map(|e| e.id)
    else {
        return;
    };
    let feature = FeatureId::new();
    let mark = doc.history.undo_len();
    if let Err(e) = doc.execute(&cadrs_core::commands::AddFeature {
        element,
        feature,
        base_name: "Custom feature".into(),
        kind: FeatureKind::Derived(Box::new(DerivedFeature {
            merge: Some(cadrs_core::derived::DerivedMerge::default()),
            ..Default::default()
        })),
    }) {
        let m = e.to_string();
        linked::toast(world, m);
        return;
    }
    start(world, element, feature, true, mark, None);
}

/// Reopens a Derived feature's dialog (DV3.6).
pub fn edit_derived(world: &mut World, feature: FeatureId) {
    if world
        .get_resource::<DerivedSession>()
        .is_some_and(|s| s.feature == feature)
    {
        return;
    }
    if world.contains_resource::<DerivedSession>() {
        finish(world);
    }
    close_other_sessions(world);
    let Some(doc) = world.get_resource::<ActiveDocument>() else {
        return;
    };
    let Some(el) = doc.active_element() else {
        return;
    };
    let element = el.id;
    let Some(before) = el
        .feature(feature)
        .filter(|f| matches!(f.kind, FeatureKind::Derived(_)))
        .cloned()
    else {
        return;
    };
    let mark = doc.history.undo_len();
    start(world, element, feature, false, mark, Some(before));
}

fn start(
    world: &mut World,
    element: ElementId,
    feature: FeatureId,
    is_new: bool,
    mark: usize,
    before: Option<Feature>,
) {
    world.resource_mut::<crate::viewport::Selection>().0.clear();
    let d = world
        .resource::<ActiveDocument>()
        .doc
        .element(element)
        .and_then(|e| e.feature(feature))
        .and_then(|f| match &f.kind {
            FeatureKind::Derived(d) => Some((**d).clone()),
            _ => None,
        });
    let this = world.resource::<ActiveDocument>().doc.id;
    let (picking, tab) = match d.as_ref().and_then(|d| d.source) {
        None => (true, 0),
        Some(r) => (false, usize::from(r.document_or(this) != this)),
    };
    // A browser that opens lists what this session wrote since the last library read.
    world.resource_mut::<linked::LibrarySnapshot>().invalidate();
    world.insert_resource(DerivedSession {
        element,
        feature,
        is_new,
        mark,
        before,
        picking,
        source_tab: tab,
        browse: Browse::default(),
        current_graph: false,
        current: None,
        picks: PickTarget::Locations,
    });
    world.resource_mut::<crate::parts::PartOverride>().editing = Some(feature);
}

fn end(world: &mut World) {
    world.remove_resource::<DerivedSession>();
    // A refusal's toast belongs to the dialog.
    linked::close_error_toasts(world);
    *world.resource_mut::<crate::parts::PartOverride>() = crate::parts::PartOverride::default();
}

fn current(world: &World) -> Option<(DerivedSession, Feature, DerivedFeature)> {
    let s = world.get_resource::<DerivedSession>()?.clone();
    let f = world
        .get_resource::<ActiveDocument>()?
        .doc
        .element(s.element)?
        .feature(s.feature)?
        .clone();
    let d = match &f.kind {
        FeatureKind::Derived(d) => (**d).clone(),
        _ => return None,
    };
    Some((s, f, d))
}

/// Sets the feature's parameters (with the copies a new source needs); a refusal (DV3.7,
/// DV1.5) shows as a red toast.
fn set(
    world: &mut World,
    d: DerivedFeature,
    links: Vec<cadrs_core::external::LinkedElement>,
    label: &str,
) -> bool {
    let Some(s) = world.get_resource::<DerivedSession>().cloned() else {
        return false;
    };
    let r = world.resource_mut::<ActiveDocument>().execute(&SetDerived {
        element: s.element,
        feature: s.feature,
        derived: d,
        links,
        label: label.into(),
    });
    match r {
        Ok(()) => true,
        Err(e) => {
            linked::error_toast(world, e.to_string());
            false
        }
    }
}

/// Points the feature at `r` (a Part Studio picked in the source picker, or a PCB Studio's
/// `board`).
pub fn set_source(world: &mut World, r: SourceRef, board: Option<BoardId>) {
    let Some((_, _, old)) = current(world) else {
        return;
    };
    let doc = world.resource::<ActiveDocument>().doc.clone();
    let log = world.resource::<DocLog>().log.clone();
    let mut base = old.clone();
    // Another Part Studio or board: its own parts and connectors, so what was picked of the old
    // one goes.
    let same_board = old.board.as_ref().map(|b| b.board) == board;
    if old
        .source
        .is_none_or(|o| o.element != r.element || o.document_or(doc.id) != r.document_or(doc.id))
        || !same_board
    {
        base.selection = DerivedSelection::default();
        // Another source's configuration is its own.
        base.configuration = None;
        base.placement = DerivedPlacement::BaseOrigin;
        base.board = board.map(|b| Box::new(DerivedBoard::new(b, "", Default::default())));
    }
    let got = {
        let mut res = linked::resolver(world);
        cadrs_core::derived::resolve(&mut res.0, &doc, log.as_ref(), base, r)
    };
    match got {
        Ok(g) => {
            let label = match &g.derived.board {
                Some(b) => format!("Derive {}", b.board_name),
                None => format!("Derive {}", g.derived.source_name),
            };
            if set(world, g.derived, g.links, &label)
                && let Some(mut s) = world.get_resource_mut::<DerivedSession>()
            {
                s.picking = false;
            }
        }
        Err(e) => linked::error_toast(world, e.to_string()),
    }
}

/// ✓ / Enter: keeps the feature if it builds.
pub fn accept(world: &mut World) {
    let Some((s, f, _)) = current(world) else {
        return;
    };
    if !f.is_valid() {
        return;
    }
    let features = world
        .resource::<ActiveDocument>()
        .doc
        .element(s.element)
        .map(|e| e.active_features())
        .unwrap_or_default();
    if crate::accept::builds(world, "derived", features, f.id, accept) != Some(true) {
        return;
    }
    let label = if s.is_new {
        format!("Insert {}", f.name)
    } else {
        format!("Edit {}", f.name)
    };
    let mut doc = world.resource_mut::<ActiveDocument>();
    if !doc.squash_since(s.mark, label.clone()) {
        doc.squash_element_since(s.mark, s.element, label);
    }
    end(world);
}

/// ✕ / Esc: takes back everything the dialog did (a new feature is removed).
pub fn cancel(world: &mut World) {
    let Some(s) = world.get_resource::<DerivedSession>().cloned() else {
        return;
    };
    let mut doc = world.resource_mut::<ActiveDocument>();
    while doc.history.undo_len() > s.mark {
        if doc.undo().is_none() {
            break;
        }
    }
    let mark = s.mark.min(doc.history.undo_len());
    doc.discard_since(mark);
    end(world);
}

/// Accepts if it can, otherwise cancels.
pub fn finish(world: &mut World) {
    accept(world);
    if world.contains_resource::<DerivedSession>() {
        cancel(world);
    }
}

// ---------------------------------------------------------------------------------------------
// Input

fn derived_picks(
    mut picks: MessageReader<PickRequest>,
    session: Option<Res<DerivedSession>>,
    mut commands: Commands,
) {
    let Some(s) = session else {
        picks.clear();
        return;
    };
    for p in picks.read() {
        let Some(pick) = p.0 else { continue };
        if s.picks == PickTarget::Merge {
            let part = match pick {
                Pick::Part(p) | Pick::Face(p, _) | Pick::Edge(p, _) | Pick::Vertex(p, _) => p,
                _ => continue,
            };
            commands.queue(move |world: &mut World| {
                let Some((_, f, mut d)) = current(world) else {
                    return;
                };
                // Its own copies aren't targets.
                if part.feature == f.id {
                    return;
                }
                let Some(m) = d.merge.as_mut() else { return };
                match m.targets.iter().position(|x| *x == part) {
                    Some(i) => {
                        m.targets.remove(i);
                    }
                    None => m.targets.push(part),
                }
                set(world, d, Vec::new(), "Merge with");
            });
            continue;
        }
        if s.picks != PickTarget::Locations {
            continue;
        }
        commands.queue(move |world: &mut World| {
            let Some((s, _, mut d)) = current(world) else {
                return;
            };
            let c = match pick {
                Pick::Origin => ConnectorRef::Implicit(ConnectorOrigin::Origin),
                Pick::Feature(id) => {
                    let is_connector = world
                        .resource::<ActiveDocument>()
                        .doc
                        .element(s.element)
                        .and_then(|e| e.feature(id))
                        .is_some_and(|f| matches!(f.kind, FeatureKind::MateConnector(_)));
                    if !is_connector {
                        return;
                    }
                    ConnectorRef::Feature(id)
                }
                _ => return,
            };
            match d.locations.iter().position(|x| *x == c) {
                Some(i) => {
                    d.locations.remove(i);
                }
                None => d.locations.push(c),
            }
            // A location picked for a board made from a sketch: it goes there, off the sketch.
            if let Some(b) = d.board.as_mut() {
                b.on_sketch = None;
            }
            set(world, d, Vec::new(), "Locations");
        });
    }
}

fn derived_keys(
    mut keys: MessageReader<KeyboardInput>,
    session: Option<Res<DerivedSession>>,
    q_dialogs: Query<(), With<cadrs_ui::DialogRoot>>,
    dialog: Res<cadrs_ui::DialogOpen>,
    q_focus: Res<bevy::input_focus::InputFocus>,
    q_fields: Query<(), With<cadrs_ui::KeyboardField>>,
    mut commands: Commands,
) {
    if session.is_none() {
        keys.clear();
        return;
    }
    for k in keys.read() {
        // (A dialog over this one, or one this frame's Esc has just closed.)
        if k.state != ButtonState::Pressed
            || dialog.0
            || !q_dialogs.is_empty()
            || q_focus.get().is_some_and(|e| q_fields.contains(e))
        {
            continue;
        }
        match k.shortcut_code() {
            KeyCode::Enter | KeyCode::NumpadEnter => commands.queue(accept),
            KeyCode::Escape => commands.queue(cancel),
            _ => {}
        }
    }
}

fn on_accept(
    ev: On<FeatureDialogAccept>,
    q: Query<(), With<DerivedDialog>>,
    mut commands: Commands,
) {
    if q.contains(ev.entity) {
        commands.queue(accept);
    }
}

fn on_cancel(
    ev: On<FeatureDialogCancel>,
    q: Query<(), With<DerivedDialog>>,
    mut commands: Commands,
) {
    if q.contains(ev.entity) {
        commands.queue(cancel);
    }
}

fn on_tab(ev: On<TabStripSelect>, q: Query<&Name>, mut commands: Commands) {
    let Ok(name) = q.get(ev.entity) else { return };
    let i = ev.index;
    match name.as_str() {
        "derived-merge-op" => commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            let Some(m) = d.merge.as_mut() else { return };
            m.op = cadrs_core::document::BooleanKind::ALL[i.min(2)];
            set(world, d, Vec::new(), "Merge");
        }),
        "derived-source-tabs" => commands.queue(move |world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<DerivedSession>() {
                s.source_tab = i.min(1);
            }
        }),
        "derived-board-components"
        | "derived-board-seat"
        | "derived-board-anchor"
        | "derived-board-view" => {
            let which = name.as_str().to_string();
            commands.queue(move |world: &mut World| {
                let Some((_, _, mut d)) = current(world) else {
                    return;
                };
                let Some(b) = d.board.as_mut() else { return };
                let o = &mut b.options;
                let label = match which.as_str() {
                    "derived-board-components" => {
                        o.components = ComponentFilter::ALL[i.min(3)];
                        "Components"
                    }
                    "derived-board-seat" => {
                        o.seat = if i == 0 {
                            BoardSeat::Bottom
                        } else {
                            BoardSeat::Top
                        };
                        "Board face"
                    }
                    "derived-board-anchor" => {
                        o.anchor = match i {
                            0 => {
                                let [x, y] = cadrs_core::pcb::board3d::outline_center(&b.layout);
                                BoardAnchor::At { x, y }
                            }
                            1 => BoardAnchor::Origin,
                            2 => BoardAnchor::Center,
                            // The first footprint on the board, till another is picked.
                            _ => match b.layout.footprints.iter().find(|f| {
                                cadrs_core::pcb::model::shown_model(&f.footprint).is_some()
                            }) {
                                Some(f) => BoardAnchor::Footprint(f.id),
                                None => return,
                            },
                        };
                        "Board point"
                    }
                    _ => {
                        o.view = if i == 0 {
                            BoardView::ThreeD
                        } else {
                            BoardView::Layout
                        };
                        "Board view"
                    }
                };
                set(world, d, Vec::new(), label);
            });
        }
        "derived-placement" => commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            let want = if i == 0 {
                DerivedPlacement::BaseOrigin
            } else {
                DerivedPlacement::BaseConnector(None)
            };
            if std::mem::discriminant(&d.placement) != std::mem::discriminant(&want) {
                // The source's first mate connector by default.
                d.placement = match want {
                    DerivedPlacement::BaseConnector(_) => DerivedPlacement::BaseConnector(
                        source_connectors(&d).first().map(|(c, _)| *c),
                    ),
                    x => x,
                };
                set(world, d, Vec::new(), "Placement");
            }
        }),
        _ => {}
    }
}

fn on_check(
    ev: On<CheckboxChange>,
    q: Query<&Name>,
    q_parent: Query<&ChildOf>,
    q_rows: Query<&EntityRow>,
    mut commands: Commands,
) {
    let Ok(name) = q.get(ev.entity) else { return };
    let on = ev.checked;
    let which = name.as_str().to_string();
    // A Derive list row: the checkbox's row carries what it is.
    let mut e = ev.entity;
    let mut key = None;
    for _ in 0..3 {
        let Ok(p) = q_parent.get(e) else { break };
        e = p.parent();
        if let Ok(r) = q_rows.get(e) {
            key = Some(r.0);
            break;
        }
    }
    // A configured source's Checkbox input.
    if let Some(k) = which
        .strip_prefix("derived-config-")
        .and_then(|n| n.strip_suffix("-checked"))
        .and_then(|k| k.parse::<usize>().ok())
    {
        commands.queue(move |world: &mut World| {
            set_config_value(world, k, |_| {
                Some(cadrs_core::configuration::InputValue::Checked(on))
            })
        });
        return;
    }
    commands.queue(move |world: &mut World| {
        let Some((_, _, mut d)) = current(world) else {
            return;
        };
        let label = match (which.as_str(), key) {
            ("derived-all-checkbox", _) => {
                d.selection.all = on;
                "Derive the whole Part Studio"
            }
            ("derived-include-connectors-checkbox", _) => {
                d.include_connectors = on;
                "Include mate connectors"
            }
            ("derived-include-properties-checkbox", _) => {
                d.include_properties = on;
                "Include properties"
            }
            ("derived-board-off-board-checkbox", _) => {
                let Some(b) = d.board.as_mut() else { return };
                b.options.off_board = on;
                "Parts off the board"
            }
            ("derived-board-skins-checkbox", _) => {
                let Some(b) = d.board.as_mut() else { return };
                b.options.skins = on;
                "Board skins"
            }
            (_, Some(k)) => {
                fn toggle<T: PartialEq>(v: &mut Vec<T>, x: T, on: bool) {
                    v.retain(|y| *y != x);
                    if on {
                        v.push(x);
                    }
                }
                match k {
                    EntityKey::Footprint(f) => {
                        let Some(b) = d.board.as_mut() else { return };
                        // Ticked: it comes in (it is not left out).
                        toggle(&mut b.options.exclude, f, !on);
                    }
                    EntityKey::Part(p) => toggle(&mut d.selection.parts, p, on),
                    EntityKey::Sketch(f) => toggle(&mut d.selection.sketches, f, on),
                    EntityKey::Plane(f) => toggle(&mut d.selection.planes, f, on),
                    EntityKey::Connector(f) => toggle(&mut d.selection.connectors, f, on),
                    EntityKey::Package(f) => toggle(&mut d.selection.packages, f, on),
                }
                "Derive"
            }
            _ => return,
        };
        set(world, d, Vec::new(), label);
    });
}

/// The configuration a workspace Part Studio source of this document is derived in: its
/// configuration and the values (`None` when it has none, or for a version or a board).
pub fn source_configuration(
    doc: &cadrs_core::Document,
    d: &DerivedFeature,
) -> Option<(
    cadrs_core::configuration::Configuration,
    cadrs_core::configuration::ConfigValues,
)> {
    let r = d.source?;
    if d.board.is_some() || r.at != RefAt::Workspace || r.document_or(doc.id) != doc.id {
        return None;
    }
    let el = doc.elements.iter().find(|e| e.id == r.element)?;
    if el.configuration.is_empty() || !matches!(el.kind, ElementKind::PartStudio { .. }) {
        return None;
    }
    let values = d
        .configuration
        .clone()
        .unwrap_or_else(|| el.configuration.active.clone());
    Some((el.configuration.clone(), el.configuration.complete(&values)))
}

/// Sets input `k` of the configuration the source is derived in.
fn set_config_value(
    world: &mut World,
    k: usize,
    value: impl FnOnce(
        &cadrs_core::configuration::ConfigInput,
    ) -> Option<cadrs_core::configuration::InputValue>,
) {
    let Some((_, _, mut d)) = current(world) else {
        return;
    };
    let Some((c, mut values)) = source_configuration(&world.resource::<ActiveDocument>().doc, &d)
    else {
        return;
    };
    let Some(input) = c.inputs.get(k) else { return };
    let Some(v) = value(input) else { return };
    values.set(input.id, v);
    let label = format!("Derive in {}", c.describe(&values));
    d.configuration = Some(values);
    set(world, d, Vec::new(), &label);
}

/// A List input of the source's configuration picked (`derived-config-<k>`).
fn on_config_select(ev: On<cadrs_ui::SelectChange>, q: Query<&Name>, mut commands: Commands) {
    let Some(k) = q
        .get(ev.entity)
        .ok()
        .and_then(|n| n.as_str().strip_prefix("derived-config-"))
        .and_then(|k| k.parse::<usize>().ok())
    else {
        return;
    };
    let i = ev.index;
    commands.queue(move |world: &mut World| {
        set_config_value(world, k, |input| match &input.kind {
            cadrs_core::configuration::InputKind::List { rows, .. } => rows
                .get(i)
                .map(|r| cadrs_core::configuration::InputValue::Row(r.id)),
            _ => None,
        })
    });
}

#[allow(clippy::too_many_arguments)]
fn on_button(
    a: On<Activate>,
    q: Query<&Name>,
    q_studio: Query<&StudioPick>,
    q_base: Query<&BasePick>,
    q_anchor: Query<&AnchorPick>,
    session: Option<Res<DerivedSession>>,
    mut commands: Commands,
) {
    let Some(s) = session else { return };
    if let Ok(p) = q_anchor.get(a.entity).copied() {
        commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            let Some(b) = d.board.as_mut() else { return };
            b.options.anchor = BoardAnchor::Footprint(p.0);
            set(world, d, Vec::new(), "Board point");
        });
        return;
    }
    if let Ok(p) = q_studio.get(a.entity).copied() {
        commands.queue(move |world: &mut World| set_source(world, p.0, p.1));
        return;
    }
    if let Ok(b) = q_base.get(a.entity).copied() {
        commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            d.placement = DerivedPlacement::BaseConnector(Some(b.0));
            set(world, d, Vec::new(), "Base mate connector");
        });
        return;
    }
    let Ok(n) = q.get(a.entity) else { return };
    let opened = s.browse.opened.as_ref().map(|o| o.document);
    match n.as_str() {
        "derived-change-source" => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<DerivedSession>() {
                s.picking = !s.picking;
            }
        }),
        "derived-other-back" => commands.queue(|world: &mut World| {
            linked::with_browse(world, Owner::Derived, |b| {
                b.opened = None;
                b.graph = false;
            });
        }),
        "derived-other-graph" => commands.queue(|world: &mut World| {
            linked::with_browse(world, Owner::Derived, |b| b.graph = !b.graph);
        }),
        "derived-current-graph" => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<DerivedSession>() {
                s.current_graph = !s.current_graph;
            }
        }),
        "derived-current-create-version" => commands.queue(|world: &mut World| {
            linked::open_create_version_dialog(world, VersionTarget::Current)
        }),
        "derived-other-create-version" | "derived-other-no-version-create" => {
            if let Some(d) = opened {
                commands.queue(move |world: &mut World| {
                    linked::open_create_version_dialog(
                        world,
                        VersionTarget::Other(d, Owner::Derived),
                    )
                });
            }
        }
        _ => {}
    }
}

fn on_graph_pick(
    ev: On<VersionGraphSelect>,
    session: Option<Res<DerivedSession>>,
    mut commands: Commands,
) {
    if session.is_none()
        || (ev.graph != "derived-current-graph-view" && ev.graph != "derived-other-graph-view")
    {
        return;
    }
    let other = ev.graph == "derived-other-graph-view";
    let index = ev.index;
    commands.queue(move |world: &mut World| {
        let Some(s) = world.get_resource::<DerivedSession>().cloned() else {
            return;
        };
        let document = if other {
            s.browse.opened.as_ref().map(|o| o.document)
        } else {
            Some(world.resource::<ActiveDocument>().doc.id)
        };
        let Some(document) = document else { return };
        let (_, picks) = linked::version_graph(world, "x", document, None);
        let Some(pick) = picks.get(index).copied() else {
            return;
        };
        if other {
            if let GraphPick::Version(v) = pick {
                linked::open_in(world, Owner::Derived, document, Some(v));
            }
            return;
        }
        let current = match pick {
            GraphPick::Workspace => None,
            GraphPick::Version(v) => match linked::open(world, document, Some(v)) {
                Ok(o) => Some(o),
                Err(m) => {
                    linked::toast(world, m);
                    return;
                }
            },
        };
        if let Some(mut s) = world.get_resource_mut::<DerivedSession>() {
            s.current = current;
            s.current_graph = false;
        }
    });
}

fn on_list_activate(ev: On<SelectionListActivate>, q: Query<&Name>, mut commands: Commands) {
    let target = match q.get(ev.entity).map(|n| n.as_str()) {
        Ok("derived-locations") => PickTarget::Locations,
        Ok("derived-merge-targets") => PickTarget::Merge,
        _ => return,
    };
    commands.queue(move |world: &mut World| {
        if let Some(mut s) = world.get_resource_mut::<DerivedSession>() {
            s.picks = target;
        }
    });
}

fn on_list_remove(ev: On<SelectionListRemove>, q: Query<&Name>, mut commands: Commands) {
    let Ok(n) = q.get(ev.entity) else { return };
    let i = ev.index;
    match n.as_str() {
        "derived-locations" => commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            if i < d.locations.len() {
                d.locations.remove(i);
                set(world, d, Vec::new(), "Remove location");
            }
        }),
        "derived-merge-targets" => commands.queue(move |world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            if let Some(m) = d.merge.as_mut()
                && i < m.targets.len()
            {
                m.targets.remove(i);
                set(world, d, Vec::new(), "Merge with");
            }
        }),
        "derived-base-field" => commands.queue(|world: &mut World| {
            let Some((_, _, mut d)) = current(world) else {
                return;
            };
            d.placement = DerivedPlacement::BaseConnector(None);
            set(world, d, Vec::new(), "Base mate connector");
        }),
        _ => {}
    }
}

/// The Other documents search field.
fn read_search(
    q: Query<(&Name, &bevy::text::EditableText)>,
    session: Option<ResMut<DerivedSession>>,
) {
    let Some(mut s) = session else { return };
    if let Some((_, t)) = q
        .iter()
        .find(|(n, _)| n.as_str() == "derived-other-search-field")
    {
        let v = t.value().to_string();
        if s.browse.search != v {
            s.browse.search = v;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What the dialog shows

/// The source's explicit mate connectors (the Base mate connector's choices).
fn source_connectors(d: &DerivedFeature) -> Vec<(ConnectorRef, String)> {
    d.studio
        .iter()
        .filter(|f| matches!(f.kind, FeatureKind::MateConnector(_)))
        .map(|f| (ConnectorRef::Feature(f.id), f.name.clone()))
        .collect()
}

/// A location's label.
fn location_label(features: &[Feature], c: &ConnectorRef) -> String {
    match c {
        ConnectorRef::Implicit(ConnectorOrigin::Origin) => tr("view-derived-origin"),
        c => c.label(features),
    }
}

/// The source card's name and subtitle ("Block", "Block source · V1").
fn source_text(doc: &cadrs_core::Document, d: &DerivedFeature) -> (String, String) {
    let Some(r) = d.source else {
        return (String::new(), String::new());
    };
    let this = r.document_or(doc.id) == doc.id;
    let sub = match (this, r.at) {
        (true, RefAt::Workspace) => tr("view-derived-this-document-main"),
        (true, RefAt::Version(_)) => tr_with(
            "view-derived-this-document-version",
            &[("version", &d.version_name)],
        ),
        (false, _) => format!("{} · {}", d.document_name, d.version_name),
    };
    match &d.board {
        Some(b) => (b.board_name.clone(), format!("{} · {sub}", d.source_name)),
        None => (d.source_name.clone(), sub),
    }
}

/// A row of the source picker: its label, subtitle, reference and (a PCB Studio's) board.
type SourceRow = (String, String, SourceRef, Option<BoardId>);

/// What the picker offers: the Part Studios, then every board designed in cadrs of each PCB
/// Studio.
fn studio_rows(world: &World, s: &DerivedSession) -> Vec<SourceRow> {
    let doc = &world.resource::<ActiveDocument>().doc;
    // (tab, its label, the board) per source.
    let sources = |d: &cadrs_core::Document| -> Vec<(ElementId, String, Option<BoardId>, String)> {
        let mut v: Vec<(ElementId, String, Option<BoardId>, String)> = d
            .elements
            .iter()
            .filter(|e| matches!(e.kind, ElementKind::PartStudio { .. }) && e.id != s.element)
            .map(|e| (e.id, e.name.clone(), None, String::new()))
            .collect();
        for e in &d.elements {
            let Some(pcb) = e.pcb() else { continue };
            // (An IDF board comes too: its outline and package boxes, read-only.)
            for b in &pcb.boards {
                let studio = if b.design().is_some() {
                    e.name.clone()
                } else {
                    tr_with("view-derived-idf-read-only", &[("studio", &e.name)])
                };
                v.push((e.id, b.name().to_string(), Some(b.id), studio));
            }
        }
        v
    };
    let sub = |studio: &str, rest: &str| {
        if studio.is_empty() {
            rest.to_string()
        } else {
            format!("{studio} · {rest}")
        }
    };
    if s.source_tab == 0 {
        return match &s.current {
            None => sources(doc)
                .into_iter()
                .map(|(e, n, b, st)| {
                    (
                        n,
                        sub(&st, &tr("view-derived-main-follows-tab")),
                        SourceRef {
                            document: None,
                            at: RefAt::Workspace,
                            element: e,
                            pinned: false,
                        },
                        b,
                    )
                })
                .collect(),
            Some(o) => {
                let Some((v, vn)) = o.version.clone() else {
                    return Vec::new();
                };
                sources(&o.doc)
                    .into_iter()
                    .map(|(e, n, b, st)| (n, sub(&st, &vn), SourceRef::version(None, e, v), b))
                    .collect()
            }
        };
    }
    match &s.browse.opened {
        Some(o) => {
            let Some((v, vn)) = o.version.clone() else {
                return Vec::new();
            };
            sources(&o.doc)
                .into_iter()
                .map(|(e, n, b, st)| {
                    (
                        n,
                        sub(&st, &vn),
                        SourceRef::version(Some(o.document), e, v),
                        b,
                    )
                })
                .collect()
        }
        None => Vec::new(),
    }
}

/// A derived board's options as the dialog shows them.
#[derive(Debug, Clone, PartialEq)]
struct BoardRows {
    components: usize,
    skins: bool,
    seat: usize,
    /// 0 a fixed point, 1 the layout origin, 2 the outline centre, 3 a footprint.
    anchor: usize,
    view: usize,
    off_board: bool,
    /// Each footprint with a model: its id, "J1 MCU left (bottom)", whether it comes in, and
    /// whether the side filter or its place off the board leaves it out regardless.
    footprints: Vec<(uuid::Uuid, String, String, bool, bool)>,
    /// The footprint the board is placed by (with anchor 3).
    anchor_footprint: Option<uuid::Uuid>,
    /// The sketch a board made from a sketch lies on (instead of locations): its name, if it
    /// is still there.
    on_sketch: Option<Option<String>>,
}

/// Everything the dialog shows (it is rebuilt when this changes).
#[derive(Debug, Clone, PartialEq)]
struct View {
    title: String,
    picking: bool,
    source_tab: usize,
    current_label: String,
    current_graph: bool,
    browse_opened: Option<(cadrs_core::DocumentId, String, String, bool)>,
    browse_location: linked::Location,
    browse_graph: bool,
    searching: bool,
    studios: Vec<SourceRow>,
    source: (String, String),
    board: Option<BoardRows>,
    linked: bool,
    all: bool,
    entities: Vec<(EntityKey, String, &'static str, bool)>,
    locations: Vec<String>,
    locations_active: bool,
    /// A Custom feature's operation (its index in `BooleanKind::ALL`), the parts it merges with,
    /// and whether picks go to them.
    merge: Option<(usize, Vec<String>, bool)>,
    placement: Option<Option<String>>,
    bases: Vec<(ConnectorRef, String)>,
    include_connectors: bool,
    include_properties: bool,
    /// A configured source's configuration and the values it is derived in.
    config: Option<(
        cadrs_core::configuration::Configuration,
        cadrs_core::configuration::ConfigValues,
    )>,
    generation: u64,
}

fn view(world: &World) -> Option<(View, bool)> {
    let (s, f, d) = current(world)?;
    let doc = &world.resource::<ActiveDocument>().doc;
    let el = doc.element(s.element)?;
    let cache = world.resource::<crate::parts::PartCache>();
    let valid = f.is_valid() && !cache.errors.contains_key(&f.id) && !cache.rebuilding;
    // The source's parts, as the source builds them (its names).
    let mut entities: Vec<(EntityKey, String, &'static str, bool)> = Vec::new();
    if d.board.is_some() {
    } else if d.source.is_some() && !d.selection.all {
        let build = cadrs_core::rebuild::build(&d.studio);
        // Issue #456: the packages first, one tick each; their parts aren't listed again.
        for q in &build.published {
            entities.push((
                EntityKey::Package(q.feature),
                q.name.clone(),
                "publish-geometry",
                d.selection.packages.contains(&q.feature),
            ));
        }
        for p in build
            .parts
            .iter()
            .filter(|p| cadrs_core::publish::package_of(&build.published, p.id).is_none())
        {
            entities.push((
                EntityKey::Part(p.id),
                cadrs_core::parts::display_name(p, &d.props).to_string(),
                "part",
                d.selection.parts.contains(&p.id),
            ));
        }
        for x in &d.studio {
            let (k, icon, on) = match &x.kind {
                FeatureKind::Sketch(_) => (
                    EntityKey::Sketch(x.id),
                    "sketch",
                    d.selection.sketches.contains(&x.id),
                ),
                FeatureKind::Plane(_) => (
                    EntityKey::Plane(x.id),
                    "plane",
                    d.selection.planes.contains(&x.id),
                ),
                FeatureKind::MateConnector(_) => (
                    EntityKey::Connector(x.id),
                    "mate-connector",
                    d.selection.connectors.contains(&x.id),
                ),
                _ => continue,
            };
            entities.push((k, x.name.clone(), icon, on));
        }
    }
    let current_label = s
        .current
        .as_ref()
        .map(|o| o.version_label())
        .unwrap_or_else(|| "Main".into());
    let placement = match d.placement {
        DerivedPlacement::BaseOrigin => None,
        DerivedPlacement::BaseConnector(c) => Some(c.map(|c| c.label(&d.studio))),
    };
    let v = View {
        title: f.name.clone(),
        picking: s.picking,
        source_tab: s.source_tab,
        current_label,
        current_graph: s.current_graph,
        browse_opened: s.browse.opened.as_ref().map(|o| {
            (
                o.document,
                o.name.clone(),
                o.version_label(),
                o.version.is_some(),
            )
        }),
        browse_location: s.browse.location,
        browse_graph: s.browse.graph,
        searching: !s.browse.search.trim().is_empty(),
        studios: if s.picking {
            studio_rows(world, &s)
        } else {
            Vec::new()
        },
        source: source_text(doc, &d),
        board: d.board.as_ref().map(|b| {
            use cadrs_core::pcb::board3d::{BoardAnchor as A, on_board};
            let o = &b.options;
            let region = cadrs_eda::outline::board_region(&b.layout);
            let footprints = b
                .layout
                .footprints
                .iter()
                .filter(|f| cadrs_core::pcb::model::shown_model(&f.footprint).is_some())
                .map(|f| {
                    let value = f
                        .footprint
                        .field(cadrs_eda::symbol::fields::VALUE)
                        .map(|v| v.text.text.text.clone())
                        .unwrap_or_default();
                    let mut label = if value.is_empty() {
                        f.reference().to_string()
                    } else {
                        format!("{} {value}", f.reference())
                    };
                    // (The row's name keeps the English label: it doesn't change with the language.)
                    let mut name = label.clone();
                    if f.placement.side == cadrs_eda::layer::Side::Bottom {
                        name.push_str(" (bottom)");
                        label = tr_with("view-derived-footprint-bottom", &[("footprint", &label)]);
                    }
                    let off = !on_board(&region, f);
                    if off {
                        name.push_str(" (off the board)");
                        label =
                            tr_with("view-derived-footprint-off-board", &[("footprint", &label)]);
                    }
                    let blocked = !o.components.takes(f.placement.side) || (off && !o.off_board);
                    (
                        f.id,
                        name,
                        label,
                        !blocked && !o.exclude.contains(&f.id),
                        blocked,
                    )
                })
                .collect();
            BoardRows {
                components: ComponentFilter::ALL
                    .iter()
                    .position(|c| *c == o.components)
                    .unwrap_or(0),
                skins: o.skins,
                seat: usize::from(o.seat == BoardSeat::Top),
                anchor: match o.anchor {
                    A::At { .. } | A::Pending => 0,
                    A::Origin => 1,
                    A::Center => 2,
                    A::Footprint(_) => 3,
                },
                view: usize::from(o.view == BoardView::Layout),
                off_board: o.off_board,
                footprints,
                anchor_footprint: match o.anchor {
                    A::Footprint(id) => Some(id),
                    _ => None,
                },
                on_sketch: b.on_sketch.map(|f| el.feature(f).map(|f| f.name.clone())),
            }
        }),
        linked: d.source.is_some_and(|r| r.at != RefAt::Workspace),
        all: d.selection.all,
        entities,
        locations: d
            .locations
            .iter()
            .map(|c| location_label(el.features(), c))
            .collect(),
        locations_active: s.picks == PickTarget::Locations,
        merge: d.merge.as_ref().map(|m| {
            let built = world.resource::<crate::parts::PartCache>();
            (
                cadrs_core::document::BooleanKind::ALL
                    .iter()
                    .position(|k| *k == m.op)
                    .unwrap_or(0),
                m.targets
                    .iter()
                    .map(|p| {
                        built
                            .parts
                            .iter()
                            .find(|q| q.id == *p)
                            .map(|q| q.name.clone())
                            .unwrap_or_else(|| "(missing part)".into())
                    })
                    .collect(),
                s.picks == PickTarget::Merge,
            )
        }),
        placement,
        bases: source_connectors(&d),
        include_connectors: d.include_connectors,
        include_properties: d.include_properties,
        config: source_configuration(doc, &d),
        generation: world.resource::<DocLog>().generation,
    };
    Some((v, valid))
}

/// Keeps the dialog in step with the feature and the session.
fn sync_dialog(
    world: &mut World,
    q: &mut QueryState<Entity, With<DerivedDialog>>,
    mut last: Local<Option<View>>,
) {
    let found = view(world);
    let dialog = q.iter(world).next();
    let Some((v, valid)) = found else {
        if let Some(e) = dialog {
            world.entity_mut(e).despawn();
        }
        *last = None;
        return;
    };
    let theme = world.resource::<Theme>().clone();
    let dialog = match dialog {
        Some(e) => e,
        None => {
            let mut qa = world.query_filtered::<Entity, With<ViewportArea>>();
            let Some(area) = qa.iter(world).next() else {
                return;
            };
            let tf = theme.clone();
            let e = world
                .spawn((
                    DerivedDialog,
                    DespawnOnExit(AppState::Document),
                    FeatureDialog::new("derived-dialog")
                        .title(v.title.clone())
                        .valid(valid)
                        .width(300.0)
                        .body_padding(UiRect::ZERO)
                        .body(|p| {
                            p.spawn((
                                DerivedBody,
                                Name::new("derived-body"),
                                Node {
                                    flex_direction: FlexDirection::Column,
                                    width: Val::Percent(100.0),
                                    ..default()
                                },
                            ));
                        })
                        .footer(move |f| {
                            f.spawn(Node {
                                flex_grow: 1.0,
                                ..default()
                            });
                            f.spawn(crate::help::help_icon("derived-help", "derived"))
                                .insert(Tooltip::new(tr(HELP)));
                            let _ = &tf;
                        })
                        .build(&theme),
                ))
                .id();
            world.entity_mut(area).add_child(e);
            *last = None;
            e
        }
    };
    let want = FeatureDialogState {
        title: v.title.clone(),
        valid,
        error: false,
    };
    if let Some(mut st) = world.get_mut::<FeatureDialogState>(dialog)
        && *st != want
    {
        *st = want;
    }
    let mut qb = world.query_filtered::<Entity, With<DerivedBody>>();
    let Some(body) = qb.iter(world).next() else {
        return;
    };
    if last.as_ref() == Some(&v) {
        return;
    }
    world.entity_mut(body).despawn_children();
    let session = world.resource::<DerivedSession>().clone();
    // The browser's list (read from the library) and its thumbnails.
    let (list, thumbs) = if v.picking && v.source_tab == 1 && session.browse.opened.is_none() {
        let list = linked::browser_list(world, &session.browse);
        let thumbs = linked::browser_thumbs(world, &list.rows);
        (list, thumbs)
    } else {
        (linked::BrowserList::default(), Default::default())
    };
    let doc_name = world.resource::<ActiveDocument>().doc.name.clone();
    let this_id = world.resource::<ActiveDocument>().doc.id;
    let current_graph = if v.picking && v.source_tab == 0 && v.current_graph {
        let sel = session
            .current
            .as_ref()
            .and_then(|o| o.version.as_ref().map(|x| x.0));
        Some(linked::version_graph(world, "derived-current-graph-view", this_id, sel).0)
    } else {
        None
    };
    let other_graph = match (
        &session.browse.opened,
        v.picking && v.source_tab == 1 && session.browse.graph,
    ) {
        (Some(o), true) => Some(
            linked::version_graph(
                world,
                "derived-other-graph-view",
                o.document,
                o.version.as_ref().map(|x| x.0),
            )
            .0,
        ),
        _ => None,
    };
    let t = theme.clone();
    let vv = v.clone();
    let mut commands = world.commands();
    commands.entity(body).with_children(|p| {
        spawn_body(
            p,
            &t,
            &vv,
            &session,
            &doc_name,
            &list,
            &thumbs,
            current_graph,
            other_graph,
        )
    });
    world.flush();
    *last = Some(v);
}

/// The help tooltip's key.
const HELP: &str = "view-derived-help";

/// A section's heading, the text of `key`.
fn section(p: &mut ChildSpawnerCommands, t: &Theme, name: &str, key: &'static str) {
    p.spawn((
        Name::new(name.to_string()),
        t.text(tr(key), t.font_sm, FontWeight::BOLD, t.muted_foreground),
        Translated(key),
        Node {
            margin: UiRect::new(Val::Px(6.0), Val::Px(4.0), Val::Px(8.0), Val::Px(3.0)),
            ..default()
        },
    ));
}

#[allow(clippy::too_many_arguments)]
fn spawn_body(
    p: &mut ChildSpawnerCommands,
    t: &Theme,
    v: &View,
    s: &DerivedSession,
    doc_name: &str,
    list: &linked::BrowserList,
    thumbs: &std::collections::HashMap<cadrs_core::DocumentId, Handle<Image>>,
    current_graph: Option<cadrs_ui::VersionGraph>,
    other_graph: Option<cadrs_ui::VersionGraph>,
) {
    // Source.
    if v.picking {
        p.spawn(
            TabStrip::new("derived-source-tabs")
                .compact()
                .equal()
                .tab(tr("view-derived-current-document"))
                .tab(tr("view-derived-other-documents"))
                .selected(v.source_tab)
                .build(t),
        );
        p.spawn((
            Name::new("derived-source-panel"),
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(4.0)),
                ..default()
            },
        ))
        .with_children(|c| {
            if v.source_tab == 0 {
                c.spawn(
                    OpenedHeader::new(
                        "derived-current",
                        doc_name.to_string(),
                        v.current_label.clone(),
                    )
                    .back(false)
                    .graph_open(v.current_graph)
                    .build(t),
                );
                if let Some(g) = current_graph {
                    c.spawn(g.build(t));
                } else {
                    studio_list(c, t, &v.studios);
                }
            } else {
                match &s.browse.opened {
                    None => linked::spawn_browser(c, t, Owner::Derived, &s.browse, list, thumbs),
                    Some(o) => {
                        c.spawn(
                            OpenedHeader::new("derived-other", o.name.clone(), o.version_label())
                                .graph_open(s.browse.graph)
                                .build(t),
                        );
                        if o.version.is_none() {
                            linked::spawn_no_version(c, t, Owner::Derived);
                        } else if let Some(g) = other_graph {
                            c.spawn(g.build(t));
                        } else {
                            studio_list(c, t, &v.studios);
                        }
                    }
                }
            }
        });
        if !v.source.0.is_empty() {
            p.spawn(Node {
                justify_content: JustifyContent::FlexEnd,
                padding: UiRect::new(Val::Px(6.0), Val::Px(6.0), Val::Px(0.0), Val::Px(4.0)),
                ..default()
            })
            .with_child(
                cadrs_ui::Button::new("derived-change-source")
                    .label(tr("view-derived-keep-source"))
                    .small()
                    .outline()
                    .build(t),
            );
        }
        return;
    }
    p.spawn((
        Name::new("derived-source-card"),
        Node {
            align_items: AlignItems::Center,
            column_gap: Val::Px(6.0),
            margin: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(6.0), Val::Px(2.0)),
            padding: UiRect::all(Val::Px(6.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(4.0)),
            ..default()
        },
        BorderColor::all(t.border),
        Tooltip::new(tr(if v.linked {
            "view-derived-source-linked-tooltip"
        } else {
            "view-derived-source-tab-tooltip"
        })),
    ))
    .with_children(|r| {
        r.spawn(cadrs_ui::icon(
            if v.board.is_some() {
                "pcb-studio"
            } else {
                "part-studio"
            },
            16.0,
            t.muted_foreground,
        ));
        r.spawn(Node {
            flex_direction: FlexDirection::Column,
            flex_grow: 1.0,
            min_width: Val::Px(0.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|c| {
            // Cut with "…" before Change (P3G.5 judge).
            let cut = || {
                (
                    TextLayout::no_wrap(),
                    cadrs_ui::ellipsis::Ellipsis::default(),
                    cadrs_ui::ellipsis::Ellipsis::node(),
                )
            };
            c.spawn((
                Name::new("derived-source-name"),
                t.text(
                    v.source.0.clone(),
                    t.font_base,
                    FontWeight::BOLD,
                    t.foreground,
                ),
            ))
            .insert(cut());
            c.spawn((
                Name::new("derived-source-version"),
                t.text(
                    v.source.1.clone(),
                    t.font_sm,
                    FontWeight::NORMAL,
                    t.muted_foreground,
                ),
            ))
            .insert(cut());
        });
        if v.linked {
            r.spawn((
                Name::new("derived-source-link"),
                cadrs_ui::icon("link", 14.0, Color::srgb_u8(0x26, 0x26, 0x26)),
            ));
        }
        r.spawn(
            cadrs_ui::Button::new("derived-change-source")
                .label(tr("view-derived-change"))
                .small()
                .outline()
                .tooltip(tr("view-derived-change-tooltip"))
                .build(t),
        );
    });
    if let Some(b) = &v.board {
        spawn_board_options(p, t, v, b);
        return;
    }
    // Configuration (a configured Part Studio): a list per List input, a checkbox per Checkbox.
    if let Some((c, values)) = &v.config {
        use cadrs_core::configuration::{InputKind, Resolved};
        section(p, t, "derived-configuration-label", "config-configuration");
        p.spawn(Node {
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(2.0),
            padding: UiRect::horizontal(Val::Px(6.0)),
            ..default()
        })
        .with_children(|c2| {
            for (k, (input, r)) in c.inputs.iter().zip(c.resolve(values)).enumerate() {
                match (&input.kind, r) {
                    (InputKind::List { rows, .. }, Resolved::Row(i)) => {
                        c2.spawn(Node {
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(8.0),
                            ..default()
                        })
                        .with_children(|row| {
                            row.spawn((
                                t.text(
                                    input.name.clone(),
                                    t.font_sm,
                                    FontWeight::NORMAL,
                                    t.foreground,
                                ),
                                Node {
                                    width: Val::Px(90.0),
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                            ));
                            let mut sel = cadrs_ui::Select::new(format!("derived-config-{k}"))
                                .width(Val::Px(150.0));
                            for r in rows {
                                sel = sel.option(r.name.clone(), true);
                            }
                            row.spawn(sel.selected(i).build(t));
                        });
                    }
                    (InputKind::Checkbox { .. }, Resolved::Checked(on)) => {
                        c2.spawn(
                            cadrs_ui::Checkbox::new(format!("derived-config-{k}-checked"))
                                .label(input.name.clone())
                                .checked(on)
                                .build(t),
                        );
                    }
                    _ => {}
                }
            }
        });
    }
    // Derive.
    section(p, t, "derived-derive-label", "view-derived-derive");
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::horizontal(Val::Px(4.0)),
        ..default()
    })
    .with_children(|c| {
        c.spawn(
            OptionRow::new("derived-all", tr("view-derived-all"))
                .checked(v.all)
                .build(t),
        );
        for (k, label, icon, on) in &v.entities {
            let kind = match k {
                EntityKey::Part(_) => "part",
                EntityKey::Sketch(_) => "sketch",
                EntityKey::Plane(_) => "plane",
                EntityKey::Connector(_) => "connector",
                EntityKey::Footprint(_) => "footprint",
                EntityKey::Package(_) => "package",
            };
            c.spawn((
                EntityRow(*k),
                OptionRow::new(
                    format!("derived-{kind}-{}", linked::slug(label)),
                    label.clone(),
                )
                .icon(icon)
                .checked(*on)
                .build(t),
            ));
        }
    });
    // Locations.
    section(p, t, "derived-locations-label", "view-derived-locations");
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::horizontal(Val::Px(4.0)),
        ..default()
    })
    .with_children(|c| {
        c.spawn(
            SelectionList::new("derived-locations")
                .placeholder(tr("view-derived-locations-placeholder"))
                .items(v.locations.clone())
                .active(v.locations_active)
                .build(t),
        );
    });
    // A Custom feature: what it does with the parts it merges with.
    if let Some((op, targets, active)) = &v.merge {
        section(p, t, "derived-merge-label", "view-custom-merge");
        p.spawn(
            TabStrip::new("derived-merge-op")
                .compact()
                .equal()
                .tab(tr("model-boolean-union"))
                .tab(tr("model-boolean-subtract"))
                .tab(tr("model-op-intersect"))
                .selected(*op)
                .build(t),
        );
        p.spawn(Node {
            flex_direction: FlexDirection::Column,
            padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(4.0), Val::Px(0.0)),
            ..default()
        })
        .with_children(|c| {
            c.spawn(
                SelectionList::new("derived-merge-targets")
                    .placeholder(tr("view-custom-merge-placeholder"))
                    .items(targets.clone())
                    .active(*active)
                    .build(t),
            );
        });
    }
    // Placement.
    section(p, t, "derived-placement-label", "view-derived-placement");
    p.spawn(
        TabStrip::new("derived-placement")
            .compact()
            .equal()
            .tab(tr("view-derived-base-origin"))
            .tab(tr("view-derived-base-connector"))
            .selected(usize::from(v.placement.is_some()))
            .build(t),
    );
    if let Some(chosen) = &v.placement {
        p.spawn(Node {
            flex_direction: FlexDirection::Column,
            padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(4.0), Val::Px(0.0)),
            row_gap: Val::Px(2.0),
            ..default()
        })
        .with_children(|c| {
            c.spawn(
                SelectionList::new("derived-base-field")
                    .placeholder(tr("view-derived-base-connector"))
                    .items(chosen.iter().cloned().collect())
                    .active(false)
                    .build(t),
            );
            if v.bases.is_empty() {
                c.spawn((
                    t.text(
                        tr("view-derived-no-connectors"),
                        t.font_sm,
                        FontWeight::NORMAL,
                        t.muted_foreground,
                    ),
                    Translated("view-derived-no-connectors"),
                    Node {
                        margin: UiRect::all(Val::Px(4.0)),
                        ..default()
                    },
                ));
            }
            for (cref, name) in &v.bases {
                c.spawn((
                    linked_location_row(
                        format!("derived-base-{}", linked::slug(name)),
                        name.clone(),
                        t,
                    ),
                    BasePick(*cref),
                ));
            }
        });
    }
    // Options.
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(8.0), Val::Px(6.0)),
        ..default()
    })
    .with_children(|c| {
        c.spawn(
            OptionRow::new(
                "derived-include-connectors",
                tr("view-derived-include-connectors"),
            )
            .checked(v.include_connectors)
            .build(t),
        );
        c.spawn(
            OptionRow::new(
                "derived-include-properties",
                tr("view-derived-include-properties"),
            )
            .checked(v.include_properties)
            .build(t),
        );
    });
}

/// The dialog's body under the source card for a PCB Studio board:
/// what it shows, which components come in, where it goes and how it sits there.
fn spawn_board_options(p: &mut ChildSpawnerCommands, t: &Theme, v: &View, b: &BoardRows) {
    section(p, t, "derived-board-view-label", "view-derived-show");
    p.spawn(
        TabStrip::new("derived-board-view")
            .compact()
            .equal()
            .tab(tr("view-derived-3d-model"))
            .tab(tr("view-derived-layout"))
            .selected(b.view)
            .build(t),
    );
    section(p, t, "derived-components-label", "view-derived-components");
    p.spawn(
        TabStrip::new("derived-board-components")
            .compact()
            .equal()
            .tab(tr("view-derived-components-all"))
            .tab(tr("view-derived-components-top"))
            .tab(tr("view-derived-components-bottom"))
            .tab(tr("common-none"))
            .selected(b.components)
            .build(t),
    );
    // A list scrolled with a scrollbar beside it (a board has dozens of footprints).
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        max_height: Val::Px(260.0),
        ..default()
    })
    .with_children(|frame| {
        let list = frame
            .spawn((
                Name::new("derived-footprints"),
                bevy::ui_widgets::ScrollArea,
                cadrs_ui::scrollbar::ScrollGutter(8.0),
                Node {
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(4.0), Val::Px(0.0)),
                    max_height: Val::Px(260.0),
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .with_children(|c| {
                for (id, name, label, on, blocked) in &b.footprints {
                    c.spawn((
                        EntityRow(EntityKey::Footprint(*id)),
                        OptionRow::new(
                            format!("derived-footprint-{}", linked::slug(name)),
                            label.clone(),
                        )
                        .icon("chip")
                        .checked(*on)
                        .disabled(*blocked)
                        .build(t),
                    ));
                }
            })
            .id();
        frame.spawn(cadrs_ui::vertical_scrollbar(
            t,
            "derived-footprints-scrollbar",
            list,
        ));
    });
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::horizontal(Val::Px(4.0)),
        ..default()
    })
    .with_child(
        OptionRow::new(
            "derived-board-off-board",
            tr("view-derived-include-off-board"),
        )
        .checked(b.off_board)
        .build(t),
    );
    section(p, t, "derived-locations-label", "view-derived-locations");
    if let Some(sk) = &b.on_sketch {
        let text = match sk {
            Some(sk) => tr_with("view-derived-on-sketch", &[("sketch", sk)]),
            None => tr("view-derived-on-its-sketch"),
        };
        p.spawn((
            Name::new("derived-board-on-sketch"),
            t.text(text, t.font_sm, FontWeight::NORMAL, t.muted_foreground),
            Node {
                margin: UiRect::new(Val::Px(8.0), Val::Px(6.0), Val::Px(0.0), Val::Px(4.0)),
                max_width: Val::Percent(100.0),
                ..default()
            },
        ))
        .insert(TextLayout::new(
            bevy::text::Justify::Left,
            bevy::text::LineBreak::WordBoundary,
        ));
    }
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::horizontal(Val::Px(4.0)),
        ..default()
    })
    .with_children(|c| {
        c.spawn(
            SelectionList::new("derived-locations")
                .placeholder(tr("view-derived-locations-placeholder"))
                .items(v.locations.clone())
                .active(v.locations_active)
                .build(t),
        );
    });
    section(
        p,
        t,
        "derived-board-anchor-label",
        "view-derived-board-point",
    );
    p.spawn(
        TabStrip::new("derived-board-anchor")
            .compact()
            .equal()
            .tab(tr("view-derived-anchor-fixed"))
            .tab(tr("view-derived-origin"))
            .tab(tr("view-derived-anchor-centre"))
            .tab(tr("view-derived-anchor-footprint"))
            .selected(b.anchor)
            .build(t),
    );
    let hint = match b.anchor {
        0 => "view-derived-anchor-fixed-hint",
        1 => "view-derived-anchor-origin-hint",
        2 => "view-derived-anchor-centre-hint",
        _ => "view-derived-anchor-footprint-hint",
    };
    // (Wrapped: the theme's text doesn't wrap.)
    p.spawn((
        Name::new("derived-board-anchor-hint"),
        t.text(tr(hint), t.font_sm, FontWeight::NORMAL, t.muted_foreground),
        Translated(hint),
        Node {
            margin: UiRect::new(Val::Px(8.0), Val::Px(6.0), Val::Px(3.0), Val::Px(0.0)),
            max_width: Val::Percent(100.0),
            ..default()
        },
    ))
    .insert(TextLayout::new(
        bevy::text::Justify::Left,
        bevy::text::LineBreak::WordBoundary,
    ));
    if b.anchor == 3 {
        p.spawn((
            Name::new("derived-board-anchor-footprints"),
            Node {
                flex_direction: FlexDirection::Column,
                padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(3.0), Val::Px(0.0)),
                max_height: Val::Px(140.0),
                overflow: Overflow::scroll_y(),
                ..default()
            },
        ))
        .with_children(|c| {
            for (id, name, label, _, _) in &b.footprints {
                let mut row = c.spawn((
                    cadrs_ui::location_row(
                        format!("derived-anchor-{}", linked::slug(name)),
                        "chip",
                        label.clone(),
                        t,
                    ),
                    AnchorPick(*id),
                ));
                if b.anchor_footprint == Some(*id) {
                    row.insert(cadrs_ui::style::Selected);
                }
            }
        });
    }
    section(p, t, "derived-board-seat-label", "view-derived-board-face");
    p.spawn(
        TabStrip::new("derived-board-seat")
            .compact()
            .equal()
            .tab(tr("view-derived-bottom-face"))
            .tab(tr("view-derived-top-face"))
            .selected(b.seat)
            .build(t),
    );
    p.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(8.0), Val::Px(6.0)),
        ..default()
    })
    .with_children(|c| {
        c.spawn(
            OptionRow::new("derived-board-skins", tr("view-derived-skins"))
                .checked(b.skins)
                .build(t),
        );
    });
}

fn linked_location_row(name: String, label: String, t: &Theme) -> impl Bundle {
    cadrs_ui::location_row(name, "mate-connector", label, t)
}

fn studio_list(c: &mut ChildSpawnerCommands, t: &Theme, rows: &[SourceRow]) {
    c.spawn((
        Name::new("derived-studios"),
        Node {
            flex_direction: FlexDirection::Column,
            max_height: Val::Px(320.0),
            overflow: Overflow::scroll_y(),
            ..default()
        },
    ))
    .with_children(|l| {
        if rows.is_empty() {
            l.spawn((
                t.text(
                    tr("view-derived-no-sources"),
                    t.font_sm,
                    FontWeight::NORMAL,
                    t.muted_foreground,
                ),
                Translated("view-derived-no-sources"),
                Node {
                    margin: UiRect::all(Val::Px(8.0)),
                    ..default()
                },
            ));
        }
        let mut heading: Option<bool> = None;
        for (label, sub, r, board) in rows {
            // "Part Studios", then "Boards".
            if heading != Some(board.is_some()) {
                heading = Some(board.is_some());
                let (name, text) = if board.is_some() {
                    ("derived-heading-boards", "view-derived-heading-boards")
                } else {
                    ("derived-heading-studios", "view-derived-heading-studios")
                };
                l.spawn((
                    Name::new(name),
                    t.text(tr(text), t.font_sm, FontWeight::BOLD, t.muted_foreground),
                    Translated(text),
                    Node {
                        margin: UiRect::new(Val::Px(6.0), Val::Px(4.0), Val::Px(6.0), Val::Px(2.0)),
                        ..default()
                    },
                ));
            }
            let (prefix, icon) = if board.is_some() {
                ("derived-board", "pcb-studio")
            } else {
                ("derived-studio", "part-studio")
            };
            l.spawn((
                cadrs_ui::DocumentRow::new(
                    format!("{prefix}-{}", linked::slug(label)),
                    label.clone(),
                    sub.clone(),
                )
                .icon(icon)
                .tooltip(tr_with("view-derived-derive-named", &[("name", label)]))
                .build(t),
                StudioPick(*r, *board),
            ));
        }
    });
}

/// A new search only rebuilds the browser's list, so the field keeps its focus and caret.
/// So does a new read of the library or its thumbnails landing ([`linked::LibrarySnapshot`]).
fn sync_source_list(world: &mut World, mut last: Local<Option<(Browse, u64)>>) {
    let Some(s) = world.get_resource::<DerivedSession>() else {
        *last = None;
        return;
    };
    if !s.picking || s.source_tab != 1 || s.browse.opened.is_some() {
        *last = None;
        return;
    }
    let browse = s.browse.clone();
    let generation = world.resource::<linked::LibrarySnapshot>().generation;
    if last
        .as_ref()
        .is_some_and(|(b, g)| b == &browse && *g == generation)
    {
        return;
    }
    let refresh = last.as_ref().is_some_and(|(b, g)| {
        b.location == browse.location && (b.search != browse.search || *g != generation)
    });
    *last = Some((browse.clone(), generation));
    if !refresh {
        return;
    }
    let mut qn = world.query::<(Entity, &Name, &ChildOf)>();
    let Some((node, parent)) = qn
        .iter(world)
        .find(|(_, n, _)| n.as_str() == "derived-other-list")
        .map(|(e, _, p)| (e, p.parent()))
    else {
        return;
    };
    let list = linked::browser_list(world, &browse);
    let thumbs = linked::browser_thumbs(world, &list.rows);
    let theme = world.resource::<Theme>().clone();
    world.entity_mut(node).despawn();
    let mut commands = world.commands();
    commands.entity(parent).with_children(|p| {
        linked::spawn_browser_list(p, &theme, Owner::Derived, &browse, &list, &thumbs)
    });
    world.flush();
}

// ---------------------------------------------------------------------------------------------
// The Feature list

/// A Derived row's children (DV3.5): what the rebuild brought in, with names, each with how far
/// it is indented. Grouped in the source's own folders (its Parts list folders for the parts,
/// its Feature list folders for the sketches, planes and mate connectors), each a row of its
/// own that opens and closes (`closed`: the folders closed here), as in the source (#453). A
/// derived board lists each copy's board, then a row that switches it between its 3D model and
/// its layout (`view`), then "Components (n)", open (`components_open`) with the components
/// under it.
pub fn children(
    cache: &crate::parts::PartCache,
    d: &DerivedFeature,
    feature: FeatureId,
    view: Option<BoardView>,
    components_open: bool,
    closed: &HashSet<(FeatureId, FeatureId)>,
) -> Vec<(DerivedChild, String, &'static str, u8)> {
    let Some(out) = cache.derived.get(&feature) else {
        return Vec::new();
    };
    let mut v = Vec::new();
    let name = |p: &PartId| {
        cache
            .parts
            .iter()
            .find(|x| x.id == *p)
            .map(|part| cadrs_core::parts::display_name(part, &cache.props).to_string())
    };
    if let Some(view) = view {
        for b in &out.boards {
            if let Some(n) = name(&b.part) {
                v.push((DerivedChild::Part(b.part), n, "pcb-studio", 0));
            }
        }
        v.push((
            DerivedChild::BoardView(feature),
            tr("view-derived-board-view"),
            if view == BoardView::Layout {
                "pcb-studio"
            } else {
                "board-3d"
            },
            0,
        ));
        if !out.footprints.is_empty() {
            // (Short: the row has its eye and chevron too.)
            v.push((
                DerivedChild::Components(feature),
                tr_with(
                    "view-derived-components-count",
                    &[("count", &out.footprints.len().to_string())],
                ),
                "chip",
                0,
            ));
            if components_open {
                for (p, _) in &out.footprints {
                    if let Some(n) = name(p) {
                        v.push((DerivedChild::Component(*p), n, "chip", 1));
                    }
                }
            }
        }
        return v;
    }
    // Each copy's id of a source part or feature.
    let copies = d.locations.len().max(1);
    let part_ids =
        |sp: PartId| -> Vec<PartId> { (0..copies).map(|k| d.part_of(feature, sp, k)).collect() };
    let entity_ids = |sf: FeatureId| -> Vec<FeatureId> {
        (0..copies)
            .map(|k| derived::derived_entity(feature, sf, k))
            .collect()
    };
    // A folder's row, then (open) its members; nothing for a folder none of whose members
    // came in.
    let folder = |v: &mut Vec<_>, id: FeatureId, label: &str, members: Vec<_>| {
        if members.is_empty() {
            return;
        }
        let open = !closed.contains(&(feature, id));
        v.push((
            DerivedChild::Folder(feature, id),
            label.to_string(),
            "folder",
            0,
        ));
        if open {
            v.extend(members);
        }
    };
    // Parts, in the source's Parts list folders, then the rest.
    let mut placed: HashSet<PartId> = HashSet::new();
    for pf in &d.part_folders {
        let ids: Vec<PartId> = pf.parts.iter().flat_map(|p| part_ids(*p)).collect();
        let members: Vec<_> = out
            .parts
            .iter()
            .filter(|p| ids.contains(p))
            .filter_map(|p| {
                placed.insert(*p);
                name(p).map(|n| (DerivedChild::Part(*p), n, "part", 1))
            })
            .collect();
        folder(&mut v, pf.id, &pf.name, members);
    }
    for p in out.parts.iter().filter(|p| !placed.contains(p)) {
        if let Some(n) = name(p) {
            v.push((DerivedChild::Part(*p), n, "part", 0));
        }
    }
    // Sketches, planes and mate connectors, in the source's Feature list folders, then the rest.
    let entities: Vec<(DerivedChild, &String, &'static str)> = out
        .sketches
        .iter()
        .map(|(id, n)| (DerivedChild::Sketch(*id), n, "sketch"))
        .chain(
            out.planes
                .iter()
                .map(|(id, n)| (DerivedChild::Plane(*id), n, "plane")),
        )
        .chain(
            out.connectors
                .iter()
                .map(|(id, n)| (DerivedChild::Connector(*id), n, "mate-connector")),
        )
        .chain(
            out.curves
                .iter()
                .map(|(id, n)| (DerivedChild::Curve(*id), n, "publish-geometry")),
        )
        .collect();
    let id_of = |c: &DerivedChild| match c {
        DerivedChild::Sketch(s) | DerivedChild::Plane(s) | DerivedChild::Connector(s) => Some(*s),
        _ => None,
    };
    let mut placed: HashSet<FeatureId> = HashSet::new();
    for ff in &d.folders {
        let ids: Vec<FeatureId> = ff.features.iter().flat_map(|f| entity_ids(*f)).collect();
        let members: Vec<_> = entities
            .iter()
            .filter(|(c, ..)| id_of(c).is_some_and(|s| ids.contains(&s)))
            .map(|(c, n, i)| {
                placed.extend(id_of(c));
                (*c, (*n).clone(), *i, 1)
            })
            .collect();
        folder(&mut v, ff.id, &ff.name, members);
    }
    for (c, n, i) in &entities {
        if !id_of(c).is_some_and(|s| placed.contains(&s)) {
            v.push((*c, (*n).clone(), *i, 0));
        }
    }
    v
}

/// What a closed Derived row brought in, by kind: its icon and how many, and the whole in words
/// ("12 parts · 13 sketches · 1 plane") for its tooltip, so it shows without opening the row
/// (#453). Nothing when nothing came in.
pub fn summary(
    cache: &crate::parts::PartCache,
    feature: FeatureId,
) -> (Vec<(&'static str, usize)>, String) {
    let Some(out) = cache.derived.get(&feature) else {
        return (Vec::new(), String::new());
    };
    let kinds: Vec<(&'static str, &'static str, usize)> = [
        ("part", "view-derived-summary-parts", out.parts.len()),
        (
            "sketch",
            "view-derived-summary-sketches",
            out.sketches.len(),
        ),
        ("plane", "view-derived-summary-planes", out.planes.len()),
        (
            "mate-connector",
            "view-derived-summary-connectors",
            out.connectors.len(),
        ),
    ]
    .into_iter()
    .filter(|(.., n)| *n > 0)
    .collect();
    let words = kinds
        .iter()
        .map(|(_, key, n)| {
            let form = if *n == 1 { "one" } else { "many" };
            tr_with(&format!("{key}-{form}"), &[("count", &n.to_string())])
        })
        .collect::<Vec<_>>()
        .join(" · ");
    (kinds.into_iter().map(|(i, _, n)| (i, n)).collect(), words)
}

/// The source folders closed under Derived rows in the Feature list: (feature, folder). They
/// start open.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct DerivedFoldersClosed(pub HashSet<(FeatureId, FeatureId)>);

/// A source folder's chevron under a Derived row.
fn on_folder_disclosure(
    ev: On<cadrs_ui::TreeToggle>,
    q: Query<&DerivedChild>,
    mut commands: Commands,
) {
    if let Ok(DerivedChild::Folder(f, id)) = q.get(ev.entity).copied() {
        commands.queue(move |world: &mut World| {
            let mut c = world.resource_mut::<DerivedFoldersClosed>();
            if !c.0.remove(&(f, id)) {
                c.0.insert((f, id));
            }
        });
    }
}

/// A child row of a Derived feature in the Feature list.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DerivedChild {
    Part(PartId),
    Sketch(FeatureId),
    Plane(FeatureId),
    Connector(FeatureId),
    /// A package's curve (issue #456).
    Curve(FeatureId),
    /// A derived board's view switch (3D model / layout).
    BoardView(FeatureId),
    /// A derived board's "Components (n)" group.
    Components(FeatureId),
    /// A derived board's component (under its group).
    Component(PartId),
    /// A folder of the source's (the Derived feature, the folder), its members under it.
    Folder(FeatureId, FeatureId),
}

/// Derived boards whose "Components (n)" group is open in the Feature list.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct ComponentsOpen(pub HashSet<FeatureId>);

/// The "Components (n)" group's chevron.
fn on_components_disclosure(
    ev: On<cadrs_ui::TreeToggle>,
    q: Query<&DerivedChild>,
    mut commands: Commands,
) {
    if let Ok(DerivedChild::Components(f)) = q.get(ev.entity).copied() {
        commands.queue(move |world: &mut World| {
            let mut o = world.resource_mut::<ComponentsOpen>();
            if !o.0.remove(&f) {
                o.0.insert(f);
            }
        });
    }
}

/// A Derived row's chevron: opens or closes its children.
pub fn toggle_open(world: &mut World, feature: FeatureId) {
    let mut o = world.resource_mut::<DerivedOpen>();
    if !o.0.remove(&feature) {
        o.0.insert(feature);
    }
}

/// A derived board's 3D | Layout segments in the Feature list.
pub fn on_board_view_segment(
    e: On<cadrs_ui::SegmentedSelect>,
    q: Query<&DerivedChild>,
    mut commands: Commands,
) {
    let Ok(DerivedChild::BoardView(f)) = q.get(e.entity).copied() else {
        return;
    };
    let view = if e.index == 1 {
        BoardView::Layout
    } else {
        BoardView::ThreeD
    };
    commands.queue(move |w: &mut World| {
        let now = derived_board_ref(w, f).map(|b| b.options.view);
        if now.is_some_and(|v| v != view) {
            crate::eda_area::set_view(w, f, view);
        }
    });
}

/// The eye of a derived part (hide or show it) or sketch (its visibility).
pub fn toggle_child(world: &mut World, child: DerivedChild) {
    let Some(element) = world
        .resource::<ActiveDocument>()
        .active_element()
        .map(|e| e.id)
    else {
        return;
    };
    match child {
        DerivedChild::Part(p) | DerivedChild::Component(p) => {
            let hidden = world
                .resource::<ActiveDocument>()
                .active_element()
                .and_then(|e| e.part_prop(p))
                .is_some_and(|x| x.hidden);
            let _ = world.resource_mut::<ActiveDocument>().execute(
                &cadrs_core::commands::SetPartsHidden {
                    element,
                    parts: vec![p],
                    hidden: !hidden,
                },
            );
        }
        DerivedChild::BoardView(f) => {
            let layout = derived_in_active(world, f)
                .and_then(|d| d.board)
                .is_some_and(|b| b.options.view == BoardView::Layout);
            crate::eda_area::set_view(
                world,
                f,
                if layout {
                    BoardView::ThreeD
                } else {
                    BoardView::Layout
                },
            );
        }
        DerivedChild::Components(f) => {
            // Hide them all, or show them all when they're all hidden.
            let parts: Vec<PartId> = world
                .resource::<crate::parts::PartCache>()
                .derived
                .get(&f)
                .map(|o| o.footprints.iter().map(|(p, _)| *p).collect())
                .unwrap_or_default();
            let el = world.resource::<ActiveDocument>().active_element();
            let all_hidden = !parts.is_empty()
                && parts
                    .iter()
                    .all(|p| el.and_then(|e| e.part_prop(*p)).is_some_and(|x| x.hidden));
            let _ = world.resource_mut::<ActiveDocument>().execute(
                &cadrs_core::commands::SetPartsHidden {
                    element,
                    parts,
                    hidden: !all_hidden,
                },
            );
        }
        DerivedChild::Plane(s) | DerivedChild::Curve(s) => {
            let shown = world
                .resource::<ActiveDocument>()
                .active_element()
                .is_none_or(|e| e.sketch_visibility(s) != Some(false));
            let _ = world.resource_mut::<ActiveDocument>().execute(
                &cadrs_core::commands::SetSketchVisibility {
                    element,
                    sketch: s,
                    visible: Some(!shown),
                },
            );
        }
        DerivedChild::Sketch(s) => {
            let shown = !world
                .resource::<crate::parts::PartCache>()
                .hidden_sketches
                .contains(&s);
            let _ = world.resource_mut::<ActiveDocument>().execute(
                &cadrs_core::commands::SetSketchVisibility {
                    element,
                    sketch: s,
                    visible: Some(!shown),
                },
            );
        }
        _ => {}
    }
}

fn on_child_eye(ev: On<cadrs_ui::TreeRowToggled>, q: Query<&DerivedChild>, mut commands: Commands) {
    if let Ok(c) = q.get(ev.entity).copied() {
        commands.queue(move |world: &mut World| toggle_child(world, c));
    }
}

/// The site of the Derived feature `feature` in the active tab (for the reference menus).
pub fn site(world: &World, feature: FeatureId) -> Option<cadrs_core::link_update::RefSite> {
    let el = world.resource::<ActiveDocument>().active_element()?.id;
    Some(cadrs_core::link_update::RefSite::Derived {
        element: el,
        feature,
    })
}

/// The Derived feature `feature` of the active tab, if it is one.
pub fn derived_in_active(world: &World, feature: FeatureId) -> Option<DerivedFeature> {
    derived_ref(world, feature).cloned()
}

/// [`derived_in_active`] by reference (no copy of a board's layout, for per-frame systems).
pub fn derived_ref(world: &World, feature: FeatureId) -> Option<&DerivedFeature> {
    let doc = world.resource::<ActiveDocument>();
    let el = doc.active_element()?;
    // (An assembly's board instance: its board as its PCB Studio derives it.)
    cadrs_core::derived::derived_of(&doc.doc, el.id, feature)
        .or_else(|| crate::eda_area::instance_board(doc, feature).map(|(_, _, d)| d))
}

/// The derived board of the Derived feature `feature` in the shown Part Studio.
pub fn derived_board_ref(
    world: &World,
    feature: FeatureId,
) -> Option<&cadrs_core::derived::DerivedBoard> {
    derived_ref(world, feature)?.board.as_deref()
}

// ---------------------------------------------------------------------------------------------
// Scenario set-ups

/// Document "Block derived", its Part Studios.
pub const HOST_DOC: cadrs_core::DocumentId =
    cadrs_core::DocumentId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0600);
pub const HOST: ElementId = ElementId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0601);
pub const PLATE: ElementId = ElementId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0602);
/// The host's mate connector at (0, 0, 100).
pub const LOC: FeatureId = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0603);
/// The source's extra sketch (a 20 × 10 rectangle at (0, −20)–(20, −10)) and its top-face-centre
/// mate connector (25, 15, 25), owned by the block.
pub const RECT: FeatureId = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0041);
pub const TOP: FeatureId = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0042);
/// The source's "Plane 1", 40 above Top.
pub const PLANE1: FeatureId = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0044);
/// The Derived feature the set-ups make.
pub const DERIVED: FeatureId = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0604);

fn connector_at(offset: [f64; 3], owner: Option<PartId>) -> FeatureKind {
    FeatureKind::MateConnector(cadrs_core::mate::MateConnectorFeature {
        origin: Some(ConnectorOrigin::Origin),
        offset,
        offset_expr: offset.map(|x| format!("{x} mm")),
        owner_on: owner.is_some(),
        owner,
        ..Default::default()
    })
}

fn rect_op(x0: f64, y0: f64, x1: f64, y1: f64) -> cadrs_sketch::SketchOp {
    use cadrs_sketch::Vec2;
    cadrs_sketch::SketchOp::AddPolyline {
        points: vec![
            Vec2::new(x0, y0),
            Vec2::new(x1, y0),
            Vec2::new(x1, y1),
            Vec2::new(x0, y1),
        ],
        closed: true,
        construction: false,
        label: "Add rectangle",
    }
}

/// Document A for the Derived scenarios: the linked block with "Sketch 2", the top connector
/// and "Plane 1" (40 above Top); its part numbered BLK-001.
pub fn source_document() -> Result<cadrs_core::Document, cadrs_core::CommandError> {
    use cadrs_core::samples::linked_block as lb;
    let mut a = lb::document()?;
    let mut h = cadrs_core::History::default();
    h.execute(
        &mut a,
        &cadrs_core::commands::AddSketch {
            element: lb::STUDIO,
            feature: RECT,
            plane: Some(cadrs_sketch::PlaneRef::Top),
        },
    )?;
    h.execute(
        &mut a,
        &cadrs_core::commands::EditSketch {
            element: lb::STUDIO,
            feature: RECT,
            op: rect_op(0.0, -20.0, 20.0, -10.0),
        },
    )?;
    h.execute(
        &mut a,
        &cadrs_core::commands::AddFeature {
            element: lb::STUDIO,
            feature: TOP,
            base_name: "Mate connector".into(),
            kind: connector_at([25.0, 15.0, 25.0], Some(lb::PART)),
        },
    )?;
    // "Plane 1", 40 above Top (a Plane feature to derive, DV3.2).
    let plane = cadrs_core::plane::PlaneFeature {
        entities: vec![cadrs_core::plane::PlaneEntity::Plane(
            cadrs_sketch::PlaneRef::Top,
        )],
        offset: 40.0,
        offset_expr: "40 mm".into(),
        ..Default::default()
    };
    h.execute(
        &mut a,
        &cadrs_core::commands::AddFeature {
            element: lb::STUDIO,
            feature: PLANE1,
            base_name: "Plane".into(),
            kind: FeatureKind::Plane(plane),
        },
    )?;
    use cadrs_core::properties::{PropertyKey, PropertyOwner, PropertyValue, SetProperties};
    h.execute(
        &mut a,
        &SetProperties {
            owners: vec![PropertyOwner::Part {
                element: lb::STUDIO,
                part: lb::PART,
            }],
            values: vec![
                (
                    PropertyKey::PartNumber,
                    PropertyValue::Text("BLK-001".into()),
                ),
                (
                    PropertyKey::Description,
                    PropertyValue::Text("Block, 50 × 30 × 25".into()),
                ),
            ],
            label: "Properties".into(),
        },
    )?;
    Ok(a)
}

/// Document B: "Block derived" with "Part Studio 1" (its "Mate connector 1" at (0, 0, 100)) and
/// "Plate" (a 100 × 60 × 10 plate).
pub fn host_document() -> Result<cadrs_core::Document, cadrs_core::CommandError> {
    let mut b = cadrs_core::Document::empty("Block derived");
    b.id = HOST_DOC;
    let mut ps = cadrs_core::Element::part_studio("Part Studio 1");
    ps.id = HOST;
    b.elements.push(ps);
    let mut plate = cadrs_core::Element::part_studio("Plate");
    plate.id = PLATE;
    b.elements.push(plate);
    let mut h = cadrs_core::History::default();
    h.execute(
        &mut b,
        &cadrs_core::commands::AddFeature {
            element: HOST,
            feature: LOC,
            base_name: "Mate connector".into(),
            kind: connector_at([0.0, 0.0, 100.0], None),
        },
    )?;
    let s = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0611);
    let e = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0612);
    h.execute(
        &mut b,
        &cadrs_core::commands::AddSketch {
            element: PLATE,
            feature: s,
            plane: Some(cadrs_sketch::PlaneRef::Top),
        },
    )?;
    h.execute(
        &mut b,
        &cadrs_core::commands::EditSketch {
            element: PLATE,
            feature: s,
            op: rect_op(-50.0, -30.0, 50.0, 30.0),
        },
    )?;
    let g = b
        .element(PLATE)
        .and_then(|x| x.feature(s))
        .and_then(|f| f.sketch())
        .map(|k| k.geometry.clone())
        .ok_or_else(|| cadrs_core::CommandError::Invalid("plate sketch".into()))?;
    let regions = cadrs_core::samples::region_refs(s, &g, &[cadrs_sketch::Vec2::new(0.0, 0.0)]);
    h.execute(
        &mut b,
        &cadrs_core::commands::AddExtrude {
            element: PLATE,
            feature: e,
            extrude: Default::default(),
        },
    )?;
    h.execute(
        &mut b,
        &cadrs_core::commands::SetExtrude {
            element: PLATE,
            feature: e,
            extrude: cadrs_core::samples::extrude_of(regions, 10.0),
            label: "Extrude".into(),
        },
    )?;
    Ok(b)
}

/// P3G.4 scenario set-ups (`Custom("derived …")`):
/// - `setup`: A "Block source" (V1, in the folder "Linked parts") and B "Block derived" open on
///   Part Studio 1;
/// - `dv1`: Derived 1 in Part Studio 1 from A@V1 at the origin and at Mate connector 1 (ex-dv1);
/// - `edit`: A's depth 25 → 40 and its V2;
/// - `hole`: a Ø10 hole through the derived block at (0, 0) (a sketch circle cut up through it);
/// - `extrude-sketch`: the derived "Sketch 2" extruded 5;
/// - `plate-derives-host`: "Plate" derives Part Studio 1 at the workspace (for the cycle).
pub fn script(world: &mut World, arg: &str) {
    use cadrs_core::history_log::{HistoryLog, Origin};
    use cadrs_core::samples::linked_block as lb;
    let store = world.resource::<crate::DocumentStore>().0.clone();
    let now = world.resource::<crate::AppClock>().now();
    let user = world.resource::<crate::UserProfile>().id.clone();
    match arg.trim() {
        "setup" => {
            let Ok(a) = source_document() else { return };
            let (lib, _) = store.list();
            let folder = cadrs_core::FolderId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0f01);
            if lib.folders.iter().all(|f| f.id != folder) {
                let mut after = lib.clone();
                after.folders.push(cadrs_core::FolderEntry {
                    id: folder,
                    name: "Linked parts".into(),
                    created: now - 7_200,
                    owned_by: user.clone(),
                    parent: None,
                    trashed: None,
                });
                if let Err(e) = store.sync(&lib, &after) {
                    warn!("derived setup: {e}");
                }
            }
            let mut meta = cadrs_core::DocumentMeta::new(&user, now - 7_200);
            meta.folder = Some(folder);
            meta.last_opened = Some(now - 3_600);
            if let Err(e) = store.create(&a, &meta) {
                warn!("derived setup: {e}");
                return;
            }
            let mut log = HistoryLog::start(&a, now - 7_200, &user);
            log.create_version("V1", "The block, 50 × 30 × 25", now - 7_000, &user);
            if let Err(e) = log.save(&store) {
                warn!("derived setup: {e}");
            }
            let Ok(b) = host_document() else { return };
            let meta = cadrs_core::DocumentMeta::new(&user, now - 600);
            if let Err(e) = store.create(&b, &meta) {
                warn!("derived setup: {e}");
            }
            let mut doc = crate::ActiveDocument::stored(b, meta);
            doc.set_active(HOST);
            world.insert_resource(doc);
        }
        "dv1" => {
            let Ok(Some(log)) = HistoryLog::load(&store, lb::DOCUMENT) else {
                return;
            };
            let Some(v1) = log.versions().first().map(|v| v.id()) else {
                return;
            };
            let doc = world.resource::<ActiveDocument>().doc.clone();
            let d = DerivedFeature {
                locations: vec![
                    ConnectorRef::Implicit(ConnectorOrigin::Origin),
                    ConnectorRef::Feature(LOC),
                ],
                ..DerivedFeature::default()
            };
            let got = {
                let mut res = linked::resolver(world);
                cadrs_core::derived::resolve(
                    &mut res.0,
                    &doc,
                    None,
                    d,
                    SourceRef::version(Some(lb::DOCUMENT), lb::STUDIO, v1),
                )
            };
            match got {
                Ok(g) => {
                    if let Err(e) = world.resource_mut::<ActiveDocument>().execute(&AddDerived {
                        element: HOST,
                        feature: DERIVED,
                        derived: g.derived,
                        links: g.links,
                    }) {
                        warn!("derived dv1: {e}");
                    }
                }
                Err(e) => warn!("derived dv1: {e}"),
            }
        }
        "edit" => {
            world
                .resource_mut::<crate::linked::LinkStatus>()
                .invalidate();
            let Ok(file) = store.load(lb::DOCUMENT) else {
                return;
            };
            let mut a = file.document;
            let mut h = cadrs_core::History::default();
            if let Err(e) = lb::set_height(
                &mut cadrs_core::samples::gear_cover::DocHistory(&mut a, &mut h),
                lb::STUDIO,
                lb::EDITED_HEIGHT,
            ) {
                warn!("derived edit: {e}");
                return;
            }
            let mut meta = file.meta;
            meta.modified = now;
            let _ = store.save(&a, &meta);
            if let Ok(Some(mut log)) = HistoryLog::load(&store, lb::DOCUMENT) {
                log.record(
                    &a,
                    Origin::Command("Edit Extrude 1".into()),
                    now - 60,
                    &user,
                );
                log.create_version("", "Depth 40", now - 30, &user);
                let _ = log.save(&store);
            }
        }
        "hole" => {
            let s = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0621);
            let e = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0622);
            let mut doc = world.resource_mut::<ActiveDocument>();
            let _ = doc.execute(&cadrs_core::commands::AddSketch {
                element: HOST,
                feature: s,
                plane: Some(cadrs_sketch::PlaneRef::Top),
            });
            let _ = doc.execute(&cadrs_core::commands::EditSketch {
                element: HOST,
                feature: s,
                op: cadrs_sketch::SketchOp::AddCircle {
                    center: cadrs_sketch::Vec2::new(0.0, 0.0),
                    radius: 5.0,
                    construction: false,
                },
            });
            let Some(g) = doc
                .doc
                .element(HOST)
                .and_then(|x| x.feature(s))
                .and_then(|f| f.sketch())
                .map(|k| k.geometry.clone())
            else {
                return;
            };
            let regions =
                cadrs_core::samples::region_refs(s, &g, &[cadrs_sketch::Vec2::new(0.0, 0.0)]);
            let _ = doc.execute(&cadrs_core::commands::AddExtrude {
                element: HOST,
                feature: e,
                extrude: Default::default(),
            });
            let x = cadrs_core::document::ExtrudeFeature {
                op: cadrs_core::document::BooleanOp::Remove,
                ..cadrs_core::samples::extrude_of(regions, 150.0)
            };
            let _ = doc.execute(&cadrs_core::commands::SetExtrude {
                element: HOST,
                feature: e,
                extrude: x,
                label: "Extrude".into(),
            });
        }
        "extrude-sketch" => {
            let Some(sk) = world
                .resource::<crate::parts::PartCache>()
                .derived_sketches
                .iter()
                .find(|f| f.name.starts_with("Sketch 2"))
                .cloned()
            else {
                warn!("derived extrude-sketch: no derived Sketch 2");
                return;
            };
            let Some(geo) = sk.sketch() else { return };
            let seed = geo
                .geometry
                .points
                .iter()
                .map(|(_, p)| p.pos)
                .fold(cadrs_sketch::Vec2::new(0.0, 0.0), |a, p| {
                    cadrs_sketch::Vec2::new(a.x + p.x / 4.0, a.y + p.y / 4.0)
                });
            let regions = cadrs_core::samples::region_refs(sk.id, &geo.geometry, &[seed]);
            let e = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0631);
            let mut doc = world.resource_mut::<ActiveDocument>();
            let _ = doc.execute(&cadrs_core::commands::AddExtrude {
                element: HOST,
                feature: e,
                extrude: Default::default(),
            });
            let _ = doc.execute(&cadrs_core::commands::SetExtrude {
                element: HOST,
                feature: e,
                extrude: cadrs_core::samples::extrude_of(regions, 5.0),
                label: "Extrude".into(),
            });
            // P3G.5 (a P3G.4 minor): a material, so its mass panel is filled.
            let _ = doc.execute(&cadrs_core::commands::SetPartMaterial {
                element: HOST,
                parts: vec![cadrs_core::PartId::new(e, 0)],
                material: cadrs_core::material::library("Aluminum - 6061"),
            });
        }
        "plate-derives-host" => {
            let doc = world.resource::<ActiveDocument>().doc.clone();
            let got = {
                let mut res = linked::resolver(world);
                cadrs_core::derived::resolve(
                    &mut res.0,
                    &doc,
                    None,
                    DerivedFeature::default(),
                    SourceRef {
                        document: None,
                        at: RefAt::Workspace,
                        element: HOST,
                        pinned: false,
                    },
                )
            };
            match got {
                Ok(g) => {
                    let f = FeatureId::from_u128(0x3a61_0000_0000_0000_0000_0000_0000_0641);
                    if let Err(e) = world.resource_mut::<ActiveDocument>().execute(&AddDerived {
                        element: PLATE,
                        feature: f,
                        derived: g.derived,
                        links: g.links,
                    }) {
                        warn!("derived plate-derives-host: {e}");
                    }
                }
                Err(e) => warn!("derived plate-derives-host: {e}"),
            }
        }
        other => warn!("derived: unknown set-up {other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::derived::{DerivedOutput, derived_entity};
    use cadrs_core::document::FeatureFolder;

    const DERIVED: FeatureId = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0010);
    const FOLDER: FeatureId = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0011);
    const S1: FeatureId = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0012);
    const S2: FeatureId = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0013);
    const P1: FeatureId = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0014);

    /// The source's "Holes" folder holds Sketch 1; Sketch 2 and Plane 1 are outside folders.
    fn setup() -> (crate::parts::PartCache, DerivedFeature) {
        let d = DerivedFeature {
            folders: vec![FeatureFolder {
                id: FOLDER,
                name: "Holes".into(),
                features: vec![S1],
                open: false,
            }],
            ..DerivedFeature::default()
        };
        let mut cache = crate::parts::PartCache::default();
        cache.derived.insert(
            DERIVED,
            DerivedOutput {
                sketches: vec![
                    (derived_entity(DERIVED, S1, 0), "Sketch 1".into()),
                    (derived_entity(DERIVED, S2, 0), "Sketch 2".into()),
                ],
                planes: vec![(derived_entity(DERIVED, P1, 0), "Plane 1".into())],
                ..DerivedOutput::default()
            },
        );
        (cache, d)
    }

    /// A Derived row's children are grouped in the source's folders, each folder a row that
    /// opens and closes, its members indented under it (#453).
    #[test]
    fn children_keep_the_sources_folders() {
        let (cache, d) = setup();
        let rows = |closed: &HashSet<(FeatureId, FeatureId)>| -> Vec<(String, u8)> {
            children(&cache, &d, DERIVED, None, false, closed)
                .into_iter()
                .map(|(_, n, _, depth)| (n, depth))
                .collect()
        };
        let open = rows(&HashSet::new());
        assert_eq!(
            open,
            vec![
                ("Holes".to_string(), 0),
                ("Sketch 1".to_string(), 1),
                ("Sketch 2".to_string(), 0),
                ("Plane 1".to_string(), 0),
            ]
        );
        let closed = rows(&HashSet::from([(DERIVED, FOLDER)]));
        assert_eq!(
            closed,
            vec![
                ("Holes".to_string(), 0),
                ("Sketch 2".to_string(), 0),
                ("Plane 1".to_string(), 0),
            ]
        );
    }

    /// A closed Derived row says what it brought in.
    #[test]
    fn a_closed_row_counts_what_came_in() {
        let (cache, _) = setup();
        assert_eq!(
            summary(&cache, DERIVED),
            (
                vec![("sketch", 2), ("plane", 1)],
                "2 sketches · 1 plane".to_string()
            )
        );
        assert_eq!(summary(&cache, FOLDER), (Vec::new(), String::new()));
    }
}
