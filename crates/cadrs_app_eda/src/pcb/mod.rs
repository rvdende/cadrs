//! The PCB Studio tab (stage 3H, P3H.3–P3H.4; PCB1–PCB4, PCB11, X1, X6, X10), laid out like the
//! course's `v3-interface-poster.png` and `v8-component-properties-poster.png`:
//!
//! - **Toolbar** (top left, icon buttons with tooltips): Import ECAD files (`file-import`), Export this
//!   board to IDF (`file-export`) │ Sync a Part Studio or assembly with PCB Studio
//!   (`sync-document`), Create an assembly from this ECAD data (`create-assembly`) │ the
//!   **Search** field with its magnifier and ✕ (PCB3.3: Enter or the magnifier searches
//!   designators, packages, part numbers and board names; the matches light up in the view and
//!   the BOM, "n of m" with up/down steps that frame the current match, ✕ clears), the settings
//!   gear and ?. Export and Create assembly are greyed while the studio has no board; Export and
//!   Sync open their dialogs ([`transfer`], P3H.5), Create assembly opens its dialog
//!   ([`create_assembly`], P3H.6).
//! - **Left panel**: **Boards** (every board; the shown one bold and blue with a blue bar; click
//!   to show another, right-click → Delete this board) and **Components** (one node per board;
//!   clicking it shows that board and lists its packages; clicking a package opens the
//!   **component view**, PCB4.5).
//! - **Viewport** ([`view`]): the shown board in 3D with the view ball and camera, each
//!   component as its library representation; or, in the component view, one package on a grid
//!   floor. Clicking a component selects it (PCB4.6). An empty studio shows a centred hint.
//! - **Right edge**: two toggles, Component properties and Bill of materials, dock their panes
//!   beside the view ([`panes`]).
//! - **Dialogs** ([`dialogs`]): Import ECAD files, PCB Studio settings, Select custom part, help.
//!
//! Every edit goes through `cadrs_core::pcb`'s commands (undo/redo). Which board is shown, the
//! view mode, the selection and the search are view state ([`PcbUi`]); the workspace settings
//! and the component library are kept in step by [`sync`].

pub mod create_assembly;
pub mod dialogs;
#[cfg(feature = "kicad")]
pub mod kicad;
pub mod manipulator;
pub mod naming;
pub mod panes;
pub mod sync;
pub mod transfer;
pub mod view;

use std::collections::{HashMap, HashSet};

use bevy::prelude::*;
use bevy::text::{EditableText, FontWeight};
use bevy::ui_widgets::{Activate, observe};
use cadrs_app::GizmoGroups;
use cadrs_core::ElementId;
use cadrs_core::pcb::search::{Hit, SearchState};
use cadrs_core::pcb::{BoardId, DeleteBoard, ItemId, PartTransform, PcbStudio};
use cadrs_ui::i18n::{Translated, tr, tr_with};
use cadrs_ui::input::TextInputField;
use cadrs_ui::menu::{ContextMenuAnchor, LastPointerButton};
use cadrs_ui::prelude::*;
use cadrs_ui::{DoubleClickable, ScriptCommand, TextSubmit, TreeToggle};

use cadrs_app::viewport::{
    ActiveKind, PickRequest, ViewportArea, ViewportDrag, ViewportRect, ViewportView,
};
use cadrs_app::{ActiveDocument, AppState};

/// The left panel's width in a PCB Studio (px): about a fifth of the window, as in the course.
pub const PANEL_W: f32 = 250.0;

pub struct PcbPlugin;

impl Plugin for PcbPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<view::PcbMeshCache>()
            .init_resource::<view::CustomPartCache>()
            .init_resource::<view::PcbScene>()
            .init_resource::<view::ShadeState>()
            .init_resource::<PcbUi>()
            .init_resource::<ComponentsOpen>()
            .init_resource::<PartClipboard>()
            .init_resource::<dialogs::PcbDialogs>()
            .init_resource::<sync::PcbLibrarySync>()
            .gizmo_group::<view::PcbEdgeGizmos>()
            .gizmo_group::<view::PcbGridGizmos>()
            .add_systems(Startup, view::configure_gizmos)
            // The body entities go with the document; so does what the scene says it shows.
            .add_systems(
                OnExit(AppState::Document),
                |mut s: ResMut<view::PcbScene>,
                 mut ui: ResMut<PcbUi>,
                 mut sync: ResMut<sync::PcbLibrarySync>| {
                    *s = view::PcbScene::default();
                    *ui = PcbUi::default();
                    sync.0.reset();
                },
            )
            .add_systems(
                Update,
                (
                    sync::sync_library,
                    follow_shown_board,
                    on_viewport_pick,
                    view::sync_pcb_view,
                    view::fit_on_switch,
                    view::orbit_about_selection,
                    view::shade_pcb,
                    view::draw_pcb_edges,
                    spawn_chrome,
                    sync_chrome,
                    sync_toolbar,
                    sync_search_counter,
                    search_arrow_keys,
                    view::refit_on_pane,
                    rebuild_tree,
                    panes::sync_panes,
                    run_script_commands,
                    dialogs::on_files_picked,
                    dialogs::on_folder_picked,
                )
                    .chain()
                    .run_if(in_state(AppState::Document)),
            )
            .add_observer(on_tree_activate)
            .add_observer(on_tree_toggle)
            .add_observer(on_board_menu)
            .add_observer(on_board_menu_action)
            .add_observer(on_component_menu)
            .add_observer(on_component_menu_action)
            .add_observer(on_components_header_menu)
            .add_observer(on_search_submit)
            .add_observer(dialogs::on_path_browse);
        panes::register(app);
        naming::register(app);
        manipulator::register(app);
        dialogs::register(app);
        transfer::register(app);
        create_assembly::register(app);
    }
}

/// A name-safe form of a label: `Vision PCB` → `vision-pcb`.
pub fn slug(s: &str) -> String {
    let s: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '-' && out.ends_with('-') {
            continue;
        }
        out.push(c);
    }
    out.trim_matches('-').to_string()
}

// ---------------------------------------------------------------------------------------------
// View state

/// What the viewport shows (PCB4.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PcbView {
    /// The shown board with all its components.
    #[default]
    Board,
    /// One package alone on a grid floor.
    Component {
        element: ElementId,
        board: BoardId,
        package: String,
    },
}

/// The pane docked at the viewport's right (PCB3.8).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PcbPane {
    #[default]
    None,
    Component,
    Bom,
}

/// The Component pane's translate and rotate for a custom part, not yet accepted with ✓.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomEdit {
    pub element: ElementId,
    pub package: String,
    pub transform: PartTransform,
}

/// The PCB Studio's view state (not saved with the document, not undone).
#[derive(Resource, Default, Debug, Clone)]
pub struct PcbUi {
    pub pane: PcbPane,
    pub view: PcbView,
    /// Per tab, the board a click showed and the studio's `active` board at that moment: a later
    /// import or delete (which changes `active`) takes over again.
    pub shown: HashMap<ElementId, (BoardId, Option<BoardId>)>,
    /// The selected components of the shown board (PCB4.6, PCB3.9).
    pub selected: Vec<ItemId>,
    /// The tab and board the selection, the BOM and the search belong to.
    pub context: Option<(ElementId, BoardId)>,
    /// The components of the BOM row under the pointer.
    pub bom_hover: Vec<ItemId>,
    /// The search (PCB3.3) and the tab it ran in.
    pub search: SearchState,
    pub search_in: Option<ElementId>,
    /// BOM rows shown one component per line: (package, part number).
    pub bom_expanded: HashSet<(String, String)>,
    /// The custom part being moved in the Component pane.
    pub edit: Option<CustomEdit>,
}

