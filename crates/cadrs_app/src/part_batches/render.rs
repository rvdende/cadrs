//! The GPU side of [`super`]: the batches' meshes and placements as buffers, and one draw
//! call a region in the view's opaque pass.
//!
//! Nothing here is a Bevy mesh or material: a mesh is a vertex and an index buffer made from
//! a [`MeshData`], a region a buffer of [`BatchInstance`]s, uploaded when a view first draws
//! them and dropped when the scene no longer has them. One entity ([`BatchDrawer`]) stands
//! in the opaque phase of each view that draws parts ([`DrawsPartBatches`]); its draw command
//! goes through the view's regions ([`ViewBatchDraws`], chosen each frame from the scene:
//! [`super::BatchScene::draws`]). The pipeline and the shader (`batch.wgsl`) are its own:
//! the view's matrices, the section's planes and the render mode in one uniform.
//!
//! The parts' edges are drawn the same way, after the faces: a seed's edges are a buffer of
//! strokes ([`super::EdgeData`]), drawn once a region whose parts are large enough on screen
//! with the region's placements, and given their width on screen by `edge.wgsl`. Nothing is
//! worked out or sent when the view moves.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::asset::embedded_asset;
use bevy::camera::visibility::{self, NoFrustumCulling, VisibilityClass};
use bevy::core_pipeline::core_3d::{
    CORE_3D_DEPTH_FORMAT, Opaque3d, Opaque3dBatchSetKey, Opaque3dBinKey,
};
use bevy::ecs::query::ROQueryItem;
use bevy::ecs::system::SystemParamItem;
use bevy::ecs::system::lifetimeless::{Read, SRes};
use bevy::mesh::VertexBufferLayout;
use bevy::prelude::*;
use bevy::render::camera::{DirtySpecializations, PendingQueues};
use bevy::render::extract_component::{ExtractComponent, ExtractComponentPlugin};
use bevy::render::mesh::allocator::MeshSlabs;
use bevy::render::render_phase::{
    AddRenderCommand, BinnedRenderPhaseType, DrawFunctions, InputUniformIndex, PhaseItem,
    RenderCommand, RenderCommandResult, SetItemPipeline, TrackedRenderPass, ViewBinnedRenderPhases,
};
use bevy::render::render_resource::binding_types::uniform_buffer;
use bevy::render::render_resource::{
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, BlendState,
    Buffer, BufferInitDescriptor, BufferUsages, CachedRenderPipelineId, Canonical,
    ColorTargetState, ColorWrites, CompareFunction, DepthStencilState, DynamicUniformBuffer,
    FragmentState, IndexFormat, PipelineCache, RenderPipeline, RenderPipelineDescriptor,
    ShaderStages, ShaderType, Specializer, SpecializerKey, TextureFormat, Variants,
    VertexAttribute, VertexFormat, VertexState, VertexStepMode,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntityHashSet;
use bevy::render::view::{ExtractedView, RenderVisibleEntities};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems};
use cadrs_core::display::{DisplayQuality, DisplaySetting};

use super::{
    BatchInstance, BatchParams, BatchScene, BatchVertex, BatchView, EDGE_FADE, EDGE_KEEP_PX,
    EdgeRule, EdgeVertex, PartBatches,
};

pub struct PartBatchRenderPlugin;

impl Plugin for PartBatchRenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "batch.wgsl");
        embedded_asset!(app, "edge.wgsl");
        app.add_plugins((
            ExtractComponentPlugin::<BatchDrawer>::default(),
            ExtractComponentPlugin::<DrawsPartBatches>::default(),
        ))
        .add_systems(Startup, spawn_drawer);
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        render
            .init_resource::<PendingBatchQueues>()
            .init_resource::<GpuBatches>()
            .init_resource::<ExtractedBatches>()
            .add_render_command::<Opaque3d, DrawBatchCommands>()
            .add_systems(ExtractSchedule, extract_batches)
            .add_systems(
                Render,
                (
                    queue_batches.in_set(RenderSystems::Queue),
                    prepare_batches.in_set(RenderSystems::PrepareResources),
                ),
            );
    }

    fn finish(&self, app: &mut App) {
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.init_resource::<BatchPipeline>();
        }
    }
}

/// The one entity the batches are drawn through: in every view's opaque phase.
#[derive(Clone, Component, ExtractComponent)]
#[require(VisibilityClass)]
#[component(on_add = visibility::add_visibility_class::<BatchDrawer>)]
#[extract_app(RenderApp)]
struct BatchDrawer;

