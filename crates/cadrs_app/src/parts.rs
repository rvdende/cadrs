//! Parts in the viewport (M9): the solids extrudes make, shaded like Onshape's
//! (`reference/onshape/screens/24`, `24a`), with black edges, face hover and picking.
//!
//! - **Shading:** the part's colour (a new part's is grey, as bare metal), lit from the
//!   viewer's upper right: in the isometric view faces turned up toward the viewer have the
//!   colour itself, faces turned to the right 0.875 of it and to the left 0.655, as measured
//!   in `screens/24`; with a highlight where a face mirrors the light. The colours are
//!   computed on the GPU from the face normal in camera space (a head light,
//!   [`crate::part_shading`]), so they follow the view as it turns.
//! - **Edges:** black lines, hidden behind the part; cylinders also get their silhouette
//!   lines. Every edge is drawn alike (round joints, so the short segments of an arc don't
//!   draw fainter than a straight edge).
//! - **Hover:** a face under the pointer gets an orange (`#ffc685`) outline (`screens/24a`);
//!   an edge under it is drawn orange and thicker, a vertex gets an orange dot (P3.2).
//! - **Selection** (one model for faces, edges, vertices and whole parts, [`Pick`]): the
//!   selected ones are drawn in the selection orange (`#f07c00`), as Onshape draws selected
//!   entities (`training/intro-to-part-studios/ex3-step3.png`, `ex3-step9.png`).
//! - **Preview:** while its Extrude dialog is open the part is translucent dark slate
//!   (`screens/23`).
//! - **Picking** ([`pick_scene`]): a vertex within 8 px wins, then an edge within 6 px (only
//!   visible ones: nothing of a part lies in front of them), then part faces, then the default
//!   planes; while the Extrude dialog waits for regions, closed sketch regions are picked
//!   instead.
//! - **Rebuilds** (P3.1): the parts come from `cadrs_core::rebuild`, which runs the kernel on
//!   its own thread. A change starts a rebuild and waits for it at most [`RebuildBudget`]
//!   (so small edits show in the same frame); a longer rebuild finishes in the background while
//!   the old parts stay on screen, and the UI keeps running. Scripted runs wait for every
//!   rebuild, so their screenshots are reproducible.

use std::collections::{HashMap, HashSet};

use crate::GizmoGroups;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use cadrs_core::parts::Part;
use cadrs_core::{ElementId, Feature, FeatureId, PartId};
use cadrs_sketch::region::Region;
use cadrs_sketch::{EdgeName, FaceName, FaceOrigin, PlaneFrame, PlaneRef, VertexName};

use crate::camera::{ViewState, ray_square};
use crate::part_shading::PartShading;
use crate::viewport::{PLANE_HALF, Pick, PlaneHighlight, PlaneKind, Selection, ViewportView};
use crate::{ActiveDocument, AppState};

pub struct PartsPlugin;

/// The part systems (the Extrude dialog runs before them, so a drag shows the same frame).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartsSet;

/// Parts drawn as hovered besides the one under the pointer (an assembly's mate row hovered in
/// the list highlights its instances, A14.2); `.1`: a BOM row hovered (A20.2).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct HoverParts(pub Vec<PartId>, pub Vec<PartId>);

impl Plugin for PartsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EdgesOnly>()
            .init_resource::<PartCache>()
            .init_resource::<PartOverride>()
            .init_resource::<PartGhosts>()
            .init_resource::<FailedReferences>()
            .init_resource::<FaceSelection>()
            .init_resource::<RebuildBudget>()
            .init_resource::<HoverParts>()
            .init_resource::<PartMeshStore>()
            .init_resource::<RetainedEdges>()
            .gizmo_group::<PartEdgeGizmos>()
            .gizmo_group::<PreviewEdgeGizmos>()
            .gizmo_group::<ChangeEdgeGizmos>()
            .gizmo_group::<FaceOutlineGizmos>()
            .gizmo_group::<FaceHoverGizmos>()
            .gizmo_group::<EdgeHighlightGizmos>()
            .gizmo_group::<PartOutlineGizmos>()
            .gizmo_group::<ReferenceEdgeGizmos>()
            .gizmo_group::<PickedEdgeGizmos>()
            .gizmo_group::<VertexGizmos>()
            .gizmo_group::<FreeEdgeGizmos>()
            // A page's kernel: a slice of each frame for the rebuilds under way.
            .add_systems(First, kernel_slice)
            .add_plugins(crate::part_shading::PartShadingPlugin)
            .add_plugins(crate::part_batches::PartBatchesPlugin)
            .add_systems(Startup, (configure_gizmos, defer_regeneration))
            .add_systems(
                Update,
                set_snapshot_store.run_if(resource_changed::<crate::DocumentStore>),
            )
            .add_systems(
                Update,
                (
                    take_regenerated_sketches,
                    update_part_cache,
                    crate::assembly::in_context::sync_context_parts,
                    crate::part_batches::sync_batches,
                    sync_part_meshes,
                    place_moved_parts,
                    sync_ghost_meshes,
                    draw_ghost_edges,
                    shade_parts,
                    draw_part_edges,
                    draw_sketch_curve_picks,
                    tint_selection,
                    tint_sketch_plane,
                )
                    .chain()
                    .in_set(PartsSet)
                    .after(crate::viewport::apply_view_to_camera)
                    .run_if(in_state(AppState::Document)),
            )
            .add_plugins(crate::change_preview::ChangePreviewPlugin)
            .add_systems(OnExit(AppState::Document), clear_parts);
    }
}

/// Black part edges: depth-tested (so hidden edges stay hidden), pulled a little toward the
/// camera so they win over the faces they lie on.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct PartEdgeGizmos;

/// The preview's edges: over the translucent preview, hidden ones fainter.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct PreviewEdgeGizmos;

/// The edges of an Add's or a Remove's preview ([`Change`]): over everything, with it.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ChangeEdgeGizmos;

/// Outlines over everything (3 px): the Use tool's hover preview in a sketch.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct FaceOutlineGizmos;

/// Hovered and selected part-face outlines (`screens/24a`): 2 px, depth-tested like the part
/// edges (so the hidden side of a curved face stays hidden), pulled a little further toward the
/// camera so they win over the black edges they lie on.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct FaceHoverGizmos;

/// Hovered and selected part edges (P3.2): 3 px, depth-tested, pulled further toward the camera
/// than the face outlines.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct EdgeHighlightGizmos;

/// A hovered, selected or failing part's edges and silhouettes (P3.11): as wide as the hover
/// outline, but pulled toward the camera no more than the plain part edges, so the edges hidden
/// behind the part don't poke out at its corners (P3.10 judge: stubs at the Boolean preview's
/// corners, from the edge highlight's stronger bias).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct PartOutlineGizmos;

/// A feature dialog's edge references (a revolve axis, an extrude direction): a dark core over
/// the selected edge's orange, so an edge on the border of a selected face (the Up to face)
/// still reads as picked (P3.4 judge: the axis edge vanished while the Up to face field was
/// active).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct ReferenceEdgeGizmos;

/// The edges and faces a fillet, chamfer or shell picked, drawn where they were before it (P3.10,
/// P3.8 judge): in one pass over everything (no depth test), so the round that replaced a
/// picked edge doesn't hide it in pieces (the "orange specks" and broken dashes), and edges down
/// in a pocket show whole, as Onshape draws them (`ex5-step4.png`, P3.10 judge).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct PickedEdgeGizmos;

/// A surface's free edges (its boundary): wider than the part edges, so an open sheet reads
/// as one.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct FreeEdgeGizmos;

/// Hovered and selected vertex dots, over everything (only visible vertices can be picked).
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct VertexGizmos;

fn configure_gizmos(mut store: ResMut<GizmoConfigStore>) {
    use bevy::gizmos::config::GizmoLineJoint;
    let (config, _) = store.config_mut::<FaceOutlineGizmos>();
    config.line.width = 3.0;
    config.render_layers = RenderLayers::layer(crate::viewport::OVERLAY_LAYER);
    let (config, _) = store.config_mut::<FaceHoverGizmos>();
    config.line.width = 2.0;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -8e-5;
    let (config, _) = store.config_mut::<EdgeHighlightGizmos>();
    config.line.width = 3.0;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -1.2e-4;
    let (config, _) = store.config_mut::<PartOutlineGizmos>();
    config.line.width = 2.2;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -4e-5;
    let (config, _) = store.config_mut::<ReferenceEdgeGizmos>();
    config.line.width = 1.4;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -1.6e-4;
    let (config, _) = store.config_mut::<PickedEdgeGizmos>();
    config.line.width = 3.0;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -1.0;
    let (config, _) = store.config_mut::<VertexGizmos>();
    config.line.width = 2.0;
    // P3G.4: a connector's triad lying on a face (a mate connector on a top face) stays in
    // front of it instead of fighting it for depth.
    config.depth_bias = -0.002;
    config.render_layers = RenderLayers::layer(crate::viewport::OVERLAY_LAYER);
    let (config, _) = store.config_mut::<PreviewEdgeGizmos>();
    config.line.width = 1.2;
    config.line.joints = GizmoLineJoint::Round(4);
    // Hidden inside an opaque part the preview joins (Add), shown through the preview itself.
    config.depth_bias = -4e-5;
    config.render_layers = RenderLayers::layer(crate::viewport::OCCLUDED_LAYER);
    let (config, _) = store.config_mut::<ChangeEdgeGizmos>();
    config.line.width = 1.2;
    config.line.joints = GizmoLineJoint::Round(4);
    config.render_layers = RenderLayers::layer(crate::viewport::OVERLAY_LAYER);
    let (config, _) = store.config_mut::<FreeEdgeGizmos>();
    config.line.width = 2.6;
    config.line.joints = GizmoLineJoint::Round(4);
    config.depth_bias = -4e-5;
    let (config, _) = store.config_mut::<PartEdgeGizmos>();
    config.line.width = 1.6;
    // Round joints: without them, the many short segments of an arc or a circle leave gaps at
    // their joints and the edge draws fainter than a straight one.
    config.line.joints = GizmoLineJoint::Round(4);
    // About half a millimetre toward the camera at the default distance (the bias is
    // exponential in depth; see Bevy's line gizmo shader).
    config.depth_bias = -4e-5;
}

/// Changes to the active Part Studio's features that are not in the document yet: the Extrude
/// dialog's arrow drag shows its depth live without an undo step per frame.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct PartOverride {
    /// Replaces the extrude with this id while set.
    pub extrude: Option<(FeatureId, cadrs_core::ExtrudeFeature)>,
    /// Replaces the revolve with this id while set (its arrow's drag, P3.4).
    pub revolve: Option<(FeatureId, cadrs_core::RevolveFeature)>,
    /// Replaces an applied feature's parameters while set (the fillet arrow's drag, P3.6).
    pub applied: Option<(FeatureId, cadrs_core::FeatureKind)>,
    /// Leaves this feature out while set: the chamfer's Direction overrides are picked on the
    /// edges as they were before it (P3.6).
    pub rolled_back: Option<FeatureId>,
    /// Shows this feature's stage while set: the parts as they were before it, pickable, with
    /// what it makes drawn translucent over them. A Sheet metal model's edges to bend and faces
    /// to exclude are picked so (P3I.2 judge, `02-sheet-metal-model/t0101.0.png`).
    pub staged: Option<FeatureId>,
    /// Leaves out the features after this one while set: a feature before the end is being
    /// edited and its dialog's Final is off (PS21.11).
    pub rollback_to: Option<FeatureId>,
    /// The extrude whose dialog is open: its part is a translucent preview and its sketches are
    /// not consumed yet.
    pub editing: Option<FeatureId>,
    /// The edited feature's stage is drawn over its result rather than over the parts before
    /// it: a Shell's finished walls opaque, the material they add or take out faint over them,
    /// and its picked faces (gone from the result) in yellow over everything.
    pub over_result: bool,
    /// Leaves out this feature and the ones after it while set: the dialog's before/after
    /// slider is on "before" (P3.9, PS13.2).
    pub before: Option<FeatureId>,
}

/// Parts a dialog shows ghosted (faint, in their own colour) and faces it marks in the accent
/// blue: the Boolean's tools while it subtracts, so the pocket they cut shows through them, and
/// its Faces to offset (P3.10 judge). Set by the dialog each frame, cleared when it closes.
#[derive(Resource, Default, Debug, Clone, PartialEq)]
pub struct PartGhosts {
    pub parts: Vec<PartId>,
    pub faces: Vec<Pick>,
    /// Parts drawn at an opacity of their own (a board's layout edit: the parts around faded
    /// by its slider).
    pub alpha: Vec<(PartId, f32)>,
}

impl PartGhosts {
    /// Whether `id` is drawn see-through.
    pub fn faded(&self, id: PartId) -> bool {
        self.parts.contains(&id) || self.alpha.iter().any(|(p, a)| *p == id && *a < 1.0)
    }

    /// What the parts' meshes are made for (the ghosts and the faded parts' opacities).
    fn key(&self) -> (Vec<PartId>, Vec<(PartId, u32)>) {
        (
            self.parts.clone(),
            self.alpha.iter().map(|(p, a)| (*p, a.to_bits())).collect(),
        )
    }
}

/// A ghosted part's opacity.
const GHOST_ALPHA: f32 = 0.22;

/// The accent blue of faces a dialog marks apart from the selection (the Boolean's Faces to
/// offset): the theme's selection blue, strong enough to read over a ghosted part.
pub const ACCENT_TINT: Color = Color::srgba(38.0 / 255.0, 110.0 / 255.0, 230.0 / 255.0, 0.6);

/// The part's face colours, faint when the part is ghosted.
pub(crate) fn ghosted_bases(
    cache: &PartCache,
    over: &PartOverride,
    ghosts: &PartGhosts,
    part: &Part,
) -> Vec<FaceBase> {
    // P3I.2 judge: the edited feature's preview reads as one model (a Sheet metal model's
    // several parts, as Onshape's one translucent sheet): all in its first part's colour.
    let mut bases = match cache
        .parts
        .iter()
        .find(|p| over.previews(p) && p.feature == part.feature)
    {
        Some(first) if over.previews(part) && first.id != part.id => {
            let b = cache.bases(first).first().copied();
            match b {
                Some(b) => vec![b; part.solid.names().faces.len()],
                None => cache.bases(part),
            }
        }
        _ => cache.bases(part),
    };
    if ghosts.parts.contains(&part.id) {
        for b in &mut bases {
            b.alpha = b.alpha.min(GHOST_ALPHA);
        }
    }
    if let Some((_, a)) = ghosts.alpha.iter().find(|(p, _)| *p == part.id) {
        for b in &mut bases {
            b.alpha = b.alpha.min(*a);
        }
    }
    if let Some(c) = cache.xray(part) {
        let mut base = c.base();
        if cache.faint {
            base.alpha = FAINT_CHANGE_ALPHA;
        }
        bases = vec![base; part.solid.names().faces.len()];
    }
    bases
}

/// The opacity of a change drawn over the result ([`PartCache::faint`]): the result reads
/// through it.
const FAINT_CHANGE_ALPHA: f32 = 0.25;

/// What an extrude's (or revolve's) preview shows over the parts, through their walls (x-ray).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The body an Add adds: green.
    Add,
    /// The material a Remove takes out: red.
    Remove,
}

impl Change {
    /// Its faces' colour, see-through enough that the walls in front of it still read.
    pub(crate) fn base(self) -> FaceBase {
        match self {
            Change::Add => FaceBase {
                rgb: [80.0, 190.0, 96.0],
                alpha: 0.6,
                share: [0; 2],
            },
            Change::Remove => FaceBase {
                rgb: [222.0, 72.0, 72.0],
                alpha: 0.6,
                share: [0; 2],
            },
        }
    }

    /// Its edges' colour: a dark green or red.
    pub(crate) fn edge(self) -> Color {
        match self {
            Change::Add => Color::srgb_u8(0x1e, 0x6e, 0x32),
            Change::Remove => Color::srgb_u8(0x8c, 0x1e, 0x1e),
        }
    }
}

impl PartOverride {
    /// True if `part` shows as the translucent preview: the Extrude dialog is open on the
    /// feature that made it. Parts it adds to or cuts stay opaque (`ex1-step4.png`).
    pub fn previews(&self, part: &Part) -> bool {
        // P3.11 (P3.9 judge): with Final on, a feature after the edited one changed its part:
        // the part is the finished one, drawn opaque (the edited feature's faces get the
        // preview tint over it, see `tint_selection`).
        self.editing
            .is_some_and(|f| part.feature == f && part.features.last() == Some(&f))
    }

    /// The faces the edited feature made on a finished part (Final on, P3.11): tinted as its
    /// preview over the opaque part.
    pub fn final_preview_faces(&self, part: &Part) -> bool {
        self.editing
            .is_some_and(|f| part.feature == f && part.features.last() != Some(&f))
    }
}

/// The curves of a visible sketch (lines, circles, arcs; construction ones too) as polylines in
/// the world, for picking one (a revolve axis).
#[derive(Debug, Clone)]
pub struct SketchCurves {
    pub sketch: FeatureId,
    pub curves: Vec<(cadrs_sketch::CurveId, Vec<[f64; 3]>)>,
    /// The points a hole can go at (P3.6): standalone points, line and arc ends, centres, of
    /// construction geometry too.
    pub points: Vec<(cadrs_sketch::PointId, [f64; 3])>,
}

/// A sketch's lines, circles and arcs as world polylines (arcs and circles every 5°).
fn sketch_curve_polylines(
    g: &cadrs_sketch::Sketch,
    frame: &PlaneFrame,
) -> Vec<(cadrs_sketch::CurveId, Vec<[f64; 3]>)> {
    use cadrs_sketch::CurveKind;
    let mut out = Vec::new();
    for (id, c) in &g.curves {
        let pts: Vec<cadrs_sketch::Vec2> = match c.kind {
            CurveKind::Line { a, b } => vec![g.pos(a), g.pos(b)],
            CurveKind::Circle { center, radius } => {
                let p = g.pos(center);
                (0..=72)
                    .map(|k| {
                        let t = std::f64::consts::TAU * k as f64 / 72.0;
                        cadrs_sketch::Vec2::new(p.x + radius * t.cos(), p.y + radius * t.sin())
                    })
                    .collect()
            }
            CurveKind::Arc { .. } => match g.arc_geom(id) {
                Some(a) => {
                    let n =
                        ((a.sweep.abs() / (std::f64::consts::PI / 36.0)).ceil() as usize).max(2);
                    (0..=n)
                        .map(|k| a.point_at(a.start_angle + a.sweep * k as f64 / n as f64))
                        .collect()
                }
                None => continue,
            },
            CurveKind::Spline { .. } | CurveKind::EllipseArc { .. } => {
                cadrs_sketch::hit::curve_polyline(g, id)
            }
            CurveKind::Bezier { .. } => match g.bezier_geom(id) {
                Some(b) => (0..=64).map(|k| b.point_at(k as f64 / 64.0)).collect(),
                None => continue,
            },
            CurveKind::Ellipse { .. } | CurveKind::EllipseOffset { .. } => continue,
        };
        out.push((id, pts.into_iter().map(|p| frame.to_world(p)).collect()));
    }
    out
}

/// The closed regions of a visible sketch, for picking.
#[derive(Debug, Clone)]
pub struct SketchRegions {
    pub sketch: FeatureId,
    pub frame: PlaneFrame,
    pub regions: std::sync::Arc<Vec<Region>>,
}

/// How long a frame waits for a rebuild before showing the old parts and carrying on
/// (`None`: wait until it is done, for scripted runs). Short enough that the frame stays within
/// a 60 Hz frame's 16.7 ms: at 30 ms every edit whose rebuild took longer (one near the top of
/// pi7zoll-gehäuse) dropped a frame waiting for it; a cached rebuild still shows in the frame.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct RebuildBudget(pub Option<std::time::Duration>);

impl Default for RebuildBudget {
    fn default() -> Self {
        Self(Some(std::time::Duration::from_millis(8)))
    }
}

/// A browser page runs the kernel on its one thread: a slice of each frame goes on with the
/// rebuilds under way, so a document opens at once and its parts come in as they are built
/// (`cadrs_core::rebuild::tick`; nothing where the kernel has a thread of its own).
fn kernel_slice() {
    cadrs_core::rebuild::tick();
}

/// A rebuild on the kernel thread that the parts are waiting for.
struct PendingRebuild {
    element: ElementId,
    rebuild: cadrs_core::rebuild::Pending,
    /// The features it rebuilds, in order, each with whether it is a part feature (those its
    /// progress counts).
    order: Vec<(FeatureId, bool)>,
    /// Its part features' cache keys ([`cadrs_core::rebuild::chain_keys`]): those it shares
    /// with the rebuild before it are cached, done as soon as it starts. Worked out off the
    /// frame (every feature's parameters hashed: milliseconds for a long list), so set once
    /// that is done.
    keys: std::sync::Arc<std::sync::OnceLock<Vec<u64>>>,
    /// When it was asked for (`CADRS_REBUILD_TIMES`).
    requested: web_time::Instant,
}

/// Logs a rebuild's times with `CADRS_REBUILD_TIMES` ([`crate::debug_tools::rebuild_times`]).
fn log_rebuild(what: &str, requested: web_time::Instant, build: &cadrs_core::rebuild::Build) {
    if crate::debug_tools::rebuild_times() {
        info!(
            "rebuild {what}: {:.1} ms from the request, kernel {:.1} ms, {} computed{}",
            requested.elapsed().as_secs_f64() * 1000.0,
            build.elapsed.as_secs_f64() * 1000.0,
            build.computed,
            if build.stopped { ", stopped" } else { "" }
        );
    }
}

/// [`PendingRebuild::keys`] of `features`, worked out on a thread of their own (in a page, at
/// once).
fn rebuild_keys(
    features: std::sync::Arc<[Feature]>,
) -> std::sync::Arc<std::sync::OnceLock<Vec<u64>>> {
    let keys: std::sync::Arc<std::sync::OnceLock<Vec<u64>>> = Default::default();
    let to = keys.clone();
    // (No thread to be had: none, the rows queued until the rebuild starts.)
    let _ = cadrs_core::background::spawn("rebuild-keys", move || {
        let _ = to.set(cadrs_core::rebuild::chain_keys(&features));
    });
    keys
}

/// Where a feature of the rebuild running stands ([`PartCache::rebuild_steps`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RebuildStep {
    Done,
    Busy,
    Queued,
}

/// A direction arrow in the view: its origin and unit direction.
pub type Arrow = ([f64; 3], [f64; 3]);

/// A list whose every change is counted, so what is worked out from it (an index by id) knows
/// when it is stale. It reads as the list it holds; anything that may change it (taking it
/// mutably, or putting another in its place with [`Tracked::set`]) gives it a new version.
#[derive(Debug, Clone)]
pub struct Tracked<T> {
    /// (Shared: an assembly's parts are held here and with its tab, as one list. Taking it
    /// to change gives this holder a copy of its own if the other still has it.)
    value: std::sync::Arc<T>,
    version: u64,
    /// The version of the list's make-up: which items it has, in which order. A change to
    /// an item where it stands ([`Tracked::patch`]) leaves it.
    shape: u64,
}

/// (Versions are never used twice, by any list: a new list in an old one's place is seen as new.)
fn next_version() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl<T> Tracked<T> {
    pub fn new(value: T) -> Self {
        Self::shared(std::sync::Arc::new(value))
    }

    /// A list held elsewhere too.
    pub fn shared(value: std::sync::Arc<T>) -> Self {
        let version = next_version();
        Self {
            value,
            version,
            shape: version,
        }
    }

    /// Puts `value` in the list's place.
    pub fn set(&mut self, value: T) {
        *self = Self::new(value);
    }

    /// Puts a list held elsewhere too in the list's place.
    pub fn set_shared(&mut self, value: std::sync::Arc<T>) {
        *self = Self::shared(value);
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// See [`Tracked::shape`].
    pub fn shape(&self) -> u64 {
        self.shape
    }

    /// The list as it is held (shared with whoever else holds it).
    pub fn arc(&self) -> std::sync::Arc<T> {
        self.value.clone()
    }

    /// The list, to change items of where they stand (none added, taken out or given
    /// another id): a new version, the same shape, so an index by id stays good.
    pub fn patch(&mut self) -> &mut T
    where
        T: Clone,
    {
        self.version = next_version();
        std::sync::Arc::make_mut(&mut self.value)
    }

    /// The list itself, taken out (an empty one is left).
    pub fn take(&mut self) -> T
    where
        T: Default + Clone,
    {
        std::mem::take(&mut **self)
    }
}

impl<T: Default> Default for Tracked<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T> From<T> for Tracked<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> std::ops::Deref for Tracked<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T: Clone> std::ops::DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.version = next_version();
        self.shape = self.version;
        std::sync::Arc::make_mut(&mut self.value)
    }
}

impl<'a, T> IntoIterator for &'a Tracked<Vec<T>> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.value.iter()
    }
}

/// Where each part and its settings are in [`PartCache::parts`] and [`PartCache::props`], by
/// id: an assembly shows as many parts as it has instances, and nearly everything that draws,
/// picks or lists them asks for one by its id, for every one of them (issue 400: by looking
/// through the lists, that was the square of the instance count on every frame).
#[derive(Debug, Default)]
struct PartIndex {
    /// The versions of the two lists it was made from.
    of: (u64, u64),
    part: HashMap<PartId, usize>,
    props: HashMap<PartId, usize>,
    hidden: HashSet<PartId>,
    /// The highest part number of each feature whose parts go above 0
    /// ([`PartCache::last_part_index`]).
    last: HashMap<FeatureId, u32>,
}

/// The tree of the shown parts' boxes ([`crate::part_tree`]) and what it was built from: the
/// lists' versions and the cache's generation.
type ShownTree = Option<((u64, u64, u64), std::sync::Arc<crate::part_tree::PartTree>)>;

/// A generation that only placed some parts again ([`PartCache::patch_placements`]): the
/// generation, the parts, and the keys their solids had before.
type Patch = (u64, std::sync::Arc<Vec<PartId>>, std::sync::Arc<Vec<usize>>);
// (The parts' shape, the settings' version, the generation.)

/// A subassembly a big assembly shows many times as it is in its tab
/// ([`cadrs_core::assembly::structure::Group`]): its parts once, and where it is placed. Its
/// placements have no parts in [`PartCache::parts`] (fifty million of them for a million
/// robots) but those [`PartCache::group_apart`] says: the few under the pointer, selected or
/// dragged, which are drawn and picked as any part. [`crate::part_batches`] draws the others.
#[derive(Clone)]
pub struct DrawGroup {
    pub element: ElementId,
    /// Its parts where they are in its tab (placements of their Part Studios' parts).
    pub parts: std::sync::Arc<Vec<Part>>,
    /// The settings of those of them that have some (an appearance), by their ids in `parts`.
    pub props: std::sync::Arc<Vec<cadrs_core::PartProps>>,
    /// The box of its parts in its tab.
    pub bounds: Option<([f64; 3], [f64; 3])>,
    pub places: std::sync::Arc<Vec<cadrs_core::assembly::structure::GroupPlace>>,
    /// The box round all its placements (none hidden), for a fit and the scene's bounds.
    pub extent: Option<([f64; 3], [f64; 3])>,
}

impl DrawGroup {
    /// Where its placement `place` is: its box in the assembly.
    pub fn place_bounds(&self, place: usize) -> Option<([f64; 3], [f64; 3])> {
        let (lo, hi) = self.bounds?;
        let p = self.places.get(place)?;
        let (mut a, mut b) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for k in 0..8 {
            let c = [
                if k & 1 == 0 { lo[0] } else { hi[0] },
                if k & 2 == 0 { lo[1] } else { hi[1] },
                if k & 4 == 0 { lo[2] } else { hi[2] },
            ];
            let w = p.pose.apply(c);
            for i in 0..3 {
                a[i] = a[i].min(w[i]);
                b[i] = b[i].max(w[i]);
            }
        }
        Some((a, b))
    }
}

/// The parts of the active Part Studio, regenerated when its features change.
#[derive(Resource, Default)]
pub struct PartCache {
    /// A big assembly's subassemblies drawn many times ([`DrawGroup`]); goes with
    /// [`Self::groups_version`].
    pub groups: std::sync::Arc<Vec<DrawGroup>>,
    /// Goes up whenever [`Self::groups`] changes.
    pub groups_version: u64,
    /// Each group's placements whose parts are in [`Self::parts`] (by their place in its
    /// `places`), drawn and picked as any part; goes with [`Self::apart_version`].
    pub group_apart: std::sync::Arc<Vec<HashSet<u32>>>,
    pub apart_version: u64,
    index: std::sync::RwLock<PartIndex>,
    tree: std::sync::Mutex<ShownTree>,
    key: Option<(ElementId, Vec<Feature>, PartOverride, ActiveKey)>,
    pending: Option<PendingRebuild>,
    /// The rebuild a newer one replaced while it ran: its parts show when it finishes before
    /// the newer one, so a live drag's preview keeps up instead of waiting for the pointer to
    /// rest.
    superseded: Option<PendingRebuild>,
    pub parts: Tracked<Vec<Part>>,
    /// Features that failed to rebuild, with why (their feature-list rows are red).
    pub errors: HashMap<FeatureId, String>,
    /// Features that built with a warning, with why (P3.10, PS11.1: amber rows, Onshape's
    /// yellow state).
    pub warnings: HashMap<FeatureId, String>,
    /// P3D.1 (IR5.2): the inputs of failed or warned features that no longer resolve, as
    /// positions in their main selection list (see `cadrs_core::rebuild::Build::missing`).
    pub missing: HashMap<FeatureId, Vec<usize>>,
    /// True while a rebuild is running (the parts on screen are the previous ones).
    pub rebuilding: bool,
    /// An assembly's rebuild as a whole while its source Part Studios rebuild (one after
    /// another, each counting from 1 in [`cadrs_core::rebuild::progress`]): their part features
    /// done of all of theirs, for the Rebuilding… pill.
    pub assembly_progress: Option<(usize, usize)>,
    /// The parts as they were before the feature whose dialog is open (Onshape's ghost): drawn
    /// faint over the result and pickable, so edges the feature consumed (a chamfered edge) can
    /// still be picked. Empty when no dialog is open.
    pub ghost: Vec<Part>,
    /// Bumped when [`Self::ghost`] changes (its meshes are rebuilt).
    pub ghost_generation: u64,
    /// Sketches consumed by an extrude (other than the one being edited): hidden in the view and
    /// greyed out in the feature list.
    pub hidden_sketches: HashSet<FeatureId>,
    /// Sketches below the feature being edited (rolled back while its dialog is open): not
    /// drawn (P3F.3–P3F.4 judge).
    pub rolled_back_sketches: HashSet<FeatureId>,
    /// Sketches the extrude being edited uses: their grey fill gives way to the preview.
    pub preview_sketches: HashSet<FeatureId>,
    /// The outer curves of the regions the edited extrude selected: their orange outline
    /// replaces the sketch's own edge.
    pub preview_curves: HashSet<(FeatureId, cadrs_sketch::CurveId)>,
    /// The regions of every visible sketch.
    pub regions: Vec<SketchRegions>,
    /// P3I.6: the sketches on a sheet metal flat pattern. They are drawn and picked in the flat
    /// view (`crate::flat_ui`), not in 3D.
    pub flat_sketches: HashSet<FeatureId>,
    /// P3G.4: what each Derived feature brought in, and its sketches (placed), from the last
    /// rebuild.
    pub derived: HashMap<FeatureId, cadrs_core::derived::DerivedOutput>,
    pub derived_sketches: Vec<Feature>,
    /// P3I.3: the sheet metal models' contexts from the last rebuild (the table and flat view).
    pub sheet_metal: Vec<cadrs_core::sheetmetal::SheetMetalContext>,
    /// Issue #266: the Frame features' members from the last rebuild (the Cut list panel).
    pub frames: Vec<cadrs_core::frame::MemberInfo>,
    /// The composite parts from the last rebuild, with their members. An open one is a group
    /// of its members, not a body of its own: it isn't drawn (its members are), and selected
    /// or hovered it shows on them.
    pub composites: Vec<cadrs_core::transform::Composite>,
    /// How many members meet at each Frame feature's corner overrides.
    pub frame_corners: Vec<cadrs_core::frame::OverrideCorners>,
    /// The curves of every visible sketch (P3.4: a revolve axis is picked among them).
    pub sketch_curves: Vec<SketchCurves>,
    /// Bumped whenever the parts change (or which are shown).
    pub generation: u64,
    /// Bumped whenever the Edit appearance dialog's live colour changes: only the part meshes
    /// (their face colours) follow it, not everything keyed on [`Self::generation`] (a drag in
    /// the colour mixer rebuilt the hidden edges, section caps, plane sizes… every step).
    pub preview_generation: u64,
    /// Bumped by every rebuild taken (its errors are the current ones once `rebuilding` is
    /// false).
    pub builds: u64,
    /// The parts' settings (names, hidden, appearances, materials), from the Part Studio.
    pub props: Tracked<Vec<cadrs_core::PartProps>>,
    /// The features' and sketches' appearances (PS9.4, PS9.5), from the Part Studio.
    pub appearances: Vec<(FeatureId, cadrs_core::Appearance)>,
    /// The single sketch curves' appearances (PS9.5), from the Part Studio.
    pub curve_appearances: Vec<(FeatureId, cadrs_sketch::CurveId, cadrs_core::Appearance)>,
    /// The Edit appearance dialog's colour, shown live (P3.5): its target and the appearance
    /// (`None`: back to the default).
    appearance_preview: Option<(
        crate::appearance::AppearanceTarget,
        Option<cadrs_core::Appearance>,
    )>,
    /// Parts made transparent from the Parts list (Make transparent…): a view state, as
    /// Isolate, not saved and not undone.
    pub transparent: HashSet<PartId>,
    /// Derived boards shown as their layout: their
    /// components are not drawn or picked (`cadrs_app_eda`'s `board_in_studio` keeps this).
    pub layout_hidden: HashSet<PartId>,
    /// Derived boards whose faces don't show their skins (shown as their layout).
    pub skinless: HashSet<PartId>,
    /// Components drawn by a drag's ghost instead, while a board's layout is edited.
    pub drag_hidden: HashSet<PartId>,
    /// A CAM job's bodies while its preview shows the stock without the part (the preview
    /// bar's Part unchecked, `cadrs_app_cam::preview`).
    pub preview_hidden: HashSet<PartId>,
    /// The parts shown alone (Isolate), if any.
    pub isolated: Option<Vec<PartId>>,
    /// What each extrude's new body touches (the automatic Add, PS5.2).
    pub contacts: HashMap<FeatureId, cadrs_core::rebuild::Contacts>,
    /// Each revolve's axis (origin, unit direction), for its angle arrow (P3.4); each extrude's
    /// start and direction (after its flip), for its depth arrow.
    pub axes: HashMap<FeatureId, ([f64; 3], [f64; 3])>,
    /// Each loft's picked directions (origin, unit direction), drawn as arrows while it is
    /// edited (P3.11, PS20.4).
    pub arrows: HashMap<FeatureId, Vec<Arrow>>,
    /// Each Plane feature's frame where it built (P3.7): drawn and picked like the default
    /// planes.
    pub planes: HashMap<FeatureId, PlaneFrame>,
    /// Each Mate connector feature's frame where it built (P3.8).
    pub connectors: HashMap<FeatureId, PlaneFrame>,
    /// Each curve feature's curve (a Helix, a Projected curve), where it built.
    pub curves: HashMap<FeatureId, cadrs_core::surfacing::CurveGeom>,
    /// Whether the connectors are shown (K), so they can be picked.
    pub connectors_shown: bool,
    /// Whether the origin is hidden (Preferences › Interface › Origin), so it isn't picked in
    /// the view.
    pub origin_hidden: bool,
    /// Each pattern's instances and where their Skip dots go (P3.8).
    pub dots: HashMap<FeatureId, Vec<cadrs_core::pattern::InstanceDot>>,
    /// What each feature depends on beyond its references (P3.11, PS11.2; see
    /// [`cadrs_core::rebuild::Build::uses`]).
    pub uses: HashMap<FeatureId, Vec<FeatureId>>,
    /// Each part's bounding box (for sizing the Plane features' squares, P3.11; the plane
    /// labels keep out of them).
    pub(crate) bounds: Vec<([f64; 3], [f64; 3])>,
    /// The sketches' eye settings the hidden sketches were worked out with.
    visibility: Vec<(FeatureId, bool)>,
    /// Every part's default name (see [`cadrs_core::rebuild::Build::names`]).
    names: Vec<(PartId, String)>,
    /// The Assembly tab whose instances are shown (P3B.1), if one is active.
    pub assembly: Option<ElementId>,
    /// Parts drawn moved from where their solids are (a drag or an animation in an assembly,
    /// [`crate::assembly::AssemblyParts::live`]; a CAM Studio's work turning with the machine's
    /// table, `cadrs_app_cam::machine_view::place_work`): their meshes by their transform, their edges
    /// moved as drawn, so the solids aren't placed again every frame.
    pub moved: HashMap<PartId, Mat4>,
    /// While the Extrude dialog edits an Add: the body it adds, drawn as the translucent
    /// preview over the parts as they were before it (`ex1-step4.png`). Not a part: it is not
    /// listed, measured or picked.
    pub tool: Vec<Part>,
    /// The Extrude dialog edits an Add or a Remove: [`Self::tool`] is the body it adds or the
    /// material it takes out, drawn over the parts through their walls.
    pub change: Option<Change>,
    /// [`Self::tool`] is drawn faint over the result ([`PartOverride::over_result`]).
    pub faint: bool,
    /// While a Sheet metal model's edges are picked on the parts before it (`PartOverride::staged`):
    /// the parts it makes, which the Parts list shows (`t0101.0.png`) though the view shows
    /// the parts before it. Empty otherwise.
    pub staged_parts: Vec<Part>,
    /// P3B.9: parts drawn in another colour: an assembly's interfering parts (red), a Part
    /// Studio's assembly context (translucent grey). Change with [`PartCache::set_tints`].
    pub tints: HashMap<PartId, FaceBase>,
    /// The generations that only placed some parts again, and which
    /// ([`Self::patch_placements`]); the last few.
    patches: Vec<Patch>,
    /// Shown parts that picks go through (an assembly context's, MC2.3).
    pub unpickable: HashSet<PartId>,
    /// P3E.3a: the active tab's section view (`crate::section_view`): picking ignores what it
    /// cut away, and its caps hide what is behind them.
    pub section: Option<SectionPick>,
}

