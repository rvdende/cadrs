//! Sketch patterns (#346, [`cadrs_sketch::pattern`]): the Pattern ▾ tools' dialog.
//!
//! **Linear pattern** and **Circular pattern** (Pattern ▾ in the sketch toolbar) open a small
//! dialog beside the sketch's, with the selected curves as the entities to pattern. The view
//! keeps selecting as usual while it is open, and the dialog follows the selection:
//!
//! - **Entities**: the curves selected (a pattern's copies can't be patterned again).
//! - **Direction** (Linear): a sketch line or axis, X by default; click the field, then a line
//!   or axis. **Count** (the seed included) and **Distance** between neighbours; **Opposite
//!   direction**; **Second direction** with its own line, count and distance; **Centered** (the
//!   copies to both sides of the seed).
//! - **Centre** (Circular): a sketch point or the origin (by default); **Count**, **Angle**
//!   (with **Equal spacing** the whole span, 360° a full turn; else the angle between
//!   neighbours), **Opposite direction**.
//!
//! The copies are previewed in the sketch while the dialog is open. ✓ or Enter adds the
//! pattern ([`SketchOp::AddPattern`], one undo step); ✕ or Esc drops it. Right-clicking a
//! pattern's curve offers **Edit pattern** (the same dialog, [`SketchOp::EditPattern`]) and
//! **Delete pattern** (its copies with it; [`SketchOp::DeletePattern`]).
//!
//! Names: `sketch-pattern-dialog`, `sketch-pattern-entities`, `sketch-pattern-direction`,
//! `sketch-pattern-count`, `sketch-pattern-distance`, `sketch-pattern-flip`,
//! `sketch-pattern-second`, `sketch-pattern-direction2`, `sketch-pattern-count2`,
//! `sketch-pattern-distance2`, `sketch-pattern-flip2`, `sketch-pattern-centered`,
//! `sketch-pattern-center`, `sketch-pattern-angle`, `sketch-pattern-equal`.

use bevy::prelude::*;
use cadrs_sketch::pattern::{PatternDirection, PatternKind};
use cadrs_sketch::units::Quantity;
use cadrs_sketch::{CurveId, CurveKind, CurveRef, PatternId, PointRef, SketchEntity, SketchOp};
use cadrs_ui::i18n::tr;
use cadrs_ui::menu::{Menu, MenuAction, MenuItem};
use cadrs_ui::{
    CheckboxChange, FeatureDialog, FeatureDialogAccept, FeatureDialogCancel, FeatureDialogState,
    NumberField, NumberFieldCommit, NumberFieldState, OptionRow, SelectionField,
    SelectionFieldActivate, Theme,
};

use crate::sketch::{ActiveSketchTool, PartStudioMode, SketchSession, SketchTool};
use crate::sketch_draw::SketchRubberGizmos;
use crate::sketch_tools::{SketchSelection, session_plane, session_sketch, world_sketch};
use crate::viewport::ViewportArea;
use crate::{ActiveDocument, AppState};

pub struct SketchPatternPlugin;

impl Plugin for SketchPatternPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(on_accept)
            .add_observer(on_cancel)
            .add_observer(on_number)
            .add_observer(on_check)
            .add_observer(on_activate)
            .add_observer(on_pattern_menu)
            .add_systems(
                Update,
                (start_from_tool, follow_selection, sync_dialog)
                    .chain()
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                Update,
                draw_preview
                    .after(crate::sketch_draw::SketchDrawSet)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                OnExit(PartStudioMode::Sketching),
                |mut commands: Commands| commands.queue(close),
            );
    }
}

/// Which field takes the next pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PatternField {
    #[default]
    Entities,
    Direction,
    Direction2,
    Center,
}

/// The open pattern dialog: what it adds or edits, and its values.
#[derive(Resource, Debug, Clone)]
pub struct PatternSession {
    /// The pattern being edited (`None`: a new one).
    pub editing: Option<PatternId>,
    pub circular: bool,
    pub seeds: Vec<CurveId>,
    pub field: PatternField,
    pub first: PatternDirection,
    pub second_on: bool,
    pub second: PatternDirection,
    pub centered: bool,
    pub center: PointRef,
    pub count: u32,
    /// Degrees.
    pub angle: f64,
    pub equal_spacing: bool,
    pub flip: bool,
    /// The frame it closed in: its Enter or Esc is not the sketch's.
    pub closed_frame: Option<u32>,
}

