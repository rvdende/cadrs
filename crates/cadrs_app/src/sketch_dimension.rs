//! The Dimension tool and dimension editing (M7), following `reference/onshape/NOTES.md`
//! ("Dimension tool", `screens/16`–`17`) and `reference/onshape/dimension.md`:
//!
//! - **Dimension (D):** hovering an edge or point highlights it orange; clicking picks it (drawn
//!   in a stronger orange). As soon as the picks can be dimensioned, the dimension follows the
//!   cursor: its kind depends on the picks and where the cursor is (see
//!   [`cadrs_sketch::dimension::propose`]). Clicking another entity that fits adds it (a point
//!   and a line, two points, two lines); clicking anywhere else places the dimension, which is
//!   recorded as a driving dimension with its current value, and opens the **value editor**
//!   ([`cadrs_ui::DimEdit`]) with the value selected. Enter evaluates the text (units and
//!   arithmetic, [`cadrs_sketch::units::eval`]) and sets the value; the solver moves the
//!   geometry and the status colours update. A value that cannot be used shows red with a
//!   message and is not committed. Esc closes the editor, keeping the measured value.
//! - **Existing dimensions:** double-click a value to edit it; drag a value to move the label
//!   (one "Move dimension" step); click to select it, then Delete removes it.
//! - **Circles and arcs** are dimensioned to their near or far side by where they were clicked
//!   (S13.4): the tool keeps each pick's click position for
//!   [`cadrs_sketch::dimension::propose_at`].
//! - **The first dimension scales the sketch** (S13.3): typing the value of a sketch's first
//!   (length) dimension scales all of its geometry about the origin (or the dimension's own
//!   point when the sketch is not attached to the origin), so the typed value holds without
//!   distorting the shape. The value and the scaling are one undo step.
//!
//! Every change goes through [`EditSketch`] commands, so it is undoable.

use bevy::input_focus::InputFocus;
use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use cadrs_core::commands::EditSketch;
use cadrs_sketch::dimension::{accepts, propose_at};
use cadrs_sketch::hit::hit_test;
use cadrs_sketch::units;
use cadrs_sketch::{Dimension, DimensionId, DimensionKind, SketchEntity, SketchOp};
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::inline_edit::DOUBLE_CLICK_TIME;
use cadrs_ui::{
    DimEdit, DimEditBox, DimEditCancel, DimEditCommit, DimEditPreview, ListedVariable, NewVariable,
    Theme, VariableList,
};

use crate::sketch::{ActiveSketchTool, PartStudioMode, SketchSession, SketchTool};
use crate::sketch_glyphs::SketchOverlay;
use crate::sketch_tools::{
    QuickDimFlow, SVec2, SketchScreen, SketchToolsSet, over_viewport, session_sketch, world_sketch,
};
use crate::viewport::{ViewportArea, ViewportRect};
use crate::{ActiveDocument, AppState};

pub struct SketchDimensionPlugin;

impl Plugin for SketchDimensionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DimensionTool>()
            .init_resource::<DimensionEditor>()
            .add_systems(
                Update,
                (
                    dimension_pointer.run_if(in_state(PartStudioMode::Sketching)),
                    sync_dim_edit,
                )
                    .chain()
                    .in_set(SketchToolsSet)
                    .after(crate::sketch_tools::sketch_pointer)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                Update,
                retry_after_configuration.run_if(in_state(AppState::Document)),
            )
            .add_systems(OnExit(PartStudioMode::Sketching), reset_dimension_tool)
            .add_observer(on_commit)
            .add_observer(on_preview)
            .add_observer(on_dimension_menu)
            .add_observer(on_cancel)
            .add_observer(on_new_variable);
    }
}

/// What the Dimension tool has picked, and the dimension following the cursor.
#[derive(Resource, Debug, Default)]
pub struct DimensionTool {
    pub picks: Vec<SketchEntity>,
    /// Where each pick was clicked (sketch mm), for circles' near or far side.
    pub clicks: Vec<SVec2>,
    /// The dimension the picks make with the label at the cursor (drawn with a live value).
    pub preview: Option<Dimension>,
}

/// The open value editor.
#[derive(Resource, Debug, Default)]
pub struct DimensionEditor {
    pub open: Option<OpenEdit>,
    /// The dimension just placed as the sketch's first: its typed value scales the sketch.
    pub first: Option<DimensionId>,
    /// Dimensions whose editor opens next, one after the other as each is committed (a
    /// chamfer's two distances, S9.2). Esc drops them.
    pub next: std::collections::VecDeque<DimensionId>,
    /// The wheel is stepping the open editor's value (issue #162): the undo stack's length before
    /// its first step. The sketch follows each step at once, as one undo step however many
    /// there are ([`on_preview`]); Enter keeps it, Esc takes it back ([`finish_preview`]).
    pub preview: Option<usize>,
    /// The open editor's text, refused for a configuration's value (`#testcircle` while that
    /// column is 0 mm, [`note_config_problem`]), and the configuration then: tried again
    /// whenever the configuration changes.
    pub retry: Option<(String, cadrs_core::configuration::Configuration)>,
}

#[derive(Debug, Clone, Copy)]
pub struct OpenEdit {
    pub entity: Entity,
    pub id: DimensionId,
}

/// A dimension label drawn this frame: its dimension and screen box (center, half size).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimLabel {
    pub id: DimensionId,
    pub center: Vec2,
    pub half: Vec2,
}

impl DimLabel {
    pub fn contains(&self, p: Vec2) -> bool {
        let d = (p - self.center).abs();
        d.x <= self.half.x && d.y <= self.half.y
    }
}

/// The dimension whose value label is under a screen point.
pub fn dim_at(overlay: &SketchOverlay, p: Vec2) -> Option<DimensionId> {
    overlay
        .dims
        .iter()
        .rev()
        .find(|l| l.contains(p))
        .map(|l| l.id)
}

/// The text a dimension shows: "50", "Ø20", "R8", "30°" (`live` shows 5 decimals, as while the
/// dimension follows the cursor), in the workspace units.
pub fn dimension_text(d: &Dimension, live: bool, u: &units::Units) -> String {
    let q = d.kind.quantity();
    let v = if live {
        u.live_value(d.value, q)
    } else {
        u.value(d.value, q)
    };
    match d.kind {
        DimensionKind::Diameter { .. } | DimensionKind::Diametral { .. } => format!("Ø{v}"),
        DimensionKind::Radius { .. } => format!("R{v}"),
        DimensionKind::Angle { .. } => format!("{v}°"),
        // A polygon's side count: "6x" (`entity_tools/polygon-inscribed-sides.png`).
        DimensionKind::Sides { .. } => format!("{v}x"),
        _ => v,
    }
}