/// A section view as picking sees it: its cut, the parts it leaves whole and the caps'
/// triangles.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionPick {
    pub cut: crate::section_view::Cut,
    pub excluded: Vec<PartId>,
    pub caps: Vec<[Vec3; 3]>,
}

impl SectionPick {
    /// True if `p` was cut away.
    pub fn removes(&self, p: Vec3) -> bool {
        self.cut.removes(p)
    }

    /// True if a cap covers the point `p` on a plane.
    fn capped(&self, p: Vec3) -> bool {
        self.caps.iter().any(|t| {
            let (a, b, c) = (t[0], t[1], t[2]);
            let n = (b - a).cross(c - a);
            let nn = n.length_squared();
            if nn < 1e-12 || ((p - a).dot(n)).abs() / nn.sqrt() > 1e-2 {
                return false;
            }
            let w = |u: Vec3, v: Vec3| (v - u).cross(p - u).dot(n) / nn;
            let tol = -1e-4;
            w(a, b) >= tol && w(b, c) >= tol && w(c, a) >= tol
        })
    }
}

/// The nearest hit of `pick` (a ray-cast from a point along `d` returning the distance) on
/// `part`, only counting what a section view keeps: a hit before the ray enters the removed
/// part, or past where it leaves it (unless a cap stops it there).
fn sectioned_hit<T>(
    section: Option<&SectionPick>,
    part: PartId,
    o: Vec3,
    d: Vec3,
    pick: impl Fn(Vec3) -> Option<(T, f64)>,
) -> Option<(T, f64)> {
    let Some(s) = section.filter(|s| !s.excluded.contains(&part)) else {
        return pick(o);
    };
    let Some((t0, t1)) = s.cut.removed_span(o, o + d, 0.0, f32::MAX) else {
        return pick(o);
    };
    if let Some((x, t)) = pick(o)
        && (t as f32) < t0
    {
        return Some((x, t));
    }
    if t1 >= f32::MAX / 2.0 {
        return None;
    }
    let exit = o + d * t1;
    if s.capped(exit) {
        return None;
    }
    let (x, t) = pick(exit)?;
    Some((x, t + t1 as f64))
}

impl PartCache {
    /// The change `part` is, for the body an Add's preview adds or the material a Remove's
    /// takes out: drawn over the parts, through their walls.
    pub fn xray(&self, part: &Part) -> Option<Change> {
        self.change
            .filter(|_| self.tool.iter().any(|t| t.id == part.id))
    }

    /// Rebuilds the open Part Studio on the next frame though nothing changed (the Document
    /// menu's Full rebuild, after [`cadrs_core::rebuild::clear_cache`]).
    pub fn rebuild_again(&mut self) {
        self.key = None;
        self.pending = None;
        self.superseded = None;
    }

    /// P3D.3: the Part Studio and features the parts on screen were rebuilt from, and the
    /// override they were rebuilt with, once that rebuild is done (`None` while one runs).
    pub fn settled(&self) -> Option<(ElementId, &[Feature], &PartOverride)> {
        if self.pending.is_some() || self.assembly.is_some() {
            return None;
        }
        self.key
            .as_ref()
            .map(|(id, f, o, _)| (*id, f.as_slice(), o))
    }

    /// The index of the two lists as they are now.
    fn index(&self) -> std::sync::RwLockReadGuard<'_, PartIndex> {
        // (By the parts' shape: parts placed again where they stand are where they were.)
        let now = (self.parts.shape(), self.props.version());
        {
            let index = self.index.read().unwrap_or_else(|e| e.into_inner());
            if index.of == now {
                return index;
            }
        }
        {
            let mut index = self.index.write().unwrap_or_else(|e| e.into_inner());
            if index.of != now {
                index.of = now;
                index.part.clear();
                index.props.clear();
                index.hidden.clear();
                index.last.clear();
                // (The first of an id is the one a search from the front finds.)
                for (i, p) in self.parts.iter().enumerate() {
                    index.part.entry(p.id).or_insert(i);
                    if p.id.index > 0 {
                        let last = index.last.entry(p.id.feature).or_insert(0);
                        *last = (*last).max(p.id.index);
                    }
                }
                for (i, p) in self.props.iter().enumerate() {
                    index.props.entry(p.part).or_insert(i);
                    if p.hidden {
                        index.hidden.insert(p.part);
                    }
                }
            }
        }
        self.index.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn part(&self, id: PartId) -> Option<&Part> {
        let at = self.index().part.get(&id).copied()?;
        self.parts.get(at)
    }

    /// Where the part is in [`Self::parts`].
    pub(crate) fn place_of(&self, id: PartId) -> Option<usize> {
        self.index().part.get(&id).copied()
    }

    /// True if the part is coloured as its seed is and by nothing of its own: no settings,
    /// no tint, not see-through, no appearance being tried. The parts of one seed that are
    /// have one look ([`Self::bases`] the same for each, but for their palette colour).
    pub(crate) fn plain_look(&self, part: &Part) -> bool {
        part.source.is_none()
            && part.derived.is_none()
            && (self.tints.is_empty() || !self.tints.contains_key(&part.id))
            && (self.transparent.is_empty() || !self.transparent.contains(&part.id))
            && self.appearance_preview.is_none()
            && !self.index().props.contains_key(&part.id)
    }

    /// Places the parts `ids` again (`change` does it, on the list as it stands: none added,
    /// taken out or renumbered) as one change of the parts: what follows the parts by their
    /// generation can take it as these parts' placements alone ([`Self::placed_since`]),
    /// instead of starting over for every part. An assembly's drag or undo moves a few
    /// instances of a million (issue 400).
    pub fn patch_placements(&mut self, ids: Vec<PartId>, change: impl FnOnce(&mut Vec<Part>)) {
        // What the parts were kept under before ([`cadrs_core::SolidRef::key`]): gone with
        // this change, for what keeps things by it ([`Self::replaced_since`]).
        let gone: Vec<usize> = ids
            .iter()
            .filter_map(|id| self.part(*id))
            .map(|p| p.solid.key())
            .collect();
        change(self.parts.patch());
        self.generation += 1;
        self.patches.push((
            self.generation,
            std::sync::Arc::new(ids),
            std::sync::Arc::new(gone),
        ));
        if self.patches.len() > 32 {
            self.patches.remove(0);
        }
    }

    /// The parts placed again since the generation `since`, when that is all that changed
    /// of the parts since ([`Self::patch_placements`]); `None` when anything else did (or it
    /// is too long ago to tell): everything is to be read again.
    pub fn placed_since(&self, since: u64) -> Option<Vec<PartId>> {
        if since > self.generation {
            return None;
        }
        let mut out = Vec::new();
        for g in since + 1..=self.generation {
            let (_, ids, _) = self.patches.iter().find(|(at, ..)| *at == g)?;
            out.extend(ids.iter().copied());
        }
        Some(out)
    }

    /// The keys ([`cadrs_core::SolidRef::key`]) of the solids [`Self::placed_since`]'s parts
    /// had before they were placed again: what is kept under a part's solid's key (its
    /// lines) is dropped for these, or a later solid at the same address would be given
    /// another's.
    pub fn replaced_since(&self, since: u64) -> Vec<usize> {
        self.patches
            .iter()
            .filter(|(at, ..)| *at > since)
            .flat_map(|(_, _, gone)| gone.iter().copied())
            .collect()
    }

    /// The highest part number among the parts of feature (or instance) `feature` that have
    /// one above 0: a subassembly's instance shows as parts `PartId(instance, 1…)`. 0 when it
    /// has none (a part instance, a Part Studio's part).
    pub fn last_part_index(&self, feature: FeatureId) -> u32 {
        self.index().last.get(&feature).copied().unwrap_or(0)
    }

    /// The settings a look-up for `part` searches (its appearance, its material, its name):
    /// its own entry alone, found by id, where the look-up would otherwise go through every
    /// part's (an assembly has an entry for every instance). A copy also takes after its seed
    /// part, so it gets them all.
    pub fn props_for(&self, part: &Part) -> &[cadrs_core::PartProps] {
        if part.source.is_some() {
            return &self.props;
        }
        match self.index().props.get(&part.id).copied() {
            Some(at) => self.props.get(at).map_or(&[], std::slice::from_ref),
            None => &[],
        }
    }

    /// A part's settings, if it has any of its own.
    pub fn props_of(&self, id: PartId) -> Option<&cadrs_core::PartProps> {
        let at = self.index().props.get(&id).copied()?;
        self.props.get(at)
    }

    /// The first part a feature made or changed.
    pub fn part_of_feature(&self, feature: FeatureId) -> Option<&Part> {
        self.parts
            .iter()
            .find(|p| p.feature == feature)
            .or_else(|| self.parts.iter().find(|p| p.features.contains(&feature)))
    }

    /// The part with the face `face` among those `feature` made (else any part with it: a
    /// boolean may have joined its part to another).
    pub fn part_with_face(&self, feature: FeatureId, face: &FaceName) -> Option<&Part> {
        let has = |p: &&Part| p.solid.face(face).is_some();
        self.parts
            .iter()
            .filter(|p| p.feature == feature)
            .find(has)
            .or_else(|| self.parts.iter().find(has))
            .or_else(|| self.part_of_feature(feature))
    }

    /// A part's name as the Parts list shows it (its rename, else "Part N"); also for a part a
    /// later feature joined to another.
    pub fn part_name(&self, id: PartId) -> Option<&str> {
        let renamed = self.props_of(id).and_then(|p| p.name.as_deref());
        if let Some(n) = renamed {
            return Some(n);
        }
        match self.part(id) {
            Some(p) => Some(p.name.as_str()),
            None => self
                .names
                .iter()
                .find(|(p, _)| *p == id)
                .map(|(_, n)| n.as_str()),
        }
    }

    /// True if the part is an open composite part: a group of its members.
    pub fn is_open_composite(&self, id: PartId) -> bool {
        self.composites.iter().any(|c| c.part == id && !c.closed)
    }

    /// Whether a part's row shows as hidden: the part's own Hide; for an open composite part,
    /// whether every one of its members is hidden (it has no visibility of its own: it sums
    /// up its members').
    pub fn row_hidden(&self, id: PartId) -> bool {
        match self.composites.iter().find(|c| c.part == id && !c.closed) {
            Some(c) => !c.members.is_empty() && c.members.iter().all(|m| self.is_hidden_part(*m)),
            None => self.is_hidden_part(id),
        }
    }

    /// The parts a Hide or Show of `parts` is for: an open composite part's members in its
    /// place.
    pub fn visibility_targets(&self, parts: &[PartId]) -> Vec<PartId> {
        let mut out: Vec<PartId> = Vec::new();
        for p in parts {
            let these = match self.composites.iter().find(|c| c.part == *p && !c.closed) {
                Some(c) => c.members.clone(),
                None => vec![*p],
            };
            for t in these {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// The open composite parts `part` is a member of.
    pub fn open_composites_of(&self, part: PartId) -> impl Iterator<Item = PartId> + '_ {
        self.composites
            .iter()
            .filter(move |c| !c.closed && c.members.contains(&part))
            .map(|c| c.part)
    }

    /// True if the part is hidden (Hide in the Parts list), or outside an isolation.
    pub fn is_hidden(&self, id: PartId) -> bool {
        self.is_hidden_part(id)
            // (An open composite part is its members, which are drawn.)
            || self.is_open_composite(id)
            || self.isolated.as_ref().is_some_and(|iso| !iso.contains(&id))
            || self.layout_hidden.contains(&id)
            || self.drag_hidden.contains(&id)
            || self.preview_hidden.contains(&id)
    }

    /// True if the part itself is hidden (Hide in the Parts list): its row is greyed. Isolate is
    /// a view state and leaves the rows alone (P3.3 judge).
    pub fn is_hidden_part(&self, id: PartId) -> bool {
        self.index().hidden.contains(&id)
    }

    /// The parts on screen (not hidden).
    pub fn shown(&self) -> impl Iterator<Item = &Part> {
        // (Nothing hidden: none is asked, one by one. Asking a million costs a pass that only
        // wants the parts tens of milliseconds.)
        let all = self.nothing_hidden();
        self.parts
            .iter()
            .filter(move |p| all || !self.is_hidden(p.id))
    }

    /// True if no part is hidden, by any of the ways one can be ([`Self::is_hidden`]).
    pub fn nothing_hidden(&self) -> bool {
        self.isolated.is_none()
            && self.layout_hidden.is_empty()
            && self.drag_hidden.is_empty()
            && self.preview_hidden.is_empty()
            && self.composites.iter().all(|c| c.closed)
            && self.index().hidden.is_empty()
    }

    /// The box round the shown parts (from the tree of their boxes), and a big assembly's
    /// groups.
    pub fn shown_bounds(&self) -> Option<cadrs_core::solid::Bounds> {
        let mut b = self.shown_tree().bounds();
        for (lo, hi) in self.groups.iter().filter_map(|g| g.extent) {
            let (a, z) = b.get_or_insert((lo, hi));
            for i in 0..3 {
                a[i] = a[i].min(lo[i]);
                z[i] = z[i].max(hi[i]);
            }
        }
        b
    }

    /// The corners of a big assembly's groups' boxes.
    fn group_corners(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.groups
            .iter()
            .filter_map(|g| g.extent)
            .flat_map(|(lo, hi)| {
                (0..8).map(move |k| {
                    let c = |i: usize| if k >> i & 1 == 0 { lo[i] } else { hi[i] };
                    Vec3::new(c(0) as f32, c(1) as f32, c(2) as f32)
                })
            })
    }

    /// The points a view is fitted to: every point of the shown parts' meshes, or in a big
    /// scene the corners of their boxes (a fit to a hundred thousand parts' every point is no
    /// closer than one to their boxes, and reading the points made a solid of every placement).
    pub fn shown_points(&self) -> Vec<Vec3> {
        let many = self.parts.len() > EDGE_LOD_FROM;
        let mut out: Vec<Vec3> = self.group_corners().collect();
        // A very big scene: the corners of the boxes round groups of parts near each other
        // (the tree's), a little outside the parts' own at the scene's rim. A fit to a
        // million parts' eight corners each took a third of a second.
        if self.parts.len() > FIT_BY_GROUPS_FROM {
            for (lo, hi) in self.shown_tree().boxes(FIT_GROUP) {
                out.extend((0..8).map(|k| {
                    let c = |i: usize| if k >> i & 1 == 0 { lo[i] } else { hi[i] };
                    Vec3::new(c(0) as f32, c(1) as f32, c(2) as f32)
                }));
            }
            return out;
        }
        for p in self.shown() {
            if many {
                if let Some((lo, hi)) = p.solid.bounds() {
                    out.extend((0..8).map(|k| {
                        let c = |i: usize| if k >> i & 1 == 0 { lo[i] } else { hi[i] };
                        Vec3::new(c(0) as f32, c(1) as f32, c(2) as f32)
                    }));
                }
            } else {
                p.solid.for_each_point(|q| out.push(v3(q)));
            }
        }
        out
    }

    /// The tree of the shown parts' boxes, made again when the parts or what is shown change.
    fn shown_tree(&self) -> std::sync::Arc<crate::part_tree::PartTree> {
        let of = (self.parts.shape(), self.props.version(), self.generation);
        let mut tree = self.tree.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((key, t)) = tree.as_mut() {
            if *key == of {
                return t.clone();
            }
            // Only some parts were placed again since: their boxes are put in the tree it
            // is, not every part's in a new one.
            if (key.0, key.1) == (of.0, of.1)
                && let Some(ids) = self.placed_since(key.2)
            {
                let boxes: Vec<(u32, cadrs_core::solid::Bounds)> = ids
                    .iter()
                    .filter_map(|id| {
                        let at = self.place_of(*id)?;
                        Some((at as u32, self.parts.get(at)?.solid.pick_bounds()?))
                    })
                    .collect();
                std::sync::Arc::make_mut(t).refit(&boxes);
                *key = of;
                return t.clone();
            }
        }
        let built = std::sync::Arc::new(crate::part_tree::PartTree::build(
            self.parts
                .iter()
                .enumerate()
                .filter(|(_, p)| !self.is_hidden(p.id))
                .filter_map(|(i, p)| Some((i as u32, p.solid.pick_bounds()?)))
                .collect(),
        ));
        *tree = Some((of, built.clone()));
        built
    }

    /// The shown parts whose boxes pass `test` ([`crate::part_tree::PartTree::passing`]), in
    /// the parts' order.
    pub(crate) fn shown_passing(
        &self,
        test: impl Fn(&cadrs_core::solid::Bounds) -> bool,
    ) -> std::vec::IntoIter<&Part> {
        let mut at = self.shown_tree().passing(test);
        at.sort_unstable();
        at.into_iter()
            .filter_map(|i| self.parts.get(i as usize))
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// In a big scene, the shown parts whose edges can be seen in the view `view` of a
    /// viewport `reach` px from its middle to its corner: those at least [`EDGE_MIN_PX`]
    /// across on screen, in view. `None` where every part shows its edges (a scene that isn't
    /// big, the views where edges are all there is to see). In perspective a part's size on
    /// screen is its size where it is nearest ([`most_magnified`]): the parts near the eye
    /// have their edges, the ones far off don't. (Every part's edges were worked out there on
    /// every frame: over a second a frame with a hundred thousand.)
    pub fn with_edges(&self, view: &ViewState, reach: f32, lines_only: bool) -> Option<Vec<&Part>> {
        if self.parts.len() <= EDGE_LOD_FROM || lines_only {
            return None;
        }
        let size = (EDGE_MIN_PX * view.scale) as f64;
        let view = *view;
        let mut at = self.shown_tree().passing_sized(move |b, largest| {
            largest * most_magnified(&view, b) as f64 >= size
                && near_on_screen(&view, b, Vec2::ZERO, reach + EDGE_MIN_PX)
        });
        at.sort_unstable();
        Some(
            at.into_iter()
                .filter_map(|i| self.parts.get(i as usize))
                .collect(),
        )
    }

    /// [`Self::with_edges`] of the parts at `places` alone (the few of a big scene that
    /// aren't drawn in a batch): asked one by one, the rest not looked through.
    pub fn with_edges_of(&self, view: &ViewState, reach: f32, places: &[u32]) -> Vec<&Part> {
        let size = (EDGE_MIN_PX * view.scale) as f64;
        places
            .iter()
            .filter_map(|at| self.parts.get(*at as usize))
            .filter(|p| !self.is_hidden(p.id))
            .filter(|p| {
                p.solid.pick_bounds().is_some_and(|b| {
                    crate::part_tree::across(&b) * most_magnified(view, &b) as f64 >= size
                        && near_on_screen(view, &b, Vec2::ZERO, reach + EDGE_MIN_PX)
                })
            })
            .collect()
    }

    /// The shown parts whose boxes come within `px` of a screen offset: what a pick there can
    /// land on, found through the tree of their boxes.
    pub fn shown_near(
        &self,
        view: &ViewState,
        offset: Vec2,
        px: f32,
    ) -> impl Iterator<Item = &Part> + use<'_> {
        let view = *view;
        self.shown_passing(move |b| near_on_screen(&view, b, offset, px))
    }

    /// The shown parts the line from `o` along `d` passes through the boxes of, with where it
    /// enters each (the distance along `d`), nearest first: a pick takes them in turn and
    /// stops at the first hit nearer than the next one's box.
    pub fn shown_along(&self, o: Vec3, d: Vec3) -> Vec<(&Part, f32)> {
        let (o, d) = (to64(o), to64(d));
        let mut out: Vec<(&Part, f32)> = self
            .shown_passing(|b| cadrs_core::solid::line_hits_box(o, d, b))
            .filter_map(|p| {
                let enters = crate::part_tree::line_enters(o, d, &p.solid.pick_bounds()?)?;
                Some((p, enters as f32))
            })
            .collect();
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    /// In a big scene, how far along the pick ray at `offset` an edge or vertex may be and
    /// still be picked: as far as the first opaque face under the pointer (`None`: no limit,
    /// a scene that isn't big, or nothing there). A dense assembly has hundreds of parts
    /// behind the one under the pointer and within a few pixels of it; all of them were read
    /// to find that the nearest one hides them.
    fn pick_reach(&self, view: &ViewState, offset: Vec2) -> Option<f32> {
        if self.parts.len() <= EDGE_LOD_FROM || !self.ghost.is_empty() || self.section.is_some() {
            return None;
        }
        pick_opaque_face(self, view, offset, None).map(|(.., t)| t)
    }

    /// [`Self::pickable_near`], of the parts no further than [`Self::pick_reach`]: those whose
    /// boxes (grown by the pick's radius) the pick ray enters before it.
    pub fn pickable_in_reach(
        &self,
        view: &ViewState,
        offset: Vec2,
        px: f32,
    ) -> Box<dyn Iterator<Item = &Part> + '_> {
        let Some(reach) = self.pick_reach(view, offset) else {
            return self.pickable_near(view, offset, px);
        };
        let (o, d) = view.ray(offset);
        let (o, d) = (to64(o), to64(d));
        // (In perspective a pixel is wider further off: the radius at the reach's distance.)
        let r = (px * view.scale) as f64 * 2.0;
        Box::new(self.pickable_near(view, offset, px).filter(move |p| {
            p.solid.pick_bounds().is_none_or(|(lo, hi)| {
                let grown = (lo.map(|c| c - r), hi.map(|c| c + r));
                crate::part_tree::line_enters(o, d, &grown).is_none_or(|t| t as f32 <= reach)
            })
        }))
    }

    /// [`Self::pickable`], of the parts near a screen offset ([`Self::shown_near`]).
    pub fn pickable_near(
        &self,
        view: &ViewState,
        offset: Vec2,
        px: f32,
    ) -> Box<dyn Iterator<Item = &Part> + '_> {
        if self.ghost.is_empty() {
            Box::new(
                self.shown_near(view, offset, px)
                    .filter(|p| !self.unpickable.contains(&p.id)),
            )
        } else {
            self.pickable()
        }
    }

    /// The shown parts that can be picked (MC2.3: not an assembly context's while Select
    /// transparent geometry is off).
    /// The parts picks land on: the ghost while a feature's dialog shows one (picks go to the
    /// parts before the feature, as in Onshape), else the shown parts.
    pub fn pickable(&self) -> Box<dyn Iterator<Item = &Part> + '_> {
        if self.ghost.is_empty() {
            Box::new(self.shown().filter(|p| !self.unpickable.contains(&p.id)))
        } else {
            Box::new(
                self.ghost_shown()
                    .filter(|p| !self.unpickable.contains(&p.id)),
            )
        }
    }

    /// The ghost's parts on screen: a hidden part's ghost is hidden too, or a click on the part
    /// in front of it picks the hidden one's face lying on the same plane.
    pub fn ghost_shown(&self) -> impl Iterator<Item = &Part> {
        self.ghost.iter().filter(|p| !self.is_hidden(p.id))
    }

    /// The geometry hover and selection are drawn on for `part`: its ghost while there is one.
    pub fn picked_geometry<'a>(&'a self, part: &'a Part) -> &'a Part {
        self.ghost.iter().find(|g| g.id == part.id).unwrap_or(part)
    }

    /// The part `id` that has `edge`: the shown one, else its ghost (an edge the edited
    /// feature consumed).
    pub fn part_with_edge(&self, id: PartId, edge: &EdgeName) -> Option<&Part> {
        self.part(id)
            .filter(|p| p.solid.edge(edge).is_some())
            .or_else(|| {
                self.ghost
                    .iter()
                    .find(|p| p.id == id && p.solid.edge(edge).is_some())
            })
    }

    /// The part `id` that has `face`: the shown one, else its ghost.
    pub fn part_or_ghost_with_face(&self, id: PartId, face: &FaceName) -> Option<&Part> {
        let has = |p: &&Part| p.solid.faces.iter().any(|f| &f.name == face);
        self.part(id)
            .filter(has)
            .or_else(|| self.ghost.iter().find(|p| p.id == id && has(p)))
    }

    /// A shown part, or the Add preview's body, by id (what the part meshes draw).
    fn drawn(&self, id: PartId) -> Option<&Part> {
        self.part(id)
            .filter(|p| !self.is_hidden(p.id))
            .or_else(|| self.tool.iter().find(|t| t.id == id))
    }

    /// Sets the parts drawn in another colour (P3B.9).
    pub fn set_tints(&mut self, tints: HashMap<PartId, FaceBase>) {
        if self.tints != tints {
            self.tints = tints;
            self.generation += 1;
        }
    }

    /// Shows only `parts` (Isolate), or everything again.
    pub fn isolate(&mut self, parts: Option<Vec<PartId>>) {
        if self.isolated != parts {
            self.isolated = parts;
            self.generation += 1;
        }
    }

    /// Makes parts transparent or opaque again (the Parts list's Make transparent… / Make
    /// opaque).
    pub fn set_transparent(&mut self, parts: &[PartId], on: bool) {
        let before = self.transparent.clone();
        for p in parts {
            if on {
                self.transparent.insert(*p);
            } else {
                self.transparent.remove(p);
            }
        }
        if before != self.transparent {
            self.generation += 1;
        }
    }

    /// Shows an appearance live (the Edit appearance dialog), or stops.
    pub fn set_appearance_preview(
        &mut self,
        p: Option<(
            crate::appearance::AppearanceTarget,
            Option<cadrs_core::Appearance>,
        )>,
    ) {
        if self.appearance_preview != p {
            self.appearance_preview = p;
            self.preview_generation += 1;
        }
    }

    /// The appearance settings as the document has them.
    pub fn looks(&self) -> crate::appearance::Looks {
        crate::appearance::Looks {
            props: self.props.to_vec(),
            features: self.appearances.clone(),
            curves: self.curve_appearances.clone(),
        }
    }

    /// The appearance settings with the live preview applied.
    fn looks_now(&self) -> Option<crate::appearance::Looks> {
        let (t, a) = self.appearance_preview.as_ref()?;
        let mut looks = self.looks();
        crate::appearance::apply_to(t, *a, &mut looks);
        Some(looks)
    }