impl PatternSession {
    fn new(circular: bool, seeds: Vec<CurveId>) -> Self {
        Self {
            editing: None,
            circular,
            seeds,
            field: PatternField::Entities,
            first: PatternDirection {
                axis: CurveRef::XAxis,
                count: 3,
                spacing: 20.0,
                flip: false,
            },
            second_on: false,
            second: PatternDirection {
                axis: CurveRef::YAxis,
                count: 2,
                spacing: 20.0,
                flip: false,
            },
            centered: false,
            center: PointRef::Origin,
            count: 4,
            angle: 360.0,
            equal_spacing: true,
            flip: false,
            closed_frame: None,
        }
    }

    /// The session of pattern `id` as it is.
    fn of(sketch: &cadrs_sketch::Sketch, id: PatternId) -> Option<Self> {
        let p = sketch.patterns.get(id)?;
        let mut s = Self::new(
            matches!(p.kind, PatternKind::Circular { .. }),
            p.seeds.clone(),
        );
        s.editing = Some(id);
        match p.kind {
            PatternKind::Linear {
                first,
                second,
                centered,
            } => {
                s.first = first;
                s.second_on = second.is_some();
                if let Some(d) = second {
                    s.second = d;
                }
                s.centered = centered;
            }
            PatternKind::Circular {
                center,
                count,
                angle,
                equal_spacing,
                flip,
            } => {
                s.center = center;
                s.count = count;
                s.angle = angle;
                s.equal_spacing = equal_spacing;
                s.flip = flip;
            }
        }
        Some(s)
    }

    /// The pattern the dialog describes.
    pub fn kind(&self) -> PatternKind {
        if self.circular {
            PatternKind::Circular {
                center: self.center,
                count: self.count,
                angle: self.angle,
                equal_spacing: self.equal_spacing,
                flip: self.flip,
            }
        } else {
            PatternKind::Linear {
                first: self.first,
                second: self.second_on.then_some(self.second),
                centered: self.centered,
            }
        }
    }

    /// The edit ✓ makes.
    pub fn op(&self) -> SketchOp {
        match self.editing {
            Some(pattern) => SketchOp::EditPattern {
                pattern,
                kind: self.kind(),
                seeds: Some(self.seeds.clone()),
            },
            None => SketchOp::AddPattern {
                seeds: self.seeds.clone(),
                kind: self.kind(),
            },
        }
    }
}

/// Whether a pattern dialog is open.
pub fn is_open(world: &World) -> bool {
    world.contains_resource::<PatternSession>()
}

/// Marks the dialog's wrapper.
#[derive(Component)]
struct PatternDialogRoot;

/// The values the dialog was built for.
#[derive(Component, Debug, Clone, PartialEq)]
struct BuiltFor(Vec<String>);

/// A number field of the dialog.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Num {
    Count,
    Distance,
    Count2,
    Distance2,
    Angle,
}

/// A selection field of the dialog.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
struct Sel(PatternField);

/// Opens the dialog for a new pattern of the selected curves.
pub fn open_new(world: &mut World, circular: bool) {
    let seeds = selected_seeds(world);
    close(world);
    world.insert_resource(PatternSession::new(circular, seeds));
}

/// Opens the dialog on pattern `id`.
pub fn open_edit(world: &mut World, id: PatternId) {
    let Some(s) = world_sketch(world).and_then(|sk| PatternSession::of(sk, id)) else {
        return;
    };
    close(world);
    world.resource_mut::<SketchSelection>().0 =
        s.seeds.iter().map(|c| SketchEntity::Curve(*c)).collect();
    world.insert_resource(s);
}

/// The selected curves that may be seeds (not a pattern's copies).
fn selected_seeds(world: &World) -> Vec<CurveId> {
    let sketch = world_sketch(world);
    world
        .resource::<SketchSelection>()
        .0
        .iter()
        .filter_map(|e| match *e {
            SketchEntity::Curve(c) => Some(c),
            _ => None,
        })
        .filter(|c| sketch.is_none_or(|s| cadrs_sketch::pattern::copy_of(s, *c).is_none()))
        .collect()
}

/// Closes the dialog, if open.
pub fn close(world: &mut World) {
    let frame = world.resource::<bevy::diagnostic::FrameCount>().0;
    if world.remove_resource::<PatternSession>().is_some() {
        world.insert_resource(ClosedFrame(frame));
    }
    let roots: Vec<Entity> = world
        .query_filtered::<Entity, With<PatternDialogRoot>>()
        .iter(world)
        .collect();
    for e in roots {
        world.entity_mut(e).despawn();
    }
}