/// The formula dimension `id` shows and its editor opens on: the one it was typed as, if that
/// still gives its value. A formula of variables always does (the document evaluates it). A
/// formula of constants (#205: "100/2") no longer does once the workspace unit its bare numbers
/// were typed in has changed ("100/2" of 50 mm is 1270 mm in inches): the dimension then shows
/// as a plain value, which Enter keeps.
pub fn shown_formula<'a>(
    sketch: &'a cadrs_sketch::Sketch,
    id: DimensionId,
    d: &Dimension,
    u: &units::Units,
) -> Option<&'a str> {
    let e = sketch.expression(id)?;
    let holds = units::names_variable(e)
        || u.eval(e, d.kind.quantity())
            .is_ok_and(|v| (v - d.value).abs() <= 1e-9 * (1.0 + d.value.abs()));
    holds.then_some(e)
}

/// [`dimension_text`] of dimension `id` of `sketch`. With the sketch dialog's **Show
/// expressions** on, one typed as a formula shows it instead of its value (P3F.4:
/// "Ø#piston_d + #clearance"; [`shown_formula`]), as Onshape does.
pub fn dimension_text_of(
    sketch: &cadrs_sketch::Sketch,
    id: DimensionId,
    d: &Dimension,
    live: bool,
    u: &units::Units,
    expressions: bool,
) -> String {
    let v = dimension_text(d, live, u);
    match shown_formula(sketch, id, d, u).filter(|_| expressions) {
        Some(e) => match d.kind {
            DimensionKind::Diameter { .. } | DimensionKind::Diametral { .. } => format!("Ø{e}"),
            DimensionKind::Radius { .. } => format!("R{e}"),
            _ => e.to_string(),
        },
        None => v,
    }
}

#[derive(Default)]
struct PointerState {
    press: Option<Vec2>,
    cursor: Option<Vec2>,
    /// The last click on a dimension label, for double-clicks.
    last_label_click: Option<(DimensionId, f32)>,
}

fn reset_dimension_tool(
    mut dim: ResMut<DimensionTool>,
    mut editor: ResMut<DimensionEditor>,
    mut commands: Commands,
) {
    dim.picks.clear();
    dim.preview = None;
    if let Some(open) = editor.open.take() {
        commands.entity(open.entity).try_despawn();
    }
}

#[allow(clippy::too_many_arguments)]
fn dimension_pointer(
    mut inputs: MessageReader<PointerInput>,
    hover_map: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    screen: Res<SketchScreen>,
    tool: Res<ActiveSketchTool>,
    overlay: Res<SketchOverlay>,
    time: Res<Time>,
    mut dim: ResMut<DimensionTool>,
    editor: Res<DimensionEditor>,
    q_edit: Query<(&ComputedNode, &UiGlobalTransform), With<DimEditBox>>,
    mut state: Local<PointerState>,
    external: Res<crate::sketch_tools::ExternalSnap>,
    mut commands: Commands,
) {
    let (Some(map), Some(sketch)) = (
        screen.active,
        session_sketch(session.as_deref(), doc.as_deref()),
    ) else {
        inputs.clear();
        return;
    };
    // Picks and proposals are made on the copy with the face's part edges (a sketch on a
    // face measures to them; `place` uses the ones measured).
    let sketch: &cadrs_sketch::Sketch = session
        .as_deref()
        .and_then(|s| external.get(s.feature))
        .map_or(sketch, |(_, e)| &e.sketch);
    let active = tool.tool == SketchTool::Dimension;
    if !active && (!dim.picks.is_empty() || dim.preview.is_some()) {
        dim.picks.clear();
        dim.preview = None;
    }
    // Picks that went away (undo).
    let alive = |e: &SketchEntity| match *e {
        SketchEntity::Point(p) => sketch.points.contains_key(p),
        SketchEntity::Curve(c) => sketch.curves.contains_key(c),
        SketchEntity::Origin | SketchEntity::XAxis | SketchEntity::YAxis => true,
        _ => false,
    };
    if !dim.picks.iter().all(alive) || dim.clicks.len() != dim.picks.len() {
        let kept: Vec<(SketchEntity, Option<SVec2>)> = dim
            .picks
            .iter()
            .enumerate()
            .filter(|(_, e)| alive(e))
            .map(|(i, e)| (*e, dim.clicks.get(i).copied()))
            .collect();
        dim.picks = kept.iter().map(|(e, _)| *e).collect();
        dim.clicks = kept
            .iter()
            .map(|(_, c)| c.unwrap_or(SVec2::new(f64::NAN, f64::NAN)))
            .collect();
    }
    let over = over_viewport(&hover_map, &q_area);
    // Over the open editor?
    let on_editor = |p: Vec2| {
        editor
            .open
            .and_then(|o| q_edit.get(o.entity).ok())
            .is_some_and(|(n, t)| {
                let size = n.size() * n.inverse_scale_factor();
                let center = t.translation * n.inverse_scale_factor();
                (p - center).abs().cmple(size / 2.0).all()
            })
    };
    for input in inputs.read() {
        if input.pointer_id != PointerId::Mouse {
            continue;
        }
        let pos = input.location.position;
        match input.action {
            PointerAction::Move { .. } => state.cursor = Some(pos),
            PointerAction::Press(PointerButton::Primary) => {
                state.cursor = Some(pos);
                state.press = (over && !on_editor(pos)).then_some(pos);
            }
            PointerAction::Release(PointerButton::Primary) => {
                let Some(press) = state.press.take() else {
                    continue;
                };
                if press.distance(pos) > crate::sketch_tools::DRAG_THRESHOLD {
                    continue;
                }
                // A click elsewhere closes the editor (keeping a valid typed value).
                if editor.open.is_some() {
                    commands.queue(|world: &mut World| close_editor(world, true));
                    if active {
                        continue;
                    }
                }
                // Double-clicking a value edits it.
                if let Some(id) = dim_at(&overlay, pos) {
                    let now = time.elapsed_secs();
                    match state.last_label_click {
                        Some((last, t)) if last == id && now - t <= DOUBLE_CLICK_TIME => {
                            state.last_label_click = None;
                            dim.picks.clear();
                            dim.preview = None;
                            commands.queue(move |world: &mut World| open_editor(world, id));
                        }
                        _ => state.last_label_click = Some((id, now)),
                    }
                    continue;
                }
                state.last_label_click = None;
                if !active {
                    continue;
                }
                let hit = hit_test(sketch, SVec2::new(pos.x as f64, pos.y as f64), |p| {
                    map.to_screen64(p)
                })
                .map(|h| h.entity)
                .or_else(|| map.axis_at(pos));
                let click = map.to_sketch(pos).unwrap_or(SVec2::new(f64::NAN, f64::NAN));
                let mut with = dim.picks.clone();
                let fits = hit.is_some_and(|e| {
                    !dim.picks.contains(&e) && dim.picks.len() < 2 && {
                        with.push(e);
                        accepts(sketch, &with)
                    }
                });
                if fits {
                    dim.picks = with;
                    dim.clicks.push(click);
                } else if let Some(d) = dim.preview.take() {
                    // Place it.
                    dim.picks.clear();
                    dim.clicks.clear();
                    commands.queue(move |world: &mut World| place(world, d));
                } else {
                    dim.picks.clear();
                    dim.clicks.clear();
                    if let Some(e) = hit
                        && accepts(sketch, &[e])
                    {
                        dim.picks.push(e);
                        dim.clicks.push(click);
                    }
                }
            }
            _ => {}
        }
    }
    // The dimension follows the cursor: its value centered 5 px above the pointer's tip
    // (`screens/16a`: pointer at (355, 103), text center (354, 98)).
    let want = if active && editor.open.is_none() && !dim.picks.is_empty() {
        let with: Vec<(SketchEntity, Option<SVec2>)> = dim
            .picks
            .iter()
            .enumerate()
            .map(|(i, e)| (*e, dim.clicks.get(i).copied().filter(|c| c.x.is_finite())))
            .collect();
        state
            .cursor
            .and_then(|c| map.to_sketch(c - Vec2::new(0.0, 5.0)))
            .and_then(|c| propose_at(sketch, &with, c))
    } else {
        None
    };
    if dim.preview != want {
        dim.preview = want;
    }
}