impl PcbUi {
    /// The components lit half-way: the BOM row under the pointer.
    pub fn hovered_items(&self) -> Vec<ItemId> {
        self.bom_hover.clone()
    }

    /// The search matches on the shown board (lit in their own tint, P3H.4 judge).
    pub fn match_items(&self) -> Vec<ItemId> {
        match self.context {
            Some((el, b)) if self.search_in == Some(el) => self
                .search
                .hits
                .iter()
                .filter(|h| h.board() == b)
                .filter_map(|h| h.item())
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The board shown in tab `el` (see [`PcbUi::shown`]).
    pub fn shown_board(&self, el: ElementId, s: &PcbStudio) -> Option<BoardId> {
        match self.shown.get(&el) {
            Some((b, at)) if s.active == *at && s.board(*b).is_some() => Some(*b),
            _ => s.active.filter(|b| s.board(*b).is_some()),
        }
    }
}

/// The active PCB Studio's tab and contents.
pub fn active_studio(doc: &ActiveDocument) -> Option<(ElementId, &PcbStudio)> {
    let el = doc.active_element()?;
    Some((el.id, el.pcb()?))
}

/// The shown board of the active PCB Studio: (tab, board, the board).
pub fn shown(world: &World) -> Option<(ElementId, BoardId, cadrs_core::pcb::PcbBoard)> {
    let doc = world.get_resource::<ActiveDocument>()?;
    let (el, s) = active_studio(doc)?;
    let b = world.resource::<PcbUi>().shown_board(el, s)?;
    Some((el, b, s.board(b)?.board.clone()))
}

/// Shows a board of tab `el` (a click under Boards or Components): view state, no undo step.
pub fn show_board(world: &mut World, el: ElementId, board: BoardId) {
    let at = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.doc.element(el))
        .and_then(|e| e.pcb())
        .map(|s| s.active);
    let Some(at) = at else { return };
    let mut ui = world.resource_mut::<PcbUi>();
    ui.shown.insert(el, (board, at));
    ui.view = PcbView::Board;
}

/// Clears the selection, the hover and the Component pane's edit when another board (or tab)
/// is shown; drops a component view whose board went away.
fn follow_shown_board(doc: Option<Res<ActiveDocument>>, mut ui: ResMut<PcbUi>) {
    let ctx = doc.as_deref().and_then(|d| {
        let (el, s) = active_studio(d)?;
        Some((el, ui.shown_board(el, s)?))
    });
    if ui.context != ctx {
        ui.context = ctx;
        ui.selected.clear();
        ui.bom_hover.clear();
        ui.edit = None;
        if let PcbView::Component { element, board, .. } = &ui.view
            && Some((*element, *board)) != ctx
        {
            ui.view = PcbView::Board;
        }
    }
    // Components that went away (an undone import) leave the selection.
    if let (Some(d), Some((el, b))) = (doc.as_deref(), ctx)
        && doc.as_ref().is_some_and(|d| d.is_changed())
        && let Some(board) = d
            .doc
            .element(el)
            .and_then(|e| e.pcb())
            .and_then(|s| s.board(b))
        && ui
            .selected
            .iter()
            .any(|i| board.board.component(*i).is_none())
    {
        ui.selected.retain(|i| board.board.component(*i).is_some());
    }
}

/// A click in the viewport of a board view selects the component under the pointer (Ctrl or
/// Shift adds it), or clears the selection (PCB4.6).
#[allow(clippy::too_many_arguments)]
fn on_viewport_pick(
    mut picks: MessageReader<PickRequest>,
    kind: Res<ActiveKind>,
    drag: Res<ViewportDrag>,
    rect: Res<ViewportRect>,
    view: Res<ViewportView>,
    scene: Res<view::PcbScene>,
    keys: Res<ButtonInput<KeyCode>>,
    mut ui: ResMut<PcbUi>,
) {
    if picks.read().count() == 0 || *kind != ActiveKind::PcbStudio || scene.is_component_view() {
        return;
    }
    let hit = view::pick_component(&scene, &view.view, rect.offset(drag.pointer()));
    let add = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
    ]);
    match (hit, add) {
        (Some(i), true) => {
            if let Some(k) = ui.selected.iter().position(|x| *x == i) {
                ui.selected.remove(k);
            } else {
                ui.selected.push(i);
            }
        }
        (Some(i), false) => ui.selected = vec![i],
        (None, false) => ui.selected.clear(),
        (None, true) => {}
    }
}

// ---------------------------------------------------------------------------------------------
// Toolbar

/// A toolbar button that needs a board (greyed without one).
#[derive(Component)]
struct NeedsBoard;

/// The search counter and its steps (shown while a search is on).
#[derive(Component)]
struct SearchStep;

/// The toolbar of a PCB Studio tab (built by `cadrs_app::document` for the active tab).
pub fn toolbar(tb: &mut ChildSpawnerCommands, t: &Theme) {
    cadrs_app::document::feature_list_toggle(tb, t);
    // (`tip` is a catalog key.)
    let tool = |name: &'static str, icon: &'static str, tip: &'static str| {
        ToolButton::new(name, icon)
            .icon_size(20.0)
            .tooltip(tr(tip))
            .build(t)
    };
    tb.spawn((
        tool("pcb-import", "file-import", "pcb-import-title"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(dialogs::open_import_dialog);
        }),
    ));
    tb.spawn((
        tool("pcb-export", "file-export", "pcb-tool-export"),
        NeedsBoard,
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(transfer::open_export_dialog);
        }),
    ));
    tb.spawn(toolbar_separator(t));
    tb.spawn((
        tool("pcb-sync", "sync-document", "pcb-sync-title"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(transfer::open_sync_dialog);
        }),
    ));
    tb.spawn((
        tool(
            "pcb-create-assembly",
            "create-assembly",
            "pcb-tool-create-assembly",
        ),
        NeedsBoard,
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(create_assembly::open_create_dialog);
        }),
    ));
    tb.spawn(toolbar_separator(t));
    tb.spawn(
        TextInput::new("pcb-search")
            .placeholder(tr("pcb-search-placeholder"))
            .width(Val::Px(150.0))
            .height(26.0)
            .build(t),
    )
    .entry::<Node>()
    .and_modify(|mut n| {
        n.flex_shrink = 0.0;
        n.margin = UiRect::horizontal(Val::Px(4.0));
    });
    tb.spawn((
        tool("pcb-search-go", "search", "pcb-search-tip"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|w: &mut World| {
                let term = search_text(w);
                run_search(w, &term);
            });
        }),
    ));
    tb.spawn((
        tool("pcb-search-clear", "close", "pcb-search-clear"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(clear_search);
        }),
    ));
    tb.spawn((
        Name::new("pcb-search-count"),
        SearchStep,
        t.text("", t.font_sm, FontWeight::MEDIUM, t.muted_foreground),
        Node {
            margin: UiRect::horizontal(Val::Px(4.0)),
            display: Display::None,
            ..default()
        },
    ));
    for (name, icon, tip, up) in [
        ("pcb-search-prev", "chevron-up", "pcb-search-prev", true),
        ("pcb-search-next", "chevron-down", "pcb-search-next", false),
    ] {
        tb.spawn((
            ToolButton::new(name, icon)
                .icon_size(16.0)
                .tooltip(tr(tip))
                .build(t),
            SearchStep,
            observe(move |_: On<Activate>, mut commands: Commands| {
                commands.queue(move |w: &mut World| step_search(w, up));
            }),
        ))
        .entry::<Node>()
        .and_modify(|mut n| {
            n.display = Display::None;
            n.min_width = Val::Px(24.0);
        });
    }
    tb.spawn((
        tool("pcb-settings", "settings", "pcb-settings-title"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(dialogs::open_settings_dialog);
        }),
    ));
    tb.spawn((
        tool("pcb-help", "help", "pcb-help-title"),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(dialogs::open_help_dialog);
        }),
    ));
}

