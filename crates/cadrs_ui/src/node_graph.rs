//! A node graph editor's canvas (Blender's node editors, Houdini's networks; interaction rules
//! after egui-graph-edit): an endless surface that pans and zooms, nodes placed on it, sockets on
//! their sides and wires between sockets. The widget knows nothing of what the nodes mean: the
//! app builds the nodes' contents, says which sockets are wired ([`Wire`]), and hears what the
//! user does ([`WireConnect`], [`WireDisconnect`], [`GraphNodeMoved`]).
//!
//! - **[`NodeCanvas`]** is a clipped area with two layers that pan and zoom together, the wires
//!   under the nodes. The wheel zooms about the pointer (0.1× to 1×: past 1× the text would be
//!   stretched, not drawn sharper); a middle or right drag pans; [`FitCanvas`] frames every node.
//!   The maths is [`PanZoom`].
//! - **[`GraphNode`]** is a node at a place in graph coordinates (px at 1×). Dragging any
//!   [`GraphNodeHandle`] inside it moves it, and the other [`GraphNodeSelected`] nodes with it;
//!   the drag's end triggers [`GraphNodeMoved`] on each.
//! - **[`Socket`]**: a small circle on a node's left (an input) or right (an output) edge,
//!   level with the row it is [anchored](Socket::anchor) to. Dragging from an output to an
//!   input of the same [type](Socket::ty) (within [`SNAP`] px of it) triggers [`WireConnect`];
//!   dragging a wire off an input triggers [`WireDisconnect`] (and the drag goes on from the
//!   wire's output, so it can be dropped on another input). An input takes one wire.
//! - **Selecting**: a drag on the empty canvas draws a box; at its end [`BoxSelected`] lists the
//!   nodes it touches (the app selects them; [`GraphNodeSelected`] marks what is selected).
//! - Nodes well outside the view are taken out of the layout (`cull_nodes`), so a large graph draws only what
//!   shows.
//! - **[`Wire`]**: a cubic Bézier from an output socket to an input socket, drawn as short thin
//!   segments (rotated nodes) on the wire layer, each frame its ends moved.
//!
//! Names: the canvas gets the builder's, its layers `<name>-world` and `<name>-wires`.

use std::borrow::Cow;

use bevy::picking::events::{
    PointerDrag, PointerDragEnd, PointerDragStart, PointerPress, PointerScroll,
};
use bevy::picking::pointer::PointerButton;
use bevy::prelude::*;
use bevy::ui::{UiGlobalTransform, UiTransform, Val2};

use crate::theme::Theme;

pub struct NodeGraphPlugin;

impl Plugin for NodeGraphPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "node_grid.wesl");
        app.add_plugins(bevy::ui_render::prelude::UiMaterialPlugin::<GridMaterial>::default())
            .init_resource::<WireRouter>()
            .add_observer(on_scroll)
            .add_observer(on_pan_drag)
            .add_observer(on_node_press)
            .add_observer(on_node_drag)
            .add_observer(on_node_drag_end)
            .add_observer(on_socket_drag_start)
            .add_observer(on_socket_drag)
            .add_observer(on_socket_drag_end)
            .add_observer(on_fit)
            .add_observer(on_box_start)
            .add_observer(on_box_drag)
            .add_observer(on_box_end)
            // The wires are routed and drawn before the layout, from where the nodes are now (a
            // dragged node's wires move with it in the same frame, routed as they would be if it
            // were dropped there, with no frame left without them).
            .add_systems(
                PostUpdate,
                (
                    apply_views,
                    place_nodes,
                    route_wires,
                    draw_wires,
                    sync_grids,
                    mark_static_copies,
                )
                    .chain()
                    .before(bevy::ui::UiSystems::Prepare),
            )
            .add_systems(
                PostUpdate,
                (place_sockets, cull_nodes)
                    .chain()
                    .after(bevy::ui::UiSystems::Layout),
            );
    }
}

/// How near (px on screen) a dropped wire must be to an input to connect to it.
pub const SNAP: f32 = 14.0;
/// The zoom range.
pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 1.0;
/// A socket's diameter (px at 1×).
pub const SOCKET: f32 = 10.0;

// ---------------------------------------------------------------------------------------------
// Pan and zoom

/// Where the graph is on the canvas: `screen = graph · zoom + pan` (canvas px, from its top
/// left).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanZoom {
    pub pan: Vec2,
    pub zoom: f32,
}

impl Default for PanZoom {
    fn default() -> Self {
        Self {
            pan: Vec2::new(40.0, 40.0),
            zoom: 1.0,
        }
    }
}

impl PanZoom {
    pub fn to_screen(&self, g: Vec2) -> Vec2 {
        g * self.zoom + self.pan
    }

    pub fn to_graph(&self, s: Vec2) -> Vec2 {
        (s - self.pan) / self.zoom
    }

    /// Zooms by `factor` keeping the graph point under `at` (canvas px) where it is.
    pub fn zoom_at(&mut self, at: Vec2, factor: f32) {
        let g = self.to_graph(at);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = at - g * self.zoom;
    }

    /// The view that shows `bounds` (graph px) whole in a canvas of `size` px, with `margin` px
    /// around, as large as the zoom range allows.
    pub fn fit(bounds: Rect, size: Vec2, margin: f32) -> Self {
        if bounds.is_empty() || size.x <= 2.0 * margin || size.y <= 2.0 * margin {
            return Self::default();
        }
        let room = size - Vec2::splat(2.0 * margin);
        let zoom = (room / bounds.size())
            .min_element()
            .clamp(MIN_ZOOM, MAX_ZOOM);
        let pan = size / 2.0 - bounds.center() * zoom;
        Self { pan, zoom }
    }
}

/// The points of the wire from `a` (an output, leaving rightwards) to `b` (an input, entered
/// from the left): a cubic Bézier whose handles reach half the run across, at least 30 px.
pub fn wire_points(a: Vec2, b: Vec2, n: usize) -> Vec<Vec2> {
    let reach = ((b.x - a.x).abs() / 2.0).max(30.0);
    let (c1, c2) = (a + Vec2::X * reach, b - Vec2::X * reach);
    (0..=n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            a * u * u * u + c1 * 3.0 * u * u * t + c2 * 3.0 * u * t * t + b * t * t * t
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The canvas

/// A node canvas: its view, and its layers.
#[derive(Component, Debug, Clone, Copy)]
pub struct NodeCanvas {
    pub view: PanZoom,
    world: Entity,
    wires: Entity,
}

impl NodeCanvas {
    /// The layer the nodes go in (as children).
    pub fn world(&self) -> Entity {
        self.world
    }

    /// The layer the wires go in (as children).
    pub fn wires(&self) -> Entity {
        self.wires
    }
}

/// A layer of a canvas, which moves with its view.
#[derive(Component, Debug, Clone, Copy)]
struct CanvasLayer;

/// Builder for a [`NodeCanvas`].
pub struct NodeCanvasBuilder {
    name: Cow<'static, str>,
    view: PanZoom,
    grid: Option<CanvasGrid>,
    background: Option<Color>,
}

impl NodeCanvasBuilder {
    pub fn new(name: impl Into<Cow<'static, str>>) -> Self {
        Self {
            name: name.into(),
            view: PanZoom::default(),
            grid: None,
            background: None,
        }
    }

    pub fn view(mut self, v: PanZoom) -> Self {
        self.view = v;
        self
    }

    /// Draws a grid under the wires ([`CanvasGrid`]).
    pub fn grid(mut self, g: CanvasGrid) -> Self {
        self.grid = Some(g);
        self
    }

    /// The canvas's colour (the theme's view background by default).
    pub fn background(mut self, c: Color) -> Self {
        self.background = Some(c);
        self
    }

    /// Spawns the canvas under `parent`; returns it.
    pub fn spawn(self, commands: &mut Commands, parent: Entity, t: &Theme) -> Entity {
        let canvas = commands
            .spawn((
                Name::new(self.name.to_string()),
                Node {
                    flex_grow: 1.0,
                    min_height: Val::Px(0.0),
                    min_width: Val::Px(0.0),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BackgroundColor(self.background.unwrap_or(t.viewport_background)),
                Pickable::default(),
                ChildOf(parent),
            ))
            .id();
        if let Some(g) = self.grid {
            // First, so under the wires and the nodes; not moved with the view (its lines are
            // drawn by its shader from the view, [`GridMaterial`]).
            commands.spawn((
                Name::new(format!("{}-grid", self.name)),
                g,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    right: Val::Px(0.0),
                    bottom: Val::Px(0.0),
                    overflow: Overflow::clip(),
                    ..default()
                },
                Pickable::IGNORE,
                ChildOf(canvas),
            ));
        }
        let layer = |name: String| {
            (
                Name::new(name),
                CanvasLayer,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Px(0.0),
                    height: Val::Px(0.0),
                    overflow: Overflow::visible(),
                    ..default()
                },
                UiTransform::default(),
                Pickable::IGNORE,
                ChildOf(canvas),
            )
        };
        let wires = commands.spawn(layer(format!("{}-wires", self.name))).id();
        let world = commands.spawn(layer(format!("{}-world", self.name))).id();
        commands.entity(canvas).insert((
            NodeCanvas {
                view: self.view,
                world,
                wires,
            },
            CanvasRoutes::default(),
        ));
        canvas
    }
}

/// A canvas's grid, after the PCB Studio's schematic (Horizon EDA's look), in graph units: faint
/// lines every `step` (every 2nd, 4th, … step when they would be closer than 12 px on screen)
/// and a cross where every fifth line meets every fifth. A transparent `line` draws the crosses
/// alone. One node draws it ([`GridMaterial`]): a pan or a zoom changes two numbers.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct CanvasGrid {
    pub step: f32,
    pub line: Color,
    pub mark: Color,
    pub style: GridStyle,
}

