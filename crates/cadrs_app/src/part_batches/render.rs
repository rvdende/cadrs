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
    BindGroup, BindGroupEntries, BindGroupLayoutDescriptor, BindGroupLayoutEntries, Buffer,
    BufferInitDescriptor, BufferUsages, Canonical, ColorTargetState, ColorWrites, CompareFunction,
    DepthStencilState, DynamicUniformBuffer, FragmentState, IndexFormat, PipelineCache,
    RenderPipeline, RenderPipelineDescriptor, ShaderStages, ShaderType, Specializer,
    SpecializerKey, TextureFormat, Variants, VertexAttribute, VertexFormat, VertexState,
    VertexStepMode,
};
use bevy::render::renderer::{RenderDevice, RenderQueue};
use bevy::render::sync_world::MainEntityHashSet;
use bevy::render::view::{ExtractedView, RenderVisibleEntities};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems};
use cadrs_core::display::{DisplayQuality, DisplaySetting};

use super::{BatchInstance, BatchParams, BatchScene, BatchVertex, BatchView, PartBatches};

pub struct PartBatchRenderPlugin;

impl Plugin for PartBatchRenderPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "batch.wgsl");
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
}

fn extract_batches(mut extracted: ResMut<ExtractedBatches>, batches: Extract<Res<PartBatches>>) {
    if !Arc::ptr_eq(&extracted.scene, batches.scene()) {
        extracted.scene = batches.scene().clone();
    }
    extracted.params = batches.params();
    extracted.setting = batches.setting();
    extracted.coarser = batches.coarser();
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

/// A mesh of the scene at a level ([`super::SceneMesh::uid`], [`DisplayLevel::index`]).
///
/// [`DisplayLevel::index`]: cadrs_core::display::DisplayLevel::index
type MeshAt = (u64, u8);

#[derive(Resource, Default)]
struct GpuBatches {
    /// The scene the buffers were last cleaned for (its address).
    scene: usize,
    meshes: HashMap<MeshAt, GpuMesh>,
    chunks: HashMap<u64, GpuChunk>,
    uniforms: DynamicUniformBuffer<BatchViewUniform>,
    bind_group: Option<BindGroup>,
    /// Counts the frames prepared.
    frame: u32,
}

/// A view's regions to draw this frame, by mesh, and where its uniform is.
#[derive(Component, Default)]
struct ViewBatchDraws {
    offset: u32,
    draws: Vec<(MeshAt, u64)>,
}

#[allow(clippy::too_many_arguments)]
fn prepare_batches(
    mut commands: Commands,
    extracted: Res<ExtractedBatches>,
    mut gpu: ResMut<GpuBatches>,
    pipeline: Res<BatchPipeline>,
    pipeline_cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    views: Query<(Entity, &ExtractedView, &DrawsPartBatches)>,
) {
    let scene = &extracted.scene;
    // What the scene no longer has is dropped.
    let at = Arc::as_ptr(scene) as usize;
    if gpu.scene != at {
        gpu.scene = at;
        let meshes: HashSet<u64> = scene.meshes.iter().map(|m| m.uid).collect();
        let chunks: HashSet<u64> = scene.chunks.iter().map(|c| c.uid).collect();
        gpu.meshes.retain(|(uid, _), _| meshes.contains(uid));
        gpu.chunks.retain(|uid, _| chunks.contains(uid));
    }
    gpu.uniforms.clear();
    gpu.frame = gpu.frame.wrapping_add(1);
    let frame = gpu.frame;
    for (entity, view, draws_for) in &views {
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
        for d in scene.draws(&batch_view, setting, coarser) {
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
        }
        // By mesh: its buffers are bound once for its regions.
        draws.sort_unstable();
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
        });
        commands
            .entity(entity)
            .insert(ViewBatchDraws { offset, draws });
    }
    // What no view has drawn for a while goes.
    gpu.meshes
        .retain(|_, m| frame.wrapping_sub(m.used) < KEEP_FRAMES);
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

/// Draws a view's regions: each mesh's buffers bound once, a call a region.
struct DrawBatches;

impl<P: PhaseItem> RenderCommand<P> for DrawBatches {
    type Param = SRes<GpuBatches>;
    type ViewQuery = Read<ViewBatchDraws>;
    type ItemQuery = ();

    fn render<'w>(
        _: &P,
        view: ROQueryItem<'w, '_, Self::ViewQuery>,
        _: Option<ROQueryItem<'w, '_, Self::ItemQuery>>,
        gpu: SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let gpu = gpu.into_inner();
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
        Self {
            layout,
            variants: Variants::new(BatchSpecializer, descriptor),
        }
    }
}