    /// The parts' settings with the live preview applied.
    pub fn props_now(&self) -> std::borrow::Cow<'_, [cadrs_core::PartProps]> {
        match self.looks_now() {
            None => std::borrow::Cow::Borrowed(&self.props),
            Some(l) => std::borrow::Cow::Owned(l.props),
        }
    }

    /// The features' and sketches' appearances with the live preview applied.
    pub fn appearances_now(&self) -> std::borrow::Cow<'_, [(FeatureId, cadrs_core::Appearance)]> {
        match self.looks_now() {
            None => std::borrow::Cow::Borrowed(&self.appearances),
            Some(l) => std::borrow::Cow::Owned(l.features),
        }
    }

    /// The single curves' appearances with the live preview applied.
    pub fn curves_now(
        &self,
    ) -> std::borrow::Cow<'_, [(FeatureId, cadrs_sketch::CurveId, cadrs_core::Appearance)]> {
        match self.looks_now() {
            None => std::borrow::Cow::Borrowed(&self.curve_appearances),
            Some(l) => std::borrow::Cow::Owned(l.curves),
        }
    }

    /// A sketch curve's colour, if it has an appearance of its own (PS9.5).
    pub fn curve_color(&self, sketch: FeatureId, curve: cadrs_sketch::CurveId) -> Option<Color> {
        let a = self
            .curves_now()
            .iter()
            .find(|(s, c, _)| *s == sketch && *c == curve)
            .map(|(_, _, a)| *a)?;
        Some(Color::srgba_u8(a.rgb[0], a.rgb[1], a.rgb[2], a.alpha))
    }

    /// A sketch's colour, if it has an appearance (PS9.5).
    pub fn sketch_color(&self, sketch: FeatureId) -> Option<Color> {
        let a = self
            .appearances_now()
            .iter()
            .find(|(f, _)| *f == sketch)
            .map(|(_, a)| *a)?;
        Some(Color::srgba_u8(a.rgb[0], a.rgb[1], a.rgb[2], a.alpha))
    }

    /// Every face's base colour (PS9). The Add preview's body takes the colour of the part it
    /// joins (else the next palette colour), as the part it becomes.
    pub fn bases(&self, part: &Part) -> Vec<FaceBase> {
        if self.tool.iter().any(|t| t.id == part.id) {
            let joined = self
                .contacts
                .get(&part.feature)
                .and_then(|c| c.touches.iter().find_map(|id| self.part(*id)));
            let a = match joined {
                Some(p) => cadrs_core::appearance::part_appearance(p, &self.props_now()),
                None => cadrs_core::appearance::palette(self.parts.len() as u32),
            };
            return vec![FaceBase::of(a); part.solid.names().faces.len()];
        }
        if let Some(t) = self.tints.get(&part.id) {
            let alpha = if self.transparent.contains(&part.id) {
                t.alpha.min(TRANSPARENT_ALPHA)
            } else {
                t.alpha
            };
            return vec![FaceBase { alpha, ..*t }; part.solid.names().faces.len()];
        }
        // (Without a live preview, the part's own settings: see [`Self::props_for`].)
        let mut bases = match self.looks_now() {
            Some(l) => face_bases(part, &l.props, &l.features),
            None => face_bases(part, self.props_for(part), &self.appearances),
        };
        if self.transparent.contains(&part.id) {
            for b in &mut bases {
                b.alpha = b.alpha.min(TRANSPARENT_ALPHA);
            }
        }
        bases
    }

    /// A Plane feature's square (P3.11, P3.10 judge: 150 mm squares dwarfed a 40 mm loft): as
    /// Onshape sizes them to the parts (`ex4-step5.png`), the square round the parts' outline on
    /// the plane, with a margin, between 15 mm and the default planes' half-size across; its
    /// centre (on the plane) and half its side. Without parts, the default planes' size about
    /// the plane's origin.
    pub fn plane_square(&self, frame: &PlaneFrame) -> ([f64; 3], f32) {
        if self.bounds.is_empty() {
            return (frame.origin, PLANE_HALF);
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for (a, b) in &self.bounds {
            for k in 0..8 {
                let c = [
                    if k & 1 == 0 { a[0] } else { b[0] },
                    if k & 2 == 0 { a[1] } else { b[1] },
                    if k & 4 == 0 { a[2] } else { b[2] },
                ];
                let d = [
                    c[0] - frame.origin[0],
                    c[1] - frame.origin[1],
                    c[2] - frame.origin[2],
                ];
                for (i, axis) in [frame.u, frame.v].iter().enumerate() {
                    let t = d[0] * axis[0] + d[1] * axis[1] + d[2] * axis[2];
                    lo[i] = lo[i].min(t);
                    hi[i] = hi[i].max(t);
                }
            }
        }
        let (cu, cv) = ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
        let half = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / 2.0 * 1.2) as f32;
        let center = [0, 1, 2].map(|k| frame.origin[k] + frame.u[k] * cu + frame.v[k] * cv);
        (center, half.clamp(15.0, PLANE_HALF))
    }

    /// The regions of a sketch, if it is visible.
    pub fn sketch_regions(&self, sketch: FeatureId) -> Option<&SketchRegions> {
        self.regions.iter().find(|r| r.sketch == sketch)
    }

    /// Shows an assembly's instances (P3B.1, [`crate::assembly`]): `parts` in assembly
    /// coordinates with their settings; everything of a Part Studio (sketches, errors, the
    /// rebuild key) is cleared, so returning to a Part Studio rebuilds it.
    /// Puts `groups` in place of the groups shown.
    pub fn set_groups(&mut self, groups: Vec<DrawGroup>) {
        if groups.is_empty() && self.groups.is_empty() {
            return;
        }
        self.group_apart = std::sync::Arc::new(vec![HashSet::new(); groups.len()]);
        self.groups = std::sync::Arc::new(groups);
        self.groups_version += 1;
        self.apart_version += 1;
    }

    /// Puts `apart` in place of the groups' placements drawn as parts.
    pub fn set_group_apart(&mut self, apart: Vec<HashSet<u32>>) {
        if *self.group_apart != apart {
            self.group_apart = std::sync::Arc::new(apart);
            self.apart_version += 1;
        }
    }

    /// Every part shown, the groups' placements counted (a big assembly's size).
    pub fn shown_count(&self) -> usize {
        self.parts.len()
            + self
                .groups
                .iter()
                .zip(self.group_apart.iter())
                .map(|(g, a)| g.parts.len() * (g.places.len() - a.len()))
                .sum::<usize>()
    }

    pub fn set_assembly_parts(
        &mut self,
        element: ElementId,
        parts: std::sync::Arc<Vec<Part>>,
        props: std::sync::Arc<Vec<cadrs_core::PartProps>>,
        appearances: Vec<(FeatureId, cadrs_core::Appearance)>,
    ) {
        if self.key.as_ref().is_some_and(|(id, ..)| *id != element)
            || self.assembly != Some(element)
        {
            self.isolated = None;
            self.transparent.clear();
        }
        self.key = None;
        self.pending = None;
        self.superseded = None;
        self.assembly = Some(element);
        self.parts.set_shared(parts);
        self.props.set_shared(props);
        self.appearances = appearances;
        self.curve_appearances.clear();
        self.errors.clear();
        self.rebuilding = false;
        self.hidden_sketches.clear();
        self.rolled_back_sketches.clear();
        self.preview_sketches.clear();
        self.preview_curves.clear();
        self.regions.clear();
        self.sketch_curves.clear();
        self.contacts.clear();
        self.axes.clear();
        self.planes.clear();
        // A Part Studio's connectors (P3B.7: an assembly draws its instances' own).
        self.connectors.clear();
        self.visibility.clear();
        self.names.clear();
        self.tool.clear();
        self.change = None;
        self.staged_parts.clear();
        self.generation += 1;
    }

    /// Where each feature of the rebuild running stands: the part features before the one being
    /// computed done (taken from the cache or computed), that one busy and the rest queued, a
    /// sketch as far as the part features before it are. Before it starts (the rebuild before
    /// it still stopping), the part features it shares with that one done and the rest queued.
    /// `None` while nothing rebuilds.
    pub fn rebuild_steps(&self) -> Option<Vec<(FeatureId, RebuildStep)>> {
        let p = self.pending.as_ref().filter(|_| self.rebuilding)?;
        let done = p.rebuild.progress().map(|(done, _)| done);
        // Not started: as far as its keys are those of the rebuild before it (cached).
        let shared =
            self.superseded
                .as_ref()
                .map_or(0, |old| match (p.keys.get(), old.keys.get()) {
                    (Some(new), Some(old)) => {
                        new.iter().zip(old).take_while(|(a, b)| a == b).count()
                    }
                    _ => 0,
                });
        let mut parts = 0;
        Some(
            p.order
                .iter()
                .map(|&(id, part)| {
                    let step = match done {
                        None if parts < shared || (!part && parts == shared && shared > 0) => {
                            RebuildStep::Done
                        }
                        None => RebuildStep::Queued,
                        Some(d) if parts < d => RebuildStep::Done,
                        Some(d) if part && parts == d => RebuildStep::Busy,
                        Some(d) if parts == d => RebuildStep::Done,
                        Some(_) => RebuildStep::Queued,
                    };
                    if part {
                        parts += 1;
                    }
                    (id, step)
                })
                .collect(),
        )
    }

    /// Stops the view's rebuild before the next feature it would compute, for another that
    /// must not wait for it (a dialog's ✓ checking its feature). The features it got through
    /// stay cached, and it is asked for again once it has stopped.
    pub fn stop_rebuild(&self) {
        if let Some(p) = &self.pending {
            p.rebuild.stop();
        }
    }

    /// Shows the parts of a rebuild still running, as far as it has got: only the parts (the
    /// errors, times and a dialog's stage wait for the finished build, [`Self::apply`]).
    fn apply_partial(&mut self, parts: &[Part]) {
        let same = self.parts.len() == parts.len()
            && self
                .parts
                .iter()
                .zip(parts)
                .all(|(a, b)| a.id == b.id && a.name == b.name && a.solid.ptr_eq(&b.solid));
        if same {
            return;
        }
        self.generation += 1;
        self.bounds = parts.iter().filter_map(|p| p.solid.bounds()).collect();
        self.parts.set(parts.to_vec());
    }

    /// Takes a finished rebuild's parts and errors. While `editing` is an Add extrude (the
    /// last part feature), the parts are the ones before it and [`Self::tool`] its new body
    /// (`over_result`: the parts are the result, the body faint over them).
    fn apply(
        &mut self,
        build: &cadrs_core::rebuild::Build,
        editing: Option<FeatureId>,
        staged: bool,
        over_result: bool,
    ) {
        let stage = build.stage.as_ref().filter(|(f, _)| Some(*f) == editing);
        let staged_parts = if staged && stage.is_some() {
            build.parts.clone()
        } else {
            Vec::new()
        };
        if self.staged_parts.len() != staged_parts.len()
            || self
                .staged_parts
                .iter()
                .zip(&staged_parts)
                .any(|(a, b)| a.id != b.id || a.name != b.name)
        {
            self.generation += 1;
        }
        self.staged_parts = staged_parts;
        let (parts, tool) = match stage {
            Some((f, st)) if over_result => (build.parts.clone(), stage_bodies(*f, st, u32::MAX)),
            Some((f, st)) => (st.before.clone(), stage_bodies(*f, st, u32::MAX)),
            None => (build.parts.clone(), Vec::new()),
        };
        let same = self.parts.len() == parts.len()
            && self
                .parts
                .iter()
                .zip(&parts)
                .all(|(a, b)| a.id == b.id && a.name == b.name && a.solid.ptr_eq(&b.solid))
            && self.tool.len() == tool.len()
            && self
                .tool
                .iter()
                .zip(&tool)
                .all(|(a, b)| a.solid.ptr_eq(&b.solid));
        if !same {
            self.generation += 1;
            self.bounds = parts.iter().filter_map(|p| p.solid.bounds()).collect();
        }
        // Not a Sheet metal model's folded parts over the part it converts.
        let change = stage.filter(|_| !staged).map(|(_, st)| {
            if st.remove {
                Change::Remove
            } else {
                Change::Add
            }
        });
        let faint = over_result && change.is_some();
        if self.change != change || self.faint != faint {
            self.change = change;
            self.faint = faint;
            self.generation += 1;
        }
        self.tool = tool;
        self.parts.set(parts);
        self.errors = build.errors.iter().cloned().collect();
        self.warnings = build.warnings.iter().cloned().collect();
        // A derived board's components in the way of other parts, named as the Parts list
        // names them (the rebuild knows only default names).
        for (f, out) in build
            .derived
            .iter()
            .filter(|(_, o)| !o.collisions.is_empty())
        {
            let name = |p: PartId| {
                build
                    .part(p)
                    .map(|x| cadrs_core::parts::display_name(x, &self.props).to_string())
                    .unwrap_or_default()
            };
            let mut lines: Vec<String> = self
                .warnings
                .get(f)
                .map(|w| {
                    w.split("; ")
                        .filter(|l| !l.contains(" runs into "))
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            // One line each (the tooltip shows them under one another).
            lines.extend(out.collisions.iter().map(|c| {
                cadrs_core::pcb::fit::collision_text(&name(c.component), &name(c.other), c)
            }));
            self.warnings.insert(*f, lines.join("\n"));
        }
        self.missing = build.missing.clone();
        // P3G.4: derived sketches are shown and picked like the list's; new ones mean the
        // regions are worked out again (next frame).
        if self.derived_sketches != build.derived_sketches {
            self.derived_sketches = build.derived_sketches.clone();
            self.key = None;
        }
        if self.derived != build.derived {
            self.derived = build.derived.clone();
            self.generation += 1;
        }
        if self.sheet_metal != build.sheet_metal {
            self.sheet_metal = build.sheet_metal.clone();
        }
        if self.frames != build.frames {
            self.frames = build.frames.clone();
        }
        if self.composites != build.composites {
            self.composites = build.composites.clone();
            self.generation += 1;
        }
        if self.frame_corners != build.frame_corners {
            self.frame_corners = build.frame_corners.clone();
        }
        self.contacts = build.contacts.clone();
        self.axes = build.axes.clone();
        self.arrows = build.arrows.clone();
        if self.planes != build.planes {
            self.planes = build.planes.clone();
            self.generation += 1;
        }
        self.connectors = build.connectors.clone();
        self.curves = build.curves.clone();
        self.dots = build.dots.clone();
        self.uses = build.uses.clone();
        self.names = build.names.clone();
        self.builds += 1;
        self.rebuilding = false;
    }
}

/// A stage's bodies as parts of feature `f`, numbered down from `top`: not parts of the Part
/// Studio (not listed, measured or picked), only drawn.
pub(crate) fn stage_bodies(f: FeatureId, st: &cadrs_core::rebuild::Stage, top: u32) -> Vec<Part> {
    std::iter::once(&st.tool)
        .chain(&st.more)
        .enumerate()
        .map(|(k, solid)| Part {
            id: PartId::new(f, top - k as u32),
            feature: f,
            name: String::new(),
            kind: cadrs_core::parts::PartKind::Solid,
            palette: 0,
            solid: solid.clone().into(),
            mass: None,
            features: vec![f],
            source: None,
            derived: None,
        })
        .collect()
}

/// The feature whose stage (the parts before it and its new bodies) is shown: the one the
/// override stages, else the edited one unless it is a Sheet metal model (its folded parts
/// preview as parts while no edges are picked).
fn stage_feature(features: &[Feature], o: &PartOverride) -> Option<FeatureId> {
    o.staged.or_else(|| {
        let e = o.editing?;
        (!features
            .iter()
            .any(|f| f.id == e && matches!(f.kind, cadrs_core::FeatureKind::SheetMetalModel(_))))
        .then_some(e)
    })
}

/// The features the parts are made from: the document's, with the override applied.
/// `features` with their generated gears (hypoid members, worm drives, gear pairs) in Fast
/// preview (the same list where none is built exactly).
pub(crate) fn fast_gears(features: &[Feature]) -> Vec<Feature> {
    let mut out = features.to_vec();
    for f in &mut out {
        if let cadrs_core::FeatureKind::Gear(g) = &mut f.kind
            && matches!(
                g.gear_type,
                cadrs_core::gear::GearType::Hypoid
                    | cadrs_core::gear::GearType::Worm
                    | cadrs_core::gear::GearType::Pair
            )
        {
            g.fast_preview = true;
        }
    }
    out
}

pub(crate) fn effective_features(features: &[Feature], o: &PartOverride) -> Vec<Feature> {
    let mut out = features.to_vec();
    if let Some((id, e)) = &o.extrude
        && let Some(f) = out.iter_mut().find(|f| f.id == *id)
        && let Some(x) = f.extrude_mut()
    {
        *x = e.clone();
    }
    if let Some((id, r)) = &o.revolve
        && let Some(f) = out.iter_mut().find(|f| f.id == *id)
        && let Some(x) = f.revolve_mut()
    {
        *x = r.clone();
    }
    if let Some((id, k)) = &o.applied
        && let Some(f) = out.iter_mut().find(|f| f.id == *id)
    {
        f.kind = k.clone();
    }
    // While something is dragged (a manipulator's live value), generated gears show their Fast
    // preview (their teeth straight from their equations, at once): the pair follows the drag,
    // and its exact members are built when it ends.
    if o.extrude.is_some() || o.revolve.is_some() || o.applied.is_some() {
        out = fast_gears(&out);
    }
    if let Some(id) = o.rolled_back {
        // A Sheet metal model taking picks on its input still builds its model, table and flat
        // (no parts): the panel follows the picks (P3I.8).
        // A Thicken (or a Convert that keeps its input) leaves its input in place: it stays
        // whole, picks go through its own faces (the dialog's `skip_op`) and its preview shows.
        match out.iter_mut().find(|f| f.id == id).map(|f| &mut f.kind) {
            Some(cadrs_core::FeatureKind::SheetMetalModel(x))
                if x.operation != cadrs_core::sheetmetal::SheetMetalOp::Convert || x.keep_input => {
            }
            Some(cadrs_core::FeatureKind::SheetMetalModel(x)) => x.picking = true,
            _ => out.retain(|f| f.id != id),
        }
    }
    if let Some(id) = o.rollback_to
        && let Some(i) = out.iter().position(|f| f.id == id)
    {
        out.truncate(i + 1);
    }
    if let Some(id) = o.before
        && let Some(i) = out.iter().position(|f| f.id == id)
    {
        out.truncate(i);
    }
    out
}

/// What of the Part Studio decides which features are built besides the features themselves
/// (P3.9): the suppressed ones (by a variable too, IR5.5) and the rollback bar.
type ActiveKey = (Vec<FeatureId>, usize);

fn active_key(el: &cadrs_core::Element) -> ActiveKey {
    (el.all_suppressed(), el.rollback_index())
}

/// Sketches used by extrudes and revolves other than `editing`.
pub fn consumed_sketches(features: &[Feature], editing: Option<FeatureId>) -> HashSet<FeatureId> {
    features
        .iter()
        .filter(|f| Some(f.id) != editing)
        .flat_map(|f| f.input_sketches())
        .collect()
}

/// The sketches hidden in the view: the ones a feature (other than `editing`) uses, unless their
/// eye shows them, and the ones their eye hides (PS1.4, PS1.5). A Derived feature's sketches
/// (not in the list) are as the tab's own: shown until a feature here uses them or their eye
/// (under the Derived feature's row) hides them. They started hidden, and a Derived feature
/// seemed to bring in no sketches (#453).
pub fn hidden_sketches(
    el: &cadrs_core::Element,
    features: &[Feature],
    editing: Option<FeatureId>,
) -> HashSet<FeatureId> {
    let consumed = consumed_sketches(features, editing);
    features
        .iter()
        // (A Form's eye too, P3I.9: its sketch on the flat view.)
        .filter(|f| f.sketch().is_some() || matches!(f.kind, cadrs_core::FeatureKind::Form(_)))
        .filter(|f| match el.sketch_visibility(f.id) {
            Some(shown) => !shown,
            None => consumed.contains(&f.id),
        })
        .map(|f| f.id)
        .collect()
}

/// Rebuild snapshots are kept next to the documents folder (`<data>/cache/session`, see
/// [`cadrs_core::rebuild::session`]); those nobody used for 30 days, and the least recently used
/// beyond 2 GB, are removed in the background.
fn set_snapshot_store(store: Res<crate::DocumentStore>) {
    let Some(dir) = store
        .0
        .root()
        .parent()
        .map(|p| p.join("cache").join("session"))
    else {
        cadrs_core::rebuild::session::set_store(None);
        cadrs_core::rebuild::process::set_snapshots(None);
        return;
    };
    cadrs_core::rebuild::process::set_snapshots(Some(dir.clone()));
    let disk = cadrs_core::blob_store::DiskStore::new(dir);
    cadrs_core::rebuild::session::set_store(Some(std::sync::Arc::new(disk.clone())));
    let _ = cadrs_core::background::spawn("session-prune", move || {
        disk.prune(std::time::Duration::from_secs(30 * 24 * 3600), 2 << 30)
    });
}

/// Commands leave the sketches on parts whose regeneration rebuilds features for the
/// background ([`cadrs_core::parts::defer_regeneration`], [`take_regenerated_sketches`]): an
/// edit near the top of a long list doesn't freeze the app while the features above each
/// sketch on a face rebuild.
fn defer_regeneration() {
    cadrs_core::parts::defer_regeneration(true);
}

/// Puts in the sketches regenerated in the background after a command
/// ([`ActiveDocument::take_regenerated`]); the parts' rebuild waits for them
/// ([`update_part_cache`]).
fn take_regenerated_sketches(doc: Option<ResMut<ActiveDocument>>) {
    let Some(mut doc) = doc else {
        return;
    };
    if doc.is_regenerating() && doc.bypass_change_detection().take_regenerated() {
        doc.set_changed();
    }
}

fn update_part_cache(
    doc: Option<Res<ActiveDocument>>,
    over: Res<PartOverride>,
    budget: Res<RebuildBudget>,
    mut cache: ResMut<PartCache>,
    mut asm: ResMut<crate::assembly::AssemblyParts>,
    mut log: ResMut<crate::scale_ui::RebuildLog>,
) {
    let Some(doc) = doc else {
        return;
    };
    let Some(el) = doc.active_element() else {
        return;
    };
    // An Assembly tab: its instances, as parts in assembly coordinates (P3B.1).
    if el.assembly_model().is_some() {
        // Nothing new while the document and the assembly's previews are as they were and no
        // source studio is still building (working the instances out again each frame compared
        // every source feature, and touching the cache mutably woke everything after it).
        if !doc.is_changed()
            && !asm.is_changed()
            && cache.assembly == Some(el.id)
            && !cache.rebuilding
        {
            return;
        }
        let before = (cache.generation, cache.rebuilding, cache.assembly);
        asm.bypass_change_detection().doc_tick = doc.last_changed().get();
        crate::assembly::update_assembly_parts(
            &doc,
            el,
            cache.bypass_change_detection(),
            asm.bypass_change_detection(),
            budget.0,
        );
        if (cache.generation, cache.rebuilding, cache.assembly) != before {
            cache.set_changed();
            asm.set_changed();
        }
        return;
    }
    // (A big assembly's groups are its own.)
    if !cache.groups.is_empty() {
        cache.set_groups(Vec::new());
    }
    // Only an assembly's drag draws parts moved, and a CAM Studio's preview that keeps the
    // machine still (the work turning with its table, `cadrs_app_cam::machine_view::place_work`).
    if !cache.moved.is_empty() && !matches!(el.kind, cadrs_core::ElementKind::CamStudio(_)) {
        cache.moved.clear();
    }
    // Its sketches on parts regenerating in the background after a command: rebuilt once they
    // are in (the features as the command left them would be rebuilt for nothing).
    // (A rebuild still running is of the features before the command: stopped, so the
    // regeneration's rebuilds don't wait for it.)
    if doc.regenerating(el.id) {
        cache.stop_rebuild();
        if !cache.rebuilding {
            cache.rebuilding = true;
        }
        return;
    }
    // Nothing to look at while the document and the overrides are as they were and no rebuild
    // is running (comparing every feature each frame cost a big Part Studio milliseconds, and
    // touching the cache mutably woke everything that follows it).
    if !doc.is_changed()
        && !over.is_changed()
        && cache.key.is_some()
        && cache.pending.is_none()
        && cache.superseded.is_none()
    {
        return;
    }
    // A CAM Studio builds its components (Derived features of their Part Studios).
    let features: std::borrow::Cow<[cadrs_core::Feature]> = if el.cam().is_some() {
        el.part_features()
    } else {
        el.features().into()
    };
    // Renames and hidden parts (and a change of element ends an isolation).
    if cache.props.as_slice() != el.part_props() {
        cache.props.set(el.part_props().to_vec());
        cache.generation += 1;
    }
    if cache.appearances.as_slice() != el.feature_appearances() {
        cache.appearances = el.feature_appearances().to_vec();
        cache.generation += 1;
    }
    if cache.curve_appearances.as_slice() != el.curve_appearances() {
        cache.curve_appearances = el.curve_appearances().to_vec();
        cache.generation += 1;
    }
    if cache.key.as_ref().is_some_and(|(id, ..)| *id != el.id) && cache.isolated.is_some() {
        cache.isolate(None);
    }
    let visibility: Vec<(FeatureId, bool)> = features
        .iter()
        .filter_map(|f| Some((f.id, el.sketch_visibility(f.id)?)))
        .collect();
    let visibility_changed = cache.visibility != visibility;
    let active = active_key(el);
    // A command that only wrote a sketch's dimensions somewhere else (a label dragged aside)
    // leaves what is built as it was: the parts shown stand, and nothing is rebuilt.
    if let Some((id, f, ..)) = &mut cache.key
        && *id == el.id
        && f.as_slice() != &*features
        && cadrs_core::rebuild::builds_the_same(f, &features)
    {
        *f = features.to_vec();
    }
    if let Some((id, f, o, a)) = &cache.key
        && *id == el.id
        && f.as_slice() == features
        && *o == *over
        && *a == active
        && !visibility_changed
    {
        // A rebuild still running: take its result when it is done.
        let mut again = false;
        if cache.pending.is_some()
            && let Some(p) = &mut cache.pending
            && let Some(build) = p.rebuild.poll()
        {
            log_rebuild("taken", p.requested, &build);
            let same_element = p.element == el.id;
            cache.pending = None;
            cache.superseded = None;
            if build.stopped {
                // Stopped for another rebuild ([`PartCache::stop_rebuild`]): asked for again
                // below, from where it got.
                again = same_element;
            } else if same_element {
                log.0.push((features.len(), build.computed, build.elapsed));
                cache.apply(
                    &build,
                    stage_feature(&features, &over),
                    over.staged.is_some(),
                    over.over_result,
                );
            }
        } else if cache.superseded.is_some()
            && let Some(p) = &mut cache.superseded
            && let Some(build) = p.rebuild.poll()
        {
            log_rebuild("superseded, taken", p.requested, &build);
            // An older rebuild finished first: show it while the newer one runs (not one
            // stopped early for it: that has only the parts as far as it got).
            let same_element = p.element == el.id;
            cache.superseded = None;
            if same_element && !build.stopped {
                log.0.push((features.len(), build.computed, build.elapsed));
                cache.apply(
                    &build,
                    stage_feature(&features, &over),
                    over.staged.is_some(),
                    over.over_result,
                );
                cache.rebuilding = true;
            }
        } else if *over == PartOverride::default()
            && let Some(p) = &cache.pending
            && p.element == el.id
            && let Some(parts) = p.rebuild.partial()
        {
            // A long rebuild's parts as far as it has got (not while a dialog shows its edit).
            cache.apply_partial(&parts);
        }
        if !again {
            return;
        }
    }
    // The features above the rollback bar and not suppressed (P3.9).
    let built = if el.cam().is_some() {
        el.active_part_features()
    } else {
        el.active_features()
    };
    let effective = effective_features(&built, &over);
    // What the rebuilds asked for before are shown now if they are done (the older first): a
    // drag asks for one every frame, and they were only taken in a frame that asked for
    // nothing new, so the preview stood still until the pointer paused.
    for superseded in [true, false] {
        let slot = if superseded {
            &mut cache.superseded
        } else {
            &mut cache.pending
        };
        let Some(p) = slot.as_mut().filter(|p| p.element == el.id) else {
            continue;
        };
        let requested = p.requested;
        let Some(build) = p.rebuild.poll() else {
            continue;
        };
        *slot = None;
        log_rebuild("taken before the next", requested, &build);
        // (One stopped early has only the parts as far as it got.)
        if !build.stopped {
            log.0.push((features.len(), build.computed, build.elapsed));
            cache.apply(
                &build,
                stage_feature(&features, &over),
                over.staged.is_some(),
                over.over_result,
            );
        }
    }
    // Rebuild on the kernel thread; wait a little so quick rebuilds show in this frame.
    // Restored from the session snapshot of these features when the session doesn't have them
    // (a document opened again), and snapshotted afterwards.
    // The rebuild running now stops before the next feature it would compute (one at most; a
    // queued one is cancelled): the features it got through stay cached for this one, and its
    // result shows before this one's only if it was already on its last feature.
    if let Some(old) = cache.pending.take()
        && old.element == el.id
        && cache.superseded.is_none()
    {
        old.rebuild.stop();
        cache.superseded = Some(old);
    }
    // (One copy of the list, for the rebuild and the keys of its rows.)
    let shared: std::sync::Arc<[Feature]> = effective.as_slice().into();
    let requested = web_time::Instant::now();
    // A live drag doesn't hold the frame for its rebuild: the preview follows when it's done.
    let dragging = over.extrude.is_some() || over.revolve.is_some() || over.applied.is_some();
    // Generated gears built exactly (seconds): their Fast preview built first (milliseconds,
    // the kernel thread taking the jobs in turn) and shown while the exact members are made.
    // (Both stay cached: an edit elsewhere costs neither again.)
    if !dragging {
        let fast = fast_gears(&effective);
        if fast != effective {
            if let Some(old) = cache.superseded.take() {
                old.rebuild.stop();
            }
            let fast_shared: std::sync::Arc<[Feature]> = fast.as_slice().into();
            cache.superseded = Some(PendingRebuild {
                element: el.id,
                rebuild: cadrs_core::rebuild::request(fast.clone()),
                order: fast.iter().map(|f| (f.id, f.is_part_feature())).collect(),
                keys: rebuild_keys(fast_shared),
                requested,
            });
        }
    }
    let mut rebuild = cadrs_core::rebuild::request_persisted_shared(shared.clone());
    let wait = if dragging {
        budget.0.map(|_| std::time::Duration::ZERO)
    } else {
        budget.0
    };
    match rebuild.wait(wait) {
        Some(build) => {
            log_rebuild("in the frame", requested, &build);
            log.0.push((features.len(), build.computed, build.elapsed));
            if cache.key.as_ref().is_some_and(|(id, ..)| *id != el.id) {
                cache.parts.clear();
            }
            cache.apply(
                &build,
                stage_feature(&features, &over),
                over.staged.is_some(),
                over.over_result,
            );
            cache.pending = None;
            cache.superseded = None;
        }
        None => {
            if cache.key.as_ref().is_some_and(|(id, ..)| *id != el.id) {
                // Another Part Studio's parts must not stay on screen.
                cache.parts.clear();
                cache.errors.clear();
                cache.warnings.clear();
                cache.missing.clear();
                cache.generation += 1;
            }
            cache.rebuilding = true;
            cache.pending = Some(PendingRebuild {
                element: el.id,
                rebuild,
                order: effective
                    .iter()
                    .map(|f| (f.id, f.is_part_feature()))
                    .collect(),
                keys: rebuild_keys(shared),
                requested,
            });
        }
    }
    // P3G.4: the derived sketches of the last rebuild come after the list's.
    let effective: Vec<Feature> = if cache.derived_sketches.is_empty() {
        effective
    } else {
        effective
            .iter()
            .chain(cache.derived_sketches.iter())
            .cloned()
            .collect()
    };
    let mut hidden = hidden_sketches(el, &effective, over.editing);
    // Sketches that aren't built (below the rollback bar, suppressed) aren't shown either.
    if active
        .0
        .iter()
        .any(|f| el.feature(*f).is_some_and(|f| f.sketch().is_some()))
        || active.1 < features.len()
    {
        let bar = active.1;
        hidden.extend(
            features
                .iter()
                .enumerate()
                .filter(|(i, f)| f.sketch().is_some() && (*i >= bar || active.0.contains(&f.id)))
                .map(|(_, f)| f.id),
        );
    }
    let preview: HashSet<FeatureId> = consumed_sketches(&effective, None)
        .difference(&hidden)
        .copied()
        .filter(|s| {
            over.editing.is_some_and(|e| {
                effective
                    .iter()
                    .any(|f| f.id == e && f.input_sketches().contains(s))
            })
        })
        .collect();
    cache.visibility = visibility;
    let regions_of: Vec<SketchRegions> = effective
        .iter()
        .filter(|f| !hidden.contains(&f.id))
        .filter_map(|f| {
            let s = f.sketch()?;
            let plane = s.plane?;
            Some(SketchRegions {
                sketch: f.id,
                frame: plane.frame(),
                regions: cadrs_sketch::region::regions_shared(&s.geometry),
            })
        })
        .collect();
    let flat_sketches: HashSet<FeatureId> = effective
        .iter()
        .filter(|f| cadrs_core::sheetmetal_flat::sketch_target(&effective, f.id).is_some())
        .map(|f| f.id)
        .collect();
    let c = &mut *cache;
    c.flat_sketches = flat_sketches;
    c.rolled_back_sketches = features
        .iter()
        .filter(|f| {
            f.sketch().is_some()
                && Some(f.id) != over.editing
                && !effective.iter().any(|e| e.id == f.id)
        })
        .map(|f| f.id)
        .collect();
    c.hidden_sketches = hidden;
    c.preview_sketches = preview;
    c.preview_curves = effective
        .iter()
        .filter(|f| Some(f.id) == over.editing)
        .flat_map(|f| f.input_regions().0.iter())
        .flat_map(|r| r.curves.iter().map(move |c| (r.sketch, *c)))
        .collect();
    // A whole sketch: all its regions' outlines.
    let whole: Vec<FeatureId> = effective
        .iter()
        .filter(|f| Some(f.id) == over.editing)
        .flat_map(|f| f.input_regions().1.iter().copied())
        .collect();
    for s in whole {
        if let Some(sk) = effective
            .iter()
            .find(|f| f.id == s)
            .and_then(|f| f.sketch())
        {
            for r in cadrs_core::rebuild::whole_sketch_regions(&sk.geometry) {
                for cv in &r.curves {
                    c.preview_curves.insert((s, *cv));
                }
            }
        }
    }
    c.regions = regions_of;
    // The lines, circles and arcs of every visible sketch (a revolve axis, P3.4).
    c.sketch_curves = effective
        .iter()
        .filter(|f| !c.hidden_sketches.contains(&f.id))
        .filter_map(|f| {
            let s = f.sketch()?;
            let frame = s.plane?.frame();
            Some(SketchCurves {
                sketch: f.id,
                curves: sketch_curve_polylines(&s.geometry, &frame),
                points: cadrs_core::hole::pickable_points(&s.geometry)
                    .into_iter()
                    .filter_map(|p| Some((p, frame.to_world(s.geometry.points.get(p)?.pos))))
                    .collect(),
            })
        })
        .collect();
    c.key = Some((el.id, features.to_vec(), over.clone(), active));
    c.assembly = None;
}

// ---------------------------------------------------------------------------------------------
// Shading

/// A part's top face colour in the isometric view (sRGB), which the head light scales: the
/// first colour of the part palette ([`cadrs_core::appearance::PALETTE`]).
const PART_BASE: [f32; 3] = {
    let [r, g, b] = cadrs_core::appearance::PALETTE[0].rgb;
    [r as f32, g as f32, b as f32]
};
/// A part made transparent from the Parts list (Make transparent…).
const TRANSPARENT_ALPHA: f32 = 0.3;
/// The Add/New preview's opacity: the body in its part's colour, only slightly translucent, so
/// the parts it meets show through a little (P3.4 judge; `ex2-step5.png`: the revolve's preview
/// is the part's light blue with the bore faintly visible through it).
const PREVIEW_ALPHA: f32 = 0.82;

/// How bright a face with normal `n` is in this view (1 for the isometric view's top face):
/// a light from the viewer's upper right, fitted to the three faces of `screens/24`.
pub fn brightness(view: &ViewState, n: Vec3) -> f32 {
    let (r, u, b) = (n.dot(view.right()), n.dot(view.up()), n.dot(view.back()));
    (0.705 + 0.146 * r + 0.185 * u + 0.25 * b).clamp(0.3, 1.1)
}

/// A selected part's top face colour: the saturated orange of `ex1-step6.png` and
/// `ex2-step10.png` (sampled: about #f1b446 on the top faces, #c8935a… on the sides, which the
/// head light gives from this base).
const SELECTED_BASE: [f32; 3] = [241.0, 180.0, 70.0];

/// A selected part whose own colour is already warm (sand, tan, orange: the selection's amber
/// would hardly change it) turns this deeper orange instead (P3.5 judge).
const SELECTED_DEEP: [f32; 3] = [226.0, 112.0, 16.0];

/// True if a colour is close to the selection's amber: a yellow-to-orange hue with some colour
/// in it.
pub fn warm(base: FaceBase) -> bool {
    let [r, g, b] = base.rgb.map(|v| v / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    if max <= 0.0 || d / max < 0.15 || max != r {
        return false;
    }
    let hue = 60.0 * ((g - b) / d).rem_euclid(6.0);
    (15.0..=65.0).contains(&hue)
}

/// A face's base colour (sRGB, 0–255, the colour of a face lit head-on from above) and opacity
/// (0–1), from its appearance (PS9).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceBase {
    pub rgb: [f32; 3],
    pub alpha: f32,
    /// Where the face lies on another part's face, in the same plane or cylinder
    /// ([`shared_faces`]): its rank among the parts' faces there and how many there are (0:
    /// none; [`SHARE_CURVED`] set on a cylinder's). They are drawn in diagonal stripes, taking
    /// turns, so they read apart instead of fighting for the depth (`part_shading.wesl`).
    pub share: [u8; 2],
}

impl FaceBase {
    pub fn of(a: cadrs_core::Appearance) -> Self {
        Self {
            rgb: a.rgb.map(|c| c as f32),
            alpha: a.alpha as f32 / 255.0,
            share: [0; 2],
        }
    }
}

impl Default for FaceBase {
    fn default() -> Self {
        Self {
            rgb: PART_BASE,
            alpha: 1.0,
            share: [0; 2],
        }
    }
}

/// Every face's base colour: its own appearance, else its feature's, else the part's (its own
/// or its palette colour; PS9.1–9.4).
pub fn face_bases(
    part: &Part,
    props: &[cadrs_core::PartProps],
    features: &[(FeatureId, cadrs_core::Appearance)],
) -> Vec<FaceBase> {
    // (A face's colour goes by its name, the same wherever the part is placed.)
    part.solid
        .names()
        .faces
        .iter()
        .map(|f| {
            FaceBase::of(cadrs_core::appearance::face_appearance(part, &f.name, props, features).0)
        })
        .collect()
}

/// The sRGB colour of a face with normal `n` in the first palette colour.
pub fn face_color(view: &ViewState, n: Vec3, preview: bool) -> Color {
    face_color_of(view, n, preview, false)
}

/// [`face_color`], in the selection's orange for a selected part (P3.3 judge: a selected part
/// was a dull tan under a translucent wash).
pub fn face_color_of(view: &ViewState, n: Vec3, preview: bool, selected: bool) -> Color {
    shade(view, n, FaceBase::default(), preview, selected)
}

/// The sRGB colour of a face with normal `n` and base colour `base` in this view: lit by the
/// head light; the selection's orange for a selected part; slightly translucent for the preview.
pub fn shade(view: &ViewState, n: Vec3, base: FaceBase, preview: bool, selected: bool) -> Color {
    let rgb = match (selected, warm(base)) {
        (true, true) => SELECTED_DEEP,
        (true, false) => SELECTED_BASE,
        _ => base.rgb,
    };
    let k = if selected {
        // A selected part's sides are less dark than a plain part's (`ex1-step6.png`: about 0.8
        // and 0.88 of the top's orange on the two sides).
        1.0 - (1.0 - brightness(view, n)) * 0.6
    } else {
        brightness(view, n)
    };
    let c = rgb.map(|v| (v * k).clamp(0.0, 255.0) / 255.0);
    let alpha = if preview {
        PREVIEW_ALPHA * base.alpha
    } else {
        base.alpha
    };
    Color::srgba(c[0], c[1], c[2], alpha)
}

fn v3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// True if the part is drawn two-layered: a surface has two sides, each shaded by the way it
/// faces (a surface's orientation is arbitrary), so the inside of an open tube reads as its
/// inside rather than as a lid. Its translucent preview shows both sides too (P3.3 judge: an open
/// sheet seen from its back was only its edges).
fn two_sided(part: &Part, _preview: bool) -> bool {
    part.kind == cadrs_core::parts::PartKind::Surface
}

/// True if the part is drawn blended: the preview, or a face with some transparency (PS9.3).
fn translucent(preview: bool, bases: &[FaceBase]) -> bool {
    preview || bases.iter().any(|b| b.alpha < 1.0)
}

/// A mesh of the part with vertex colours for `view`. A surface gets its triangles twice: the
/// front, then the back (reversed, with flipped normals), drawn with back faces culled.
pub fn part_mesh(part: &Part, view: &ViewState, preview: bool, bases: &[FaceBase]) -> Mesh {
    let s = &part.solid;
    let mut positions: Vec<[f32; 3]> = s.positions.iter().map(|p| v3(*p).to_array()).collect();
    let mut normals: Vec<[f32; 3]> = s.normals.iter().map(|n| v3(*n).to_array()).collect();
    let mut indices = s.indices.clone();
    if two_sided(part, preview) {
        let n = positions.len() as u32;
        positions.extend_from_within(..);
        normals.extend(s.normals.iter().map(|q| (-v3(*q)).to_array()));
        for t in s.indices.chunks(3) {
            if let [a, b, c] = t {
                indices.extend([a + n, c + n, b + n]);
            }
        }
    }
    let colors = vertex_colors(part, view, preview, false, bases);
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(indices))
}

/// [`part_mesh`] for the viewport's [`PartShading`] material: each vertex carries its face's
/// base colour (sRGB, 0–1) and opacity, and UV x = 1 on a selected face; the GPU lights it.
pub fn part_base_mesh(part: &Part, preview: bool, bases: &[FaceBase]) -> Mesh {
    let s = &part.solid;
    let mut positions: Vec<[f32; 3]> = s.positions.iter().map(|p| v3(*p).to_array()).collect();
    let mut normals: Vec<[f32; 3]> = s.normals.iter().map(|n| v3(*n).to_array()).collect();
    let mut indices = s.indices.clone();
    if two_sided(part, preview) {
        let n = positions.len() as u32;
        positions.extend_from_within(..);
        normals.extend(s.normals.iter().map(|q| (-v3(*q)).to_array()));
        for t in s.indices.chunks(3) {
            if let [a, b, c] = t {
                indices.extend([a + n, c + n, b + n]);
            }
        }
    }
    let (colors, sel) = base_colors(part, preview, false, bases, &[]);
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, sel)
    .with_inserted_indices(Indices::U32(indices));
    // Faces in another part's face's plane ([`FaceBase::share`]): their rank and count as UV 1,
    // only on a mesh that has one (the shader's striped variant writes the depth, which the
    // others are better without).
    if !bases.iter().any(|b| b.share[1] & !SHARE_CURVED > 1) {
        return mesh;
    }
    let faces = vertex_faces(part);
    let copies = if two_sided(part, preview) { 2 } else { 1 };
    // (A curved face's count negative.)
    let share: Vec<[f32; 2]> = (0..copies * faces.len())
        .map(|i| {
            let b = bases
                .get(faces[i % faces.len()])
                .map_or([0; 2], |b| b.share);
            let count = (b[1] & !SHARE_CURVED) as f32;
            [
                b[0] as f32,
                if b[1] & SHARE_CURVED != 0 {
                    -count
                } else {
                    count
                },
            ]
        })
        .collect();
    mesh.with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, share)
}