/// The frame the dialog last closed in (its Enter or Esc is not the sketch's).
#[derive(Resource, Debug, Clone, Copy)]
pub struct ClosedFrame(pub u32);

/// ✓ / Enter: adds or changes the pattern.
pub fn accept(world: &mut World) {
    let Some(p) = world.get_resource::<PatternSession>().cloned() else {
        return;
    };
    if p.seeds.is_empty() {
        return;
    }
    close(world);
    world.resource_mut::<SketchSelection>().0.clear();
    let Some(s) = world.get_resource::<SketchSession>().cloned() else {
        return;
    };
    crate::sketch_tools::execute_now(world, (s.element, s.feature), p.op());
}

fn is_ours(world: &World, e: Entity) -> bool {
    world.get::<PatternDialog>(e).is_some()
}

/// Marks the dialog itself.
#[derive(Component)]
struct PatternDialog;

fn on_accept(ev: On<FeatureDialogAccept>, mut commands: Commands) {
    let e = ev.entity;
    commands.queue(move |world: &mut World| {
        if is_ours(world, e) {
            accept(world);
        }
    });
}

fn on_cancel(ev: On<FeatureDialogCancel>, mut commands: Commands) {
    let e = ev.entity;
    commands.queue(move |world: &mut World| {
        if is_ours(world, e) {
            close(world);
        }
    });
}

/// Pattern ▾: the tool opens the dialog and hands the view back to selecting.
fn start_from_tool(mut tool: ResMut<ActiveSketchTool>, mut commands: Commands) {
    let circular = match tool.tool {
        SketchTool::Pattern => false,
        SketchTool::CircularPattern => true,
        _ => return,
    };
    tool.tool = SketchTool::Select;
    commands.queue(move |world: &mut World| open_new(world, circular));
}

/// The active field takes what is selected: the curves to pattern, a direction line or axis,
/// the centre point.
fn follow_selection(
    session: Option<ResMut<PatternSession>>,
    mut selection: ResMut<SketchSelection>,
    sk: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
) {
    let Some(mut p) = session else { return };
    let Some(sketch) = session_sketch(sk.as_deref(), doc.as_deref()) else {
        return;
    };
    match p.field {
        PatternField::Entities => {
            if !selection.is_changed() {
                return;
            }
            let seeds: Vec<CurveId> = selection
                .0
                .iter()
                .filter_map(|e| match *e {
                    SketchEntity::Curve(c) => Some(c),
                    _ => None,
                })
                .filter(|c| cadrs_sketch::pattern::copy_of(sketch, *c).is_none())
                .collect();
            if seeds != p.seeds {
                p.seeds = seeds;
            }
        }
        PatternField::Direction | PatternField::Direction2 => {
            let picked = selection.0.iter().rev().find_map(|e| match *e {
                SketchEntity::XAxis => Some(CurveRef::XAxis),
                SketchEntity::YAxis => Some(CurveRef::YAxis),
                SketchEntity::Curve(c)
                    if !p.seeds.contains(&c)
                        && matches!(
                            sketch.curves.get(c).map(|x| x.kind),
                            Some(CurveKind::Line { .. })
                        ) =>
                {
                    Some(CurveRef::Curve(c))
                }
                _ => None,
            });
            if let Some(axis) = picked {
                if p.field == PatternField::Direction {
                    p.first.axis = axis;
                } else {
                    p.second.axis = axis;
                }
                p.field = PatternField::Entities;
                selection.0 = p.seeds.iter().map(|c| SketchEntity::Curve(*c)).collect();
            }
        }
        PatternField::Center => {
            let picked = selection.0.iter().rev().find_map(|e| match *e {
                SketchEntity::Origin => Some(PointRef::Origin),
                SketchEntity::Point(q) => Some(PointRef::Point(q)),
                SketchEntity::Curve(c) => match sketch.curves.get(c).map(|x| x.kind) {
                    // A circle or arc: its centre.
                    Some(CurveKind::Circle { center, .. } | CurveKind::Arc { center, .. })
                        if !p.seeds.contains(&c) =>
                    {
                        Some(PointRef::Point(center))
                    }
                    _ => None,
                },
                _ => None,
            });
            if let Some(c) = picked {
                p.center = c;
                p.field = PatternField::Entities;
                selection.0 = p.seeds.iter().map(|c| SketchEntity::Curve(*c)).collect();
            }
        }
    }
}

