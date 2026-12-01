//! A Part Studio tool at work, for the card its toolbar button's tooltip grows into (#377,
//! `cadrs_app::tool_demo`): for each tool an [`Example`] of up to three small views
//! ([`Pane`]s), each a short feature list whose last feature is the tool's, with one of its
//! values run from start to end (Extrude's depth, Fillet's radius, a pattern's spacing), so the
//! app can show the tool doing its work over and over.
//!
//! - **A pane is a real feature list**, rebuilt by the kernel for every step it is shown at:
//!   [`Pane::base`] is what comes before the tool's feature, [`Pane::at`] the whole list with
//!   the tool's feature at a point of its motion (0 to 1). A feature that picks edges or faces
//!   takes them from the base as built ([`edge_at`], [`face_at`]), as a user picks them.
//! - **The feature ids are fixed**, so a pane's base builds to the same parts every time and its
//!   picks stay good.
//! - A tool with nothing to run (Mirror, Split) has two steps: before and after.
//! - Captions are keys of the interface's catalog (`cadrs_ui/locales`), so they are translated
//!   with the rest; a pane alone needs none.
//!
//! The tests build every pane at its ends and its middle.

use cadrs_sketch::{PlaneRef, Sketch, SketchOp, Vec2};

use crate::advanced::{
    LoftFeature, LoftProfile, PathRef, SplitFeature, SplitToolRef, SweepFeature,
};
use crate::applied::{
    ChamferFeature, EdgeOrFace, FilletFeature, HoleFeature, HolePoint, ShellFeature,
};
use crate::direct_edit::{DirectEditFeature, DirectEditKind};
use crate::document::{
    AxisRef, BooleanFeature, BooleanKind, BooleanOp, DirectionRef, EdgeRef, ExtrudeFeature,
    FaceRef, Feature, FeatureKind, OriginAxis, RevolveFeature, RevolveType, SketchFeature,
};
use crate::draft::{DraftFeature, DraftType};
use crate::hole::{HoleSpec, HoleStyle, Length};
use crate::ids::{FeatureId, PartId};
use crate::parts::Part;
use crate::pattern::{
    LinearDirection, MirrorFeature, MirrorPlane, PatternFeature, PatternKind, PatternType,
};
use crate::plane::{PlaneEntity, PlaneFeature, PlaneType};
use crate::surfacing::ThickenFeature;
use crate::transform::{TransformFeature, TransformType};

/// How many steps a value is run through: one a frame at 60 a second where it moves fastest.
pub const STEPS: usize = 96;

/// A line drawn over a pane, or in a drawn one.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub points: Vec<[f64; 3]>,
    pub ink: Ink,
}

/// What a [`Line`] is, which says how it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// A sketch's curve (blue).
    Sketch,
    /// Construction: a plane's outline, an axis, a sketch's construction geometry (grey).
    Construction,
    /// What the tool has picked or is making (orange).
    Accent,
    /// The pointer, a dimension, a part's edge in a drawn example (dark).
    Pointer,
}

/// The whole feature list of a pane at `x` (0 to 1) of its motion, given the base's parts as
/// built; `None` if an edge or face it picks isn't there.
pub type At = Box<dyn Fn(&[Part], f64) -> Option<Vec<Feature>> + Send + Sync>;

/// One view of an example.
pub struct Pane {
    /// Its caption: keys of the interface's catalog, joined with " / " (empty: none).
    pub caption: &'static [&'static str],
    /// The features before the tool's.
    pub base: Vec<Feature>,
    /// How many steps its motion has ([`STEPS`], or 2: before and after).
    pub steps: usize,
    /// The list at a point of the motion.
    pub at: At,
    /// What is drawn over it at a point of the motion (the sketch the tool takes, a plane).
    pub lines: Box<dyn Fn(f64) -> Vec<Line> + Send + Sync>,
    /// What is shown see-through behind the tool's result.
    pub ghost: Ghost,
    /// How its parts move, for a tool that says how parts may move (a mate): where each is
    /// `t` seconds into the showing. Such a pane has one step (its parts, built once).
    pub motion: Option<Motion>,
}

/// Where a pane's parts are at a time (seconds); a part not named stays where it was built.
pub type Motion = Box<dyn Fn(f64) -> Vec<Pose> + Send + Sync>;

/// A part moved from where it was built: turned about each axis in order, then shifted.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    pub part: PartId,
    pub turns: Vec<Turn>,
    pub shift: [f64; 3],
}

/// A turn of `angle` degrees about the axis through `through` along `axis`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    pub through: [f64; 3],
    pub axis: [f64; 3],
    pub angle: f64,
}

impl Pose {
    fn of(part: PartId) -> Self {
        Self {
            part,
            turns: Vec::new(),
            shift: [0.0; 3],
        }
    }

    fn turn(mut self, through: [f64; 3], axis: [f64; 3], angle: f64) -> Self {
        self.turns.push(Turn {
            through,
            axis,
            angle,
        });
        self
    }

    fn shift(mut self, by: [f64; 3]) -> Self {
        self.shift = by;
        self
    }
}

/// What a pane shows see-through behind its tool's result: what was there, for a tool that
/// takes material away or moves a part.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ghost {
    None,
    /// The base's parts.
    Base,
    /// The step's own list without the tool's feature, where the base moves with the motion.
    Before,
}

/// A tool's example.
pub struct Example {
    pub panes: Vec<Pane>,
    /// The middle of what a pane shows (mm), and how many mm a pane's width shows.
    pub focus: [f64; 3],
    pub span: f64,
    /// Seen from straight above (a sketch tool's, drawn in the Top plane), not from a corner.
    pub flat: bool,
}

/// The toolbar buttons that have an example (their `Name`s), for the tests and the app.
pub const TOOLS: &[&str] = &[
    "extrude",
    "revolve",
    "sweep",
    "loft",
    "thicken",
    "fillet",
    "chamfer",
    "draft",
    "shell",
    "hole",
    "pattern",
    "linear-pattern",
    "circular-pattern",
    "mirror",
    "boolean",
    "split",
    "transform",
    "move-face",
    "direct-edit",
    "plane",
    "mate-fastened",
    "mate-revolute",
    "mate-slider",
    "mate-planar",
    "mate-cylindrical",
    "mate-pin-slot",
    "mate-ball",
    "mate-parallel",
    "mate-tangent",
    "mate-width",
    "gear-relation",
    "rack-pinion",
    "screw-relation",
    "linear-relation",
    "explode",
];

pub mod drawn;

/// The example a toolbar button, or an item of its menu, shows (`button`: its name; `label`:
/// what its tooltip or the item says, in English); `None` for one with none.
///
/// - A button named as an example shows that one.
/// - A sketch button or menu item (`sketch-…`) shows its constraint's, its tool's, or its
///   family's (a **Tangent arc** the Arc's).
/// - A button that holds several tools (Fillet and Chamfer's) and the items of the Part
///   Studio's tool menus show the one named as the label.
pub fn key(button: &str, label: &str) -> Option<String> {
    /// The sketch tools drawn in their family's example.
    const FAMILIES: &[(&str, &str)] = &[
        ("corner-rectangle", "sketch-rectangle"),
        ("center-point-rectangle", "sketch-rectangle"),
        ("center-point-circle", "sketch-circle"),
        ("3-point-circle", "sketch-circle"),
        ("3-point-arc", "sketch-arc"),
        ("tangent-arc", "sketch-arc"),
        ("center-point-arc", "sketch-arc"),
        ("inscribed-polygon", "sketch-polygon"),
        ("circumscribed-polygon", "sketch-polygon"),
        ("bézier-curve", "sketch-spline"),
        ("sketch-fillet", "sketch-fillet"),
    ];
    let has = |k: &str| TOOLS.contains(&k) || drawn::TOOLS.contains(&k);
    if has(button) {
        return Some(button.to_string());
    }
    let slug = label.trim().to_lowercase().replace(' ', "-");
    let candidates: Vec<String> = if button.starts_with("sketch-") {
        let family = FAMILIES
            .iter()
            .find(|(v, _)| *v == slug)
            .map(|(_, f)| f.to_string());
        [
            format!("sketch-constraint-{slug}"),
            format!("sketch-{slug}"),
        ]
        .into_iter()
        .chain(family)
        .collect()
    } else if button == "edge-tool" || button.contains("-menu-") {
        vec![slug]
    } else {
        Vec::new()
    };
    candidates.into_iter().find(|k| has(k))
}

