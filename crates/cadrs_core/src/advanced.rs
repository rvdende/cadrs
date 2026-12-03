//! The advanced features of P3.7: **Sweep** (PS19), **Loft** (PS20) and **Split** (PS18.5).
//! Their rebuild is in `rebuild/kernel_ops/advanced.rs`.

use cadrs_sketch::{CurveId, PlaneRef, PointId};
use serde::{Deserialize, Serialize};

use crate::document::{
    BodyType, BooleanOp, DirectionRef, EdgeRef, FaceRef, RegionRef, ThinWall, VertexRef,
};
use crate::ids::{FeatureId, PartId};

/// One piece of a sweep path (PS19.2): a part edge, a sketch curve, or every curve of a sketch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PathRef {
    Edge(EdgeRef),
    SketchCurve {
        sketch: FeatureId,
        curve: CurveId,
    },
    Sketch(FeatureId),
    /// A curve feature's curve (a Helix, `crate::surfacing`).
    Curve(FeatureId),
}

/// How the profile follows the path (the Sweep dialog's profile control, PS19.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProfileControl {
    /// The profile keeps its angle to the path.
    #[default]
    None,
    /// The profile keeps its orientation in space.
    KeepOrientation,
    /// The profile's plane keeps containing a direction.
    LockDirection,
    /// The profile keeps its angle to faces along the path (a sweep of curves).
    LockFaces,
}

impl ProfileControl {
    pub const ALL: [ProfileControl; 4] = [
        ProfileControl::None,
        ProfileControl::KeepOrientation,
        ProfileControl::LockDirection,
        ProfileControl::LockFaces,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProfileControl::None => "None",
            ProfileControl::KeepOrientation => "Keep profile orientation",
            ProfileControl::LockDirection => "Lock profile direction",
            ProfileControl::LockFaces => "Lock profile faces",
        }
    }
}

/// How a sweep's twist is given (the Sweep dialog's Twist type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TwistType {
    /// Whole turns over the path's length.
    #[default]
    Turns,
    /// An angle over the path's length (degrees).
    Angle,
    /// The length of path one turn takes (mm).
    Pitch,
}

/// A sweep's twist: the profile turns about the path as it goes, in proportion to the length
/// travelled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepTwist {
    pub kind: TwistType,
    /// Turns, degrees or mm, by `kind`.
    pub value: f64,
    pub expr: String,
    /// Counter-clockwise, seen looking back along the path from its end; else clockwise.
    #[serde(default)]
    pub ccw: bool,
}

impl SweepTwist {
    /// The whole turn (radians, right-handed about the direction of travel) over a path
    /// `length` mm long.
    pub fn radians(&self, length: f64) -> f64 {
        let turn = match self.kind {
            TwistType::Turns => self.value * std::f64::consts::TAU,
            TwistType::Angle => self.value.to_radians(),
            TwistType::Pitch => std::f64::consts::TAU * length / self.value,
        };
        if self.ccw { turn } else { -turn }
    }
}

/// A sweep's scale: the profile's size at the path's end over its size at the start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepScale {
    pub factor: f64,
    pub expr: String,
}

/// A Sweep (P3.7, PS19; the dialog in `ex4-step15.png`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SweepFeature {
    /// "Faces and sketch regions to sweep": regions...
    pub regions: Vec<RegionRef>,
    /// ...whole sketches (for surfaces and thin walls, their curves)...
    #[serde(default)]
    pub sketches: Vec<FeatureId>,
    /// ...and planar part faces.
    #[serde(default)]
    pub faces: Vec<FaceRef>,
    /// The "Sweep path".
    pub path: Vec<PathRef>,
    #[serde(default)]
    pub body: BodyType,
    #[serde(default)]
    pub thin: ThinWall,
    #[serde(default)]
    pub op: BooleanOp,
    #[serde(default)]
    pub merge_all: bool,
    #[serde(default)]
    pub merge_scope: Vec<PartId>,
    #[serde(default)]
    pub control: ProfileControl,
    /// The direction Lock profile direction keeps.
    #[serde(default)]
    pub lock_direction: Option<DirectionRef>,
    /// A surface's profile of curves (sketch curves, part edges) instead of regions or faces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile_curves: Vec<PathRef>,
    /// The faces Lock profile faces keeps the profile's angle to (none: those along the path).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lock_faces: Vec<FaceRef>,
    /// Twist: the profile turns about the path as it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twist: Option<SweepTwist>,
    /// Scale: the profile grows or shrinks about the path's point as it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<SweepScale>,
    /// Sections: sketches further along the path, in order, each the profile scaled, turned or
    /// moved in its plane; the profile becomes each where it lies and blends between them
    /// (FreeCAD's pipe through several sections). Empty: the profile as it is all along.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<FeatureId>,
    /// How Lock profile direction holds its direction.
    #[serde(default, skip_serializing_if = "LockStyle::is_square")]
    pub lock_style: LockStyle,
    /// An auxiliary spine the profile turns to face as it goes (FreeCAD's auxiliary pipe),
    /// instead of the profile control; empty for none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auxiliary: Vec<PathRef>,
    /// The spine's point the profile faces: at the same fraction of its length as the profile
    /// has gone along the path, else where it crosses the plane square to the path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auxiliary_curvilinear: bool,
}

