//! The sketch Pattern tools (Pattern ▾: Linear and Circular, #346), as Onshape's: copies of
//! sketch entities in a row (and columns) or round a centre, made in the sketch itself, before
//! there is any solid.
//!
//! - Choosing **Linear pattern** or **Circular pattern** opens the pattern dialog beside the
//!   sketch dialog with what is selected as the entities to pattern; while it is open, clicks
//!   and boxes select as with Select, and the selection is what gets patterned.
//! - **Linear**: the direction (the sketch X axis until another is picked: click the field,
//!   then a line or a sketch axis), the instance count and the distance between instances, and
//!   a second direction (a count above 1 turns it on; the sketch Y axis until another is
//!   picked).
//! - **Circular**: the centre (the origin until another is picked: click the field, then a
//!   point, or a circle or arc for its centre), the instance count and the angle they span (360°
//!   spaces them evenly round).
//! - The copies are previewed as they will be; ✓ makes them as one undo step
//!   ([`SketchOp::AddPattern`]), ✕ or Esc leaves the sketch as it was.
//! - **Editing**: choosing a Pattern tool with one of a pattern's entities (its seed or a copy)
//!   selected opens the dialog on that pattern; ✓ makes its copies again
//!   ([`SketchOp::EditPattern`]), and a count of 1 everywhere deletes the pattern and its
//!   copies ([`SketchOp::DeletePattern`]).
//!
//! - **Drag arrows**: while the dialog is open each linear direction has an arrow on the sketch
//!   (the app's manipulator arrow, [`crate::manipulator::Arrow3d`]), just beyond the seed's first
//!   neighbour and pointing along the direction; dragging it sets that direction's distance in
//!   the dialog, rounded to a step that suits the zoom ([`cadrs_sketch::pattern::drag_step`]).
//!   Dragged back through the seed the distance is negative (the direction flipped); onto the
//!   seed, where it would be nothing, the last distance stays. The second direction's arrow
//!   stands at the seed while that direction has one instance. A circular pattern's arrow
//!   stands beyond the instance its angle turns to and is dragged round the centre. A press on
//!   an arrow is the arrow's; any other click still fills the dialog's fields. Their `Name`s:
//!   `sketch-pattern-arrow`, `sketch-pattern-arrow-2`, `sketch-pattern-arrow-angle` (3D
//!   entities, not UI nodes: a scenario drags one from a point on it, `DragWorld`).
//! - **On the sketch** a pattern shows a marker beside its seed and its numbers (counts,
//!   spacings, angle), each of which opens or edits it there: `sketch_pattern_labels`.
//!
//! The copies follow the seed as the solver moves it: see [`cadrs_sketch::pattern`].

use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use cadrs_sketch::hit::curve_polyline;
use cadrs_sketch::pattern::{Direction, PatternField, PatternKind, Seed, pattern_of_curve};
use cadrs_sketch::units::{Quantity, eval, format_with_unit};
use cadrs_sketch::{
    CurveId, CurveKind, CurveRef, PatternId, PlaneFrame, PointId, PointRef, Sketch, SketchEntity,
    SketchOp,
};
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;
use cadrs_ui::{
    CheckboxChange, FeatureDialogAccept, FeatureDialogCancel, NumberField, NumberFieldCommit,
    OptionRow, SelectionList, SelectionListActivate, SelectionListRemove,
};

use crate::sketch::{ActiveSketchTool, PartStudioMode, SketchSession, SketchTool};
use crate::sketch_draw::SketchRubberGizmos;
use crate::sketch_tools::{SketchScreen, SketchSelection, SketchToolsSet, session_sketch};
use crate::viewport::ViewportArea;
use crate::{ActiveDocument, AppState};

pub struct SketchPatternPlugin;

impl Plugin for SketchPatternPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PatternTool>()
            .add_systems(
                Update,
                (
                    arrow_pointer,
                    follow_tool,
                    drop_unused_edges,
                    settle_second,
                    sync_dialog,
                    sync_arrows,
                )
                    .chain()
                    .after(SketchToolsSet)
                    .run_if(in_state(PartStudioMode::Sketching))
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                Update,
                draw_preview
                    .after(crate::sketch_draw::SketchDrawSet)
                    .run_if(in_state(PartStudioMode::Sketching))
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(OnExit(PartStudioMode::Sketching), close)
            .add_observer(on_accept)
            .add_observer(on_cancel)
            .add_observer(on_number)
            .add_observer(on_checkbox)
            .add_observer(on_activate)
            .add_observer(on_remove);
    }
}

/// Which of the dialog's fields takes the next pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Field {
    #[default]
    Entities,
    Direction,
    SecondDirection,
    Center,
}

/// The pattern the dialog describes.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub circular: bool,
    /// The pattern being edited (its seed fixed), or `None` for a new one.
    pub edit: Option<PatternId>,
    pub curves: Vec<CurveId>,
    pub points: Vec<PointId>,
    pub field: Field,
    pub first: Direction,
    pub second: Direction,
    pub center: PointRef,
    pub count: u32,
    pub angle: f64,
    /// The angle is the whole span (the usual), not the turn between instances.
    pub equal_spacing: bool,
    /// The copies are the seed turned (the usual); cleared, they keep its orientation.
    pub rotate: bool,
    /// The part edges the first and second directions were picked from
    /// ([`use_edge_as_direction`]), used again on ✓.
    pub edges: [Option<(cadrs_sketch::projection::Projected, cadrs_sketch::Link)>; 2],
    /// The part vertex the centre was picked from ([`use_vertex_as_center`]), used again on ✓.
    pub vertex: Option<(cadrs_sketch::projection::Projected, cadrs_sketch::Link)>,
}

impl Draft {
    /// A new pattern of `curves` and `points`, with spacings that clear the seed.
    fn new(s: &Sketch, circular: bool, curves: Vec<CurveId>, points: Vec<PointId>) -> Self {
        let (w, h) = extent(s, &curves, &points);
        let step = |v: f64| {
            if v > 1e-6 {
                (v * 1.5 * 100.0).round() / 100.0
            } else {
                10.0
            }
        };
        Self {
            circular,
            edit: None,
            curves,
            points,
            field: Field::Entities,
            first: Direction {
                axis: CurveRef::XAxis,
                spacing: step(w),
                count: 3,
                centered: false,
            },
            second: Direction {
                axis: CurveRef::YAxis,
                spacing: step(h),
                count: 1,
                centered: false,
            },
            center: PointRef::Origin,
            count: 3,
            angle: 360.0,
            equal_spacing: true,
            rotate: true,
            edges: [None, None],
            vertex: None,
        }
    }

    /// The dialog on an existing pattern.
    fn of_pattern(s: &Sketch, id: PatternId) -> Option<Self> {
        let p = s.patterns.get(id)?;
        let mut d = Self::new(s, false, p.curves.clone(), p.points.clone());
        d.edit = Some(id);
        match p.kind {
            PatternKind::Linear { first, second } => {
                d.first = first;
                if let Some(second) = second {
                    d.second = second;
                }
            }
            PatternKind::Circular {
                center,
                count,
                angle,
                equal_spacing,
                rotate,
            } => {
                d.circular = true;
                d.center = center;
                d.count = count;
                d.angle = angle;
                d.equal_spacing = equal_spacing;
                d.rotate = rotate;
            }
        }
        Some(d)
    }

    pub fn kind(&self) -> PatternKind {
        if self.circular {
            PatternKind::Circular {
                center: self.center,
                count: self.count.max(1),
                angle: self.angle,
                equal_spacing: self.equal_spacing,
                rotate: self.rotate,
            }
        } else {
            PatternKind::Linear {
                first: self.first,
                second: (self.second.count > 1).then_some(self.second),
            }
        }
    }

    /// The pattern as its numbers are shown on the sketch while the dialog is open
    /// (`sketch_pattern_labels`): with the second direction even at a count of 1, so its count
    /// can be found and raised there.
    pub fn shown_kind(&self) -> PatternKind {
        if self.circular {
            self.kind()
        } else {
            PatternKind::Linear {
                first: self.first,
                second: Some(self.second),
            }
        }
    }

    /// An unused second direction (one instance) that runs along the first is given the
    /// default across it instead (the X axis when the first is along Y): along the first, its
    /// `1×` and arrow would lie on the first's. Returns true if it changed.
    pub fn settle_second(&mut self, s: &Sketch) -> bool {
        use cadrs_sketch::pattern::{default_second_axis, parallel};
        if self.circular || self.second.count > 1 || !parallel(s, self.first.axis, self.second.axis)
        {
            return false;
        }
        let axis = default_second_axis(s, self.first.axis);
        let changed = axis != self.second.axis;
        self.second.axis = axis;
        changed
    }