/// Greys Export and Create assembly while the studio has no board.
fn sync_toolbar(
    doc: Option<Res<ActiveDocument>>,
    q: Query<(Entity, Has<bevy::ui::InteractionDisabled>), With<NeedsBoard>>,
    mut commands: Commands,
) {
    let has_board = doc
        .as_deref()
        .and_then(active_studio)
        .is_some_and(|(_, s)| !s.boards.is_empty());
    for (e, disabled) in &q {
        if has_board && disabled {
            commands
                .entity(e)
                .try_remove::<bevy::ui::InteractionDisabled>();
        } else if !has_board && !disabled {
            commands.entity(e).try_insert(bevy::ui::InteractionDisabled);
        }
    }
}

/// The search field's text.
fn search_text(world: &mut World) -> String {
    let mut q = world.query_filtered::<(&Name, &EditableText), With<TextInputField>>();
    q.iter(world)
        .find(|(n, _)| n.as_str() == "pcb-search-field")
        .map(|(_, t)| t.value().to_string())
        .unwrap_or_default()
}

/// Enter in the search field searches.
fn on_search_submit(ev: On<TextSubmit>, q: Query<&Name>, mut commands: Commands) {
    if q.get(ev.entity)
        .is_ok_and(|n| n.as_str() == "pcb-search-field")
    {
        let term = ev.value.clone();
        commands.queue(move |w: &mut World| run_search(w, &term));
    }
}

/// Runs a search in the active PCB Studio and goes to its first match.
pub fn run_search(world: &mut World, term: &str) {
    let Some(doc) = world.get_resource::<ActiveDocument>() else {
        return;
    };
    let Some((el, s)) = active_studio(doc) else {
        return;
    };
    let active = world.resource::<PcbUi>().shown_board(el, s);
    let state = SearchState::run(s, active, term);
    {
        let mut ui = world.resource_mut::<PcbUi>();
        ui.search = state;
        ui.search_in = Some(el);
    }
    go_to_hit(world);
}

/// Up (previous) or down (next) through the matches.
pub fn step_search(world: &mut World, up: bool) {
    {
        let mut ui = world.resource_mut::<PcbUi>();
        if up {
            ui.search.step_up();
        } else {
            ui.search.step_down();
        }
    }
    go_to_hit(world);
}

/// Shows the current match: its board, the component selected and framed.
fn go_to_hit(world: &mut World) {
    let (hit, el) = {
        let ui = world.resource::<PcbUi>();
        (ui.search.current(), ui.search_in)
    };
    let (Some(hit), Some(el)) = (hit, el) else {
        return;
    };
    let shown = world
        .get_resource::<ActiveDocument>()
        .and_then(active_studio)
        .and_then(|(e, s)| world.resource::<PcbUi>().shown_board(e, s));
    if shown != Some(hit.board()) {
        show_board(world, el, hit.board());
        // The new board's meshes, so the match can be framed now.
        view::sync_pcb_view(world);
    }
    {
        let mut ui = world.resource_mut::<PcbUi>();
        ui.view = PcbView::Board;
        ui.context = Some((el, hit.board()));
        ui.selected = hit.item().into_iter().collect();
    }
    if let Hit::Component(_, i) = hit {
        view::sync_pcb_view(world);
        view::frame_item(world, i);
    }
}

/// ✕: clears the field, the matches and their highlight, and the selection the search made
/// (the current match), P3H.4 judge.
pub fn clear_search(world: &mut World) {
    dialogs::set_text(world, "pcb-search-field", "");
    let mut ui = world.resource_mut::<PcbUi>();
    let set: Vec<ItemId> = ui
        .search
        .current()
        .and_then(|h| h.item())
        .into_iter()
        .collect();
    if !set.is_empty() && ui.selected == set {
        ui.selected.clear();
    }
    ui.search = SearchState::default();
    ui.search_in = None;
}

/// Up and Down step through the matches while the search field has the focus (P3H.4 judge).
fn search_arrow_keys(
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<bevy::input_focus::InputFocus>,
    q: Query<&Name>,
    ui: Res<PcbUi>,
    mut commands: Commands,
) {
    let (up, down) = (
        keys.just_pressed(KeyCode::ArrowUp),
        keys.just_pressed(KeyCode::ArrowDown),
    );
    if !(up || down) || !ui.search.is_active() {
        return;
    }
    if focus
        .get()
        .and_then(|f| q.get(f).ok())
        .is_some_and(|n| n.as_str() == "pcb-search-field")
    {
        commands.queue(move |w: &mut World| step_search(w, up));
    }
}