/// Records a placed dimension and opens its value editor. A dimension that would over-define
/// the sketch is created driven (and gets no editor), as Onshape does.
fn place(world: &mut World, mut d: Dimension) {
    let Some(s) = world.get_resource::<SketchSession>() else {
        return;
    };
    let (element, feature) = (s.element, s.feature);
    // Measured to a part edge of the face (or its end), picked on the snap copy: the edge is
    // used first (construction, linked, as Onshape does), and the dimension measures to the
    // used curve. The two edits undo as one.
    let mut mark = None;
    let ext = world
        .resource::<crate::sketch_tools::ExternalSnap>()
        .get(feature)
        .map(|(_, e)| e.clone());
    if let Some(ext) = ext
        && let Some(base) = world_sketch(world).cloned()
    {
        let items = ext.dimension_uses(&base, &d.kind);
        if !items.is_empty() {
            let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
                return;
            };
            let m = doc.history.undo_len();
            if let Err(e) = doc.execute(&EditSketch {
                element,
                feature,
                op: SketchOp::UseConstruction { items },
            }) {
                warn!("cannot use the part edge to dimension to: {e}");
                return;
            }
            let Some(kind) =
                world_sketch(world).and_then(|used| ext.relinked_dimension(&base, used, d.kind))
            else {
                warn!("the part edge to dimension to was not used");
                world.resource_mut::<ActiveDocument>().undo();
                return;
            };
            d.kind = kind;
            mark = Some(m);
        }
    }
    let map = world.resource::<crate::sketch_tools::SketchScreen>().active;
    // The first dimension of a sketch scales it (S13.3), when its value is typed.
    let mut first = false;
    if let Some(sk) = world_sketch(world) {
        first = sk.dimensions.is_empty();
        d.driven = cadrs_sketch::dimension::over_defines(sk, &d);
        // Placed where it was shown while following the cursor.
        if let Some(map) = map {
            let u = world.resource::<crate::WorkspaceUnits>().0;
            let text = dimension_text(&d, true, &u);
            d = crate::sketch_draw::clear_of_arrows(sk, &map, d, &text);
        }
    }
    let op = SketchOp::SetDimension {
        dimension: d,
        moves: vec![],
        radii: vec![],
    };
    if let Some(mut doc) = world.get_resource_mut::<ActiveDocument>()
        && let Err(e) = doc.execute(&EditSketch {
            element,
            feature,
            op,
        })
    {
        warn!("cannot add the dimension: {e}");
        if mark.is_some() {
            world.resource_mut::<ActiveDocument>().undo();
        }
        return;
    }
    if let Some(m) = mark {
        world
            .resource_mut::<ActiveDocument>()
            .history
            .squash_since(m, "Dimension");
    }
    let id = world_sketch(world).and_then(|s| {
        s.dimensions
            .iter()
            .find(|(_, x)| x.kind.same(&d.kind))
            .map(|(k, _)| k)
    });
    if let Some(id) = id
        && !d.driven
    {
        open_editor(world, id);
        if first && d.kind.quantity() == units::Quantity::Length {
            world.resource_mut::<DimensionEditor>().first = Some(id);
        }
    }
}

