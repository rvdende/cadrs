//! Dragging instances under their mates (P3B.3, `intro-to-assemblies.md` A16.4, X6):
//!
//! - **Drag in the view**: press on an instance (not on the triad) and move: the point under the
//!   pointer follows the pointer in the plane facing the viewer through it, as far as the mates
//!   and limits allow ([`cadrs_core::assembly::solver::drag`]): a slider slides and stops at its
//!   limit, a revolute turns, a fully constrained or fixed instance stays. Other instances follow
//!   where their mates make them. Releasing records one undo step ("Drag instance").
//! - **Triad drags** (A16.4: "the triad gives precise, value-driven drags") go through
//!   [`constrained_many`]: the triad asks for a placement, the mates decide what of it happens. An
//!   instance with no mates takes the placement exactly.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::{PointerAction, PointerButton, PointerId, PointerInput};
use bevy::prelude::*;
use cadrs_core::ElementId;
use cadrs_core::assembly::commands::MoveInstances;
use cadrs_core::assembly::solver::Pull;
use cadrs_core::assembly::{Assembly, InstanceId, Pose};

use crate::parts::PartCache;
use crate::viewport::{ViewportArea, ViewportRect, ViewportView, pointer_over_viewport};
use crate::{ActiveDocument, AppState};

pub struct DragPlugin;

impl Plugin for DragPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<InstanceDrag>()
            .add_systems(
                Update,
                instance_drag
                    .after(super::triad::TriadSet)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(OnExit(AppState::Document), |mut d: ResMut<InstanceDrag>| {
                *d = InstanceDrag::default()
            });
    }
}

/// A drag in the view: the press, then the drag itself.
#[derive(Resource, Default)]
pub struct InstanceDrag {
    press: Option<Press>,
    active: Option<Active>,
}

impl InstanceDrag {
    pub fn dragging(&self) -> bool {
        self.active.is_some()
    }
}

struct Press {
    instance: InstanceId,
    targets: Vec<InstanceId>,
    /// The grabbed point, in the instance's coordinates and in the assembly's.
    local: [f64; 3],
    hit: Vec3,
    at: Vec2,
}

struct Active {
    instance: InstanceId,
    targets: Vec<InstanceId>,
    local: [f64; 3],
    hit: Vec3,
    element: ElementId,
    /// The dragged assembly (the last frame's placements) and the document's.
    model: Assembly,
    base: Assembly,
    solids: HashMap<InstanceId, Arc<cadrs_core::Solid>>,
    /// The rigid subassemblies the drag poses (a part inside one dragged): flexible for the
    /// drag, and made flexible with the move ([`posed_subassemblies`]).
    flexed: Vec<InstanceId>,
}

/// The rigid subassembly instances that dragging `dragged` poses: those a dragged part is
/// inside of, whose own assembly has mates to move along. (A robot of a grid of them is a
/// rigid subassembly: dragging its arm turns the arm about its joint, as it would in the
/// robot's own tab, rather than the whole robot about the pointer.)
fn posed_subassemblies(
    doc: &ActiveDocument,
    model: &Assembly,
    dragged: &[InstanceId],
) -> Vec<InstanceId> {
    let mut out = Vec::new();
    for id in dragged {
        let Some(top) = super::top_of(doc, *id).filter(|t| t != id) else {
            continue;
        };
        let Some(inst) = model.instance(top) else {
            continue;
        };
        if inst.flexible || out.contains(&top) {
            continue;
        }
        let cadrs_core::assembly::InstanceSource::Assembly { element } = &inst.source else {
            continue;
        };
        let has_mates = doc
            .doc
            .element(*element)
            .and_then(|e| e.assembly_model())
            .is_some_and(|a| !a.mates.is_empty());
        if has_mates {
            out.push(top);
        }
    }
    out
}

/// Whether `instance` is held by any mate or group (else it moves freely).
fn is_mated(model: &Assembly, instance: InstanceId) -> bool {
    model
        .mates
        .iter()
        .any(|f| !f.suppressed && f.involves(instance))
}

/// Resolve selected tree rows and geometry picks to solver occurrences. A parent row moves
/// all its leaves; an expanded child row moves that occurrence. Dragging an unselected part
/// still moves only that part. Preserve document order and remove overlapping selections.
fn movement_targets(
    doc: &ActiveDocument,
    selection: &crate::viewport::Selection,
    grabbed: InstanceId,
) -> Vec<InstanceId> {
    let Some(asm) = doc.active_element().and_then(|e| e.assembly_model()) else {
        return Vec::new();
    };
    // The occurrences that can be among them: those of the grabbed instance and of the
    // selected ones, not every one of the assembly (a million, for the drag of one).
    let picked: Vec<cadrs_core::PartId> = selection.0.iter().filter_map(|p| p.part()).collect();
    let occurrences = if let Some(top) = super::top_of(doc, grabbed) {
        let mut places: Vec<usize> = picked
            .iter()
            .map(|p| InstanceId::of_part(*p))
            .chain([top])
            .filter_map(|id| asm.instances.place_of(id))
            .collect();
        places.sort_unstable();
        places.dedup();
        let some = Assembly {
            instances: places
                .into_iter()
                .filter_map(|at| asm.instances.get(at).cloned())
                .collect(),
            ..Default::default()
        };
        cadrs_core::assembly::structure::occurrences(&doc.doc, &some)
    } else {
        cadrs_core::assembly::structure::occurrences(&doc.doc, asm)
    };
    let selected: Vec<InstanceId> = occurrences
        .iter()
        .filter(|o| {
            selection
                .0
                .iter()
                .filter_map(|p| p.part())
                .any(|p| p == o.view_part || p == o.top.part_id())
        })
        .map(|o| o.id)
        .collect();
    let in_selection = occurrences
        .iter()
        .any(|o| selected.contains(&o.id) && (o.id == grabbed || o.top == grabbed));
    if in_selection {
        selected
    } else {
        occurrences
            .iter()
            .filter(|o| o.id == grabbed || o.top == grabbed)
            .map(|o| o.id)
            .collect()
    }
}

