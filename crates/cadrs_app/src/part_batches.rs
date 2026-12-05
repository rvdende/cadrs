//! Many placements of a part drawn from one mesh and one list of placements (issue 400).
//!
//! An entity a part costs a big assembly memory for each instance and work on every frame
//! (its visibility, its extraction, its place in a batch): a few kilobytes and a few
//! microseconds each, which at a million is gigabytes and a frame of seconds. In a big scene
//! ([`BATCH_FROM`] parts and up) the parts that are placements of a seed part
//! ([`cadrs_core::SolidRef::placement`]: an assembly's instances, a pattern's copies) are
//! drawn here instead, with no entity of their own:
//!
//! - **Batches.** The placements of one seed with one look share a [`MeshData`]; they are cut
//!   into regions ([`CHUNK`] placements near each other), each a list of [`BatchInstance`]s
//!   the GPU draws in one call ([`render`]).
//! - **Levels.** A seed has its mesh at each [`DisplayLevel`]: its box, three coarser meshes
//!   of its exact geometry the kernel makes when the scene asks
//!   ([`cadrs_core::rebuild::request_display_levels`]) and the full one its solid is. A
//!   region is drawn at the level its parts' size on screen asks for ([`BatchScene::draws`]),
//!   coarser while the view is slow ([`cadrs_core::display::Governor`]); a region outside the
//!   view isn't drawn.
//! - **What stays an entity.** A part with a picked face, a see-through one, a surface, a
//!   preview: [`crate::parts`] draws those as before. A selected part stays in its batch (its
//!   placement says it is selected), and so does one being dragged (its placement moves).
//!
//! Only the drawing changes: a part's solid, its edges, picks and everything else read the
//! parts as before.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use bevy::prelude::*;
use bytemuck::{Pod, Zeroable};
use cadrs_core::PartId;
use cadrs_core::display::{DisplayLevel, DisplayQuality, DisplaySetting, Governor};
use cadrs_core::solid::Solid;

use crate::parts::{FaceBase, PartCache};

pub mod render;

/// From this many parts a scene's placements are drawn in batches.
pub const BATCH_FROM: usize = crate::parts::EDGE_LOD_FROM;

/// The most placements in a region.
const CHUNK: usize = 1024;

/// How wide a part's edges are drawn (px): as the part edges of a small scene.
pub const EDGE_WIDTH_PX: f32 = 1.6;

/// The most pieces of edge a view draws of the batches (two triangles each). (Measured on
/// an RX 6700 XT, a view of a hundred thousand parts turned from among them: 6 ms a frame
/// with none or half a million, 9 ms with three million.)
pub const EDGE_BUDGET: usize = 4_000_000;

/// A part's edges come in as it grows on screen, from none at a size to all of them at
/// this many times it: each part by its own size, so no line runs through the scene between
/// the parts with edges and those without.
pub const EDGE_FADE: f32 = 1.25;

/// A part this large on screen (px) has its edges whatever the budget says: what is near
/// and large is never left without them (a view from among the parts, where every region
/// around the eye counts as the largest there can be). Few parts are that large at once.
pub const EDGE_KEEP_PX: f32 = 56.0;

/// What a view's edges never go over, those of the largest parts counted in: past it the
/// regions furthest from the eye are drawn without (parts mostly behind others in a view
/// straight on; regions that are large and mostly far in a view from among the parts).
pub const EDGE_HARD_BUDGET: usize = 2 * EDGE_BUDGET;

/// Who outlines a part of a batch that is selected or under the pointer: one rule
/// ([`Marks::outline`]) for the batches, which say it in each placement, and for
/// [`crate::parts`], which makes lines for the parts that are its.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outline {
    /// Nobody: a part like any other, with its edges.
    None,
    /// [`crate::parts`], with lines of its own, at any size: the batch draws no stroke of
    /// the part's under them.
    Lines,
    /// The batch: the part's strokes in the hover's colour.
    Hovered,
    /// The batch: the part's strokes in the selection's colour.
    Selected,
}

/// Whether the batches outline their selected parts themselves, and those under the pointer:
/// where the parts are shaded and more are marked than [`LINE_OUTLINES_MOST`].
fn by_batch(shaded: bool, selected: &SelectedParts, pointed: &HashSet<PartId>) -> (bool, bool) {
    (
        shaded && (selected.all || selected.parts.len() > LINE_OUTLINES_MOST),
        shaded && pointed.len() > LINE_OUTLINES_MOST,
    )
}

/// What is marked among the batches' parts, and who outlines it.
#[derive(Clone, Copy)]
pub struct Marks<'a> {
    selected: &'a SelectedParts,
    hovered: &'a HashSet<PartId>,
    pointed: &'a HashSet<PartId>,
    by_batch: (bool, bool),
}

impl Marks<'_> {
    /// Who outlines the part. One under the pointer is outlined as hovered, selected or not
    /// (a click on a row of occurrences selects them under the pointer).
    pub fn outline(&self, id: PartId) -> Outline {
        if !self.pointed.is_empty() && self.pointed.contains(&id) {
            if self.by_batch.1 {
                Outline::Hovered
            } else {
                Outline::Lines
            }
        } else if self.selected.has(id) {
            if self.by_batch.0 {
                Outline::Selected
            } else {
                Outline::Lines
            }
        } else {
            Outline::None
        }
    }

    /// The part's placement, of a seed `across` mm across.
    fn instance(&self, m: &Mat4, id: PartId, across: f32) -> BatchInstance {
        let hovered = !self.hovered.is_empty() && self.hovered.contains(&id);
        BatchInstance::marked(m, self.selected.has(id), hovered)
            .across(across)
            .outlined(self.outline(id))
    }
}

/// The parts to place again after what is marked changed ([`PartBatches::mark`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Remark {
    All,
    Parts(Vec<PartId>),
}

/// The most parts outside the batches that [`crate::parts`] goes through one by one for
/// their lines (more are looked for by their size on screen, as in a scene with no batch).
pub const UNBATCHED_LISTED: usize = 2_000;

/// The most parts selected, or hovered, that [`crate::parts`] outlines with lines of their
/// own (at any size, the edges behind left out). More than that are outlined by the batches'
/// strokes, in the same colour, where they are large enough for edges: a thousand parts'
/// lines made on every move of the view were the frame.
pub const LINE_OUTLINES_MOST: usize = 100;

/// The furthest a stroke is from its edge (mm), however large the part.
pub const EDGE_TOLERANCE_MM: f32 = 0.01;

/// How wide the outline of a selected or hovered part is drawn (px): as
/// [`crate::parts::PartOutlineGizmos`]' lines.
pub const OUTLINE_WIDTH_PX: f32 = 2.2;

/// The most triangles a view draws of the batches while the quality is left to cadrs
/// ([`BatchScene::draws`]): a million boxes, or ten thousand parts of a thousand triangles.
pub const TRIANGLE_BUDGET: usize = 12_000_000;

/// A vertex of a batch's mesh: its face's base colour (sRGB) as the part meshes carry it,
/// the fourth byte set on a face whose colour is near the selection's
/// ([`crate::parts::warm`]: it is selected in the deeper orange).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct BatchVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u8; 4],
}

/// A corner of an edge's stroke: the two ends of the piece of edge it is of (in the seed's
/// frame), and which corner (x: 0 at the first end, 1 at the second; y: −1 or 1, the side; z
/// how far across its part is, mm, where its placement doesn't say: a group's parts share
/// their placements, [`crate::parts::DrawGroup`]). The stroke is given its width on screen
/// where it is drawn (`edge.wgsl`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct EdgeVertex {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub corner: [f32; 3],
}

/// A seed's edges as strokes: six corners (two triangles) a piece.
#[derive(Debug, Default, PartialEq)]
pub struct EdgeData {
    pub vertices: Vec<EdgeVertex>,
}

impl EdgeData {
    pub fn pieces(&self) -> usize {
        self.vertices.len() / 6
    }
}

/// A solid's edges (those that are drawn: not the seams inside a smooth face), each without
/// the points that lie within `tolerance` of the line through their neighbours.
pub fn edge_data(solid: &Solid, tolerance: f32) -> EdgeData {
    edge_strokes(
        solid.edges.iter().filter(|e| !e.smooth).map(|e| {
            e.points
                .iter()
                .map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32))
                .collect()
        }),
        tolerance,
    )
}

/// Lines as strokes, each without the points within `tolerance` of the line through their
/// neighbours.
pub fn edge_strokes(lines: impl Iterator<Item = Vec<Vec3>>, tolerance: f32) -> EdgeData {
    let mut out = EdgeData::default();
    for pts in lines {
        for w in crate::parts::simplify_polyline(&pts, tolerance).windows(2) {
            let (a, b) = (w[0].to_array(), w[1].to_array());
            for corner in [
                [0.0, -1.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, -1.0, 0.0],
                [1.0, 1.0, 0.0],
                [1.0, -1.0, 0.0],
            ] {
                out.vertices.push(EdgeVertex { a, b, corner });
            }
        }
    }
    out
}

/// A placement: the rows of its matrix (the seed's frame to the scene's), and in `flags` x 1
/// when it is selected, y 1 when it is hovered (tinted, as an instance under the pointer is),
/// z how far across its seed is (mm: the shaders tell from it how large the part is on
/// screen, for its edges), w who outlines it ([`Outline`]: 0 nobody, 1 [`crate::parts`]'s
/// lines, and it has no stroke of the batch's under those, 2 the batch as hovered, 3 as
/// selected).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub struct BatchInstance {
    pub rows: [[f32; 4]; 3],
    pub flags: [f32; 4],
}

impl BatchInstance {
    pub fn new(m: &Mat4, selected: bool) -> Self {
        Self::marked(m, selected, false)
    }

    pub fn marked(m: &Mat4, selected: bool, hovered: bool) -> Self {
        let r = m.transpose().to_cols_array_2d();
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        Self {
            rows: [r[0], r[1], r[2]],
            flags: [flag(selected), flag(hovered), 0.0, 0.0],
        }
    }

    /// The placement of a seed `across` mm across.
    pub fn across(mut self, across: f32) -> Self {
        self.flags[2] = across;
        self
    }

    /// The placement of a part outlined so.
    pub fn outlined(mut self, by: Outline) -> Self {
        self.flags[3] = match by {
            Outline::None => 0.0,
            Outline::Lines => 1.0,
            Outline::Hovered => 2.0,
            Outline::Selected => 3.0,
        };
        self
    }

    /// Where the placement puts a point of the seed.
    pub fn place(&self, p: Vec3) -> Vec3 {
        let row = |r: [f32; 4]| Vec3::new(r[0], r[1], r[2]).dot(p) + r[3];
        Vec3::new(row(self.rows[0]), row(self.rows[1]), row(self.rows[2]))
    }
}

/// A mesh the GPU draws many placements of.
#[derive(Debug, Default, PartialEq)]
pub struct MeshData {
    pub vertices: Vec<BatchVertex>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }
}

fn color_of(base: FaceBase) -> [u8; 4] {
    let c = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [
        c(base.rgb[0]),
        c(base.rgb[1]),
        c(base.rgb[2]),
        if crate::parts::warm(base) { 255 } else { 0 },
    ]
}

/// A solid's mesh with its faces' colours (`bases`, by face).
pub fn mesh_data(solid: &Solid, bases: &[FaceBase]) -> MeshData {
    let mut colors = vec![color_of(FaceBase::default()); solid.positions.len()];
    for (fi, f) in solid.faces.iter().enumerate() {
        let c = color_of(bases.get(fi).copied().unwrap_or_default());
        let tris = solid
            .indices
            .get(3 * f.first_triangle..3 * (f.first_triangle + f.triangle_count))
            .unwrap_or(&[]);
        for i in tris {
            if let Some(v) = colors.get_mut(*i as usize) {
                *v = c;
            }
        }
    }
    let vertices = solid
        .positions
        .iter()
        .zip(&solid.normals)
        .zip(colors)
        .map(|((p, n), color)| BatchVertex {
            position: p.map(|v| v as f32),
            normal: n.map(|v| v as f32),
            color,
        })
        .collect();
    MeshData {
        vertices,
        indices: solid.indices.clone(),
    }
}

/// A box in one colour: what a part too small on screen to tell its shape is drawn as.
pub fn box_data(lo: Vec3, hi: Vec3, base: FaceBase) -> MeshData {
    let color = color_of(base);
    let mut out = MeshData::default();
    for axis in 0..3 {
        for side in [0.0f32, 1.0] {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let mut normal = [0.0; 3];
            normal[axis] = side * 2.0 - 1.0;
            let first = out.vertices.len() as u32;
            for (a, b) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                let mut t = [0.0; 3];
                t[axis] = side;
                t[u] = a;
                t[v] = b;
                out.vertices.push(BatchVertex {
                    position: [
                        lo.x + (hi.x - lo.x) * t[0],
                        lo.y + (hi.y - lo.y) * t[1],
                        lo.z + (hi.z - lo.z) * t[2],
                    ],
                    normal,
                    color,
                });
            }
            // Counter-clockwise seen from outside.
            let quad = if side > 0.5 {
                [0, 1, 2, 0, 2, 3]
            } else {
                [0, 2, 1, 0, 3, 2]
            };
            out.indices.extend(quad.map(|i| first + i));
        }
    }
    out
}

/// The colour most of a solid is: its faces' colours by how many triangles they have.
pub fn main_base(solid: &Solid, bases: &[FaceBase]) -> FaceBase {
    let mut most: Vec<(FaceBase, usize)> = Vec::new();
    for (fi, f) in solid.faces.iter().enumerate() {
        let b = bases.get(fi).copied().unwrap_or_default();
        match most.iter_mut().find(|(m, _)| m.rgb == b.rgb) {
            Some((_, n)) => *n += f.triangle_count.max(1),
            None => most.push((b, f.triangle_count.max(1))),
        }
    }
    most.into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(b, _)| b)
        .unwrap_or_default()
}

/// The colours of a coarser mesh's faces: each face's by its name in the full solid (the
/// kernel names them alike at every quality), a face it doesn't know in the part's main one.
pub fn level_bases(level: &Solid, full: &Solid, bases: &[FaceBase]) -> Vec<FaceBase> {
    if level.faces.len() == full.faces.len()
        && level
            .faces
            .iter()
            .zip(&full.faces)
            .all(|(a, b)| a.name == b.name)
    {
        return bases.to_vec();
    }
    let by_name: HashMap<_, usize> = full
        .faces
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name, i))
        .collect();
    let main = main_base(full, bases);
    level
        .faces
        .iter()
        .map(|f| {
            by_name
                .get(&f.name)
                .and_then(|i| bases.get(*i))
                .copied()
                .unwrap_or(main)
        })
        .collect()
}

/// A seed's meshes in a [`BatchScene`], by [`DisplayLevel::index`].
#[derive(Clone)]
pub struct SceneMesh {
    /// Its own for as long as its meshes are these.
    pub uid: u64,
    /// The seed's size: its box's diagonal (mm).
    pub across: f32,
    pub levels: [Option<Arc<MeshData>>; 5],
    /// Its edges, drawn over a region whose parts are large enough on screen to show them.
    pub edges: Arc<EdgeData>,
}

impl SceneMesh {
    pub fn has(&self) -> [bool; 5] {
        [0, 1, 2, 3, 4].map(|i| self.levels[i].is_some())
    }
}

/// A region of a batch: placements near each other, in a box.
#[derive(Clone)]
pub struct SceneChunk {
    /// Its own for as long as its placements are these.
    pub uid: u64,
    pub mesh: u32,
    pub lo: Vec3,
    pub hi: Vec3,
    pub instances: Arc<Vec<BatchInstance>>,
}

/// What is drawn in batches: the render world's copy of it is this one, shared.
#[derive(Default)]
pub struct BatchScene {
    pub meshes: Vec<SceneMesh>,
    pub chunks: Vec<SceneChunk>,
}

/// What a view needs to say which regions it sees and how large their parts are in it.
#[derive(Debug, Clone, Copy)]
pub struct BatchView {
    pub clip_from_world: Mat4,
    pub eye: Vec3,
    /// The way it looks.
    pub forward: Vec3,
    pub orthographic: bool,
    /// Pixels a millimetre takes: in an orthographic view; in a perspective one, at 1 mm
    /// from the eye.
    pub px_per_mm: f32,
}

impl BatchView {
    /// A view from its camera's matrices and its width in pixels.
    pub fn new(world_from_view: Mat4, clip_from_view: Mat4, width_px: f32) -> Self {
        Self {
            clip_from_world: clip_from_view * world_from_view.inverse(),
            eye: world_from_view.w_axis.truncate(),
            forward: -world_from_view.z_axis.truncate(),
            orthographic: clip_from_view.w_axis.w > 0.5,
            px_per_mm: clip_from_view.x_axis.x.abs() * width_px / 2.0,
        }
    }