/// On a camera that draws the scene's parts: the batches are drawn in its view. `full`: at
/// the full quality whatever the size (an exported image).
#[derive(Clone, Copy, Component, ExtractComponent, Default)]
#[extract_app(RenderApp)]
pub struct DrawsPartBatches {
    pub full: bool,
}

fn spawn_drawer(mut commands: Commands) {
    commands.spawn((
        Name::new("part-batches"),
        BatchDrawer,
        Visibility::default(),
        Transform::default(),
        // (It is everywhere its regions are: they are culled one by one.)
        NoFrustumCulling,
    ));
}

/// The frame's batches in the render world.
#[derive(Resource, Clone, Default)]
struct ExtractedBatches {
    scene: Arc<BatchScene>,
    params: BatchParams,
    setting: DisplaySetting,
    coarser: f32,
    /// How long the last frame took (ms).
    frame_ms: f32,
}

fn extract_batches(mut extracted: ResMut<ExtractedBatches>, batches: Extract<Res<PartBatches>>) {
    if !Arc::ptr_eq(&extracted.scene, batches.scene()) {
        extracted.scene = batches.scene().clone();
    }
    extracted.params = batches.params();
    extracted.setting = batches.setting();
    extracted.coarser = batches.coarser();
    extracted.frame_ms = batches.frame_ms();
}

/// What `batch.wgsl` knows of a view.
#[derive(Clone, Copy, ShaderType, Default)]
struct BatchViewUniform {
    clip_from_world: Mat4,
    right: Vec4,
    up: Vec4,
    back: Vec4,
    eye: Vec4,
    clip: [Vec4; crate::section_view::MAX_PLANES],
    style: Vec4,
    /// The edges' colour and, in w, their width (px).
    edge: Vec4,
    /// The view's size (px); z the pixels a millimetre takes ([`BatchView::px_per_mm`]).
    size: Vec4,
    /// Which parts have their edges ([`super::EdgeRule`]): `begin`, `full`, `from`, `all`.
    fade: Vec4,
    /// x: its `least`; y: 1 where the batches outline their selected parts themselves, z
    /// their hovered ones ([`PartBatches::outlines`]).
    mark: Vec4,
    /// The sizes (px) between which a part comes to keep its edges whatever the budget
    /// ([`super::EDGE_KEEP_PX`]).
    keep: Vec4,
    /// A selected part's outline, and a hovered one's: colour (sRGB) and width (px).
    selected_edge: Vec4,
    hover_edge: Vec4,
}

/// How many bytes the view's uniform is, for the test that the shaders declare the same.
#[cfg(test)]
pub(super) fn view_uniform_size() -> u64 {
    BatchViewUniform::min_size().get()
}

/// A seed's edges as strokes.
struct GpuEdges {
    vertices: Buffer,
    count: u32,
    used: u32,
}

struct GpuMesh {
    vertices: Buffer,
    indices: Buffer,
    count: u32,
    /// The frame it was last drawn in ([`GpuBatches::frame`]).
    used: u32,
}

struct GpuChunk {
    instances: Buffer,
    count: u32,
    used: u32,
}

/// A buffer no view has drawn for this many frames is dropped (and uploaded again if a view
/// comes back to it): what the graphics card holds is what the views draw, not every level
/// of every mesh and every region ever looked at.
const KEEP_FRAMES: u32 = 600;

/// How long a view takes to come most of the way (two thirds) to a new edge rule (ms): it is
/// there, to the eye, in a fifth of a second, whatever the frame rate.
const EASE_MS: f32 = 60.0;
/// The longest step of that: the frame after a rest (a view at rest is drawn four times a
/// second) eases as one of a moving view's does, not all the way at once.
const EASE_STEP_MS: f32 = 50.0;

/// A mesh of the scene at a level ([`super::SceneMesh::uid`], [`DisplayLevel::index`]).
///
/// [`DisplayLevel::index`]: cadrs_core::display::DisplayLevel::index
type MeshAt = (u64, u8);