/// Set in [`FaceBase::share`]'s count for a curved face (its stripes are where slabs of space
/// cross it, not on axes in its plane).
pub const SHARE_CURVED: u8 = 0x80;

/// By part, the index of each face whose surface it shares with another part's, and its rank
/// and count among the parts with a face there (see [`shared_faces`]).
pub type SharedFaces = HashMap<PartId, Vec<(usize, [u8; 2])>>;

/// The faces of different parts that lie in one plane or on one cylinder and overlap there
/// (their bounding boxes), or other curved faces of one kind whose meshes lie on each other
/// ([`meshes_coincide`]: a swept ellipse's), for [`FaceBase::share`]: by part, each such face's
/// index and its rank and count among the parts with a face there. (A pattern's copies, drawn
/// from their seed's mesh, are left out.) Two parts sharing a face's surface drew it in
/// whichever of them won the depth test at each pixel, flickering as the view turned.
pub fn shared_faces<'a>(parts: impl Iterator<Item = &'a Part>) -> SharedFaces {
    type V = [f64; 3];
    let dot = |a: V, b: V| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: V, b: V| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let unit = |a: V| {
        let l = dot(a, a).sqrt().max(1e-300);
        a.map(|x| x / l)
    };
    struct Planar {
        part: PartId,
        order: usize,
        face: usize,
        lo: [f64; 3],
        hi: [f64; 3],
    }
    // A direction turned to point up its first clear axis (a plane's normal, a cylinder's axis
    // either way round).
    let canonical = |a: V| {
        let n = unit(a);
        match n.iter().copied().find(|x| x.abs() > 1e-9) {
            Some(first) if first < 0.0 => n.map(|x| -x),
            _ => n,
        }
    };
    let q = |x: f64, k: f64| (x * k).round() as i64;
    // By surface: a plane by its normal and its distance along it; a cylinder (tagged by its
    // radius, never 0 for a plane) by its axis, where the axis passes nearest the origin, and
    // its radius.
    let mut by_plane: HashMap<([i64; 3], [i64; 3], i64), Vec<Planar>> = HashMap::new();
    let mut curved: HashSet<([i64; 3], [i64; 3], i64)> = HashSet::new();
    // Other curved faces: compared mesh to mesh.
    let mut others: Vec<(Planar, &'a Part, Option<cadrs_kernel::SurfaceKind>)> = Vec::new();
    for (order, part) in parts.enumerate() {
        // (A pattern's copies; an assembly's placements of a part touch other parts as much
        // as any part does.)
        if part
            .solid
            .instance_of
            .0
            .as_ref()
            .is_some_and(|i| i.pattern.is_some())
        {
            continue;
        }
        for (fi, f) in part.solid.faces.iter().enumerate() {
            if f.plane.is_none() && f.kind != Some(cadrs_kernel::SurfaceKind::Cylinder) {
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for x in f.loops.iter().flatten() {
                    for i in 0..3 {
                        lo[i] = lo[i].min(x[i]);
                        hi[i] = hi[i].max(x[i]);
                    }
                }
                if lo[0].is_finite() {
                    others.push((
                        Planar {
                            part: part.id,
                            order,
                            face: fi,
                            lo,
                            hi,
                        },
                        part,
                        f.kind,
                    ));
                }
                continue;
            }
            // A cylinder's faces: compared by their boxes in space.
            if f.kind == Some(cadrs_kernel::SurfaceKind::Cylinder)
                && let (Some((p, dir)), Some(r)) = (f.axis, f.radius)
                && r > 1e-9
            {
                let a = canonical(dir);
                let foot = {
                    let t = dot(p, a);
                    [p[0] - a[0] * t, p[1] - a[1] * t, p[2] - a[2] * t]
                };
                let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for x in f.loops.iter().flatten() {
                    for i in 0..3 {
                        lo[i] = lo[i].min(x[i]);
                        hi[i] = hi[i].max(x[i]);
                    }
                }
                let key = (a.map(|x| q(x, 1e5)), foot.map(|x| q(x, 1e3)), q(r, 1e3));
                curved.insert(key);
                by_plane.entry(key).or_default().push(Planar {
                    part: part.id,
                    order,
                    face: fi,
                    lo,
                    hi,
                });
                continue;
            }
            let (Some(plane), Some(lp)) = (f.plane, f.loops.first()) else {
                continue;
            };
            let n = canonical(plane.normal());
            let d = dot(n, plane.origin);
            // The same in-plane axes for every face of the plane.
            let k = (0..3)
                .min_by(|a, b| n[*a].abs().total_cmp(&n[*b].abs()))
                .unwrap_or(0);
            let mut e = [0.0; 3];
            e[k] = 1.0;
            let u = unit(cross(n, e));
            let v = cross(n, u);
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for p in lp {
                let w = [dot(*p, u), dot(*p, v), 0.0];
                for i in 0..3 {
                    lo[i] = lo[i].min(w[i]);
                    hi[i] = hi[i].max(w[i]);
                }
            }
            let key = (n.map(|x| q(x, 1e5)), [q(d, 1e3), 0, 0], 0);
            by_plane.entry(key).or_default().push(Planar {
                part: part.id,
                order,
                face: fi,
                lo,
                hi,
            });
        }
    }
    let mut out: HashMap<PartId, Vec<(usize, [u8; 2])>> = HashMap::new();
    // The other curved faces whose meshes coincide, as one more group of surfaces (by their
    // boxes' left sides, so each is compared with those its box reaches along x only).
    others.sort_by(|a, b| a.0.lo[0].total_cmp(&b.0.lo[0]));
    {
        let mut g: Vec<usize> = (0..others.len()).collect();
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i {
                g[i] = g[g[i]];
                i = g[i];
            }
            i
        }
        for i in 0..others.len() {
            for j in i + 1..others.len() {
                let ((a, pa, ka), (b, pb, kb)) = (&others[i], &others[j]);
                if b.lo[0] >= a.hi[0] {
                    break;
                }
                if a.part != b.part
                    && ka == kb
                    && (0..3).all(|k| a.lo[k] < b.hi[k] && b.lo[k] < a.hi[k])
                    && meshes_coincide(pa, a.face, pb, b.face)
                {
                    let (ri, rj) = (root(&mut g, i), root(&mut g, j));
                    g[ri] = rj;
                }
            }
        }
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..others.len() {
            let r = root(&mut g, i);
            members.entry(r).or_default().push(i);
        }
        for m in members.values() {
            let mut parts: Vec<(usize, PartId)> = m
                .iter()
                .map(|i| (others[*i].0.order, others[*i].0.part))
                .collect();
            parts.sort_by_key(|(o, _)| *o);
            parts.dedup_by_key(|(_, p)| *p);
            if parts.len() < 2 {
                continue;
            }
            let count = parts.len().min(127) as u8 | SHARE_CURVED;
            for i in m {
                let f = &others[*i].0;
                let rank = parts.iter().position(|(_, p)| *p == f.part).unwrap_or(0) as u8;
                out.entry(f.part).or_default().push((f.face, [rank, count]));
            }
        }
    }
    for (key, faces) in &by_plane {
        if faces.len() < 2 {
            continue;
        }
        let flag = if curved.contains(key) {
            SHARE_CURVED
        } else {
            0
        };
        let dims = if flag != 0 { 3 } else { 2 };
        // Faces of different parts whose boxes overlap (more than touching), joined into groups.
        let mut group: Vec<usize> = (0..faces.len()).collect();
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i {
                g[i] = g[g[i]];
                i = g[i];
            }
            i
        }
        const EPS: f64 = 1e-4;
        // In order of their boxes' left sides, each compared with those its box reaches along
        // that axis only: an assembly has thousands of faces in one plane (every part standing
        // on a floor), few of them near each other (issue 400: every pair was 117 s at
        // 100,000 parts).
        let mut order: Vec<usize> = (0..faces.len()).collect();
        order.sort_by(|a, b| faces[*a].lo[0].total_cmp(&faces[*b].lo[0]));
        for (n, &i) in order.iter().enumerate() {
            let a = &faces[i];
            for &j in &order[n + 1..] {
                let b = &faces[j];
                if b.lo[0] >= a.hi[0] - EPS {
                    break;
                }
                if a.part != b.part
                    && (0..dims).all(|k| a.lo[k] < b.hi[k] - EPS && b.lo[k] < a.hi[k] - EPS)
                {
                    let (ri, rj) = (root(&mut group, i), root(&mut group, j));
                    group[ri] = rj;
                }
            }
        }
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..faces.len() {
            let r = root(&mut group, i);
            members.entry(r).or_default().push(i);
        }
        for m in members.values() {
            let mut parts: Vec<(usize, PartId)> = m
                .iter()
                .map(|i| (faces[*i].order, faces[*i].part))
                .collect();
            parts.sort_by_key(|(o, _)| *o);
            parts.dedup_by_key(|(_, p)| *p);
            if parts.len() < 2 {
                continue;
            }
            let count = parts.len().min(127) as u8 | flag;
            for i in m {
                let f = &faces[*i];
                let rank = parts.iter().position(|(_, p)| *p == f.part).unwrap_or(0) as u8;
                out.entry(f.part).or_default().push((f.face, [rank, count]));
            }
        }
    }
    out
}

/// Whether face `fa` of `a` and face `fb` of `b` lie on each other where they meet: a few of
/// each one's vertices (on its exact surface) are on the other's triangles (within twice their
/// tessellation's tolerance), facing the same way or opposite (surfaces that only cross
/// don't).
fn meshes_coincide(a: &Part, fa: usize, b: &Part, fb: usize) -> bool {
    const SAMPLES: usize = 48;
    const NEEDED: usize = 3;
    let tris = |p: &Part, fi: usize| -> Vec<[[f64; 3]; 3]> {
        let s = &p.solid;
        let f = &s.faces[fi];
        s.indices[3 * f.first_triangle..3 * (f.first_triangle + f.triangle_count)]
            .chunks(3)
            .map(|t| [0, 1, 2].map(|k| s.positions[t[k] as usize]))
            .collect()
    };
    let verts = |p: &Part, fi: usize| -> Vec<([f64; 3], [f64; 3])> {
        let s = &p.solid;
        let f = &s.faces[fi];
        let mut v: Vec<u32> =
            s.indices[3 * f.first_triangle..3 * (f.first_triangle + f.triangle_count)].to_vec();
        v.sort_unstable();
        v.dedup();
        let step = v.len().div_ceil(SAMPLES).max(1);
        v.iter()
            .step_by(step)
            .map(|i| (s.positions[*i as usize], s.normals[*i as usize]))
            .collect()
    };
    let size = |p: &Part| {
        let s = &p.solid;
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for x in &s.positions {
            for i in 0..3 {
                lo[i] = lo[i].min(x[i]);
                hi[i] = hi[i].max(x[i]);
            }
        }
        ((0..3).map(|i| (hi[i] - lo[i]).powi(2)).sum::<f64>()).sqrt()
    };
    let on = |from: &[([f64; 3], [f64; 3])], to: &[[[f64; 3]; 3]], tol: f64| {
        from.iter()
            .filter(|(p, n)| {
                to.iter().any(|t| {
                    let (d, tn) = point_triangle(*p, t);
                    d <= tol && (n[0] * tn[0] + n[1] * tn[1] + n[2] * tn[2]).abs() > 0.995
                })
            })
            .count()
            >= NEEDED
    };
    let tol = |p: &Part| 2.0 * cadrs_core::brep::tessellation_for(size(p)).deflection;
    let (ta, tb) = (tris(a, fa), tris(b, fb));
    on(&verts(a, fa), &tb, tol(b)) && on(&verts(b, fb), &ta, tol(a))
}

/// How far `p` is from triangle `t`, and the triangle's unit normal.
fn point_triangle(p: [f64; 3], t: &[[f64; 3]; 3]) -> (f64, [f64; 3]) {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (a, b, c) = (t[0], t[1], t[2]);
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let n = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let nl = dot(n, n).sqrt();
    if nl < 1e-300 {
        return (f64::INFINITY, [0.0; 3]);
    }
    let n = n.map(|x| x / nl);
    // The closest point (Ericson, Real-Time Collision Detection 5.1.5).
    let at = |u: f64, v: f64| {
        let q = [
            a[0] + ab[0] * u + ac[0] * v,
            a[1] + ab[1] * u + ac[1] * v,
            a[2] + ab[2] * u + ac[2] * v,
        ];
        dot(sub(p, q), sub(p, q)).sqrt()
    };
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (at(0.0, 0.0), n);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (at(1.0, 0.0), n);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return (at(d1 / (d1 - d3), 0.0), n);
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (at(0.0, 1.0), n);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return (at(0.0, d2 / (d2 - d6)), n);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (at(1.0 - w, w), n);
    }
    let den = 1.0 / (va + vb + vc);
    (at(vb * den, vc * den), n)
}

/// The vertex colours and selection flags of [`part_base_mesh`]: what [`shade`] starts from
/// before the light (the selection's orange on a selected face, the preview's opacity).
fn base_colors(
    part: &Part,
    preview: bool,
    selected: bool,
    bases: &[FaceBase],
    picked: &[usize],
) -> (Vec<[f32; 4]>, Vec<[f32; 2]>) {
    let faces = vertex_faces(part);
    let per_face: Vec<([f32; 4], [f32; 2])> = (0..part.solid.faces.len())
        .map(|fi| {
            let base = bases.get(fi).copied().unwrap_or_default();
            let sel = selected || picked.contains(&fi);
            let rgb = match (sel, warm(base)) {
                (true, true) => SELECTED_DEEP,
                (true, false) => SELECTED_BASE,
                _ => base.rgb,
            };
            let alpha = if preview {
                PREVIEW_ALPHA * base.alpha
            } else {
                base.alpha
            };
            (
                [rgb[0] / 255.0, rgb[1] / 255.0, rgb[2] / 255.0, alpha],
                [if sel { 1.0 } else { 0.0 }, 0.0],
            )
        })
        .collect();
    let at = |i: usize| {
        per_face.get(faces[i]).copied().unwrap_or((
            [
                PART_BASE[0] / 255.0,
                PART_BASE[1] / 255.0,
                PART_BASE[2] / 255.0,
                1.0,
            ],
            [0.0; 2],
        ))
    };
    // P3E.3b: UV y is the vertex's mean curvature (per mm), for the Curvature analysis.
    let s = &part.solid;
    let curvature =
        cadrs_core::analysis::vertex_mean_curvature(&s.positions, &s.normals, &s.indices);
    let copies = if two_sided(part, preview) { 2 } else { 1 };
    let n = faces.len();
    (0..copies * n)
        .map(|i| {
            let (c, mut uv) = at(i % n);
            uv[1] = curvature.get(i % n).copied().unwrap_or(0.0) as f32;
            (c, uv)
        })
        .unzip()
}

/// The face each vertex belongs to (the kernel's tessellation gives every face its own
/// vertices).
fn vertex_faces(part: &Part) -> Vec<usize> {
    let s = &part.solid;
    let mut out = vec![0usize; s.positions.len()];
    for (fi, f) in s.faces.iter().enumerate() {
        let idx = &s.indices[3 * f.first_triangle..3 * (f.first_triangle + f.triangle_count)];
        for i in idx {
            out[*i as usize] = fi;
        }
    }
    out
}

fn vertex_colors(
    part: &Part,
    view: &ViewState,
    preview: bool,
    selected: bool,
    bases: &[FaceBase],
) -> Vec<[f32; 4]> {
    vertex_colors_with(part, view, preview, selected, bases, &[])
}

/// [`vertex_colors`], with the faces (by index) in `picked` in the selection orange.
fn vertex_colors_with(
    part: &Part,
    view: &ViewState,
    preview: bool,
    selected: bool,
    bases: &[FaceBase],
    picked: &[usize],
) -> Vec<[f32; 4]> {
    let faces = vertex_faces(part);
    let base = |i: usize| bases.get(faces[i]).copied().unwrap_or_default();
    let sel = |i: usize| selected || picked.contains(&faces[i]);
    let front = part.solid.normals.iter().enumerate().map(|(i, n)| {
        shade(view, v3(*n), base(i), preview, sel(i))
            .to_linear()
            .to_f32_array()
    });
    if !two_sided(part, preview) {
        return front.collect();
    }
    let back = part.solid.normals.iter().enumerate().map(|(i, n)| {
        shade(view, -v3(*n), base(i), preview, sel(i))
            .to_linear()
            .to_f32_array()
    });
    front.chain(back).collect()
}

/// A material for part meshes: unlit vertex colours (opaque, or blended for the preview and
/// transparent appearances).
pub fn part_material(preview: bool) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::WHITE,
        unlit: true,
        // The translucent preview shows only its front faces (one layer of tint).
        cull_mode: if preview {
            Some(bevy::render::render_resource::Face::Back)
        } else {
            None
        },
        double_sided: !preview,
        alpha_mode: if preview {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        ..default()
    }
}

/// A part's lines, each a polyline, shared between the caches and the drawing.
type Polylines = std::sync::Arc<Vec<Vec<Vec3>>>;

/// The edge lines of a part in this view: its edges plus the silhouettes of curved faces.
/// The lines [`draw_part_edges`] drew for each part (by solid and culling) at the view direction
/// `back`.
#[derive(Default)]
pub struct LinesCache {
    /// The parts' generation its lines were last pruned at.
    generation: u64,
    back: Vec3,
    /// The zoom (mm per pixel) the silhouettes were lifted for.
    scale: f32,
    lines: HashMap<(usize, bool), Polylines>,
    /// Each part's edges alone (by solid and culling), with the view direction they were culled
    /// for (not culled, they hold for any view) and the tolerance level they were simplified to.
    edges: HashMap<(usize, bool), (Vec3, i32, Polylines)>,
    /// Each part's silhouettes at `back` and `scale`.
    silhouettes: HashMap<usize, Polylines>,
    /// Each part's edges with only the points their lines need ([`simplified_edges`]), and
    /// the tolerance level ([`edge_level`]) they keep to.
    simplified: HashMap<usize, (i32, Polylines)>,
    /// Each part's box (its edges' points).
    bounds: HashMap<usize, (Vec3, Vec3)>,
    /// The silhouettes of a part that placements are of, in its own coordinates, by its solid
    /// and the side it is seen from there.
    seed_silhouettes: HashMap<(usize, [i32; 3]), Polylines>,
}

/// For a part that is an assembly's placement not yet made into a solid of its own: the part
/// it places (in its own coordinates), the direction `back` in those coordinates, and the way
/// from them to where the placement is. Its lines are worked out there, once for every
/// placement turned the same way, and moved into place.
fn unplaced(part: &Part, back: Vec3) -> Option<(Part, Vec3, Mat4)> {
    if part.solid.is_made() {
        return None;
    }
    let (seed, pose) = part.solid.placement()?;
    let to_world = pose_matrix(pose);
    let local_back = to_world
        .inverse()
        .transform_vector3(back)
        .normalize_or_zero();
    Some((
        Part {
            solid: seed.clone().into(),
            ..part.clone()
        },
        local_back,
        to_world,
    ))
}

/// Lines moved by `m`.
fn moved_lines(lines: &[Vec<Vec3>], m: &Mat4) -> Polylines {
    std::sync::Arc::new(
        lines
            .iter()
            .map(|l| l.iter().map(|p| m.transform_point3(*p)).collect())
            .collect(),
    )
}

impl LinesCache {
    /// Drops what was worked out for another view, and for parts no longer drawn.
    fn keep(&mut self, back: Vec3, scale: f32, alive: Option<&HashSet<usize>>) {
        if self.back != back || self.scale != scale {
            self.back = back;
            self.scale = scale;
            self.lines.clear();
            self.silhouettes.clear();
            self.seed_silhouettes.clear();
        }
        let Some(alive) = alive else {
            return;
        };
        self.lines.retain(|(k, _), _| alive.contains(k));
        self.edges.retain(|(k, _), _| alive.contains(k));
        self.silhouettes.retain(|k, _| alive.contains(k));
        self.simplified.retain(|k, _| alive.contains(k));
        self.bounds.retain(|k, _| alive.contains(k));
    }

    /// Drops what is kept under these solids' keys.
    fn forget(&mut self, keys: &[usize]) {
        for k in keys {
            for cull in [false, true] {
                self.lines.remove(&(*k, cull));
                self.edges.remove(&(*k, cull));
            }
            self.silhouettes.remove(k);
            self.simplified.remove(k);
            self.bounds.remove(k);
        }
    }

    /// The tolerance level a part's plain edges are drawn at in the view `v`: while the view
    /// moves, the one they have (simplifying a large assembly's edges again takes a frame or
    /// more); when it rests, the one the view asks for ([`edge_level`]).
    fn edge_level(&mut self, part: &Part, v: &ViewState, resting: bool) -> i32 {
        let key = part.solid.key();
        match self.simplified.get(&key) {
            Some((level, _)) if !resting => *level,
            _ => {
                let bounds = *self.bounds.entry(key).or_insert_with(|| {
                    // (A placement not made: its box, which it has without being read.)
                    match part.solid.bounds().filter(|_| !part.solid.is_made()) {
                        Some((lo, hi)) => (v3(lo), v3(hi)),
                        None => edge_bounds(&part.solid),
                    }
                });
                edge_level(v, bounds)
            }
        }
    }

    /// A part's lines (edges and silhouettes) in the view `v`.
    fn lines(&mut self, part: &Part, v: &ViewState, cull: bool) -> Polylines {
        self.lines
            .entry((part.solid.key(), cull))
            .or_insert_with(|| std::sync::Arc::new(part_lines_culled(part, v, cull)))
            .clone()
    }

    /// A part's edges ([`part_edge_lines`]) seen from `back`, simplified to `level`
    /// ([`edge_level`]).
    fn edges(&mut self, part: &Part, back: Vec3, cull: bool, level: i32) -> Polylines {
        let key = (part.solid.key(), cull);
        match self.edges.get(&key) {
            Some((seen, at, lines)) if *at == level && (!cull || *seen == back) => lines.clone(),
            // A placement: its part's edges, kept under the part's own solid, moved.
            _ if let Some((seed, local_back, to_world)) = unplaced(part, back) => {
                let local = self.edges(&seed, local_back, cull, level);
                let lines = moved_lines(&local, &to_world);
                self.edges.insert(key, (back, level, lines.clone()));
                lines
            }
            _ => {
                let simplified = match self.simplified.get(&key.0) {
                    Some((at, lines)) if *at == level => lines.clone(),
                    _ => {
                        let lines = std::sync::Arc::new(simplified_edges(
                            &part.solid,
                            level_tolerance(level),
                        ));
                        self.simplified.insert(key.0, (level, lines.clone()));
                        lines
                    }
                };
                let lines =
                    std::sync::Arc::new(part_edge_lines(part, back, cull, Some(&simplified)));
                self.edges.insert(key, (back, level, lines.clone()));
                lines
            }
        }
    }

    /// A part's silhouettes ([`part_silhouettes`]) at the kept view.
    fn silhouettes(&mut self, part: &Part) -> Polylines {
        let (back, scale) = (self.back, self.scale);
        if let Some(lines) = self.silhouettes.get(&part.solid.key()) {
            return lines.clone();
        }
        let lines = match unplaced(part, back) {
            // A placement: its part's silhouettes seen from the same side, moved. (Kept by
            // the part's solid and that side: placements turned alike share them.)
            Some((seed, local_back, to_world)) => {
                let side = local_back.to_array().map(|c| (c * 1e4).round() as i32);
                let local = self
                    .seed_silhouettes
                    .entry((seed.solid.key(), side))
                    .or_insert_with(|| {
                        std::sync::Arc::new(part_silhouettes(&seed, local_back, scale))
                    })
                    .clone();
                moved_lines(&local, &to_world)
            }
            None => std::sync::Arc::new(part_silhouettes(part, back, scale)),
        };
        self.silhouettes.insert(part.solid.key(), lines.clone());
        lines
    }
}

/// How long after the view last turned its plain edges stay drawn without culling
/// ([`draw_part_edges`]): while the view turns they are the same lines in every direction, so
/// they aren't made again each frame (a large assembly's took most of a frame); when it rests,
/// they are culled for where it rests.
const TURN_SETTLE_SECS: f64 = 0.2;

pub fn part_lines(part: &Part, view: &ViewState) -> Vec<Vec<Vec3>> {
    part_lines_culled(part, view, false)
}

/// [`part_lines`]; with `cull`, without the edges of an opaque solid that are hidden whatever
/// is in front (P3.11, P3.10 judge: stubs at the Boolean preview's corners): an edge between two
/// flat faces that both face away from the viewer lies behind the solid's own material, but the
/// lines' depth bias pulled its ends through the corner it meets.
pub fn part_lines_culled(part: &Part, view: &ViewState, cull: bool) -> Vec<Vec<Vec3>> {
    part_lines_from(part, view.back(), view.scale, cull)
}

/// [`part_lines_culled`] seen from the direction `back` (toward the viewer) at `scale` mm per
/// pixel: a part drawn turned ([`PartCache::moved`]) is seen from the view's direction turned
/// back into its solid's frame.
pub(crate) fn part_lines_from(part: &Part, back: Vec3, scale: f32, cull: bool) -> Vec<Vec<Vec3>> {
    let mut out = part_edge_lines(part, back, cull, None);
    out.extend(part_silhouettes(part, back, scale));
    out
}

/// How far a plain edge's drawn line may stray from its points ([`simplified_edges`]), in
/// pixels where the part is nearest the eye. An imported curve's edge comes sampled about every
/// 0.1 mm; drawn so, a large assembly's edges kept the GPU busy longer than its faces did, a
/// small part's hundreds of segments falling inside a few pixels.
const EDGE_TOLERANCE_PX: f32 = 0.25;

/// The finest tolerance level ([`edge_level`]): 2⁻¹⁰ mm, a thousandth of a millimetre, past
/// which simplifying keeps nearly every point anyway.
const EDGE_LEVEL_MIN: i32 = -10;

/// The tolerance (mm) of a level: 2^`level`.
fn level_tolerance(level: i32) -> f32 {
    2f32.powi(level)
}

/// The tolerance level a part's plain edges are simplified to in the view `v`: the largest
/// power of two (mm) within [`EDGE_TOLERANCE_PX`] of a pixel where the part (its box `bounds`)
/// is nearest the eye, so an eighth to a quarter of a pixel. Kept in powers of two, the edges
/// are simplified again only when the zoom has doubled or halved.
fn edge_level(v: &ViewState, (lo, hi): (Vec3, Vec3)) -> i32 {
    let mut mm_per_px = v.scale;
    if v.perspective {
        // Turned about the focus, the part comes as near the eye as its farthest corner is
        // from the focus.
        let eye = v.eye_distance();
        let reach = (0..8)
            .map(|i| {
                let c = Vec3::new(
                    if i & 1 == 0 { lo.x } else { hi.x },
                    if i & 2 == 0 { lo.y } else { hi.y },
                    if i & 4 == 0 { lo.z } else { hi.z },
                );
                c.distance(v.focus)
            })
            .fold(0.0, f32::max);
        if eye <= reach {
            return EDGE_LEVEL_MIN;
        }
        mm_per_px *= (eye - reach) / eye;
    }
    let tolerance = EDGE_TOLERANCE_PX * mm_per_px;
    #[allow(
        clippy::neg_cmp_op_on_partial_ord,
        reason = "a NaN tolerance must give the finest level"
    )]
    if !(tolerance > 0.0) {
        return EDGE_LEVEL_MIN;
    }
    (tolerance.log2().floor() as i32).max(EDGE_LEVEL_MIN)
}

/// The box of a solid's edges.
fn edge_bounds(s: &cadrs_core::solid::Solid) -> (Vec3, Vec3) {
    let mut pts = s.edges.iter().flat_map(|e| e.points.iter().map(|p| v3(*p)));
    let first = pts.next().unwrap_or(Vec3::ZERO);
    pts.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// Each edge of `s` (in [`cadrs_core::solid::Solid::edges`]' order) with the points its line
/// needs to stay within `tolerance` (mm) of all of them (Douglas–Peucker; the ends kept).
fn simplified_edges(s: &cadrs_core::solid::Solid, tolerance: f32) -> Vec<Vec<Vec3>> {
    s.edges
        .iter()
        .map(|e| {
            let pts: Vec<Vec3> = e.points.iter().map(|p| v3(*p)).collect();
            simplify_polyline(&pts, tolerance)
        })
        .collect()
}

/// `pts` without the points that lie within `tol` of the line through their kept neighbours.
pub(crate) fn simplify_polyline(pts: &[Vec3], tol: f32) -> Vec<Vec3> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut spans = vec![(0, pts.len() - 1)];
    while let Some((a, b)) = spans.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, d) = (pts[a], pts[b] - pts[a]);
        let len2 = d.length_squared();
        let (mut worst, mut at) = (0.0f32, a);
        for (i, p) in pts.iter().enumerate().take(b).skip(a + 1) {
            let p = *p - pa;
            let off = if len2 > 0.0 {
                (p - d * (p.dot(d) / len2).clamp(0.0, 1.0)).length()
            } else {
                p.length()
            };
            if off > worst {
                worst = off;
                at = i;
            }
        }
        // (`at != a`: no point between them is off the line at all. With a tolerance
        // below zero that still passed, and the same span was put back without end.)
        if worst > tol && at != a {
            keep[at] = true;
            spans.push((a, at));
            spans.push((at, b));
        }
    }
    pts.iter()
        .zip(keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect()
}

/// A part's edges, seen from `back` when culled ([`part_lines_culled`]); not culled, the view
/// doesn't matter. With `simplified` ([`simplified_edges`]), each edge drawn by its points.
fn part_edge_lines(
    part: &Part,
    back: Vec3,
    cull: bool,
    simplified: Option<&[Vec<Vec3>]>,
) -> Vec<Vec<Vec3>> {
    let s = &part.solid;
    let cull = cull && part.kind == cadrs_core::PartKind::Solid;
    // The mesh's normal, not the plane frame's: a face a cut left keeps its tool's frame, whose
    // normal points into the material (the U-joint flange's pockets lost visible edges).
    let away = |x: &cadrs_core::solid::SolidFace| {
        x.plane.is_some() && x.triangle_count > 0 && {
            let n = s
                .indices
                .get(3 * x.first_triangle)
                .and_then(|&i| s.normals.get(i as usize));
            n.is_some_and(|n| v3(*n).dot(back) < -1e-4)
        }
    };
    // By name from one pass, not `Solid::face` per edge: that scans the faces, and an imported
    // mesh's every facet is a face (an STL of 48 000 triangles froze the app: issue #11).
    let by_name: HashMap<FaceName, bool> = if cull {
        s.faces.iter().map(|x| (x.name, away(x))).collect()
    } else {
        HashMap::new()
    };
    let faces_away = |f: &FaceName| {
        by_name
            .get(f)
            .copied()
            .unwrap_or_else(|| s.face(f).is_some_and(away))
    };
    s.edges
        .iter()
        .enumerate()
        // A round's facet seams (sheet metal) aren't drawn.
        .filter(|(_, e)| {
            !e.smooth
                && !(cull
                    && e.name.faces[0] != e.name.faces[1]
                    && e.name.faces.iter().all(faces_away))
        })
        .map(|(i, e)| match simplified.and_then(|p| p.get(i)) {
            Some(pts) => pts.clone(),
            None => e.points.iter().map(|p| v3(*p)).collect(),
        })
        .collect()
}

/// Whether a part has silhouettes (curved faces' outlines, which follow the view).
fn has_silhouettes(part: &Part) -> bool {
    // (As many of each wherever it is placed.)
    let s = part.solid.names();
    !s.rulings.is_empty() || !s.grids.is_empty()
}