/// The example named `tool` ([`key`]).
pub fn example(tool: &str) -> Option<Example> {
    Some(match tool {
        "extrude" => extrude_example(),
        "revolve" => revolve_example(),
        "sweep" => sweep_example(),
        "loft" => loft_example(),
        "thicken" => thicken_example(),
        "fillet" => fillet_example(),
        "chamfer" => chamfer_example(),
        "draft" => draft_example(),
        "shell" => shell_example(),
        "hole" => hole_example(),
        "pattern" | "linear-pattern" => linear_pattern_example(),
        "circular-pattern" => circular_pattern_example(),
        "mirror" => mirror_example(),
        "boolean" => boolean_example(),
        "split" => split_example(),
        "transform" => transform_example(),
        "move-face" | "direct-edit" => move_face_example(),
        "plane" => plane_example(),
        "mate-fastened" | "mate-revolute" | "mate-slider" | "mate-planar" | "mate-cylindrical"
        | "mate-pin-slot" | "mate-ball" | "mate-parallel" | "mate-tangent" | "mate-width"
        | "gear-relation" | "rack-pinion" | "screw-relation" | "linear-relation" | "explode" => {
            mate_example(tool)
        }
        _ => return drawn::example(tool),
    })
}

// ---------------------------------------------------------------------------------------------
// Building blocks

const fn fid(n: u128) -> FeatureId {
    FeatureId::from_u128(0x7001_de30_0000_0000_0000_0000_0000_0000 | n)
}

const SKETCH_1: FeatureId = fid(1);
const EXTRUDE_1: FeatureId = fid(2);
const SKETCH_2: FeatureId = fid(3);
const EXTRUDE_2: FeatureId = fid(4);
const PLANE_1: FeatureId = fid(6);
const SKETCH_3: FeatureId = fid(7);
const EXTRUDE_3: FeatureId = fid(8);
/// The tool's own feature.
const TOOL: FeatureId = fid(9);

/// The first part (Extrude 1's) and the second (Extrude 2's, when it makes one).
const PART_1: PartId = PartId::new(EXTRUDE_1, 0);
const PART_2: PartId = PartId::new(EXTRUDE_2, 0);
const PART_3: PartId = PartId::new(EXTRUDE_3, 0);

fn mm(v: f64) -> String {
    format!("{v} mm")
}

fn deg(v: f64) -> String {
    format!("{v} deg")
}

/// From `a` to `b` as `x` goes from 0 to 1.
fn run(a: f64, b: f64, x: f64) -> f64 {
    a + (b - a) * x.clamp(0.0, 1.0)
}

fn rect(cx: f64, cy: f64, w: f64, h: f64) -> SketchOp {
    SketchOp::AddPolyline {
        points: vec![
            Vec2::new(cx - w / 2.0, cy - h / 2.0),
            Vec2::new(cx + w / 2.0, cy - h / 2.0),
            Vec2::new(cx + w / 2.0, cy + h / 2.0),
            Vec2::new(cx - w / 2.0, cy + h / 2.0),
        ],
        closed: true,
        construction: false,
        label: "Add rectangle",
    }
}

fn polygon(points: &[[f64; 2]]) -> SketchOp {
    SketchOp::AddPolyline {
        points: points.iter().map(|p| Vec2::new(p[0], p[1])).collect(),
        closed: true,
        construction: false,
        label: "Add line",
    }
}

fn circle(cx: f64, cy: f64, radius: f64) -> SketchOp {
    SketchOp::AddCircle {
        center: Vec2::new(cx, cy),
        radius,
        construction: false,
    }
}

/// A sketch on `plane` with `ops` applied.
fn sketch(id: FeatureId, name: &str, plane: PlaneRef, ops: &[SketchOp]) -> Feature {
    let mut geometry = Sketch::default();
    for op in ops {
        // The examples are fixed: their edits apply.
        let _ = op.apply(&mut geometry);
    }
    Feature::new(
        id,
        name,
        FeatureKind::Sketch(SketchFeature {
            plane: Some(plane),
            geometry,
            ..SketchFeature::default()
        }),
    )
}

/// An extrude of the whole of `of`, `depth` deep (down from its plane if `flip`).
fn extrude(
    id: FeatureId,
    name: &str,
    of: FeatureId,
    depth: f64,
    flip: bool,
    op: BooleanOp,
) -> Feature {
    Feature::new(
        id,
        name,
        FeatureKind::Extrude(ExtrudeFeature {
            sketches: vec![of],
            depth,
            depth_expr: mm(depth),
            flip,
            op,
            ..Default::default()
        }),
    )
}

/// The examples' block: `w` × `h` on the Top plane about the origin, from z = 0 up to `t`.
fn block(w: f64, h: f64, t: f64) -> Vec<Feature> {
    vec![
        sketch(SKETCH_1, "Sketch 1", PlaneRef::Top, &[rect(0.0, 0.0, w, h)]),
        extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, t, false, BooleanOp::New),
    ]
}

/// The usual block: 40 × 30, 14 high.
const W: f64 = 40.0;
const H: f64 = 30.0;
const T: f64 = 14.0;

/// The edge of `part` through `p`.
pub fn edge_at(parts: &[Part], part: PartId, p: [f64; 3]) -> Option<EdgeRef> {
    let solid = &parts.iter().find(|q| q.id == part)?.solid;
    let e = solid
        .edges
        .iter()
        .min_by(|a, b| a.distance(p).total_cmp(&b.distance(p)))
        .filter(|e| e.distance(p) < 1e-3)?;
    Some(EdgeRef {
        part,
        edge: e.name,
        seed: p,
    })
}

/// The face of `part` that `p` is on (a point inside the face, not on its edges).
pub fn face_at(parts: &[Part], part: PartId, p: [f64; 3]) -> Option<FaceRef> {
    let solid = &parts.iter().find(|q| q.id == part)?.solid;
    let i = (0..solid.faces.len()).find(|&i| solid.face_contains(i, p))?;
    Some(FaceRef {
        part,
        face: solid.faces[i].name,
        seed: p,
    })
}

/// `base` with the tool's feature after it.
fn with(base: &[Feature], name: &str, kind: FeatureKind) -> Vec<Feature> {
    let mut all = base.to_vec();
    all.push(Feature::new(TOOL, name, kind));
    all
}

/// A circle as a line in the plane z = `z`.
fn ring(cx: f64, cy: f64, r: f64, z: f64) -> Line {
    Line {
        points: (0..=48)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / 48.0;
                [cx + r * a.cos(), cy + r * a.sin(), z]
            })
            .collect(),
        ink: Ink::Sketch,
    }
}

/// A closed line through `points`.
fn outline(points: &[[f64; 3]], construction: bool) -> Line {
    let mut points = points.to_vec();
    if let Some(first) = points.first().copied() {
        points.push(first);
    }
    Line {
        points,
        ink: if construction {
            Ink::Construction
        } else {
            Ink::Sketch
        },
    }
}

fn no_lines() -> Box<dyn Fn(f64) -> Vec<Line> + Send + Sync> {
    Box::new(|_| Vec::new())
}

