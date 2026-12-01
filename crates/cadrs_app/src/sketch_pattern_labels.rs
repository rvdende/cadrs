//! A sketch pattern on the sketch (#346): its marker and its numbers, so a pattern made earlier
//! can be seen and changed where it is, as a dimension or a constraint can.
//!
//! - **The marker** is a small box with the pattern's icon beside its seed (a glyph group of its
//!   own, `sketch_glyphs::Host::Pattern`, dragged as constraint glyphs are). It and the numbers
//!   show together, whatever Show constraints says, until the pattern is a few pixels ([`shown`]).
//!   It stands for the whole pattern ([`SketchEntity::Pattern`]): hovering it highlights the
//!   seed and its copies, a click selects the pattern, **Delete** deletes it
//!   ([`SketchOp::DeletePattern`]: the copies go, the seed stays), a double-click or its menu's
//!   **Edit pattern** opens the pattern's dialog ([`edit_pattern`]).
//! - **The numbers** ([`PatternField`]) are drawn as dimensions are, in the marker's green
//!   rather than a dimension's black, since they are the pattern's own and no dimension of the
//!   sketch (nothing solves, lists or counts them): each direction's count as `4×` with an arrow
//!   onto the seed, its spacing as a dimension from the seed to its first neighbour, a circular
//!   pattern's angle as an arc round its centre (the whole span with Equal spacing, else one
//!   step). They hover, select and delete as the marker does. **Double-clicking one edits it in
//!   place** in the dimension editor ([`cadrs_ui::DimEdit`]): Enter sets it as one undo step
//!   ([`cadrs_sketch::pattern::set_field`]: `EditPattern`, or with every count 1
//!   `DeletePattern`, as the dialog does); a value the pattern cannot have is refused with the
//!   reason, the pattern left as it was.
//! - **While the pattern dialog is open** the numbers shown are the dialog's, for the pattern
//!   being made or edited, and editing one changes the dialog's value (no edit of the sketch
//!   until ✓). The second direction's count shows as `1×` so it can be found: a count above 1
//!   there turns the direction on.
//!
//! `Name`s, for scenarios (`<n>` is the pattern's place among the sketch's patterns, from 0, or
//! `draft` for the one in the dialog): the marker `sketch-pattern-marker-<n>`; the labels
//! `sketch-pattern-<n>-count`, `sketch-pattern-<n>-spacing` (with `-2` after it for the second
//! direction's) and `sketch-pattern-<n>-angle` (the number first: `sketch-pattern-count-2` is a
//! field of the dialog); the editor `sketch-pattern-edit` (its field
//! `sketch-pattern-edit-field`); the menu's items `sketch-pattern-menu-edit` and
//! `sketch-pattern-menu-delete`.

use bevy::input_focus::InputFocus;
use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use cadrs_sketch::pattern::{PatternField, PatternKind, set_field};
use cadrs_sketch::units::{Quantity, eval, format_with_unit};
use cadrs_sketch::{PatternId, Sketch, SketchEntity, SketchOp};
use cadrs_ui::i18n::tr;
use cadrs_ui::prelude::*;
use cadrs_ui::{DimEdit, DimEditBox, DimEditCancel, DimEditCommit, Menu, MenuAction, MenuItem};

use crate::sketch::{ActiveSketchTool, PartStudioMode, SketchSession, SketchTool};
use crate::sketch_glyphs::SketchOverlay;
use crate::sketch_pattern::PatternTool;
use crate::sketch_tools::{
    QuickDimFlow, SketchSelection, SketchToolsSet, over_viewport, session_sketch, world_sketch,
};
use crate::viewport::{ViewportArea, ViewportRect};
use crate::{ActiveDocument, AppState};

pub struct SketchPatternLabelsPlugin;

impl Plugin for SketchPatternLabelsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PatternValueEditor>()
            .add_systems(
                Update,
                (
                    pattern_pointer.run_if(in_state(PartStudioMode::Sketching)),
                    sync_editor,
                )
                    .chain()
                    .in_set(SketchToolsSet)
                    .after(crate::sketch_tools::sketch_pointer)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(OnExit(PartStudioMode::Sketching), close_on_exit)
            .add_observer(on_commit)
            .add_observer(on_cancel)
            .add_observer(on_menu);
    }
}