    /// Whether any of the box can be in the view: not when all of it is off one side.
    pub fn sees(&self, lo: Vec3, hi: Vec3) -> bool {
        let mut off = [true; 5];
        for i in 0..8 {
            let p = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            let c = self.clip_from_world * p.extend(1.0);
            off[0] &= c.x < -c.w;
            off[1] &= c.x > c.w;
            off[2] &= c.y < -c.w;
            off[3] &= c.y > c.w;
            // Behind the eye (a perspective view's; an orthographic one has w 1).
            off[4] &= c.w <= 0.0;
        }
        !off.contains(&true)
    }

    /// How many pixels something `across` (mm) in the box takes at its nearest.
    pub fn px(&self, across: f32, lo: Vec3, hi: Vec3) -> f32 {
        if self.orthographic {
            return across * self.px_per_mm;
        }
        let mut depth = f32::INFINITY;
        for i in 0..8 {
            let p = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            depth = depth.min((p - self.eye).dot(self.forward));
        }
        across * self.px_per_mm / depth.max(across * 0.5).max(1e-3)
    }

    /// How far in front of the eye a point is, along the way the view looks.
    pub fn depth(&self, p: Vec3) -> f32 {
        (p - self.eye).dot(self.forward)
    }
}

/// A region to draw and the level to draw it at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Draw {
    pub chunk: u32,
    pub level: DisplayLevel,
    /// Whether any of its parts can be large enough on screen for its edges
    /// ([`BatchScene::draws_edged`]: which of them are, the shader tells).
    pub edges: bool,
    /// How large its parts are on screen at their nearest (px).
    pub px: f32,
}

/// Which parts of a view have their edges: what [`BatchScene::draws_edged`] finds and the
/// shaders (`edge.wgsl`, `batch.wgsl`) go by, part by part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeRule {
    /// The size on screen (px) a part's edges begin to show at, and the size all of them
    /// show at ([`crate::parts::EDGE_MIN_PX`], more in a view drawn coarser to keep up).
    pub begin: f32,
    pub full: f32,
    /// The budget's say, zero while the view is inside it: no edges under `from` px,
    /// `least` of them (0 to 1) at it, all of them from `all` px. (And all of them from
    /// [`EDGE_KEEP_PX`], whatever these say.)
    pub from: f32,
    pub all: f32,
    pub least: f32,
}

impl EdgeRule {
    /// 0 at or under `lo`, 1 from `hi`, smooth between (and a step where they are equal).
    fn ramp(lo: f32, hi: f32, x: f32) -> f32 {
        let t = ((x - lo) / (hi - lo).max(1e-6)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// How much of its edges (0 to 1) a part `px` across on screen shows: as the shaders
    /// work it out.
    pub fn shows(&self, px: f32) -> f32 {
        let size = Self::ramp(self.begin, self.full, px);
        let budget = if px >= self.from * 0.999 {
            self.least + (1.0 - self.least) * Self::ramp(self.from, self.all, px)
        } else {
            0.0
        };
        // (What is large keeps its edges: the budget never takes more than this leaves.)
        let kept = Self::ramp(EDGE_KEEP_PX / EDGE_FADE, EDGE_KEEP_PX, px);
        size * budget.max(kept)
    }

    /// This rule gone `by` (0 to 1) of the way to `to`, or `to` when it is as good as
    /// there: a view's rule is come to over a few frames, so a region coming into view,
    /// or the frame rate's governor stepping, doesn't flick every edge at once.
    pub fn toward(&self, to: &EdgeRule, by: f32) -> EdgeRule {
        let go = |a: f32, b: f32| a + (b - a) * by;
        let near = |a: f32, b: f32| (a - b).abs() <= 0.01 * a.abs().max(b.abs()).max(1.0);
        if near(self.begin, to.begin)
            && near(self.full, to.full)
            && near(self.from, to.from)
            && near(self.all, to.all)
            && (self.least - to.least).abs() <= 0.01
        {
            return *to;
        }
        EdgeRule {
            begin: go(self.begin, to.begin),
            full: go(self.full, to.full),
            from: go(self.from, to.from),
            all: go(self.all, to.all),
            least: go(self.least, to.least),
        }
    }
}

impl BatchScene {
    /// The regions `view` sees, each at the level its parts' size on screen asks for
    /// ([`cadrs_core::display::level_for`]), of those its seed has
    /// ([`cadrs_core::display::nearest_level`]).
    ///
    /// With the quality left to cadrs ([`DisplaySetting::Automatic`]) the view draws at most
    /// [`TRIANGLE_BUDGET`] triangles: over it, regions are drawn a level coarser, those whose
    /// parts are smallest on screen first and, of parts of a size, those furthest from the
    /// view's middle, until it fits (or every region is boxes). Parts of thousands of
    /// triangles each don't cost the frame for being many.
    pub fn draws(&self, view: &BatchView, setting: DisplaySetting, coarser: f32) -> Vec<Draw> {
        self.draws_edged(view, setting, coarser).0
    }

    /// [`Self::draws`], and which parts have their edges ([`EdgeRule`]).
    ///
    /// A part has its edges by its own size on screen, which the shader works out
    /// (`edge.wgsl`); a region is only left out when none of its parts can show any.
    /// Deciding by the region instead shows where the regions are: a block of parts with
    /// edges among parts of nearly the same size without.
    ///
    /// So the edges' budget ([`EDGE_BUDGET`] pieces a view, at any setting) is kept by
    /// size too. The regions are counted from the largest parts on screen down: those
    /// inside three quarters of the budget have all their edges, those past the whole of
    /// it none, and between the two the edges thin out, for every part of a size alike
    /// (parts all of one size, seen straight on, fade together as fewer of them are in
    /// view, instead of going at once). A part [`EDGE_KEEP_PX`] across or more keeps its
    /// edges whatever the count; with those the view can be over the budget, and at
    /// [`EDGE_HARD_BUDGET`] the regions furthest from the eye are left out whole.
    pub fn draws_edged(
        &self,
        view: &BatchView,
        setting: DisplaySetting,
        coarser: f32,
    ) -> (Vec<Draw>, EdgeRule) {
        let full = crate::parts::EDGE_MIN_PX * coarser.max(1.0);
        let mut rule = EdgeRule {
            begin: full / EDGE_FADE,
            full,
            from: 0.0,
            all: 0.0,
            least: 1.0,
        };
        let mut out = Vec::new();
        // (Each one's size on screen and how far off the view's middle it is, for the
        // budget.)
        let mut rank: Vec<(f32, f32)> = Vec::new();
        for (i, c) in self.chunks.iter().enumerate() {
            let Some(mesh) = self.meshes.get(c.mesh as usize) else {
                continue;
            };
            if c.instances.is_empty() || !view.sees(c.lo, c.hi) {
                continue;
            }
            let px = view.px(mesh.across, c.lo, c.hi);
            let want = cadrs_core::display::level_for(px, setting, coarser);
            if let Some(level) = cadrs_core::display::nearest_level(want, mesh.has()) {
                out.push(Draw {
                    chunk: i as u32,
                    level,
                    edges: px > rule.begin && mesh.edges.pieces() > 0,
                    px,
                });
                let mid = view.clip_from_world * ((c.lo + c.hi) * 0.5).extend(1.0);
                let off = if mid.w.abs() > 1e-9 {
                    (mid.truncate().truncate() / mid.w).length()
                } else {
                    0.0
                };
                rank.push((px, off));
            }
        }
        // The edges' budget.
        let pieces = |d: &Draw| -> usize {
            let c = &self.chunks[d.chunk as usize];
            self.meshes[c.mesh as usize].edges.pieces() * c.instances.len()
        };
        let soft = EDGE_BUDGET / 4 * 3;
        let mut order: Vec<usize> = (0..out.len()).filter(|i| out[*i].edges).collect();
        if order.iter().map(|i| pieces(&out[*i])).sum::<usize>() > soft {
            order.sort_by(|a, b| out[*b].px.total_cmp(&out[*a].px));
            // By size, largest first; the regions of one size are counted together.
            // `all`: the smallest size that is whole inside the soft budget; `from` and
            // `least`: the smallest that is partly inside the hard one, and how far;
            // `stop`: the first size past it.
            let (mut all, mut from, mut least) = (f32::INFINITY, f32::INFINITY, 0.0);
            let mut stop = 0.0;
            let (mut at, mut total) = (0, 0usize);
            while at < order.len() {
                let px = out[order[at]].px;
                while at < order.len() && out[order[at]].px == px {
                    total += pieces(&out[order[at]]);
                    at += 1;
                }
                let share = EDGE_BUDGET.saturating_sub(total) as f32 / (EDGE_BUDGET - soft) as f32;
                if share >= 1.0 {
                    all = px;
                } else if share > 0.0 {
                    (from, least) = (px, share);
                } else {
                    stop = px;
                    break;
                }
            }
            if from.is_infinite() {
                // (No size partly inside: the edges come in from the first size past it.)
                (from, least) = (stop, 0.0);
            }
            // (A size shown in part is not shown whole a hair above it: the shader's
            // arithmetic and this one's differ by that much.)
            let whole = if all.is_finite() {
                all.max(from * EDGE_FADE)
            } else {
                from * EDGE_FADE
            };
            (rule.from, rule.all, rule.least) = if view.orthographic {
                (from, whole, least)
            } else {
                // Seen in perspective the sizes run on from one to the next with the
                // distance, and a share of the edges at one size would be a line across
                // the scene where they begin. The cut lies between sizes instead, by that
                // share: with all of the size inside the budget the edges come in under
                // it, over a fade (what showed before the budget was met still shows);
                // with none of it inside, from it. (So a view in perspective has up to a
                // fade's width of edges past its budget.)
                let out = 1.0 - least;
                let under = from / EDGE_FADE;
                (
                    under + (from - under) * out,
                    from + (whole - from) * out,
                    0.0,
                )
            };
        }
        if setting != DisplaySetting::Automatic {
            self.edged(view, &mut out, &rule);
            return (out, rule);
        }
        let triangles = |d: &Draw| -> usize {
            let c = &self.chunks[d.chunk as usize];
            self.meshes[c.mesh as usize].levels[d.level.index()]
                .as_ref()
                .map_or(0, |m| m.triangles() * c.instances.len())
        };
        let mut total: usize = out.iter().map(triangles).sum();
        if total <= TRIANGLE_BUDGET {
            self.edged(view, &mut out, &rule);
            return (out, rule);
        }
        // The order they give way in: smallest on screen first, then furthest off the middle.
        let mut order: Vec<usize> = (0..out.len()).collect();
        order.sort_by(|a, b| {
            rank[*a]
                .0
                .total_cmp(&rank[*b].0)
                .then(rank[*b].1.total_cmp(&rank[*a].1))
        });
        // A level at a time, so nothing is a box while something else is still in full.
        for _ in 0..DisplayLevel::ALL.len() {
            let mut any = false;
            for &at in &order {
                if total <= TRIANGLE_BUDGET {
                    self.edged(view, &mut out, &rule);
                    return (out, rule);
                }
                let d = out[at];
                let has = self.meshes[self.chunks[d.chunk as usize].mesh as usize].has();
                let Some(lower) = (0..d.level.index()).rev().find(|i| has[*i]) else {
                    continue;
                };
                let before = triangles(&d);
                out[at].level = DisplayLevel::ALL[lower];
                total = total - before + triangles(&out[at]);
                any = true;
            }
            if !any {
                break;
            }
        }
        self.edged(view, &mut out, &rule);
        (out, rule)
    }

    /// Says which of `draws` have edges under `rule` (the one [`Self::draws_edged`] found,
    /// or the one a view is drawn with on its way there): a region with a part that shows
    /// any, but not one drawn as its parts' boxes (no edges of theirs over those), and not,
    /// past [`EDGE_HARD_BUDGET`], the regions furthest from the eye.
    pub fn edged(&self, view: &BatchView, draws: &mut [Draw], rule: &EdgeRule) {
        let pieces = |d: &Draw| -> usize {
            let c = &self.chunks[d.chunk as usize];
            self.meshes[c.mesh as usize].edges.pieces() * c.instances.len()
        };
        for d in draws.iter_mut() {
            d.edges = d.level != DisplayLevel::Box && rule.shows(d.px) > 0.0 && pieces(d) > 0;
        }
        let mut total: usize = draws.iter().filter(|d| d.edges).map(pieces).sum();
        if total <= EDGE_HARD_BUDGET {
            return;
        }
        // With the parts that keep theirs for their size, a view can still be past all
        // sense: the regions furthest from the eye go without, whole.
        let far = |d: &Draw| {
            let c = &self.chunks[d.chunk as usize];
            view.depth((c.lo + c.hi) * 0.5)
        };
        let mut order: Vec<usize> = (0..draws.len()).filter(|i| draws[*i].edges).collect();
        order.sort_by(|a, b| far(&draws[*b]).total_cmp(&far(&draws[*a])));
        for at in order {
            if total <= EDGE_HARD_BUDGET {
                break;
            }
            draws[at].edges = false;
            total -= pieces(&draws[at]);
        }
    }

    /// How many triangles `draws` are.
    pub fn triangles(&self, draws: &[Draw]) -> usize {
        draws
            .iter()
            .filter_map(|d| {
                let c = self.chunks.get(d.chunk as usize)?;
                let m = self.meshes.get(c.mesh as usize)?.levels[d.level.index()].as_ref()?;
                Some(m.triangles() * c.instances.len())
            })
            .sum()
    }

    /// How many pieces of edge `draws` are (two triangles each).
    pub fn edge_pieces(&self, draws: &[Draw]) -> usize {
        draws
            .iter()
            .filter(|d| d.edges)
            .filter_map(|d| {
                let c = self.chunks.get(d.chunk as usize)?;
                Some(self.meshes.get(c.mesh as usize)?.edges.pieces() * c.instances.len())
            })
            .sum()
    }

    /// How many placements it holds.
    pub fn instances(&self) -> usize {
        self.chunks.iter().map(|c| c.instances.len()).sum()
    }
}

/// The section planes and the render mode the batches are drawn with: what
/// [`crate::part_shading::PartShadingParams`] gives the part meshes' material.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct BatchParams {
    pub clip: [Vec4; crate::section_view::MAX_PLANES],
    /// x 1 in the hidden-line modes, z their faces' grey; w 1 where the batches draw their
    /// parts' edges themselves ([`PartBatches::draws_edges`]).
    pub style: Vec4,
    /// The edges' colour (sRGB) and, in w, their width (px).
    pub edge: Vec4,
    /// The same of a selected part's outline and of a hovered one's
    /// ([`crate::parts::SELECTED_PART_EDGE`], [`crate::parts::HOVER`]).
    pub selected_edge: Vec4,
    pub hover_edge: Vec4,
    /// x 1 where the batches outline their selected parts themselves, y their hovered ones
    /// ([`PartBatches::outlines`]).
    pub marks: Vec4,
}

fn next_uid() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// How a batch's parts are coloured: as their seed is with the palette colour of this
/// number, or by colours of their own (a hash of them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Look {
    Seed(u32),
    Own(u64),
}

/// A seed, its look, and the pose its mesh is moved by (0: none; a group's part, moved into
/// its subassembly's frame).
type MeshKey = (usize, Look, u64);

/// About how many regions a group's placements are cut into: each region is drawn once for
/// every part of the group, and its level is chosen for it as a whole, so a group of a few
/// thousand placements has small regions (the near ones in detail, the far ones coarser)
/// and one of a million large ones, still few enough to go through every frame.
const GROUP_REGIONS: usize = 1000;
/// The fewest placements of a region of a group (with fewer, more regions than parts).
const GROUP_CHUNK_LEAST: usize = 16;

/// A pose as a key.
fn pose_key(p: &cadrs_core::assembly::Pose) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for v in p.rotation.iter().flatten().chain(p.translation.iter()) {
        h = (h ^ v.to_bits()).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h | 1
}

/// Whether a seed's coarser meshes were asked of the kernel.
#[derive(Default)]
enum Asked {
    #[default]
    No,
    Pending(cadrs_core::rebuild::PendingJob<Vec<Solid>>),
    Done,
}

struct BatchMesh {
    key: MeshKey,
    seed: Arc<Solid>,
    /// Where its meshes are moved from the seed's frame (a group's part).
    offset: Option<cadrs_core::assembly::Pose>,
    bases: Vec<FaceBase>,
    uid: u64,
    across: f32,
    levels: [Option<Arc<MeshData>>; 5],
    edges: Arc<EdgeData>,
    asked: Asked,
}