#[derive(Resource, Default)]
struct GpuBatches {
    /// The scene the buffers were last cleaned for (its address).
    scene: usize,
    meshes: HashMap<MeshAt, GpuMesh>,
    /// By [`super::SceneMesh::uid`].
    edges: HashMap<u64, GpuEdges>,
    chunks: HashMap<u64, GpuChunk>,
    uniforms: DynamicUniformBuffer<BatchViewUniform>,
    bind_group: Option<BindGroup>,
    /// Each view's edge rule as it was last drawn with, and the frame: the next is come to
    /// from it ([`EdgeRule::toward`]).
    rules: HashMap<Entity, (EdgeRule, u32)>,
    /// Counts the frames prepared.
    frame: u32,
}

/// A view's regions to draw this frame, by mesh, and where its uniform is.
#[derive(Component, Default)]
struct ViewBatchDraws {
    offset: u32,
    draws: Vec<(MeshAt, u64)>,
    /// The regions whose parts' edges are drawn, by seed, and the pipeline they are drawn
    /// with.
    edges: Vec<(u64, u64)>,
    edge_pipeline: Option<CachedRenderPipelineId>,
}

#[allow(clippy::too_many_arguments)]
fn prepare_batches(
    mut commands: Commands,
    extracted: Res<ExtractedBatches>,
    mut gpu: ResMut<GpuBatches>,
    mut pipeline: ResMut<BatchPipeline>,
    pipeline_cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    views: Query<(Entity, &ExtractedView, &DrawsPartBatches, &Msaa)>,
) {
    let scene = &extracted.scene;
    // What the scene no longer has is dropped.
    let at = Arc::as_ptr(scene) as usize;
    if gpu.scene != at {
        gpu.scene = at;
        let meshes: HashSet<u64> = scene.meshes.iter().map(|m| m.uid).collect();
        let chunks: HashSet<u64> = scene.chunks.iter().map(|c| c.uid).collect();
        gpu.meshes.retain(|(uid, _), _| meshes.contains(uid));
        gpu.edges.retain(|uid, _| meshes.contains(uid));
        gpu.chunks.retain(|uid, _| chunks.contains(uid));
    }
    // (The edges, or only the outlines of the marked parts the batches outline.)
    let marks = extracted.params.marks;
    let with_edges = extracted.params.style.w > 0.5 || marks.x > 0.5 || marks.y > 0.5;
    gpu.uniforms.clear();
    gpu.frame = gpu.frame.wrapping_add(1);
    let frame = gpu.frame;
    for (entity, view, draws_for, msaa) in &views {
        let world_from_view = view.world_from_view.to_matrix();
        let mut batch_view =
            BatchView::new(world_from_view, view.clip_from_view, view.viewport.z as f32);
        if let Some(m) = view.clip_from_world {
            batch_view.clip_from_world = m;
        }
        let (setting, coarser) = if draws_for.full {
            (DisplaySetting::Fixed(DisplayQuality::Full), 1.0)
        } else {
            (extracted.setting, extracted.coarser)
        };
        let mut draws = Vec::new();
        let mut edges = Vec::new();
        let (mut regions, wanted) = scene.draws_edged(&batch_view, setting, coarser);
        // The rule is come to over a few frames from the one the view was last drawn with
        // (not a picture drawn once, and not after frames without the view).
        let rule = match gpu.rules.get(&entity) {
            Some((last, at)) if !draws_for.full && frame.wrapping_sub(*at) == 1 => {
                let by = 1.0 - (-extracted.frame_ms.clamp(1.0, EASE_STEP_MS) / EASE_MS).exp();
                last.toward(&wanted, by)
            }
            _ => wanted,
        };
        gpu.rules.insert(entity, (rule, frame));
        if rule != wanted {
            // (On the way there the regions are those the rule in use shows edges in.)
            scene.edged(&batch_view, &mut regions, &rule);
        }
        for d in regions {
            let Some(chunk) = scene.chunks.get(d.chunk as usize) else {
                continue;
            };
            let Some(mesh) = scene.meshes.get(chunk.mesh as usize) else {
                continue;
            };
            let level = d.level.index() as u8;
            let Some(data) = &mesh.levels[level as usize] else {
                continue;
            };
            if data.indices.is_empty() || chunk.instances.is_empty() {
                continue;
            }
            // Uploaded when first drawn.
            gpu.meshes
                .entry((mesh.uid, level))
                .and_modify(|m| m.used = frame)
                .or_insert_with(|| GpuMesh {
                    vertices: device.create_buffer_with_data(&BufferInitDescriptor {
                        label: Some("part batch vertices"),
                        contents: bytemuck::cast_slice::<BatchVertex, u8>(&data.vertices),
                        usage: BufferUsages::VERTEX,
                    }),
                    indices: device.create_buffer_with_data(&BufferInitDescriptor {
                        label: Some("part batch indices"),
                        contents: bytemuck::cast_slice::<u32, u8>(&data.indices),
                        usage: BufferUsages::INDEX,
                    }),
                    count: data.indices.len() as u32,
                    used: frame,
                });
            gpu.chunks
                .entry(chunk.uid)
                .and_modify(|c| c.used = frame)
                .or_insert_with(|| GpuChunk {
                    instances: device.create_buffer_with_data(&BufferInitDescriptor {
                        label: Some("part batch placements"),
                        contents: bytemuck::cast_slice::<BatchInstance, u8>(&chunk.instances),
                        usage: BufferUsages::VERTEX,
                    }),
                    count: chunk.instances.len() as u32,
                    used: frame,
                });
            draws.push(((mesh.uid, level), chunk.uid));
            if with_edges && d.edges && !mesh.edges.vertices.is_empty() {
                gpu.edges
                    .entry(mesh.uid)
                    .and_modify(|e| e.used = frame)
                    .or_insert_with(|| GpuEdges {
                        vertices: device.create_buffer_with_data(&BufferInitDescriptor {
                            label: Some("part batch edges"),
                            contents: bytemuck::cast_slice::<EdgeVertex, u8>(&mesh.edges.vertices),
                            usage: BufferUsages::VERTEX,
                        }),
                        count: mesh.edges.vertices.len() as u32,
                        used: frame,
                    });
                edges.push((mesh.uid, chunk.uid));
            }
        }
        // By mesh: its buffers are bound once for its regions.
        draws.sort_unstable();
        edges.sort_unstable();
        let edge_pipeline = (!edges.is_empty())
            .then(|| {
                pipeline
                    .edge_variants
                    .specialize(
                        &pipeline_cache,
                        BatchKey {
                            samples: msaa.samples(),
                            format: view.target_format,
                        },
                    )
                    .ok()
            })
            .flatten();
        let offset = gpu.uniforms.push(&BatchViewUniform {
            clip_from_world: batch_view.clip_from_world,
            right: world_from_view.x_axis,
            up: world_from_view.y_axis,
            back: world_from_view.z_axis,
            eye: world_from_view
                .w_axis
                .truncate()
                .extend(if batch_view.orthographic { 1.0 } else { 0.0 }),
            clip: extracted.params.clip,
            style: extracted.params.style,
            edge: extracted.params.edge,
            size: Vec4::new(
                view.viewport.z as f32,
                view.viewport.w as f32,
                batch_view.px_per_mm,
                0.0,
            ),
            fade: Vec4::new(rule.begin, rule.full, rule.from, rule.all),
            mark: Vec4::new(rule.least, marks.x, marks.y, 0.0),
            keep: Vec4::new(EDGE_KEEP_PX / EDGE_FADE, EDGE_KEEP_PX, 0.0, 0.0),
            selected_edge: extracted.params.selected_edge,
            hover_edge: extracted.params.hover_edge,
        });
        commands.entity(entity).insert(ViewBatchDraws {
            offset,
            draws,
            edges,
            edge_pipeline,
        });
    }
    gpu.rules.retain(|_, (_, at)| *at == frame);
    // What no view has drawn for a while goes.
    gpu.meshes
        .retain(|_, m| frame.wrapping_sub(m.used) < KEEP_FRAMES);
    gpu.edges
        .retain(|_, e| frame.wrapping_sub(e.used) < KEEP_FRAMES);
    gpu.chunks
        .retain(|_, c| frame.wrapping_sub(c.used) < KEEP_FRAMES);
    gpu.uniforms.write_buffer(&device, &queue);
    gpu.bind_group = gpu.uniforms.binding().map(|binding| {
        device.create_bind_group(
            "part_batches_view",
            &pipeline_cache.get_bind_group_layout(&pipeline.layout),
            &BindGroupEntries::single(binding),
        )
    });
}

