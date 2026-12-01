//! A tool at work, small, in the card its toolbar button's tooltip grows into (#377): up to
//! three little views side by side, each showing the tool doing its work over and over. For
//! Extrude: **New / Add**, **Remove** and **Intersect**, each a block and a circle on its top
//! face that is extruded to a growing depth.
//!
//! - **What is shown is the app's own picture.** A Part Studio tool's example
//!   ([`cadrs_core::samples::tool_examples`]) is a short feature list that the kernel rebuilds at
//!   every step of its motion, drawn as the viewport draws parts
//!   ([`crate::parts::part_base_mesh`] lit by [`PartShading`], the same edges), by a camera of
//!   its own on [`DEMO_LAYER`] into an image the card shows ([`cadrs_ui::TooltipFigure`]).
//!   Nothing is recorded, so it follows the kernel and the look of the app, and has no words to
//!   translate but its captions.
//! - **It moves smoothly.** A value is run through [`tool_examples::STEPS`] steps, eased in and out. They are
//!   built coarse to fine ([`build_order`]), so it plays from the first few, in steps that halve
//!   as the rest arrive. A tool with nothing to run shows before and after.
//! - **It turns a little with the pointer**: the view leans toward where the pointer is on the
//!   button, so the solids read as solids.
//! - **It keeps the app awake while it shows** (the app sleeps while idle, `crate::awake`).
//! - **It costs nothing until asked for, and the app never waits for it.** The steps are asked
//!   of the kernel from the moment the pointer is on the button, a step of each view at a time,
//!   and taken as they arrive (the kernel works on its own thread, in the app in its own
//!   process), then kept for the last few tools looked at ([`KEPT`]); the camera draws only
//!   while a card shows the picture.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::text::FontWeight;
use cadrs_core::Part;
use cadrs_core::samples::tool_examples::{self, Example, Ghost};
use cadrs_ui::Theme;
use cadrs_ui::i18n::tr;

use crate::GizmoGroups;
use crate::camera::{StandardView, ViewState};
use crate::part_shading::PartShading;

pub struct ToolDemoPlugin;

impl Plugin for ToolDemoPlugin {
    fn build(&self, app: &mut App) {
        app.gizmo_group::<DemoGizmos>()
            .init_resource::<Demo>()
            .add_systems(Startup, setup)
            .add_systems(Update, (fill_figures, build_frames, play).chain());
    }
}

/// The render layer of the demo's scene (the others: `view_cube`'s, `thumbnail`'s,
/// `viewport`'s, `repair`'s, `eda`'s, `sheetmetal_table`'s).
const DEMO_LAYER: usize = 11;

/// The picture is drawn at this many pixels a logical pixel (and shown at its logical size).
const SS: u32 = 2;

/// The picture's height (logical px); its width is the card's ([`cadrs_ui::tooltip::FIGURE_WIDTH`]).
const HEIGHT: f32 = 96.0;

/// Seconds a value takes to run, and stays at its end before it starts over.
const GROW: f32 = 1.8;
const HOLD: f32 = 1.0;

/// How far the view turns to the pointer at the button's edge (degrees about the vertical, and
/// up or down), and how fast it follows (per second).
const SWAY: Vec2 = Vec2::new(9.0, 6.0);
const SWAY_RATE: f32 = 7.0;

/// The examples of this many tools are kept built (the last looked at); an older one's is
/// let go, and built again if its button is looked at again.
const KEPT: usize = 4;

#[derive(Default, Reflect, GizmoConfigGroup)]
struct DemoGizmos;

/// A view's width (logical px) in a picture of `panes` views: a third of the picture, or half
/// of it for one or two.
fn pane_width(panes: usize) -> f32 {
    cadrs_ui::tooltip::FIGURE_WIDTH / panes.clamp(2, 3) as f32
}

/// World mm per logical px for an example: its span across a view's width.
fn scale_of(example: &Example) -> f32 {
    example.span as f32 / pane_width(example.panes.len())
}