/// How a canvas's grid looks (as the 3D view's ground grid, Preferences › Interface › Grid).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridStyle {
    /// No grid.
    Off,
    /// Faint lines, and a cross where every fifth line meets every fifth.
    #[default]
    Crossed,
    /// Faint lines, every tenth one stronger.
    Lines,
}

/// The grid's step at a zoom: `step` graph units, doubled until the lines are at least 12 px
/// apart on screen.
pub fn grid_step(step: f32, zoom: f32) -> f32 {
    let mut s = step.max(1e-3);
    while s * zoom < 12.0 {
        s *= 2.0;
    }
    s
}

/// What the grid's shader (`node_grid.wesl`) reads.
#[derive(Debug, Clone, Copy, Default, bevy::render::render_resource::ShaderType)]
struct GridParams {
    view: Vec4,
    step: Vec4,
    line: Vec4,
    mark: Vec4,
}

/// A canvas's grid, drawn by one node covering the canvas (`node_grid.wesl`): in graph units,
/// from the canvas's pan and zoom.
#[derive(Asset, TypePath, bevy::render::render_resource::AsBindGroup, Debug, Clone)]
pub struct GridMaterial {
    #[uniform(0)]
    params: GridParams,
}

impl bevy::ui_render::prelude::UiMaterial for GridMaterial {
    fn fragment_shader() -> bevy::shader::ShaderRef {
        "embedded://cadrs_ui/node_grid.wesl".into()
    }

    fn specialize(
        descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
        _key: bevy::ui_render::prelude::UiMaterialKey<Self>,
    ) {
        if let Some(target) = descriptor
            .fragment
            .as_mut()
            .and_then(|f| f.targets.first_mut())
            .and_then(|t| t.as_mut())
        {
            target.blend =
                Some(bevy::render::render_resource::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        }
    }
}

/// The grid's numbers: the view's pan and zoom, the step for that zoom, the colours.
fn grid_params(g: &CanvasGrid, view: &PanZoom, inv_scale: f32) -> GridParams {
    let lin = |c: Color| Vec4::from_array(c.to_linear().to_f32_array());
    GridParams {
        view: Vec4::new(view.pan.x, view.pan.y, view.zoom, inv_scale),
        step: Vec4::new(
            grid_step(g.step, view.zoom),
            (g.step * view.zoom * 0.3).clamp(3.0, 8.0),
            match g.style {
                GridStyle::Off => 0.0,
                GridStyle::Crossed => 1.0,
                GridStyle::Lines => 2.0,
            },
            0.0,
        ),
        line: lin(g.line),
        mark: lin(g.mark),
    }
}

/// Gives each grid its material, and its numbers again when the view (or the scale) changed.
#[allow(clippy::type_complexity)]
fn sync_grids(
    q_canvas: Query<(&NodeCanvas, &ComputedNode, &Children)>,
    q_grid: Query<(
        Entity,
        &CanvasGrid,
        Option<&bevy::ui_render::prelude::MaterialNode<GridMaterial>>,
    )>,
    mut materials: ResMut<Assets<GridMaterial>>,
    mut commands: Commands,
) {
    for (c, cn, kids) in &q_canvas {
        for k in kids.iter() {
            let Ok((e, g, mat)) = q_grid.get(k) else {
                continue;
            };
            let params = grid_params(g, &c.view, cn.inverse_scale_factor());
            let have = mat.map(|m| m.0.clone()).filter(|h| materials.contains(h));
            match have {
                Some(h) => {
                    let stale = materials.get(&h).is_some_and(|m| {
                        m.params.view != params.view
                            || m.params.step != params.step
                            || m.params.line != params.line
                            || m.params.mark != params.mark
                    });
                    if stale && let Some(mut m) = materials.get_mut(&h) {
                        m.params = params;
                    }
                }
                None => {
                    let h = materials.add(GridMaterial { params });
                    commands
                        .entity(e)
                        .insert(bevy::ui_render::prelude::MaterialNode(h));
                }
            }
        }
    }
}

/// Frames every node of the canvas it is triggered on.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct FitCanvas {
    pub entity: Entity,
}

/// The canvas's view changed (a pan, a zoom, a fit): the app may keep it.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct CanvasViewChanged {
    pub entity: Entity,
    pub view: PanZoom,
}

fn apply_views(
    q_canvas: Query<&NodeCanvas, Changed<NodeCanvas>>,
    mut q_layer: Query<&mut UiTransform, With<CanvasLayer>>,
) {
    for c in &q_canvas {
        for layer in [c.world, c.wires] {
            if let Ok(mut tf) = q_layer.get_mut(layer) {
                let want = UiTransform {
                    translation: Val2::px(c.view.pan.x, c.view.pan.y),
                    scale: Vec2::splat(c.view.zoom),
                    ..default()
                };
                if *tf != want {
                    *tf = want;
                }
            }
        }
    }
}

/// The pointer's place on a canvas, in canvas px from its top left.
fn canvas_point(
    pointer: Vec2,
    canvas: Entity,
    q: &Query<(&ComputedNode, &UiGlobalTransform)>,
) -> Option<Vec2> {
    let (node, gt) = q.get(canvas).ok()?;
    let s = node.inverse_scale_factor();
    let top_left = gt.translation * s - node.size() * s / 2.0;
    Some(pointer - top_left)
}

/// The canvas an entity is on (itself or an ancestor).
fn canvas_of(
    e: Entity,
    q_parent: &Query<&ChildOf>,
    q_canvas: &Query<&mut NodeCanvas>,
) -> Option<Entity> {
    std::iter::once(e)
        .chain(q_parent.iter_ancestors(e))
        .find(|a| q_canvas.contains(*a))
}

fn on_scroll(
    mut ev: On<PointerScroll>,
    q_parent: Query<&ChildOf>,
    mut q_canvas: Query<&mut NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    scrolls: crate::gesture::Scrolls,
    mut commands: Commands,
) {
    let Some(canvas) = canvas_of(ev.entity, &q_parent, &q_canvas) else {
        return;
    };
    if ev.entity != canvas {
        // Bubbles up to the canvas, which handles it once.
        return;
    }
    ev.propagate(false);
    let Some(at) = canvas_point(ev.pointer.position, canvas, &q_geo) else {
        return;
    };
    // A wheel zooms about the pointer, as a pinch does; two fingers on a touchpad move the
    // graph (`crate::gesture`).
    let intent = scrolls.intent(ev.unit, ev.x, ev.y);
    let Ok(mut c) = q_canvas.get_mut(canvas) else {
        return;
    };
    let mut v = c.view;
    match intent {
        crate::gesture::ScrollIntent::Wheel(lines) => v.zoom_at(at, (lines * 0.15).exp()),
        crate::gesture::ScrollIntent::Zoom(factor) => v.zoom_at(at, factor),
        crate::gesture::ScrollIntent::Pan(by) | crate::gesture::ScrollIntent::Rotate(by) => {
            v.pan += by
        }
    }
    if v != c.view {
        c.view = v;
        commands.trigger(CanvasViewChanged {
            entity: canvas,
            view: v,
        });
    }
}

fn on_pan_drag(
    mut ev: On<PointerDrag>,
    mut q_canvas: Query<&mut NodeCanvas>,
    mut commands: Commands,
) {
    if !matches!(ev.button, PointerButton::Middle | PointerButton::Secondary) {
        return;
    }
    let Ok(mut c) = q_canvas.get_mut(ev.entity) else {
        return;
    };
    ev.propagate(false);
    c.view.pan += ev.delta;
    let view = c.view;
    commands.trigger(CanvasViewChanged {
        entity: ev.entity,
        view,
    });
}

/// A box being dragged on a canvas's empty ground: where it started and where it is (canvas
/// px), and the node drawing it.
#[derive(Component, Debug, Clone, Copy)]
struct BoxDrag {
    from: Vec2,
    to: Vec2,
    shape: Entity,
}

/// A box was dragged on a canvas (triggered on it): the nodes it touches; `add` when Shift or
/// Ctrl was held (add to the selection instead of replacing it).
#[derive(EntityEvent, Debug, Clone)]
pub struct BoxSelected {
    pub entity: Entity,
    pub nodes: Vec<Entity>,
    pub add: bool,
}

