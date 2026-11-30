//! A tool at work, small, in the card its toolbar button's tooltip grows into (#377): for
//! Extrude, three little Part Studio views side by side, **New / Add**, **Remove** and
//! **Intersect**, each a block and a circle on its top face that is extruded to a growing depth,
//! over and over.
//!
//! - **It is the Part Studio's own picture.** Each frame is a real rebuild of a small feature
//!   list (a sketch and an extrude of a block, a second sketch and the extrude shown, at one
//!   depth) by the kernel, drawn as the viewport draws parts ([`crate::parts::part_base_mesh`]
//!   lit by [`PartShading`], the same edges), by a camera of its own on [`DEMO_LAYER`] into an
//!   image the card shows ([`cadrs_ui::TooltipFigure`]). Nothing is recorded, so it follows
//!   the kernel and the look of the app, and has no words to translate but its captions.
//! - **It moves smoothly.** An extrude is shown at [`FRAMES`] depths, eased in and out. They
//!   are built coarse to fine ([`build_order`]), so it plays from the first few, in steps that
//!   halve as the rest arrive.
//! - **It turns a little with the pointer**: the view leans toward where the pointer is on the
//!   button, so the solids read as solids.
//! - **It keeps the app awake while it shows** (the app sleeps while idle, `crate::awake`).
//! - **It costs nothing until asked for, and the app never waits for it.** The frames are
//!   asked of the kernel from the moment the pointer is on the button, a depth's three views at
//!   a time, and taken as they arrive (the kernel works on its own thread, in the app in its
//!   own process: waiting for each on the main thread held every frame up for three round
//!   trips), then kept; the camera draws only while a card shows the picture.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::text::FontWeight;
use cadrs_core::commands::{AddExtrude, AddSketch, EditSketch, SetExtrude};
use cadrs_core::document::{BooleanOp, Document, ExtrudeFeature};
use cadrs_core::{Feature, FeatureId, History, Part};
use cadrs_sketch::{PlaneRef, SketchOp, Vec2 as SketchVec2};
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

/// World mm per logical px.
const SCALE: f32 = 0.62;

/// How many depths an extrude is shown at: one a frame at 60 a second, where it moves fastest.
const FRAMES: usize = 96;

/// Seconds an extrude takes to grow, and stays at its full depth before it starts over.
const GROW: f32 = 1.8;
const HOLD: f32 = 1.0;

/// How far the view turns to the pointer at the button's edge (degrees about the vertical, and
/// up or down), and how fast it follows (per second).
const SWAY: Vec2 = Vec2::new(9.0, 6.0);
const SWAY_RATE: f32 = 7.0;

/// The block: 40 × 30, 12 thick, its top face in the Top plane.
const BLOCK: (f64, f64, f64) = (40.0, 30.0, 12.0);

#[derive(Default, Reflect, GizmoConfigGroup)]
struct DemoGizmos;

/// One of the three views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Add,
    Remove,
    Intersect,
}

impl Pane {
    const ALL: [Pane; 3] = [Pane::Add, Pane::Remove, Pane::Intersect];

    fn op(self) -> BooleanOp {
        match self {
            Pane::Add => BooleanOp::Add,
            Pane::Remove => BooleanOp::Remove,
            Pane::Intersect => BooleanOp::Intersect,
        }
    }

    /// The circle that is extruded: its centre and radius. Intersect's hangs over the block's
    /// side, so what is kept is not just the circle's cylinder.
    fn circle(self) -> ([f64; 2], f64) {
        match self {
            Pane::Add | Pane::Remove => ([0.0, 0.0], 8.0),
            Pane::Intersect => ([11.0, 0.0], 13.0),
        }
    }

    /// The depth the extrude grows to. Add goes up from the block's top; Remove and Intersect
    /// go down into it (Remove stops short of its underside: a pocket).
    fn depth(self) -> f64 {
        match self {
            Pane::Add => 14.0,
            Pane::Remove => 9.0,
            Pane::Intersect => BLOCK.2,
        }
    }

    fn caption(self) -> String {
        match self {
            Pane::Add => format!("{} / {}", tr("model-op-new"), tr("common-add")),
            Pane::Remove => tr("common-remove"),
            Pane::Intersect => tr("model-op-intersect"),
        }
    }

    /// Where its view's middle is in the scene: the three stand side by side on the picture.
    fn offset(self, view: &ViewState) -> Vec3 {
        let k = Pane::ALL.iter().position(|p| *p == self).unwrap_or(0) as f32;
        view.right() * (k - 1.0) * pane_width() * SCALE
    }
}