/// One of a pattern's numbers drawn this frame: whose it is (`None`: the pattern dialog's
/// draft), which, and its value's screen box (center, half size).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PatternLabel {
    pub owner: Option<PatternId>,
    pub field: PatternField,
    pub center: Vec2,
    pub half: Vec2,
}

impl PatternLabel {
    pub fn contains(&self, p: Vec2) -> bool {
        let d = (p - self.center).abs();
        d.x <= self.half.x && d.y <= self.half.y
    }
}

/// The pattern number whose value is under a screen point.
pub fn label_at(overlay: &SketchOverlay, p: Vec2) -> Option<PatternLabel> {
    overlay
        .patterns
        .iter()
        .rev()
        .find(|l| l.contains(p))
        .copied()
}

/// Whether a pattern's marker and its numbers are shown at the view's zoom: both by this one
/// test ([`cadrs_sketch::pattern::readable`]), whatever Show constraints says, so the way to
/// edit a pattern is there whenever its numbers are.
pub fn shown(
    s: &Sketch,
    map: &crate::sketch_tools::ScreenMap,
    kind: &PatternKind,
    curves: &[cadrs_sketch::CurveId],
    points: &[cadrs_sketch::PointId],
) -> bool {
    cadrs_sketch::pattern::Seed::of(s, curves, points)
        .is_some_and(|seed| cadrs_sketch::pattern::readable(s, kind, &seed, map.px_per_mm() as f64))
}

/// The `Name` of a pattern number's label: see the module docs. `index` is the pattern's place
/// among the sketch's patterns, `None` for the dialog's draft.
pub fn label_name(index: Option<usize>, field: PatternField) -> String {
    let n = index.map_or("draft".to_string(), |i| i.to_string());
    let (what, second) = match field {
        PatternField::Count { second } => ("count", second),
        PatternField::Spacing { second } => ("spacing", second),
        PatternField::Angle => ("angle", false),
    };
    let tail = if second { "-2" } else { "" };
    format!("sketch-pattern-{n}-{what}{tail}")
}

/// A pattern number as its label shows it: `4×`, `15 mm`, `30°`.
pub fn field_text(kind: &PatternKind, field: PatternField) -> Option<String> {
    let v = kind.value(field)?;
    Some(match field {
        PatternField::Count { .. } => format!("{v}×"),
        PatternField::Spacing { .. } => format_with_unit(v, Quantity::Length),
        // (As a dimension on the sketch writes an angle; its editor opens on "30 deg".)
        PatternField::Angle => format_with_unit(v, Quantity::Angle).replace(" deg", "°"),
    })
}

/// A pattern number as its editor opens on it, and how many of its characters are the number
/// (selected, so typing replaces it and keeps the unit).
fn editor_text(kind: &PatternKind, field: PatternField) -> Option<(String, usize)> {
    let v = kind.value(field)?;
    let text = match field {
        PatternField::Count { .. } => v.to_string(),
        PatternField::Spacing { .. } => format_with_unit(v, Quantity::Length),
        PatternField::Angle => format_with_unit(v, Quantity::Angle),
    };
    let number = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-'))
        .count();
    let select = if number == 0 {
        text.chars().count()
    } else {
        number
    };
    Some((text, select))
}

/// A count as typed: a whole number of instances, at least 1 (as the pattern dialog reads it).
pub fn parse_count(text: &str) -> Option<u32> {
    eval(text, Quantity::Count)
        .ok()
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(|v| (v.round() as u32).min(cadrs_sketch::pattern::MAX_INSTANCES as u32))
}

/// The value typed for a field, read as the pattern dialog reads its fields (a count, a
/// length, an angle), or why it is none.
pub fn parse_field(field: PatternField, text: &str) -> Result<f64, String> {
    let said = |e: cadrs_sketch::units::ParseError| e.to_string();
    match field {
        PatternField::Count { .. } => match parse_count(text) {
            Some(n) => Ok(n as f64),
            None => Err(match eval(text, Quantity::Count) {
                Err(e) => said(e),
                Ok(_) => "a pattern needs at least one instance".into(),
            }),
        },
        PatternField::Spacing { .. } => eval(text, Quantity::Length).map_err(said),
        PatternField::Angle => eval(text, Quantity::Angle).map_err(said),
    }
    .and_then(|v| {
        if v.is_finite() {
            Ok(v)
        } else {
            Err("not a number".into())
        }
    })
}