/// The dimension context menu (right-click on a value), grouped like Onshape's
/// (`dimension/dimension-driven-01.png`): Change to driving dimension (for a driven one),
/// Escape dimension, Delete, Confirm Sketch N | Copy sketch | Show all | Select ▸, Select
/// other… | Add comment | Zoom to fit, View normal to sketch plane.
pub fn open_dimension_menu(world: &mut World, id: DimensionId, at: Vec2) {
    let Some(d) = world_sketch(world).and_then(|s| s.dimensions.get(id).copied()) else {
        return;
    };
    let sketch_name = world
        .get_resource::<SketchSession>()
        .and_then(|s| {
            let doc = world.get_resource::<ActiveDocument>()?;
            Some(doc.doc.element(s.element)?.feature(s.feature)?.name.clone())
        })
        .unwrap_or_else(|| tr("sketch-fallback-name"));
    let theme = world.resource::<Theme>().clone();
    world
        .resource_mut::<crate::sketch_tools::SketchSelection>()
        .0 = vec![SketchEntity::Dimension(id)];
    use cadrs_ui::MenuItem as I;
    let mut menu = cadrs_ui::Menu::new("sketch-dimension-menu")
        .min_width(200.0)
        .item_height(23.0)
        .text_only();
    // Toggles driving <-> driven (S13.7).
    menu = if d.driven {
        menu.item(I::new(
            "dimension-make-driving",
            tr("sketch-dim-make-driving"),
        ))
    } else {
        menu.item(I::new(
            "dimension-make-driven",
            tr("sketch-dim-make-driven"),
        ))
    };
    menu = menu
        .item(I::new("dimension-escape", tr("sketch-dim-escape")))
        .item(I::new("dimension-delete", tr("common-delete")))
        .item(I::new(
            "dimension-confirm",
            tr_with("sketch-menu-confirm-named", &[("name", &sketch_name)]),
        ))
        .separator()
        .item(I::new("dimension-copy-sketch", tr("sketch-menu-copy")).disabled(true))
        .separator()
        .item(I::new("dimension-show-all", tr("sketch-menu-show-all")))
        .separator()
        .item(
            I::new("dimension-select", tr("common-select"))
                .disabled(true)
                .submenu(vec![]),
        )
        .item(I::new("dimension-select-other", tr("sketch-menu-select-other")).disabled(true))
        .separator()
        .item(I::new("dimension-comment", tr("common-add-comment")).disabled(true))
        .separator()
        .item(I::new("dimension-zoom-to-fit", tr("common-zoom-to-fit")))
        .item(I::new(
            "dimension-normal-to",
            tr("sketch-menu-normal-to-plane"),
        ));
    let mut commands = world.commands();
    let anchor = cadrs_ui::open_context_menu(&mut commands, at, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((DimensionMenuFor(id), DespawnOnExit(AppState::Document)));
    world.flush();
}

/// The anchor of a dimension's context menu.
#[derive(Component)]
struct DimensionMenuFor(DimensionId);

fn on_dimension_menu(
    ev: On<cadrs_ui::MenuAction>,
    q: Query<&DimensionMenuFor>,
    mut selection: ResMut<crate::sketch_tools::SketchSelection>,
    mut commands: Commands,
) {
    let Ok(anchor) = q.get(ev.entity) else {
        return;
    };
    let id = anchor.0;
    let op = match ev.item.as_str() {
        "dimension-escape" => {
            selection.0.clear();
            return;
        }
        "dimension-confirm" => {
            selection.0.clear();
            commands.queue(crate::sketch::accept_sketch);
            return;
        }
        "dimension-show-all" => {
            commands.queue(|world: &mut World| {
                world
                    .resource_mut::<crate::sketch::SketchViewSettings>()
                    .show_constraints = true;
            });
            return;
        }
        "dimension-zoom-to-fit" => {
            commands.queue(crate::viewport::zoom_to_fit);
            return;
        }
        "dimension-normal-to" => {
            commands.queue(crate::viewport::normal_to_sketch);
            return;
        }
        "dimension-make-driving" => SketchOp::SetDimensionDriven { id, driven: false },
        "dimension-make-driven" => SketchOp::SetDimensionDriven { id, driven: true },
        "dimension-delete" => SketchOp::Delete {
            curves: vec![],
            points: vec![],
            dimensions: vec![id],
            constraints: vec![],
        },
        _ => return,
    };
    selection.0.clear();
    commands.queue(move |world: &mut World| {
        let Some(s) = world.get_resource::<SketchSession>() else {
            return;
        };
        let (element, feature) = (s.element, s.feature);
        if let Some(mut doc) = world.get_resource_mut::<ActiveDocument>()
            && let Err(e) = doc.execute(&EditSketch {
                element,
                feature,
                op,
            })
        {
            warn!("dimension menu: {e}");
        }
    });
}

/// Opens the value editor on a dimension (closing any other).
pub fn open_editor(world: &mut World, id: DimensionId) {
    close_editor(world, false);
    let Some(d) = world_sketch(world).and_then(|s| s.dimensions.get(id).copied()) else {
        return;
    };
    // A driven dimension only measures: nothing to edit.
    if d.driven {
        return;
    }
    let theme = world.resource::<Theme>().clone();
    let u = world.resource::<crate::WorkspaceUnits>().0;
    let mut q = world.query_filtered::<Entity, With<ViewportArea>>();
    let viewport = q.iter(world).next();
    let Some(area) = world
        .resource::<crate::sketch_tools::SketchArea>()
        .host(viewport, world.resource::<ViewportRect>())
        .0
    else {
        return;
    };
    let q = d.kind.quantity();
    let variables = listed_variables(world);
    let entity = world
        .spawn((
            // "50 mm" with the number selected, as Onshape opens it (typing replaces the
            // number and keeps the unit).
            // P3F.4: a dimension typed as a formula opens on it, all selected. (The wheel
            // steps a formula of constants from its value; one of variables it leaves.)
            match editor_formula(world, id, &d, &u) {
                Some(e) => {
                    let plain = (!units::names_variable(&e)).then(|| u.with_unit(d.value, q));
                    DimEdit::new("dimension-edit", e.clone())
                        .select_prefix(e.chars().count())
                        .wheel_from(plain)
                }
                None => DimEdit::new("dimension-edit", u.with_unit(d.value, q))
                    .select_prefix(u.live_value(d.value, q).chars().count()),
            }
            .variables(variables)
            .build(&theme),
            Visibility::Hidden,
            ZIndex(6),
        ))
        .insert(ChildOf(area))
        .id();
    world.resource_mut::<DimensionEditor>().open = Some(OpenEdit { entity, id });
}

/// [`shown_formula`] of the open sketch's dimension `id`.
fn editor_formula(
    world: &World,
    id: DimensionId,
    d: &Dimension,
    u: &units::Units,
) -> Option<String> {
    shown_formula(world_sketch(world)?, id, d, u).map(str::to_string)
}

/// Closes the value editor; with `commit`, a valid typed value is set first.
fn close_editor(world: &mut World, commit: bool) {
    let Some(open) = world.resource_mut::<DimensionEditor>().open.take() else {
        return;
    };
    world.resource_mut::<DimensionEditor>().retry = None;
    crate::configuration_ui::clear_problem(world);
    if commit {
        let text = editor_text(world, open.entity).map(|t| value_text(&t));
        if let Some(text) = text
            && let Ok(v) = value_for(world, open.id, &text)
        {
            set_value(world, open.id, v, &text);
            finish_preview(world, true);
        }
    }
    // Esc, or a value that can't be kept: the wheel's steps go back.
    finish_preview(world, false);
    if let Ok(e) = world.get_entity_mut(open.entity) {
        e.despawn();
    }
    world.resource_mut::<DimensionEditor>().first = None;
    let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
    world.resource_mut::<QuickDimFlow>().consumed_frame = Some(frame);
    world.resource_mut::<InputFocus>().clear();
    if commit {
        open_next_editor(world);
    }
}

/// The text in a value editor ([`DimEdit`]) as it is now.
pub(crate) fn editor_text(world: &World, editor: Entity) -> Option<String> {
    world
        .get::<Children>(editor)
        .and_then(|c| c.get(1).copied())
        .and_then(|row| world.get::<Children>(row).and_then(|c| c.get(1).copied()))
        .and_then(|f| world.get::<bevy::text::EditableText>(f))
        .map(|t| t.value().to_string())
}

/// Opens the editor queued next (see [`edit_in_turn`]), if any.
fn open_next_editor(world: &mut World) {
    let next = world.resource_mut::<DimensionEditor>().next.pop_front();
    if let Some(id) = next {
        open_editor(world, id);
    }
}

/// Opens the value editor on each of `ids` in turn (the first now, the next as each is
/// committed): a fillet's radius, a chamfer's two distances (S9.1, S9.2), "10 mm" with the
/// number selected, as Onshape edits them (`entity_tools/sketchfilletvertexexample.png`).
pub fn edit_in_turn(world: &mut World, ids: &[DimensionId]) {
    let Some((first, rest)) = ids.split_first() else {
        return;
    };
    open_editor(world, *first);
    world.resource_mut::<DimensionEditor>().next = rest.iter().copied().collect();
}

/// The editor's text as the value to use: "#var_2 mm" (a variable typed or picked in place of
/// the number of "25 mm") without the unit left after it, which it couldn't take.
fn value_text(text: &str) -> String {
    units::without_unit_after_variable(text).unwrap_or_else(|| text.to_string())
}

/// The value typed for a dimension, or why it cannot be used.
fn value_for(world: &World, id: DimensionId, text: &str) -> Result<f64, String> {
    let d = world_sketch(world)
        .and_then(|s| s.dimensions.get(id).copied())
        .ok_or_else(|| tr("sketch-dim-gone"))?;
    let q = d.kind.quantity();
    // P3F.4: `#piston_d + #clearance` reads the variables defined above the sketch.
    let u = world.resource::<crate::WorkspaceUnits>().0;
    let v = u
        .eval_vars(text, q, &sketch_variables(world))
        .map_err(|e| match e {
            units::ParseError::UnknownVariable(n) if n.is_empty() => {
                tr("sketch-dim-type-variable-name")
            }
            units::ParseError::Unexpected(t) if t == "#" => tr("sketch-dim-type-variable-name"),
            units::ParseError::UnknownVariable(n) if below_sketch(world, &n) => {
                tr_with("sketch-dim-variable-below", &[("variable", &n)])
            }
            units::ParseError::UnknownVariable(n) => {
                tr_with("sketch-dim-no-variable", &[("variable", &n)])
            }
            e => e.to_string(),
        })?;
    // The sketch's own rule (#96: a distance may be negative, the other side; an angle up to
    // 360°, round the outside past 180°), its first letter up.
    cadrs_sketch::ops::check_value(&d, v).map_err(|e| {
        let mut c = e.chars();
        match c.next() {
            Some(f) => f.to_uppercase().chain(c).collect(),
            None => e,
        }
    })?;
    Ok(v)
}

/// The variables the sketch being edited can use: the Variable Studios' and those above it.
fn sketch_variables(world: &World) -> Vec<(String, units::VarValue)> {
    world
        .get_resource::<SketchSession>()
        .map(|s| crate::variables_ui::defined_before(world, s.element, s.feature))
        .unwrap_or_default()
}

/// Whether a Variable below the sketch being edited defines `name`.
fn below_sketch(world: &World, name: &str) -> bool {
    world
        .get_resource::<SketchSession>()
        .is_some_and(|s| crate::variables_ui::defined_below(world, s.element, s.feature, name))
}

/// The variables the value editor lists when `#` is typed, with their values.
fn listed_variables(world: &World) -> Vec<ListedVariable> {
    let u = world.resource::<crate::WorkspaceUnits>().0;
    sketch_variables(world)
        .into_iter()
        .map(|(name, v)| ListedVariable {
            name,
            value: u.with_unit(v.value, v.quantity),
        })
        .collect()
}

/// New variable… in the value editor: a Variable holding the dimension's value, inserted above
/// the sketch (so the sketch can use it), and its name put in the editor.
fn on_new_variable(ev: On<NewVariable>, mut commands: Commands) {
    let field = ev.entity;
    let wanted = ev.name.clone();
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<DimensionEditor>().open else {
            return;
        };
        if editor_box(world, field) != Some(open.entity) {
            return;
        }
        let Some(s) = world.get_resource::<SketchSession>() else {
            return;
        };
        let (element, feature) = (s.element, s.feature);
        let Some(d) = world_sketch(world).and_then(|s| s.dimensions.get(open.id).copied()) else {
            return;
        };
        let u = world.resource::<crate::WorkspaceUnits>().0;
        let q = d.kind.quantity();
        let name = crate::variables_ui::free_name(world, element, &wanted);
        let var_type = match q {
            units::Quantity::Length => cadrs_core::variables::VariableType::Length,
            units::Quantity::Angle => cadrs_core::variables::VariableType::Angle,
            units::Quantity::Count => cadrs_core::variables::VariableType::Number,
        };
        let v = cadrs_core::variables::VariableFeature::typed(
            var_type,
            &name,
            &u.with_unit(d.value, q),
        );
        if !crate::variables_ui::insert_variable_above(world, element, feature, v) {
            return;
        }
        let listed = listed_variables(world);
        if let Some(mut list) = world.get_mut::<VariableList>(field) {
            list.variables = listed;
        }
        cadrs_ui::complete_variable(world, field, &name);
    });
}