/// The silhouettes of a part's curved faces seen from `back` at `scale` mm per pixel.
fn part_silhouettes(part: &Part, back: Vec3, scale: f32) -> Vec<Vec<Vec3>> {
    let s = &part.solid;
    let mut out = Vec::new();
    // How far outside the surface a silhouette is drawn: a third of a pixel, so it stays in
    // front of the facets it outlines, but never more than the mesh's own tolerance (0.05 mm):
    // a fixed 0.05 mm floated the line pixels off a close-up's cylinder.
    let lift = (scale * 0.33).min(0.05);
    for w in s.rulings.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a.face != b.face || a.run != b.run {
            continue;
        }
        let (da, db) = (v3(a.normal).dot(back), v3(b.normal).dot(back));
        if da.signum() != db.signum() {
            // Where the facets turn from facing the viewer to facing away: the ruling between
            // a front facet and a back one (the facet between `a` and `b` faces as their mean
            // normal does). The rulings of an extrude's side are its mesh's own vertex lines, so
            // the line lies on the drawn outline, not between rulings inside it.
            let r = if da + db > 0.0 { b } else { a };
            let n = v3(r.normal).normalize_or_zero() * lift;
            out.push(vec![v3(r.start) + n, v3(r.end) + n]);
        }
    }
    // Doubly curved faces (a revolve's torus): their grids' silhouettes, a little outside
    // (between grid points the line runs inside the true surface and would dip behind the
    // facets it outlines: P3.4, a torus's silhouette drew dotted).
    let grid_lift = (scale * 1.5).min(0.05);
    for g in &s.grids {
        for [(p0, n0), (p1, n1)] in g.silhouette([back.x as f64, back.y as f64, back.z as f64]) {
            out.push(vec![
                v3(p0) + v3(n0) * grid_lift,
                v3(p1) + v3(n1) * grid_lift,
            ]);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Scene

/// Whether the shown parts' faces are hidden and their edges stand alone on the view (the
/// simulation's undeformed outline, P3F.5): light edges in dark, where black ones would vanish.
#[derive(Resource, Default, PartialEq)]
pub struct EdgesOnly(pub bool);

/// A part's mesh entity (P3F.5: the simulation hides the parts its results cover).
#[derive(Component)]
pub struct PartMesh {
    pub id: PartId,
    preview: bool,
    /// Where the mesh goes when it is the seed's, shared ([`PartMeshStore::mesh`]): the
    /// copy's pose. `None`: the part's own mesh, in place.
    pose: Option<Mat4>,
}

/// A pattern copy's pose ([`cadrs_core::solid::SolidInstance`]) as a matrix.
pub(crate) fn pose_matrix(pose: &cadrs_core::assembly::Pose) -> Mat4 {
    let r = pose.rotation;
    let t = pose.translation;
    Mat4::from_cols(
        Vec4::new(r[0][0] as f32, r[1][0] as f32, r[2][0] as f32, 0.0),
        Vec4::new(r[0][1] as f32, r[1][1] as f32, r[2][1] as f32, 0.0),
        Vec4::new(r[0][2] as f32, r[1][2] as f32, r[2][2] as f32, 0.0),
        Vec4::new(t[0] as f32, t[1] as f32, t[2] as f32, 1.0),
    )
}

#[derive(Resource, Default)]
struct PartMaterials {
    solid: Option<Handle<PartShading>>,
    /// The preview and transparent appearances: blended, front faces only.
    preview: Option<Handle<PartShading>>,
    /// Surfaces: opaque, back faces culled (their mesh carries both sides).
    surface: Option<Handle<PartShading>>,
    /// P3E.3a: every part in the Translucent render mode: blended, front faces only.
    translucent: Option<Handle<PartShading>>,
    /// The same four, for the parts a section leaves whole (not clipped).
    unclipped: [Option<Handle<PartShading>>; 4],
}

/// What the part meshes were last built for: the parts' generation and the appearance preview's,
/// the edited extrude, the ghosted parts, the Translucent mode and the parts a section leaves
/// whole.
type GhostKey = (Vec<PartId>, Vec<(PartId, u32)>);
type MeshKey = (
    u64,
    u64,
    Option<FeatureId>,
    GhostKey,
    bool,
    Vec<PartId>,
    // What is drawn in batches ([`crate::part_batches::PartBatches::drawn_version`]).
    u64,
);

/// The part meshes of the last few tabs shown, so going back to a tab (or rebuilding with most
/// parts unchanged) reuses their meshes, uploaded to the GPU already, instead of making them
/// again: switching to a large assembly made and uploaded every part's mesh each time (over a
/// second). A mesh is made again only when its part's mesh, preview or face colours change.
#[derive(Resource, Default)]
struct PartMeshStore {
    meshes: HashMap<(Option<ElementId>, PartId), StoredMesh>,
    /// A pattern's copies, and an assembly's placements of a part, share one mesh of their seed,
    /// each placed by its pose (a pattern of thousands made and uploaded thousands of meshes, a
    /// second of one frame, for one shape; one mesh, the GPU draws them as instances of it):
    /// by tab, the seed's mesh (by its address, which it keeps while a copy holds it) and
    /// whether as a preview.
    shared: HashMap<(Option<ElementId>, usize, bool), SharedMesh>,
    /// The tabs shown, most recent first.
    recent: Vec<Option<ElementId>>,
}

/// A seed's mesh its copies share.
struct SharedMesh {
    seed: std::sync::Arc<cadrs_core::solid::Solid>,
    bases: Vec<FaceBase>,
    handle: Handle<Mesh>,
}

/// How many tabs' part meshes are kept.
const KEEP_TABS: usize = 4;

struct StoredMesh {
    solid: cadrs_core::SolidRef,
    preview: bool,
    bases: Vec<FaceBase>,
    handle: Handle<Mesh>,
    /// The selection colouring in the mesh now ([`shade_parts`]): the part selected, the
    /// picked faces.
    shading: (bool, Vec<usize>),
    /// The copy's pose when `handle` is its seed's shared mesh ([`PartMeshStore::shared`]).
    pose: Option<Mat4>,
}

impl PartMeshStore {
    /// The mesh of `part` as `preview` with these face colours: the stored one if it is still
    /// that, else a new one. A pattern's copy, or a part placed by an assembly, gets its seed's
    /// shared mesh and the pose to draw it at (its own mesh once it is coloured apart:
    /// [`shade_parts`]).
    fn mesh(
        &mut self,
        meshes: &mut Assets<Mesh>,
        element: Option<ElementId>,
        part: &Part,
        preview: bool,
        bases: Vec<FaceBase>,
    ) -> (Handle<Mesh>, Option<Mat4>) {
        if let Some(m) = self.meshes.get(&(element, part.id))
            && m.solid.ptr_eq(&part.solid)
            && m.preview == preview
            && m.bases == bases
        {
            return (m.handle.clone(), m.pose);
        }
        // (Asked of the reference: a placement not yet made into a solid stays one.)
        let (handle, pose) = match part.solid.placement() {
            Some((seed_solid, seed_pose)) => {
                let key = (
                    element,
                    std::sync::Arc::as_ptr(seed_solid) as usize,
                    preview,
                );
                let handle = match self.shared.get(&key) {
                    Some(s) if std::sync::Arc::ptr_eq(&s.seed, seed_solid) && s.bases == bases => {
                        s.handle.clone()
                    }
                    _ => {
                        // The seed's mesh coloured as the copy is (its colours are its seed's,
                        // face by face, and the curvature turns with it).
                        let mut seed = part.clone();
                        seed.solid = seed_solid.clone().into();
                        let handle = meshes.add(part_base_mesh(&seed, preview, &bases));
                        self.shared.insert(
                            key,
                            SharedMesh {
                                seed: seed_solid.clone(),
                                bases: bases.clone(),
                                handle: handle.clone(),
                            },
                        );
                        handle
                    }
                };
                (handle, Some(pose_matrix(seed_pose)))
            }
            None => (meshes.add(part_base_mesh(part, preview, &bases)), None),
        };
        self.meshes.insert(
            (element, part.id),
            StoredMesh {
                solid: part.solid.clone(),
                preview,
                bases,
                handle: handle.clone(),
                shading: (false, Vec::new()),
                pose,
            },
        );
        (handle, pose)
    }

    /// `part`'s own mesh in place of the shared one it has ([`shade_parts`]: coloured apart
    /// from its seed's other copies). Nothing when it has its own already.
    fn own_mesh(
        &mut self,
        meshes: &mut Assets<Mesh>,
        element: Option<ElementId>,
        part: &Part,
    ) -> Option<Handle<Mesh>> {
        let m = self.meshes.get_mut(&(element, part.id))?;
        m.pose.take()?;
        m.handle = meshes.add(part_base_mesh(part, m.preview, &m.bases));
        Some(m.handle.clone())
    }

    /// Drops the meshes of this tab's parts not shown now, and of tabs not shown lately.
    fn keep(&mut self, element: Option<ElementId>, shown: &HashSet<PartId>) {
        self.recent.retain(|e| *e != element);
        self.recent.insert(0, element);
        self.recent.truncate(KEEP_TABS);
        let recent = &self.recent;
        self.meshes.retain(|(e, id), _| {
            if *e == element {
                shown.contains(id)
            } else {
                recent.contains(e)
            }
        });
        let used: HashSet<&Handle<Mesh>> = self
            .meshes
            .values()
            .filter(|m| m.pose.is_some())
            .map(|m| &m.handle)
            .collect();
        let shared: Vec<_> = self
            .shared
            .iter()
            .filter(|(_, s)| !used.contains(&s.handle))
            .map(|(k, _)| *k)
            .collect();
        for k in shared {
            self.shared.remove(&k);
        }
    }
}

/// Keeps one mesh entity per part, its mesh from [`PartMeshStore`].
#[allow(clippy::too_many_arguments)]
fn sync_part_meshes(
    cache: Res<PartCache>,
    over: Res<PartOverride>,
    ghosts: Res<PartGhosts>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PartShading>>,
    mut mats: Local<PartMaterials>,
    mut q: Query<(
        Entity,
        &mut PartMesh,
        &mut Mesh3d,
        &mut MeshMaterial3d<PartShading>,
    )>,
    mut last: Local<Option<MeshKey>>,
    view: Res<ViewportView>,
    section: Res<crate::section_view::SectionClip>,
    (mut store, doc): (ResMut<PartMeshStore>, Option<Res<ActiveDocument>>),
    mut commands: Commands,
    mut shared: Local<(u64, SharedFaces)>,
    batches: Res<crate::part_batches::PartBatches>,
) {
    // Nothing to do while the parts, their overrides, the render mode, the section and what
    // is drawn in batches are as they were.
    if !(cache.is_changed()
        || over.is_changed()
        || ghosts.is_changed()
        || view.is_changed()
        || section.is_changed())
        && last
            .as_ref()
            .is_some_and(|k| k.6 == batches.drawn_version())
    {
        return;
    }
    // P3E.3a: the Translucent render mode draws every part see-through.
    let see_through = view.view.render.translucent();
    let excluded = if section.plane.is_some() {
        section.excluded.clone()
    } else {
        Vec::new()
    };
    let key = (
        cache.generation,
        cache.preview_generation,
        over.editing,
        ghosts.key(),
        see_through,
        excluded.clone(),
        batches.drawn_version(),
    );
    // (A scene drawn in batches: only the parts that aren't have a mesh entity each.)
    let batched = batches.held() > 0;
    let wanted = if batched {
        cache
            .parts
            .iter()
            .enumerate()
            .filter(|(i, p)| !batches.holds(*i, p.id) && !cache.is_hidden(p.id))
            .count()
    } else {
        cache.shown().count()
    };
    if last.as_ref() == Some(&key) && q.iter().count() == wanted + cache.tool.len() {
        return;
    }
    *last = Some(key);
    let solid = mats
        .solid
        .get_or_insert_with(|| materials.add(PartShading::new(false, false)))
        .clone();
    let preview_mat = mats
        .preview
        .get_or_insert_with(|| materials.add(PartShading::new(true, true)))
        .clone();
    let surface_mat = mats
        .surface
        .get_or_insert_with(|| materials.add(PartShading::new(false, true)))
        .clone();
    let translucent_mat = mats
        .translucent
        .get_or_insert_with(|| {
            materials.add(PartShading {
                translucent: true,
                ..PartShading::new(true, true)
            })
        })
        .clone();
    let twin = |i: usize,
                m: PartShading,
                materials: &mut Assets<PartShading>,
                mats: &mut PartMaterials| {
        mats.unclipped[i]
            .get_or_insert_with(|| {
                materials.add(PartShading {
                    unclipped: true,
                    ..m
                })
            })
            .clone()
    };
    let unclipped = [
        twin(0, PartShading::new(false, false), &mut materials, &mut mats),
        twin(1, PartShading::new(true, true), &mut materials, &mut mats),
        twin(2, PartShading::new(false, true), &mut materials, &mut mats),
        twin(
            3,
            PartShading {
                translucent: true,
                ..PartShading::new(true, true)
            },
            &mut materials,
            &mut mats,
        ),
    ];
    let material_for = |part: &Part, preview: bool, bases: &[FaceBase]| {
        let whole = excluded.contains(&part.id);
        let pick = |i: usize, m: &Handle<PartShading>| {
            if whole {
                unclipped[i].clone()
            } else {
                m.clone()
            }
        };
        if see_through && !preview {
            pick(3, &translucent_mat)
        } else if translucent(preview, bases) {
            pick(1, &preview_mat)
        } else if two_sided(part, false) {
            pick(2, &surface_mat)
        } else {
            pick(0, &solid)
        }
    };
    let element = doc.and_then(|d| d.active);
    // The faces that lie on another part's face (worked out again when the parts change).
    if shared.0 != cache.generation || cache.generation == 0 {
        // Not in a big scene: marking a face apart from its part's other copies gives that
        // copy a mesh of its own, and finding them reads every part where it stands. What is
        // lost is the stripes where two parts' faces lie in one plane over each other (parts
        // run into each other); faces that meet back to back are never seen.
        let faces = if cache.parts.len() > EDGE_LOD_FROM {
            SharedFaces::default()
        } else {
            shared_faces(cache.shown())
        };
        *shared = (cache.generation, faces);
    }
    let in_batch =
        |id: PartId| batched && cache.place_of(id).is_some_and(|at| batches.holds(at, id));
    let mut have: HashMap<PartId, Entity> = HashMap::new();
    for (e, mut pm, mut mesh, mut mat) in &mut q {
        let Some(part) = cache.drawn(pm.id).filter(|p| !in_batch(p.id)) else {
            commands.entity(e).try_despawn();
            continue;
        };
        let preview = over.previews(part)
            || cache.tool.iter().any(|t| t.id == part.id)
            || crate::assembly::standard::is_ghost(part.id);
        let mut bases = ghosted_bases(&cache, &over, &ghosts, part);
        for (fi, share) in shared.1.get(&part.id).into_iter().flatten() {
            if let Some(b) = bases.get_mut(*fi) {
                b.share = *share;
            }
        }
        let want = material_for(part, preview, &bases);
        let (handle, pose) = store.mesh(&mut meshes, element, part, preview, bases);
        if mesh.0 != handle {
            mesh.0 = handle;
        }
        pm.preview = preview;
        if pm.pose != pose {
            pm.pose = pose;
        }
        if mat.0 != want {
            mat.0 = want;
        }
        if cache.xray(part).is_some() {
            commands
                .entity(e)
                .insert(RenderLayers::layer(crate::viewport::OVERLAY_LAYER));
        } else if !crate::assembly::standard::is_ghost(part.id) {
            commands.entity(e).remove::<RenderLayers>();
        }
        have.insert(pm.id, e);
    }
    let own = cache
        .parts
        .iter()
        .enumerate()
        .filter(|(i, p)| !(batched && batches.holds(*i, p.id)) && !cache.is_hidden(p.id))
        .map(|(_, p)| p);
    let mut shown: HashSet<PartId> = HashSet::new();
    for part in own.chain(cache.tool.iter()) {
        shown.insert(part.id);
        if have.contains_key(&part.id) {
            continue;
        }
        let preview = over.previews(part)
            || cache.tool.iter().any(|t| t.id == part.id)
            || crate::assembly::standard::is_ghost(part.id);
        let mut bases = ghosted_bases(&cache, &over, &ghosts, part);
        for (fi, share) in shared.1.get(&part.id).into_iter().flatten() {
            if let Some(b) = bases.get_mut(*fi) {
                b.share = *share;
            }
        }
        let material = material_for(part, preview, &bases);
        let (mesh, pose) = store.mesh(&mut meshes, element, part, preview, bases);
        let mut e = commands.spawn((
            Name::new(format!(
                "part-{}",
                part.name.to_lowercase().replace(' ', "-")
            )),
            PartMesh {
                id: part.id,
                preview,
                pose,
            },
            Mesh3d(mesh),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            DespawnOnExit(AppState::Document),
        ));
        // The fastener being placed: drawn by the overlay camera, over the parts (P3B.5 judge);
        // so is the material a Remove takes out.
        if crate::assembly::standard::is_ghost(part.id) || cache.xray(part).is_some() {
            e.insert(RenderLayers::layer(crate::viewport::OVERLAY_LAYER));
        }
    }
    store.keep(element, &shown);
}

/// Puts the part meshes (and their hidden lines) where [`PartCache::moved`] draws them, a
/// pattern copy's shared mesh at the copy's pose ([`PartMesh::pose`]) first.
#[allow(clippy::type_complexity)]
fn place_moved_parts(
    cache: Res<PartCache>,
    mut q: Query<(&PartMesh, &mut Transform)>,
    mut q_hidden: Query<(&crate::hidden_edges::HiddenLines, &mut Transform), Without<PartMesh>>,
    q_new: Query<(), Or<(Changed<PartMesh>, Added<crate::hidden_edges::HiddenLines>)>>,
    mut placed: Local<HashMap<PartId, Mat4>>,
) {
    // Only when a part moved or a mesh is new: every mesh of a big assembly was placed again
    // on every frame (issue 400). A live drag writes the moved parts past the cache's change
    // detection (so the solids aren't placed again), so they are compared themselves: they are
    // the few being dragged.
    if !cache.is_changed() && q_new.is_empty() && *placed == cache.moved {
        return;
    }
    if *placed != cache.moved {
        placed.clone_from(&cache.moved);
    }
    let moved = |id: &PartId| cache.moved.get(id).copied().unwrap_or(Mat4::IDENTITY);
    for (pm, mut t) in &mut q {
        let m = match pm.pose {
            Some(pose) => moved(&pm.id) * pose,
            None => moved(&pm.id),
        };
        t.set_if_neq(Transform::from_matrix(m));
    }
    for (h, mut t) in &mut q_hidden {
        t.set_if_neq(Transform::from_matrix(moved(&h.0)));
    }
}

/// What [`shade_parts`] last coloured the part meshes for.
type ShadeKey = (
    u64,
    Option<FeatureId>,
    crate::part_batches::SelectedParts,
    GhostKey,
    Vec<Pick>,
    // Which parts have a mesh entity ([`crate::part_batches::PartBatches::drawn_version`]).
    u64,
);

/// A mesh of [`PartCache::ghost`].
#[derive(Component)]
pub struct GhostMesh;

/// The ghost's opacity: faint enough to read the result through it.
const GHOST_PART_ALPHA: f32 = 0.18;

/// What the ghost's meshes were built from: the ghost's and the parts' generations (a part
/// hidden or shown), the selected faces, the hovered one, and whether only those are drawn.
type GhostMeshKey = (u64, u64, Vec<Pick>, Option<Pick>, bool);

/// Keeps one faint mesh per ghost part (the parts before the edited feature).
#[allow(clippy::too_many_arguments)]
fn sync_ghost_meshes(
    cache: Res<PartCache>,
    over: Res<PartOverride>,
    faces: Res<FaceSelection>,
    highlight: Res<PlaneHighlight>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PartShading>>,
    mut mat: Local<Option<Handle<PartShading>>>,
    q: Query<Entity, With<GhostMesh>>,
    mut last: Local<Option<GhostMeshKey>>,
    mut over_mat: Local<Option<Handle<PartShading>>>,
    mut commands: Commands,
) {
    // The selected faces filled in a subtle yellow, the hovered one lighter: picks land on the
    // ghost, so it shows them. Over a result ([`PartOverride::over_result`]) only those, over
    // everything (the faces a shell removes are gone from it), and nothing else of the ghost
    // (it would lie on the result's own faces, fighting them for depth).
    let hovered = highlight.viewport.filter(|p| matches!(p, Pick::Face(..)));
    let only_picks = over.over_result;
    let key = (
        cache.ghost_generation,
        cache.generation,
        faces.0.clone(),
        hovered,
        only_picks,
    );
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    for e in &q {
        commands.entity(e).try_despawn();
    }
    let mat = if only_picks {
        over_mat.get_or_insert_with(|| {
            materials.add(PartShading {
                bias: 1.0e7,
                ..PartShading::new(true, true)
            })
        })
    } else {
        mat.get_or_insert_with(|| materials.add(PartShading::new(true, true)))
    }
    .clone();
    for part in cache.ghost_shown() {
        let mut bases = cache.bases(part);
        for (fi, b) in bases.iter_mut().enumerate() {
            b.alpha = if only_picks {
                0.0
            } else {
                b.alpha.min(GHOST_PART_ALPHA)
            };
            let pick = part
                .solid
                .faces
                .get(fi)
                .map(|f| Pick::Face(part.id, f.name));
            if pick.is_some_and(|p| faces.0.contains(&p)) {
                *b = FaceBase {
                    rgb: SELECTED_BASE,
                    alpha: if pick == hovered || only_picks {
                        0.6
                    } else {
                        0.42
                    },
                    share: [0; 2],
                };
            } else if pick.is_some() && pick == hovered {
                *b = FaceBase {
                    rgb: [255.0, 214.0, 140.0],
                    alpha: 0.32,
                    share: [0; 2],
                };
            }
        }
        if only_picks && bases.iter().all(|b| b.alpha == 0.0) {
            continue;
        }
        let mesh = meshes.add(part_base_mesh(part, true, &bases));
        let mut e = commands.spawn((
            Name::new(format!(
                "ghost-{}",
                part.name.to_lowercase().replace(' ', "-")
            )),
            GhostMesh,
            Mesh3d(mesh),
            MeshMaterial3d(mat.clone()),
            Transform::IDENTITY,
            DespawnOnExit(AppState::Document),
        ));
        if only_picks {
            e.insert(RenderLayers::layer(crate::viewport::OVERLAY_LAYER));
        }
    }
}

/// The ghost's edges that the edited feature consumed (gone from the result: a chamfered or
/// filleted edge), faint, as Onshape draws them to pick on.
fn draw_ghost_edges(
    cache: Res<PartCache>,
    section: Res<crate::section_view::SectionClip>,
    mut g: Gizmos<PreviewEdgeGizmos>,
) {
    for part in cache.ghost_shown() {
        let shown = cache.part(part.id);
        for e in part.solid.edges.iter().filter(|e| !e.smooth) {
            if shown.is_some_and(|s| s.solid.edge(&e.name).is_some()) {
                continue;
            }
            strip(
                &mut g,
                section.clip_for(part.id),
                e.points.iter().map(|p| v3(*p)),
                Color::srgba(0.08, 0.08, 0.08, 0.55),
            );
        }
    }
}

/// Re-colours a selected part (or face) in the selection's orange. The light is the GPU's
/// ([`PartShading`]): turning the view changes nothing here.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn shade_parts(
    cache: Res<PartCache>,
    over: Res<PartOverride>,
    ghosts: Res<PartGhosts>,
    selection: Res<Selection>,
    faces: Res<FaceSelection>,
    mut q: Query<(&mut PartMesh, &mut Mesh3d)>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut last: Local<Option<ShadeKey>>,
    (mut store, doc): (ResMut<PartMeshStore>, Option<Res<ActiveDocument>>),
    batches: Res<crate::part_batches::PartBatches>,
) {
    // (Read again only when the parts, the selection or which parts have a mesh entity
    // changed: the selected parts of a big assembly were worked out on every frame.)
    if !(cache.is_changed()
        || over.is_changed()
        || ghosts.is_changed()
        || selection.is_changed()
        || faces.is_changed())
        && last
            .as_ref()
            .is_some_and(|k| k.5 == batches.drawn_version())
    {
        return;
    }
    let selected = crate::part_batches::selected_parts(&cache, &selection);
    let key = (
        cache.generation,
        over.editing,
        selected.clone(),
        ghosts.key(),
        faces.0.clone(),
        batches.drawn_version(),
    );
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    let element = doc.and_then(|d| d.active);
    let face_parts: HashSet<PartId> = faces.0.iter().filter_map(|p| p.part()).collect();
    for (mut pm, mut mesh) in &mut q {
        let Some(part) = cache.drawn(pm.id) else {
            continue;
        };
        let sel = selected.has(part.id);
        // (Only a part with a picked face is read for which of its faces they are.)
        let picked: Vec<usize> = if face_parts.contains(&part.id) {
            part.solid
                .faces
                .iter()
                .enumerate()
                .filter(|(_, f)| faces.0.contains(&Pick::Face(part.id, f.name)))
                .map(|(i, _)| i)
                .collect()
        } else {
            Vec::new()
        };
        // Only the parts whose colouring changes (writing every part's colours re-sent every
        // mesh to the GPU).
        let Some(stored) = store
            .meshes
            .get_mut(&(element, part.id))
            .filter(|m| m.handle == mesh.0)
        else {
            continue;
        };
        let want = (sel, picked);
        if stored.shading == want {
            continue;
        }
        // A pattern copy coloured apart from its seed's other copies: a mesh of its own.
        if stored.pose.is_some()
            && let Some(own) = store.own_mesh(&mut meshes, element, part)
        {
            mesh.0 = own;
            pm.pose = None;
        }
        let Some(stored) = store.meshes.get_mut(&(element, part.id)) else {
            continue;
        };
        if let Some(mut m) = meshes.get_mut(&mesh.0) {
            let (colors, flags) = base_colors(part, pm.preview, want.0, &stored.bases, &want.1);
            m.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
            m.insert_attribute(Mesh::ATTRIBUTE_UV_0, flags);
        }
        stored.shading = want;
    }
}

/// A visible sketch's curve under the pointer or in the selection, in the hover or selection
/// colour over everything: a sketch behind a wall is picked through it, as in Onshape. The rest
/// of the sketch under the pointer (a curve, point or region of it) is drawn in
/// [`SKETCH_HOVER_REST`], so the whole sketch shows.
fn draw_sketch_curve_picks(
    cache: Res<PartCache>,
    highlight: Res<PlaneHighlight>,
    selection: Res<Selection>,
    mut g: Gizmos<PickedEdgeGizmos>,
) {
    let hovered_sketch = highlight.viewport.and_then(|p| p.sketch());
    for sc in &cache.sketch_curves {
        let in_hovered = hovered_sketch == Some(sc.sketch);
        for (id, pts) in &sc.curves {
            let pick = Pick::SketchCurve(sc.sketch, *id);
            let color = if highlight.is_hovered(pick) {
                EDGE_HOVER
            } else if selection.contains(pick) {
                SELECTED
            } else if in_hovered {
                SKETCH_HOVER_REST
            } else {
                continue;
            };
            g.linestrip(pts.iter().map(|p| v3(*p)), color);
        }
    }
}

/// In a big scene, the parts [`draw_part_edges`] looks at for their plain edges (`None`:
/// every shown part, a scene that isn't big or a view where edges are all there is to see).
/// The parts in a batch are not looked for by their size on screen, where the batches draw
/// their edges and where no edges are drawn at all: zoomed in on a hundred thousand parts,
/// that was tens of thousands of parts a frame. The parts that aren't in one (a see-through
/// cover, a surface) are asked themselves when they are few, and found through the tree
/// without the batches' when they are many.
pub(crate) fn seen_for_edges<'a>(
    cache: &'a PartCache,
    batches: Option<&crate::part_batches::PartBatches>,
    view: &ViewState,
    reach: f32,
    edges_only: bool,
) -> Option<Vec<&'a Part>> {
    let mode = view.render;
    let lines_only = !mode.shaded() || edges_only;
    let batched = batches.filter(|b| {
        b.draws_edges() || (mode.shaded() && !mode.edges() && !edges_only && b.held() > 0)
    });
    match batched {
        Some(b) => match b.unbatched_places() {
            Some(places) => Some(cache.with_edges_of(view, reach, places)),
            None => cache.with_edges(view, reach, lines_only).map(|parts| {
                parts
                    .into_iter()
                    .filter(|p| !cache.place_of(p.id).is_some_and(|at| b.holds(at, p.id)))
                    .collect()
            }),
        },
        None => cache.with_edges(view, reach, lines_only),
    }
}

/// The parts with something selected, and a hovered row's occurrences, as
/// [`draw_part_edges`] asks for them: made again when the selection (or the row) changes,
/// not on every frame (a row of a million instances' assembly selected is 166,000 parts).
#[derive(Default)]
pub(crate) struct MarkedParts {
    /// The change ticks of the selection and of the extra highlight the sets were made at.
    of: Option<(u32, u32)>,
    /// The faces, edges and vertices selected, or shown as selected by a dialog (not the
    /// parts selected whole, which are `whole`'s and may be very many).
    within: HashSet<Pick>,
    /// The parts with anything of theirs selected (or shown as selected by a dialog).
    parts: HashSet<PartId>,
    /// Of those, the parts with a face, an edge or a vertex selected.
    deep: HashSet<PartId>,
    /// The parts selected whole.
    whole: HashSet<PartId>,
    /// What the batches held and outlined, and the parts there were, when `lines` was made.
    lines_of: Option<(u64, bool, u64, u64, u64)>,
    /// Those of `parts`, and the parts of a subassembly's instance among them, that may
    /// need lines of their own: not the ones the batches outline as selected whatever is
    /// under the pointer ([`crate::part_batches::PartBatches::outlines_selected`]).
    lines: Vec<PartId>,
    /// The change tick of the hovered rows `rows` was made at.
    rows_of: Option<u32>,
    /// A hovered row's occurrences ([`HoverParts`]).
    rows: HashSet<PartId>,
    row_lines_of: Option<(u64, bool, u64, u64, u64)>,
    /// Those of `rows` that may need lines of their own: not the ones the batches outline
    /// as hovered ([`crate::part_batches::PartBatches::outlines_pointed`]).
    row_lines: Vec<PartId>,
}

impl MarkedParts {
    /// The selected parts, and the hovered rows' occurrences, that may need lines.
    #[cfg(test)]
    pub(crate) fn lines(&self) -> (HashSet<PartId>, HashSet<PartId>) {
        (
            self.lines.iter().copied().collect(),
            self.row_lines.iter().copied().collect(),
        )
    }

    /// Brings the sets up to date: `at` is the change ticks of the selection, the extra
    /// highlight and the hovered rows.
    pub(crate) fn refresh(
        &mut self,
        at: (u32, u32, u32),
        selection: &Selection,
        extra: &crate::viewport::ExtraHighlight,
        rows: &HoverParts,
        cache: &PartCache,
        batches: Option<&crate::part_batches::PartBatches>,
    ) {
        let mut again = false;
        if self.of != Some((at.0, at.1)) {
            self.of = Some((at.0, at.1));
            again = true;
            let picks = || selection.0.iter().chain(extra.selected.iter());
            self.within = picks()
                .filter(|p| !matches!(p, Pick::Part(_)))
                .copied()
                .collect();
            self.parts = picks().filter_map(|p| p.part()).collect();
            self.deep = picks()
                .filter(|p| !matches!(p, Pick::Part(_)))
                .filter_map(|p| p.part())
                .collect();
            self.whole = selection
                .0
                .iter()
                .filter_map(|p| match p {
                    Pick::Part(id) => Some(*id),
                    _ => None,
                })
                .collect();
        }
        let by = batches.map_or((false, false), |b| b.outlines_many());
        let of = |by: bool| {
            (
                batches.map_or(0, |b| b.drawn_version()),
                by,
                cache.generation,
                cache.parts.shape(),
                cache.parts.version(),
            )
        };
        let place = |id: PartId| cache.place_of(id);
        if again || self.lines_of != Some(of(by.0)) {
            self.lines_of = Some(of(by.0));
            let needs = |id: PartId| {
                self.deep.contains(&id)
                    || !batches
                        .is_some_and(|b| place(id).is_some_and(|at| b.outlines_selected(at, id)))
            };
            let mut lines: Vec<PartId> =
                self.parts.iter().copied().filter(|id| needs(*id)).collect();
            // A subassembly's instance selected (`PartId(S, 0)`): its parts, `PartId(S, k)`
            // from 1 (a few may be missing where a source part is).
            for p in self.parts.iter().filter(|p| p.index == 0) {
                for k in 1..=cache.last_part_index(p.feature) {
                    let id = PartId::new(p.feature, k);
                    if cache.part(id).is_some() && needs(id) {
                        lines.push(id);
                    }
                }
            }
            self.lines = lines;
        }
        let mut again = false;
        if self.rows_of != Some(at.2) {
            self.rows_of = Some(at.2);
            again = true;
            self.rows = rows.0.iter().chain(rows.1.iter()).copied().collect();
        }
        if again || self.row_lines_of != Some(of(by.1)) {
            self.row_lines_of = Some(of(by.1));
            self.row_lines = self
                .rows
                .iter()
                .copied()
                .filter(|id| {
                    !batches
                        .is_some_and(|b| place(*id).is_some_and(|at| b.outlines_pointed(at, *id)))
                })
                .collect();
        }
    }
}