/// The edit that typing `text` for `field` of pattern `id` makes, or why it makes none.
pub fn typed_op(
    s: &Sketch,
    id: PatternId,
    field: PatternField,
    text: &str,
) -> Result<SketchOp, String> {
    set_field(s, id, field, parse_field(field, text)?)
}

/// An error as the editor shows it: its first letter up.
fn sentence(e: String) -> String {
    let mut c = e.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => e,
    }
}

// ---------------------------------------------------------------------------------------------
// Edit pattern

/// Opens the pattern's dialog on it (the dialog the Pattern tools open on a selected pattern).
pub fn edit_pattern(world: &mut World, id: PatternId) {
    let Some(circular) = world_sketch(world)
        .and_then(|s| s.patterns.get(id))
        .map(|p| matches!(p.kind, PatternKind::Circular { .. }))
    else {
        return;
    };
    close_editor(world, false);
    // The Pattern tool opens on the pattern selected (`sketch_pattern::follow_tool`).
    world.resource_mut::<SketchSelection>().0 = vec![SketchEntity::Pattern(id)];
    world.resource_mut::<PatternTool>().draft = None;
    world.resource_mut::<ActiveSketchTool>().tool = if circular {
        SketchTool::CircularPattern
    } else {
        SketchTool::Pattern
    };
}

/// The anchor of a pattern's context menu.
#[derive(Component)]
struct PatternMenuFor(PatternId);

