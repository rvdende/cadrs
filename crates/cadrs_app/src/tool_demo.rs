//! A tool at work, small, in the card its toolbar button's tooltip grows into (#377): for
//! Extrude, three little Part Studio views side by side, **New / Add**, **Remove** and
//! **Intersect**, each a block and a circle on its top face that is extruded to a growing depth,
//! over and over.
//!
//! - **It is the Part Studio's own picture.** Each frame is a real rebuild of a small feature
//!   list (a sketch and an extrude of a block, a second sketch and the extrude shown, at one
//!   depth) by the kernel, drawn as the viewport draws parts ([`crate::parts::part_mesh`], the
//!   same material, the same edges), by a camera of its own on [`DEMO_LAYER`] into an image the
//!   card shows ([`cadrs_ui::TooltipFigure`]). Nothing is recorded, so it follows the kernel
//!   and the look of the app, and has no words to translate but its captions.
//! - **It costs nothing until asked for.** The frames are built the first time the card shows,
//!   a couple a frame so the app never waits for them (a page in a browser has one thread), and
//!   kept; the camera draws only while a card shows the picture.

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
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

/// How many depths an extrude is shown at.
const FRAMES: usize = 16;

/// Seconds an extrude takes to grow, and stays at its full depth before it starts over.
const GROW: f32 = 1.5;
const HOLD: f32 = 0.9;

/// The frames built per app frame, the first time.
const BUILDS_PER_FRAME: usize = 2;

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

/// The frame shown `t` seconds into a round: growing for [`GROW`], then the last for [`HOLD`].
fn frame_at(t: f32) -> usize {
    let t = t.rem_euclid(GROW + HOLD);
    (((t / GROW) * FRAMES as f32) as usize).min(FRAMES - 1)
}

/// The view all three are seen from: the isometric view, at the picture's scale.
fn view() -> ViewState {
    let mut v = ViewState::standard(StandardView::Isometric);
    v.scale = SCALE;
    // (The middle of what a pane shows: a little under the block's top.)
    v.focus = Vec3::new(0.0, 0.0, -2.0);
    v
}

/// One depth of one pane, built: its parts' meshes (hidden but for the frame shown) and their
/// edges.
struct Frame {
    meshes: Vec<Entity>,
    lines: Vec<Vec<Vec3>>,
}

#[derive(Resource, Default)]
struct Demo {
    image: Handle<Image>,
    /// Each pane's frames built so far, in order.
    frames: [Vec<Frame>; 3],
    /// The block as Intersect's view shows it behind what is kept: see-through.
    ghost: Option<Entity>,
    /// A card shows the picture.
    shown: bool,
    /// Seconds since it was last shown from the start.
    t: f32,
}

impl Demo {
    fn built(&self) -> bool {
        self.frames.iter().all(|f| f.len() == FRAMES)
    }
}

#[derive(Component)]
struct DemoCamera;

/// The picture in a card.
#[derive(Component)]
struct DemoFigure;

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

    let v = view();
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

