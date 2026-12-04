//! The Assembly tab (P3B.1, `intro-to-assemblies.md` A1–A5): instances of Part Studio parts,
//! drawn, picked and measured like parts.
//!
//! - **Instances in the view** ([`update_assembly_parts`]): each instance is its source part
//!   from the source Part Studio's current rebuild (the rebuild worker's cache, so a studio that
//!   didn't change costs nothing), moved by its pose, put into the [`PartCache`] as a part
//!   whose id stands for the instance ([`cadrs_core::assembly::InstanceId::part_id`]). So the
//!   shading, edges, hover, face/edge/vertex picking, the selection tint and the Mass properties
//!   panel all work on instances unchanged, and a studio edit shows in the assembly at once.
//! - **Instances list** ([`list`]), **context menus** ([`menu`]), the **Insert dialog**
//!   ([`insert`]) and the **triad manipulator** ([`triad`]).
//! - P3B.2: **mates** ([`mate_dialog`], picking implicit connectors, [`connectors`]), **Group**
//!   ([`group_dialog`]), the **Mate Features list** with Reset / Apply limit position and the
//!   instances' DOF ([`mates_list`]), and the **instance clipboard** ([`InstanceClipboard`]).
//! - P3B.3: the other six mates, **dragging** under the mates ([`drag`]), **animation**
//!   ([`animate`]), mates **in the view** with J and H ([`mate_display`]), and the mate list's
//!   tooltips, eyes and menu.
//! - P3B.4: **subassemblies** (instances of other Assembly tabs, drawn as their parts
//!   `PartId(instance, k)`; the solver works on the flattened model,
//!   [`cadrs_core::assembly::structure::solver_model`], whose instances are the parts, the
//!   [`occurrence_of`] a pick), **folders** in both lists and the list **filter** ([`list`],
//!   [`folders`]), and the Insert dialog's **Assemblies** tab ([`insert`]).
//! - P3B.5: **standard content** ([`standard`]): the Insert dialog's Standard content tab
//!   (batch and single placement with Fastened mates, A flips, stacking, auto-size), the list's
//!   standard content icon, Select instances with same configuration and **Edit standard
//!   content instance** (bulk edit).
//! - P3B.6: the **Bill of Materials** panel ([`bom_panel`]) and the instances' **Properties…**
//!   ([`crate::properties_dialog`]).
//! - P3B.8: **rigid Part Studio instances** (the Insert dialog's Insert as rigid; the list's
//!   ▸ shows their parts; Edit… in [`studio_edit`]), **Named positions** ([`named_positions`]),
//!   **Exploded views** ([`explode`]: a view state over the placements, [`AssemblyParts::exploded`]),
//!   **Replicate** ([`replicate_dialog`]) and the **Items** group ([`items`]); the assembly's own
//!   mate connectors are rows of the Mate Features list, and a part's Part Studio connectors are
//!   listed under its row.
//! - P3H.6: **box select** in the view ([`box_select`]; window left to right, crossing right to
//!   left), for grouping a generated PCB assembly's components.
//! - Keys: **Delete** / **Backspace** removes selected instances, **I** opens Insert,
//!   **M** a Fastened mate, **Y** hides the instance under the pointer,
//!   **Shift+Y** shows every hidden instance (A4.5), **J** shows or hides all mates, **H** toggles
//!   show mates mode (A14), **Ctrl+C** / **Ctrl+V** copy the selected instance and paste it at
//!   the pointer (A15.13).

pub mod animate;
pub mod bom_panel;
pub mod box_select;
pub mod connector_tool;
pub mod connectors;
pub mod drag;
pub mod explode;
pub mod folders;
pub mod group_dialog;
pub mod groups;
pub mod in_context;
pub mod insert;
pub mod insert_linked;
pub mod interference;
pub mod items;
pub mod linked_context;
pub mod list;
pub mod machine_builder;
pub mod managed_context;
pub mod mate_dialog;
pub mod mate_display;
pub mod mates_list;
pub mod menu;
pub mod named_positions;
pub mod relation_dialog;
pub mod replace_dialog;
pub mod replicate_dialog;
pub mod standard;
pub mod studio_edit;
pub mod triad;
pub mod where_used;

use cadrs_ui::ShortcutKey;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::GizmoGroups;
use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use cadrs_core::assembly::commands::DeleteMateFeatures;
use cadrs_core::assembly::{Instance, InstanceId, Pose};
use cadrs_core::rebuild::Build;
use cadrs_core::{Element, ElementId, Feature, FeatureId, PartId};

use crate::parts::{PartCache, PickFilter};
use crate::viewport::{Pick, PlaneHighlight, Selection};
use crate::{ActiveDocument, AppState};

pub struct AssemblyPlugin;

impl Plugin for AssemblyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AssemblyParts>()
            .init_resource::<ViewportGrab>()
            .init_resource::<PendingSelection>()
            .init_resource::<InstanceClipboard>()
            .gizmo_group::<connectors::ConnectorHaloGizmos>()
            .gizmo_group::<connectors::ConnectorGizmos>()
            .add_systems(Startup, |mut store: ResMut<GizmoConfigStore>| {
                connectors::configure(&mut store)
            })
            .add_systems(
                Update,
                (assembly_keys, apply_pending_selection)
                    .after(crate::viewport::apply_view_to_camera)
                    .after(crate::tab_clipboard::TabPaste)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                Update,
                prune_selection
                    .after(crate::parts::PartsSet)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                Update,
                mark_live
                    .before(crate::parts::PartsSet)
                    .run_if(in_state(AppState::Document)),
            )
            // A big assembly's group placements under the pointer or selected: parts of
            // their own.
            .add_systems(
                Update,
                groups::expand_groups
                    .after(mark_live)
                    .before(crate::parts::PartsSet)
                    .run_if(in_state(AppState::Document)),
            )
            // P3H.6: box select in the view.
            .init_resource::<box_select::AssemblyBox>()
            .add_systems(
                Update,
                (box_select::box_select, box_select::draw_box)
                    .chain()
                    .after(triad::TriadSet)
                    .run_if(in_state(AppState::Document)),
            )
            .add_systems(
                OnExit(AppState::Document),
                |mut a: ResMut<AssemblyParts>, mut p: ResMut<PendingSelection>| {
                    *a = AssemblyParts::default();
                    p.0 = None;
                },
            )
            .add_plugins((
                list::InstanceListPlugin,
                folders::AssemblyFoldersPlugin,
                menu::AssemblyMenuPlugin,
                insert::InsertPlugin,
                triad::TriadPlugin,
                mate_dialog::MateDialogPlugin,
                group_dialog::GroupDialogPlugin,
                mates_list::MatesListPlugin,
                animate::AnimatePlugin,
                drag::DragPlugin,
                mate_display::MateDisplayPlugin,
                standard::StandardContentPlugin,
                bom_panel::BomPanelPlugin,
                connector_tool::ConnectorToolPlugin,
            ))
            .add_plugins((
                studio_edit::StudioEditPlugin,
                named_positions::NamedPositionsPlugin,
                explode::ExplodePlugin,
                replicate_dialog::ReplicatePlugin,
                items::ItemsPlugin,
            ))
            .add_plugins((
                relation_dialog::RelationDialogPlugin,
                in_context::InContextPlugin,
                managed_context::ManagedContextPlugin,
                interference::InterferencePlugin,
                replace_dialog::ReplaceDialogPlugin,
                where_used::WhereUsedPlugin,
            ))
            .add_plugins((
                insert_linked::InsertLinkedPlugin,
                machine_builder::MachineBuilderPlugin,
            ));
    }
}

/// The instance clipboard (A15.13): what Copy took, for Paste.
#[derive(Resource, Debug, Clone, Default)]
pub struct InstanceClipboard(pub Option<ClipboardInstance>);

#[derive(Debug, Clone)]
pub struct ClipboardInstance {
    pub source: cadrs_core::assembly::InstanceSource,
    /// A rigid Part Studio instance's parts.
    pub parts: Vec<PartId>,
    pub pose: Pose,
    /// "Structural Rod <1>" (the menu items' labels; "3 items" for several).
    pub name: String,
    /// P3G.1 (ER X5): a linked instance's reference, kept by the copy.
    pub link: Option<cadrs_core::external::SourceRef>,
    /// The other instances copied with it (P3G.1, ER6.7: Copy of a multi-selection).
    pub more: Vec<ClipboardInstance>,
}

/// **Copy <instance>** (A15.13).
pub fn copy_instance(world: &mut World, instance: InstanceId) {
    copy_instances(world, &[instance]);
}

/// **Copy n items**: every instance of `instances` (P3G.1, ER6.7), each with its link (ER X5).
pub fn copy_instances(world: &mut World, instances: &[InstanceId]) {
    let Some(model) = world
        .get_resource::<ActiveDocument>()
        .and_then(|d| d.active_element()?.assembly_model().cloned())
    else {
        return;
    };
    let cache = world.resource::<PartCache>();
    let mut items: Vec<ClipboardInstance> = instances
        .iter()
        .filter_map(|i| model.instance(*i))
        .map(|inst| ClipboardInstance {
            source: inst.source,
            parts: inst.parts.clone(),
            pose: inst.pose,
            name: cache
                .part_name(inst.id.part_id())
                .map(str::to_string)
                .unwrap_or_else(|| cadrs_ui::i18n::tr("asm-instance")),
            link: inst.link,
            more: Vec::new(),
        })
        .collect();
    if items.is_empty() {
        return;
    }
    let mut first = items.remove(0);
    if !items.is_empty() {
        first.name = cadrs_ui::i18n::tr_with(
            "asm-clipboard-items",
            &[("count", &(items.len() + 1).to_string())],
        );
    }
    first.more = items;
    world.resource_mut::<InstanceClipboard>().0 = Some(first);
    if let Some(mut tabs) = world.get_resource_mut::<crate::tab_clipboard::TabClipboard>() {
        tabs.local_copy = true;
    }
}

/// **Paste <instance>** (A15.13): new instances of the copied parts (the next numbers), the first
/// under the pointer (`at`, screen px) and the others where they are relative to it, or, without
/// a pointer, next to the copies. A linked instance's copy keeps its reference (ER X5). One undo
/// step.
pub fn paste_instance(world: &mut World, at: Option<Vec2>) {
    let Some(clip) = world.resource::<InstanceClipboard>().0.clone() else {
        return;
    };
    let Some(element) = world
        .get_resource::<ActiveDocument>()
        .and_then(active_assembly)
    else {
        return;
    };
    let pose = match at {
        Some(p) => {
            let item = insert::Item {
                sources: vec![clip.source],
                label: clip.name.clone(),
                rigid: clip.parts.clone(),
                link: None,
            };
            insert::pose_at_pointer(world, &item, p)
        }
        None => clip.pose.then(&Pose::translation([25.4, 0.0, 0.0])),
    };
    // The move that takes the first copy to its new place takes the others along.
    let shift = clip.pose.inverse().then(&pose);
    let mark = world.resource::<ActiveDocument>().history.undo_len();
    let all: Vec<&ClipboardInstance> = std::iter::once(&clip).chain(clip.more.iter()).collect();
    for (k, c) in all.iter().enumerate() {
        let p = if k == 0 { pose } else { c.pose.then(&shift) };
        let instance = Instance {
            parts: c.parts.clone(),
            link: c.link,
            ..Instance::new(InstanceId::new(), c.source, p)
        };
        run(
            world,
            &cadrs_core::assembly::commands::InsertInstance { element, instance },
        );
    }
    if all.len() > 1 {
        world
            .resource_mut::<ActiveDocument>()
            .squash_since(mark, "Paste instances");
    }
}