/// A view's width (logical px).
fn pane_width() -> f32 {
    cadrs_ui::tooltip::FIGURE_WIDTH / Pane::ALL.len() as f32
}

/// The feature list of a pane's example with its extrude at `depth`: Sketch 1 and Extrude 1
/// make the block, Sketch 2 is the circle on its top, Extrude 2 the one shown.
fn features(pane: Pane, depth: f64) -> Vec<Feature> {
    let mut doc = Document::new("Extrude");
    let mut history = History::default();
    let element = doc.elements[0].id;
    let mut run = |doc: &mut Document, c: &dyn cadrs_core::Command| {
        // The example is fixed: its commands apply.
        let _ = history.execute(doc, c);
    };
    let mut sketch = |doc: &mut Document, op: SketchOp| {
        let feature = FeatureId::new();
        run(
            doc,
            &AddSketch {
                element,
                feature,
                plane: Some(PlaneRef::Top),
            },
        );
        run(
            doc,
            &EditSketch {
                element,
                feature,
                op,
            },
        );
        feature
    };
    let (w, h, thick) = BLOCK;
    let block = sketch(
        &mut doc,
        SketchOp::AddPolyline {
            points: vec![
                SketchVec2::new(-w / 2.0, -h / 2.0),
                SketchVec2::new(w / 2.0, -h / 2.0),
                SketchVec2::new(w / 2.0, h / 2.0),
                SketchVec2::new(-w / 2.0, h / 2.0),
            ],
            closed: true,
            construction: false,
            label: "Add rectangle",
        },
    );
    let ([cx, cy], radius) = pane.circle();
    let circle = sketch(
        &mut doc,
        SketchOp::AddCircle {
            center: SketchVec2::new(cx, cy),
            radius,
            construction: false,
        },
    );
    let mut extrude = |doc: &mut Document, extrude: ExtrudeFeature| {
        let feature = FeatureId::new();
        run(
            doc,
            &AddExtrude {
                element,
                feature,
                extrude: ExtrudeFeature::default(),
            },
        );
        run(
            doc,
            &SetExtrude {
                element,
                feature,
                extrude,
                label: "Extrude".into(),
            },
        );
    };
    // The block hangs under the Top plane, so the circle is on its top face.
    extrude(
        &mut doc,
        ExtrudeFeature {
            sketches: vec![block],
            depth: thick,
            depth_expr: format!("{thick} mm"),
            flip: true,
            ..Default::default()
        },
    );
    extrude(
        &mut doc,
        ExtrudeFeature {
            sketches: vec![circle],
            depth,
            depth_expr: format!("{depth} mm"),
            flip: pane != Pane::Add,
            op: pane.op(),
            ..Default::default()
        },
    );
    doc.element(element)
        .map(|e| e.features().to_vec())
        .unwrap_or_default()
}

/// The depth of frame `k`: from a sliver to the pane's full depth.
fn depth_at(pane: Pane, k: usize) -> f64 {
    pane.depth() * (k + 1) as f64 / FRAMES as f64
}

/// The frame shown `t` seconds into a round: growing for [`GROW`], slowly at first and at the
/// end, then the last for [`HOLD`].
fn frame_at(t: f32) -> usize {
    let x = (t.rem_euclid(GROW + HOLD) / GROW).min(1.0);
    let eased = x * x * (3.0 - 2.0 * x);
    ((eased * (FRAMES - 1) as f32).round() as usize).min(FRAMES - 1)
}

