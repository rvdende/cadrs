//! The document shell: floating glass panels ([`cadrs_ui::glass`]) over the 3D view, with a
//! [`PANEL_GAP`] around and between them through which the view shows (the gaps act as the
//! view: [`ViewportBackdrop`]).
//!
//! - **Top bar**: the cadrs mark (the app menu, [`crate::app_menu`]: back to the documents,
//!   rename, export, a version, the workspaces, units, a full rebuild, Preferences), the
//!   document name (click to rename in place), the workspace's name when it isn't Main; on the
//!   right the version, the color scheme, Share, notifications and the account
//!   ([`crate::identity`]).
//! - **Top bar**: the app menu, the document's name, then Comments, History and Share, a
//!   divider, and the version, network, scheme, notifications and account.
//! - **Toolbar**: **Sketch**
//!   (the only text button) and the feature tools, then "Search tools… alt c" (which also has
//!   Undo and Redo). Assemblies get their own toolbar (Insert and the mate tools).
//! - **Feature list** panel: the triangle in its corner that hides it, the
//!   Default geometry tree (Origin, Top, Front, Right), the rollback bar and a collapsible
//!   "Parts (0)"; assemblies show the instance list instead. The grip in the gap on its right
//!   resizes it.
//! - **Viewport** area: see [`crate::viewport`] and [`crate::view_cube`].
//! - **Tab bar**: tab manager, **+** (Create Part Studio / Create Assembly), and the tabs.
//!   Double-click a tab to rename it; right-click for Delete (with confirmation), Rename… and
//!   Duplicate.
//!
//! Every document edit goes through [`ActiveDocument::execute`] (undo/redo). Changes are saved
//! automatically a moment after they happen, and when the document closes a thumbnail is
//! rendered (see [`crate::thumbnail`]).

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use bevy::text::FontWeight;
use bevy::ui_widgets::popover::PopoverSide;
use cadrs_core::commands::{
    AddElement, DeleteElement, DeleteFeature, DuplicateElement, NewElementKind, RenameDocument,
    RenameElement, RenameFeature,
};
use cadrs_core::{ElementId, FeatureId};
use cadrs_ui::Button;
use cadrs_ui::ShortcutKey;
use cadrs_ui::i18n::{Translated, tr, tr_with};
use cadrs_ui::menu::ContextMenuAnchor;
use cadrs_ui::prelude::*;
use cadrs_ui::{
    DialogClose, InlineEdit, InlineEditLabel, InlineEditOptions, StateColors, TreeToggle, Visuals,
    begin_inline_edit, tree_guide,
};

use crate::sketch::{PartStudioMode, SketchSession};
use crate::viewport::{Pick, PickRequest, PickRow, PlaneKind, ViewportArea};
use crate::{ActiveDocument, AppClock, AppState, DocumentStore, UserProfile};

pub struct DocumentPlugin;

impl Plugin for DocumentPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ShellSnapshot>()
            .init_resource::<FeatureSplit>()
            .init_resource::<FeatureRowSlots>()
            .add_observer(remember_feature_split)
            .init_resource::<crate::WorkspaceUnits>()
            .init_resource::<ToolbarTab>()
            .init_resource::<ArrangedTabs>()
            .add_observer(open_tabs_menu)
            .add_observer(
                |ev: On<cadrs_ui::ToolbarTabRenamed>, mut commands: Commands| {
                    let (index, name) = (ev.index, ev.name.clone());
                    commands.queue(move |world: &mut World| {
                        let Some(key) = tab_key(world, index) else {
                            return;
                        };
                        arrange_tabs(world, |tabs| tabs.rename(&key, &name));
                    });
                },
            )
            .add_observer(
                |ev: On<cadrs_ui::ToolbarTabMoved>, mut commands: Commands| {
                    let (index, before) = (ev.index, ev.before);
                    commands.queue(move |world: &mut World| {
                        let Some(key) = tab_key(world, index) else {
                            return;
                        };
                        let before = before.and_then(|b| tab_key(world, b));
                        let set = world.resource::<ToolbarTab>().set;
                        let keys = all_tabs(&world.resource::<ArrangedTabs>().0, set)
                            .into_iter()
                            .map(|(_, key, _)| key)
                            .collect();
                        arrange_tabs(world, |tabs| {
                            tabs.move_before(keys, &key, before.as_deref())
                        });
                    });
                },
            )
            .add_systems(
                OnEnter(AppState::Document),
                load_arranged_tabs.before(spawn_shell),
            )
            .add_observer(
                |ev: On<cadrs_ui::ToolbarTabPicked>, mut tab: ResMut<ToolbarTab>| {
                    tab.pick(ev.index);
                },
            )
            .add_systems(OnEnter(AppState::Document), spawn_shell)
            .add_systems(OnExit(AppState::Document), save_on_exit)
            .add_systems(
                Update,
                (
                    sync_search_tools,
                    finish_loading,
                    rebuild_tabs,
                    rebuild_element_ui,
                    rebuild_feature_rows
                        .after(crate::sketch_constrain::update_analysis)
                        .in_set(FeatureRowsSet),
                    sync_document_name,
                    crate::units_dialog::sync_units,
                    document_shortcuts,
                    sync_viewport_readouts,
                    auto_save,
                    scroll_to_revealed.after(rebuild_feature_rows),
                )
                    .run_if(in_state(AppState::Document)),
            )
            .add_observer(on_tab_activate)
            .add_observer(on_tab_double_click)
            .add_observer(on_tab_context_menu)
            .add_observer(on_tab_bar_context_menu)
            .add_observer(on_tab_bar_menu_action)
            .add_observer(on_tab_menu_action)
            .add_observer(on_rename_tab_popup)
            .add_observer(on_insert_menu_action)
            .add_observer(on_inline_commit)
            .add_observer(on_pick_row_activate)
            .add_systems(PostUpdate, flag_loading)
            .add_observer(on_tree_toggle)
            .add_observer(on_derived_toggle)
            .add_observer(on_feature_double_click)
            .add_observer(on_feature_context_menu)
            .add_observer(on_error_icon_click)
            .add_observer(on_feature_menu_action)
            .add_observer(on_origin_eye)
            .add_observer(on_plane_eye)
            .add_observer(on_sketch_eye)
            .add_observer(restore_name_button::<InlineEditCommit>)
            .add_observer(restore_name_button::<cadrs_ui::InlineEditCancel>)
            .add_systems(OnExit(AppState::Document), clear_toasts)
            .add_systems(OnExit(AppState::Landing), clear_toasts);
    }
}

// ---------------------------------------------------------------------------------------------
// Components

/// A tab in the bottom tab bar.
#[derive(Component, Debug, Clone, Copy)]
pub struct TabButton(pub ElementId);

/// The row the tabs are spawned into.
#[derive(Component)]
pub(crate) struct TabStrip;

/// The tab bar: a right-click on it (not on a tab) offers Paste.
#[derive(Component)]
struct TabBar;

/// The anchor of the tab bar's own menu.
#[derive(Component)]
struct TabBarMenu;

/// The "+" (insert new tab) button; its menu's actions bubble to it.
#[derive(Component)]
struct InsertTabButton;

/// The context menu anchor of a tab menu.
#[derive(Component, Clone, Copy)]
struct TabMenuFor(ElementId);

/// The document name in the top bar.
#[derive(Component)]
pub(crate) struct DocumentName;

/// The toolbar row (its content depends on the active tab's kind).
#[derive(Component)]
struct ToolbarRow;

/// The grid of the panel before the toolbar, which holds Sketch.
#[derive(Component)]
struct ToolbarLead;

/// The row over the toolbar: its tabs, and the search box.
#[derive(Component)]
struct ToolbarTabRow;

/// The feature list / instance list panel body content.
#[derive(Component)]
struct PanelContent;

/// Children of the "Default geometry" group, hidden when it collapses.
#[derive(Component)]
struct DefaultGeometryChildren;

#[derive(Component)]
struct DefaultGeometryRow;

/// The "Loading…" cover shown briefly while a document opens.
#[derive(Component)]
struct LoadingOverlay {
    remaining: f32,
}

/// How long the loading cover stays up, in seconds.
const LOADING_TIME: f32 = 0.35;

/// Scripted steps wait while the loading cover is up (it takes the pointer and hides the
/// document).
fn flag_loading(
    q: Query<(), With<LoadingOverlay>>,
    mut pending: ResMut<cadrs_ui::PendingWork>,
    mut why: ResMut<cadrs_ui::PendingWhy>,
) {
    if !q.is_empty() {
        pending.0 = true;
        why.add("loading cover");
    }
}
/// Save this long after the last change (seconds).
const AUTO_SAVE_DELAY: f32 = 1.0;

/// What the tab bar and the element-dependent UI were last built from.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
struct ShellSnapshot {
    /// The tab bar's top level: its tabs, and its folders as `Folder` tabs (P3E.2).
    tabs: Vec<StripEntry>,
    active: Option<ElementId>,
    element: Option<(ElementId, String, TabKind)>,
    /// The toolbar also depends on whether a sketch is being edited.
    toolbar: Option<(ElementId, TabKind, ToolbarSet)>,
}

/// One tab of the tab bar's level (P3E.2).
#[derive(Debug, Clone, PartialEq)]
enum StripEntry {
    Tab(ElementId, String, TabKind),
    /// A folder: its id, name and the number of tabs in it.
    Folder(ElementId, String, usize),
}

/// A feature's row in the feature list.
#[derive(Component, Debug, Clone, Copy)]
pub struct FeatureRow(pub FeatureId);

/// A feature list row's height with its margins (22 px and 1 px above and below), a folder's
/// and a Derived feature's children's too: the list builds only the rows it shows by it.
const FEATURE_ROW_PITCH: f32 = 24.0;
/// The rollback bar's: 5 px and 3 px above and below; at the end, 8 px above.
const ROLLBACK_BAR_PITCH: f32 = 11.0;
const ROLLBACK_BAR_END_PITCH: f32 = 13.0;

/// Each feature row's index among the list's rows (built or not), from the last rebuild.
#[derive(Resource, Debug, Default)]
pub(crate) struct FeatureRowSlots(std::collections::HashMap<FeatureId, usize>);

/// The on-screen top (logical px) of feature `id`'s row, built or not: a long list builds only
/// the rows near what it shows, and one out of its window is placed by its index under the top
/// of the rows container (`rows`).
pub(crate) fn feature_row_screen_top(
    id: FeatureId,
    slots: &FeatureRowSlots,
    rows: &ComputedNode,
    rows_at: &bevy::ui::UiGlobalTransform,
) -> Option<f32> {
    let index = *slots.0.get(&id)?;
    let s = rows.inverse_scale_factor();
    Some((rows_at.translation.y - rows.size().y / 2.0) * s + index as f32 * FEATURE_ROW_PITCH)
}

/// Where the feature list's rows are spawned (again whenever they change): what styles them in
/// place runs after it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct FeatureRowsSet;

/// The container of the feature rows (between Default geometry and the rollback bar).
#[derive(Component)]
pub(crate) struct FeatureRows;

/// The red ⓘ in the feature list header while a feature is invalid.
#[derive(Component)]
struct FeatureErrorIcon;

/// The feature list's header row: the ⓘ, and the list's buttons at its right end.
#[derive(Component)]
pub(crate) struct FeaturesHeader;

/// The context menu anchor of a feature row's menu.
#[derive(Component, Clone, Copy)]
struct FeatureMenuFor(FeatureId);

// ---------------------------------------------------------------------------------------------
// Layout

/// The gap around and between the floating panels, through which the 3D view (or the
/// schematic, the board) shows.
pub const PANEL_GAP: f32 = 4.0;

/// The top bar's height: its 32 px controls with room around them.
const TOP_BAR_HEIGHT: f32 = 44.0;

/// The tab bar's height: its tabs inside a 3 px inset.
const TAB_BAR_HEIGHT: f32 = 36.0;

/// The 3D view behind the floating panels: the gaps between them are the view's too (the
/// pointer over a gap orbits, zooms and picks as over the view).
#[derive(Component)]
pub struct ViewportBackdrop;