/// How a sweep's Lock profile direction holds its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LockStyle {
    /// The profile stays square to the path, its plane holding the direction's part across the
    /// path.
    #[default]
    Square,
    /// The profile turns only about the direction, its plane holding the direction itself:
    /// where the path leans toward it the profile tilts off square (FreeCAD's binormal pipe).
    Tilted,
}

impl LockStyle {
    pub const ALL: [LockStyle; 2] = [LockStyle::Square, LockStyle::Tilted];

    pub fn is_square(&self) -> bool {
        *self == LockStyle::Square
    }
}

impl SweepFeature {
    /// The sketches it sweeps regions of (or whole) and takes path curves from.
    pub fn sketches(&self) -> Vec<FeatureId> {
        let mut v: Vec<FeatureId> = self.regions.iter().map(|r| r.sketch).collect();
        for s in self
            .sketches
            .iter()
            .copied()
            .chain(self.sections.iter().copied())
            .chain(
                self.path
                    .iter()
                    .chain(&self.profile_curves)
                    .chain(&self.auxiliary)
                    .filter_map(PathRef::sketch),
            )
        {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    pub fn problem(&self) -> Option<&'static str> {
        if self.regions.is_empty()
            && self.sketches.is_empty()
            && self.faces.is_empty()
            && self.profile_curves.is_empty()
        {
            return Some("Select a profile to sweep");
        }
        if !self.profile_curves.is_empty() && self.body != BodyType::Surface {
            return Some("A profile of curves sweeps a surface");
        }
        if self.control == ProfileControl::LockFaces && self.profile_curves.is_empty() {
            return Some("Lock profile faces sweeps a profile of curves");
        }
        if self.path.is_empty() {
            return Some("Select a sweep path");
        }
        #[allow(
            clippy::neg_cmp_op_on_partial_ord,
            reason = "a NaN scale factor must be refused as not greater than zero"
        )]
        if self.scale.as_ref().is_some_and(|s| !(s.factor > 0.0)) {
            return Some("The sweep's scale must be greater than zero");
        }
        #[allow(
            clippy::neg_cmp_op_on_partial_ord,
            reason = "a NaN pitch must be refused as not greater than zero"
        )]
        if self
            .twist
            .as_ref()
            .is_some_and(|t| t.kind == TwistType::Pitch && !(t.value > 0.0))
        {
            return Some("The twist's pitch must be greater than zero");
        }
        if !self.auxiliary.is_empty()
            && (self.twist.is_some()
                || self.scale.is_some()
                || !self.profile_curves.is_empty()
                || !self.faces.is_empty()
                || self.body == BodyType::Thin)
        {
            return Some(
                "An auxiliary spine sweeps a solid or surface of sketch regions, without twist or scale",
            );
        }
        if !self.sections.is_empty()
            && (self.twist.is_some()
                || self.scale.is_some()
                || !self.profile_curves.is_empty()
                || !self.faces.is_empty()
                || self.body == BodyType::Thin)
        {
            return Some(
                "Sections sweep a solid or surface of sketch regions, without twist or scale",
            );
        }
        if (self.twist.is_some() || self.scale.is_some()) && !self.profile_curves.is_empty() {
            return Some("A profile of curves sweeps without twist or scale");
        }
        if self.control == ProfileControl::LockDirection && self.lock_direction.is_none() {
            return Some("Select a direction to lock");
        }
        None
    }
}

/// One profile of a loft, in order (PS20.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LoftProfile {
    /// Regions of one sketch (joined into one contour: "Faces of Sketch 2").
    Regions {
        sketch: FeatureId,
        regions: Vec<RegionRef>,
    },
    /// A whole sketch.
    Sketch(FeatureId),
    /// A planar part face.
    Face(FaceRef),
    /// A point (first or last only): a sketch point...
    SketchPoint { sketch: FeatureId, point: PointId },
    /// ...or a vertex.
    Vertex(VertexRef),
    /// Curves (sketch curves, part edges, a curve feature's curve) joined end to end into one
    /// open chain: a surface loft through curves (Onshape's wire profile).
    Wire(Vec<PathRef>),
}