/// A region of a group: placements of it near each other, drawn once for each of its parts
/// from one list of placements.
struct GroupChunk {
    uid: u64,
    group: u32,
    /// Its placements, by their place in the group's.
    places: Vec<u32>,
    lo: Vec3,
    hi: Vec3,
    instances: Arc<Vec<BatchInstance>>,
}

struct Chunk {
    uid: u64,
    mesh: u32,
    /// Its parts, by their place in [`PartCache::parts`].
    parts: Vec<u32>,
    lo: Vec3,
    hi: Vec3,
    instances: Arc<Vec<BatchInstance>>,
}

/// What the batches were made for.
#[derive(PartialEq, Clone)]
struct Key {
    /// The parts' make-up ([`crate::parts::Tracked::shape`]) and their version.
    shape: u64,
    parts: u64,
    props: u64,
    generation: u64,
    preview: u64,
    editing: Option<cadrs_core::FeatureId>,
    ghosts: (Vec<PartId>, Vec<(PartId, u32)>),
    excluded: Vec<PartId>,
    groups: u64,
    on: bool,
}

/// The selected parts: all of them (the assembly's root row), or these.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectedParts {
    pub all: bool,
    pub parts: HashSet<PartId>,
}

impl SelectedParts {
    pub fn has(&self, id: PartId) -> bool {
        self.all || self.parts.contains(&id)
    }
}

/// The scene's batches (see the module docs).
#[derive(Resource, Default)]
pub struct PartBatches {
    meshes: Vec<BatchMesh>,
    chunks: Vec<Chunk>,
    /// The groups' regions ([`crate::parts::DrawGroup`]), and each group's meshes by its part
    /// (`u32::MAX`: not drawn here) and region by its placement.
    group_chunks: Vec<GroupChunk>,
    group_meshes: Vec<Vec<u32>>,
    place_chunk: Vec<Vec<u32>>,
    /// [`PartCache::group_apart`] as the groups' regions were placed for.
    apart_seen: (u64, Arc<Vec<HashSet<u32>>>),
    /// By a part's place in [`PartCache::parts`]: its region (`u32::MAX`: not in a batch).
    chunk_of: Vec<u32>,
    /// Those shown that have none, by their place.
    unbatched: Vec<u32>,
    /// The parts in a batch drawn apart for now (one with a picked face): an entity each.
    apart: HashSet<PartId>,
    key: Option<Key>,
    selected: SelectedParts,
    /// The parts tinted as hovered ([`crate::parts::hover_tinted`]).
    hovered: HashSet<PartId>,
    /// The parts under the pointer, selected ones too: those [`crate::parts`] outlines as
    /// hovered.
    pointed: HashSet<PartId>,
    /// Whether the batches outline the selected parts, and those under the pointer
    /// ([`by_batch`]), as the placements were last made.
    by_batch: (bool, bool),
    /// [`BatchInput::marks`] and [`BatchInput::shaded`] as what is marked was last taken.
    marked_at: Option<(u64, bool)>,
    /// The last frame's time (ms).
    frame_ms: f32,
    moved: HashMap<PartId, Mat4>,
    scene: Arc<BatchScene>,
    /// Goes up whenever the parts drawn here change: the part meshes are made for it.
    drawn_version: u64,
    params: BatchParams,
    setting: DisplaySetting,
    governor: Governor,
}

/// What a scene's parts say of how they may be drawn, for [`PartBatches::sync`].
pub struct BatchInput<'a> {
    pub cache: &'a PartCache,
    pub over: &'a crate::parts::PartOverride,
    pub ghosts: &'a crate::parts::PartGhosts,
    /// The parts a section leaves whole.
    pub excluded: &'a [PartId],
    /// Whether the scene can be drawn in batches at all (not see-through, not under an
    /// analysis's colours, not as edges only).
    pub allowed: bool,
    /// The parts with a picked face.
    pub apart: &'a HashSet<PartId>,
    pub selected: &'a SelectedParts,
    /// The parts tinted as hovered.
    pub hovered: &'a HashSet<PartId>,
    /// The parts under the pointer, selected ones too.
    pub pointed: &'a HashSet<PartId>,
    /// Whether the parts are drawn shaded (not in a hidden-line mode, where every outline
    /// is [`crate::parts`]'s).
    pub shaded: bool,
    /// Goes up whenever `selected`, `hovered`, `pointed` or `apart` may have changed: they
    /// are compared with what the batches have only then (a row of a million instances'
    /// assembly selected is 166,000 parts, compared on every frame otherwise).
    pub marks: u64,
}

impl PartBatches {
    /// Whether the part at this place in [`PartCache::parts`] is drawn in a batch (it has
    /// no mesh entity then).
    pub fn holds(&self, place: usize, id: PartId) -> bool {
        self.chunk_of.get(place).is_some_and(|c| *c != u32::MAX) && !self.apart.contains(&id)
    }

    /// Whether the batches draw their parts' edges themselves, on the graphics card (a
    /// stroke a piece of edge, placed by each instance: `edge.wgsl`), and the outlines of
    /// their curved faces where they are shaded (`batch.wgsl`). [`crate::parts`]' lines
    /// are then only of the parts that aren't in a batch and of those hovered, selected or
    /// failing. (Working a hundred thousand parts' lines out, and sending them, whenever the
    /// view moved was most of a second.)
    pub fn draws_edges(&self) -> bool {
        self.params.style.w > 0.5 && (!self.chunks.is_empty() || !self.group_chunks.is_empty())
    }