/// Solve one shared transform for all targets, so free parts keep their relative placements
/// and mated parts are solved together rather than overwriting each other's previews.
fn constrained_many(
    model: &Assembly,
    solids: &HashMap<InstanceId, Arc<cadrs_core::Solid>>,
    desired: &[(InstanceId, Pose)],
    anchor: [f64; 3],
) -> Vec<(InstanceId, Pose)> {
    let mut pulls = Vec::new();
    let mut free = Vec::new();
    for &(instance, want) in desired {
        let Some(i) = model.instance(instance).filter(|i| !i.fixed) else {
            continue;
        };
        if !is_mated(model, instance) {
            if i.pose != want {
                free.push((instance, want));
            }
            continue;
        }
        let c = i.pose.inverse().apply(anchor);
        for d in [[0.0, 0.0, 0.0], [25.0, 0.0, 0.0], [0.0, 25.0, 0.0]] {
            let point = [c[0] + d[0], c[1] + d[1], c[2] + d[2]];
            pulls.push(Pull {
                view: None,
                instance,
                point,
                target: want.apply(point),
            });
        }
    }
    let mut poses = if pulls.is_empty() {
        Vec::new()
    } else {
        cadrs_core::assembly::drag(model, solids, &pulls).changed(model)
    };
    for (id, pose) in free {
        if let Some((_, p)) = poses.iter_mut().find(|(i, _)| *i == id) {
            *p = pose;
        } else {
            poses.push((id, pose));
        }
    }
    poses
}

/// The requested placement defines a world transform, also applied to every selected target.
fn selection_motion(
    doc: &ActiveDocument,
    selection: &crate::viewport::Selection,
    model: &Assembly,
    solids: &HashMap<InstanceId, Arc<cadrs_core::Solid>>,
    instance: InstanceId,
    desired: Pose,
    anchor: [f64; 3],
) -> (Vec<(InstanceId, Pose)>, Option<Pose>) {
    let targets = movement_targets(doc, selection, instance);
    let from = doc
        .active_element()
        .and_then(|e| e.assembly_model()?.instance(instance))
        .map(|i| i.pose)
        .or_else(|| model.instance(instance).map(|i| i.pose));
    let Some(from) = from else {
        return (Vec::new(), None);
    };
    let delta = from.inverse().then(&desired);
    let wants: Vec<_> = targets
        .iter()
        .filter_map(|id| model.instance(*id).map(|i| (*id, i.pose.then(&delta))))
        .collect();
    let poses = constrained_many(model, solids, &wants, anchor);
    // Convert the representative occurrence's solved placement back to the widget's frame.
    let own = model
        .instance(instance)
        .filter(|i| targets.contains(&i.id))
        .or_else(|| targets.first().and_then(|id| model.instance(*id)))
        .map(|i| {
            let relative = i.pose.then(&from.inverse());
            let solved = poses
                .iter()
                .find(|(id, _)| *id == i.id)
                .map_or(i.pose, |(_, p)| *p);
            relative.inverse().then(&solved)
        });
    (poses, own)
}

/// A triad drag in progress: the placements `desired` leads to, shown as a preview. Returns the
/// dragged instance's placement as solved.
pub fn preview_move(
    world: &mut World,
    instance: InstanceId,
    desired: Pose,
    anchor: [f64; 3],
    selection: &crate::viewport::Selection,
) -> Option<Pose> {
    let (model, solids) = super::mate_dialog::model_and_solids(world)?;
    let doc = world.resource::<ActiveDocument>();
    let (poses, own) = selection_motion(doc, selection, &model, &solids, instance, desired, anchor);
    world.resource_mut::<super::AssemblyParts>().preview = poses.into_iter().collect();
    own
}

/// Moves `instance` toward `desired` within its mates, as one undo step labelled `label`.
pub fn commit_move(
    world: &mut World,
    element: ElementId,
    instance: InstanceId,
    desired: Pose,
    anchor: [f64; 3],
    label: &str,
) {
    let selection = world.resource::<crate::viewport::Selection>().clone();
    commit_move_for(world, element, instance, desired, anchor, label, &selection);
}

pub(super) fn commit_move_for(
    world: &mut World,
    element: ElementId,
    instance: InstanceId,
    desired: Pose,
    anchor: [f64; 3],
    label: &str,
    selection: &crate::viewport::Selection,
) {
    if world
        .get_resource::<ActiveDocument>()
        .and_then(super::active_assembly)
        != Some(element)
    {
        return;
    }
    let Some((model, solids)) = super::mate_dialog::model_and_solids(world) else {
        return;
    };
    let doc = world.resource::<ActiveDocument>();
    let (poses, _) = selection_motion(doc, selection, &model, &solids, instance, desired, anchor);
    world.resource_mut::<super::AssemblyParts>().preview.clear();
    if !poses.is_empty() {
        super::run(
            world,
            &MoveInstances {
                element,
                poses,
                label: label.into(),
            },
        );
    }
}

