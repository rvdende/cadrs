//! A 3D sketch edited in the view ([`cadrs_core::sketch3d`]), while its dialog is open:
//!
//! - *Line*, *Arc*, *Spline* and *Curve* place points with clicks: on a point of the sketch, or
//!   on the plane that faces the view (Top, Front or Right, whichever the view looks along most;
//!   Top in a view that looks along none) through the last point placed. Enter, or a click on the
//!   last point again, ends a spline, a curve or a chain of lines; Escape drops what is begun.
//! - The *Pen*'s path goes on through the curves it lands on (a section across several lines is
//!   one path, smooth where its anchors are dragged) until Enter or a click on its last point.
//! - In a flat view (straight along an axis) with a point selected, drawing stays on the plane
//!   through that point: clicks land on it and snap only to what lies in it.
//! - With no tool, a click selects a point (Shift adds; a click on a curve takes its points) and a
//!   drag moves it in the plane of the screen. Points at one place are one point: curves joined
//!   there stay joined.
//! - The selection has arrows along X, Y and Z: dragging one moves it along that axis, and a
//!   distance typed then (or after a click on the arrow) is the move exactly.
//!   Several points also have a quarter ring for each axis (dragged, it turns them about it)
//!   and a square past each arrow's tip (it scales them along it).
//! - A box dragged from empty space selects the points in it; a point drawn onto a path or a
//!   line joins it there, and one drawn onto a part's vertex or edge lands exactly on it. With Ctrl held a point
//!   lands on the face of a part under the pointer: a curve drawn on a body.
//! - *G*, *R* and *S* move, turn and scale the selection as Blender does: the pointer sets how
//!   far, X, Y or Z keeps it to an axis, a number typed is exact (after `=`, a move's number is
//!   the coordinate to go to: G Z = 860), a click or Enter keeps it and Escape undoes it.
//!
//! `sketch-3d-<tool>` are its toolbar's buttons, `sketch-3d-readout` the number beside the arrows
//! (a move's amount; else the X, Y and Z of the point about to be placed, or of the one selected).

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input_focus::InputFocus;
use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use cadrs_core::sketch3d::{Anchor, Join, Make, Sketch3dCurve, Sketch3dFeature, WELD};
use cadrs_core::{FeatureId, FeatureKind};
use cadrs_ui::i18n::tr;
use cadrs_ui::{Selected, ShortcutKey, Theme, ToolButton};

use crate::ActiveDocument;
use crate::applied::{AppliedKind, AppliedSession};
use crate::camera::ViewState;
use crate::parts::PartCache;
use crate::viewport::{HighlightGizmos, HoverGizmos, ViewportArea, ViewportRect, ViewportView};

pub struct Sketch3dModePlugin;

impl Plugin for Sketch3dModePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Mode>()
            .add_systems(
                Update,
                (input, draw, sync_toolbar, place_readout)
                    .chain()
                    .before(crate::viewport::ViewportPointer),
            )
            .add_observer(on_tool_button);
    }
}

/// How near the pointer a point or an arrow is taken (logical px).
const NEAR: f32 = 9.0;
/// Where the turning rings and the scaling squares are, in arrow lengths from the centre.
const RING: f32 = 0.7;
const SQUARE: f32 = 1.25;
/// The arrows' length on screen (logical px).
const ARROW: f32 = 64.0;

/// What a click in the view does.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Selects and drags points.
    #[default]
    Select,
    /// A path: a click is a corner, a drag pulls a smooth anchor's handles.
    Pen,
    Line,
    Arc,
    Spline,
    Curve,
    /// Puts a point into the spline or curve clicked.
    Insert,
}

/// A toolbar button of the 3D sketch.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Tool(Tool),
    Op(OpKind),
    Join(Join),
    Delete,
}

/// A change to the selected points that the pointer or a typed number sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Move,
    Rotate,
    Scale,
}

#[derive(Debug, Clone)]
struct Op {
    kind: OpKind,
    /// X, Y or Z, when kept to one.
    axis: Option<usize>,
    /// The number typed, if any.
    typed: String,
    /// The number typed is where along the axis the selection goes (`=`), not how far.
    absolute: bool,
    /// The sketch and the selection as they were.
    base: Sketch3dFeature,
    points: Vec<[f64; 3]>,
    pivot: Vec3,
    /// Where the pointer was when it began (from the view's centre).
    start: Vec2,
    /// The pointer sets the amount (a move begun on an arrow stops following at its release).
    follows: bool,
    /// The undo step it began at.
    mark: usize,
    /// The amount shown: mm, degrees or a factor.
    value: f64,
}

/// A point dragged in the plane of the screen.
#[derive(Debug, Clone)]
struct Drag {
    base: Sketch3dFeature,
    points: Vec<[f64; 3]>,
    grabbed: Vec3,
    start: Vec2,
    moved: bool,
    mark: usize,
}

/// The 3D sketch being edited in the view.
#[derive(Resource, Debug, Default)]
pub struct Mode {
    pub tool: Tool,
    feature: Option<FeatureId>,
    /// The selected points, by where they are.
    selected: Vec<[f64; 3]>,
    /// Where the next point would go, and whether that is a point of the sketch.
    cursor: Option<([f64; 3], bool)>,
    /// The path the pen is drawing, and whether its last anchor's handles are being pulled.
    draft: Vec<Anchor>,
    pulling: Option<Vec2>,
    drag: Option<Drag>,
    op: Option<Op>,
    /// The box being dragged over points to select them: its corners.
    band: Option<(Vec2, Vec2)>,
}

impl Mode {
    /// Digits typed now are an amount, not a view.
    pub fn typing(&self) -> bool {
        self.op.is_some()
    }
}

fn v(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

fn near(a: &[f64; 3], b: &[f64; 3]) -> bool {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt() <= WELD
}

fn axis(i: usize) -> Vec3 {
    [Vec3::X, Vec3::Y, Vec3::Z][i]
}

/// The sketch the dialog edits.
fn sketch<'a>(
    session: Option<&AppliedSession>,
    doc: Option<&'a ActiveDocument>,
) -> Option<(FeatureId, &'a Sketch3dFeature)> {
    let s = session.filter(|s| s.kind == AppliedKind::Sketch3d)?;
    match &doc?.doc.element(s.element)?.feature(s.feature)?.kind {
        FeatureKind::Sketch3d(x) => Some((s.feature, x)),
        _ => None,
    }
}