    /// What is marked, and who outlines it.
    pub fn marks(&self) -> Marks<'_> {
        Marks {
            selected: &self.selected,
            hovered: &self.hovered,
            pointed: &self.pointed,
            by_batch: self.by_batch,
        }
    }

    /// How the batches outline a part of theirs: `Some(true)` as hovered, `Some(false)` as
    /// selected (its strokes are its outline then, in that colour, where it is large enough
    /// on screen for edges), `None` not at all ([`crate::parts`] outlines it if anyone
    /// does, with lines of its own).
    pub fn outlines(&self, id: PartId) -> Option<bool> {
        match self.marks().outline(id) {
            Outline::Hovered => Some(true),
            Outline::Selected => Some(false),
            Outline::Lines | Outline::None => None,
        }
    }

    /// Whether the batches outline their selected parts, and those under the pointer
    /// ([`by_batch`]).
    pub fn outlines_many(&self) -> (bool, bool) {
        self.by_batch
    }

    /// Whether the batches outline this part of theirs as selected, whatever else is under
    /// the pointer: [`crate::parts`] has no lines to make for it then, unless the pointer
    /// comes to it.
    pub fn outlines_selected(&self, place: usize, id: PartId) -> bool {
        self.by_batch.0 && self.selected.has(id) && self.holds(place, id)
    }

    /// Whether the batches outline this part of theirs as hovered, one of many under the
    /// pointer.
    pub fn outlines_pointed(&self, place: usize, id: PartId) -> bool {
        self.by_batch.1 && self.pointed.contains(&id) && self.holds(place, id)
    }

    /// Takes what is marked now, and says which parts to place again for it: those whose
    /// marks changed, and, where who outlines the marked parts turned (their number
    /// crossing [`LINE_OUTLINES_MOST`], the display mode), all of that kind.
    fn mark(
        &mut self,
        shaded: bool,
        selected: &SelectedParts,
        hovered: &HashSet<PartId>,
        pointed: &HashSet<PartId>,
    ) -> Remark {
        let now = by_batch(shaded, selected, pointed);
        let mut all = false;
        let mut ids: Vec<PartId> = Vec::new();
        if self.by_batch.0 != now.0 {
            all |= self.selected.all || selected.all;
            if !all {
                ids.extend(self.selected.parts.union(&selected.parts));
            }
        }
        if self.by_batch.1 != now.1 {
            ids.extend(self.pointed.union(pointed));
        }
        if self.selected != *selected {
            all |= self.selected.all != selected.all;
            if !all {
                ids.extend(self.selected.parts.symmetric_difference(&selected.parts));
            }
            self.selected.clone_from(selected);
        }
        if self.hovered != *hovered {
            ids.extend(self.hovered.symmetric_difference(hovered));
            self.hovered.clone_from(hovered);
        }
        if self.pointed != *pointed {
            ids.extend(self.pointed.symmetric_difference(pointed));
            self.pointed.clone_from(pointed);
        }
        self.by_batch = now;
        if all {
            return Remark::All;
        }
        ids.sort_unstable();
        ids.dedup();
        Remark::Parts(ids)
    }

    /// How many placements say their part is outlined so (what a scenario checks).
    pub fn outlined(&self, by: Outline) -> usize {
        let code = BatchInstance::new(&Mat4::IDENTITY, false)
            .outlined(by)
            .flags[3];
        self.chunks
            .iter()
            .flat_map(|c| c.instances.iter())
            .filter(|i| i.flags[3] == code)
            .count()
    }

    /// How many of the scene's parts aren't in a batch (a look that isn't drawn in one).
    pub fn unbatched(&self) -> usize {
        self.unbatched.len()
    }

    /// The shown parts that aren't in a batch, by their place in [`PartCache::parts`], when
    /// they are few enough to go through one by one ([`UNBATCHED_LISTED`]): what
    /// [`crate::parts`] still works lines out for, without looking through the rest.
    pub fn unbatched_places(&self) -> Option<&[u32]> {
        (self.unbatched.len() <= UNBATCHED_LISTED).then_some(self.unbatched.as_slice())
    }

    /// How many parts are drawn in batches.
    pub fn held(&self) -> usize {
        self.chunks.iter().map(|c| c.instances.len()).sum()
    }

    /// How many parts are drawn through the groups' placements.
    pub fn held_in_groups(&self, cache: &PartCache) -> usize {
        self.group_chunks
            .iter()
            .filter_map(|c| {
                Some(cache.groups.get(c.group as usize)?.parts.len() * c.instances.len())
            })
            .sum()
    }

    /// See [`Self::drawn_version`].
    pub fn drawn_version(&self) -> u64 {
        self.drawn_version
    }

    pub fn scene(&self) -> &Arc<BatchScene> {
        &self.scene
    }

    pub fn params(&self) -> BatchParams {
        let (selected, hovered) = self.by_batch;
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        BatchParams {
            marks: Vec4::new(flag(selected), flag(hovered), 0.0, 0.0),
            ..self.params
        }
    }

    pub fn setting(&self) -> DisplaySetting {
        self.setting
    }

    /// How much coarser the view is drawn to keep its frame rate.
    pub fn coarser(&self) -> f32 {
        self.governor.coarser()
    }

    /// How many seeds have their coarser meshes.
    pub fn with_levels(&self) -> usize {
        self.meshes.iter().filter(|m| m.levels[1].is_some()).count()
    }

    /// The bytes the batches hold in GPU buffers when all of them are drawn: every region's
    /// placements and every mesh at every level it has.
    pub fn gpu_bytes(&self) -> usize {
        let placements: usize = self
            .chunks
            .iter()
            .map(|c| c.instances.len() * std::mem::size_of::<BatchInstance>())
            .sum();
        let meshes: usize = self
            .meshes
            .iter()
            .flat_map(|m| m.levels.iter().flatten())
            .map(|d| {
                d.vertices.len() * std::mem::size_of::<BatchVertex>()
                    + d.indices.len() * std::mem::size_of::<u32>()
            })
            .sum();
        placements + meshes
    }

    /// How many meshes the batches draw from.
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// Brings the batches up to the scene. `true` when what is drawn changed.
    pub fn sync(&mut self, input: BatchInput) -> bool {
        let cache = input.cache;
        let on = input.allowed && (cache.parts.len() > BATCH_FROM || !cache.groups.is_empty());
        let key = Key {
            shape: cache.parts.shape(),
            parts: cache.parts.version(),
            props: cache.props.version(),
            generation: cache.generation,
            preview: cache.preview_generation,
            editing: input.over.editing,
            ghosts: (
                input.ghosts.parts.clone(),
                input
                    .ghosts
                    .alpha
                    .iter()
                    .map(|(p, a)| (*p, a.to_bits()))
                    .collect(),
            ),
            excluded: input.excluded.to_vec(),
            groups: cache.groups_version,
            on,
        };
        let mut changed = false;
        // Parts placed again where they stand (an instance moved) and nothing else: their
        // regions' placements are made again, the batches stay.
        if let Some(old) = self.key.as_ref()
            && *old != key
            && !self.chunks.is_empty()
            && (Key {
                parts: key.parts,
                generation: key.generation,
                ..old.clone()
            }) == key
            && let Some(ids) = cache.placed_since(old.generation)
        {
            let mut dirty: HashSet<u32> = HashSet::new();
            for id in &ids {
                match cache.place_of(*id).and_then(|at| self.chunk_of.get(at)) {
                    Some(c) if *c != u32::MAX => {
                        dirty.insert(*c);
                    }
                    _ => {}
                }
            }
            for c in dirty {
                self.place_chunk(c as usize, cache);
                changed = true;
            }
            self.key = Some(key.clone());
        }
        if self.key.as_ref() != Some(&key) {
            let had = !self.chunks.is_empty() || !self.group_chunks.is_empty();
            self.mark(input.shaded, input.selected, input.hovered, input.pointed);
            self.marked_at = Some((input.marks, input.shaded));
            self.moved.clone_from(&cache.moved);
            self.apart.clone_from(input.apart);
            self.rebuild(&input, on);
            self.key = Some(key);
            if had || !self.chunks.is_empty() || !self.group_chunks.is_empty() {
                self.drawn_version += 1;
                changed = true;
            }
        } else if !self.chunks.is_empty() || !self.group_chunks.is_empty() {
            // The parts whose placement, selection or drawing apart changed: their regions'
            // placements are made again.
            let mut dirty: HashSet<u32> = HashSet::new();
            let touch = |dirty: &mut HashSet<u32>, chunk_of: &[u32], id: &PartId| {
                if let Some(c) = cache
                    .place_of(*id)
                    .and_then(|at| chunk_of.get(at))
                    .filter(|c| **c != u32::MAX)
                {
                    dirty.insert(*c);
                }
            };
            if self.moved != cache.moved {
                for (id, m) in &cache.moved {
                    if self.moved.get(id) != Some(m) {
                        touch(&mut dirty, &self.chunk_of, id);
                    }
                }
                for id in self.moved.keys() {
                    if !cache.moved.contains_key(id) {
                        touch(&mut dirty, &self.chunk_of, id);
                    }
                }
                self.moved.clone_from(&cache.moved);
            }
            // (Only when what is marked may have changed: the sets are not compared on
            // every frame.)
            if self.marked_at != Some((input.marks, input.shaded)) {
                self.marked_at = Some((input.marks, input.shaded));
                let groups_too =
                    match self.mark(input.shaded, input.selected, input.hovered, input.pointed) {
                        Remark::All => {
                            dirty.extend(0..self.chunks.len() as u32);
                            true
                        }
                        Remark::Parts(ids) => {
                            for id in &ids {
                                touch(&mut dirty, &self.chunk_of, id);
                            }
                            // (A whole top-level instance, a group's placement: `PartId(top, 0)`.)
                            ids.iter()
                                .any(|id| id.index == 0 && cache.place_of(*id).is_none())
                        }
                    };
                if groups_too && !self.group_chunks.is_empty() {
                    for c in 0..self.group_chunks.len() {
                        self.place_group_chunk(c, cache);
                    }
                    changed = true;
                }
                if self.apart != *input.apart {
                    for id in self.apart.symmetric_difference(input.apart) {
                        touch(&mut dirty, &self.chunk_of, id);
                    }
                    self.apart.clone_from(input.apart);
                    self.drawn_version += 1;
                }
            }
            if !dirty.is_empty() {
                for c in dirty {
                    self.place_chunk(c as usize, cache);
                }
                changed = true;
            }
        }
        // A group's placements expanded or put back: their regions are placed again.
        if !self.group_chunks.is_empty() && self.apart_seen.0 != cache.apart_version {
            let mut dirty: HashSet<u32> = HashSet::new();
            for (g, now) in cache.group_apart.iter().enumerate() {
                let was = self.apart_seen.1.get(g);
                for p in now.symmetric_difference(was.unwrap_or(&HashSet::new())) {
                    if let Some(c) = self.place_chunk.get(g).and_then(|pc| pc.get(*p as usize)) {
                        dirty.insert(*c);
                    }
                }
            }
            self.apart_seen = (cache.apart_version, cache.group_apart.clone());
            for c in dirty {
                self.place_group_chunk(c as usize, cache);
                changed = true;
            }
        }
        if changed {
            self.publish();
        }
        changed
    }

    /// Makes the batches again: which parts, of which meshes, in which regions.
    fn rebuild(&mut self, input: &BatchInput, on: bool) {
        let cache = input.cache;
        let mut old: HashMap<MeshKey, BatchMesh> =
            self.meshes.drain(..).map(|m| (m.key, m)).collect();
        self.chunks.clear();
        self.chunk_of.clear();
        self.unbatched.clear();
        self.group_chunks.clear();
        self.group_meshes.clear();
        self.place_chunk.clear();
        if !on {
            return;
        }
        self.rebuild_groups(cache, &mut old);
        // (The parts' own meshes come after the groups'.)
        let first = self.meshes.len();
        // The groups' meshes by their seed: a part of a group's placement that has parts of
        // its own (the robot under the pointer of a grid of them) is drawn with its group's
        // mesh, which has its coarser levels already, rather than with one made anew (drawn
        // as boxes, as the scene is over its budget, until its levels came, one by one).
        let mut by_seed: HashMap<usize, Vec<u32>> = HashMap::new();
        for (m, mesh) in self.meshes.iter().enumerate() {
            by_seed
                .entry(Arc::as_ptr(&mesh.seed) as usize)
                .or_default()
                .push(m as u32);
        }
        self.chunk_of.resize(cache.parts.len(), u32::MAX);
        let ghosts = input.ghosts;
        let no_ghosts = ghosts.parts.is_empty() && ghosts.alpha.is_empty();
        // The meshes by key (`None`: a look that isn't drawn in a batch, a see-through one),
        // and each one's parts with their boxes.
        let mut keys: HashMap<MeshKey, Option<u32>> = HashMap::new();
        let mut members: Vec<Vec<(u32, Vec3, Vec3)>> = vec![Vec::new(); first];
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for (i, part) in cache.parts.iter().enumerate() {
            let Some((seed, _)) = part.solid.placement() else {
                continue;
            };
            if part.kind == cadrs_core::parts::PartKind::Surface
                || cache.is_hidden(part.id)
                || input.excluded.contains(&part.id)
                || input.over.previews(part)
                || crate::assembly::standard::is_ghost(part.id)
            {
                continue;
            }
            let ptr = Arc::as_ptr(seed) as usize;
            let plain = cache.plain_look(part) && (no_ghosts || !ghosts.faded(part.id));
            let (key, bases) = if plain {
                ((ptr, Look::Seed(part.palette), 0), None)
            } else {
                let bases = crate::parts::ghosted_bases(cache, input.over, ghosts, part);
                let mut h = 0xcbf2_9ce4_8422_2325u64;
                for b in &bases {
                    for v in [b.rgb[0], b.rgb[1], b.rgb[2], b.alpha] {
                        h = (h ^ v.to_bits() as u64).wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                ((ptr, Look::Own(h), 0), Some(bases))
            };
            let shared = by_seed.get(&ptr).and_then(|ms| {
                let bases = bases.clone().unwrap_or_else(|| {
                    crate::parts::ghosted_bases(cache, input.over, ghosts, part)
                });
                ms.iter()
                    .copied()
                    .find(|m| self.meshes[*m as usize].bases == bases)
            });
            let mesh = match shared.map(Some).or_else(|| keys.get(&key).copied()) {
                Some(m) => m,
                None => {
                    let bases = bases.unwrap_or_else(|| {
                        crate::parts::ghosted_bases(cache, input.over, ghosts, part)
                    });
                    let m = if bases.iter().any(|b| b.alpha < 1.0) {
                        None
                    } else {
                        let kept = old
                            .remove(&key)
                            .filter(|m| Arc::ptr_eq(&m.seed, seed) && m.bases == bases);
                        self.meshes.push(match kept {
                            Some(m) => m,
                            None => new_mesh(key, seed, bases, None),
                        });
                        members.push(Vec::new());
                        Some(self.meshes.len() as u32 - 1)
                    };
                    keys.insert(key, m);
                    m
                }
            };
            let Some(mesh) = mesh else { continue };
            let Some((a, b)) = part.solid.pick_bounds() else {
                continue;
            };
            let (a, b) = (
                Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32),
                Vec3::new(b[0] as f32, b[1] as f32, b[2] as f32),
            );
            lo = lo.min(a);
            hi = hi.max(b);
            members[mesh as usize].push((i as u32, a, b));
        }
        // Each mesh's parts along a curve through space (their boxes' middles, Morton
        // order), cut into regions: the parts of a region are near each other.
        let size = (hi - lo).max(Vec3::splat(1e-3));
        for (mesh, mut parts) in members.into_iter().enumerate() {
            if parts.is_empty() {
                continue;
            }
            parts.sort_by_cached_key(|(_, a, b)| {
                let t = ((*a + *b) * 0.5 - lo) / size;
                morton(t)
            });
            for run in parts.chunks(CHUNK) {
                let c = self.chunks.len() as u32;
                for (i, _, _) in run {
                    self.chunk_of[*i as usize] = c;
                }
                self.chunks.push(Chunk {
                    uid: 0,
                    mesh: mesh as u32,
                    parts: run.iter().map(|(i, _, _)| *i).collect(),
                    lo: Vec3::ZERO,
                    hi: Vec3::ZERO,
                    instances: Arc::default(),
                });
                self.place_chunk(c as usize, cache);
            }
        }
        let unheld = || {
            self.chunk_of
                .iter()
                .enumerate()
                .filter(|(_, c)| **c == u32::MAX)
        };
        self.unbatched = if cache.nothing_hidden() {
            unheld().map(|(i, _)| i as u32).collect()
        } else {
            unheld()
                .filter(|(i, _)| cache.parts.get(*i).is_some_and(|p| !cache.is_hidden(p.id)))
                .map(|(i, _)| i as u32)
                .collect()
        };
    }

    /// The groups' meshes and regions ([`crate::parts::DrawGroup`]): a mesh for each of a
    /// group's parts, moved into its subassembly's frame, and its placements cut into about
    /// [`GROUP_REGIONS`] regions of placements near each other, each drawn once for every
    /// part.
    fn rebuild_groups(&mut self, cache: &PartCache, old: &mut HashMap<MeshKey, BatchMesh>) {
        self.apart_seen = (cache.apart_version, cache.group_apart.clone());
        for (gi, g) in cache.groups.iter().enumerate() {
            let mut meshes = Vec::with_capacity(g.parts.len());
            for part in g.parts.iter() {
                let props = g.props.iter().find(|p| p.part == part.id);
                let Some((seed, offset)) = part.solid.placement() else {
                    meshes.push(u32::MAX);
                    continue;
                };
                if part.kind == cadrs_core::parts::PartKind::Surface
                    || props.is_some_and(|p| p.hidden)
                {
                    meshes.push(u32::MAX);
                    continue;
                }
                let bases = crate::parts::face_bases(part, &g.props, &cache.appearances);
                if bases.iter().any(|b| b.alpha < 1.0) {
                    meshes.push(u32::MAX);
                    continue;
                }
                let mut h = 0xcbf2_9ce4_8422_2325u64;
                for b in &bases {
                    for v in [b.rgb[0], b.rgb[1], b.rgb[2], b.alpha] {
                        h = (h ^ v.to_bits() as u64).wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                let key = (Arc::as_ptr(seed) as usize, Look::Own(h), pose_key(offset));
                let kept = old
                    .remove(&key)
                    .filter(|m| Arc::ptr_eq(&m.seed, seed) && m.bases == bases);
                self.meshes.push(match kept {
                    Some(m) => m,
                    None => new_mesh(key, seed, bases, Some(*offset)),
                });
                meshes.push(self.meshes.len() as u32 - 1);
            }
            self.group_meshes.push(meshes);
            // The placements along a curve through space, cut into regions.
            let mut at: Vec<(u32, Vec3)> = g
                .places
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let t = p.pose.translation;
                    (i as u32, Vec3::new(t[0] as f32, t[1] as f32, t[2] as f32))
                })
                .collect();
            let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
            for (_, p) in &at {
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            let size = (hi - lo).max(Vec3::splat(1e-3));
            at.sort_by_cached_key(|(_, p)| morton((*p - lo) / size));
            let mut chunk_of = vec![u32::MAX; g.places.len()];
            // (Regions small enough that the near ones keep their detail while the far
            // ones give way, and few enough to go through every frame: about
            // GROUP_REGIONS of them.)
            let per = g
                .places
                .len()
                .div_ceil(GROUP_REGIONS)
                .max(GROUP_CHUNK_LEAST);
            for run in at.chunks(per) {
                let c = self.group_chunks.len() as u32;
                for (i, _) in run {
                    chunk_of[*i as usize] = c;
                }
                self.group_chunks.push(GroupChunk {
                    uid: 0,
                    group: gi as u32,
                    places: run.iter().map(|(i, _)| *i).collect(),
                    lo: Vec3::ZERO,
                    hi: Vec3::ZERO,
                    instances: Arc::default(),
                });
                self.place_group_chunk(c as usize, cache);
            }
            self.place_chunk.push(chunk_of);
        }
    }

    /// A group's region: its placements (but those drawn as parts of their own, or hidden)
    /// and its box.
    fn place_group_chunk(&mut self, at: usize, cache: &PartCache) {
        let Some(chunk) = self.group_chunks.get_mut(at) else {
            return;
        };
        let Some(g) = cache.groups.get(chunk.group as usize) else {
            return;
        };
        let apart = cache.group_apart.get(chunk.group as usize);
        let selected = &self.selected;
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let mut instances = Vec::with_capacity(chunk.places.len());
        for i in &chunk.places {
            let Some(p) = g.places.get(*i as usize) else {
                continue;
            };
            if p.hidden || apart.is_some_and(|a| a.contains(i)) {
                continue;
            }
            if let Some((a, b)) = g.place_bounds(*i as usize) {
                lo = lo.min(Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32));
                hi = hi.max(Vec3::new(b[0] as f32, b[1] as f32, b[2] as f32));
            }
            let top = PartId::new(cadrs_core::FeatureId(p.top().0), 0);
            let on = selected.all || selected.parts.contains(&top);
            instances.push(BatchInstance::marked(
                &crate::parts::pose_matrix(&p.pose),
                on,
                false,
            ));
        }
        chunk.lo = lo;
        chunk.hi = hi;
        chunk.instances = Arc::new(instances);
        chunk.uid = next_uid();
    }

    /// A region's placements and box, from its parts as they are placed, moved and selected
    /// now.
    fn place_chunk(&mut self, at: usize, cache: &PartCache) {
        let marks = Marks {
            selected: &self.selected,
            hovered: &self.hovered,
            pointed: &self.pointed,
            by_batch: self.by_batch,
        };
        let Some(chunk) = self.chunks.get_mut(at) else {
            return;
        };
        let (across, offset) = self
            .meshes
            .get(chunk.mesh as usize)
            .map_or((0.0, None), |m| (m.across, m.offset));
        // (A group's mesh is where its part is in the subassembly: moved back first.)
        let back = offset.map(|o| crate::parts::pose_matrix(&o.inverse()));
        let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let mut instances = Vec::with_capacity(chunk.parts.len());
        for i in &chunk.parts {
            let Some(part) = cache.parts.get(*i as usize) else {
                continue;
            };
            let Some((_, pose)) = part.solid.placement() else {
                continue;
            };
            let moved = self.moved.get(&part.id);
            if let Some((a, b)) = part.solid.pick_bounds() {
                let (a, b) = (
                    Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32),
                    Vec3::new(b[0] as f32, b[1] as f32, b[2] as f32),
                );
                match moved {
                    None => {
                        lo = lo.min(a);
                        hi = hi.max(b);
                    }
                    Some(m) => {
                        for k in 0..8 {
                            let p = m.transform_point3(Vec3::new(
                                if k & 1 == 0 { a.x } else { b.x },
                                if k & 2 == 0 { a.y } else { b.y },
                                if k & 4 == 0 { a.z } else { b.z },
                            ));
                            lo = lo.min(p);
                            hi = hi.max(p);
                        }
                    }
                }
            }
            if self.apart.contains(&part.id) {
                continue;
            }
            let mut m = match moved {
                Some(m) => *m * crate::parts::pose_matrix(pose),
                None => crate::parts::pose_matrix(pose),
            };
            if let Some(b) = back {
                m *= b;
            }
            instances.push(marks.instance(&m, part.id, across));
        }
        chunk.lo = lo;
        chunk.hi = hi;
        chunk.instances = Arc::new(instances);
        chunk.uid = next_uid();
    }

    /// The scene as it is now, for the render world.
    fn publish(&mut self) {
        self.scene = Arc::new(BatchScene {
            meshes: self
                .meshes
                .iter()
                .map(|m| SceneMesh {
                    uid: m.uid,
                    across: m.across,
                    levels: m.levels.clone(),
                    edges: m.edges.clone(),
                })
                .collect(),
            chunks: self
                .chunks
                .iter()
                .map(|c| SceneChunk {
                    uid: c.uid,
                    mesh: c.mesh,
                    lo: c.lo,
                    hi: c.hi,
                    instances: c.instances.clone(),
                })
                .chain(self.group_chunks.iter().flat_map(|c| {
                    // (Each of the group's parts drawn from the region's one list.)
                    let meshes = self
                        .group_meshes
                        .get(c.group as usize)
                        .map_or(&[][..], |m| m.as_slice());
                    meshes
                        .iter()
                        .filter(|m| **m != u32::MAX && !c.instances.is_empty())
                        .map(|m| SceneChunk {
                            uid: c.uid,
                            mesh: *m,
                            lo: c.lo,
                            hi: c.hi,
                            instances: c.instances.clone(),
                        })
                }))
                .collect(),
        });
    }

    /// Asks the kernel for the coarser meshes of the seeds that have none yet (a few at a
    /// time), and takes those that came. `source` says which Part Studio's part a seed is
    /// (its features and the part), `None` for one with no exact geometry to mesh again.
    pub fn levels(
        &mut self,
        source: impl Fn(&Arc<Solid>) -> Option<(Vec<cadrs_core::Feature>, PartId)>,
    ) -> bool {
        // (None are needed while every part is drawn in full.)
        if self.setting == DisplaySetting::Fixed(DisplayQuality::Full) {
            return false;
        }
        let mut pending = self
            .meshes
            .iter()
            .filter(|m| matches!(m.asked, Asked::Pending(_)))
            .count();
        let mut changed = false;
        for m in &mut self.meshes {
            match &m.asked {
                Asked::Done => {}
                Asked::No => {
                    if pending >= 2 {
                        continue;
                    }
                    m.asked = match source(&m.seed) {
                        Some((features, part)) => {
                            pending += 1;
                            Asked::Pending(cadrs_core::rebuild::request_display_levels(
                                features, part,
                            ))
                        }
                        None => Asked::Done,
                    };
                }
                Asked::Pending(job) => {
                    let Some(got) = job.poll() else { continue };
                    if let Some(solids) = got.filter(|s| s.len() == DisplayQuality::COARSER.len()) {
                        for (q, solid) in DisplayQuality::COARSER.into_iter().zip(&solids) {
                            let bases = level_bases(solid, &m.seed, &m.bases);
                            let mesh = match &m.offset {
                                Some(o) => {
                                    mesh_data(&Solid::placed(&Arc::new(solid.clone()), o), &bases)
                                }
                                None => mesh_data(solid, &bases),
                            };
                            m.levels[DisplayLevel::Mesh(q).index()] = Some(Arc::new(mesh));
                        }
                        m.uid = next_uid();
                        changed = true;
                    }
                    m.asked = Asked::Done;
                }
            }
        }
        if changed {
            self.publish();
        }
        changed
    }

    /// How far the coarser meshes ([`Self::levels`]) are: (meshes done, meshes), while some
    /// are still to come; `None` when there are none to make.
    pub fn meshing(&self) -> Option<(usize, usize)> {
        if self.setting == DisplaySetting::Fixed(DisplayQuality::Full) {
            return None;
        }
        let done = self
            .meshes
            .iter()
            .filter(|m| matches!(m.asked, Asked::Done))
            .count();
        (done < self.meshes.len()).then_some((done, self.meshes.len()))
    }

    /// Takes the frame's time, for the view's frame rate ([`Governor`]): only while there
    /// is something to draw coarser.
    pub fn frame(&mut self, ms: f32) {
        self.frame_ms = ms;
        if (self.chunks.is_empty() && self.group_chunks.is_empty())
            || self.setting != DisplaySetting::Automatic
        {
            self.governor = Governor::default();
        } else {
            self.governor.frame(ms);
        }
    }

    /// How long the last frame took (ms).
    pub fn frame_ms(&self) -> f32 {
        self.frame_ms
    }

    pub fn set_params(&mut self, params: BatchParams) {
        self.params = params;
    }

    pub fn set_setting(&mut self, setting: DisplaySetting) {
        if self.setting != setting {
            self.setting = setting;
            self.governor = Governor::default();
        }
    }
}