/// A press in the viewport that a manipulator took (the triad, a placement of the Insert
/// dialog): its release is not a click that selects.
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct ViewportGrab(pub bool);

/// The rebuilds of the Part Studios instances come from, and what the instances were last
/// built from; plus the live overrides of manipulators (a triad drag, an insert following the
/// cursor), which move instances on screen without an undo step per frame.
#[derive(Resource, Default)]
pub struct AssemblyParts {
    /// Each source Part Studio's features and their rebuild.
    builds: HashMap<ElementId, (Vec<Feature>, Arc<Build>)>,
    /// Rebuilds still running on the kernel thread (a big studio takes seconds; the view
    /// carries on meanwhile, [`Self::build_within`]).
    pending: HashMap<ElementId, (Vec<Feature>, cadrs_core::rebuild::Pending)>,
    /// Builds to make again though their features are as they were (the Document menu's Full
    /// rebuild, [`Self::rebuild_again`]): shown until their new ones are done.
    stale: HashSet<ElementId>,
    key: Option<AssemblyKey>,
    /// Each assembly's view parts with the key they were placed for: going back to its tab
    /// reuses them (the same meshes, [`crate::parts`] keeps theirs) instead of placing every
    /// instance's parts again.
    placed: HashMap<ElementId, PlacedParts>,
    /// Poses shown instead of the document's (a triad drag in progress).
    pub preview: HashMap<InstanceId, Pose>,
    /// Rigid subassembly instances a drag in progress poses, flexible while it does
    /// (`drag::posed_subassemblies`).
    pub flexed: Vec<InstanceId>,
    /// P3B.8: the top-level instances' placements of the exploded view shown (a view state:
    /// the document's placements don't change, [`explode`]).
    pub exploded: HashMap<InstanceId, Pose>,
    /// P3B.8: a rigid Part Studio instance's parts while its Edit dialog is open (the unticked
    /// ones hidden at once).
    pub studio_preview: Option<(InstanceId, Vec<PartId>)>,
    /// Instances shown that are not in the document yet (the Insert dialog's placement).
    pub ghosts: Vec<Instance>,
    /// Studios the ghosts may come from that are not in the document yet (a standard content
    /// configuration being placed, P3B.5).
    pub extra: Vec<Element>,
    /// P3G.1: the copies of the linked source the Insert dialog shows (another document, or this
    /// one at a version), for its tree, thumbnails and ghosts before they are inserted.
    pub linked_extra: Vec<cadrs_core::external::LinkedElement>,
    /// The instances' solids as last placed: a drag makes new ones only for what it moves.
    placed_solids: cadrs_core::assembly::PlacedSolids,
    /// The document the view's parts were last placed for, with what finds an instance's
    /// parts among them ([`place_moved_instances`]).
    seen: Option<Seen>,
    /// The open document's change tick, as the part cache gives it before the parts are
    /// brought up to it (0: not told).
    pub doc_tick: u32,
    /// The document changes that only moved instances, each from the tick before to the
    /// tick after ([`Self::only_moved`]); the last few.
    moves: Vec<(u32, u32, Arc<Vec<InstanceId>>)>,
    /// The preview changes every frame (an instance or triad drag, an animation playing,
    /// [`mark_live`]): it is drawn by moving the parts' meshes and edges
    /// ([`PartCache::moved`]), not by placing their solids again. Picking meanwhile sees them
    /// where they were, so the view doesn't pre-highlight.
    pub live: bool,
    /// When the parts of an assembly whose studios are still building were last placed: while
    /// they build, the view is placed again at most every [`PARTIAL_EVERY`] with what has come
    /// (each placing costs a large assembly a long frame).
    partial_at: Option<web_time::Instant>,
    /// A big assembly's layout ([`cadrs_core::assembly::structure::layout`]) as last worked
    /// out: for this assembly, its instances and the document's change tick.
    layout: Option<(LayoutKey, Arc<cadrs_core::assembly::structure::Layout>)>,
    /// The groups' placements whose parts are made and drawn as any part's (under the
    /// pointer, selected, dragged: [`expand_groups`]), by their first view part.
    pub expanded: HashSet<PartId>,
    /// What [`PartCache::groups`] were made for: the layout and the source studios' builds.
    groups_made: Option<(usize, Vec<usize>)>,
    /// [`Self::expanded`] as the parts were last placed for.
    placed_expanded: HashSet<PartId>,
}

type LayoutKey = (ElementId, cadrs_core::assembly::InstanceList, u32);

/// From this many occurrences an assembly's repeated subassemblies are drawn as groups
/// ([`crate::parts::DrawGroup`]) instead of a part each.
pub const GROUP_FROM: usize = 1_000;

/// Whether `model`'s mates and groups name only its top-level instances (none inside a
/// subassembly, whose parts a group doesn't have).
fn mates_on_tops(model: &cadrs_core::assembly::Assembly) -> bool {
    let tops: HashSet<InstanceId> = model.instances.iter().map(|i| i.id).collect();
    let inside = std::cell::Cell::new(false);
    for m in model.mates.iter() {
        let mut m = m.clone();
        cadrs_core::assembly::structure::map_instances(&mut m, &|i| {
            if !tops.contains(&i) {
                inside.set(true);
            }
            i
        });
        if inside.get() {
            return false;
        }
    }
    true
}

/// How often an assembly whose studios are still building is placed again with the builds
/// that have come.
const PARTIAL_EVERY: std::time::Duration = std::time::Duration::from_millis(1000);

/// Whether the preview is live ([`AssemblyParts::live`]).
fn mark_live(
    drag: Res<drag::InstanceDrag>,
    triad: Res<triad::Triad>,
    playback: Option<Res<animate::Playback>>,
    builder: Option<Res<machine_builder::MachineBuilder>>,
    mut asm: ResMut<AssemblyParts>,
) {
    // (The Machine Builder's jog: while a slider is dragged.)
    let live = drag.dragging()
        || triad.dragging()
        || playback.is_some()
        || builder.is_some_and(|b| b.dragging);
    if asm.live != live {
        asm.live = live;
    }
}