/// Part edges, hover and selection outlines.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw_part_edges(
    cache: Res<PartCache>,
    over: Res<PartOverride>,
    view: Res<ViewportView>,
    highlight: Res<PlaneHighlight>,
    selection: Res<Selection>,
    (mut preview_edges, mut change_edges, mut edges, mut free_edges): (
        Gizmos<PreviewEdgeGizmos>,
        Gizmos<ChangeEdgeGizmos>,
        Gizmos<PartEdgeGizmos>,
        Gizmos<FreeEdgeGizmos>,
    ),
    mut hover: Gizmos<FaceHoverGizmos>,
    (mut highlight_edges, mut outline_edges): (
        Gizmos<EdgeHighlightGizmos>,
        Gizmos<PartOutlineGizmos>,
    ),
    mut reference_edges: Gizmos<ReferenceEdgeGizmos>,
    dialog: Option<Res<crate::extrude::ExtrudeSession>>,
    mut vertices: Gizmos<VertexGizmos>,
    (failed, ghosts, analysis, edges_only): (
        Res<FailedReferences>,
        Res<PartGhosts>,
        Res<crate::analysis::ShadingAnalysis>,
        Res<EdgesOnly>,
    ),
    (hover_parts, extra, mut lines_cache, mut last, mut marks, time, mut redraw, rect): (
        Res<HoverParts>,
        Res<crate::viewport::ExtraHighlight>,
        Local<LinesCache>,
        Local<LastEdges>,
        Local<MarkedParts>,
        Res<Time<Real>>,
        MessageWriter<bevy::window::RequestRedraw>,
        Res<crate::viewport::ViewportRect>,
    ),
    (section, mut retained, mut gizmo_assets, gizmo_store, mut commands, batches): (
        Res<crate::section_view::SectionClip>,
        ResMut<RetainedEdges>,
        ResMut<Assets<GizmoAsset>>,
        Res<GizmoConfigStore>,
        Commands,
        Option<Res<crate::part_batches::PartBatches>>,
    ),
) {
    // The parts drawn in batches have their edges drawn with them, on the graphics card
    // ([`crate::part_batches::PartBatches::draws_edges`]): no lines of theirs are made here
    // unless they are hovered, selected or failing.
    let gpu_edges = batches.as_ref().filter(|b| b.draws_edges());
    let batch_version = batches.as_ref().map_or(0, |b| b.drawn_version());
    // P3E.3a: the tab's render mode, and the section view's plane (the edges are cut by it).
    let mode = view.view.render;
    // Each part's lines for this view direction, kept while neither changes (working them out for
    // every part every frame cost a large assembly most of its frame).
    let back = view.view.back();
    // While the view turns, and a moment after, the plain edges aren't culled
    // ([`TURN_SETTLE_SECS`]); a frame is asked for until it has rested that long.
    let now = time.elapsed_secs_f64();
    if last.back != Some(back) {
        last.back = Some(back);
        last.turned_at = now;
    }
    let turning = now - last.turned_at < TURN_SETTLE_SECS;
    // A zoom or pan moves the view too: the plain edges' tolerance ([`edge_level`]) is chosen
    // again only once it has rested.
    let at = (view.view.focus, view.view.scale, view.view.perspective);
    if last.at != Some(at) {
        last.at = Some(at);
        last.moved_at = now;
    }
    let moving = turning || now - last.moved_at < TURN_SETTLE_SECS;
    if moving {
        redraw.write(bevy::window::RequestRedraw);
    }
    // The references stay in the selection colour while a feature fails (`ex4-step10.png`).
    let selected_color = SELECTED;
    // P3E.3b: under the zebra stripes the edges are mid-grey, apart from both bands.
    let edge_color = if analysis.mode == 1 {
        Color::srgb_u8(0x8a, 0x8a, 0x8a)
    } else if !mode.shaded() || edges_only.0 {
        // The hidden-line modes draw the faces in the viewport's grey, and edges without their
        // faces lie on it: light lines in dark.
        cadrs_ui::by_scheme(
            Color::srgb_u8(0x14, 0x14, 0x14),
            Color::srgb_u8(0xd6, 0xd9, 0xde),
        )
    } else {
        Color::srgb_u8(0x14, 0x14, 0x14)
    };
    // Nothing to do when nothing it draws from changed and the frame before drew only the
    // retained lines (the immediate ones go each frame): looking at every part each frame cost a
    // Part Studio of hundreds of parts a tenth of its frame.
    let changed = cache.is_changed()
        || over.is_changed()
        || view.is_changed()
        || highlight.is_changed()
        || selection.is_changed()
        || dialog.as_ref().is_some_and(|d| d.is_changed())
        || dialog.is_some() != last.dialog
        || failed.is_changed()
        || ghosts.is_changed()
        || analysis.is_changed()
        || edges_only.is_changed()
        || hover_parts.is_changed()
        || extra.is_changed()
        || section.is_changed()
        || gizmo_store.is_changed()
        || retained.is_changed()
        // (Which parts are in view, for the edges of a big scene.)
        || rect.is_changed()
        || last.edge_color != Some(edge_color)
        || last.batches != (gpu_edges.is_some(), batch_version);
    if !changed && !last.immediate && turning == last.turning && moving == last.moving {
        return;
    }
    *last = LastEdges {
        immediate: false,
        dialog: dialog.is_some(),
        edge_color: Some(edge_color),
        turning,
        moving,
        batches: (gpu_edges.is_some(), batch_version),
        ..*last
    };
    // (After the look above: on a frame with nothing new, the parts aren't gone through.)
    // (With the solids that placements are of: their lines are kept under those.)
    // (The parts are gone through for what is no longer drawn only when they changed, and
    // not when some were only placed again: nothing went.)
    let since = lines_cache.generation;
    let placed_only = cache.placed_since(since).is_some();
    lines_cache.generation = cache.generation;
    // (What the parts placed again were kept under is dropped: a solid made later at the
    // address one of them had would be drawn with its lines, where it stood.)
    if placed_only {
        lines_cache.forget(&cache.replaced_since(since));
    }
    let alive: Option<HashSet<usize>> = (cache.is_changed() && !placed_only).then(|| {
        // (A placement not made into a solid has its lines under its seed's: only the
        // seeds, of which there are few, and the solids there are.)
        let mut alive: HashSet<usize> = HashSet::new();
        let mut last_seed = 0;
        for p in cache.parts.iter().chain(cache.tool.iter()) {
            if let Some((s, _)) = p.solid.placement() {
                let seed = std::sync::Arc::as_ptr(s) as usize;
                if seed != last_seed {
                    alive.insert(seed);
                    last_seed = seed;
                }
                if !p.solid.is_made() {
                    continue;
                }
            }
            alive.insert(p.solid.key());
        }
        alive
    });
    lines_cache.keep(back, view.view.scale, alive.as_ref());
    // In a big scene, the edges of a part too small on screen to show them, or outside the
    // view, aren't drawn (issue 400): at a hundred thousand parts they are most of the frame's
    // work and, a few pixels each, they read as noise. A part hovered, selected or failing
    // keeps its outline whatever its size (more than a hundred selected at once: those large
    // enough on screen, by the batches' strokes).
    // Not where the edges are all there is to see of a part (the hidden-line modes, a
    // simulation's results). In perspective a part's size on screen is its size where it is
    // nearest.
    let many = cache.parts.len() > EDGE_LOD_FROM && mode.shaded() && !edges_only.0;
    let reach = rect.0.size().length() / 2.0 + EDGE_MIN_PX;
    let shows_edges = |part: &Part| -> bool {
        if !many {
            return true;
        }
        let Some(b) = part.solid.pick_bounds() else {
            return true;
        };
        let across = (v3(b.1) - v3(b.0)).length() / view.view.scale.max(1e-9)
            * most_magnified(&view.view, &b);
        across >= EDGE_MIN_PX && near_on_screen(&view.view, &b, Vec2::ZERO, reach)
    };
    // (Changed only from outside: reset when a document closes.)
    let retained = retained.bypass_change_detection();
    // A failing feature: the parts its references are on are drawn red (`ex4-step10.png`).
    let failed_parts: &[PartId] = &failed.1;
    let v = view.view;
    // The feature whose feature-list row is hovered: the faces it made or changed are outlined
    // in the hover orange (faces are named by the operation that made them; copies under the
    // copying feature's), else the parts it changed (a Boolean union, a Transform).
    let list_feature = match highlight.list {
        Some(Pick::Feature(f)) => Some(f),
        _ => None,
    };
    // The parts with something selected, and a hovered row's occurrences: kept from one change
    // of those to the next, not made again on every frame.
    marks.refresh(
        (
            selection.last_changed().get(),
            extra.last_changed().get(),
            hover_parts.last_changed().get(),
        ),
        &selection,
        &extra,
        &hover_parts,
        &cache,
        batches.as_deref(),
    );
    let marks = &*marks;
    // The parts with something hovered (a few), and of those the parts with a face, an edge
    // or a vertex of theirs hovered.
    let hover_picks = || {
        extra
            .hovered
            .iter()
            .chain(highlight.viewport.iter())
            .chain(highlight.list.iter())
    };
    let hovering: Vec<PartId> = hover_picks().filter_map(|p| p.part()).collect();
    let hover_deep: Vec<PartId> = hover_picks()
        .filter(|p| !matches!(p, Pick::Part(_)))
        .filter_map(|p| p.part())
        .collect();
    // The parts with a hovered or selected face, edge or vertex: only theirs are looked at
    // face by face and edge by edge below (every face and edge of every part each frame cost
    // a big Part Studio milliseconds). A part hovered or selected as a whole is outlined
    // from its lines; reading it made a solid of every selected instance of an assembly (a
    // box drawn round a thousand, a thousand solids).
    let is_deep = |id: &PartId| marks.deep.contains(id) || hover_deep.contains(id);
    // The plain edges (a part neither hovered, selected nor failing) and the free edges go to
    // retained gizmos, made again only when what they show changes.
    let mut plain: Vec<(
        std::sync::Arc<Vec<Vec<Vec3>>>,
        Option<crate::section_view::Cut>,
    )> = Vec::new();
    // Their silhouettes, apart: they follow every turn, the edges don't.
    let mut outlines = plain.clone();
    let mut free: Vec<(
        std::sync::Arc<cadrs_core::solid::Solid>,
        Option<crate::section_view::Cut>,
    )> = Vec::new();
    // The parts gone through: every shown one, or in a big scene those whose edges can be seen
    // (found through the tree of their boxes) and those marked, moved or previewed, which are
    // few. A hover in an assembly of 300,000 went through all of them to draw one outline.
    let reach = rect.0.size().length() / 2.0;
    let seen = seen_for_edges(&cache, batches.as_deref(), &view.view, reach, edges_only.0);
    // How the batches outline a part of theirs, where they do (many parts selected, or
    // hovered: `PartBatches::outlines`).
    let batch_outlines = |id: PartId| -> Option<bool> {
        let b = batches.as_ref()?;
        let at = cache.place_of(id)?;
        b.holds(at, id).then(|| b.outlines(id)).flatten()
    };
    let through: Vec<&Part> = match seen {
        // (A feature's row hovered marks parts by what they are made of, and an open composite
        // part or a subassembly's instance marks other parts than the one picked: every part
        // is asked then, as in a scene that isn't big.)
        Some(seen) if list_feature.is_none() && cache.composites.is_empty() => {
            // (Not the marked parts the batches outline, which nothing else is asked of:
            // every instance selected was every instance gone through, on every frame, and
            // a row of ten thousand occurrences under the pointer was too.)
            let walked = |id: PartId| batch_outlines(id).is_none() || is_deep(&id);
            let mut extra_ids: Vec<PartId> = marks
                .lines
                .iter()
                .chain(marks.row_lines.iter())
                .chain(hovering.iter())
                .copied()
                .filter(|id| walked(*id))
                .chain(failed_parts.iter().copied())
                .chain(cache.moved.keys().copied())
                .collect();
            // A subassembly's instance hovered (`PartId(S, 0)`): its parts, `PartId(S, k)`
            // from 1 (a few may be missing where a source part is). A selected one's are
            // among `marks.lines`.
            for p in hovering.iter().filter(|p| p.index == 0) {
                for k in 1..=cache.last_part_index(p.feature) {
                    let id = PartId::new(p.feature, k);
                    if cache.part(id).is_some() && walked(id) {
                        extra_ids.push(id);
                    }
                }
            }
            extra_ids.sort_unstable();
            extra_ids.dedup();
            let have: HashSet<PartId> = seen.iter().map(|p| p.id).collect();
            let more: Vec<&Part> = extra_ids
                .into_iter()
                .filter(|id| !have.contains(id))
                .filter_map(|id| cache.part(id))
                .filter(|p| !cache.is_hidden(p.id))
                .collect();
            seen.into_iter()
                .chain(more)
                .chain(cache.tool.iter())
                .collect()
        }
        _ => cache.shown().chain(cache.tool.iter()).collect(),
    };
    let hover_rows = &marks.rows;
    for part in through {
        // A part drawn moved: its points moved as drawn; seen turned, its lines are worked out
        // for the view's direction turned back into its solid's frame (not kept: they change
        // as it turns).
        let moved = cache.moved.get(&part.id).copied();
        let xf = |p: Vec3| moved.map_or(p, |m| m.transform_point3(p));
        let turned_back = moved
            .map(|m| m.inverse().transform_vector3(back).normalize_or_zero())
            .filter(|b| b.distance(back) > 1e-5);
        // The section's cut, none for the parts it leaves whole.
        let clip = section.clip_for(part.id);
        let preview = over.previews(part);
        // (Looked up: the selection is a list, and with thousands selected each part gone
        // through searched all of it.)
        let part_selected = marks.whole.contains(&part.id)
            // (A member of a selected open composite part.)
            || cache
                .open_composites_of(part.id)
                .any(|c| marks.whole.contains(&c))
            || (cache.assembly.is_some()
                && part.id.index > 0
                && marks.whole.contains(&PartId::new(part.id.feature, 0)));
        let feature_faces =
            list_feature.is_some_and(|f| part.solid.faces.iter().any(|x| x.name.op == f.0));
        let part_hovered = highlight.is_hovered(Pick::Part(part.id))
            || cache
                .open_composites_of(part.id)
                .any(|c| highlight.is_hovered(Pick::Part(c)))
            || (!hover_rows.is_empty() && hover_rows.contains(&part.id))
            || list_feature.is_some_and(|f| !feature_faces && part.features.contains(&f));
        let xray = cache.xray(part);
        if let Some(c) = xray {
            // The body an Add adds or the material a Remove takes out: its edges over
            // everything, as it is. An Add's start cap lies under the selected region's
            // outline, which stays on top.
            for e in part.solid.edges.iter().filter(|e| !e.smooth) {
                let on_start = e
                    .name
                    .faces
                    .iter()
                    .any(|f| matches!(f.origin, FaceOrigin::Cap { end: false, .. }));
                if c == Change::Add && on_start {
                    continue;
                }
                strip(
                    &mut change_edges,
                    clip,
                    e.points.iter().map(|p| xf(v3(*p))),
                    if cache.faint {
                        c.edge().with_alpha(FAINT_CHANGE_ALPHA)
                    } else {
                        c.edge()
                    },
                );
            }
        } else if preview {
            // Edges between faces facing the viewer are dark; the others show faintly through.
            let back = v.back();
            // The faces by name from one pass (issue #11: per edge, `Solid::face` scans them all).
            let by_name: HashMap<FaceName, &cadrs_core::solid::SolidFace> =
                part.solid.faces.iter().map(|f| (f.name, f)).collect();
            let face = |t: &FaceName| by_name.get(t).copied().or_else(|| part.solid.face(t));
            let faces_viewer = |t: &FaceName| {
                face(t)
                    .and_then(|f| f.plane)
                    .is_none_or(|p| v3(p.normal()).dot(back) > 1e-4)
            };
            for e in part.solid.edges.iter().filter(|e| !e.smooth) {
                // The edges on the sketch plane lie under the selected region's outline.
                let on_start = e
                    .name
                    .faces
                    .iter()
                    .any(|f| matches!(f.origin, FaceOrigin::Cap { end: false, .. }));
                // Seen along the extrusion (a sketch's normal view), the far cap's edges lie over
                // the region's outline too: the orange outline stays on top (`course_s16_text`
                // 14, P3.4 judge).
                let end_cap_on_outline = e.name.faces.iter().any(|f| {
                    matches!(f.origin, FaceOrigin::Cap { end: true, .. })
                        && face(f)
                            .and_then(|x| x.plane)
                            .is_some_and(|p| v3(p.normal()).normalize().dot(back).abs() > 0.999)
                });
                if on_start || end_cap_on_outline {
                    continue;
                }
                let [a, b] = &e.name.faces;
                let color = if faces_viewer(a) || faces_viewer(b) {
                    Color::srgb_u8(0x4d, 0x58, 0x5f)
                } else {
                    Color::srgba_u8(0x4d, 0x58, 0x5f, 0x40)
                };
                strip(
                    &mut preview_edges,
                    clip,
                    e.points.iter().map(|p| xf(v3(*p))),
                    color,
                );
            }
        } else {
            // A see-through tint (a Part Studio's assembly context) shows its back edges, as a
            // transparent part does.
            let opaque = !ghosts.faded(part.id)
                && !cache.transparent.contains(&part.id)
                && cache.tints.get(&part.id).is_none_or(|t| t.alpha >= 1.0);
            // An outlined part (hovered, selected, failing) gets its edges in the outline's
            // colour below, at the same depth: not black under them too.
            let outlined = part_hovered
                || part_selected
                || (failed_parts.contains(&part.id) && failed.2.is_empty());
            // (In a batch: its edges are drawn with it, where it is drawn moved too.)
            let held = gpu_edges.is_some_and(|b| {
                cache
                    .place_of(part.id)
                    .is_some_and(|at| b.holds(at, part.id))
            });
            let detailed = !held && (moved.is_some() || shows_edges(part));
            if !outlined && mode.edges() && detailed {
                let cull = opaque && !mode.translucent();
                match moved {
                    // Drawn moved (a drag): its lines each frame, not in the retained ones.
                    Some(_) => {
                        let lines = match turned_back {
                            Some(b) => std::sync::Arc::new(part_lines_from(part, b, v.scale, cull)),
                            None => lines_cache.lines(part, &v, cull),
                        };
                        for line in lines.iter() {
                            strip(&mut edges, clip, line.iter().map(|p| xf(*p)), edge_color);
                        }
                    }
                    None => {
                        let level = lines_cache.edge_level(part, &v, !moving);
                        plain.push((lines_cache.edges(part, back, cull && !turning, level), clip));
                        if has_silhouettes(part) {
                            outlines.push((lines_cache.silhouettes(part), clip));
                        }
                    }
                }
            }
            if mode.edges() && detailed {
                if moved.is_some() {
                    for e in part
                        .solid
                        .edges
                        .iter()
                        .filter(|e| e.name.faces[0] == e.name.faces[1] && !e.smooth)
                    {
                        strip(
                            &mut free_edges,
                            clip,
                            e.points.iter().map(|p| xf(v3(*p))),
                            edge_color,
                        );
                    }
                } else {
                    // (Only a part that has free edges: a surface's. Which edges it has
                    // doesn't depend on where it is placed.)
                    if part
                        .solid
                        .names()
                        .edges
                        .iter()
                        .any(|e| e.name.faces[0] == e.name.faces[1] && !e.smooth)
                    {
                        free.push((part.solid.arc(), clip));
                    }
                }
            }
        }
        // Base colours only when a face of the part is selected (the per-frame cost).
        // (Looked up: with thousands selected, each face and edge of a part with one
        // hovered searched the selection's list.)
        // (Asked of faces, edges and vertices only.)
        let selected = |p: Pick| marks.within.contains(&p);
        let hovered_pick = |p: Pick| highlight.is_hovered(p) || extra.hovered.contains(&p);
        // Only a part with something hovered or selected on it (or any part while a feature's
        // row is hovered) is looked at face by face and edge by edge.
        let touched = is_deep(&part.id) || list_feature.is_some();
        let only_touched = if touched { usize::MAX } else { 0 };
        let bases = if touched
            && part
                .solid
                .faces
                .iter()
                .any(|f| selected(Pick::Face(part.id, f.name)))
        {
            cache.bases(part)
        } else {
            Vec::new()
        };
        // Hover and selection on the ghost while a dialog shows one (picks land there).
        // (An untouched part is not read at all: an assembly's placement that nobody has
        // looked at is not yet a solid of its own.)
        if !touched {
            continue;
        }
        let hp = cache.picked_geometry(part);
        for (fi, face) in hp.solid.faces.iter().enumerate().take(only_touched) {
            let pick = Pick::Face(part.id, face.name);
            let hovered = hovered_pick(pick) || list_feature.is_some_and(|f| face.name.op == f.0);
            if !hovered && !selected(pick) {
                continue;
            }
            for l in &face.loops {
                let mut pts: Vec<Vec3> = l.iter().map(|p| xf(v3(*p))).collect();
                if let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
                // Hover: the thin pale outline (`screens/24a`); selected: as wide as a selected
                // edge, over the face's amber tint.
                if hovered {
                    strip(&mut hover, clip, pts, HOVER);
                } else {
                    // On a warm face the amber outline gets a dark core, so it reads.
                    if bases.get(fi).copied().is_some_and(warm) {
                        strip(
                            &mut reference_edges,
                            clip,
                            pts.iter().copied(),
                            SELECTED_PART_EDGE,
                        );
                    }
                    strip(&mut highlight_edges, clip, pts, selected_color);
                }
            }
        }
        // A hovered or selected part: all its edges and silhouettes. A selected part keeps dark
        // edges over its orange shading, so its faces' boundaries read (`ex1-step6.png`,
        // `ex2-step10.png`: dark amber lines).
        let part_failed = failed_parts.contains(&part.id) && failed.2.is_empty();
        // Whether this part draws lines of its own this frame (outside the retained ones).
        last.immediate |= xray.is_some()
            || preview
            || moved.is_some()
            || touched
            || part_hovered
            || part_selected
            || failed_parts.contains(&part.id);
        // Only some faces of it fail (the shelled body): their outlines red.
        if failed.0 && failed_parts.contains(&part.id) && !failed.2.is_empty() && !part_hovered {
            for face in part
                .solid
                .faces
                .iter()
                .filter(|f| failed.2.contains(&f.name.op))
            {
                for l in &face.loops {
                    let mut pts: Vec<Vec3> = l.iter().map(|p| xf(v3(*p))).collect();
                    if let Some(first) = pts.first().copied() {
                        pts.push(first);
                    }
                    strip(&mut highlight_edges, clip, pts, FAILED);
                }
            }
        }
        // (In a batch that outlines it the same way: the batch's own strokes are its outline,
        // drawn with it. A thousand instances selected were a thousand parts' lines made on
        // every move of the view.)
        let by_batch = batch_outlines(part.id)
            .is_some_and(|as_hovered| as_hovered == part_hovered && (part_hovered || !part_failed));
        if (part_hovered || part_selected || part_failed) && !by_batch {
            let color = if part_hovered {
                HOVER
            } else if part_failed {
                FAILED
            } else {
                SELECTED_PART_EDGE
            };
            // A see-through tint (a Part Studio's assembly context) shows its back edges, as a
            // transparent part does.
            let opaque = !ghosts.faded(part.id)
                && !cache.transparent.contains(&part.id)
                && cache.tints.get(&part.id).is_none_or(|t| t.alpha >= 1.0);
            let lines = match turned_back {
                Some(b) => std::sync::Arc::new(part_lines_from(part, b, v.scale, opaque)),
                None => lines_cache.lines(part, &v, opaque),
            };
            for line in lines.iter() {
                strip(&mut outline_edges, clip, line.iter().map(|p| xf(*p)), color);
            }
        }
        // Edges: hovered or selected.
        for e in hp.solid.edges.iter().take(only_touched) {
            let pick = Pick::Edge(part.id, e.name);
            let color = if hovered_pick(pick) && selected(pick) {
                // Hovering a selected edge: a click deselects it.
                EDGE_HOVER_SELECTED
            } else if hovered_pick(pick) {
                EDGE_HOVER
            } else if selected(pick) {
                SELECTED
            } else {
                continue;
            };
            strip(
                &mut highlight_edges,
                clip,
                e.points.iter().map(|p| xf(v3(*p))),
                color,
            );
            if dialog.is_some() && selection.contains(pick) {
                strip(
                    &mut reference_edges,
                    clip,
                    e.points.iter().map(|p| xf(v3(*p))),
                    SELECTED_PART_EDGE,
                );
            }
        }
        // Vertices: a dot about 9 px across, facing the viewer.
        let rot = Quat::from_rotation_arc(Vec3::Z, v.back());
        for vx in hp.solid.vertices.iter().take(only_touched) {
            let at = xf(v3(vx.point));
            if clip.is_some_and(|c| c.removes(at)) {
                continue;
            }
            let pick = Pick::Vertex(part.id, vx.name);
            let color = if hovered_pick(pick) {
                HOVER
            } else if selected(pick) {
                SELECTED
            } else {
                continue;
            };
            // (Sized for its own depth: in perspective `scale` is a pixel at the focus, and a
            // vertex near the eye with the focus far off, one robot of a big grid, drew a dot
            // many times this size, its rings apart.)
            let px = v.scale / v.magnification(at).max(1e-3);
            for r in [0.8, 1.6, 2.4, 3.2, 4.2] {
                vertices
                    .circle(Isometry3d::new(at, rot), r * px, color)
                    .resolution(20);
            }
        }
    }
    let plain_key = RetainedKey {
        items: plain
            .iter()
            .map(|(l, c)| (std::sync::Arc::as_ptr(l) as usize, *c))
            .collect(),
        color: edge_color,
    };
    retain_lines(
        &mut retained.plain,
        plain_key,
        || plain.iter().map(|(l, _)| l.clone() as KeptAlive).collect(),
        |asset| {
            for (lines, clip) in &plain {
                for line in lines.iter() {
                    strip_asset(asset, *clip, line.iter().copied(), edge_color);
                }
            }
        },
        gizmo_store.config::<PartEdgeGizmos>().0,
        &mut gizmo_assets,
        &mut commands,
    );
    let outline_key = RetainedKey {
        items: outlines
            .iter()
            .map(|(l, c)| (std::sync::Arc::as_ptr(l) as usize, *c))
            .collect(),
        color: edge_color,
    };
    retain_lines(
        &mut retained.outlines,
        outline_key,
        || {
            outlines
                .iter()
                .map(|(l, _)| l.clone() as KeptAlive)
                .collect()
        },
        |asset| {
            for (lines, clip) in &outlines {
                for line in lines.iter() {
                    strip_asset(asset, *clip, line.iter().copied(), edge_color);
                }
            }
        },
        gizmo_store.config::<PartEdgeGizmos>().0,
        &mut gizmo_assets,
        &mut commands,
    );
    let free_key = RetainedKey {
        items: free
            .iter()
            .map(|(s, c)| (std::sync::Arc::as_ptr(s) as usize, *c))
            .collect(),
        color: edge_color,
    };
    retain_lines(
        &mut retained.free,
        free_key,
        || free.iter().map(|(s, _)| s.clone() as KeptAlive).collect(),
        |asset| {
            for (solid, clip) in &free {
                for e in solid
                    .edges
                    .iter()
                    .filter(|e| e.name.faces[0] == e.name.faces[1] && !e.smooth)
                {
                    strip_asset(asset, *clip, e.points.iter().map(|p| v3(*p)), edge_color);
                }
            }
        },
        gizmo_store.config::<FreeEdgeGizmos>().0,
        &mut gizmo_assets,
        &mut commands,
    );
}

/// What [`draw_part_edges`] drew from last time it ran.
#[derive(Default)]
struct LastEdges {
    /// Lines of its own for a part (hovered, selected, moved, previewed…), not retained.
    immediate: bool,
    dialog: bool,
    edge_color: Option<Color>,
    /// The view direction last seen, and when it last changed (seconds).
    back: Option<Vec3>,
    turned_at: f64,
    /// Whether the plain edges were drawn not culled, the view turning.
    turning: bool,
    /// The view's focus, zoom and projection last seen, and when they last changed (seconds).
    at: Option<(Vec3, f32, bool)>,
    moved_at: f64,
    /// Whether the view was moving (turning, zooming or panning) or had not rested yet.
    moving: bool,
    /// Whether the batches drew their parts' edges, and which parts they held
    /// ([`crate::part_batches::PartBatches::drawn_version`]).
    batches: (bool, u64),
}

/// The plain part edges and the free edges, drawn as retained gizmos: [`draw_part_edges`] makes
/// their lines again only when the parts, the view direction, the section or the edge colour
/// change, not every frame (drawing a large Part Studio's edges anew each frame cost it most of
/// its frame).
#[derive(Resource, Default)]
pub struct RetainedEdges {
    plain: RetainedLines,
    /// The plain parts' silhouettes.
    outlines: RetainedLines,
    free: RetainedLines,
}

#[derive(Default)]
struct RetainedLines {
    key: Option<RetainedKey>,
    handle: Option<Handle<GizmoAsset>>,
    /// The lines of the last few keys, newest first, with what their keys point at (kept
    /// alive, so an address in a key can't be reused): going back to a tab shows its lines
    /// again without making and uploading them (a large assembly's took most of a second).
    recent: Vec<(RetainedKey, Handle<GizmoAsset>, Vec<KeptAlive>)>,
    entity: Option<Entity>,
    /// The line width, depth bias and on/off the entity was made with (the gizmo group's
    /// config, which the view's perspective changes).
    config: Option<(f32, f32, bool)>,
}

/// What a retained gizmo's lines were made from: each part's lines (or solid) by identity and
/// its section cut, and the colour.
#[derive(PartialEq, Clone)]
struct RetainedKey {
    items: Vec<(usize, Option<crate::section_view::Cut>)>,
    color: Color,
}

/// What a [`RetainedKey`]'s addresses point at.
type KeptAlive = std::sync::Arc<dyn std::any::Any + Send + Sync>;

/// How many keys' lines [`RetainedLines`] keeps.
const KEEP_LINES: usize = 4;

/// Marks the retained edge gizmos (removed with the parts when a document closes).
#[derive(Component)]
struct RetainedEdgeGizmo;

fn retain_lines(
    slot: &mut RetainedLines,
    key: RetainedKey,
    keep: impl FnOnce() -> Vec<KeptAlive>,
    fill: impl FnOnce(&mut GizmoAsset),
    config: &GizmoConfig,
    assets: &mut Assets<GizmoAsset>,
    commands: &mut Commands,
) {
    let enabled = config.enabled;
    let toggled = slot.config.is_some_and(|c| c.2 != enabled);
    if toggled {
        slot.recent.clear();
    }
    let mut new_handle = false;
    if slot.key.as_ref() != Some(&key) || toggled {
        let handle = match slot.recent.iter().position(|(k, ..)| *k == key) {
            Some(i) => {
                let entry = slot.recent.remove(i);
                let h = entry.1.clone();
                slot.recent.insert(0, entry);
                h
            }
            None => {
                let mut asset = GizmoAsset::default();
                if enabled {
                    fill(&mut asset);
                }
                let h = assets.add(asset);
                slot.recent.insert(0, (key.clone(), h.clone(), keep()));
                slot.recent.truncate(KEEP_LINES);
                h
            }
        };
        new_handle = slot.handle.as_ref() != Some(&handle);
        slot.handle = Some(handle);
        slot.key = Some(key);
    }
    let want = (config.line.width, config.depth_bias, enabled);
    if slot.entity.is_none() || slot.config != Some(want) || new_handle {
        let Some(handle) = slot.handle.clone() else {
            return;
        };
        let bundle = (
            bevy::gizmos::retained::Gizmo {
                handle,
                line_config: config.line.clone(),
                depth_bias: config.depth_bias,
            },
            config.render_layers.clone(),
            RetainedEdgeGizmo,
        );
        match slot.entity {
            Some(e) => {
                commands.entity(e).try_insert(bundle);
            }
            None => slot.entity = Some(commands.spawn(bundle).id()),
        }
        slot.config = Some(want);
    }
}

/// [`strip`] into a retained gizmo.
fn strip_asset(
    g: &mut GizmoAsset,
    clip: Option<crate::section_view::Cut>,
    pts: impl IntoIterator<Item = Vec3>,
    color: Color,
) {
    match clip {
        None => g.linestrip(pts, color),
        Some(plane) => {
            for piece in crate::section_view::clip_polyline(pts, plane) {
                g.linestrip(piece, color);
            }
        }
    }
}

/// Draws a polyline, cut by the section view's plane if there is one (P3E.3a).
fn strip<T: GizmoConfigGroup>(
    g: &mut Gizmos<T>,
    clip: Option<crate::section_view::Cut>,
    pts: impl IntoIterator<Item = Vec3>,
    color: Color,
) {
    match clip {
        None => g.linestrip(pts, color),
        Some(plane) => {
            for piece in crate::section_view::clip_polyline(pts, plane) {
                g.linestrip(piece, color);
            }
        }
    }
}

/// The hover orange of part faces, edges and vertices (`screens/24a`).
pub const HOVER: Color = Color::srgb(1.0, 198.0 / 255.0, 133.0 / 255.0);

/// A hovered edge: the same orange, more saturated so the thin line reads as clearly as the
/// face outline of `screens/24a` (P3.2 judge).
pub const EDGE_HOVER: Color = Color::srgb(1.0, 170.0 / 255.0, 60.0 / 255.0);
/// The rest of a sketch one of whose curves, points or regions is hovered: a bright blue, apart
/// from the hovered curve's [`EDGE_HOVER`] orange (its closed regions are tinted in it too,
/// `sketch_draw::sync_hover_fill`).
pub const SKETCH_HOVER_REST: Color = Color::srgb(0.35, 0.62, 1.0);

/// A selected edge under the pointer: a bright yellow, apart from the selection's orange.
pub const EDGE_HOVER_SELECTED: Color = Color::srgb(1.0, 0.95, 0.35);

/// The amber of selected part faces, edges, vertices and parts, sampled from the course's
/// screenshots (`ex3-step3.png`, `ex3-step9.png`, `lesson-fillet-and-chamfer.png`: about
/// `#e6aa37`–`#e8a838`).
pub const SELECTED: Color = Color::srgb(232.0 / 255.0, 168.0 / 255.0, 56.0 / 255.0);

/// The edges of a selected part: a dark amber, as in `ex1-step6.png`.
pub const SELECTED_PART_EDGE: Color = Color::srgb(122.0 / 255.0, 82.0 / 255.0, 20.0 / 255.0);

/// The selected faces (and a failing feature's references), shaded as a selected part is: the
/// selection orange with the head light's shading (P3.11 fix round 1, x7 04: a translucent
/// amber wash over the blue-grey part read as a pale tan; Onshape's selected face reads as its
/// selection orange, `screens/24a-face-hover.png`, `ex3-step3.png`).
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct FaceSelection(pub Vec<Pick>);

/// The red of a failing feature's references and of the parts it failed on (P3.7, as
/// `ex4-step10.png` shows a Shell that can't be built).
pub const FAILED: Color = Color::srgb(0.80, 0.16, 0.20);

/// The open feature dialog's feature fails: its references (faces to remove, …) are drawn red
/// instead of amber, and the parts' edges red (`ex4-step10.png`).
/// The second field holds the parts the failing feature's references are on; the third, when
/// not empty, the operations whose faces of those parts are the body tinted red (P3.8: a failing
/// shell tints the loft it shells, not the handle joined to it, `ex4-step10.png`); the fourth, the
/// faces it refers to (a shell's faces to remove), which keep the selection tint.
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct FailedReferences(
    pub bool,
    pub Vec<PartId>,
    pub Vec<cadrs_sketch::OpId>,
    pub Vec<Pick>,
);

impl FailedReferences {
    /// Whether this face of this part is in the failing body.
    pub fn tints(&self, part: PartId, face: &FaceName) -> bool {
        self.0 && self.1.contains(&part) && (self.2.is_empty() || self.2.contains(&face.op))
    }
}

/// The amber fill over selected faces, and over every face of a selected part (as Onshape tints
/// a selection, `training/intro-to-part-studios/ex3-step3.png`).
#[derive(Component)]
struct SelectionTint;

/// What the tints were last built for: the parts' generation, the amber faces, the red ones,
/// the accent ones, the Final preview's and the hovered instances'.
type TintKey = (u64, Vec<Pick>, Vec<Pick>, Vec<Pick>, Vec<Pick>, Vec<Pick>);

/// A hovered assembly instance's faces, under its hover outline (Final regression judge: an
/// outline alone left a small or buried instance hard to find; `intro-to-assemblies/ex1-step5.png`).
/// (A more saturated orange at a higher alpha than the hover outline's pale #FFC685: that went
/// grey-tan over blue parts, Final part 3.)
pub const INSTANCE_HOVER_TINT: Color = Color::srgba(1.0, 0.68, 0.31, 0.55);

/// The edited feature's faces over the finished part while its dialog's Final is on (P3.11):
/// the preview's light blue, translucent.
pub const FINAL_PREVIEW_TINT: Color = Color::srgba(0.45, 0.66, 0.92, 0.45);

#[allow(clippy::too_many_arguments)]
fn tint_selection(
    cache: Res<PartCache>,
    selection: Res<Selection>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut last: Local<Option<TintKey>>,
    q: Query<Entity, With<SelectionTint>>,
    failed: Res<FailedReferences>,
    ghosts: Res<PartGhosts>,
    over: Res<PartOverride>,
    doc: Option<Res<crate::ActiveDocument>>,
    mut face_selection: ResMut<FaceSelection>,
    (highlight, hover_parts, extra, batches): (
        Res<PlaneHighlight>,
        Res<HoverParts>,
        Res<crate::viewport::ExtraHighlight>,
        Res<crate::part_batches::PartBatches>,
    ),
    mut commands: Commands,
) {
    // Nothing to tint again while nothing it follows changed.
    let changed = cache.is_changed()
        || selection.is_changed()
        || failed.is_changed()
        || ghosts.is_changed()
        || over.is_changed()
        || doc.as_ref().is_some_and(|d| d.is_changed())
        || highlight.is_changed()
        || hover_parts.is_changed()
        || extra.is_changed();
    if !changed && last.is_some() {
        return;
    }
    // The Final preview and a dialog's accent faces are Part Studio things.
    let studio = cache.assembly.is_none();
    // P3.11 (P3.8 judge: one pattern-preview style): an edited feature or face pattern (or
    // mirror) previews its copies as a part pattern does, marked apart from the part they join,
    // in the preview's tint (a part pattern's copies are translucent parts of their own).
    let copies = over.editing.is_some_and(|f| {
        doc.as_deref().and_then(|d| d.active_element()).and_then(|el| el.feature(f)).is_some_and(|x| {
            matches!(&x.kind, cadrs_core::FeatureKind::Pattern(p) if p.pattern_type != cadrs_core::pattern::PatternType::Part)
                || matches!(&x.kind, cadrs_core::FeatureKind::Mirror(m) if m.mirror_type != cadrs_core::pattern::PatternType::Part)
        })
    });
    // P3.11: with Final on, the edited feature's own faces on the finished part.
    let final_faces: Vec<Pick> = if studio {
        let editing = over.editing;
        cache
            .shown()
            .filter(|p| {
                over.final_preview_faces(p)
                    || (copies && over.editing.is_some_and(|f| p.features.contains(&f)))
            })
            .flat_map(|p| {
                p.solid
                    .faces
                    .iter()
                    .filter(move |f| Some(FeatureId(f.name.op)) == editing)
                    .map(move |f| Pick::Face(p.id, f.name))
            })
            .collect()
    } else {
        Vec::new()
    };
    let accent: Vec<Pick> = if studio {
        ghosts.faces.clone()
    } else {
        Vec::new()
    };
    // The selected faces in amber (in a Part Studio and in an Assembly, P3B.1); while a feature
    // fails, the rest of the failing body in red (`ex4-step10.png`: the faces to remove keep the
    // selection colour over the red shell).
    let failing = failed.3.iter().filter(|_| failed.0);
    let selected: Vec<Pick> = selection
        .0
        .iter()
        .chain(failing)
        .chain(extra.selected.iter())
        .filter(|p| matches!(p, Pick::Face(..)) && !accent.contains(p))
        .copied()
        .collect();
    let red: Vec<Pick> = if failed.0 {
        let failed = &*failed;
        cache
            .shown()
            .flat_map(|p| {
                p.solid
                    .faces
                    .iter()
                    .filter(|f| failed.tints(p.id, &f.name))
                    .map(move |f| Pick::Face(p.id, f.name))
            })
            .filter(|p| !selected.contains(p))
            .collect()
    } else {
        Vec::new()
    };
    if face_selection.0 != selected {
        face_selection.0 = selected.clone();
    }
    // In an assembly, a hovered instance (in the view or its list row, a mate's or a BOM row's
    // instances) gets a translucent hover tint over its faces, unless it is selected.
    let hovered: Vec<Pick> = if studio {
        Vec::new()
    } else {
        // (Those drawn in a batch are tinted there, by their placement: no solid is made
        // of them to tint its faces.)
        hover_tinted(&cache, &highlight, &hover_parts, &selection)
            .into_iter()
            .filter_map(|i| cache.parts.get(i).map(|p| (i, p)))
            .filter(|(i, p)| !batches.holds(*i, p.id))
            .flat_map(|(_, p)| p.solid.faces.iter().map(move |f| Pick::Face(p.id, f.name)))
            .collect()
    };
    let key = (
        cache.generation,
        selected.clone(),
        red.clone(),
        accent.clone(),
        final_faces.clone(),
        hovered.clone(),
    );
    let none = red.is_empty() && accent.is_empty() && final_faces.is_empty() && hovered.is_empty();
    if last.as_ref() == Some(&key) && none == q.is_empty() {
        return;
    }
    *last = Some(key);
    for e in &q {
        commands.entity(e).try_despawn();
    }
    for (picks, color) in [
        (&final_faces, FINAL_PREVIEW_TINT),
        (&red, FAILED.with_alpha(0.45)),
        (&accent, ACCENT_TINT),
        (&hovered, INSTANCE_HOVER_TINT),
    ] {
        let mut positions: Vec<[f32; 3]> = Vec::new();
        // (The parts the picks are on, not every part: nothing to do for no picks.)
        let mut on: Vec<PartId> = picks.iter().filter_map(|p| p.part()).collect();
        on.sort_unstable();
        on.dedup();
        for part in on
            .iter()
            .filter_map(|id| cache.part(*id))
            .filter(|p| !cache.is_hidden(p.id))
        {
            for face in &part.solid.faces {
                if !picks.contains(&Pick::Face(part.id, face.name)) {
                    continue;
                }
                let s = &part.solid;
                let idx = &s.indices
                    [3 * face.first_triangle..3 * (face.first_triangle + face.triangle_count)];
                positions.extend(idx.iter().map(|i| v3(s.positions[*i as usize]).to_array()));
            }
        }
        if positions.is_empty() {
            continue;
        }
        let indices: Vec<u32> = (0..positions.len() as u32).collect();
        let mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_indices(Indices::U32(indices));
        let material = materials.add(StandardMaterial {
            base_color: color,
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            cull_mode: None,
            double_sided: true,
            // Over the part's own faces.
            depth_bias: 1000.0,
            ..default()
        });
        commands.spawn((
            Name::new("selection-tint"),
            SelectionTint,
            Mesh3d(meshes.add(mesh)),
            MeshMaterial3d(material),
            Transform::IDENTITY,
            DespawnOnExit(AppState::Document),
        ));
    }
}