/// Where the ray under `at` meets the plane through `through` square to `normal`.
fn on_plane(view: &ViewState, at: Vec2, through: Vec3, normal: Vec3) -> Option<Vec3> {
    let (o, d) = view.ray(at);
    let along = d.dot(normal);
    (along.abs() > 1e-6).then(|| o + d * ((through - o).dot(normal) / along))
}

/// How far along the line through `through` in direction `dir` the ray under `at` comes
/// nearest it.
fn along_axis(view: &ViewState, at: Vec2, through: Vec3, dir: Vec3) -> f32 {
    let (o, d) = view.ray(at);
    let w = through - o;
    let (b, e, f) = (dir.dot(d), dir.dot(w), d.dot(w));
    let den = 1.0 - b * b;
    if den.abs() < 1e-6 {
        0.0
    } else {
        (b * f - e) / den
    }
}

/// The plane points are placed on: Top, Front or Right, whichever the view looks along within
/// 25°, else Top.
fn work_normal(view: &ViewState) -> Vec3 {
    let b = view.back();
    (0..3)
        .map(axis)
        .find(|a| b.dot(*a).abs() > 0.906)
        .unwrap_or(Vec3::Z)
}

/// The point a flat view's drawing is kept to the plane of: the first selected, with a drawing
/// tool up in a view that looks straight along an axis.
fn locked(mode: &Mode, view: &ViewState) -> Option<[f64; 3]> {
    let flat = view.back().dot(work_normal(view)).abs() > 0.9999;
    (flat && !matches!(mode.tool, Tool::Select | Tool::Insert))
        .then(|| mode.selected.first().copied())
        .flatten()
}

/// True if `p` is on the work plane through `lock` (or there is none).
fn on_lock(view: &ViewState, lock: Option<[f64; 3]>, p: &[f64; 3]) -> bool {
    lock.is_none_or(|l| (v(*p) - v(l)).dot(work_normal(view)).abs() < 1e-4)
}