fn spawn_shell(
    mut commands: Commands,
    theme: Res<Theme>,
    doc: Option<Res<ActiveDocument>>,
    cube: Res<crate::view_cube::ViewCubeImage>,
    mut snapshot: ResMut<ShellSnapshot>,
    profile: Res<UserProfile>,
) {
    *snapshot = ShellSnapshot::default();
    let t = theme.clone();
    let doc_name = doc
        .as_ref()
        .map(|d| d.doc.name.clone())
        .unwrap_or_else(|| tr("common-untitled-document"));
    commands
        .spawn((
            Name::new("document-shell"),
            bevy::input_focus::tab_navigation::TabGroup::new(0),
            DespawnOnExit(AppState::Document),
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                // A root sits in Bevy's implicit viewport grid, whose row (taffy 0.14, Bevy 0.20)
                // grows to the root's content unless the root's minimum is 0: then 100% is the
                // window, and long lists scroll inside it instead of stretching the screen.
                min_width: Val::Px(0.0),
                min_height: Val::Px(0.0),
                flex_direction: FlexDirection::Column,
                padding: UiRect::all(Val::Px(PANEL_GAP)),
                row_gap: Val::Px(PANEL_GAP),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|root| {
            root.spawn((
                Name::new("viewport-backdrop"),
                ViewportBackdrop,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    ..default()
                },
            ));
            top_bar(root, &t, &doc_name, &profile);
            root.spawn((
                Name::new("toolbar-strip"),
                Node {
                    flex_shrink: 0.0,
                    column_gap: Val::Px(PANEL_GAP),
                    align_items: AlignItems::FlexEnd,
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|strip| {
                // Sketch, a panel of its own before the toolbar (shown in a Part Studio).
                strip.spawn((
                    Name::new("toolbar-lead"),
                    Node {
                        display: Display::None,
                        min_height: Val::Px(t.toolbar_height),
                        padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                        align_items: AlignItems::Center,
                        flex_shrink: 0.0,
                        border: UiRect::all(Val::Px(1.0)),
                        border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
                        ..default()
                    },
                    cadrs_ui::glass::panel(&t),
                    children![(
                        Name::new("toolbar-lead-tools"),
                        ToolbarLead,
                        cadrs_ui::ToolbarGrid,
                        cadrs_ui::toolbar_grid(default()),
                        Pickable::IGNORE,
                    )],
                ));
                strip
                    .spawn((
                        Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            flex_direction: FlexDirection::Column,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|column| {
                        // Over the toolbar, with the view showing between them: the tabs, and
                        // the search box at the right end.
                        column.spawn((
                            Name::new("toolbar-tab-row"),
                            ToolbarTabRow,
                            Node {
                                align_items: AlignItems::FlexEnd,
                                padding: UiRect::horizontal(Val::Px(t.radius_panel)),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ));
                        column
                            .spawn((Node::default(), Pickable::IGNORE))
                            .with_children(|strip| {
                                // The tools are in rows (`cadrs_ui::ToolbarGrid`, as many as
                                // the preference says), a column at a time. In a window too
                                // narrow for them the toolbar scrolls sideways (issue #305).
                                let row = strip
                                    .spawn((
                                        Name::new("toolbar"),
                                        cadrs_ui::WheelScrollStrip,
                                        Node {
                                            min_height: Val::Px(t.toolbar_height),
                                            flex_grow: 1.0,
                                            min_width: Val::Px(0.0),
                                            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
                                            align_items: AlignItems::Center,
                                            column_gap: Val::Px(3.0),
                                            overflow: Overflow::scroll_x(),
                                            border: UiRect::all(Val::Px(1.0)),
                                            border_radius: BorderRadius::all(Val::Px(
                                                t.radius_panel,
                                            )),
                                            ..default()
                                        },
                                        cadrs_ui::glass::panel(&t),
                                        children![(
                                            Name::new("toolbar-tools"),
                                            ToolbarRow,
                                            cadrs_ui::ToolbarGrid,
                                            cadrs_ui::toolbar_grid(default()),
                                            Pickable::IGNORE,
                                        )],
                                    ))
                                    .id();
                                // (Thin, under the tools: a click on a tool's lower edge is
                                // still the tool's.)
                                strip
                                    .spawn(cadrs_ui::horizontal_scrollbar("toolbar-hscroll", row))
                                    .entry::<Node>()
                                    .and_modify(|mut n| {
                                        n.height = Val::Px(4.0);
                                        n.bottom = Val::Px(0.0);
                                    });
                            });
                    });
            });
            root.spawn((
                Node {
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    column_gap: Val::Px(PANEL_GAP),
                    ..default()
                },
                Pickable::IGNORE,
            ))
            .with_children(|body| {
                body.spawn((
                    Node {
                        flex_grow: 1.0,
                        flex_direction: FlexDirection::Column,
                        min_width: Val::Px(0.0),
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|main| {
                    main.spawn((
                        Node {
                            flex_grow: 1.0,
                            min_height: Val::Px(0.0),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|mid| {
                        mid.spawn((
                            // Hidden by the triangle in its corner, shown again by the
                            // small button left in its place.
                            DockPanel::new("feature-panel")
                                .width(crate::assembly::list::PART_STUDIO_LIST_W)
                                .gap(PANEL_GAP)
                                .content(|c| {
                                    c.spawn((
                                        Name::new("feature-panel-content"),
                                        PanelContent,
                                        Node {
                                            flex_grow: 1.0,
                                            // As tall as the panel, not its content: the
                                            // feature and Parts lists scroll inside it.
                                            min_height: Val::Px(0.0),
                                            flex_direction: FlexDirection::Column,
                                            ..default()
                                        },
                                    ));
                                })
                                .build(&t),
                            // Above the viewport so its grip stays grabbable.
                            ZIndex(1),
                        ));
                        // The 3D view, and the node view's panel under it
                        // (`crate::node_view`, hidden until shown).
                        mid.spawn((
                            Name::new("viewport-column"),
                            // The side panels dock after it, full height.
                            crate::side_panel::SideDock,
                            Node {
                                flex_grow: 1.0,
                                min_width: Val::Px(0.0),
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|col| {
                            col.spawn((
                                Name::new("viewport-area"),
                                ViewportArea,
                                cadrs_ui::ToastHost,
                                Node {
                                    flex_grow: 1.0,
                                    min_height: Val::Px(0.0),
                                    overflow: Overflow::clip(),
                                    ..default()
                                },
                            ))
                            .with_children(|vp| {
                                crate::viewport::spawn_viewport_overlay(vp, &t);
                                crate::rebuild_indicator::spawn_rebuild_indicator(vp, &t);
                                crate::frame_stats::spawn_frame_stats(vp, &t);
                                crate::view_cube::spawn_view_cube(vp, &t, cube.0.clone());
                                right_strip(vp, &t);
                                viewport_readouts(vp, &t);
                            });
                            col.spawn(crate::node_view::panel(&t, PANEL_GAP))
                                .with_children(|p| {
                                    let panel = p.target_entity();
                                    p.spawn(crate::node_view::panel_edge(panel, PANEL_GAP));
                                });
                        });
                    });
                });
            });
            tab_bar(root, &t);
            loading_overlay(root, &t);
        });
}

fn top_bar(root: &mut ChildSpawnerCommands, t: &Theme, doc_name: &str, profile: &UserProfile) {
    root.spawn((
        Name::new("document-top-bar"),
        Node {
            height: Val::Px(TOP_BAR_HEIGHT),
            flex_shrink: 0.0,
            padding: UiRect::new(Val::Px(6.0), Val::Px(6.0), Val::ZERO, Val::ZERO),
            align_items: AlignItems::Center,
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
            ..default()
        },
        cadrs_ui::glass::panel(t),
    ))
    .with_children(|bar| {
        // The cadrs mark: the app menu (the way back to the documents, the document's
        // commands, Preferences).
        crate::app_menu::spawn_app_button(bar, t);
        // The document name: click to rename in place.
        bar.spawn((
            DocumentName,
            InlineEdit::default(),
            Button::new("document-name").ghost().build(t),
            Tooltip::new(cadrs_ui::i18n::tr("rename-document")),
            observe(
                |a: On<Activate>,
                 doc: Option<Res<ActiveDocument>>,
                 theme: Res<Theme>,
                 q: Query<&ComputedNode>,
                 mut commands: Commands| {
                    let name = doc.map(|d| d.doc.name.clone()).unwrap_or_default();
                    let w = q
                        .get(a.entity)
                        .map(|n| n.size().x * n.inverse_scale_factor())
                        .unwrap_or(200.0);
                    // The field replaces the label in place: same text position, a 1 px blue
                    // border around the text plus 4 px each side, and no layout shift. It
                    // widens as a longer name is typed.
                    let mut opts = InlineEditOptions::new("document-name-input");
                    opts.width = Val::Px((w + 2.0).max(60.0));
                    opts.grow_to = Some(480.0);
                    opts.height = 28.0;
                    opts.font_size = Some(20.0);
                    opts.weight = FontWeight::BOLD;
                    opts.padding = Some(3.0);
                    opts.focus_border = Some((1.0, Color::srgb_u8(0x3a, 0x7b, 0xd5)));
                    commands.entity(a.entity).insert(Node {
                        height: Val::Px(30.0),
                        margin: UiRect::left(Val::Px(4.0)),
                        align_items: AlignItems::Center,
                        ..default()
                    });
                    begin_inline_edit(&mut commands, &theme, a.entity, name, opts);
                },
            ),
        ))
        .insert((
            name_button_node(t),
            Visuals {
                background: StateColors::all(Color::NONE),
                border: StateColors::new(
                    Color::NONE,
                    t.border_strong,
                    t.border_strong,
                    Color::NONE,
                ),
                foreground: StateColors::all(t.foreground),
                focus_ring: t.focus_ring,
            },
        ))
        .with_child((
            Name::new("document-name-label"),
            InlineEditLabel,
            t.text(doc_name, t.font_xl, FontWeight::BOLD, t.foreground),
            Pickable::IGNORE,
        ));
        // P3E.4: the open workspace's name, only when it isn't Main (a branch, or a version
        // shown read-only); a click lists the workspaces to switch to (see
        // [`crate::workspaces`]).
        bar.spawn((
            Name::new("branch-label"),
            t.text("Main", t.font_md, FontWeight::NORMAL, t.subtle_foreground),
            Node {
                margin: UiRect::new(Val::Px(4.0), Val::Px(10.0), Val::Px(3.0), Val::ZERO),
                display: Display::None,
                ..default()
            },
            bevy::ui_widgets::Button,
            bevy::picking::hover::Hovered::default(),
            Tooltip::new(tr("shell-doc-workspaces")),
        ));
        bar.spawn(Node {
            flex_grow: 1.0,
            ..default()
        });
        bar.spawn(Node {
            align_items: AlignItems::Center,
            column_gap: Val::Px(4.0),
            ..default()
        })
        .with_children(|r| {
            // On a narrow window these fold into the account menu (`crate::top_bar`).
            use crate::top_bar::{Fold, spawn_folding};
            // Comments (`crate::collab::comments`), History (`crate::history_panel`) and Share
            // (`crate::collab`), then a divider.
            spawn_folding(r, Fold::Phone, |r| {
                for (name, icon_name, tip) in [
                    (
                        "document-comments",
                        "comments",
                        tr("shell-top-bar-comments"),
                    ),
                    ("document-history", "history", tr("shell-top-bar-history")),
                    (
                        "document-share",
                        "share",
                        cadrs_ui::i18n::tr("share-tooltip"),
                    ),
                ] {
                    let mut b = r.spawn(
                        ToolButton::new(name, icon_name)
                            .icon_size(18.0)
                            .tooltip(tip)
                            .build(t),
                    );
                    if name == "document-share" {
                        b.insert(observe(|_: On<Activate>, mut commands: Commands| {
                            commands.queue(crate::collab::open_share);
                        }));
                    }
                }
                r.spawn((
                    Node {
                        width: Val::Px(1.0),
                        height: Val::Px(20.0),
                        margin: UiRect::horizontal(Val::Px(6.0)),
                        ..default()
                    },
                    BackgroundColor(t.separator),
                    Pickable::IGNORE,
                ));
            });
            crate::update::spawn_version(r, t);
            // Online or not (`crate::network`).
            // AI assistants (`crate::mcp_button`): not in a page, which can't serve them.
            #[cfg(not(target_arch = "wasm32"))]
            spawn_folding(r, Fold::Mcp, |r| crate::mcp_button::spawn_button(r, t));
            spawn_folding(r, Fold::Network, |r| crate::network::spawn_button(r, t));
            // Light, dark or the system's scheme.
            spawn_folding(r, Fold::Scheme, |r| {
                crate::top_bar::spawn_scheme_button(r, t)
            });
            spawn_folding(r, Fold::Notifications, |r| {
                crate::notifications::spawn_bell(r, t)
            });
            // The collaborators' avatars (`crate::collab::presence`), beside this user's own.
            spawn_folding(r, Fold::Phone, |r| {
                r.spawn((
                    Name::new("collab-people"),
                    crate::collab::presence::PeopleBar,
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(2.0),
                        margin: UiRect::left(Val::Px(4.0)),
                        ..default()
                    },
                ));
            });
            crate::identity::spawn_identity_button(r, t, profile);
        });
    });
}

/// An assembly's panel toggles on the viewport's right edge (the strip shows in assemblies only,
/// [`crate::assembly::bom_panel`]).
fn right_strip(vp: &mut ChildSpawnerCommands, t: &Theme) {
    vp.spawn((
        Name::new("right-panel-strip"),
        Node {
            position_type: PositionType::Absolute,
            right: Val::Px(0.0),
            top: Val::Percent(50.0),
            margin: UiRect::top(Val::Px(-60.0)),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(Val::Px(3.0)),
            row_gap: Val::Px(2.0),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
            ..default()
        },
        cadrs_ui::glass::panel(t),
    ))
    .with_children(|s| {
        for (name, icon_name, tip) in [
            // P3B.6: the Bill of Materials.
            ("panel-bom", "bill-of-materials", "common-bill-of-materials"),
            // P3B.8: Exploded views and Named positions.
            (
                "panel-exploded-views",
                "explode",
                "shell-doc-exploded-views",
            ),
            (
                "panel-named-positions",
                "named-positions",
                "shell-doc-named-positions",
            ),
            // Issue #278: the assembly set up as a machine for CAM.
            (
                "panel-machine-builder",
                "machine-builder",
                "asm-machine-builder-tooltip",
            ),
        ] {
            s.spawn(
                ToolButton::new(name, icon_name)
                    .icon_size(18.0)
                    .tooltip(tr(tip))
                    .build(t),
            )
            .entry::<Node>()
            .and_modify(|mut n| {
                n.width = Val::Px(28.0);
                n.height = Val::Px(30.0);
            });
        }
    });
}

/// The readouts at the bottom right of the 3D view, left of the view ball: a selected region's
/// area, a measurement.
#[derive(Component)]
pub struct ViewportReadouts;

fn viewport_readouts(vp: &mut ChildSpawnerCommands, t: &Theme) {
    // A glass pill, so the text reads over a part of any colour; shown while it has something
    // to say ([`sync_viewport_readouts`]).
    vp.spawn((
        Name::new("viewport-readouts"),
        ViewportReadouts,
        Node {
            position_type: PositionType::Absolute,
            // Left of the view ball.
            right: Val::Px(crate::view_cube::CUBE_WIDGET.x),
            bottom: Val::Px(0.0),
            min_height: Val::Px(32.0),
            padding: UiRect::new(Val::Px(10.0), Val::Px(2.0), Val::Px(3.0), Val::Px(3.0)),
            align_items: AlignItems::Center,
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
            display: Display::None,
            ..default()
        },
        cadrs_ui::glass::panel(t),
    ))
    .with_children(|s| {
        // "Area: … mm²" while a region is selected (`intro-to-sketching/ex1-step8.png`).
        s.spawn(crate::region_select::area_readout(t));
    });
}

/// The readouts' pill shows while one of them does, in a 3D view (a drawing, a flat board view
/// or a PCB Studio has none).
fn sync_viewport_readouts(
    kind: Res<crate::viewport::ActiveKind>,
    mut q: Query<(&Children, &mut Node), With<ViewportReadouts>>,
    q_child: Query<&Node, Without<ViewportReadouts>>,
) {
    let shown = !kind.is_flat() && *kind != crate::viewport::ActiveKind::PcbStudio;
    for (children, mut node) in &mut q {
        let any = children
            .iter()
            .any(|c| q_child.get(c).is_ok_and(|n| n.display != Display::None));
        let want = if shown && any {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
    }
}

/// The view tools at the tab bar's right end, after a divider: Section view, Measure, Analysis
/// tools, Mass properties, the Simulation panel and, with a sheet metal model, the Sheet metal
/// table ([`crate::sheetmetal_table`]); then View options ([`crate::view_cube`]). Hidden where
/// there is no 3D view, and but for View options in a PCB Studio (`crate::drawing`).
fn view_tools(bar: &mut ChildSpawnerCommands, t: &Theme) {
    bar.spawn((
        Name::new("view-tools-divider"),
        Node {
            width: Val::Px(1.0),
            height: Val::Px(18.0),
            align_self: AlignSelf::Center,
            flex_shrink: 0.0,
            margin: UiRect::horizontal(Val::Px(4.0)),
            ..default()
        },
        BackgroundColor(t.separator),
        Pickable::IGNORE,
    ));
    bar.spawn((
        Name::new("view-tools"),
        Node {
            flex_shrink: 0.0,
            align_self: AlignSelf::Stretch,
            align_items: AlignItems::Stretch,
            column_gap: Val::Px(2.0),
            ..default()
        },
        Pickable::IGNORE,
    ))
    .with_children(|g| {
        for (name, icon_name, tip) in [
            ("view-section", "section-view", "shell-doc-section-view"),
            ("view-measure", "measure", "shell-doc-measure"),
            // P3E.3b: the Analysis tools (cadrs_icons has no analysis icon: the curvature glyph
            // stands in).
            (
                "view-analysis",
                "constraint-curvature",
                "shell-doc-analysis-tools",
            ),
            ("view-mass", "mass-properties", "shell-doc-mass-properties"),
            // P3F.5: the Simulation panel (`cadrs_app_simulation`; cadrs_icons has no simulation
            // icon: Thicken's deformed sheet stands in).
            ("panel-simulation", "thicken", "shell-doc-simulation"),
            // P3I.3: shown once a sheet metal model exists (`crate::sheetmetal_table`).
            (
                "panel-sheet-metal",
                "sheet-metal-table",
                "shell-doc-sheet-metal-table",
            ),
            // Issue #266: shown once a frame has members (`crate::cut_list`).
            ("panel-cut-list", "cut-list", "shell-doc-cut-list"),
            // A Part Studio's Configuration panel (`crate::configuration_ui`).
            (
                "panel-configuration",
                "configurations",
                "config-panel-tooltip",
            ),
        ] {
            g.spawn(
                ToolButton::new(name, icon_name)
                    .icon_size(18.0)
                    .tooltip(tr(tip))
                    .build(t),
            )
            .insert(view_tool_node(t));
        }
    });
    crate::view_cube::spawn_view_options(bar, t);
}

/// The node of a button among the tab bar's view tools (a [`ToolButton`] as tall as the bar).
pub(crate) fn view_tool_node(t: &Theme) -> Node {
    Node {
        width: Val::Px(30.0),
        min_width: Val::Px(30.0),
        border_radius: BorderRadius::all(Val::Px(t.radius)),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        flex_shrink: 0.0,
        ..default()
    }
}

fn tab_bar(root: &mut ChildSpawnerCommands, t: &Theme) {
    root.spawn((
        Name::new("tab-bar"),
        // A right-click on the bar itself: Paste (`on_tab_bar_context_menu`).
        TabBar,
        ContextMenuTarget,
        Node {
            height: Val::Px(TAB_BAR_HEIGHT),
            flex_shrink: 0.0,
            align_items: AlignItems::Stretch,
            padding: UiRect::all(Val::Px(3.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
            ..default()
        },
        cadrs_ui::glass::panel(t),
    ))
    .with_children(|bar| {
        let mut dark = cadrs_ui::button::visuals_for(t, cadrs_ui::ButtonVariant::Ghost);
        // Disabled in the disabled grey: ‹ and › dim at the strip's ends.
        dark.foreground = StateColors::new(
            t.tool_foreground,
            t.tool_foreground,
            t.tool_foreground,
            t.disabled_foreground,
        );
        dark.background =
            StateColors::new(Color::NONE, t.control_hover, t.list_active, Color::NONE)
                .with_selected(t.control_hover);
        bar.spawn((
            IconButton::new("insert-tab", "plus")
                .icon_size(20.0)
                .tooltip(tr("shell-doc-insert-tab"))
                .build(t),
            InsertTabButton,
            observe(
                |a: On<Activate>,
                 theme: Res<Theme>,
                 mut tabs: ResMut<crate::tab_clipboard::TabClipboard>,
                 mut clipboard: Option<ResMut<bevy::clipboard::Clipboard>>,
                 mut commands: Commands| {
                    let paste = tabs
                        .peek(clipboard.as_deref_mut())
                        .filter(|t| !t.is_features())
                        .map(|t| crate::tab_clipboard::paste_label(&t));
                    open_menu(&mut commands, a.entity, insert_menu(paste).build(&theme));
                },
            ),
        ))
        .insert(dark.clone())
        .entry::<Node>()
        .and_modify(|mut n| {
            n.width = Val::Px(32.0);
            n.height = Val::Auto;
            n.border = UiRect::ZERO;
        });
        // P3F.3 (T1.2): 40 tabs scroll sideways (`scale_ui`): by whole tabs, with a chevron at
        // each end while they overflow.
        let chevron = |name: &'static str, icon_name: &'static str, tip: &'static str| {
            (
                IconButton::new(name, icon_name)
                    .icon_size(18.0)
                    .tooltip(tr(tip))
                    .build(t),
                crate::scale_ui::TabStripChevron,
            )
        };
        bar.spawn(chevron(
            "tab-strip-prev",
            "chevron-left",
            "shell-doc-earlier-tabs",
        ))
        .insert(dark.clone())
        .entry::<Node>()
        .and_modify(|mut n| {
            n.width = Val::Px(20.0);
            n.height = Val::Auto;
            n.border_radius = BorderRadius::ZERO;
            n.display = Display::None;
        });
        bar.spawn((
            Name::new("tab-strip-frame"),
            Node {
                flex_grow: 1.0,
                min_width: Val::Px(0.0),
                align_items: AlignItems::Stretch,
                overflow: Overflow::clip(),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|f| {
            f.spawn((
                Name::new("tab-strip"),
                TabStrip,
                Node {
                    flex_grow: 1.0,
                    align_items: AlignItems::Stretch,
                    padding: UiRect::left(Val::Px(1.0)),
                    column_gap: Val::Px(2.0),
                    overflow: Overflow::scroll_x(),
                    ..default()
                },
                ScrollPosition::default(),
                Pickable::IGNORE,
            ));
        });
        bar.spawn(chevron(
            "tab-strip-next",
            "chevron-right",
            "shell-doc-later-tabs",
        ))
        .insert(dark.clone())
        .entry::<Node>()
        .and_modify(|mut n| {
            n.width = Val::Px(20.0);
            n.height = Val::Auto;
            n.border_radius = BorderRadius::ZERO;
            n.display = Display::None;
        });
        // P3E.2 (T1.2): ▾ lists every tab of this level, the hidden ones included.
        bar.spawn(chevron(
            "tab-overflow",
            "chevron-down",
            "shell-doc-all-tabs",
        ))
        .insert(dark)
        .entry::<Node>()
        .and_modify(|mut n| {
            n.width = Val::Px(22.0);
            n.height = Val::Auto;
            n.border_radius = BorderRadius::ZERO;
            n.display = Display::None;
        });
        view_tools(bar, t);
    });
}

/// App menu › Full rebuild: reloads the document from the store (a re-import made while it
/// was open comes in; edits not yet saved are saved first, unless the stored file changed
/// elsewhere, which then wins), empties the rebuild cache and stops restoring saved rebuild
/// snapshots, so the open tab is rebuilt from scratch (an Assembly's source Part Studios too;
/// other tabs when next shown).
pub(crate) fn full_rebuild(world: &mut World) {
    cadrs_core::rebuild::clear_cache();
    let stored = world
        .get_resource::<ActiveDocument>()
        .filter(|d| d.meta.is_some())
        .map(|d| (d.doc.id, d.active));
    if let Some((id, active)) = stored {
        let store = world.resource::<crate::DocumentStore>().0.clone();
        match store.load(id) {
            Ok(file) => {
                let elsewhere = !world
                    .resource::<ActiveDocument>()
                    .is_last_saved(&file.document);
                let file = if elsewhere {
                    file
                } else {
                    let now = world.resource::<crate::AppClock>().now();
                    let user = world.resource::<crate::UserProfile>().id.clone();
                    if let Err(e) = world
                        .resource_mut::<ActiveDocument>()
                        .save_if_changed(&store, now, &user)
                    {
                        warn!("cannot save: {e}");
                    }
                    match store.load(id) {
                        Ok(f) => f,
                        Err(e) => {
                            crate::linked::error_toast(world, e.to_string());
                            return;
                        }
                    }
                };
                let mut doc = ActiveDocument::stored(file.document, file.meta);
                // The same tab, if it is still there.
                if active.is_some_and(|a| doc.doc.element(a).is_some()) {
                    doc.active = active;
                }
                world.insert_resource(doc);
                world
                    .resource_mut::<crate::linked::LinkStatus>()
                    .invalidate();
            }
            Err(e) => crate::linked::error_toast(world, e.to_string()),
        }
    }
    world
        .resource_mut::<crate::parts::PartCache>()
        .rebuild_again();
    if let Some(mut asm) = world.get_resource_mut::<crate::assembly::AssemblyParts>() {
        asm.rebuild_again();
    }
}

/// `paste`: "Paste <tab> from <document>", when a tab is on the clipboard
/// ([`crate::tab_clipboard`]).
fn insert_menu(paste: Option<String>) -> Menu {
    // (Its anchor, "+", is inset 4 px in the bar: clear of the bar as the folder lists are.)
    let menu = Menu::new("insert-tab-menu")
        .side(PopoverSide::Top)
        .gap(crate::tab_folders::ABOVE_BAR + 4.0)
        .min_width(232.0)
        .item_height(25.0)
        .item(
            MenuItem::new("insert-applications", tr("shell-doc-applications"))
                .icon("apps")
                .submenu(vec![
                    MenuItem::new("insert-no-apps", tr("shell-doc-no-applications"))
                        .planned()
                        .into(),
                ]),
        )
        .item(
            MenuItem::new(
                "create-material-library",
                tr("shell-doc-create-material-library"),
            )
            .icon("material-library")
            .planned(),
        )
        .item(
            MenuItem::new(
                "create-feature-studio",
                tr("shell-doc-create-feature-studio"),
            )
            .icon("feature-studio")
            .planned(),
        )
        .item(
            // CAM Studio: jobs, setups, tools and toolpaths for mills, routers, lasers, plasma
            // tables and waterjets.
            MenuItem::new("create-cam-studio", tr("shell-doc-create-cam-studio"))
                .icon("cam-studio"),
        )
        .item(
            // P3H.3: PCB Studio tabs.
            MenuItem::new("create-pcb-studio", tr("shell-doc-create-pcb-studio"))
                .icon("pcb-studio"),
        )
        .item(
            // P3F.6: a Render Studio of the active (or first) Part Studio or Assembly.
            MenuItem::new("create-render-studio", tr("shell-doc-create-render-studio"))
                .icon("render-studio"),
        )
        .separator()
        .item(
            MenuItem::new("create-part-studio", tr("shell-doc-create-part-studio"))
                .icon("part-studio"),
        )
        .item(MenuItem::new("create-assembly", tr("shell-doc-create-assembly")).icon("assembly"))
        .item(
            MenuItem::new(
                "create-variable-studio",
                tr("shell-doc-create-variable-studio"),
            )
            .icon("variable-studio"),
        )
        // P3C.1: drawings.
        .item(MenuItem::new("create-drawing", tr("shell-doc-create-drawing")).icon("details"))
        .item(MenuItem::new("create-folder", tr("shell-doc-create-folder")).icon("folder"))
        .item(
            // P3F.2: STEP and IGES files as new tabs.
            MenuItem::new("import-files", tr("shell-doc-import-ellipsis")).icon("file-import"),
        );
    match paste {
        Some(label) => menu
            .separator()
            .item(MenuItem::new("paste-tab", label).icon("copy")),
        None => menu,
    }
}

fn loading_overlay(root: &mut ChildSpawnerCommands, t: &Theme) {
    // Covers everything below the top bar while the document loads.
    root.spawn((
        Name::new("document-loading"),
        LoadingOverlay {
            remaining: LOADING_TIME,
        },
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(2.0 * PANEL_GAP + TOP_BAR_HEIGHT),
            left: Val::Px(0.0),
            right: Val::Px(0.0),
            bottom: Val::Px(0.0),
            ..default()
        },
        BackgroundColor(t.viewport_background),
        GlobalZIndex(cadrs_ui::z::DIALOG - 1),
    ))
    .with_children(|l| {
        l.spawn(Node {
            flex_grow: 1.0,
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            row_gap: Val::Px(t.space[5]),
            ..default()
        })
        .with_children(|c| {
            c.spawn(
                Spinner::new("document-loading-spinner")
                    .size(40.0)
                    .thickness(4.0)
                    .build(t),
            );
            c.spawn((
                t.text(
                    tr("shell-linked-loading"),
                    t.font_base,
                    FontWeight::NORMAL,
                    t.muted_foreground,
                ),
                Translated("shell-linked-loading"),
            ));
        });
    });
}

// ---------------------------------------------------------------------------------------------
// Element-dependent UI: tabs, toolbar and panel

/// What kind of tab an element is, for the tab icon, toolbar and panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabKind {
    PartStudio,
    Assembly,
    Drawing,
    PcbStudio,
    Render,
    CamStudio,
    VariableStudio,
}

impl TabKind {
    fn of(k: &cadrs_core::ElementKind) -> Self {
        match k {
            cadrs_core::ElementKind::PartStudio { .. } => TabKind::PartStudio,
            cadrs_core::ElementKind::Assembly => TabKind::Assembly,
            cadrs_core::ElementKind::Drawing(_) => TabKind::Drawing,
            cadrs_core::ElementKind::PcbStudio(_) => TabKind::PcbStudio,
            cadrs_core::ElementKind::Render(_) => TabKind::Render,
            cadrs_core::ElementKind::CamStudio(_) => TabKind::CamStudio,
            cadrs_core::ElementKind::VariableStudio(_) => TabKind::VariableStudio,
        }
    }

    /// The same kind as the view knows it (what an area registers its tab by).
    fn active(self) -> crate::viewport::ActiveKind {
        use crate::viewport::ActiveKind;
        match self {
            TabKind::PartStudio => ActiveKind::PartStudio,
            TabKind::Assembly => ActiveKind::Assembly,
            TabKind::Drawing => ActiveKind::Drawing,
            TabKind::PcbStudio => ActiveKind::PcbStudio,
            TabKind::Render => ActiveKind::Render,
            TabKind::CamStudio => ActiveKind::CamStudio,
            TabKind::VariableStudio => ActiveKind::VariableStudio,
        }
    }

    /// The kind in a tab's `Name` when two tabs' names read the same.
    fn slug(self) -> &'static str {
        match self {
            TabKind::PartStudio => "part-studio",
            TabKind::Assembly => "assembly",
            TabKind::Drawing => "drawing",
            TabKind::PcbStudio => "pcb-studio",
            TabKind::Render => "render-studio",
            TabKind::CamStudio => "cam-studio",
            TabKind::VariableStudio => "variable-studio",
        }
    }

    /// The tab's icon (P3C.1: a drawing sheet for Drawing tabs, D2.10).
    fn icon(self) -> &'static str {
        match self {
            TabKind::PartStudio => "part-studio",
            TabKind::Assembly => "assembly",
            TabKind::Drawing => "details",
            TabKind::PcbStudio => "pcb-studio",
            TabKind::Render => "render-studio",
            TabKind::CamStudio => "cam-studio",
            TabKind::VariableStudio => "variable-studio",
        }
    }
}

fn snapshot_of(doc: &ActiveDocument) -> ShellSnapshot {
    // P3E.2: the tab bar shows the tab tree's top level; a folder's tab lists the rest.
    let layout = cadrs_core::tab_tree::layout(&doc.doc);
    let tabs = layout
        .iter()
        .filter_map(|n| match n {
            cadrs_core::tab_tree::TabNode::Tab(id) => doc
                .doc
                .element(*id)
                .map(|e| StripEntry::Tab(e.id, e.name.clone(), TabKind::of(&e.kind))),
            cadrs_core::tab_tree::TabNode::Folder { id, name, .. } => {
                Some(StripEntry::Folder(*id, name.clone(), n.tabs().len()))
            }
        })
        .collect();
    ShellSnapshot {
        tabs,
        active: doc.active_element().map(|e| e.id),
        element: doc
            .active_element()
            .map(|e| (e.id, e.name.clone(), TabKind::of(&e.kind))),
        toolbar: None,
    }
}

fn rebuild_tabs(
    doc: Option<Res<ActiveDocument>>,
    mut snapshot: ResMut<ShellSnapshot>,
    q_strip: Query<Entity, With<TabStrip>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Some(doc) = doc else {
        return;
    };
    let Ok(strip) = q_strip.single() else {
        return;
    };
    let new = snapshot_of(&doc);
    if new.tabs == snapshot.tabs && new.active == snapshot.active {
        return;
    }
    snapshot.tabs = new.tabs.clone();
    snapshot.active = new.active;
    commands.entity(strip).despawn_children();
    let names = unique_tab_names(
        &new.tabs
            .iter()
            .map(|e| match e {
                StripEntry::Tab(_, n, k) => (n.as_str(), k.slug()),
                StripEntry::Folder(_, n, _) => (n.as_str(), "folder"),
            })
            .collect::<Vec<_>>(),
    );
    // P3E.3a (P3E.2 carried delta): the folder tab that holds the active tab is marked.
    let layout = cadrs_core::tab_tree::layout(&doc.doc);
    let holds_active = |f: cadrs_core::ElementId| {
        new.active
            .is_some_and(|a| cadrs_core::tab_tree::tabs_in(&layout, f).contains(&a))
    };
    commands.entity(strip).with_children(|s| {
        for (entry, node) in new.tabs.iter().zip(names) {
            match entry {
                StripEntry::Tab(id, name, kind) => {
                    s.spawn((
                        Tab::new(node, name.clone())
                            .icon(kind.icon())
                            .selected(Some(*id) == new.active)
                            .build(&theme),
                        TabButton(*id),
                    ));
                }
                // P3E.2 (TD5.3): a folder is a tab with a folder icon and a chevron; a click
                // lists its tabs above it (`tab_folders`).
                StripEntry::Folder(id, name, count) => {
                    s.spawn((
                        Tab::new(node.replacen("tab-", "tab-folder-", 1), name.clone())
                            .icon("folder")
                            .trailing_icon("chevron-up")
                            .width(170.0)
                            .marked(holds_active(*id))
                            .build(&theme),
                        crate::tab_folders::FolderTab(*id),
                        Tooltip::new(tr_with(
                            "shell-doc-folder-tab-tooltip",
                            &[("name", name.as_str()), ("count", &count.to_string())],
                        )),
                    ));
                }
            }
        }
    });
}

/// Each tab's `Name`, unique (P3F.5 judge): [`tab_node_name`], and for a later tab whose name
/// reads the same ("bracket_pair" and "Bracket pair") its kind after it
/// (`tab-bracket-pair-assembly`), then a number.
pub fn unique_tab_names(tabs: &[(&str, &str)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (label, kind) in tabs {
        let base = tab_node_name(label);
        let mut name = base.clone();
        if out.contains(&name) {
            name = format!("{base}-{kind}");
            let mut n = 2;
            while out.contains(&name) {
                name = format!("{base}-{kind}-{n}");
                n += 1;
            }
        }
        out.push(name);
    }
    out
}

/// The `Name` of a tab: `tab-part-studio-1`.
pub fn tab_node_name(label: &str) -> String {
    let slug: String = label
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    format!("tab-{}", slug.trim_matches('-'))
}

#[allow(clippy::too_many_arguments)]
fn rebuild_element_ui(
    doc: Option<Res<ActiveDocument>>,
    mode: Option<Res<State<PartStudioMode>>>,
    mut snapshot: ResMut<ShellSnapshot>,
    q_toolbar: Query<Entity, With<ToolbarRow>>,
    q_lead: Query<(Entity, &ChildOf), With<ToolbarLead>>,
    q_tab_row: Query<Entity, With<ToolbarTabRow>>,
    q_strip: Query<&ChildOf, With<ToolbarRow>>,
    q_panel: Query<Entity, With<PanelContent>>,
    theme: Res<Theme>,
    split: Res<FeatureSplit>,
    areas: Res<crate::areas::Areas>,
    mut toolbar_tab: ResMut<ToolbarTab>,
    arranged: Res<ArrangedTabs>,
    applied: Option<Res<crate::applied::AppliedSession>>,
    mut commands: Commands,
) {
    let Some(doc) = doc else {
        return;
    };
    // (Tabs made, hidden or deleted: the toolbar is built anew.)
    if arranged.is_changed() {
        snapshot.toolbar = None;
    }
    // A kind of tab that is an area's (`crate::areas`: a crate above this one, like the CAM
    // Studio's `cadrs_app_cam`) has the toolbar and panel its area gives it.
    let area_of = |kind: TabKind| areas.tab(kind.active());
    let (Ok(toolbar), Ok(panel)) = (q_toolbar.single(), q_panel.single()) else {
        return;
    };
    let (Ok((lead, lead_panel)), Ok(tab_row), Ok(strip)) =
        (q_lead.single(), q_tab_row.single(), q_strip.single())
    else {
        return;
    };
    let new = snapshot_of(&doc).element;
    let sketching = mode.is_some_and(|m| *m.get() == PartStudioMode::Sketching);
    let t = theme.clone();
    let sketching_3d = applied
        .as_deref()
        .is_some_and(|a| a.kind == crate::applied::AppliedKind::Sketch3d);
    let new_toolbar = new.as_ref().map(|(id, _, kind)| {
        let set = match *kind {
            TabKind::PartStudio if sketching => ToolbarSet::Sketch,
            TabKind::PartStudio if sketching_3d => ToolbarSet::Sketch3d,
            _ => ToolbarSet::Model,
        };
        (*id, *kind, set)
    });
    if new_toolbar != snapshot.toolbar {
        snapshot.toolbar = new_toolbar;
        commands.entity(toolbar).despawn_children();
        commands.entity(lead).despawn_children();
        commands.entity(tab_row).despawn_children();
        // (Another tab's tools start at their first.)
        commands
            .entity(strip.parent())
            .insert(ScrollPosition::default());
        // A Part Studio's toolbars have tabs, and Sketch in the panel before them.
        let set = match new_toolbar {
            Some((_, TabKind::PartStudio, set)) => Some(set),
            _ => None,
        };
        let part_studio = set.is_some();
        let set = set.unwrap_or_default();
        if toolbar_tab.set != set {
            toolbar_tab.set = set;
        }
        let tab = toolbar_tab.active[set as usize];
        let shown = shown_tabs(&arranged.0, set);
        let tab = if shown.iter().any(|(i, ..)| *i == tab) {
            tab
        } else {
            // (No tab shown: no section is this one, so no tools show.)
            shown.first().map_or(usize::MAX, |(i, ..)| *i)
        };
        commands.entity(lead_panel.parent()).insert(Node {
            display: if part_studio {
                Display::Flex
            } else {
                Display::None
            },
            min_height: Val::Px(t.toolbar_height),
            padding: UiRect::axes(Val::Px(4.0), Val::Px(2.0)),
            align_items: AlignItems::Center,
            flex_shrink: 0.0,
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(t.radius_panel)),
            ..default()
        });
        if part_studio {
            commands
                .entity(toolbar)
                .insert(cadrs_ui::ToolbarTabs { active: tab });
            commands
                .entity(lead)
                .with_children(|tb| sketch_button(tb, &t, set));
            commands.entity(tab_row).with_child(cadrs_ui::toolbar_tabs(
                "toolbar-tabs",
                toolbar,
                shown,
                tab,
                &t,
            ));
        } else {
            commands.entity(toolbar).remove::<cadrs_ui::ToolbarTabs>();
        }
        // The search box, after the tabs of a Part Studio (its sketches too) and an Assembly.
        if let Some((_, kind, _)) = new_toolbar
            && area_of(kind).is_none()
            && matches!(kind, TabKind::PartStudio | TabKind::Assembly)
        {
            commands
                .entity(tab_row)
                .with_children(|tb| search_tools(tb, &t));
        }
        match new_toolbar {
            Some((_, kind, _)) if area_of(kind).is_some() => {
                if let Some(area) = area_of(kind) {
                    commands
                        .entity(toolbar)
                        .with_children(|tb| (area.toolbar)(tb, &t));
                }
            }
            Some((_, TabKind::Assembly, _)) => {
                commands
                    .entity(toolbar)
                    .with_children(|tb| assembly_toolbar(tb, &t));
            }
            // An area's (above): empty in a build without it.
            Some((
                _,
                TabKind::CamStudio
                | TabKind::Drawing
                | TabKind::PcbStudio
                | TabKind::Render
                | TabKind::VariableStudio,
                _,
            )) => {}
            Some((_, TabKind::PartStudio, ToolbarSet::Sketch)) => {
                commands
                    .entity(toolbar)
                    .with_children(|tb| crate::sketch::sketch_toolbar(tb, &t));
            }
            Some((_, TabKind::PartStudio, ToolbarSet::Sketch3d)) => {
                commands
                    .entity(toolbar)
                    .with_children(|tb| crate::sketch3d_mode::toolbar(tb, &t));
            }
            Some((_, TabKind::PartStudio, ToolbarSet::Model)) => {
                commands
                    .entity(toolbar)
                    .with_children(|tb| part_studio_toolbar(tb, &t));
            }
            None => {}
        }
    }
    if new == snapshot.element {
        return;
    }
    snapshot.element = new.clone();
    let Some((eid, name, kind)) = new else {
        return;
    };
    commands.entity(panel).despawn_children();
    if let Some(area) = area_of(kind) {
        if let Some(p) = area.panel {
            commands
                .entity(panel)
                .with_children(|parent| (p.fill)(parent, &t));
        }
    } else if kind == TabKind::Drawing || kind == TabKind::VariableStudio {
        // The feature panel is hidden on a drawing (the Sheets flyout takes its place) and on
        // a Variable Studio (its table fills the tab).
    } else if kind == TabKind::CamStudio || kind == TabKind::Render {
        // An area's (above): empty in a build without it.
    } else if kind == TabKind::Assembly {
        commands
            .entity(panel)
            .with_children(|p| instance_list(p, &t, &name));
    } else {
        let (id, height) = (eid, split.0.get(&eid).copied());
        commands
            .entity(panel)
            .with_children(|p| feature_list(p, &t, id, height));
    }
}

/// How far undo may go: not below the insertion of the sketch or extrude whose dialog is open.
pub fn undo_floor(
    sketch: Option<&SketchSession>,
    extrude: Option<&crate::extrude::ExtrudeSession>,
) -> usize {
    sketch
        .map(|s| s.undo_floor())
        .max(extrude.map(|s| s.undo_floor()))
        .unwrap_or(0)
}

/// Whether there is a step to undo (not the insertion of the sketch whose dialog is open) and
/// one to redo: Search tools' Undo and Redo ([`crate::search_tools`]).
pub(crate) fn can_undo_redo(world: &World) -> (bool, bool) {
    let floor = undo_floor(
        world.get_resource::<SketchSession>(),
        world.get_resource::<crate::extrude::ExtrudeSession>(),
    );
    world
        .get_resource::<ActiveDocument>()
        .map(|d| (d.history.undo_len() > floor, d.history.can_redo()))
        .unwrap_or((false, false))
}

/// Undo, unless it would undo the insertion of the sketch whose dialog is open.
pub(crate) fn undo_step(world: &mut World) {
    let floor = undo_floor(
        world.get_resource::<SketchSession>(),
        world.get_resource::<crate::extrude::ExtrudeSession>(),
    );
    if let Some(mut d) = world.get_resource_mut::<ActiveDocument>()
        && d.history.undo_len() > floor
        && d.undo().is_some()
    {
        cadrs_ui::close_transient_toasts(world);
    }
}

pub(crate) fn redo_step(world: &mut World) {
    if let Some(mut d) = world.get_resource_mut::<ActiveDocument>()
        && d.redo().is_some()
    {
        cadrs_ui::close_transient_toasts(world);
    }
}

/// The toolbar's "Search tools…" box.
#[derive(Component)]
struct SearchTools;

/// A text or border colour of the search box as built, restored when it is enabled again.
#[derive(Component, Clone, Copy)]
struct EnabledColor(Color);

/// While the sketch dialog waits for a plane, the search box is greyed out with the sketch
/// tools (`screens/07`: text about #cecece on an almost white box).
#[allow(clippy::type_complexity)]
fn sync_search_tools(
    session: Option<Res<SketchSession>>,
    theme: Res<Theme>,
    mut q_root: Query<(Entity, &mut BackgroundColor), With<SearchTools>>,
    q_children: Query<&Children>,
    mut q_text: Query<(
        &mut TextColor,
        Option<&EnabledColor>,
        Option<&cadrs_ui::Mapped<TextColor>>,
    )>,
    mut q_border: Query<
        (
            &mut BorderColor,
            Option<&EnabledColor>,
            Option<&cadrs_ui::Mapped<BorderColor>>,
        ),
        Without<TextColor>,
    >,
    mut commands: Commands,
) {
    let disabled = session.as_ref().is_some_and(|s| s.waiting_for_plane);
    let grey = Color::srgb_u8(0xce, 0xce, 0xce);
    for (root, mut bg) in &mut q_root {
        let want = if disabled {
            Color::srgb_u8(0xfc, 0xfc, 0xfc)
        } else {
            theme.search_background
        };
        bg.set_if_neq(BackgroundColor(want));
        for e in q_children.iter_descendants(root) {
            // As built: in light, even while the dark scheme shows it mapped.
            if let Ok((mut c, orig, mapped)) = q_text.get_mut(e) {
                let base = orig.map_or_else(|| cadrs_ui::authored(&*c, mapped), |o| o.0);
                if orig.is_none() {
                    commands.entity(e).try_insert(EnabledColor(base));
                }
                c.set_if_neq(TextColor(if disabled { grey } else { base }));
            } else if let Ok((mut b, orig, mapped)) = q_border.get_mut(e) {
                let base = orig.map_or_else(|| cadrs_ui::authored(&*b, mapped)[0], |o| o.0);
                if orig.is_none() {
                    commands.entity(e).try_insert(EnabledColor(base));
                }
                let want = if disabled {
                    Color::srgb_u8(0xe4, 0xe4, 0xe4)
                } else {
                    base
                };
                b.set_if_neq(BorderColor::all(want));
            }
        }
    }
}

fn search_tools(tb: &mut ChildSpawnerCommands, t: &Theme) {
    // A tab of its own at the row's right end, as the toolbar's tabs are: glass, open below.
    tb.spawn((
        Name::new("search-tools-tab"),
        Node {
            margin: UiRect::left(Val::Auto),
            padding: UiRect::new(Val::Px(2.0), Val::Px(2.0), Val::Px(2.0), Val::ZERO),
            border: UiRect::new(Val::Px(1.0), Val::Px(1.0), Val::Px(1.0), Val::ZERO),
            border_radius: BorderRadius::top(Val::Px(t.radius_panel)),
            flex_shrink: 0.0,
            ..default()
        },
        cadrs_ui::glass::Glass::panel(),
    ))
    .with_children(|tab| {
        tab.spawn((
            Name::new("search-tools"),
            Node {
                height: Val::Px(22.0),
                width: Val::Px(166.0),
                padding: UiRect::horizontal(Val::Px(8.0)),
                align_items: AlignItems::Center,
                column_gap: Val::Px(3.0),
                border_radius: BorderRadius::all(Val::Px(t.radius)),
                ..default()
            },
            BackgroundColor(t.search_background),
            SearchTools,
            Tooltip::new(tr("shell-doc-search-tools-tooltip")),
        ))
        .with_children(|s| {
            s.spawn((
                t.text(
                    tr("shell-search-placeholder"),
                    t.font_sm,
                    FontWeight::MEDIUM,
                    t.tool_foreground,
                ),
                Translated("shell-search-placeholder"),
                Node {
                    margin: UiRect::right(Val::Px(2.0)),
                    ..default()
                },
                Pickable::IGNORE,
            ));
            s.spawn(Kbd::new("alt/⌥").build(t));
            s.spawn(Kbd::new("c").build(t));
        });
    });
}

/// The name of the group of tools that follow, `toolbar-group-<name>`: a toolbar with labels
/// shows it under the group's first `featured` tools, with the menu of them all.
pub(crate) fn tool_group(tb: &mut ChildSpawnerCommands, t: &Theme, name: &str, featured: usize) {
    let key = format!("toolbar-group-{name}");
    let label = tr(&key);
    tb.spawn(cadrs_ui::toolbar_group(key, label, featured, t));
}

/// Which of a Part Studio's toolbars shows: its features', a sketch's tools, a 3D sketch's.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolbarSet {
    #[default]
    Model,
    Sketch,
    Sketch3d,
}

impl ToolbarSet {
    /// Its built-in tabs, in order: a tab's place here is its section's index.
    fn tabs(self) -> &'static [&'static str] {
        match self {
            ToolbarSet::Model => &PART_STUDIO_TABS,
            ToolbarSet::Sketch => &["sketch-draw", "sketch-modify", "sketch-constrain"],
            ToolbarSet::Sketch3d => &["sketch3d-curves", "sketch3d-edit"],
        }
    }
}

/// The toolbar that shows and each toolbar's tab, kept while the toolbar is built anew (another
/// tab of the document, a sketch).
#[derive(Resource, Debug, Default, Clone, Copy)]
struct ToolbarTab {
    set: ToolbarSet,
    active: [usize; 3],
}

impl ToolbarTab {
    fn pick(&mut self, tab: usize) {
        self.active[self.set as usize] = tab;
    }
}

/// The Part Studio toolbar's built-in tabs, in order: a tab's place here is its section's index.
const PART_STUDIO_TABS: [&str; 5] = ["model", "surface", "insert", "sheet-metal", "weldments"];

/// The Part Studio toolbar's tabs as the user arranged them, saved beside the preferences.
#[derive(Resource, Debug, Default, Clone)]
struct ArrangedTabs(cadrs_core::toolbar_tabs::ToolbarTabs);

/// Every tab of a toolbar, in the order they show: its section's index, its id and its label.
fn all_tabs(
    arranged: &cadrs_core::toolbar_tabs::ToolbarTabs,
    set: ToolbarSet,
) -> Vec<(usize, String, String)> {
    let built_in = set
        .tabs()
        .iter()
        .enumerate()
        .filter(|(_, tab)| !arranged.is_deleted(tab))
        .map(|(i, tab)| {
            let name = arranged
                .name_of(tab)
                .map_or_else(|| tr(&format!("toolbar-tab-{tab}")), str::to_string);
            (i, tab.to_string(), name)
        });
    // (The user's own tabs are the features' toolbar's.)
    let custom = arranged
        .custom
        .iter()
        .filter(|_| set == ToolbarSet::Model)
        .enumerate()
        .map(|(i, tab)| (set.tabs().len() + i, tab.key(), tab.name.clone()));
    let mut tabs: Vec<_> = built_in.chain(custom).collect();
    let order = arranged.ordered(tabs.iter().map(|(_, key, _)| key.clone()).collect());
    tabs.sort_by_key(|(_, key, _)| order.iter().position(|k| k == key));
    tabs
}

/// The id of the tab that shows section `index`.
fn tab_key(world: &World, index: usize) -> Option<String> {
    let set = world.resource::<ToolbarTab>().set;
    all_tabs(&world.resource::<ArrangedTabs>().0, set)
        .into_iter()
        .find(|(i, ..)| *i == index)
        .map(|(_, key, _)| key)
}

/// The tabs the toolbar shows.
fn shown_tabs(
    arranged: &cadrs_core::toolbar_tabs::ToolbarTabs,
    set: ToolbarSet,
) -> Vec<(usize, String, String)> {
    all_tabs(arranged, set)
        .into_iter()
        .filter(|(_, key, _)| !arranged.is_hidden(key))
        .collect()
}

fn load_arranged_tabs(store: Option<Res<DocumentStore>>, mut arranged: ResMut<ArrangedTabs>) {
    if let Some(store) = store {
        arranged.0 = cadrs_core::toolbar_tabs::ToolbarTabs::load(store.0.root());
    }
}

/// Changes the arrangement of the tabs and saves it.
fn arrange_tabs(
    world: &mut World,
    change: impl FnOnce(&mut cadrs_core::toolbar_tabs::ToolbarTabs),
) {
    change(&mut world.resource_mut::<ArrangedTabs>().0);
    let arranged = world.resource::<ArrangedTabs>().0.clone();
    if let Some(store) = world.get_resource::<DocumentStore>()
        && let Err(e) = arranged.save(store.0.root())
    {
        warn!("cannot save the toolbar's tabs: {e}");
    }
}

/// The menu of the + after the toolbar's tabs: Create tab, every tab with a tick while it shows
/// (a click hides or shows it) and a × that deletes it, and Reset toolbar to default.
fn open_tabs_menu(
    ev: On<cadrs_ui::HoverMenuRequested>,
    names: Query<&Name>,
    q: Query<(&ComputedNode, &UiGlobalTransform)>,
    arranged: Res<ArrangedTabs>,
    toolbar_tab: Res<ToolbarTab>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    if names.get(ev.entity).map(Name::as_str) != Ok("toolbar-tabs-add") {
        return;
    }
    let set = toolbar_tab.set;
    let at = q.get(ev.entity).map_or(Vec2::ZERO, |(n, t)| {
        let s = n.inverse_scale_factor();
        let size = n.size() * s;
        t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
    });
    let mut menu = Menu::new("toolbar-tabs-menu").min_width(210.0);
    if set == ToolbarSet::Model {
        menu = menu
            .item(MenuItem::new("toolbar-tabs-create", tr("toolbar-tabs-create")).icon("plus"))
            .separator();
    }
    for (_, key, label) in all_tabs(&arranged.0, set) {
        menu = menu.item(
            MenuItem::new(format!("toolbar-tabs-show-{key}"), label)
                .checked(!arranged.0.is_hidden(&key))
                .action(
                    format!("toolbar-tabs-delete-{key}"),
                    "close",
                    tr("toolbar-tabs-delete"),
                ),
        );
    }
    menu = menu.separator().item(MenuItem::new(
        "toolbar-tabs-reset",
        tr("toolbar-tabs-reset"),
    ));
    let anchor = cadrs_ui::open_hover_menu(&mut commands, ev.entity, at, menu.build(&theme));
    commands
        .entity(anchor)
        .observe(|ev: On<MenuAction>, mut commands: Commands| {
            let item = ev.item.clone();
            commands.queue(move |world: &mut World| {
                if item == "toolbar-tabs-create" {
                    arrange_tabs(world, |tabs| {
                        tabs.create(&tr("toolbar-tabs-new-name"));
                    });
                    // The new tab is the one shown.
                    let last = PART_STUDIO_TABS.len()
                        + world.resource::<ArrangedTabs>().0.custom.len()
                        - 1;
                    world.resource_mut::<ToolbarTab>().pick(last);
                } else if item == "toolbar-tabs-reset" {
                    arrange_tabs(world, |tabs| *tabs = default());
                    world.resource_mut::<ToolbarTab>().pick(0);
                } else if let Some(key) = item.strip_prefix("toolbar-tabs-show-") {
                    arrange_tabs(world, |tabs| tabs.toggle_hidden(key));
                } else if let Some(key) = item.strip_prefix("toolbar-tabs-delete-") {
                    // (The tabs after a deleted one of the user's move up a section.)
                    arrange_tabs(world, |tabs| tabs.delete(key));
                    world.resource_mut::<ToolbarTab>().pick(0);
                }
            });
        });
}

fn part_studio_toolbar(tb: &mut ChildSpawnerCommands, t: &Theme) {
    // P3G.2 (ER4.3): shown when the document references versions.
    crate::reference_manager::update_all_button(tb, t);
    // A tab's groups: (name, how many of its tools a toolbar with labels shows, the others
    // being in the group's menu, and its tools).
    // A tool: (name, icon, whether it has a menu: its corner is marked, tooltip.)
    type Tool = (&'static str, &'static str, bool, &'static str);
    type Group = (&'static str, usize, &'static [Tool]);
    // Each tool is in one tab, for the kind of part it is used on: without labels there are
    // no tabs, and the toolbar shows them all in this order.
    let tabs: [(&str, &[Group]); PART_STUDIO_TABS.len()] = [
        (
            "model",
            &[
                (
                    "create",
                    3,
                    &[
                        ("extrude", "extrude", false, "shell-tool-extrude"),
                        ("revolve", "revolve", false, "shell-tool-revolve"),
                        ("hole", "hole", false, "shell-tool-hole"),
                        ("rib", "rib", false, "shell-tool-rib"),
                    ],
                ),
                (
                    "modify",
                    4,
                    &[
                        ("fillet", "fillet", false, "shell-tool-fillet"),
                        ("chamfer", "chamfer", false, "shell-tool-chamfer"),
                        ("shell", "shell", false, "shell-tool-shell"),
                        ("move-face", "offset", true, "shell-tool-direct-edit"),
                        // A thread is cut or tapped into a part, so it modifies it.
                        ("thread", "thread", false, "shell-tool-thread"),
                        ("draft", "draft", false, "shell-tool-draft"),
                        ("dome", "dome", false, "shell-tool-dome"),
                        ("wrap", "wrap", false, "shell-tool-wrap"),
                        ("gear", "gear", false, "shell-tool-gear"),
                    ],
                ),
                (
                    "arrange",
                    3,
                    &[
                        ("transform", "transform", false, "shell-tool-transform"),
                        ("mirror", "mirror", false, "shell-tool-mirror"),
                        (
                            "pattern",
                            "linear-pattern",
                            true,
                            "shell-tool-linear-pattern",
                        ),
                        ("boolean", "boolean", false, "shell-tool-boolean"),
                        ("split", "split", false, "shell-tool-split"),
                        (
                            "composite-part",
                            "composite-part",
                            false,
                            "shell-tool-composite-part",
                        ),
                        (
                            "publish-geometry",
                            "publish-geometry",
                            false,
                            "shell-tool-publish-geometry",
                        ),
                    ],
                ),
                (
                    "configure",
                    2,
                    &[("variable", "variables", false, "shell-tool-variable")],
                ),
                (
                    "construct",
                    2,
                    &[
                        ("plane", "plane", false, "common-plane"),
                        (
                            "mate-connector",
                            "mate-connector",
                            false,
                            "common-mate-connector",
                        ),
                    ],
                ),
            ],
        ),
        (
            "surface",
            &[(
                "create",
                4,
                &[
                    ("loft", "loft", false, "shell-tool-loft"),
                    ("sweep", "sweep", false, "shell-tool-sweep"),
                    // Thicken, and in its menu Fill, Enclose and Helix.
                    ("thicken", "thicken", true, "shell-tool-thicken"),
                ],
            )],
        ),
        (
            "insert",
            &[
                (
                    "insert",
                    3,
                    &[
                        ("import", "file-import", false, "shell-tool-import"),
                        ("derived", "link", false, "shell-tool-derived"),
                    ],
                ),
                (
                    "custom",
                    2,
                    &[(
                        "custom-feature",
                        "custom-feature",
                        false,
                        "shell-tool-custom-features",
                    )],
                ),
            ],
        ),
        // P3I.2 (X1): the sheet metal tools.
        (
            "sheet-metal",
            &[(
                "sheet-metal",
                4,
                &[(
                    "sheet-metal-model",
                    "sheet-metal-model",
                    true,
                    "shell-tool-sheet-metal-model",
                )],
            )],
        ),
        (
            "weldments",
            &[
                (
                    "create",
                    4,
                    &[("frame", "frame", false, "shell-tool-frame")],
                ),
                (
                    "modify",
                    4,
                    &[
                        ("frame-trim", "frame-trim", false, "shell-tool-frame-trim"),
                        (
                            "cut-list-feature",
                            "cut-list-feature",
                            false,
                            "shell-tool-cut-list",
                        ),
                    ],
                ),
            ],
        ),
    ];
    let groups = tabs.iter().enumerate().flat_map(|(i, (tab, groups))| {
        groups
            .iter()
            .enumerate()
            .map(move |(g, group)| (i, *tab, g, group))
    });
    for (tab_index, tab, group_index, (group_name, featured, group)) in groups {
        if group_index == 0 {
            tb.spawn(cadrs_ui::toolbar_section(tab_index, t));
        } else {
            tb.spawn(toolbar_separator(t));
        }
        // (Its name says its tab too: Model and Surface both have a Create.)
        tb.spawn(cadrs_ui::toolbar_group(
            format!("toolbar-group-{tab}-{group_name}"),
            tr(&format!("toolbar-group-{group_name}")),
            *featured,
            t,
        ));
        for (name, icon_name, dropdown, tip) in group.iter() {
            if *name == "fillet" || *name == "chamfer" {
                let kind = if *name == "fillet" {
                    crate::applied::AppliedKind::Fillet
                } else {
                    crate::applied::AppliedKind::Chamfer
                };
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(move |_: On<Activate>, mut commands: Commands| {
                        commands.queue(move |world: &mut World| {
                            crate::applied::begin(world, kind);
                        });
                    }),
                ));
                continue;
            }
            if *name == "extrude" {
                // M9: Extrude works.
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::extrude::begin_extrude);
                    }),
                ));
                continue;
            }
            if *name == "custom-feature" {
                // #476: a Derived of the Part Studio that defines the feature, merged with parts.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .tooltip(tr(tip))
                        .caption(tr("toolbar-tool-custom-feature"))
                        .build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::derived_ui::begin_custom);
                    }),
                ));
                continue;
            }
            if *name == "revolve" {
                // P3.4: Revolve works.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(*dropdown)
                        .tooltip(tr(tip))
                        .build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::revolve::begin_revolve);
                    }),
                ));
                continue;
            }
            if *name == "pattern" {
                // P3.8: Linear, Circular and Curve pattern, from its menu (PS22.1).
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(true)
                        .tooltip(tr("shell-tool-patterns"))
                        .caption(tr("toolbar-tool-pattern"))
                        .build(t),
                    // The toolbar clips its children: the menu opens at the button's lower left
                    // corner, on its own anchor, which gets the chosen item.
                    // Its menu opens as the pointer comes over it, or on a click.
                    cadrs_ui::HoverMenu,
                    cadrs_ui::HoverMenuOnly,
                    observe(
                        |a: On<cadrs_ui::HoverMenuRequested>,
                         q: Query<(&ComputedNode, &UiGlobalTransform)>,
                         theme: Res<Theme>,
                         mut commands: Commands| {
                            let at = q.get(a.entity).map_or(Vec2::ZERO, |(n, t)| {
                                let s = n.inverse_scale_factor();
                                let size = n.size() * s;
                                t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
                            });
                            let anchor = cadrs_ui::open_hover_menu(
                                &mut commands,
                                a.entity,
                                at,
                                pattern_menu().build(&theme),
                            );
                            // (As an item of the menu picked in the group's menu comes.)
                            let button = a.entity;
                            commands.entity(anchor).observe(
                                move |ev: On<MenuAction>, mut commands: Commands| {
                                    commands.trigger(cadrs_ui::ToolMenuPick {
                                        entity: button,
                                        item: ev.item.clone(),
                                    });
                                },
                            );
                        },
                    ),
                    cadrs_ui::ToolSubmenu(pattern_menu),
                    observe(|ev: On<cadrs_ui::ToolMenuPick>, mut commands: Commands| {
                        let kind = match ev.item.as_str() {
                            "pattern-menu-linear" => cadrs_core::pattern::PatternKind::Linear,
                            "pattern-menu-circular" => cadrs_core::pattern::PatternKind::Circular,
                            "pattern-menu-curve" => cadrs_core::pattern::PatternKind::Curve,
                            _ => return,
                        };
                        commands.queue(move |world: &mut World| {
                            crate::applied::begin(world, crate::applied::AppliedKind::Pattern(kind))
                        });
                    }),
                ));
                continue;
            }
            if *name == "sheet-metal-model" {
                // P3I.2 (X1): the button starts a Sheet metal model; its ▾ lists the other
                // sheet metal tools in Onshape's order.
                // (One cell of the toolbar's rows: the ▾ stays beside its button.)
                tb.spawn((
                    Name::new("sheet-metal-tools"),
                    Node {
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|tb| {
                    tb.spawn((
                        ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                        observe(|_: On<Activate>, mut commands: Commands| {
                            commands.queue(|world: &mut World| {
                                crate::applied::begin(
                                    world,
                                    crate::applied::AppliedKind::SheetMetal,
                                )
                            });
                        }),
                    ));
                    tb.spawn((
                        cadrs_ui::IconButton::new("sheet-metal-model-caret", "chevron-down")
                            .icon_size(14.0)
                            .build(t),
                        // Its menu opens as the pointer comes over it, or on a click.
                        cadrs_ui::HoverMenu,
                        cadrs_ui::HoverMenuOnly,
                        observe(
                            |a: On<cadrs_ui::HoverMenuRequested>,
                             q: Query<(&ComputedNode, &UiGlobalTransform)>,
                             theme: Res<Theme>,
                             mut commands: Commands| {
                                let at = q.get(a.entity).map_or(Vec2::ZERO, |(n, t)| {
                                    let s = n.inverse_scale_factor();
                                    let size = n.size() * s;
                                    // Under the Sheet metal model button, to its left.
                                    t.translation * s
                                        + Vec2::new(-size.x / 2.0 - 32.0, size.y / 2.0 + 2.0)
                                });
                                let anchor = cadrs_ui::open_hover_menu(
                                    &mut commands,
                                    a.entity,
                                    at,
                                    sheet_metal_menu().build(&theme),
                                );
                                // P3I.4, P3I.5, P3I.9: the built tools start their features.
                                commands.entity(anchor).observe(
                                    |ev: On<MenuAction>, mut commands: Commands| {
                                        let item = ev.item.to_string();
                                        commands.queue(move |world: &mut World| {
                                            crate::sheetmetal_ui::start_tool(world, &item);
                                        });
                                    },
                                );
                            },
                        ),
                    ))
                    .entry::<Node>()
                    .and_modify(|mut n| {
                        n.width = Val::Px(16.0);
                        n.height = Val::Px(32.0);
                        n.margin = UiRect::left(Val::Px(-3.0));
                    });
                });
                continue;
            }
            if *name == "thicken" {
                // Thicken, and from its menu Fill and Helix (the surfacing and curve tools).
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(true)
                        .tooltip(tr("shell-tool-surfacing"))
                        .caption(tr("shell-tool-thicken"))
                        .build(t),
                    // Its menu opens as the pointer comes over it, or on a click.
                    cadrs_ui::HoverMenu,
                    cadrs_ui::HoverMenuOnly,
                    observe(
                        |a: On<cadrs_ui::HoverMenuRequested>,
                         q: Query<(&ComputedNode, &UiGlobalTransform)>,
                         theme: Res<Theme>,
                         mut commands: Commands| {
                            let at = q.get(a.entity).map_or(Vec2::ZERO, |(n, t)| {
                                let s = n.inverse_scale_factor();
                                let size = n.size() * s;
                                t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
                            });
                            let anchor = cadrs_ui::open_hover_menu(
                                &mut commands,
                                a.entity,
                                at,
                                surfacing_menu().build(&theme),
                            );
                            // (As an item of the menu picked in the group's menu comes.)
                            let button = a.entity;
                            commands.entity(anchor).observe(
                                move |ev: On<MenuAction>, mut commands: Commands| {
                                    commands.trigger(cadrs_ui::ToolMenuPick {
                                        entity: button,
                                        item: ev.item.clone(),
                                    });
                                },
                            );
                        },
                    ),
                    cadrs_ui::ToolSubmenu(surfacing_menu),
                    observe(|ev: On<cadrs_ui::ToolMenuPick>, mut commands: Commands| {
                        let kind = match ev.item.as_str() {
                            "surfacing-menu-thicken" => crate::applied::AppliedKind::Thicken,
                            "surfacing-menu-fill" => crate::applied::AppliedKind::Fill,
                            "surfacing-menu-enclose" => crate::applied::AppliedKind::Enclose,
                            "surfacing-menu-helix" => crate::applied::AppliedKind::Helix,
                            _ => return,
                        };
                        commands.queue(move |world: &mut World| crate::applied::begin(world, kind));
                    }),
                ));
                continue;
            }
            if *name == "move-face" {
                // The direct edits: Move face, and from its menu Delete face and Simplify.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(true)
                        .tooltip(tr(tip))
                        .caption(tr("shell-tool-move-face"))
                        .build(t),
                    // Its menu opens as the pointer comes over it, or on a click.
                    cadrs_ui::HoverMenu,
                    cadrs_ui::HoverMenuOnly,
                    observe(
                        |a: On<cadrs_ui::HoverMenuRequested>,
                         q: Query<(&ComputedNode, &UiGlobalTransform)>,
                         theme: Res<Theme>,
                         mut commands: Commands| {
                            let at = q.get(a.entity).map_or(Vec2::ZERO, |(n, t)| {
                                let s = n.inverse_scale_factor();
                                let size = n.size() * s;
                                t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
                            });
                            let anchor = cadrs_ui::open_hover_menu(
                                &mut commands,
                                a.entity,
                                at,
                                direct_edit_menu().build(&theme),
                            );
                            // (As an item of the menu picked in the group's menu comes.)
                            let button = a.entity;
                            commands.entity(anchor).observe(
                                move |ev: On<MenuAction>, mut commands: Commands| {
                                    commands.trigger(cadrs_ui::ToolMenuPick {
                                        entity: button,
                                        item: ev.item.clone(),
                                    });
                                },
                            );
                        },
                    ),
                    cadrs_ui::ToolSubmenu(direct_edit_menu),
                    observe(|ev: On<cadrs_ui::ToolMenuPick>, mut commands: Commands| {
                        use cadrs_core::direct_edit::DirectEditKind;
                        let kind = match ev.item.as_str() {
                            "direct-edit-menu-move-face" => DirectEditKind::MoveFace,
                            "direct-edit-menu-delete-face" => DirectEditKind::DeleteFace,
                            "direct-edit-menu-simplify" => DirectEditKind::Simplify,
                            _ => return,
                        };
                        commands.queue(move |world: &mut World| {
                            crate::applied::begin(
                                world,
                                crate::applied::AppliedKind::DirectEdit(kind),
                            )
                        });
                    }),
                ));
                continue;
            }
            if let Some(kind) = crate::applied_dialog::toolbar_kind(name) {
                // P3.6: Fillet, Chamfer, Shell and Hole.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(*dropdown)
                        .tooltip(tr(tip))
                        .build(t),
                    observe(move |_: On<Activate>, mut commands: Commands| {
                        commands.queue(move |world: &mut World| crate::applied::begin(world, kind));
                    }),
                ));
                continue;
            }
            if *name == "frame-trim" || *name == "cut-list-feature" {
                let begin: fn(&mut World) = if *name == "frame-trim" {
                    crate::composite_ui::begin_frame_trim
                } else {
                    crate::composite_ui::begin_cut_list
                };
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(move |_: On<Activate>, mut commands: Commands| {
                        commands.queue(begin);
                    }),
                ));
                continue;
            }
            if *name == "composite-part" {
                // P3H.6 (PCB7.9): Composite part.
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::composite_ui::begin);
                    }),
                ));
                continue;
            }
            if *name == "variable" {
                // P3F.4: the Variable feature.
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::variables_ui::begin_variable);
                    }),
                ));
                continue;
            }
            if *name == "import" || *name == "derived" {
                // Onshape import: Import and Derived.
                let derived = *name == "derived";
                tb.spawn((
                    ToolButton::new(*name, *icon_name).tooltip(tr(tip)).build(t),
                    observe(move |_: On<Activate>, mut commands: Commands| {
                        if derived {
                            commands.queue(crate::derived_ui::begin_derived);
                        } else {
                            commands.queue(crate::import_dialog::begin_import);
                        }
                    }),
                ));
                continue;
            }
            if *name == "boolean" {
                // P3.3: the Boolean feature.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(*dropdown)
                        .tooltip(tr(tip))
                        .build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(crate::boolean::begin_boolean);
                    }),
                ));
                continue;
            }
            tb.spawn(
                ToolButton::new(*name, *icon_name)
                    .dropdown(*dropdown)
                    .disabled(true)
                    .tooltip(tr(tip))
                    .build(t),
            );
        }
    }
}