fn set_value(world: &mut World, id: DimensionId, value: f64, text: &str) {
    let Some(s) = world.get_resource::<SketchSession>() else {
        return;
    };
    let (element, feature) = (s.element, s.feature);
    // P3F.4: a formula is kept with the value, so it opens again as typed (#205: "100/2", not
    // just 50); one naming a variable is also re-evaluated when the variable changes. A plain
    // value drops it.
    let expr = units::is_formula(text).then(|| text.trim().to_string());
    let old_expr = world_sketch(world).and_then(|s| s.expression(id).map(str::to_string));
    let same = world_sketch(world)
        .and_then(|s| s.dimensions.get(id))
        .is_some_and(|d| d.value == value);
    if same && expr == old_expr {
        return;
    }
    let first = world.resource::<DimensionEditor>().first == Some(id);
    let op = match world_sketch(world) {
        _ if same => SketchOp::SetDimensionExpr {
            id,
            expr: expr.clone(),
        },
        Some(sk) if first => set_value_op(sk, id, value, true),
        _ => SketchOp::SetDimensionValue { id, value },
    };
    // (The expression goes with a new value whenever there is one: a new value drops a formula
    // of constants, so even the same formula is set again.)
    let op = if same || (expr.is_none() && old_expr.is_none()) {
        op
    } else {
        SketchOp::Batch(vec![op, SketchOp::SetDimensionExpr { id, expr }])
    };
    if let Some(mut doc) = world.get_resource_mut::<ActiveDocument>()
        && let Err(e) = doc.execute(&EditSketch {
            element,
            feature,
            op,
        })
    {
        warn!("cannot set the dimension: {e}");
    }
}