/// Shows "n of m" and the steps while a search is on.
fn sync_search_counter(
    ui: Res<PcbUi>,
    doc: Option<Res<ActiveDocument>>,
    mut q: Query<(&mut Node, Option<&mut Text>), With<SearchStep>>,
) {
    let el = doc.as_deref().and_then(active_studio).map(|(e, _)| e);
    let on = ui.search.is_active() && ui.search_in.is_some() && ui.search_in == el;
    let text = ui.search.counter();
    for (mut n, t) in &mut q {
        let d = if on { Display::Flex } else { Display::None };
        if n.display != d {
            n.display = d;
        }
        if let Some(mut t) = t
            && t.0 != text
        {
            t.0 = text.clone();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Left panel: Boards and Components

/// The panel's tree (filled by [`rebuild_tree`]).
#[derive(Component)]
struct PcbTree;

/// A row under Boards.
#[derive(Component, Clone, Copy)]
struct BoardRow(ElementId, BoardId);

/// A board's node under Components.
#[derive(Component, Clone, Copy)]
struct ComponentsRow(ElementId, BoardId);

/// A package under a board's node under Components.
#[derive(Component, Clone)]
struct PackageRow(ElementId, BoardId, String);

/// A component made in the studio (+ under Components), listed first under Components.
#[derive(Component, Clone, Copy)]
struct NativeComponentRow(ElementId, cadrs_core::pcb::ComponentId);

/// The Components nodes that are expanded (view state, not saved).
#[derive(Resource, Default)]
struct ComponentsOpen(HashSet<(ElementId, BoardId)>);

/// The panel of a PCB Studio tab (built by `cadrs_app::document` for the active tab).
pub fn panel(p: &mut ChildSpawnerCommands, _t: &Theme) {
    p.spawn((
        Name::new("pcb-tree"),
        PcbTree,
        Node {
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            padding: UiRect::new(Val::Px(4.0), Val::Px(4.0), Val::Px(6.0), Val::Px(4.0)),
            overflow: Overflow::scroll_y(),
            ..default()
        },
    ));
}

/// A package row under Components: (package, part number, count placed).
type PackageInfo = (String, String, usize);

/// What the tree was built from.
#[derive(Clone, Debug, Default, PartialEq)]
struct TreeSnap {
    element: Option<ElementId>,
    boards: Vec<(BoardId, String, bool, Vec<PackageInfo>)>,
    /// Each board's outline link: (the sketch it follows, its Part Studio, why it doesn't now).
    links: Vec<Option<(String, String, Option<String>)>>,
    components: Vec<(cadrs_core::pcb::ComponentId, String)>,
    open: Vec<BoardId>,
    viewing: Option<(BoardId, String)>,
    tree: Option<Entity>,
}

/// A board's packages: (package, part number, count), sorted.
fn packages(b: &cadrs_core::pcb::PcbBoard) -> Vec<PackageInfo> {
    let mut v: Vec<PackageInfo> = Vec::new();
    for p in &b.board.placements {
        match v
            .iter_mut()
            .find(|(k, n, _)| *k == p.package && *n == p.part_number)
        {
            Some(e) => e.2 += 1,
            None => v.push((p.package.clone(), p.part_number.clone(), 1)),
        }
    }
    v.sort();
    v
}

fn rebuild_tree(
    doc: Option<Res<ActiveDocument>>,
    open: Res<ComponentsOpen>,
    ui: Res<PcbUi>,
    q_tree: Query<Entity, With<PcbTree>>,
    theme: Res<Theme>,
    mut last: Local<TreeSnap>,
    mut commands: Commands,
) {
    let Ok(tree) = q_tree.single() else {
        *last = TreeSnap::default();
        return;
    };
    let Some(doc) = doc else { return };
    let Some((el, s)) = active_studio(&doc) else {
        return;
    };
    let shown = ui.shown_board(el, s);
    let snap = TreeSnap {
        element: Some(el),
        boards: s
            .boards
            .iter()
            .map(|b| {
                (
                    b.id,
                    b.name().to_string(),
                    shown == Some(b.id),
                    packages(&b.board),
                )
            })
            .collect(),
        links: s
            .boards
            .iter()
            .map(|b| {
                let l = b.outline_link.as_ref()?;
                let studio = doc.doc.element(l.element);
                let sketch = studio
                    .and_then(|e| e.feature(l.sketch))
                    .map(|f| f.name.clone())
                    .unwrap_or_default();
                Some((
                    sketch,
                    studio.map(|e| e.name.clone()).unwrap_or_default(),
                    l.problem.clone(),
                ))
            })
            .collect(),
        components: s
            .components
            .iter()
            .map(|c| (c.id, c.component.name.clone()))
            .collect(),
        open: s
            .boards
            .iter()
            .filter(|b| open.0.contains(&(el, b.id)))
            .map(|b| b.id)
            .collect(),
        viewing: match &ui.view {
            PcbView::Component {
                element,
                board,
                package,
            } if *element == el => Some((*board, package.clone())),
            _ => None,
        },
        tree: Some(tree),
    };
    if *last == snap {
        return;
    }
    *last = snap.clone();
    let t = theme.clone();
    commands.entity(tree).despawn_children();
    commands.entity(tree).with_children(|p| {
        p.spawn(
            TreeItem::new("pcb-boards", tr("pcb-help-boards-title"))
                .icon("board", 16.0)
                .icon_color(t.foreground)
                .left(4.0)
                .height(24.0)
                .build(&t),
        )
        .insert(Pickable::IGNORE)
        .with_children(|h| header_add(h, &t, "pcb-add-board", &tr("pcb-create-board")));
        for (k, (id, name, active, _)) in snap.boards.iter().enumerate() {
            let mut item = TreeItem::new(format!("pcb-board-{}", slug(name)), name.clone())
                .icon("board", 16.0)
                .left(26.0)
                .height(24.0)
                .editable();
            if *active {
                item = item
                    .weight(FontWeight::BOLD)
                    .foreground(t.primary)
                    .icon_color(t.primary);
            }
            // A board whose outline follows a sketch: a link glyph (a warning one when it can't
            // follow it now), saying which sketch.
            let link = snap.links.get(k).cloned().flatten();
            let tip = match &link {
                Some((sketch, studio, None)) => tr_with(
                    "pcb-board-outline-follows",
                    &[("board", name), ("sketch", sketch), ("studio", studio)],
                ),
                Some((sketch, studio, Some(why))) => tr_with(
                    "pcb-board-outline-broken",
                    &[
                        ("board", name),
                        ("sketch", sketch),
                        ("studio", studio),
                        ("problem", why),
                    ],
                ),
                None => name.clone(),
            };
            let mut row = p.spawn((
                item.build(&t),
                BoardRow(el, *id),
                ContextMenuTarget,
                DoubleClickable,
                Tooltip::new(tip),
            ));
            if let Some((_, _, problem)) = &link {
                let (glyph, color) = if problem.is_some() {
                    ("warning-filled", t.warning_icon)
                } else {
                    ("link", t.muted_foreground)
                };
                row.with_child((
                    Name::new(format!("pcb-board-{}-link", slug(name))),
                    cadrs_ui::icon::icon_in(
                        glyph,
                        13.0,
                        color,
                        Node {
                            margin: UiRect::left(Val::Px(4.0)),
                            ..default()
                        },
                    ),
                    Pickable::IGNORE,
                ));
            }
            if *active {
                row.with_child((
                    Name::new("pcb-board-active-bar"),
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Px(14.0),
                        top: Val::Px(3.0),
                        bottom: Val::Px(3.0),
                        width: Val::Px(3.0),
                        border_radius: BorderRadius::all(Val::Px(1.5)),
                        ..default()
                    },
                    BackgroundColor(t.primary),
                    Pickable::IGNORE,
                ));
            }
        }
        p.spawn((
            Name::new("pcb-tree-separator"),
            Node {
                height: Val::Px(1.0),
                margin: UiRect::vertical(Val::Px(6.0)),
                ..default()
            },
            BackgroundColor(t.separator),
            Pickable::IGNORE,
        ));
        // (Right-click it to paste a component copied in a studio.)
        p.spawn(
            TreeItem::new("pcb-components", tr("pcb-help-components-title"))
                .icon("chip", 16.0)
                .icon_color(t.foreground)
                .left(4.0)
                .height(24.0)
                .build(&t),
        )
        .insert((ComponentsHeader(el), ContextMenuTarget))
        .with_children(|h| header_add(h, &t, "pcb-add-component", &tr("pcb-create-component")));
        for (id, name) in &snap.components {
            p.spawn((
                TreeItem::new(format!("pcb-part-{}", slug(name)), name.clone())
                    .icon("chip", 16.0)
                    .left(26.0)
                    .height(24.0)
                    .editable()
                    .build(&t),
                NativeComponentRow(el, *id),
                ContextMenuTarget,
                DoubleClickable,
                Tooltip::new(tr_with("pcb-component-row-tip", &[("name", name)])),
            ));
        }
        for (id, name, _, pkgs) in &snap.boards {
            let is_open = snap.open.contains(id);
            p.spawn((
                TreeItem::new(format!("pcb-components-{}", slug(name)), name.clone())
                    .disclosure(Some(is_open))
                    .icon("board", 16.0)
                    .left(8.0)
                    .height(24.0)
                    .build(&t),
                ComponentsRow(el, *id),
                Tooltip::new(tr_with(
                    "pcb-board-components-tip",
                    &[
                        ("board", name),
                        (
                            "count",
                            &pkgs.iter().map(|p| p.2).sum::<usize>().to_string(),
                        ),
                    ],
                )),
            ));
            if is_open {
                for (pkg, pn, n) in pkgs {
                    let viewing = snap
                        .viewing
                        .as_ref()
                        .is_some_and(|(b, k)| b == id && k == pkg);
                    p.spawn((
                        TreeItem::new(
                            format!("pcb-component-{}-{}", slug(name), slug(pkg)),
                            pkg.clone(),
                        )
                        .icon("chip", 14.0)
                        .left(46.0)
                        .height(22.0)
                        .selected(viewing)
                        .trailing(Some(format!("×{n}")), t.muted_foreground)
                        .build(&t),
                        PackageRow(el, *id, pkg.clone()),
                        Tooltip::new(if pn.is_empty() {
                            tr_with(
                                "pcb-package-placed",
                                &[("package", pkg), ("count", &n.to_string())],
                            )
                        } else {
                            tr_with(
                                "pcb-package-number-placed",
                                &[("package", pkg), ("number", pn), ("count", &n.to_string())],
                            )
                        }),
                    ));
                }
            }
        }
    });
}

/// The + at the right end of a section header (Boards, Components).
fn header_add(h: &mut ChildSpawnerCommands, t: &Theme, name: &'static str, tip: &str) {
    h.spawn(Node {
        flex_grow: 1.0,
        ..default()
    });
    h.spawn(IconButton::new(name, "plus").tooltip(tip).build(t))
        .entry::<Node>()
        .and_modify(|mut n| {
            n.width = Val::Px(18.0);
            n.height = Val::Px(18.0);
        });
}

/// A click on a board (under Boards or Components) shows it in the board view; a click on a
/// package opens its component view (PCB4.5).
#[allow(clippy::too_many_arguments)]
fn on_tree_activate(
    a: On<Activate>,
    q_board: Query<&BoardRow>,
    q_comp: Query<&ComponentsRow>,
    q_pkg: Query<&PackageRow>,
    q_native: Query<&NativeComponentRow>,
    last: Option<Res<LastPointerButton>>,
    mut open: ResMut<ComponentsOpen>,
    mut commands: Commands,
) {
    // A right-click on a row also activates it; only a left click switches.
    if last.is_some_and(|l| l.0 != bevy::picking::pointer::PointerButton::Primary) {
        return;
    }
    // A component made here opens in its editor (`crate::eda::part_tools`).
    if let Ok(&NativeComponentRow(el, c)) = q_native.get(a.entity) {
        commands.queue(move |w: &mut World| crate::eda::edit_component(w, el, c));
        return;
    }
    if let Ok(PackageRow(el, b, pkg)) = q_pkg.get(a.entity).cloned() {
        commands.queue(move |w: &mut World| open_component_view(w, el, b, &pkg));
        return;
    }
    let (el, id) = match (q_board.get(a.entity), q_comp.get(a.entity)) {
        (Ok(r), _) => (r.0, r.1),
        (_, Ok(r)) => {
            // Clicking a board under Components also lists its packages.
            open.0.insert((r.0, r.1));
            (r.0, r.1)
        }
        _ => return,
    };
    commands.queue(move |w: &mut World| {
        crate::eda::stop_editing(w, el);
        show_board(w, el, id);
    });
}

/// Opens the component view of a package (PCB4.5): the package alone on a grid, with the
/// Component pane.
pub fn open_component_view(world: &mut World, el: ElementId, board: BoardId, package: &str) {
    show_board(world, el, board);
    let mut ui = world.resource_mut::<PcbUi>();
    ui.view = PcbView::Component {
        element: el,
        board,
        package: package.to_string(),
    };
    ui.pane = PcbPane::Component;
    ui.selected.clear();
}

/// The chevron of a board node under Components expands or collapses its packages.
fn on_tree_toggle(ev: On<TreeToggle>, q: Query<&ComponentsRow>, mut open: ResMut<ComponentsOpen>) {
    if let Ok(r) = q.get(ev.entity) {
        let key = (r.0, r.1);
        if !open.0.remove(&key) {
            open.0.insert(key);
        }
    }
}

/// The context menu anchor of a board row's menu.
#[derive(Component, Clone, Copy)]
struct BoardMenuFor(ElementId, BoardId);

/// Where a board's outline can follow: the Part Studios' sketches with a closed region, in
/// the board menu's order.
#[derive(Component, Clone, Default)]
struct OutlineTargets(Vec<(ElementId, cadrs_core::FeatureId)>);

/// Right-click a board → Delete this board (PCB3.6); for a board designed here, Link outline to
/// a Part Studio sketch (each sketch with a closed region), or
/// Break outline link. The menu opens below the row, at the pointer's x, so it never covers the
/// row (P3H.3 judge).
fn on_board_menu(
    ev: On<ContextMenuRequested>,
    q: Query<(&BoardRow, &UiGlobalTransform, &ComputedNode)>,
    doc: Option<Res<ActiveDocument>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    // (Every right-click comes here, the document list's too, where no document is open.)
    let Ok((r, tf, node)) = q.get(ev.entity) else {
        return;
    };
    let Some(doc) = doc else { return };
    let s = node.inverse_scale_factor();
    let bottom = (tf.translation.y + node.size().y / 2.0) * s;
    let at = Vec2::new(ev.position.x + 2.0, bottom.max(ev.position.y) + 4.0);
    let mut menu = Menu::new("pcb-board-menu").min_width(170.0);
    let board = doc
        .doc
        .element(r.0)
        .and_then(|e| e.pcb())
        .and_then(|p| p.board(r.1));
    let mut targets = OutlineTargets::default();
    match board {
        Some(b) if b.outline_link.is_some() => {
            let note = b.outline_link.as_ref().and_then(|l| l.problem.clone());
            menu = menu
                .item(MenuItem::new("pcb-unlink-outline", tr("pcb-unlink-outline")).icon("link"));
            if let Some(p) = note {
                menu = menu.item(
                    MenuItem::new(
                        "pcb-outline-problem",
                        tr_with("pcb-outline-problem", &[("problem", &p)]),
                    )
                    .icon("warning-filled")
                    .disabled(true),
                );
            }
        }
        Some(b) if b.design().is_some() => {
            for el in doc
                .doc
                .elements
                .iter()
                .filter(|e| e.assembly_model().is_none() && e.pcb().is_none())
            {
                for f in el.features() {
                    if f.sketch().is_some_and(|s| {
                        !cadrs_sketch::region::regions_shared(&s.geometry).is_empty()
                    }) {
                        menu = menu.item(
                            MenuItem::new(
                                format!("pcb-link-outline-{}", targets.0.len()),
                                tr_with(
                                    "pcb-link-outline-to",
                                    &[("sketch", &f.name), ("studio", &el.name)],
                                ),
                            )
                            .icon("sketch"),
                        );
                        targets.0.push((el.id, f.id));
                    }
                }
            }
        }
        _ => {}
    }
    menu = menu.item(MenuItem::new("pcb-delete-board", tr("pcb-delete-board")).icon("delete"));
    let anchor = open_context_menu(&mut commands, at, menu.build(&theme));
    commands.entity(anchor).insert((
        BoardMenuFor(r.0, r.1),
        targets,
        DespawnOnExit(AppState::Document),
    ));
}

fn on_board_menu_action(
    ev: On<MenuAction>,
    q: Query<(&BoardMenuFor, &OutlineTargets), With<ContextMenuAnchor>>,
    mut commands: Commands,
) {
    let Ok((&BoardMenuFor(el, id), targets)) = q.get(ev.entity) else {
        return;
    };
    use cadrs_core::pcb::outline_link::SetOutlineLink;
    let link = move |w: &mut World,
                     link: Option<(
        ElementId,
        cadrs_core::FeatureId,
        Vec<cadrs_core::document::RegionRef>,
    )>| {
        if let Err(e) = w.resource_mut::<ActiveDocument>().execute(&SetOutlineLink {
            pcb: el,
            board: id,
            keep_parts: link.is_some(),
            link,
        }) {
            cadrs_app::linked::error_toast(w, e.to_string());
        }
    };
    match ev.item.as_str() {
        "pcb-delete-board" => commands.queue(move |w: &mut World| delete_board(w, el, id)),
        "pcb-unlink-outline" => commands.queue(move |w: &mut World| link(w, None)),
        item => {
            let Some(&(studio, sketch)) = item
                .strip_prefix("pcb-link-outline-")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| targets.0.get(i))
            else {
                return;
            };
            commands.queue(move |w: &mut World| {
                let regions = w
                    .resource::<ActiveDocument>()
                    .doc
                    .element(studio)
                    .and_then(|e| e.feature(sketch))
                    .and_then(|f| f.sketch())
                    .map(|s| crate::board_in_studio::largest_region(&s.geometry, sketch))
                    .unwrap_or_default();
                link(w, Some((studio, sketch, regions)));
            });
        }
    }
}

/// Deletes a board (undoable) and offers Undo in a toast, like deleting a tab.
pub fn delete_board(world: &mut World, el: ElementId, id: BoardId) {
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return;
    };
    let name = doc
        .doc
        .element(el)
        .and_then(|e| e.pcb())
        .and_then(|s| s.board(id))
        .map(|b| b.name().to_string())
        .unwrap_or_default();
    if let Err(e) = doc.execute(&DeleteBoard {
        element: el,
        board: id,
    }) {
        warn!("delete board: {e}");
        return;
    }
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    let toast = cadrs_ui::show_toast_for(
        &mut commands,
        &theme,
        tr_with("pcb-deleted-board", &[("name", &name)]),
        3.0,
    );
    let undo = cadrs_ui::toast_action(
        &mut commands,
        &theme,
        toast,
        "toast-undo",
        tr("common-undo"),
    );
    commands
        .entity(undo)
        .insert(observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|world: &mut World| {
                if let Some(mut d) = world.get_resource_mut::<ActiveDocument>() {
                    d.undo();
                }
                cadrs_ui::close_toasts(world);
            });
        }));
    world.flush();
}