/// Draws a view's regions: each mesh's buffers bound once, a call a region; then the edges
/// of the regions that show them, the same way with their own pipeline.
struct DrawBatches;

impl<P: PhaseItem> RenderCommand<P> for DrawBatches {
    type Param = (SRes<GpuBatches>, SRes<PipelineCache>);
    type ViewQuery = Read<ViewBatchDraws>;
    type ItemQuery = ();

    fn render<'w>(
        _: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        _: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        (gpu, pipeline_cache): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let gpu = gpu.into_inner();
        let pipeline_cache = pipeline_cache.into_inner();
        let Some(bind_group) = &gpu.bind_group else {
            return RenderCommandResult::Success;
        };
        if view.draws.is_empty() {
            return RenderCommandResult::Success;
        }
        pass.set_bind_group(0, bind_group, &[view.offset]);
        let mut bound = None;
        for (mesh_at, chunk) in &view.draws {
            let (Some(mesh), Some(chunk)) = (gpu.meshes.get(mesh_at), gpu.chunks.get(chunk)) else {
                continue;
            };
            if bound != Some(*mesh_at) {
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), IndexFormat::Uint32);
                bound = Some(*mesh_at);
            }
            pass.set_vertex_buffer(1, chunk.instances.slice(..));
            pass.draw_indexed(0..mesh.count, 0, 0..chunk.count);
        }
        // (Not yet while the pipeline is being made: a frame or two without edges.)
        let Some(edge_pipeline) = view
            .edge_pipeline
            .and_then(|id| pipeline_cache.get_render_pipeline(id))
        else {
            return RenderCommandResult::Success;
        };
        pass.set_render_pipeline(edge_pipeline);
        pass.set_bind_group(0, bind_group, &[view.offset]);
        let mut bound = None;
        for (seed, chunk) in &view.edges {
            let (Some(edges), Some(chunk)) = (gpu.edges.get(seed), gpu.chunks.get(chunk)) else {
                continue;
            };
            if bound != Some(*seed) {
                pass.set_vertex_buffer(0, edges.vertices.slice(..));
                bound = Some(*seed);
            }
            pass.set_vertex_buffer(1, chunk.instances.slice(..));
            pass.draw(0..edges.count, 0..chunk.count);
        }
        RenderCommandResult::Success
    }
}