fn axis_label(a: CurveRef) -> String {
    match a {
        CurveRef::XAxis => tr("sketch-pattern-x-axis"),
        CurveRef::YAxis => tr("sketch-pattern-y-axis"),
        CurveRef::Curve(_) => tr("sketch-pattern-line"),
    }
}

/// Builds the dialog again when what it shows changed.
fn sync_dialog(
    session: Option<Res<PatternSession>>,
    theme: Res<Theme>,
    units: Res<crate::WorkspaceUnits>,
    q_area: Query<Entity, With<ViewportArea>>,
    mut q_dialog: Query<(Entity, &BuiltFor, &mut FeatureDialogState), With<PatternDialog>>,
    q_roots: Query<Entity, With<PatternDialogRoot>>,
    mut commands: Commands,
) {
    let Some(p) = session else {
        for e in &q_roots {
            commands.entity(e).try_despawn();
        }
        return;
    };
    let len = |v: f64| units.0.with_unit(v, Quantity::Length);
    let n = p.seeds.len();
    let entities = (n > 0).then(|| {
        if n == 1 {
            tr("sketch-pattern-one-entity")
        } else {
            cadrs_ui::i18n::tr_with(
                "sketch-pattern-entities-count",
                &[("count", &n.to_string())],
            )
        }
    });
    let center = match p.center {
        PointRef::Origin => tr("sketch-pattern-origin"),
        PointRef::Point(_) => tr("sketch-pattern-point"),
    };
    let key: Vec<String> = vec![
        format!("{} {:?} {:?}", p.circular, p.field, entities),
        axis_label(p.first.axis),
        p.first.count.to_string(),
        len(p.first.spacing),
        format!(
            "{} {} {} {}",
            p.first.flip, p.second_on, p.second.flip, p.centered
        ),
        axis_label(p.second.axis),
        p.second.count.to_string(),
        len(p.second.spacing),
        center.clone(),
        p.count.to_string(),
        units.0.with_unit(p.angle, Quantity::Angle),
        format!("{} {}", p.equal_spacing, p.flip),
    ];
    let title = tr(if p.circular {
        "sketch-toolbar-circular-pattern"
    } else {
        "sketch-toolbar-linear-pattern"
    });
    let valid = n > 0;
    if let Some((_, built, mut st)) = q_dialog.iter_mut().next()
        && built.0 == key
    {
        let want = FeatureDialogState {
            title: title.clone(),
            valid,
            error: false,
        };
        if *st != want {
            *st = want;
        }
        return;
    }
    for e in &q_roots {
        commands.entity(e).try_despawn();
    }
    let Some(area) = q_area.iter().next() else {
        return;
    };
    let t = theme.clone();
    let p = p.clone();
    let k = key.clone();
    let dialog = FeatureDialog::new("sketch-pattern-dialog")
        .title(title)
        .valid(valid)
        .body(move |b| {
            b.spawn(Node {
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                ..default()
            })
            .with_children(|b| {
                let sel = |b: &mut ChildSpawner,
                           name: &'static str,
                           f: PatternField,
                           placeholder: &str,
                           value: Option<String>| {
                    b.spawn((
                        Sel(f),
                        SelectionField::new(name)
                            .placeholder(tr(placeholder))
                            .value(value)
                            .active(p.field == f)
                            .build(&t),
                    ));
                };
                let num = |b: &mut ChildSpawner,
                           name: &'static str,
                           which: Num,
                           label: &str,
                           text: String| {
                    b.spawn((
                        which,
                        NumberField::new(name, tr(label))
                            .text(text)
                            .label_width(64.0)
                            .build(&t),
                    ));
                };
                let opt = |b: &mut ChildSpawner, name: &'static str, label: &str, on: bool| {
                    b.spawn(OptionRow::new(name, tr(label)).checked(on).build(&t));
                };
                sel(
                    b,
                    "sketch-pattern-entities",
                    PatternField::Entities,
                    "sketch-pattern-entities",
                    entities.clone(),
                );
                if p.circular {
                    sel(
                        b,
                        "sketch-pattern-center",
                        PatternField::Center,
                        "sketch-pattern-center",
                        Some(center.clone()),
                    );
                    num(
                        b,
                        "sketch-pattern-count",
                        Num::Count,
                        "sketch-pattern-count",
                        k[9].clone(),
                    );
                    num(
                        b,
                        "sketch-pattern-angle",
                        Num::Angle,
                        "sketch-pattern-angle",
                        k[10].clone(),
                    );
                    opt(
                        b,
                        "sketch-pattern-equal",
                        "sketch-pattern-equal-spacing",
                        p.equal_spacing,
                    );
                    opt(b, "sketch-pattern-flip", "sketch-pattern-opposite", p.flip);
                } else {
                    sel(
                        b,
                        "sketch-pattern-direction",
                        PatternField::Direction,
                        "sketch-pattern-direction",
                        Some(k[1].clone()),
                    );
                    num(
                        b,
                        "sketch-pattern-count",
                        Num::Count,
                        "sketch-pattern-count",
                        k[2].clone(),
                    );
                    num(
                        b,
                        "sketch-pattern-distance",
                        Num::Distance,
                        "sketch-pattern-distance",
                        k[3].clone(),
                    );
                    opt(
                        b,
                        "sketch-pattern-flip",
                        "sketch-pattern-opposite",
                        p.first.flip,
                    );
                    opt(
                        b,
                        "sketch-pattern-second",
                        "sketch-pattern-second-direction",
                        p.second_on,
                    );
                    if p.second_on {
                        sel(
                            b,
                            "sketch-pattern-direction2",
                            PatternField::Direction2,
                            "sketch-pattern-direction",
                            Some(k[5].clone()),
                        );
                        num(
                            b,
                            "sketch-pattern-count2",
                            Num::Count2,
                            "sketch-pattern-count",
                            k[6].clone(),
                        );
                        num(
                            b,
                            "sketch-pattern-distance2",
                            Num::Distance2,
                            "sketch-pattern-distance",
                            k[7].clone(),
                        );
                        opt(
                            b,
                            "sketch-pattern-flip2",
                            "sketch-pattern-opposite",
                            p.second.flip,
                        );
                    }
                    opt(
                        b,
                        "sketch-pattern-centered",
                        "sketch-pattern-centered",
                        p.centered,
                    );
                }
            });
        })
        .build(&theme);
    let wrapper = commands
        .spawn((
            Name::new("sketch-pattern-dialog-host"),
            PatternDialogRoot,
            DespawnOnExit(AppState::Document),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(250.0),
                top: Val::Px(0.0),
                ..default()
            },
        ))
        .id();
    let d = commands.spawn((PatternDialog, BuiltFor(key), dialog)).id();
    commands.entity(wrapper).add_child(d);
    commands.entity(area).add_child(wrapper);
}