/// A pose as a matrix.
fn pose_matrix(p: &Pose) -> Mat4 {
    let col = |v: [f64; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
    Mat4::from_cols(
        col(p.rotate([1.0, 0.0, 0.0])).extend(0.0),
        col(p.rotate([0.0, 1.0, 0.0])).extend(0.0),
        col(p.rotate([0.0, 0.0, 1.0])).extend(0.0),
        col(p.translation).extend(1.0),
    )
}

/// An assembly's view parts and their settings, with what they were placed from.
type PlacedParts = (
    AssemblyKey,
    Arc<Vec<cadrs_core::Part>>,
    Arc<Vec<cadrs_core::PartProps>>,
);

/// What an assembly's view parts are placed from. Held twice (the one in force, and with each
/// tab's parts), so what is long is shared: the occurrences, and the instances (the
/// document's own list while nothing is previewed).
type AssemblyKey = (
    ElementId,
    Arc<Vec<cadrs_core::assembly::structure::Occurrence>>,
    Vec<(ElementId, usize, Vec<cadrs_core::PartProps>, String)>,
    cadrs_core::assembly::InstanceList,
);

/// What [`update_assembly_parts`] placed the view's parts from, kept to tell a change that
/// only moved instances from any other ([`place_moved_instances`]).
struct Seen {
    element: ElementId,
    /// The document's change tick then ([`AssemblyParts::doc_tick`]).
    tick: u32,
    doc: cadrs_core::Document,
    /// Where each instance's occurrences start in the key's list (and, last, where they
    /// end): an instance's are together, in the instances' order.
    first_of: Vec<u32>,
}

/// How each previewed part is drawn moved from where its solid is ([`PartCache::moved`]),
/// when the previews are of this assembly's own instances or of parts inside its
/// subassemblies (a rigid one moves as one, a part of a flexible one or of one the drag poses
/// alone): found from the instances and the occurrences as last placed, without flattening
/// the assembly. `None` when a preview is of anything else (a flexible subassembly's own
/// instance, a ghost): the whole view is worked out then.
fn live_moves(
    model: &cadrs_core::assembly::Assembly,
    asm: &AssemblyParts,
) -> Option<HashMap<PartId, Mat4>> {
    let mut out = HashMap::new();
    // A subassembly's occurrences, when one of them is previewed.
    let under = |top: InstanceId| {
        let seen = asm.seen.as_ref()?;
        let occ = &asm.key.as_ref()?.1;
        let at = model.instances.place_of(top)?;
        occ.get(*seen.first_of.get(at)? as usize..*seen.first_of.get(at + 1)? as usize)
    };
    let mut done: std::collections::HashSet<InstanceId> = std::collections::HashSet::new();
    for (id, to) in &asm.preview {
        // (The instance, where the preview is of one; else the one the part is inside.)
        let (top, inside) = match model.instance(*id) {
            Some(i) => (i, false),
            None => {
                let top = InstanceId::of_part(occurrence_part(*id));
                (model.instance(top).filter(|_| top != *id)?, true)
            }
        };
        if top.source.part().is_some() {
            out.insert(top.id.part_id(), pose_matrix(&top.pose.inverse().then(to)));
            continue;
        }
        if top.flexible || asm.flexed.contains(&top.id) {
            // A part of a flexible subassembly (or of one the drag poses, rigid in the
            // document until it is let go) moves alone, from where it was last placed.
            if !inside {
                return None;
            }
            let o = under(top.id)?.iter().find(|o| o.id == *id)?;
            out.insert(o.view_part, pose_matrix(&o.pose.inverse().then(to)));
            continue;
        }
        if !done.insert(top.id) {
            continue;
        }
        let occ = under(top.id)?;
        // Where the previewed part puts the whole of it (it is rigid).
        let top_to = if inside {
            occ.iter().find(|o| o.id == *id)?.in_top.inverse().then(to)
        } else {
            *to
        };
        for o in occ {
            let p = o.in_top.then(&top_to);
            out.insert(o.view_part, pose_matrix(&o.pose.inverse().then(&p)));
        }
    }
    Some(out)
}

/// The most instances a change may move and still be placed one by one
/// ([`place_moved_instances`]); more, and every instance is placed again.
const MOVED_MOST: usize = 20_000;

/// The view's parts brought up to a change that only moved instances: when the document is
/// what the parts were last placed for but for the placements of some of this assembly's
/// instances (a drag let go, its undo, a triad's move), those instances' parts are placed
/// again where they stand in the lists, and nothing else is touched. `false` when the change
/// is anything else: [`update_assembly_parts`] then places every instance again.
///
/// Placing every instance again (their occurrences, their parts, the lists compared) was
/// what moving one of a million cost: seconds (issue 400).
fn place_moved_instances(
    doc: &ActiveDocument,
    el: &Element,
    cache: &mut PartCache,
    asm: &mut AssemblyParts,
) -> bool {
    let Some(model) = el.assembly_model() else {
        return false;
    };
    if cache.assembly != Some(el.id)
        || cache.rebuilding
        || !asm.preview.is_empty()
        || !asm.ghosts.is_empty()
        || asm.studio_preview.is_some()
        || !asm.exploded.is_empty()
        || !asm.pending.is_empty()
        || !asm.stale.is_empty()
    {
        return false;
    }
    let (Some(seen), Some(key)) = (
        asm.seen.as_ref().filter(|s| s.element == el.id),
        asm.key.as_ref().filter(|k| k.0 == el.id),
    ) else {
        return false;
    };
    let old = &key.3;
    if old.same(&model.instances) || seen.first_of.len() != old.len() + 1 {
        return false;
    }
    let Some(changed) = model.instances.changed(old) else {
        return false;
    };
    if changed.is_empty() || changed.len() > MOVED_MOST {
        return false;
    }
    // Only their placements differ (a part's, or a whole subassembly's).
    for &at in &changed {
        let (was, now) = (&old[at], &model.instances[at]);
        let moved_only = !matches!(
            now.source,
            cadrs_core::assembly::InstanceSource::Studio { .. }
        ) && Instance {
            pose: was.pose,
            ..now.clone()
        } == *was;
        if !moved_only {
            return false;
        }
    }
    // And nothing else in the document does: with the instances as they were, it is the
    // document the parts were placed for.
    let Some(at) = doc.doc.elements.iter().position(|e| e.id == el.id) else {
        return false;
    };
    let mut probe = doc.doc.clone();
    probe.elements[at].assembly.instances = old.clone();
    if probe != seen.doc {
        return false;
    }
    // The occurrences of the instances that moved, and their parts.
    let Some(mut key) = asm.key.take() else {
        return false;
    };
    let Some(seen) = asm.seen.as_mut() else {
        return false;
    };
    // (Its lists are held by the tab's kept parts too: let go of, so they are changed where
    // they are, not copied.)
    let kept = asm.placed.remove(&el.id);
    let props = kept.map(|(_, _, props)| props);
    let occ = Arc::make_mut(&mut key.1);
    let mut moved: Vec<usize> = Vec::new();
    for &at in &changed {
        let inst = &model.instances[at];
        let (from, to) = (seen.first_of[at] as usize, seen.first_of[at + 1] as usize);
        for (k, o) in occ.iter_mut().enumerate().take(to).skip(from) {
            o.pose = if o.child.is_some() {
                o.in_top.then(&inst.pose)
            } else {
                inst.pose
            };
            moved.push(k);
        }
    }
    let ids: Vec<PartId> = moved.iter().map(|k| occ[*k].view_part).collect();
    let places: Vec<Option<usize>> = ids.iter().map(|id| cache.place_of(*id)).collect();
    let builds = &asm.builds;
    let placed_solids = &mut asm.placed_solids;
    cache.patch_placements(ids, |parts| {
        for (k, place) in moved.iter().zip(&places) {
            let o = &occ[*k];
            let (Some(part), Some(src)) = (
                place.and_then(|at| parts.get_mut(at)),
                builds.get(&o.element).and_then(|(_, b)| b.part(o.part)),
            ) else {
                continue;
            };
            cadrs_core::assembly::replace_placement(part, src, &o.pose, placed_solids);
        }
    });
    if !cache.moved.is_empty() {
        cache.moved.clear();
    }
    key.3 = model.instances.clone();
    seen.doc = doc.doc.clone();
    let from = std::mem::replace(&mut seen.tick, asm.doc_tick);
    let moved_ids: Vec<InstanceId> = changed
        .iter()
        .filter_map(|at| model.instances.get(*at).map(|i| i.id))
        .collect();
    asm.moves.push((from, asm.doc_tick, Arc::new(moved_ids)));
    if asm.moves.len() > 16 {
        asm.moves.remove(0);
    }
    if let Some(props) = props {
        asm.placed
            .insert(el.id, (key.clone(), cache.parts.arc(), props));
    }
    asm.key = Some(key);
    true
}

/// The parts of the view that are parts inside subassemblies, and the occurrences they stand for
/// (P3B.4): a pick on `PartId(S, k)` is on the occurrence `derive(S, …)` for mates and drags, and
/// on the instance `S` for the lists and menus ([`instance_of`]). Set with the view's parts.
type OccurrenceTable = (HashMap<PartId, InstanceId>, HashMap<InstanceId, PartId>);
static OCCURRENCES: std::sync::RwLock<Option<OccurrenceTable>> = std::sync::RwLock::new(None);
/// Goes up each time [`OCCURRENCES`] is written: what was worked out through it is worked
/// out again then, not on every frame.
static OCCURRENCES_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Changes whenever [`occurrence_part`] and [`occurrence_of`] may answer differently.
pub fn occurrences_version() -> u64 {
    OCCURRENCES_VERSION.load(std::sync::atomic::Ordering::Relaxed)
}

/// The board instances the active assembly's view hosts (Edit layout in context), at any depth:
/// by assembly: [(id as a feature's, PCB Studio, board)]. Set with the view's parts, so the
/// per-frame lookups ([`crate::eda_area::instance_board`]) don't walk the assembly.
pub type BoardHosts = HashMap<ElementId, Vec<(FeatureId, ElementId, cadrs_core::pcb::BoardId)>>;
pub static BOARD_HOSTS: std::sync::RwLock<Option<BoardHosts>> = std::sync::RwLock::new(None);

/// The occurrence a part of the view stands for (the instance itself for a part instance).
pub fn occurrence_of(part: PartId) -> InstanceId {
    OCCURRENCES
        .read()
        .ok()
        .and_then(|t| t.as_ref().and_then(|(m, _)| m.get(&part).copied()))
        .unwrap_or_else(|| InstanceId::of_part(part))
}

/// The part of the view that shows an occurrence.
pub fn occurrence_part(i: InstanceId) -> PartId {
    OCCURRENCES
        .read()
        .ok()
        .and_then(|t| t.as_ref().and_then(|(_, m)| m.get(&i).copied()))
        .unwrap_or_else(|| i.part_id())
}

/// An occurrence of the active assembly (or a ghost of the Insert dialog): its placement and
/// its source part.
pub fn occurrence_source(
    doc: &ActiveDocument,
    parts: &AssemblyParts,
    id: InstanceId,
) -> Option<(Pose, ElementId, PartId)> {
    if let Some(g) = parts.ghosts.iter().find(|g| g.id == id) {
        return Some((g.pose, g.source.element(), g.source.part()?));
    }
    let model = doc.active_element()?.assembly_model()?;
    if let Some(i) = model.instance(id) {
        return Some((i.pose, i.source.element(), i.source.part()?));
    }
    cadrs_core::assembly::structure::occurrences(&doc.doc, model)
        .into_iter()
        .find(|o| o.id == id)
        .map(|o| (o.pose, o.element, o.part))
}

/// The active assembly as the solver sees it (its parts at any depth, [`solver_model`]).
///
/// [`solver_model`]: cadrs_core::assembly::structure::solver_model
pub fn flat_model(doc: &ActiveDocument) -> Option<cadrs_core::assembly::Assembly> {
    let model = doc.active_element()?.assembly_model()?;
    Some(cadrs_core::assembly::structure::solver_model(
        &doc.doc, model,
    ))
}

/// The occurrence `id` as [`flat_model`] has it. A part instance of the assembly itself is
/// flattened alone: the whole model, of every part at every depth, was made to ask after
/// the one under the pointer on each press (issue 400).
pub fn flat_instance(doc: &ActiveDocument, id: InstanceId) -> Option<Instance> {
    let model = doc.active_element()?.assembly_model()?;
    match model.instance(id) {
        Some(i) if i.source.part().is_some() => {
            let one = cadrs_core::assembly::Assembly {
                instances: std::iter::once(i.clone()).collect(),
                ..Default::default()
            };
            cadrs_core::assembly::structure::solver_model(&doc.doc, &one)
                .instance(id)
                .cloned()
        }
        _ => {
            // A part inside a subassembly: the subassembly's instance flattened alone.
            let top = InstanceId::of_part(occurrence_part(id));
            match model.instance(top).filter(|_| top != id) {
                Some(t) => {
                    let one = cadrs_core::assembly::Assembly {
                        instances: std::iter::once(t.clone()).collect(),
                        ..Default::default()
                    };
                    cadrs_core::assembly::structure::solver_model(&doc.doc, &one)
                        .instance(id)
                        .cloned()
                }
                None => flat_model(doc)?.instance(id).cloned(),
            }
        }
    }
}

/// The instance of the open assembly an occurrence is, or is inside (a part of a
/// subassembly's): `None` when it isn't known among the view's parts.
pub fn top_of(doc: &ActiveDocument, occurrence: InstanceId) -> Option<InstanceId> {
    let model = doc.active_element()?.assembly_model()?;
    if model.instance(occurrence).is_some() {
        return Some(occurrence);
    }
    let top = InstanceId::of_part(occurrence_part(occurrence));
    model.instance(top).map(|i| i.id)
}

/// For a subassembly instance: its first part's occurrence and its placement in the
/// subassembly (so a triad on the subassembly can drag that part).
pub fn first_part_of(doc: &ActiveDocument, instance: InstanceId) -> Option<(InstanceId, Pose)> {
    let model = doc.active_element()?.assembly_model()?;
    if !model.instance(instance)?.source.is_composite() {
        return None;
    }
    cadrs_core::assembly::structure::occurrences(&doc.doc, model)
        .into_iter()
        .find(|o| o.top == instance)
        .map(|o| (o.id, o.in_top))
}

impl AssemblyParts {
    /// Whether any source Part Studio is built.
    pub fn has_builds(&self) -> bool {
        !self.builds.is_empty()
    }

    /// Whether any part of the built source studios has a mate connector of its own.
    pub fn any_connectors(&self) -> bool {
        self.builds
            .values()
            .any(|(_, b)| b.parts.iter().any(|p| !p.solid.connectors.is_empty()))
    }

    /// Whether the document at the change tick `to` is the one at `from` but for where
    /// some instances of the open assembly are: what shows the instances without their
    /// placements (their rows) has nothing new to show.
    pub fn only_moved(&self, from: u32, to: u32) -> bool {
        self.moved_between(from, to).is_some()
    }

    /// The instances moved between the document's change ticks `from` and `to`, when moving
    /// them is all that happened to it ([`Self::only_moved`]); `None` when anything else did.
    pub fn moved_between(&self, from: u32, to: u32) -> Option<Vec<InstanceId>> {
        if from == 0 {
            return None;
        }
        let mut out = Vec::new();
        let mut at = from;
        while at != to {
            match self.moves.iter().find(|(a, ..)| *a == at) {
                Some((_, b, ids)) if *b != at => {
                    out.extend(ids.iter().copied());
                    at = *b;
                }
                _ => return None,
            }
        }
        Some(out)
    }

    /// The Part Studio part a solid is the build of: the studio's features and the part.
    /// What the kernel needs to mesh it again at another quality
    /// ([`crate::part_batches`]).
    pub fn source_of(
        &self,
        seed: &Arc<cadrs_core::solid::Solid>,
    ) -> Option<(Vec<Feature>, PartId)> {
        self.builds.values().find_map(|(features, build)| {
            let part = build
                .parts
                .iter()
                .find(|p| p.solid.is_made() && Arc::ptr_eq(p.solid.as_arc(), seed))?;
            Some((features.clone(), part.id))
        })
    }

    /// Rebuilds every source Part Studio though nothing changed (the Document menu's Full
    /// rebuild, after [`cadrs_core::rebuild::clear_cache`]); the instances keep their parts on
    /// screen meanwhile.
    pub fn rebuild_again(&mut self) {
        self.stale = self.builds.keys().copied().collect();
        self.pending.clear();
        self.key = None;
    }

    /// The current rebuild of the Part Studio `element` (rebuilt if its features changed).
    pub fn build(&mut self, doc: &cadrs_core::Document, element: ElementId) -> Option<Arc<Build>> {
        self.build_within(doc, element, None).0
    }

    /// How far the rebuild of Part Studio `element` is, for an assembly's progress: (part
    /// features done, part features in all). Built: all of them; rebuilding: as far as it has
    /// got (none while it waits for the rebuilds before it).
    pub fn progress_of(&self, element: ElementId) -> (usize, usize) {
        let count = |f: &[Feature]| f.iter().filter(|f| f.is_part_feature()).count();
        if let Some((f, p)) = self.pending.get(&element) {
            let total = count(f);
            return (p.progress().map_or(0, |(d, _)| d.min(total)), total);
        }
        self.builds
            .get(&element)
            .map_or((0, 0), |(f, _)| (count(f), count(f)))
    }

    /// The rebuild of the Part Studio `element`, waiting at most `budget` for it (`None`: until
    /// it is done). A longer one goes on in the background: this gives the last rebuild (if
    /// any) and `false` until it is done.
    pub fn build_within(
        &mut self,
        doc: &cadrs_core::Document,
        element: ElementId,
        budget: Option<std::time::Duration>,
    ) -> (Option<Arc<Build>>, bool) {
        let Some(el) = doc
            .element(element)
            .or_else(|| self.extra.iter().find(|e| e.id == element))
            .or_else(|| {
                self.linked_extra
                    .iter()
                    .find(|l| l.id() == element)
                    .map(|l| &l.element)
            })
        else {
            return (None, true);
        };
        if el.assembly_model().is_some() {
            return (None, true);
        }
        // (A PCB Studio's boards as Derived features: a board's instance. A Part Studio's
        // suppressed features, by its configuration too, are left out.)
        let features = el.assembly_features();
        if let Some((f, b)) = self.builds.get(&element)
            && f.as_slice() == features
            && !self.stale.contains(&element)
        {
            return (Some(b.clone()), true);
        }
        if !self
            .pending
            .get(&element)
            .is_some_and(|(f, _)| f.as_slice() == features)
        {
            // Restored from the session snapshot when the document was opened before.
            let p = cadrs_core::rebuild::request_persisted(features.to_vec());
            self.pending.insert(element, (features.to_vec(), p));
        }
        let done = self
            .pending
            .get_mut(&element)
            .and_then(|(_, p)| p.wait(budget));
        match done {
            Some(b) => {
                self.pending.remove(&element);
                self.stale.remove(&element);
                self.builds.insert(element, (features.to_vec(), b.clone()));
                (Some(b), true)
            }
            None => (self.builds.get(&element).map(|(_, b)| b.clone()), false),
        }
    }
}

impl AssemblyParts {
    /// Takes the rebuilds that have finished, without waiting for any: true if one did.
    fn take_finished(&mut self) -> bool {
        let done: Vec<(ElementId, Vec<Feature>, Arc<Build>)> = self
            .pending
            .iter_mut()
            .filter_map(|(e, (f, p))| {
                p.wait(Some(std::time::Duration::ZERO))
                    .map(|b| (*e, f.clone(), b))
            })
            .collect();
        for (e, f, b) in &done {
            self.pending.remove(e);
            self.stale.remove(e);
            self.builds.insert(*e, (f.clone(), b.clone()));
        }
        !done.is_empty()
    }
}

/// A big assembly's groups ([`cadrs_core::assembly::structure::Layout::groups`]) as the view
/// draws them: each one's parts once, where they are in its tab.
fn draw_groups(
    d: &cadrs_core::Document,
    l: &cadrs_core::assembly::structure::Layout,
    builds: &HashMap<ElementId, Arc<Build>>,
) -> Vec<crate::parts::DrawGroup> {
    l.groups
        .iter()
        .map(|g| {
            let (parts, props) = cadrs_core::assembly::occurrence_parts(
                d,
                g.inner.iter().cloned(),
                |e| builds.get(&e).cloned(),
                &mut cadrs_core::assembly::PlacedSolids::default(),
            );
            let mut bounds: Option<([f64; 3], [f64; 3])> = None;
            for p in &parts {
                if let Some((a, b)) = p.solid.pick_bounds() {
                    let (lo, hi) = bounds.get_or_insert((a, b));
                    for i in 0..3 {
                        lo[i] = lo[i].min(a[i]);
                        hi[i] = hi[i].max(b[i]);
                    }
                }
            }
            let mut group = crate::parts::DrawGroup {
                element: g.element,
                parts: Arc::new(parts),
                props: Arc::new(props),
                bounds,
                places: g.places.clone(),
                extent: None,
            };
            let mut extent: Option<([f64; 3], [f64; 3])> = None;
            for i in 0..group.places.len() {
                if group.places[i].hidden {
                    continue;
                }
                if let Some((a, b)) = group.place_bounds(i) {
                    let (lo, hi) = extent.get_or_insert((a, b));
                    for k in 0..3 {
                        lo[k] = lo[k].min(a[k]);
                        hi[k] = hi[k].max(b[k]);
                    }
                }
            }
            group.extent = extent;
            group
        })
        .collect()
}

/// The instances of the active Assembly tab `el`, with the overrides, as parts of the
/// [`PartCache`] (called by the part cache's update while an Assembly tab is active).
pub fn update_assembly_parts(
    doc: &ActiveDocument,
    el: &Element,
    cache: &mut PartCache,
    asm: &mut AssemblyParts,
    budget: Option<std::time::Duration>,
) {
    let Some(model) = el.assembly_model() else {
        return;
    };
    // A live drag of instances of this assembly's own parts, with nothing else changed since
    // its parts were placed: each dragged part is drawn moved from where its solid is, and
    // that is all. (Every frame of a drag otherwise flattened the whole assembly twice to
    // find the few that moved: issue 400.)
    if asm.live
        && !asm.preview.is_empty()
        && cache.assembly == Some(el.id)
        && !cache.rebuilding
        && asm.ghosts.is_empty()
        && asm.studio_preview.is_none()
        && asm.exploded.is_empty()
        && asm
            .key
            .as_ref()
            .is_some_and(|k| k.0 == el.id && k.3.same(&model.instances))
        && let Some(moved) = live_moves(model, asm)
    {
        let moved: HashMap<PartId, Mat4> = moved
            .into_iter()
            .filter(|(_, m)| *m != Mat4::IDENTITY)
            .collect();
        if cache.moved != moved {
            cache.moved = moved;
        }
        return;
    }
    if place_moved_instances(doc, el, cache, asm) {
        return;
    }
    // Nothing to place: the document is the one the parts were placed for and nothing is
    // previewed (the assembly's state was only touched: a press, a drag let go without a
    // move). Working the occurrences out to find them the same was a quarter of a second
    // of a million instances.
    if cache.assembly == Some(el.id)
        && !cache.rebuilding
        && asm.preview.is_empty()
        && asm.ghosts.is_empty()
        && asm.studio_preview.is_none()
        && asm.exploded.is_empty()
        && asm.pending.is_empty()
        && asm.stale.is_empty()
        && asm
            .key
            .as_ref()
            .is_some_and(|k| k.0 == el.id && k.3.same(&model.instances))
        && asm
            .seen
            .as_ref()
            .is_some_and(|s| s.element == el.id && s.doc == doc.doc)
        && asm.expanded == asm.placed_expanded
    {
        if !cache.moved.is_empty() {
            cache.moved.clear();
        }
        if cache.assembly_progress.is_some() {
            cache.assembly_progress = None;
        }
        return;
    }
    // Its studios still building and nothing previewed: placed again only when a build has
    // come, and then at most every PARTIAL_EVERY (flattening and placing a large assembly each
    // frame while its studios built held every frame for a large part of a second).
    if cache.assembly == Some(el.id)
        && cache.rebuilding
        && asm.preview.is_empty()
        && asm.ghosts.is_empty()
        && asm.studio_preview.is_none()
        && asm.exploded.is_empty()
        && asm
            .key
            .as_ref()
            .is_some_and(|k| k.0 == el.id && k.3.same(&model.instances))
    {
        let came = asm.take_finished();
        let all_done = asm.pending.is_empty();
        let recent = asm.partial_at.is_some_and(|t| t.elapsed() < PARTIAL_EVERY);
        if !all_done && (!came || recent) {
            // (The progress the indicator shows, from the builds as they are.)
            if let Some(key) = &asm.key {
                let mut progress = (0, 0);
                for (s, ..) in &key.2 {
                    let (d, t) = asm.progress_of(*s);
                    progress = (progress.0 + d, progress.1 + t);
                }
                for e in asm.pending.keys().copied().collect::<Vec<_>>() {
                    let (d, t) = asm.progress_of(e);
                    progress = (progress.0 + d, progress.1 + t);
                }
                if progress.1 > 0 && cache.assembly_progress != Some(progress) {
                    cache.assembly_progress = Some(progress);
                }
            }
            return;
        }
    }
    // The previews (by occurrence: a part of a subassembly moves it, or moves within it).
    let mut view = model.clone();
    for id in &asm.flexed {
        if let Some(i) = view.instance_mut(*id) {
            i.flexible = true;
        }
    }
    // P3B.8: a rigid studio instance being edited shows only the parts ticked.
    if let Some((id, parts)) = &asm.studio_preview
        && let Some(i) = view.instance_mut(*id)
    {
        i.parts = parts.clone();
    }
    // P3B.8: an exploded view shown.
    for (id, p) in &asm.exploded {
        if let Some(i) = view.instance_mut(*id) {
            i.pose = *p;
        }
    }
    let poses: Vec<(InstanceId, Pose)> = asm.preview.iter().map(|(i, p)| (*i, *p)).collect();
    // A live preview moves the parts as drawn (below); another places them.
    let live = asm.live && !poses.is_empty();
    if !poses.is_empty() && !live {
        let _ = cadrs_core::assembly::structure::place_in(&doc.doc, &mut view, &poses);
    }
    // (Only when there are some: taking the list to change gives the view a copy of it.)
    if !asm.ghosts.is_empty() {
        view.instances.extend(asm.ghosts.iter().cloned());
    }
    view.mates.clear();
    // P3G.1: ghosts of a linked subassembly are seen with its copies.
    let with_links;
    let d: &cadrs_core::Document = if asm.ghosts.is_empty() || asm.linked_extra.is_empty() {
        &doc.doc
    } else {
        with_links = crate::linked::with_links(&doc.doc, &asm.linked_extra);
        &with_links
    };
    // A big assembly of subassemblies: its repeated ones as groups, with the parts of only
    // the few placements expanded ([`crate::parts::DrawGroup`]).
    let layout = if view.instances.iter().any(|i| {
        matches!(
            i.source,
            cadrs_core::assembly::InstanceSource::Assembly { .. }
        )
    }) {
        let key: LayoutKey = (el.id, view.instances.clone(), asm.doc_tick);
        let lay = match &asm.layout {
            Some((k, l)) if k.0 == key.0 && k.1.same(&key.1) && k.2 == key.2 => l.clone(),
            _ => {
                let l = Arc::new(cadrs_core::assembly::structure::layout(d, &view));
                asm.layout = Some((key, l.clone()));
                l
            }
        };
        (lay.count >= GROUP_FROM && !lay.groups.is_empty() && mates_on_tops(model)).then_some(lay)
    } else {
        None
    };
    // Each group's placements whose parts are made, by their place.
    let mut apart: Vec<HashSet<u32>> = Vec::new();
    let occ = match &layout {
        None => cadrs_core::assembly::structure::occurrences(d, &view),
        Some(l) => {
            let mut occ = l.loose.clone();
            for g in &l.groups {
                let mut a = HashSet::new();
                if !asm.expanded.is_empty() {
                    for (pi, p) in g.places.iter().enumerate() {
                        if asm.expanded.contains(&p.view_part(0)) {
                            occ.extend(g.occurrences(p));
                            a.insert(pi as u32);
                        }
                    }
                }
                apart.push(a);
            }
            occ
        }
    };
    // Live: each moved part's move from where its solid is to where the preview puts it.
    let mut moved = HashMap::new();
    if live {
        let mut to = view.clone();
        let _ = cadrs_core::assembly::structure::place_in(&doc.doc, &mut to, &poses);
        // (In a big assembly, of the instances the preview moves alone: their parts are the
        // expanded ones.)
        if layout.is_some() {
            let kept: Vec<cadrs_core::assembly::Instance> = to
                .instances
                .iter()
                .filter(|i| view.instance(i.id) != Some(*i))
                .cloned()
                .collect();
            to.instances = kept.into();
        }
        let at: HashMap<PartId, Pose> = cadrs_core::assembly::structure::occurrences(d, &to)
            .into_iter()
            .map(|o| (o.view_part, o.pose))
            .collect();
        for o in &occ {
            if let Some(p) = at.get(&o.view_part)
                && *p != o.pose
            {
                moved.insert(o.view_part, pose_matrix(&o.pose.inverse().then(p)));
            }
        }
    }
    if cache.moved != moved {
        cache.moved = moved;
    }
    let mut sources: Vec<ElementId> = occ.iter().map(|o| o.element).collect();
    if let Some(l) = &layout {
        for g in &l.groups {
            sources.extend(g.inner.iter().map(|o| o.element));
        }
    }
    sources.sort();
    sources.dedup();
    let mut srcs = Vec::new();
    let mut waiting = false;
    let mut progress = (0, 0);
    // One budget for the frame, not one for each studio (an assembly of fifty studios still
    // building waited up to fifty times as long).
    let deadline = budget.map(|b| web_time::Instant::now() + b);
    for s in &sources {
        let left = deadline.map(|t| t.saturating_duration_since(web_time::Instant::now()));
        let (b, current) = asm.build_within(d, *s, left);
        waiting |= !current;
        let (done, total) = asm.progress_of(*s);
        progress = (progress.0 + done, progress.1 + total);
        if let Some(b) = b {
            let e = d.element(*s);
            srcs.push((
                *s,
                Arc::as_ptr(&b) as usize,
                e.map(|e| e.part_props().to_vec()).unwrap_or_default(),
                e.map(|e| e.name.clone()).unwrap_or_default(),
            ));
        }
    }
    asm.partial_at = waiting.then(web_time::Instant::now);
    let progress = waiting.then_some(progress);
    if cache.assembly_progress != progress {
        cache.assembly_progress = progress;
    }
    let occ = Arc::new(occ);
    let build_ptrs: Vec<usize> = srcs.iter().map(|s| s.1).collect();
    let key: AssemblyKey = (el.id, occ.clone(), srcs, view.instances.clone());
    // The groups: made again when the layout or a build changed; else only which of their
    // placements are expanded.
    match &layout {
        None => {
            cache.set_groups(Vec::new());
            asm.groups_made = None;
        }
        Some(l) => {
            let made = (Arc::as_ptr(l) as usize, build_ptrs);
            if asm.groups_made.as_ref() != Some(&made) || cache.groups.len() != l.groups.len() {
                let builds: HashMap<ElementId, Arc<Build>> = sources
                    .iter()
                    .filter_map(|s| Some((*s, asm.builds.get(s)?.1.clone())))
                    .collect();
                let groups = draw_groups(d, l, &builds);
                cache.set_groups(groups);
                asm.groups_made = Some(made);
            }
            cache.set_group_apart(apart);
        }
    }
    if asm.placed_expanded != asm.expanded {
        asm.placed_expanded.clone_from(&asm.expanded);
    }
    if cache.assembly == Some(el.id) && asm.key.as_ref() == Some(&key) {
        if cache.rebuilding != waiting {
            cache.rebuilding = waiting;
        }
        // The key's lists are the document's own from here (equal ones, as these are, may be
        // other copies: a list put in order again), and the document placed for is this one
        // (a mate added, a name changed: nothing the parts show). The next move is told from
        // this document, not from one a few changes back.
        if !waiting
            && key.3.same(&model.instances)
            && let Some(seen) = asm.seen.as_mut().filter(|s| s.element == el.id)
        {
            if seen.doc != doc.doc {
                seen.doc = doc.doc.clone();
            }
            seen.tick = asm.doc_tick;
        }
        asm.key = Some(key);
        return;
    }
    let by_part: HashMap<PartId, InstanceId> = occ
        .iter()
        .filter(|o| o.id != o.top)
        .map(|o| (o.view_part, o.id))
        .collect();
    let by_occ: HashMap<InstanceId, PartId> = by_part.iter().map(|(p, i)| (*i, *p)).collect();
    if let Ok(mut t) = OCCURRENCES.write() {
        *t = Some((by_part, by_occ));
        OCCURRENCES_VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let builds: HashMap<ElementId, Arc<Build>> = sources
        .iter()
        .filter_map(|s| Some((*s, asm.builds.get(s)?.1.clone())))
        .collect();
    let (parts, props) = match asm.placed.get(&el.id) {
        Some((k, parts, props)) if *k == key => (parts.clone(), props.clone()),
        _ => {
            let (parts, props) = cadrs_core::assembly::occurrence_parts(
                d,
                occ.iter().cloned(),
                |e| builds.get(&e).cloned(),
                &mut asm.placed_solids,
            );
            // (Shared with the part cache: one list, not a copy for each.)
            let (parts, props) = (Arc::new(parts), Arc::new(props));
            asm.placed.retain(|e, _| doc.doc.element(*e).is_some());
            asm.placed
                .insert(el.id, (key.clone(), parts.clone(), props.clone()));
            (parts, props)
        }
    };
    // The source studios' feature appearances (faces keep their feature's colour).
    let mut appearances = Vec::new();
    for s in &sources {
        if let Some(e) = d.element(*s) {
            appearances.extend(e.feature_appearances().iter().cloned());
        }
    }
    cache.set_assembly_parts(el.id, parts, props, appearances);
    // Each board instance as a derived board's output (its frame where the instance puts it,
    // its parts the instance's), keyed by the instance's id: Edit layout in context works on it
    // as on a Part Studio's derived board (`cadrs_app_eda`'s `board_in_studio`).
    // (Top-level instances by their own id; one inside a subassembly by its board part's
    // occurrence, `crate::eda_area::instance_board`.)
    // (key, PCB Studio, board, pose, source part → view part)
    type Host = (
        FeatureId,
        ElementId,
        cadrs_core::pcb::BoardId,
        Pose,
        HashMap<PartId, PartId>,
    );
    let mut hosts: Vec<Host> = Vec::new();
    for i in &view.instances {
        let cadrs_core::assembly::InstanceSource::Studio {
            element,
            board: Some(b),
        } = i.source
        else {
            continue;
        };
        let ids = occ
            .iter()
            .filter(|o| o.top == i.id)
            .map(|o| (o.part, o.view_part))
            .collect();
        hosts.push((FeatureId(i.id.0), element, b, i.pose, ids));
    }
    for o in occ.iter().filter(|o| o.child.is_some()) {
        let Some(b) = crate::eda_area::board_of_occurrence(d, o) else {
            continue;
        };
        // Its parts: those of the same board instance (same subassembly instance, studio, board
        // and place in it: deeper down, `child` is the innermost subassembly's instance).
        let ids = occ
            .iter()
            .filter(|x| {
                x.top == o.top
                    && x.child == o.child
                    && x.element == o.element
                    && x.part.feature == o.part.feature
                    && x.in_top == o.in_top
            })
            .map(|x| (x.part, x.view_part))
            .collect();
        hosts.push((FeatureId(o.id.0), o.element, b, o.pose, ids));
    }
    let has_boards = !hosts.is_empty();
    if let Ok(mut t) = BOARD_HOSTS.write() {
        let t = t.get_or_insert_with(HashMap::new);
        // (Only this document's assemblies: a closed one's entries go.)
        t.retain(|a, _| doc.doc.element(*a).is_some());
        t.insert(el.id, hosts.iter().map(|h| (h.0, h.1, h.2)).collect());
    }
    let mut boards = HashMap::new();
    for (key, element, b, p, ids) in hosts {
        let Some(out) = builds
            .get(&element)
            .and_then(|x| x.derived.get(&cadrs_core::pcb::board_feature(b)))
        else {
            continue;
        };
        let id = |q: &PartId| ids.get(q).copied();
        let mut mine = cadrs_core::derived::DerivedOutput {
            parts: out.parts.iter().filter_map(id).collect(),
            boards: out
                .boards
                .iter()
                .filter_map(|c| {
                    let f = c.frame;
                    let frame = cadrs_sketch::PlaneFrame {
                        origin: p.apply(f.origin),
                        u: p.rotate(f.u),
                        v: p.rotate(f.v),
                    };
                    Some(cadrs_core::derived::BoardCopy {
                        part: id(&c.part)?,
                        frame,
                        thickness: c.thickness,
                    })
                })
                .collect(),
            footprints: out
                .footprints
                .iter()
                .filter_map(|(q, f)| Some((id(q)?, *f)))
                .collect(),
            ..Default::default()
        };
        // Its components running into the other instances, hidden or not (on their meshes, as
        // a Part Studio's derived board checks them).
        let solid = |p: &PartId| {
            cache
                .parts
                .iter()
                .find(|x| x.id == *p)
                .map(|x| (x.id, x.solid.arc()))
        };
        let comps: Vec<(PartId, Arc<cadrs_core::solid::Solid>)> = mine
            .footprints
            .iter()
            .filter_map(|(p, _)| solid(p))
            .collect();
        let others: Vec<(PartId, Arc<cadrs_core::solid::Solid>)> = cache
            .parts
            .iter()
            .filter(|x| !ids.values().any(|v| *v == x.id))
            .map(|x| (x.id, x.solid.arc()))
            .collect();
        if let Some(frame) = mine.boards.first().map(|b| b.frame) {
            let c: Vec<(PartId, &Arc<cadrs_core::solid::Solid>)> =
                comps.iter().map(|(p, s)| (*p, s)).collect();
            let o: Vec<(PartId, &Arc<cadrs_core::solid::Solid>)> =
                others.iter().map(|(p, s)| (*p, s)).collect();
            mine.collisions = cadrs_core::pcb::fit::collisions(&c, &o, &frame);
        }
        boards.insert(key, mine);
    }
    if cache.derived != boards {
        cache.derived = boards;
    }
    // Sources still rebuilding: the Rebuilding… pill, and the first view's fit waits for them.
    cache.rebuilding = waiting;
    // What a change that only moves instances is told from ([`place_moved_instances`]): the
    // document as placed, and where each instance's occurrences are. Not with boards in the
    // view (their layouts are worked out from the parts' places, above), nor while the view
    // isn't the document's own.
    asm.seen = None;
    if !waiting && !has_boards && key.3.same(&model.instances) {
        let mut first_of = Vec::with_capacity(key.3.len() + 1);
        let mut k = 0;
        for inst in key.3.iter() {
            first_of.push(k as u32);
            while key.1.get(k).is_some_and(|o| o.top == inst.id) {
                k += 1;
            }
        }
        first_of.push(k as u32);
        if k == key.1.len() {
            asm.seen = Some(Seen {
                element: el.id,
                tick: asm.doc_tick,
                doc: doc.doc.clone(),
                first_of,
            });
        }
    }
    asm.key = Some(key);
}

/// What a click picks in an assembly: the origin, and faces, edges and vertices of instances.
pub fn pick_filter() -> PickFilter {
    PickFilter {
        origin: true,
        faces: true,
        edges: true,
        ..PickFilter::none()
    }
}

/// The instance a pick is on (a face, edge or vertex of it, or the whole instance).
pub fn instance_of(p: &Pick) -> Option<InstanceId> {
    p.part().map(InstanceId::of_part)
}

/// The active tab, if it is an assembly.
pub fn active_assembly(doc: &ActiveDocument) -> Option<ElementId> {
    doc.active_element()
        .filter(|e| e.assembly_model().is_some())
        .map(|e| e.id)
}

/// The instances selected (in the list or the view; a face or edge selects its instance).
pub fn selected_instances(selection: &Selection) -> Vec<InstanceId> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in &selection.0 {
        if let Some(i) = instance_of(p)
            && seen.insert(i)
        {
            out.push(i);
        }
    }
    out
}

/// The points of the shown instances of the active assembly, for zoom to fit.
pub fn shown_points(doc: &ActiveDocument) -> Vec<Vec3> {
    let Some(model) = doc.active_element().and_then(|e| e.assembly_model()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for o in cadrs_core::assembly::structure::occurrences(&doc.doc, model)
        .iter()
        .filter(|o| !o.hidden)
    {
        let Some(el) = doc.doc.element(o.element) else {
            continue;
        };
        let build = cadrs_core::rebuild::build(&el.part_features());
        let Some(p) = build.part(o.part) else {
            continue;
        };
        out.extend(p.solid.positions.iter().map(|q| {
            let w = o.pose.apply(*q);
            Vec3::new(w[0] as f32, w[1] as f32, w[2] as f32)
        }));
    }
    out
}

/// A mate type's name as the interface shows it: [`MateType::label`] in the current language
/// (a new mate's name, "Revolute 1", is made from the English one: it is document data).
///
/// [`MateType::label`]: cadrs_core::assembly::mate::MateType::label
pub fn mate_type_name(t: cadrs_core::assembly::mate::MateType) -> String {
    use cadrs_core::assembly::mate::MateType;
    cadrs_ui::i18n::tr(match t {
        MateType::Fastened => "asm-mate-type-fastened",
        MateType::Revolute => "asm-mate-type-revolute",
        MateType::Slider => "asm-mate-type-slider",
        MateType::Cylindrical => "asm-mate-type-cylindrical",
        MateType::PinSlot => "asm-mate-type-pin-slot",
        MateType::Planar => "asm-mate-type-planar",
        MateType::Ball => "asm-mate-type-ball",
        MateType::Parallel => "asm-mate-type-parallel",
        MateType::Tangent => "asm-mate-type-tangent",
        MateType::Width => "asm-mate-type-width",
    })
}

/// A relation type's name as the interface shows it: [`RelationType::label`] in the current
/// language (a new relation's name is made from the English one).
///
/// [`RelationType::label`]: cadrs_core::assembly::relation::RelationType::label
pub fn relation_type_name(t: cadrs_core::assembly::relation::RelationType) -> String {
    use cadrs_core::assembly::relation::RelationType;
    cadrs_ui::i18n::tr(match t {
        RelationType::Gear => "asm-relation-type-gear",
        RelationType::RackPinion => "asm-relation-type-rack-pinion",
        RelationType::Screw => "asm-relation-type-screw",
        RelationType::Linear => "asm-relation-type-linear",
    })
}

/// A mate DOF's name as menus show it: [`Dof::label`] ("X", "Y", "Z", "Z angle"), the angle's
/// in the current language.
///
/// [`Dof::label`]: cadrs_core::assembly::mate::Dof::label
pub fn dof_name(d: cadrs_core::assembly::mate::Dof) -> String {
    match d {
        cadrs_core::assembly::mate::Dof::Angle => cadrs_ui::i18n::tr("asm-dof-z-angle"),
        _ => d.label().to_string(),
    }
}

/// Runs an assembly command on the active assembly.
pub fn run(world: &mut World, cmd: &dyn cadrs_core::Command) -> bool {
    let Some(mut doc) = world.get_resource_mut::<ActiveDocument>() else {
        return false;
    };
    match doc.execute(cmd) {
        Ok(()) => true,
        Err(e) => {
            warn!("assembly: {e}");
            false
        }
    }
}

/// Shared by the instance menu and keyboard: remove placements in one undo step, retaining
/// their source parts and clearing picks of the removed instances only after success.
fn delete_instances(world: &mut World, element: ElementId, instances: Vec<InstanceId>) {
    if instances.is_empty()
        || !run(
            world,
            &cadrs_core::assembly::commands::DeleteInstances {
                element,
                instances: instances.clone(),
            },
        )
    {
        return;
    }
    world
        .resource_mut::<Selection>()
        .0
        .retain(|p| instance_of(p).is_none_or(|i| !instances.contains(&i)));
}

/// A selection to make once the view shows `element` (Switch to: the source part is selected
/// in its Part Studio, after the tab change cleared the selection).
#[derive(Resource, Debug, Clone, Default)]
pub struct PendingSelection(pub Option<(ElementId, Vec<Pick>)>);

fn apply_pending_selection(
    mut pending: ResMut<PendingSelection>,
    view: Res<crate::viewport::ViewportView>,
    mut selection: ResMut<Selection>,
) {
    let Some((el, picks)) = pending.0.clone() else {
        return;
    };
    if view.element == Some(el) {
        selection.0 = picks;
        pending.0 = None;
    }
}

/// Picks of instances that are gone (deleted, or replaced by a Replicate edit) leave the
/// selection, so an undo that brings them back doesn't bring them back selected (P3B.8 judge).
fn prune_selection(
    doc: Option<Res<ActiveDocument>>,
    cache: Res<PartCache>,
    mut selection: ResMut<Selection>,
) {
    let Some(doc) = doc else { return };
    if active_assembly(&doc).is_none()
        || !(doc.is_changed() || cache.is_changed())
        || cache.assembly != doc.active
    {
        return;
    }
    if selection.0.is_empty() {
        return;
    }
    // An instance's pick is on any part of it (a subassembly's row picks `PartId(S, 0)`):
    // its own part, or its first inside; failing those, any part of it (looked for through
    // the parts, which is rare: a set of every instance was made on every change).
    let there = |part: PartId| {
        let instance = InstanceId::of_part(part);
        cache.part(PartId::new(part.feature, 0)).is_some()
            || cache.part(PartId::new(part.feature, 1)).is_some()
            || cache
                .parts
                .iter()
                .any(|p| InstanceId::of_part(p.id) == instance)
    };
    let gone = |p: &Pick| p.part().is_some_and(|part| !there(part));
    if selection.0.iter().any(gone) {
        selection.0.retain(|p| !gone(p));
    }
}

/// Assembly shortcuts, including deletion of the selected instances through undo/redo.
#[allow(clippy::too_many_arguments)]
fn assembly_keys(
    mut keys_in: MessageReader<KeyboardInput>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<InputFocus>,
    q_fields: Query<(), With<cadrs_ui::KeyboardField>>,
    q_dialogs: Query<(), With<cadrs_ui::DialogRoot>>,
    q_features: Query<(), With<cadrs_ui::FeatureDialogState>>,
    doc: Option<Res<ActiveDocument>>,
    highlight: Res<PlaneHighlight>,
    insert: Option<Res<insert::InsertSession>>,
    mut was_typing: Local<bool>,
    mut commands: Commands,
) {
    let Some(doc) = doc else {
        keys_in.clear();
        return;
    };
    let Some(element) = active_assembly(&doc) else {
        keys_in.clear();
        return;
    };
    // A field that just took Enter or Esc (and dropped the focus) still counts as typing.
    let typing_now = focus.get().is_some_and(|e| q_fields.contains(e));
    let typing = typing_now || *was_typing;
    *was_typing = typing_now;
    let modifiers = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]);
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let ctrl = keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]);
    for k in keys_in.read() {
        if k.state != ButtonState::Pressed || typing || !q_dialogs.is_empty() {
            continue;
        }
        // Ctrl+C / Ctrl+V: the instance clipboard (A15.13).
        if ctrl && !shift {
            match k.shortcut_code() {
                KeyCode::KeyC => {
                    commands.queue(|world: &mut World| {
                        let selected = selected_instances(world.resource::<Selection>());
                        copy_instances(world, &selected);
                    });
                }
                KeyCode::KeyV => {
                    commands.queue(|world: &mut World| {
                        // A tab on the clipboard, copied last: this Ctrl+V pasted it.
                        if world
                            .get_resource::<crate::tab_clipboard::TabClipboard>()
                            .is_some_and(|t| t.claimed)
                        {
                            return;
                        }
                        let hover = world.resource::<bevy::picking::hover::HoverMap>();
                        let over = hover
                            .get(&bevy::picking::pointer::PointerId::Mouse)
                            .is_some_and(|hits| {
                                hits.keys().any(|e| {
                                    world.get::<crate::viewport::ViewportArea>(*e).is_some()
                                })
                            });
                        let at = over
                            .then(|| world.resource::<crate::viewport::ViewportDrag>().pointer());
                        paste_instance(world, at);
                    });
                }
                _ => {}
            }
            continue;
        }
        if modifiers {
            continue;
        }
        // The mate, Group and Animate dialogs: Enter accepts, Esc cancels.
        if k.shortcut_code() == KeyCode::Escape || k.shortcut_code() == KeyCode::Enter {
            let esc = k.shortcut_code() == KeyCode::Escape;
            commands.queue(move |world: &mut World| {
                if world.contains_resource::<animate::AnimateSession>() {
                    world.remove_resource::<animate::AnimateSession>();
                    animate::stop(world);
                } else if world.contains_resource::<connector_tool::ConnectorSession>() {
                    if esc {
                        connector_tool::cancel(world);
                    } else {
                        connector_tool::accept(world);
                    }
                } else if world.contains_resource::<mate_dialog::MateSession>() {
                    if esc {
                        mate_dialog::cancel(world);
                    } else {
                        mate_dialog::accept(world);
                    }
                } else if world.contains_resource::<group_dialog::GroupSession>() {
                    if esc {
                        world.remove_resource::<group_dialog::GroupSession>();
                    } else {
                        group_dialog::accept(world);
                    }
                }
            });
            continue;
        }
        match k.shortcut_code() {
            KeyCode::Delete | KeyCode::Backspace
                if !k.repeat && insert.is_none() && q_features.is_empty() =>
            {
                commands.queue(move |world: &mut World| {
                    let instances = selected_instances(world.resource::<Selection>());
                    if !instances.is_empty() {
                        delete_instances(world, element, instances);
                        return;
                    }
                    // #64: with no instance selected, the mate selected in the list (its row
                    // stays highlighted while parts are picked, so it is only the fallback).
                    if let Some(mate) = world
                        .get_resource_mut::<mate_display::MateSelection>()
                        .and_then(|mut s| s.0.take())
                    {
                        let mates = vec![mate];
                        run(world, &DeleteMateFeatures { element, mates });
                    }
                });
            }
            KeyCode::KeyM if !shift => {
                commands.queue(|world: &mut World| {
                    mate_dialog::open_mate_dialog(
                        world,
                        cadrs_core::assembly::mate::MateType::Fastened,
                    )
                });
            }
            // A14.1: all mates shown or hidden.
            KeyCode::KeyJ if !shift => {
                commands.queue(|world: &mut World| {
                    let Some(model) = world
                        .get_resource::<ActiveDocument>()
                        .and_then(|d| d.active_element()?.assembly_model().cloned())
                    else {
                        return;
                    };
                    world
                        .resource_mut::<mate_display::MateDisplay>()
                        .toggle_all(&model);
                });
            }
            // A14.4: show mates mode.
            KeyCode::KeyH if !shift => {
                commands.queue(|world: &mut World| {
                    let mut d = world.resource_mut::<mate_display::MateDisplay>();
                    d.mode = !d.mode;
                    if !d.mode {
                        d.pinned.clear();
                    }
                });
            }
            KeyCode::KeyI if !shift && insert.is_none() => {
                commands.queue(insert::open_insert_dialog);
            }
            KeyCode::KeyY if !shift => {
                let hovered = highlight.viewport.as_ref().and_then(instance_of);
                if let Some(i) = hovered {
                    commands.queue(move |world: &mut World| {
                        run(
                            world,
                            &cadrs_core::assembly::commands::SetInstancesHidden {
                                element,
                                instances: vec![i],
                                hidden: true,
                            },
                        );
                    });
                }
            }
            KeyCode::KeyY => {
                commands.queue(move |world: &mut World| menu::show_all_instances(world, element));
            }
            _ => {}
        }
    }
}