/// The context menu anchor of a component row's menu.
#[derive(Component, Clone, Copy)]
struct ComponentMenuFor(ElementId, cadrs_core::pcb::ComponentId);

/// The Components header of a studio's tree (right-click: Paste).
#[derive(Component, Clone, Copy)]
struct ComponentsHeader(ElementId);

/// A component copied with right-click → Copy (its symbol, footprint and 3D models), for
/// Paste in this studio or another.
#[derive(Resource, Default)]
pub struct PartClipboard(pub Option<cadrs_eda::Component>);

/// Where a context menu opens under a tree row.
fn below_row(ev: &ContextMenuRequested, tf: &UiGlobalTransform, node: &ComputedNode) -> Vec2 {
    let s = node.inverse_scale_factor();
    let bottom = (tf.translation.y + node.size().y / 2.0) * s;
    Vec2::new(ev.position.x + 2.0, bottom.max(ev.position.y) + 4.0)
}

/// The Paste item: what it would paste, greyed out with nothing copied.
fn paste_item(clip: &PartClipboard) -> MenuItem {
    match &clip.0 {
        Some(c) => MenuItem::new("pcb-paste-component", tr("common-paste"))
            .tooltip(tr_with("pcb-paste-component-tip", &[("name", &c.name)])),
        None => MenuItem::new("pcb-paste-component", tr("common-paste")).disabled(true),
    }
}