/// Sketch and 3D sketch in one button. Its click starts a sketch; hovering it opens its menu,
/// where 3D sketch is. (No tooltip: the menu under the pointer names both.) While a sketch or a
/// 3D sketch is edited it is lit, and its click accepts the sketch.
fn sketch_button(tb: &mut ChildSpawnerCommands, t: &Theme, set: ToolbarSet) {
    let on = set != ToolbarSet::Model;
    let (icon, label) = match set {
        ToolbarSet::Sketch3d => ("sketch-3d", tr("shell-tool-sketch-3d")),
        _ => ("sketch", tr("common-sketch")),
    };
    let mut tool = ToolButton::new("sketch", icon)
        .label(label)
        .shortcut("Shift+S")
        .icon_size(18.0)
        .dropdown(!on)
        .selected(on)
        .lit(on);
    // (Off, the menu under the pointer names it.)
    tool = match set {
        ToolbarSet::Model => tool,
        ToolbarSet::Sketch => tool.tooltip(tr("shell-tool-sketch")),
        ToolbarSet::Sketch3d => tool.tooltip(tr("shell-tool-sketch-3d")),
    };
    let mut button = tb.spawn((
        tool.build(t),
        // As tall as the toolbar's rows together.
        cadrs_ui::ToolbarSpan {
            inset: 0.0,
            stack: true,
        },
        observe(move |_: On<Activate>, mut commands: Commands| {
            commands.queue(move |world: &mut World| {
                cadrs_ui::close_all_menus(world);
                match set {
                    ToolbarSet::Model => crate::sketch::begin_sketch(world),
                    ToolbarSet::Sketch => crate::sketch::accept_sketch(world),
                    ToolbarSet::Sketch3d => crate::applied::accept(world),
                }
            });
        }),
    ));
    if on {
        return;
    }
    button.insert((
        cadrs_ui::HoverMenu,
        observe(
            |ev: On<cadrs_ui::HoverMenuRequested>,
             q: Query<(&ComputedNode, &UiGlobalTransform)>,
             theme: Res<Theme>,
             mut commands: Commands| {
                let at = q.get(ev.entity).map_or(Vec2::ZERO, |(n, t)| {
                    let s = n.inverse_scale_factor();
                    let size = n.size() * s;
                    t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
                });
                let menu = Menu::new("sketch-menu")
                    .min_width(150.0)
                    .item(
                        MenuItem::new("sketch-menu-sketch", tr("shell-tool-sketch")).icon("sketch"),
                    )
                    .item(
                        MenuItem::new("sketch-menu-sketch-3d", tr("shell-tool-sketch-3d"))
                            .icon("sketch-3d"),
                    );
                let anchor =
                    cadrs_ui::open_hover_menu(&mut commands, ev.entity, at, menu.build(&theme));
                commands
                    .entity(anchor)
                    .observe(
                        |ev: On<MenuAction>, mut commands: Commands| match ev.item.as_str() {
                            "sketch-menu-sketch" => commands.queue(crate::sketch::begin_sketch),
                            "sketch-menu-sketch-3d" => commands.queue(|world: &mut World| {
                                crate::applied::begin(world, crate::applied::AppliedKind::Sketch3d)
                            }),
                            _ => {}
                        },
                    );
            },
        ),
    ));
}