fn on_number(
    ev: On<NumberFieldCommit>,
    q: Query<&Num>,
    mut q_state: Query<&mut NumberFieldState>,
    units: Res<crate::WorkspaceUnits>,
    session: Option<ResMut<PatternSession>>,
) {
    let (Ok(which), Some(mut p)) = (q.get(ev.entity).copied(), session) else {
        return;
    };
    let text = ev.text.trim();
    let ok = match which {
        Num::Count | Num::Count2 => {
            let n = units
                .0
                .eval(text, Quantity::Count)
                .ok()
                .filter(|v| v.is_finite() && *v >= 1.0 && *v <= 1000.0)
                .map(|v| v.round() as u32);
            match (n, which) {
                (Some(n), Num::Count) if p.circular => p.count = n,
                (Some(n), Num::Count) => p.first.count = n,
                (Some(n), _) => p.second.count = n,
                (None, _) => {}
            }
            n.is_some()
        }
        Num::Distance | Num::Distance2 => {
            let v = units
                .0
                .eval(text, Quantity::Length)
                .ok()
                .filter(|v| v.is_finite() && v.abs() > 1e-9);
            if let Some(v) = v {
                if which == Num::Distance {
                    p.first.spacing = v;
                } else {
                    p.second.spacing = v;
                }
            }
            v.is_some()
        }
        Num::Angle => {
            let v = units
                .0
                .eval(text, Quantity::Angle)
                .ok()
                .filter(|v| v.is_finite() && v.abs() > 1e-9);
            if let Some(v) = v {
                p.angle = v;
            }
            v.is_some()
        }
    };
    if !ok && let Ok(mut s) = q_state.get_mut(ev.entity) {
        s.text = text.to_string();
        s.error = true;
    }
}

fn on_check(ev: On<CheckboxChange>, q: Query<&Name>, session: Option<ResMut<PatternSession>>) {
    let (Ok(name), Some(mut p)) = (q.get(ev.entity), session) else {
        return;
    };
    let on = ev.checked;
    match name.as_str() {
        "sketch-pattern-flip-checkbox" => {
            if p.circular {
                p.flip = on;
            } else {
                p.first.flip = on;
            }
        }
        "sketch-pattern-flip2-checkbox" => p.second.flip = on,
        "sketch-pattern-second-checkbox" => p.second_on = on,
        "sketch-pattern-centered-checkbox" => p.centered = on,
        "sketch-pattern-equal-checkbox" => p.equal_spacing = on,
        _ => {}
    }
}