/// Right-click a component → Edit, Copy, Paste, Add to my library (while no user library has
/// it), Rename, Delete.
#[allow(clippy::too_many_arguments)]
fn on_component_menu(
    ev: On<ContextMenuRequested>,
    q: Query<(&NativeComponentRow, &UiGlobalTransform, &ComputedNode)>,
    doc: Option<Res<ActiveDocument>>,
    clip: Res<PartClipboard>,
    user: Option<Res<crate::eda::libraries::UserLibraries>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let (Ok((r, tf, node)), Some(doc)) = (q.get(ev.entity), doc) else {
        return;
    };
    let at = below_row(&ev, tf, node);
    let part = doc
        .doc
        .element(r.0)
        .and_then(|e| e.pcb())
        .and_then(|s| s.component(r.1))
        .map(|c| &c.component);
    let can_add = part.is_some_and(|c| {
        (c.symbol.is_some() || c.footprint.is_some())
            && user
                .as_ref()
                .is_some_and(|u| u.dir.is_some() && !u.has_part(c))
    });
    let mut menu = Menu::new("pcb-component-menu")
        .min_width(190.0)
        .item(MenuItem::new("pcb-edit-component", tr("pcb-edit-component")).icon("edit"))
        .separator()
        .item(MenuItem::new("pcb-copy-component", tr("common-copy")).icon("copy"))
        .item(paste_item(&clip));
    if can_add {
        menu = menu.item(
            MenuItem::new("pcb-add-component-to-library", tr("pcb-add-to-my-library"))
                .icon("books")
                .tooltip(tr_with(
                    "pcb-add-to-my-library-tip",
                    &[("library", crate::eda::libraries::MY_LIBRARY)],
                )),
        );
    }
    let menu = menu
        .separator()
        .item(MenuItem::new("pcb-rename-component", tr("common-rename")))
        .item(MenuItem::new("pcb-delete-component", tr("common-delete")).icon("delete"));
    let anchor = open_context_menu(&mut commands, at, menu.build(&theme));
    commands.entity(anchor).insert((
        ComponentMenuFor(r.0, r.1),
        DespawnOnExit(AppState::Document),
    ));
}

/// Right-click Components → Paste.
fn on_components_header_menu(
    ev: On<ContextMenuRequested>,
    q: Query<(&ComponentsHeader, &UiGlobalTransform, &ComputedNode)>,
    clip: Res<PartClipboard>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok((h, tf, node)) = q.get(ev.entity) else {
        return;
    };
    let menu = Menu::new("pcb-components-menu")
        .min_width(170.0)
        .item(paste_item(&clip));
    let anchor = open_context_menu(&mut commands, below_row(&ev, tf, node), menu.build(&theme));
    commands
        .entity(anchor)
        .insert((ComponentsMenuFor(h.0), DespawnOnExit(AppState::Document)));
}

/// The context menu anchor of the Components header's menu.
#[derive(Component, Clone, Copy)]
struct ComponentsMenuFor(ElementId);

fn on_component_menu_action(
    ev: On<MenuAction>,
    q: Query<&ComponentMenuFor, With<ContextMenuAnchor>>,
    q_head: Query<&ComponentsMenuFor, With<ContextMenuAnchor>>,
    mut commands: Commands,
) {
    if let Ok(&ComponentsMenuFor(el)) = q_head.get(ev.entity) {
        if ev.item.as_str() == "pcb-paste-component" {
            commands.queue(move |w: &mut World| paste_component(w, el));
        }
        return;
    }
    let Ok(&ComponentMenuFor(el, id)) = q.get(ev.entity) else {
        return;
    };
    match ev.item.as_str() {
        "pcb-edit-component" => {
            commands.queue(move |w: &mut World| crate::eda::edit_component(w, el, id))
        }
        "pcb-copy-component" => commands.queue(move |w: &mut World| copy_component(w, el, id)),
        "pcb-paste-component" => commands.queue(move |w: &mut World| paste_component(w, el)),
        "pcb-add-component-to-library" => {
            commands.queue(move |w: &mut World| add_component_to_library(w, el, id))
        }
        "pcb-rename-component" => {
            commands.queue(move |w: &mut World| naming::rename_component(w, el, id))
        }
        "pcb-delete-component" => commands.queue(move |w: &mut World| delete_component(w, el, id)),
        _ => {}
    }
}