/// The edit that gives dimension `id` the value `value`, scaling the whole sketch for its first
/// dimension (see [`cadrs_sketch::edit::set_value_op`]).
pub fn set_value_op(
    s: &cadrs_sketch::Sketch,
    id: DimensionId,
    value: f64,
    first: bool,
) -> SketchOp {
    cadrs_sketch::edit::set_value_op(s, id, value, first)
}

fn editor_box(world: &World, field: Entity) -> Option<Entity> {
    let row = world.get::<ChildOf>(field)?.parent();
    Some(world.get::<ChildOf>(row)?.parent())
}

fn on_commit(ev: On<DimEditCommit>, mut commands: Commands) {
    let field = ev.entity;
    let text = ev.value.clone();
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<DimensionEditor>().open else {
            return;
        };
        if editor_box(world, field) != Some(open.entity) {
            return;
        }
        let typed = value_text(&text);
        match value_for(world, open.id, &typed) {
            Ok(v) => {
                set_value(world, open.id, v, &typed);
                finish_preview(world, true);
                close_editor(world, false);
                open_next_editor(world);
            }
            Err(msg) => {
                if let Some(mut b) = world.get_mut::<DimEditBox>(open.entity) {
                    b.set_error(msg, text.clone());
                }
                let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
                world.resource_mut::<QuickDimFlow>().consumed_frame = Some(frame);
                note_config_problem(world, open.id, &text);
            }
        }
    });
}

/// The configuration's variable to blame when `text` is a value dimension `id` can't take: one
/// it names that is 0 or less in the configuration shown (a new output starts at 0 mm), else
/// the only one it names. None when it doesn't evaluate (an unknown name is told as such).
fn config_culprit(world: &World, id: DimensionId, text: &str) -> Option<String> {
    let d = world_sketch(world)?.dimensions.get(id).copied()?;
    let u = world.resource::<crate::WorkspaceUnits>().0;
    let vars = sketch_variables(world);
    u.eval_vars(text, d.kind.quantity(), &vars).ok()?;
    let named: Vec<String> = units::variable_names(text)
        .into_iter()
        .filter(|n| crate::configuration_ui::is_config_variable(world, n))
        .collect();
    named
        .iter()
        .find(|n| vars.iter().any(|(m, v)| m == *n && v.value <= 0.0))
        .or((named.len() == 1).then(|| &named[0]))
        .cloned()
}

/// The open editor's `text` was refused: when a configuration's value is to blame, its cell is
/// shown to be typed in ([`crate::configuration_ui::reveal_problem`]) and the text tried again
/// as the configuration changes ([`retry_after_configuration`]). Whether it was.
fn note_config_problem(world: &mut World, id: DimensionId, text: &str) -> bool {
    let typed = value_text(text);
    let Some(name) = config_culprit(world, id, &typed) else {
        return false;
    };
    if !crate::configuration_ui::reveal_problem(world, &name) {
        return false;
    }
    let Some(config) = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element().map(|e| e.configuration.clone()))
    else {
        return false;
    };
    world.resource_mut::<DimensionEditor>().retry = Some((text.to_string(), config));
    true
}

/// The configuration changed while the open editor waits on a value of it
/// ([`note_config_problem`]): its text is tried again; taken, the editor closes as Enter would
/// have closed it.
fn retry_after_configuration(world: &mut World) {
    let editor = world.resource::<DimensionEditor>();
    let (Some(open), Some((text, was))) = (editor.open, editor.retry.as_ref()) else {
        return;
    };
    let changed = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element())
        .is_some_and(|e| e.configuration != *was);
    if !changed {
        return;
    }
    let text = text.clone();
    let typed = value_text(&text);
    match value_for(world, open.id, &typed) {
        Ok(v) => {
            set_value(world, open.id, v, &typed);
            finish_preview(world, true);
            close_editor(world, false);
            open_next_editor(world);
        }
        Err(msg) => {
            if let Some(mut b) = world.get_mut::<DimEditBox>(open.entity) {
                b.set_error(msg, text.clone());
            }
            if !note_config_problem(world, open.id, &text) {
                world.resource_mut::<DimensionEditor>().retry = None;
                crate::configuration_ui::clear_problem(world);
            }
        }
    }
}

/// The wheel stepped the open editor's value (issue #162): the sketch follows at once. The steps
/// make one undo step ([`DimensionEditor::preview`]); a value it can't take is left for Enter
/// to explain.
fn on_preview(ev: On<DimEditPreview>, mut commands: Commands) {
    let field = ev.entity;
    let text = ev.value.clone();
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<DimensionEditor>().open else {
            return;
        };
        if editor_box(world, field) != Some(open.entity) {
            return;
        }
        let typed = value_text(&text);
        let Ok(v) = value_for(world, open.id, &typed) else {
            return;
        };
        let undo_len = world.resource::<ActiveDocument>().history.undo_len();
        let mark = *world
            .resource_mut::<DimensionEditor>()
            .preview
            .get_or_insert(undo_len);
        set_value(world, open.id, v, &typed);
        world
            .resource_mut::<ActiveDocument>()
            .squash_since(mark, "Edit dimension");
    });
}