fn fixed(lines: Vec<Line>) -> Box<dyn Fn(f64) -> Vec<Line> + Send + Sync> {
    Box::new(move |_| lines.clone())
}

/// A pane whose tool feature needs nothing of the built base.
fn pane(
    caption: &'static [&'static str],
    base: Vec<Feature>,
    name: &'static str,
    kind: impl Fn(f64) -> FeatureKind + Send + Sync + 'static,
) -> Pane {
    let list = base.clone();
    Pane {
        caption,
        base,
        steps: STEPS,
        at: Box::new(move |_, x| Some(with(&list, name, kind(x)))),
        lines: no_lines(),
        ghost: Ghost::None,
        motion: None,
    }
}

/// A pane whose tool feature picks edges or faces of the built base.
fn picking(
    caption: &'static [&'static str],
    base: Vec<Feature>,
    name: &'static str,
    kind: impl Fn(&[Part], f64) -> Option<FeatureKind> + Send + Sync + 'static,
) -> Pane {
    let list = base.clone();
    Pane {
        caption,
        base,
        steps: STEPS,
        at: Box::new(move |parts, x| Some(with(&list, name, kind(parts, x)?))),
        lines: no_lines(),
        ghost: Ghost::None,
        motion: None,
    }
}

// ---------------------------------------------------------------------------------------------
// The examples

/// Extrude: a circle on a block's top, extruded up as **New / Add**, down into the block as
/// **Remove** (a pocket) and as **Intersect** (what the block and the circle's cylinder share;
/// its circle hangs over the block's side).
fn extrude_example() -> Example {
    let one = |caption, op: BooleanOp, cx: f64, r: f64, depth: f64| {
        // The block hangs under the Top plane, so the circle is on its top face.
        let base = vec![
            sketch(SKETCH_1, "Sketch 1", PlaneRef::Top, &[rect(0.0, 0.0, W, H)]),
            extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 12.0, true, BooleanOp::New),
            sketch(SKETCH_2, "Sketch 2", PlaneRef::Top, &[circle(cx, 0.0, r)]),
        ];
        let mut p = pane(caption, base, "Extrude 2", move |x| {
            let d = run(depth / STEPS as f64, depth, x);
            FeatureKind::Extrude(ExtrudeFeature {
                sketches: vec![SKETCH_2],
                depth: d,
                depth_expr: mm(d),
                flip: op != BooleanOp::Add,
                op,
                ..Default::default()
            })
        });
        p.lines = fixed(vec![ring(cx, 0.0, r, 0.0)]);
        if op == BooleanOp::Intersect {
            p.ghost = Ghost::Base;
        }
        p
    };
    Example {
        panes: vec![
            one(
                &["model-op-new", "common-add"],
                BooleanOp::Add,
                0.0,
                8.0,
                14.0,
            ),
            one(&["common-remove"], BooleanOp::Remove, 0.0, 8.0, 9.0),
            one(
                &["model-op-intersect"],
                BooleanOp::Intersect,
                11.0,
                13.0,
                12.0,
            ),
        ],
        focus: [0.0, 0.0, -2.0],
        span: 68.0,
        flat: false,
    }
}

/// Revolve: a profile on the Front plane turned about the Z axis, as a **New** part, and a
/// small one cut out of a cylinder's side as **Remove** (a groove).
fn revolve_example() -> Example {
    let revolve = |sketch: FeatureId, op: BooleanOp, x: f64| {
        let angle = run(6.0, 360.0, x);
        FeatureKind::Revolve(RevolveFeature {
            sketches: vec![sketch],
            axis: Some(AxisRef::Origin(OriginAxis::Z)),
            kind: if angle >= 359.9 {
                RevolveType::Full
            } else {
                RevolveType::Blind
            },
            angle,
            angle_expr: deg(angle),
            op,
            ..Default::default()
        })
    };
    // A stepped profile, right of the axis (the Front plane's x is X, its y is Z).
    let profile: [[f64; 2]; 6] = [
        [4.0, 0.0],
        [16.0, 0.0],
        [16.0, 6.0],
        [9.0, 6.0],
        [9.0, 18.0],
        [4.0, 18.0],
    ];
    let front = |p: &[[f64; 2]]| -> Vec<[f64; 3]> { p.iter().map(|q| [q[0], 0.0, q[1]]).collect() };
    let axis = Line {
        points: vec![[0.0, 0.0, -3.0], [0.0, 0.0, 22.0]],
        ink: Ink::Construction,
    };
    let mut new = pane(
        &["model-op-new"],
        vec![sketch(
            SKETCH_1,
            "Sketch 1",
            PlaneRef::Front,
            &[polygon(&profile)],
        )],
        "Revolve 1",
        move |x| revolve(SKETCH_1, BooleanOp::New, x),
    );
    new.lines = fixed(vec![outline(&front(&profile), false), axis.clone()]);

    let groove: [[f64; 2]; 4] = [[11.0, 6.0], [17.0, 6.0], [17.0, 12.0], [11.0, 12.0]];
    let mut remove = pane(
        &["common-remove"],
        vec![
            sketch(
                SKETCH_1,
                "Sketch 1",
                PlaneRef::Top,
                &[circle(0.0, 0.0, 15.0)],
            ),
            extrude(
                EXTRUDE_1,
                "Extrude 1",
                SKETCH_1,
                18.0,
                false,
                BooleanOp::New,
            ),
            sketch(SKETCH_2, "Sketch 2", PlaneRef::Front, &[polygon(&groove)]),
        ],
        "Revolve 1",
        move |x| revolve(SKETCH_2, BooleanOp::Remove, x),
    );
    remove.lines = fixed(vec![outline(&front(&groove), false), axis]);
    Example {
        panes: vec![new, remove],
        focus: [0.0, 0.0, 8.0],
        span: 62.0,
        flat: false,
    }
}

/// Sweep: a circle on the Top plane swept along an arc on the Front plane that starts straight
/// up from it; the arc gets longer.
fn sweep_example() -> Example {
    // The path: an arc about (R, 0) in the Front plane from the origin, turning toward +X.
    const R: f64 = 20.0;
    let path = |x: f64| {
        let turn = run(8.0, 150.0, x).to_radians();
        // From angle π (the origin) clockwise by `turn`.
        let end = Vec2::new(R - R * turn.cos(), R * turn.sin());
        SketchOp::AddArc {
            center: Vec2::new(R, 0.0),
            start: end,
            end: Vec2::new(0.0, 0.0),
            construction: false,
        }
    };
    let list = move |x: f64| {
        vec![
            sketch(
                SKETCH_1,
                "Sketch 1",
                PlaneRef::Top,
                &[circle(0.0, 0.0, 5.0)],
            ),
            sketch(SKETCH_2, "Sketch 2", PlaneRef::Front, &[path(x)]),
        ]
    };
    let lines = |x: f64| {
        let turn = run(8.0, 150.0, x).to_radians();
        vec![
            ring(0.0, 0.0, 5.0, 0.0),
            Line {
                points: (0..=40)
                    .map(|i| {
                        let a = turn * i as f64 / 40.0;
                        [R - R * a.cos(), 0.0, R * a.sin()]
                    })
                    .collect(),
                ink: Ink::Sketch,
            },
        ]
    };
    Example {
        panes: vec![Pane {
            caption: &[],
            base: list(0.0),
            steps: STEPS,
            at: Box::new(move |_, x| {
                Some(with(
                    &list(x),
                    "Sweep 1",
                    FeatureKind::Sweep(SweepFeature {
                        sketches: vec![SKETCH_1],
                        path: vec![PathRef::Sketch(SKETCH_2)],
                        ..Default::default()
                    }),
                ))
            }),
            lines: Box::new(lines),
            ghost: Ghost::None,
            motion: None,
        }],
        focus: [14.0, 0.0, 10.0],
        span: 70.0,
        flat: false,
    }
}