/// Right-click on a pattern's marker or one of its numbers: Edit pattern, Delete.
pub fn open_pattern_menu(world: &mut World, id: PatternId, at: Vec2) {
    let theme = world.resource::<Theme>().clone();
    world.resource_mut::<SketchSelection>().0 = vec![SketchEntity::Pattern(id)];
    let menu = Menu::new("sketch-pattern-menu")
        .min_width(180.0)
        .item_height(23.0)
        .item(MenuItem::new("sketch-pattern-menu-edit", tr("sketch-pattern-edit")).icon("edit"))
        .item(MenuItem::new("sketch-pattern-menu-delete", tr("common-delete")).icon("delete"));
    let mut commands = world.commands();
    let anchor = cadrs_ui::open_context_menu(&mut commands, at, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((PatternMenuFor(id), DespawnOnExit(AppState::Document)));
    world.flush();
}

fn on_menu(ev: On<MenuAction>, q: Query<&PatternMenuFor>, mut commands: Commands) {
    let Ok(anchor) = q.get(ev.entity) else { return };
    let id = anchor.0;
    match ev.item.as_str() {
        "sketch-pattern-menu-edit" => {
            commands.queue(move |world: &mut World| edit_pattern(world, id));
        }
        "sketch-pattern-menu-delete" => {
            commands.queue(move |world: &mut World| {
                world.resource_mut::<SketchSelection>().0.clear();
                apply(world, SketchOp::DeletePattern { id });
            });
        }
        _ => {}
    }
}

/// Applies an edit to the sketch being edited, as one undo step.
fn apply(world: &mut World, op: SketchOp) {
    let Some(target) = world
        .get_resource::<SketchSession>()
        .map(|s| (s.element, s.feature))
    else {
        return;
    };
    crate::sketch_tools::execute_now(world, target, op);
}

// ---------------------------------------------------------------------------------------------
// The value editor

/// The open editor of a pattern number.
#[derive(Resource, Debug, Default)]
pub struct PatternValueEditor {
    pub open: Option<OpenValue>,
}

#[derive(Debug, Clone, Copy)]
pub struct OpenValue {
    pub entity: Entity,
    /// The pattern (`None`: the dialog's draft).
    pub owner: Option<PatternId>,
    pub field: PatternField,
}

/// The pattern a label belongs to as it is now: the sketch's, or the dialog's draft as shown.
fn kind_of(world: &World, owner: Option<PatternId>) -> Option<PatternKind> {
    match owner {
        Some(id) => world_sketch(world)?.patterns.get(id).map(|p| p.kind),
        None => world
            .resource::<PatternTool>()
            .draft
            .as_ref()
            .map(|d| d.shown_kind()),
    }
}

/// Opens the editor on a pattern number (closing any other).
pub fn open_editor(world: &mut World, owner: Option<PatternId>, field: PatternField) {
    close_editor(world, false);
    let Some((text, select)) = kind_of(world, owner).and_then(|k| editor_text(&k, field)) else {
        return;
    };
    let theme = world.resource::<Theme>().clone();
    let mut q = world.query_filtered::<Entity, With<ViewportArea>>();
    let viewport = q.iter(world).next();
    let Some(area) = world
        .resource::<crate::sketch_tools::SketchArea>()
        .host(viewport, world.resource::<ViewportRect>())
        .0
    else {
        return;
    };
    let entity = world
        .spawn((
            DimEdit::new("sketch-pattern-edit", text)
                .select_prefix(select)
                .build(&theme),
            Visibility::Hidden,
            ZIndex(6),
        ))
        .insert(ChildOf(area))
        .id();
    world.resource_mut::<PatternValueEditor>().open = Some(OpenValue {
        entity,
        owner,
        field,
    });
}

/// Sets what was typed. An error (shown in the editor) for what the pattern cannot have.
fn set_typed(world: &mut World, open: OpenValue, text: &str) -> Result<(), String> {
    match open.owner {
        Some(id) => {
            let s = world_sketch(world).ok_or("the sketch is gone")?;
            let op = typed_op(s, id, open.field, text)?;
            // The same value: nothing to undo.
            if matches!(&op, SketchOp::EditPattern { kind, .. } if s.patterns.get(id).is_some_and(|p| p.kind == *kind))
            {
                return Ok(());
            }
            apply(world, op);
            Ok(())
        }
        None => {
            let v = parse_field(open.field, text)?;
            let s = world_sketch(world).ok_or("the sketch is gone")?;
            let draft = world.resource::<PatternTool>().draft.clone();
            let mut draft = draft.ok_or("the pattern dialog is closed")?;
            draft.set_field(open.field, v);
            draft.kind().validate(s)?;
            world.resource_mut::<PatternTool>().draft = Some(draft);
            Ok(())
        }
    }
}

/// Closes the editor; with `commit`, a valid typed value is set first.
pub fn close_editor(world: &mut World, commit: bool) {
    let Some(open) = world.resource_mut::<PatternValueEditor>().open.take() else {
        return;
    };
    if commit && let Some(text) = crate::sketch_dimension::editor_text(world, open.entity) {
        let _ = set_typed(world, open, &text);
    }
    if let Ok(e) = world.get_entity_mut(open.entity) {
        e.despawn();
    }
    // The key that closed it (Enter, Esc) is not also the sketch's.
    let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
    world.resource_mut::<QuickDimFlow>().consumed_frame = Some(frame);
    world.resource_mut::<InputFocus>().clear();
}

fn editor_box(world: &World, field: Entity) -> Option<Entity> {
    let row = world.get::<ChildOf>(field)?.parent();
    Some(world.get::<ChildOf>(row)?.parent())
}

fn on_commit(ev: On<DimEditCommit>, mut commands: Commands) {
    let field = ev.entity;
    let text = ev.value.clone();
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<PatternValueEditor>().open else {
            return;
        };
        if editor_box(world, field) != Some(open.entity) {
            return;
        }
        match set_typed(world, open, &text) {
            Ok(()) => close_editor(world, false),
            Err(msg) => {
                if let Some(mut b) = world.get_mut::<DimEditBox>(open.entity) {
                    b.set_error(sentence(msg), text.clone());
                }
                let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
                world.resource_mut::<QuickDimFlow>().consumed_frame = Some(frame);
            }
        }
    });
}