/// Ends the wheel's live steps of the open editor's value ([`on_preview`]): kept as their one
/// undo step (with what Enter set after them), or taken back.
fn finish_preview(world: &mut World, keep: bool) {
    let Some(mark) = world.resource_mut::<DimensionEditor>().preview.take() else {
        return;
    };
    let mut doc = world.resource_mut::<ActiveDocument>();
    if keep {
        doc.squash_since(mark, "Edit dimension");
    } else {
        while doc.history.undo_len() > mark && doc.undo().is_some() {}
        doc.discard_since(mark);
    }
}

fn on_cancel(ev: On<DimEditCancel>, mut commands: Commands) {
    let field = ev.entity;
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<DimensionEditor>().open else {
            return;
        };
        if editor_box(world, field) == Some(open.entity) {
            world.resource_mut::<DimensionEditor>().next.clear();
            close_editor(world, false);
        }
    });
}

/// Keeps the editor on its dimension's value (it is hidden until the label has been drawn);
/// closes it if the dimension went away.
#[allow(clippy::too_many_arguments)]
fn sync_dim_edit(
    mut editor: ResMut<DimensionEditor>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    overlay: Res<SketchOverlay>,
    viewport_rect: Res<ViewportRect>,
    sketch_area: Res<crate::sketch_tools::SketchArea>,
    mut q: Query<(&mut Node, &mut Visibility), With<DimEditBox>>,
    mut commands: Commands,
) {
    let Some(open) = editor.open else {
        return;
    };
    let gone = session_sketch(session.as_deref(), doc.as_deref())
        .is_none_or(|s| !s.dimensions.contains_key(open.id));
    if gone {
        editor.open = None;
        // (The wheel's steps stay, as the edit they are.)
        editor.preview = None;
        commands.entity(open.entity).try_despawn();
        return;
    }
    let Some(label) = overlay.dims.iter().find(|l| l.id == open.id) else {
        return;
    };
    let Ok((mut node, mut vis)) = q.get_mut(open.entity) else {
        return;
    };
    // The value row is level with the label and the box starts at the label's left edge,
    // over it (`screens/16b`); the label itself is not drawn while it is edited, so no half
    // value shows beside the box (T3 judge).
    let row_center = cadrs_ui::dim_edit::HEIGHT - 17.0;
    let rect = sketch_area.rect(&viewport_rect);
    let local = label.center - rect.0.min + Vec2::new(-label.half.x, -row_center);
    let (left, top) = (Val::Px(local.x.round()), Val::Px(local.y.round()));
    if node.left != left || node.top != top {
        node.left = left;
        node.top = top;
    }
    vis.set_if_neq(Visibility::Inherited);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        let d = |kind, value| Dimension::new(kind, value, 0.0);
        let mm = units::Units::default();
        let mut s = cadrs_sketch::Sketch::new();
        let c = s.add_line(SVec2::ZERO, SVec2::new(1.0, 0.0));
        let (a, b) = s.curve_ends(c).unwrap();
        assert_eq!(
            dimension_text(&d(DimensionKind::Aligned { a, b }, 50.0), false, &mm),
            "50"
        );
        assert_eq!(
            dimension_text(&d(DimensionKind::Aligned { a, b }, 33.173_891), true, &mm),
            "33.17389"
        );
        assert_eq!(
            dimension_text(&d(DimensionKind::Diameter { curve: c }, 20.0), false, &mm),
            "Ø20"
        );
        assert_eq!(
            dimension_text(&d(DimensionKind::Radius { curve: c }, 8.5), false, &mm),
            "R8.5"
        );
        let cr = cadrs_sketch::CurveRef::Curve(c);
        assert_eq!(
            dimension_text(
                &d(
                    DimensionKind::Angle {
                        a: cr,
                        b: cr,
                        flip_a: false,
                        flip_b: false,
                        ccw: None,
                    },
                    47.7291
                ),
                false,
                &mm
            ),
            "47.729°"
        );
        // In inches.
        let inch = units::Units::new(units::LengthUnit::Inch, 3);
        assert_eq!(
            dimension_text(&d(DimensionKind::Aligned { a, b }, 50.8), false, &inch),
            "2"
        );
        assert_eq!(
            dimension_text(&d(DimensionKind::Diameter { curve: c }, 25.4), false, &inch),
            "Ø1"
        );
    }

    /// A Part Studio of `#above`, a sketch with a 16 mm circle's diameter, and `#below`, with
    /// the sketch open.
    fn variables_app() -> (App, DimensionId) {
        use cadrs_core::document::SketchFeature;
        use cadrs_core::variables::VariableFeature;
        use cadrs_core::{Document, Feature, FeatureId, FeatureKind};
        let mut sketch = cadrs_sketch::Sketch::new();
        SketchOp::AddCircle {
            center: crate::sketch_tools::SVec2::new(0.0, 0.0),
            radius: 8.0,
            construction: false,
        }
        .apply(&mut sketch)
        .unwrap();
        let curve = sketch.curves.keys().next().unwrap();
        let dim =
            sketch
                .dimensions
                .insert(Dimension::new(DimensionKind::Diameter { curve }, 16.0, 0.0));
        let var = |name: &str, expr: &str| {
            Feature::new(
                FeatureId::new(),
                format!("#{name}"),
                FeatureKind::Variable(VariableFeature::length(name, expr)),
            )
        };
        let mut doc = Document::new("Variables");
        let element = doc.elements[0].id;
        let feature = FeatureId::new();
        let features = doc.elements[0].features_mut().unwrap();
        features.push(var("above", "10 mm"));
        features.push(Feature::new(
            feature,
            "Sketch 1",
            FeatureKind::Sketch(SketchFeature {
                plane: Some(cadrs_sketch::PlaneRef::Top),
                disable_imprinting: true,
                geometry: sketch,
            }),
        ));
        features.push(var("below", "4 mm"));
        let mut app = App::new();
        app.insert_resource(ActiveDocument::new(doc))
            .init_resource::<crate::WorkspaceUnits>()
            .init_resource::<DimensionEditor>()
            .insert_resource(SketchSession {
                element,
                feature,
                is_new: false,
                mark: 0,
                before: None,
                waiting_for_plane: false,
                plane_extent: Vec2::splat(100.0),
                plane_center: Vec2::ZERO,
                prompted: false,
                show_final: false,
            });
        (app, dim)
    }

    #[test]
    fn hash_lists_only_the_variables_above_the_sketch() {
        let (app, _) = variables_app();
        assert_eq!(
            listed_variables(app.world()),
            vec![ListedVariable {
                name: "above".into(),
                value: "10 mm".into(),
            }]
        );
    }

    #[test]
    fn a_variable_the_sketch_cannot_use_says_why() {
        let (app, dim) = variables_app();
        let w = app.world();
        assert_eq!(value_for(w, dim, "#above + 2 mm"), Ok(12.0));
        // "25 mm" with the number replaced by a variable: the unit left after it goes.
        assert_eq!(value_text("#above mm"), "#above");
        assert_eq!(value_for(w, dim, &value_text("#above mm")), Ok(10.0));
        let below = value_for(w, dim, "#below").unwrap_err();
        assert!(below.contains("below this sketch"), "{below}");
        assert_eq!(
            value_for(w, dim, "#nope"),
            Err("There is no variable #nope".into())
        );
        assert_eq!(
            value_for(w, dim, "#"),
            Err("Type a variable's name after #".into())
        );
    }

    #[test]
    fn a_new_variable_goes_above_the_sketch_in_one_step() {
        let (mut app, dim) = variables_app();
        let w = app.world_mut();
        let s = w.resource::<SketchSession>().clone();
        let steps = w.resource::<ActiveDocument>().history.undo_len();
        // Taken names fall back to var_N.
        assert_eq!(
            crate::variables_ui::free_name(w, s.element, "below"),
            "var_1"
        );
        assert_eq!(crate::variables_ui::free_name(w, s.element, "d"), "d");
        let v = cadrs_core::variables::VariableFeature::length("d", "16 mm");
        assert!(crate::variables_ui::insert_variable_above(
            w, s.element, s.feature, v
        ));
        let names = |w: &World| -> Vec<String> {
            let doc = w.resource::<ActiveDocument>();
            let el = doc.doc.element(s.element).unwrap();
            el.features().iter().map(|f| f.name.clone()).collect()
        };
        assert_eq!(names(w), ["#above", "#d", "Sketch 1", "#below"]);
        assert_eq!(value_for(w, dim, "#d"), Ok(16.0));
        let mut doc = w.resource_mut::<ActiveDocument>();
        assert_eq!(doc.history.undo_len(), steps + 1);
        doc.undo();
        assert_eq!(names(w), ["#above", "Sketch 1", "#below"]);
    }

    /// The wheel's steps in the value box move the sketch at once, as one undo step: Esc puts
    /// the value (and the undo stack) back, Enter keeps one step (issue #162).
    /// #205: a formula of constants is kept as typed, shown while it still gives the value
    /// (not once the workspace unit has changed under its bare numbers), and dropped by a plain
    /// value.
    #[test]
    fn a_formula_of_constants_is_kept_while_it_gives_the_value() {
        let (mut app, dim) = variables_app();
        let w = app.world_mut();
        let mm = units::Units::default();
        let inch = units::Units::new(units::LengthUnit::Inch, 3);
        let shown = |w: &World, u: &units::Units| {
            let s = world_sketch(w).unwrap();
            let d = s.dimensions[dim];
            (
                d.value,
                shown_formula(s, dim, &d, u).map(str::to_string),
                dimension_text_of(s, dim, &d, false, u, true),
            )
        };
        set_value(w, dim, 50.0, " 100/2 ");
        assert_eq!(shown(w, &mm), (50.0, Some("100/2".into()), "Ø100/2".into()));
        // In inches "100/2" would be 1270 mm: the value shows, and its editor opens on it.
        let (_, formula, text) = shown(w, &inch);
        assert_eq!(formula, None);
        assert!(!text.contains('/'), "{text}");
        // A new formula replaces it, with its value, in one step.
        let steps = w.resource::<ActiveDocument>().history.undo_len();
        set_value(w, dim, 60.0, "120/2");
        assert_eq!(shown(w, &mm).1.as_deref(), Some("120/2"));
        assert_eq!(w.resource::<ActiveDocument>().history.undo_len(), steps + 1);
        // The same again changes nothing; the same value typed plainly drops the formula.
        set_value(w, dim, 60.0, "120/2");
        assert_eq!(w.resource::<ActiveDocument>().history.undo_len(), steps + 1);
        set_value(w, dim, 60.0, "60 mm");
        assert_eq!(shown(w, &mm), (60.0, None, "Ø60".into()));
        // A formula of variables shows whatever the unit.
        set_value(w, dim, 12.0, "#above + 2");
        assert_eq!(shown(w, &inch).1.as_deref(), Some("#above + 2"));
        let s = world_sketch(w).unwrap();
        assert_eq!(s.variable_expression(dim), Some("#above + 2"));
    }

    #[test]
    fn wheel_steps_show_live_as_one_step() {
        let (mut app, dim) = variables_app();
        app.init_resource::<QuickDimFlow>()
            .init_resource::<bevy::diagnostic::FrameCount>()
            .init_resource::<InputFocus>()
            .add_observer(on_preview)
            .add_observer(on_commit)
            .add_observer(on_cancel);
        let w = app.world_mut();
        let steps = w.resource::<ActiveDocument>().history.undo_len();
        let value = |w: &World| world_sketch(w).unwrap().dimensions[dim].value;
        // An open editor: its box, value row and field.
        let open = |w: &mut World| {
            let b = w.spawn_empty().id();
            let row = w.spawn(ChildOf(b)).id();
            let field = w.spawn(ChildOf(row)).id();
            w.resource_mut::<DimensionEditor>().open = Some(OpenEdit { entity: b, id: dim });
            field
        };
        let step = |w: &mut World, field: Entity, v: &str| {
            w.trigger(DimEditPreview {
                entity: field,
                value: v.into(),
            });
            w.flush();
        };
        let field = open(w);
        step(w, field, "17 mm");
        assert_eq!(value(w), 17.0);
        step(w, field, "18 mm");
        assert_eq!(value(w), 18.0);
        assert_eq!(w.resource::<ActiveDocument>().history.undo_len(), steps + 1);
        w.trigger(DimEditCancel { entity: field });
        w.flush();
        assert_eq!(value(w), 16.0);
        assert_eq!(w.resource::<ActiveDocument>().history.undo_len(), steps);
        // Enter keeps the stepped value, one step.
        let field = open(w);
        step(w, field, "17 mm");
        step(w, field, "18 mm");
        w.trigger(DimEditCommit {
            entity: field,
            value: "18 mm".into(),
        });
        w.flush();
        assert_eq!(value(w), 18.0);
        assert_eq!(w.resource::<ActiveDocument>().history.undo_len(), steps + 1);
        assert!(w.resource::<DimensionEditor>().preview.is_none());
    }
}