/// The parts of the view that show instances (a subassembly instance: all of its parts).
pub fn view_parts(cache: &PartCache, instances: &[InstanceId]) -> Vec<PartId> {
    // Each instance's parts looked up (its own, `PartId(i, 0)`, or a subassembly's,
    // `PartId(i, k)` from 1 to the last it has), in the view's order: every part of the view was asked whether it is one of them, for each of them.
    let mut at: Vec<usize> = Vec::new();
    for i in instances {
        let own = i.part_id();
        at.extend(cache.place_of(own));
        for k in 1..=cache.last_part_index(own.feature) {
            at.extend(cache.place_of(PartId::new(own.feature, k)));
        }
    }
    at.sort_unstable();
    at.dedup();
    at.into_iter()
        .filter_map(|k| cache.parts.get(k).map(|p| p.id))
        .collect()
}

/// The part id an instance has in the view.
pub fn part_of(i: InstanceId) -> PartId {
    i.part_id()
}

#[cfg(test)]
mod rebuild_tests {
    use super::*;

    #[test]
    fn a_full_rebuild_builds_the_source_studios_again() {
        let doc = cadrs_core::Document::new("Full rebuild");
        let studio = doc.elements[0].id;
        let mut asm = AssemblyParts::default();
        let first = asm.build(&doc, studio).expect("the studio's build");
        // Unchanged features: the same build.
        assert!(Arc::ptr_eq(&first, &asm.build(&doc, studio).unwrap()));
        // Full rebuild: a new one, kept from then on.
        asm.rebuild_again();
        let again = asm.build(&doc, studio).unwrap();
        assert!(!Arc::ptr_eq(&first, &again));
        assert!(Arc::ptr_eq(&again, &asm.build(&doc, studio).unwrap()));
    }
}