/// Presses, drags and releases instances in the view.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn instance_drag(
    mut inputs: MessageReader<PointerInput>,
    doc: Option<Res<ActiveDocument>>,
    cache: Res<PartCache>,
    selection: Res<crate::viewport::Selection>,
    view: Res<ViewportView>,
    rect: Res<ViewportRect>,
    hover: Res<HoverMap>,
    q_area: Query<Entity, With<ViewportArea>>,
    triad: Res<super::triad::Triad>,
    mut parts: ResMut<super::AssemblyParts>,
    mut grab: ResMut<super::ViewportGrab>,
    busy: (
        Option<Res<super::mate_dialog::MateSession>>,
        Option<Res<super::group_dialog::GroupSession>>,
        Option<Res<super::insert::InsertSession>>,
        Option<Res<super::animate::Playback>>,
        Option<Res<super::connector_tool::ConnectorSession>>,
        Res<super::explode::ExplodeUi>,
        // A board's layout edited in context takes the presses (`cadrs_app_eda`'s `board_in_studio`).
        Res<crate::eda_area::Eda2d>,
        Res<crate::section_view::SectionViews>,
    ),
    mut state: ResMut<InstanceDrag>,
    mut commands: Commands,
) {
    let Some(doc) = doc else {
        inputs.clear();
        return;
    };
    let Some(element) = super::active_assembly(&doc) else {
        inputs.clear();
        // (Only written when set: not an assembly tab every frame.)
        if state.press.is_some() || state.active.is_some() {
            *state = InstanceDrag::default();
        }
        if !parts.preview.is_empty() {
            parts.preview.clear();
        }
        return;
    };
    if state.active.as_ref().is_some_and(|a| a.element != element) {
        *state = InstanceDrag::default();
        parts.preview.clear();
    }
    let over = pointer_over_viewport(&hover, &q_area);
    // P3B.8: while an exploded view is edited, a press is the explode triad's.
    let blocked = busy.0.is_some()
        || busy.1.is_some()
        || busy.2.is_some()
        || busy.3.is_some()
        || busy.4.is_some()
        || busy.5.editing()
        || busy.6.plane().is_some();
    // Section-plane picking and dragging must never start or finish a part move.
    if busy.7.dialog.is_some() {
        inputs.clear();
        if state.press.is_some() || state.active.is_some() {
            *state = InstanceDrag::default();
            parts.preview.clear();
            grab.0 = false;
        }
        return;
    }
    let mut last_move: Option<Vec2> = None;
    let mut finish = None;
    for input in inputs.read() {
        if input.pointer_id != PointerId::Mouse {
            continue;
        }
        let pos = input.location.position;
        match input.action {
            PointerAction::Press(PointerButton::Primary) => {
                state.press = None;
                state.active = None;
                if !over || blocked || triad.dragging() || triad.hover.is_some() {
                    continue;
                }
                let Some((part, _, t)) =
                    crate::parts::pick_face(&cache, &view.view, rect.offset(pos))
                else {
                    continue;
                };
                // The part's occurrence (a part inside a subassembly, P3B.4).
                let instance = super::occurrence_of(part);
                let Some(inst) = super::flat_instance(&doc, instance) else {
                    continue;
                };
                if inst.fixed {
                    continue;
                }
                let (o, d) = view.view.ray(rect.offset(pos));
                let hit = o + d * t;
                let local = inst
                    .pose
                    .inverse()
                    .apply([hit.x as f64, hit.y as f64, hit.z as f64]);
                let targets = movement_targets(&doc, &selection, instance);
                state.press = Some(Press {
                    instance,
                    targets,
                    local,
                    hit,
                    at: pos,
                });
            }
            PointerAction::Move { .. } if state.press.is_some() || state.active.is_some() => {
                last_move = Some(pos)
            }
            PointerAction::Release(PointerButton::Primary) | PointerAction::Cancel => {
                if state.press.is_none() && state.active.is_none() {
                    continue;
                }
                let cancel = matches!(input.action, PointerAction::Cancel);
                finish = Some(cancel);
                if !cancel && (state.press.is_some() || state.active.is_some()) {
                    last_move = Some(pos);
                }
            }
            _ => {}
        }
    }
    if finish == Some(true) {
        grab.0 = false;
        *state = InstanceDrag::default();
        parts.preview.clear();
        parts.flexed.clear();
        return;
    }
    if let Some(pos) = last_move {
        update_drag(
            &mut state, &doc, element, &view, &rect, &mut parts, &mut grab, pos,
        );
    }
    if finish.is_some() {
        state.press = None;
        parts.preview.clear();
        parts.flexed.clear();
        if let Some(a) = state.active.take()
            && let Some(cmd) = release_command(&doc, &a)
        {
            commands.queue(move |world: &mut World| {
                super::run(world, &*cmd);
            });
        }
    }
}

/// What letting go of the drag `a` does to the document (`None`: nothing moved): the moves,
/// and, with them in one step, the subassemblies it posed made flexible.
fn release_command(doc: &ActiveDocument, a: &Active) -> Option<Box<dyn cadrs_core::Command>> {
    let changed: Vec<_> = a
        .model
        .instances
        .iter()
        .filter(|i| a.base.instance(i.id).is_some_and(|b| b.pose != i.pose))
        .map(|i| (i.id, i.pose))
        .collect();
    // (Parts inside rigid subassemblies as their subassemblies' instances, which the move
    // finds as they are.)
    let changed = top_level_moves(doc, changed, &a.flexed);
    if changed.is_empty() {
        return None;
    }
    let moved = MoveInstances {
        element: a.element,
        poses: changed,
        label: "Drag instances".into(),
    };
    if a.flexed.is_empty() {
        return Some(Box::new(moved));
    }
    // The subassemblies posed made flexible, with the pose: one step.
    Some(Box::new(cadrs_core::command::Batch {
        label: "Pose subassembly".into(),
        scope: cadrs_core::command::Scope::Element(a.element),
        commands: vec![
            Box::new(cadrs_core::assembly::structure::SetSubassemblyFlexible {
                element: a.element,
                instances: a.flexed.clone(),
                flexible: true,
            }),
            Box::new(moved),
        ],
    }))
}