fn new_mesh(
    key: MeshKey,
    seed: &Arc<Solid>,
    bases: Vec<FaceBase>,
    offset: Option<cadrs_core::assembly::Pose>,
) -> BatchMesh {
    // (A group's part: its meshes where it is in its subassembly.)
    let moved = offset.map(|o| Arc::new(Solid::placed(seed, &o)));
    let shape: &Arc<Solid> = moved.as_ref().unwrap_or(seed);
    let (lo, hi) = shape.bounds().map_or((Vec3::ZERO, Vec3::ZERO), |(a, b)| {
        (
            Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32),
            Vec3::new(b[0] as f32, b[1] as f32, b[2] as f32),
        )
    });
    let mut levels: [Option<Arc<MeshData>>; 5] = Default::default();
    levels[DisplayLevel::Box.index()] = Some(Arc::new(box_data(lo, hi, main_base(shape, &bases))));
    levels[DisplayLevel::Mesh(DisplayQuality::Full).index()] =
        Some(Arc::new(mesh_data(shape, &bases)));
    let across = (hi - lo).length();
    let mut edges = edge_data(shape, (across * 5e-4).min(EDGE_TOLERANCE_MM));
    // (A group's parts share their placements: each its own size, for its edges.)
    if offset.is_some() {
        for v in &mut edges.vertices {
            v.corner[2] = across;
        }
    }
    BatchMesh {
        key,
        seed: seed.clone(),
        offset,
        bases,
        uid: next_uid(),
        across,
        levels,
        // (Edges within a two-thousandth of the part's size, a pixel when it fills the view,
        // and of a hundredth of a millimetre: a large part's small holes stay round, and its
        // strokes on the rims its mesh shows.)
        edges: Arc::new(edges),
        asked: Asked::No,
    }
}

/// A point of the unit cube along the Morton curve (ten bits an axis).
fn morton(t: Vec3) -> u32 {
    let spread = |v: f32| {
        let mut x = (v.clamp(0.0, 1.0) * 1023.0) as u32;
        x = (x | (x << 16)) & 0x0300_00FF;
        x = (x | (x << 8)) & 0x0300_F00F;
        x = (x | (x << 4)) & 0x030C_30C3;
        x = (x | (x << 2)) & 0x0924_9249;
        x
    };
    spread(t.x) | (spread(t.y) << 1) | (spread(t.z) << 2)
}

/// The main 3D view, as the batches are culled and levelled for it: from its camera.
pub fn main_view(world: &mut World) -> Option<BatchView> {
    let mut q =
        world.query_filtered::<(&Camera, &GlobalTransform), With<crate::viewport::MainCamera>>();
    let (camera, at) = q.iter(world).next()?;
    let width = camera.physical_viewport_size()?.x as f32;
    let v = BatchView::new(at.to_matrix(), camera.clip_from_view(), width);
    Some(v)
}

/// The parts selected as wholes ([`crate::viewport::Pick::Part`], an open composite part's
/// members, a subassembly instance's parts, or all under the assembly's root row): what the
/// part meshes and the batches colour as selected.
pub fn selected_parts(cache: &PartCache, selection: &crate::viewport::Selection) -> SelectedParts {
    use crate::viewport::Pick;
    if cache.assembly.is_some() && selection.contains(Pick::Assembly) {
        // The assembly's root row: every instance (P3B.1).
        return SelectedParts {
            all: true,
            parts: HashSet::new(),
        };
    }
    let mut out: HashSet<PartId> = selection
        .0
        .iter()
        .filter_map(|p| match p {
            Pick::Part(id) => Some(*id),
            _ => None,
        })
        .collect();
    if out.is_empty() {
        return SelectedParts::default();
    }
    // An open composite part selected: its members.
    let members: Vec<PartId> = cache
        .composites
        .iter()
        .filter(|c| !c.closed && out.contains(&c.part))
        .flat_map(|c| c.members.iter().copied())
        .collect();
    out.extend(members);
    // P3B.4: a subassembly instance's row selects all of its parts (`PartId(instance, k)`,
    // k from 1; a part instance has only its part 0).
    if cache.assembly.is_some() {
        let whole: HashSet<cadrs_core::FeatureId> = out
            .iter()
            .filter(|p| p.index == 0 && cache.last_part_index(p.feature) > 0)
            .map(|p| p.feature)
            .collect();
        if !whole.is_empty() {
            out.extend(
                cache
                    .parts
                    .iter()
                    .filter(|p| p.id.index > 0 && whole.contains(&p.id.feature))
                    .map(|p| p.id),
            );
        }
    }
    SelectedParts {
        all: false,
        parts: out,
    }
}

pub struct PartBatchesPlugin;

impl Plugin for PartBatchesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PartBatches>()
            .add_plugins(render::PartBatchRenderPlugin);
    }
}