#[cfg(test)]
mod moved_tests {
    use super::*;
    use cadrs_core::samples::bench;

    /// The view's parts of `doc`'s benchmark assembly, placed from nothing.
    fn placed(doc: &ActiveDocument) -> (PartCache, AssemblyParts) {
        let (mut cache, mut asm) = (PartCache::default(), AssemblyParts::default());
        // (The document's change tick, as the part cache tells it: 0 is "not told".)
        asm.doc_tick = 5;
        let el = doc.doc.element(bench::ASSEMBLY).unwrap().clone();
        update_assembly_parts(doc, &el, &mut cache, &mut asm, None);
        (cache, asm)
    }

    /// Where every part is, and what it is of.
    fn layout(
        cache: &PartCache,
    ) -> Vec<(PartId, usize, cadrs_core::assembly::Pose, Option<String>)> {
        cache
            .parts
            .iter()
            .map(|p| {
                let (seed, pose) = p.solid.placement().expect("a placement");
                (
                    p.id,
                    Arc::as_ptr(seed) as usize,
                    *pose,
                    p.mass.as_ref().map(|m| format!("{:?}", m.center_of_mass)),
                )
            })
            .collect()
    }

    /// Issue 400: a change that only moves instances places those instances' parts where
    /// they stand, and gives what placing every instance again gives: for a part instance
    /// and for a subassembly's (all of its parts), for the move and for its undo. A change
    /// of anything else places everything again.
    #[test]
    fn moved_instances_are_placed_as_placing_them_all_again_would() {
        for nest in [0, 20] {
            let spec = bench::Spec {
                nest,
                ..bench::Spec::flat(120)
            };
            let mut doc = ActiveDocument::new(bench::document(spec));
            doc.active = Some(bench::ASSEMBLY);
            let (mut cache, mut asm) = placed(&doc);
            assert_eq!(cache.parts.len(), 120, "nest {nest}");
            assert!(asm.seen.is_some());
            let before = layout(&cache);
            let (generation, shape) = (cache.generation, cache.parts.shape());

            // Two instances moved (the document changed as a command would change it).
            let moved = [bench::instance(1, false), bench::instance(3, false)];
            let at = doc
                .doc
                .elements
                .iter()
                .position(|e| e.id == bench::ASSEMBLY)
                .unwrap();
            for (k, id) in moved.iter().enumerate() {
                let i = doc.doc.elements[at].assembly.instance_mut(*id).unwrap();
                i.pose = i.pose.then(&cadrs_core::assembly::Pose {
                    rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                    translation: [7.0 + k as f64, -3.0, 11.0],
                });
            }
            asm.doc_tick += 1;
            let el = doc.doc.elements[at].clone();
            update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
            // Placed where they stand: one more generation, the same list, and the parts
            // of the two said to be the ones placed again.
            assert_eq!(cache.generation, generation + 1, "nest {nest}");
            assert_eq!(cache.parts.shape(), shape, "nest {nest}");
            let patched = cache.placed_since(generation).expect("a move alone");
            let per = if nest == 0 { 1 } else { nest };
            assert_eq!(patched.len(), 2 * per, "nest {nest}");
            assert!(asm.only_moved(asm.doc_tick - 1, asm.doc_tick));
            // As placing every instance again from nothing.
            let (fresh, _) = placed(&doc);
            assert_eq!(layout(&cache), layout(&fresh), "nest {nest}");
            assert_ne!(layout(&cache), before);
            // (And found where they are: the tree of boxes has them at their new places.)
            for id in &patched {
                let part = cache.part(*id).unwrap();
                let b = part.solid.bounds().unwrap();
                let mid = [0, 1, 2].map(|a| (b.0[a] + b.1[a]) / 2.0);
                let inside = |q: &cadrs_core::solid::Bounds| {
                    (0..3).all(|a| q.0[a] <= mid[a] && mid[a] <= q.1[a])
                };
                assert!(
                    cache.shown_passing(inside).any(|p| p.id == *id),
                    "nest {nest}"
                );
            }

            // The undo: the placements back, placed the same way.
            for id in moved {
                let was = bench::document(spec)
                    .element(bench::ASSEMBLY)
                    .unwrap()
                    .assembly
                    .instance(id)
                    .unwrap()
                    .pose;
                doc.doc.elements[at].assembly.instance_mut(id).unwrap().pose = was;
            }
            asm.doc_tick += 1;
            let el = doc.doc.elements[at].clone();
            update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
            assert_eq!(cache.generation, generation + 2, "nest {nest}");
            assert_eq!(layout(&cache), before, "nest {nest}");

            // Something else changed with a move (an instance hidden): everything is
            // placed again, and nothing says only placements changed.
            let first = bench::instance(0, false);
            {
                let i = doc.doc.elements[at].assembly.instance_mut(first).unwrap();
                i.pose.translation[0] += 5.0;
                i.hidden = true;
            }
            asm.doc_tick += 1;
            let el = doc.doc.elements[at].clone();
            let generation = cache.generation;
            update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
            assert!(cache.placed_since(generation).is_none(), "nest {nest}");
            assert!(!asm.only_moved(asm.doc_tick - 1, asm.doc_tick));
            let (fresh, _) = placed(&doc);
            assert_eq!(layout(&cache), layout(&fresh), "nest {nest}");
        }
    }