/// The sketch's point under `at`, the nearest within [`NEAR`] (on `lock`'s plane).
fn point_at(
    x: &Sketch3dFeature,
    view: &ViewState,
    at: Vec2,
    lock: Option<[f64; 3]>,
) -> Option<[f64; 3]> {
    x.handles()
        .into_iter()
        .filter(|(_, _, p)| on_lock(view, lock, p))
        .map(|(_, _, p)| (view.project(v(p)).distance(at), p))
        .filter(|(d, _)| *d <= NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}

/// The curve under `at`: which, the point of it the place comes after, and the place (on
/// `lock`'s plane).
fn curve_at(
    x: &Sketch3dFeature,
    view: &ViewState,
    at: Vec2,
    lock: Option<[f64; 3]>,
) -> Option<(usize, usize, [f64; 3])> {
    const PER: usize = 16;
    let mut best: Option<(f32, usize, usize, [f64; 3])> = None;
    for (c, curve) in x.curves.iter().enumerate() {
        let line = curve.polyline(PER);
        // (A path's points are its anchors and their handles: its spans are between anchors.)
        let spans = match curve {
            Sketch3dCurve::Path { anchors, closed } => anchors.len() - usize::from(!*closed),
            _ => curve.points().len().saturating_sub(1),
        }
        .max(1);
        for (k, w) in line.windows(2).enumerate() {
            let (a, b) = (view.project(v(w[0])), view.project(v(w[1])));
            let ab = b - a;
            let t = if ab.length_squared() > 1e-9 {
                ((at - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (a + ab * t).distance(at);
            if d <= NEAR * 0.7 && best.is_none_or(|(bd, ..)| d < bd) {
                let p = std::array::from_fn(|i| w[0][i] + (w[1][i] - w[0][i]) * t as f64);
                if !on_lock(view, lock, &p) {
                    continue;
                }
                let after = (k * spans / (line.len() - 1).max(1)).min(spans - 1);
                best = Some((d, c, after, p));
            }
        }
    }
    best.map(|(_, c, after, p)| (c, after, p))
}

/// A click at `at` on a curve (not on a point) gives the curve a point there to join at: where
/// that point is.
fn land(
    x: &mut Sketch3dFeature,
    view: &ViewState,
    at: Vec2,
    lock: Option<[f64; 3]>,
) -> Option<[f64; 3]> {
    if point_at(x, view, at, lock).is_some() {
        return None;
    }
    let (c, after, p) = curve_at(x, view, at, lock)?;
    x.land_on(c, after, p)
}

/// How a click is placed: not rounded to the grid (Shift), kept to the plane through a point
/// ([`locked`]), on the face under the pointer (Ctrl).
#[derive(Clone, Copy)]
struct Snap {
    exact: bool,
    lock: Option<[f64; 3]>,
    on_face: bool,
}

/// Where a click at `at` puts a point: on a point of the sketch, else on the work plane through
/// `through`, to a round number of mm at this zoom.
fn place(
    x: &Sketch3dFeature,
    view: &ViewState,
    at: Vec2,
    through: Option<[f64; 3]>,
    parts: &PartCache,
    how: Snap,
) -> Option<([f64; 3], bool)> {
    let Snap {
        exact,
        lock,
        on_face,
    } = how;
    let through = lock.or(through);
    if let Some(p) = point_at(x, view, at, lock) {
        return Some((p, true));
    }
    // With Ctrl held: on the face of a part under the pointer, where the eye sees it.
    if on_face && let Some((.., t)) = crate::parts::pick_opaque_face(parts, view, at, None) {
        let (o, d) = view.ray(at);
        let p = o + d * t;
        return Some(([p.x as f64, p.y as f64, p.z as f64], false));
    }
    // On a path or a line the point joins it there ([`land`] makes the join on the click).
    if let Some((c, _, p)) = curve_at(x, view, at, lock)
        && matches!(
            x.curves[c],
            Sketch3dCurve::Path { .. } | Sketch3dCurve::Line { .. }
        )
    {
        return Some((p, true));
    }
    // On a vertex of a part, or else on an edge of one: exactly there, wherever the work plane is.
    if let Some(p) = crate::parts::pick_vertex_point(parts, view, at)
        .or_else(|| crate::parts::pick_edge_point(parts, view, at))
        && on_lock(view, lock, &[p.x as f64, p.y as f64, p.z as f64])
    {
        return Some(([p.x as f64, p.y as f64, p.z as f64], false));
    }
    let n = work_normal(view);
    let hit = on_plane(view, at, through.map_or(Vec3::ZERO, v), n)?;
    // The smallest of 1, 2 and 5 mm times a power of ten that four pixels fit in: a pointer a
    // pixel off still lands on the round number.
    let least = (view.scale as f64 * 4.0).max(1e-9);
    let decade = 10f64.powf(least.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|m| m * decade)
        .find(|s| *s >= least)
        .unwrap_or(decade * 10.0);
    let mut p = [hit.x as f64, hit.y as f64, hit.z as f64];
    for (i, c) in p.iter_mut().enumerate() {
        if n[i].abs() > 0.5 {
            // (Kept on the plane exactly.)
            *c = through.map_or(0.0, |t| t[i]);
        } else if !exact {
            *c = (*c / step).round() * step;
        }
    }
    Some((p, false))
}

/// `base` with its points at `points` moved by `f`.
fn moved(
    base: &Sketch3dFeature,
    points: &[[f64; 3]],
    f: impl Fn(Vec3) -> Vec3,
) -> (Sketch3dFeature, Vec<[f64; 3]>) {
    let mut out = base.clone();
    let to = |p: &[f64; 3]| {
        let q = f(v(*p));
        // (Along an axis the other two coordinates stay to the last bit.)
        std::array::from_fn(|i| {
            let d = q[i] - p[i] as f32;
            if d == 0.0 { p[i] } else { p[i] + d as f64 }
        })
    };
    for (c, i, p) in base.handles() {
        if points.iter().any(|s| near(s, &p)) {
            out.curves[c].set_point(i, to(&p));
        }
    }
    (out, points.iter().map(to).collect())
}

fn centre(points: &[[f64; 3]]) -> Vec3 {
    points.iter().map(|p| v(*p)).sum::<Vec3>() / points.len().max(1) as f32
}

/// The sketch replaced (one undo step).
fn set_sketch(commands: &mut Commands, x: Sketch3dFeature, label: &'static str) {
    commands.queue(move |world: &mut World| {
        crate::applied::change_kind(world, label, |k| {
            if let FeatureKind::Sketch3d(old) = k {
                *old = x;
            }
        });
    });
}

/// The steps since `mark` become one, called `label`.
fn squash(commands: &mut Commands, mark: usize, label: &'static str) {
    commands.queue(move |world: &mut World| {
        let Some(element) = world.get_resource::<AppliedSession>().map(|s| s.element) else {
            return;
        };
        if let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() {
            doc.squash_element_since(mark, element, label.to_string());
        }
    });
}

impl Op {
    /// The amount typed, if it reads as a number.
    fn typed(&self) -> Option<f64> {
        self.typed.parse::<f64>().ok()
    }

    /// The sketch and selection with the change applied for the pointer at `at`.
    fn apply(&mut self, view: &ViewState, at: Vec2) -> (Sketch3dFeature, Vec<[f64; 3]>) {
        let pivot = self.pivot;
        let on_screen = view.project(pivot);
        match self.kind {
            OpKind::Move => {
                let delta = match (self.typed(), self.axis) {
                    (Some(d), Some(a)) if self.absolute => axis(a) * (d as f32 - pivot[a]),
                    (Some(d), a) => axis(a.unwrap_or(0)) * d as f32,
                    (None, Some(a)) if self.follows => {
                        let dir = axis(a);
                        dir * (along_axis(view, at, pivot, dir)
                            - along_axis(view, self.start, pivot, dir))
                    }
                    (None, None) if self.follows => {
                        let n = view.back();
                        match (
                            on_plane(view, at, pivot, n),
                            on_plane(view, self.start, pivot, n),
                        ) {
                            (Some(a), Some(b)) => a - b,
                            _ => Vec3::ZERO,
                        }
                    }
                    (None, Some(a)) => axis(a) * self.value as f32,
                    (None, None) => Vec3::ZERO,
                };
                self.value = match self.axis {
                    Some(a) => delta[a] as f64,
                    None => delta.length() as f64,
                };
                moved(&self.base, &self.points, |p| p + delta)
            }
            OpKind::Rotate => {
                let about = self.axis.map_or(view.back(), axis);
                let angle = |p: Vec2| (-(p.y - on_screen.y)).atan2(p.x - on_screen.x);
                let turn = match self.typed() {
                    Some(d) => (d as f32).to_radians(),
                    None if !self.follows => (self.value as f32).to_radians(),
                    None => {
                        // (Seen from behind, an axis turns the other way.)
                        (angle(at) - angle(self.start)) * about.dot(view.back()).signum()
                    }
                };
                self.value = turn.to_degrees() as f64;
                let q = Quat::from_axis_angle(about, turn);
                moved(&self.base, &self.points, |p| pivot + q * (p - pivot))
            }
            OpKind::Scale => {
                let factor = match self.typed() {
                    Some(f) => f as f32,
                    None if !self.follows => self.value as f32,
                    None => {
                        let from = (self.start - on_screen).length().max(1.0);
                        (at - on_screen).length() / from
                    }
                };
                self.value = factor as f64;
                let axis = self.axis;
                moved(&self.base, &self.points, |p| {
                    let mut d = p - pivot;
                    match axis {
                        Some(a) => d[a] *= factor,
                        None => d *= factor,
                    }
                    pivot + d
                })
            }
        }
    }

    fn label(&self) -> &'static str {
        match self.kind {
            OpKind::Move => "Move points",
            OpKind::Rotate => "Rotate points",
            OpKind::Scale => "Scale points",
        }
    }

    /// What the readout shows: "X 12.5 mm".
    fn readout(&self) -> String {
        let number = if self.typed.is_empty() {
            let s = format!("{:.2}", self.value);
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            self.typed.clone()
        };
        let axis = self.axis.map_or("", |a| ["X ", "Y ", "Z "][a]);
        match self.kind {
            OpKind::Move if self.absolute => format!("{axis}= {number} mm"),
            OpKind::Move => format!("{axis}{number} mm"),
            OpKind::Rotate => format!("{axis}{number}°"),
            OpKind::Scale => format!("{axis}× {number}"),
        }
    }
}

/// Begins a move, turn or scale of the selection (G, R, S or its button).
fn begin_op(
    mode: &mut Mode,
    kind: OpKind,
    x: &Sketch3dFeature,
    at: Vec2,
    mark: usize,
    axis: Option<usize>,
) {
    if mode.selected.is_empty() || mode.op.is_some() {
        return;
    }
    mode.op = Some(Op {
        kind,
        axis,
        typed: String::new(),
        absolute: false,
        base: x.clone(),
        points: mode.selected.clone(),
        pivot: centre(&mode.selected),
        start: at,
        follows: true,
        mark,
        value: 0.0,
    });
}

/// The quarter ring that turns the selection about axis `i`: its points, between the other
/// two arrows.
fn ring(c: Vec3, i: usize, len: f32) -> [Vec3; 9] {
    let (u, w) = (axis((i + 1) % 3), axis((i + 2) % 3));
    std::array::from_fn(|k| {
        let a = k as f32 / 8.0 * std::f32::consts::FRAC_PI_2;
        c + (u * a.cos() + w * a.sin()) * len * RING
    })
}

/// The handle of the selection under `at`: an arrow (move along its axis), with several points
/// selected also a quarter ring (turn about its axis) or the square past an arrow's tip (scale
/// along its axis).
fn handle_at(mode: &Mode, view: &ViewState, at: Vec2) -> Option<(OpKind, usize)> {
    if mode.selected.is_empty() {
        return None;
    }
    let c = centre(&mode.selected);
    let from = view.project(c);
    let len = ARROW * view.scale / view.magnification(c);
    let to_segment = |a: Vec2, b: Vec2, least: f32| {
        let ab = b - a;
        let t = if ab.length_squared() > 1.0 {
            ((at - a).dot(ab) / ab.length_squared()).clamp(least, 1.0)
        } else {
            1.0
        };
        (a + ab * t).distance(at)
    };
    let mut found: Vec<(f32, OpKind, usize)> = Vec::new();
    for i in 0..3 {
        let tip = view.project(c + axis(i) * len);
        found.push((to_segment(from, tip, 0.25), OpKind::Move, i));
        if mode.selected.len() >= 2 {
            let square = view.project(c + axis(i) * len * SQUARE);
            // (A little nearer than it is, so the square wins over its arrow's tip.)
            found.push((square.distance(at) - 3.0, OpKind::Scale, i));
            let d = ring(c, i, len)
                .windows(2)
                .map(|w| to_segment(view.project(w[0]), view.project(w[1]), 0.0))
                .fold(f32::MAX, f32::min);
            found.push((d, OpKind::Rotate, i));
        }
    }
    found
        .into_iter()
        .filter(|(d, ..)| *d <= NEAR)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, kind, i)| (kind, i))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn input(
    mut pointer: MessageReader<PointerInput>,
    mut keys: MessageReader<KeyboardInput>,
    held: Res<ButtonInput<KeyCode>>,
    hover: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    view: Res<ViewportView>,
    rect: Res<ViewportRect>,
    session: Option<Res<AppliedSession>>,
    doc: Option<Res<ActiveDocument>>,
    mut mode: ResMut<Mode>,
    cache: Res<PartCache>,
    mut grab: ResMut<crate::assembly::ViewportGrab>,
    (focus, q_fields, q_dialogs): (
        Res<InputFocus>,
        Query<(), With<cadrs_ui::KeyboardField>>,
        Query<(), With<cadrs_ui::DialogRoot>>,
    ),
    mut last_at: Local<Vec2>,
    mut commands: Commands,
) {
    let Some((id, x)) = sketch(session.as_deref(), doc.as_deref()) else {
        pointer.clear();
        keys.clear();
        if mode.feature.is_some() {
            *mode = Mode::default();
        }
        return;
    };
    if mode.feature != Some(id) {
        *mode = Mode {
            feature: Some(id),
            ..default()
        };
    }
    // (Its fields are borrowed apart below.)
    let mode: &mut Mode = &mut mode;
    let mark = doc.as_deref().map_or(0, |d| d.history.undo_len());
    let view = &view.view;
    let over = crate::viewport::pointer_over_viewport(&hover, &q_area);
    let shift = held.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let ctrl = held.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    // The sketch as this frame's changes leave it.
    let mut x = x.clone();
    let before = x.clone();
    let mut label = "Edit 3D sketch";

    let typing = focus.get().is_some_and(|e| q_fields.contains(e)) || !q_dialogs.is_empty();
    for k in keys.read() {
        if k.state != ButtonState::Pressed || typing {
            continue;
        }
        let code = k.shortcut_code();
        if let Some(op) = mode.op.as_mut() {
            let digit = match code {
                KeyCode::Digit0 | KeyCode::Numpad0 => Some('0'),
                KeyCode::Digit1 | KeyCode::Numpad1 => Some('1'),
                KeyCode::Digit2 | KeyCode::Numpad2 => Some('2'),
                KeyCode::Digit3 | KeyCode::Numpad3 => Some('3'),
                KeyCode::Digit4 | KeyCode::Numpad4 => Some('4'),
                KeyCode::Digit5 | KeyCode::Numpad5 => Some('5'),
                KeyCode::Digit6 | KeyCode::Numpad6 => Some('6'),
                KeyCode::Digit7 | KeyCode::Numpad7 => Some('7'),
                KeyCode::Digit8 | KeyCode::Numpad8 => Some('8'),
                KeyCode::Digit9 | KeyCode::Numpad9 => Some('9'),
                KeyCode::Period | KeyCode::NumpadDecimal | KeyCode::Comma => Some('.'),
                KeyCode::Minus | KeyCode::NumpadSubtract => Some('-'),
                _ => None,
            };
            match code {
                _ if digit.is_some() => {
                    let c = digit.unwrap_or('0');
                    if c == '-' {
                        // (The sign is toggled wherever the caret would be.)
                        if op.typed.starts_with('-') {
                            op.typed.remove(0);
                        } else {
                            op.typed.insert(0, '-');
                        }
                    } else if c != '.' || !op.typed.contains('.') {
                        op.typed.push(c);
                    }
                }
                KeyCode::Backspace => {
                    op.typed.pop();
                }
                KeyCode::Equal | KeyCode::NumpadEqual
                    if op.kind == OpKind::Move && op.axis.is_some() =>
                {
                    op.absolute = !op.absolute;
                    op.typed.clear();
                }
                KeyCode::KeyX | KeyCode::KeyY | KeyCode::KeyZ => {
                    let a = match code {
                        KeyCode::KeyX => 0,
                        KeyCode::KeyY => 1,
                        _ => 2,
                    };
                    op.axis = (op.axis != Some(a)).then_some(a);
                }
                KeyCode::Enter | KeyCode::NumpadEnter => {
                    let (to, sel) = op.apply(view, *last_at);
                    let (m, l) = (op.mark, op.label());
                    x = to;
                    mode.selected = sel;
                    mode.op = None;
                    if x != before {
                        set_sketch(&mut commands, x.clone(), l);
                    }
                    squash(&mut commands, m, l);
                    return;
                }
                KeyCode::Escape => {
                    let (m, l) = (op.mark, op.label());
                    x = op.base.clone();
                    mode.selected = op.points.clone();
                    mode.op = None;
                    if x != before {
                        set_sketch(&mut commands, x.clone(), l);
                    }
                    squash(&mut commands, m, l);
                    return;
                }
                _ => {}
            }
            continue;
        }
        match code {
            KeyCode::KeyG => begin_op(mode, OpKind::Move, &x, *last_at, mark, None),
            KeyCode::KeyR => begin_op(mode, OpKind::Rotate, &x, *last_at, mark, None),
            KeyCode::KeyS if !shift => begin_op(mode, OpKind::Scale, &x, *last_at, mark, None),
            KeyCode::Delete | KeyCode::Backspace | KeyCode::KeyX => {
                delete_selected(&mut x, mode);
                label = "Delete points";
            }
            KeyCode::Enter | KeyCode::NumpadEnter => {
                finish_path(&mut x, mode, false);
                finish_curve(&mut x, mode.tool);
                label = "Add curve";
            }
            KeyCode::Escape => {
                if !mode.draft.is_empty() {
                    mode.draft.clear();
                } else if !x.pending.is_empty() {
                    x.pending.clear();
                } else if mode.tool != Tool::Select {
                    mode.tool = Tool::Select;
                } else {
                    mode.selected.clear();
                }
            }
            _ => {}
        }
    }

    for ev in pointer.read() {
        if ev.pointer_id != PointerId::Mouse {
            continue;
        }
        let at = rect.offset(ev.location.position);
        *last_at = at;
        match ev.action {
            PointerAction::Press(PointerButton::Primary) if over => {
                // (The view's own click would select what is behind.)
                grab.0 = true;
                if let Some(mut op) = mode.op.take() {
                    // A click keeps a move begun with a key; one elsewhere keeps what was typed
                    // after an arrow.
                    let (to, sel) = op.apply(view, at);
                    x = to;
                    mode.selected = sel;
                    label = op.label();
                    squash(&mut commands, op.mark, op.label());
                    if op.follows {
                        continue;
                    }
                }
                match mode.tool {
                    Tool::Select => {
                        // A point that is not selected, under the pointer, is picked before an
                        // arrow that reaches across it.
                        let other = point_at(&x, view, at, None)
                            .is_some_and(|p| !mode.selected.iter().any(|s| near(s, &p)));
                        if let Some((kind, a)) = handle_at(mode, view, at).filter(|_| !other) {
                            begin_op(mode, kind, &x, at, mark, Some(a));
                        } else if let Some(p) = point_at(&x, view, at, None) {
                            let had = mode.selected.iter().position(|s| near(s, &p));
                            match (had, shift) {
                                (Some(i), true) => {
                                    mode.selected.remove(i);
                                }
                                (None, true) => mode.selected.push(p),
                                (None, false) => mode.selected = vec![p],
                                (Some(_), false) => {}
                            }
                            if mode.selected.iter().any(|s| near(s, &p)) {
                                mode.drag = Some(Drag {
                                    base: x.clone(),
                                    points: mode.selected.clone(),
                                    grabbed: v(p),
                                    start: at,
                                    moved: false,
                                    mark,
                                });
                            }
                        } else if let Some((c, ..)) = curve_at(&x, view, at, None) {
                            if !shift {
                                mode.selected.clear();
                            }
                            for p in x.curves[c].points() {
                                if !mode.selected.iter().any(|s| near(s, &p)) {
                                    mode.selected.push(p);
                                }
                            }
                        } else {
                            // Empty space: a box dragged from here selects the points in it.
                            if !shift {
                                mode.selected.clear();
                            }
                            mode.band = Some((at, at));
                        }
                    }
                    Tool::Pen => {
                        let lock = locked(mode, view);
                        let snap = Snap {
                            exact: shift,
                            lock,
                            on_face: ctrl,
                        };
                        let landed = (!ctrl).then(|| land(&mut x, view, at, lock)).flatten();
                        let through = mode.draft.last().map(|a| a.at);
                        if let Some(p) = landed
                            .or_else(|| place(&x, view, at, through, &cache, snap).map(|(p, _)| p))
                        {
                            let first = mode.draft.first().map(|a| a.at);
                            if through.is_some_and(|l| near(&l, &p)) {
                                finish_path(&mut x, mode, false);
                            } else if mode.draft.len() >= 2 && first.is_some_and(|f| near(&f, &p)) {
                                finish_path(&mut x, mode, true);
                            } else {
                                mode.draft.push(Anchor::corner(p));
                                mode.pulling = Some(at);
                            }
                            label = "Add curve";
                        }
                    }
                    Tool::Insert => {
                        if let Some((c, after, p)) = curve_at(&x, view, at, None)
                            && x.insert_point(c, after, p)
                        {
                            mode.selected = vec![p];
                            label = "Insert point";
                        }
                    }
                    tool => {
                        let lock = locked(mode, view);
                        let snap = Snap {
                            exact: shift,
                            lock,
                            on_face: ctrl,
                        };
                        let landed = (!ctrl).then(|| land(&mut x, view, at, lock)).flatten();
                        let through = x.pending.last().copied();
                        if let Some((p, joined)) = landed
                            .map(|p| (p, true))
                            .or_else(|| place(&x, view, at, through, &cache, snap))
                        {
                            if through.is_some_and(|l| near(&l, &p)) {
                                finish_curve(&mut x, tool);
                            } else {
                                x.pending.push(p);
                                step_curve(&mut x, tool, joined);
                            }
                            label = "Add point";
                        }
                    }
                }
            }
            PointerAction::Move { .. } => {
                if let Some(band) = mode.band.as_mut() {
                    band.1 = at;
                }
                if let (Some(from), Some(a)) = (mode.pulling, mode.draft.last_mut())
                    && from.distance(at) >= 4.0
                    && let Some(hit) = on_plane(view, at, v(a.at), work_normal(view))
                {
                    // The handle follows the pointer; its twin mirrors it.
                    let after: [f64; 3] = std::array::from_fn(|i| (hit[i] - a.at[i] as f32) as f64);
                    a.after = after;
                    a.before = after.map(|c| -c);
                    a.smooth = true;
                }
                if let Some(drag) = mode.drag.as_mut() {
                    if !drag.moved && drag.start.distance(at) < 4.0 {
                        continue;
                    }
                    drag.moved = true;
                    let n = view.back();
                    // Onto another point of the sketch the dragged one joins it.
                    let target = x
                        .handles()
                        .into_iter()
                        .filter(|(_, _, p)| !drag.points.iter().any(|s| near(s, p)))
                        .filter(|(_, _, p)| !mode.selected.iter().any(|s| near(s, p)))
                        .map(|(_, _, p)| (view.project(v(p)).distance(at), p))
                        .filter(|(d, _)| *d <= NEAR)
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, p)| v(p));
                    let to = target.or_else(|| on_plane(view, at, drag.grabbed, n));
                    if let Some(to) = to {
                        let delta = to - drag.grabbed;
                        let (next, sel) = moved(&drag.base, &drag.points, |p| p + delta);
                        x = next;
                        mode.selected = sel;
                        label = "Move points";
                    }
                }
            }
            PointerAction::Release(PointerButton::Primary) => {
                if let Some((a, b)) = mode.band.take()
                    && a.distance(b) >= 4.0
                {
                    let (lo, hi) = (a.min(b), a.max(b));
                    for (_, _, p) in x.handles() {
                        let s = view.project(v(p));
                        let inside = s.cmpge(lo).all() && s.cmple(hi).all();
                        if inside && !mode.selected.iter().any(|q| near(q, &p)) {
                            mode.selected.push(p);
                        }
                    }
                }
                if let Some(drag) = mode.drag.take()
                    && drag.moved
                {
                    squash(&mut commands, drag.mark, "Move points");
                }
                if let Some(op) = mode.op.as_mut()
                    && op.follows
                {
                    // An arrow let go: the move stays for a distance to be typed.
                    let (to, sel) = op.apply(view, at);
                    op.follows = false;
                    x = to;
                    mode.selected = sel;
                    label = "Move points";
                }
                mode.pulling = None;
            }
            _ => {}
        }
    }

    // What follows the pointer between events: the move under way, the next point.
    if let Some(op) = mode.op.as_mut() {
        let (to, sel) = op.apply(view, *last_at);
        x = to;
        mode.selected = sel;
        label = op.label();
    }
    mode.cursor = (over
        && mode.op.is_none()
        && mode.drag.is_none()
        && !matches!(mode.tool, Tool::Select | Tool::Insert))
    .then(|| {
        let through = match mode.tool {
            Tool::Pen => mode.draft.last().map(|a| a.at),
            _ => x.pending.last().copied(),
        };
        place(
            &x,
            view,
            *last_at,
            through,
            &cache,
            Snap {
                exact: shift,
                lock: locked(mode, view),
                on_face: ctrl,
            },
        )
    })
    .flatten();
    if x != before {
        set_sketch(&mut commands, x, label);
    }
}