fn studio_component(
    world: &World,
    el: ElementId,
    id: cadrs_core::pcb::ComponentId,
) -> Option<cadrs_eda::Component> {
    world
        .resource::<ActiveDocument>()
        .doc
        .element(el)?
        .pcb()?
        .component(id)
        .map(|c| c.component.clone())
}

/// Right-click a component → Copy.
pub fn copy_component(world: &mut World, el: ElementId, id: cadrs_core::pcb::ComponentId) {
    let Some(c) = studio_component(world, el, id) else {
        return;
    };
    let msg = tr_with("pcb-copied-component", &[("name", &c.name)]);
    world.resource_mut::<PartClipboard>().0 = Some(c);
    crate::eda::ui::toast(world, &msg);
}

/// Paste: the copied component added to this studio (under its name, numbered when taken).
pub fn paste_component(world: &mut World, el: ElementId) {
    let Some(c) = world.resource::<PartClipboard>().0.clone() else {
        return;
    };
    let cmd = cadrs_core::pcb::AddComponent {
        element: el,
        name: None,
        value: Some(Box::new(c)),
    };
    if let Err(e) = world.resource_mut::<ActiveDocument>().execute(&cmd) {
        crate::eda::ui::toast(world, &e.to_string());
    }
}

/// Add to my library: the component's symbol, footprint and 3D model files written to the
/// user's [`crate::eda::libraries::MY_LIBRARY`], where every studio's chooser finds them.
pub fn add_component_to_library(
    world: &mut World,
    el: ElementId,
    id: cadrs_core::pcb::ComponentId,
) {
    let Some(c) = studio_component(world, el, id) else {
        return;
    };
    let r = world
        .resource_mut::<crate::eda::libraries::UserLibraries>()
        .add_part(&c);
    let msg = match r {
        Ok(id) => tr_with("pcb-added-to-library", &[("name", &c.name), ("id", &id)]),
        Err(e) => tr_with(
            "pcb-add-to-library-failed",
            &[("name", &c.name), ("error", &e)],
        ),
    };
    crate::eda::ui::toast(world, &msg);
}

/// Deletes a component (undoable, Undo in a toast). Placed parts keep their copies.
pub fn delete_component(world: &mut World, el: ElementId, id: cadrs_core::pcb::ComponentId) {
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return;
    };
    let name = doc
        .doc
        .element(el)
        .and_then(|e| e.pcb())
        .and_then(|s| s.component(id))
        .map(|c| c.component.name.clone())
        .unwrap_or_default();
    if let Err(e) = doc.execute(&cadrs_core::pcb::DeleteComponent {
        element: el,
        component: id,
    }) {
        warn!("delete component: {e}");
        return;
    }
    // Its editor closes (an undo brings the component back, not the editor).
    if world.resource::<crate::eda::EdaUi>().editing.get(&el) == Some(&id) {
        crate::eda::stop_editing(world, el);
    }
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    let toast = cadrs_ui::show_toast_for(
        &mut commands,
        &theme,
        tr_with("pcb-deleted-component", &[("name", &name)]),
        3.0,
    );
    let undo = cadrs_ui::toast_action(
        &mut commands,
        &theme,
        toast,
        "toast-undo",
        tr("common-undo"),
    );
    commands
        .entity(undo)
        .insert(observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(|world: &mut World| {
                if let Some(mut d) = world.get_resource_mut::<ActiveDocument>() {
                    d.undo();
                }
                cadrs_ui::close_toasts(world);
            });
        }));
    world.flush();
}
// ---------------------------------------------------------------------------------------------
// Viewport chrome: the empty-state hint and the right-edge toggles

#[derive(Component)]
struct PcbHint;

#[derive(Component)]
struct PcbStrip;