fn on_box_start(
    mut ev: On<PointerDragStart>,
    q_canvas: Query<&NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    theme: Option<Res<Theme>>,
    mut commands: Commands,
) {
    if ev.button != PointerButton::Primary
        || ev.original_event_target() != ev.entity
        || !q_canvas.contains(ev.entity)
    {
        return;
    }
    ev.propagate(false);
    let Some(at) = canvas_point(ev.pointer.position, ev.entity, &q_geo) else {
        return;
    };
    let color = theme.map_or(Color::srgb(0.3, 0.5, 1.0), |t| t.primary);
    let shape = commands
        .spawn((
            Name::new("node-canvas-box"),
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(at.x),
                top: Val::Px(at.y),
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(color.with_alpha(0.12)),
            BorderColor::all(color),
            ZIndex(20),
            Pickable::IGNORE,
            ChildOf(ev.entity),
        ))
        .id();
    commands.entity(ev.entity).insert(BoxDrag {
        from: at,
        to: at,
        shape,
    });
}

fn on_box_drag(
    ev: On<PointerDrag>,
    mut q_box: Query<&mut BoxDrag>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut q_node: Query<&mut Node>,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    let Ok(mut b) = q_box.get_mut(ev.entity) else {
        return;
    };
    let Some(at) = canvas_point(ev.pointer.position, ev.entity, &q_geo) else {
        return;
    };
    b.to = at;
    let r = Rect::from_corners(b.from, b.to);
    if let Ok(mut n) = q_node.get_mut(b.shape) {
        n.left = Val::Px(r.min.x);
        n.top = Val::Px(r.min.y);
        n.width = Val::Px(r.width());
        n.height = Val::Px(r.height());
    }
}

#[allow(clippy::too_many_arguments)]
fn on_box_end(
    ev: On<PointerDragEnd>,
    q_box: Query<&BoxDrag>,
    q_canvas: Query<&NodeCanvas>,
    q_nodes: Query<(Entity, &GraphNode, &ComputedNode, &ChildOf)>,
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
) {
    let Ok(b) = q_box.get(ev.entity) else {
        return;
    };
    commands.entity(b.shape).despawn();
    commands.entity(ev.entity).remove::<BoxDrag>();
    let Ok(c) = q_canvas.get(ev.entity) else {
        return;
    };
    let r = Rect::from_corners(c.view.to_graph(b.from), c.view.to_graph(b.to));
    let nodes: Vec<Entity> = q_nodes
        .iter()
        .filter(|(_, _, _, p)| p.parent() == c.world)
        .filter(|(_, g, n, _)| {
            let nr = Rect::from_corners(g.pos, g.pos + n.size() * n.inverse_scale_factor());
            !nr.intersect(r).is_empty()
        })
        .map(|(e, ..)| e)
        .collect();
    let add = keys.any_pressed([
        KeyCode::ShiftLeft,
        KeyCode::ShiftRight,
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
    ]);
    commands.trigger(BoxSelected {
        entity: ev.entity,
        nodes,
        add,
    });
}

/// A node culled off screen ([`cull_nodes`]): its size then, and what its contents' display
/// was (they are taken out of the layout; its sockets stay, so its wires still reach it).
#[derive(Component, Debug, Clone)]
pub struct Culled {
    size: Vec2,
    width: Val,
    height: Val,
    hidden: Vec<(Entity, Display)>,
}

/// A node that is never culled (the one whose contents the app keeps live, such as the dialog
/// being edited): a culled one comes back at once.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct KeepLaidOut;

/// Takes the nodes well outside the view out of the layout (their contents, not their sockets
/// or their place): a large graph lays out and draws only what shows. They come back when
/// they near the view.
#[allow(clippy::type_complexity)]
fn cull_nodes(
    q_canvas: Query<(&NodeCanvas, &ComputedNode)>,
    mut q_nodes: Query<
        (
            Entity,
            &GraphNode,
            &ComputedNode,
            &ChildOf,
            &Children,
            Option<&Culled>,
            Has<GraphNodeDragging>,
            Has<KeepLaidOut>,
        ),
        Without<Socket>,
    >,
    mut q_node: Query<&mut Node, Without<GraphNode>>,
    mut q_root: Query<&mut Node, With<GraphNode>>,
    q_socket: Query<(), With<Socket>>,
    mut commands: Commands,
) {
    /// How far outside the view (px on screen) a node still lays out.
    const MARGIN: f32 = 400.0;
    for (c, cn) in &q_canvas {
        let size = cn.size() * cn.inverse_scale_factor();
        let view = Rect::from_corners(Vec2::splat(-MARGIN), size + MARGIN);
        for (e, g, n, p, kids, culled, dragging, keep) in &mut q_nodes {
            if p.parent() != c.world {
                continue;
            }
            let nsize = culled.map_or(n.size() * n.inverse_scale_factor(), |k| k.size);
            if nsize == Vec2::ZERO {
                continue;
            }
            let r = Rect::from_corners(c.view.to_screen(g.pos), c.view.to_screen(g.pos + nsize));
            let off = r.intersect(view).is_empty() && !dragging && !keep;
            match (off, culled) {
                (true, None) => {
                    let mut hidden = Vec::new();
                    for k in kids.iter().filter(|k| !q_socket.contains(*k)) {
                        if let Ok(mut kn) = q_node.get_mut(k) {
                            hidden.push((k, kn.display));
                            kn.display = Display::None;
                        }
                    }
                    let Ok(mut rn) = q_root.get_mut(e) else {
                        continue;
                    };
                    let (width, height) = (rn.width, rn.height);
                    rn.height = Val::Px(nsize.y);
                    rn.width = Val::Px(nsize.x);
                    commands.entity(e).insert(Culled {
                        size: nsize,
                        width,
                        height,
                        hidden,
                    });
                }
                (false, Some(k)) => {
                    for (child, d) in &k.hidden {
                        if let Ok(mut kn) = q_node.get_mut(*child) {
                            kn.display = *d;
                        }
                    }
                    if let Ok(mut rn) = q_root.get_mut(e) {
                        rn.height = k.height;
                        rn.width = k.width;
                    }
                    commands.entity(e).remove::<Culled>();
                }
                _ => {}
            }
        }
    }
}

fn on_fit(
    ev: On<FitCanvas>,
    mut q_canvas: Query<&mut NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    q_nodes: Query<(&GraphNode, &ComputedNode, &ChildOf)>,
    mut commands: Commands,
) {
    let Ok(mut c) = q_canvas.get_mut(ev.entity) else {
        return;
    };
    let Ok((cn, _)) = q_geo.get(ev.entity) else {
        return;
    };
    let mut bounds: Option<Rect> = None;
    for (n, node, parent) in &q_nodes {
        if parent.parent() != c.world {
            continue;
        }
        let r = Rect::from_corners(n.pos, n.pos + node.size() * node.inverse_scale_factor());
        bounds = Some(bounds.map_or(r, |b| b.union(r)));
    }
    let Some(b) = bounds else { return };
    let size = cn.size() * cn.inverse_scale_factor();
    c.view = PanZoom::fit(b, size, 24.0);
    let view = c.view;
    commands.trigger(CanvasViewChanged {
        entity: ev.entity,
        view,
    });
}

// ---------------------------------------------------------------------------------------------
// Nodes

/// A node on a canvas (a child of its [world layer](NodeCanvas::world)), at `pos` in graph
/// px (its top left).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct GraphNode {
    pub pos: Vec2,
}

impl GraphNode {
    /// The node's own bundle: absolutely placed at `pos`.
    pub fn bundle(name: impl Into<Cow<'static, str>>, pos: Vec2) -> impl Bundle {
        (
            Name::new(name.into()),
            GraphNode { pos },
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(pos.x),
                top: Val::Px(pos.y),
                flex_direction: FlexDirection::Column,
                ..default()
            },
        )
    }
}

/// Dragging this (or anything in it that lets the drag bubble up) moves the node it is in.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct GraphNodeHandle;

/// A node being dragged (until the drag ends): whoever places nodes leaves it where it is.
/// `raw` is where the pointer has taken it; the node sits there snapped to [`NODE_SNAP`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct GraphNodeDragging {
    raw: Vec2,
}

/// The step (graph px) a dragged node moves in: its wires are routed again only when it
/// crosses one, not for every pixel (a few pixels flipped a wire between two ways round), and
/// nodes line up.
pub const NODE_SNAP: f32 = 10.0;

/// `p` on the [`NODE_SNAP`] grid.
pub fn snap_to_grid(p: Vec2) -> Vec2 {
    (p / NODE_SNAP).round() * NODE_SNAP
}

/// A selected node: dragging another selected node moves it too.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct GraphNodeSelected;

/// A node was dragged to `pos` (graph px), triggered on the node at the drag's end.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct GraphNodeMoved {
    pub entity: Entity,
    pub pos: Vec2,
}

/// A node was pressed (to select it, or bring it to the front).
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct GraphNodePressed {
    pub entity: Entity,
    pub button: PointerButton,
}

fn place_nodes(mut q: Query<(&GraphNode, &mut Node), Changed<GraphNode>>) {
    for (g, mut n) in &mut q {
        let (l, t) = (Val::Px(g.pos.x), Val::Px(g.pos.y));
        if n.left != l || n.top != t {
            n.left = l;
            n.top = t;
        }
    }
}