impl LoftProfile {
    /// The sketch it comes from, if any.
    pub fn sketch(&self) -> Option<FeatureId> {
        match self {
            LoftProfile::Regions { sketch, .. }
            | LoftProfile::Sketch(sketch)
            | LoftProfile::SketchPoint { sketch, .. } => Some(*sketch),
            LoftProfile::Wire(w) => w.iter().find_map(PathRef::sketch),
            _ => None,
        }
    }
}

impl PathRef {
    /// The sketch the curve is in, if any.
    pub fn sketch(&self) -> Option<FeatureId> {
        match self {
            PathRef::SketchCurve { sketch, .. } | PathRef::Sketch(sketch) => Some(*sketch),
            PathRef::Edge(_) | PathRef::Curve(_) => None,
        }
    }
}

/// A loft end's condition (PS20.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LoftCondition {
    #[default]
    None,
    NormalToProfile,
    TangentToProfile,
    /// Continue the faces next to a face profile (P3.10): tangent (G1) or with their curvature
    /// too (G2, two profiles). Only for a face as the first or last profile.
    MatchTangent,
    MatchCurvature,
    /// P3.11 (PS20.4): as Normal to profile, along a picked direction (the end's Direction
    /// field: an edge, a sketch line, a face's or a plane's normal, a mate connector's Z).
    NormalDirection,
    /// P3.11: as Tangent to profile, in the plane normal to a picked direction.
    TangentDirection,
}

impl LoftCondition {
    pub const ALL: [LoftCondition; 7] = [
        LoftCondition::None,
        LoftCondition::NormalToProfile,
        LoftCondition::TangentToProfile,
        LoftCondition::MatchTangent,
        LoftCondition::MatchCurvature,
        LoftCondition::NormalDirection,
        LoftCondition::TangentDirection,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LoftCondition::None => "None",
            LoftCondition::NormalToProfile => "Normal to profile",
            LoftCondition::TangentToProfile => "Tangent to profile",
            LoftCondition::MatchTangent => "Match tangent",
            LoftCondition::MatchCurvature => "Match curvature",
            LoftCondition::NormalDirection => "Normal direction",
            LoftCondition::TangentDirection => "Tangent direction",
        }
    }

    /// Conditions that take a picked direction.
    pub fn takes_direction(self) -> bool {
        matches!(
            self,
            LoftCondition::NormalDirection | LoftCondition::TangentDirection
        )
    }

    /// Conditions cadrs builds (all of them since P3.10; the Match ones need a face profile at
    /// that end, which the rebuild checks).
    pub fn available(self) -> bool {
        true
    }

    /// Conditions with a magnitude.
    pub fn has_magnitude(self) -> bool {
        self != LoftCondition::None
    }
}

/// A Loft (P3.7, PS20; the dialog in `ex4-step9.png`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoftFeature {
    pub profiles: Vec<LoftProfile>,
    #[serde(default)]
    pub body: BodyType,
    #[serde(default)]
    pub thin: ThinWall,
    #[serde(default)]
    pub op: BooleanOp,
    #[serde(default)]
    pub merge_all: bool,
    #[serde(default)]
    pub merge_scope: Vec<PartId>,
    #[serde(default)]
    pub start: LoftCondition,
    pub start_magnitude: f64,
    pub start_magnitude_expr: String,
    #[serde(default)]
    pub end: LoftCondition,
    pub end_magnitude: f64,
    pub end_magnitude_expr: String,
    /// P3.11: the Normal direction / Tangent direction conditions' directions.
    #[serde(default)]
    pub start_direction: Option<DirectionRef>,
    #[serde(default)]
    pub end_direction: Option<DirectionRef>,
    /// Guide curves, each a chain crossing every profile (a loft through curves).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<Vec<PathRef>>,
    /// The faces Match tangent continues at a curve profile (those along it), first and last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub start_faces: Vec<FaceRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub end_faces: Vec<FaceRef>,
}

impl Default for LoftFeature {
    fn default() -> Self {
        Self {
            profiles: Vec::new(),
            body: BodyType::Solid,
            thin: ThinWall::default(),
            op: BooleanOp::New,
            merge_all: false,
            merge_scope: Vec::new(),
            start: LoftCondition::None,
            start_magnitude: 1.0,
            start_magnitude_expr: "1".into(),
            end: LoftCondition::None,
            end_magnitude: 1.0,
            end_magnitude_expr: "1".into(),
            start_direction: None,
            end_direction: None,
            guides: Vec::new(),
            start_faces: Vec::new(),
            end_faces: Vec::new(),
        }
    }
}