/// Spawns the hint and the toggles into the viewport area once it exists.
fn spawn_chrome(
    q_area: Query<Entity, With<ViewportArea>>,
    q_have: Query<(), With<PcbStrip>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok(area) = q_area.single() else { return };
    if !q_have.is_empty() {
        return;
    }
    let t = theme.clone();
    commands.entity(area).with_children(|vp| {
        vp.spawn((
            Name::new("pcb-empty-hint"),
            PcbHint,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                top: Val::Px(0.0),
                bottom: Val::Px(0.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            Visibility::Hidden,
            Pickable::IGNORE,
        ))
        .with_child((
            Text::new(tr("pcb-empty-studio")),
            Translated("pcb-empty-studio"),
            {
                let mut f = t.font(t.font_base, FontWeight::NORMAL);
                f.style = bevy::text::FontStyle::Italic;
                f
            },
            TextColor(t.muted_foreground),
            Pickable::IGNORE,
        ));
        vp.spawn((
            Name::new("pcb-right-strip"),
            PcbStrip,
            Node {
                position_type: PositionType::Absolute,
                right: Val::Px(0.0),
                top: Val::Percent(50.0),
                margin: UiRect::top(Val::Px(-30.0)),
                flex_direction: FlexDirection::Column,
                border: UiRect::new(Val::Px(1.0), Val::ZERO, Val::Px(1.0), Val::Px(1.0)),
                border_radius: BorderRadius::left(Val::Px(t.radius)),
                ..default()
            },
            BackgroundColor(t.background),
            BorderColor::all(t.panel_border),
            Visibility::Hidden,
        ))
        .with_children(|s| {
            for (name, icon, tip, pane) in [
                (
                    "pcb-panel-component",
                    "properties",
                    "pcb-help-properties-title",
                    PcbPane::Component,
                ),
                (
                    "pcb-panel-bom",
                    "bill-of-materials",
                    "common-bill-of-materials",
                    PcbPane::Bom,
                ),
            ] {
                s.spawn((
                    ToolButton::new(name, icon)
                        .icon_size(18.0)
                        .tooltip(tr(tip))
                        .build(&t),
                    observe(move |_: On<Activate>, mut ui: ResMut<PcbUi>| {
                        ui.pane = if ui.pane == pane { PcbPane::None } else { pane };
                    }),
                ))
                .entry::<Node>()
                .and_modify(|mut n| {
                    n.width = Val::Px(28.0);
                    n.height = Val::Px(30.0);
                });
            }
        });
    });
}

/// Shows the strip in PCB Studio tabs and the hint in an empty one; the strip's buttons show
/// which pane is open.
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_arguments)]
fn sync_chrome(
    kind: Res<ActiveKind>,
    doc: Option<Res<ActiveDocument>>,
    ui: Res<PcbUi>,
    eda: Res<crate::eda::Eda2d>,
    mut q_hint: Query<&mut Visibility, (With<PcbHint>, Without<PcbStrip>)>,
    mut q_strip: Query<&mut Visibility, (With<PcbStrip>, Without<PcbHint>)>,
    q_btn: Query<(Entity, &Name, Has<Selected>)>,
    mut commands: Commands,
) {
    let pcb = *kind == ActiveKind::PcbStudio;
    // Not over a component being edited.
    let empty = pcb
        && eda.component().is_none()
        && doc
            .as_deref()
            .and_then(active_studio)
            .is_some_and(|(_, s)| s.boards.is_empty());
    let vis = |on: bool| {
        if on {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        }
    };
    for mut v in &mut q_hint {
        v.set_if_neq(vis(empty));
    }
    for mut v in &mut q_strip {
        v.set_if_neq(vis(pcb));
    }
    if !ui.is_changed() {
        return;
    }
    for (e, n, sel) in &q_btn {
        let want = match n.as_str() {
            "pcb-panel-component" => ui.pane == PcbPane::Component,
            "pcb-panel-bom" => ui.pane == PcbPane::Bom,
            _ => continue,
        };
        if want && !sel {
            commands.entity(e).try_insert(Selected);
        } else if !want && sel {
            commands.entity(e).try_remove::<Selected>();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Scenario commands

/// The directory of the IDF fixtures: `fixtures/idf` next to the current directory, else the one
/// in the source tree.
pub fn idf_fixtures_dir() -> std::path::PathBuf {
    let local = std::path::PathBuf::from("fixtures/idf");
    if cadrs_fs::is_dir(&local) {
        return local;
    }
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/idf"))
}

/// True for the scenario commands [`run_script_commands`] handles.
pub fn is_script_command(s: &str) -> bool {
    let s = s.trim();
    s == "pcb-studio"
        || s == "pcb-sample-part-document"
        || s == "pcb-sync-demo-studio"
        || s == "phone-case-board"
        || s.starts_with("phone-case-size ")
        || s.starts_with("pcb-create-hold ")
        || s.starts_with("pcb-import ")
        || s.starts_with("pcb-choose ")
        || s.starts_with("pcb-folder ")
        || s.starts_with("pcb-save-as ")
}

/// Set-up commands for scenarios:
/// - `pcb-studio`: adds a PCB Studio tab (as the **+** menu does) and shows it;
/// - `pcb-import <folder>/<name>`: imports `fixtures/idf/<folder>/<name>.emn` / `.emp` into the
///   active PCB Studio (one undo step, as Import does);
/// - `pcb-choose <path>;<path>…`: the files a headless run "picks" in Import ECAD files' Choose
///   Files (relative to `fixtures/idf`, or absolute), as if picked in the file picker;
/// - `pcb-sample-part-document`: stores the sample custom part document ("QFP100 heatsink
///   model", [`cadrs_pcb::sample::custom_part_document`]) with a version "V1";
/// - `pcb-folder <name>`: adds a folder to the documents page (as New folder does);
/// - `pcb-sync-demo-studio` (P3H.5): builds a Mainboard, a Keepout and an Enclosure into the
///   active Part Studio ([`cadrs_pcb::sample::sync_demo_studio`]) and names the tab "Mainboard";
/// - `phone-case-size <W> <L>` (P3H.5, PCB6 step 12): sets the Board Exercise stand-in's
///   Width and Length (the Enclosure's Case outline dimensions, one undo step each);
/// - `pcb-create-hold <frames>` (P3H.6): Create assembly's progress card stays at least that
///   many frames (so a scenario can photograph it);
/// - `phone-case-board` (P3H.5): PCB6 steps 2–8 on the stand-in through the command layer
///   ([`cadrs_core::samples::phone_case::board_in_context`]), for scenarios about what follows;
/// - `pcb-save-as <name>` (P3H.7): the open scratch document named `<name>` and stored (as the
///   documents page's Create does), so it can be left and opened again, and Where used finds it.
fn run_script_commands(mut msgs: MessageReader<ScriptCommand>, mut commands: Commands) {
    for m in msgs.read() {
        let s = m.0.trim();
        if s == "pcb-studio" {
            commands.queue(|w: &mut World| {
                let Some(mut doc) = w.get_resource_mut::<ActiveDocument>() else {
                    return;
                };
                let id = ElementId::new();
                let after = doc.active;
                let add = cadrs_core::commands::AddElement {
                    id,
                    kind: cadrs_core::commands::NewElementKind::PcbStudio,
                    name: None,
                    after,
                };
                if doc.execute(&add).is_ok() {
                    doc.set_active(id);
                }
            });
        } else if s == "pcb-sync-demo-studio" {
            commands.queue(|w: &mut World| {
                let Some(mut doc) = w.get_resource_mut::<ActiveDocument>() else {
                    return;
                };
                let Some(el) = doc
                    .active_element()
                    .filter(|e| {
                        matches!(e.kind, cadrs_core::document::ElementKind::PartStudio { .. })
                    })
                    .map(|e| e.id)
                else {
                    return;
                };
                if let Err(e) = cadrs_pcb::sample::sync_demo_studio(&mut *doc, el) {
                    warn!("pcb-sync-demo-studio: {e}");
                }
                let _ = doc.execute(&cadrs_core::commands::RenameElement {
                    id: el,
                    name: "Mainboard".into(),
                });
            });
        } else if s == "phone-case-board" {
            commands.queue(|w: &mut World| {
                let Some(mut doc) = w.get_resource_mut::<ActiveDocument>() else {
                    return;
                };
                if let Err(e) = cadrs_core::samples::phone_case::board_in_context(&mut *doc) {
                    warn!("phone-case-board: {e}");
                }
            });
        } else if let Some(rest) = s.strip_prefix("phone-case-size ") {
            let v: Vec<f64> = rest
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            if let [w, l] = v[..] {
                commands.queue(move |world: &mut World| {
                    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
                        return;
                    };
                    if let Err(e) = cadrs_core::samples::phone_case::resize(&mut *doc, w, l) {
                        warn!("phone-case-size: {e}");
                    }
                });
            }
        } else if let Some(n) = s.strip_prefix("pcb-create-hold ") {
            if let Ok(n) = n.trim().parse::<u32>() {
                commands.insert_resource(create_assembly::CreateHold(n));
            }
        } else if s == "pcb-sample-part-document" {
            commands.queue(dialogs::store_sample_part_document);
        } else if let Some(name) = s.strip_prefix("pcb-save-as ") {
            let name = name.trim().to_string();
            commands.queue(move |w: &mut World| {
                let Some(store) = w
                    .get_resource::<cadrs_app::DocumentStore>()
                    .map(|s| s.0.clone())
                else {
                    return;
                };
                let now = w.resource::<cadrs_app::AppClock>().now();
                let user = w.resource::<cadrs_app::UserProfile>().id.clone();
                let Some(mut doc) = w.get_resource::<ActiveDocument>().map(|d| d.doc.clone())
                else {
                    return;
                };
                doc.name = name.clone();
                let meta = cadrs_core::DocumentMeta::new(&user, now);
                match store.create(&doc, &meta) {
                    Ok(_) => {
                        let active = w.resource::<ActiveDocument>().active;
                        let mut d = ActiveDocument::stored(doc, meta);
                        if let Some(a) = active {
                            d.set_active(a);
                        }
                        w.insert_resource(d);
                    }
                    Err(e) => warn!("pcb-save-as: {e}"),
                }
            });
        } else if let Some(name) = s.strip_prefix("pcb-folder ") {
            let name = name.trim().to_string();
            commands.queue(move |w: &mut World| {
                dialogs::create_folder(w, &name);
            });
        } else if let Some(spec) = s.strip_prefix("pcb-import ") {
            let d = idf_fixtures_dir();
            let paths = vec![d.join(format!("{spec}.emn")), d.join(format!("{spec}.emp"))];
            commands.queue(move |w: &mut World| dialogs::import_paths(w, &paths));
        } else if let Some(list) = s.strip_prefix("pcb-choose ") {
            let d = idf_fixtures_dir();
            let paths: Vec<std::path::PathBuf> = list
                .split(';')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| {
                    if std::path::Path::new(p).is_absolute() {
                        p.into()
                    } else {
                        d.join(p)
                    }
                })
                .collect();
            commands.queue(move |w: &mut World| dialogs::choose_files(w, paths));
        }
    }
}