    /// Issue 400: what follows the parts by their generation is told which were placed
    /// again, and what they were kept under before; anything else that changed, or a
    /// generation too long ago, and it is told to read everything.
    #[test]
    fn placements_placed_again_are_named_by_generation() {
        let mut doc = ActiveDocument::new(bench::document(bench::Spec::flat(40)));
        doc.active = Some(bench::ASSEMBLY);
        let (mut cache, _) = placed(&doc);
        let start = cache.generation;
        assert_eq!(cache.placed_since(start), Some(vec![]));
        assert_eq!(cache.placed_since(start + 1), None);
        let ids = [cache.parts[2].id, cache.parts[5].id];
        let keys: Vec<usize> = ids
            .iter()
            .map(|id| cache.part(*id).unwrap().solid.key())
            .collect();
        cache.patch_placements(vec![ids[0]], |_| {});
        cache.patch_placements(vec![ids[1]], |_| {});
        assert_eq!(cache.placed_since(start), Some(ids.to_vec()));
        assert_eq!(cache.placed_since(start + 1), Some(vec![ids[1]]));
        assert_eq!(cache.replaced_since(start), keys);
        assert_eq!(cache.replaced_since(start + 1), keys[1..].to_vec());
        // The parts are found by id as before: their places didn't change.
        assert_eq!(cache.part(ids[1]).map(|p| p.id), Some(ids[1]));
        // Another change of the parts between: no longer placements alone.
        cache.generation += 1;
        cache.patch_placements(vec![ids[0]], |_| {});
        assert_eq!(cache.placed_since(start), None);
        assert_eq!(cache.placed_since(cache.generation - 1), Some(vec![ids[0]]));
    }
}