/// The Thicken button's menu: Thicken, Fill, Enclose and Helix (cadrs_icons has no fill or helix
/// icon yet).
fn surfacing_menu() -> Menu {
    Menu::new("surfacing-menu")
        .min_width(160.0)
        .item(MenuItem::new("surfacing-menu-thicken", tr("shell-tool-thicken")).icon("thicken"))
        .item(MenuItem::new("surfacing-menu-fill", tr("shell-tool-fill")).icon("surface"))
        .item(MenuItem::new("surfacing-menu-enclose", tr("shell-tool-enclose")).icon("enclose"))
        .item(MenuItem::new("surfacing-menu-helix", tr("shell-tool-helix")).icon("thread"))
}

/// The Move face button's menu: the direct edits (cadrs_icons has no move face, delete face or
/// simplify icon yet: offset, delete and surface stand in).
fn direct_edit_menu() -> Menu {
    Menu::new("direct-edit-menu")
        .min_width(160.0)
        .item(
            MenuItem::new("direct-edit-menu-move-face", tr("shell-tool-move-face")).icon("offset"),
        )
        .item(
            MenuItem::new("direct-edit-menu-delete-face", tr("shell-tool-delete-face"))
                .icon("delete"),
        )
        .item(MenuItem::new("direct-edit-menu-simplify", tr("shell-tool-simplify")).icon("surface"))
}

/// The Sheet metal model button's ▾ (P3I.2, X1): the other sheet metal tools in Onshape's order,
/// greyed until they are built.
fn sheet_metal_menu() -> Menu {
    let mut m = Menu::new("sheet-metal-menu").min_width(220.0);
    for (name, label, icon) in crate::sheetmetal_ui::OTHER_TOOLS {
        m = m.item(
            MenuItem::new(
                format!(
                    "sheet-metal-menu-{}",
                    name.trim_start_matches("sheet-metal-")
                ),
                crate::sheetmetal_ui::tool_label(name, label),
            )
            .icon(icon)
            .disabled(!crate::sheetmetal_ui::tool_built(name)),
        );
    }
    m
}

/// The pattern button's menu (PS22.1): Mirror has its own button, as in Onshape's toolbar.
fn pattern_menu() -> Menu {
    Menu::new("pattern-menu")
        .min_width(180.0)
        .item(
            MenuItem::new("pattern-menu-linear", tr("shell-tool-linear-pattern"))
                .icon("linear-pattern"),
        )
        .item(
            MenuItem::new("pattern-menu-circular", tr("shell-tool-circular-pattern"))
                .icon("circular-pattern"),
        )
        .item(MenuItem::new("pattern-menu-curve", tr("shell-tool-curve-pattern")).icon("spline"))
}

fn assembly_toolbar(tb: &mut ChildSpawnerCommands, t: &Theme) {
    // P3G.2 (ER4.3): shown when the document references versions.
    crate::reference_manager::update_all_button(tb, t);
    tb.spawn((
        ToolButton::new("insert", "file-import")
            .label(tr("shell-tool-insert"))
            .icon_size(18.0)
            .tooltip(tr("shell-tool-insert-tooltip"))
            .build(t),
        observe(|_: On<Activate>, mut commands: Commands| {
            commands.queue(crate::assembly::insert::open_insert_dialog);
        }),
    ));
    tb.spawn(toolbar_separator(t));
    // About 30 tools in groups, like reference/onshape/assembly_empty/Assemblytoolbar-scrnshot.png.
    let groups: [&[(&str, &str, &str)]; 5] = [
        &[(
            "named-positions",
            "named-positions",
            "shell-doc-named-positions",
        )],
        &[
            ("mate-fastened", "mate-fastened", "shell-tool-mate-fastened"),
            ("mate-revolute", "mate-revolute", "shell-tool-mate-revolute"),
            ("mate-slider", "mate-slider", "shell-tool-mate-slider"),
            ("mate-planar", "mate-planar", "shell-tool-mate-planar"),
            (
                "mate-cylindrical",
                "mate-cylindrical",
                "shell-tool-mate-cylindrical",
            ),
            ("mate-pin-slot", "mate-pin-slot", "shell-tool-mate-pin-slot"),
            ("mate-ball", "mate-ball", "shell-tool-mate-ball"),
            ("mate-parallel", "mate-parallel", "shell-tool-mate-parallel"),
            ("mate-tangent", "mate-tangent", "shell-tool-mate-tangent"),
            ("mate-width", "mate-width", "shell-tool-mate-width"),
        ],
        // P3F.4 (A1.8): Variable, for mate offsets.
        &[
            ("relations", "relations", "shell-tool-relations"),
            ("asm-variable", "variables", "shell-tool-variable"),
        ],
        &[
            ("mate-connector", "mate-connector", "common-mate-connector"),
            ("group", "group", "shell-tool-group"),
            ("replicate", "replicate", "shell-tool-replicate"),
            ("gear-relation", "gear-relation", "shell-tool-gear-relation"),
            ("rack-pinion", "rack-pinion", "shell-tool-rack-pinion"),
            (
                "screw-relation",
                "screw-relation",
                "shell-tool-screw-relation",
            ),
            (
                "linear-relation",
                "linear-relation",
                "shell-tool-linear-relation",
            ),
            (
                "assembly-pattern",
                "linear-pattern",
                "shell-tool-linear-pattern",
            ),
            (
                "circular-pattern",
                "circular-pattern",
                "shell-tool-circular-pattern",
            ),
        ],
        &[
            ("explode", "explode", "shell-tool-explode"),
            ("measure", "measure", "shell-doc-measure"),
            ("section-view", "section-view", "shell-doc-section-view"),
            (
                "display-states",
                "display-states",
                "shell-tool-display-states",
            ),
            (
                "assembly-properties",
                "assembly-properties",
                "shell-props-assembly-title",
            ),
            (
                "assembly-bom",
                "bill-of-materials",
                "common-bill-of-materials",
            ),
        ],
    ];
    // (Named positions stands alone, without a group's name.)
    let group_names = ["", "mates", "relations", "assemble", "inspect"];
    for (i, group) in groups.iter().enumerate() {
        if i > 0 {
            tb.spawn(toolbar_separator(t));
        }
        if !group_names[i].is_empty() {
            tool_group(tb, t, group_names[i], 4);
        }
        for (name, icon_name, tip) in group.iter() {
            if *name == "display-states" {
                // P3H.5 (X9): the Display states ▾ menu holds Create Part Studio in context.
                tb.spawn((
                    ToolButton::new(*name, *icon_name)
                        .dropdown(true)
                        .tooltip(tr("shell-tool-display-states-menu"))
                        .build(t),
                    // Its menu opens as the pointer comes over it, or on a click.
                    cadrs_ui::HoverMenu,
                    cadrs_ui::HoverMenuOnly,
                    observe(
                        |a: On<cadrs_ui::HoverMenuRequested>,
                         q: Query<(&ComputedNode, &UiGlobalTransform)>,
                         theme: Res<Theme>,
                         mut commands: Commands| {
                            let at = q.get(a.entity).map_or(Vec2::ZERO, |(n, t)| {
                                let s = n.inverse_scale_factor();
                                let size = n.size() * s;
                                t.translation * s + Vec2::new(-size.x / 2.0, size.y / 2.0 + 2.0)
                            });
                            let anchor = cadrs_ui::open_hover_menu(
                                &mut commands,
                                a.entity,
                                at,
                                crate::assembly::managed_context::display_states_menu()
                                    .build(&theme),
                            );
                            commands.entity(anchor).observe(
                                |ev: On<MenuAction>, mut commands: Commands| {
                                    let item = ev.item.clone();
                                    commands.queue(move |world: &mut World| {
                                        crate::assembly::managed_context::on_display_states_item(
                                            world, &item,
                                        )
                                    });
                                },
                            );
                        },
                    ),
                ));
                continue;
            }
            // P3B.2, P3B.3: every mate and Group work (their clicks are handled by
            // `crate::assembly::mate_dialog`); the rest wait for their milestones.
            let on = crate::assembly::mate_dialog::toolbar_type(name).is_some()
                || crate::assembly::relation_dialog::toolbar_type(name).is_some()
                || matches!(
                    *name,
                    "group"
                        | "assembly-bom"
                        | "assembly-properties"
                        | "mate-connector"
                        | "replicate"
                        | "named-positions"
                        | "explode"
                        | "relations"
                        | "asm-variable"
                );
            tb.spawn(
                ToolButton::new(*name, *icon_name)
                    .disabled(!on)
                    .tooltip(tr(tip))
                    .build(t),
            );
        }
    }
}

/// A small icon button in a panel header (slightly smaller than toolbar buttons).
fn header_button(
    p: &mut ChildSpawnerCommands,
    name: &'static str,
    icon_name: &'static str,
    tip: &str,
    t: &Theme,
    margin_left: f32,
) {
    p.spawn(
        ToolButton::new(name, icon_name)
            .icon_size(18.0)
            .tooltip(tip)
            .build(t),
    )
    .insert(Node {
        width: Val::Px(24.0),
        height: Val::Px(24.0),
        margin: UiRect::left(Val::Px(margin_left)),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        flex_shrink: 0.0,
        border_radius: BorderRadius::all(Val::Px(t.radius)),
        ..default()
    });
}

/// The feature list's height in each Part Studio tab, once its divider was dragged (kept while
/// the document is open).
#[derive(Resource, Debug, Default, Clone)]
pub struct FeatureSplit(pub std::collections::HashMap<ElementId, f32>);

/// The divider under the feature list, for the Part Studio tab it belongs to.
#[derive(Component, Debug, Clone, Copy)]
struct FeatureSplitter(ElementId);

fn remember_feature_split(
    ev: On<cadrs_ui::SplitterMoved>,
    q: Query<&FeatureSplitter>,
    mut split: ResMut<FeatureSplit>,
) {
    if let Ok(s) = q.get(ev.entity) {
        split.0.insert(s.0, ev.height);
    }
}