/// The node `e` is (in), if it is (in) one; whether through a handle.
fn node_of(
    e: Entity,
    q_parent: &Query<&ChildOf>,
    q_node: &Query<&mut GraphNode>,
    q_handle: &Query<(), With<GraphNodeHandle>>,
) -> Option<(Entity, bool)> {
    let mut handle = false;
    for a in std::iter::once(e).chain(q_parent.iter_ancestors(e)) {
        handle |= q_handle.contains(a);
        if q_node.contains(a) {
            return Some((a, handle));
        }
    }
    None
}

fn on_node_press(
    ev: On<PointerPress>,
    q_parent: Query<&ChildOf>,
    q_node: Query<&mut GraphNode>,
    q_handle: Query<(), With<GraphNodeHandle>>,
    mut commands: Commands,
) {
    // Only where the press starts (it bubbles up through the node).
    if ev.original_event_target() != ev.entity {
        return;
    }
    if let Some((node, _)) = node_of(ev.entity, &q_parent, &q_node, &q_handle) {
        commands.trigger(GraphNodePressed {
            entity: node,
            button: ev.button,
        });
    }
}

/// The nodes a drag moves: the dragged one, and the other selected ones if it is selected.
fn moving(
    node: Entity,
    q_sel: &Query<Entity, (With<GraphNode>, With<GraphNodeSelected>)>,
) -> Vec<Entity> {
    if q_sel.contains(node) {
        q_sel.iter().collect()
    } else {
        vec![node]
    }
}

#[allow(clippy::too_many_arguments)]
fn on_node_drag(
    mut ev: On<PointerDrag>,
    q_parent: Query<&ChildOf>,
    mut q_node: Query<&mut GraphNode>,
    mut q_dragging: Query<&mut GraphNodeDragging>,
    q_handle: Query<(), With<GraphNodeHandle>>,
    q_sel: Query<Entity, (With<GraphNode>, With<GraphNodeSelected>)>,
    q_canvas: Query<&mut NodeCanvas>,
    mut commands: Commands,
) {
    if ev.button != PointerButton::Primary || ev.original_event_target() != ev.entity {
        return;
    }
    let Some((node, true)) = node_of(ev.entity, &q_parent, &q_node, &q_handle) else {
        return;
    };
    let Some(canvas) = canvas_of(node, &q_parent, &q_canvas) else {
        return;
    };
    let Ok(zoom) = q_canvas.get(canvas).map(|c| c.view.zoom) else {
        return;
    };
    ev.propagate(false);
    for n in moving(node, &q_sel) {
        if let Ok(mut g) = q_node.get_mut(n) {
            let raw = match q_dragging.get_mut(n) {
                Ok(mut d) => {
                    d.raw += ev.delta / zoom;
                    d.raw
                }
                Err(_) => {
                    let raw = g.pos + ev.delta / zoom;
                    commands.entity(n).insert(GraphNodeDragging { raw });
                    raw
                }
            };
            let snapped = snap_to_grid(raw);
            if g.pos != snapped {
                g.pos = snapped;
            }
        }
    }
}

fn on_node_drag_end(
    ev: On<PointerDragEnd>,
    q_parent: Query<&ChildOf>,
    q_node: Query<&mut GraphNode>,
    q_handle: Query<(), With<GraphNodeHandle>>,
    q_sel: Query<Entity, (With<GraphNode>, With<GraphNodeSelected>)>,
    mut commands: Commands,
) {
    if ev.button != PointerButton::Primary || ev.original_event_target() != ev.entity {
        return;
    }
    let Some((node, true)) = node_of(ev.entity, &q_parent, &q_node, &q_handle) else {
        return;
    };
    for n in moving(node, &q_sel) {
        if let Ok(g) = q_node.get(n) {
            commands.entity(n).remove::<GraphNodeDragging>();
            commands.trigger(GraphNodeMoved {
                entity: n,
                pos: g.pos,
            });
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Sockets and wires

/// Which edge of its node a socket is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketSide {
    /// The left edge: an input (one wire).
    In,
    /// The right edge: an output (any number of wires).
    Out,
}

/// A socket: a child of a [`GraphNode`], on its left or right edge, level with `anchor`'s
/// middle (a row of the node's body; the node's header when `None`). Only sockets of the same
/// `ty` connect.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Socket {
    pub side: SocketSide,
    pub ty: u32,
    pub anchor: Option<Entity>,
}

impl Socket {
    /// A socket's bundle (a circle of `color`): spawn it as a child of its node.
    pub fn bundle(
        name: impl Into<Cow<'static, str>>,
        side: SocketSide,
        ty: u32,
        anchor: Option<Entity>,
        color: Color,
        t: &Theme,
    ) -> impl Bundle {
        let edge = Val::Px(-SOCKET / 2.0 - 1.0);
        (
            Name::new(name.into()),
            Socket { side, ty, anchor },
            Node {
                position_type: PositionType::Absolute,
                left: if side == SocketSide::In {
                    edge
                } else {
                    Val::Auto
                },
                right: if side == SocketSide::Out {
                    edge
                } else {
                    Val::Auto
                },
                top: Val::Px(15.0 - SOCKET / 2.0),
                width: Val::Px(SOCKET),
                height: Val::Px(SOCKET),
                border: UiRect::all(Val::Px(1.0)),
                border_radius: BorderRadius::MAX,
                ..default()
            },
            BackgroundColor(color),
            BorderColor::all(t.border_strong),
            ZIndex(5),
            Pickable::default(),
            crate::splitter::HoverCursor(crate::cursor::CursorKind::Crosshair),
            bevy::picking::hover::Hovered::default(),
        )
    }
}

/// A wire from an output socket to an input socket: a child of the canvas's
/// [wire layer](NodeCanvas::wires).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct Wire {
    pub from: Entity,
    pub to: Entity,
    pub color: Color,
    /// Drawn dashed (an expression that only mentions its source).
    pub dashed: bool,
}

impl Wire {
    pub fn bundle(name: impl Into<Cow<'static, str>>, wire: Wire) -> impl Bundle {
        (
            Name::new(name.into()),
            wire,
            WireDrawn::default(),
            Node {
                position_type: PositionType::Absolute,
                ..default()
            },
            Pickable::IGNORE,
        )
    }
}

/// The ends a wire was last drawn with, and whether along a route.
#[derive(Component, Debug, Clone, Copy, Default, PartialEq)]
struct WireDrawn(Option<(Vec2, Vec2, u64, u32)>);

/// What a [`WireRouter`] is asked: the nodes to go round (graph px rectangles) and each wire's
/// ends (its output's socket, its input's).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RouteProblem {
    pub obstacles: Vec<Rect>,
    pub wires: Vec<(Vec2, Vec2)>,
    /// The canvas's last routing, whose routes a router may keep where nothing near them
    /// changed (a node dragged reroutes its own wires and those it passes, not every wire).
    pub previous: Option<std::sync::Arc<Routed>>,
}

/// A routing done: the problem (without its own `previous`) and each wire's route.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Routed {
    pub problem: RouteProblem,
    pub routes: Vec<Option<Vec<Vec2>>>,
}

/// Routes wires round the nodes once they have stopped moving (the app's: a PCB-style router).
/// For each wire of the problem, the points to pass through between its ends (graph px), or
/// `None` to draw it as a plain curve. Without one, every wire is a curve.
pub type RouteFn = dyn Fn(&RouteProblem) -> Vec<Option<Vec<Vec2>>> + Send + Sync;

#[derive(Resource, Default, Clone)]
pub struct WireRouter(pub Option<std::sync::Arc<RouteFn>>);

/// How long (frames) a canvas's nodes and wires must stay put before its wires are routed.
const SETTLE: u8 = 3;

/// A canvas's routing: the geometry routed last, and each wire's route.
#[derive(Component, Debug, Clone, Default)]
struct CanvasRoutes {
    /// The geometry now, and for how many frames it has been so.
    key: u64,
    still: u8,
    /// The geometry the routes are for.
    routed: u64,
    /// The view the geometry was last taken in.
    view: Option<PanZoom>,
    routes: std::collections::HashMap<Entity, Vec<Vec2>>,
    /// The last routing, handed to the next one to keep what it can.
    last: Option<std::sync::Arc<Routed>>,
    /// Each routed wire's route and the thickness of its legs, hashed: a wire is drawn again
    /// when that changes (a node dragged across it routes it round), and only then.
    stamps: std::collections::HashMap<Entity, u64>,
    /// How many wires run along each leg of the routes ([`leg_key`]): a trunk wires from one
    /// output share is drawn thicker.
    shared: std::collections::HashMap<(IVec2, IVec2), u8>,
}

/// A leg of a wire, either way round, to a tenth of a graph px.
fn leg_key(a: Vec2, b: Vec2) -> (IVec2, IVec2) {
    let (a, b) = ((a * 10.0).round().as_ivec2(), (b * 10.0).round().as_ivec2());
    if (a.x, a.y) <= (b.x, b.y) {
        (a, b)
    } else {
        (b, a)
    }
}