/// The moves `changed` (of occurrences) with each part inside a rigid subassembly as the
/// move of the subassembly's instance that puts it there (the first part of each stands for
/// its subassembly, as [`cadrs_core::assembly::structure::place_in`] takes them): the move
/// then names instances of the assembly itself, and the assembly isn't flattened to find the
/// part. A part of a flexible subassembly is left as it is.
fn top_level_moves(
    doc: &ActiveDocument,
    changed: Vec<(InstanceId, Pose)>,
    flexed: &[InstanceId],
) -> Vec<(InstanceId, Pose)> {
    let Some(model) = doc.active_element().and_then(|e| e.assembly_model()) else {
        return changed;
    };
    let mut out: Vec<(InstanceId, Pose)> = Vec::new();
    let mut done: Vec<InstanceId> = Vec::new();
    for (id, pose) in changed {
        if model.instance(id).is_some() {
            out.push((id, pose));
            continue;
        }
        let top = super::top_of(doc, id)
            .and_then(|t| model.instance(t))
            .filter(|t| !t.flexible && !flexed.contains(&t.id));
        let Some(top) = top else {
            out.push((id, pose));
            continue;
        };
        if done.contains(&top.id) {
            continue;
        }
        let one = Assembly {
            instances: std::iter::once(top.clone()).collect(),
            ..Default::default()
        };
        let Some(o) = cadrs_core::assembly::structure::occurrences(&doc.doc, &one)
            .into_iter()
            .find(|o| o.id == id)
        else {
            out.push((id, pose));
            continue;
        };
        done.push(top.id);
        out.push((top.id, o.in_top.inverse().then(&pose)));
    }
    out
}

/// A drag of `instance` (with `targets`, the occurrences it moves) begun, grabbed at `local` in
/// its coordinates, `hit` in the assembly's: what is solved while it lasts. The rigid
/// subassemblies it poses are flexible for it ([`AssemblyParts::flexed`]).
#[allow(clippy::too_many_arguments)]
fn begin(
    doc: &ActiveDocument,
    element: ElementId,
    instance: InstanceId,
    targets: Vec<InstanceId>,
    local: [f64; 3],
    hit: Vec3,
    parts: &mut super::AssemblyParts,
) -> Option<Active> {
    let mut el_model = doc
        .doc
        .element(element)
        .and_then(|e| e.assembly_model())
        .cloned()?;
    let mut posing: Vec<InstanceId> = targets.clone();
    posing.push(instance);
    let flexed = posed_subassemblies(doc, &el_model, &posing);
    for id in &flexed {
        if let Some(i) = el_model.instance_mut(*id) {
            i.flexible = true;
        }
    }
    parts.flexed.clone_from(&flexed);
    // Only what the dragged instances are tied to is kept for the drag: the rest of the
    // assembly can't move with them, and solving it (and comparing it, every frame) was
    // what a drag cost (issue 400).
    let mut dragged = targets.clone();
    dragged.push(instance);
    // When the dragged are instances of this assembly and its mates name only its own
    // instances, those tied to them are found in the assembly as it is, and only they
    // are flattened: a model of every part at every depth, and its solids, were made to
    // drag one free part.
    // (A part inside a subassembly by the subassembly's instance.)
    let tops: Option<Vec<InstanceId>> = dragged.iter().map(|id| super::top_of(doc, *id)).collect();
    let (near, own) =
        cadrs_core::assembly::solver::coupled_with(&el_model, tops.as_deref().unwrap_or(&[]));
    let direct = own && tops.is_some();
    let from = if direct { &near } else { &el_model };
    let whole = cadrs_core::assembly::structure::solver_model(&doc.doc, from);
    let mut model = cadrs_core::assembly::solver::coupled(&whole, &dragged);
    // A flexible subassembly posed (made so for this drag, or already) keeps its base where
    // it is (the parts fixed in its own tab, whose Fix doesn't hold here): dragging a robot's
    // arm turns the arm, it doesn't tip the robot. (Dragging the base itself moves the whole.)
    let mut posed: Vec<InstanceId> = Vec::new();
    for id in &dragged {
        if let Some(top) = super::top_of(doc, *id).filter(|t| t != id)
            && el_model
                .instance(top)
                .is_some_and(|i| i.flexible && i.source.is_assembly())
            && !posed.contains(&top)
        {
            posed.push(top);
        }
    }
    for top in &posed {
        let Some(inst) = el_model.instance(*top) else {
            continue;
        };
        let one = Assembly {
            instances: std::iter::once(inst.clone()).collect(),
            ..Default::default()
        };
        let occ = cadrs_core::assembly::structure::occurrences(&doc.doc, &one);
        let mut base: Vec<InstanceId> = occ.iter().filter(|o| o.base).map(|o| o.id).collect();
        if base.is_empty() {
            base.extend(occ.first().map(|o| o.id));
        }
        if base.iter().any(|b| dragged.contains(b)) {
            continue;
        }
        for b in base {
            if let Some(i) = model.instance_mut(b) {
                i.fixed = true;
            }
        }
    }
    let solids =
        cadrs_core::assembly::occurrence_solids(&doc.doc, from, |e| parts.build(&doc.doc, e));
    Some(Active {
        instance,
        targets,
        local,
        hit,
        element,
        base: model.clone(),
        model,
        solids,
        flexed,
    })
}