/// Where view `k` of `n` has its middle in the scene: they stand side by side on the picture.
fn offset(k: usize, n: usize, view: &ViewState) -> Vec3 {
    view.right() * (k as f32 - (n as f32 - 1.0) / 2.0) * pane_width(n) * view.scale
}

/// A pane's caption in the interface's language.
fn caption(keys: &[&str]) -> String {
    keys.iter().map(|k| tr(k)).collect::<Vec<_>>().join(" / ")
}

/// The step shown `t` seconds into a round of `steps`: running for [`GROW`], slowly at first
/// and at the end, then the last for [`HOLD`].
fn frame_at(t: f32, steps: usize) -> usize {
    let last = steps.saturating_sub(1);
    ((run_at(t) * last as f32).round() as usize).min(last)
}

/// How far a round is `t` seconds in (0 to 1): running for [`GROW`], slowly at first and at
/// the end, then at its end for [`HOLD`].
fn run_at(t: f32) -> f32 {
    let x = (t.rem_euclid(GROW + HOLD) / GROW).min(1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Where step `k` of `steps` is in the motion (0 to 1).
fn x_of(k: usize, steps: usize) -> f64 {
    if steps < 2 {
        1.0
    } else {
        k as f64 / (steps - 1) as f64
    }
}

/// The order `steps` steps are built in: the last and the first, then the ones halfway between
/// those built, and so on, so what is built is always spread over the whole motion.
fn build_order(steps: usize) -> Vec<usize> {
    if steps < 2 {
        return (0..steps).collect();
    }
    let mut order = vec![steps - 1, 0];
    let mut step = steps / 2;
    loop {
        for k in (0..steps).step_by(step.max(1)) {
            if !order.contains(&k) {
                order.push(k);
            }
        }
        if step <= 1 {
            return order;
        }
        step /= 2;
    }
}

/// The view an example is seen from: the isometric view at its scale, turned by `sway`
/// (degrees about the vertical, and up).
fn view(example: &Example, sway: Vec2) -> ViewState {
    // A sketch tool's is seen from above, and leans half as much (a drawing, not a solid):
    // off the vertical whichever way the pointer is, as nothing is above straight above.
    let mut v = if example.flat {
        let mut v = ViewState::standard(StandardView::Top);
        v.azimuth += sway.x * 0.5;
        v.elevation -= sway.y.abs() * 0.5;
        v
    } else {
        let mut v = ViewState::standard(StandardView::Isometric);
        v.azimuth += sway.x;
        v.elevation += sway.y;
        v
    };
    v.scale = scale_of(example);
    v.focus = Vec3::new(
        example.focus[0] as f32,
        example.focus[1] as f32,
        example.focus[2] as f32,
    );
    v
}

/// One step of one pane, built: its parts (for their edges, which depend on the view), their
/// meshes (hidden but for the step shown) and those of what is see-through behind them
/// ([`Ghost::Before`]).
#[derive(Default)]
struct Frame {
    parts: Vec<Part>,
    meshes: Vec<Entity>,
    ghosts: Vec<Entity>,
    /// The step's own build has come (its ghost may come before it).
    built: bool,
}

/// A pane of a tool's example, as far as it is built.
struct PaneState {
    /// The base's parts, once built.
    base: Option<Vec<Part>>,
    base_asked: bool,
    /// The base see-through ([`Ghost::Base`]).
    ghost: Vec<Entity>,
    frames: Vec<Frame>,
    order: Vec<usize>,
    /// How many of `order` the kernel has been asked for.
    asked: usize,
    /// The step last shown.
    was: Option<usize>,
}

impl PaneState {
    /// The step to show for step `at`: that one, else the nearest built below it, else above.
    fn nearest(&self, at: usize) -> Option<usize> {
        let n = self.frames.len();
        (0..=at.min(n.saturating_sub(1)))
            .rev()
            .chain(at + 1..n)
            .find(|k| self.frames[*k].built)
    }

    fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.ghost.iter().copied().chain(
            self.frames
                .iter()
                .flat_map(|f| f.meshes.iter().chain(&f.ghosts).copied()),
        )
    }
}

/// A tool's example and what is built of it.
struct Tool {
    name: String,
    example: Example,
    panes: Vec<PaneState>,
}

impl Tool {
    fn new(name: &str, example: Example) -> Self {
        let panes = example
            .panes
            .iter()
            .map(|p| {
                // A drawn pane has nothing to build: it is ready as it is.
                let drawn = p.base.is_empty() && p.steps == 1 && p.motion.is_none();
                PaneState {
                    base: drawn.then(Vec::new),
                    base_asked: drawn,
                    ghost: Vec::new(),
                    frames: (0..p.steps)
                        .map(|_| Frame {
                            built: drawn,
                            ..Default::default()
                        })
                        .collect(),
                    order: build_order(p.steps),
                    asked: if drawn { p.steps } else { 0 },
                    was: None,
                }
            })
            .collect();
        Self {
            name: name.to_string(),
            example,
            panes,
        }
    }

    fn ready(&self) -> bool {
        self.panes.iter().any(|p| p.frames.iter().any(|f| f.built))
    }
}

#[derive(Resource, Default)]
struct Demo {
    image: Handle<Image>,
    /// The tools whose examples are kept, the last looked at last.
    tools: Vec<Tool>,
    /// The tool whose example is being built: the pointer has been on its button.
    wanted: Option<String>,
    /// The tool whose picture a card shows.
    shown: Option<String>,
    /// Seconds since it was last shown from the start.
    t: f32,
    /// How far the view is turned to the pointer ([`SWAY`]).
    sway: Vec2,
}

impl Demo {
    fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }

    /// Makes `name` the tool being built, the newest of those kept; the entities of one let go
    /// are returned to be despawned.
    fn want(&mut self, name: &str) -> Vec<Entity> {
        let mut gone = Vec::new();
        if self.wanted.as_deref() == Some(name) {
            return gone;
        }
        if let Some(i) = self.tools.iter().position(|t| t.name == name) {
            let tool = self.tools.remove(i);
            self.tools.push(tool);
        } else if let Some(example) = tool_examples::example(name) {
            self.tools.push(Tool::new(name, example));
            while self.tools.len() > KEPT {
                let old = self.tools.remove(0);
                gone.extend(old.panes.iter().flat_map(|p| p.entities()));
            }
        } else {
            return gone;
        }
        self.wanted = Some(name.to_string());
        gone
    }
}