/// The card of a button whose tool has an example gets the picture and its captions.
fn fill_figures(
    q_new: Query<(Entity, &cadrs_ui::TooltipFigure), Added<cadrs_ui::TooltipFigure>>,
    q_names: Query<&Name>,
    q_shown: Query<(), With<DemoFigure>>,
    theme: Res<Theme>,
    mut demo: ResMut<Demo>,
    mut commands: Commands,
) {
    let mut filled = false;
    for (slot, figure) in &q_new {
        if q_names.get(figure.0).is_ok_and(|n| n.as_str() == "extrude") {
            let t = &*theme;
            let image = demo.image.clone();
            commands.entity(slot).insert(DemoFigure).with_children(|c| {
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
}

/// Builds the frames still missing, a few a frame, while the picture shows.
fn build_frames(
    mut demo: ResMut<Demo>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut solid: Local<Option<Handle<StandardMaterial>>>,
    mut commands: Commands,
) {
    if !demo.shown || demo.built() {
        return;
    }
    let v = view();
    let material = solid
        .get_or_insert_with(|| materials.add(crate::parts::part_material(false)))
        .clone();
    let spawn = |part: &Part,
                 pane: Pane,
                 ghost: bool,
                 meshes: &mut Assets<Mesh>,
                 materials: &mut Assets<StandardMaterial>,
                 commands: &mut Commands| {
        let bases: Vec<crate::parts::FaceBase> = crate::parts::face_bases(part, &[], &[])
            .into_iter()
            .map(|b| crate::parts::FaceBase {
                alpha: if ghost { 0.22 } else { 1.0 },
                ..b
            })
            .collect();
        let mesh = meshes.add(crate::parts::part_mesh(part, &v, ghost, &bases));
        let material = if ghost {
            materials.add(crate::parts::part_material(true))
        } else {
            material.clone()
        };
        commands
            .spawn((
                Name::new("tool-demo-part"),
                Mesh3d(mesh),
                MeshMaterial3d(material),
                Transform::from_translation(pane.offset(&v)),
                Visibility::Hidden,
                RenderLayers::layer(DEMO_LAYER),
            ))
            .id()
    };
    for _ in 0..BUILDS_PER_FRAME {
        let Some(k) = Pane::ALL
            .iter()
            .position(|p| demo.frames[*p as usize].len() < FRAMES)
        else {
            break;
        };
        let pane = Pane::ALL[k];
        // What Intersect keeps is seen inside the block it was: the block as a ghost.
        if pane == Pane::Intersect && demo.ghost.is_none() {
            let all = features(pane, 1.0);
            // (Its features without the last, the extrude shown.)
            let block = cadrs_core::rebuild::build(&all[..all.len().saturating_sub(1)]);
            if let Some(part) = block.parts.first() {
                let e = spawn(part, pane, true, &mut meshes, &mut materials, &mut commands);
                demo.ghost = Some(e);
            }
        }
        let at = demo.frames[k].len();
        let build = cadrs_core::rebuild::build(&features(pane, depth_at(pane, at)));
        if !build.errors.is_empty() {
            warn!("the Extrude example's {pane:?} view: {:?}", build.errors);
        }
        let mut frame = Frame {
            meshes: Vec::new(),
            lines: Vec::new(),
        };
        for part in &build.parts {
            frame.meshes.push(spawn(
                part,
                pane,
                false,
                &mut meshes,
                &mut materials,
                &mut commands,
            ));
            frame.lines.extend(crate::parts::part_lines(part, &v));
        }
        demo.frames[k].push(frame);
    }
}

/// Shows each pane's frame for the time, draws its edges and the circle, and runs the camera
/// only while a card shows the picture.
fn play(
    time: Res<Time>,
    mut demo: ResMut<Demo>,
    mut q_cam: Query<&mut Camera, With<DemoCamera>>,
    mut q_vis: Query<&mut Visibility>,
    mut gizmos: Gizmos<DemoGizmos>,
    mut was: Local<Option<usize>>,
) {
    let on = demo.shown && demo.frames.iter().all(|f| !f.is_empty());
    for mut cam in &mut q_cam {
        if cam.is_active != on {
            cam.is_active = on;
        }
    }
    if !on {
        *was = None;
        return;
    }
    // (It waits at the first frame until every frame is built, then plays.)
    if demo.built() {
        demo.t += time.delta_secs();
    }
    let at = if demo.built() { frame_at(demo.t) } else { 0 };
    if *was != Some(at) {
        *was = Some(at);
        for frames in &demo.frames {
            for (k, frame) in frames.iter().enumerate() {
                let want = if k == at {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                };
                for e in &frame.meshes {
                    if let Ok(mut vis) = q_vis.get_mut(*e)
                        && *vis != want
                    {
                        *vis = want;
                    }
                }
            }
        }
        if let Some(mut vis) = demo.ghost.and_then(|e| q_vis.get_mut(e).ok())
            && *vis != Visibility::Visible
        {
            *vis = Visibility::Visible;
        }
    }
    let v = view();
    // A little toward the viewer, clear of the faces they lie on.
    let lift = v.back() * 0.4;
    let edge = Color::srgb_u8(0x14, 0x14, 0x14);
    let sketch = Color::srgb_u8(0x1f, 0x5f, 0xc8);
    for pane in Pane::ALL {
        let offset = pane.offset(&v) + lift;
        if let Some(frame) = demo.frames[pane as usize].get(at) {
            for line in &frame.lines {
                gizmos.linestrip(line.iter().map(|p| *p + offset), edge);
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
                    + lift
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
        assert_eq!(frame_at(GROW / 2.0), FRAMES / 2);
        assert_eq!(frame_at(GROW + HOLD / 2.0), FRAMES - 1);
        assert_eq!(frame_at(GROW + HOLD + 0.01), 0);
    }
}