/// Loft: a square on the Top plane and a circle on a plane above it, joined; the plane rises.
fn loft_example() -> Example {
    let list = |x: f64| {
        let z = run(3.0, 24.0, x);
        vec![
            sketch(
                SKETCH_1,
                "Sketch 1",
                PlaneRef::Top,
                &[rect(0.0, 0.0, 26.0, 26.0)],
            ),
            Feature::new(
                PLANE_1,
                "Plane 1",
                FeatureKind::Plane(PlaneFeature {
                    kind: PlaneType::Offset,
                    entities: vec![PlaneEntity::Plane(PlaneRef::Top)],
                    offset: z,
                    offset_expr: mm(z),
                    ..Default::default()
                }),
            ),
            sketch(
                SKETCH_2,
                "Sketch 2",
                PlaneRef::Feature(cadrs_sketch::FeaturePlane {
                    feature: PLANE_1.0,
                    origin: [0.0, 0.0, z],
                    u: [1.0, 0.0, 0.0],
                    v: [0.0, 1.0, 0.0],
                }),
                &[circle(0.0, 0.0, 6.0)],
            ),
        ]
    };
    let lines = |x: f64| {
        let z = run(3.0, 24.0, x);
        vec![
            outline(
                &[
                    [-13.0, -13.0, 0.0],
                    [13.0, -13.0, 0.0],
                    [13.0, 13.0, 0.0],
                    [-13.0, 13.0, 0.0],
                ],
                false,
            ),
            ring(0.0, 0.0, 6.0, z),
        ]
    };
    Example {
        panes: vec![Pane {
            caption: &[],
            base: list(0.0),
            steps: STEPS,
            at: Box::new(move |_, x| {
                Some(with(
                    &list(x),
                    "Loft 1",
                    FeatureKind::Loft(LoftFeature {
                        profiles: vec![
                            LoftProfile::Sketch(SKETCH_1),
                            LoftProfile::Sketch(SKETCH_2),
                        ],
                        ..Default::default()
                    }),
                ))
            }),
            lines: Box::new(lines),
            ghost: Ghost::None,
            motion: None,
        }],
        focus: [0.0, 0.0, 9.0],
        span: 62.0,
        flat: false,
    }
}

/// Thicken: a sketch region given a thickness, which grows.
fn thicken_example() -> Example {
    let shape: [[f64; 2]; 6] = [
        [-18.0, -12.0],
        [18.0, -12.0],
        [18.0, 0.0],
        [4.0, 0.0],
        [4.0, 12.0],
        [-18.0, 12.0],
    ];
    let mut p = pane(
        &[],
        vec![sketch(
            SKETCH_1,
            "Sketch 1",
            PlaneRef::Top,
            &[polygon(&shape)],
        )],
        "Thicken 1",
        |x| {
            let t = run(0.3, 9.0, x);
            FeatureKind::Thicken(ThickenFeature {
                sketches: vec![SKETCH_1],
                thickness1: t,
                thickness1_expr: mm(t),
                ..Default::default()
            })
        },
    );
    let flat: Vec<[f64; 3]> = shape.iter().map(|q| [q[0], q[1], 0.0]).collect();
    p.lines = fixed(vec![outline(&flat, false)]);
    Example {
        panes: vec![p],
        focus: [0.0, 0.0, 3.0],
        span: 62.0,
        flat: false,
    }
}

/// The block's four top edges, as a fillet or chamfer takes them.
fn top_edges(parts: &[Part]) -> Option<Vec<EdgeOrFace>> {
    [
        [0.0, -H / 2.0, T],
        [W / 2.0, 0.0, T],
        [0.0, H / 2.0, T],
        [-W / 2.0, 0.0, T],
    ]
    .into_iter()
    .map(|p| edge_at(parts, PART_1, p).map(EdgeOrFace::Edge))
    .collect()
}

/// Fillet: the block's top edges rounded, with a growing radius.
fn fillet_example() -> Example {
    Example {
        panes: vec![picking(&[], block(W, H, T), "Fillet 1", |parts, x| {
            let r = run(0.4, 6.5, x);
            Some(FeatureKind::Fillet(FilletFeature {
                entities: top_edges(parts)?,
                size: r,
                size_expr: mm(r),
                ..Default::default()
            }))
        })],
        focus: [0.0, 0.0, 6.0],
        span: 66.0,
        flat: false,
    }
}

/// Chamfer: the block's top edges cut at 45°, with a growing distance.
fn chamfer_example() -> Example {
    Example {
        panes: vec![picking(&[], block(W, H, T), "Chamfer 1", |parts, x| {
            let d = run(0.4, 6.5, x);
            Some(FeatureKind::Chamfer(ChamferFeature {
                entities: top_edges(parts)?,
                distance: d,
                distance_expr: mm(d),
                ..Default::default()
            }))
        })],
        focus: [0.0, 0.0, 6.0],
        span: 66.0,
        flat: false,
    }
}

/// Draft: the block's four sides leaned in from its underside (the neutral plane), by a
/// growing angle.
fn draft_example() -> Example {
    let mut p = picking(&[], block(W, H, T), "Draft 1", |parts, x| {
        let angle = run(0.5, 16.0, x);
        let sides: Option<Vec<FaceRef>> = [
            [0.0, -H / 2.0, T / 2.0],
            [W / 2.0, 0.0, T / 2.0],
            [0.0, H / 2.0, T / 2.0],
            [-W / 2.0, 0.0, T / 2.0],
        ]
        .into_iter()
        .map(|p| face_at(parts, PART_1, p))
        .collect();
        Some(FeatureKind::Draft(DraftFeature {
            draft_type: DraftType::NeutralPlane,
            neutral: Some(MirrorPlane::Face(face_at(parts, PART_1, [0.0, 0.0, 0.0])?)),
            faces: sides?,
            angle,
            angle_expr: deg(angle),
            // (Toward the part's middle, going up from the neutral plane.)
            flip: true,
            ..Default::default()
        }))
    });
    p.ghost = Ghost::Base;
    Example {
        panes: vec![p],
        focus: [0.0, 0.0, 6.0],
        span: 66.0,
        flat: false,
    }
}

/// Shell: the block hollowed through its top face, its walls getting thinner.
fn shell_example() -> Example {
    Example {
        panes: vec![picking(&[], block(W, H, T), "Shell 1", |parts, x| {
            let t = run(6.5, 1.5, x);
            Some(FeatureKind::Shell(ShellFeature {
                faces: vec![face_at(parts, PART_1, [0.0, 0.0, T])?],
                thickness: t,
                thickness_expr: mm(t),
                ..Default::default()
            }))
        })],
        focus: [0.0, 0.0, 6.0],
        span: 66.0,
        flat: false,
    }
}

/// Hole: a sketch point on the block's top drilled deeper: a **Simple** hole, a **Counterbore**
/// and a **Countersink**. (Each is cut in half by the Front plane's side of the block, so the
/// hole's shape shows.)
fn hole_example() -> Example {
    let one = |caption, style: HoleStyle| {
        // The block is the half behind the Front plane: the hole's axis is in its front face.
        let base = vec![
            sketch(
                SKETCH_1,
                "Sketch 1",
                PlaneRef::Top,
                &[rect(0.0, 9.0, 34.0, 18.0)],
            ),
            extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 16.0, true, BooleanOp::New),
            sketch(
                SKETCH_2,
                "Sketch 2",
                PlaneRef::Top,
                &[SketchOp::AddPoint {
                    pos: Vec2::new(0.0, 0.0),
                }],
            ),
        ];
        let list = base.clone();
        Pane {
            caption,
            base,
            steps: STEPS,
            at: Box::new(move |_, x| {
                let point = list[2].sketch()?.geometry.points.keys().next()?;
                let depth = run(3.0, 13.0, x);
                let spec = HoleSpec {
                    style,
                    diameter: Length::mm(6.0),
                    depth: Length::mm(depth),
                    cbore_diameter: Length::mm(12.0),
                    cbore_depth: Length::mm(3.0),
                    csink_diameter: Length::mm(12.0),
                    ..Default::default()
                };
                Some(with(
                    &list,
                    "Hole 1",
                    FeatureKind::Hole(HoleFeature {
                        points: vec![HolePoint {
                            sketch: SKETCH_2,
                            point,
                        }],
                        merge_scope: vec![PART_1],
                        spec,
                        ..Default::default()
                    }),
                ))
            }),
            lines: no_lines(),
            ghost: Ghost::None,
            motion: None,
        }
    };
    Example {
        panes: vec![
            one(&["model-hole-simple"], HoleStyle::Simple),
            one(&["model-hole-counterbore"], HoleStyle::Counterbore),
            one(&["model-hole-countersink"], HoleStyle::Countersink),
        ],
        focus: [0.0, 6.0, -7.0],
        span: 56.0,
        flat: false,
    }
}