#[derive(Component)]
struct DemoCamera;

/// The picture in a card (the button the card is of).
#[derive(Component)]
struct DemoFigure {
    button: Entity,
    /// Its example ([`tool_examples::key`]).
    key: String,
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut demo: ResMut<Demo>,
    mut store: ResMut<GizmoConfigStore>,
) {
    let width = cadrs_ui::tooltip::FIGURE_WIDTH;
    let mut image = Image::new_target_texture(
        width as u32 * SS,
        HEIGHT as u32 * SS,
        TextureFormat::Rgba8UnormSrgb,
        None,
    );
    image.asset_usage = RenderAssetUsages::default();
    demo.image = images.add(image);

    let (config, _) = store.config_mut::<DemoGizmos>();
    config.render_layers = RenderLayers::layer(DEMO_LAYER);
    config.line.width = 1.1 * SS as f32;

    let v = ViewState::standard(StandardView::Isometric);
    commands.spawn((
        Name::new("tool-demo-camera"),
        DemoCamera,
        Camera3d::default(),
        RenderTarget::Image(demo.image.clone().into()),
        Camera {
            order: -3,
            is_active: false,
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::WindowSize,
            scale: v.scale / SS as f32,
            near: 0.0,
            far: crate::camera::camera_far(v.scale),
            ..OrthographicProjection::default_3d()
        }),
        Tonemapping::None,
        DebandDither::Disabled,
        RenderLayers::layer(DEMO_LAYER),
        Transform::from_translation(v.camera_position()).with_rotation(v.rotation()),
    ));
}