    /// Sets one of the numbers shown on the sketch (a count at least 1).
    pub fn set_field(&mut self, field: cadrs_sketch::pattern::PatternField, value: f64) {
        use cadrs_sketch::pattern::PatternField as F;
        let count =
            (value.round().max(1.0) as u32).min(cadrs_sketch::pattern::MAX_INSTANCES as u32);
        match field {
            F::Count { second: false } if self.circular => self.count = count,
            F::Count { second: false } => self.first.count = count,
            F::Count { second: true } => self.second.count = count,
            F::Spacing { second: false } => self.first.spacing = value,
            F::Spacing { second: true } => self.second.spacing = value,
            F::Angle => self.angle = value,
        }
    }

    /// Equal spacing ticked or cleared: the angle changes with it (the whole span, or the turn
    /// from one instance to the next), so the pattern stays where it is and only the number's
    /// meaning changes.
    pub fn set_equal_spacing(&mut self, on: bool) {
        if on == self.equal_spacing {
            return;
        }
        let n = self.count.max(1);
        if n > 1 && self.angle.is_finite() {
            let step = PatternKind::angle_step(n, self.angle, self.equal_spacing).to_degrees();
            let whole = step * n as f64;
            let angle = match on {
                false => step,
                // A step that closes the circle is a full turn, not one step short of it.
                true if (whole.abs() - 360.0).abs() < 1e-6 => 360.0_f64.copysign(step),
                true => step * (n - 1) as f64,
            };
            self.angle = (angle * 1e9).round() / 1e9;
        }
        self.equal_spacing = on;
    }

    /// True if it makes no copies (every count 1).
    fn single(&self) -> bool {
        if self.circular {
            self.count <= 1
        } else {
            self.first.count <= 1 && self.second.count <= 1
        }
    }

    /// The edit ✓ makes, if any.
    pub fn op(&self) -> Option<SketchOp> {
        match self.edit {
            Some(id) if self.single() => Some(SketchOp::DeletePattern { id }),
            Some(id) => Some(SketchOp::EditPattern {
                id,
                kind: self.kind(),
            }),
            None if self.single() || (self.curves.is_empty() && self.points.is_empty()) => None,
            None => Some(SketchOp::AddPattern {
                kind: self.kind(),
                curves: self.curves.clone(),
                points: self.points.clone(),
            }),
        }
    }

    /// The entities to pattern, as a selection.
    fn selection(&self) -> Vec<SketchEntity> {
        self.curves
            .iter()
            .map(|c| SketchEntity::Curve(*c))
            .chain(self.points.iter().map(|p| SketchEntity::Point(*p)))
            .collect()
    }
}