/// A plate with a boss at one end: what the patterns and Mirror copy.
fn plate_with_boss(w: f64, h: f64, cx: f64, cy: f64) -> Vec<Feature> {
    vec![
        sketch(SKETCH_1, "Sketch 1", PlaneRef::Top, &[rect(0.0, 0.0, w, h)]),
        extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 4.0, true, BooleanOp::New),
        sketch(SKETCH_2, "Sketch 2", PlaneRef::Top, &[circle(cx, cy, 3.5)]),
        extrude(EXTRUDE_2, "Extrude 2", SKETCH_2, 8.0, false, BooleanOp::Add),
    ]
}

/// Linear pattern: a boss on a plate repeated four times along X, the spacing growing.
fn linear_pattern_example() -> Example {
    Example {
        panes: vec![pane(
            &[],
            plate_with_boss(52.0, 18.0, -19.5, 0.0),
            "Linear pattern 1",
            |x| {
                let d = run(0.5, 13.0, x);
                FeatureKind::Pattern(PatternFeature {
                    kind: PatternKind::Linear,
                    pattern_type: PatternType::Feature,
                    features: vec![EXTRUDE_2],
                    first: LinearDirection {
                        direction: Some(DirectionRef::PlaneNormal(PlaneRef::Right)),
                        distance: d,
                        distance_expr: mm(d),
                        count: 4,
                        ..Default::default()
                    },
                    ..Default::default()
                })
            },
        )],
        focus: [0.0, 0.0, 0.0],
        span: 70.0,
        flat: false,
    }
}

/// Circular pattern: a boss on a disc repeated six times about the Z axis, the angle between
/// them growing to a full turn's sixth.
fn circular_pattern_example() -> Example {
    let base = vec![
        sketch(
            SKETCH_1,
            "Sketch 1",
            PlaneRef::Top,
            &[circle(0.0, 0.0, 20.0)],
        ),
        extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 4.0, true, BooleanOp::New),
        sketch(
            SKETCH_2,
            "Sketch 2",
            PlaneRef::Top,
            &[circle(13.5, 0.0, 3.5)],
        ),
        extrude(EXTRUDE_2, "Extrude 2", SKETCH_2, 8.0, false, BooleanOp::Add),
    ];
    Example {
        panes: vec![pane(&[], base, "Circular pattern 1", |x| {
            let angle = run(4.0, 60.0, x);
            FeatureKind::Pattern(PatternFeature {
                kind: PatternKind::Circular,
                pattern_type: PatternType::Feature,
                features: vec![EXTRUDE_2],
                axis: Some(AxisRef::Origin(OriginAxis::Z)),
                first: LinearDirection {
                    count: 6,
                    ..Default::default()
                },
                angle,
                angle_expr: deg(angle),
                equal_spacing: false,
                ..Default::default()
            })
        })],
        focus: [0.0, 0.0, 0.0],
        span: 62.0,
        flat: false,
    }
}

/// Mirror: a bracket's half mirrored in the Right plane: before, and after.
fn mirror_example() -> Example {
    let half: [[f64; 2]; 6] = [
        [0.0, -10.0],
        [20.0, -10.0],
        [20.0, 0.0],
        [8.0, 0.0],
        [8.0, 10.0],
        [0.0, 10.0],
    ];
    let base = vec![
        sketch(SKETCH_1, "Sketch 1", PlaneRef::Top, &[polygon(&half)]),
        extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 8.0, false, BooleanOp::New),
    ];
    let list = base.clone();
    let plane = outline(
        &[
            [0.0, -16.0, -4.0],
            [0.0, 16.0, -4.0],
            [0.0, 16.0, 14.0],
            [0.0, -16.0, 14.0],
        ],
        true,
    );
    Example {
        panes: vec![Pane {
            caption: &[],
            base,
            steps: 2,
            at: Box::new(move |_, x| {
                if x < 0.5 {
                    return Some(list.clone());
                }
                Some(with(
                    &list,
                    "Mirror 1",
                    FeatureKind::Mirror(MirrorFeature {
                        mirror_type: PatternType::Part,
                        parts: vec![PART_1],
                        plane: Some(MirrorPlane::Plane(PlaneRef::Right)),
                        op: BooleanOp::Add,
                        ..Default::default()
                    }),
                ))
            }),
            lines: fixed(vec![plane]),
            ghost: Ghost::None,
            motion: None,
        }],
        focus: [0.0, 0.0, 4.0],
        span: 62.0,
        flat: false,
    }
}

/// Boolean: a cylinder moved further into a block, and the two **Union**ed, the cylinder
/// **Subtract**ed from the block, and their **Intersect**ion kept.
fn boolean_example() -> Example {
    let one = |caption, op: BooleanKind| {
        let list = move |x: f64| {
            // (From just overlapping: parts that don't meet have no union or intersection.)
            let cx = run(14.0, 4.0, x);
            vec![
                sketch(
                    SKETCH_1,
                    "Sketch 1",
                    PlaneRef::Top,
                    &[rect(-6.0, 0.0, 24.0, 22.0)],
                ),
                extrude(
                    EXTRUDE_1,
                    "Extrude 1",
                    SKETCH_1,
                    12.0,
                    false,
                    BooleanOp::New,
                ),
                sketch(SKETCH_2, "Sketch 2", PlaneRef::Top, &[circle(cx, 0.0, 9.0)]),
                extrude(
                    EXTRUDE_2,
                    "Extrude 2",
                    SKETCH_2,
                    12.0,
                    false,
                    BooleanOp::New,
                ),
            ]
        };
        Pane {
            caption,
            base: list(0.0),
            steps: STEPS,
            at: Box::new(move |_, x| {
                Some(with(
                    &list(x),
                    "Boolean 1",
                    FeatureKind::Boolean(if op == BooleanKind::Subtract {
                        BooleanFeature {
                            op,
                            tools: vec![PART_2],
                            targets: vec![PART_1],
                            ..Default::default()
                        }
                    } else {
                        // (Union and Intersect take all their parts as tools.)
                        BooleanFeature {
                            op,
                            tools: vec![PART_1, PART_2],
                            ..Default::default()
                        }
                    }),
                ))
            }),
            lines: no_lines(),
            ghost: if op == BooleanKind::Union {
                Ghost::None
            } else {
                Ghost::Before
            },
            motion: None,
        }
    };
    Example {
        panes: vec![
            one(&["model-boolean-union"], BooleanKind::Union),
            one(&["model-boolean-subtract"], BooleanKind::Subtract),
            one(&["model-op-intersect"], BooleanKind::Intersect),
        ],
        focus: [3.0, 0.0, 5.0],
        span: 62.0,
        flat: false,
    }
}