/// A number of the sketch being edited, for a scenario's `ExpectValue("sketch3d <what>", …)`.
pub fn value(world: &World, what: &str) -> Result<f64, String> {
    let (session, doc) = (
        world.get_resource::<AppliedSession>(),
        world.get_resource::<ActiveDocument>(),
    );
    let (_, x) = sketch(session, doc).ok_or("no 3D sketch is being edited")?;
    let last = x.curves.last().and_then(|c| c.points().last().copied());
    let coordinate = |i: usize| {
        last.map(|p| p[i])
            .ok_or("the 3D sketch has no curve".into())
    };
    match what {
        "curves" => Ok(x.curves.len() as f64),
        "pending" => Ok(x.pending.len() as f64),
        "selected" => Ok(world.resource::<Mode>().selected.len() as f64),
        "x" => coordinate(0),
        "y" => coordinate(1),
        "z" => coordinate(2),
        _ => Err(format!("no 3D sketch value {what:?}")),
    }
}

/// A point was added to the curve being drawn: a line or an arc is made once it has its points.
fn step_curve(x: &mut Sketch3dFeature, tool: Tool, joined: bool) {
    match tool {
        Tool::Line if x.pending.len() == 2 => {
            let end = x.pending[1];
            if x.make(Make::Lines).is_ok() && !joined {
                // The next line starts where this one ends, until it ends on the sketch.
                x.pending.push(end);
            }
        }
        // (Clicked start, end, then a point between: the arc's middle.)
        Tool::Arc if x.pending.len() == 3 => {
            x.pending.swap(1, 2);
            if x.make(Make::Arc).is_err() {
                x.pending.clear();
            }
        }
        _ => {}
    }
}