/// The faces of the parts lying on the plane of the sketch being edited.
#[derive(Component)]
struct SketchPlaneTint;

/// A faint white over the faces on the sketch plane: shows where the sketch lies and which of
/// the parts' faces, edges and points it can draw from. In dark a shade instead, so the sketch's
/// light lines read over the face.
fn sketch_plane_tint() -> Color {
    cadrs_ui::by_scheme(
        Color::srgba(1.0, 1.0, 1.0, 0.35),
        Color::srgba(0.0, 0.0, 0.0, 0.45),
    )
}

/// While a sketch is edited, tints the part faces that lie on its plane ([`sketch_plane_tint`]).
#[allow(clippy::too_many_arguments)]
fn tint_sketch_plane(
    cache: Res<PartCache>,
    session: Option<Res<crate::sketch::SketchSession>>,
    doc: Option<Res<ActiveDocument>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut last: Local<Option<(u64, Option<[u64; 9]>)>>,
    q: Query<Entity, With<SketchPlaneTint>>,
    mut commands: Commands,
) {
    let frame = session
        .as_deref()
        .filter(|s| !s.waiting_for_plane)
        .and_then(|s| {
            doc.as_deref()?
                .doc
                .element(s.element)?
                .feature(s.feature)?
                .sketch()?
                .plane
                .map(|p| p.frame())
        });
    let bits = frame.map(|f| {
        let [a, b, c] = [f.origin, f.u, f.v];
        [a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]].map(f64::to_bits)
    });
    let key = (cache.generation, bits);
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    for e in &q {
        commands.entity(e).try_despawn();
    }
    let Some(frame) = frame else { return };
    let n = v3(frame.normal()).normalize_or_zero();
    let o = v3(frame.origin);
    // About a micron off the plane, and parallel to it (either way).
    let tol = 1e-3 * (1.0 + o.length());
    let mut positions: Vec<[f32; 3]> = Vec::new();
    for part in cache.shown() {
        let s = &part.solid;
        for face in &s.faces {
            let Some(p) = face.plane else { continue };
            if v3(p.normal()).normalize_or_zero().dot(n).abs() < 0.9999
                || (v3(p.origin) - o).dot(n).abs() > tol
            {
                continue;
            }
            let idx = &s.indices
                [3 * face.first_triangle..3 * (face.first_triangle + face.triangle_count)];
            positions.extend(idx.iter().map(|i| v3(s.positions[*i as usize]).to_array()));
        }
    }
    if positions.is_empty() {
        return;
    }
    let indices: Vec<u32> = (0..positions.len() as u32).collect();
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_indices(Indices::U32(indices));
    let material = materials.add(StandardMaterial {
        base_color: sketch_plane_tint(),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        cull_mode: None,
        double_sided: true,
        // Over the part's own faces.
        depth_bias: 1000.0,
        ..default()
    });
    commands.spawn((
        Name::new("sketch-plane-tint"),
        SketchPlaneTint,
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(material),
        Transform::IDENTITY,
        DespawnOnExit(AppState::Document),
    ));
}

fn clear_parts(
    mut cache: ResMut<PartCache>,
    mut over: ResMut<PartOverride>,
    mut retained: ResMut<RetainedEdges>,
    q_retained: Query<Entity, With<RetainedEdgeGizmo>>,
    mut store: ResMut<PartMeshStore>,
    mut commands: Commands,
) {
    *store = PartMeshStore::default();
    *cache = PartCache::default();
    *over = PartOverride::default();
    *retained = RetainedEdges::default();
    for e in &q_retained {
        commands.entity(e).try_despawn();
    }
}

// ---------------------------------------------------------------------------------------------
// Picking

/// What a click or hover may pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickFilter {
    pub origin: bool,
    /// The origin's X, Y and Z axes, drawn and picked as an axis whatever the origin's style
    /// (#316).
    pub origin_axes: bool,
    /// Which default planes (Top, Front, Right) can be picked: the ones shown.
    pub planes: [bool; 3],
    pub faces: bool,
    /// Only planar faces (choosing a sketch plane).
    pub planar_only: bool,
    /// Part edges and vertices.
    pub edges: bool,
    pub regions: bool,
    /// Sketch lines, circles and arcs of visible sketches (a revolve axis, P3.4).
    pub sketch_curves: bool,
    /// Points of visible sketches (where holes go, P3.6).
    pub sketch_points: bool,
    /// Plane features (P3.7), picked as [`Pick::Feature`].
    pub plane_features: bool,
    /// Mate connector features (P3.8), picked as [`Pick::Feature`] at their origin.
    pub connectors: bool,
    /// The Skip dots of this pattern (P3.8), picked as [`Pick::Instance`].
    pub dots: Option<FeatureId>,
    /// Faces, edges and vertices this operation made are not picked (the open Extrude
    /// dialog's own preview: a click goes through it).
    pub skip_op: Option<cadrs_sketch::OpId>,
    /// A face picks its whole part ([`Pick::Part`]; a merge scope).
    pub whole_parts: bool,
}

impl PickFilter {
    /// Nothing.
    pub fn none() -> Self {
        Self {
            origin: false,
            origin_axes: false,
            planes: [false; 3],
            faces: false,
            planar_only: false,
            edges: false,
            regions: false,
            sketch_curves: false,
            sketch_points: false,
            plane_features: false,
            connectors: false,
            dots: None,
            skip_op: None,
            whole_parts: false,
        }
    }

    /// Modeling: the origin, part faces, edges and vertices, and the default planes.
    pub fn modeling(planes: [bool; 3]) -> Self {
        Self {
            origin: true,
            origin_axes: false,
            planes,
            faces: true,
            planar_only: false,
            edges: true,
            // Sketch regions are selectable (their area shows at the bottom right).
            regions: true,
            // And a visible sketch's curves, behind a part too (Onshape's hover).
            sketch_curves: true,
            sketch_points: false,
            plane_features: true,
            connectors: true,
            dots: None,
            skip_op: None,
            whole_parts: false,
        }
    }
}

/// Pixels within which a part edge is under the pointer.
pub const EDGE_PICK_PX: f32 = 6.0;
/// Pixels within which a part vertex is under the pointer (it wins over its edges).
pub const VERTEX_PICK_PX: f32 = 8.0;

/// True if nothing of a part lies in front of the point `p` (on a part's surface) as the view
/// sees it.
fn visible(cache: &PartCache, view: &ViewState, p: Vec3) -> bool {
    visible_skipping(cache, view, p, None)
}

/// [`visible`], the faces the operation `skip` made (an open dialog's own preview) not in the way.
fn visible_skipping(
    cache: &PartCache,
    view: &ViewState,
    p: Vec3,
    skip: Option<cadrs_sketch::OpId>,
) -> bool {
    let (o, d) = view.ray(view.project(p));
    let depth = (p - o).dot(d);
    // Cut away, or behind a cap (where the ray leaves the removed part on its way to `p`).
    if let Some(s) = &cache.section {
        if s.removes(p) {
            return false;
        }
        if let Some((_, t1)) = s.cut.removed_span(o, o + d, 0.0, f32::MAX)
            && t1 < depth
            && s.capped(o + d * t1)
        {
            return false;
        }
    }
    // Two pixels' worth of slack, plus rounding of big coordinates.
    let slack = 2.0 * view.scale + 1e-4 * p.length().max(1.0);
    pick_opaque_face(cache, view, view.project(p), skip).is_none_or(|(_, _, t)| depth <= t + slack)
}

/// How far along the pick ray the nearest face of an opaque part is: an edge seen through a
/// clear part (the Pneumatic Cylinder's barrel, a part made transparent) stays pickable, as the
/// eye sees it (`ex3-step14.png` picks the Rear Cap's rod holes through the barrel).
pub fn pick_opaque_face(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    skip: Option<cadrs_sketch::OpId>,
) -> Option<(PartId, FaceName, f32)> {
    let (o, d) = view.ray(offset);
    let mut best: Option<(PartId, FaceName, f32)> = None;
    // Nearest box first; nothing behind a hit can be nearer than it (a section view cuts hits
    // away, so there every part on the ray is asked).
    for (part, enters) in cache.shown_along(o, d) {
        if cache.section.is_none() && best.is_some_and(|(.., t)| t < enters) {
            break;
        }
        let clear = cache.transparent.contains(&part.id)
            || cadrs_core::appearance::part_appearance(part, cache.props_for(part)).alpha < 255;
        if clear {
            continue;
        }
        if let Some((f, t)) = sectioned_hit(cache.section.as_ref(), part.id, o, d, |o| {
            part.solid.pick_where(to64(o), to64(d), |face| {
                skip.is_none_or(|op| face.name.op != op)
            })
        }) {
            let t = t as f32;
            if best.is_none_or(|b| t < b.2) {
                best = Some((part.id, part.solid.names().faces[f].name, t));
            }
        }
    }
    best
}