/// Split: the block cut in two by the Right plane: before, and after (two parts).
fn split_example() -> Example {
    let base = block(W, H, T);
    let list = base.clone();
    let plane = outline(
        &[
            [0.0, -20.0, -5.0],
            [0.0, 20.0, -5.0],
            [0.0, 20.0, 20.0],
            [0.0, -20.0, 20.0],
        ],
        true,
    );
    Example {
        panes: vec![Pane {
            caption: &[],
            base,
            steps: 2,
            at: Box::new(move |_, x| {
                if x < 0.5 {
                    return Some(list.clone());
                }
                Some(with(
                    &list,
                    "Split 1",
                    FeatureKind::Split(SplitFeature {
                        parts: vec![PART_1],
                        tool: Some(SplitToolRef::Plane(PlaneRef::Right)),
                        ..Default::default()
                    }),
                ))
            }),
            lines: fixed(vec![plane]),
            ghost: Ghost::None,
            motion: None,
        }],
        focus: [0.0, 0.0, 6.0],
        span: 66.0,
        flat: false,
    }
}

/// Transform: a part moved along X (**Translate**) and turned about the Z axis (**Rotate**),
/// from where it was (shown see-through).
fn transform_example() -> Example {
    let part: [[f64; 2]; 6] = [
        [-10.0, -8.0],
        [10.0, -8.0],
        [10.0, 0.0],
        [0.0, 0.0],
        [0.0, 8.0],
        [-10.0, 8.0],
    ];
    let base = move |cx: f64| {
        let moved: Vec<[f64; 2]> = part.iter().map(|p| [p[0] + cx, p[1]]).collect();
        vec![
            sketch(SKETCH_1, "Sketch 1", PlaneRef::Top, &[polygon(&moved)]),
            extrude(EXTRUDE_1, "Extrude 1", SKETCH_1, 7.0, false, BooleanOp::New),
        ]
    };
    let mut translate = pane(
        &["model-transform-by-xyz"],
        base(-12.0),
        "Transform 1",
        |x| {
            let d = run(0.0, 24.0, x);
            FeatureKind::Transform(TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: vec![PART_1],
                dx: d,
                dx_expr: mm(d),
                ..Default::default()
            })
        },
    );
    translate.ghost = Ghost::Base;
    let mut rotate = pane(&["model-transform-rotate"], base(0.0), "Transform 1", |x| {
        let angle = run(0.0, 180.0, x);
        FeatureKind::Transform(TransformFeature {
            transform_type: TransformType::Rotate,
            parts: vec![PART_1],
            axis: Some(AxisRef::Origin(OriginAxis::Z)),
            angle,
            angle_expr: deg(angle),
            ..Default::default()
        })
    });
    rotate.ghost = Ghost::Base;
    Example {
        panes: vec![translate, rotate],
        focus: [0.0, 0.0, 3.0],
        span: 60.0,
        flat: false,
    }
}

/// Move face: the block's top face moved up, further and further.
fn move_face_example() -> Example {
    let mut p = picking(&[], block(W, H, 8.0), "Move face 1", |parts, x| {
        let d = run(0.0, 12.0, x);
        Some(FeatureKind::DirectEdit(DirectEditFeature {
            kind: DirectEditKind::MoveFace,
            faces: vec![face_at(parts, PART_1, [0.0, 0.0, 8.0])?],
            distance: d,
            distance_expr: mm(d),
        }))
    });
    p.ghost = Ghost::Base;
    Example {
        panes: vec![p],
        focus: [0.0, 0.0, 8.0],
        span: 70.0,
        flat: false,
    }
}

/// Plane: a plane offset from the block's top face, further and further.
fn plane_example() -> Example {
    let base = block(W, H, 8.0);
    let list = base.clone();
    Example {
        panes: vec![Pane {
            caption: &[],
            base,
            steps: STEPS,
            at: Box::new(move |parts, x| {
                let z = run(0.5, 16.0, x);
                Some(with(
                    &list,
                    "Plane 1",
                    FeatureKind::Plane(PlaneFeature {
                        kind: PlaneType::Offset,
                        entities: vec![PlaneEntity::Face(face_at(parts, PART_1, [0.0, 0.0, 8.0])?)],
                        offset: z,
                        offset_expr: mm(z),
                        ..Default::default()
                    }),
                ))
            }),
            lines: Box::new(|x| {
                let z = 8.0 + run(0.5, 16.0, x);
                vec![outline(
                    &[
                        [-24.0, -19.0, z],
                        [24.0, -19.0, z],
                        [24.0, 19.0, z],
                        [-24.0, 19.0, z],
                    ],
                    true,
                )]
            }),
            ghost: Ghost::None,
            motion: None,
        }],
        focus: [0.0, 0.0, 10.0],
        span: 74.0,
        flat: false,
    }
}

// ---------------------------------------------------------------------------------------------
// Mates and relations: parts that move as the mate lets them

/// A gear's outline: `teeth` teeth about (`cx`, 0), between the radii `inner` and `outer`.
fn gear(cx: f64, teeth: usize, inner: f64, outer: f64) -> SketchOp {
    let n = teeth * 4;
    let points: Vec<[f64; 2]> = (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * (i as f64 + 0.5) / n as f64;
            // Two points out, two in.
            let r = if i % 4 < 2 { outer } else { inner };
            [cx + r * a.cos(), r * a.sin()]
        })
        .collect();
    polygon(&points)
}

/// A new part: `shape` on the Top plane from z = 0, `height` high (down if `flip`).
fn part(
    sketch_id: FeatureId,
    extrude_id: FeatureId,
    shape: &[SketchOp],
    height: f64,
    flip: bool,
) -> [Feature; 2] {
    [
        sketch(sketch_id, "Sketch", PlaneRef::Top, shape),
        extrude(
            extrude_id,
            "Extrude",
            sketch_id,
            height,
            flip,
            BooleanOp::New,
        ),
    ]
}

/// The plate the mates' moving part sits on: 38 × 26, its top in the Top plane.
fn plate() -> [Feature; 2] {
    part(
        SKETCH_1,
        EXTRUDE_1,
        &[rect(0.0, 0.0, 38.0, 26.0)],
        5.0,
        true,
    )
}

const Z: [f64; 3] = [0.0, 0.0, 1.0];
const O: [f64; 3] = [0.0; 3];