/// The pen's path becomes a curve of the sketch (two anchors or more).
fn finish_path(x: &mut Sketch3dFeature, mode: &mut Mode, closed: bool) {
    let anchors = std::mem::take(&mut mode.draft);
    mode.pulling = None;
    if anchors.len() >= 2 {
        x.curves.push(Sketch3dCurve::Path { anchors, closed });
    }
}

/// Ends the curve being drawn: a spline or curve through its points, a chain of lines stopped.
fn finish_curve(x: &mut Sketch3dFeature, tool: Tool) {
    let how = match tool {
        Tool::Spline => Make::Spline,
        Tool::Curve => Make::Control,
        _ => {
            x.pending.clear();
            return;
        }
    };
    if x.make(how).is_err() {
        x.pending.clear();
    }
}

fn delete_selected(x: &mut Sketch3dFeature, mode: &mut Mode) {
    for s in std::mem::take(&mut mode.selected) {
        // (From the last curve back: a curve that goes renumbers those after it.)
        for (c, i, p) in x.handles().into_iter().rev() {
            if near(&p, &s) && c < x.curves.len() {
                x.remove_point(c, i);
            }
        }
    }
}

/// The sketch's points, the curve being drawn and the selection's arrows.
fn draw(
    session: Option<Res<AppliedSession>>,
    doc: Option<Res<ActiveDocument>>,
    mode: Res<Mode>,
    view: Res<ViewportView>,
    theme: Res<Theme>,
    mut top: Gizmos<HighlightGizmos>,
    mut thin: Gizmos<HoverGizmos>,
) {
    let Some((_, x)) = sketch(session.as_deref(), doc.as_deref()) else {
        return;
    };
    let view = &view.view;
    let (right, up) = (view.right(), view.up());
    let px = |p: Vec3| view.scale / view.magnification(p);
    let ink = cadrs_ui::by_scheme(
        Color::srgb_u8(0x20, 0x20, 0x20),
        Color::srgb_u8(0xe4, 0xe6, 0xea),
    );
    let faint = ink.with_alpha(0.35);
    for curve in &x.curves {
        let line: Vec<Vec3> = curve.polyline(24).into_iter().map(v).collect();
        thin.linestrip(line, ink);
        // A curve's control points are off it: their polygon shows which pull where.
        if matches!(
            curve,
            Sketch3dCurve::Control { .. } | Sketch3dCurve::Bspline(_)
        ) {
            thin.linestrip(curve.points().into_iter().map(v), faint);
        }
    }
    let square = |g: &mut Gizmos<HighlightGizmos>, p: Vec3, half: f32, color: Color| {
        let (r, u) = (right * half * px(p), up * half * px(p));
        g.linestrip(
            [p - r - u, p + r - u, p + r + u, p - r + u, p - r - u],
            color,
        );
    };
    for (c, i, p) in x.handles() {
        let on = mode.selected.iter().any(|s| near(s, &p));
        let color = if on { theme.selection_3d } else { ink };
        if x.curves[c].is_handle(i) {
            // A handle hangs off its anchor by a thin line.
            if let Some(anchor) = x.curves[c].points().get(i - i % 3) {
                thin.line(v(*anchor), v(p), theme.primary.with_alpha(0.7));
            }
            square(&mut top, v(p), 2.0, if on { color } else { theme.primary });
        } else {
            square(&mut top, v(p), if on { 4.0 } else { 3.0 }, color);
        }
    }
    if let Some((a, b)) = mode.band {
        let corners = [a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y), a];
        thin.linestrip(corners.map(|c| view.unproject(c)), theme.primary);
    }
    // The pen's path so far, to the pointer.
    if !mode.draft.is_empty() {
        let mut anchors = mode.draft.clone();
        if let (Some((p, _)), None) = (mode.cursor, mode.pulling) {
            anchors.push(Anchor::corner(p));
        }
        for a in &mode.draft {
            square(&mut top, v(a.at), 3.0, theme.highlight);
            for h in [a.before, a.after] {
                if h != [0.0; 3] {
                    let end = v(std::array::from_fn(|i| a.at[i] + h[i]));
                    thin.line(v(a.at), end, theme.primary.with_alpha(0.7));
                    square(&mut top, end, 2.0, theme.primary);
                }
            }
        }
        let preview = Sketch3dCurve::Path {
            anchors,
            closed: false,
        };
        if preview.problem().is_none() {
            top.linestrip(preview.polyline(24).into_iter().map(v), theme.highlight);
        }
    }
    // The curve being drawn, to the pointer.
    let mut draft = x.pending.clone();
    if let Some((p, joined)) = mode.cursor {
        draft.push(p);
        square(
            &mut top,
            v(p),
            if joined { 5.0 } else { 2.5 },
            theme.highlight,
        );
    }
    if draft.len() >= 2 {
        let preview = match mode.tool {
            Tool::Spline => Sketch3dCurve::Spline { points: draft },
            Tool::Curve => Sketch3dCurve::Control {
                points: draft,
                degree: 3,
            },
            Tool::Arc if draft.len() == 3 => Sketch3dCurve::Arc {
                start: draft[0],
                mid: draft[2],
                end: draft[1],
            },
            _ => Sketch3dCurve::Spline {
                points: draft[..2].to_vec(),
            },
        };
        if preview.problem().is_none() {
            top.linestrip(preview.polyline(24).into_iter().map(v), theme.highlight);
        }
    }
    for p in &x.pending {
        square(&mut top, v(*p), 3.0, theme.highlight);
    }
    if mode.selected.is_empty() {
        return;
    }
    let c = mode.op.as_ref().map_or_else(
        || centre(&mode.selected),
        |op| {
            // (The arrows ride with the points.)
            let _ = op;
            centre(&mode.selected)
        },
    );
    let len = ARROW * px(c);
    let colors = [
        Color::srgb_u8(0xe5, 0x48, 0x4d),
        Color::srgb_u8(0x30, 0xa4, 0x6c),
        Color::srgb_u8(0x3e, 0x7b, 0xfa),
    ];
    for (i, color) in colors.into_iter().enumerate() {
        let active = mode.op.as_ref().and_then(|op| op.axis);
        if active.is_some_and(|a| a != i) {
            continue;
        }
        let (dir, tip) = (axis(i), c + axis(i) * len);
        let kind = mode.op.as_ref().map(|op| op.kind);
        if mode.selected.len() >= 2 || mode.op.is_some() {
            // Several points can be turned and scaled: a quarter ring and a square for each axis.
            if kind.is_none_or(|k| k == OpKind::Rotate) {
                thin.linestrip(ring(c, i, len), color);
            }
            if kind.is_none_or(|k| k == OpKind::Scale) {
                square(&mut top, c + dir * len * SQUARE, 3.0, color);
            }
        }
        if kind.is_some_and(|k| k != OpKind::Move) {
            continue;
        }
        top.line(c + dir * len * 0.2, tip, color);
        // The head, flat to the screen.
        let side = dir.cross(view.back()).normalize_or_zero() * len * 0.07;
        top.linestrip(
            [
                tip - dir * len * 0.18 + side,
                tip,
                tip - dir * len * 0.18 - side,
            ],
            color,
        );
        if active == Some(i) {
            // The axis the move is kept to, through the whole view.
            thin.line(
                c - dir * len * 40.0,
                c + dir * len * 40.0,
                color.with_alpha(0.5),
            );
        }
    }
}