/// The order the frames are built in: the last and the first, then the ones halfway between
/// those built, and so on, so what is built is always spread over the whole motion.
fn build_order() -> Vec<usize> {
    let mut order = vec![FRAMES - 1, 0];
    let mut step = FRAMES / 2;
    loop {
        for k in (0..FRAMES).step_by(step.max(1)) {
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

/// The view all three are seen from: the isometric view at the picture's scale, turned by
/// `sway` (degrees about the vertical, and up).
fn view(sway: Vec2) -> ViewState {
    let mut v = ViewState::standard(StandardView::Isometric);
    v.scale = SCALE;
    v.azimuth += sway.x;
    v.elevation += sway.y;
    // (The middle of what a pane shows: a little under the block's top.)
    v.focus = Vec3::new(0.0, 0.0, -2.0);
    v
}

/// One depth of one pane, built: its parts (for their edges, which depend on the view) and
/// their meshes (hidden but for the frame shown).
struct Frame {
    parts: Vec<Part>,
    meshes: Vec<Entity>,
}

#[derive(Resource, Default)]
struct Demo {
    image: Handle<Image>,
    /// Each pane's frames, by depth; `None` until built.
    frames: [Vec<Option<Frame>>; 3],
    /// How many of [`build_order`] the kernel has been asked for (for every pane), and how
    /// many frames have arrived.
    built: usize,
    ready: usize,
    /// The block as Intersect's view shows it behind what is kept: see-through.
    ghost: Option<Entity>,
    /// The pointer has been on the button: the frames are wanted.
    wanted: bool,
    /// A card shows the picture.
    shown: bool,
    /// Seconds since it was last shown from the start.
    t: f32,
    /// How far the view is turned to the pointer ([`SWAY`]).
    sway: Vec2,
}

impl Demo {
    /// The frame of `pane` to show for depth `at`: that one, else the nearest built below it,
    /// else above.
    fn frame(&self, pane: Pane, at: usize) -> Option<(usize, &Frame)> {
        let frames = &self.frames[pane as usize];
        (0..=at.min(frames.len().saturating_sub(1)))
            .rev()
            .chain(at + 1..frames.len())
            .find_map(|k| Some((k, frames[k].as_ref()?)))
    }
}

#[derive(Component)]
struct DemoCamera;

/// The picture in a card (the button the card is of).
#[derive(Component)]
struct DemoFigure(Entity);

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

    let v = view(Vec2::ZERO);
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
/// example's frames are wanted as soon as the pointer is on the button, before the card.
fn fill_figures(
    q_new: Query<(Entity, &cadrs_ui::TooltipFigure), Added<cadrs_ui::TooltipFigure>>,
    q_names: Query<&Name>,
    q_shown: Query<(), With<DemoFigure>>,
    q_buttons: Query<(&Name, &Hovered), With<cadrs_ui::ToolTooltip>>,
    theme: Res<Theme>,
    mut demo: ResMut<Demo>,
    mut commands: Commands,
) {
    if !demo.wanted
        && q_buttons
            .iter()
            .any(|(n, h)| h.get() && n.as_str() == "extrude")
    {
        demo.wanted = true;
    }
    let mut filled = false;
    for (slot, figure) in &q_new {
        if q_names.get(figure.0).is_ok_and(|n| n.as_str() == "extrude") {
            let t = &*theme;
            let image = demo.image.clone();
            commands
                .entity(slot)
                .insert(DemoFigure(figure.0))
                .with_children(|c| {
                    c.spawn((
                        Name::new("tool-demo-image"),
                        ImageNode::new(image),
                        Node {
                            width: Val::Px(cadrs_ui::tooltip::FIGURE_WIDTH),
                            height: Val::Px(HEIGHT),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ));
                    c.spawn((
                        Name::new("tool-demo-captions"),
                        Node {
                            width: Val::Px(cadrs_ui::tooltip::FIGURE_WIDTH),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|r| {
                        for pane in Pane::ALL {
                            r.spawn((
                                Node {
                                    width: Val::Px(pane_width()),
                                    justify_content: JustifyContent::Center,
                                    ..default()
                                },
                                Pickable::IGNORE,
                            ))
                            .with_children(|cell| {
                                cell.spawn((
                                    t.text(
                                        pane.caption(),
                                        t.font_sm,
                                        FontWeight::MEDIUM,
                                        t.tooltip_foreground,
                                    ),
                                    Pickable::IGNORE,
                                ));
                            });
                        }
                    });
                });
            // Each showing starts from the beginning.
            demo.t = 0.0;
            filled = true;
        }
    }
    // (A card filled this frame has its mark from the next.)
    let shown = filled || !q_shown.is_empty();
    if demo.shown != shown {
        demo.shown = shown;
    }
    if shown && !demo.wanted {
        demo.wanted = true;
    }
}

/// A frame (or the ghost block, `None`) the kernel is building.
struct Asked {
    frame: Option<(Pane, usize)>,
    build: cadrs_core::rebuild::Pending,
}

/// Has the kernel build the frames still missing, coarse to fine, and takes them as they
/// arrive. Nothing here waits for it: the kernel works on its own thread (in the app, in its
/// own process), a depth's three views at a time so a rebuild of the document open is never
/// far back in its queue.
fn build_frames(
    mut demo: ResMut<Demo>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<PartShading>>,
    mut shared: Local<Option<(Handle<PartShading>, Handle<PartShading>)>>,
    mut order: Local<Vec<usize>>,
    mut asked: Local<Vec<Asked>>,
    mut commands: Commands,
) {
    if order.is_empty() {
        *order = build_order();
    }
    if !demo.wanted || (demo.built >= order.len() && asked.is_empty()) {
        return;
    }
    if demo.frames[0].is_empty() {
        for frames in &mut demo.frames {
            frames.resize_with(FRAMES, || None);
        }
        // What Intersect keeps is seen inside the block it was: the block as a ghost (its
        // features without the last, the extrude shown).
        let all = features(Pane::Intersect, 1.0);
        asked.push(Asked {
            frame: None,
            build: cadrs_core::rebuild::request(all[..all.len().saturating_sub(1)].to_vec()),
        });
    }
    // The viewport's part materials: opaque, and blended for the ghost.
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
            warn!("the Extrude example ({:?}): {:?}", a.frame, build.errors);
        }
        match a.frame {
            None => {
                if let Some(part) = build.parts.first() {
                    demo.ghost = Some(spawn(part, true, &mut meshes, &mut commands));
                }
            }
            Some((pane, at)) => {
                let frame = Frame {
                    meshes: build
                        .parts
                        .iter()
                        .map(|p| spawn(p, false, &mut meshes, &mut commands))
                        .collect(),
                    parts: build.parts.clone(),
                };
                demo.frames[pane as usize][at] = Some(frame);
                demo.ready += 1;
            }
        }
    }
    *asked = waiting;
    // The next depth, once the last has come.
    if asked.is_empty() && demo.built < order.len() {
        let at = order[demo.built];
        for pane in Pane::ALL {
            asked.push(Asked {
                frame: Some((pane, at)),
                build: cadrs_core::rebuild::request(features(pane, depth_at(pane, at))),
            });
        }
        demo.built += 1;
    }
}

/// Shows each pane's frame for the time, turns the view to the pointer, draws the edges and
/// the circle, and runs the camera only while a card shows the picture.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn play(
    time: Res<Time>,
    mut demo: ResMut<Demo>,
    mut q_cam: Query<(&mut Camera, &mut Transform), With<DemoCamera>>,
    mut q_parts: Query<(&mut Visibility, &mut Transform), Without<DemoCamera>>,
    q_figure: Query<&DemoFigure>,
    q_nodes: Query<(&ComputedNode, &bevy::ui::UiGlobalTransform)>,
    windows: Query<&Window>,
    mut gizmos: Gizmos<DemoGizmos>,
    mut was: Local<[Option<usize>; 3]>,
    mut redraw: MessageWriter<bevy::window::RequestRedraw>,
) {
    // It moves on its own: with a window the app sleeps while nothing happens
    // (`cadrs_harness::idle`, a frame every 250 ms), so it asks for each next frame while a
    // card shows it, or it would play at four frames a second under a pointer at rest.
    if demo.shown {
        redraw.write(bevy::window::RequestRedraw);
    }
    let on = demo.shown && demo.ready > 0;
    for (mut cam, _) in &mut q_cam {
        if cam.is_active != on {
            cam.is_active = on;
        }
    }
    if !on {
        return;
    }
    let dt = time.delta_secs();
    demo.t += dt;
    // Where the pointer is on the button, -1 to 1 across it each way: the view leans there.
    let pointer = q_figure
        .iter()
        .next()
        .and_then(|f| q_nodes.get(f.0).ok())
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
    let v = view(sway);
    for (_, mut at) in &mut q_cam {
        *at = Transform::from_translation(v.camera_position()).with_rotation(v.rotation());
    }

    let at = frame_at(demo.t);
    // A little toward the viewer, clear of the faces they lie on.
    let lift = v.back() * 0.4;
    let edge = Color::srgb_u8(0x14, 0x14, 0x14);
    let sketch = Color::srgb_u8(0x1f, 0x5f, 0xc8);
    for pane in Pane::ALL {
        // Each stands at its place on the picture, however the view is turned.
        let offset = pane.offset(&v);
        let p = pane as usize;
        let Some((k, _)) = demo.frame(pane, at) else {
            continue;
        };
        if was[p] != Some(k) {
            if let Some(old) = was[p].and_then(|o| demo.frames[p][o].as_ref()) {
                for e in &old.meshes {
                    if let Ok((mut vis, _)) = q_parts.get_mut(*e) {
                        *vis = Visibility::Hidden;
                    }
                }
            }
            was[p] = Some(k);
        }
        let Some(frame) = demo.frames[p][k].as_ref() else {
            continue;
        };
        for e in &frame.meshes {
            if let Ok((mut vis, mut t)) = q_parts.get_mut(*e) {
                if *vis != Visibility::Visible {
                    *vis = Visibility::Visible;
                }
                t.translation = offset;
            }
        }
        if pane == Pane::Intersect
            && let Some((mut vis, mut t)) = demo.ghost.and_then(|e| q_parts.get_mut(e).ok())
        {
            if *vis != Visibility::Visible {
                *vis = Visibility::Visible;
            }
            t.translation = offset;
        }
        for part in &frame.parts {
            for line in crate::parts::part_lines(part, &v) {
                gizmos.linestrip(line.into_iter().map(|q| q + offset + lift), edge);
            }
        }
        // The circle that is extruded, on the block's top.
        let ([cx, cy], r) = pane.circle();
        gizmos.linestrip(
            (0..=48).map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 48.0;
                Vec3::new(
                    cx as f32 + r as f32 * a.cos(),
                    cy as f32 + r as f32 * a.sin(),
                    0.0,
                ) + offset
                    + lift * 2.0
            }),
            sketch,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(pane: Pane, depth: f64) -> f64 {
        let b = cadrs_core::rebuild::build(&features(pane, depth));
        assert!(b.errors.is_empty(), "{pane:?}: {:?}", b.errors);
        assert_eq!(b.parts.len(), 1, "{pane:?}");
        b.parts[0].mass.as_ref().expect("the kernel's mass").volume
    }

    /// The three examples are what their captions say, at every depth shown: Add a boss on
    /// the block, Remove a pocket in it, Intersect what the block and the circle's cylinder
    /// share.
    #[test]
    fn the_extrude_examples_add_remove_and_intersect() {
        let (w, h, thick) = BLOCK;
        let block = w * h * thick;
        let disc = |pane: Pane| {
            let (_, r) = pane.circle();
            std::f64::consts::PI * r * r
        };
        let close = |a: f64, b: f64| (a - b).abs() < 1e-3 * b;
        for k in [0, FRAMES / 2, FRAMES - 1] {
            let d = depth_at(Pane::Add, k);
            let v = volume(Pane::Add, d);
            assert!(close(v, block + disc(Pane::Add) * d), "add {d}: {v}");
            let d = depth_at(Pane::Remove, k);
            let v = volume(Pane::Remove, d);
            assert!(close(v, block - disc(Pane::Remove) * d), "remove {d}: {v}");
            // Part of Intersect's circle hangs over the block's side: less than its cylinder.
            let d = depth_at(Pane::Intersect, k);
            let v = volume(Pane::Intersect, d);
            assert!(
                v > 0.5 * disc(Pane::Intersect) * d && v < 0.95 * disc(Pane::Intersect) * d,
                "intersect {d}: {v}"
            );
        }
        assert_eq!(depth_at(Pane::Remove, FRAMES - 1), Pane::Remove.depth());
    }

    #[test]
    fn a_round_grows_then_holds() {
        assert_eq!(frame_at(0.0), 0);
        // Eased: half way at half time, slower than that at the ends.
        assert_eq!(frame_at(GROW / 2.0), (FRAMES - 1).div_ceil(2));
        assert!(frame_at(GROW / 10.0) < FRAMES / 20);
        assert_eq!(frame_at(GROW + HOLD / 2.0), FRAMES - 1);
        assert_eq!(frame_at(GROW + HOLD + 0.001), 0);
    }

    /// Every frame is built once, the ends first and the rest spread out: after the first
    /// few, no gap is more than twice another.
    #[test]
    fn the_frames_are_built_coarse_to_fine() {
        let order = build_order();
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..FRAMES).collect::<Vec<_>>());
        assert_eq!(order[..2], [FRAMES - 1, 0]);
        let mut first: Vec<usize> = order[..9].to_vec();
        first.sort_unstable();
        let gaps: Vec<usize> = first.windows(2).map(|w| w[1] - w[0]).collect();
        let (least, most) = (gaps.iter().min().unwrap(), gaps.iter().max().unwrap());
        assert!(most <= &(2 * least), "{first:?}");
    }
}