/// A mate's or relation's example: a part on a plate (or two parts) moving every way the
/// mate lets it, and no other.
fn mate_example(tool: &str) -> Example {
    use std::f64::consts::PI;
    let wave = |t: f64, rate: f64| (t * rate).sin();
    // A shaft with a flat, so its turning shows: an arc about (`cx`, `cy`) closed by a chord.
    let shaft = |cx: f64, cy: f64, r: f64| {
        let (x, y) = (r * 0.82, r * (1.0f64 - 0.82 * 0.82).sqrt());
        vec![
            SketchOp::AddArc {
                center: Vec2::new(cx, cy),
                start: Vec2::new(cx + x, cy + y),
                end: Vec2::new(cx + x, cy - y),
                construction: false,
            },
            SketchOp::AddPolyline {
                points: vec![Vec2::new(cx + x, cy - y), Vec2::new(cx + x, cy + y)],
                closed: false,
                construction: false,
                label: "Add line",
            },
        ]
    };
    let (list, motion, focus): (Vec<Feature>, Motion, [f64; 3]) = match tool {
        // No freedom: the part comes to its place and stays.
        "mate-fastened" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 14.0, 12.0)],
                    8.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(|t| {
                let x = (t.rem_euclid(3.0) / 1.3).min(1.0);
                let left = 1.0 - x * x * (3.0 - 2.0 * x);
                vec![Pose::of(PART_2).shift([9.0 * left, -4.0 * left, 13.0 * left])]
            }),
            [0.0, 0.0, 3.0],
        ),
        // Turning about Z.
        "mate-revolute" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(8.0, 0.0, 26.0, 8.0)],
                    4.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| vec![Pose::of(PART_2).turn(O, Z, 80.0 + 55.0 * wave(t, 1.5))]),
            [0.0, 0.0, 2.0],
        ),
        // Sliding along one line.
        "mate-slider" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 10.0, 10.0)],
                    8.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| vec![Pose::of(PART_2).shift([12.0 * wave(t, 1.6), 0.0, 0.0])]),
            [0.0, 0.0, 3.0],
        ),
        // Sliding in the plane and turning about its normal.
        "mate-planar" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 11.0, 8.0)],
                    6.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| {
                vec![Pose::of(PART_2).turn(O, Z, 45.0 * wave(t, 0.9)).shift([
                    10.0 * wave(t, 1.3),
                    6.0 * wave(t, 2.1),
                    0.0,
                ])]
            }),
            [0.0, 0.0, 3.0],
        ),
        // Turning about an axis and sliding along it.
        "mate-cylindrical" => (
            [
                plate(),
                part(SKETCH_2, EXTRUDE_2, &shaft(0.0, 0.0, 5.0), 18.0, false),
            ]
            .concat(),
            Box::new(move |t| {
                vec![Pose::of(PART_2).turn(O, Z, 70.0 * wave(t, 1.4)).shift([
                    0.0,
                    0.0,
                    4.0 + 4.0 * wave(t, 0.9),
                ])]
            }),
            [0.0, 0.0, 8.0],
        ),
        // Turning about an axis and sliding across it.
        "mate-pin-slot" => (
            [
                plate(),
                part(SKETCH_2, EXTRUDE_2, &shaft(0.0, 0.0, 4.0), 9.0, false),
            ]
            .concat(),
            Box::new(move |t| {
                vec![Pose::of(PART_2).turn(O, Z, 80.0 * wave(t, 1.9)).shift([
                    11.0 * wave(t, 1.1),
                    0.0,
                    0.0,
                ])]
            }),
            [0.0, 0.0, 3.0],
        ),
        // Turning every way about a point.
        "mate-ball" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 12.0, 12.0)],
                    16.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| {
                let pivot = [0.0, 0.0, 0.0];
                vec![
                    Pose::of(PART_2)
                        .turn(pivot, Z, 50.0 * wave(t, 0.7))
                        .turn(pivot, [1.0, 0.0, 0.0], 22.0 * wave(t, 1.7))
                        .turn(pivot, [0.0, 1.0, 0.0], 22.0 * wave(t, 1.1)),
                ]
            }),
            [0.0, 0.0, 6.0],
        ),
        // Every way that keeps its axis along the plate's normal.
        "mate-parallel" => (
            [
                plate(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 14.0, 9.0)],
                    5.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| {
                vec![Pose::of(PART_2).turn(O, Z, 35.0 * wave(t, 0.8)).shift([
                    8.0 * wave(t, 1.2),
                    4.0 * wave(t, 1.9),
                    6.0 + 5.0 * wave(t, 1.5),
                ])]
            }),
            [0.0, 0.0, 5.0],
        ),
        // A cylinder kept touching the plate: it rolls and slides on it.
        "mate-tangent" => {
            const R: f64 = 6.0;
            let roller = vec![
                sketch(SKETCH_2, "Sketch", PlaneRef::Front, &shaft(0.0, R, R)),
                Feature::new(
                    EXTRUDE_2,
                    "Extrude",
                    FeatureKind::Extrude(ExtrudeFeature {
                        sketches: vec![SKETCH_2],
                        depth: 14.0,
                        depth_expr: mm(14.0),
                        symmetric: true,
                        ..Default::default()
                    }),
                ),
            ];
            (
                [plate().to_vec(), roller].concat(),
                Box::new(move |t| {
                    let x = 11.0 * wave(t, 1.3);
                    vec![
                        Pose::of(PART_2)
                            .turn([0.0, 0.0, R], [0.0, 1.0, 0.0], (x / R).to_degrees())
                            .shift([x, 0.0, 0.0]),
                    ]
                }),
                [0.0, 0.0, 4.0],
            )
        }
        // A tab kept midway between a slot's walls: it slides along the slot.
        "mate-width" => {
            let channel: [[f64; 2]; 8] = [
                [-17.0, -5.0],
                [17.0, -5.0],
                [17.0, 9.0],
                [9.0, 9.0],
                [9.0, 0.0],
                [-9.0, 0.0],
                [-9.0, 9.0],
                [-17.0, 9.0],
            ];
            let slot = vec![
                sketch(SKETCH_1, "Sketch", PlaneRef::Front, &[polygon(&channel)]),
                Feature::new(
                    EXTRUDE_1,
                    "Extrude",
                    FeatureKind::Extrude(ExtrudeFeature {
                        sketches: vec![SKETCH_1],
                        depth: 26.0,
                        depth_expr: mm(26.0),
                        symmetric: true,
                        ..Default::default()
                    }),
                ),
            ];
            (
                [
                    slot,
                    part(
                        SKETCH_2,
                        EXTRUDE_2,
                        &[rect(0.0, 0.0, 10.0, 9.0)],
                        12.0,
                        false,
                    )
                    .to_vec(),
                ]
                .concat(),
                Box::new(move |t| vec![Pose::of(PART_2).shift([0.0, 8.0 * wave(t, 1.5), 0.0])]),
                [0.0, 0.0, 4.0],
            )
        }
        // Two gears: one turns the other, the other way.
        "gear-relation" => (
            [
                part(
                    SKETCH_1,
                    EXTRUDE_1,
                    &[gear(-10.0, 10, 8.4, 11.0)],
                    5.0,
                    false,
                ),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[gear(10.0, 10, 8.4, 11.0)],
                    5.0,
                    false,
                ),
            ]
            .concat(),
            Box::new(move |t| {
                let a = 40.0 * t;
                vec![
                    Pose::of(PART_1).turn([-10.0, 0.0, 0.0], Z, a),
                    // (Half a tooth on: its teeth are in the other's gaps.)
                    Pose::of(PART_2).turn([10.0, 0.0, 0.0], Z, 18.0 - a),
                ]
            }),
            [0.0, 0.0, 2.0],
        ),
        // A gear on a rack: the gear's turn is the rack's travel.
        "rack-pinion" => {
            const R: f64 = 8.0;
            (
                [
                    part(
                        SKETCH_1,
                        EXTRUDE_1,
                        &[rect(0.0, -R - 3.0, 44.0, 5.0)],
                        5.0,
                        false,
                    ),
                    part(
                        SKETCH_2,
                        EXTRUDE_2,
                        &[gear(0.0, 10, R - 1.3, R + 1.3)],
                        5.0,
                        false,
                    ),
                ]
                .concat(),
                Box::new(move |t| {
                    let a = 0.9 * wave(t, 1.2);
                    vec![
                        Pose::of(PART_2).turn(O, Z, a.to_degrees()),
                        Pose::of(PART_1).shift([R * a, 0.0, 0.0]),
                    ]
                }),
                [0.0, -3.0, 2.0],
            )
        }
        // A nut on a screw: a turn moves it one lead along.
        "screw-relation" => {
            let hex: Vec<[f64; 2]> = (0..6)
                .map(|i| {
                    let a = PI / 3.0 * i as f64;
                    [9.0 * a.cos(), 9.0 * a.sin()]
                })
                .collect();
            (
                [
                    part(SKETCH_1, EXTRUDE_1, &[circle(0.0, 0.0, 4.0)], 30.0, false),
                    part(SKETCH_2, EXTRUDE_2, &[polygon(&hex)], 6.0, false),
                ]
                .concat(),
                Box::new(move |t| {
                    let turns = 0.75 + 0.75 * wave(t, 1.0);
                    vec![Pose::of(PART_2).turn(O, Z, 360.0 * turns).shift([
                        0.0,
                        0.0,
                        3.0 + 12.0 * turns,
                    ])]
                }),
                [0.0, 0.0, 14.0],
            )
        }
        // Explode: an assembly's parts moved apart along a line, and back together.
        "explode" => (
            [
                plate().to_vec(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, 0.0, 22.0, 16.0)],
                    6.0,
                    false,
                )
                .to_vec(),
                vec![
                    // (The knob stands on the block: its sketch is on a plane at the block's
                    // top.)
                    Feature::new(
                        PLANE_1,
                        "Plane",
                        FeatureKind::Plane(PlaneFeature {
                            kind: PlaneType::Offset,
                            entities: vec![PlaneEntity::Plane(PlaneRef::Top)],
                            offset: 6.0,
                            offset_expr: mm(6.0),
                            ..Default::default()
                        }),
                    ),
                    sketch(
                        SKETCH_3,
                        "Sketch",
                        PlaneRef::Feature(cadrs_sketch::FeaturePlane {
                            feature: PLANE_1.0,
                            origin: [0.0, 0.0, 6.0],
                            u: [1.0, 0.0, 0.0],
                            v: [0.0, 1.0, 0.0],
                        }),
                        &[circle(0.0, 0.0, 5.0)],
                    ),
                    extrude(EXTRUDE_3, "Extrude", SKETCH_3, 6.0, false, BooleanOp::New),
                ],
            ]
            .concat(),
            Box::new(|t| {
                // Apart, held, together, held.
                let x = t.rem_euclid(4.0);
                let apart = if x < 2.0 {
                    (x / 1.2).min(1.0)
                } else {
                    1.0 - ((x - 2.0) / 1.2).min(1.0)
                };
                let apart = apart * apart * (3.0 - 2.0 * apart);
                vec![
                    Pose::of(PART_2).shift([0.0, 0.0, 7.0 * apart]),
                    Pose::of(PART_3).shift([0.0, 0.0, 15.0 * apart]),
                ]
            }),
            [0.0, 0.0, 10.0],
        ),
        // Two sliders: one's travel is the other's, times a ratio (here 2).
        _ => (
            [
                plate().to_vec(),
                part(
                    SKETCH_2,
                    EXTRUDE_2,
                    &[rect(0.0, -6.0, 8.0, 8.0)],
                    7.0,
                    false,
                )
                .to_vec(),
                part(SKETCH_3, EXTRUDE_3, &[rect(0.0, 6.0, 8.0, 8.0)], 7.0, false).to_vec(),
            ]
            .concat(),
            Box::new(move |t| {
                let x = 6.0 * wave(t, 1.4);
                vec![
                    Pose::of(PART_2).shift([x, 0.0, 0.0]),
                    Pose::of(PART_3).shift([2.0 * x, 0.0, 0.0]),
                ]
            }),
            [0.0, 0.0, 3.0],
        ),
    };
    let base = list.clone();
    Example {
        panes: vec![Pane {
            caption: &[],
            base,
            steps: 1,
            at: Box::new(move |_, _| Some(list.clone())),
            lines: no_lines(),
            ghost: Ghost::None,
            motion: Some(motion),
        }],
        focus,
        span: 64.0,
        flat: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(parts: &[Part]) -> f64 {
        parts
            .iter()
            .filter_map(|p| p.mass.as_ref().map(|m| m.volume))
            .sum()
    }

    /// Every pane of every example builds without an error at its ends and its middle, and its
    /// motion changes what is built (but a plane's, which builds no part).
    #[test]
    fn every_example_builds_at_every_step() {
        for tool in TOOLS {
            let example = example(tool).unwrap_or_else(|| panic!("{tool} has no example"));
            assert!((1..=3).contains(&example.panes.len()), "{tool}");
            for (k, pane) in example.panes.iter().enumerate() {
                let base = crate::rebuild::build(&pane.base);
                assert!(base.errors.is_empty(), "{tool} {k} base: {:?}", base.errors);
                let mut volumes = Vec::new();
                for x in [0.0, 0.5, 1.0] {
                    let list = (pane.at)(&base.parts, x)
                        .unwrap_or_else(|| panic!("{tool} {k} at {x}: a pick is missing"));
                    let built = crate::rebuild::build(&list);
                    assert!(
                        built.errors.is_empty(),
                        "{tool} {k} at {x}: {:?}",
                        built.errors
                    );
                    assert!(
                        !built.parts.is_empty() || *tool == "sweep",
                        "{tool} {k} at {x}"
                    );
                    volumes.push(volume(&built.parts));
                }
                println!("{tool} {k}: {volumes:.0?}");
                if let Some(motion) = &pane.motion {
                    // Its parts move instead: every one it moves is there, and it does move.
                    assert_eq!(pane.steps, 1, "{tool}");
                    let (a, b) = (motion(0.4), motion(1.1));
                    assert_ne!(a, b, "{tool}: nothing moves");
                    for pose in a {
                        assert!(
                            base.parts.iter().any(|p| p.id == pose.part),
                            "{tool}: no part {:?}",
                            pose.part
                        );
                    }
                } else if *tool != "plane" {
                    assert!(
                        (volumes[0] - volumes[2]).abs() > 1.0
                            || matches!(
                                *tool,
                                "transform" | "split" | "linear-pattern" | "pattern"
                            ),
                        "{tool} {k}: nothing changes ({volumes:?})"
                    );
                }
            }
        }
    }

    #[test]
    fn a_button_names_its_example() {
        assert_eq!(key("extrude", "Extrude").as_deref(), Some("extrude"));
        assert_eq!(key("sketch-line", "Line").as_deref(), Some("sketch-line"));
        // The constraints' button holds the one last used.
        assert_eq!(
            key("sketch-constraints", "Coincident").as_deref(),
            Some("sketch-constraint-coincident")
        );
        assert_eq!(key("sketch-constraints", "Pierce"), None);
        // A menu's items: the Part Studio's by what they say, the sketch's by their family.
        assert_eq!(key("edge-tool", "Chamfer").as_deref(), Some("chamfer"));
        assert_eq!(
            key("pattern-menu-circular", "Circular pattern").as_deref(),
            Some("circular-pattern")
        );
        assert_eq!(
            key("sketch-variant-tangent-arc", "Tangent arc").as_deref(),
            Some("sketch-arc")
        );
        assert_eq!(
            key("sketch-variant-bezier", "Bézier curve").as_deref(),
            Some("sketch-spline")
        );
        // The sketch's own Linear pattern is not the Part Studio's.
        assert_eq!(key("sketch-variant-linear-pattern", "Linear pattern"), None);
        assert_eq!(key("assembly-pattern", "Linear pattern"), None);
        assert_eq!(key("document-share", "Share"), None);
        for tool in TOOLS.iter().chain(drawn::TOOLS) {
            assert!(example(tool).is_some(), "{tool}");
        }
    }

    #[test]
    fn extrude_adds_removes_and_intersects() {
        let e = example("extrude").unwrap();
        let block = W * H * 12.0;
        let at = |k: usize, x: f64| {
            let pane = &e.panes[k];
            let base = crate::rebuild::build(&pane.base);
            volume(&crate::rebuild::build(&(pane.at)(&base.parts, x).unwrap()).parts)
        };
        let disc = std::f64::consts::PI * 64.0;
        let close = |a: f64, b: f64| (a - b).abs() < 1e-3 * b;
        assert!(close(at(0, 1.0), block + disc * 14.0), "{}", at(0, 1.0));
        assert!(close(at(1, 1.0), block - disc * 9.0), "{}", at(1, 1.0));
        let cylinder = std::f64::consts::PI * 169.0 * 12.0;
        assert!(
            at(2, 1.0) > 0.5 * cylinder && at(2, 1.0) < 0.95 * cylinder,
            "{}",
            at(2, 1.0)
        );
    }
}