/// A click on a selection field makes it take the next pick.
fn on_activate(
    ev: On<SelectionFieldActivate>,
    q: Query<&Sel>,
    session: Option<ResMut<PatternSession>>,
    mut selection: ResMut<SketchSelection>,
) {
    let (Ok(sel), Some(mut p)) = (q.get(ev.entity).copied(), session) else {
        return;
    };
    p.field = sel.0;
    if sel.0 != PatternField::Entities {
        // The seeds stay picked; the next line, axis or point picked goes to the field.
        selection.0 = p.seeds.iter().map(|c| SketchEntity::Curve(*c)).collect();
    }
}

/// The copies as they will be, while the dialog is open.
fn draw_preview(
    session: Option<Res<PatternSession>>,
    sk: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    mut g: Gizmos<SketchRubberGizmos>,
) {
    let Some(p) = session else { return };
    if p.seeds.is_empty() {
        return;
    }
    let (Some(sketch), Some(plane)) = (
        session_sketch(sk.as_deref(), doc.as_deref()),
        session_plane(sk.as_deref(), doc.as_deref()),
    ) else {
        return;
    };
    let frame = plane.frame();
    let mut trial = sketch.clone();
    // An edited pattern's own copies don't show twice.
    if let Some(id) = p.editing {
        cadrs_sketch::pattern::remove_pattern(&mut trial, id, false);
    }
    let before: std::collections::HashSet<CurveId> = trial.curves.keys().collect();
    if cadrs_sketch::pattern::add_pattern(&mut trial, &p.seeds, p.kind()).is_err() {
        return;
    }
    let color = Color::srgb_u8(0x46, 0x9c, 0xcd);
    for (id, _) in trial.curves.iter().filter(|(k, _)| !before.contains(k)) {
        let pts: Vec<Vec3> = cadrs_sketch::hit::curve_polyline(&trial, id)
            .into_iter()
            .map(|q| {
                let w = frame.to_world(q);
                Vec3::new(w[0] as f32, w[1] as f32, w[2] as f32)
            })
            .collect();
        g.linestrip(pts, color);
    }
}

// ---------------------------------------------------------------------------------------------
// Context menu

#[derive(Component)]
struct PatternMenuFor(PatternId);

/// The pattern a curve belongs to (a seed or a copy).
pub fn pattern_under(
    sketch: &cadrs_sketch::Sketch,
    hit: Option<SketchEntity>,
) -> Option<PatternId> {
    match hit? {
        SketchEntity::Curve(c) => cadrs_sketch::pattern::pattern_of(sketch, c),
        _ => None,
    }
}

/// Right-click on a pattern's curve: Edit pattern, Delete pattern.
pub fn open_pattern_menu(world: &mut World, id: PatternId, at: Vec2) {
    let theme = world.resource::<Theme>().clone();
    let menu = Menu::new("sketch-pattern-menu")
        .min_width(180.0)
        .item_height(23.0)
        .item(MenuItem::new("sketch-pattern-edit", tr("sketch-pattern-edit")).icon("edit"))
        .item(MenuItem::new("sketch-pattern-delete", tr("sketch-pattern-delete")).icon("delete"));
    let mut commands = world.commands();
    let anchor = cadrs_ui::open_context_menu(&mut commands, at, menu.build(&theme));
    commands
        .entity(anchor)
        .insert((PatternMenuFor(id), DespawnOnExit(AppState::Document)));
    world.flush();
}

fn on_pattern_menu(ev: On<MenuAction>, q: Query<&PatternMenuFor>, mut commands: Commands) {
    let Ok(anchor) = q.get(ev.entity) else { return };
    let id = anchor.0;
    match ev.item.as_str() {
        "sketch-pattern-edit" => commands.queue(move |world: &mut World| open_edit(world, id)),
        "sketch-pattern-delete" => commands.queue(move |world: &mut World| {
            world.resource_mut::<SketchSelection>().0.clear();
            let Some(s) = world.get_resource::<SketchSession>().cloned() else {
                return;
            };
            crate::sketch_tools::execute_now(
                world,
                (s.element, s.feature),
                SketchOp::DeletePattern {
                    pattern: id,
                    keep_copies: false,
                },
            );
        }),
        _ => {}
    }
}