/// Keeps [`PartBatches`] with the scene: run before the part meshes are made (they leave out
/// what is drawn here).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_batches(
    cache: Res<PartCache>,
    over: Res<crate::parts::PartOverride>,
    ghosts: Res<crate::parts::PartGhosts>,
    view: Res<crate::viewport::ViewportView>,
    section: Res<crate::section_view::SectionClip>,
    (selection, faces, highlight, hover_parts): (
        Res<crate::viewport::Selection>,
        Res<crate::parts::FaceSelection>,
        Res<crate::viewport::PlaneHighlight>,
        Res<crate::parts::HoverParts>,
    ),
    (analysis, edges_only, kind, setting): (
        Res<crate::analysis::ShadingAnalysis>,
        Res<crate::parts::EdgesOnly>,
        Res<crate::viewport::ActiveKind>,
        Option<Res<crate::preferences_ui::LocalPreferences>>,
    ),
    asm: Option<Res<crate::assembly::AssemblyParts>>,
    time: Res<Time<Real>>,
    mut batches: ResMut<PartBatches>,
    mut last: Local<Option<(SelectedParts, HashSet<PartId>)>>,
    mut hovered: Local<HashSet<PartId>>,
    mut pointed: Local<HashSet<PartId>>,
    mut marks: Local<u64>,
) {
    let batches = batches.bypass_change_detection();
    // (Preferences › Interface › Display quality.)
    batches
        .set_setting(setting.map_or(DisplaySetting::Automatic, |p| p.0.display_quality.setting()));
    // (A scene that isn't big has nothing here, and nothing to keep.)
    if cache.parts.len() <= BATCH_FROM && cache.groups.is_empty() && batches.key.is_none() {
        return;
    }
    let mode = view.view.render;
    let modeling = matches!(
        *kind,
        crate::viewport::ActiveKind::PartStudio | crate::viewport::ActiveKind::Assembly
    );
    let (analysis_v, _) = analysis.uniforms();
    let allowed = !mode.translucent()
        && analysis_v.x == 0.0
        && !edges_only.0
        && crate::debug_tools::batches();
    let excluded: &[PartId] = if section.plane.is_some() {
        &section.excluded
    } else {
        &[]
    };
    // The selection and the picked faces are read again only when they or the parts changed.
    if last.is_none() || selection.is_changed() || faces.is_changed() || cache.is_changed() {
        *last = Some((
            selected_parts(&cache, &selection),
            faces.0.iter().filter_map(|p| p.part()).collect(),
        ));
        *marks += 1;
    }
    let Some((selected, apart)) = last.as_ref() else {
        return;
    };
    // The instances tinted as hovered (in an assembly; none are in a Part Studio).
    if highlight.is_changed()
        || hover_parts.is_changed()
        || selection.is_changed()
        || cache.is_changed()
    {
        let now: HashSet<PartId> = if cache.assembly.is_some() {
            crate::parts::hover_tinted(&cache, &highlight, &hover_parts, &selection)
                .into_iter()
                .filter_map(|at| cache.parts.get(at).map(|p| p.id))
                .collect()
        } else {
            HashSet::new()
        };
        if *hovered != now {
            *hovered = now;
            *marks += 1;
        }
        // Those under the pointer, in any tab and selected or not: the lines' to outline.
        let now: HashSet<PartId> = [highlight.viewport, highlight.list]
            .into_iter()
            .flatten()
            .filter_map(|p| match p {
                crate::viewport::Pick::Part(id) => Some(id),
                _ => None,
            })
            .chain(hover_parts.0.iter().copied())
            .chain(hover_parts.1.iter().copied())
            .collect();
        if *pointed != now {
            *pointed = now;
            *marks += 1;
        }
    }
    batches.sync(BatchInput {
        cache: &cache,
        over: &over,
        ghosts: &ghosts,
        excluded,
        allowed,
        apart,
        selected,
        hovered: &hovered,
        pointed: &pointed,
        shaded: mode.shaded(),
        marks: *marks,
    });
    let cut = section.plane.filter(|_| modeling);
    let outline = |c: Color| {
        let c = c.to_srgba();
        Vec4::new(c.red, c.green, c.blue, OUTLINE_WIDTH_PX)
    };
    batches.set_params(BatchParams {
        clip: cut.map_or([Vec4::ZERO; crate::section_view::MAX_PLANES], |c| {
            c.uniforms()
        }),
        style: Vec4::new(
            if mode.shaded() { 0.0 } else { 1.0 },
            1.0,
            if cadrs_ui::dark_in_force() { 0.27 } else { 1.0 },
            // (Not the hidden-line modes: there the edges are all there is to see of a
            // part, every part keeps them and its outlines, and `draw_part_edges` draws them.)
            if mode.edges() && mode.shaded() {
                1.0
            } else {
                0.0
            },
        ),
        // As the part edges are drawn (`crate::parts::draw_part_edges`): near black; in the
        // hidden-line modes, where they lie on the viewport's grey, light in a dark scheme.
        edge: {
            let c = if mode.shaded() {
                Color::srgb_u8(0x14, 0x14, 0x14)
            } else {
                cadrs_ui::by_scheme(
                    Color::srgb_u8(0x14, 0x14, 0x14),
                    Color::srgb_u8(0xd6, 0xd9, 0xde),
                )
            }
            .to_srgba();
            Vec4::new(c.red, c.green, c.blue, EDGE_WIDTH_PX)
        },
        selected_edge: outline(crate::parts::SELECTED_PART_EDGE),
        hover_edge: outline(crate::parts::HOVER),
        // (Worked out from what is marked: `PartBatches::params`.)
        marks: Vec4::ZERO,
    });
    batches.frame(time.delta_secs() * 1000.0);
    if !batches.chunks.is_empty() || !batches.group_chunks.is_empty() {
        batches.levels(|seed| asm.as_ref().and_then(|a| a.source_of(seed)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh(across: f32, levels: [bool; 5]) -> SceneMesh {
        SceneMesh {
            uid: next_uid(),
            across,
            levels: levels.map(|has| {
                has.then(|| Arc::new(box_data(Vec3::ZERO, Vec3::ONE, FaceBase::default())))
            }),
            edges: Arc::default(),
        }
    }

    fn chunk(mesh: u32, lo: Vec3, hi: Vec3, n: usize) -> SceneChunk {
        SceneChunk {
            uid: next_uid(),
            mesh,
            lo,
            hi,
            instances: Arc::new(vec![BatchInstance::new(&Mat4::IDENTITY, false); n]),
        }
    }

    /// An orthographic view down −Z, `px_per_mm` pixels a millimetre, 1000 px wide.
    fn ortho(px_per_mm: f32, at: Vec3) -> BatchView {
        let half = 500.0 / px_per_mm;
        // (Right-handed, depth 0 to 1, 0.1 to 10,000 mm.)
        let depth = 10_000.0 - 0.1;
        let proj = Mat4::from_cols(
            Vec4::new(1.0 / half, 0.0, 0.0, 0.0),
            Vec4::new(0.0, 1.0 / half, 0.0, 0.0),
            Vec4::new(0.0, 0.0, -1.0 / depth, 0.0),
            Vec4::new(0.0, 0.0, -0.1 / depth, 1.0),
        );
        BatchView::new(Mat4::from_translation(at), proj, 1000.0)
    }

    fn perspective(at: Vec3) -> BatchView {
        // (Right-handed, reversed and without a far plane: a field of view of 1 rad.)
        let f = 1.0 / (0.5f32).tan();
        let proj = Mat4::from_cols(
            Vec4::new(f, 0.0, 0.0, 0.0),
            Vec4::new(0.0, f, 0.0, 0.0),
            Vec4::new(0.0, 0.0, 0.0, -1.0),
            Vec4::new(0.0, 0.0, 0.1, 0.0),
        );
        BatchView::new(Mat4::from_translation(at), proj, 1000.0)
    }

    /// A mesh whose seed has `pieces` pieces of edge.
    fn edged(across: f32, pieces: usize) -> SceneMesh {
        // (A zigzag: no point of it is on the line through its neighbours.)
        let line: Vec<Vec3> = (0..=pieces)
            .map(|i| Vec3::new(i as f32, (i % 2) as f32, 0.0))
            .collect();
        SceneMesh {
            edges: Arc::new(edge_strokes(std::iter::once(line), 1e-3)),
            ..mesh(across, [true; 5])
        }
    }

    #[test]
    fn an_edge_is_a_stroke_a_piece_of_two_triangles() {
        // An L of two straight runs, the first with a point on the way that says nothing.
        let line = vec![
            Vec3::ZERO,
            Vec3::new(5.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(10.0, 4.0, 0.0),
        ];
        let e = edge_strokes(std::iter::once(line), 1e-3);
        assert_eq!(e.pieces(), 2);
        assert_eq!(e.vertices.len(), 12);
        assert_eq!(std::mem::size_of::<EdgeVertex>(), 36);
        // Each piece: its two ends on every corner, and the four corners of a quad (both
        // ends, both sides) over its two triangles.
        for (piece, (a, b)) in e.vertices.chunks(6).zip([
            (Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0)),
            (Vec3::new(10.0, 0.0, 0.0), Vec3::new(10.0, 4.0, 0.0)),
        ]) {
            let mut corners: Vec<[i32; 2]> = Vec::new();
            for v in piece {
                assert_eq!((Vec3::from(v.a), Vec3::from(v.b)), (a, b));
                corners.push([v.corner[0] as i32, v.corner[1] as i32]);
            }
            corners.sort_unstable();
            corners.dedup();
            assert_eq!(corners, vec![[0, -1], [0, 1], [1, -1], [1, 1]]);
        }
    }

    #[test]
    fn edges_are_drawn_of_the_parts_large_enough_on_screen() {
        let size = Vec3::splat(10.0);
        let scene = BatchScene {
            meshes: vec![edged(size.length(), 12)],
            chunks: vec![chunk(
                0,
                Vec3::new(-5.0, -5.0, -105.0),
                Vec3::new(5.0, 5.0, -95.0),
                8,
            )],
        };
        let at = Vec3::ZERO;
        let min = crate::parts::EDGE_MIN_PX;
        // 17 mm across at 4 px a millimetre: edges. At a third of a pixel a millimetre
        // (under 6 px across): none, and the part is still drawn.
        let (near, rule) = scene.draws_edged(&ortho(4.0, at), DisplaySetting::Automatic, 1.0);
        assert_eq!(near.len(), 1);
        assert!(near[0].edges);
        assert_eq!(scene.edge_pieces(&near), 12 * 8);
        // All of a part's edges show at the size the part edges of a small scene need,
        // none a quarter under it, some between; the budget has no say in a view inside it.
        assert_eq!((rule.full, rule.begin), (min, min / EDGE_FADE));
        assert_eq!(rule.shows(min), 1.0);
        assert_eq!(rule.shows(min / EDGE_FADE), 0.0);
        let between = rule.shows(min * 0.9);
        assert!(between > 0.0 && between < 1.0, "{between}");
        assert_eq!(rule.shows(1000.0), 1.0);
        let far = scene.draws(&ortho(0.3, at), DisplaySetting::Automatic, 1.0);
        assert_eq!(far.len(), 1);
        assert!(!far[0].edges);
        assert_eq!(scene.edge_pieces(&far), 0);
        // A view drawn coarser to keep up asks for a larger part: 17 px across has its
        // edges at rest, and not at three times coarser.
        assert!(scene.draws(&ortho(1.0, at), DisplaySetting::Automatic, 1.0)[0].edges);
        let (slow, rule) = scene.draws_edged(&ortho(1.0, at), DisplaySetting::Automatic, 3.0);
        assert!(!slow[0].edges);
        assert_eq!(rule.full, 3.0 * min);
        // A seed with no edges (a ball) has none to draw.
        let ball = BatchScene {
            meshes: vec![mesh(size.length(), [true; 5])],
            chunks: scene.chunks.clone(),
        };
        assert!(!ball.draws(&ortho(4.0, at), DisplaySetting::Automatic, 1.0)[0].edges);
    }

    #[test]
    fn over_the_edges_budget_the_largest_parts_keep_theirs() {
        // Two regions of 1024 parts, each with six tenths of the budget in pieces of edge
        // (both are over it, one is under it), one of parts twice the size.
        let each = EDGE_BUDGET * 6 / 10 / 1024 + 1;
        let scene = BatchScene {
            meshes: vec![edged(5.0, each), edged(10.0, each)],
            chunks: vec![
                chunk(
                    0,
                    Vec3::new(-50.0, -5.0, -105.0),
                    Vec3::new(-40.0, 5.0, -95.0),
                    1024,
                ),
                chunk(
                    1,
                    Vec3::new(40.0, -5.0, -105.0),
                    Vec3::new(50.0, 5.0, -95.0),
                    1024,
                ),
            ],
        };
        for setting in [
            DisplaySetting::Automatic,
            DisplaySetting::Fixed(DisplayQuality::Full),
        ] {
            let (draws, rule) = scene.draws_edged(&ortho(4.0, Vec3::ZERO), setting, 1.0);
            assert_eq!(draws.len(), 2);
            assert!(scene.edge_pieces(&draws) <= EDGE_BUDGET);
            let of = |chunk: u32| draws.iter().find(|d| d.chunk == chunk).unwrap().edges;
            assert!(!of(0), "the smaller parts lose their edges first");
            assert!(of(1));
            // Edges begin above the size of the parts that didn't fit (5 mm at 4 px a
            // millimetre): the shader is told, so a part that size has none wherever it
            // is, and one twice the size has all of its own.
            assert!((rule.from - 20.0).abs() < 1e-3, "{rule:?}");
            assert_eq!(rule.shows(20.0), 0.0);
            assert_eq!(rule.shows(40.0), 1.0);
        }
    }

    /// Eight regions of the same parts (10 mm) in a row, 30 mm apart, an eighth of the
    /// edges' budget and a little each.
    fn row_of_regions() -> BatchScene {
        let each = EDGE_BUDGET / 8 / 1024 + 1;
        BatchScene {
            meshes: vec![edged(10.0, each)],
            chunks: (0..8)
                .map(|i| {
                    let x = i as f32 * 30.0;
                    chunk(
                        0,
                        Vec3::new(x, -5.0, -105.0),
                        Vec3::new(x + 10.0, 5.0, -95.0),
                        1024,
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn parts_of_one_size_fade_together_as_fewer_are_in_view() {
        // Seen straight on the parts are all the same size on screen (40 px). Which of
        // them had edges would be a line through the scene that nothing in it explains:
        // they all have them, or all some of them, or none.
        let scene = row_of_regions();
        let seen = |middle: f32| {
            let view = ortho(4.0, Vec3::new(middle, 0.0, 0.0));
            scene.draws_edged(&view, DisplaySetting::Automatic, 1.0)
        };
        // All eight in view, a little over the budget: none.
        let (draws, rule) = seen(110.0);
        assert_eq!(draws.len(), 8);
        assert!(draws.iter().all(|d| !d.edges));
        assert_eq!(rule.shows(40.0), 0.0);
        // Seven: inside it, past three quarters of it: all of them faint, half way.
        let (draws, rule) = seen(80.0);
        assert_eq!(draws.len(), 7);
        assert!(draws.iter().all(|d| d.edges));
        assert!(scene.edge_pieces(&draws) <= EDGE_BUDGET);
        let some = rule.shows(40.0);
        assert!((some - 0.5).abs() < 0.02, "{some}");
        // (The shader's size for a part is this one's to a few millionths: a hair above
        // it is no jump to all of them.)
        assert!((rule.shows(40.001) - some).abs() < 1e-3);
        // Six: three quarters of the budget, all of their edges (to a hundredth).
        let (draws, rule) = seen(50.0);
        assert_eq!(draws.len(), 6);
        assert!(draws.iter().all(|d| d.edges));
        assert!(rule.shows(40.0) > 0.99, "{}", rule.shows(40.0));
        // Zooming in on the seven, the parts grow towards the size that keeps its edges
        // whatever the budget says: that never takes from what the budget leaves them (it
        // did: half their edges at 44 px, a seventh at 47, all at 56).
        let mut last = 0.0;
        for zoom in [4.0, 4.4, 4.75, 5.0] {
            let view = ortho(zoom, Vec3::new(80.0, 0.0, 0.0));
            let (draws, rule) = scene.draws_edged(&view, DisplaySetting::Automatic, 1.0);
            assert_eq!(draws.len(), 7, "{zoom}");
            let shows = rule.shows(10.0 * zoom);
            assert!(
                shows >= last && shows > 0.49,
                "{zoom}: {shows} after {last}"
            );
            last = shows;
        }
        assert_eq!(rule.shows(EDGE_KEEP_PX), 1.0);
    }

    #[test]
    fn what_is_large_on_screen_keeps_its_edges_over_the_budget() {
        // The row from close by: every part is 250 px across, and the two regions in view
        // are well over the budget between them. Neither is left without its edges for
        // that: a view from among the parts would otherwise have no edges at all.
        let scene = BatchScene {
            meshes: vec![edged(10.0, EDGE_BUDGET * 7 / 10 / 1024 + 1)],
            chunks: row_of_regions().chunks,
        };
        let view = ortho(25.0, Vec3::new(110.0, 0.0, 0.0));
        let (draws, rule) = scene.draws_edged(&view, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 2);
        assert!(scene.edge_pieces(&draws) > EDGE_BUDGET);
        assert!(draws.iter().all(|d| d.edges));
        assert_eq!(rule.shows(250.0), 1.0);
        assert_eq!(rule.shows(EDGE_KEEP_PX), 1.0);
        // Smaller parts than that come in under it, as the budget asks.
        assert_eq!(rule.shows(EDGE_KEEP_PX / EDGE_FADE), 0.0);
    }

    #[test]
    fn past_twice_the_budget_the_regions_furthest_from_the_eye_go_without() {
        // Three regions of large parts one behind the other, seen straight on (all the
        // same size on screen, the nearer ones hiding the further), nine tenths of the
        // budget each: the two nearest are drawn with their edges, the third without.
        let scene = BatchScene {
            meshes: vec![edged(10.0, EDGE_BUDGET * 9 / 10 / 1024 + 1)],
            chunks: [300.0, 100.0, 200.0]
                .into_iter()
                .map(|far| {
                    chunk(
                        0,
                        Vec3::new(-5.0, -5.0, -far - 10.0),
                        Vec3::new(5.0, 5.0, -far),
                        1024,
                    )
                })
                .collect(),
        };
        let view = ortho(25.0, Vec3::ZERO);
        let (draws, rule) = scene.draws_edged(&view, DisplaySetting::Automatic, 1.0);
        assert_eq!(rule.shows(250.0), 1.0);
        let which = |draws: &[Draw]| draws.iter().map(|d| (d.chunk, d.edges)).collect::<Vec<_>>();
        assert_eq!(which(&draws), vec![(0, false), (1, true), (2, true)]);
        assert!(scene.edge_pieces(&draws) <= EDGE_HARD_BUDGET);
        // The same under a rule on its way to that one (a view is drawn with those while
        // it moves): the furthest region is not given its edges back for those frames.
        for from in [rule.from * 0.9, rule.from * 1.1, 0.0] {
            let mut moving = draws.clone();
            scene.edged(&view, &mut moving, &EdgeRule { from, ..rule });
            assert_eq!(which(&moving), which(&draws), "{from}");
            assert!(scene.edge_pieces(&moving) <= EDGE_HARD_BUDGET);
        }
        // Smaller parts (30 px, under the size that keeps its edges), three budgets of them
        // in all: none has edges at rest. On the way there from a view that showed them,
        // the rule in use still shows them, and the cap holds for it; a rule that shows
        // none gives none.
        let view = ortho(3.0, Vec3::ZERO);
        let (draws, rule) = scene.draws_edged(&view, DisplaySetting::Automatic, 1.0);
        assert!(
            draws
                .iter()
                .all(|d| d.px < EDGE_KEEP_PX / EDGE_FADE && !d.edges)
        );
        let showing = EdgeRule {
            from: 20.0,
            all: 25.0,
            least: 0.0,
            ..rule
        };
        assert_eq!(showing.shows(30.0), 1.0);
        let mut moving = draws.clone();
        scene.edged(&view, &mut moving, &showing);
        assert_eq!(which(&moving), vec![(0, false), (1, true), (2, true)]);
        scene.edged(&view, &mut moving, &rule);
        assert_eq!(which(&moving), which(&draws));
        // In perspective too, the parts large in the view from in front of them: the
        // nearest two.
        let scene = BatchScene {
            meshes: scene.meshes.clone(),
            chunks: [60.0, 40.0, 50.0]
                .into_iter()
                .map(|far| {
                    chunk(
                        0,
                        Vec3::new(-5.0, -5.0, -far - 10.0),
                        Vec3::new(5.0, 5.0, -far),
                        1024,
                    )
                })
                .collect(),
        };
        let (draws, _) =
            scene.draws_edged(&perspective(Vec3::ZERO), DisplaySetting::Automatic, 1.0);
        assert!(draws.iter().all(|d| d.px >= EDGE_KEEP_PX), "{draws:?}");
        assert_eq!(which(&draws), vec![(0, false), (1, true), (2, true)]);
    }

    #[test]
    fn a_region_drawn_as_boxes_has_no_edges_over_them() {
        use DisplayLevel::*;
        // Parts of 100,000 triangles with nothing between that and their box: 20 regions
        // of 100, large on screen. The triangles' budget leaves one region in full; the
        // others are boxes, and a box has none of its part's edges drawn over it.
        let mut levels: [Option<Arc<MeshData>>; 5] = Default::default();
        levels[0] = Some(heavy(12));
        levels[4] = Some(heavy(100_000));
        let scene = BatchScene {
            meshes: vec![SceneMesh {
                levels,
                ..edged(50.0, 12)
            }],
            chunks: (0..20)
                .map(|k| {
                    let x = (k as f32 - 9.5) * 40.0;
                    chunk(
                        0,
                        Vec3::new(x - 10.0, -10.0, -10.0),
                        Vec3::new(x + 10.0, 10.0, 10.0),
                        100,
                    )
                })
                .collect(),
        };
        let wide = BatchView {
            clip_from_world: Mat4::from_scale(Vec3::new(1.0 / 500.0, 1.0 / 500.0, 1e-4)),
            ..ortho(13.0, Vec3::new(0.0, 0.0, 100.0))
        };
        let draws = scene.draws(&wide, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 20);
        assert!(draws.iter().any(|d| d.level == Box));
        assert!(draws.iter().any(|d| d.level != Box));
        for d in &draws {
            assert_eq!(d.edges, d.level != Box, "{d:?}");
        }
    }

    #[test]
    fn a_views_edge_rule_is_come_to_over_a_few_frames() {
        let rule = |from: f32, least: f32| EdgeRule {
            begin: 11.2,
            full: 14.0,
            from,
            all: from * EDGE_FADE,
            least,
        };
        let (was, to) = (rule(0.0, 1.0), rule(30.0, 0.5));
        // A step of the way a frame, each nearer than the last; then there, exactly.
        let mut now = was;
        let mut frames = 0;
        while now != to {
            let next = now.toward(&to, 0.25);
            assert!((next.from - to.from).abs() < (now.from - to.from).abs());
            assert!(next.least <= now.least && next.least >= to.least);
            now = next;
            frames += 1;
            assert!(frames < 40);
        }
        assert!(frames > 5, "{frames}");
        // (And nowhere to go from where it is.)
        assert_eq!(to.toward(&to, 0.25), to);
    }

    #[test]
    fn in_perspective_the_size_edges_begin_at_is_one_for_the_whole_view() {
        // Regions of the same parts one behind the other: the nearer are larger on screen
        // and keep their edges. How much of its edges each shows, by its size, for regions
        // of `each` pieces a part; and that a region has its edges exactly when a part as
        // large as its largest shows any.
        let shown = |each: usize| -> Vec<f32> {
            let scene = BatchScene {
                meshes: vec![edged(10.0, each)],
                chunks: (0..8)
                    .map(|i| {
                        let z = -200.0 - i as f32 * 40.0;
                        chunk(
                            0,
                            Vec3::new(-5.0, -5.0, z - 10.0),
                            Vec3::new(5.0, 5.0, z),
                            1024,
                        )
                    })
                    .collect(),
            };
            let view = perspective(Vec3::ZERO);
            let (draws, rule) = scene.draws_edged(&view, DisplaySetting::Automatic, 1.0);
            assert_eq!(draws.len(), 8);
            let size = |d: &Draw| {
                let c = &scene.chunks[d.chunk as usize];
                view.px(10.0, c.lo, c.hi)
            };
            // (Every one of them is large enough for its edges, were there no budget, and
            // none so large that it keeps them whatever the budget.)
            assert!(draws.iter().all(|d| size(d) > rule.full));
            assert!(
                draws
                    .iter()
                    .skip(1)
                    .all(|d| size(d) < EDGE_KEEP_PX / EDGE_FADE)
            );
            for d in &draws {
                assert_eq!(
                    d.edges,
                    rule.shows(size(d)) > 0.0,
                    "{} px, {rule:?}",
                    size(d)
                );
            }
            // (Not a share of the edges at one size: that is a line across the scene.)
            assert_eq!(rule.least, 0.0);
            // (A fade's width past the budget at most.)
            assert!(scene.edge_pieces(&draws) <= EDGE_BUDGET * 5 / 4 + each * 1024);
            let shown: Vec<f32> = draws.iter().map(|d| rule.shows(size(d))).collect();
            assert!(shown.windows(2).all(|w| w[0] >= w[1]), "{shown:?}");
            shown
        };
        // A quarter of the budget and a little each: the third takes the count just over
        // where the budget begins to tell. What showed before still shows, whole (nothing
        // goes at once when one more region comes into view), and past it the edges go out
        // over a fade.
        let just = shown(EDGE_BUDGET / 4 / 1024 + 1);
        assert_eq!(just[..2], [1.0, 1.0]);
        assert!(just[2] > 0.99, "{just:?}");
        assert!(just[3] > 0.1 && just[3] < 0.6, "{just:?}");
        assert_eq!(just[4..], [0.0; 4]);
        // Three tenths each: the third is well into the budget's end, and has fewer of its
        // edges for it; they begin from none before the fourth.
        let over = shown(EDGE_BUDGET * 3 / 10 / 1024 + 1);
        assert_eq!(over[..2], [1.0, 1.0]);
        assert!(over[2] > 0.1 && over[2] < 0.5, "{over:?}");
        assert_eq!(over[3..], [0.0; 5]);
        // Half each: the second is at the budget's end, and the edges begin from none there
        // (the first, less than a fade larger, has most of its own).
        let far = shown(EDGE_BUDGET / 2 / 1024 + 1);
        assert!(far[0] > 0.85, "{far:?}");
        assert_eq!(far[1..], [0.0; 7]);
        // A placement says how large its seed is, for the shader to tell the same.
        let i = BatchInstance::new(&Mat4::IDENTITY, false).across(10.0);
        assert_eq!(i.flags, [0.0, 0.0, 10.0, 0.0]);
    }

    #[test]
    fn the_few_parts_outside_the_batches_are_listed() {
        let mut batches = PartBatches::default();
        assert_eq!(batches.unbatched_places(), Some(&[][..]));
        batches.unbatched = (0..UNBATCHED_LISTED as u32).collect();
        assert_eq!(
            batches.unbatched_places().map(<[u32]>::len),
            Some(UNBATCHED_LISTED)
        );
        // More than that are looked for by their size on screen, as without batches.
        batches.unbatched.push(9);
        assert_eq!(batches.unbatched_places(), None);
        assert_eq!(batches.unbatched(), UNBATCHED_LISTED + 1);
    }

    /// The benchmark's assembly of `n` instances, as the parts a view has of it.
    fn bench_cache(n: usize) -> PartCache {
        bench_cache_of(cadrs_core::samples::bench::Spec::flat(n))
    }

    fn bench_cache_of(spec: cadrs_core::samples::bench::Spec) -> PartCache {
        use cadrs_core::samples::bench;
        let doc = bench::document(spec);
        let studio = doc.element(bench::PARTS).unwrap();
        let build = cadrs_core::rebuild::build(&studio.active_features());
        let (parts, props) = cadrs_core::assembly::instance_parts(
            &doc,
            doc.element(bench::ASSEMBLY)
                .unwrap()
                .assembly_model()
                .unwrap(),
            |e| (e == bench::PARTS).then(|| build.clone()),
        );
        let mut cache = PartCache::default();
        cache.parts = parts.into();
        cache.props.set(props);
        cache
    }

    /// Through `sync`, on the benchmark's assembly: each placement says who outlines its
    /// part, when the batches are made and after every change of what is marked; and
    /// `crate::parts` keeps, for lines of its own, the marked parts the batches leave it.
    #[test]
    fn syncing_says_in_each_placement_who_outlines_its_part() {
        use crate::parts::{HoverParts, MarkedParts, PartGhosts, PartOverride};
        use crate::viewport::{ExtraHighlight, Pick, Selection};
        let n = BATCH_FROM + 400;
        let cache = bench_cache(n);
        assert_eq!(cache.parts.len(), n);
        let (over, ghosts) = (PartOverride::default(), PartGhosts::default());
        let none: HashSet<PartId> = HashSet::new();
        let ids: Vec<PartId> = cache.parts.iter().map(|p| p.id).collect();
        let set =
            |r: std::ops::Range<usize>| -> HashSet<PartId> { ids[r].iter().copied().collect() };
        let some = |parts: HashSet<PartId>| SelectedParts { all: false, parts };
        // (Each call is of something newly marked, as `sync_batches` says it.)
        let said_at = std::cell::Cell::new(0u64);
        let sync = |b: &mut PartBatches,
                    cache: &PartCache,
                    shaded: bool,
                    selected: &SelectedParts,
                    hovered: &HashSet<PartId>,
                    pointed: &HashSet<PartId>| {
            said_at.set(said_at.get() + 1);
            b.sync(BatchInput {
                cache,
                over: &over,
                ghosts: &ghosts,
                excluded: &[],
                allowed: true,
                apart: &none,
                selected,
                hovered,
                pointed,
                shaded,
                marks: said_at.get(),
            });
        };
        // Who outlines a part, as its placement in its region says.
        let said = |b: &PartBatches, cache: &PartCache, id: PartId| -> f32 {
            let at = cache.place_of(id).unwrap();
            let c = &b.chunks[b.chunk_of[at] as usize];
            let k = c.parts.iter().position(|p| *p as usize == at).unwrap();
            c.instances[k].flags[3]
        };
        let counts = |b: &PartBatches| {
            (
                b.outlined(Outline::Lines),
                b.outlined(Outline::Hovered),
                b.outlined(Outline::Selected),
            )
        };
        // What `crate::parts` keeps to go through for lines, of this selection and row.
        let mut marks = MarkedParts::default();
        let mut tick = 0;
        let mut kept = |b: &PartBatches,
                        cache: &PartCache,
                        selected: &HashSet<PartId>,
                        row: &HashSet<PartId>,
                        new: bool| {
            tick += u32::from(new);
            let selection = Selection(selected.iter().map(|id| Pick::Part(*id)).collect());
            let rows = HoverParts(row.iter().copied().collect(), Vec::new());
            marks.refresh(
                (tick, tick, tick),
                &selection,
                &ExtraHighlight::default(),
                &rows,
                cache,
                Some(b),
            );
            // Every marked part the lines are to outline is among those kept for it.
            let (lines, row_lines) = marks.lines();
            for id in selected.iter().chain(row.iter()) {
                if b.marks().outline(*id) == Outline::Lines {
                    assert!(lines.contains(id) || row_lines.contains(id), "{id:?}");
                }
            }
            (lines.len(), row_lines.len())
        };
        let most = LINE_OUTLINES_MOST;
        let mut b = PartBatches::default();

        // Opened with many selected: the batches are made, and say so, at once.
        let many = some(set(0..most + 50));
        sync(&mut b, &cache, true, &many, &none, &none);
        assert_eq!(b.held(), n);
        assert_eq!(counts(&b), (0, 0, most + 50));
        assert_eq!(said(&b, &cache, ids[0]), 3.0);
        assert_eq!(said(&b, &cache, ids[most + 50]), 0.0);
        assert_eq!(kept(&b, &cache, &many.parts, &none, true), (0, 0));
        // A hidden-line mode: every outline is the lines'. And back.
        sync(&mut b, &cache, false, &many, &none, &none);
        assert_eq!(counts(&b), (most + 50, 0, 0));
        assert_eq!(kept(&b, &cache, &many.parts, &none, false), (most + 50, 0));
        sync(&mut b, &cache, true, &many, &none, &none);
        assert_eq!(counts(&b), (0, 0, most + 50));
        assert_eq!(kept(&b, &cache, &many.parts, &none, false), (0, 0));
        // Fewer selected, down to a hundred: the lines' again, the rest unmarked.
        let few = some(set(0..most));
        sync(&mut b, &cache, true, &few, &none, &none);
        assert_eq!(counts(&b), (most, 0, 0));
        assert_eq!(said(&b, &cache, ids[most]), 0.0);
        assert_eq!(kept(&b, &cache, &few.parts, &none, true), (most, 0));
        // A row of a hundred and one under the pointer, half of them selected: the
        // batches', as hovered; the selected ones elsewhere stay the lines'.
        let row = set(50..most + 51);
        let tinted = set(most..most + 51);
        sync(&mut b, &cache, true, &few, &tinted, &row);
        assert_eq!(counts(&b), (50, most + 1, 0));
        assert_eq!(said(&b, &cache, ids[60]), 2.0);
        assert_eq!(kept(&b, &cache, &few.parts, &row, true), (most, 0));
        // One fewer under the pointer: the lines'.
        let fewer = set(50..most + 50);
        let less = set(most..most + 50);
        sync(&mut b, &cache, true, &few, &less, &fewer);
        assert_eq!(counts(&b), (most + 50, 0, 0));
        assert_eq!(kept(&b, &cache, &few.parts, &fewer, true), (most, most));

        // The assembly built again while parts are marked: the new batches say it too.
        let version = b.drawn_version();
        let mut again = bench_cache(n);
        again.generation = cache.generation + 1;
        sync(&mut b, &again, true, &many, &tinted, &row);
        assert!(b.drawn_version() > version);
        assert_eq!(b.held(), n);
        assert_eq!(counts(&b), (0, most + 1, 50));
        assert_eq!(said(&b, &again, ids[0]), 3.0);
        assert_eq!(said(&b, &again, ids[60]), 2.0);
        assert_eq!(kept(&b, &again, &many.parts, &row, true), (0, 0));
        // One of the selected parts drawn apart (a face of it picked): it is no longer the
        // batches', and is kept for lines though neither the selection nor the row changed.
        let apart: HashSet<PartId> = [ids[0]].into();
        said_at.set(said_at.get() + 1);
        b.sync(BatchInput {
            cache: &again,
            over: &over,
            ghosts: &ghosts,
            excluded: &[],
            allowed: true,
            apart: &apart,
            selected: &many,
            hovered: &tinted,
            pointed: &row,
            shaded: true,
            marks: said_at.get(),
        });
        assert_eq!(b.held(), n - 1);
        assert_eq!(counts(&b), (0, most + 1, 49));
        assert_eq!(kept(&b, &again, &many.parts, &row, false), (1, 0));
        // What is marked is taken when `sync` is told it may have changed, not compared
        // on every frame: the same sets again, and nothing is placed again.
        let placed = b
            .chunks
            .iter()
            .map(|c| Arc::as_ptr(&c.instances))
            .collect::<Vec<_>>();
        b.sync(BatchInput {
            cache: &again,
            over: &over,
            ghosts: &ghosts,
            excluded: &[],
            allowed: true,
            apart: &apart,
            selected: &many,
            hovered: &tinted,
            pointed: &row,
            shaded: true,
            marks: said_at.get(),
        });
        assert_eq!(
            placed,
            b.chunks
                .iter()
                .map(|c| Arc::as_ptr(&c.instances))
                .collect::<Vec<_>>()
        );
        // The display mode changes with nothing newly marked (`sync_batches` says nothing of
        // it): a hidden-line mode's outlines are all the lines', and back.
        let at = |b: &mut PartBatches, shaded: bool, selected: &SelectedParts| {
            b.sync(BatchInput {
                cache: &again,
                over: &over,
                ghosts: &ghosts,
                excluded: &[],
                allowed: true,
                apart: &apart,
                selected,
                hovered: &tinted,
                pointed: &row,
                shaded,
                marks: said_at.get(),
            });
        };
        at(&mut b, false, &many);
        assert_eq!(counts(&b), (most + 50, 0, 0));
        at(&mut b, true, &many);
        assert_eq!(counts(&b), (0, most + 1, 49));
        // And it is the telling that `sync` goes by: other parts given as selected without
        // it are not looked at, and with it they are.
        at(&mut b, true, &few);
        assert_eq!(counts(&b), (0, most + 1, 49));
        said_at.set(said_at.get() + 1);
        at(&mut b, true, &few);
        assert_eq!(counts(&b), (49, most + 1, 0));
    }

    /// A subassembly's instance selected is its parts selected: `crate::parts` keeps them
    /// for lines while they are few, and none of them once the batches outline them.
    #[test]
    fn a_selected_subassemblys_parts_are_the_lines_or_the_batches() {
        use crate::parts::{HoverParts, MarkedParts, PartGhosts, PartOverride};
        use crate::viewport::{ExtraHighlight, Pick, Selection};
        use cadrs_core::samples::bench;
        let n = BATCH_FROM + 400;
        let each = 60;
        let mut cache = bench_cache_of(bench::Spec {
            nest: each,
            ..bench::Spec::flat(n)
        });
        cache.assembly = Some(bench::ASSEMBLY);
        assert_eq!(cache.parts.len(), n);
        // The modules' instances: their parts are numbered from 1.
        let mut modules: Vec<cadrs_core::FeatureId> = Vec::new();
        for p in cache.parts.iter().filter(|p| p.id.index > 0) {
            if !modules.contains(&p.id.feature) {
                modules.push(p.id.feature);
            }
        }
        let inner = |m: cadrs_core::FeatureId| -> Vec<PartId> {
            cache
                .parts
                .iter()
                .map(|p| p.id)
                .filter(|id| id.feature == m && id.index > 0)
                .collect()
        };
        assert_eq!(inner(modules[0]).len(), each);
        assert_eq!(inner(modules[1]).len(), each);
        let (over, ghosts) = (PartOverride::default(), PartGhosts::default());
        let none: HashSet<PartId> = HashSet::new();
        let mut b = PartBatches::default();
        let mut marks = MarkedParts::default();
        let mut check = |picked: &[cadrs_core::FeatureId], tick: u32| {
            let selection = Selection(
                picked
                    .iter()
                    .map(|m| Pick::Part(PartId::new(*m, 0)))
                    .collect(),
            );
            let selected = selected_parts(&cache, &selection);
            b.sync(BatchInput {
                cache: &cache,
                over: &over,
                ghosts: &ghosts,
                excluded: &[],
                allowed: true,
                apart: &none,
                selected: &selected,
                hovered: &none,
                pointed: &none,
                shaded: true,
                marks: tick as u64,
            });
            assert_eq!(b.held(), n);
            marks.refresh(
                (tick, tick, tick),
                &selection,
                &ExtraHighlight::default(),
                &HoverParts::default(),
                &cache,
                Some(&b),
            );
            let (lines, _) = marks.lines();
            let parts: Vec<PartId> = picked.iter().flat_map(|m| inner(*m)).collect();
            for id in &parts {
                if b.marks().outline(*id) == Outline::Lines {
                    assert!(lines.contains(id), "{id:?}");
                }
            }
            let kept = parts.iter().filter(|id| lines.contains(id)).count();
            (
                b.outlined(Outline::Lines),
                b.outlined(Outline::Selected),
                kept,
            )
        };
        // One module, sixty parts: outlined by lines, each of them kept for it.
        assert_eq!(check(&modules[..1], 1), (each, 0, each));
        // Two, more than a hundred parts: the batches outline them, and none is kept.
        assert_eq!(check(&modules[..2], 2), (0, 2 * each, 0));
        // And one again.
        assert_eq!(check(&modules[1..2], 3), (each, 0, each));
    }

    /// The parts `crate::parts` looks at for plain edges in a big scene: none of the
    /// batches' where they draw their edges or no edges are drawn, the others by their size.
    #[test]
    fn the_batches_parts_are_not_looked_at_for_plain_edges() {
        use crate::camera::{RenderMode, ViewState};
        use crate::parts::{PartGhosts, PartOverride, seen_for_edges};
        let n = BATCH_FROM + 400;
        let cache = bench_cache(n);
        let (over, ghosts) = (PartOverride::default(), PartGhosts::default());
        let none: HashSet<PartId> = HashSet::new();
        let ids: Vec<PartId> = cache.parts.iter().map(|p| p.id).collect();
        let synced = |excluded: &[PartId]| {
            let mut b = PartBatches::default();
            b.sync(BatchInput {
                cache: &cache,
                over: &over,
                ghosts: &ghosts,
                excluded,
                allowed: true,
                apart: &none,
                selected: &SelectedParts::default(),
                hovered: &none,
                pointed: &none,
                shaded: true,
                marks: 0,
            });
            // (Shaded, with edges: `sync_batches` sets it.)
            b.params.style = Vec4::new(0.0, 1.0, 1.0, 1.0);
            b
        };
        // (Close enough for every part to show its edges, all of them in view.)
        let view = |render: RenderMode| ViewState {
            render,
            scale: 0.5,
            ..ViewState::default()
        };
        let seen = |b: &PartBatches, render: RenderMode| {
            seen_for_edges(&cache, Some(b), &view(render), 1e6, false)
                .map(|parts| parts.iter().map(|p| p.id).collect::<HashSet<PartId>>())
        };
        // Every part in a batch: none looked at, with edges or without.
        let mut b = synced(&[]);
        assert_eq!(b.held(), n);
        assert_eq!(seen(&b, RenderMode::Shaded), Some(HashSet::new()));
        b.params.style.w = 0.0;
        assert_eq!(
            seen(&b, RenderMode::ShadedWithoutEdges),
            Some(HashSet::new())
        );
        // A hidden-line mode: every part's lines, as ever.
        b.params.style.x = 1.0;
        assert_eq!(seen(&b, RenderMode::HiddenEdgesRemoved), None);
        // A few parts outside the batches (a section leaves them whole): those.
        let few: Vec<PartId> = ids[..10].to_vec();
        let b = synced(&few);
        assert_eq!(b.unbatched(), 10);
        assert_eq!(
            seen(&b, RenderMode::Shaded),
            Some(few.iter().copied().collect())
        );
        // Very many: found through the tree, and still none of the batches' with them.
        let lots: Vec<PartId> = ids[..UNBATCHED_LISTED + 100].to_vec();
        let b = synced(&lots);
        assert_eq!(b.unbatched_places(), None);
        assert_eq!(b.held(), n - lots.len());
        assert_eq!(
            seen(&b, RenderMode::Shaded),
            Some(lots.iter().copied().collect())
        );
        // Without batches, every part large enough on screen.
        let all = seen_for_edges(&cache, None, &view(RenderMode::Shaded), 1e6, false);
        assert_eq!(all.map(|parts| parts.len()), Some(n));
    }

    #[test]
    fn who_outlines_a_marked_part_is_one_rule_for_the_batches_and_the_lines() {
        let id = |k: u32| PartId::new(cadrs_core::FeatureId::from_u128(7), k);
        let ids = |r: std::ops::Range<u32>| -> HashSet<PartId> { r.map(id).collect() };
        let sorted = |s: &HashSet<PartId>| {
            let mut v: Vec<PartId> = s.iter().copied().collect();
            v.sort_unstable();
            Remark::Parts(v)
        };
        let some = |parts: HashSet<PartId>| SelectedParts { all: false, parts };
        // (What `place_chunk` gives a part: selected, tinted as hovered, its size, and who
        // outlines it, 1 the lines, 2 the batch as hovered, 3 as selected.)
        let flags =
            |b: &PartBatches, k: u32| b.marks().instance(&Mat4::IDENTITY, id(k), 10.0).flags;
        let most = LINE_OUTLINES_MOST as u32;
        let none = HashSet::new();
        let mut batches = PartBatches::default();

        // A hundred selected: the lines outline them (at any size, back edges left out),
        // and the batches draw no stroke of theirs under that.
        let few = some(ids(0..most));
        assert_eq!(batches.mark(true, &few, &none, &none), sorted(&few.parts));
        assert_eq!(batches.outlines(id(0)), None);
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 1.0]);
        assert_eq!(flags(&batches, 5000), [0.0, 0.0, 10.0, 0.0], "not selected");
        assert_eq!(batches.params().marks, Vec4::ZERO);
        // Nothing changed: nothing is placed again.
        assert_eq!(
            batches.mark(true, &few, &none, &none),
            Remark::Parts(vec![])
        );

        // One more: their strokes are their outline, and every one of them is placed again
        // to say so.
        let many = some(ids(0..most + 1));
        assert_eq!(batches.mark(true, &many, &none, &none), sorted(&many.parts));
        assert_eq!(batches.outlines(id(0)), Some(false));
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 3.0]);
        assert_eq!(batches.outlines(id(5000)), None);
        assert_eq!(batches.params().marks, Vec4::new(1.0, 0.0, 0.0, 0.0));

        // One of them under the pointer (a selected part isn't tinted as hovered) is the
        // lines' to outline, in the hover's colour: no stroke of the batch's under that.
        let one = ids(0..1);
        assert_eq!(batches.mark(true, &many, &none, &one), sorted(&one));
        assert_eq!(batches.outlines(id(0)), None);
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 1.0]);
        assert_eq!(flags(&batches, 1), [1.0, 0.0, 10.0, 3.0]);
        // One that isn't selected, under the pointer: tinted, and the lines' too.
        let other = ids(7000..7001);
        assert_eq!(
            batches.mark(true, &many, &other, &other),
            Remark::Parts(vec![id(0), id(7000)])
        );
        assert_eq!(flags(&batches, 7000), [0.0, 1.0, 10.0, 1.0]);
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 3.0]);

        // A row of many occurrences under the pointer, selected (a click on the row
        // selects them where the pointer rests) and not: the batches outline them all as
        // hovered, and none is the lines'.
        let row = ids(50..most + 51);
        let tinted = ids(most + 1..most + 51);
        let again: HashSet<PartId> = row.union(&other).copied().collect();
        assert_eq!(batches.mark(true, &many, &tinted, &row), sorted(&again));
        assert_eq!(batches.outlines(id(50)), Some(true));
        assert_eq!(flags(&batches, 50), [1.0, 0.0, 10.0, 2.0]);
        assert_eq!(flags(&batches, most + 1), [0.0, 1.0, 10.0, 2.0]);
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 3.0]);
        assert_eq!(batches.params().marks, Vec4::new(1.0, 1.0, 0.0, 0.0));
        // One fewer: the lines' again, each placed again to say so.
        let fewer = ids(50..most + 50);
        let less = ids(most + 1..most + 50);
        assert_eq!(batches.mark(true, &many, &less, &fewer), sorted(&row));
        assert_eq!(batches.outlines(id(50)), None);
        assert_eq!(flags(&batches, 50), [1.0, 0.0, 10.0, 1.0]);
        assert_eq!(flags(&batches, most + 1), [0.0, 1.0, 10.0, 1.0]);

        // In the hidden-line modes every outline is the lines': the selected parts are
        // placed again when the mode turns, and again when it turns back.
        assert_eq!(
            batches.mark(false, &many, &less, &fewer),
            sorted(&many.parts)
        );
        assert_eq!(batches.outlines(id(0)), None);
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 1.0]);
        assert_eq!(batches.params().marks, Vec4::ZERO);
        assert_eq!(
            batches.mark(true, &many, &none, &none),
            sorted(&many.parts.union(&fewer).copied().collect())
        );
        assert_eq!(flags(&batches, 0), [1.0, 0.0, 10.0, 3.0]);

        // The assembly's root row: every instance, all placed again.
        let all = SelectedParts {
            all: true,
            parts: HashSet::new(),
        };
        assert_eq!(batches.mark(true, &all, &none, &none), Remark::All);
        assert_eq!(batches.outlines(id(5000)), Some(false));
        assert_eq!(flags(&batches, 5000), [1.0, 0.0, 10.0, 3.0]);
        assert_eq!(batches.mark(false, &all, &none, &none), Remark::All);
        assert_eq!(flags(&batches, 5000), [1.0, 0.0, 10.0, 1.0]);
    }

    #[test]
    fn the_shaders_are_valid_and_take_the_view_as_it_is_sent() {
        let sources = [
            ("batch.wgsl", include_str!("part_batches/batch.wgsl")),
            ("edge.wgsl", include_str!("part_batches/edge.wgsl")),
        ];
        for (name, source) in sources {
            let module = naga::front::wgsl::parse_str(source)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            // Both read the same view: `render::BatchViewUniform`, field for field (the
            // names in its order, and its size).
            let view = module
                .types
                .iter()
                .find(|(_, t)| t.name.as_deref() == Some("View"))
                .map(|(_, t)| &t.inner);
            let Some(naga::TypeInner::Struct { members, span }) = view else {
                panic!("{name}: no View");
            };
            assert_eq!(*span as u64, render::view_uniform_size(), "{name}");
            let rust = include_str!("part_batches/render.rs");
            let at = rust.find("struct BatchViewUniform {").unwrap();
            let sent: Vec<&str> = rust[at..rust[at..].find("\n}").unwrap() + at]
                .lines()
                .skip(1)
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .filter_map(|l| l.split(':').next())
                .collect();
            let read: Vec<&str> = members.iter().filter_map(|m| m.name.as_deref()).collect();
            assert_eq!(read, sent, "{name}");
            // A derivative is taken at the top of the fragment shader, before any return
            // and not under an `if` on what differs between pixels: WebGPU refuses that
            // (naga lets it by).
            let fragment = source.split("fn fragment(").nth(1).unwrap();
            let (mut depth, mut returned) = (0i32, false);
            for line in fragment.lines().skip(1) {
                if ["fwidth(", "dpdx(", "dpdy("]
                    .iter()
                    .any(|d| line.contains(d))
                {
                    assert!(depth == 0 && !returned, "{name}: {line}");
                }
                returned |= line.contains("return");
                depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
            }
            assert!(
                !source
                    .split("fn fragment(")
                    .next()
                    .unwrap()
                    .contains("fwidth("),
                "{name}: a derivative outside the fragment shader's own body"
            );
        }
    }

    #[test]
    fn a_box_is_twelve_triangles_facing_out() {
        let b = box_data(
            Vec3::new(-1.0, -2.0, -3.0),
            Vec3::new(1.0, 2.0, 3.0),
            FaceBase::default(),
        );
        assert_eq!(b.triangles(), 12);
        assert_eq!(b.vertices.len(), 24);
        for t in b.indices.chunks(3) {
            let [p, q, r] = [0, 1, 2].map(|k| Vec3::from(b.vertices[t[k] as usize].position));
            let n = (q - p).cross(r - p).normalize();
            let want = Vec3::from(b.vertices[t[0] as usize].normal);
            assert!(n.dot(want) > 0.99, "{n} {want}");
            // Outward: away from the middle.
            assert!(want.dot(p) > 0.0);
        }
    }

    #[test]
    fn a_placement_carries_its_matrix_and_whether_it_is_selected() {
        let m = Mat4::from_rotation_translation(
            Quat::from_rotation_z(0.7) * Quat::from_rotation_x(-0.3),
            Vec3::new(10.0, -20.0, 30.0),
        );
        let i = BatchInstance::new(&m, true);
        let p = Vec3::new(1.0, 2.0, 3.0);
        assert!((i.place(p) - m.transform_point3(p)).length() < 1e-4);
        assert_eq!(i.flags[0], 1.0);
        assert_eq!(BatchInstance::new(&m, false).flags[0], 0.0);
        assert_eq!(std::mem::size_of::<BatchInstance>(), 64);
        assert_eq!(std::mem::size_of::<BatchVertex>(), 28);
    }

    #[test]
    fn a_region_outside_the_view_is_not_drawn() {
        let scene = BatchScene {
            meshes: vec![mesh(50.0, [true; 5])],
            chunks: vec![
                chunk(0, Vec3::splat(-10.0), Vec3::splat(10.0), 3),
                chunk(
                    0,
                    Vec3::new(5000.0, 0.0, 0.0),
                    Vec3::new(5020.0, 9.0, 9.0),
                    3,
                ),
                // (An empty one draws nothing.)
                chunk(0, Vec3::splat(-10.0), Vec3::splat(10.0), 0),
            ],
        };
        let view = ortho(1.0, Vec3::new(0.0, 0.0, 100.0));
        let draws = scene.draws(&view, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].chunk, 0);
        // Seen from where the second one is.
        let view = ortho(1.0, Vec3::new(5010.0, 0.0, 100.0));
        let draws = scene.draws(&view, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 1);
        assert_eq!(draws[0].chunk, 1);
        // A perspective view doesn't draw what is behind it.
        let view = perspective(Vec3::new(0.0, 0.0, -100.0));
        assert!(
            scene
                .draws(&view, DisplaySetting::Automatic, 1.0)
                .is_empty()
        );
        let view = perspective(Vec3::new(0.0, 0.0, 100.0));
        assert_eq!(scene.draws(&view, DisplaySetting::Automatic, 1.0).len(), 1);
        assert_eq!(scene.instances(), 6);
    }

    #[test]
    fn a_region_is_drawn_at_the_level_its_parts_size_on_screen_asks() {
        use DisplayLevel::*;
        use DisplayQuality::*;
        let scene = BatchScene {
            meshes: vec![mesh(50.0, [true; 5])],
            chunks: vec![chunk(0, Vec3::splat(-10.0), Vec3::splat(10.0), 4)],
        };
        let level = |px_per_mm: f32, coarser: f32| {
            scene.draws(
                &ortho(px_per_mm, Vec3::new(0.0, 0.0, 100.0)),
                DisplaySetting::Automatic,
                coarser,
            )[0]
            .level
        };
        // 50 mm across at 0.1 px/mm is 5 px: a box; zoomed in, finer and finer.
        assert_eq!(level(0.1, 1.0), Box);
        assert_eq!(level(0.5, 1.0), Mesh(Draft));
        assert_eq!(level(2.0, 1.0), Mesh(Low));
        assert_eq!(level(8.0, 1.0), Mesh(Medium));
        assert_eq!(level(20.0, 1.0), Mesh(Full));
        // A slow view draws coarser.
        assert_eq!(level(20.0, 4.0), Mesh(Medium));
        assert_eq!(level(1.0, 16.0), Box);
        // A quality asked for is drawn whatever the size.
        let fixed = scene.draws(
            &ortho(0.1, Vec3::new(0.0, 0.0, 100.0)),
            DisplaySetting::Fixed(Low),
            1.0,
        );
        assert_eq!(fixed[0].level, Mesh(Low));
        // In a perspective view the near region is finer than the far one.
        let scene = BatchScene {
            meshes: vec![mesh(50.0, [true; 5])],
            chunks: vec![
                chunk(
                    0,
                    Vec3::new(-10.0, -10.0, -220.0),
                    Vec3::new(10.0, 10.0, -200.0),
                    1,
                ),
                chunk(
                    0,
                    Vec3::new(-10.0, -10.0, -90_020.0),
                    Vec3::new(10.0, 10.0, -90_000.0),
                    1,
                ),
            ],
        };
        let draws = scene.draws(&perspective(Vec3::ZERO), DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 2);
        assert!(draws[0].level > draws[1].level, "{draws:?}");
        assert_eq!(draws[1].level, Box);
        // The triangles drawn: each region's placements times its level's.
        assert_eq!(scene.triangles(&draws), 24);
    }

    /// A mesh of `n` triangles (the same box over and over).
    fn heavy(n: usize) -> Arc<MeshData> {
        let b = box_data(Vec3::ZERO, Vec3::ONE, FaceBase::default());
        Arc::new(MeshData {
            vertices: b.vertices.clone(),
            indices: b.indices.iter().copied().cycle().take(3 * n).collect(),
        })
    }

    #[test]
    fn a_view_draws_no_more_triangles_than_its_budget() {
        use DisplayLevel::*;
        // Parts of 20,000 triangles in full, 2,000 at the draft, 12 as boxes: 2,000 of them
        // in 20 regions along X, all the same size on screen.
        let mut levels: [Option<Arc<MeshData>>; 5] = Default::default();
        levels[0] = Some(heavy(12));
        levels[1] = Some(heavy(2_000));
        levels[4] = Some(heavy(20_000));
        let scene = BatchScene {
            meshes: vec![SceneMesh {
                uid: next_uid(),
                across: 50.0,
                levels,
                edges: Arc::default(),
            }],
            chunks: (0..20)
                .map(|k| {
                    let x = (k as f32 - 9.5) * 40.0;
                    chunk(
                        0,
                        Vec3::new(x - 10.0, -10.0, -10.0),
                        Vec3::new(x + 10.0, 10.0, 10.0),
                        100,
                    )
                })
                .collect(),
        };
        let view = ortho(0.8, Vec3::new(0.0, 0.0, 100.0));
        // 40 px across: the draft, 2,000 × 2,000 = 4 million triangles: inside the budget.
        let draws = scene.draws(&view, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 20);
        assert!(draws.iter().all(|d| d.level == Mesh(DisplayQuality::Draft)));
        assert_eq!(scene.triangles(&draws), 4_000_000);
        // Ten times closer: in full they would be 40 million. The regions furthest from the
        // view's middle give way first, and what is drawn fits the budget.
        let view = ortho(13.0, Vec3::new(0.0, 0.0, 100.0));
        let wide = BatchView {
            // (Wide enough to see them all at that size.)
            clip_from_world: Mat4::from_scale(Vec3::new(1.0 / 500.0, 1.0 / 500.0, 1e-4)),
            ..view
        };
        let draws = scene.draws(&wide, DisplaySetting::Automatic, 1.0);
        assert_eq!(draws.len(), 20);
        let total = scene.triangles(&draws);
        assert!(total <= TRIANGLE_BUDGET, "{total}");
        assert!(total > TRIANGLE_BUDGET / 2, "{total}");
        let level_at = |k: u32| draws.iter().find(|d| d.chunk == k).unwrap().level;
        assert_eq!(level_at(9), Mesh(DisplayQuality::Full));
        assert_eq!(level_at(10), Mesh(DisplayQuality::Full));
        assert!(level_at(0) < Mesh(DisplayQuality::Full));
        assert!(level_at(19) < Mesh(DisplayQuality::Full));
        // (None is a box while another is still in full: a level at a time.)
        assert!(draws.iter().all(|d| d.level != Box));
        // A quality asked for is drawn, whatever it costs.
        let fixed = scene.draws(&wide, DisplaySetting::Fixed(DisplayQuality::Full), 1.0);
        assert_eq!(scene.triangles(&fixed), 40_000_000);
    }

    #[test]
    fn a_seed_without_its_coarser_meshes_is_drawn_in_full_meanwhile() {
        use DisplayLevel::*;
        let scene = BatchScene {
            meshes: vec![mesh(50.0, [true, false, false, false, true])],
            chunks: vec![chunk(0, Vec3::splat(-10.0), Vec3::splat(10.0), 2)],
        };
        let level = |px_per_mm: f32| {
            scene.draws(
                &ortho(px_per_mm, Vec3::new(0.0, 0.0, 100.0)),
                DisplaySetting::Automatic,
                1.0,
            )[0]
            .level
        };
        assert_eq!(level(0.1), Box);
        assert_eq!(level(0.5), Mesh(DisplayQuality::Full));
        assert_eq!(level(20.0), Mesh(DisplayQuality::Full));
    }

    #[test]
    fn the_morton_curve_keeps_neighbours_together() {
        assert_eq!(morton(Vec3::ZERO), 0);
        assert_eq!(morton(Vec3::ONE), 0x3FFF_FFFF);
        // The eight corners of the cube come in the curve's order: x, then y, then z.
        let corner = |x: f32, y: f32, z: f32| morton(Vec3::new(x, y, z));
        assert!(corner(1.0, 0.0, 0.0) < corner(0.0, 1.0, 0.0));
        assert!(corner(0.0, 1.0, 0.0) < corner(0.0, 0.0, 1.0));
        // Two points in one small cell are nearer on the curve than one across the cube.
        let a = corner(0.10, 0.10, 0.10);
        let b = corner(0.11, 0.10, 0.10);
        let c = corner(0.90, 0.90, 0.90);
        assert!(a.abs_diff(b) < a.abs_diff(c));
    }
}