/// A wire's thickness on screen (logical px) where `n` wires share it: 2 px alone, a px more for
/// each wire beside, up to 5.
fn shared_px(n: u8) -> f32 {
    WIRE_PX + (n.saturating_sub(1).min(3)) as f32
}

/// A socket type that meets a wire of any type (the app sorts out which it can use: a
/// sketch's "drive a dimension" input, a configuration List's "+ column" output).
pub const ANY_TYPE: u32 = u32::MAX;

/// A wire's thickness on screen (logical px), whatever the zoom.
const WIRE_PX: f32 = 2.0;

/// How far a trace runs straight out of an output and into an input (graph px).
pub const STUB: f32 = 18.0;

/// A wire drawn as a circuit trace (as the PCB Studio's tracks run): straight out of the output,
/// a 45° run across, straight into the input; a wire going back left runs out, down (or up)
/// and back along a row between them. Every leg is horizontal, vertical or at 45°.
pub fn trace_points(a: Vec2, b: Vec2) -> Vec<Vec2> {
    let (x1, x2) = (a.x + STUB, b.x - STUB);
    let dy = b.y - a.y;
    if x2 - x1 >= dy.abs() {
        // Room for the 45° run: centred between the stubs.
        let cx = (x1 + x2) / 2.0;
        let half = dy.abs() / 2.0;
        let mut p = vec![a, Vec2::new(cx - half, a.y), Vec2::new(cx + half, b.y), b];
        p.dedup();
        return p;
    }
    // Back left (or too close): out, down to the row halfway, across, down, in.
    let ym = (a.y + b.y) / 2.0;
    vec![
        a,
        Vec2::new(x1, a.y),
        Vec2::new(x1, ym),
        Vec2::new(x2, ym),
        Vec2::new(x2, b.y),
        b,
    ]
}

/// A trace's right-angle corners cut at 45° (by up to `c`, less on short legs); 45° bends stay.
pub fn chamfered(pts: &[Vec2], c: f32) -> Vec<Vec2> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = vec![pts[0]];
    for w in pts.windows(3) {
        let (a, b, d) = (w[0], w[1], w[2]);
        let (u, v) = (a - b, d - b);
        let square =
            u.length() > 1e-3 && v.length() > 1e-3 && u.normalize().dot(v.normalize()).abs() < 0.1;
        let k = c.min(u.length() / 2.0).min(v.length() / 2.0);
        if !square || k < 0.5 {
            out.push(b);
            continue;
        }
        out.push(b + u.normalize() * k);
        out.push(b + v.normalize() * k);
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// A dashed wire's dash and gap, in screen pixels.
const DASH_PX: f32 = 7.0;
const GAP_PX: f32 = 5.0;

/// The dashes along the polyline `pts`: `dash` long, `gap` apart, the pattern carried on
/// round corners (a dash that meets a corner goes on along the next leg, as a second piece).
pub fn dashes(pts: &[Vec2], dash: f32, gap: f32) -> Vec<(Vec2, Vec2)> {
    let period = dash + gap;
    if !(dash > 0.0 && gap >= 0.0 && period.is_finite()) {
        return pts.windows(2).map(|w| (w[0], w[1])).collect();
    }
    let mut out = Vec::new();
    // How far into the pattern the start of each leg is.
    let mut phase = 0.0f32;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = a.distance(b);
        #[allow(
            clippy::neg_cmp_op_on_partial_ord,
            reason = "a NaN length (a point that isn't a number) must skip the leg"
        )]
        if !(len > 1e-6) {
            continue;
        }
        let dir = (b - a) / len;
        // The dashes by their number along the leg (a count, so it always ends), the first
        // one the dash the previous leg was in.
        let first = -phase;
        let n = ((len - first) / period).ceil().max(0.0) as usize + 1;
        for k in 0..n.min(100_000) {
            let s = first + k as f32 * period;
            let (s0, e0) = (s.max(0.0), (s + dash).min(len));
            if e0 > s0 {
                out.push((a + dir * s0, a + dir * e0));
            }
        }
        phase = (phase + len) % period;
    }
    out
}

/// One straight piece of a wire.
#[derive(Component, Debug, Clone, Copy)]
struct WireSegment;

/// The wire being dragged from a socket: its output end, and where the pointer is (graph px).
#[derive(Component, Debug, Clone, Copy)]
struct DragWire {
    from: Entity,
    to: Vec2,
    /// Dragged off an input: the wire (hidden while it is dragged) and the input it came off.
    detached: Option<(Entity, Entity)>,
}

/// What a wire dragged from this socket carries, shown beside the pointer while it is dragged
/// (`#bolt_size`): the drag stays in sight past the canvas's edge.
#[derive(Component, Debug, Clone, PartialEq)]
pub struct DragLabel(pub String);

/// A wire dropped outside its canvas (on the 3D view): `from` is its output socket, `position`
/// the pointer's (window logical px). The app sees what is there (a sketch's dimension).
#[derive(EntityEvent, Clone, Copy, Debug)]
pub struct WireDroppedOutside {
    /// The canvas.
    pub entity: Entity,
    pub from: Entity,
    pub position: Vec2,
}

/// The chip beside the pointer while a wire is dragged: a dot of the wire's colour and its
/// [`DragLabel`].
#[derive(Component, Debug, Clone, Copy)]
struct DragChip;

/// Where the drag chip sits from the pointer (logical px).
const CHIP_OFFSET: Vec2 = Vec2::new(14.0, 12.0);

/// A socket wires can't be dragged from or dropped on (wires the app draws for what is fixed
/// elsewhere: a feature's references).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct ReadOnlySocket;

/// A wire was dropped on an input: connect `from` (an output) to `to` (an input). Triggered on
/// the canvas. `replaces`: the input the wire was dragged off (to disconnect in the same step).
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct WireConnect {
    pub entity: Entity,
    pub from: Entity,
    pub to: Entity,
    pub replaces: Option<Entity>,
}

/// A wire was dragged off its input and dropped on no input. Triggered on the canvas.
#[derive(EntityEvent, Debug, Clone, Copy)]
pub struct WireDisconnect {
    pub entity: Entity,
    pub from: Entity,
    pub to: Entity,
}

/// Moves each socket level with its anchor row (in its node's coordinates).
fn place_sockets(
    mut q_socket: Query<(&Socket, &ChildOf, &mut Node)>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
) {
    for (s, parent, mut n) in &mut q_socket {
        let Some(anchor) = s.anchor else { continue };
        let (Ok((pn, pg)), Ok((an, ag))) = (q_geo.get(parent.parent()), q_geo.get(anchor)) else {
            continue;
        };
        if an.size().y <= 0.0 {
            continue;
        }
        // The anchor's middle in the node's frame (physical px from its centre), to logical px
        // from its top.
        let Some(inv) = pg.try_inverse() else {
            continue;
        };
        let local = inv.transform_point2(ag.translation);
        let y = (local.y + pn.size().y / 2.0) * pn.inverse_scale_factor();
        let top = Val::Px((y - SOCKET / 2.0).round());
        if n.top != top {
            n.top = top;
        }
    }
}

/// A socket's centre on its canvas's layers (graph px).
fn socket_point(
    socket: Entity,
    layer: &UiGlobalTransform,
    layer_scale: f32,
    q_geo: &Query<(&ComputedNode, &UiGlobalTransform)>,
) -> Option<Vec2> {
    let (_, sg) = q_geo.get(socket).ok()?;
    let inv = layer.try_inverse()?;
    Some(inv.transform_point2(sg.translation) * layer_scale)
}