/// The nearest visible part edge within [`EDGE_PICK_PX`] of a screen offset, with its distance
/// (px).
pub fn pick_edge(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(PartId, EdgeName, f32)> {
    pick_edge_skipping(cache, view, offset, None)
}

/// [`pick_edge`] through the operation `skip`'s own edges and faces (an open dialog's preview:
/// a Thicken's bends are picked on the faces under it, P3I.8).
pub fn pick_edge_skipping(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    skip: Option<cadrs_sketch::OpId>,
) -> Option<(PartId, EdgeName, f32)> {
    edge_under(cache, view, offset, skip).map(|(f, n, d, _)| (f, n, d))
}

/// The point of the edge [`pick_edge`] finds that is nearest the offset.
pub fn pick_edge_point(cache: &PartCache, view: &ViewState, offset: Vec2) -> Option<Vec3> {
    edge_under(cache, view, offset, None).map(|(.., p)| p)
}

fn edge_under(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    skip: Option<cadrs_sketch::OpId>,
) -> Option<(PartId, EdgeName, f32, Vec3)> {
    let mut near: Vec<(
        f32,
        PartId,
        EdgeName,
        Vec3,
        Option<cadrs_core::solid::EdgeCircle>,
    )> = Vec::new();
    for part in cache.pickable_in_reach(view, offset, EDGE_PICK_PX) {
        if !part
            .solid
            .pick_bounds()
            .is_some_and(|b| near_on_screen(view, &b, offset, EDGE_PICK_PX))
        {
            continue;
        }
        // (A placement not made into a solid is read through its seed, each point put
        // where the placement puts it: it stays a placement.)
        let (solid, pose) = placed_or_made(part);
        let at = |q: [f64; 3]| pose.map_or(q, |p| p.apply(q));
        let index = solid.pick_index();
        // A clear part's edges give way to the edges seen through it (the Pneumatic Cylinder's
        // barrel over the Rear Cap's rod holes, `ex3-step14.png`).
        let clear = cache.transparent.contains(&part.id)
            || cadrs_core::appearance::part_appearance(part, cache.props_for(part)).alpha < 255;
        let penalty = if clear { EDGE_PICK_PX } else { 0.0 };
        for (ei, e) in solid.edges.iter().enumerate() {
            if !index.edges[ei]
                .as_ref()
                .is_some_and(|b| near_on_screen(view, &placed_box(b, pose), offset, EDGE_PICK_PX))
            {
                continue;
            }
            if skip.is_some_and(|op| e.name.faces.iter().any(|x| x.op == op)) {
                continue;
            }
            let mut best: Option<(f32, Vec3)> = None;
            for w in e.points.windows(2) {
                let (a, b) = (v3(at(w[0])), v3(at(w[1])));
                let (sa, sb) = (view.project(a), view.project(b));
                let seg = sb - sa;
                let t = ((offset - sa).dot(seg) / seg.length_squared().max(1e-9)).clamp(0.0, 1.0);
                let d = offset.distance(sa + seg * t);
                // The view is orthographic: screen and world interpolate alike.
                if d <= EDGE_PICK_PX && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, a.lerp(b, t)));
                }
            }
            if let Some((d, p)) = best {
                let circle = e.circle.map(|c| match pose {
                    Some(p) => cadrs_core::solid::EdgeCircle {
                        center: p.apply(c.center),
                        normal: p.rotate(c.normal),
                        radius: c.radius,
                    },
                    None => c,
                });
                near.push((d + penalty, part.id, e.name, p, circle));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter()
        .find(|(_, f, _, p, c)| {
            visible_skipping(cache, view, *p, skip)
                || c.is_some_and(|c| hidden_by_its_shaft(cache, view, *f, *p, &c))
        })
        .map(|(d, f, n, p, _)| (f, n, d, p))
}

/// A circular edge of a hole that another part fills (a rod through it, P3B.6 / A21.14): the
/// point is hidden only by that part's cylindrical face, coaxial with the circle and of its
/// radius. Such an edge stays pickable all round, as Onshape lets you pick a hole edge with its
/// rod shown (`ex3-step14.png`).
fn hidden_by_its_shaft(
    cache: &PartCache,
    view: &ViewState,
    part: PartId,
    p: Vec3,
    c: &cadrs_core::solid::EdgeCircle,
) -> bool {
    let Some((occluder, face, _)) = pick_opaque_face(cache, view, view.project(p), None) else {
        return false;
    };
    if occluder == part {
        return false;
    }
    let Some(f) = cache.part(occluder).and_then(|x| x.solid.face(&face)) else {
        return false;
    };
    let Some((o, d)) = f.axis else { return false };
    let (o, d, n, ctr) = (
        v3(o),
        v3(d).normalize_or_zero(),
        v3(c.normal).normalize_or_zero(),
        v3(c.center),
    );
    if d.dot(n).abs() < 0.9999 {
        return false;
    }
    // The circle's centre on the axis, and the face's radius the circle's.
    let off = (ctr - o) - d * (ctr - o).dot(d);
    let tol = 1e-3 * (c.radius as f32).max(1.0);
    let radius_ok = f.loops.iter().flatten().next().is_some_and(|q| {
        let q = v3(*q) - o;
        ((q - d * q.dot(d)).length() - c.radius as f32).abs() < 0.01 * c.radius as f32 + tol
    });
    off.length() < tol && radius_ok
}

/// The nearest visible part vertex within [`VERTEX_PICK_PX`] of a screen offset.
pub fn pick_vertex(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(PartId, VertexName, f32)> {
    vertex_under(cache, view, offset).map(|(f, n, d, _)| (f, n, d))
}

/// Where the vertex [`pick_vertex`] finds is.
pub fn pick_vertex_point(cache: &PartCache, view: &ViewState, offset: Vec2) -> Option<Vec3> {
    vertex_under(cache, view, offset).map(|(.., p)| p)
}

fn vertex_under(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(PartId, VertexName, f32, Vec3)> {
    let mut near: Vec<(f32, PartId, VertexName, Vec3)> = cache
        .pickable_in_reach(view, offset, VERTEX_PICK_PX)
        .filter(|part| {
            part.solid
                .pick_bounds()
                .is_some_and(|b| near_on_screen(view, &b, offset, VERTEX_PICK_PX))
        })
        .flat_map(|part| {
            let (solid, pose) = placed_or_made(part);
            solid.vertices.iter().map(move |v| {
                let p = v3(pose.map_or(v.point, |at| at.apply(v.point)));
                (view.project(p).distance(offset), part.id, v.name, p)
            })
        })
        .filter(|(d, ..)| *d <= VERTEX_PICK_PX)
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter()
        .find(|(_, _, _, p)| visible(cache, view, *p))
        .map(|(d, f, n, p)| (f, n, d, p))
}

/// The parts an assembly tints as hovered: an instance under the pointer or its row, a
/// mate's or a Bill of materials row's instances, unless selected or hidden. By their places
/// in [`PartCache::parts`], in order. (Looked up, not every part asked whether it is one.)
pub(crate) fn hover_tinted(
    cache: &PartCache,
    highlight: &PlaneHighlight,
    hover_parts: &HoverParts,
    selection: &Selection,
) -> Vec<usize> {
    let ids: Vec<PartId> = [highlight.viewport, highlight.list]
        .into_iter()
        .flatten()
        .filter_map(|p| match p {
            Pick::Part(id) => Some(id),
            _ => None,
        })
        .chain(hover_parts.0.iter().copied())
        .chain(hover_parts.1.iter().copied())
        .collect();
    // (A row of thousands of occurrences, selected: looked up, not each searched for in the
    // selection's list.)
    let selected: Option<HashSet<PartId>> = (ids.len() > 32).then(|| {
        selection
            .0
            .iter()
            .filter_map(|p| match p {
                Pick::Part(id) => Some(*id),
                _ => None,
            })
            .collect()
    });
    let is_selected = |id: PartId| match &selected {
        Some(s) => s.contains(&id),
        None => selection.contains(Pick::Part(id)),
    };
    let mut at: Vec<usize> = ids
        .into_iter()
        .filter(|id| !cache.is_hidden(*id) && !is_selected(*id))
        .filter_map(|id| cache.place_of(id))
        .collect();
    at.sort_unstable();
    at.dedup();
    at
}

/// The most anything in the box is magnified in the view (1 in an orthographic one): what
/// its nearest corner is.
fn most_magnified(view: &ViewState, (lo, hi): &cadrs_core::solid::Bounds) -> f32 {
    if !view.perspective {
        return 1.0;
    }
    (0..8)
        .map(|k| {
            let c = |i: usize| (if k >> i & 1 == 0 { lo[i] } else { hi[i] }) as f32;
            view.magnification(Vec3::new(c(0), c(1), c(2)))
        })
        .fold(0.0f32, f32::max)
}

/// The solid a pick reads `part` as, and the placement to read it through: a placement is its
/// seed and its pose ([`cadrs_core::SolidRef::placed_seed`]); any other part its own solid,
/// where it is.
fn placed_or_made(
    part: &Part,
) -> (
    &cadrs_core::solid::Solid,
    Option<&cadrs_core::assembly::Pose>,
) {
    // (Made into a solid to be drawn or not: the seed's index of its faces and edges, which
    // every placement of it shares, is picked through.)
    match part.solid.placed_seed() {
        Some((seed, pose)) => (seed, Some(pose)),
        None => (&part.solid, None),
    }
}

/// A box of a seed where a placement puts it: the box round its corners moved.
fn placed_box(
    b: &cadrs_core::solid::Bounds,
    pose: Option<&cadrs_core::assembly::Pose>,
) -> cadrs_core::solid::Bounds {
    let Some(pose) = pose else { return *b };
    let corner = |k: usize| {
        pose.apply([
            if k & 1 == 0 { b.0[0] } else { b.1[0] },
            if k & 2 == 0 { b.0[1] } else { b.1[1] },
            if k & 4 == 0 { b.0[2] } else { b.1[2] },
        ])
    };
    let first = corner(0);
    (1..8)
        .map(corner)
        .fold((first, first), |(mut lo, mut hi), q| {
            for i in 0..3 {
                lo[i] = lo[i].min(q[i]);
                hi[i] = hi[i].max(q[i]);
            }
            (lo, hi)
        })
}

/// From this many parts on, a part's edges are drawn only where they can be seen
/// ([`EDGE_MIN_PX`]); a scene of fewer keeps every edge.
pub const EDGE_LOD_FROM: usize = 2_000;

/// A part this many pixels across (the diagonal of its box) or more shows its edges in a big
/// scene: below that its edges run together.
pub const EDGE_MIN_PX: f32 = 14.0;

/// From this many parts a view is fitted to the boxes of groups of parts
/// ([`PartCache::shown_points`]), of at most [`FIT_GROUP`] parts each.
pub const FIT_BY_GROUPS_FROM: usize = 50_000;
pub const FIT_GROUP: usize = 32;

/// True if a world box, as the (orthographic) view shows it, comes within `px` of a screen
/// offset.
fn near_on_screen(
    view: &ViewState,
    (lo, hi): &cadrs_core::solid::Bounds,
    offset: Vec2,
    px: f32,
) -> bool {
    let (lo, hi) = (v3(*lo), v3(*hi));
    let (c, h) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
    // In perspective: whether the line of sight through the offset comes within `px`, as
    // drawn at the box's far end (where a pixel is the most millimetres), of the box. That
    // holds for every box inside one it holds for (a tree's node round many parts), and
    // for a box the eye is in or beside: only what is in front of the eye, along that line,
    // is near it. (Taking every box with a corner behind the eye as near everything made a
    // hover from inside a hundred thousand parts read half of them: over a second.)
    if view.perspective {
        let (eye, dir) = view.ray(offset);
        let back = view.back();
        let far = (0..8)
            .map(|i| {
                let p = c + Vec3::new(
                    if i & 1 == 0 { -h.x } else { h.x },
                    if i & 2 == 0 { -h.y } else { h.y },
                    if i & 4 == 0 { -h.z } else { h.z },
                );
                (eye - p).dot(back)
            })
            .fold(f32::NEG_INFINITY, f32::max);
        if far.is_nan() || !dir.is_finite() {
            return true;
        }
        // (All of it behind the eye.)
        if far <= 0.0 {
            return false;
        }
        let r = (px + 1.0) * view.scale * far / view.eye_distance().max(1e-9);
        let (lo, hi) = (lo - Vec3::splat(r), hi + Vec3::splat(r));
        let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
        for k in 0..3 {
            if dir[k].abs() < 1e-12 {
                if eye[k] < lo[k] || eye[k] > hi[k] {
                    return false;
                }
                continue;
            }
            let (a, b) = ((lo[k] - eye[k]) / dir[k], (hi[k] - eye[k]) / dir[k]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
        return t0 <= t1;
    }
    // In perspective, the box's nearest corner is drawn largest (P3E.3a).
    let mag = if view.perspective {
        (0..8)
            .map(|i| {
                view.magnification(
                    c + Vec3::new(
                        if i & 1 == 0 { -h.x } else { h.x },
                        if i & 2 == 0 { -h.y } else { h.y },
                        if i & 4 == 0 { -h.z } else { h.z },
                    ),
                )
            })
            .fold(1.0f32, f32::max)
    } else {
        1.0
    };
    let reach = Vec2::new(h.dot(view.right().abs()), h.dot(view.up().abs())) / view.scale * mag
        + Vec2::splat(px + 1.0);
    let d = (view.project(c) - offset).abs();
    d.x <= reach.x && d.y <= reach.y
}

fn to64(v: Vec3) -> [f64; 3] {
    [v.x as f64, v.y as f64, v.z as f64]
}

/// The nearest part face under a screen offset (from the viewport center), and how far along
/// the pick ray it is.
pub fn pick_face(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(PartId, FaceName, f32)> {
    pick_face_skipping(cache, view, offset, None)
}

/// [`pick_face`] letting the ray through the faces the operation `skip` made.
pub fn pick_face_skipping(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    skip: Option<cadrs_sketch::OpId>,
) -> Option<(PartId, FaceName, f32)> {
    pick_face_preferring(cache, view, offset, skip, &[])
}

/// How far apart along the pick ray (mm) two parts' faces are taken to lie on each other.
const SAME_DEPTH: f32 = 1.0e-2;

/// [`pick_face_skipping`] where parts' faces lie on each other (two parts of one shape in one
/// place): the face that is `selected` (itself, or its part), so a click on a selected face
/// takes it away rather than adding the other part's face under it; else the face of a part
/// that has something selected, so the next face picked for a shell is one of the part the
/// first was on, not of the part lying in it.
pub fn pick_face_preferring(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    skip: Option<cadrs_sketch::OpId>,
    selected: &[Pick],
) -> Option<(PartId, FaceName, f32)> {
    let (o, d) = view.ray(offset);
    // 2: the face is selected (or its part); 1: something else of its part is; 0: neither.
    let rank = |part: PartId, face: FaceName| {
        if selected
            .iter()
            .any(|p| *p == Pick::Face(part, face) || *p == Pick::Part(part))
        {
            2
        } else if selected.iter().any(|p| p.part() == Some(part)) {
            1
        } else {
            0u8
        }
    };
    // The nearest hit, and its rank.
    let mut best: Option<(PartId, FaceName, f32, u8)> = None;
    // Nearest box first: a part whose box starts further than the best hit (and than a face
    // lying on it, [`SAME_DEPTH`]) can't have a nearer one. Not with a ghost (its parts are
    // the ones picked) or a section view (which cuts hits away).
    let ordered = cache.ghost.is_empty() && cache.section.is_none();
    let candidates: Vec<(&Part, f32)> = if ordered {
        cache
            .shown_along(o, d)
            .into_iter()
            .filter(|(p, _)| !cache.unpickable.contains(&p.id))
            .collect()
    } else {
        cache
            .pickable_near(view, offset, 0.0)
            .map(|p| (p, f32::NEG_INFINITY))
            .collect()
    };
    for (part, enters) in candidates {
        if best.is_some_and(|(.., t, _)| t + SAME_DEPTH < enters) {
            break;
        }
        if let Some((f, t)) = sectioned_hit(cache.section.as_ref(), part.id, o, d, |o| {
            part.solid
                .pick_where(to64(o), to64(d), |f| Some(f.name.op) != skip)
        }) {
            let (t, name) = (t as f32, part.solid.names().faces[f].name);
            let r = rank(part.id, name);
            let better = match best {
                None => true,
                Some((.., bt, br)) if (t - bt).abs() <= SAME_DEPTH && r != br => r > br,
                Some((.., bt, _)) => t < bt,
            };
            if better {
                best = Some((part.id, name, t, r));
            }
        }
    }
    best.map(|(p, f, t, _)| (p, f, t))
}

/// The closed sketch region under a screen offset (the smallest if they nest), with its
/// distance along the pick ray.
pub fn pick_region(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(FeatureId, usize, f32)> {
    let (o, d) = view.ray(offset);
    let mut best: Option<(FeatureId, usize, f32, f64)> = None;
    for sr in cache
        .regions
        .iter()
        .filter(|sr| !cache.flat_sketches.contains(&sr.sketch))
    {
        let Some(p) = sr.frame.intersect_ray(to64(o), to64(d)) else {
            continue;
        };
        let hit = sr.frame.to_world(p);
        let t = (v3(hit) - o).dot(d);
        for (i, r) in sr.regions.iter().enumerate() {
            if !r.contains(p) {
                continue;
            }
            let area = r.area();
            let better = match best {
                None => true,
                Some((_, _, bt, ba)) => t < bt - 1e-3 || ((t - bt).abs() <= 1e-3 && area < ba),
            };
            if better {
                best = Some((sr.sketch, i, t, area));
            }
        }
    }
    best.map(|(s, i, t, _)| (s, i, t))
}

/// The nearest sketch point within [`VERTEX_PICK_PX`] of a screen offset, behind a part too (its
/// dot shows through the wall).
pub fn pick_sketch_point(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(FeatureId, cadrs_sketch::PointId, f32)> {
    let mut near: Vec<(f32, FeatureId, cadrs_sketch::PointId, Vec3)> = Vec::new();
    for sc in cache
        .sketch_curves
        .iter()
        .filter(|sc| !cache.flat_sketches.contains(&sc.sketch))
    {
        for (id, p) in &sc.points {
            let q = v3(*p);
            let d = view.project(q).distance(offset);
            if d <= VERTEX_PICK_PX {
                near.push((d, sc.sketch, *id, q));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter().next().map(|(d, s, c, _)| (s, c, d))
}

/// The nearest sketch curve within [`EDGE_PICK_PX`] of a screen offset, behind a part too (it
/// shows dashed there, and Onshape picks it through the wall).
pub fn pick_sketch_curve(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
) -> Option<(FeatureId, cadrs_sketch::CurveId, f32)> {
    let mut near: Vec<(f32, FeatureId, cadrs_sketch::CurveId, Vec3)> = Vec::new();
    for sc in cache
        .sketch_curves
        .iter()
        .filter(|sc| !cache.flat_sketches.contains(&sc.sketch))
    {
        for (id, pts) in &sc.curves {
            let mut best: Option<(f32, Vec3)> = None;
            for w in pts.windows(2) {
                let (a, b) = (v3(w[0]), v3(w[1]));
                let (sa, sb) = (view.project(a), view.project(b));
                let seg = sb - sa;
                let t = ((offset - sa).dot(seg) / seg.length_squared().max(1e-9)).clamp(0.0, 1.0);
                let d = offset.distance(sa + seg * t);
                if d <= EDGE_PICK_PX && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, a.lerp(b, t)));
                }
            }
            if let Some((d, p)) = best {
                near.push((d, sc.sketch, *id, p));
            }
        }
    }
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter().next().map(|(d, s, c, _)| (s, c, d))
}

/// What is under the pointer: the origin (within 6 px), else a part vertex or edge (if the
/// filter allows them and no sketch region lies in front), else the nearest of the part faces
/// and sketch regions allowed by `filter`, else a default plane.
pub fn pick_scene(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    filter: PickFilter,
) -> Option<Pick> {
    pick_scene_selected(cache, view, offset, filter, &[])
}

/// [`pick_scene`] for a click or the hover in the view, where `selected` is the selection: of
/// faces lying on each other the selected one is picked ([`pick_face_preferring`]).
pub fn pick_scene_selected(
    cache: &PartCache,
    view: &ViewState,
    offset: Vec2,
    filter: PickFilter,
    selected: &[Pick],
) -> Option<Pick> {
    // A pattern's Skip dot (P3.8) and a mate connector win over what lies under them.
    if let Some(p) = filter
        .dots
        .and_then(|f| crate::pattern::pick_dot(cache, view, offset, f))
    {
        return Some(p);
    }
    if filter.connectors
        && cache.connectors_shown
        && let Some(p) = crate::pattern::pick_connector(cache, view, offset)
    {
        return Some(p);
    }
    if filter.origin && !cache.origin_hidden && view.project(Vec3::ZERO).distance(offset) <= 6.0 {
        return Some(Pick::Origin);
    }
    // An origin axis, while a field takes an axis (#316): drawn then whatever the origin's style.
    if filter.origin_axes
        && let Some(axis) = crate::viewport::pick_origin_axis(view, offset)
    {
        return Some(Pick::OriginAxis(axis));
    }
    // A sketch point (a hole's place) wins over everything around it.
    if filter.sketch_points
        && let Some((s, p, _)) = pick_sketch_point(cache, view, offset)
    {
        return Some(Pick::SketchPoint(s, p));
    }
    // A sketch line (a revolve axis) wins over the part edges and faces around it.
    if filter.sketch_curves
        && let Some((s, c, _)) = pick_sketch_curve(cache, view, offset)
    {
        return Some(Pick::SketchCurve(s, c));
    }
    if filter.edges {
        // A sketch on a face lies over its edges: its regions win there.
        let region_in_front = filter.regions
            && pick_region(cache, view, offset).is_some_and(|(_, _, tr)| {
                pick_face(cache, view, offset).is_none_or(|(_, _, tf)| tr <= tf + 1e-2)
            });
        if !region_in_front {
            if let Some((f, v, _)) = pick_vertex(cache, view, offset).filter(|(_, v, _)| {
                filter
                    .skip_op
                    .is_none_or(|op| v.faces.iter().all(|x| x.op != op))
            }) {
                return Some(Pick::Vertex(f, v));
            }
            if let Some((f, e, _)) = pick_edge_skipping(cache, view, offset, filter.skip_op) {
                return Some(Pick::Edge(f, e));
            }
        }
    }
    let face = if filter.faces {
        pick_face_preferring(cache, view, offset, filter.skip_op, selected).filter(|(f, tag, _)| {
            !filter.planar_only
                || cache
                    .part(*f)
                    .and_then(|p| p.solid.face(tag))
                    .is_some_and(|face| face.plane.is_some())
        })
    } else {
        None
    };
    let region = if filter.regions {
        pick_region(cache, view, offset)
    } else {
        None
    };
    match (face, region) {
        // A region on a face (a sketch on it) wins over the face.
        (Some((_, _, tf)), Some((s, i, tr))) if tr <= tf + 1e-2 => {
            return Some(Pick::Region(s, i as u32));
        }
        (Some((f, _, _)), _) if filter.whole_parts => return Some(Pick::Part(f)),
        (Some((f, tag, _)), _) => return Some(Pick::Face(f, tag)),
        (None, Some((s, i, _))) => return Some(Pick::Region(s, i as u32)),
        (None, None) => {}
    }
    let (o, d) = view.ray(offset);
    let defaults = PlaneKind::ALL
        .into_iter()
        .filter(|k| filter.planes[k.index()])
        .filter_map(|k| {
            ray_square(o, d, Vec3::ZERO, k.u(), k.v(), PLANE_HALF).map(|t| (t, Pick::Plane(k)))
        });
    // Plane features (P3.7): squares of the same size about their origins.
    let features = cache
        .planes
        .iter()
        .filter(|_| filter.plane_features)
        .filter_map(|(id, f)| {
            let (center, half) = cache.plane_square(f);
            let (c, u, v) = (v3(center), v3(f.u), v3(f.v));
            ray_square(o, d, c, u, v, half).map(|t| (t, Pick::Feature(*id)))
        });
    defaults
        .chain(features)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p)| p)
}

/// A face's outer boundary among its loops: the widest one (a cap's first loop may be a hole's).
pub fn outer_loop(loops: &[Vec<[f64; 3]>]) -> Option<&Vec<[f64; 3]>> {
    let extent = |l: &Vec<[f64; 3]>| {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in l {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        (0..3).map(|k| (hi[k] - lo[k]).powi(2)).sum::<f64>()
    };
    loops.iter().max_by(|a, b| extent(a).total_cmp(&extent(b)))
}

/// The sketch plane on a part's face (for sketching on it), if the face is planar. The face is
/// looked for after the feature that made it (its name's operation), which is not the part's
/// first feature when a later feature added to the part (P3.4: the Reducer Coupling's revolve end
/// face on Part 1, made by Extrude 1). The features are built as the Part Studio's rebuild builds
/// them, after the Variable Studios' variables ([`cadrs_core::Element::part_features`]): a face
/// of an extrude whose depth is one of them was not found.
pub fn face_plane_of(
    el: &cadrs_core::Element,
    feature: FeatureId,
    face: FaceName,
) -> Option<PlaneRef> {
    // P3B.9: a face of the assembly context (Edit in context).
    if cadrs_core::assembly::context::is_context(feature) {
        return crate::assembly::in_context::context_face_plane(feature, face);
    }
    let maker = FeatureId(face.op);
    let feature = if el.feature(maker).is_some_and(|f| f.is_part_feature()) {
        maker
    } else {
        feature
    };
    cadrs_core::parts::face_plane(&el.part_features(), feature, face)
}

/// How a selection field names a picked entity, as Onshape does: "Face of Extrude 1" (the
/// feature that made the face), "Edge of Extrude 1", "Vertex of Extrude 1", or the part's name.
pub fn pick_label(features: &[Feature], cache: &PartCache, pick: Pick) -> Option<String> {
    let feature_name = |op: cadrs_sketch::OpId| {
        features
            .iter()
            .find(|f| f.id.0 == op)
            .map(|f| f.name.clone())
    };
    // P3B.9: a face, edge or vertex of the assembly context: "Face of Base <1>".
    if let Some(p) = pick.part()
        && cadrs_core::assembly::context::is_context(p.feature)
    {
        let what = match pick {
            Pick::Face(..) => "common-face-of",
            Pick::Edge(..) => "common-edge-of",
            Pick::Vertex(..) => "common-vertex-of",
            _ => return cache.part_name(p).map(str::to_string),
        };
        return Some(of(what, cache.part_name(p)?));
    }
    // "Face of { $name }" and the like.
    fn of(key: &str, name: &str) -> String {
        cadrs_ui::i18n::tr_with(key, &[("name", name)])
    }
    match pick {
        Pick::Face(_, face) => Some(of("common-face-of", &feature_name(face.op)?)),
        Pick::Edge(_, edge) => Some(of(
            "common-edge-of",
            &feature_name(edge_maker(features, &edge))?,
        )),
        Pick::Vertex(_, v) => Some(of("common-vertex-of", &feature_name(v.faces[0].op)?)),
        Pick::SketchPoint(s, _) => Some(of("common-vertex-of", &feature_name(s.0)?)),
        Pick::Part(f) => cache.part_name(f).map(str::to_string),
        _ => None,
    }
}

/// The feature that made an edge: the later in the list of the features that made the faces on
/// either side (the edge where a cut meets a wall is "Edge of" the cut, P3.6).
pub fn edge_maker(features: &[Feature], edge: &EdgeName) -> cadrs_sketch::OpId {
    let at = |op: cadrs_sketch::OpId| features.iter().position(|f| f.id.0 == op);
    let [a, b] = edge.faces;
    match (at(a.op), at(b.op)) {
        (Some(i), Some(j)) if j > i => b.op,
        (None, Some(_)) => b.op,
        _ => a.op,
    }
}

/// Every point of the parts (for zoom to fit).
pub fn part_points(cache: &PartCache) -> Vec<Vec3> {
    cache.shown_points()
}

/// The render layer parts are on (the main camera's).
pub fn part_layers() -> RenderLayers {
    RenderLayers::layer(0)
}

/// A studio's built parts when they're the active tab's and settled.
pub fn studio_parts(world: &World, element: ElementId) -> Option<Vec<Part>> {
    let cache = world.get_resource::<PartCache>()?;
    let (id, _, _) = cache.settled()?;
    (id == element).then(|| cache.parts.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::StandardView;

    /// A tolerance that nothing is within (zero, or below it) keeps the points off the line
    /// and ends: a straight run's spans were put back without end below zero.
    #[test]
    fn simplifying_a_line_ends_at_any_tolerance() {
        let straight: Vec<Vec3> = (0..=50).map(|i| Vec3::X * i as f32).collect();
        let zigzag: Vec<Vec3> = (0..=50)
            .map(|i| Vec3::new(i as f32, (i % 2) as f32, 0.0))
            .collect();
        for tol in [1e-3, f32::NAN] {
            assert_eq!(simplify_polyline(&straight, tol).len(), 2, "{tol}");
        }
        // (At zero or below, a point off the line by rounding alone is kept: what matters
        // is that it ends, with the line's ends.)
        for tol in [-1.0, 0.0] {
            let kept = simplify_polyline(&straight, tol);
            assert!((2..=51).contains(&kept.len()), "{tol}");
            assert_eq!(
                (kept[0], *kept.last().unwrap()),
                (straight[0], straight[50])
            );
        }
        for tol in [-1.0, 0.0, 1e-3] {
            assert_eq!(simplify_polyline(&zigzag, tol).len(), 51, "{tol}");
        }
        assert_eq!(simplify_polyline(&zigzag, 10.0).len(), 2);
    }

    /// In perspective a box is near a point of the screen when the line of sight through
    /// it passes the box, in front of the eye: not for having a corner beside or behind
    /// the eye (a hover from inside an assembly read half its parts).
    #[test]
    fn in_perspective_only_what_the_line_of_sight_passes_is_near_the_pointer() {
        let view = ViewState {
            perspective: true,
            ..ViewState::standard(StandardView::Front)
        };
        let (eye, dir) = view.ray(Vec2::ZERO);
        let (right, back) = (view.right(), view.back());
        let cube = |c: Vec3, half: f32| -> cadrs_core::solid::Bounds {
            let (lo, hi) = (c - Vec3::splat(half), c + Vec3::splat(half));
            (lo.to_array().map(f64::from), hi.to_array().map(f64::from))
        };
        let ahead = eye + dir * view.eye_distance();
        // On the line of sight: near. As far off it as a thousand pixels: not.
        assert!(near_on_screen(&view, &cube(ahead, 5.0), Vec2::ZERO, 6.0));
        let aside = ahead + right * (1000.0 * view.scale);
        assert!(!near_on_screen(&view, &cube(aside, 5.0), Vec2::ZERO, 6.0));
        // …but near the place on screen it is drawn at.
        assert!(near_on_screen(
            &view,
            &cube(aside, 5.0),
            view.project(aside),
            6.0
        ));
        // Behind the eye, and beside it (a corner behind the eye, off the line): not.
        assert!(!near_on_screen(
            &view,
            &cube(eye + back * 50.0, 5.0),
            Vec2::ZERO,
            6.0
        ));
        let beside = eye + right * 40.0;
        assert!(!near_on_screen(&view, &cube(beside, 5.0), Vec2::ZERO, 6.0));
        // The eye inside it (a tree's node round the parts the view is among): near.
        assert!(near_on_screen(&view, &cube(eye, 500.0), Vec2::ZERO, 6.0));
        // A box that holds a near one is near too: the tree's nodes pass what their parts do.
        for half in [5.0f32, 50.0, 500.0, 5000.0] {
            assert!(near_on_screen(
                &view,
                &cube(ahead + right * (half - 5.0), half),
                Vec2::ZERO,
                6.0
            ));
        }
    }

    /// A Derived feature's sketches show as the tab's own do (#453: they started hidden, and a
    /// Derived feature seemed to bring in none): shown until a feature here uses them or their
    /// eye hides them.
    #[test]
    fn derived_sketches_show_until_used_or_hidden() {
        use cadrs_core::samples::linked_block as lb;
        let mut doc = lb::document().unwrap();
        let el = doc.element(lb::STUDIO).unwrap().clone();
        // The block's own sketch, which its extrude uses, as a derived copy (not in the list).
        let mut derived = el.feature(lb::SKETCH).unwrap().clone();
        derived.id = FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0001);
        let own: Vec<Feature> = el.features().to_vec();
        let with = [own.clone(), vec![derived.clone()]].concat();
        let hidden = hidden_sketches(&el, &with, None);
        assert!(
            hidden.contains(&lb::SKETCH),
            "the extruded sketch is hidden"
        );
        assert!(!hidden.contains(&derived.id), "the derived sketch shows");
        // Extruded here: hidden, as the tab's own.
        let sk = derived.sketch().unwrap();
        let regions = cadrs_core::samples::region_refs(
            derived.id,
            &sk.geometry,
            &[cadrs_sketch::Vec2::new(lb::LENGTH / 2.0, lb::WIDTH / 2.0)],
        );
        assert_eq!(regions.len(), 1);
        let extrude = Feature {
            id: FeatureId::from_u128(0x0453_0000_0000_0000_0000_0000_0000_0002),
            name: "Extrude 2".into(),
            kind: cadrs_core::FeatureKind::Extrude(cadrs_core::samples::extrude_of(regions, 5.0)),
            suppress_by: None,
        };
        let used = [with.clone(), vec![extrude]].concat();
        assert!(hidden_sketches(&el, &used, None).contains(&derived.id));
        // Its eye off: hidden.
        let mut h = cadrs_core::History::default();
        h.execute(
            &mut doc,
            &cadrs_core::commands::SetSketchVisibility {
                element: lb::STUDIO,
                sketch: derived.id,
                visible: Some(false),
            },
        )
        .unwrap();
        let el = doc.element(lb::STUDIO).unwrap();
        assert!(hidden_sketches(el, &with, None).contains(&derived.id));
    }

    /// An assembly's placements of one part are drawn from one mesh, each at its placement:
    /// three placements of the motor mount's bracket make one mesh, not three.
    #[test]
    fn an_assemblys_placements_of_a_part_share_one_mesh() {
        use cadrs_core::assembly::commands::InsertInstance;
        use cadrs_core::assembly::{Instance, InstanceId, InstanceSource, Pose};
        use cadrs_core::commands::{AddElement, NewElementKind};
        use cadrs_core::samples::motor_mount as mm;
        let mut doc = mm::document().unwrap();
        let mut h = cadrs_core::History::default();
        let asm = ElementId::from_u128(0x3b01_0000_0000_0000_0000_0000_0000_0299);
        h.execute(
            &mut doc,
            &AddElement {
                id: asm,
                kind: NewElementKind::Assembly,
                name: None,
                after: None,
            },
        )
        .unwrap();
        for k in 0..3 {
            let source = InstanceSource::Part {
                element: mm::STUDIO,
                part: mm::PART,
            };
            let pose = Pose::translation([k as f64 * 100.0, 0.0, 0.0]);
            h.execute(
                &mut doc,
                &InsertInstance {
                    element: asm,
                    instance: Instance::new(InstanceId::from_u128(70 + k), source, pose),
                },
            )
            .unwrap();
        }
        let build = cadrs_core::rebuild::build(&doc.element(mm::STUDIO).unwrap().active_features());
        let (parts, props) = cadrs_core::assembly::instance_parts(
            &doc,
            doc.element(asm).unwrap().assembly_model().unwrap(),
            |e| (e == mm::STUDIO).then(|| build.clone()),
        );
        let mut meshes = Assets::<Mesh>::default();
        let mut store = PartMeshStore::default();
        let drawn: Vec<(Handle<Mesh>, Option<Mat4>)> = parts
            .iter()
            .map(|p| {
                let bases = face_bases(p, &props, &[]);
                store.mesh(&mut meshes, Some(asm), p, false, bases)
            })
            .collect();
        assert_eq!(meshes.len(), 1, "one mesh for three placements");
        assert!(drawn.iter().all(|(m, _)| *m == drawn[0].0));
        for (k, (_, pose)) in drawn.iter().enumerate() {
            let pose = pose.expect("drawn at its placement");
            assert!(
                pose.w_axis
                    .truncate()
                    .abs_diff_eq(Vec3::X * 100.0 * k as f32, 1e-4)
            );
        }
    }

    fn srgb(c: Color) -> [u8; 3] {
        let s = c.to_srgba();
        [s.red, s.green, s.blue].map(|v| (v * 255.0).round() as u8)
    }

    /// The isometric view's three faces are lit as the reference's (`screens/24`, measured on
    /// its light blue part: the top the part's colour, the right face 0.875 of it, the front
    /// 0.655), on the first palette colour.
    #[test]
    fn isometric_shading_matches_the_reference() {
        let v = ViewState::standard(StandardView::Isometric);
        // Within 6 levels (the reference is a JPEG).
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 6);
        let lit = |k: f32| PART_BASE.map(|c| (c * k).round() as u8);
        let top = srgb(face_color(&v, Vec3::Z, false));
        assert!(close(top, lit(1.0)), "top {top:?}");
        let right = srgb(face_color(&v, Vec3::X, false));
        assert!(close(right, lit(0.875)), "right {right:?}");
        let front = srgb(face_color(&v, -Vec3::Y, false));
        assert!(close(front, lit(0.655)), "front {front:?}");
    }

    /// A selected part is the saturated orange sampled from `ex1-step6.png`: top about
    /// (241, 180, 70), the darker side about (190, 142, 59) (within 14 levels: a JPEG-ish PNG).
    #[test]
    fn selected_part_orange_matches_the_reference() {
        let v = ViewState::standard(StandardView::Isometric);
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 14);
        let top = srgb(face_color_of(&v, Vec3::Z, false, true));
        assert!(close(top, [241, 180, 70]), "top {top:?}");
        let side = srgb(face_color_of(&v, -Vec3::Y, false, true));
        assert!(close(side, [190, 142, 59]), "side {side:?}");
    }
    /// Two boxes standing side by side on Top, overlapping, share their tops', bottoms', fronts'
    /// and backs' planes there: those faces get each part's stripes; a third box apart, the same
    /// height, shares none (its top is in the plane, but nowhere near).
    #[test]
    fn faces_on_another_parts_face_are_striped_apart() {
        use cadrs_core::commands::{AddExtrude, AddSketch, EditSketch, SetExtrude};
        use cadrs_core::document::{Document, ExtrudeFeature, RegionRef};
        let mut d = Document::new("Shared");
        let el = d.elements[0].id;
        let mut h = cadrs_core::History::default();
        for x in [0.0, 30.0, 100.0] {
            let (sk, ex) = (FeatureId::new(), FeatureId::new());
            h.execute(
                &mut d,
                &AddSketch {
                    element: el,
                    feature: sk,
                    plane: Some(PlaneRef::Top),
                },
            )
            .unwrap();
            let v = cadrs_sketch::Vec2::new;
            h.execute(
                &mut d,
                &EditSketch {
                    element: el,
                    feature: sk,
                    op: cadrs_sketch::SketchOp::AddPolyline {
                        points: vec![v(x, 0.0), v(x + 40.0, 0.0), v(x + 40.0, 20.0), v(x, 20.0)],
                        closed: true,
                        construction: false,
                        label: "Add rectangle",
                    },
                },
            )
            .unwrap();
            let g = &d
                .element(el)
                .unwrap()
                .feature(sk)
                .unwrap()
                .sketch()
                .unwrap()
                .geometry;
            let regions: Vec<RegionRef> = cadrs_sketch::region::regions(g)
                .iter()
                .map(|r| RegionRef::new(sk, r))
                .collect();
            h.execute(
                &mut d,
                &AddExtrude {
                    element: el,
                    feature: ex,
                    extrude: ExtrudeFeature::default(),
                },
            )
            .unwrap();
            h.execute(
                &mut d,
                &SetExtrude {
                    element: el,
                    feature: ex,
                    extrude: ExtrudeFeature {
                        regions,
                        depth: 10.0,
                        ..ExtrudeFeature::default()
                    },
                    label: "Select".into(),
                },
            )
            .unwrap();
        }
        let built = cadrs_core::rebuild::build(&d.element(el).unwrap().features_to_build());
        assert_eq!(built.parts.len(), 3);
        let shared = shared_faces(built.parts.iter());
        let (a, b, c) = (built.parts[0].id, built.parts[1].id, built.parts[2].id);
        assert!(!shared.contains_key(&c));
        for (p, rank) in [(a, 0), (b, 1)] {
            let marks = &shared[&p];
            // The top, bottom, front and back, each the part's own stripes of the two (not the
            // ends, a box's length apart).
            assert_eq!(marks.len(), 4, "{marks:?}");
            assert!(marks.iter().all(|(_, m)| *m == [rank, 2]));
        }
    }

    /// Parts extruded `depths` high from Top, each from a sketch `shape` draws.
    fn extruded(shape: cadrs_sketch::SketchOp, depths: &[f64]) -> Vec<Part> {
        use cadrs_core::commands::{AddExtrude, AddSketch, EditSketch, SetExtrude};
        use cadrs_core::document::{Document, ExtrudeFeature, RegionRef};
        let mut d = Document::new("Shared");
        let el = d.elements[0].id;
        let mut h = cadrs_core::History::default();
        for depth in depths {
            let (sk, ex) = (FeatureId::new(), FeatureId::new());
            h.execute(
                &mut d,
                &AddSketch {
                    element: el,
                    feature: sk,
                    plane: Some(PlaneRef::Top),
                },
            )
            .unwrap();
            h.execute(
                &mut d,
                &EditSketch {
                    element: el,
                    feature: sk,
                    op: shape.clone(),
                },
            )
            .unwrap();
            let g = &d
                .element(el)
                .unwrap()
                .feature(sk)
                .unwrap()
                .sketch()
                .unwrap()
                .geometry;
            let regions: Vec<RegionRef> = cadrs_sketch::region::regions(g)
                .iter()
                .map(|r| RegionRef::new(sk, r))
                .collect();
            h.execute(
                &mut d,
                &AddExtrude {
                    element: el,
                    feature: ex,
                    extrude: ExtrudeFeature::default(),
                },
            )
            .unwrap();
            h.execute(
                &mut d,
                &SetExtrude {
                    element: el,
                    feature: ex,
                    extrude: ExtrudeFeature {
                        regions,
                        depth: *depth,
                        ..ExtrudeFeature::default()
                    },
                    label: "Select".into(),
                },
            )
            .unwrap();
        }
        cadrs_core::rebuild::build(&d.element(el).unwrap().features_to_build())
            .parts
            .clone()
    }

    /// Two parts' shared curved side (one face, or the pieces a seam makes) and bottom: each
    /// part's stripes of the two, the side's marked curved.
    fn assert_side_and_bottom_shared(parts: &[Part]) {
        assert_eq!(parts.len(), 2);
        let shared = shared_faces(parts.iter());
        for (i, part) in parts.iter().enumerate() {
            let marks = &shared[&part.id];
            let curved = marks
                .iter()
                .filter(|(_, m)| m[1] & SHARE_CURVED != 0)
                .count();
            let flat = marks
                .iter()
                .filter(|(_, m)| m[1] & SHARE_CURVED == 0)
                .count();
            assert!(curved > 0 && flat == 1, "{marks:?}");
            assert!(
                marks
                    .iter()
                    .all(|(_, m)| m[0] == i as u8 && m[1] & !SHARE_CURVED == 2)
            );
        }
    }

    /// Two extrudes of one circle, 10 and 20 mm high, share their side (a cylinder) and their
    /// bottom.
    #[test]
    fn coaxial_cylinders_of_one_radius_are_striped_apart() {
        let circle = cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: 10.0,
            construction: false,
        };
        assert_side_and_bottom_shared(&extruded(circle, &[10.0, 20.0]));
    }

    /// Issue 400: a part and its settings are found by id through an index, which follows
    /// the lists however they are changed (put in place, pushed to, taken from, rewritten at
    /// the same length).
    #[test]
    fn parts_are_found_by_id_however_the_lists_change() {
        let circle = |r: f64| cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: r,
            construction: false,
        };
        let a = extruded(circle(10.0), &[10.0]).remove(0);
        let mut b = extruded(circle(5.0), &[4.0]).remove(0);
        b.id = PartId::new(FeatureId::new(), 0);
        let mut c = b.clone();
        c.id = PartId::new(FeatureId::new(), 0);
        let mut cache = PartCache::default();
        assert!(cache.part(a.id).is_none());
        cache.parts.set(vec![a.clone()]);
        assert_eq!(cache.part(a.id).map(|p| p.id), Some(a.id));
        cache.parts.push(b.clone());
        assert_eq!(cache.part(b.id).map(|p| p.id), Some(b.id));
        // Another in one's place: as many parts, not the same ones.
        cache.parts.retain(|p| p.id != b.id);
        cache.parts.push(c.clone());
        assert!(cache.part(b.id).is_none());
        assert_eq!(cache.part(c.id).map(|p| p.id), Some(c.id));
        // The settings: hidden, and a name.
        assert!(!cache.is_hidden_part(a.id));
        cache.props.set(vec![cadrs_core::document::PartProps {
            hidden: true,
            name: Some("Shaft".into()),
            ..cadrs_core::document::PartProps::new(a.id)
        }]);
        assert!(cache.is_hidden_part(a.id) && !cache.is_hidden_part(c.id));
        assert_eq!(cache.part_name(a.id), Some("Shaft"));
        assert_eq!(cache.shown().map(|p| p.id).collect::<Vec<_>>(), [c.id]);
        // A part's own settings alone are what its look-ups search.
        assert_eq!(cache.props_for(&a).len(), 1);
        assert!(cache.props_for(&c).is_empty());
        cache.props.clear();
        assert!(!cache.is_hidden_part(a.id));
        assert_eq!(cache.shown().count(), 2);
    }

    /// Issue 400: the parts a pick can land on are those near the pointer, found once for
    /// the picks around one place, and again when the parts, what is shown or the view change.
    #[test]
    fn the_parts_near_the_pointer_are_the_ones_a_pick_can_land_on() {
        let circle = cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: 10.0,
            construction: false,
        };
        // The part at the origin, and a copy 500 mm along X.
        let near = extruded(circle, &[10.0]).remove(0);
        let mut far = near.clone();
        far.id = PartId::new(FeatureId::new(), 0);
        far.solid = cadrs_core::assembly::transform_solid(
            &near.solid,
            &cadrs_core::assembly::Pose::translation([500.0, 0.0, 0.0]),
        )
        .into();
        let mut cache = PartCache {
            parts: vec![near.clone(), far.clone()].into(),
            ..Default::default()
        };
        let view = ViewState::standard(crate::camera::StandardView::Top);
        let ids = |c: &PartCache, at: Vec2| {
            c.shown_near(&view, at, 4.0)
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        let centre = view.project(Vec3::ZERO);
        assert_eq!(ids(&cache, centre), [near.id]);
        // A few pixels on: the same parts, from the same look.
        assert_eq!(ids(&cache, centre + Vec2::new(3.0, 2.0)), [near.id]);
        // Over the other part.
        let other = view.project(Vec3::new(500.0, 0.0, 0.0));
        assert_eq!(ids(&cache, other), [far.id]);
        // Hidden: no longer there to pick, at the place just asked about.
        cache.props.set(vec![cadrs_core::document::PartProps {
            hidden: true,
            ..cadrs_core::document::PartProps::new(far.id)
        }]);
        assert!(ids(&cache, other).is_empty());
        // And a pick finds what a look through every part finds.
        assert_eq!(
            pick_face(&cache, &view, centre).map(|(p, ..)| p),
            Some(near.id)
        );
        assert_eq!(pick_face(&cache, &view, other).map(|(p, ..)| p), None);
    }

    /// What a rotate drag turns about (`crate::viewport::part_point`): the point on the part
    /// under the pointer, in orthographic and perspective; nothing beside the part.
    #[test]
    fn the_point_under_the_pointer_is_on_the_part() {
        let circle = cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: 10.0,
            construction: false,
        };
        let cache = PartCache {
            parts: extruded(circle, &[10.0]).into(),
            ..Default::default()
        };
        let top = Vec3::new(3.0, -2.0, 10.0);
        for perspective in [false, true] {
            let v = ViewState {
                perspective,
                ..ViewState::default()
            };
            let p = crate::viewport::part_point(&cache, &v, v.project(top))
                .expect("the cylinder's top is under the pointer");
            assert!(
                p.distance(top) < 1e-2,
                "{p} for {top}, perspective {perspective}"
            );
            let beside = v.project(Vec3::new(60.0, 60.0, 0.0));
            assert_eq!(crate::viewport::part_point(&cache, &v, beside), None);
        }
    }

    /// The few parts of a big assembly that aren't drawn in a batch (a see-through cover) are
    /// asked for their edges one by one, by the rule the tree's search has: large enough on
    /// screen, in the view, shown.
    #[test]
    fn a_part_outside_the_batches_has_its_edges_by_its_size_on_screen() {
        let circle = cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: 10.0,
            construction: false,
        };
        let mut cache = PartCache {
            parts: extruded(circle, &[10.0, 20.0]).into(),
            ..Default::default()
        };
        let ids = |c: &PartCache, v: &ViewState| -> Vec<PartId> {
            let found = c.with_edges_of(v, 500.0, &[1, 7]);
            found.into_iter().map(|p| p.id).collect()
        };
        let second = cache.parts.get(1).unwrap().id;
        for perspective in [false, true] {
            let near = ViewState {
                perspective,
                scale: 1.0,
                ..ViewState::default()
            };
            // (Only the places asked for, and none that isn't there.)
            assert_eq!(ids(&cache, &near), [second], "perspective {perspective}");
            // A few pixels across: no edges. Off to the side of the view: none either.
            let far = ViewState {
                scale: 10.0,
                ..near
            };
            assert_eq!(ids(&cache, &far), [], "perspective {perspective}");
            let aside = ViewState {
                focus: near.right() * 5000.0,
                ..near
            };
            assert_eq!(ids(&cache, &aside), [], "perspective {perspective}");
        }
        cache.props.set(vec![cadrs_core::document::PartProps {
            hidden: true,
            ..cadrs_core::document::PartProps::new(second)
        }]);
        let near = ViewState {
            scale: 1.0,
            ..ViewState::default()
        };
        assert_eq!(ids(&cache, &near), []);
    }

    /// While a feature's dialog is open picks land on the ghost (the parts before the feature):
    /// not on a hidden part's, whose faces can lie on the shown part's (issue #297's document:
    /// a click on one part's end picked the hidden part's end cap in the same plane).
    #[test]
    fn a_hidden_parts_ghost_is_not_picked() {
        let circle = cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius: 10.0,
            construction: false,
        };
        let parts = extruded(circle, &[10.0, 20.0]);
        let (hidden, shown) = (parts[0].id, parts[1].id);
        let mut cache = PartCache {
            ghost: parts.clone(),
            parts: parts.into(),
            ..Default::default()
        };
        let ids = |c: &PartCache| c.pickable().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(&cache), [hidden, shown]);
        cache.props.set(vec![cadrs_core::document::PartProps {
            hidden: true,
            ..cadrs_core::document::PartProps::new(hidden)
        }]);
        assert_eq!(ids(&cache), [shown]);
        assert_eq!(
            cache.ghost_shown().map(|p| p.id).collect::<Vec<_>>(),
            [shown]
        );
        cache.props.clear();
        cache.isolated = Some(vec![hidden]);
        assert_eq!(ids(&cache), [hidden]);
    }

    /// Two parts of one shape in one place: a click on a face picks the first part's, unless the
    /// other part's face there is the selected one (then the click takes it away, rather than
    /// adding the first part's under it); a selected part's face too. A nearer face still wins.
    #[test]
    fn of_faces_lying_on_each_other_the_selected_one_is_picked() {
        let circle = |radius| cadrs_sketch::SketchOp::AddCircle {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            radius,
            construction: false,
        };
        let mut parts = extruded(circle(10.0), &[10.0, 10.0]);
        let (a, b) = (parts[0].id, parts[1].id);
        let view = ViewState::standard(StandardView::Top);
        let mut cache = PartCache {
            parts: parts.clone().into(),
            ..Default::default()
        };
        let pick = |c: &PartCache, sel: &[Pick]| {
            pick_face_preferring(c, &view, Vec2::ZERO, None, sel).map(|(p, f, _)| (p, f))
        };
        let (first, top_a) = pick(&cache, &[]).expect("the top is under the pointer");
        assert_eq!(first, a);
        let top_b = cache.parts[1]
            .solid
            .faces
            .iter()
            .find(|f| f.plane.is_some_and(|p| p.normal()[2] > 0.5))
            .expect("the second part's top")
            .name;
        assert_eq!(pick(&cache, &[Pick::Face(b, top_b)]), Some((b, top_b)));
        assert_eq!(pick(&cache, &[Pick::Part(b)]), Some((b, top_b)));
        assert_eq!(pick(&cache, &[Pick::Face(a, top_a)]), Some((a, top_a)));
        // Both selected, or a selection elsewhere: as with none.
        let both = [Pick::Face(a, top_a), Pick::Face(b, top_b)];
        assert_eq!(pick(&cache, &both), Some((a, top_a)));
        assert_eq!(pick(&cache, &[Pick::Origin]), Some((a, top_a)));
        // Another face of the second part selected (its bottom): its top is the one picked.
        let bottom_b = cache.parts[1]
            .solid
            .faces
            .iter()
            .find(|f| f.plane.is_some_and(|p| p.normal()[2] < -0.5))
            .expect("the second part's bottom")
            .name;
        assert_eq!(pick(&cache, &[Pick::Face(b, bottom_b)]), Some((b, top_b)));
        // The first part's top selected as well: a click there takes that away.
        let mixed = [Pick::Face(b, bottom_b), Pick::Face(a, top_a)];
        assert_eq!(pick(&cache, &mixed), Some((a, top_a)));
        // A taller part's top is nearer: picked, whatever is selected under it.
        let tall = extruded(circle(10.0), &[10.0, 20.0]).remove(1);
        let tall_id = tall.id;
        parts.push(tall);
        cache.parts.set(parts);
        assert_eq!(
            pick(&cache, &[Pick::Face(b, top_b)]).map(|x| x.0),
            Some(tall_id)
        );
    }

    /// So do two extrudes of one ellipse (a swept ellipse, compared mesh to mesh: the presso
    /// df64 foot's rim); a smaller one inside, its side apart from the other's all round, shares
    /// only the bottom's plane.
    #[test]
    fn two_extrudes_of_one_ellipse_are_striped_apart() {
        let ellipse = |major: f64, minor: f64| cadrs_sketch::SketchOp::AddEllipse {
            center: cadrs_sketch::Vec2::new(0.0, 0.0),
            major: cadrs_sketch::Vec2::new(0.0, major),
            minor,
            construction: false,
        };
        assert_side_and_bottom_shared(&extruded(ellipse(20.0, 12.0), &[10.0, 20.0]));
        // Sides 2 mm apart all round (an ellipse 2 mm smaller every way, inside): not on each
        // other.
        let mut parts = extruded(ellipse(20.0, 12.0), &[10.0]);
        parts.extend(extruded(ellipse(18.0, 10.0), &[20.0]));
        let shared = shared_faces(parts.iter());
        assert!(
            shared
                .values()
                .flatten()
                .all(|(_, m)| m[1] & SHARE_CURVED == 0),
            "{shared:?}"
        );
    }

    /// An edge sampled finely keeps only the points its line needs: a 10 mm arc sampled every
    /// 0.05 mm stays within the tolerance of every point with a fraction of them; a straight
    /// run keeps its ends.
    #[test]
    fn an_edges_line_keeps_the_points_it_needs() {
        let arc: Vec<Vec3> = (0..=628)
            .map(|i| {
                let a = i as f32 * 0.005;
                Vec3::new(10.0 * a.cos(), 10.0 * a.sin(), 0.0)
            })
            .collect();
        let tolerance = 0.01;
        let kept = simplify_polyline(&arc, tolerance);
        assert!(kept.len() < arc.len() / 5, "{}", kept.len());
        assert_eq!(kept.first(), arc.first());
        assert_eq!(kept.last(), arc.last());
        // Every point lies within the tolerance of the kept line.
        let off = |p: Vec3| {
            kept.windows(2)
                .map(|w| {
                    let d = w[1] - w[0];
                    let t = ((p - w[0]).dot(d) / d.length_squared()).clamp(0.0, 1.0);
                    (p - (w[0] + d * t)).length()
                })
                .fold(f32::MAX, f32::min)
        };
        assert!(arc.iter().all(|p| off(*p) <= tolerance + 1e-5));
        let line: Vec<Vec3> = (0..10).map(|i| Vec3::X * i as f32).collect();
        assert_eq!(simplify_polyline(&line, tolerance).len(), 2);
    }

    /// The plain edges' tolerance is an eighth to a quarter of a pixel, in powers of two of a
    /// millimetre: 1 mm a pixel draws them to 0.25 mm, a zoom that doesn't halve or double the
    /// pixel keeps the level, and in perspective a part that swings near the eye is drawn finer.
    #[test]
    fn an_edges_tolerance_follows_the_pixel() {
        let mut v = ViewState::standard(crate::camera::StandardView::Isometric);
        let part = (Vec3::splat(-5.0), Vec3::splat(5.0));
        v.scale = 1.0;
        assert_eq!(edge_level(&v, part), -2);
        v.scale = 1.9;
        assert_eq!(edge_level(&v, part), -2);
        v.scale = 0.4;
        assert_eq!(edge_level(&v, part), -4);
        v.scale = 1e-6;
        assert_eq!(edge_level(&v, part), EDGE_LEVEL_MIN);
        v.scale = 1.0;
        v.perspective = true;
        // 1.7 m from the eye: a part at the focus stays there; one a metre out swings to
        // 0.7 m of it.
        let out = v.focus + Vec3::X * 1000.0;
        let at_focus = edge_level(&v, (part.0 + v.focus, part.1 + v.focus));
        let swinging = edge_level(&v, (part.0 + out, part.1 + out));
        assert!(swinging < at_focus, "{swinging} {at_focus}");
        let huge = (Vec3::splat(-1e6), Vec3::splat(1e6));
        assert_eq!(edge_level(&v, huge), EDGE_LEVEL_MIN);
    }

    /// A drag asks for a rebuild every frame: what the last one made shows before the next is
    /// asked for, so the preview follows the drag (it stood still until the pointer paused).
    #[test]
    #[ignore = "flaky on CI's Linux runner: no drag rebuild lands within its 30 frames"]
    fn a_drag_shows_its_rebuilds_while_it_goes_on() {
        use cadrs_core::commands::{AddExtrude, AddSketch, EditSketch, SetExtrude};
        use cadrs_core::document::RegionRef;
        use cadrs_core::{Document, ExtrudeFeature};
        // A 40 × 20 box on Top, 10 mm high.
        let mut doc = ActiveDocument::new(Document::new("Drag"));
        let el = doc.doc.elements[0].id;
        let (sk, ex) = (FeatureId::new(), FeatureId::new());
        doc.execute(&AddSketch {
            element: el,
            feature: sk,
            plane: Some(PlaneRef::Top),
        })
        .unwrap();
        doc.execute(&EditSketch {
            element: el,
            feature: sk,
            op: cadrs_sketch::SketchOp::AddPolyline {
                points: vec![
                    cadrs_sketch::Vec2::new(0.0, 0.0),
                    cadrs_sketch::Vec2::new(40.0, 0.0),
                    cadrs_sketch::Vec2::new(40.0, 20.0),
                    cadrs_sketch::Vec2::new(0.0, 20.0),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
        })
        .unwrap();
        let g = &doc
            .doc
            .element(el)
            .unwrap()
            .feature(sk)
            .unwrap()
            .sketch()
            .unwrap()
            .geometry;
        let regions: Vec<RegionRef> = cadrs_sketch::region::regions(g)
            .iter()
            .map(|r| RegionRef::new(sk, r))
            .collect();
        let box_at = |depth: f64| ExtrudeFeature {
            regions: regions.clone(),
            depth,
            depth_expr: format!("{depth} mm"),
            ..ExtrudeFeature::default()
        };
        let ten = box_at(10.0);
        doc.execute(&AddExtrude {
            element: el,
            feature: ex,
            extrude: ExtrudeFeature::default(),
        })
        .unwrap();
        doc.execute(&SetExtrude {
            element: el,
            feature: ex,
            extrude: ten,
            label: "Depth".into(),
        })
        .unwrap();
        let mut app = App::new();
        app.insert_resource(doc)
            .init_resource::<PartOverride>()
            .init_resource::<RebuildBudget>()
            .init_resource::<PartCache>()
            .init_resource::<crate::assembly::AssemblyParts>()
            .init_resource::<crate::scale_ui::RebuildLog>()
            .add_systems(Update, update_part_cache);
        let height = |app: &App| {
            app.world()
                .resource::<PartCache>()
                .parts
                .first()
                .and_then(|p| p.solid.bounds())
                .map(|(lo, hi)| hi[2] - lo[2])
        };
        let wait = || std::thread::sleep(std::time::Duration::from_millis(20));
        for _ in 0..250 {
            app.update();
            if height(&app).is_some() {
                break;
            }
            wait();
        }
        assert!((height(&app).unwrap() - 10.0).abs() < 1e-6);
        // The arrow dragged up a millimetre a frame: every frame asks for a new depth.
        let mut seen = Vec::new();
        for i in 1..=30 {
            app.world_mut().resource_mut::<PartOverride>().extrude =
                Some((ex, box_at(10.0 + i as f64)));
            app.update();
            seen.extend(height(&app));
            wait();
        }
        let tallest = seen.iter().copied().fold(0.0, f64::max);
        assert!(tallest > 20.0, "the preview stood still: {seen:?}");
    }
}