/// The card of a button whose tool has an example gets the picture and its captions. The
/// example's steps are wanted as soon as the pointer is on the button, before the card.
fn fill_figures(
    q_new: Query<(Entity, &cadrs_ui::TooltipFigure), Added<cadrs_ui::TooltipFigure>>,
    q_shown: Query<&DemoFigure>,
    q_buttons: Query<(&Name, &Hovered, &cadrs_ui::Tooltip), With<cadrs_ui::ToolTooltip>>,
    theme: Res<Theme>,
    mut demo: ResMut<Demo>,
    mut commands: Commands,
) {
    let mut gone = Vec::new();
    // A button's example: its own, or the one of the tool its tooltip names.
    let key_of = |name: &Name, tooltip: &cadrs_ui::Tooltip| {
        tool_examples::key(name.as_str(), &cadrs_ui::i18n::english_of(&tooltip.text))
    };
    if let Some(key) = q_buttons
        .iter()
        .filter(|(_, h, _)| h.get())
        .find_map(|(n, _, t)| key_of(n, t))
        && demo.wanted.as_deref() != Some(key.as_str())
    {
        gone.extend(demo.want(&key));
    }
    let mut filled = None;
    for (slot, figure) in &q_new {
        let Some(key) = q_buttons
            .get(figure.0)
            .ok()
            .and_then(|(n, _, t)| key_of(n, t))
        else {
            continue;
        };
        gone.extend(demo.want(&key));
        let Some(tool) = demo.tool(&key) else {
            continue;
        };
        let t = &*theme;
        let image = demo.image.clone();
        let n = tool.example.panes.len();
        let captions: Vec<String> = tool
            .example
            .panes
            .iter()
            .map(|p| caption(p.caption))
            .collect();
        let width = cadrs_ui::tooltip::FIGURE_WIDTH;
        commands
            .entity(slot)
            .insert(DemoFigure {
                button: figure.0,
                key: key.clone(),
            })
            .with_children(|c| {
                c.spawn((
                    Name::new("tool-demo-image"),
                    ImageNode::new(image),
                    Node {
                        width: Val::Px(width),
                        height: Val::Px(HEIGHT),
                        ..default()
                    },
                    Pickable::IGNORE,
                ));
                if captions.iter().all(|c| c.is_empty()) {
                    return;
                }
                c.spawn((
                    Name::new("tool-demo-captions"),
                    Node {
                        width: Val::Px(width),
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    Pickable::IGNORE,
                ))
                .with_children(|r| {
                    for text in captions {
                        r.spawn((
                            Node {
                                width: Val::Px(pane_width(n)),
                                justify_content: JustifyContent::Center,
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|cell| {
                            cell.spawn((
                                t.text(text, t.font_sm, FontWeight::MEDIUM, t.tooltip_foreground),
                                Pickable::IGNORE,
                            ));
                        });
                    }
                });
            });
        filled = Some(key);
    }
    for e in gone {
        commands.entity(e).try_despawn();
    }
    // (A card filled this frame has its mark from the next.)
    let shown = filled.or_else(|| q_shown.iter().next().map(|f| f.key.clone()));
    if demo.shown != shown {
        // Each showing starts from the beginning.
        if shown.is_some() {
            demo.t = 0.0;
            for tool in &mut demo.tools {
                for pane in &mut tool.panes {
                    pane.was = None;
                }
            }
        }
        demo.shown = shown;
    }
}

/// A pose as a transform: its turns in order, then its shift.
fn matrix(pose: &tool_examples::Pose) -> Mat4 {
    let v = |p: [f64; 3]| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
    let mut m = Mat4::IDENTITY;
    for turn in &pose.turns {
        let (through, axis) = (v(turn.through), v(turn.axis).normalize_or_zero());
        m = Mat4::from_translation(through)
            * Mat4::from_axis_angle(axis, (turn.angle as f32).to_radians())
            * Mat4::from_translation(-through)
            * m;
    }
    Mat4::from_translation(v(pose.shift)) * m
}

/// What the kernel was asked for.
#[derive(Clone, Copy, PartialEq)]
enum What {
    Base,
    Step(usize),
    /// The step's list without the tool's feature ([`Ghost::Before`]).
    Before(usize),
}

struct Asked {
    tool: String,
    pane: usize,
    what: What,
    build: cadrs_core::rebuild::Pending,
}

/// Has the kernel build the steps still missing of the tool wanted, coarse to fine, and takes
/// them as they arrive. Nothing here waits for it: the kernel works on its own thread (in the
/// app, in its own process), a step of each view at a time so a rebuild of the document open
/// is never far back in its queue.
fn build_frames(
    mut demo: ResMut<Demo>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PartShading>>,
    mut shared: Local<Option<(Handle<PartShading>, Handle<PartShading>)>>,
    mut asked: Local<Vec<Asked>>,
    mut commands: Commands,
) {
    if demo.wanted.is_none() && asked.is_empty() {
        return;
    }
    // The viewport's part materials: opaque, and blended for what is see-through.
    let (solid, ghostly) = shared
        .get_or_insert_with(|| {
            (
                materials.add(PartShading::new(false, false)),
                materials.add(PartShading::new(true, true)),
            )
        })
        .clone();
    let spawn = |part: &Part, ghost: bool, meshes: &mut Assets<Mesh>, commands: &mut Commands| {
        let bases: Vec<crate::parts::FaceBase> = crate::parts::face_bases(part, &[], &[])
            .into_iter()
            .map(|b| crate::parts::FaceBase {
                alpha: if ghost { 0.2 } else { 1.0 },
                ..b
            })
            .collect();
        let mesh = meshes.add(crate::parts::part_base_mesh(part, ghost, &bases));
        commands
            .spawn((
                Name::new("tool-demo-part"),
                Mesh3d(mesh),
                MeshMaterial3d(if ghost {
                    ghostly.clone()
                } else {
                    solid.clone()
                }),
                Transform::IDENTITY,
                Visibility::Hidden,
                RenderLayers::layer(DEMO_LAYER),
            ))
            .id()
    };
    // What has arrived.
    let mut waiting = Vec::new();
    for mut a in asked.drain(..) {
        let Some(build) = a.build.poll() else {
            waiting.push(a);
            continue;
        };
        if !build.errors.is_empty() {
            warn!(
                "the {} example (view {}): {:?}",
                a.tool, a.pane, build.errors
            );
        }
        // (A tool let go meanwhile: nothing to keep.)
        let Some(tool) = demo.tools.iter_mut().find(|t| t.name == a.tool) else {
            continue;
        };
        let ghost = tool.example.panes[a.pane].ghost;
        let pane = &mut tool.panes[a.pane];
        match a.what {
            What::Base => {
                if ghost == Ghost::Base {
                    pane.ghost = build
                        .parts
                        .iter()
                        .map(|p| spawn(p, true, &mut meshes, &mut commands))
                        .collect();
                }
                pane.base = Some(build.parts.clone());
            }
            What::Step(k) => {
                let frame = &mut pane.frames[k];
                frame.meshes = build
                    .parts
                    .iter()
                    .map(|p| spawn(p, false, &mut meshes, &mut commands))
                    .collect();
                frame.parts = build.parts.clone();
                frame.built = true;
            }
            What::Before(k) => {
                pane.frames[k].ghosts = build
                    .parts
                    .iter()
                    .map(|p| spawn(p, true, &mut meshes, &mut commands))
                    .collect();
            }
        }
    }
    *asked = waiting;
    if !asked.is_empty() {
        return;
    }
    // The next: each view's base, then a step of each.
    let Some(name) = demo.wanted.clone() else {
        return;
    };
    let Some(tool) = demo.tools.iter_mut().find(|t| t.name == name) else {
        return;
    };
    let mut done = true;
    for (i, (pane, state)) in tool.example.panes.iter().zip(&mut tool.panes).enumerate() {
        let mut ask = |what: What, features: Vec<cadrs_core::Feature>| {
            asked.push(Asked {
                tool: name.clone(),
                pane: i,
                what,
                build: cadrs_core::rebuild::request(features),
            });
        };
        if !state.base_asked {
            state.base_asked = true;
            ask(What::Base, pane.base.clone());
            done = false;
            continue;
        }
        let Some(base) = state.base.as_ref() else {
            continue;
        };
        let Some(k) = state.order.get(state.asked).copied() else {
            continue;
        };
        state.asked += 1;
        done = false;
        let Some(list) = (pane.at)(base, x_of(k, pane.steps)) else {
            warn!("the {name} example (view {i}): an edge or face it picks isn't there");
            continue;
        };
        if pane.ghost == Ghost::Before {
            ask(
                What::Before(k),
                list[..list.len().saturating_sub(1)].to_vec(),
            );
        }
        ask(What::Step(k), list);
    }
    if done {
        demo.wanted = None;
    }
}

/// `CADRS_TOOL_DEMO_AT=<0…1>`: every example stands still at that point of its motion (to look
/// at one, or to take its picture).
struct Frozen(Option<f32>);

impl Default for Frozen {
    fn default() -> Self {
        Self(
            std::env::var("CADRS_TOOL_DEMO_AT")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .map(|x| x.clamp(0.0, 1.0)),
        )
    }
}

/// Shows each pane's step for the time, turns the view to the pointer, draws the edges and the
/// lines over them, and runs the camera only while a card shows the picture.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn play(
    time: Res<Time>,
    mut demo: ResMut<Demo>,
    mut q_cam: Query<(&mut Camera, &mut Transform, &mut Projection), With<DemoCamera>>,
    mut q_parts: Query<(&mut Visibility, &mut Transform), Without<DemoCamera>>,
    q_figure: Query<&DemoFigure>,
    q_nodes: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform)>,
    windows: Query<&Window>,
    mut gizmos: Gizmos<DemoGizmos>,
    mut last: Local<Option<String>>,
    frozen: Local<Frozen>,
    mut redraw: MessageWriter<bevy::window::RequestRedraw>,
) {
    // It moves on its own: with a window the app sleeps while nothing happens
    // (`cadrs_harness::idle`, a frame every 250 ms), so it asks for each next frame while a
    // card shows it, or it would play at four frames a second under a pointer at rest.
    if demo.shown.is_some() {
        redraw.write(bevy::window::RequestRedraw);
    }
    let shown = demo.shown.clone();
    // Another tool's picture (or none): the one before is put away.
    if *last != shown {
        if let Some(old) = last.as_deref().and_then(|n| demo.tool(n)) {
            for e in old.panes.iter().flat_map(|p| p.entities()) {
                if let Ok((mut vis, _)) = q_parts.get_mut(e) {
                    *vis = Visibility::Hidden;
                }
            }
        }
        *last = shown.clone();
    }
    let on = shown
        .as_deref()
        .and_then(|n| demo.tool(n))
        .is_some_and(Tool::ready);
    for (mut cam, ..) in &mut q_cam {
        if cam.is_active != on {
            cam.is_active = on;
        }
    }
    let Some(name) = shown.filter(|_| on) else {
        return;
    };
    let dt = time.delta_secs();
    demo.t += dt;
    let t = demo.t;
    // Where the pointer is on the button, -1 to 1 across it each way: the view leans there.
    let pointer = q_figure
        .iter()
        .next()
        .and_then(|f| q_nodes.get(f.button).ok())
        .zip(windows.iter().find_map(|w| w.cursor_position()))
        .map(|((node, at), cursor)| {
            let s = node.inverse_scale_factor();
            let half = (node.size() * s / 2.0).max(Vec2::splat(1.0));
            ((cursor - at.translation * s) / half).clamp(Vec2::splat(-1.0), Vec2::splat(1.0))
        })
        .unwrap_or(Vec2::ZERO);
    let target = Vec2::new(pointer.x, -pointer.y) * SWAY;
    let sway = demo.sway.lerp(target, 1.0 - (-SWAY_RATE * dt).exp());
    demo.sway = sway;
    let Some(tool) = demo.tools.iter_mut().find(|t| t.name == name) else {
        return;
    };
    let v = view(&tool.example, sway);
    for (_, mut at, mut projection) in &mut q_cam {
        *at = Transform::from_translation(v.camera_position()).with_rotation(v.rotation());
        if let Projection::Orthographic(o) = &mut *projection {
            let scale = v.scale / SS as f32;
            if o.scale != scale {
                o.scale = scale;
                o.far = crate::camera::camera_far(v.scale);
            }
        }
    }

    // A little toward the viewer, clear of the faces they lie on.
    let lift = v.back() * 0.4;
    let edge = Color::srgb_u8(0x14, 0x14, 0x14);
    // The lines drawn over a pane, light on the dark scheme's card.
    let by = cadrs_ui::color_scheme::by_scheme;
    let sketch = by(
        Color::srgb_u8(0x1f, 0x5f, 0xc8),
        Color::srgb_u8(0x6c, 0xa6, 0xff),
    );
    let construction = Color::srgb_u8(0x8a, 0x93, 0xa0);
    let accent = by(
        Color::srgb_u8(0xe8, 0x6a, 0x10),
        Color::srgb_u8(0xff, 0x9a, 0x4a),
    );
    let dark = by(edge, Color::srgb_u8(0xe4, 0xe7, 0xec));
    let n = tool.example.panes.len();
    let show =
        |e: Entity,
         to: Transform,
         q: &mut Query<(&mut Visibility, &mut Transform), Without<DemoCamera>>| {
            if let Ok((mut vis, mut t)) = q.get_mut(e) {
                if *vis != Visibility::Visible {
                    *vis = Visibility::Visible;
                }
                *t = to;
            }
        };
    for (i, (pane, state)) in tool.example.panes.iter().zip(&mut tool.panes).enumerate() {
        // Each stands at its place on the picture, however the view is turned.
        let at = offset(i, n, &v);
        let step = match frozen.0 {
            Some(x) => (x * pane.steps.saturating_sub(1) as f32).round() as usize,
            None => frame_at(t, pane.steps),
        };
        let Some(k) = state.nearest(step) else {
            continue;
        };
        if state.was != Some(k) {
            if let Some(old) = state.was.map(|o| &state.frames[o]) {
                for e in old.meshes.iter().chain(&old.ghosts) {
                    if let Ok((mut vis, _)) = q_parts.get_mut(*e) {
                        *vis = Visibility::Hidden;
                    }
                }
            }
            state.was = Some(k);
        }
        let frame = &state.frames[k];
        let still = Transform::from_translation(at);
        for e in frame.ghosts.iter().chain(&state.ghost) {
            show(*e, still, &mut q_parts);
        }
        // Where a mate's parts are now (a part it doesn't name: where it was built).
        let poses = pane
            .motion
            .as_ref()
            .map(|m| m(frozen.0.map_or(t, |x| x * 3.0) as f64))
            .unwrap_or_default();
        for (j, part) in frame.parts.iter().enumerate() {
            let moved = poses.iter().find(|p| p.part == part.id).map(matrix);
            let to = moved.unwrap_or(Mat4::IDENTITY);
            if let Some(e) = frame.meshes.get(j) {
                show(
                    *e,
                    Transform::from_matrix(Mat4::from_translation(at) * to),
                    &mut q_parts,
                );
            }
            // Its edges as seen from the view, which a part that is turned sees turned back.
            let (_, turned, _) = to.to_scale_rotation_translation();
            let back = turned.inverse() * v.back();
            for line in crate::parts::part_lines_from(part, back, v.scale, false) {
                gizmos.linestrip(
                    line.into_iter().map(|q| to.transform_point3(q) + at + lift),
                    edge,
                );
            }
        }
        // What the tool takes (a sketch, in blue) and what it is told by (a plane, an axis).
        // (A drawn pane runs with the time itself, not in built steps.)
        let x = if pane.steps > 1 {
            x_of(k, pane.steps)
        } else {
            frozen.0.unwrap_or(run_at(t)) as f64
        };
        for line in (pane.lines)(x) {
            gizmos.linestrip(
                line.points
                    .iter()
                    .map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32) + at + lift * 2.0),
                match line.ink {
                    tool_examples::Ink::Sketch => sketch,
                    tool_examples::Ink::Construction => construction,
                    tool_examples::Ink::Accent => accent,
                    tool_examples::Ink::Pointer => dark,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::samples::tool_examples::STEPS;

    #[test]
    fn a_round_runs_then_holds() {
        assert_eq!(frame_at(0.0, STEPS), 0);
        // Eased: half way at half time, slower than that at the ends.
        assert_eq!(frame_at(GROW / 2.0, STEPS), (STEPS - 1).div_ceil(2));
        assert!(frame_at(GROW / 10.0, STEPS) < STEPS / 20);
        assert_eq!(frame_at(GROW + HOLD / 2.0, STEPS), STEPS - 1);
        assert_eq!(frame_at(GROW + HOLD + 0.001, STEPS), 0);
        // Before and after: the first, then the second for the rest of the round.
        assert_eq!(frame_at(0.1, 2), 0);
        assert_eq!(frame_at(GROW, 2), 1);
        assert_eq!(frame_at(GROW + HOLD - 0.01, 2), 1);
    }

    /// Every step is built once, the ends first and the rest spread out: after the first few,
    /// no gap is more than twice another.
    #[test]
    fn the_steps_are_built_coarse_to_fine() {
        let order = build_order(STEPS);
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..STEPS).collect::<Vec<_>>());
        assert_eq!(order[..2], [STEPS - 1, 0]);
        let mut first: Vec<usize> = order[..9].to_vec();
        first.sort_unstable();
        let gaps: Vec<usize> = first.windows(2).map(|w| w[1] - w[0]).collect();
        let (least, most) = (gaps.iter().min().unwrap(), gaps.iter().max().unwrap());
        assert!(most <= &(2 * least), "{first:?}");
        assert_eq!(build_order(2), [1, 0]);
        assert_eq!(x_of(0, 2), 0.0);
        assert_eq!(x_of(STEPS - 1, STEPS), 1.0);
    }

    /// The captions are in the catalog (a missing key shows as the key).
    #[test]
    fn every_caption_is_in_the_catalog() {
        for tool in tool_examples::TOOLS
            .iter()
            .chain(tool_examples::drawn::TOOLS)
        {
            let example = tool_examples::example(tool).unwrap();
            for pane in &example.panes {
                for key in pane.caption {
                    assert_ne!(&tr(key), key, "{tool}: no text for {key}");
                }
            }
            // Its views fit the picture.
            assert!(example.panes.len() <= 3, "{tool}");
        }
    }

    #[test]
    fn a_pose_turns_then_shifts() {
        use tool_examples::{Pose, Turn};
        let pose = Pose {
            part: cadrs_core::PartId::new(cadrs_core::FeatureId::new(), 0),
            turns: vec![Turn {
                through: [1.0, 0.0, 0.0],
                axis: [0.0, 0.0, 1.0],
                angle: 90.0,
            }],
            shift: [0.0, 0.0, 5.0],
        };
        // (2, 0, 0) a quarter turn about the vertical through (1, 0, 0), then up 5.
        let p = matrix(&pose).transform_point3(Vec3::new(2.0, 0.0, 0.0));
        assert!((p - Vec3::new(1.0, 1.0, 5.0)).length() < 1e-5, "{p}");
    }

    /// The tools kept are the last looked at.
    #[test]
    fn only_the_last_tools_looked_at_are_kept() {
        let mut demo = Demo::default();
        for tool in ["extrude", "fillet", "chamfer", "shell", "draft"] {
            demo.want(tool);
        }
        let names: Vec<&str> = demo.tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["fillet", "chamfer", "shell", "draft"]);
        demo.want("fillet");
        assert_eq!(demo.tools.last().unwrap().name, "fillet");
        assert_eq!(demo.wanted.as_deref(), Some("fillet"));
        // A button with no example changes nothing.
        demo.want("document-share");
        assert_eq!(demo.wanted.as_deref(), Some("fillet"));
    }
}