/// Routes each canvas's wires: once its nodes and wires have stayed put for [`SETTLE`] frames
/// (after an edit, a rearrangement: the layout settles first), and every frame a node is
/// dragged, from where it is now, so its wires are what they will be when it is dropped there.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn route_wires(
    router: Res<WireRouter>,
    mut q_canvas: Query<(&NodeCanvas, &mut CanvasRoutes)>,
    q_wire: Query<(Entity, &Wire, &ChildOf)>,
    q_nodes: Query<(Entity, &GraphNode, &ComputedNode, &ChildOf)>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    q_parent: Query<&ChildOf>,
    q_node: Query<&GraphNode>,
    q_dragging: Query<(), With<GraphNodeDragging>>,
) {
    use std::hash::{Hash, Hasher};
    let Some(route) = router.0.clone() else {
        return;
    };
    let live = !q_dragging.is_empty();
    for (c, mut r) in &mut q_canvas {
        let Ok((ln, lg)) = q_geo.get(c.wires) else {
            continue;
        };
        let s = ln.inverse_scale_factor();
        let mut problem = RouteProblem::default();
        let mut ids = Vec::new();
        // In the nodes' order, not the query's: culling a node off screen moves it to another
        // archetype, which reordered them and so rerouted every wire on a zoom.
        let mut nodes: Vec<(Entity, Rect)> = q_nodes
            .iter()
            .filter(|(_, _, _, p)| p.parent() == c.world)
            .map(|(e, g, n, _)| {
                let size = n.size() * n.inverse_scale_factor();
                (e, Rect::from_corners(g.pos, g.pos + size))
            })
            .collect();
        nodes.sort_by_key(|(e, _)| *e);
        problem.obstacles = nodes.into_iter().map(|(_, r)| r).collect();
        for (e, w, p) in &q_wire {
            if p.parent() != c.wires {
                continue;
            }
            // Where the sockets are now: a dragged node's run ahead of the last layout.
            let at = |socket| socket_now(socket, &q_parent, &q_node, &q_geo, lg, s);
            if let (Some(a), Some(b)) = (at(w.from), at(w.to)) {
                problem.wires.push((a, b));
                ids.push(e);
            }
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for o in &problem.obstacles {
            [o.min, o.max]
                .map(|v| v.round().to_array().map(|x| x as i32))
                .hash(&mut h);
        }
        // (Sockets to whole graph units: they sit on whole units, and their places come through
        // the view and wobble by a hair. Not to 4 units: 106 and 105.9999 rounded apart there.)
        for (a, b) in &problem.wires {
            [*a, *b]
                .map(|v| v.round().to_array().map(|x| x as i32))
                .hash(&mut h);
        }
        ids.hash(&mut h);
        let key = h.finish();
        // A pan or a zoom moves nothing: the sockets' places, worked out through the view, may
        // round a hair differently, but the routes stand (taken as this geometry's).
        if r.view != Some(c.view) {
            r.view = Some(c.view);
            if r.key != key && !r.routes.is_empty() && r.routed == r.key {
                r.routed = key;
            }
            r.key = key;
            continue;
        }
        if key != r.key {
            r.key = key;
            r.still = 0;
            // While a node is dragged its wires are routed now, below; otherwise they are
            // curves until the layout settles.
            if !live {
                if !r.routes.is_empty() {
                    r.routes.clear();
                    r.stamps.clear();
                }
                continue;
            }
        }
        if !live {
            r.still = r.still.saturating_add(1);
            if r.still < SETTLE {
                continue;
            }
        }
        if r.routed == key {
            continue;
        }
        r.routed = key;
        problem.previous = r.last.take();
        let paths = route(&problem);
        problem.previous = None;
        let mut shared: std::collections::HashMap<(IVec2, IVec2), u8> = Default::default();
        for ((a, b), via) in problem.wires.iter().zip(&paths) {
            let Some(via) = via else { continue };
            let mut legs: Vec<(IVec2, IVec2)> = std::iter::once(*a)
                .chain(via.iter().copied())
                .chain(std::iter::once(*b))
                .collect::<Vec<_>>()
                .windows(2)
                .map(|w| leg_key(w[0], w[1]))
                .collect();
            legs.sort_unstable_by_key(|(p, q)| (p.x, p.y, q.x, q.y));
            legs.dedup();
            for l in legs {
                *shared.entry(l).or_default() += 1;
            }
        }
        r.stamps = ids
            .iter()
            .zip(problem.wires.iter().zip(&paths))
            .filter_map(|(e, ((a, b), p))| Some((*e, (*a, *b, p.as_ref()?))))
            .map(|(e, (a, b, via))| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                let mut prev: Option<Vec2> = None;
                for v in std::iter::once(&a).chain(via).chain(std::iter::once(&b)) {
                    v.to_array().map(f32::to_bits).hash(&mut h);
                    if let Some(u) = prev {
                        shared.get(&leg_key(u, *v)).hash(&mut h);
                    }
                    prev = Some(*v);
                }
                (e, h.finish())
            })
            .collect();
        r.shared = shared;
        r.routes = ids
            .iter()
            .zip(&paths)
            .filter_map(|(e, p)| Some((*e, p.clone()?)))
            .collect();
        r.last = Some(std::sync::Arc::new(Routed {
            problem,
            routes: paths,
        }));
    }
}