#[cfg(test)]
mod deletion_tests {
    use super::*;
    use cadrs_core::assembly::InstanceSource;
    use cadrs_ui::input::TextInputField;

    fn scene() -> (App, ElementId, [InstanceId; 3]) {
        let mut doc = cadrs_core::Document::new("Delete instances");
        let (studio, assembly) = (doc.elements[0].id, doc.elements[1].id);
        let source = PartId::new(FeatureId::new(), 0);
        let child = Element::assembly("Subassembly");
        let child_id = child.id;
        doc.elements.push(child);
        let ids = [InstanceId::new(), InstanceId::new(), InstanceId::new()];
        doc.elements[1].assembly.instances = vec![
            Instance::new(
                ids[0],
                InstanceSource::Part {
                    element: studio,
                    part: source,
                },
                Pose::IDENTITY,
            ),
            Instance::new(
                ids[1],
                InstanceSource::Assembly { element: child_id },
                Pose::IDENTITY,
            ),
            Instance::new(
                ids[2],
                InstanceSource::Part {
                    element: studio,
                    part: source,
                },
                Pose::IDENTITY,
            ),
        ]
        .into();
        let mut active = ActiveDocument::new(doc);
        active.active = Some(assembly);
        let mut app = App::new();
        app.add_message::<KeyboardInput>()
            .insert_resource(active)
            .insert_resource(Selection(vec![Pick::Part(ids[0].part_id())]))
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<InputFocus>()
            .init_resource::<PlaneHighlight>()
            .add_systems(Update, assembly_keys);
        (app, assembly, ids)
    }