type DrawBatchCommands = (SetItemPipeline, DrawBatches);

/// The queues of [`BatchDrawer`]s waiting to be put in a phase (what
/// [`DirtySpecializations`] asks every phase item's queue to keep).
#[derive(Default, Deref, DerefMut, Resource)]
struct PendingBatchQueues(PendingQueues);

/// Puts the [`BatchDrawer`] in the opaque phase of each view that draws parts.
#[allow(clippy::too_many_arguments)]
fn queue_batches(
    pipeline_cache: Res<PipelineCache>,
    mut pipeline: ResMut<BatchPipeline>,
    mut phases: ResMut<ViewBinnedRenderPhases<Opaque3d>>,
    draw_functions: Res<DrawFunctions<Opaque3d>>,
    views: Query<(&ExtractedView, &RenderVisibleEntities, &Msaa), With<DrawsPartBatches>>,
    dirty: Res<DirtySpecializations>,
    mut pending: ResMut<PendingBatchQueues>,
    mut scratch: Local<MainEntityHashSet>,
) {
    let draw = draw_functions.read().id::<DrawBatchCommands>();
    for (view, visible, msaa) in &views {
        let Some(phase) = phases.get_mut(&view.retained_view_entity) else {
            continue;
        };
        let Some(visible) = visible.get::<BatchDrawer>() else {
            continue;
        };
        let view_pending = pending.prepare_for_new_frame(view.retained_view_entity);
        for &main_entity in dirty.iter_to_dequeue(view.retained_view_entity, visible) {
            phase.remove(main_entity);
        }
        for (render_entity, main_entity) in dirty.iter_to_queue(
            view.retained_view_entity,
            visible,
            &view_pending.prev_frame,
            &mut scratch,
        ) {
            let Ok(pipeline_id) = pipeline.variants.specialize(
                &pipeline_cache,
                BatchKey {
                    samples: msaa.samples(),
                    format: view.target_format,
                },
            ) else {
                continue;
            };
            phase.add(
                Opaque3dBatchSetKey {
                    draw_function: draw,
                    pipeline: pipeline_id,
                    material_bind_group_index: None,
                    lightmap_slab: None,
                    slabs: MeshSlabs::default(),
                },
                Opaque3dBinKey {
                    asset_id: AssetId::<Mesh>::default().untyped(),
                },
                (*render_entity, *main_entity),
                InputUniformIndex::default(),
                BinnedRenderPhaseType::NonMesh,
            );
        }
    }
}