/// A socket's centre (graph px) where its node is now: where it was in the node at the last
/// layout, from the node's place now (a dragged node's [`GraphNode::pos`] runs ahead of the
/// layout by a frame).
fn socket_now(
    socket: Entity,
    q_parent: &Query<&ChildOf>,
    q_node: &Query<&GraphNode>,
    q_geo: &Query<(&ComputedNode, &UiGlobalTransform)>,
    layer: &UiGlobalTransform,
    layer_scale: f32,
) -> Option<Vec2> {
    let was = socket_point(socket, layer, layer_scale, q_geo)?;
    let node = q_parent.get(socket).ok()?.parent();
    let Ok(g) = q_node.get(node) else {
        return Some(was);
    };
    let (nn, ng) = q_geo.get(node).ok()?;
    let inv = layer.try_inverse()?;
    let centre = inv.transform_point2(ng.translation) * layer_scale;
    let top_left = centre - nn.size() * nn.inverse_scale_factor() / 2.0;
    Some(g.pos + (was - top_left))
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn draw_wires(
    q_canvas: Query<(&NodeCanvas, Option<&CanvasRoutes>)>,
    mut q_wire: Query<
        (
            Entity,
            Option<&Wire>,
            Option<&DragWire>,
            &mut WireDrawn,
            &ChildOf,
            Option<&Children>,
        ),
        Or<(With<Wire>, With<DragWire>)>,
    >,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    q_parent: Query<&ChildOf>,
    q_node: Query<&GraphNode>,
    mut q_seg: Query<(&mut Node, &mut UiTransform, &mut BackgroundColor), With<WireSegment>>,
    q_socket_color: Query<&BackgroundColor, (With<Socket>, Without<WireSegment>)>,
    mut commands: Commands,
) {
    for (entity, wire, drag, mut drawn, parent, children) in &mut q_wire {
        let layer = parent.parent();
        let Ok((ln, lg)) = q_geo.get(layer) else {
            continue;
        };
        let s = ln.inverse_scale_factor();
        let at = |socket| socket_now(socket, &q_parent, &q_node, &q_geo, lg, s);
        let ends = match (wire, drag) {
            (Some(w), _) => at(w.from).zip(at(w.to)),
            (None, Some(d)) => at(d.from).map(|a| (a, d.to)),
            _ => None,
        };
        let Some((a, b)) = ends else { continue };
        let canvas = q_canvas.iter().find(|(c, _)| c.wires == layer);
        let route = canvas
            .and_then(|(_, r)| r)
            .and_then(|r| r.routes.get(&entity).cloned());
        let zoom = canvas.map_or(1.0, |(c, _)| c.view.zoom);
        // (Its thickness follows the zoom: drawn again when that changes.)
        let stamp = canvas
            .and_then(|(_, r)| r)
            .and_then(|r| r.stamps.get(&entity).copied())
            .unwrap_or(0);
        let now = Some((a, b, stamp, zoom.to_bits()));
        if drawn.0 == now {
            continue;
        }
        drawn.0 = now;
        // (A wire being dragged: its output's colour, a pixel thicker.)
        let (color, dashed) = match (wire, drag) {
            (Some(w), _) => (w.color, w.dashed),
            (None, Some(d)) => (
                q_socket_color.get(d.from).map_or(Color::WHITE, |c| c.0),
                false,
            ),
            _ => (Color::WHITE, false),
        };
        // Two pixels on screen at every zoom (thinner, a rotated piece dropped pixels and the
        // wire looked broken).
        let thick = (WIRE_PX + if drag.is_some() { 1.0 } else { 0.0 }) / zoom;
        let legs: Vec<Vec2> = match &route {
            Some(via) => {
                let mut p = vec![a];
                p.extend(via.iter().copied());
                p.push(b);
                p
            }
            None => trace_points(a, b),
        };
        let pts = chamfered(&legs, 10.0);
        // A piece's thickness: as many wires as share the leg it lies along (a chamfer's cut,
        // the nearer of its two).
        let shared = canvas.and_then(|(_, r)| r).map(|r| &r.shared);
        let thick_at = |p: Vec2, q: Vec2| -> f32 {
            let Some(shared) = shared.filter(|_| route.is_some()) else {
                return thick;
            };
            let m = (p + q) / 2.0;
            let near = legs.windows(2).min_by(|u, v| {
                let d = |w: &[Vec2]| {
                    let (s, e) = (w[0], w[1]);
                    let l = (e - s).length_squared().max(1e-6);
                    let t = ((m - s).dot(e - s) / l).clamp(0.0, 1.0);
                    m.distance(s + (e - s) * t)
                };
                d(u).total_cmp(&d(v))
            });
            let n = near.and_then(|w| shared.get(&leg_key(w[0], w[1]))).copied();
            shared_px(n.unwrap_or(1)) / zoom
        };
        // The pieces: the wire's own, moved where they go (spawning only those it lacks), so
        // it is never left without them for a frame.
        let pieces: Vec<(Vec2, Vec2)> = if dashed {
            // Dashes of a fixed length on screen along the whole route, round its corners
            // too (every other leg of the route left gaps a leg long: a broken wire).
            dashes(&pts, DASH_PX / zoom, GAP_PX / zoom)
        } else {
            pts.windows(2).map(|w| (w[0], w[1])).collect()
        };
        let mut have: Vec<Entity> = children
            .map(|c| c.iter().filter(|e| q_seg.contains(*e)).collect())
            .unwrap_or_default();
        for (k, (p, q)) in pieces.iter().enumerate() {
            let thick = thick_at(*p, *q);
            let d = *q - *p;
            // (Overlapping by its thickness, so the joins stay closed at every zoom.)
            let len = d.length() + thick;
            let mid = (*p + *q) / 2.0;
            let node = Node {
                position_type: PositionType::Absolute,
                left: Val::Px(mid.x - len / 2.0),
                top: Val::Px(mid.y - thick / 2.0),
                width: Val::Px(len),
                height: Val::Px(thick),
                ..default()
            };
            let tf = UiTransform {
                rotation: Rot2::radians(d.y.atan2(d.x)),
                ..default()
            };
            match have.get(k).and_then(|e| q_seg.get_mut(*e).ok()) {
                Some((mut n, mut t, mut bg)) => {
                    *n = node;
                    *t = tf;
                    if bg.0 != color {
                        bg.0 = color;
                    }
                }
                None => {
                    commands.spawn((
                        Name::new("node-graph-wire-piece"),
                        WireSegment,
                        node,
                        tf,
                        BackgroundColor(color),
                        Pickable::IGNORE,
                        ChildOf(entity),
                    ));
                }
            }
        }
        for extra in have.drain(pieces.len().min(have.len())..) {
            commands.entity(extra).despawn();
        }
    }
}

/// The socket a drag from `e` starts at: `e` itself or its ancestor.
fn socket_at(e: Entity, q_parent: &Query<&ChildOf>, q_socket: &Query<&Socket>) -> Option<Entity> {
    std::iter::once(e)
        .chain(q_parent.iter_ancestors(e))
        .take(2)
        .find(|a| q_socket.contains(*a))
}

#[allow(clippy::too_many_arguments)]
fn on_socket_drag_start(
    mut ev: On<PointerDragStart>,
    q_parent: Query<&ChildOf>,
    q_socket: Query<&Socket>,
    q_fixed: Query<(), With<ReadOnlySocket>>,
    q_wire: Query<(Entity, &Wire)>,
    q_canvas: Query<&mut NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    q_look: Query<(Option<&BackgroundColor>, Option<&DragLabel>)>,
    theme: Res<crate::theme::Theme>,
    mut commands: Commands,
) {
    if ev.button != PointerButton::Primary {
        return;
    }
    let Some(socket) = socket_at(ev.entity, &q_parent, &q_socket) else {
        return;
    };
    ev.propagate(false);
    if q_fixed.contains(socket) {
        return;
    }
    let Some(canvas) = canvas_of(socket, &q_parent, &q_canvas) else {
        return;
    };
    let Ok(c) = q_canvas.get(canvas) else { return };
    let s = q_socket.get(socket).unwrap();
    // From an input with a wire: the wire is picked up (hidden; nothing changes until it is
    // dropped), and the drag goes on from its output.
    let (from, detached) = match s.side {
        SocketSide::Out => (socket, None),
        SocketSide::In => {
            let Some((we, w)) = q_wire.iter().find(|(_, w)| w.to == socket) else {
                return;
            };
            commands.entity(we).insert(Visibility::Hidden);
            (w.from, Some((we, socket)))
        }
    };
    let to = canvas_point(ev.pointer.position, canvas, &q_geo)
        .map_or(Vec2::ZERO, |p| c.view.to_graph(p));
    // The chip by the pointer: the wire's colour and what it carries.
    let (color, label) = q_look
        .get(from)
        .map(|(c, l)| (c.map_or(theme.foreground, |c| c.0), l.map(|l| l.0.clone())))
        .unwrap_or((theme.foreground, None));
    let at = ev.pointer.position + CHIP_OFFSET;
    let t = theme.clone();
    commands
        .spawn((
            Name::new("node-graph-drag-chip"),
            DragChip,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(at.x),
                top: Val::Px(at.y),
                padding: UiRect::axes(Val::Px(7.0), Val::Px(3.0)),
                column_gap: Val::Px(5.0),
                align_items: AlignItems::Center,
                border: UiRect::all(Val::Px(1.5)),
                border_radius: BorderRadius::all(Val::Px(t.radius)),
                ..default()
            },
            BackgroundColor(t.popover),
            BorderColor::all(color),
            GlobalZIndex(1000),
            Pickable::IGNORE,
        ))
        .with_children(|c| {
            c.spawn((
                Node {
                    width: Val::Px(9.0),
                    height: Val::Px(9.0),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(color),
                Pickable::IGNORE,
            ));
            if let Some(label) = label {
                c.spawn((
                    t.text(
                        label,
                        t.font_sm,
                        bevy::text::FontWeight::MEDIUM,
                        t.foreground,
                    ),
                    Pickable::IGNORE,
                ));
            }
        });
    commands.spawn((
        Name::new("node-graph-drag-wire"),
        DragWire { from, to, detached },
        WireDrawn::default(),
        Node {
            position_type: PositionType::Absolute,
            ..default()
        },
        Pickable::IGNORE,
        ChildOf(c.wires),
    ));
}

fn on_socket_drag(
    ev: On<PointerDrag>,
    q_parent: Query<&ChildOf>,
    q_canvas: Query<&mut NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut q_drag: Query<&mut DragWire>,
    mut q_chip: Query<&mut Node, With<DragChip>>,
) {
    // (Once a drag, where it began: the event bubbles up through every ancestor.)
    if ev.button != PointerButton::Primary
        || q_drag.is_empty()
        || ev.original_event_target() != ev.entity
    {
        return;
    }
    let at = ev.pointer.position + CHIP_OFFSET;
    for mut n in &mut q_chip {
        n.left = Val::Px(at.x);
        n.top = Val::Px(at.y);
    }
    for mut d in &mut q_drag {
        let Some(canvas) = canvas_of(d.from, &q_parent, &q_canvas) else {
            continue;
        };
        let Ok(c) = q_canvas.get(canvas) else {
            continue;
        };
        if let Some(p) = canvas_point(ev.pointer.position, canvas, &q_geo) {
            d.to = c.view.to_graph(p);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn on_socket_drag_end(
    ev: On<PointerDragEnd>,
    q_parent: Query<&ChildOf>,
    q_socket: Query<(Entity, &Socket), Without<ReadOnlySocket>>,
    q_sock: Query<&Socket>,
    q_drag: Query<(Entity, &DragWire)>,
    q_chip: Query<Entity, With<DragChip>>,
    q_canvas: Query<&mut NodeCanvas>,
    q_geo: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut commands: Commands,
) {
    // (Once a drag, where it began: the event bubbles up through every ancestor.)
    if ev.button != PointerButton::Primary || ev.original_event_target() != ev.entity {
        return;
    }
    for e in &q_chip {
        commands.entity(e).despawn();
    }
    // Every wire being dragged ends with the drag, wherever it began (its socket may be gone).
    for (e, d) in &q_drag {
        commands.entity(e).despawn();
        let canvas = canvas_of(d.from, &q_parent, &q_canvas);
        // Dropped back where it came from, or not dropped on an input (below): the picked-up
        // wire shows again until the app says otherwise.
        if let Some((we, _)) = d.detached
            && let Ok(mut w) = commands.get_entity(we)
        {
            w.insert(Visibility::Inherited);
        }
        let Some(canvas) = canvas else {
            continue;
        };
        let (Ok(c), Ok(from)) = (q_canvas.get(canvas), q_sock.get(d.from)) else {
            continue;
        };
        let Some(at) = canvas_point(ev.pointer.position, canvas, &q_geo) else {
            continue;
        };
        // Off the canvas (on the 3D view): the app sees what it was dropped on.
        let size = q_geo
            .get(canvas)
            .map_or(Vec2::ZERO, |(n, _)| n.size() * n.inverse_scale_factor());
        if at.x < 0.0 || at.y < 0.0 || at.x > size.x || at.y > size.y {
            commands.trigger(WireDroppedOutside {
                entity: canvas,
                from: d.from,
                position: ev.pointer.position,
            });
            continue;
        }
        // The nearest input of the same type within SNAP px on screen.
        let mut best: Option<(f32, Entity)> = None;
        for (s, sock) in &q_socket {
            // (An output or input of any type meets any wire: the app sorts out which it can
            // use.)
            if sock.side != SocketSide::In
                || (sock.ty != from.ty && sock.ty != ANY_TYPE && from.ty != ANY_TYPE)
            {
                continue;
            }
            if canvas_of(s, &q_parent, &q_canvas) != Some(canvas) {
                continue;
            }
            let Ok((sn, sg)) = q_geo.get(s) else { continue };
            let Ok((cn, cg)) = q_geo.get(canvas) else {
                continue;
            };
            let sc = cn.inverse_scale_factor();
            let canvas_tl = cg.translation * sc - cn.size() * sc / 2.0;
            let p = sg.translation * sn.inverse_scale_factor() - canvas_tl;
            let dist = p.distance(at);
            if dist <= SNAP + SOCKET * c.view.zoom && best.is_none_or(|(b, _)| dist < b) {
                best = Some((dist, s));
            }
        }
        let replaces = d.detached.map(|(_, old)| old);
        match best {
            Some((_, to)) if Some(to) == replaces => {}
            Some((_, to)) => {
                commands.trigger(WireConnect {
                    entity: canvas,
                    from: d.from,
                    to,
                    replaces,
                });
            }
            None => {
                if let Some(old) = replaces {
                    commands.trigger(WireDisconnect {
                        entity: canvas,
                        from: d.from,
                        to: old,
                    });
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Static copies

/// The root of a copy of a dialog shown for looks only (a node of a feature not being edited):
/// everything under it is marked [`StaticCopy`] and left out of keyboard navigation, so the
/// systems that keep the live dialog in step can leave it alone (`Without<StaticCopy>`).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct StaticCopyRoot;

/// In a [`StaticCopyRoot`].
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct StaticCopy;

#[allow(clippy::type_complexity)]
fn mark_static_copies(
    q_root: Query<
        Entity,
        (
            With<StaticCopyRoot>,
            Or<(Added<StaticCopyRoot>, Changed<Children>)>,
        ),
    >,
    q_children: Query<&Children>,
    q_marked: Query<(), With<StaticCopy>>,
    mut commands: Commands,
) {
    for root in &q_root {
        for e in std::iter::once(root).chain(q_children.iter_descendants(root)) {
            if !q_marked.contains(e) {
                commands
                    .entity(e)
                    .insert(StaticCopy)
                    .remove::<bevy::input_focus::tab_navigation::TabIndex>();
            }
        }
    }
}

#[cfg(test)]
mod tests {

    /// Dashes end, and stay bounded, far from the origin and at tiny dash lengths (the pattern
    /// by count, never by a step that rounds to nothing).
    #[test]
    fn dashes_end_far_out_and_at_any_zoom() {
        let far = [
            Vec2::new(1.0e6, 5.0),
            Vec2::new(1.0e6 + 300.0, 5.0),
            Vec2::new(1.0e6 + 300.0, 900.0),
        ];
        let d = dashes(&far, 7.0, 5.0);
        assert!(!d.is_empty() && d.len() < 200);
        let tiny = dashes(&[Vec2::ZERO, Vec2::new(1.0e7, 0.0)], 1e-3, 1e-3);
        assert!(tiny.len() <= 100_000);
    }

    /// A dashed wire is dashed along its whole route: on an L with long legs every gap is a
    /// gap's length, the corner is covered, and the dashes lie on the route.
    #[test]
    fn a_dashed_route_has_no_gap_longer_than_a_gap() {
        let pts = [Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(100.0, 61.0)];
        let d = dashes(&pts, 7.0, 5.0);
        // The ink, by arc length.
        let at = |p: Vec2| {
            if p.y.abs() < 1e-4 { p.x } else { 100.0 + p.y }
        };
        let mut spans: Vec<(f32, f32)> = d.iter().map(|(a, b)| (at(*a), at(*b))).collect();
        spans.sort_by(|x, y| x.0.total_cmp(&y.0));
        assert!(spans[0].0 < 1e-4, "it starts with a dash");
        for w in spans.windows(2) {
            assert!(
                w[1].0 - w[0].1 <= 5.0 + 1e-3,
                "a gap of {}",
                w[1].0 - w[0].1
            );
        }
        assert!(
            spans.last().unwrap().1 > 161.0 - 5.0 - 1e-3,
            "it reaches the end"
        );
        // Round the corner: some dash ends at it and the next leg's starts there.
        assert!(spans.iter().any(|(a, b)| *a < 100.0 && *b > 99.999));
        for (a, b) in &d {
            for p in [a, b] {
                assert!(
                    p.y.abs() < 1e-4 || (p.x - 100.0).abs() < 1e-4,
                    "{p} is off the route"
                );
            }
        }
    }

    use super::*;

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut v = PanZoom {
            pan: Vec2::new(10.0, 20.0),
            zoom: 0.5,
        };
        let at = Vec2::new(200.0, 100.0);
        let g = v.to_graph(at);
        v.zoom_at(at, 1.5);
        assert!((v.zoom - 0.75).abs() < 1e-6);
        assert!(v.to_screen(g).distance(at) < 1e-3);
        // Clamped to the range.
        v.zoom_at(at, 100.0);
        assert_eq!(v.zoom, MAX_ZOOM);
        assert!(v.to_screen(g).distance(at) < 1e-3);
        v.zoom_at(at, 1e-6);
        assert_eq!(v.zoom, MIN_ZOOM);
    }

    #[test]
    fn fit_frames_the_bounds() {
        let b = Rect::new(0.0, 0.0, 2000.0, 1000.0);
        let v = PanZoom::fit(b, Vec2::new(800.0, 600.0), 20.0);
        assert!(v.zoom < 1.0);
        let (lo, hi) = (v.to_screen(b.min), v.to_screen(b.max));
        assert!(lo.x >= 19.9 && lo.y >= 19.9 && hi.x <= 780.1 && hi.y <= 580.1);
        // A small graph isn't blown up past 1×.
        let v = PanZoom::fit(
            Rect::new(0.0, 0.0, 10.0, 10.0),
            Vec2::new(800.0, 600.0),
            20.0,
        );
        assert_eq!(v.zoom, 1.0);
        assert!(
            v.to_screen(Vec2::new(5.0, 5.0))
                .distance(Vec2::new(400.0, 300.0))
                < 1e-3
        );
    }

    #[test]
    fn the_grid_follows_its_style() {
        let g = |style| CanvasGrid {
            step: 20.0,
            line: Color::WHITE,
            mark: Color::WHITE,
            style,
        };
        let v = PanZoom::default();
        assert_eq!(grid_params(&g(GridStyle::Off), &v, 1.0).step.z, 0.0);
        assert_eq!(grid_params(&g(GridStyle::Crossed), &v, 1.0).step.z, 1.0);
        assert_eq!(grid_params(&g(GridStyle::Lines), &v, 1.0).step.z, 2.0);
    }

    #[test]
    fn the_grid_spaces_out_when_zoomed_out() {
        assert_eq!(grid_step(20.0, 1.0), 20.0);
        // At a quarter, 20 units would be 5 px apart: every 4th line, 20 px apart.
        assert_eq!(grid_step(20.0, 0.25), 80.0);
        assert!(grid_step(20.0, 0.1) * 0.1 >= 12.0);
    }

    /// Every leg of a trace is horizontal, vertical or at 45°.
    fn octilinear(p: &[Vec2]) -> bool {
        p.windows(2).all(|w| {
            let d = w[1] - w[0];
            d.x.abs() < 1e-3 || d.y.abs() < 1e-3 || (d.x.abs() - d.y.abs()).abs() < 1e-3
        })
    }

    #[test]
    fn traces_run_straight_and_at_45() {
        for (a, b) in [
            (Vec2::ZERO, Vec2::new(300.0, 80.0)),
            (Vec2::ZERO, Vec2::new(300.0, -40.0)),
            (Vec2::ZERO, Vec2::new(300.0, 0.0)),
            // Back left, and too close for the 45° run.
            (Vec2::new(300.0, 0.0), Vec2::new(0.0, 200.0)),
            (Vec2::ZERO, Vec2::new(40.0, 300.0)),
        ] {
            let p = chamfered(&trace_points(a, b), 10.0);
            assert_eq!(p[0], a);
            assert_eq!(*p.last().unwrap(), b);
            assert!(octilinear(&p), "{a} → {b}: {p:?}");
            // It leaves the output and enters the input horizontally.
            assert!((p[1].y - a.y).abs() < 1e-3 && p[1].x > a.x);
            let n = p.len();
            assert!((p[n - 2].y - b.y).abs() < 1e-3 && p[n - 2].x < b.x);
        }
    }

    #[test]
    fn right_angles_are_cut_at_45() {
        let p = chamfered(
            &[Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(100.0, 100.0)],
            10.0,
        );
        assert_eq!(
            p,
            vec![
                Vec2::ZERO,
                Vec2::new(90.0, 0.0),
                Vec2::new(100.0, 10.0),
                Vec2::new(100.0, 100.0)
            ]
        );
        // A 45° bend stays as it is.
        let q = [Vec2::ZERO, Vec2::new(50.0, 0.0), Vec2::new(100.0, 50.0)];
        assert_eq!(chamfered(&q, 10.0), q.to_vec());
    }

    #[test]
    fn wires_run_from_end_to_end() {
        let (a, b) = (Vec2::new(0.0, 0.0), Vec2::new(100.0, 50.0));
        let p = wire_points(a, b, 10);
        assert_eq!(p.len(), 11);
        assert!(p[0].distance(a) < 1e-4 && p[10].distance(b) < 1e-4);
        // It leaves the output rightwards and enters the input from the left.
        assert!(p[1].x > a.x && (p[1].y - a.y).abs() < p[1].x - a.x);
        assert!(p[9].x < b.x);
        // A wire going back left still loops out to the right first.
        let p = wire_points(Vec2::new(100.0, 0.0), Vec2::new(0.0, 0.0), 10);
        assert!(p[1].x > 100.0);
    }
}