/// One frame of the drag `a`: the grabbed point pulled to `target` (measured across `view`, the
/// direction the viewer looks along, when given), what moves moved in `a.model`. `false` when
/// the solve diverged: the frame is dropped, the instances stay where the last one left them
/// (#191).
fn pull_to(a: &mut Active, target: Vec3, view: Option<[f64; 3]>) -> bool {
    let pull = Pull {
        view,
        instance: a.instance,
        point: a.local,
        target: [target.x as f64, target.y as f64, target.z as f64],
    };
    let changed = if a.targets.len() > 1 {
        let delta = Pose::translation([
            (target.x - a.hit.x) as f64,
            (target.y - a.hit.y) as f64,
            (target.z - a.hit.z) as f64,
        ]);
        let desired: Vec<_> = a
            .targets
            .iter()
            .filter_map(|id| a.base.instance(*id).map(|i| (*id, i.pose.then(&delta))))
            .collect();
        constrained_many(
            &a.model,
            &a.solids,
            &desired,
            [a.hit.x as f64, a.hit.y as f64, a.hit.z as f64],
        )
    } else {
        cadrs_core::assembly::drag(&a.model, &a.solids, &[pull]).changed(&a.model)
    };
    if changed.iter().any(|(_, p)| !p.is_finite()) {
        return false;
    }
    for (id, p) in &changed {
        if let Some(i) = a.model.instance_mut(*id) {
            i.pose = *p;
        }
    }
    true
}

/// What [`drag_through`] did: each step's reach, and how far letting go moved things from
/// where the last step drew them.
#[derive(Debug, Clone, Default)]
pub struct DragReport {
    /// Each step: where the grabbed point got to, how far that is from where it was pulled,
    /// and how far the instances held still (fixed, a posed subassembly's base) moved.
    pub steps: Vec<([f64; 3], f64, f64)>,
    /// How many occurrences the drag moved.
    pub moved: usize,
    /// The rigid subassembly instances it posed (made flexible).
    pub flexed: Vec<InstanceId>,
    /// After letting go: the furthest a moved part (a point 100 mm about its origin) is from
    /// where the last step drew it.
    pub release_jump_mm: f64,
}