fn feature_list(p: &mut ChildSpawnerCommands, t: &Theme, element: ElementId, height: Option<f32>) {
    // Upper pane: features. Its list scrolls on its own below the header, as
    // Onshape's does; the divider under it resizes it (kept per tab).
    let features = p
        .spawn((
            Name::new("features-pane"),
            Node {
                height: height.map_or(Val::Percent(65.0), Val::Px),
                flex_shrink: 0.0,
                flex_direction: FlexDirection::Column,
                overflow: Overflow::clip(),
                ..default()
            },
        ))
        .with_children(|pane| {
            pane.spawn((
                Name::new("features-header"),
                FeaturesHeader,
                Node {
                    height: Val::Px(28.0),
                    flex_shrink: 0.0,
                    padding: UiRect::new(Val::Px(4.0), Val::Px(12.0), Val::ZERO, Val::ZERO),
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|h| {
                h.spawn((
                    Name::new("features-error"),
                    FeatureErrorIcon,
                    cadrs_ui::icon::icon_in(
                        "error-filled",
                        16.0,
                        t.feature_error,
                        Node {
                            // Clear of the corner triangle that hides the panel.
                            margin: UiRect::left(Val::Px(12.0)),
                            display: Display::None,
                            ..default()
                        },
                    ),
                    Tooltip::new(tr("shell-doc-feature-errors")),
                    Pickable::default(),
                ));
                // (The list's buttons keep to the right end.)
                h.spawn(Node {
                    flex_grow: 1.0,
                    ..default()
                });
                header_button(
                    h,
                    "feature-new-folder",
                    "folder-new",
                    &tr("common-new-folder"),
                    t,
                    0.0,
                );
                // The node view (`crate::node_view`) in place of the list.
                header_button(
                    h,
                    "feature-node-view",
                    "node-graph",
                    &tr("node-view-toggle"),
                    t,
                    2.0,
                );
            });
            // P3.9: Show dependencies' legend (hidden until used).
            crate::feature_list::dependency_legend(pane, t);
            pane.spawn((
                Name::new("feature-scroll-frame"),
                Node {
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
            ))
            .with_children(|frame| {
                let list = frame
                    .spawn((
                        Name::new("feature-scroll"),
                        bevy::ui_widgets::ScrollArea,
                        cadrs_ui::scrollbar::ScrollGutter(6.0),
                        Node {
                            flex_grow: 1.0,
                            min_height: Val::Px(0.0),
                            flex_direction: FlexDirection::Column,
                            overflow: Overflow::scroll_y(),
                            ..default()
                        },
                    ))
                    .with_children(|scroll| {
                        // The Default geometry tree.
                        scroll
                            .spawn((
                                Name::new("feature-tree"),
                                Node {
                                    flex_direction: FlexDirection::Column,
                                    flex_shrink: 0.0,
                                    ..default()
                                },
                            ))
                            .with_children(|tree| {
                                tree.spawn((
                                    TreeItem::new(
                                        "feature-default-geometry",
                                        tr("shell-doc-default-geometry"),
                                    )
                                    .disclosure(Some(true))
                                    .left(2.0)
                                    .build(t),
                                    DefaultGeometryRow,
                                ));
                                tree.spawn((
                                    Name::new("default-geometry-children"),
                                    DefaultGeometryChildren,
                                    Node {
                                        flex_direction: FlexDirection::Column,
                                        ..default()
                                    },
                                ))
                                .with_children(|c| {
                                    c.spawn(tree_guide(t, 9.0, 0.0, 94.0));
                                    c.spawn(tree_guide_tick(t));
                                    c.spawn((
                                        TreeItem::new("feature-origin", tr("shell-doc-origin"))
                                            // A 7 px ring with a filled centre (`screens/05c`).
                                            .icon("origin", 12.0)
                                            .icon_color(Color::srgb_u8(0x44, 0x44, 0x44))
                                            .left(22.0)
                                            // Hides and shows the origin in the view.
                                            .toggle(
                                                "feature-origin-visibility",
                                                "visible",
                                                "hidden",
                                                true,
                                            )
                                            .build(t),
                                        PickRow(Pick::Origin),
                                    ));
                                    for k in PlaneKind::ALL {
                                        let lower = k.name().to_lowercase();
                                        c.spawn((
                                            TreeItem::new(
                                                format!("feature-{lower}"),
                                                k.shown_name(),
                                            )
                                            .icon("plane", 16.0)
                                            .left(22.0)
                                            // Show/hide this plane (S1.4); the eye shows on hover.
                                            .toggle(
                                                format!("feature-{lower}-visibility"),
                                                "visible",
                                                "hidden",
                                                true,
                                            )
                                            .build(t),
                                            PickRow(Pick::Plane(k)),
                                        ));
                                    }
                                });
                                // The Part Studio's features (sketches), rebuilt by `rebuild_feature_rows`.
                                tree.spawn((
                                    Name::new("feature-rows"),
                                    FeatureRows,
                                    cadrs_ui::virtual_rows::VirtualRows::new(FEATURE_ROW_PITCH),
                                    Node {
                                        flex_direction: FlexDirection::Column,
                                        ..default()
                                    },
                                ));
                                // The rollback bar is one of the feature rows (P3.9: it can be dragged between them).
                            });
                    })
                    .id();
                frame.spawn(cadrs_ui::vertical_scrollbar(
                    t,
                    "feature-list-scrollbar",
                    list,
                ));
            });
        })
        .id();
    p.spawn((
        cadrs_ui::horizontal_splitter(t, "features-splitter", features, 120.0, 60.0),
        FeatureSplitter(element),
    ));
    // Lower pane: parts, scrolling on its own.
    p.spawn((
        Name::new("parts-pane"),
        Node {
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            padding: UiRect::top(Val::Px(1.0)),
            ..default()
        },
    ))
    .with_children(|pane| {
        let list = pane
            .spawn((
                Name::new("part-rows"),
                PartRows,
                cadrs_ui::virtual_rows::VirtualRows::new(crate::parts_list::PART_ROW_PITCH),
                bevy::ui_widgets::ScrollArea,
                cadrs_ui::scrollbar::ScrollGutter(6.0),
                Node {
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
            ))
            .id();
        pane.spawn(cadrs_ui::vertical_scrollbar(
            t,
            "parts-list-scrollbar",
            list,
        ));
    });
}

/// The container of the Parts list (filled by [`crate::parts_list`]).
#[derive(Component)]
pub struct PartRows;

/// The short horizontal tick at the bottom of Onshape's tree guide line.
fn tree_guide_tick(t: &Theme) -> impl Bundle {
    (
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(9.0),
            top: Val::Px(94.0),
            width: Val::Px(5.0),
            height: Val::Px(1.0),
            ..default()
        },
        BackgroundColor(t.tree_guide),
        Pickable::IGNORE,
    )
}

fn instance_list(p: &mut ChildSpawnerCommands, t: &Theme, assembly_name: &str) {
    // Final regression judge (ex3_structure 24, bom 01): a long list showed no scrollbar and its
    // last row was cut at the tab strip. It scrolls like the feature list now, with the slim
    // scrollbar at its right edge while it overflows.
    p.spawn((
        Name::new("instances-scroll-frame"),
        Node {
            flex_grow: 1.0,
            min_height: Val::Px(0.0),
            flex_direction: FlexDirection::Column,
            ..default()
        },
    ))
    .with_children(|frame| {
        // The filter stays put above the scrolling lists, clear of their scrollbar.
        frame
            .spawn(Node {
                height: Val::Px(34.0),
                flex_shrink: 0.0,
                padding: UiRect::new(Val::Px(7.0), Val::Px(7.0), Val::Px(4.0), Val::ZERO),
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            })
            .with_children(|r| {
                r.spawn((icon("filter", 18.0, t.tool_foreground), Pickable::IGNORE));
                r.spawn(
                    TextInput::new("instance-filter")
                        .placeholder(tr("shell-doc-filter-by-name"))
                        .height(28.0)
                        .width(Val::Px(118.0))
                        .build(t),
                );
                r.spawn(
                    ToolButton::new("instance-list-view", "list")
                        .icon_size(18.0)
                        .selected(true)
                        .tooltip(tr("shell-doc-list-view"))
                        .build(t),
                );
            });
        // The lists and their scrollbar, under the filter.
        frame
            .spawn((
                Name::new("instances-lists"),
                Node {
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
            ))
            .with_children(|frame| {
                let list = frame
                    .spawn((
                        Name::new("instances-pane"),
                        bevy::ui_widgets::ScrollArea,
                        cadrs_ui::scrollbar::ScrollGutter(6.0),
                        Node {
                            flex_grow: 1.0,
                            flex_direction: FlexDirection::Column,
                            // A long assembly's lists scroll (Ex2 has 17 instances and 14 mates).
                            min_height: Val::Px(0.0),
                            overflow: Overflow::scroll_y(),
                            ..default()
                        },
                    ))
                    .with_children(|pane| {
                        pane.spawn((
                            Name::new("instances-header"),
                            Node {
                                height: Val::Px(28.0),
                                flex_shrink: 0.0,
                                padding: UiRect::new(
                                    Val::Px(4.0),
                                    Val::Px(12.0),
                                    Val::ZERO,
                                    Val::ZERO,
                                ),
                                align_items: AlignItems::Center,
                                ..default()
                            },
                        ))
                        .with_children(|h| {
                            h.spawn((
                                t.text(
                                    tr_with("asm-instances-count", &[("count", "0")]),
                                    t.font_base,
                                    FontWeight::BOLD,
                                    t.foreground,
                                ),
                                Node {
                                    flex_grow: 1.0,
                                    ..default()
                                },
                                crate::assembly::list::InstanceCount,
                            ));
                            header_button(
                                h,
                                "instance-new-folder",
                                "folder-new",
                                &tr("common-new-folder"),
                                t,
                                0.0,
                            );
                        });
                        // P3B.1: the root row selects the whole assembly (Mass properties measures it).
                        pane.spawn((
                            TreeItem::new("instance-root", assembly_name)
                                .icon("assembly", 16.0)
                                .icon_color(t.tool_foreground)
                                .left(4.0)
                                .build(t),
                            PickRow(Pick::Assembly),
                            crate::assembly::list::RootRow,
                        ));
                        pane.spawn((
                            TreeItem::new("instance-origin", tr("shell-doc-origin"))
                                .icon("origin", 12.0)
                                .muted(true)
                                .left(22.0)
                                .build(t),
                            PickRow(Pick::Origin),
                        ));
                        // The instances' rows (P3B.1, `crate::assembly::list`).
                        pane.spawn((
                            Name::new("instance-rows"),
                            crate::assembly::list::InstanceRows,
                            cadrs_ui::virtual_rows::VirtualRows::new(
                                crate::assembly::list::INSTANCE_ROW_PITCH,
                            ),
                            Node {
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                        ));
                        // P3B.8 (A1.7): the Items group, with its + and rows (`crate::assembly::items`).
                        pane.spawn((
                            TreeItem::new(
                                "assembly-items",
                                tr_with("asm-items-count", &[("count", "0")]),
                            )
                            .disclosure(Some(true))
                            .left(2.0)
                            .build(t),
                            crate::assembly::items::ItemsHeader,
                            ContextMenuTarget,
                        ))
                        .with_children(|h| {
                            h.spawn(Node {
                                flex_grow: 1.0,
                                ..default()
                            });
                            h.spawn(
                                IconButton::new("assembly-items-add", "plus")
                                    .tooltip(tr("shell-doc-add-item"))
                                    .build(t),
                            )
                            .entry::<Node>()
                            .and_modify(|mut n| {
                                n.width = Val::Px(18.0);
                                n.height = Val::Px(18.0);
                                n.margin.right = Val::Px(8.0);
                            });
                        });
                        pane.spawn((
                            Name::new("item-rows"),
                            crate::assembly::items::ItemRows,
                            Node {
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                        ));
                        // P3F.5 (A1.7): the simulation's loads (`crate::simulation_area`).
                        pane.spawn((
                            TreeItem::new(
                                "assembly-loads",
                                tr_with("model-sim-loads-count", &[("count", "0")]),
                            )
                            .disclosure(Some(true))
                            .left(2.0)
                            .build(t),
                            crate::simulation_area::LoadsHeader,
                        ));
                        pane.spawn((
                            Name::new("load-rows"),
                            crate::simulation_area::LoadRows,
                            Node {
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                        ));
                        // P3B.2: the mates and groups (`crate::assembly::mates_list`).
                        pane.spawn((
                            TreeItem::new(
                                "mate-features",
                                tr_with("asm-mate-features-count", &[("count", "0")]),
                            )
                            .disclosure(Some(true))
                            .left(2.0)
                            .build(t),
                            crate::assembly::mates_list::MateFeaturesHeader,
                        ));
                        pane.spawn((
                            Name::new("mate-rows"),
                            crate::assembly::mates_list::MateRows,
                            // (A long list builds the rows near what it shows.)
                            cadrs_ui::virtual_rows::VirtualRows::new(
                                crate::assembly::mates_list::MATE_ROW_PITCH,
                            ),
                            Node {
                                flex_direction: FlexDirection::Column,
                                ..default()
                            },
                        ));
                        pane.spawn((
                            crate::assembly::list::EmptyHint,
                            Name::new("assembly-empty-hint"),
                            t.text(
                                tr("shell-doc-insert-to-start"),
                                t.font_base,
                                FontWeight::NORMAL,
                                t.subtle_foreground,
                            ),
                            Translated("shell-doc-insert-to-start"),
                            Node {
                                margin: UiRect::new(
                                    Val::Px(8.0),
                                    Val::ZERO,
                                    Val::Px(10.0),
                                    Val::ZERO,
                                ),
                                ..default()
                            },
                        ));
                    })
                    .id();
                frame.spawn(cadrs_ui::vertical_scrollbar(t, "instances-scrollbar", list));
            });
    });
}

// ---------------------------------------------------------------------------------------------
// Behavior

fn finish_loading(
    time: Res<Time>,
    mut commands: Commands,
    mut q: Query<(Entity, &mut LoadingOverlay)>,
) {
    for (e, mut l) in &mut q {
        l.remaining -= time.delta_secs();
        if l.remaining <= 0.0 {
            commands.entity(e).try_despawn();
        }
    }
}

/// Saves the open document when leaving it (back to the documents page).
pub(crate) fn save_on_exit(
    doc: Option<ResMut<ActiveDocument>>,
    store: Res<DocumentStore>,
    clock: Res<AppClock>,
    user: Res<UserProfile>,
) {
    if let Some(mut d) = doc
        && let Err(e) = d.save_if_changed(&store.0, clock.now(), &user.id)
    {
        error!("cannot save document: {e}");
    }
}

/// Saves [`AUTO_SAVE_DELAY`] seconds after the last change.
fn auto_save(
    doc: Option<ResMut<ActiveDocument>>,
    store: Res<DocumentStore>,
    clock: Res<AppClock>,
    user: Res<UserProfile>,
    time: Res<Time>,
    mut quiet_for: Local<f32>,
    mut checked: Local<bool>,
) {
    let Some(mut doc) = doc else {
        return;
    };
    // (Not while sketches regenerate in the background: saving waits for them.)
    if doc.is_changed() || doc.is_regenerating() {
        *quiet_for = 0.0;
        *checked = false;
        return;
    }
    // Once per quiet spell: comparing the document with the saved copy every frame cost a big
    // document milliseconds.
    if *checked {
        return;
    }
    *quiet_for += time.delta_secs();
    if *quiet_for < AUTO_SAVE_DELAY {
        return;
    }
    *checked = true;
    if doc.is_dirty() {
        doc.bypass_change_detection().save_if_changed_in_background(
            &store.0,
            clock.now(),
            &user.id,
        );
    }
}

/// A click opens a tab; a right-click only opens its menu (`on_tab_context_menu`).
fn on_tab_activate(
    a: On<Activate>,
    q: Query<&TabButton>,
    button: Res<cadrs_ui::menu::LastPointerButton>,
    doc: Option<ResMut<ActiveDocument>>,
) {
    if button.0 == bevy::picking::pointer::PointerButton::Secondary {
        return;
    }
    if let (Ok(tab), Some(mut doc)) = (q.get(a.entity), doc)
        && doc.active != Some(tab.0)
    {
        doc.set_active(tab.0);
    }
}

fn start_tab_rename(commands: &mut Commands, theme: &Theme, entity: Entity, name: String) {
    let mut opts = InlineEditOptions::new("tab-rename");
    opts.width = Val::Px(150.0);
    opts.height = 21.0;
    begin_inline_edit(commands, theme, entity, name, opts);
}

fn on_tab_double_click(
    ev: On<cadrs_ui::DoubleClick>,
    q: Query<&TabButton>,
    doc: Option<Res<ActiveDocument>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let (Ok(tab), Some(doc)) = (q.get(ev.entity), doc) else {
        return;
    };
    if let Some(el) = doc.doc.element(tab.0) {
        start_tab_rename(&mut commands, &theme, ev.entity, el.name.clone());
    }
}

#[allow(clippy::too_many_arguments)]
fn on_tab_context_menu(
    ev: On<ContextMenuRequested>,
    q: Query<&TabButton>,
    q_listed: Query<&crate::tab_folders::ListedTab>,
    locks: Option<Res<crate::collab::locks::TabLocks>>,
    live: Option<Res<crate::collab::live::Live>>,
    iroh: Option<Res<cadrs_net::bevy_iroh::Iroh>>,
    q_bar: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<TabStrip>>,
    doc: Option<Res<ActiveDocument>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    // A tab in the bar, or one in an open folder's list (`tab_folders`).
    let tab = q
        .get(ev.entity)
        .copied()
        .or_else(|_| q_listed.get(ev.entity).map(|l| TabButton(l.0)));
    let (Ok(tab), Some(doc)) = (tab, doc) else {
        return;
    };
    let live = live.is_some();
    let lock_holder = locks
        .as_ref()
        .and_then(|l| l.locks.iter().find(|(e, ..)| *e == tab.0))
        .map(|(_, id, name)| (id.clone(), name.clone()));
    let me = iroh.map(|i| i.id().to_string());
    let only_tab = doc.doc.elements.len() <= 1;
    // Grouped like Onshape's tab menu (reference/onshape/tab_menu/tab-bar-wmenu-01.png).
    let el = doc.doc.element(tab.0);
    let name = el.map(|e| e.name.clone()).unwrap_or_default();
    let is_part_studio =
        el.is_some_and(|e| matches!(e.kind, cadrs_core::ElementKind::PartStudio { .. }));
    let is_drawing = el.is_some_and(|e| matches!(e.kind, cadrs_core::ElementKind::Drawing(_)));
    // P3H.3: a PCB Studio can't be drawn (Create Drawing of … is off, as on a drawing).
    let is_pcb = el.is_some_and(|e| e.pcb().is_some());
    let is_render = el.is_some_and(|e| matches!(e.kind, cadrs_core::ElementKind::Render(_)));
    // An Assembly tab's menu has the icon column (Delete, Create Drawing) and "Create task…"
    // as `ex3-step13.png` shows it (P3B.4 judge).
    let is_assembly = el.is_some_and(|e| e.assembly_model().is_some());
    let lock_item =
        (live && el.is_some_and(|e| crate::collab::locks::lockable(&e.kind))).then(|| {
            match lock_holder.as_ref() {
                Some((id, _)) if Some(id) == me.as_ref() => {
                    MenuItem::new("tab-unlock", tr("shell-doc-tab-unlock")).icon("lock-open")
                }
                Some((_, name)) => MenuItem::new(
                    "tab-take-lock",
                    tr_with("shell-doc-tab-take-lock", &[("name", name.as_str())]),
                )
                .icon("lock-filled"),
                None => MenuItem::new("tab-lock", tr("shell-doc-tab-lock")).icon("lock-filled"),
            }
        });
    // The tab bar's menus share one row height and an icon column; Delete, destructive, last.
    let mut menu = Menu::new("tab-context-menu")
        .side(PopoverSide::Top)
        .min_width(196.0)
        .item_height(25.0)
        .item(MenuItem::new("tab-open-new", tr("shell-doc-open-new-window")).planned())
        .item(MenuItem::new("tab-rename", tr("common-rename-ellipsis")).icon("edit"))
        .item(MenuItem::new("tab-properties", tr("common-properties")).icon("info"));
    // Editing together (`crate::collab::locks`): a tab that can't be edited together can be
    // opened for oneself.
    if let Some(lock) = lock_item {
        menu = menu.separator().item(lock);
    }
    if is_part_studio {
        menu = menu.item(MenuItem::new("tab-show-code", tr("shell-doc-show-code")).planned());
    }
    let menu = menu
        .separator()
        .item(MenuItem::new("tab-duplicate", tr("shell-doc-duplicate")).icon("plus"))
        .item(MenuItem::new("tab-copy", tr("common-copy")).icon("copy"))
        .item(
            MenuItem::new(
                "tab-create-drawing",
                tr_with("shell-doc-create-drawing-of", &[("name", name.as_str())]),
            )
            .icon("file-new")
            .disabled(is_drawing || is_pcb || is_render),
        )
        .separator()
        .item(MenuItem::new("tab-thumbnail", tr("shell-doc-thumbnail")).planned())
        .separator()
        .item(MenuItem::new("tab-move", tr("shell-doc-move-to-document")).icon("file-export"))
        // P3E.2 (TD5.3): into a tab folder, out to the top level, or a new folder.
        .item(
            MenuItem::new("tab-move-folder", tr("shell-doc-move-to-folder"))
                .icon("move-to-folder")
                .submenu(crate::tab_folders::move_to_folder_entries(&doc.doc, tab.0)),
        );
    // P3G.2: a tab's references (ER2.6, ER5.6) and a drawing's Change to version… (D2.10).
    let (has_links, has_sources) = if is_assembly || is_drawing {
        (
            cadrs_core::link_update::uses(&doc.doc)
                .iter()
                .any(|u| u.site.tab() == tab.0),
            is_drawing
                && !cadrs_core::link_update::workspace_uses(&doc.doc, Some(tab.0)).is_empty(),
        )
    } else {
        (false, false)
    };
    let mut menu = menu;
    if has_links {
        menu = menu
            .item(MenuItem::new("tab-update-linked", tr("shell-doc-update-linked")).icon("link"));
        // P3G.3 (DV1.9): the tab's linked documents, opened read-only at their versions.
        let sources = crate::linked_session::tab_sources(&doc.doc, tab.0);
        match sources.len() {
            0 => {}
            1 => {
                menu = menu.item(
                    MenuItem::new(
                        "tab-open-linked",
                        tr_with(
                            "shell-doc-open-linked-named",
                            &[("source", sources[0].0.as_str())],
                        ),
                    )
                    .icon("open-external"),
                )
            }
            _ => {
                let items = sources
                    .iter()
                    .enumerate()
                    .map(|(k, (label, _))| {
                        cadrs_ui::menu::MenuEntry::Item(MenuItem::new(
                            format!("tab-open-linked-{}", k + 1),
                            label.clone(),
                        ))
                    })
                    .collect();
                menu = menu.item(
                    MenuItem::new("tab-open-linked-menu", tr("shell-doc-open-linked"))
                        .icon("open-external")
                        .submenu(items),
                );
            }
        }
    }
    if is_drawing && (has_links || has_sources) {
        menu = menu.item(MenuItem::new(
            "tab-change-version",
            tr("shell-doc-change-to-version"),
        ));
    }
    let menu = menu
        // P3F.2: a Part Studio's parts, an assembly's instances, a drawing's sheets.
        .item(
            MenuItem::new("tab-export", tr("shell-doc-export-ellipsis"))
                .icon("file-export")
                .disabled(is_render),
        )
        // P3F.6 (P3.7): the tab's view as a PNG or JPEG.
        .item(
            MenuItem::new("tab-export-image", tr("shell-doc-export-image"))
                .icon("image")
                .disabled(is_drawing || is_render),
        )
        .item(if is_assembly {
            MenuItem::new("tab-create-task", tr("shell-doc-create-task")).planned()
        } else {
            MenuItem::new("tab-release", tr("shell-doc-release")).planned()
        })
        .separator()
        .item(
            MenuItem::new("tab-delete", tr("common-delete"))
                .icon("remove-circle")
                .danger()
                .disabled(only_tab),
        );
    // Opens above the tab bar, at the cursor's x.
    let bar_top = q_bar
        .iter()
        .next()
        .map(|(n, t)| {
            let s = n.inverse_scale_factor();
            t.translation.y * s - n.size().y * s / 2.0
        })
        .unwrap_or(ev.position.y);
    let pos = Vec2::new(ev.position.x, bar_top - crate::tab_folders::ABOVE_BAR);
    let anchor = open_context_menu(&mut commands, pos, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((TabMenuFor(tab.0), DespawnOnExit(AppState::Document)));
}

/// A right-click on the tab bar, beside the tabs: "Paste <tab> from <document>" (greyed out
/// "Paste" with no tab on the clipboard).
fn on_tab_bar_context_menu(
    ev: On<ContextMenuRequested>,
    q: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<TabBar>>,
    mut tabs: ResMut<crate::tab_clipboard::TabClipboard>,
    mut clipboard: Option<ResMut<bevy::clipboard::Clipboard>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok((node, at)) = q.get(ev.entity) else {
        return;
    };
    let on_clipboard = tabs
        .peek(clipboard.as_deref_mut())
        .filter(|t| !t.is_features());
    let item = match on_clipboard {
        Some(tab) => MenuItem::new("paste-tab", crate::tab_clipboard::paste_label(&tab)),
        None => MenuItem::new("paste-tab", tr("common-paste")).disabled(true),
    };
    let menu = Menu::new("tab-bar-menu")
        .side(PopoverSide::Top)
        .min_width(160.0)
        .item_height(25.0)
        .item(item.icon("copy"));
    // Opens above the bar, at the cursor's x (as a tab's menu does).
    let s = node.inverse_scale_factor();
    let bar_top = at.translation.y * s - node.size().y * s / 2.0;
    let pos = Vec2::new(ev.position.x, bar_top - crate::tab_folders::ABOVE_BAR);
    let anchor = open_context_menu(&mut commands, pos, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((TabBarMenu, DespawnOnExit(AppState::Document)));
}

fn on_tab_bar_menu_action(
    ev: On<MenuAction>,
    q: Query<(), With<TabBarMenu>>,
    mut commands: Commands,
) {
    if q.contains(ev.entity) && ev.item == "paste-tab" {
        commands.queue(crate::tab_clipboard::paste);
    }
}

/// The name popup renaming a tab that isn't in the bar.
#[derive(Component)]
struct RenameTabPopup(ElementId);

fn on_rename_tab_popup(
    ev: On<cadrs_ui::NamePopupCommit>,
    q: Query<&RenameTabPopup>,
    doc: Option<ResMut<ActiveDocument>>,
) {
    let (Ok(r), Some(mut doc)) = (q.get(ev.entity), doc) else {
        return;
    };
    let name = ev.value.trim().to_string();
    if name.is_empty() || doc.doc.element(r.0).is_some_and(|e| e.name == name) {
        return;
    }
    let _ = doc.execute(&RenameElement { id: r.0, name });
}

#[allow(clippy::too_many_arguments)]
fn on_tab_menu_action(
    ev: On<MenuAction>,
    q_anchor: Query<&TabMenuFor, With<ContextMenuAnchor>>,
    q_tabs: Query<(Entity, &TabButton)>,
    doc: Option<ResMut<ActiveDocument>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok(target) = q_anchor.get(ev.entity) else {
        return;
    };
    let Some(mut doc) = doc else {
        return;
    };
    let id = target.0;
    let Some(el) = doc.doc.element(id).cloned() else {
        return;
    };
    match ev.item.as_str() {
        "tab-rename" => match q_tabs.iter().find(|(_, t)| t.0 == id) {
            Some((e, _)) => start_tab_rename(&mut commands, &theme, e, el.name),
            // A tab in a folder (not in the bar): its name in a popup over its folder's tab.
            None => {
                let name = el.name;
                commands.queue(move |world: &mut World| {
                    let top = world.get_resource::<ActiveDocument>().and_then(|d| {
                        crate::tab_folders::top_folder_of(
                            &d.doc,
                            cadrs_core::tab_tree::TabItem::Tab(id),
                        )
                    });
                    let at = match top {
                        Some(f) => crate::tab_folders::popup_spot(world, f),
                        None => Vec2::new(120.0, 400.0),
                    };
                    let theme = world.resource::<Theme>().clone();
                    let mut commands = world.commands();
                    let popup =
                        cadrs_ui::NamePopup::new("tab-rename-popup", tr("shell-doc-tab-name"), at)
                            .value(name)
                            .above()
                            .spawn(&mut commands, &theme);
                    commands.entity(popup).insert(RenameTabPopup(id));
                    world.flush();
                });
            }
        },
        "tab-lock" | "tab-take-lock" | "tab-unlock" => {
            let (lock, take) = match ev.item.as_str() {
                "tab-lock" => (true, false),
                "tab-take-lock" => (true, true),
                _ => (false, false),
            };
            commands.queue(move |w: &mut World| crate::collab::locks::lock(w, id, lock, take));
        }
        "tab-duplicate" => {
            let new = ElementId::new();
            if doc
                .execute(&DuplicateElement {
                    source: id,
                    id: new,
                })
                .is_ok()
            {
                doc.set_active(new);
            }
        }
        "tab-delete" if doc.execute(&DeleteElement { id }).is_ok() => {
            commands.queue(deleted_toast);
        }
        "tab-properties" => open_properties_dialog(&mut commands, &theme, id, &el),
        "tab-copy" => commands.queue(move |w: &mut World| crate::tab_clipboard::copy(w, id)),
        "tab-export" if matches!(el.kind, cadrs_core::ElementKind::Drawing(_)) => {
            commands.queue(move |w: &mut World| crate::drawing_area::open_drawing_export(w, id));
        }
        // P3F.2: the tab's parts or instances, once its parts are built.
        "tab-export" => {
            doc.set_active(id);
            commands.insert_resource(crate::export_dialog::PendingTabExport(id, 3));
        }
        "tab-export-image" => {
            doc.set_active(id);
            commands.queue(|w: &mut World| crate::export_image::open(w, None));
        }
        "tab-update-linked" => commands
            .queue(move |w: &mut World| crate::reference_manager::open_for_tab(w, id, false)),
        "tab-move" => {
            commands.queue(move |w: &mut World| crate::move_document::open_for_tab(w, id))
        }
        x if x.starts_with("tab-to-") => {
            let x = x.to_string();
            commands.queue(move |w: &mut World| {
                crate::tab_folders::tab_menu_action(w, id, &x);
            });
        }
        x if x == "tab-open-linked" || x.starts_with("tab-open-linked-") => {
            let k = x
                .strip_prefix("tab-open-linked-")
                .and_then(|k| k.parse::<usize>().ok())
                .unwrap_or(1);
            commands.queue(move |w: &mut World| {
                let sources =
                    crate::linked_session::tab_sources(&w.resource::<ActiveDocument>().doc, id);
                if let Some((_, u)) = sources.get(k - 1) {
                    crate::linked_session::open_use(w, *u);
                }
            });
        }
        "tab-change-version" => {
            commands.queue(move |w: &mut World| crate::reference_manager::open_for_tab(w, id, true))
        }
        "tab-create-drawing" => {
            let r = crate::drawing_area::reference_to(id);
            commands
                .queue(move |w: &mut World| crate::drawing_area::open_create_drawing(w, Some(r)));
        }
        _ => {}
    }
}

/// Onshape deletes a tab right away (it only asks when other tabs reference it); the toast
/// offers Undo.
fn deleted_toast(world: &mut World) {
    let theme = world.resource::<Theme>().clone();
    let mut commands = world.commands();
    let toast = cadrs_ui::show_toast_for(&mut commands, &theme, tr("shell-doc-tab-deleted"), 3.0);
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

/// The tab's properties: its name and type. Saving renames the tab (undoable).
#[derive(Component, Clone, Copy)]
struct PropertiesDialog(ElementId);

fn open_properties_dialog(
    commands: &mut Commands,
    theme: &Theme,
    id: ElementId,
    el: &cadrs_core::Element,
) {
    let tb = theme.clone();
    let tf = theme.clone();
    let name = el.name.clone();
    let kind = tr(crate::tab_preview::tab_type_key(el));
    commands.spawn((
        Dialog::new("tab-properties-dialog")
            .title(tr_with(
                "shell-doc-tab-properties-title",
                &[("kind", kind.as_str())],
            ))
            .width(420.0)
            .body(move |b| {
                let t = &tb;
                b.spawn((
                    t.text(
                        tr("common-name"),
                        t.font_base,
                        FontWeight::BOLD,
                        t.foreground,
                    ),
                    Translated("common-name"),
                ));
                b.spawn(
                    TextInput::new("tab-properties-name")
                        .value(name)
                        .select_all_on_focus()
                        .autofocus()
                        .build(t),
                );
                b.spawn(t.text(
                    tr_with("shell-doc-tab-type", &[("kind", kind.as_str())]),
                    t.font_base,
                    FontWeight::NORMAL,
                    t.muted_foreground,
                ));
            })
            .footer(move |f| {
                let t = &tf;
                f.spawn((
                    Button::new("tab-properties-save")
                        .label(tr("common-save"))
                        .primary()
                        .build(t),
                    observe(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(save_properties);
                    }),
                ));
                f.spawn((
                    Button::new("tab-properties-cancel")
                        .label(tr("common-cancel"))
                        .build(t),
                    observe(
                        |_: On<Activate>,
                         q: Query<Entity, With<PropertiesDialog>>,
                         mut commands: Commands| {
                            for e in &q {
                                commands.trigger(DialogClose { entity: e });
                            }
                        },
                    ),
                ));
            })
            .build(theme),
        PropertiesDialog(id),
        DespawnOnExit(AppState::Document),
        observe(|_: On<TextSubmit>, mut commands: Commands| {
            commands.queue(save_properties);
        }),
    ));
}

fn save_properties(world: &mut World) {
    let mut q = world.query::<(Entity, &PropertiesDialog)>();
    let Some((dialog, d)) = q.iter(world).next().map(|(e, d)| (e, *d)) else {
        return;
    };
    let mut qf = world.query::<(&Name, &bevy::text::EditableText)>();
    let value = qf
        .iter(world)
        .find(|(n, _)| n.as_str() == "tab-properties-name-field")
        .map(|(_, t)| t.value().to_string())
        .unwrap_or_default();
    if let Some(mut doc) = world.get_resource_mut::<ActiveDocument>()
        && !value.trim().is_empty()
    {
        let _ = doc.execute(&RenameElement {
            id: d.0,
            name: value,
        });
    }
    world.trigger(DialogClose { entity: dialog });
}

fn on_insert_menu_action(
    ev: On<MenuAction>,
    q: Query<(), With<InsertTabButton>>,
    doc: Option<ResMut<ActiveDocument>>,
    mut commands: Commands,
) {
    if !q.contains(ev.entity) {
        return;
    }
    let Some(mut doc) = doc else {
        return;
    };
    let kind = match ev.item.as_str() {
        "create-part-studio" => NewElementKind::PartStudio,
        "create-assembly" => NewElementKind::Assembly,
        "create-pcb-studio" => NewElementKind::PcbStudio,
        "create-cam-studio" => NewElementKind::CamStudio,
        "create-variable-studio" => NewElementKind::VariableStudio,
        "create-render-studio" => {
            NewElementKind::RenderStudio(crate::render_area::default_source(&doc))
        }
        "create-drawing" => {
            commands.queue(|w: &mut World| crate::drawing_area::open_create_drawing(w, None));
            return;
        }
        // P3E.2 (TD5.3): a new folder in the tab bar's level, named in place.
        "create-folder" => {
            commands.queue(crate::tab_folders::create_folder_here);
            return;
        }
        "import-files" => {
            commands.queue(|w: &mut World| {
                crate::import_file::start(w, crate::import_file::ImportTarget::ActiveDocument)
            });
            return;
        }
        "paste-tab" => {
            commands.queue(crate::tab_clipboard::paste);
            return;
        }
        _ => return,
    };
    let id = ElementId::new();
    let after = doc.active;
    if doc
        .execute(&AddElement {
            id,
            kind,
            name: None,
            after,
        })
        .is_ok()
    {
        doc.set_active(id);
    }
}

fn on_inline_commit(
    ev: On<InlineEditCommit>,
    q_tab: Query<&TabButton>,
    q_name: Query<(), With<DocumentName>>,
    q_feature: Query<&FeatureRow>,
    doc: Option<ResMut<ActiveDocument>>,
) {
    // Only act where the edit happened, not on the ancestors it bubbles through.
    if ev.entity != ev.original_event_target() {
        return;
    }
    let Some(mut doc) = doc else {
        return;
    };
    let value = ev.value.trim().to_string();
    if value.is_empty() {
        return;
    }
    if let Ok(tab) = q_tab.get(ev.entity) {
        let _ = doc.execute(&RenameElement {
            id: tab.0,
            name: value,
        });
    } else if q_name.contains(ev.entity) {
        let _ = doc.execute(&RenameDocument { name: value });
    } else if let Ok(row) = q_feature.get(ev.entity)
        && let Some(element) = doc.active_element().map(|e| e.id)
    {
        let _ = doc.execute(&RenameFeature {
            element,
            feature: row.0,
            name: value,
        });
    }
}

/// The document-name button's normal box, restored when an edit ends.
fn name_button_node(t: &Theme) -> Node {
    Node {
        height: Val::Px(30.0),
        padding: UiRect::horizontal(Val::Px(4.0)),
        margin: UiRect::left(Val::Px(4.0)),
        border: UiRect::all(Val::Px(1.0)),
        border_radius: BorderRadius::all(Val::Px(t.radius)),
        align_items: AlignItems::Center,
        // A long name gives way on a narrow window (a phone), cut off, so the account button
        // stays on screen.
        min_width: Val::ZERO,
        overflow: Overflow::clip_x(),
        ..default()
    }
}

fn restore_name_button<E: EntityEvent>(
    ev: On<E>,
    q: Query<(), With<DocumentName>>,
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let e = ev.event_target();
    if q.contains(e) {
        commands.entity(e).try_insert(name_button_node(&theme));
    }
}

/// Toasts belong to the screen they were shown on.
fn clear_toasts(mut commands: Commands) {
    commands.queue(cadrs_ui::close_toasts);
}

/// A click on a feature-list row picks it (or fills the open dialog's field). A feature row
/// selects as Onshape's list does: a plain click makes it the selection, Ctrl+click adds or
/// removes it, Shift+click selects every feature from the last row clicked to this one.
#[allow(clippy::too_many_arguments)]
fn on_pick_row_activate(
    a: On<Activate>,
    q: Query<&PickRow>,
    instance_lists: Query<
        (
            Entity,
            &Children,
            Option<&cadrs_ui::virtual_rows::VirtualRows>,
        ),
        With<crate::assembly::list::InstanceRows>,
    >,
    instance_slots: Option<Res<crate::assembly::list::InstanceRowSlots>>,
    mut instance_anchor: Local<crate::assembly::list::RangeAnchor>,
    button: Res<cadrs_ui::menu::LastPointerButton>,
    keys: Res<ButtonInput<KeyCode>>,
    doc: Option<Res<ActiveDocument>>,
    shown_parts: Res<crate::parts_list::ShownParts>,
    part_rows: Query<(), With<crate::parts_list::PartRow>>,
    mut row_click: ResMut<crate::viewport::FeatureRowClick>,
    mut selection: ResMut<crate::viewport::Selection>,
    mut picks: MessageWriter<PickRequest>,
) {
    if let Ok(row) = q.get(a.entity) {
        // A right-click on a part row only opens its menu (the part doesn't turn orange,
        // `ex2-step8.png`).
        let secondary = button.0 == bevy::picking::pointer::PointerButton::Secondary;
        if secondary && matches!(row.0, Pick::Part(_)) {
            return;
        }
        // P3.9: nor does it unselect a selected feature (its menu acts on the selection).
        if secondary && matches!(row.0, Pick::Feature(_)) && selection.contains(row.0) {
            return;
        }
        // Right-clicking another feature makes it the selection (its menu acts on it alone).
        if secondary && matches!(row.0, Pick::Feature(_)) {
            selection.0.retain(|p| !matches!(p, Pick::Feature(_)));
        }
        if !secondary
            && let Some(doc) = doc.as_ref()
            && let Some(element) = doc.active
        {
            // Instance rows are direct children in displayed order. Folder headers, mate
            // connectors and other non-pickable rows are deliberately skipped.
            if let Some((container, children, window)) = instance_lists
                .iter()
                .find(|(_, children, _)| children.contains(&a.entity))
            {
                // A long list builds only the rows near what it shows: its order is then the
                // list's own, so a range reaches a row that has scrolled out of the window.
                let windowed = window.is_some_and(|w| w.window_for(w.total).is_some());
                let order: Vec<Pick> = match instance_slots.as_ref().filter(|_| windowed) {
                    Some(slots) => slots.order(),
                    None => children
                        .iter()
                        .filter_map(|e| q.get(e).ok().map(|r| r.0))
                        .collect(),
                };
                let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
                let additive = keys.any_pressed([
                    KeyCode::ControlLeft,
                    KeyCode::ControlRight,
                    KeyCode::SuperLeft,
                    KeyCode::SuperRight,
                ]);
                let how = instance_anchor.select(
                    (doc.doc.id, element, container),
                    &order,
                    row.0,
                    &selection,
                    shift,
                    additive,
                );
                row_click.pending = Some((row.0, how));
            }
        }
        if let (Pick::Feature(id), false) = (row.0, secondary) {
            let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
            let ctrl = keys.any_pressed([
                KeyCode::ControlLeft,
                KeyCode::ControlRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ]);
            let how = match (shift, row_click.anchor) {
                (true, Some(Pick::Feature(from))) => {
                    let order: Vec<FeatureId> = doc
                        .as_ref()
                        .and_then(|d| d.active_element())
                        .map(|el| el.features().iter().map(|f| f.id).collect())
                        .unwrap_or_default();
                    match (
                        order.iter().position(|f| *f == from),
                        order.iter().position(|f| *f == id),
                    ) {
                        (Some(a), Some(b)) => crate::viewport::RowSelect::Range(
                            order[a.min(b)..=a.max(b)]
                                .iter()
                                .map(|f| Pick::Feature(*f))
                                .collect(),
                        ),
                        _ => crate::viewport::RowSelect::Only,
                    }
                }
                _ if ctrl || shift => crate::viewport::RowSelect::Toggle,
                _ => crate::viewport::RowSelect::Only,
            };
            row_click.pending = Some((row.0, how));
        }
        // A Parts list row selects as a feature row does, Shift over the parts the list shows
        // (an assembly's instance rows, parts too, have their own ranges above).
        if let (Pick::Part(id), false, true) = (row.0, secondary, part_rows.contains(a.entity)) {
            let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
            let ctrl = keys.any_pressed([
                KeyCode::ControlLeft,
                KeyCode::ControlRight,
                KeyCode::SuperLeft,
                KeyCode::SuperRight,
            ]);
            let order = &shown_parts.0;
            let how = match (shift, row_click.anchor) {
                (true, Some(Pick::Part(from))) => match (
                    order.iter().position(|p| *p == from),
                    order.iter().position(|p| *p == id),
                ) {
                    (Some(a), Some(b)) => crate::viewport::RowSelect::Range(
                        order[a.min(b)..=a.max(b)]
                            .iter()
                            .map(|p| Pick::Part(*p))
                            .collect(),
                    ),
                    _ => crate::viewport::RowSelect::Only,
                },
                _ if ctrl || shift => crate::viewport::RowSelect::Toggle,
                _ => crate::viewport::RowSelect::Only,
            };
            row_click.pending = Some((row.0, how));
        }
        picks.write(PickRequest(Some(row.0)));
    }
}

/// What the feature rows were built from: (id, name, valid, under-defined, kind, why it failed,
/// shown) per feature and the feature being edited.
type FeatureRowsKey = (
    Vec<FeatureRowKey>,
    Option<FeatureId>,
    Vec<cadrs_core::document::FeatureFolder>,
    crate::feature_list::ListState,
    Vec<DerivedRowKey>,
);

/// P3G.4 (DV3.5, ER X2): a Derived row's chevron (open or not), its children (with whether each
/// shows and how far it is indented), its linked icon with the tooltip, and (closed) what it
/// brought in ("12 parts · 13 sketches", #453).
type DerivedRowKey = (
    FeatureId,
    bool,
    Vec<(
        crate::derived_ui::DerivedChild,
        String,
        &'static str,
        bool,
        u8,
    )>,
    Option<(crate::linked::LinkIcon, String)>,
    (Vec<(&'static str, usize)>, String),
);
type FeatureRowKey = (
    FeatureId,
    String,
    bool,
    bool,
    RowKind,
    Option<String>,
    bool,
    Option<String>,
    // A Variable's value with its unit, at the row's right.
    Option<String>,
);

/// A feature that built with a warning (P3.10, PS11.1): Onshape's yellow state, its name and
/// icon in amber with a warning glyph after the name.
const FEATURE_WARNING: Color = Color::srgb(0.69, 0.47, 0.0);

/// How a feature row looks: its kind's icon, and greyed out when consumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    Sketch,
    /// A sketch used by an extrude (greyed out, `screens/24`).
    ConsumedSketch,
    /// A sketch the open Extrude dialog uses (a grey band, `screens/23`).
    ReferencedSketch,
    Extrude,
    Revolve,
    Boolean,
    DeletePart,
    Fillet,
    Chamfer,
    Shell,
    Dome,
    Sketch3d,
    Wrap,
    Hole,
    Plane,
    Sweep,
    Loft,
    Split,
    /// P3.8.
    LinearPattern,
    CircularPattern,
    CurvePattern,
    ScalePattern,
    Mirror,
    MateConnector,
    /// P3.10.
    Draft,
    Transform,
    /// A file's parts: STEP, IGES or STL (Onshape import; P3F.2).
    Import,
    Image,
    /// P3G.4.
    Derived,
    /// A Custom feature: a Derived merged with parts (#476).
    Custom,
    /// P3H.6.
    Composite,
    Publish,
    /// The surfacing features.
    Thicken,
    Helix,
    Thread,
    Rib,
    Gear,
    Frame,
    FrameTrim,
    CutList,
    Fill,
    Enclose,
    /// Move face, Delete face, Simplify (their icon).
    DirectEdit(&'static str),
    /// P3F.4: a Variable.
    Variable,
    /// P3I.2: a Sheet metal model.
    SheetMetalModel,
    /// P3I.3.
    ModifyJoint,
    /// P3I.9: a Sheet metal loft, Form or Tag (its icon).
    Sm9(&'static str),
    /// P3I.4: Flange, Hem, Make joint (their icon).
    SheetMetal(&'static str),
    /// P3I.5: a sheet metal feature after it (its icon).
    SheetMetalTool(&'static str),
}

/// How a feature's row looks by its kind alone (a sketch's: [`RowKind::Sketch`], which the list
/// shows consumed or referenced as the rebuild found it).
fn row_kind(kind: &cadrs_core::FeatureKind) -> RowKind {
    match kind {
        cadrs_core::FeatureKind::Extrude(_) => RowKind::Extrude,
        cadrs_core::FeatureKind::Revolve(_) => RowKind::Revolve,
        cadrs_core::FeatureKind::Boolean(_) => RowKind::Boolean,
        cadrs_core::FeatureKind::DeletePart(_) => RowKind::DeletePart,
        cadrs_core::FeatureKind::Fillet(_) => RowKind::Fillet,
        cadrs_core::FeatureKind::Chamfer(_) => RowKind::Chamfer,
        cadrs_core::FeatureKind::Shell(_) => RowKind::Shell,
        cadrs_core::FeatureKind::Dome(_) => RowKind::Dome,
        cadrs_core::FeatureKind::Sketch3d(_) => RowKind::Sketch3d,
        cadrs_core::FeatureKind::Wrap(_) => RowKind::Wrap,
        cadrs_core::FeatureKind::Hole(_) => RowKind::Hole,
        cadrs_core::FeatureKind::Plane(_) => RowKind::Plane,
        cadrs_core::FeatureKind::Sweep(_) => RowKind::Sweep,
        cadrs_core::FeatureKind::Loft(_) => RowKind::Loft,
        cadrs_core::FeatureKind::Split(_) => RowKind::Split,
        cadrs_core::FeatureKind::Pattern(x) => match x.kind {
            cadrs_core::pattern::PatternKind::Linear => RowKind::LinearPattern,
            cadrs_core::pattern::PatternKind::Circular => RowKind::CircularPattern,
            cadrs_core::pattern::PatternKind::Curve => RowKind::CurvePattern,
            cadrs_core::pattern::PatternKind::Scale => RowKind::ScalePattern,
        },
        cadrs_core::FeatureKind::Mirror(_) => RowKind::Mirror,
        cadrs_core::FeatureKind::MateConnector(_) => RowKind::MateConnector,
        cadrs_core::FeatureKind::Draft(_) => RowKind::Draft,
        cadrs_core::FeatureKind::Transform(_) => RowKind::Transform,
        cadrs_core::FeatureKind::Composite(_) => RowKind::Composite,
        cadrs_core::FeatureKind::Publish(_) => RowKind::Publish,
        cadrs_core::FeatureKind::Import(_) => RowKind::Import,
        cadrs_core::FeatureKind::Image(_) => RowKind::Image,
        cadrs_core::FeatureKind::Derived(d) if d.merge.is_some() => RowKind::Custom,
        cadrs_core::FeatureKind::Derived(_) => RowKind::Derived,
        cadrs_core::FeatureKind::Thicken(_) => RowKind::Thicken,
        cadrs_core::FeatureKind::Helix(_) | cadrs_core::FeatureKind::ProjectCurve(_) => {
            RowKind::Helix
        }
        cadrs_core::FeatureKind::FaceBlend(_) => RowKind::Fillet,
        cadrs_core::FeatureKind::Thread(_) => RowKind::Thread,
        cadrs_core::FeatureKind::Rib(_) => RowKind::Rib,
        cadrs_core::FeatureKind::Gear(_) => RowKind::Gear,
        cadrs_core::FeatureKind::Frame(_) => RowKind::Frame,
        cadrs_core::FeatureKind::FrameTrim(_) => RowKind::FrameTrim,
        cadrs_core::FeatureKind::CutList(_) => RowKind::CutList,
        cadrs_core::FeatureKind::Fill(_) => RowKind::Fill,
        cadrs_core::FeatureKind::Enclose(_) => RowKind::Enclose,
        cadrs_core::FeatureKind::Variable(_) => RowKind::Variable,
        cadrs_core::FeatureKind::SheetMetalModel(_) => RowKind::SheetMetalModel,
        cadrs_core::FeatureKind::ModifyJoint(_) => RowKind::ModifyJoint,
        k @ (cadrs_core::FeatureKind::SheetMetalLoft(_)
        | cadrs_core::FeatureKind::Form(_)
        | cadrs_core::FeatureKind::TagForm(_)) => {
            RowKind::Sm9(crate::sheetmetal_p3i9_ui::row_icon(k).unwrap_or("sketch"))
        }
        cadrs_core::FeatureKind::SheetMetal(x) => RowKind::SheetMetal(x.icon()),
        cadrs_core::FeatureKind::SheetMetalTool(x) => RowKind::SheetMetalTool(x.icon()),
        // P3I.6: a flat pattern extrude is an Extrude in the list.
        cadrs_core::FeatureKind::FlatExtrude(_) => RowKind::Extrude,
        cadrs_core::FeatureKind::DirectEdit(x) => RowKind::DirectEdit(match x.kind {
            cadrs_core::direct_edit::DirectEditKind::MoveFace => "offset",
            cadrs_core::direct_edit::DirectEditKind::DeleteFace => "delete",
            cadrs_core::direct_edit::DirectEditKind::Simplify => "surface",
        }),
        _ => RowKind::Sketch,
    }
}

/// The icon of a feature's kind, as its row in the feature list shows it (a node's header too).
pub(crate) fn feature_icon(kind: &cadrs_core::FeatureKind) -> &'static str {
    row_kind(kind).icon()
}

impl RowKind {
    fn icon(self) -> &'static str {
        match self {
            RowKind::Extrude => "extrude",
            RowKind::Revolve => "revolve",
            RowKind::Boolean => "boolean",
            RowKind::DeletePart => "remove-circle",
            RowKind::Fillet => "fillet",
            RowKind::Chamfer => "chamfer",
            RowKind::Shell => "shell",
            RowKind::Dome => "dome",
            RowKind::Sketch3d => "sketch-3d",
            RowKind::Wrap => "wrap",
            RowKind::Hole => "hole",
            RowKind::Plane => "plane",
            RowKind::Sweep => "sweep",
            RowKind::Loft => "loft",
            RowKind::Split => "split",
            RowKind::LinearPattern => "linear-pattern",
            RowKind::CircularPattern => "circular-pattern",
            RowKind::CurvePattern => "spline",
            RowKind::ScalePattern => "scale-pattern",
            RowKind::Mirror => "mirror",
            RowKind::MateConnector => "mate-connector",
            RowKind::Draft => "draft",
            // Stand-in (see `docs/icon-migration.md`).
            RowKind::Derived => "file-import",
            RowKind::Custom => "custom-feature",
            RowKind::Transform => "transform",
            RowKind::Composite => "composite-part",
            RowKind::Publish => "publish-geometry",
            RowKind::Import => "file-import",
            RowKind::Image => "image",
            RowKind::Thicken => "thicken",
            // cadrs_icons has no helix or fill icon yet (recorded in PROGRESS.md).
            RowKind::Helix => "thread",
            RowKind::Thread => "thread",
            RowKind::Rib => "rib",
            RowKind::Gear => "gear",
            RowKind::Frame => "frame",
            RowKind::FrameTrim => "frame-trim",
            RowKind::CutList => "cut-list-feature",
            RowKind::Fill => "surface",
            RowKind::Enclose => "enclose",
            RowKind::Variable => "variables",
            RowKind::SheetMetalModel => "sheet-metal-model",
            RowKind::ModifyJoint => "sheet-metal-modify-joint",
            RowKind::Sm9(icon) => icon,
            RowKind::SheetMetal(icon) => icon,
            RowKind::SheetMetalTool(icon) => icon,
            RowKind::DirectEdit(icon) => icon,
            _ => "sketch",
        }
    }

    fn is_sketch(self) -> bool {
        matches!(
            self,
            RowKind::Sketch | RowKind::ConsumedSketch | RowKind::ReferencedSketch
        )
    }
}

/// Rebuilds the feature rows when the features or the edited sketch change.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn rebuild_feature_rows(
    doc: Option<Res<ActiveDocument>>,
    session: Option<Res<SketchSession>>,
    mut q_rows: Query<(
        Entity,
        Ref<FeatureRows>,
        &mut cadrs_ui::virtual_rows::VirtualRows,
    )>,
    mut q_error: Query<&mut Node, With<FeatureErrorIcon>>,
    theme: Res<Theme>,
    mut last: Local<Option<FeatureRowsKey>>,
    mut language: Local<&'static str>,
    (errors, under, faces_lost, atlas): (
        Res<crate::sketch_constrain::SketchErrors>,
        Res<crate::sketch_constrain::SketchUnderDefined>,
        Res<crate::sketch_constrain::SketchFacesLost>,
        Res<cadrs_ui::IconAtlas>,
    ),
    (cache, extrude, applied, units): (
        Res<crate::parts::PartCache>,
        Option<Res<crate::extrude::ExtrudeSession>>,
        Option<Res<crate::applied::AppliedSession>>,
        Res<crate::WorkspaceUnits>,
    ),
    (deps, over): (
        Res<crate::feature_list::ShowDependencies>,
        Res<crate::parts::PartOverride>,
    ),
    (derived_open, link_status, derived_session, components_open, folders_closed): (
        Res<crate::derived_ui::DerivedOpen>,
        Res<crate::linked::LinkStatus>,
        Option<Res<crate::derived_ui::DerivedSession>>,
        Res<crate::derived_ui::ComponentsOpen>,
        Res<crate::derived_ui::DerivedFoldersClosed>,
    ),
    mut row_slots: ResMut<FeatureRowSlots>,
    mut was_present: Local<[bool; 4]>,
    mut commands: Commands,
) {
    let Some(doc) = doc else {
        return;
    };
    let Some((container, added, mut window)) = q_rows
        .iter_mut()
        .next()
        .map(|(e, r, w)| (e, r.is_added(), w))
    else {
        return;
    };
    // Nothing to build again while all that the rows show is as it was: the key over a large
    // studio's features cost every frame half a millisecond. (Each optional input counts as
    // changed when it comes or goes.)
    let present = [
        session.is_some(),
        extrude.is_some(),
        applied.is_some(),
        derived_session.is_some(),
    ];
    let inputs_changed = doc.is_changed()
        || theme.is_changed()
        || session.as_ref().is_some_and(|r| r.is_changed())
        || errors.is_changed()
        || under.is_changed()
        || faces_lost.is_changed()
        || atlas.is_changed()
        || cache.is_changed()
        || extrude.as_ref().is_some_and(|r| r.is_changed())
        || applied.as_ref().is_some_and(|r| r.is_changed())
        || units.is_changed()
        || deps.is_changed()
        || over.is_changed()
        || derived_open.is_changed()
        || link_status.is_changed()
        || derived_session.as_ref().is_some_and(|r| r.is_changed())
        || components_open.is_changed()
        || folders_closed.is_changed()
        || *was_present != present
        // The interface's language (the count's label).
        || *language != cadrs_ui::i18n::language();
    *was_present = present;
    if !added && !window.is_changed() && !inputs_changed && last.is_some() {
        return;
    }
    let Some(el) = doc.active_element() else {
        return;
    };
    let all = el.features();
    // P3G.5 (a P3G.4 minor): a new Derived feature waiting for its source in its open dialog is
    // neutral, not a red failed feature.
    let pending_derived = derived_session
        .as_ref()
        .filter(|s| s.is_new)
        .map(|s| s.feature)
        .filter(|id| {
            all.iter().any(|f| {
                f.id == *id
                    && matches!(&f.kind, cadrs_core::FeatureKind::Derived(d) if d.source.is_none())
            })
        });
    // Each sketch's eye, looked up once (per feature, a search of the list cost a large studio
    // a millisecond a frame).
    let visibility: std::collections::HashMap<FeatureId, bool> = match &el.kind {
        cadrs_core::ElementKind::PartStudio {
            sketch_visibility, ..
        } => sketch_visibility.iter().copied().collect(),
        _ => Default::default(),
    };
    let features: Vec<FeatureRowKey> = all
        .iter()
        // A sketch with conflicting constraints shows as an error too (`screens/15`).
        .map(|f| {
            let kind = match row_kind(&f.kind) {
                RowKind::Sketch if cache.hidden_sketches.contains(&f.id) => RowKind::ConsumedSketch,
                RowKind::Sketch if cache.preview_sketches.contains(&f.id) => {
                    RowKind::ReferencedSketch
                }
                k => k,
            };
            // A feature the rebuild failed (P3.1): red, with the reason as its tooltip. A
            // sketch in error gets its reason too (P3.2 judge).
            let pending = pending_derived == Some(f.id);
            let failed = cache
                .errors
                .get(&f.id)
                .cloned()
                .filter(|_| !pending)
                .or_else(|| {
                    f.sketch()?;
                    if faces_lost.0.contains(&f.id) {
                        Some(tr("shell-doc-sketch-face-gone"))
                    } else if errors.0.contains(&f.id) {
                        Some(tr("shell-doc-sketch-errors"))
                    } else {
                        None
                    }
                });
            (
                f.id,
                f.name.clone(),
                pending || (f.is_valid() && !errors.0.contains(&f.id) && failed.is_none()),
                under.0.contains(&f.id),
                kind,
                failed,
                // A Plane's eye only (#66); a sketch's also follows the features using it.
                if kind == RowKind::Plane {
                    visibility.get(&f.id) != Some(&false)
                } else {
                    !cache.hidden_sketches.contains(&f.id)
                },
                cache.warnings.get(&f.id).cloned(),
                match &f.kind {
                    cadrs_core::FeatureKind::Variable(v) => Some(v.display(&units.0)),
                    _ => None,
                },
            )
        })
        .collect();
    let editing = session
        .as_ref()
        .map(|s| s.feature)
        .or(extrude.as_ref().map(|s| s.feature))
        .or(applied.as_ref().map(|s| s.feature));
    let state = crate::feature_list::list_state(el, &cache, &over, &deps);
    // P3G.4: Derived rows' chevrons, children and linked icons.
    let derived_rows: Vec<DerivedRowKey> = all
        .iter()
        .filter_map(|f| {
            let cadrs_core::FeatureKind::Derived(d) = &f.kind else {
                return None;
            };
            let open = derived_open.0.contains(&f.id);
            let children = if open {
                let view = d.board.as_ref().map(|b| b.options.view);
                let comps = components_open.0.contains(&f.id);
                crate::derived_ui::children(&cache, d, f.id, view, comps, &folders_closed.0)
                    .into_iter()
                    .map(|(c, n, i, depth)| {
                        let shown = match c {
                            crate::derived_ui::DerivedChild::Part(p) => {
                                !el.part_prop(p).is_some_and(|x| x.hidden)
                            }
                            // A component hidden by the layout view shows as hidden too.
                            crate::derived_ui::DerivedChild::Component(p) => {
                                !el.part_prop(p).is_some_and(|x| x.hidden)
                                    && !cache.layout_hidden.contains(&p)
                            }
                            crate::derived_ui::DerivedChild::BoardView(_) => {
                                view != Some(cadrs_core::pcb::board3d::BoardView::Layout)
                            }
                            crate::derived_ui::DerivedChild::Components(_) => {
                                !cache.derived.get(&f.id).is_some_and(|o| {
                                    !o.footprints.is_empty()
                                        && o.footprints.iter().all(|(p, _)| {
                                            el.part_prop(*p).is_some_and(|x| x.hidden)
                                        })
                                })
                            }
                            crate::derived_ui::DerivedChild::Sketch(s) => {
                                !cache.hidden_sketches.contains(&s)
                            }
                            crate::derived_ui::DerivedChild::Plane(s)
                            | crate::derived_ui::DerivedChild::Curve(s) => {
                                visibility.get(&s) != Some(&false)
                            }
                            _ => true,
                        };
                        (c, n, i, shown, depth)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let icon = match (d.source, d.copy) {
                (Some(r), Some(copy)) => {
                    let site = cadrs_core::link_update::RefSite::Derived {
                        element: el.id,
                        feature: f.id,
                    };
                    let (tip, icon) =
                        crate::linked::link_badge(&doc.doc, &link_status, &r, copy, site);
                    Some((icon, tip))
                }
                _ => None,
            };
            let summary = if open {
                (Vec::new(), String::new())
            } else {
                crate::derived_ui::summary(&cache, f.id)
            };
            Some((f.id, open, children, icon, summary))
        })
        .collect();
    let key = (
        features,
        editing,
        el.folders().to_vec(),
        state,
        derived_rows,
    );
    // Rebuilt when what the rows show changes, a long list scrolled to rows not built, or the
    // interface's language changed.
    let now = cadrs_ui::i18n::language();
    if !added && !window.is_changed() && last.as_ref() == Some(&key) && *language == now {
        return;
    }
    *language = now;
    let any_invalid = key.0.iter().any(|(_, _, valid, ..)| !valid);
    let _ = &key.2;
    for mut n in &mut q_error {
        let d = if any_invalid {
            Display::Flex
        } else {
            Display::None
        };
        if n.display != d {
            n.display = d;
        }
    }
    let t = theme.clone();
    let folders = key.2.clone();
    let state = key.3.clone();
    // A long list builds the rows near what it shows (its window), spacers standing in for the
    // rest; its length is taken from the last build, or from the features before the first.
    let windowed = window.window_for(window.total.max(key.0.len()));
    let mut slots = cadrs_ui::virtual_rows::Slots::new(windowed.clone());
    row_slots.0.clear();
    commands.entity(container).despawn_children();
    commands.entity(container).with_children(|c| {
        let above = windowed.is_some().then(|| {
            c.spawn(cadrs_ui::virtual_rows::spacer("feature-rows-above", 0.0))
                .id()
        });
        let mut bar_placed = false;
        for (index, (id, name, valid, under_defined, kind, failed, shown, warning, value)) in
            key.0.iter().enumerate()
        {
            // P3.9: the rollback bar, before the first row below it.
            if !bar_placed && index >= state.bar {
                if slots.take(ROLLBACK_BAR_PITCH) {
                    c.spawn(crate::feature_list::rollback_bar(&t, false));
                }
                bar_placed = true;
            }
            let inactive = state.inactive(index, *id);
            let suppressed = state.suppressed.contains(id);
            // P3.6: a folder shows at its first feature; closed, its features are hidden.
            let folder = folders.iter().find(|f| f.features.contains(id));
            if let Some(f) = folder {
                let first = f.features.first() == Some(id);
                if first {
                    // (Placed by its index too: a rebuild's list follows a closed folder.)
                    row_slots.0.insert(f.id, slots.next_index());
                }
                if first && slots.take(FEATURE_ROW_PITCH) {
                    let open = f.open;
                    let count = f.features.len().to_string();
                    let mut row = c.spawn(crate::feature_folders::folder_row_counted(
                        &t,
                        f.id,
                        &f.name,
                        count,
                        open,
                        index >= state.bar,
                    ));
                    // Show dependencies (P3.11): a closed folder holding parents or children is
                    // tinted as they would be, so they aren't lost inside it.
                    if !open {
                        let tint = if f.features.iter().any(|x| state.parents.contains(x)) {
                            Some((
                                crate::feature_list::PARENT_BG,
                                crate::feature_list::PARENT_SWATCH,
                            ))
                        } else if f.features.iter().any(|x| state.children.contains(x)) {
                            Some((
                                crate::feature_list::CHILD_BG,
                                crate::feature_list::CHILD_SWATCH,
                            ))
                        } else {
                            None
                        };
                        if let Some((bg, stripe)) = tint {
                            row.insert(Visuals {
                                background: StateColors::new(
                                    bg,
                                    t.list_hover,
                                    t.list_active,
                                    Color::NONE,
                                )
                                .with_selected(t.list_selected),
                                border: StateColors::all(Color::NONE),
                                foreground: StateColors::all(t.foreground),
                                focus_ring: t.focus_ring,
                            });
                            row.with_children(|r| {
                                r.spawn((
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(0.0),
                                        top: Val::Px(0.0),
                                        bottom: Val::Px(0.0),
                                        width: Val::Px(3.0),
                                        ..default()
                                    },
                                    BackgroundColor(stripe),
                                    Pickable::IGNORE,
                                ));
                            });
                        }
                    }
                    row.entry::<Node>().and_modify(|mut n| {
                        n.height = Val::Px(22.0);
                        n.margin =
                            UiRect::new(Val::Px(2.0), Val::Px(7.0), Val::Px(1.0), Val::Px(1.0));
                        n.padding = UiRect::left(Val::Px(2.0));
                    });
                }
                if !f.open {
                    continue;
                }
            }
            let edited = editing == Some(*id);
            // P3I.9: a Form hidden with its eye is greyed out too (`form-12.png`), and a Plane
            // feature hidden with its eye (or H), as a hidden default plane's row is.
            let consumed = *kind == RowKind::ConsumedSketch
                || (matches!(*kind, RowKind::Sm9("sheet-metal-form") | RowKind::Plane) && !*shown);
            let fg = if inactive {
                // Rolled back or suppressed (P3.9): grey, whatever else it is.
                crate::feature_list::ROLLED_BACK_FG
            } else if !*valid {
                t.feature_error
            } else if warning.is_some() {
                FEATURE_WARNING
            } else if consumed {
                // Greyed out: hidden, or used by an extrude (`screens/24`).
                crate::feature_list::hidden_fg(&t)
            } else {
                t.foreground
            };
            let rest = if state.dependency_of == Some(*id) {
                t.list_selected
            } else if let Some(bg) = state.dependency_background(*id) {
                // Show dependencies (P3.9, PS11.2): parents amber, children blue.
                bg
            } else if *kind == RowKind::ReferencedSketch {
                // The open dialog's input: a soft fill, in either scheme.
                t.control_hover
            } else {
                Color::NONE
            };
            let visuals = Visuals {
                background: StateColors::new(
                    if edited { t.feature_editing } else { rest },
                    if edited {
                        t.feature_editing
                    } else {
                        t.list_hover
                    },
                    if edited {
                        t.feature_editing
                    } else {
                        t.list_active
                    },
                    Color::NONE,
                )
                .with_selected(if edited {
                    t.feature_editing
                } else {
                    t.list_selected
                }),
                border: StateColors::all(Color::NONE),
                foreground: StateColors::all(fg),
                focus_ring: t.focus_ring,
            };
            let row_name = tab_node_name(name).replacen("tab-", "feature-", 1);
            let mut item = TreeItem::new(row_name.clone(), name.clone());
            let derived = key.4.iter().find(|x| x.0 == *id);
            if let Some((_, open, ..)) = derived {
                // P3G.4 (DV3.5): the chevron opens what it brought in.
                item = item.disclosure(Some(*open));
            }
            // P3I.9 (SM20, `form-10.png`): a Form's eye shows or hides its sketch on the flat view,
            // and a Plane's the plane (#66).
            if kind.is_sketch()
                || matches!(*kind, RowKind::Sm9("sheet-metal-form") | RowKind::Plane)
            {
                // The eye shows or hides the sketch (PS1.5); it shows while the row is hovered.
                let tip = tr_with(
                    if *shown {
                        "shell-doc-hide-named"
                    } else {
                        "shell-doc-show-named"
                    },
                    &[("name", name.as_str())],
                );
                item = item
                    .toggle(
                        format!("{row_name}-visibility"),
                        "visible",
                        "hidden",
                        *shown,
                    )
                    .toggle_tooltip(tip);
            }
            let in_folder = folder.is_some();
            row_slots.0.insert(*id, slots.next_index());
            if slots.take(FEATURE_ROW_PITCH) {
                let mut row = c.spawn((
                    item.icon(kind.icon(), 16.0)
                        // A failed rebuild tints the icon too (NOTES.md "Errors"); not while its
                        // dialog waits for input (`screens/22`: only the name is red).
                        .icon_color(if inactive {
                            // P3D.1 judge: a full-colour icon (a fillet's) fades as the grey glyphs do.
                            crate::feature_list::rolled_back_icon(atlas.is_full_colour(kind.icon()))
                        } else if failed.is_some() && !edited {
                            t.feature_error
                        } else if warning.is_some() && !edited {
                            FEATURE_WARNING
                        } else if consumed {
                            crate::feature_list::hidden_icon(&t)
                        } else {
                            t.muted_foreground
                        })
                        // Under-defined: a blue "−" badge (`screens/14`; gone when fully
                        // defined, `screens/17`).
                        .icon_badge(
                            (*under_defined && *valid && !consumed)
                                .then_some(Color::srgb_u8(0x2b, 0x64, 0xc0)),
                        )
                        // Bold in the references; ExtraBold draws with the same ink here (Bevy
                        // blends glyph coverage in linear space, so text draws lighter).
                        .weight(if edited {
                            FontWeight::EXTRA_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .left(if folder.is_some() { 20.0 } else { 4.0 })
                        .editable()
                        .strikethrough(suppressed)
                        // P3D.1 (IR5.4): below the rollback bar (or the feature being edited): grey
                        // and italic, as `ex1-step3.png` draws them.
                        .italic(index >= state.bar && !suppressed)
                        // A Variable's value with its unit, at the row's right.
                        .trailing(value.clone(), t.muted_foreground)
                        .build(&t),
                    FeatureRow(*id),
                    PickRow(Pick::Feature(*id)),
                    cadrs_ui::DoubleClickable,
                    ContextMenuTarget,
                ));
                row.insert(visuals).insert_if(
                    cadrs_ui::Tooltip::error(failed.clone().unwrap_or_default()),
                    || failed.is_some(),
                );
                // A sketch's status beside its row while it is hovered, as Onshape shows it ("Sketch 4
                // (Hidden) is not fully defined"); the viewport draws its curves in the hover orange.
                if kind.is_sketch() && failed.is_none() && warning.is_none() {
                    let status = match (*shown, *under_defined) {
                        (true, true) => "shell-doc-sketch-under-defined",
                        (true, false) => "shell-doc-sketch-fully-defined",
                        (false, true) => "shell-doc-sketch-hidden-under-defined",
                        (false, false) => "shell-doc-sketch-hidden-fully-defined",
                    };
                    row.insert(cadrs_ui::Tooltip::beside(tr_with(
                        status,
                        &[("name", name.as_str())],
                    )));
                }

                if let Some(f) = folder {
                    row.insert(crate::feature_folders::InFolder(f.id));
                }
                // Show dependencies (P3.11): a stripe in the legend's swatch colour at the row's left
                // edge, so the rows read as what the legend names.
                let stripe = if state.parents.contains(id) {
                    Some(crate::feature_list::PARENT_SWATCH)
                } else if state.children.contains(id) {
                    Some(crate::feature_list::CHILD_SWATCH)
                } else {
                    None
                };
                if let Some(c) = stripe {
                    row.with_children(|r| {
                        r.spawn((
                            Name::new(format!("{row_name}-dependency")),
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Px(0.0),
                                top: Val::Px(0.0),
                                bottom: Val::Px(0.0),
                                width: Val::Px(3.0),
                                ..default()
                            },
                            BackgroundColor(c),
                            Pickable::IGNORE,
                        ));
                    });
                }
                // P3.10 (PS11.1): a warning's reason on the row and on a warning glyph after its name.
                if let Some(reason) = warning.clone().filter(|_| failed.is_none() && !edited) {
                    row.insert(cadrs_ui::Tooltip::new(reason.clone()));
                    // Right after the name on every row (P3D.1: a sketch's eye comes after it).
                    let glyph = row
                        .commands()
                        .spawn((
                            Name::new(format!("{row_name}-warning")),
                            cadrs_ui::icon::icon_in(
                                "warning-filled",
                                14.0,
                                t.warning_icon,
                                Node {
                                    margin: UiRect::left(Val::Px(-2.0)),
                                    ..default()
                                },
                            ),
                            cadrs_ui::Tooltip::new(reason),
                        ))
                        .id();
                    row.insert_children(2, &[glyph]);
                }
                // A failed feature: a red ⓘ after its name, which shows the reason too (NOTES.md
                // "Errors"): a filled red info glyph, as `screens/15` and `05c` draw it.
                if let Some(reason) = failed.clone().filter(|_| !edited) {
                    // Right after the name on every row (P3D.1: a sketch's eye comes after it).
                    let glyph = row
                        .commands()
                        .spawn((
                            Name::new(format!("{row_name}-info")),
                            cadrs_ui::icon::icon_in(
                                "info-filled",
                                14.0,
                                t.feature_error,
                                Node {
                                    margin: UiRect::left(Val::Px(-2.0)),
                                    ..default()
                                },
                            ),
                            cadrs_ui::Tooltip::error(reason),
                        ))
                        .id();
                    row.insert_children(2, &[glyph]);
                }
                // IR5.5: a feature with a suppression variable shows it in a tag after its name
                // ("#withHole"), grey with the row while it suppresses.
                if let Some((_, label)) = state.suppress_vars.iter().find(|(f, _)| f == id) {
                    let (when, colour) = if suppressed {
                        (
                            "shell-doc-currently-suppressed",
                            crate::feature_list::ROLLED_BACK_FG,
                        )
                    } else {
                        ("shell-doc-currently-active", t.muted_foreground)
                    };
                    let rule = label.strip_prefix("not ").map_or_else(
                        || {
                            tr_with(
                                "shell-doc-suppressed-while-false",
                                &[("variable", label.as_str())],
                            )
                        },
                        |l| tr_with("shell-doc-suppressed-while-true", &[("variable", l)]),
                    );
                    let tag = row
                        .commands()
                        .spawn((
                            cadrs_ui::Tag::new(
                                format!("{row_name}-suppression-variable"),
                                label.clone(),
                            )
                            .color(colour)
                            .outline()
                            .build(&t),
                            cadrs_ui::Tooltip::new(format!("{rule} · {}", tr(when))),
                        ))
                        // Hoverable for its tooltip; clicks go to the row.
                        .insert(Pickable {
                            should_block_lower: false,
                            is_hoverable: true,
                        })
                        .id();
                    row.insert_children(2, &[tag]);
                }
                // A closed Derived row says what it brought in: each kind's icon and how many,
                // at the row's end, the words in its tooltip (#453).
                if let Some((_, false, _, _, (kinds, words))) = derived
                    && !kinds.is_empty()
                {
                    let muted = t.muted_foreground;
                    let font = t.font(t.font_xs, bevy::text::FontWeight::MEDIUM);
                    let (kinds, words) = (kinds.clone(), words.clone());
                    let n = format!("{row_name}-summary");
                    row.with_children(|r| {
                        r.spawn((
                            Name::new(n),
                            Node {
                                margin: UiRect::new(Val::Auto, Val::Px(4.0), Val::ZERO, Val::ZERO),
                                column_gap: Val::Px(2.0),
                                align_items: AlignItems::Center,
                                flex_shrink: 0.0,
                                ..default()
                            },
                            // (One line: wrapped to the counts' own width, it ran a word a line.)
                            cadrs_ui::Tooltip::new(words.replace(' ', "\u{a0}")),
                            Pickable {
                                should_block_lower: false,
                                is_hoverable: true,
                            },
                        ))
                        .with_children(|s| {
                            for (i, (icon, count)) in kinds.into_iter().enumerate() {
                                s.spawn((
                                    cadrs_ui::icon::icon_in(
                                        icon,
                                        11.0,
                                        muted,
                                        Node {
                                            margin: UiRect::left(Val::Px(if i == 0 {
                                                0.0
                                            } else {
                                                4.0
                                            })),
                                            ..default()
                                        },
                                    ),
                                    Pickable::IGNORE,
                                ));
                                s.spawn((
                                    Text::new(count.to_string()),
                                    font.clone(),
                                    TextColor(muted),
                                    Pickable::IGNORE,
                                ));
                            }
                        });
                    });
                }
                // P3G.4 (DV1.3, ER X2): a Derived feature's linked icon, as an instance's.
                if let Some((_, _, _, Some((icon, tip)), _)) = derived {
                    let (icon, tip, fid) = (*icon, tip.clone(), *id);
                    let n = format!("{row_name}-linked");
                    // (After the counts, which take the row's free space: in a box of its own,
                    // so its own push to the row's end has none left.)
                    let counted =
                        matches!(derived, Some((_, false, _, _, (k, _))) if !k.is_empty());
                    row.with_children(|r| {
                        if counted {
                            r.spawn((
                                Node {
                                    flex_shrink: 0.0,
                                    margin: UiRect::right(Val::Px(2.0)),
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|b| {
                                crate::linked::spawn_link_icon(
                                    b,
                                    n,
                                    icon,
                                    &tip,
                                    crate::linked::LinkTarget::Derived(fid),
                                )
                            });
                        } else {
                            crate::linked::spawn_link_icon(
                                r,
                                n,
                                icon,
                                &tip,
                                crate::linked::LinkTarget::Derived(fid),
                            )
                        }
                    });
                }
                row.entry::<Node>().and_modify(move |mut n| {
                    // Onshape's feature rows: a 22 px band inset from the panel edges; a folder's
                    // features indented under it (P3.9).
                    n.height = Val::Px(22.0);
                    n.margin = UiRect::new(Val::Px(2.0), Val::Px(7.0), Val::Px(1.0), Val::Px(1.0));
                    n.padding = UiRect::left(Val::Px(if in_folder { 18.0 } else { 2.0 }));
                });
            }
            // P3G.4 (DV3.5): an open Derived row's children, with their eyes.
            if let Some((_, true, kids, _, _)) = derived {
                use crate::derived_ui::DerivedChild as D;
                for (child, label, icon, shown, depth) in kids {
                    if !slots.take(FEATURE_ROW_PITCH) {
                        continue;
                    }
                    let kind = match child {
                        D::Part(_) => "part",
                        D::Sketch(_) => "sketch",
                        D::Plane(_) => "plane",
                        D::Connector(_) => "connector",
                        D::Curve(_) => "curve",
                        D::BoardView(_) => "board-view",
                        D::Components(_) => "components",
                        D::Component(_) => "component",
                        D::Folder(..) => "folder",
                    };
                    let cname = match child {
                        D::BoardView(_) | D::Components(_) => format!("{row_name}-{kind}"),
                        _ => format!("{row_name}-{kind}-{}", crate::linked::slug(label)),
                    };
                    let left = if in_folder { 38.0 } else { 26.0 } + 14.0 * f32::from(*depth);
                    let mut ci = TreeItem::new(cname.clone(), label.clone())
                        .icon(*icon, 14.0)
                        .left(left)
                        .muted(!shown && !matches!(child, D::BoardView(_)));
                    match child {
                        D::Part(_) | D::Component(_) | D::Sketch(_) | D::Plane(_) | D::Curve(_) => {
                            let tip = tr_with(
                                if *shown {
                                    "shell-doc-hide-named"
                                } else {
                                    "shell-doc-show-named"
                                },
                                &[("name", label.as_str())],
                            );
                            ci = ci
                                .toggle(format!("{cname}-visibility"), "visible", "hidden", *shown)
                                .toggle_tooltip(tip);
                        }
                        // The board's view: 3D model or layout, a segmented control after it.
                        D::BoardView(_) => {}
                        D::Components(f) => {
                            let open = components_open.0.contains(f);
                            let tip = tr(if *shown {
                                "shell-doc-hide-components"
                            } else {
                                "shell-doc-show-components"
                            });
                            ci = ci
                                .disclosure(Some(open))
                                .toggle(format!("{cname}-visibility"), "visible", "hidden", *shown)
                                .toggle_tooltip(tip);
                        }
                        // A source folder: its chevron opens and closes it.
                        D::Folder(f, id) => {
                            ci = ci.disclosure(Some(!folders_closed.0.contains(&(*f, *id))));
                        }
                        D::Connector(_) => {}
                    }
                    let pick = match child {
                        D::Part(p) | D::Component(p) => Pick::Part(*p),
                        D::Sketch(s)
                        | D::Plane(s)
                        | D::Connector(s)
                        | D::Curve(s)
                        | D::BoardView(s)
                        | D::Components(s)
                        | D::Folder(_, s) => Pick::Feature(*s),
                    };
                    let mut crow = c.spawn((ci.build(&t), *child, PickRow(pick)));
                    if let D::BoardView(_) = child {
                        let seg = cadrs_ui::Segmented::new(format!("{cname}-segments"))
                            .option("3D", None, tr("shell-doc-board-3d-tooltip"))
                            .option(
                                tr("shell-doc-board-layout"),
                                None,
                                tr("shell-doc-board-layout-tooltip"),
                            )
                            .selected(usize::from(!*shown))
                            .build(&t);
                        crow.with_children(|r| {
                            r.spawn((
                                Node {
                                    flex_grow: 1.0,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ));
                            r.spawn((seg, *child));
                        });
                    }
                    if let Some(f) = folder {
                        crow.insert(crate::feature_folders::InFolder(f.id));
                    }
                    crow.entry::<Node>().and_modify(|mut n| {
                        n.height = Val::Px(22.0);
                        n.margin =
                            UiRect::new(Val::Px(2.0), Val::Px(7.0), Val::Px(1.0), Val::Px(1.0));
                    });
                }
            }
        }
        if !bar_placed && slots.take(ROLLBACK_BAR_END_PITCH) {
            c.spawn(crate::feature_list::rollback_bar(&t, true));
        }
        if let Some(above) = above {
            let (h_above, h_below) = slots.spacers();
            c.commands()
                .entity(above)
                .entry::<Node>()
                .and_modify(move |mut n| n.height = Val::Px(h_above));
            c.spawn(cadrs_ui::virtual_rows::spacer(
                "feature-rows-below",
                h_below,
            ));
        }
    });
    window.bypass_change_detection().total = slots.count();
    *last = Some(key);
}

/// P3D.1 (IR4.6, IR5.1): clicking the Features header's red "!" selects the first failing
/// feature in list order (fix errors top to bottom, the course's advice), opening its folder.
fn on_error_icon_click(
    ev: On<PointerClick>,
    q: Query<(), With<FeatureErrorIcon>>,
    mut commands: Commands,
) {
    if !q.contains(ev.entity) {
        return;
    }
    commands.queue(|world: &mut World| {
        let Some(first) = first_failing_feature(world) else {
            return;
        };
        world.resource_mut::<crate::viewport::Selection>().0 = vec![Pick::Feature(first)];
        // A closed folder holding it opens, so the row shows.
        let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
            return;
        };
        let Some(el) = doc.active_element() else {
            return;
        };
        let element = el.id;
        let folder = el.folder_of(first).filter(|f| !f.open).map(|f| f.id);
        if let Some(folder) = folder {
            let _ = doc.execute(&cadrs_core::commands::SetFolder {
                element,
                folder,
                open: Some(true),
                name: None,
            });
        }
    });
}

/// The first feature in list order that failed (a red row): its rebuild failed, or it is a
/// sketch in error.
pub fn first_failing_feature(world: &World) -> Option<FeatureId> {
    let doc = world.get_resource::<ActiveDocument>()?;
    let el = doc.active_element()?;
    let cache = world.resource::<crate::parts::PartCache>();
    let sketch_errors = world.get_resource::<crate::sketch_constrain::SketchErrors>();
    let faces_lost = world.get_resource::<crate::sketch_constrain::SketchFacesLost>();
    el.features().iter().find_map(|f| {
        let failed = cache.errors.contains_key(&f.id)
            || !f.is_valid()
            || sketch_errors.is_some_and(|e| e.0.contains(&f.id))
            || faces_lost.is_some_and(|l| l.0.contains(&f.id));
        failed.then_some(f.id)
    })
}

fn on_feature_double_click(
    ev: On<cadrs_ui::DoubleClick>,
    q: Query<&FeatureRow>,
    mut commands: Commands,
) {
    if let Ok(row) = q.get(ev.entity) {
        let id = row.0;
        commands.queue(move |world: &mut World| {
            edit_feature(world, id);
            // A sketch opened this way is looked at square on, all of it in view.
            if world
                .get_resource::<crate::sketch::SketchSession>()
                .is_some_and(|s| s.feature == id && !s.waiting_for_plane)
            {
                crate::viewport::frame_sketch(world, id);
            }
        });
    }
}

/// A feature to bring into view in the feature list, once its row is laid out
/// ([`reveal_feature`]).
#[derive(Resource, Debug, Clone, Copy)]
struct RevealFeature {
    id: FeatureId,
    frames: u32,
}

/// Shows feature `id` in the feature list: opens its folder if closed, and scrolls the list to
/// its row (a feature opened from the view, which may be anywhere in a long list).
pub fn reveal_feature(world: &mut World, id: FeatureId) {
    let closed = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element())
        .and_then(|el| Some((el.id, el.folder_of(id).filter(|f| !f.open)?.id)));
    if let (Some((element, folder)), Some(mut doc)) =
        (closed, world.get_resource_mut::<ActiveDocument>())
    {
        let _ = doc.execute(&cadrs_core::commands::SetFolder {
            element,
            folder,
            open: Some(true),
            name: None,
        });
    }
    world.insert_resource(RevealFeature { id, frames: 0 });
}

/// Scrolls the feature list so the revealed feature's row is in view, once the rows rebuilt
/// for its open folder have their layout (given up after a second).
fn scroll_to_revealed(
    mut commands: Commands,
    reveal: Option<ResMut<RevealFeature>>,
    q_rows: Query<(&FeatureRow, &ComputedNode, &bevy::ui::UiGlobalTransform)>,
    q_container: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform), With<FeatureRows>>,
    slots: Res<FeatureRowSlots>,
    mut q_scroll: Query<(
        &Name,
        &ComputedNode,
        &bevy::ui::UiGlobalTransform,
        &mut ScrollPosition,
    )>,
) {
    let Some(mut reveal) = reveal else { return };
    reveal.frames += 1;
    if reveal.frames > 60 {
        commands.remove_resource::<RevealFeature>();
        return;
    }
    // (A frame for the rows to be rebuilt and one for their layout.)
    if reveal.frames < 3 {
        return;
    }
    let row = q_rows
        .iter()
        .find(|(r, n, _)| r.0 == reveal.id && n.size().y > 0.0);
    let Some((_, list, list_at, mut pos)) = q_scroll
        .iter_mut()
        .find(|(n, ..)| n.as_str() == "feature-scroll")
    else {
        return;
    };
    let s = list.inverse_scale_factor();
    let span = |n: &ComputedNode, at: &bevy::ui::UiGlobalTransform| {
        let half = n.size().y * s / 2.0;
        (at.translation.y * s - half, at.translation.y * s + half)
    };
    // A long list builds only the rows near what it shows: a row out of its window is placed by
    // its index and scrolled to, and the frames after, built, placed exactly.
    let (top, bottom) = match row {
        Some((_, row, row_at)) => span(row, row_at),
        None => {
            let Some(top) = q_container
                .single()
                .ok()
                .and_then(|(n, at)| feature_row_screen_top(reveal.id, &slots, n, at))
            else {
                return;
            };
            (top, top + FEATURE_ROW_PITCH)
        }
    };
    let (view_top, view_bottom) = span(list, list_at);
    let max = ((list.content_size().y - list.size().y) * s).max(0.0);
    if top < view_top {
        pos.y = (pos.y - (view_top - top)).clamp(0.0, max);
    } else if bottom > view_bottom {
        pos.y = (pos.y + (bottom - view_bottom)).clamp(0.0, max);
    }
    if row.is_some() {
        commands.remove_resource::<RevealFeature>();
    }
}

/// Opens a feature's dialog: a sketch, an extrude or a Boolean.
pub fn edit_feature(world: &mut World, id: FeatureId) {
    // P3G.3: a linked document open read-only can't be edited.
    if crate::linked_session::refuse(world) {
        return;
    }
    let kind = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element()?.feature(id).map(|f| f.kind.clone()));
    let Some(kind) = kind else { return };
    if matches!(kind, cadrs_core::FeatureKind::DeletePart(_)) {
        return;
    }
    // P3.9: a feature below the rollback bar or suppressed isn't built, so it can't be edited.
    let can_edit = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element())
        .is_some_and(|el| crate::feature_list::editable(el, id));
    if !can_edit {
        return;
    }
    if world.contains_resource::<crate::image_dialog::ImageSession>() {
        crate::image_dialog::finish(world);
    }
    if matches!(kind, cadrs_core::FeatureKind::Image(_)) {
        // Issue #10.
        crate::image_dialog::edit_image(world, id);
    } else if crate::applied::AppliedKind::of(&kind).is_some() {
        crate::applied::edit(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Boolean(_)) {
        crate::boolean::edit_boolean(world, id);
    } else if crate::composite_ui::edits(&kind) {
        crate::composite_ui::edit(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::ModifyJoint(_)) {
        // P3I.3.
        crate::sheetmetal_joint_ui::edit(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Import(_)) {
        crate::import_dialog::edit_import(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Extrude(_)) {
        crate::extrude::edit_extrude(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Revolve(_)) {
        crate::revolve::edit_revolve(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Variable(_)) {
        crate::variables_ui::edit_variable(world, id);
    } else if matches!(kind, cadrs_core::FeatureKind::Derived(_)) {
        // P3G.4 (DV3.6).
        crate::derived_ui::edit_derived(world, id);
    } else {
        if world.contains_resource::<crate::extrude::ExtrudeSession>() {
            crate::extrude::finish_session(world);
        }
        crate::sketch::edit_sketch(world, id);
    }
}

#[allow(clippy::too_many_arguments)]
fn on_feature_context_menu(
    ev: On<ContextMenuRequested>,
    q: Query<&FeatureRow>,
    doc: Option<Res<ActiveDocument>>,
    session: Option<Res<SketchSession>>,
    extrude: Option<Res<crate::extrude::ExtrudeSession>>,
    (cache, shown_dims, log): (
        Res<crate::parts::PartCache>,
        Res<crate::feature_menu::ShownDimensions>,
        Res<crate::history_panel::DocLog>,
    ),
    (mut tabs, mut clipboard): (
        ResMut<crate::tab_clipboard::TabClipboard>,
        Option<ResMut<bevy::clipboard::Clipboard>>,
    ),
    theme: Res<Theme>,
    mut commands: Commands,
) {
    let Ok(row) = q.get(ev.entity) else {
        return;
    };
    // Features on the clipboard (`crate::tab_clipboard`): "Paste <features> from <document>".
    let paste = tabs
        .peek(clipboard.as_deref_mut())
        .filter(|t| t.is_features())
        .map(|t| crate::tab_clipboard::paste_label(&t));
    let editing = session.as_ref().is_some_and(|s| s.feature == row.0)
        || extrude.as_ref().is_some_and(|s| s.feature == row.0);
    // Appearances (P3.5): a sketch's own, a part feature's for the faces it made.
    let kind = doc.as_ref().and_then(|d| {
        d.active_element()?
            .feature(row.0)
            .map(|f| (f.sketch().is_some(), f.is_part_feature()))
    });
    let is_sketch = kind.is_some_and(|k| k.0);
    let is_plane = doc
        .as_ref()
        .and_then(|d| d.active_element()?.feature(row.0))
        .is_some_and(|f| matches!(f.kind, cadrs_core::FeatureKind::Plane(_)));
    let appearance = match kind {
        Some((true, _)) => Some(
            MenuItem::new(
                "feature-sketch-appearance",
                tr("shell-doc-sketch-appearance"),
            )
            .icon("appearance"),
        ),
        Some((_, true)) => Some(
            MenuItem::new("feature-appearance", tr("shell-doc-feature-appearance"))
                .icon("appearance"),
        ),
        _ => None,
    };
    // P3.9: suppression, the rollback bar, folders and dependencies.
    let el = doc.as_ref().and_then(|d| d.active_element());
    let name = el
        .and_then(|el| el.feature(row.0))
        .map(|f| f.name.clone())
        .unwrap_or_default();
    // Suppressed by Suppress (Unsuppress undoes that, not a variable's suppression, IR5.5).
    let suppressed = el.is_some_and(|el| el.suppressed().contains(&row.0));
    let by_variable = el
        .and_then(|el| el.feature(row.0))
        .is_some_and(|f| f.suppress_by.is_some());
    let can_edit = el.is_some_and(|el| crate::feature_list::editable(el, row.0));
    let bar_at_end = el.is_none_or(|el| el.rollback_index() == el.features().len());
    let below_this = el.is_some_and(|el| {
        el.features()
            .iter()
            .position(|f| f.id == row.0)
            .is_some_and(|i| el.rollback_index() == i + 1)
    });
    let in_dialog = session.is_some() || extrude.is_some();
    let shown = if is_plane {
        el.is_some_and(|el| el.sketch_visibility(row.0) != Some(false))
    } else {
        !cache.hidden_sketches.contains(&row.0)
    };
    // P3D.1 (IR5.5): the items in the order `ex1-step2.png` shows them.
    let mut menu = Menu::new("feature-context-menu")
        .min_width(190.0)
        .item_height(22.0)
        .icon_size(14.0)
        .item(MenuItem::new("feature-rename", tr("common-rename")))
        .item(
            MenuItem::new("feature-edit", tr("common-edit-ellipsis"))
                .disabled(editing || !can_edit),
        )
        // Comments (`crate::collab::comments`): a comment tagged to the feature.
        .item(MenuItem::new("feature-add-comment", tr("common-add-comment")).icon("comments"));
    // P3D.4 (IR3.3): Repair on the feature's last healthy regeneration (not a Derived feature's:
    // its source is fixed by its own tab or version, P3G.4).
    let is_derived = el
        .and_then(|el| el.feature(row.0))
        .is_some_and(|f| matches!(f.kind, cadrs_core::FeatureKind::Derived(_)));
    if !is_derived {
        menu = menu.item(
            MenuItem::new(
                "feature-edit-healthy",
                tr_with("shell-doc-edit-healthy", &[("name", name.as_str())]),
            )
            .disabled(
                editing
                    || !can_edit
                    || !el.is_some_and(|el| crate::repair::has_healthy_moment(&log, el.id, row.0)),
            ),
        );
    }
    // P3G.4 (DV1.9, ER2.4, ER5, ER X2): a Derived feature's reference.
    let derived = el.and_then(|el| match &el.feature(row.0)?.kind {
        cadrs_core::FeatureKind::Derived(d) => Some((**d).clone()),
        _ => None,
    });
    if let Some(d) = &derived {
        match d.source {
            Some(r) if r.at != cadrs_core::external::RefAt::Workspace => {
                let label = if d.document_name.is_empty() {
                    d.source_name.clone()
                } else {
                    format!("{} ({})", d.document_name, d.version_name)
                };
                menu = menu
                    .separator()
                    .item(
                        MenuItem::new(
                            "feature-open-linked",
                            tr_with("shell-doc-open-linked-named", &[("source", label.as_str())]),
                        )
                        .icon("open-external"),
                    )
                    .item(
                        MenuItem::new("feature-update-linked", tr("shell-doc-update-linked"))
                            .icon("link"),
                    )
                    .item(if r.pinned {
                        MenuItem::new("feature-unpin-reference", tr("shell-doc-unpin-reference"))
                            .icon("location")
                    } else {
                        MenuItem::new("feature-pin-reference", tr("shell-doc-pin-reference"))
                            .icon("location")
                    });
            }
            Some(_) => {
                menu = menu
                    .separator()
                    .item(
                        MenuItem::new(
                            "feature-switch-to-source",
                            tr_with("shell-doc-switch-to", &[("name", d.source_name.as_str())]),
                        )
                        .icon("part-studio"),
                    )
                    .item(
                        MenuItem::new(
                            "feature-change-to-version",
                            tr("shell-doc-change-to-version"),
                        )
                        .icon("versions"),
                    );
            }
            None => {}
        }
        // A PCB Studio board: its 3D model or its layout.
        if let Some(b) = &d.board {
            let layout = b.options.view == cadrs_core::pcb::board3d::BoardView::Layout;
            let workspace = d.source.is_some_and(|r| {
                r.at == cadrs_core::external::RefAt::Workspace && r.document.is_none()
            });
            let linked = d
                .source
                .and_then(|r| doc.as_ref()?.doc.element(r.element))
                .and_then(|e| e.pcb())
                .and_then(|s| s.board(b.board))
                .is_some_and(|sb| sb.outline_link.is_some());
            menu = menu
                .separator()
                .item(
                    MenuItem::new("feature-board-edit", tr("shell-doc-board-edit-layout"))
                        .icon("edit")
                        .disabled(!workspace || in_dialog),
                )
                .item(if linked {
                    MenuItem::new("feature-board-unlink", tr("shell-doc-board-unlink"))
                        .icon("link")
                        .disabled(!workspace)
                } else {
                    MenuItem::new("feature-board-link", tr("shell-doc-board-link"))
                        .icon("link")
                        .disabled(!workspace || in_dialog)
                })
                .item(if layout {
                    MenuItem::new("feature-board-show-3d", tr("shell-doc-board-show-3d"))
                        .icon("board-3d")
                } else {
                    MenuItem::new(
                        "feature-board-show-layout",
                        tr("shell-doc-board-show-layout"),
                    )
                    .icon("pcb-studio")
                });
        }
    }
    if is_sketch {
        // A board from the sketch's regions.
        menu = menu.item(
            MenuItem::new("feature-create-board", tr("shell-doc-create-board"))
                .icon("pcb-studio")
                .disabled(editing || in_dialog),
        );
        menu = menu
            .item(MenuItem::new(
                "feature-copy-sketch",
                tr("shell-doc-copy-sketch"),
            ))
            .item(if shown_dims.0.contains(&row.0) {
                MenuItem::new("feature-hide-dimensions", tr("shell-doc-hide-dimensions"))
            } else {
                MenuItem::new("feature-show-dimensions", tr("shell-doc-show-dimensions"))
                    .disabled(editing)
            });
        // P3F.2 (P3.2): the sketch flat, for cutting machines.
        menu = menu.item(
            MenuItem::new("feature-export-dxf", tr("shell-doc-export-dxf")).icon("file-export"),
        );
    }
    // P3I.6 (SM14.1, SM15.1): a Sheet metal model's flat pattern, until the flat view's menu (P3I.3).
    if el
        .and_then(|el| el.feature(row.0))
        .is_some_and(|f| matches!(f.kind, cadrs_core::FeatureKind::SheetMetalModel(_)))
    {
        menu = menu
            .item(
                MenuItem::new("feature-flat-sketch", tr("shell-doc-flat-sketch"))
                    .icon("sketch")
                    .disabled(in_dialog),
            )
            .item(
                MenuItem::new("feature-flat-export", tr("shell-doc-flat-export"))
                    .icon("flat-pattern"),
            );
    }
    menu = menu
        .separator()
        .item(MenuItem::new(
            "feature-add-to-folder",
            tr("shell-doc-add-to-folder"),
        ))
        .separator();
    if is_sketch || is_plane {
        menu = menu.item(if shown {
            MenuItem::new("feature-hide", tr("common-hide")).icon("hidden")
        } else {
            MenuItem::new("feature-show", tr("common-show")).icon("visible")
        });
    }
    menu = menu
        .item(MenuItem::new(
            "feature-show-all-sketches",
            tr("shell-doc-show-all-sketches"),
        ))
        .separator()
        .item(
            MenuItem::new(
                "feature-section-view",
                tr("shell-doc-section-view-ellipsis"),
            )
            .icon("section-view")
            .disabled(in_dialog),
        )
        .separator()
        .item(if suppressed {
            MenuItem::new("feature-unsuppress", tr("common-unsuppress")).disabled(in_dialog)
        } else {
            MenuItem::new("feature-suppress", tr("common-suppress")).disabled(editing || in_dialog)
        })
        // Suppression driven by a variable (IR5.5) or a configuration.
        .item(
            MenuItem::new(
                "feature-dynamic-suppression",
                tr("shell-doc-dynamic-suppression"),
            )
            .submenu({
                let mut items: Vec<cadrs_ui::menu::MenuEntry> = vec![
                    MenuItem::new(
                        "feature-suppress-by-variable",
                        tr("shell-doc-suppress-by-variable"),
                    )
                    .disabled(editing || in_dialog)
                    .into(),
                ];
                if by_variable {
                    items.push(
                        MenuItem::new(
                            "feature-remove-suppression-variable",
                            tr("shell-doc-remove-suppression-variable"),
                        )
                        .disabled(in_dialog)
                        .into(),
                    );
                }
                if let Some(el) = el {
                    items.push(
                        crate::configuration_ui::suppress_entry(el, row.0)
                            .disabled(in_dialog)
                            .into(),
                    );
                }
                items
            }),
        );
    // Configure ▸ its fields (Configurations, `crate::configuration_ui`).
    if let Some(item) = el.and_then(|el| crate::configuration_ui::configure_entries(el, row.0)) {
        menu = menu.item(item.disabled(in_dialog));
    }
    menu = menu
        .separator()
        .item(
            MenuItem::new("feature-add-comment", tr("common-add-comment"))
                .icon("comments")
                .planned(),
        )
        .separator()
        .item(MenuItem::new(
            "feature-zoom-to",
            tr("common-zoom-to-selection"),
        ))
        // Every feature of this one's type (every sketch…), to hide or show them with H.
        .item(MenuItem::new(
            "feature-select-same-type",
            tr("shell-doc-select-same-type"),
        ))
        .separator()
        .item(MenuItem::new(
            "feature-dependencies",
            tr("shell-doc-show-dependencies"),
        ))
        .separator()
        .item(
            MenuItem::new("feature-roll-here", tr("shell-doc-roll-here"))
                .disabled(below_this || in_dialog),
        );
    if !bar_at_end {
        menu = menu
            .item(MenuItem::new("feature-roll-end", tr("shell-doc-roll-end")).disabled(in_dialog));
    }
    if let Some(item) = appearance {
        menu = menu.separator().item(item);
    }
    // The selected features (or this one) to the clipboard, for another Part Studio.
    menu = menu
        .separator()
        .item(MenuItem::new("feature-copy", tr("common-copy")).icon("copy"));
    if let Some(label) = paste {
        menu = menu.item(
            MenuItem::new("feature-paste", label)
                .icon("copy")
                .disabled(editing || in_dialog),
        );
    }
    menu = menu.separator().item(
        MenuItem::new("feature-delete", tr("common-delete"))
            .icon("remove-circle")
            .disabled(editing),
    );
    let anchor = open_context_menu(&mut commands, ev.position, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((FeatureMenuFor(row.0), DespawnOnExit(AppState::Document)));
}

fn on_feature_menu_action(
    ev: On<MenuAction>,
    q_anchor: Query<&FeatureMenuFor, With<ContextMenuAnchor>>,
    mut commands: Commands,
) {
    let Ok(target) = q_anchor.get(ev.entity) else {
        return;
    };
    let id = target.0;
    match ev.item.as_str() {
        "feature-edit" => {
            commands.queue(move |world: &mut World| edit_feature(world, id));
        }
        "feature-edit-healthy" => {
            commands.queue(move |world: &mut World| crate::repair::edit_healthy_moment(world, id));
        }
        // P3D.1 (IR5.5).
        "feature-copy-sketch" => {
            commands.queue(move |world: &mut World| crate::feature_menu::copy_sketch(world, id))
        }
        "feature-export-dxf" => commands.queue(move |world: &mut World| {
            crate::export_dialog::open(world, crate::export_dialog::ExportSource::Sketch(id))
        }),
        // P3I.6.
        "feature-flat-sketch" => {
            commands.queue(move |world: &mut World| crate::flat_ui::begin_flat_sketch(world, id, 0))
        }
        "feature-flat-export" => commands.queue(move |world: &mut World| {
            match crate::flat_export_dialog::first_part(world, id) {
                Some(p) => crate::flat_export_dialog::open(world, p),
                None => {
                    let theme = world.resource::<cadrs_ui::Theme>().clone();
                    let mut commands = world.commands();
                    cadrs_ui::show_notification(
                        &mut commands,
                        &theme,
                        cadrs_ui::Notification::warning(tr("shell-doc-no-flat-pattern"))
                            .name("flat-export-toast"),
                    );
                    world.flush();
                }
            }
        }),
        "feature-show-dimensions" | "feature-hide-dimensions" => commands
            .queue(move |world: &mut World| crate::feature_menu::toggle_dimensions(world, id)),
        "feature-show" => commands.queue(move |world: &mut World| {
            crate::feature_menu::set_sketch_visible(world, id, true)
        }),
        "feature-hide" => commands.queue(move |world: &mut World| {
            crate::feature_menu::set_sketch_visible(world, id, false)
        }),
        "feature-show-all-sketches" => commands.queue(crate::feature_menu::show_all_sketches),
        "feature-zoom-to" => {
            commands.queue(move |world: &mut World| crate::feature_menu::zoom_to_feature(world, id))
        }
        "feature-select-same-type" => {
            commands.queue(move |world: &mut World| crate::hide_key::select_same_type(world, id))
        }
        // P3E.3a (IR5.5): a section by the feature's plane (a plane feature, a sketch).
        "feature-section-view" => commands
            .queue(move |world: &mut World| crate::section_view::open_for_feature(world, id)),
        "feature-rename" => {
            commands.queue(move |world: &mut World| rename_feature(world, id));
        }
        "feature-add-comment" => {
            commands
                .queue(move |world: &mut World| crate::collab::comments::start_tagged(world, id));
        }
        "feature-dependencies" => commands
            .queue(move |world: &mut World| crate::feature_list::show_dependencies(world, id)),
        "feature-board-edit" => {
            commands.queue(move |world: &mut World| crate::eda_area::begin_edit(world, id, 0))
        }
        "feature-create-board" => {
            commands.queue(move |world: &mut World| crate::eda_area::create_from_sketch(world, id))
        }
        "feature-board-unlink" => {
            commands.queue(move |world: &mut World| crate::eda_area::unlink_outline(world, id))
        }
        "feature-board-link" => {
            commands.queue(move |world: &mut World| crate::eda_area::link_outline(world, id))
        }
        "feature-board-show-layout" => commands.queue(move |world: &mut World| {
            crate::eda_area::set_view(world, id, cadrs_core::pcb::board3d::BoardView::Layout)
        }),
        "feature-board-show-3d" => commands.queue(move |world: &mut World| {
            crate::eda_area::set_view(world, id, cadrs_core::pcb::board3d::BoardView::ThreeD)
        }),
        // P3G.4: a Derived feature's reference.
        "feature-open-linked" => commands.queue(move |world: &mut World| {
            if let Some(site) = crate::derived_ui::site(world, id) {
                crate::linked_session::open_site(world, site);
            }
        }),
        "feature-update-linked" | "feature-change-to-version" => {
            commands.queue(move |world: &mut World| {
                if let Some(site) = crate::derived_ui::site(world, id) {
                    crate::reference_manager::open(
                        world,
                        crate::reference_manager::Scope::Sites(vec![site]),
                        1,
                    );
                }
            })
        }
        "feature-pin-reference" | "feature-unpin-reference" => {
            let pinned = ev.item.as_str() == "feature-pin-reference";
            commands.queue(move |world: &mut World| {
                if let Some(site) = crate::derived_ui::site(world, id) {
                    let r = world.resource_mut::<ActiveDocument>().execute(
                        &cadrs_core::link_update::SetPinned {
                            sites: vec![site],
                            pinned,
                        },
                    );
                    if let Err(e) = r {
                        crate::linked::error_toast(world, e.to_string());
                    }
                }
            });
        }
        "feature-switch-to-source" => commands.queue(move |world: &mut World| {
            if let Some(r) = crate::derived_ui::derived_in_active(world, id).and_then(|d| d.source)
            {
                world.resource_mut::<ActiveDocument>().set_active(r.element);
            }
        }),
        "feature-suppress" => commands
            .queue(move |world: &mut World| crate::feature_list::set_suppressed(world, id, true)),
        // IR5.5: Dynamic suppression ▸ Suppress by variable.
        "feature-suppress-by-variable" => {
            commands.queue(move |world: &mut World| crate::suppress_variable::open(world, id))
        }
        "feature-remove-suppression-variable" => {
            commands.queue(move |world: &mut World| crate::suppress_variable::remove(world, id))
        }
        // Configurations: Configure ▸ a field, Dynamic suppression ▸ Suppress by configuration.
        s if s.starts_with("feature-configure-")
            || s.starts_with("feature-suppress-by-configuration") =>
        {
            let item = s.to_string();
            commands.queue(move |world: &mut World| {
                crate::configuration_ui::configure_action(world, id, &item)
            })
        }
        "feature-unsuppress" => commands
            .queue(move |world: &mut World| crate::feature_list::set_suppressed(world, id, false)),
        "feature-copy" => commands.queue(move |world: &mut World| {
            let targets = crate::feature_list::menu_targets(world, id);
            crate::tab_clipboard::copy_features(world, &targets);
        }),
        "feature-paste" => commands.queue(crate::tab_clipboard::paste),
        "feature-add-to-folder" => commands.queue(move |world: &mut World| {
            crate::feature_folders::add_selection_to_folder(world, id)
        }),
        "feature-roll-here" => {
            commands.queue(move |world: &mut World| crate::feature_list::roll_to(world, Some(id)))
        }
        "feature-roll-end" => {
            commands.queue(|world: &mut World| crate::feature_list::roll_to(world, None))
        }
        "feature-sketch-appearance" => commands.queue(move |world: &mut World| {
            crate::appearance::open_appearance_dialog(
                world,
                crate::appearance::AppearanceTarget::Sketch(id),
            );
        }),
        "feature-appearance" => commands.queue(move |world: &mut World| {
            crate::appearance::open_appearance_dialog(
                world,
                crate::appearance::AppearanceTarget::Feature(id),
            );
        }),
        "feature-delete" => {
            commands.queue(move |world: &mut World| {
                let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
                    return;
                };
                let Some(el) = doc.active_element() else {
                    return;
                };
                let element = el.id;
                let name = el.feature(id).map(|f| f.name.clone()).unwrap_or_default();
                let _ = doc.execute(&DeleteFeature {
                    element,
                    feature: id,
                    label: format!("Delete {name}"),
                });
                world
                    .resource_mut::<crate::viewport::Selection>()
                    .0
                    .retain(|p| *p != Pick::Feature(id));
            });
        }
        _ => {}
    }
}

/// Starts renaming a feature in place in the feature list (S2.3): Enter or clicking elsewhere
/// commits (one undo step), Esc cancels.
pub fn rename_feature(world: &mut World, id: FeatureId) {
    let name = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element()?.feature(id).map(|f| f.name.clone()));
    let Some(name) = name else {
        return;
    };
    let mut q = world.query::<(Entity, &FeatureRow)>();
    let Some(row) = q.iter(world).find(|(_, r)| r.0 == id).map(|(e, _)| e) else {
        return;
    };
    let theme = world.resource::<Theme>().clone();
    let mut opts = InlineEditOptions::new("feature-rename");
    opts.width = Val::Px(150.0);
    opts.height = 20.0;
    opts.font_size = Some(theme.font_sm);
    opts.weight = FontWeight::MEDIUM;
    opts.padding = Some(2.0);
    let mut commands = world.commands();
    begin_inline_edit(&mut commands, &theme, row, name, opts);
    world.flush();
}

/// The eye on a sketch's row shows or hides the sketch (PS1.5), and on a Plane's the plane
/// (#66), as an undoable step.
fn on_sketch_eye(ev: On<cadrs_ui::TreeRowToggled>, q: Query<&FeatureRow>, mut commands: Commands) {
    let Ok(row) = q.get(ev.entity) else {
        return;
    };
    let sketch = row.0;
    commands.queue(move |world: &mut World| {
        let shown = crate::feature_menu::sketch_shown(world, sketch);
        let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
            return;
        };
        let Some(el) = doc.active_element() else {
            return;
        };
        let element = el.id;
        let _ = doc.execute(&cadrs_core::commands::SetSketchVisibility {
            element,
            sketch,
            visible: Some(!shown),
        });
    });
}

/// The eye on the origin row hides the origin, or shows it again as it was drawn before
/// (Preferences › Interface › Origin, saved).
fn on_origin_eye(ev: On<cadrs_ui::TreeRowToggled>, q: Query<&PickRow>, mut commands: Commands) {
    if let Ok(PickRow(Pick::Origin)) = q.get(ev.entity) {
        commands.queue(crate::preferences_ui::toggle_origin);
    }
}

/// The eye on a plane's row shows or hides that plane (S1.4).
fn on_plane_eye(
    ev: On<cadrs_ui::TreeRowToggled>,
    q: Query<&PickRow>,
    mut planes: ResMut<crate::viewport::PlanesVisible>,
) {
    if let Ok(PickRow(Pick::Plane(k))) = q.get(ev.entity) {
        let shown = planes.shows(*k);
        planes.set(*k, !shown);
    }
}

/// P3G.4 (DV3.5): a Derived row's chevron opens or closes its children.
fn on_derived_toggle(ev: On<TreeToggle>, q: Query<&FeatureRow>, mut commands: Commands) {
    if let Ok(row) = q.get(ev.entity) {
        let id = row.0;
        commands.queue(move |world: &mut World| crate::derived_ui::toggle_open(world, id));
    }
}

fn on_tree_toggle(
    ev: On<TreeToggle>,
    q_row: Query<(), With<DefaultGeometryRow>>,
    mut q_children: Query<&mut Node, With<DefaultGeometryChildren>>,
    mut q_icon: Query<(&ChildOf, &mut cadrs_ui::Icon)>,
    q_parent: Query<&ChildOf>,
) {
    if !q_row.contains(ev.entity) {
        return;
    }
    let mut open = true;
    for mut n in &mut q_children {
        open = n.display == Display::None;
        n.display = if open { Display::Flex } else { Display::None };
    }
    // Flip the chevron (its icon is a grandchild of the row).
    for (parent, mut i) in &mut q_icon {
        if q_parent
            .get(parent.parent())
            .is_ok_and(|p| p.parent() == ev.entity)
            && (i.name == "chevron-down-medium" || i.name == "chevron-right-medium")
        {
            i.name = if open {
                "chevron-down-medium"
            } else {
                "chevron-right-medium"
            }
            .into();
        }
    }
}

fn sync_document_name(
    doc: Option<Res<ActiveDocument>>,
    q: Query<&Children, With<DocumentName>>,
    mut q_text: Query<&mut Text, With<InlineEditLabel>>,
) {
    let Some(doc) = doc else {
        return;
    };
    if !doc.is_changed() {
        return;
    }
    for children in &q {
        for c in children.iter() {
            if let Ok(mut t) = q_text.get_mut(c)
                && t.0 != doc.doc.name
            {
                t.0 = doc.doc.name.clone();
            }
        }
    }
}

/// Ctrl+Z / Ctrl+Y (and Ctrl+Shift+Z) undo and redo, unless a text field has focus.
#[allow(clippy::too_many_arguments)]
fn document_shortcuts(
    mut keys_in: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    q_fields: Query<(), With<cadrs_ui::KeyboardField>>,
    q_dialogs: Query<(), With<cadrs_ui::DialogRoot>>,
    doc: Option<ResMut<ActiveDocument>>,
    (session, extrude): (
        Option<Res<SketchSession>>,
        Option<Res<crate::extrude::ExtrudeSession>>,
    ),
    mut commands: Commands,
) {
    let Some(mut doc) = doc else {
        keys_in.clear();
        return;
    };
    let floor = undo_floor(session.as_deref(), extrude.as_deref());
    let typing = focus.get().is_some_and(|e| q_fields.contains(e));
    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    for k in keys_in.read() {
        if k.state != ButtonState::Pressed || typing || !ctrl || !q_dialogs.is_empty() {
            continue;
        }
        let changed = match k.shortcut_code() {
            KeyCode::KeyZ if shift => doc.redo().is_some(),
            KeyCode::KeyZ if doc.history.undo_len() > floor => doc.undo().is_some(),
            KeyCode::KeyY => doc.redo().is_some(),
            _ => false,
        };
        if changed {
            commands.queue(cadrs_ui::close_transient_toasts);
        }
    }
}

#[cfg(test)]
mod tab_name_tests {
    use super::unique_tab_names;

    #[test]
    fn tab_names_are_unique() {
        let names = unique_tab_names(&[
            ("bracket_pair", "part-studio"),
            ("Bracket pair", "assembly"),
            ("Part Studio 1", "part-studio"),
            ("Bracket pair", "assembly"),
        ]);
        assert_eq!(
            names,
            [
                "tab-bracket-pair",
                "tab-bracket-pair-assembly",
                "tab-part-studio-1",
                "tab-bracket-pair-assembly-2"
            ]
        );
    }
}

#[cfg(test)]
mod assembly_range_tests {
    use super::*;
    use crate::viewport::{FeatureRowClick, RowSelect, Selection};

    #[test]
    fn assembly_range_uses_tree_order_skips_headers_and_ignores_right_click() {
        let mut app = App::new();
        let mut doc = ActiveDocument::new(cadrs_core::Document::new("Tree selection"));
        doc.active = Some(doc.doc.elements[1].id);
        app.insert_resource(doc)
            .init_resource::<Selection>()
            .init_resource::<FeatureRowClick>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<cadrs_ui::menu::LastPointerButton>()
            .init_resource::<crate::parts_list::ShownParts>()
            .add_message::<PickRequest>()
            .add_observer(on_pick_row_activate);
        let picks: Vec<Pick> = (0..4)
            .map(|_| Pick::Part(cadrs_core::assembly::InstanceId::new().part_id()))
            .collect();
        let entities: Vec<Entity> = picks
            .iter()
            .map(|p| app.world_mut().spawn(PickRow(*p)).id())
            .collect();
        let header = app.world_mut().spawn_empty().id();
        let container = app
            .world_mut()
            .spawn(crate::assembly::list::InstanceRows)
            .id();
        // Entity creation order deliberately differs from display order; the last row is
        // outside this tree (for example, a part row in another panel).
        app.world_mut().entity_mut(container).add_children(&[
            entities[2],
            header,
            entities[0],
            entities[1],
        ]);
        app.world_mut().trigger(Activate {
            entity: entities[2],
        });
        // A plain click toggles the row (Onshape).
        assert_eq!(
            app.world_mut()
                .resource_mut::<FeatureRowClick>()
                .pending
                .take(),
            Some((picks[2], RowSelect::Toggle))
        );
        app.world_mut().resource_mut::<Selection>().0 = vec![picks[2]];
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ShiftRight);
        app.world_mut().trigger(Activate {
            entity: entities[1],
        });
        assert_eq!(
            app.world_mut()
                .resource_mut::<FeatureRowClick>()
                .pending
                .take(),
            Some((
                picks[1],
                RowSelect::Range(vec![picks[2], picks[0], picks[1]])
            ))
        );
        app.world_mut()
            .resource_mut::<cadrs_ui::menu::LastPointerButton>()
            .0 = bevy::picking::pointer::PointerButton::Secondary;
        app.world_mut().trigger(Activate {
            entity: entities[0],
        });
        assert!(app.world().resource::<FeatureRowClick>().pending.is_none());
        assert_eq!(app.world().resource::<Selection>().0, vec![picks[2]]);
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use bevy::input::keyboard::Key;

    /// Issue #32: on AZERTY the key labelled Z is QWERTY's W, and Ctrl+Z still undoes.
    #[test]
    fn ctrl_z_undoes_on_azerty() {
        let mut active = ActiveDocument::new(cadrs_core::Document::new("Layouts"));
        active
            .execute(&RenameDocument {
                name: "Renamed".into(),
            })
            .unwrap();
        let mut keys = ButtonInput::<KeyCode>::default();
        keys.press(KeyCode::ControlLeft);
        let mut app = App::new();
        app.add_message::<KeyboardInput>()
            .insert_resource(active)
            .insert_resource(keys)
            .init_resource::<InputFocus>()
            .add_systems(Update, document_shortcuts);
        let press = |app: &mut App, code: KeyCode, ch: &str| {
            app.world_mut().write_message(KeyboardInput {
                key_code: code,
                logical_key: Key::Character(ch.into()),
                state: ButtonState::Pressed,
                text: None,
                repeat: false,
                window: Entity::PLACEHOLDER,
            });
            app.update();
        };
        // AZERTY's W sits on QWERTY's Z: Ctrl+W must not undo.
        press(&mut app, KeyCode::KeyZ, "w");
        assert_eq!(
            app.world().resource::<ActiveDocument>().history.undo_len(),
            1
        );
        press(&mut app, KeyCode::KeyW, "z");
        assert_eq!(
            app.world().resource::<ActiveDocument>().history.undo_len(),
            0
        );
        assert_eq!(
            app.world().resource::<ActiveDocument>().history.redo_len(),
            1
        );
    }
}