/// The amount of the move under way, beside the selection.
#[derive(Component)]
pub struct Readout;

/// The readout's node, a child of the viewport's overlay.
pub fn readout(theme: &Theme) -> impl Bundle {
    (
        Name::new("sketch-3d-readout"),
        Readout,
        Node {
            position_type: PositionType::Absolute,
            padding: UiRect::axes(Val::Px(6.0), Val::Px(2.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(theme.radius_sm)),
            display: Display::None,
            ..default()
        },
        BackgroundColor(theme.popover),
        BorderColor::all(theme.primary),
        Pickable::IGNORE,
        children![(
            theme.text(
                "",
                theme.font_sm,
                bevy::text::FontWeight::MEDIUM,
                theme.foreground
            ),
            Pickable::IGNORE,
        )],
    )
}

fn place_readout(
    mode: Res<Mode>,
    view: Res<ViewportView>,
    rect: Res<ViewportRect>,
    mut q: Query<(&mut Node, &Children), With<Readout>>,
    mut texts: Query<&mut Text>,
) {
    let Ok((mut node, children)) = q.single_mut() else {
        return;
    };
    // A move's amount beside the selection; else where the next point will land, or where the
    // one selected point is.
    let coordinates = |p: &[f64; 3]| {
        let n = |v: f64| {
            let s = format!("{v:.2}");
            let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
            if s == "-0" { "0".to_string() } else { s }
        };
        format!("X {}  Y {}  Z {}", n(p[0]), n(p[1]), n(p[2]))
    };
    let shown = match (mode.op.as_ref(), mode.cursor, &mode.selected[..]) {
        (Some(op), ..) => Some((centre(&mode.selected), op.readout())),
        (None, Some((p, _)), _) => Some((v(p), coordinates(&p))),
        (None, None, [p]) if mode.drag.is_none() => Some((v(*p), coordinates(p))),
        _ => None,
    };
    let Some((beside, want)) = shown else {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    };
    let at = rect.to_screen(view.view.project(beside)) - rect.0.min;
    let (left, top) = (Val::Px(at.x + 14.0), Val::Px(at.y + 14.0));
    if node.display != Display::Flex || node.left != left || node.top != top {
        node.display = Display::Flex;
        node.left = left;
        node.top = top;
    }
    for child in children.iter() {
        if let Ok(mut text) = texts.get_mut(child)
            && text.0 != want
        {
            text.0 = want.clone();
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The toolbar

/// The 3D sketch's tools, in its tabs: Curves, Edit.
pub fn toolbar(tb: &mut ChildSpawnerCommands, t: &Theme) {
    type Spec = (
        &'static str,
        &'static str,
        &'static str,
        Button,
        &'static str,
    );
    let curves: [Spec; 5] = [
        (
            "sketch-3d-pen",
            "pen-path",
            "sketch3d-pen",
            Button::Tool(Tool::Pen),
            "",
        ),
        (
            "sketch-3d-line",
            "line-3d",
            "sketch3d-line",
            Button::Tool(Tool::Line),
            "",
        ),
        (
            "sketch-3d-arc",
            "arc-3d",
            "sketch3d-arc",
            Button::Tool(Tool::Arc),
            "",
        ),
        (
            "sketch-3d-spline",
            "spline-3d",
            "sketch3d-spline",
            Button::Tool(Tool::Spline),
            "",
        ),
        (
            "sketch-3d-curve",
            "control-curve",
            "sketch3d-curve",
            Button::Tool(Tool::Curve),
            "",
        ),
    ];
    let edit: [Spec; 7] = [
        (
            "sketch-3d-smooth",
            "smooth-join",
            "sketch3d-smooth",
            Button::Join(Join::Smooth),
            "",
        ),
        (
            "sketch-3d-corner",
            "corner-join",
            "sketch3d-corner",
            Button::Join(Join::Corner),
            "",
        ),
        (
            "sketch-3d-move",
            "move-points",
            "sketch3d-move",
            Button::Op(OpKind::Move),
            "G",
        ),
        (
            "sketch-3d-rotate",
            "rotate-points",
            "sketch3d-rotate",
            Button::Op(OpKind::Rotate),
            "R",
        ),
        (
            "sketch-3d-scale",
            "scale-points",
            "sketch3d-scale",
            Button::Op(OpKind::Scale),
            "S",
        ),
        (
            "sketch-3d-insert-point",
            "insert-point",
            "sketch3d-insert-point",
            Button::Tool(Tool::Insert),
            "",
        ),
        (
            "sketch-3d-delete",
            "delete-points",
            "sketch3d-delete",
            Button::Delete,
            "Del",
        ),
    ];
    let groups: [(&str, &[Spec]); 2] = [("draw", &curves), ("modify", &edit)];
    for (section, (group, tools)) in groups.into_iter().enumerate() {
        tb.spawn(cadrs_ui::toolbar_section(section, t));
        crate::document::tool_group(tb, t, group, 7);
        for (name, icon, key, button, shortcut) in tools.iter() {
            let label = tr(key);
            let mut b = ToolButton::new(*name, *icon)
                .caption(label.clone())
                .tooltip(label);
            if !shortcut.is_empty() {
                b = b.shortcut(*shortcut);
            }
            tb.spawn((b.build(t), *button));
        }
    }
}

fn on_tool_button(
    ev: On<Activate>,
    buttons: Query<&Button>,
    session: Option<Res<AppliedSession>>,
    doc: Option<Res<ActiveDocument>>,
    view: Res<ViewportView>,
    mut mode: ResMut<Mode>,
    mut commands: Commands,
) {
    let Ok(button) = buttons.get(ev.entity) else {
        return;
    };
    let Some((_, x)) = sketch(session.as_deref(), doc.as_deref()) else {
        return;
    };
    match *button {
        Button::Tool(tool) => {
            // (A tool's button pressed again puts it down.)
            mode.tool = if mode.tool == tool {
                Tool::Select
            } else {
                tool
            };
            mode.draft.clear();
            if !x.pending.is_empty() {
                let mut x = x.clone();
                x.pending.clear();
                set_sketch(&mut commands, x, "Edit 3D sketch");
            }
        }
        Button::Op(kind) => {
            let mark = doc.as_deref().map_or(0, |d| d.history.undo_len());
            // The pointer is on the button: the amount is counted from the selection's centre.
            let at = view.view.project(centre(&mode.selected));
            begin_op(&mut mode, kind, x, at, mark, None);
        }
        Button::Join(how) => {
            let mut x = x.clone();
            // (Many points smoothed at once: a net's corners stay corners.)
            let many = mode.selected.len() > 1 && how == Join::Smooth;
            for p in mode.selected.clone() {
                if !(many && x.ends_turn_at(p)) {
                    x.join(p, how);
                }
            }
            set_sketch(&mut commands, x, "Join curves");
        }
        Button::Delete => {
            let mut x = x.clone();
            delete_selected(&mut x, &mut mode);
            set_sketch(&mut commands, x, "Delete points");
        }
    }
}

fn sync_toolbar(
    mode: Res<Mode>,
    q: Query<(Entity, &Button, Has<Selected>)>,
    mut commands: Commands,
) {
    for (e, button, selected) in &q {
        let want = match *button {
            Button::Tool(tool) => mode.tool == tool,
            Button::Op(kind) => mode.op.as_ref().is_some_and(|op| op.kind == kind),
            Button::Join(_) | Button::Delete => false,
        };
        if want && !selected {
            commands.entity(e).try_insert(Selected);
        } else if !want && selected {
            commands.entity(e).try_remove::<Selected>();
        }
    }
}