/// A drag in the active assembly `element` as the pointer does one, without a pointer (the
/// MCP server's `drag_part`): the occurrence `instance` grabbed at `grab` (its origin when
/// `None`), the point pulled along a straight line to `to` in `steps`, then let go (one undo
/// step). The pull is in 3D, not across a view.
pub fn drag_through(
    world: &mut World,
    element: ElementId,
    instance: InstanceId,
    grab: Option<[f64; 3]>,
    to: [f64; 3],
    steps: u32,
) -> Result<DragReport, String> {
    let dist = |a: [f64; 3], b: [f64; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    // How far apart two placements put a part: its origin and points 100 mm along its axes.
    let apart = |a: &Pose, b: &Pose| {
        [
            [0.0; 3],
            [100.0, 0.0, 0.0],
            [0.0, 100.0, 0.0],
            [0.0, 0.0, 100.0],
        ]
        .iter()
        .map(|q| dist(a.apply(*q), b.apply(*q)))
        .fold(0.0f64, f64::max)
    };
    let (mut a, cmd) = world.resource_scope(
        |world, mut parts: Mut<super::AssemblyParts>| -> Result<_, String> {
            let doc = world
                .get_resource::<ActiveDocument>()
                .ok_or("no document is open")?;
            if super::active_assembly(doc) != Some(element) {
                return Err("open the assembly's tab first (open_tab)".into());
            }
            let inst = super::flat_instance(doc, instance).ok_or("no such part")?;
            if inst.fixed {
                return Err("the part is fixed".into());
            }
            let hit = grab.unwrap_or(inst.pose.translation);
            let local = inst.pose.inverse().apply(hit);
            let targets = movement_targets(doc, &crate::viewport::Selection::default(), instance);
            let hit_v = Vec3::new(hit[0] as f32, hit[1] as f32, hit[2] as f32);
            let mut a = begin(doc, element, instance, targets, local, hit_v, &mut parts)
                .ok_or("the drag could not begin")?;
            let mut report = DragReport {
                flexed: a.flexed.clone(),
                ..Default::default()
            };
            let n = steps.max(1);
            for k in 1..=n {
                let t = k as f64 / n as f64;
                let want = [
                    hit[0] + (to[0] - hit[0]) * t,
                    hit[1] + (to[1] - hit[1]) * t,
                    hit[2] + (to[2] - hit[2]) * t,
                ];
                pull_to(
                    &mut a,
                    Vec3::new(want[0] as f32, want[1] as f32, want[2] as f32),
                    None,
                );
                let at = a
                    .model
                    .instance(instance)
                    .map_or(hit, |i| i.pose.apply(local));
                let held = a
                    .model
                    .instances
                    .iter()
                    .zip(&a.base.instances)
                    .filter(|(i, _)| i.fixed)
                    .map(|(i, b)| apart(&i.pose, &b.pose))
                    .fold(0.0f64, f64::max);
                report.steps.push((at, dist(at, want), held));
            }
            parts.flexed.clear();
            report.moved = a
                .model
                .instances
                .iter()
                .zip(&a.base.instances)
                .filter(|(i, b)| i.pose != b.pose)
                .count();
            let cmd = release_command(doc, &a);
            Ok(((a, report), cmd))
        },
    )?;
    if let Some(cmd) = cmd {
        let mut doc = world
            .get_resource_mut::<ActiveDocument>()
            .ok_or("no document is open")?;
        doc.execute(&*cmd).map_err(|e| e.to_string())?;
    }
    // Where the document now puts what moved.
    let doc = world
        .get_resource::<ActiveDocument>()
        .ok_or("no document is open")?;
    let model = doc
        .doc
        .element(element)
        .and_then(|e| e.assembly_model())
        .ok_or("not an Assembly")?;
    let mut tops: Vec<InstanceId> = Vec::new();
    for i in a.0.active_moved() {
        if let Some(t) = super::top_of(doc, i)
            && !tops.contains(&t)
        {
            tops.push(t);
        }
    }
    let some = Assembly {
        instances: tops
            .iter()
            .filter_map(|t| model.instance(*t).cloned())
            .collect(),
        ..Default::default()
    };
    let now: HashMap<InstanceId, Pose> =
        cadrs_core::assembly::structure::occurrences(&doc.doc, &some)
            .into_iter()
            .map(|o| (o.id, o.pose))
            .collect();
    a.1.release_jump_mm =
        a.0.model
            .instances
            .iter()
            .filter_map(|i| now.get(&i.id).map(|p| apart(&i.pose, p)))
            .fold(0.0f64, f64::max);
    Ok(a.1)
}

impl Active {
    /// The occurrences the drag has moved.
    fn active_moved(&self) -> Vec<InstanceId> {
        self.model
            .instances
            .iter()
            .zip(&self.base.instances)
            .filter(|(i, b)| i.pose != b.pose)
            .map(|(i, _)| i.id)
            .collect()
    }
}

/// Advance the preview before committing a release, including when move/release events
/// arrive in the same frame. All requested placements are relative to the original poses.
#[allow(clippy::too_many_arguments)]
fn update_drag(
    state: &mut InstanceDrag,
    doc: &ActiveDocument,
    element: ElementId,
    view: &ViewportView,
    rect: &ViewportRect,
    parts: &mut super::AssemblyParts,
    grab: &mut super::ViewportGrab,
    pos: Vec2,
) {
    if state.active.is_none() {
        let Some(p) = state.press.as_ref() else {
            return;
        };
        if p.at.distance(pos) < 4.0 {
            return;
        }
        let Some(active) = begin(
            doc,
            element,
            p.instance,
            p.targets.clone(),
            p.local,
            p.hit,
            parts,
        ) else {
            return;
        };
        grab.0 = true;
        state.active = Some(active);
    }
    let Some(a) = state.active.as_mut() else {
        return;
    };
    // The pointer on the plane facing the viewer through the grabbed point.
    let (o, d) = view.view.ray(rect.offset(pos));
    let n = view.view.back();
    let den = n.dot(d);
    if den.abs() < 1e-6 {
        return;
    }
    let target = o + d * (n.dot(a.hit - o) / den);
    // Measured across the view: the point goes where it looks nearest the pointer.
    let view = Some([n.x as f64, n.y as f64, n.z as f64]);
    if !pull_to(a, target, view) {
        return;
    }
    // (The model and its base hold the same instances in the same order.)
    parts.preview = a
        .model
        .instances
        .iter()
        .zip(&a.base.instances)
        .filter(|(i, b)| i.id == b.id && b.pose != i.pose)
        .map(|(i, _)| (i.id, i.pose))
        .collect();
}

#[cfg(test)]
mod movement_tests {
    use super::*;
    use crate::viewport::{Pick, Selection};
    use cadrs_core::assembly::mate::{MateFeature, MateId, MateKind};
    use cadrs_core::assembly::{Instance, InstanceSource};
    use cadrs_core::{Document, FeatureId, PartId};

    fn scene() -> (ActiveDocument, [InstanceId; 4]) {
        let mut doc = Document::new("Move selection");
        let studio = doc.elements[0].id;
        let element = doc.elements[1].id;
        let ids = [
            InstanceId::new(),
            InstanceId::new(),
            InstanceId::new(),
            InstanceId::new(),
        ];
        doc.elements[1].assembly.instances = ids
            .iter()
            .enumerate()
            .map(|(n, id)| {
                Instance::new(
                    *id,
                    InstanceSource::Part {
                        element: studio,
                        part: PartId::new(FeatureId::new(), 0),
                    },
                    Pose::translation([n as f64 * 10.0, 0.0, 0.0]),
                )
            })
            .collect();
        let mut active = ActiveDocument::new(doc);
        active.active = Some(element);
        (active, ids)
    }

    fn selected(ids: &[InstanceId]) -> Selection {
        Selection(ids.iter().map(|i| Pick::Part(i.part_id())).collect())
    }

    fn close(a: Pose, b: Pose) {
        for (p, q) in a.translation.iter().zip(b.translation.iter()) {
            assert!((p - q).abs() < 1e-5, "{a:?} != {b:?}");
        }
        for (p, q) in a.rotation.iter().flatten().zip(b.rotation.iter().flatten()) {
            assert!((p - q).abs() < 1e-6, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn widget_translation_and_rotation_move_the_selection_once() {
        let (doc, ids) = scene();
        let model = super::super::flat_model(&doc).unwrap();
        let selection = selected(&[ids[1], ids[0], ids[0]]);
        for delta in [
            Pose::translation([7.0, -3.0, 2.0]),
            Pose::rotation_about([5.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.7),
        ] {
            for primary in [ids[0], ids[1]] {
                let want = model.instance(primary).unwrap().pose.then(&delta);
                let (poses, own) = selection_motion(
                    &doc,
                    &selection,
                    &model,
                    &HashMap::new(),
                    primary,
                    want,
                    [5.0, 0.0, 0.0],
                );
                assert_eq!(poses.len(), 2);
                for id in &ids[..2] {
                    close(
                        poses.iter().find(|(i, _)| i == id).unwrap().1,
                        model.instance(*id).unwrap().pose.then(&delta),
                    );
                }
                close(own.unwrap(), want);
            }
        }
        assert_eq!(
            movement_targets(&doc, &selection, ids[2]),
            vec![ids[2]],
            "unselected grab must not move the selection"
        );
    }

    #[test]
    fn fixed_and_grouped_parts_respect_constraints_while_free_selection_moves() {
        let (mut doc, ids) = scene();
        let asm = &mut doc.doc.elements[1].assembly;
        asm.instances[2].fixed = true;
        asm.mates.push(MateFeature::new(
            MateId::new(),
            "Grounded group",
            MateKind::Group {
                instances: vec![ids[0], ids[2]],
            },
        ));
        let model = super::super::flat_model(&doc).unwrap();
        let delta = Pose::translation([0.0, 8.0, 0.0]);
        let wants: Vec<_> = ids[..3]
            .iter()
            .map(|id| (*id, model.instance(*id).unwrap().pose.then(&delta)))
            .collect();
        let poses = constrained_many(&model, &HashMap::new(), &wants, [0.0; 3]);
        assert_eq!(poses.len(), 1);
        assert_eq!(poses[0].0, ids[1]);
        close(poses[0].1, wants[1].1);
        // A group mate can also carry an unselected member along with the selected one.
        doc.doc.elements[1].assembly.instances[2].fixed = false;
        let model = super::super::flat_model(&doc).unwrap();
        let poses = constrained_many(&model, &HashMap::new(), &wants[..2], [0.0; 3]);
        for id in &ids[..3] {
            close(
                poses.iter().find(|(i, _)| i == id).unwrap().1,
                model.instance(*id).unwrap().pose.then(&delta),
            );
        }
        assert!(!poses.iter().any(|(id, _)| *id == ids[3]));
    }

    #[test]
    fn nested_rows_resolve_to_occurrences_without_duplicate_moves() {
        let (mut doc, ids) = scene();
        let mut child = cadrs_core::Element::assembly("Child");
        child.assembly.instances = doc.doc.elements[1]
            .assembly
            .instances
            .iter()
            .skip(2)
            .cloned()
            .collect();
        let child_id = child.id;
        doc.doc.elements.push(child);
        doc.doc.elements[1].assembly.instances.truncate(2);
        doc.doc.elements[1].assembly.instances[0].source =
            InstanceSource::Assembly { element: child_id };
        let asm = &doc.doc.elements[1].assembly;
        let occurrences = cadrs_core::assembly::structure::occurrences(&doc.doc, asm);
        let children: Vec<_> = occurrences.iter().filter(|o| o.top == ids[0]).collect();
        assert_eq!(children.len(), 2);
        let mut selection = selected(&ids[..2]);
        selection.0.push(Pick::Part(children[0].view_part));
        assert_eq!(movement_targets(&doc, &selection, children[0].id).len(), 3);
        assert_eq!(
            movement_targets(
                &doc,
                &Selection(vec![Pick::Part(children[1].view_part)]),
                children[1].id
            ),
            vec![children[1].id]
        );
        let model = super::super::flat_model(&doc).unwrap();
        let from = asm.instance(ids[0]).unwrap().pose;
        let delta = Pose::translation([4.0, 6.0, 0.0]);
        let (poses, own) = selection_motion(
            &doc,
            &selection,
            &model,
            &HashMap::new(),
            ids[0],
            from.then(&delta),
            [0.0; 3],
        );
        assert_eq!(poses.len(), 3);
        for (id, pose) in poses {
            close(pose, model.instance(id).unwrap().pose.then(&delta));
        }
        close(own.unwrap(), from.then(&delta));
    }

    #[test]
    fn dragging_previews_every_selected_part_and_commits_one_undo_step_or_cancels() {
        use bevy::picking::pointer::Location;
        for (cancel, batched, section) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
            (false, true, true),
        ] {
            let (doc, ids) = scene();
            let before = doc.doc.clone();
            let selection = selected(&ids[..2]);
            let targets = movement_targets(&doc, &selection, ids[0]);
            let mut app = App::new();
            app.add_message::<PointerInput>()
                .insert_resource(doc)
                .insert_resource(selection)
                .init_resource::<PartCache>()
                .init_resource::<HoverMap>()
                .init_resource::<super::super::triad::Triad>()
                .init_resource::<super::super::AssemblyParts>()
                .init_resource::<super::super::ViewportGrab>()
                .init_resource::<super::super::explode::ExplodeUi>()
                .init_resource::<crate::eda_area::Eda2d>()
                .init_resource::<crate::section_view::SectionViews>()
                .insert_resource(ViewportView {
                    view: crate::camera::ViewState {
                        scale: 1.0,
                        ..crate::camera::ViewState::standard(crate::camera::StandardView::Top)
                    },
                    ..default()
                })
                .insert_resource(ViewportRect(Rect::new(0.0, 0.0, 200.0, 200.0)))
                .insert_resource(InstanceDrag {
                    press: Some(Press {
                        instance: ids[0],
                        targets,
                        local: [0.0; 3],
                        hit: Vec3::ZERO,
                        at: Vec2::splat(100.0),
                    }),
                    active: None,
                })
                .add_systems(Update, instance_drag);
            let window = app.world_mut().spawn_empty().id();
            let target =
                bevy::camera::RenderTarget::Window(bevy::window::WindowRef::Entity(window))
                    .normalize(None)
                    .unwrap();
            let location = Location {
                target,
                position: Vec2::new(120.0, 110.0),
            };
            if section && batched {
                app.world_mut()
                    .resource_mut::<crate::section_view::SectionViews>()
                    .dialog = before.elements.get(1).map(|e| e.id);
            }
            app.world_mut().write_message(PointerInput::new(
                PointerId::Mouse,
                location.clone(),
                PointerAction::Move {
                    delta: Vec2::new(20.0, 10.0),
                },
            ));
            if !batched {
                app.update();
                let preview = &app
                    .world()
                    .resource::<super::super::AssemblyParts>()
                    .preview;
                assert_eq!(preview.len(), 2);
                for id in &ids[..2] {
                    close(
                        preview[id],
                        before.elements[1]
                            .assembly
                            .instance(*id)
                            .unwrap()
                            .pose
                            .then(&Pose::translation([20.0, -10.0, 0.0])),
                    );
                }
                assert_eq!(
                    app.world().resource::<ActiveDocument>().doc,
                    before,
                    "preview must not edit the document"
                );
            }
            if section {
                app.world_mut()
                    .resource_mut::<crate::section_view::SectionViews>()
                    .dialog = before.elements.get(1).map(|e| e.id);
            }
            let action = if cancel {
                PointerAction::Cancel
            } else {
                PointerAction::Release(PointerButton::Primary)
            };
            app.world_mut()
                .write_message(PointerInput::new(PointerId::Mouse, location, action));
            app.update();
            assert!(
                app.world()
                    .resource::<super::super::AssemblyParts>()
                    .preview
                    .is_empty()
            );
            let mut active = app.world_mut().resource_mut::<ActiveDocument>();
            if cancel || section {
                assert_eq!(active.doc, before);
                assert_eq!(active.history.undo_len(), 0);
            } else {
                assert_eq!(active.history.undo_len(), 1);
                let after = active.doc.clone();
                for id in &ids[..2] {
                    close(
                        after.elements[1].assembly.instance(*id).unwrap().pose,
                        before.elements[1]
                            .assembly
                            .instance(*id)
                            .unwrap()
                            .pose
                            .then(&Pose::translation([20.0, -10.0, 0.0])),
                    );
                }
                for id in &ids[2..] {
                    assert_eq!(
                        after.elements[1].assembly.instance(*id),
                        before.elements[1].assembly.instance(*id)
                    );
                }
                assert!(active.undo().is_some());
                assert_eq!(active.doc, before);
                assert!(active.redo().is_some());
                assert_eq!(active.doc, after);
            }
        }
    }

    /// A part of a flexible subassembly dragged (a robot posed before) turns about its joints:
    /// the subassembly's base, fixed in its own tab, stays where it is (its Fix doesn't hold in
    /// the parent, so the whole of it tipped over).
    #[test]
    fn dragging_a_part_of_a_flexible_subassembly_keeps_its_base() {
        use cadrs_core::samples::step_stool as ss;
        let mut doc = ss::document().unwrap();
        ss::add_connectors_and_hinge(&mut doc, &mut cadrs_core::command::History::default())
            .unwrap();
        let mut parent = cadrs_core::Element::assembly("Grid");
        let top = InstanceId::new();
        let mut inst = Instance::new(
            top,
            InstanceSource::Assembly {
                element: ss::ASSEMBLY,
            },
            Pose::translation([500.0, 0.0, 0.0]),
        );
        inst.flexible = true;
        parent.assembly.instances = vec![inst].into();
        let element = parent.id;
        doc.elements.push(parent);
        let mut doc = ActiveDocument::new(doc);
        doc.active = Some(element);
        let el = doc.active_element().unwrap().clone();
        let (mut cache, mut parts) = (PartCache::default(), super::super::AssemblyParts::default());
        super::super::update_assembly_parts(&doc, &el, &mut cache, &mut parts, None);
        let one = Assembly {
            instances: el.assembly_model().unwrap().instances.clone(),
            ..Default::default()
        };
        let occ = cadrs_core::assembly::structure::occurrences(&doc.doc, &one);
        let of = |child: InstanceId| occ.iter().find(|o| o.child == Some(child)).unwrap();
        let (large, base) = (of(ss::LARGE), of(ss::BASE));
        assert!(large.base && !base.base);
        // The swinging frame grabbed at its origin and pulled towards -Y, down.
        let hit = base.pose.translation;
        let mut a = begin(
            &doc,
            element,
            base.id,
            vec![base.id],
            base.pose.inverse().apply(hit),
            Vec3::new(hit[0] as f32, hit[1] as f32, hit[2] as f32),
            &mut parts,
        )
        .unwrap();
        assert!(a.flexed.is_empty(), "already flexible");
        for k in 1..=5 {
            let t = Vec3::new(
                hit[0] as f32,
                hit[1] as f32 - 3.0 * k as f32,
                hit[2] as f32 - 2.0 * k as f32,
            );
            assert!(pull_to(&mut a, t, None));
        }
        let pose = |id: InstanceId| a.model.instance(id).unwrap().pose;
        assert_eq!(pose(large.id), large.pose, "the base stays");
        assert!(pose(base.id) != base.pose, "the frame swings");
    }
}