/// The width and height of the entities' bounding box.
fn extent(s: &Sketch, curves: &[CurveId], points: &[PointId]) -> (f64, f64) {
    let mut pts: Vec<cadrs_sketch::Vec2> = points
        .iter()
        .filter_map(|p| s.points.get(*p).map(|q| q.pos))
        .collect();
    for c in curves {
        if s.curves.contains_key(*c) {
            pts.extend(curve_polyline(s, *c));
        }
    }
    let Some(first) = pts.first().copied() else {
        return (0.0, 0.0);
    };
    let (lo, hi) = pts
        .iter()
        .fold((first, first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    (hi.x - lo.x, hi.y - lo.y)
}

/// The Pattern tools' state.
#[derive(Resource, Debug, Default)]
pub struct PatternTool {
    pub draft: Option<Draft>,
    /// The arrow being dragged.
    pub drag: Option<ArrowDrag>,
    /// The arrow under the pointer.
    pub hot: Option<PatternField>,
    /// The tool last frame (a Pattern tool chosen opens the dialog).
    last: SketchTool,
    /// The part edges and vertices this dialog used (an edge for a direction,
    /// [`use_edge_as_direction`]; a vertex for the centre, [`use_vertex_as_center`]): those
    /// the pattern doesn't name are removed when it closes ([`drop_made`]).
    made: Vec<(cadrs_sketch::projection::Projected, cadrs_sketch::Link)>,
    /// How many undo steps those uses added, and the history's revision after the last: while
    /// it is still the revision, they are the last steps, which ✓ squashes into the
    /// pattern's and closing otherwise undoes. (A count, not an undo length: at the history's
    /// limit the length stops growing. If anything else happened since, an undo or another
    /// edit, they are left as steps of their own and unused ones removed by an edit.)
    used_steps: usize,
    used_rev: u64,
}

fn is_pattern_tool(t: SketchTool) -> bool {
    matches!(t, SketchTool::Pattern | SketchTool::CircularPattern)
}

/// A line, or a sketch axis, picked as a direction.
fn direction_of(s: &Sketch, e: SketchEntity) -> Option<CurveRef> {
    match e {
        SketchEntity::Curve(c) if matches!(s.curves.get(c)?.kind, CurveKind::Line { .. }) => {
            Some(CurveRef::Curve(c))
        }
        _ => e.axis(),
    }
}

/// A point, the origin, or a circle's or arc's centre, picked as a centre.
fn center_of(s: &Sketch, e: SketchEntity) -> Option<PointRef> {
    match e {
        SketchEntity::Point(p) => Some(PointRef::Point(p)),
        SketchEntity::Origin => Some(PointRef::Origin),
        SketchEntity::Curve(c) => match s.curves.get(c)?.kind {
            CurveKind::Circle { center, .. } | CurveKind::Arc { center, .. } => {
                Some(PointRef::Point(center))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Opens the dialog when a Pattern tool is chosen, closes it when another is, and takes picks
/// into its fields.
fn follow_tool(
    mut tool: ResMut<ActiveSketchTool>,
    mut state: ResMut<PatternTool>,
    mut selection: ResMut<SketchSelection>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    mut commands: Commands,
) {
    let Some(sketch) = session_sketch(session.as_deref(), doc.as_deref()) else {
        state.draft = None;
        return;
    };
    let now = tool.tool;
    let changed = now != state.last;
    state.last = now;
    if !is_pattern_tool(now) {
        if state.draft.is_some() {
            state.draft = None;
        }
        return;
    }
    let circular = now == SketchTool::CircularPattern;
    if changed || state.draft.is_none() {
        // Only a pattern's entities selected: edit that pattern (anything else selected with
        // them makes a new pattern of the whole selection).
        let mut owners = selection.0.iter().map(|e| match *e {
            // The pattern itself: its marker, or one of its numbers (`sketch_pattern_labels`).
            SketchEntity::Pattern(id) => Some(id),
            SketchEntity::Curve(c) => pattern_of_curve(sketch, c),
            // A point of a pattern's curve (a box takes a circle's centre too), or a lone one.
            SketchEntity::Point(p) => sketch
                .curves_at(p)
                .find_map(|c| pattern_of_curve(sketch, c))
                .or_else(|| {
                    sketch
                        .patterns
                        .iter()
                        .find(|(_, x)| x.has_point(p))
                        .map(|(k, _)| k)
                }),
            _ => None,
        });
        let first = owners.next().flatten();
        let existing = first.filter(|id| owners.all(|o| o == Some(*id)));
        let draft = match existing.and_then(|id| Draft::of_pattern(sketch, id)) {
            Some(d) => d,
            None => {
                let curves = selection
                    .0
                    .iter()
                    .filter_map(|e| match *e {
                        SketchEntity::Curve(c) => Some(c),
                        _ => None,
                    })
                    .collect();
                let points = selection
                    .0
                    .iter()
                    .filter_map(|e| match *e {
                        SketchEntity::Point(p) if !sketch.point_in_use(p) => Some(p),
                        _ => None,
                    })
                    .collect();
                Draft::new(sketch, circular, curves, points)
            }
        };
        // The tool shows the pattern's own kind.
        let want = if draft.circular {
            SketchTool::CircularPattern
        } else {
            SketchTool::Pattern
        };
        if tool.tool != want {
            tool.tool = want;
            state.last = want;
        }
        let sel = draft.selection();
        if draft.edit.is_some() && selection.0 != sel {
            selection.0 = sel;
        }
        state.draft = Some(draft);
        return;
    }
    // A line or point this dialog used from a part, picked again: still that edge or vertex.
    let made_of = |k: Option<cadrs_sketch::Link>| {
        k.and_then(|k| state.made.iter().find(|(_, l)| *l == k).cloned())
    };
    let line_link = |c: CurveRef| match c {
        CurveRef::Curve(c) => sketch.constraints.values().find_map(|x| match *x {
            cadrs_sketch::ConstraintOf::Use(CurveRef::Curve(k), l) if k == c => Some(l),
            _ => None,
        }),
        _ => None,
    };
    let point_link = |c: PointRef| match c {
        PointRef::Point(p) => sketch.constraints.values().find_map(|x| match *x {
            cadrs_sketch::ConstraintOf::Pierce(PointRef::Point(q), l) if q == p => Some(l),
            _ => None,
        }),
        _ => None,
    };
    let picked_axis = selection
        .0
        .iter()
        .rev()
        .find_map(|e| direction_of(sketch, *e))
        .map(|a| made_of(line_link(a)));
    let picked_center = selection
        .0
        .iter()
        .rev()
        .find_map(|e| center_of(sketch, *e))
        .map(|c| made_of(point_link(c)));
    let Some(draft) = state.draft.as_mut() else {
        return;
    };
    match draft.field {
        Field::Entities => {
            // A new pattern's entities are the selection (an edited pattern keeps its seed).
            if draft.edit.is_none() && selection.is_changed() {
                let (mut curves, mut points) = (Vec::new(), Vec::new());
                for e in &selection.0 {
                    match *e {
                        SketchEntity::Curve(c) => curves.push(c),
                        SketchEntity::Point(p) if !sketch.point_in_use(p) => points.push(p),
                        _ => {}
                    }
                }
                if (curves.as_slice(), points.as_slice())
                    != (draft.curves.as_slice(), draft.points.as_slice())
                {
                    draft.curves = curves;
                    draft.points = points;
                }
            }
        }
        field => {
            let pick = selection.0.iter().rev().find_map(|e| match field {
                Field::Center => center_of(sketch, *e),
                _ => None,
            });
            let axis = selection
                .0
                .iter()
                .rev()
                .find_map(|e| direction_of(sketch, *e));
            let mut done = false;
            match (field, axis, pick) {
                (Field::Direction, Some(a), _) => {
                    draft.first.axis = a;
                    draft.edges[0] = picked_axis.flatten();
                    done = true;
                }
                (Field::SecondDirection, Some(a), _) => {
                    draft.second.axis = a;
                    draft.edges[1] = picked_axis.flatten();
                    if draft.second.count < 2 {
                        draft.second.count = 2;
                    }
                    done = true;
                }
                (Field::Center, _, Some(c)) => {
                    draft.center = c;
                    draft.vertex = picked_center.flatten();
                    done = true;
                }
                // A part vertex: used as a point of the sketch, which is the centre.
                (Field::Center, _, None) => {
                    if let Some(link) = selection.0.iter().rev().find_map(|e| match *e {
                        SketchEntity::Link(l @ cadrs_sketch::Link::Vertex { .. }) => Some(l),
                        _ => None,
                    }) {
                        selection.0.clear();
                        commands.queue(move |world: &mut World| use_vertex_as_center(world, link));
                    }
                }
                _ => {}
            }
            if done {
                // Back to the entities, selected again.
                draft.field = Field::Entities;
                selection.0 = draft.selection();
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The dialog

#[derive(Component)]
struct PatternDialogRoot(String);

#[derive(Component)]
struct PatternDialog;

fn axis_label(a: CurveRef) -> String {
    match a {
        CurveRef::XAxis => tr("shell-doc-origin-x-axis"),
        CurveRef::YAxis => tr("shell-doc-origin-y-axis"),
        CurveRef::Curve(_) => tr("sketch-tool-line"),
    }
}

fn center_label(c: PointRef) -> String {
    match c {
        PointRef::Origin => tr("model-origin"),
        PointRef::Point(_) => tr("sketch-tool-point"),
    }
}

fn length(v: f64) -> String {
    format_with_unit(v, Quantity::Length)
}

fn dialog(t: &Theme, d: &Draft) -> impl Bundle {
    let tb = t.clone();
    let d = d.clone();
    let title = if d.circular {
        tr("sketch-tool-circular-pattern")
    } else {
        tr("sketch-tool-linear-pattern")
    };
    let valid = d.op().is_some();
    FeatureDialog::new("sketch-pattern-dialog")
        .title(title)
        .valid(valid)
        .width(250.0)
        .body(move |b| {
            let n = d.curves.len() + d.points.len();
            let items = if n > 0 {
                vec![tr_with(
                    "sketch-pattern-entity-count",
                    &[("count", &n.to_string())],
                )]
            } else {
                Vec::new()
            };
            b.spawn(
                SelectionList::new("sketch-pattern-entities")
                    .placeholder(tr("sketch-pattern-entities"))
                    .items(items)
                    .active(d.field == Field::Entities && d.edit.is_none())
                    .build(&tb),
            );
            let label = 92.0;
            if d.circular {
                b.spawn(
                    SelectionList::new("sketch-pattern-center")
                        .placeholder(tr("sketch-pattern-center"))
                        .items(vec![center_label(d.center)])
                        .active(d.field == Field::Center)
                        .build(&tb),
                );
                b.spawn(
                    NumberField::new("sketch-pattern-count", tr("model-pattern-instance-count"))
                        .text(d.count.to_string())
                        .label_width(label)
                        .build(&tb),
                );
                b.spawn(
                    NumberField::new("sketch-pattern-angle", tr("common-angle"))
                        .text(format_with_unit(d.angle, Quantity::Angle))
                        .label_width(label)
                        .build(&tb),
                );
                // As the part Pattern's: off, the angle is from one instance to the next.
                b.spawn(
                    OptionRow::new(
                        "sketch-pattern-equal-spacing",
                        tr("model-pattern-equal-spacing"),
                    )
                    .checked(d.equal_spacing)
                    .build(&tb),
                );
                // Cleared, each copy keeps the original's orientation and only moves round.
                b.spawn(
                    OptionRow::new("sketch-pattern-rotate", tr("sketch-pattern-rotate"))
                        .checked(d.rotate)
                        .build(&tb),
                );
            } else {
                b.spawn(
                    SelectionList::new("sketch-pattern-direction")
                        .placeholder(tr("common-direction"))
                        .items(vec![axis_label(d.first.axis)])
                        .active(d.field == Field::Direction)
                        .build(&tb),
                );
                b.spawn(
                    NumberField::new("sketch-pattern-count", tr("model-pattern-instance-count"))
                        .text(d.first.count.to_string())
                        .label_width(label)
                        .build(&tb),
                );
                b.spawn(
                    NumberField::new("sketch-pattern-spacing", tr("common-distance"))
                        .text(length(d.first.spacing))
                        .label_width(label)
                        .build(&tb),
                );
                // As the part Pattern's: the seed in the middle of the row.
                b.spawn(
                    OptionRow::new("sketch-pattern-centered", tr("model-pattern-centered"))
                        .checked(d.first.centered)
                        .build(&tb),
                );
                b.spawn(
                    SelectionList::new("sketch-pattern-direction-2")
                        .placeholder(tr("model-pattern-second-direction"))
                        .items(if d.second.count > 1 {
                            vec![axis_label(d.second.axis)]
                        } else {
                            Vec::new()
                        })
                        .active(d.field == Field::SecondDirection)
                        .build(&tb),
                );
                b.spawn(
                    NumberField::new("sketch-pattern-count-2", tr("model-pattern-instance-count"))
                        .text(d.second.count.to_string())
                        .label_width(label)
                        .build(&tb),
                );
                if d.second.count > 1 {
                    b.spawn(
                        NumberField::new("sketch-pattern-spacing-2", tr("common-distance"))
                            .text(length(d.second.spacing))
                            .label_width(label)
                            .build(&tb),
                    );
                    b.spawn(
                        OptionRow::new("sketch-pattern-centered-2", tr("model-pattern-centered"))
                            .checked(d.second.centered)
                            .build(&tb),
                    );
                }
            }
        })
        .build(t)
}

/// Keeps the dialog in step with the draft (rebuilt when what it shows changes).
fn sync_dialog(
    state: Res<PatternTool>,
    theme: Res<Theme>,
    q_root: Query<(Entity, &PatternDialogRoot)>,
    q_area: Query<Entity, With<ViewportArea>>,
    mut commands: Commands,
) {
    let Some(d) = state.draft.as_ref() else {
        for (e, _) in &q_root {
            commands.entity(e).try_despawn();
        }
        return;
    };
    let key = format!(
        "{:?}|{}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{}",
        d.field,
        d.circular,
        d.curves.len() + d.points.len(),
        d.edit,
        d.first,
        d.second,
        d.center,
        d.count,
        d.angle,
        d.equal_spacing,
        d.op().is_some(),
    );
    if let Some((e, root)) = q_root.iter().next() {
        if root.0 == key {
            return;
        }
        commands.entity(e).try_despawn();
    }
    let Some(area) = q_area.iter().next() else {
        return;
    };
    // Beside the sketch dialog, as the Text dialog.
    let root = commands
        .spawn((
            Name::new("sketch-pattern-dialog-host"),
            PatternDialogRoot(key),
            DespawnOnExit(AppState::Document),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(250.0),
                top: Val::Px(0.0),
                ..default()
            },
        ))
        .with_children(|c| {
            c.spawn((PatternDialog, dialog(&theme, d)));
        })
        .id();
    commands.entity(area).add_child(root);
}

fn close(
    mut state: ResMut<PatternTool>,
    q: Query<Entity, With<PatternDialogRoot>>,
    q_arrows: Query<Entity, With<ArrowNode>>,
    mut commands: Commands,
) {
    state.draft = None;
    state.drag = None;
    state.hot = None;
    state.last = SketchTool::Select;
    for e in q.iter().chain(&q_arrows) {
        commands.entity(e).try_despawn();
    }
    // (The sketch's ✓ or ✕ took the dialog's uses back before it ended: `abandon`.)
    state.used_steps = 0;
    state.made.clear();
}

/// Back to Select, with nothing selected.
fn finish(world: &mut World) {
    world.resource_mut::<PatternTool>().draft = None;
    world.resource_mut::<ActiveSketchTool>().tool = SketchTool::Select;
    world.resource_mut::<SketchSelection>().0.clear();
}

fn ours(world: &mut World, e: Entity) -> bool {
    world.get::<PatternDialog>(e).is_some()
}

fn on_accept(ev: On<FeatureDialogAccept>, mut commands: Commands) {
    let e = ev.entity;
    commands.queue(move |world: &mut World| {
        if ours(world, e) {
            accept(world);
        }
    });
}

/// ✓: makes, changes or deletes the pattern.
///
/// The part edges and vertices picked while the dialog was open were used as soon as they
/// were picked (so the preview has a line or point to go by). An edge picked and replaced (by
/// another, a sketch line or axis, a switch to Circular) is removed here, as is everything
/// used when no pattern comes of it; what the pattern names stays, as one undo step with it.
pub fn accept(world: &mut World) {
    let target = world
        .get_resource::<SketchSession>()
        .map(|s| (s.element, s.feature));
    let ours = uses_on_top(world);
    let mut pushed = 0;
    // A use undone while the dialog was open (Ctrl+Z): used again.
    if let Some(target) = target {
        let (edges, vertex) = world
            .resource::<PatternTool>()
            .draft
            .as_ref()
            .map(|d| {
                (
                    if d.circular {
                        [None, None]
                    } else {
                        d.edges.clone()
                    },
                    d.vertex.clone().filter(|_| d.circular),
                )
            })
            .unwrap_or_default();
        for (second, edge) in [false, true].into_iter().zip(edges) {
            let Some((shape, link)) = edge else { continue };
            let Some((line, used)) = use_edge(world, target, shape, link) else {
                continue;
            };
            pushed += usize::from(used);
            if let Some(d) = world.resource_mut::<PatternTool>().draft.as_mut() {
                if second {
                    d.second.axis = CurveRef::Curve(line);
                } else {
                    d.first.axis = CurveRef::Curve(line);
                }
            }
        }
        if let Some((shape, link)) = vertex
            && let Some((center, used)) = use_vertex(world, target, shape, link)
        {
            pushed += usize::from(used);
            if let Some(d) = world.resource_mut::<PatternTool>().draft.as_mut() {
                d.center = PointRef::Point(center);
            }
        }
    }
    let op = world
        .resource::<PatternTool>()
        .draft
        .as_ref()
        .and_then(Draft::op);
    // An existing pattern accepted as it was opened is no edit (and no undo step).
    let unchanged = match &op {
        Some(SketchOp::EditPattern { id, kind }) => crate::sketch_tools::world_sketch(world)
            .and_then(|s| s.patterns.get(*id))
            .is_some_and(|p| p.kind == *kind),
        _ => false,
    };
    let made = match (op, target) {
        (Some(op), Some(target)) if !unchanged => {
            let label = op.label();
            let patterns =
                |world: &World| -> Vec<(PatternId, cadrs_sketch::pattern::SketchPattern)> {
                    crate::sketch_tools::world_sketch(world)
                        .map(|s| s.patterns.iter().map(|(k, p)| (k, p.clone())).collect())
                        .unwrap_or_default()
                };
            let before = patterns(world);
            crate::sketch_tools::execute_now(world, target, op);
            let after = patterns(world);
            (before != after).then_some(label)
        }
        _ => None,
    };
    let used = world.resource::<PatternTool>().used_steps + pushed;
    match made {
        Some(label) => {
            // The uses the pattern doesn't name go; the rest and the pattern undo as one.
            let removed = remove_unnamed(world);
            if ours && used > 0 {
                let mut doc = world.resource_mut::<ActiveDocument>();
                let mark = doc
                    .history
                    .undo_len()
                    .saturating_sub(used + 1 + usize::from(removed));
                doc.squash_since(mark, label);
            }
        }
        // No pattern came of it: none of the uses either.
        None if ours => take_back(world, used),
        None => {
            remove_unnamed(world);
        }
    }
    clear_uses(world);
    finish(world);
}

/// True if the dialog's uses are the last undo steps: nothing has happened since the last.
fn uses_on_top(world: &World) -> bool {
    let state = world.resource::<PatternTool>();
    state.used_steps > 0
        && world
            .get_resource::<ActiveDocument>()
            .is_some_and(|d| d.history.revision() == state.used_rev)
}

fn clear_uses(world: &mut World) {
    let mut state = world.resource_mut::<PatternTool>();
    state.used_steps = 0;
    state.made.clear();
}

/// Records a use the dialog made (one undo step).
fn note_use(
    world: &mut World,
    shape: cadrs_sketch::projection::Projected,
    link: cadrs_sketch::Link,
) {
    let rev = world.resource::<ActiveDocument>().history.revision();
    let mut state = world.resource_mut::<PatternTool>();
    state.used_steps += 1;
    state.used_rev = rev;
    if !state.made.iter().any(|(_, l)| *l == link) {
        state.made.push((shape, link));
    }
}

/// Undoes the last `steps` undo steps (the dialog's uses, checked by [`uses_on_top`]) and
/// forgets them.
fn take_back(world: &mut World, steps: usize) {
    if steps == 0 {
        return;
    }
    let mut doc = world.resource_mut::<ActiveDocument>();
    for _ in 0..steps {
        if doc.undo().is_none() {
            break;
        }
    }
    let mark = doc.history.undo_len();
    doc.discard_since(mark);
}

/// Removes, as an edit, the lines and points of the dialog's uses that no pattern, dimension
/// or constraint of the sketch names (beyond the Use or Pierce that holds them). True if an
/// edit was made.
fn remove_unnamed(world: &mut World) -> bool {
    let made: Vec<cadrs_sketch::Link> = world
        .resource::<PatternTool>()
        .made
        .iter()
        .map(|(_, l)| *l)
        .collect();
    let Some(target) = world
        .get_resource::<SketchSession>()
        .map(|s| (s.element, s.feature))
    else {
        return false;
    };
    let Some(s) = crate::sketch_tools::world_sketch(world) else {
        return false;
    };
    let (mut curves, mut points) = (Vec::new(), Vec::new());
    for link in made {
        if let Some(c) = used_line(s, link)
            && !named(s, |c2| c2.uses_curve(c), Some(c), None)
        {
            curves.push(c);
        }
        if let Some(p) = s.linked_point(link)
            && !named(s, |c2| c2.uses_point(p), None, Some(p))
        {
            points.push(p);
        }
    }
    if curves.is_empty() && points.is_empty() {
        return false;
    }
    let op = SketchOp::Delete {
        curves,
        points,
        dimensions: Vec::new(),
        constraints: Vec::new(),
    };
    crate::sketch_tools::execute_now(world, target, op);
    true
}

/// True if anything in the sketch but the link holding it names a used line `c` or point `p`:
/// a pattern (its seed or copies, an axis, the centre), a dimension, or a constraint.
fn named(
    s: &Sketch,
    constraint_uses: impl Fn(&cadrs_sketch::constraint::Constraint) -> bool,
    c: Option<CurveId>,
    p: Option<PointId>,
) -> bool {
    let in_pattern = s.patterns.values().any(|x| {
        c.is_some_and(|c| x.has_curve(c) || x.kind.axes().contains(&CurveRef::Curve(c)))
            || p.is_some_and(|p| x.has_point(p) || x.kind.center_point() == Some(p))
    });
    let in_constraint = s.constraints.values().any(|k| {
        !matches!(
            k,
            cadrs_sketch::ConstraintOf::Use(..) | cadrs_sketch::ConstraintOf::Pierce(..)
        ) && constraint_uses(k)
    });
    let in_dimension = s.dimensions.values().any(|d| {
        c.is_some_and(|c| d.kind.uses_curve(c)) || p.is_some_and(|p| d.kind.uses_point(p))
    });
    in_pattern || in_constraint || in_dimension
}

/// The dialog closed without ✓ (cancelled, or another tool chosen): its uses are taken back.
fn drop_unused_edges(world: &mut World) {
    if world.resource::<PatternTool>().draft.is_some() {
        return;
    }
    drop_made(world);
}

/// Takes the dialog's uses back: undone while they are the last steps, else removed.
fn drop_made(world: &mut World) {
    if world.resource::<PatternTool>().made.is_empty() {
        return;
    }
    if uses_on_top(world) {
        let steps = world.resource::<PatternTool>().used_steps;
        take_back(world, steps);
    } else {
        remove_unnamed(world);
    }
    clear_uses(world);
}

/// The sketch's own ✓ or ✕ with the dialog open: its uses are taken back first, while they
/// are still the last undo steps (`sketch::accept_sketch`, `cancel_sketch`).
pub fn abandon(world: &mut World) {
    if world.get_resource::<PatternTool>().is_some() {
        drop_made(world);
    }
}

/// The sketch line used from part edge `link` (a Use constraint ties it), if any.
fn used_line(s: &Sketch, link: cadrs_sketch::Link) -> Option<CurveId> {
    s.constraints.values().find_map(|c| match *c {
        cadrs_sketch::ConstraintOf::Use(CurveRef::Curve(k), l)
            if l == link
                && s.curves
                    .get(k)
                    .is_some_and(|x| matches!(x.kind, CurveKind::Line { .. })) =>
        {
            Some(k)
        }
        _ => None,
    })
}

/// The construction line of part edge `link`: the one the sketch has already, or a new use of
/// the edge (`true`: an undo step was added).
fn use_edge(
    world: &mut World,
    target: (cadrs_core::ElementId, cadrs_core::FeatureId),
    shape: cadrs_sketch::projection::Projected,
    link: cadrs_sketch::Link,
) -> Option<(CurveId, bool)> {
    let linked =
        |world: &World| crate::sketch_tools::world_sketch(world).and_then(|s| used_line(s, link));
    if let Some(c) = linked(world) {
        return Some((c, false));
    }
    crate::sketch_tools::execute_now(
        world,
        target,
        SketchOp::UseConstruction {
            items: vec![(shape, link)],
        },
    );
    let c = linked(world);
    if c.is_none() {
        warn!("the part edge was not used for the pattern direction");
    }
    c.map(|c| (c, true))
}

/// The sketch point of part vertex `link`: the one the sketch has already, or a new use of the
/// vertex at `shape` (`true`: an undo step was added).
fn use_vertex(
    world: &mut World,
    target: (cadrs_core::ElementId, cadrs_core::FeatureId),
    shape: cadrs_sketch::projection::Projected,
    link: cadrs_sketch::Link,
) -> Option<(PointId, bool)> {
    let linked =
        |world: &World| crate::sketch_tools::world_sketch(world).and_then(|s| s.linked_point(link));
    if let Some(p) = linked(world) {
        return Some((p, false));
    }
    crate::sketch_tools::execute_now(
        world,
        target,
        SketchOp::UseConstruction {
            items: vec![(shape, link)],
        },
    );
    let p = linked(world);
    if p.is_none() {
        warn!("the part vertex was not used for the pattern centre");
    }
    p.map(|p| (p, true))
}

/// A part vertex picked for a circular pattern's centre: used as a point of the sketch, held
/// where the vertex is (as the dimension and constraint tools use one), and the centre is that
/// point. ✓ keeps the use with the pattern ([`accept`]); closing the dialog otherwise takes it
/// back.
pub fn use_vertex_as_center(world: &mut World, link: cadrs_sketch::Link) {
    if !world
        .resource::<PatternTool>()
        .draft
        .as_ref()
        .is_some_and(|d| d.field == Field::Center)
    {
        return;
    }
    let Some(s) = world.get_resource::<SketchSession>().cloned() else {
        return;
    };
    let at = {
        let (Some(doc), Some(cache)) = (
            world.get_resource::<ActiveDocument>(),
            world.get_resource::<crate::parts::PartCache>(),
        ) else {
            return;
        };
        crate::sketch_links::sketch_vertex_at(doc, &s, cache)(link)
    };
    let Some(at) = at else {
        warn!("the part vertex is not in the sketch's view");
        return;
    };
    let shape = cadrs_sketch::projection::Projected::Point(at);
    let Some((point, used)) = use_vertex(world, (s.element, s.feature), shape.clone(), link) else {
        return;
    };
    if used {
        note_use(world, shape.clone(), link);
    }
    let mut state = world.resource_mut::<PatternTool>();
    // (A vertex the sketch had used before is a point of the sketch like any other.)
    let ours = state.made.iter().any(|(_, l)| *l == link);
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    d.center = PointRef::Point(point);
    d.vertex = ours.then_some((shape, link));
    d.field = Field::Entities;
    let sel = d.selection();
    world.resource_mut::<SketchSelection>().0 = sel;
}

/// A part edge picked for the direction field being filled (`sketch_links`, which finds the
/// straight edges under the pointer): it is used as a construction line, linked to the edge
/// (as the dimension tool uses an edge it measures to), and the direction is that line. An
/// edge the sketch used already is the line it made. ✓ keeps the use with the pattern
/// ([`accept`]); closing the dialog otherwise takes it back.
pub fn use_edge_as_direction(
    world: &mut World,
    shape: cadrs_sketch::projection::Projected,
    link: cadrs_sketch::Link,
) {
    let Some(field) = world
        .resource::<PatternTool>()
        .draft
        .as_ref()
        .map(|d| d.field)
    else {
        return;
    };
    if !matches!(field, Field::Direction | Field::SecondDirection) {
        return;
    }
    let Some(target) = world
        .get_resource::<SketchSession>()
        .map(|s| (s.element, s.feature))
    else {
        return;
    };
    let Some((line, used)) = use_edge(world, target, shape.clone(), link) else {
        return;
    };
    if used {
        note_use(world, shape.clone(), link);
    }
    let mut state = world.resource_mut::<PatternTool>();
    // (An edge the sketch had used before is a line of the sketch like any other; one this
    // dialog used is its edge, picked again.)
    let edge = state.made.iter().find(|(_, l)| *l == link).cloned();
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    match field {
        Field::Direction => {
            d.first.axis = CurveRef::Curve(line);
            d.edges[0] = edge;
        }
        _ => {
            d.second.axis = CurveRef::Curve(line);
            d.edges[1] = edge;
            if d.second.count < 2 {
                d.second.count = 2;
            }
        }
    }
    // Back to the entities, selected again.
    d.field = Field::Entities;
    let sel = d.selection();
    world.resource_mut::<SketchSelection>().0 = sel;
}

fn on_cancel(ev: On<FeatureDialogCancel>, mut commands: Commands) {
    let e = ev.entity;
    commands.queue(move |world: &mut World| {
        if ours(world, e) {
            finish(world);
        }
    });
}

/// A number field committed: the counts, spacings and angle.
fn on_number(ev: On<NumberFieldCommit>, q: Query<&Name>, mut state: ResMut<PatternTool>) {
    let Ok(name) = q.get(ev.entity) else {
        return;
    };
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    let count = crate::sketch_pattern_labels::parse_count;
    let len = |t: &str| eval(t, Quantity::Length).ok().filter(|v| v.is_finite());
    let text = ev.text.as_str();
    match name.as_str() {
        "sketch-pattern-count" => {
            if let Some(n) = count(text) {
                if d.circular {
                    d.count = n;
                } else {
                    d.first.count = n;
                }
            }
        }
        "sketch-pattern-spacing" => {
            if let Some(v) = len(text) {
                d.first.spacing = v;
            }
        }
        "sketch-pattern-count-2" => {
            if let Some(n) = count(text) {
                d.second.count = n;
            }
        }
        "sketch-pattern-spacing-2" => {
            if let Some(v) = len(text) {
                d.second.spacing = v;
            }
        }
        "sketch-pattern-angle" => {
            if let Some(v) = eval(text, Quantity::Angle).ok().filter(|v| v.is_finite()) {
                d.angle = v;
            }
        }
        _ => {}
    }
}

/// An option ticked or cleared: Centered (each direction's), Equal spacing and Rotate
/// instances.
fn on_checkbox(ev: On<CheckboxChange>, q: Query<&Name>, mut state: ResMut<PatternTool>) {
    let Ok(name) = q.get(ev.entity) else {
        return;
    };
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    match name.as_str() {
        "sketch-pattern-centered-checkbox" => d.first.centered = ev.checked,
        "sketch-pattern-centered-2-checkbox" => d.second.centered = ev.checked,
        "sketch-pattern-equal-spacing-checkbox" => d.set_equal_spacing(ev.checked),
        "sketch-pattern-rotate-checkbox" => d.rotate = ev.checked,
        _ => {}
    }
}

/// A field clicked: it takes the next pick.
fn on_activate(
    ev: On<SelectionListActivate>,
    q: Query<&Name>,
    mut state: ResMut<PatternTool>,
    mut selection: ResMut<SketchSelection>,
) {
    let Ok(name) = q.get(ev.entity) else {
        return;
    };
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    let field = match name.as_str() {
        "sketch-pattern-entities" => Field::Entities,
        "sketch-pattern-direction" => Field::Direction,
        "sketch-pattern-direction-2" => Field::SecondDirection,
        "sketch-pattern-center" => Field::Center,
        _ => return,
    };
    d.field = field;
    selection.0 = if field == Field::Entities {
        d.selection()
    } else {
        Vec::new()
    };
}

/// A field's ✕: back to its default.
fn on_remove(
    ev: On<SelectionListRemove>,
    q: Query<&Name>,
    mut state: ResMut<PatternTool>,
    mut selection: ResMut<SketchSelection>,
) {
    let Ok(name) = q.get(ev.entity) else {
        return;
    };
    let Some(d) = state.draft.as_mut() else {
        return;
    };
    match name.as_str() {
        "sketch-pattern-entities" if d.edit.is_none() => {
            d.curves.clear();
            d.points.clear();
            selection.0.clear();
        }
        "sketch-pattern-direction" => {
            d.first.axis = CurveRef::XAxis;
            d.edges[0] = None;
        }
        "sketch-pattern-direction-2" => {
            d.second.count = 1;
            d.edges[1] = None;
        }
        "sketch-pattern-center" => {
            d.center = PointRef::Origin;
            d.vertex = None;
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// The drag arrows

/// An arrow's length on screen, and how near it (px) the pointer picks it.
pub const ARROW_PX: f32 = 46.0;
const ARROW_PICK: f32 = 8.0;
/// The least move of the pointer (px) that changes a dragged value.
const DRAG_PX: f64 = 4.0;

/// One of the dialog's drag arrows: the number it sets, its foot and the way it points (the
/// sketch's mm; a unit vector).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DraftArrow {
    pub field: PatternField,
    pub base: cadrs_sketch::Vec2,
    pub dir: cadrs_sketch::Vec2,
}

/// An arrow being dragged: its number, where the drag began (the sketch's mm) and the value
/// it had then.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowDrag {
    pub field: PatternField,
    pub from: cadrs_sketch::Vec2,
    pub start: f64,
    /// Where the pointer was last, and how far (degrees) it has turned round the centre since
    /// the drag began, move by move: an angle's drag can go past half a turn.
    pub last: cadrs_sketch::Vec2,
    pub turned: f64,
    /// The second direction's arrow, pressed while that direction had one instance: the drag
    /// turns the direction on (two instances), the distance from the seed to the pointer.
    pub turns_on: bool,
}

impl ArrowDrag {
    pub fn new(d: &Draft, field: PatternField, from: cadrs_sketch::Vec2) -> Option<Self> {
        Some(Self {
            field,
            from,
            start: d.shown_kind().value(field)?,
            last: from,
            turned: 0.0,
            turns_on: field == PatternField::Spacing { second: true } && d.second.count <= 1,
        })
    }

    /// The pointer moved to `to`: an angle's drag adds the turn of this move.
    pub fn moved(&mut self, s: &Sketch, d: &Draft, to: cadrs_sketch::Vec2) {
        if self.field == PatternField::Angle
            && let Some(center) = cadrs_sketch::pattern::center_pos(s, &d.shown_kind())
            && let Some(t) = cadrs_sketch::pattern::turn_between(center, self.last, to)
        {
            // (No further than a whole turn either way, so the way back is as long.)
            self.turned = (self.turned + t).clamp(-360.0 - self.start, 360.0 - self.start);
        }
        self.last = to;
    }
}

/// The draft's arrows: one for each linear direction's distance (the second direction's too
/// while it has one instance, so it can be found), or one for a circular pattern's angle.
/// `px` is a pixel in mm.
pub fn arrows(s: &Sketch, d: &Draft, px: f64) -> Vec<DraftArrow> {
    let Some(seed) = Seed::of(s, &d.curves, &d.points) else {
        return Vec::new();
    };
    let kind = d.shown_kind();
    let fields: &[PatternField] = if d.circular {
        &[PatternField::Angle]
    } else {
        &[
            PatternField::Spacing { second: false },
            PatternField::Spacing { second: true },
        ]
    };
    fields
        .iter()
        .filter_map(|field| {
            let (base, dir) = cadrs_sketch::pattern::handle(s, &kind, &seed, *field, px)?;
            Some(DraftArrow {
                field: *field,
                base,
                dir,
            })
        })
        .collect()
}

/// The draft's arrows on screen: each one's number, foot and tip (px).
pub fn arrow_spans(
    s: &Sketch,
    map: &crate::sketch_tools::ScreenMap,
    d: &Draft,
) -> Vec<(PatternField, Vec2, Vec2)> {
    arrows(s, d, 1.0 / map.px_per_mm() as f64)
        .into_iter()
        .map(|a| {
            let foot = map.to_screen(a.base);
            let way = (map.to_screen(a.base + a.dir) - foot).normalize_or_zero();
            (a.field, foot, foot + way * ARROW_PX)
        })
        .collect()
}

/// The arrow under a screen point.
pub fn arrow_at(overlay: &crate::sketch_glyphs::SketchOverlay, p: Vec2) -> Option<PatternField> {
    overlay
        .arrows
        .iter()
        .find(|(_, a, b)| {
            let ab = *b - *a;
            let t = ((p - *a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            (*a + ab * t).distance(p) <= ARROW_PICK
        })
        .map(|(f, ..)| *f)
}

/// True if a press at a screen point is the pattern dialog's own (on one of its arrows, or on
/// one of its numbers on the sketch) rather than a pick for its fields.
pub fn takes_press(overlay: &crate::sketch_glyphs::SketchOverlay, p: Vec2) -> bool {
    arrow_at(overlay, p).is_some()
        || crate::sketch_pattern_labels::label_at(overlay, p).is_some_and(|l| l.owner.is_none())
}

/// The draft after an arrow dragged from where `drag` began to `to`: its number changed, or
/// `None` where the drag gives nothing the pattern can have (the draft stays as it is).
/// `px` is a pixel in mm.
pub fn dragged(
    s: &Sketch,
    d: &Draft,
    drag: ArrowDrag,
    to: cadrs_sketch::Vec2,
    px: f64,
) -> Option<Draft> {
    use cadrs_sketch::pattern::{axis_unit, center_pos, drag_step, dragged_angle, dragged_spacing};
    let kind = d.shown_kind();
    let mut next = d.clone();
    let v = match drag.field {
        PatternField::Spacing { second } => {
            let axis = axis_unit(s, &kind, second)?;
            let step = drag_step(DRAG_PX * px);
            if drag.turns_on {
                // From the seed to the pointer: the first copy lands under it.
                let seed = Seed::of(s, &d.curves, &d.points)?;
                let v = dragged_spacing(0.0, axis, seed.at, to, step)?;
                next.second.count = next.second.count.max(2);
                v
            } else {
                dragged_spacing(drag.start, axis, drag.from, to, step)?
            }
        }
        PatternField::Angle => {
            let center = center_pos(s, &kind)?;
            // (The same few pixels, as an angle at the handle's distance.)
            let r = drag.from.distance(center).max(1e-9);
            let step = drag_step((DRAG_PX * px / r).to_degrees());
            dragged_angle(drag.start, drag.turned, step)?
        }
        PatternField::Count { .. } => return None,
    };
    next.set_field(drag.field, v);
    next.kind().validate(s).is_ok().then_some(next)
}

/// Presses, drags and releases on the arrows.
#[allow(clippy::too_many_arguments)]
fn arrow_pointer(
    mut inputs: MessageReader<PointerInput>,
    hover_map: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    screen: Res<SketchScreen>,
    overlay: Res<crate::sketch_glyphs::SketchOverlay>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    mut state: ResMut<PatternTool>,
) {
    let (Some(map), Some(sketch)) = (
        screen.active,
        session_sketch(session.as_deref(), doc.as_deref()),
    ) else {
        inputs.clear();
        return;
    };
    if state.draft.is_none() {
        inputs.clear();
        if state.drag.is_some() || state.hot.is_some() {
            state.drag = None;
            state.hot = None;
        }
        return;
    }
    let over = crate::sketch_tools::over_viewport(&hover_map, &q_area);
    let px = 1.0 / map.px_per_mm() as f64;
    for input in inputs.read() {
        if input.pointer_id != PointerId::Mouse {
            continue;
        }
        let pos = input.location.position;
        match input.action {
            PointerAction::Press(PointerButton::Primary) => {
                let drag = over
                    .then(|| arrow_at(&overlay, pos))
                    .flatten()
                    .and_then(|field| {
                        ArrowDrag::new(state.draft.as_ref()?, field, map.to_sketch(pos)?)
                    });
                if state.drag != drag {
                    state.drag = drag;
                }
            }
            PointerAction::Move { .. } => match state.drag {
                Some(mut drag) => {
                    let next = map
                        .to_sketch(pos)
                        .zip(state.draft.as_ref())
                        .and_then(|(to, d)| {
                            drag.moved(sketch, d, to);
                            dragged(sketch, d, drag, to, px)
                        });
                    state.drag = Some(drag);
                    if let Some(next) = next
                        && state.draft.as_ref() != Some(&next)
                    {
                        state.draft = Some(next);
                    }
                }
                None => {
                    let hot = over.then(|| arrow_at(&overlay, pos)).flatten();
                    if state.hot != hot {
                        state.hot = hot;
                    }
                }
            },
            PointerAction::Release(PointerButton::Primary) if state.drag.is_some() => {
                state.drag = None;
            }
            _ => {}
        }
    }
}

/// Keeps an unused second direction off the first's line ([`Draft::settle_second`]).
fn settle_second(
    mut state: ResMut<PatternTool>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
) {
    let Some(sketch) = session_sketch(session.as_deref(), doc.as_deref()) else {
        return;
    };
    let settled = state.draft.as_ref().and_then(|d| {
        let mut d = d.clone();
        d.settle_second(sketch).then_some(d)
    });
    if settled.is_some() {
        state.draft = settled;
    }
}

/// An arrow's entity.
#[derive(Component)]
struct ArrowNode(PatternField);

fn arrow_name(field: PatternField) -> &'static str {
    match field {
        PatternField::Spacing { second: true } => "sketch-pattern-arrow-2",
        PatternField::Angle => "sketch-pattern-arrow-angle",
        _ => "sketch-pattern-arrow",
    }
}

/// Keeps one manipulator arrow per [`DraftArrow`].
fn sync_arrows(
    state: Res<PatternTool>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    screen: Res<SketchScreen>,
    mut q: Query<(Entity, &ArrowNode, &mut crate::manipulator::Arrow3d)>,
    mut commands: Commands,
) {
    let want: Vec<(DraftArrow, crate::manipulator::Arrow3d)> = match (
        state.draft.as_ref(),
        screen.active,
        session_sketch(session.as_deref(), doc.as_deref()),
    ) {
        (Some(d), Some(map), Some(sketch)) => {
            let frame = map.plane.frame();
            arrows(sketch, d, 1.0 / map.px_per_mm() as f64)
                .into_iter()
                .map(|a| {
                    let base = world(&frame, a.base);
                    let hot = state.hot == Some(a.field)
                        || state.drag.is_some_and(|g| g.field == a.field);
                    let arrow = crate::manipulator::Arrow3d {
                        base,
                        dir: world(&frame, a.base + a.dir) - base,
                        length_px: ARROW_PX,
                        hot,
                    };
                    (a, arrow)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    let mut have = Vec::new();
    for (e, node, mut arrow) in &mut q {
        match want.iter().find(|(a, _)| a.field == node.0) {
            Some((_, w)) => {
                have.push(node.0);
                arrow.set_if_neq(*w);
            }
            None => commands.entity(e).try_despawn(),
        }
    }
    for (a, w) in want {
        if !have.contains(&a.field) {
            commands.spawn((
                crate::manipulator::arrow(arrow_name(a.field), w),
                ArrowNode(a.field),
                DespawnOnExit(AppState::Document),
            ));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The preview

/// What the preview last drew, so it is worked out again only when the draft or the sketch
/// changes.
#[derive(Default)]
struct PreviewCache {
    key: Option<(Draft, usize, usize)>,
    lines: Vec<Vec<cadrs_sketch::Vec2>>,
}

/// The copies the draft makes: the pattern applied to a copy of the sketch.
pub fn preview(s: &Sketch, d: &Draft) -> Vec<Vec<cadrs_sketch::Vec2>> {
    let Some(op) = d.op() else {
        return Vec::new();
    };
    let mut copy = s.clone();
    if op.apply(&mut copy).is_err() {
        return Vec::new();
    }
    let id = match op {
        SketchOp::EditPattern { id, .. } => Some(id),
        SketchOp::AddPattern { .. } => copy.patterns.keys().find(|k| !s.patterns.contains_key(*k)),
        _ => None,
    };
    let Some(p) = id.and_then(|id| copy.patterns.get(id)) else {
        return Vec::new();
    };
    let mut out: Vec<Vec<cadrs_sketch::Vec2>> =
        p.copies().map(|c| curve_polyline(&copy, c)).collect();
    // Lone points: a small cross each.
    for i in &p.instances {
        for q in &i.points {
            if let Some(pt) = copy.points.get(*q) {
                let c = pt.pos;
                let r = 0.6;
                out.push(vec![
                    c + cadrs_sketch::Vec2::new(-r, 0.0),
                    c + cadrs_sketch::Vec2::new(r, 0.0),
                ]);
                out.push(vec![
                    c + cadrs_sketch::Vec2::new(0.0, -r),
                    c + cadrs_sketch::Vec2::new(0.0, r),
                ]);
            }
        }
    }
    out
}

fn draw_preview(
    state: Res<PatternTool>,
    session: Option<Res<SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    screen: Res<SketchScreen>,
    mut cache: Local<PreviewCache>,
    mut gizmos: Gizmos<SketchRubberGizmos>,
) {
    let (Some(d), Some(map), Some(sketch)) = (
        state.draft.as_ref(),
        screen.active,
        session_sketch(session.as_deref(), doc.as_deref()),
    ) else {
        cache.key = None;
        return;
    };
    let key = (d.clone(), sketch.points.len(), sketch.curves.len());
    if cache.key.as_ref() != Some(&key) {
        cache.lines = preview(sketch, d);
        cache.key = Some(key);
    }
    let frame = map.plane.frame();
    let color = Color::srgb_u8(0x44, 0x9c, 0xcd);
    for l in &cache.lines {
        gizmos.linestrip(l.iter().map(|p| world(&frame, *p)), color);
    }
}

fn world(frame: &PlaneFrame, p: cadrs_sketch::Vec2) -> Vec3 {
    let w = frame.to_world(p);
    Vec3::new(w[0] as f32, w[1] as f32, w[2] as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_sketch::Vec2;

    /// #346: the dialog's arrows. One for each direction's distance, the second direction's
    /// even at a count of 1; dragging one changes the draft's distance (rounded to the drag's
    /// step, negative back through the seed, the last one kept where it would be nothing), and
    /// a count typed on the sketch turns the second direction on.
    #[test]
    fn the_arrows_drag_the_drafts_distances() {
        let mut s = Sketch::new();
        SketchOp::AddCircle {
            center: Vec2::new(10.0, 20.0),
            radius: 2.0,
            construction: false,
        }
        .apply(&mut s)
        .unwrap();
        let hole = s.curves.keys().next().unwrap();
        let mut d = Draft::new(&s, false, vec![hole], vec![]);
        d.first.spacing = 10.0;
        let px = 0.1;
        let first = PatternField::Spacing { second: false };
        let second = PatternField::Spacing { second: true };
        let a = arrows(&s, &d, px);
        assert_eq!(
            a.iter().map(|a| a.field).collect::<Vec<_>>(),
            [first, second]
        );
        // Beyond the first neighbour (at 20), along X; the second at the seed, along Y.
        assert!(
            a[0].base.distance(Vec2::new(22.8, 20.0)) < 1e-9,
            "{:?}",
            a[0]
        );
        assert_eq!(a[0].dir, Vec2::new(1.0, 0.0));
        assert!(
            a[1].base.distance(Vec2::new(10.0, 22.8)) < 1e-9,
            "{:?}",
            a[1]
        );
        // The numbers shown: both counts (the second 1×) and the first distance.
        assert_eq!(
            d.shown_kind().fields(),
            [
                PatternField::Count { second: false },
                first,
                PatternField::Count { second: true }
            ]
        );
        // 5 mm along: 15 mm (the step is 0.5 mm at this zoom: 4 px are 0.4 mm).
        let drag = ArrowDrag::new(&d, first, Vec2::new(24.0, 20.0)).unwrap();
        assert_eq!((drag.start, drag.turns_on), (10.0, false));
        let next = dragged(&s, &d, drag, Vec2::new(29.1, 23.0), px).unwrap();
        assert_eq!(next.first.spacing, 15.0);
        assert_eq!(next.second, d.second);
        // Back through the seed: the other side. Onto it: nothing changes.
        let back = dragged(&s, &d, drag, Vec2::new(2.0, 20.0), px).unwrap();
        assert_eq!(back.first.spacing, -12.0);
        assert_eq!(arrows(&s, &back, px)[0].dir, Vec2::new(-1.0, 0.0));
        assert!(dragged(&s, &d, drag, Vec2::new(14.0, 20.0), px).is_none());
        // The second direction's arrow, dragged while it has one instance, turns the direction
        // on: two instances, the copy where the pointer is (8 mm up from the hole at y = 20).
        let drag2 = ArrowDrag::new(&d, second, Vec2::new(10.0, 24.0)).unwrap();
        assert!(drag2.turns_on);
        let up = dragged(&s, &d, drag2, Vec2::new(11.0, 28.1), px).unwrap();
        assert_eq!((up.second.count, up.second.spacing), (2, 8.0));
        assert_eq!(preview(&s, &up).len(), 5);
        assert!(matches!(
            up.kind(),
            PatternKind::Linear {
                second: Some(Direction { count: 2, .. }),
                ..
            }
        ));
        // Back onto the seed: nothing changes (whatever it had stays).
        assert!(dragged(&s, &up, drag2, Vec2::new(10.0, 20.1), px).is_none());
        // Once on, its arrow drags the distance like the first's.
        let drag2 = ArrowDrag::new(&up, second, Vec2::new(10.0, 32.0)).unwrap();
        assert!(!drag2.turns_on);
        let more = dragged(&s, &up, drag2, Vec2::new(10.0, 34.0), px).unwrap();
        assert_eq!((more.second.count, more.second.spacing), (2, 10.0));

        // An unused second direction along the first moves across it; one in use stays.
        let mut y = d.clone();
        y.first.axis = CurveRef::YAxis;
        assert!(y.settle_second(&s));
        assert_eq!(y.second.axis, CurveRef::XAxis);
        assert!(!y.settle_second(&s));
        let a = arrows(&s, &y, px);
        assert_eq!(
            (a[0].dir, a[1].dir),
            (Vec2::new(0.0, 1.0), Vec2::new(1.0, 0.0))
        );
        let mut both = d.clone();
        both.first.axis = CurveRef::YAxis;
        both.second.count = 2;
        assert!(!both.settle_second(&s));
        assert_eq!(both.second.axis, CurveRef::YAxis);

        // Circular: one arrow, dragged round the centre (the origin), move by move.
        let mut c = Draft::new(&s, true, vec![hole], vec![]);
        c.count = 4;
        c.angle = 30.0;
        let a = arrows(&s, &c, px);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].field, PatternField::Angle);
        let on = |deg: f64| Vec2::from_angle(deg.to_radians()) * 30.0;
        let mut turn = ArrowDrag::new(&c, PatternField::Angle, on(30.0)).unwrap();
        // 185° on, past half a turn: 215°, not -145°.
        let mut last = None;
        for k in 1..=37 {
            let to = on(30.0 + 5.0 * k as f64);
            turn.moved(&s, &c, to);
            last = dragged(&s, &c, turn, to, px);
        }
        let next = last.unwrap();
        assert!((next.angle - 215.0).abs() < 1e-9, "{}", next.angle);
        // All the way back to nothing: refused.
        let mut back = ArrowDrag::new(&c, PatternField::Angle, on(30.0)).unwrap();
        back.moved(&s, &c, on(0.0));
        assert!(dragged(&s, &c, back, on(0.0), px).is_none());
    }

    /// #346: the dialog's draft makes one AddPattern of what was selected, and on a pattern
    /// it edits (or, at a count of 1, deletes) that pattern.
    #[test]
    fn the_draft_makes_edits_and_deletes_patterns() {
        let mut s = Sketch::new();
        SketchOp::AddCircle {
            center: Vec2::new(5.0, 0.0),
            radius: 2.0,
            construction: false,
        }
        .apply(&mut s)
        .unwrap();
        let hole = s.curves.keys().next().unwrap();
        let mut d = Draft::new(&s, false, vec![hole], vec![]);
        // Spaced to clear the seed (4 mm across).
        assert_eq!(d.first.spacing, 6.0);
        assert_eq!(d.first.axis, CurveRef::XAxis);
        assert_eq!(preview(&s, &d).len(), 2);
        d.second.count = 2;
        assert_eq!(preview(&s, &d).len(), 5);
        let op = d.op().unwrap();
        assert!(matches!(op, SketchOp::AddPattern { .. }));
        op.apply(&mut s).unwrap();
        assert_eq!(s.curves.len(), 6);

        // On the pattern: its own values, and edits.
        let id = s.patterns.keys().next().unwrap();
        let mut e = Draft::of_pattern(&s, id).unwrap();
        assert_eq!(e.first.count, 3);
        assert_eq!(e.second.count, 2);
        e.first.count = 2;
        let op = e.op().unwrap();
        assert!(matches!(op, SketchOp::EditPattern { .. }));
        op.apply(&mut s).unwrap();
        assert_eq!(s.curves.len(), 4);
        e.first.count = 1;
        e.second.count = 1;
        let op = e.op().unwrap();
        assert!(matches!(op, SketchOp::DeletePattern { .. }));
        op.apply(&mut s).unwrap();
        assert_eq!(s.curves.len(), 1);
        assert!(s.patterns.is_empty());

        // Circular round a circle's centre.
        assert_eq!(
            center_of(&s, SketchEntity::Curve(hole)),
            Some(PointRef::Point(match s.curves[hole].kind {
                CurveKind::Circle { center, .. } => center,
                _ => unreachable!(),
            }))
        );
        let mut c = Draft::new(&s, true, vec![hole], vec![]);
        c.count = 4;
        assert_eq!(preview(&s, &c).len(), 3);
        // Nothing to pattern: no ✓.
        let empty = Draft::new(&s, true, vec![], vec![]);
        assert!(empty.op().is_none());
    }

    /// #346: Centered and Equal spacing are off and on in a new draft (the pattern starts at
    /// the seed, the angle is the whole span), go into the pattern, and come back when the
    /// dialog opens on it.
    #[test]
    fn the_draft_keeps_its_options() {
        let mut s = Sketch::new();
        SketchOp::AddCircle {
            center: Vec2::new(10.0, 0.0),
            radius: 2.0,
            construction: false,
        }
        .apply(&mut s)
        .unwrap();
        let hole = s.curves.keys().next().unwrap();
        let mut d = Draft::new(&s, false, vec![hole], vec![]);
        assert!(!d.first.centered && !d.second.centered && d.equal_spacing);
        d.first.centered = true;
        d.op().unwrap().apply(&mut s).unwrap();
        let id = s.patterns.keys().next().unwrap();
        assert_eq!(s.patterns[id].kind.seed(), (1, 0));
        assert!(Draft::of_pattern(&s, id).unwrap().first.centered);
        SketchOp::DeletePattern { id }.apply(&mut s).unwrap();

        // Clearing Equal spacing keeps the pattern and restates its angle: 3 round the circle
        // is 120° each, 4 over 30° is 10° each; ticking it again gives the span back.
        let mut c = Draft::new(&s, true, vec![hole], vec![]);
        assert_eq!((c.count, c.angle), (3, 360.0));
        let before = preview(&s, &c);
        c.set_equal_spacing(false);
        assert_eq!(c.angle, 120.0);
        assert_eq!(preview(&s, &c).len(), before.len());
        assert!(c.kind().validate(&s).is_ok());
        c.set_equal_spacing(true);
        assert_eq!(c.angle, 360.0);
        c.count = 4;
        c.angle = 30.0;
        c.set_equal_spacing(false);
        assert_eq!(c.angle, 10.0);
        c.set_equal_spacing(true);
        assert_eq!(c.angle, 30.0);
        c.set_equal_spacing(false);
        c.angle = 30.0;
        c.op().unwrap().apply(&mut s).unwrap();
        let id = s.patterns.keys().next().unwrap();
        let back = Draft::of_pattern(&s, id).unwrap();
        assert!(back.circular && !back.equal_spacing);
        assert_eq!(back.kind(), s.patterns[id].kind);

        // Rotate instances is on for a new pattern, and cleared it stays cleared when the
        // pattern is opened again.
        assert!(back.rotate);
        let mut k = back;
        k.rotate = false;
        k.op().unwrap().apply(&mut s).unwrap();
        let again = Draft::of_pattern(&s, id).unwrap();
        assert!(!again.rotate);
        assert_eq!(again.kind(), s.patterns[id].kind);
    }
}