    fn press(app: &mut App, code: KeyCode, repeat: bool) {
        app.world_mut().write_message(KeyboardInput {
            key_code: code,
            logical_key: bevy::input::keyboard::Key::Delete,
            state: ButtonState::Pressed,
            text: None,
            repeat,
            window: Entity::PLACEHOLDER,
        });
        app.update();
    }

    #[test]
    fn delete_and_backspace_remove_selected_instances_in_one_undo_step() {
        for key in [KeyCode::Delete, KeyCode::Backspace] {
            let (mut app, element, ids) = scene();
            let before = app.world().resource::<ActiveDocument>().doc.clone();
            let face = cadrs_sketch::FaceName::new(
                ids[0].0,
                cadrs_sketch::FaceOrigin::Unnamed { index: 0 },
            );
            app.world_mut().resource_mut::<Selection>().0 = vec![
                Pick::Part(ids[0].part_id()),
                Pick::Face(ids[0].part_id(), face),
                Pick::Part(PartId::new(FeatureId(ids[1].0), 1)),
            ];
            press(&mut app, key, false);
            let active = app.world().resource::<ActiveDocument>();
            let remaining = &active.doc.element(element).unwrap().assembly.instances;
            assert_eq!(remaining.len(), 1);
            assert_eq!(remaining[0].id, ids[2]);
            assert_eq!(
                active.doc.elements[0], before.elements[0],
                "source studio must remain intact"
            );
            assert_eq!(
                active.doc.elements[2], before.elements[2],
                "source subassembly must remain intact"
            );
            assert_eq!(active.history.undo_len(), 1);
            assert!(app.world().resource::<Selection>().0.is_empty());
            let mut active = app.world_mut().resource_mut::<ActiveDocument>();
            assert!(active.undo().is_some());
            assert_eq!(active.doc, before);
            assert!(active.redo().is_some());
            assert_eq!(
                active
                    .doc
                    .element(element)
                    .unwrap()
                    .assembly
                    .instances
                    .len(),
                1
            );
        }
    }

    #[test]
    fn delete_removes_the_mate_selected_in_the_list() {
        use cadrs_core::assembly::mate::{MateFeature, MateId, MateKind};
        let (mut app, element, ids) = scene();
        let mate = MateId::new();
        let group = MateKind::Group {
            instances: vec![ids[0], ids[2]],
        };
        let mut active = app.world_mut().resource_mut::<ActiveDocument>();
        let asm = &mut active.doc.elements[1].assembly;
        asm.mates = vec![MateFeature::new(mate, "Group 1", group)].into();
        app.world_mut().resource_mut::<Selection>().0.clear();
        app.insert_resource(mate_display::MateSelection(Some(mate)));
        press(&mut app, KeyCode::Delete, false);
        let active = app.world().resource::<ActiveDocument>();
        let asm = &active.doc.element(element).unwrap().assembly;
        assert!(asm.mates.is_empty());
        assert_eq!(asm.instances.len(), 3);
        assert_eq!(active.history.undo_len(), 1);
        let sel = app.world().resource::<mate_display::MateSelection>();
        assert_eq!(sel.0, None);
    }

    #[test]
    fn selected_instances_win_over_the_selected_mate() {
        use cadrs_core::assembly::mate::{MateFeature, MateId, MateKind};
        let (mut app, element, ids) = scene();
        let mate = MateId::new();
        let group = MateKind::Group {
            instances: vec![ids[1], ids[2]],
        };
        let mut active = app.world_mut().resource_mut::<ActiveDocument>();
        let asm = &mut active.doc.elements[1].assembly;
        asm.mates = vec![MateFeature::new(mate, "Group 1", group)].into();
        app.insert_resource(mate_display::MateSelection(Some(mate)));
        press(&mut app, KeyCode::Delete, false);
        let asm = &app.world().resource::<ActiveDocument>().doc;
        let asm = &asm.element(element).unwrap().assembly;
        assert_eq!(asm.instances.len(), 2);
        assert_eq!(asm.mates.len(), 1);
    }

    #[test]
    fn deletion_shortcut_respects_focus_dialogs_repeats_and_empty_selection() {
        for guard in 0..7 {
            let (mut app, _, _) = scene();
            let before = app.world().resource::<ActiveDocument>().doc.clone();
            match guard {
                0 => app.world_mut().resource_mut::<Selection>().0.clear(),
                1 => {
                    let field = app.world_mut().spawn(TextInputField).id();
                    app.insert_resource(InputFocus::from_entity(field));
                }
                2 => {
                    app.world_mut().spawn(cadrs_ui::DialogRoot);
                }
                3 => {
                    app.world_mut().spawn(cadrs_ui::FeatureDialogState {
                        title: "Insert".into(),
                        valid: true,
                        error: false,
                    });
                }
                4 => app
                    .world_mut()
                    .resource_mut::<ButtonInput<KeyCode>>()
                    .press(KeyCode::ControlLeft),
                5 => {
                    let studio = before.elements[0].id;
                    app.world_mut().resource_mut::<ActiveDocument>().active = Some(studio);
                }
                _ => {}
            }
            press(&mut app, KeyCode::Delete, guard == 6);
            let active = app.world().resource::<ActiveDocument>();
            assert_eq!(active.doc, before, "guard {guard}");
            assert_eq!(active.history.undo_len(), 0, "guard {guard}");
        }
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use cadrs_core::samples::step_stool as ss;

    fn v3(p: [f64; 3]) -> Vec3 {
        Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
    }

    /// A live preview leaves the solids where they are and moves the parts as drawn, exactly
    /// where placing them would put them; once it isn't live, they are placed as before.
    #[test]
    fn a_live_preview_moves_the_parts_as_drawn_not_their_solids() {
        let mut doc = ActiveDocument::new(ss::document().unwrap());
        doc.active = Some(ss::ASSEMBLY);
        let el = doc.active_element().unwrap().clone();
        let (mut cache, mut asm) = (PartCache::default(), AssemblyParts::default());
        update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
        let before: Vec<_> = cache.parts.iter().map(|p| p.solid.clone()).collect();
        let generation = cache.generation;
        let model = el.assembly_model().unwrap();
        let inst = model.instances.iter().find(|i| !i.fixed).unwrap();
        let to = inst
            .pose
            .then(&Pose::rotation_about([0.0; 3], [0.0, 0.0, 1.0], 0.5))
            .then(&Pose::translation([30.0, -10.0, 5.0]));
        asm.preview.insert(inst.id, to);
        asm.live = true;
        update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
        assert_eq!(
            cache.generation, generation,
            "a live drag regenerates nothing"
        );
        for (p, s) in cache.parts.iter().zip(&before) {
            assert!(p.solid.ptr_eq(s), "{}", p.name);
        }
        let part = inst.id.part_id();
        assert_eq!(cache.moved.keys().collect::<Vec<_>>(), vec![&part]);
        // Not live: the solids placed at the preview are where the move draws them.
        let m = cache.moved[&part];
        let drawn: Vec<Vec3> = cache
            .parts
            .iter()
            .find(|p| p.id == part)
            .unwrap()
            .solid
            .positions
            .iter()
            .map(|q| m.transform_point3(v3(*q)))
            .collect();
        asm.live = false;
        update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
        assert!(cache.moved.is_empty());
        let placed = &cache.parts.iter().find(|p| p.id == part).unwrap().solid;
        assert_eq!(placed.positions.len(), drawn.len());
        for (a, b) in placed.positions.iter().zip(&drawn) {
            assert!(v3(*a).distance(*b) < 1e-3, "{a:?} drawn at {b:?}");
        }
    }

    /// Dragging a part of a rigid subassembly the drag poses (a robot of a grid) draws that
    /// part moved and nothing else: not the whole subassembly moved as the part was, which
    /// flung the robot about while the drag lasted.
    #[test]
    fn a_live_preview_of_a_posed_subassembly_moves_its_part_alone() {
        let mut doc = ss::document().unwrap();
        let mut parent = Element::assembly("Grid");
        let top = InstanceId::new();
        parent.assembly.instances = vec![cadrs_core::assembly::Instance::new(
            top,
            cadrs_core::assembly::InstanceSource::Assembly {
                element: ss::ASSEMBLY,
            },
            Pose::translation([500.0, 0.0, 0.0]),
        )]
        .into();
        let parent_id = parent.id;
        doc.elements.push(parent);
        let mut doc = ActiveDocument::new(doc);
        doc.active = Some(parent_id);
        let el = doc.active_element().unwrap().clone();
        let (mut cache, mut asm) = (PartCache::default(), AssemblyParts::default());
        update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
        let occ = asm.key.as_ref().unwrap().1.clone();
        assert!(occ.len() >= 2, "the subassembly has parts");
        let o = &occ[1];
        let to = o
            .pose
            .then(&Pose::rotation_about([0.0; 3], [0.0, 0.0, 1.0], 0.5));
        asm.preview.insert(o.id, to);
        asm.flexed = vec![top];
        asm.live = true;
        update_assembly_parts(&doc, &el, &mut cache, &mut asm, None);
        assert_eq!(cache.moved.keys().collect::<Vec<_>>(), vec![&o.view_part]);
        let m = cache.moved[&o.view_part];
        let want = pose_matrix(&o.pose.inverse().then(&to));
        assert!(m.abs_diff_eq(want, 1e-4), "{m:?} != {want:?}");
    }
}