fn on_cancel(ev: On<DimEditCancel>, mut commands: Commands) {
    let field = ev.entity;
    commands.queue(move |world: &mut World| {
        let Some(open) = world.resource::<PatternValueEditor>().open else {
            return;
        };
        if editor_box(world, field) == Some(open.entity) {
            close_editor(world, false);
        }
    });
}

fn close_on_exit(mut editor: ResMut<PatternValueEditor>, mut commands: Commands) {
    if let Some(open) = editor.open.take() {
        commands.entity(open.entity).try_despawn();
    }
}

/// Keeps the editor on its label (hidden until the label has been drawn); closes it if what it
/// edits went away.
#[allow(clippy::too_many_arguments)]
fn sync_editor(
    mut editor: ResMut<PatternValueEditor>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    tool: Res<PatternTool>,
    overlay: Res<SketchOverlay>,
    viewport_rect: Res<ViewportRect>,
    sketch_area: Res<crate::sketch_tools::SketchArea>,
    mut q: Query<(&mut Node, &mut Visibility), With<DimEditBox>>,
    mut commands: Commands,
) {
    let Some(open) = editor.open else {
        return;
    };
    let kind = match open.owner {
        Some(id) => session_sketch(session.as_deref(), doc.as_deref())
            .and_then(|s| s.patterns.get(id))
            .map(|p| p.kind),
        None => tool.draft.as_ref().map(|d| d.shown_kind()),
    };
    if kind.is_none_or(|k| k.value(open.field).is_none()) {
        editor.open = None;
        commands.entity(open.entity).try_despawn();
        return;
    }
    let Some(label) = overlay
        .patterns
        .iter()
        .find(|l| l.owner == open.owner && l.field == open.field)
    else {
        return;
    };
    let Ok((mut node, mut vis)) = q.get_mut(open.entity) else {
        return;
    };
    // As the dimension editor sits on its dimension's value (`sketch_dimension`).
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

// ---------------------------------------------------------------------------------------------
// Pointer

/// What a click was on, for double-clicks.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Clicked {
    Marker(PatternId),
    Label(Option<PatternId>, PatternField),
}

#[derive(Default)]
struct PointerState {
    press: Option<Vec2>,
    last: Option<(Clicked, f32)>,
}