#[derive(Resource)]
struct BatchPipeline {
    layout: BindGroupLayoutDescriptor,
    variants: Variants<RenderPipeline, BatchSpecializer>,
    /// The edges' pipeline (`edge.wgsl`).
    edge_variants: Variants<RenderPipeline, BatchSpecializer>,
}

struct BatchSpecializer;

/// What a view asks of the pipeline: its samples and its target's format.
#[derive(Copy, Clone, PartialEq, Eq, Hash, SpecializerKey)]
struct BatchKey {
    samples: u32,
    format: TextureFormat,
}

impl Specializer<RenderPipeline> for BatchSpecializer {
    type Key = BatchKey;

    fn specialize(
        &self,
        key: Self::Key,
        descriptor: &mut RenderPipelineDescriptor,
    ) -> Result<Canonical<Self::Key>, BevyError> {
        descriptor.multisample.count = key.samples;
        if let Some(fragment) = descriptor.fragment.as_mut()
            && let Some(Some(target)) = fragment.targets.first_mut()
        {
            target.format = key.format;
        }
        Ok(key)
    }
}

impl FromWorld for BatchPipeline {
    fn from_world(world: &mut World) -> Self {
        let shader = world
            .resource::<AssetServer>()
            .load("embedded://cadrs_app/part_batches/batch.wgsl");
        let edge_shader = world
            .resource::<AssetServer>()
            .load("embedded://cadrs_app/part_batches/edge.wgsl");
        let layout = BindGroupLayoutDescriptor::new(
            "part_batches_view_layout",
            &BindGroupLayoutEntries::single(
                ShaderStages::VERTEX_FRAGMENT,
                uniform_buffer::<BatchViewUniform>(true),
            ),
        );
        let float4 = |offset: u64, shader_location: u32| VertexAttribute {
            format: VertexFormat::Float32x4,
            offset,
            shader_location,
        };
        let descriptor = RenderPipelineDescriptor {
            label: Some("part batches".into()),
            layout: vec![layout.clone()],
            vertex: VertexState {
                shader: shader.clone(),
                buffers: vec![
                    VertexBufferLayout {
                        array_stride: size_of::<BatchVertex>() as u64,
                        step_mode: VertexStepMode::Vertex,
                        attributes: vec![
                            VertexAttribute {
                                format: VertexFormat::Float32x3,
                                offset: 0,
                                shader_location: 0,
                            },
                            VertexAttribute {
                                format: VertexFormat::Float32x3,
                                offset: 12,
                                shader_location: 1,
                            },
                            VertexAttribute {
                                format: VertexFormat::Unorm8x4,
                                offset: 24,
                                shader_location: 2,
                            },
                        ],
                    },
                    VertexBufferLayout {
                        array_stride: size_of::<BatchInstance>() as u64,
                        step_mode: VertexStepMode::Instance,
                        attributes: vec![float4(0, 3), float4(16, 4), float4(32, 5), float4(48, 6)],
                    },
                ],
                ..default()
            },
            fragment: Some(FragmentState {
                shader,
                targets: vec![Some(ColorTargetState {
                    format: TextureFormat::Rgba8UnormSrgb,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
                ..default()
            }),
            // As the part meshes: both sides drawn, nearer wins (the depth is reversed).
            depth_stencil: Some(DepthStencilState {
                format: CORE_3D_DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::GreaterEqual),
                stencil: default(),
                bias: default(),
            }),
            ..default()
        };
        // The edges: a stroke's corner a vertex (its piece's two ends and which corner), the
        // same placements, the same target and depth.
        let mut edge_descriptor = descriptor.clone();
        edge_descriptor.label = Some("part batch edges".into());
        edge_descriptor.vertex.shader = edge_shader.clone();
        edge_descriptor.vertex.buffers[0] = VertexBufferLayout {
            array_stride: size_of::<EdgeVertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: vec![
                VertexAttribute {
                    format: VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                VertexAttribute {
                    format: VertexFormat::Float32x2,
                    offset: 24,
                    shader_location: 2,
                },
            ],
        };
        if let Some(fragment) = edge_descriptor.fragment.as_mut() {
            fragment.shader = edge_shader;
            // (An edge coming in is drawn over its face by how much of it shows.)
            for target in fragment.targets.iter_mut().flatten() {
                target.blend = Some(BlendState::ALPHA_BLENDING);
            }
        }
        Self {
            layout,
            variants: Variants::new(BatchSpecializer, descriptor),
            edge_variants: Variants::new(BatchSpecializer, edge_descriptor),
        }
    }
}