impl LoftFeature {
    pub fn sketches(&self) -> Vec<FeatureId> {
        let mut v = Vec::new();
        let curves = self.profiles.iter().flat_map(|p| match p {
            LoftProfile::Wire(w) => w.iter().filter_map(PathRef::sketch).collect(),
            p => p.sketch().into_iter().collect::<Vec<_>>(),
        });
        let guides = self.guides.iter().flatten().filter_map(PathRef::sketch);
        for s in curves.chain(guides) {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    /// A loft through curves (its profiles are curves, not regions or faces).
    pub fn through_curves(&self) -> bool {
        self.profiles
            .iter()
            .any(|p| matches!(p, LoftProfile::Wire(_)))
    }

    pub fn problem(&self) -> Option<&'static str> {
        if self.profiles.len() < 2 {
            return Some("Select at least two profiles");
        }
        if self.through_curves() {
            if self.body != BodyType::Surface {
                return Some("A loft through curves makes a surface");
            }
            if self.profiles.iter().any(|p| {
                !matches!(
                    p,
                    LoftProfile::Wire(_) | LoftProfile::SketchPoint { .. } | LoftProfile::Vertex(_)
                )
            }) {
                return Some("Loft either curves or regions and faces, not both");
            }
        }
        let n = self.profiles.len();
        let point =
            |p: &LoftProfile| matches!(p, LoftProfile::SketchPoint { .. } | LoftProfile::Vertex(_));
        if self
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| point(p) && i != 0 && i + 1 != n)
        {
            return Some("A point can only be the first or last profile");
        }
        for (c, m) in [
            (self.start, self.start_magnitude),
            (self.end, self.end_magnitude),
        ] {
            if !c.available() {
                return Some(
                    "Match tangent and Match curvature need a face profile's neighbours (not available yet)",
                );
            }
            if c.has_magnitude() && !(m > 0.0 && m.is_finite()) {
                return Some("The magnitude must be greater than zero");
            }
        }
        if (self.start.takes_direction() && self.start_direction.is_none())
            || (self.end.takes_direction() && self.end_direction.is_none())
        {
            return Some("Select a direction for the profile condition");
        }
        None
    }
}

/// What splits the parts (PS18.5).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum SplitToolRef {
    /// A default plane or a Plane feature.
    Plane(PlaneRef),
    /// A part face: a planar face splits along its whole plane, another face by itself.
    Face(FaceRef),
    /// A sketch: its curves extruded both ways through the parts.
    Sketch(FeatureId),
    /// A curve feature's curve lying on the faces (a Projected curve; the Face type only): the
    /// faces cut along it.
    Curve(FeatureId),
}

/// What a Split cuts (P3.8, as Onshape's Split: "Part" and "Face").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SplitType {
    /// Parts cut in pieces, each piece a part.
    #[default]
    Part,
    /// Faces cut where the tool crosses them; the part stays one part, with more faces.
    Face,
}

impl SplitType {
    pub const ALL: [SplitType; 2] = [SplitType::Part, SplitType::Face];

    pub fn label(self) -> &'static str {
        match self {
            SplitType::Part => "Part",
            SplitType::Face => "Face",
        }
    }
}

fn yes() -> bool {
    true
}

/// A Split (P3.7, PS18.5): parts cut in pieces by a plane, a face or a sketch. The largest
/// piece of each part keeps it; the others are new parts. P3.8 adds Onshape's other options: the
/// Face type (faces split, the part kept whole), Keep tools (a surface split with stays),
/// Trim to face boundaries (a planar face splits only within its edges, not along its whole
/// plane) and Keep both sides (off: only the pieces on the tool's front, or with the flip its
/// back, stay).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitFeature {
    pub parts: Vec<PartId>,
    pub tool: Option<SplitToolRef>,
    #[serde(default)]
    pub split_type: SplitType,
    /// The faces to split (the Face type).
    #[serde(default)]
    pub faces: Vec<FaceRef>,
    #[serde(default)]
    pub keep_tools: bool,
    #[serde(default)]
    pub trim: bool,
    #[serde(default = "yes")]
    pub keep_both: bool,
    /// Keep the pieces behind the tool instead (Keep both sides off).
    #[serde(default)]
    pub flip: bool,
}

impl Default for SplitFeature {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            tool: None,
            split_type: SplitType::Part,
            faces: Vec::new(),
            keep_tools: false,
            trim: false,
            keep_both: true,
            flip: false,
        }
    }
}

impl SplitFeature {
    pub fn problem(&self) -> Option<&'static str> {
        match self.split_type {
            SplitType::Part if self.parts.is_empty() => return Some("Select parts to split"),
            SplitType::Face if self.faces.is_empty() => return Some("Select faces to split"),
            _ => {}
        }
        if self.tool.is_none() {
            return Some("Select a plane, face or sketch to split with");
        }
        None
    }
}