/// Double-clicks: a marker opens its pattern's dialog, a number its editor. A click elsewhere
/// closes the editor (keeping a valid typed value).
#[allow(clippy::too_many_arguments)]
fn pattern_pointer(
    mut inputs: MessageReader<PointerInput>,
    hover_map: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    tool: Res<ActiveSketchTool>,
    overlay: Res<SketchOverlay>,
    time: Res<Time>,
    editor: Res<PatternValueEditor>,
    q_edit: Query<(&ComputedNode, &UiGlobalTransform), With<DimEditBox>>,
    mut state: Local<PointerState>,
    mut commands: Commands,
) {
    let over = over_viewport(&hover_map, &q_area);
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
            PointerAction::Press(PointerButton::Primary) => {
                state.press = (over && !on_editor(pos)).then_some(pos);
            }
            PointerAction::Release(PointerButton::Primary) => {
                let Some(press) = state.press.take() else {
                    continue;
                };
                if press.distance(pos) > crate::sketch_tools::DRAG_THRESHOLD {
                    continue;
                }
                if editor.open.is_some() {
                    commands.queue(|world: &mut World| close_editor(world, true));
                }
                if !tool.tool.selects() {
                    state.last = None;
                    continue;
                }
                let hit = crate::sketch_glyphs::marker_at(&overlay, pos)
                    .map(Clicked::Marker)
                    .or_else(|| label_at(&overlay, pos).map(|l| Clicked::Label(l.owner, l.field)));
                let Some(hit) = hit else {
                    state.last = None;
                    continue;
                };
                let now = time.elapsed_secs();
                match state.last {
                    Some((last, t))
                        if last == hit && now - t <= cadrs_ui::inline_edit::DOUBLE_CLICK_TIME =>
                    {
                        state.last = None;
                        commands.queue(move |world: &mut World| match hit {
                            Clicked::Marker(id) => edit_pattern(world, id),
                            // (The two clicks selected the pattern and let it go again.)
                            Clicked::Label(owner, field) => open_editor(world, owner, field),
                        });
                    }
                    _ => state.last = Some((hit, now)),
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_sketch::pattern::Direction;
    use cadrs_sketch::{CurveRef, Vec2 as SVec2};

    fn pattern(count: u32, second: Option<u32>) -> (Sketch, PatternId) {
        let mut s = Sketch::new();
        SketchOp::AddCircle {
            center: SVec2::new(0.0, 0.0),
            radius: 2.0,
            construction: false,
        }
        .apply(&mut s)
        .unwrap();
        let hole = s.curves.keys().next().unwrap();
        let dir = |axis, count| Direction {
            axis,
            spacing: 10.0,
            count,
            centered: false,
        };
        let kind = PatternKind::Linear {
            first: dir(CurveRef::XAxis, count),
            second: second.map(|n| dir(CurveRef::YAxis, n)),
        };
        let id = cadrs_sketch::pattern::add(&mut s, kind, &[hole], &[]).unwrap();
        (s, id)
    }

    /// #346: what the labels say and are called.
    #[test]
    fn labels_text_and_names() {
        let (s, id) = pattern(4, Some(3));
        let kind = s.patterns[id].kind;
        let count = PatternField::Count { second: false };
        let spacing2 = PatternField::Spacing { second: true };
        assert_eq!(field_text(&kind, count).unwrap(), "4×");
        assert_eq!(field_text(&kind, spacing2).unwrap(), "10 mm");
        assert_eq!(field_text(&kind, PatternField::Angle), None);
        assert_eq!(label_name(Some(0), count), "sketch-pattern-0-count");
        assert_eq!(label_name(Some(2), spacing2), "sketch-pattern-2-spacing-2");
        assert_eq!(
            label_name(None, PatternField::Angle),
            "sketch-pattern-draft-angle"
        );
        // The editor opens on the number, selected; the unit stays.
        assert_eq!(editor_text(&kind, count).unwrap(), ("4".into(), 1));
        assert_eq!(editor_text(&kind, spacing2).unwrap(), ("10 mm".into(), 2));
    }

    /// #346: a number typed on the sketch edits the pattern as its dialog does: a count makes
    /// the copies again, 1 everywhere deletes the pattern, a distance is read with its unit,
    /// and what the pattern cannot have is refused with the sketch left as it was.
    #[test]
    fn a_typed_value_edits_the_pattern() {
        let (mut s, id) = pattern(4, None);
        let count = PatternField::Count { second: false };
        let spacing = PatternField::Spacing { second: false };
        assert_eq!(s.curves.len(), 4);
        typed_op(&s, id, count, "6").unwrap().apply(&mut s).unwrap();
        assert_eq!(s.curves.len(), 6);
        // A formula, and a unit.
        typed_op(&s, id, count, "2+1")
            .unwrap()
            .apply(&mut s)
            .unwrap();
        assert_eq!(s.curves.len(), 3);
        typed_op(&s, id, spacing, "2 cm")
            .unwrap()
            .apply(&mut s)
            .unwrap();
        let far = s.points.values().map(|p| p.pos.x).fold(f64::MIN, f64::max);
        assert!((far - 40.0).abs() < 1e-9, "{far}");
        // Back through the seed: the copies on the other side.
        typed_op(&s, id, spacing, "-15")
            .unwrap()
            .apply(&mut s)
            .unwrap();
        let far = s.points.values().map(|p| p.pos.x).fold(f64::MAX, f64::min);
        assert!((far + 30.0).abs() < 1e-9, "{far}");
        // Refused: no count, none at all, no distance, not a number.
        let before = s.clone();
        for (field, text) in [(count, "0"), (count, "abc"), (spacing, "0"), (spacing, "")] {
            assert!(typed_op(&s, id, field, text).is_err(), "{field:?} {text:?}");
        }
        assert!(s == before);
        // One instance: the pattern goes, the seed stays.
        let op = typed_op(&s, id, count, "1").unwrap();
        assert_eq!(op, SketchOp::DeletePattern { id });
        op.apply(&mut s).unwrap();
        assert!(s.patterns.is_empty());
        assert_eq!(s.curves.len(), 1);
    }
}
