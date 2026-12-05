//! The dialogs of the applied features (P3.6), laid out as Onshape's:
//!
//! - **Fillet** (`ex3-step8.png`, `ex3-step9.png`): **Edge | Full round** (Full round: *Side
//!   face 1*, *Center face*, *Side face 2*); *Entities to fillet*; *Tangent propagation*;
//!   *Measurement* Radius or Width; *Control* Distance, Conic (with *Rho*) or Curvature (with
//!   *Magnitude*); the Radius or Width with its arrow in the view; *Asymmetric* (P3.10: the
//!   second radius with its flip), *Partial fillet* (P3.11: Boundary type, First bound with its
//!   flip, Second bound), *Variable fillet* (P3.10: *Vertices* with a radius each, *Points
//!   on edge* with a location and radius each, *Smooth transition*), *Allow edge overflow*,
//!   *Smooth fillet corners* (Final: corners set back and blended, see `draft_ui`).
//! - **Chamfer** (`ex3-step7.png`): *Entities to chamfer*; *Measurement* Offset or Tangent;
//!   *Chamfer type* Equal distance, Two distances or Distance and angle; Distance (with the
//!   opposite-direction flip for the last two), Distance 2 or Angle; *Direction overrides*;
//!   *Tangent propagation*.
//! - **Shell** (`ex3-step3.png`): *Hollow*; *Faces to remove* (or *Parts to hollow*); *Shell
//!   thickness* with the opposite-direction flip (outward).
//! - **Hole** (`ex3-step5.png`): **Inch | Metric**, **Simple | Counterbore | Countersink**;
//!   *Sketch points to place holes*; *Merge scope*; Hole type, Size, Fastener fit or Pitch; the
//!   diameter; a Standard row (ANSI / ISO, as `intro-to-drawings/ex3-step6.png` shows it); Start
//!   plane; Termination with its flip; the depth, tip angle, counterbore or
//!   countersink and tapped depth rows. The title is the live callout (PS15.10). P3.10: the PEM®
//!   type with its fastener; Tap type, the Pitch as "1.50 mm (Coarse)", Fastener fit and the
//!   Thread class checkbox of a tapped hole, its Tap clearance row (threads); Start from
//!   selected plane with *Hole start plane*; Up to entity with its target; an *Offset* for Up to
//!   next and Up to entity; *Diameter tolerance* and *Depth tolerance* (their type, the upper and
//!   lower deviations and the precision) feeding the callout (PS15.8).
//! - **Draft** (P3.10): [`crate::draft_ui`].
//! - The P3.7 features' dialogs (Plane, Sweep, Loft, Split): [`crate::advanced_dialog`].
//!
//! The footer has the before/after slider (P3.9) and **Final** (PS19.6, PS21.11): while a feature
//! that isn't the last is edited, the view shows the Part Studio rolled back to it; Final shows
//! the features after it too.

use bevy::input_focus::InputFocus;
use bevy::prelude::*;
use cadrs_core::applied::{
    ChamferCornerStyle, ChamferMeasurement, ChamferType, EdgeOrFace, FilletControl,
    FilletMeasurement, FilletType,
};
use cadrs_core::hole::{
    Fit, HoleEnd, HoleSpec, HoleStandard, HoleStart, HoleStyle, HoleType, Length, PemType, TapType,
    ToleranceType,
};
use cadrs_core::{Feature, FeatureKind};
use cadrs_sketch::units::Quantity;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::node_graph::StaticCopy;
use cadrs_ui::prelude::*;
use cadrs_ui::{
    CheckboxChange, FeatureDialogAccept, FeatureDialogCancel, FeatureDialogState, NumberField,
    NumberFieldCommit, NumberFieldState, OptionRow, Select, SelectChange, SelectState,
    SelectionList, SelectionListActivate, SelectionListMove, SelectionListRemove,
    SelectionListState, TabStrip, TabStripSelect,
};

use crate::applied::{AppliedField, AppliedKind, AppliedSession, current, set};
use crate::extrude_dialog::flip_button_any;
use crate::parts::PartCache;
use crate::viewport::ViewportArea;
use crate::{ActiveDocument, AppState};

pub(crate) struct AppliedDialogPlugin;

impl Plugin for AppliedDialogPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(on_accept)
            .add_observer(on_cancel)
            .add_observer(on_tab)
            .add_observer(on_select)
            .add_observer(on_checkbox)
            .add_observer(on_number)
            .add_observer(on_button)
            .add_observer(on_list_remove)
            .add_observer(on_list_activate)
            .add_observer(on_list_move)
            .add_observer(crate::draft_ui::on_entry_group_activate)
            .add_observer(crate::draft_ui::on_entry_group_action)
            .add_observer(crate::draft_ui::on_entry_remove)
            .add_observer(crate::sheetmetal_ui::on_section_toggled);
    }
}

#[derive(Component)]
pub struct AppliedDialog;

/// The dialog's error line: why the feature failed (PS16.4: the shell's walls cross).
#[derive(Component)]
pub(crate) struct ErrorLine;

/// What decides the dialog's rows (it is rebuilt when this changes).
#[derive(Component, Debug, Clone, PartialEq)]
pub(crate) struct Layout(String);

/// What an interactive part of the dialog is for.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    // Lists
    Entities,
    Overrides,
    Faces,
    Points,
    MergeScope,
    Side1,
    Center,
    Side2,
    // Selects
    Measurement,
    Control,
    ChamferKind,
    ChamferCorners,
    HoleType,
    Size,
    Fit,
    Pitch,
    Start,
    End,
    // Numbers
    Size1,
    Distance2,
    Angle,
    Thickness,
    Diameter,
    Depth,
    /// The hole's Tip angle: a dropdown (`ex5-step8.png`: "118 deg ▾", P3.10 judge).
    TipAngle,
    CboreDiameter,
    CboreDepth,
    CsinkDiameter,
    CsinkAngle,
    TappedDepth,
    Rho,
    Magnitude,
    // Tabs
    Standard,
    /// The Standard row (ANSI / ISO, `ex3-step6.png`).
    StandardSelect,
    Style,
    FilletTab,
    // Buttons
    Flip,
    // P3.7 (`crate::advanced_dialog`). Lists:
    PlaneEntities,
    SweepProfile,
    SweepPath,
    LockDirection,
    /// The faces Lock profile faces keeps the profile at an angle to.
    LockFaces,
    LoftProfiles,
    /// P3.11: the loft's Start direction and End direction fields.
    LoftStartDirection,
    LoftEndDirection,
    SplitParts,
    SplitTool,
    // Selects
    PlaneType,
    ProfileControl,
    StartCondition,
    EndCondition,
    // Numbers
    PlaneOffset,
    PlaneAngle,
    StartMagnitude,
    EndMagnitude,
    Thickness1,
    Thickness2,
    // Tabs
    BodyTab,
    OpTab,
    /// A Split's Part / Face tabs (P3.8).
    SplitTypeTab,
    // Buttons
    FlipWall,
    Final,
    // P3.8 (`crate::pattern_dialog`). Lists:
    PatternEntities,
    PatternDirection,
    PatternDirection2,
    PatternAxis,
    PatternPath,
    SkipList,
    MirrorPlane,
    ConnectorOrigin,
    /// P3B.7: the Between entity, the Realign axes and the Owner entity.
    ConnectorBetween,
    ConnectorPrimary,
    ConnectorSecondary,
    /// P3.11: the Mate connector feature's Alignment.
    ConnectorAlignment,
    ConnectorOwner,
    // Selects
    PatternType,
    ConnectorOriginType,
    // Numbers
    PatternDistance,
    PatternDistance2,
    PatternCount,
    PatternCount2,
    PatternAngle,
    PatternScale,
    PatternScaleRuns,
    ConnectorX,
    ConnectorY,
    ConnectorZ,
    ConnectorRotation,
    // Buttons
    PatternFlip,
    PatternFlip2,
    SkipClear,
    CreateSelectionFaces,
    ConnectorButton,
    ConnectorReorient,
    /// P3B.7: the flip primary axis button.
    ConnectorFlip,
    HoleConnectorButton,
    // P3.10 (`crate::draft_ui`). Lists:
    DraftNeutral,
    DraftFaces,
    HoleStartPlane,
    HoleUpTo,
    FilletVertices,
    FilletEdgePoints,
    // Selects
    TapType,
    ThreadClass,
    PemKind,
    DiameterTolType,
    DepthTolType,
    DiameterTolPrecision,
    DepthTolPrecision,
    // Numbers
    DraftAngle,
    FilletSecond,
    TapClearance,
    HoleOffset,
    /// The hole offset's flip (P3.10 judge).
    HoleOffsetFlip,
    DiameterTolUpper,
    DiameterTolLower,
    DepthTolUpper,
    DepthTolLower,
    /// P3.11 (PS15.8): a counterbore or countersink tolerance's rows: its
    /// [`cadrs_core::hole::StyleTolerance`] (by index) and the row (0 type, 1 upper, 2 lower,
    /// 3 precision).
    StyleTol(u8, u8),
    /// A variable fillet's k-th vertex radius, and its k-th point's location and radius.
    VertexRadius(u8),
    PointLocation(u8),
    PointRadius(u8),
    /// A variable fillet's k-th vertex entry and k-th point entry, the point's Edge field, and
    /// the "Add point on edge" button (P3.10 judge: entries as the course lays them out).
    VertexEntry(u8),
    PointEntry(u8),
    PointEdge(u8),
    AddEdgePoint,
    /// P3.11 (PS14.6): a partial fillet's Boundary type select, its First and Second bound (the
    /// flag: given as a length, else as a parameter 0–1) and the First bound's flip.
    PartialBound,
    PartialFirst(bool),
    PartialSecond(bool),
    PartialFlip,
    // Tabs
    DraftTypeTab,
    // The Transform (`crate::transform_ui`). Lists:
    TransformParts,
    TransformLine,
    TransformDirection,
    TransformFrom,
    TransformTo,
    TransformAxis,
    TransformScalePoint,
    // Selects
    TransformType,
    // Numbers
    TransformDistance,
    TransformX,
    TransformY,
    TransformZ,
    TransformAngle,
    TransformScale,
    /// Scale by XYZ's factors.
    TransformScaleX,
    TransformScaleY,
    TransformScaleZ,
    // Buttons
    TransformFlipPrimary,
    TransformReorient,
    // The surfacing features (`crate::surfacing_ui`).
    ThickenEntities,
    ThickenThickness1,
    ThickenThickness2,
    HelixEntity,
    HelixType,
    HelixPathType,
    HelixRevolutions,
    HelixPitch,
    HelixHeight,
    HelixRadius,
    HelixStartAngle,
    HelixTaper,
    HelixHandedness,
    FillEdges,
    EncloseSurfaces,
    FillContinuity,
    // Publish geometry (`crate::publish_ui`).
    PublishName,
    PublishFaces,
    PublishParts,
    PublishEdges,
    PublishSketches,
    PublishConnectors,
    // The Thread (`crate::thread_ui`).
    ThreadEdge,
    ThreadStandard,
    ThreadSize,
    ThreadPitch,
    ThreadEnd,
    ThreadLength,
    ThreadDiameter,
    ThreadCustomPitch,
    ThreadHand,
    // The Rib (`crate::rib_ui`).
    RibCurves,
    RibParts,
    RibThickness,
    RibDirection,
    /// The *All threads* buttons: every Thread of the studio cosmetic (true) or modelled.
    ThreadsAll(bool),
    // The Frame (`crate::frame_ui`).
    FramePath,
    FrameFamily,
    FrameSize,
    FrameSketch,
    FrameAnchor,
    FrameAngle,
    FrameCapThickness,
    FrameGussetSize,
    FrameGussetThickness,
    FrameGussetChamfer,
    FrameGussetPosition,
    FrameCorner,
    FrameCorners,
    FrameTrim,
    /// A corner override's treatment and its flip, by its place in the list.
    FrameOverride(u8),
    FrameOverrideFlip(u8),
    FrameOverrideTurn(u8),
    FrameEndOffset,
    FrameMembers,
    FrameTrimPlanes,
    /// A member override's angle, by its place in the list.
    FrameMemberAngle(u8),
    // The Gear (`crate::gear_ui`).
    GearFace,
    GearShaft,
    GearMateShaft,
    GearType,
    GearTeeth,
    GearModule,
    GearPressureAngle,
    GearStyle,
    GearHelixAngle,
    GearHand,
    GearWidth,
    GearBore,
    GearRim,
    GearPitchAngle,
    GearLength,
    GearHeight,
    GearBacklash,
    GearX,
    GearY,
    GearZ,
    GearAxis,
    GearRotation,
    GearSpiral,
    GearCutter,
    GearShaftAngle,
    GearTilt,
    GearMateTeeth,
    GearOffset,
    GearMount,
    GearPressureShift,
    GearEndRelief,
    GearQuotient,
    GearRatio,
    GearMember,
    // The direct edits (`crate::direct_edit_ui`).
    DirectEditFaces,
    DirectEditDistance,
    // The Dome (`crate::dome_ui`).
    DomeFaces,
    DomeHeight,
    // The 3D sketch (`crate::sketch3d_ui`): its points and curves, the typed point's X, Y, Z,
    // Add point, and the Line, Arc and Spline buttons.
    Sketch3dPoints,
    Sketch3dCurves,
    // Wrap (`crate::wrap_ui`).
    WrapRegions,
    WrapFace,
    WrapDepth,
    // P3I.2: the Sheet metal model (`crate::sheetmetal_ui`). Tabs:
    SmOpTab,
    // Lists
    SmParts,
    SmExclude,
    SmBends,
    SmCurves,
    SmArcs,
    SmFaces,
    SmUpTo,
    SmSecondUpTo,
    // Selects
    SmEndType,
    SmSecondEndType,
    SmBendCalc,
    SmCornerType,
    SmBendReliefType,
    // Numbers
    SmNumber(SmNum),
    // Buttons
    SmExtrudeFlip,
    SmThicknessFlip,
    /// P3I.4: Flange, Hem and Make joint (`crate::sheetmetal_features_ui`).
    Smf(crate::sheetmetal_features_ui::SmfRole),
    /// P3I.6: the flat pattern extrude's regions (`crate::flat_ui`).
    FlatRegions,
}

/// The Sheet metal model dialog's numbers (P3I.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmNum {
    Clearance,
    Depth,
    SecondDepth,
    Thickness,
    BendRadius,
    KFactor,
    RolledK,
    Allowance,
    Deduction,
    MinimalGap,
    CornerScale,
    CornerSize,
    BendDepthScale,
    BendWidthScale,
}

fn name_of(features: &[Feature], op: cadrs_sketch::OpId) -> String {
    features
        .iter()
        .find(|f| f.id.0 == op)
        .map_or_else(|| tr("model-unknown-part"), |f| f.name.clone())
}

fn entity_label(features: &[Feature], e: &EdgeOrFace) -> String {
    match e {
        EdgeOrFace::Edge(r) => tr_with(
            "common-edge-of",
            &[(
                "name",
                &name_of(features, crate::parts::edge_maker(features, &r.edge)),
            )],
        ),
        EdgeOrFace::Face(r) => {
            tr_with("common-face-of", &[("name", &name_of(features, r.face.op))])
        }
    }
}

/// The items of a list for the feature.
fn items(features: &[Feature], cache: &PartCache, kind: &FeatureKind, role: Role) -> Vec<String> {
    match (kind, role) {
        (FeatureKind::Fillet(x), Role::Entities) => x
            .entities
            .iter()
            .map(|e| entity_label(features, e))
            .collect(),
        (FeatureKind::Chamfer(x), Role::Entities) => x
            .entities
            .iter()
            .map(|e| entity_label(features, e))
            .collect(),
        (FeatureKind::Chamfer(x), Role::Overrides) => x
            .overrides
            .iter()
            .map(|e| entity_label(features, &EdgeOrFace::Edge(*e)))
            .collect(),
        (FeatureKind::Shell(x), Role::Faces) if x.hollow => {
            crate::applied::part_names(cache, &x.parts)
        }
        (FeatureKind::Shell(x), Role::Faces) => x
            .faces
            .iter()
            .map(|f| entity_label(features, &EdgeOrFace::Face(*f)))
            .collect(),
        (FeatureKind::Hole(x), Role::Points) => {
            let mut v: Vec<String> = x
                .points
                .iter()
                .map(|p| {
                    tr_with(
                        "common-vertex-of",
                        &[("name", &name_of(features, p.sketch.0))],
                    )
                })
                .collect();
            v.extend(x.sketches.iter().map(|s| name_of(features, s.0)));
            // P3.8 (PS15.2): its mate connectors ("Pattern Axis").
            v.extend(crate::pattern_dialog::hole_connector_items(features, x));
            v
        }
        (FeatureKind::Hole(x), Role::MergeScope) => {
            crate::applied::part_names(cache, &x.merge_scope)
        }
        (FeatureKind::Fillet(x), Role::Side1 | Role::Center | Role::Side2) => {
            let list = match role {
                Role::Side1 => &x.side1,
                Role::Center => &x.center,
                _ => &x.side2,
            };
            list.iter()
                .map(|f| entity_label(features, &EdgeOrFace::Face(*f)))
                .collect()
        }
        (FeatureKind::SheetMetalModel(x), r) => {
            crate::sheetmetal_ui::items(features, cache, x, r).unwrap_or_default()
        }
        (FeatureKind::SheetMetal(_), r) => {
            crate::sheetmetal_features_ui::items(features, kind, r).unwrap_or_default()
        }
        _ => crate::advanced_dialog::items(features, cache, kind, role).unwrap_or_default(),
    }
}

/// Whether three or more members meet at each of a Frame feature's corner overrides (as its
/// last rebuild found).
fn frame_many(cache: &PartCache, feature: cadrs_core::FeatureId) -> Vec<bool> {
    cache
        .frame_corners
        .iter()
        .find(|c| c.feature == feature)
        .map(|c| c.ends.iter().map(|n| *n >= 3).collect())
        .unwrap_or_default()
}

/// What a dialog's rows depend on: the dialog is built again when it changes. The one place it
/// is worked out, for the dialog as it is built and as it is checked each frame (two that
/// differ build the dialog again every frame: nothing in it can be clicked).
fn dialog_layout(kind: &FeatureKind, cache: &PartCache, feature: cadrs_core::FeatureId) -> Layout {
    let mut layout = layout_of(kind);
    // A Frame's override rows offer the next pair where three or more members meet.
    if matches!(kind, FeatureKind::Frame(_)) {
        layout += &format!(" {:?}", frame_many(cache, feature));
    }
    Layout(layout)
}

fn layout_of(kind: &FeatureKind) -> String {
    match kind {
        FeatureKind::Fillet(x) => {
            format!(
                "fillet {:?} {:?} {:?} {} {} {} {} {} {}",
                x.kind,
                x.measurement,
                x.control,
                x.asymmetric,
                x.flip_asymmetric,
                x.variable,
                x.vertices.len(),
                x.edge_points.len(),
                x.smooth_transition,
            ) + &format!(" {} {:?} {}", x.partial, x.partial_bound, x.flip_partial)
        }
        // The flip buttons' icons show their state, so a flip rebuilds the rows.
        FeatureKind::Chamfer(x) => format!("chamfer {:?} {}", x.kind, x.flip),
        FeatureKind::Shell(x) => format!("shell {} {}", x.hollow, x.outward),
        FeatureKind::Hole(x) => {
            let s = &x.spec;
            format!(
                "hole {:?} {:?} {:?} {:?} {} {:?} {} {:?} {} {:?} {:?} {:?}",
                s.standard,
                s.style,
                s.hole_type,
                s.end,
                x.flip,
                s.start,
                s.thread_class,
                s.end_offset.as_ref().map(|o| o.value < 0.0),
                s.diameter_tol.kind != ToleranceType::None,
                s.depth_tol.kind,
                s.diameter_tol.kind,
                cadrs_core::hole::StyleTolerance::ALL.map(|w| s.style_tol(w).kind)
            )
        }
        FeatureKind::SheetMetalModel(x) => crate::sheetmetal_ui::layout(x),
        k @ (FeatureKind::SheetMetalLoft(_) | FeatureKind::Form(_) | FeatureKind::TagForm(_)) => {
            crate::sheetmetal_p3i9_ui::layout(k).unwrap_or_default()
        }
        k @ FeatureKind::SheetMetal(_) => {
            crate::sheetmetal_features_ui::layout(k).unwrap_or_default()
        }
        FeatureKind::SheetMetalTool(x) => crate::sheetmetal_tools_ui::layout(x),
        k => crate::advanced_dialog::layout(k).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------------------------
// Building

pub(crate) fn list(
    b: &mut ChildSpawner,
    t: &Theme,
    name: &str,
    placeholder: &str,
    role: Role,
    items: Vec<String>,
    active: bool,
) {
    b.spawn((
        role,
        SelectionList::new(name.to_string())
            .placeholder(placeholder)
            .items(items)
            .active(active)
            .build(t),
    ))
    .entry::<Node>()
    .and_modify(|mut n| {
        n.flex_grow = 0.0;
        n.margin = UiRect::vertical(Val::Px(2.0));
    });
}

/// A labelled select ("Measurement  Radius ▾"), with an optional flip button after it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_row(
    b: &mut ChildSpawner,
    t: &Theme,
    name: &str,
    label: &str,
    role: Role,
    options: &[(String, bool)],
    selected: usize,
    flip: Option<bool>,
) {
    let mut select = Select::new(name.to_string());
    for (o, enabled) in options {
        select = select.option(o.clone(), *enabled);
    }
    b.spawn(Node {
        height: Val::Px(28.0),
        margin: UiRect::top(Val::Px(2.0)),
        align_items: AlignItems::Center,
        column_gap: Val::Px(4.0),
        ..default()
    })
    .with_children(|r| {
        if !label.is_empty() {
            r.spawn((
                t.text(
                    label,
                    t.font_sm,
                    bevy::text::FontWeight::NORMAL,
                    t.muted_foreground,
                ),
                Node {
                    width: Val::Px(80.0),
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
        }
        r.spawn((role, select.selected(selected).build(t)))
            .entry::<Node>()
            .and_modify(|mut n| n.flex_grow = 1.0);
        if let Some(f) = flip {
            flip_button_any(
                r,
                t,
                &format!("{name}-flip"),
                Role::Flip,
                f,
                &tr("common-opposite-direction"),
            );
        }
    });
}

pub(crate) fn number(
    b: &mut ChildSpawner,
    t: &Theme,
    name: &str,
    label: &str,
    role: Role,
    text: &str,
    flip: Option<bool>,
) {
    b.spawn(Node {
        align_items: AlignItems::Center,
        column_gap: Val::Px(4.0),
        ..default()
    })
    .with_children(|r| {
        r.spawn((
            role,
            NumberField::new(name.to_string(), label.to_string())
                .text(text.to_string())
                .label_width(96.0)
                .variables()
                .build(t),
        ))
        .entry::<Node>()
        .and_modify(|mut n| n.flex_grow = 1.0);
        if let Some(f) = flip {
            flip_button_any(
                r,
                t,
                &format!("{name}-flip"),
                Role::Flip,
                f,
                &tr("common-opposite-direction"),
            );
        }
    });
}

pub(crate) fn opts<T: Copy + PartialEq, L: Into<String>>(
    all: &[T],
    label: impl Fn(T) -> L,
    enabled: impl Fn(T) -> bool,
) -> Vec<(String, bool)> {
    all.iter()
        .map(|x| (label(*x).into(), enabled(*x)))
        .collect()
}

// The core's option names (their `label()`s are English), in the current language.

pub(crate) fn fillet_measurement_text(m: FilletMeasurement) -> String {
    tr(match m {
        FilletMeasurement::Radius => "model-radius",
        FilletMeasurement::Width => "model-width",
    })
}

pub(crate) fn fillet_control_text(c: FilletControl) -> String {
    tr(match c {
        FilletControl::Distance => "common-distance",
        FilletControl::Conic => "model-fillet-conic",
        FilletControl::Curvature => "model-fillet-curvature",
    })
}

pub(crate) fn chamfer_measurement_text(m: ChamferMeasurement) -> String {
    tr(match m {
        ChamferMeasurement::Offset => "common-offset",
        ChamferMeasurement::Tangent => "model-chamfer-tangent",
    })
}

pub(crate) fn chamfer_corners_text(c: ChamferCornerStyle) -> String {
    tr(match c {
        ChamferCornerStyle::Pointed => "model-chamfer-pointed",
        ChamferCornerStyle::Flattened => "model-chamfer-flattened",
    })
}

pub(crate) fn chamfer_type_text(c: ChamferType) -> String {
    tr(match c {
        ChamferType::EqualDistance => "model-chamfer-equal-distance",
        ChamferType::TwoDistances => "model-chamfer-two-distances",
        ChamferType::DistanceAngle => "model-chamfer-distance-and-angle",
    })
}

pub(crate) fn hole_style_text(h: HoleStyle) -> String {
    tr(match h {
        HoleStyle::Simple => "model-hole-simple",
        HoleStyle::Counterbore => "model-hole-counterbore",
        HoleStyle::Countersink => "model-hole-countersink",
    })
}

pub(crate) fn hole_type_text(h: HoleType) -> String {
    match h {
        HoleType::Drilled => tr("model-hole-drilled"),
        HoleType::Clearance => tr("model-hole-clearance"),
        HoleType::Tapped => tr("model-hole-tapped"),
        // A brand name.
        HoleType::Pem => h.label().to_string(),
    }
}

pub(crate) fn tap_type_text(x: TapType) -> String {
    tr(match x {
        TapType::Straight => "model-hole-straight-tap",
        TapType::Tapered => "model-hole-tapered-tap",
    })
}

pub(crate) fn pem_type_text(x: PemType) -> String {
    tr(match x {
        PemType::Nut => "model-hole-pem-nut",
        PemType::Stud => "model-hole-pem-stud",
    })
}

pub(crate) fn fit_text(x: Fit) -> String {
    tr(match x {
        Fit::Close => "model-hole-fit-close",
        Fit::Normal => "model-hole-fit-normal",
        Fit::Loose => "model-hole-fit-loose",
    })
}

pub(crate) fn hole_start_text(x: HoleStart) -> String {
    tr(match x {
        HoleStart::Part => "model-hole-start-part",
        HoleStart::SketchPlane => "model-hole-start-sketch-plane",
        HoleStart::SelectedPlane => "model-hole-start-selected-plane",
    })
}

pub(crate) fn hole_end_text(x: HoleEnd) -> String {
    tr(match x {
        HoleEnd::ThroughAll => "model-hole-end-through",
        HoleEnd::Blind => "model-blind",
        HoleEnd::UpToNext => "model-up-to-next",
        HoleEnd::UpToEntity => "model-up-to-entity",
    })
}

pub(crate) fn index_of<T: PartialEq>(all: &[T], x: &T) -> usize {
    all.iter().position(|y| y == x).unwrap_or(0)
}

fn footer(f: &mut ChildSpawner, t: &Theme, name: &str, show_final: bool) {
    f.spawn(Node {
        flex_grow: 1.0,
        padding: UiRect::left(Val::Px(2.0)),
        ..default()
    })
    .with_child(crate::feature_list::preview_slider(t, name));
    // Final: the whole Part Studio while a feature before the end is edited.
    f.spawn((
        Role::Final,
        crate::feature_list::FinalButton,
        cadrs_ui::Button::new(format!("{name}-final"))
            .label(tr("model-dialog-final"))
            .small()
            .outline()
            .selected(show_final)
            .tooltip(tr("model-dialog-final-tooltip"))
            .build(t),
    ))
    .entry::<Node>()
    .and_modify(|mut n| n.margin = UiRect::right(Val::Px(4.0)));
    f.spawn(crate::help::help_icon(format!("{name}-help"), name));
}

pub(crate) fn body_column(b: &mut ChildSpawner, f: impl FnOnce(&mut ChildSpawner)) {
    b.spawn(Node {
        flex_direction: FlexDirection::Column,
        padding: UiRect::new(Val::Px(2.0), Val::Px(3.0), Val::Px(6.0), Val::ZERO),
        ..default()
    })
    .with_children(f);
}

#[allow(clippy::too_many_arguments)]
fn dialog(
    theme: &Theme,
    f: &Feature,
    valid: bool,
    field: AppliedField,
    show_final: bool,
    sections: [bool; 4],
    features: &[Feature],
    cache: &PartCache,
) -> Option<impl Bundle> {
    let layout = dialog_layout(&f.kind, cache, f.id);
    let card = card(
        theme, f, valid, field, show_final, sections, features, cache,
    )?;
    Some((
        AppliedDialog,
        layout,
        DespawnOnExit(AppState::Document),
        card.build(theme),
    ))
}

/// A copy of an applied feature's dialog (a fillet's, a hole's, a pattern's…) with its
/// parameters, shown for looks (the node view's node of a feature not being edited,
/// [`crate::node_view`]); `None` for a feature without such a dialog.
pub(crate) fn static_card(
    theme: &Theme,
    el: &cadrs_core::Element,
    cache: &PartCache,
    f: &Feature,
) -> Option<FeatureDialog> {
    AppliedKind::of(&f.kind)?;
    let valid = f.is_valid() && !cache.errors.contains_key(&f.id);
    // No selection field waits for picks; every section shown.
    card(
        theme,
        f,
        valid,
        AppliedField::Idle,
        false,
        [true; 4],
        el.features(),
        cache,
    )
}

/// The dialog's card: its title, rows and footer.
#[allow(clippy::too_many_arguments)]
fn card(
    theme: &Theme,
    f: &Feature,
    valid: bool,
    field: AppliedField,
    show_final: bool,
    sections: [bool; 4],
    features: &[Feature],
    cache: &PartCache,
) -> Option<FeatureDialog> {
    let tb = theme.clone();
    let tf = theme.clone();
    let kind = f.kind.clone();
    let name = match &kind {
        FeatureKind::Fillet(_) => "fillet",
        FeatureKind::Chamfer(_) => "chamfer",
        FeatureKind::Shell(_) => "shell",
        FeatureKind::Hole(_) => "hole",
        FeatureKind::SheetMetalModel(_) => "sheet-metal-model",
        k @ (FeatureKind::SheetMetalLoft(_) | FeatureKind::Form(_) | FeatureKind::TagForm(_)) => {
            crate::sheetmetal_p3i9_ui::name(k)?.0
        }
        k @ FeatureKind::SheetMetal(_) => crate::sheetmetal_features_ui::name(k)?,
        FeatureKind::SheetMetalTool(x) => crate::sheetmetal_tools_ui::dialog_name(x),
        k => crate::advanced_dialog::name(k)?,
    };
    // P3I.5: the sheet metal features' lists.
    let sm_items = match &kind {
        FeatureKind::SheetMetalTool(x) => crate::sheetmetal_tools_ui::items(features, cache, x),
        _ => Vec::new(),
    };
    let lists: Vec<(Role, Vec<String>)> = [
        Role::Entities,
        Role::Overrides,
        Role::Faces,
        Role::Points,
        Role::MergeScope,
        Role::Side1,
        Role::Center,
        Role::Side2,
        Role::PlaneEntities,
        Role::SweepProfile,
        Role::SweepPath,
        Role::LockDirection,
        Role::LockFaces,
        Role::LoftProfiles,
        Role::SplitParts,
        Role::SplitTool,
        Role::PatternEntities,
        Role::PatternDirection,
        Role::PatternDirection2,
        Role::PatternAxis,
        Role::PatternPath,
        Role::SkipList,
        Role::MirrorPlane,
        Role::ConnectorOrigin,
        Role::ConnectorBetween,
        Role::ConnectorPrimary,
        Role::ConnectorSecondary,
        Role::ConnectorAlignment,
        Role::ConnectorOwner,
        Role::DraftNeutral,
        Role::DraftFaces,
        Role::HoleStartPlane,
        Role::HoleUpTo,
        Role::FilletVertices,
        Role::FilletEdgePoints,
        Role::VertexEntry(0),
        Role::PointEntry(0),
        Role::PointEdge(0),
        Role::TransformParts,
        Role::TransformLine,
        Role::TransformDirection,
        Role::TransformFrom,
        Role::TransformTo,
        Role::TransformAxis,
        Role::TransformScalePoint,
        Role::SmParts,
        Role::SmExclude,
        Role::SmBends,
        Role::SmCurves,
        Role::SmArcs,
        Role::SmFaces,
        Role::SmUpTo,
        Role::SmSecondUpTo,
        Role::FlatRegions,
        Role::DirectEditFaces,
        Role::DomeFaces,
        Role::Sketch3dPoints,
        Role::Sketch3dCurves,
        Role::WrapRegions,
        Role::WrapFace,
        Role::HelixEntity,
        Role::FillEdges,
        Role::EncloseSurfaces,
        Role::PublishFaces,
        Role::PublishParts,
        Role::PublishEdges,
        Role::PublishSketches,
        Role::PublishConnectors,
        Role::ThreadEdge,
        Role::RibCurves,
        Role::RibParts,
        Role::FramePath,
        Role::FrameSketch,
        Role::FrameCorners,
        Role::FrameTrim,
        Role::FrameMembers,
        Role::FrameTrimPlanes,
        Role::GearFace,
        Role::GearShaft,
        Role::GearMateShaft,
    ]
    .into_iter()
    .chain(crate::sheetmetal_features_ui::LIST_ROLES)
    .map(|r| (r, items(features, cache, &kind, r)))
    .chain(
        // A Frame override's next pair: offered (an item) where three or more members meet.
        frame_many(cache, f.id)
            .into_iter()
            .enumerate()
            .map(|(i, many)| {
                let n = i.min(u8::MAX.into()) as u8;
                (
                    Role::FrameOverrideTurn(n),
                    if many {
                        vec![String::new()]
                    } else {
                        Vec::new()
                    },
                )
            }),
    )
    .collect();
    let items_of = move |r: Role| {
        lists
            .iter()
            .find(|(x, _)| *x == r)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    // P3I.9's lists.
    let sm9_items = crate::sheetmetal_p3i9_ui::lists(features, cache, &kind);
    Some(
        FeatureDialog::new(format!("{name}-dialog"))
            .title(f.name.clone())
            .valid(valid)
            .width(match name {
                "hole" => 246.0,
                // P3I.2: Onshape's sheet metal dialog is a little wider than most.
                "sheet-metal-model" => 262.0,
                "sheet-metal-loft" | "tag" => 230.0,
                "sheet-metal-flange" | "sheet-metal-hem" | "sheet-metal-make-joint" => 222.0,
                n if n.starts_with("sheet-metal-") => 228.0,
                "chamfer" | "sweep" | "loft" | "plane" | "draft" | "transform" => 216.0,
                "linear-pattern" | "circular-pattern" | "curve-pattern" | "mirror"
                | "mate-connector" => 216.0,
                _ => 202.0,
            })
            .body_padding(UiRect::ZERO)
            .body(move |b| {
                let t = &tb;
                match &kind {
                    FeatureKind::Fillet(x) if x.kind == FilletType::FullRound => {
                        b.spawn((
                            Role::FilletTab,
                            TabStrip::new("fillet-type")
                                .compact()
                                .tab(tr("common-edge"))
                                .tab(tr("model-fillet-full-round"))
                                .selected(1)
                                .build(t),
                        ));
                        body_column(b, |b| {
                            list(
                                b,
                                t,
                                "fillet-side1-field",
                                &tr("model-fillet-side-face-1"),
                                Role::Side1,
                                items_of(Role::Side1),
                                field == AppliedField::Side1,
                            );
                            list(
                                b,
                                t,
                                "fillet-center-field",
                                &tr("model-fillet-center-face"),
                                Role::Center,
                                items_of(Role::Center),
                                field == AppliedField::Center,
                            );
                            list(
                                b,
                                t,
                                "fillet-side2-field",
                                &tr("model-fillet-side-face-2"),
                                Role::Side2,
                                items_of(Role::Side2),
                                field == AppliedField::Side2,
                            );
                        });
                    }
                    FeatureKind::Fillet(x) => {
                        b.spawn((
                            Role::FilletTab,
                            TabStrip::new("fillet-type")
                                .compact()
                                .tab(tr("common-edge"))
                                .tab(tr("model-fillet-full-round"))
                                .selected(0)
                                .build(t),
                        ));
                        body_column(b, |b| {
                            list(
                                b,
                                t,
                                "fillet-entities-field",
                                &tr("model-fillet-entities"),
                                Role::Entities,
                                items_of(Role::Entities),
                                field == AppliedField::Entities,
                            );
                            b.spawn(
                                OptionRow::new(
                                    "fillet-tangent-propagation",
                                    tr("model-tangent-propagation"),
                                )
                                .checked(x.tangent_propagation)
                                .build(t),
                            );
                            select_row(
                                b,
                                t,
                                "fillet-measurement",
                                &tr("model-measurement"),
                                Role::Measurement,
                                &opts(&FilletMeasurement::ALL, fillet_measurement_text, |_| true),
                                index_of(&FilletMeasurement::ALL, &x.measurement),
                                None,
                            );
                            select_row(
                                b,
                                t,
                                "fillet-control",
                                &tr("model-fillet-control"),
                                Role::Control,
                                &opts(&FilletControl::ALL, fillet_control_text, |_| true),
                                index_of(&FilletControl::ALL, &x.control),
                                None,
                            );
                            number(
                                b,
                                t,
                                "fillet-size",
                                &fillet_measurement_text(x.measurement),
                                Role::Size1,
                                &x.size_expr,
                                None,
                            );
                            match x.control {
                                FilletControl::Conic => number(
                                    b,
                                    t,
                                    "fillet-rho",
                                    &tr("model-fillet-rho"),
                                    Role::Rho,
                                    &plain(x.rho),
                                    None,
                                ),
                                FilletControl::Curvature => number(
                                    b,
                                    t,
                                    "fillet-magnitude",
                                    &tr("model-magnitude"),
                                    Role::Magnitude,
                                    &plain(x.magnitude),
                                    None,
                                ),
                                FilletControl::Distance => {}
                            }
                            crate::draft_ui::fillet_rows(b, t, x, field, &items_of);
                        });
                    }
                    FeatureKind::Chamfer(x) => body_column(b, |b| {
                        list(
                            b,
                            t,
                            "chamfer-entities-field",
                            &tr("model-chamfer-entities"),
                            Role::Entities,
                            items_of(Role::Entities),
                            field == AppliedField::Entities,
                        );
                        select_row(
                            b,
                            t,
                            "chamfer-measurement",
                            &tr("model-measurement"),
                            Role::Measurement,
                            &opts(&ChamferMeasurement::ALL, chamfer_measurement_text, |_| true),
                            index_of(&ChamferMeasurement::ALL, &x.measurement),
                            None,
                        );
                        select_row(
                            b,
                            t,
                            "chamfer-type",
                            &tr("model-chamfer-type"),
                            Role::ChamferKind,
                            &opts(&ChamferType::ALL, chamfer_type_text, |_| true),
                            index_of(&ChamferType::ALL, &x.kind),
                            None,
                        );
                        select_row(
                            b,
                            t,
                            "chamfer-corners",
                            &tr("model-chamfer-corners"),
                            Role::ChamferCorners,
                            &opts(&ChamferCornerStyle::ALL, chamfer_corners_text, |_| true),
                            index_of(&ChamferCornerStyle::ALL, &x.corners),
                            None,
                        );
                        let flip = (x.kind != ChamferType::EqualDistance).then_some(x.flip);
                        let first = if x.kind == ChamferType::TwoDistances {
                            tr("model-distance-1")
                        } else {
                            tr("common-distance")
                        };
                        number(
                            b,
                            t,
                            "chamfer-distance",
                            &first,
                            Role::Size1,
                            &x.distance_expr,
                            flip,
                        );
                        match x.kind {
                            ChamferType::TwoDistances => number(
                                b,
                                t,
                                "chamfer-distance2",
                                &tr("model-distance-2"),
                                Role::Distance2,
                                &x.distance2_expr,
                                None,
                            ),
                            ChamferType::DistanceAngle => number(
                                b,
                                t,
                                "chamfer-angle",
                                &tr("common-angle"),
                                Role::Angle,
                                &x.angle_expr,
                                None,
                            ),
                            ChamferType::EqualDistance => {}
                        }
                        if x.kind != ChamferType::EqualDistance {
                            list(
                                b,
                                t,
                                "chamfer-overrides-field",
                                &tr("model-chamfer-direction-overrides"),
                                Role::Overrides,
                                items_of(Role::Overrides),
                                field == AppliedField::Overrides,
                            );
                        }
                        b.spawn(
                            OptionRow::new(
                                "chamfer-tangent-propagation",
                                tr("model-tangent-propagation"),
                            )
                            .checked(x.tangent_propagation)
                            .build(t),
                        );
                    }),
                    FeatureKind::Shell(x) => body_column(b, |b| {
                        b.spawn(
                            OptionRow::new("shell-hollow", tr("model-shell-hollow"))
                                .checked(x.hollow)
                                .build(t),
                        );
                        let placeholder = if x.hollow {
                            tr("model-shell-parts-to-hollow")
                        } else {
                            tr("model-shell-faces-to-remove")
                        };
                        list(
                            b,
                            t,
                            "shell-faces-field",
                            &placeholder,
                            Role::Faces,
                            items_of(Role::Faces),
                            field == AppliedField::Faces,
                        );
                        number(
                            b,
                            t,
                            "shell-thickness",
                            &tr("model-shell-thickness"),
                            Role::Thickness,
                            &x.thickness_expr,
                            Some(x.outward),
                        );
                        b.spawn(
                            OptionRow::new("shell-rounded", tr("model-shell-rounded"))
                                .checked(x.rounded)
                                .build(t),
                        );
                    }),
                    FeatureKind::Hole(x) => {
                        let s = &x.spec;
                        b.spawn((
                            Role::Standard,
                            TabStrip::new("hole-standard")
                                .compact()
                                .tab(tr("model-hole-inch"))
                                .tab(tr("model-hole-metric"))
                                .selected(index_of(&HoleStandard::ALL, &s.standard))
                                .build(t),
                        ));
                        let mut strip = TabStrip::new("hole-style").compact();
                        for st in HoleStyle::ALL {
                            strip = strip.tab(hole_style_text(st));
                        }
                        b.spawn((
                            Role::Style,
                            strip.selected(index_of(&HoleStyle::ALL, &s.style)).build(t),
                        ));
                        body_column(b, |b| {
                            // P3.8 (PS15.2): the mate connector button beside it takes connectors.
                            b.spawn(Node {
                                align_items: AlignItems::FlexStart,
                                column_gap: Val::Px(2.0),
                                ..default()
                            })
                            .with_children(|r| {
                                r.spawn(Node {
                                    flex_grow: 1.0,
                                    flex_basis: Val::Px(0.0),
                                    min_width: Val::Px(0.0),
                                    flex_direction: FlexDirection::Column,
                                    ..default()
                                })
                                .with_children(|c| {
                                    let active = matches!(
                                        field,
                                        AppliedField::Points | AppliedField::HoleConnectors
                                    );
                                    list(
                                        c,
                                        t,
                                        "hole-points-field",
                                        &tr("model-hole-points"),
                                        Role::Points,
                                        items_of(Role::Points),
                                        active,
                                    );
                                });
                                let mut v = cadrs_ui::button::visuals_for(
                                    t,
                                    cadrs_ui::ButtonVariant::Ghost,
                                );
                                v.foreground =
                                    cadrs_ui::StateColors::all(Color::srgb_u8(0x1e, 0x1e, 0x1e));
                                r.spawn(Node {
                                    margin: UiRect::top(Val::Px(4.0)),
                                    ..default()
                                })
                                .with_children(|c| {
                                    c.spawn((
                                        Role::HoleConnectorButton,
                                        IconButton::new("hole-connector-button", "mate-connector")
                                            .icon_size(15.0)
                                            .selected(field == AppliedField::HoleConnectors)
                                            .tooltip(tr("model-select-mate-connectors"))
                                            .build(t),
                                    ))
                                    .insert(v)
                                    .entry::<Node>()
                                    .and_modify(|mut n| {
                                        n.width = Val::Px(22.0);
                                        n.height = Val::Px(22.0);
                                    });
                                });
                            });
                            list(
                                b,
                                t,
                                "hole-merge-scope-field",
                                &tr("common-merge-scope"),
                                Role::MergeScope,
                                items_of(Role::MergeScope),
                                field == AppliedField::MergeScope,
                            );
                            select_row(
                                b,
                                t,
                                "hole-standard-select",
                                &tr("model-standard"),
                                Role::StandardSelect,
                                &[("ANSI".to_string(), true), ("ISO".to_string(), true)],
                                index_of(&HoleStandard::ALL, &s.standard),
                                None,
                            );
                            select_row(
                                b,
                                t,
                                "hole-type",
                                &tr("model-hole-type"),
                                Role::HoleType,
                                &opts(&HoleType::ALL, hole_type_text, |h| h.available(s.standard)),
                                index_of(&HoleType::ALL, &s.hole_type),
                                None,
                            );
                            if s.hole_type == HoleType::Tapped {
                                select_row(
                                    b,
                                    t,
                                    "hole-tap-type",
                                    &tr("model-hole-tap-type"),
                                    Role::TapType,
                                    &opts(&TapType::ALL, tap_type_text, |m| m == TapType::Straight),
                                    index_of(&TapType::ALL, &s.tap_type),
                                    None,
                                );
                            }
                            if s.hole_type == HoleType::Pem {
                                select_row(
                                    b,
                                    t,
                                    "hole-pem-type",
                                    &tr("model-hole-fastener"),
                                    Role::PemKind,
                                    &opts(&PemType::ALL, pem_type_text, |_| true),
                                    index_of(&PemType::ALL, &s.pem),
                                    None,
                                );
                            }
                            let sizes: Vec<(String, bool)> =
                                HoleSpec::sizes(s.standard, s.hole_type)
                                    .into_iter()
                                    .map(|x| (x, true))
                                    .collect();
                            let si = sizes.iter().position(|(n, _)| *n == s.size).unwrap_or(0);
                            select_row(
                                b,
                                t,
                                "hole-size",
                                &tr("common-size"),
                                Role::Size,
                                &sizes,
                                si,
                                None,
                            );
                            match s.hole_type {
                                HoleType::Clearance => select_row(
                                    b,
                                    t,
                                    "hole-fit",
                                    &tr("model-hole-fastener-fit"),
                                    Role::Fit,
                                    &opts(&Fit::ALL, fit_text, |_| true),
                                    index_of(&Fit::ALL, &s.fit),
                                    None,
                                ),
                                HoleType::Tapped => {
                                    // "1.50 mm (Coarse)" (PS27.8), and Fastener fit None (a
                                    // tapped hole takes no clearance fit).
                                    let pitches: Vec<(String, bool)> =
                                        HoleSpec::pitches(s.standard, &s.size)
                                            .into_iter()
                                            .map(|x| (HoleSpec::pitch_label(s.standard, &x), true))
                                            .collect();
                                    let pi = HoleSpec::pitches(s.standard, &s.size)
                                        .iter()
                                        .position(|n| *n == s.pitch)
                                        .unwrap_or(0);
                                    select_row(
                                        b,
                                        t,
                                        "hole-pitch",
                                        &tr("model-pitch"),
                                        Role::Pitch,
                                        &pitches,
                                        pi,
                                        None,
                                    );
                                    let none: Vec<(String, bool)> =
                                        std::iter::once((tr("common-none"), true))
                                            .chain(Fit::ALL.iter().map(|f| (fit_text(*f), false)))
                                            .collect();
                                    select_row(
                                        b,
                                        t,
                                        "hole-fit",
                                        &tr("model-hole-fastener-fit"),
                                        Role::Fit,
                                        &none,
                                        0,
                                        None,
                                    );
                                }
                                HoleType::Drilled | HoleType::Pem => {}
                            }
                            if s.hole_type == HoleType::Tapped {
                                crate::draft_ui::thread_class_row(b, t, s);
                            }
                            let dia = if s.hole_type == HoleType::Tapped {
                                tr("model-hole-tap-drill-diameter")
                            } else {
                                tr("model-hole-diameter")
                            };
                            number(
                                b,
                                t,
                                "hole-diameter",
                                &dia,
                                Role::Diameter,
                                &s.diameter.expr,
                                None,
                            );
                            crate::draft_ui::tolerance_rows(
                                b,
                                t,
                                "hole-diameter-tolerance",
                                &tr("model-hole-diameter-tolerance"),
                                &s.diameter_tol,
                                s.standard.unit_name(),
                                [
                                    Role::DiameterTolType,
                                    Role::DiameterTolUpper,
                                    Role::DiameterTolLower,
                                    Role::DiameterTolPrecision,
                                ],
                            );
                            select_row(
                                b,
                                t,
                                "hole-start",
                                &tr("model-hole-start"),
                                Role::Start,
                                &opts(&HoleStart::ALL, hole_start_text, |_| true),
                                index_of(&HoleStart::ALL, &s.start),
                                None,
                            );
                            if s.start == HoleStart::SelectedPlane {
                                list(
                                    b,
                                    t,
                                    "hole-start-plane-field",
                                    &tr("model-hole-start-plane"),
                                    Role::HoleStartPlane,
                                    items_of(Role::HoleStartPlane),
                                    field == AppliedField::HoleStartPlane,
                                );
                            }
                            select_row(
                                b,
                                t,
                                "hole-termination",
                                &tr("model-hole-termination"),
                                Role::End,
                                &opts(&HoleEnd::ALL, hole_end_text, |_| true),
                                index_of(&HoleEnd::ALL, &s.end),
                                Some(x.flip),
                            );
                            if s.end == HoleEnd::UpToEntity {
                                list(
                                    b,
                                    t,
                                    "hole-up-to-field",
                                    &tr("model-up-to-entity"),
                                    Role::HoleUpTo,
                                    items_of(Role::HoleUpTo),
                                    field == AppliedField::HoleUpTo,
                                );
                            }
                            if matches!(s.end, HoleEnd::UpToNext | HoleEnd::UpToEntity) {
                                crate::draft_ui::hole_offset_row(b, t, s);
                            }
                            if s.end == HoleEnd::Blind {
                                number(
                                    b,
                                    t,
                                    "hole-depth",
                                    &tr("model-hole-depth"),
                                    Role::Depth,
                                    &s.depth.expr,
                                    None,
                                );
                                crate::draft_ui::tolerance_rows(
                                    b,
                                    t,
                                    "hole-depth-tolerance",
                                    &tr("model-hole-depth-tolerance"),
                                    &s.depth_tol,
                                    s.standard.unit_name(),
                                    [
                                        Role::DepthTolType,
                                        Role::DepthTolUpper,
                                        Role::DepthTolLower,
                                        Role::DepthTolPrecision,
                                    ],
                                );
                            }
                            if s.end != HoleEnd::ThroughAll {
                                let (angles, i) = crate::draft_ui::tip_angles(s);
                                select_row(
                                    b,
                                    t,
                                    "hole-tip-angle",
                                    &tr("model-hole-tip-angle"),
                                    Role::TipAngle,
                                    &angles,
                                    i,
                                    None,
                                );
                            }
                            match s.style {
                                // P3.11 (PS15.8): each size with its tolerance section.
                                HoleStyle::Counterbore => {
                                    number(
                                        b,
                                        t,
                                        "hole-cbore-diameter",
                                        &tr("model-hole-counterbore-diameter"),
                                        Role::CboreDiameter,
                                        &s.cbore_diameter.expr,
                                        None,
                                    );
                                    crate::draft_ui::style_tolerance_rows(
                                        b,
                                        t,
                                        s,
                                        cadrs_core::hole::StyleTolerance::CboreDiameter,
                                    );
                                    number(
                                        b,
                                        t,
                                        "hole-cbore-depth",
                                        &tr("model-hole-counterbore-depth"),
                                        Role::CboreDepth,
                                        &s.cbore_depth.expr,
                                        None,
                                    );
                                    crate::draft_ui::style_tolerance_rows(
                                        b,
                                        t,
                                        s,
                                        cadrs_core::hole::StyleTolerance::CboreDepth,
                                    );
                                }
                                HoleStyle::Countersink => {
                                    number(
                                        b,
                                        t,
                                        "hole-csink-diameter",
                                        &tr("model-hole-countersink-diameter"),
                                        Role::CsinkDiameter,
                                        &s.csink_diameter.expr,
                                        None,
                                    );
                                    crate::draft_ui::style_tolerance_rows(
                                        b,
                                        t,
                                        s,
                                        cadrs_core::hole::StyleTolerance::CsinkDiameter,
                                    );
                                    number(
                                        b,
                                        t,
                                        "hole-csink-angle",
                                        &tr("model-hole-countersink-angle"),
                                        Role::CsinkAngle,
                                        &s.csink_angle.expr,
                                        None,
                                    );
                                    crate::draft_ui::style_tolerance_rows(
                                        b,
                                        t,
                                        s,
                                        cadrs_core::hole::StyleTolerance::CsinkAngle,
                                    );
                                }
                                HoleStyle::Simple => {}
                            }
                            if s.hole_type == HoleType::Tapped && s.end != HoleEnd::ThroughAll {
                                number(
                                    b,
                                    t,
                                    "hole-tapped-depth",
                                    &tr("model-hole-tapped-depth"),
                                    Role::TappedDepth,
                                    &s.tapped_depth.expr,
                                    None,
                                );
                                // PS27.8's last row: the tap clearance in threads.
                                if s.end == HoleEnd::Blind {
                                    number(
                                        b,
                                        t,
                                        "hole-tap-clearance",
                                        &tr("model-hole-tap-clearance"),
                                        Role::TapClearance,
                                        &crate::draft_ui::clearance_text(s),
                                        None,
                                    );
                                }
                            }
                        });
                    }
                    FeatureKind::SheetMetalModel(x) => {
                        crate::sheetmetal_ui::body(b, t, x, field, &items_of, sections)
                    }
                    k @ (FeatureKind::SheetMetalLoft(_)
                    | FeatureKind::Form(_)
                    | FeatureKind::TagForm(_)) => crate::sheetmetal_p3i9_ui::body(
                        b,
                        t,
                        k,
                        field,
                        &sm9_items,
                        [sections[1], sections[2], sections[3]],
                    ),
                    k @ FeatureKind::SheetMetal(_) => {
                        crate::sheetmetal_features_ui::body(b, t, k, field, &items_of)
                    }
                    FeatureKind::SheetMetalTool(x) => {
                        crate::sheetmetal_tools_ui::body(b, t, x, field, &sm_items)
                    }
                    k => crate::advanced_dialog::body(b, t, k, field, &items_of),
                }
                b.spawn((
                    Name::new(format!("{name}-error")),
                    ErrorLine,
                    t.text(
                        "",
                        t.font_sm,
                        bevy::text::FontWeight::MEDIUM,
                        t.feature_error,
                    ),
                    Node {
                        display: Display::None,
                        max_width: Val::Px(186.0),
                        margin: UiRect::new(Val::Px(6.0), Val::Px(6.0), Val::Px(4.0), Val::Px(2.0)),
                        ..default()
                    },
                ))
                .insert(TextLayout::new(
                    bevy::text::Justify::Left,
                    bevy::text::LineBreak::WordBoundary,
                ));
            })
            .footer(move |f| footer(f, &tf, name, show_final)),
    )
}

// ---------------------------------------------------------------------------------------------
// Keeping it in step

/// Spawns, updates and removes the dialog.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn sync_applied_dialog(
    doc: Option<Res<ActiveDocument>>,
    session: Option<Res<AppliedSession>>,
    arrow: Res<crate::applied::RadiusArrow>,
    xyz: Res<crate::transform_ui::XyzArrows>,
    cache: Res<PartCache>,
    theme: Res<Theme>,
    focus: Res<InputFocus>,
    q_area: Query<Entity, With<ViewportArea>>,
    mut q_dialog: Query<(Entity, &Layout, &mut FeatureDialogState), With<AppliedDialog>>,
    mut q_lists: Query<(&Role, &mut SelectionListState), Without<StaticCopy>>,
    mut q_numbers: Query<(Entity, &Role, &mut NumberFieldState), Without<StaticCopy>>,
    mut q_selects: Query<(&Role, &mut SelectState), Without<StaticCopy>>,
    q_edit: Query<&cadrs_ui::NumberFieldEdit>,
    mut q_error: Query<(&mut Text, &mut Node), (With<ErrorLine>, Without<StaticCopy>)>,
    q_final: Query<(Entity, &Role, Has<cadrs_ui::style::Selected>), Without<StaticCopy>>,
    mut commands: Commands,
) {
    let found = session.as_ref().zip(doc.as_ref()).and_then(|(s, d)| {
        let el = d.doc.element(s.element)?;
        Some((el, el.feature(s.feature)?))
    });
    let (Some(s), Some((el, feature))) = (session.as_ref(), found) else {
        for (e, ..) in &q_dialog {
            commands.entity(e).try_despawn();
        }
        return;
    };
    let failed = cache.errors.contains_key(&s.feature);
    // A feature whose rebuild fails can still be accepted (it stays in the list, red, as the
    // funnel's Shell in `ex4-step10.png`: red title, ✓ enabled); incomplete parameters can't.
    let valid = feature.is_valid() && !cache.rebuilding;
    let mut kind = feature.kind.clone();
    if let Some(d) = arrow.drag.as_ref() {
        kind = d.kind.clone();
    }
    if let Some(d) = xyz.drag.as_ref() {
        kind = d.kind.clone();
    }
    let layout = dialog_layout(&kind, &cache, s.feature);
    match q_dialog.iter().next().map(|(e, l, _)| (e, l.clone())) {
        Some((_, ref l)) if *l == layout => {}
        other => {
            if let Some((e, _)) = other {
                commands.entity(e).try_despawn();
            }
            let Some(area) = q_area.iter().next() else {
                return;
            };
            if let Some(bundle) = dialog(
                &theme,
                feature,
                valid,
                s.field,
                s.show_final,
                s.sections,
                el.features(),
                &cache,
            ) {
                let d = commands.spawn(bundle).id();
                commands.entity(area).add_child(d);
            }
            return;
        }
    }
    for (e, role, on) in &q_final {
        if *role == Role::Final && on != s.show_final {
            if s.show_final {
                commands.entity(e).insert(cadrs_ui::style::Selected);
            } else {
                commands.entity(e).remove::<cadrs_ui::style::Selected>();
            }
        }
    }
    for (_, _, mut st) in &mut q_dialog {
        // P3I.4: a Flange, Hem or Make joint with nothing picked yet isn't shown as failed.
        let empty_sm = matches!(&kind, FeatureKind::SheetMetal(x) if x.entities().is_empty());
        let want = FeatureDialogState {
            title: feature.name.clone(),
            valid,
            error: failed && !empty_sm,
        };
        if *st != want {
            *st = want;
        }
    }
    // P3I.2: a new sheet metal model with nothing picked yet shows that in its red Selections,
    // as Onshape does, not as an error line.
    let incomplete = matches!(&kind, FeatureKind::SheetMetalModel(x) if x.is_empty())
        || crate::sheetmetal_p3i9_ui::incomplete(&kind);
    // P3I.4: likewise a Flange, Hem or Make joint with no edges picked yet.
    let incomplete = incomplete || matches!(&kind, FeatureKind::SheetMetal(x) if x.entities().is_empty())
        // P3I.5: so does a sheet metal feature still waiting for its picks (the active field).
        || matches!(&kind, FeatureKind::SheetMetalTool(x) if x.problem().is_some_and(|p| p.starts_with("Select")));
    let why = if incomplete {
        String::new()
    } else {
        cache.errors.get(&s.feature).cloned().unwrap_or_default()
    };
    for (mut text, mut node) in &mut q_error {
        if text.0 != why {
            text.0 = why.clone();
        }
        let d = if why.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != d {
            node.display = d;
        }
    }
    for (role, mut l) in &mut q_lists {
        let active = match role {
            Role::Entities => s.field == AppliedField::Entities,
            Role::Overrides => s.field == AppliedField::Overrides,
            Role::Faces => s.field == AppliedField::Faces,
            Role::Points => matches!(s.field, AppliedField::Points | AppliedField::HoleConnectors),
            Role::MergeScope => s.field == AppliedField::MergeScope,
            Role::Side1 => s.field == AppliedField::Side1,
            Role::Center => s.field == AppliedField::Center,
            Role::Side2 => s.field == AppliedField::Side2,
            Role::HoleStartPlane => s.field == AppliedField::HoleStartPlane,
            Role::HoleUpTo => s.field == AppliedField::HoleUpTo,
            Role::FilletVertices => s.field == AppliedField::FilletVertices,
            Role::FilletEdgePoints => s.field == AppliedField::FilletEdgePoints,
            r if crate::sheetmetal_ui::list_field(*r).is_some() => {
                crate::sheetmetal_ui::list_field(*r) == Some(s.field)
            }
            r if crate::sheetmetal_features_ui::list_field(*r).is_some() => {
                crate::sheetmetal_features_ui::list_field(*r) == Some(s.field)
            }
            r => match crate::advanced_dialog::list_field(*r) {
                Some(f) => s.field == f,
                None => continue,
            },
        };
        // PS20.5: a loft profile of more than one contour is red.
        let red = match (&kind, role) {
            (FeatureKind::Loft(x), Role::LoftProfiles) => x
                .profiles
                .iter()
                .map(|p| !cadrs_core::rebuild::loft_profile_is_one_contour(el.features(), p))
                .collect(),
            _ => Vec::new(),
        };
        let mut items = items(el.features(), &cache, &kind, *role);
        // P3D.1 (IR5.2): a fillet's or chamfer's lost edge stays in the field as "Missing Edge
        // of Extrude 5", red.
        let red = match (&kind, role) {
            (FeatureKind::Fillet(_) | FeatureKind::Chamfer(_), Role::Entities) => {
                crate::extrude_dialog::missing_marks(&cache, s.feature, &mut items)
            }
            _ => red,
        };
        let error = matches!(
            (&kind, role),
            (
                FeatureKind::Fillet(_) | FeatureKind::Chamfer(_),
                Role::Entities
            )
        ) && !red.is_empty();
        let want = SelectionListState {
            items,
            active,
            error,
            red_items: false,
            red,
        };
        if *l != want {
            *l = want;
        }
    }
    let editing = focus.get().and_then(|f| q_edit.get(f).ok()).map(|e| e.0);
    for (entity, role, mut n) in &mut q_numbers {
        let Some(text) = number_text(&kind, *role) else {
            continue;
        };
        if editing == Some(entity) || n.error {
            continue;
        }
        let want = NumberFieldState { text, error: false };
        if *n != want {
            *n = want;
        }
    }
    for (role, mut sel) in &mut q_selects {
        let i = match (&kind, role) {
            (FeatureKind::Fillet(x), Role::Measurement) => {
                index_of(&FilletMeasurement::ALL, &x.measurement)
            }
            (FeatureKind::Fillet(x), Role::Control) => index_of(&FilletControl::ALL, &x.control),
            (FeatureKind::Fillet(x), Role::PartialBound) => {
                index_of(&cadrs_core::applied::PartialBound::ALL, &x.partial_bound)
            }
            (FeatureKind::Chamfer(x), Role::Measurement) => {
                index_of(&ChamferMeasurement::ALL, &x.measurement)
            }
            (FeatureKind::Chamfer(x), Role::ChamferKind) => index_of(&ChamferType::ALL, &x.kind),
            (FeatureKind::Chamfer(x), Role::ChamferCorners) => {
                index_of(&ChamferCornerStyle::ALL, &x.corners)
            }
            (FeatureKind::Hole(x), Role::HoleType) => index_of(&HoleType::ALL, &x.spec.hole_type),
            (FeatureKind::Hole(x), Role::Size) => {
                let sizes = HoleSpec::sizes(x.spec.standard, x.spec.hole_type);
                let want: Vec<(String, bool)> = sizes.iter().map(|n| (n.clone(), true)).collect();
                if sel.options != want {
                    sel.options = want;
                }
                sizes.iter().position(|n| *n == x.spec.size).unwrap_or(0)
            }
            (FeatureKind::Hole(x), Role::Fit) if x.spec.hole_type == HoleType::Tapped => 0,
            (FeatureKind::Hole(x), Role::Fit) => index_of(&Fit::ALL, &x.spec.fit),
            (FeatureKind::Hole(x), Role::Pitch) => {
                let pitches = HoleSpec::pitches(x.spec.standard, &x.spec.size);
                let want: Vec<(String, bool)> = pitches
                    .iter()
                    .map(|n| (HoleSpec::pitch_label(x.spec.standard, n), true))
                    .collect();
                if sel.options != want {
                    sel.options = want;
                }
                pitches.iter().position(|n| *n == x.spec.pitch).unwrap_or(0)
            }
            (FeatureKind::Hole(x), Role::StandardSelect) => {
                index_of(&HoleStandard::ALL, &x.spec.standard)
            }
            (FeatureKind::Hole(x), Role::Start) => index_of(&HoleStart::ALL, &x.spec.start),
            (FeatureKind::Hole(x), Role::TipAngle) => crate::draft_ui::tip_angles(&x.spec).1,
            (FeatureKind::Hole(x), Role::End) => index_of(&HoleEnd::ALL, &x.spec.end),
            (FeatureKind::SheetMetalModel(x), r) if crate::sheetmetal_ui::owns_select(*r) => {
                crate::sheetmetal_ui::select_index(x, *r).unwrap_or(0)
            }
            (k @ FeatureKind::SheetMetal(_), r) if crate::sheetmetal_features_ui::owns(*r) => {
                match crate::sheetmetal_features_ui::select_index(k, *r) {
                    Some(i) => i,
                    None => continue,
                }
            }
            (k, r) => match crate::advanced_dialog::select_index(k, *r) {
                Some(i) => i,
                None => continue,
            },
        };
        if sel.selected != i {
            sel.selected = i;
        }
    }
}

fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    if let Some(t) = crate::publish_ui::number_text(kind, role) {
        return Some(t);
    }
    Some(match (kind, role) {
        (FeatureKind::Fillet(x), Role::Size1) => x.size_expr.clone(),
        (FeatureKind::Fillet(x), Role::Rho) => plain(x.rho),
        (FeatureKind::Fillet(x), Role::Magnitude) => plain(x.magnitude),
        (FeatureKind::Chamfer(x), Role::Size1) => x.distance_expr.clone(),
        (FeatureKind::Chamfer(x), Role::Distance2) => x.distance2_expr.clone(),
        (FeatureKind::Chamfer(x), Role::Angle) => x.angle_expr.clone(),
        (FeatureKind::Shell(x), Role::Thickness) => x.thickness_expr.clone(),
        (FeatureKind::Hole(x), r) => {
            let s = &x.spec;
            match r {
                Role::Diameter => s.diameter.expr.clone(),
                Role::Depth => s.depth.expr.clone(),
                Role::TipAngle => s.tip_angle.expr.clone(),
                Role::CboreDiameter => s.cbore_diameter.expr.clone(),
                Role::CboreDepth => s.cbore_depth.expr.clone(),
                Role::CsinkDiameter => s.csink_diameter.expr.clone(),
                Role::CsinkAngle => s.csink_angle.expr.clone(),
                Role::TappedDepth => s.tapped_depth.expr.clone(),
                r => return crate::draft_ui::number_text(kind, r),
            }
        }
        (FeatureKind::Fillet(_), r) if crate::draft_ui::owns_number(r) => {
            return crate::draft_ui::number_text(kind, r);
        }
        // P3I.2: kept in step by `sheetmetal_ui::sync_numbers` (with their range tooltips).
        (FeatureKind::SheetMetalModel(_), _) => return None,
        (k @ FeatureKind::SheetMetal(_), r) => {
            return crate::sheetmetal_features_ui::number_text(k, r);
        }
        (k, r) => return crate::advanced_dialog::number_text(k, r),
    })
}

// ---------------------------------------------------------------------------------------------
// Input

fn on_accept(
    ev: On<FeatureDialogAccept>,
    q: Query<(), With<AppliedDialog>>,
    mut commands: Commands,
) {
    if q.contains(ev.entity) {
        commands.queue(crate::applied::accept);
    }
}

fn on_cancel(
    ev: On<FeatureDialogCancel>,
    q: Query<(), With<AppliedDialog>>,
    mut commands: Commands,
) {
    if q.contains(ev.entity) {
        commands.queue(crate::applied::cancel);
    }
}

/// Changes the feature's parameters with `f` (one command, if anything changed).
fn change(
    commands: &mut Commands,
    label: &'static str,
    f: impl FnOnce(&mut FeatureKind) + Send + 'static,
) {
    commands.queue(move |world: &mut World| {
        let Some(feature) = current(world) else {
            return;
        };
        let mut k = feature.kind.clone();
        f(&mut k);
        if k != feature.kind {
            set(world, k, label);
        }
    });
}

fn hole(k: &mut FeatureKind) -> Option<&mut HoleSpec> {
    match k {
        FeatureKind::Hole(h) => Some(&mut h.spec),
        _ => None,
    }
}

fn on_tab(ev: On<TabStripSelect>, q: Query<&Role>, mut commands: Commands) {
    let i = ev.index;
    match q.get(ev.entity) {
        Ok(Role::FilletTab) => {
            let kind = FilletType::ALL[i.min(1)];
            change(&mut commands, "Fillet type", move |k| {
                if let FeatureKind::Fillet(x) = k {
                    x.kind = kind;
                }
            });
            let field = if kind == FilletType::FullRound {
                AppliedField::Side1
            } else {
                AppliedField::Entities
            };
            commands.queue(move |world: &mut World| {
                if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                    s.field = field;
                }
            });
        }
        Ok(Role::Standard) => change(&mut commands, "Hole standard", move |k| {
            if let Some(s) = hole(k) {
                s.standard = HoleStandard::ALL[i.min(1)];
                s.apply_table();
            }
        }),
        Ok(Role::Style) => change(&mut commands, "Hole style", move |k| {
            if let Some(s) = hole(k) {
                s.style = HoleStyle::ALL[i.min(2)];
            }
        }),
        Ok(Role::SmOpTab) => {
            let op = cadrs_core::sheetmetal::SheetMetalOp::ALL[i.min(2)];
            change(&mut commands, "Operation", move |k| {
                if let FeatureKind::SheetMetalModel(x) = k {
                    // Convert's thickness goes inward by default, the others' outward: a flip
                    // made on one tab stays a flip on the next.
                    let convert = cadrs_core::sheetmetal::SheetMetalOp::Convert;
                    if (x.operation == convert) != (op == convert) {
                        x.flip_thickness = !x.flip_thickness;
                    }
                    x.operation = op;
                }
            });
            commands.queue(move |world: &mut World| {
                if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                    s.field = crate::sheetmetal_ui::first_field(op);
                }
            });
        }
        Ok(Role::SplitTypeTab) => change(&mut commands, "Split type", move |k| {
            if let FeatureKind::Split(x) = k {
                x.split_type = cadrs_core::advanced::SplitType::ALL[i.min(1)];
            }
        }),
        Ok(Role::DraftTypeTab) => change(&mut commands, "Draft type", move |k| {
            if let FeatureKind::Draft(x) = k {
                x.draft_type = cadrs_core::draft::DraftType::ALL[i.min(1)];
            }
        }),
        Ok(r @ (Role::BodyTab | Role::OpTab)) => {
            let r = *r;
            change(
                &mut commands,
                if r == Role::BodyTab {
                    "Body type"
                } else {
                    "Operation"
                },
                move |k| crate::advanced_dialog::tab(k, r, i),
            );
        }
        _ => {}
    }
}

fn on_select(ev: On<SelectChange>, q: Query<&Role>, mut commands: Commands) {
    let i = ev.index;
    let Ok(role) = q.get(ev.entity).copied() else {
        return;
    };
    // P3I.4: Flange, Hem and Make joint.
    if crate::sheetmetal_features_ui::owns(role) {
        commands.queue(move |world: &mut World| {
            let Some(f) = current(world) else { return };
            let mut k = f.kind.clone();
            let (label, field) = crate::sheetmetal_features_ui::set_select(&mut k, role, i);
            if k != f.kind {
                set(world, k, label);
            }
            if let (Some(field), Some(mut s)) = (field, world.get_resource_mut::<AppliedSession>())
            {
                s.field = field;
            }
        });
        return;
    }
    // P3I.2: the Sheet metal model's selects.
    if crate::sheetmetal_ui::owns_select(role) {
        commands.queue(move |world: &mut World| {
            let Some(f) = current(world) else { return };
            let FeatureKind::SheetMetalModel(mut x) = f.kind.clone() else {
                return;
            };
            let (label, field) = crate::sheetmetal_ui::set_select(&mut x, role, i);
            let k = FeatureKind::SheetMetalModel(x);
            if k != f.kind {
                set(world, k, label);
            }
            if let (Some(field), Some(mut s)) = (field, world.get_resource_mut::<AppliedSession>())
            {
                s.field = field;
            }
        });
        return;
    }
    // P3.11: a partial fillet's Boundary type keeps the bounds where they are on the edge.
    if role == Role::PartialBound {
        commands.queue(move |world: &mut World| {
            let length = crate::draft_ui::partial_edge_length(world);
            crate::applied::change_kind(world, "Boundary type", |k| {
                if let FeatureKind::Fillet(x) = k {
                    x.set_partial_bound(cadrs_core::applied::PartialBound::ALL[i.min(1)], length);
                }
            });
        });
        return;
    }
    let label: &'static str = match role {
        Role::Measurement => "Measurement",
        Role::Control => "Control",
        Role::ChamferKind => "Chamfer type",
        Role::ChamferCorners => "Corner style",
        Role::HoleType => "Hole type",
        Role::Size => "Size",
        Role::Fit => "Fastener fit",
        Role::Pitch => "Pitch",
        Role::Start => "Start plane",
        Role::StandardSelect => "Hole standard",
        Role::End => "Termination",
        Role::PlaneType => "Plane type",
        Role::ProfileControl => "Profile control",
        Role::StartCondition => "Start profile condition",
        Role::EndCondition => "End profile condition",
        Role::PatternType => "Pattern type",
        Role::ConnectorOriginType => {
            // Between entities: its field takes the next picks.
            let field = if i == 1 {
                AppliedField::ConnectorBetween
            } else {
                AppliedField::ConnectorOrigin
            };
            commands.queue(move |world: &mut World| {
                if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                    s.field = field;
                }
            });
            "Origin type"
        }
        Role::TapType => "Tap type",
        Role::ThreadClass => "Thread class",
        Role::PemKind => "Fastener",
        Role::DiameterTolType | Role::DepthTolType | Role::StyleTol(_, 0) => "Tolerance type",
        Role::DiameterTolPrecision | Role::DepthTolPrecision | Role::StyleTol(_, 3) => "Precision",
        Role::TipAngle => "Tip angle",
        Role::TransformType => "Transform type",
        Role::HelixType => "Helix type",
        Role::HelixPathType => "Input type",
        Role::HelixHandedness => "Direction",
        Role::FillContinuity => "Continuity",
        Role::ThreadStandard => "Standard",
        Role::ThreadSize => "Size",
        Role::ThreadPitch => "Pitch",
        Role::ThreadEnd => "End type",
        Role::ThreadHand => "Direction",
        Role::RibDirection => "Direction",
        Role::FrameFamily => "Profile",
        Role::FrameSize => "Size",
        Role::FrameAnchor => "Alignment",
        Role::FrameCorner => "Corners",
        Role::FrameOverride(_) => "Corner override",
        Role::FrameGussetPosition => "Gusset position",
        Role::GearType => "Gear type",
        Role::GearStyle => "Tooth line",
        Role::GearHand => "Direction",
        Role::GearAxis => "Axis",
        Role::GearSpiral => "Spiral",
        Role::GearMember => "Cut as",
        _ => return,
    };
    change(&mut commands, label, move |k| match (k, role) {
        (FeatureKind::Hole(x), Role::TipAngle) => {
            if let Some(a) = crate::draft_ui::TIP_ANGLES.get(i) {
                x.spec.tip_angle = cadrs_core::hole::Length::deg(*a);
            }
        }
        (FeatureKind::Fillet(x), Role::Measurement) => {
            x.measurement = FilletMeasurement::ALL[i.min(1)];
        }
        (FeatureKind::Fillet(x), Role::Control) => x.control = FilletControl::ALL[i.min(2)],
        (FeatureKind::Chamfer(x), Role::Measurement) => {
            x.measurement = ChamferMeasurement::ALL[i.min(1)]
        }
        (FeatureKind::Chamfer(x), Role::ChamferKind) => x.kind = ChamferType::ALL[i.min(2)],
        (FeatureKind::Chamfer(x), Role::ChamferCorners) => {
            x.corners = ChamferCornerStyle::ALL[i.min(1)]
        }
        (FeatureKind::Hole(h), r) => {
            let s = &mut h.spec;
            match r {
                Role::HoleType => {
                    s.hole_type = HoleType::ALL[i.min(3)];
                    s.apply_table();
                }
                Role::Size => {
                    if let Some(n) = HoleSpec::sizes(s.standard, s.hole_type).get(i) {
                        s.size = n.clone();
                        s.apply_table();
                    }
                }
                // A tapped hole's fit is None.
                Role::Fit if s.hole_type == HoleType::Tapped => {}
                Role::Fit => {
                    s.fit = Fit::ALL[i.min(2)];
                    s.apply_table();
                }
                Role::Pitch => {
                    if let Some(n) = HoleSpec::pitches(s.standard, &s.size).get(i) {
                        s.pitch = n.clone();
                        s.apply_table();
                    }
                }
                Role::StandardSelect => {
                    s.standard = HoleStandard::ALL[i.min(1)];
                    s.apply_table();
                }
                Role::Start => s.start = HoleStart::ALL[i.min(2)],
                Role::End => {
                    s.end = HoleEnd::ALL[i.min(3)];
                    if !matches!(s.end, HoleEnd::UpToNext | HoleEnd::UpToEntity) {
                        s.end_offset = None;
                    }
                }
                r => crate::draft_ui::hole_select(s, r, i),
            }
        }
        (k, r) => crate::advanced_dialog::select(k, r, i),
    });
    // P3.10: the start plane's and Up to entity's fields take the picks as they appear.
    let next = match role {
        Role::Start if HoleStart::ALL.get(i) == Some(&HoleStart::SelectedPlane) => {
            Some(AppliedField::HoleStartPlane)
        }
        Role::End if HoleEnd::ALL.get(i) == Some(&HoleEnd::UpToEntity) => {
            Some(AppliedField::HoleUpTo)
        }
        // A Frame's Custom profile: its sketch's field takes the picks.
        r @ Role::FrameFamily => crate::frame_ui::field_after_select(r, i),
        // The Transform's type: its first reference field takes the picks.
        Role::TransformType => cadrs_core::transform::TransformType::ALL
            .get(i)
            .map(|t| crate::transform_ui::first_field(*t)),
        _ => None,
    };
    if let Some(f) = next {
        commands.queue(move |world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.field = f;
            }
        });
    }
}

fn on_checkbox(ev: On<CheckboxChange>, q: Query<&Name>, mut commands: Commands) {
    let Ok(name) = q.get(ev.entity) else { return };
    let on = ev.checked;
    // P3I.4: Flange, Hem and Make joint.
    if crate::sheetmetal_features_ui::is_checkbox(name.as_str()) {
        let n = name.to_string();
        commands.queue(move |world: &mut World| {
            let Some(f) = current(world) else { return };
            let mut k = f.kind.clone();
            let Some((label, field)) = crate::sheetmetal_features_ui::checkbox(&mut k, &n, on)
            else {
                return;
            };
            if k != f.kind {
                set(world, k, label);
            }
            if let (Some(field), Some(mut s)) = (field, world.get_resource_mut::<AppliedSession>())
            {
                s.field = field;
            }
        });
        return;
    }
    // P3I.2: the Sheet metal model's.
    if crate::sheetmetal_ui::is_checkbox(name.as_str()) {
        let n = name.to_string();
        commands.queue(move |world: &mut World| {
            let Some(f) = current(world) else { return };
            let FeatureKind::SheetMetalModel(mut x) = f.kind.clone() else {
                return;
            };
            let Some((label, field)) = crate::sheetmetal_ui::checkbox(&mut x, &n, on) else {
                return;
            };
            let k = FeatureKind::SheetMetalModel(x);
            if k != f.kind {
                set(world, k, label);
            }
            if let (Some(field), Some(mut s)) = (field, world.get_resource_mut::<AppliedSession>())
            {
                s.field = field;
            }
        });
        return;
    }
    // P3.10: the Draft's, the fillet's new options and the hole's.
    if crate::draft_ui::is_checkbox(name.as_str()) {
        let n = name.to_string();
        commands.queue(move |world: &mut World| {
            let Some(feature) = current(world) else {
                return;
            };
            let mut k = feature.kind.clone();
            if let Some((label, field)) = crate::draft_ui::checkbox(&mut k, &n, on)
                && k != feature.kind
            {
                set(world, k, label);
                if let (Some(f), Some(mut s)) = (field, world.get_resource_mut::<AppliedSession>())
                {
                    s.field = f;
                }
            }
        });
        return;
    }
    match name.as_str() {
        "fillet-tangent-propagation-checkbox" => {
            change(&mut commands, "Tangent propagation", move |k| {
                if let FeatureKind::Fillet(x) = k {
                    x.tangent_propagation = on;
                }
            })
        }
        "fillet-overflow-checkbox" => change(&mut commands, "Allow edge overflow", move |k| {
            if let FeatureKind::Fillet(x) = k {
                x.allow_overflow = on;
            }
        }),
        "chamfer-tangent-propagation-checkbox" => {
            change(&mut commands, "Tangent propagation", move |k| {
                if let FeatureKind::Chamfer(x) = k {
                    x.tangent_propagation = on;
                }
            })
        }
        "shell-hollow-checkbox" => change(&mut commands, "Hollow", move |k| {
            if let FeatureKind::Shell(x) = k {
                x.hollow = on;
            }
        }),
        "shell-rounded-checkbox" => change(&mut commands, "Rounded", move |k| {
            if let FeatureKind::Shell(x) = k {
                x.rounded = on;
            }
        }),
        "gear-hold-checkbox" => commands.queue(move |world: &mut World| {
            crate::gear_ui::toggle_hold(world, on);
        }),
        n if crate::advanced_dialog::is_checkbox(n) => {
            let n = n.to_string();
            commands.queue(move |world: &mut World| {
                let Some(feature) = current(world) else {
                    return;
                };
                let mut k = feature.kind.clone();
                if let Some(label) = crate::advanced_dialog::checkbox(&mut k, &n, on)
                    && k != feature.kind
                {
                    set(world, k, label);
                }
                // P3B.7: Realign and Owner entity hand their field the picks.
                if let Some(field) = crate::pattern_dialog::field_after(&n, on)
                    && let Some(mut s) = world.get_resource_mut::<AppliedSession>()
                {
                    s.field = field;
                }
            });
        }
        _ => {}
    }
}

fn on_number(
    ev: On<NumberFieldCommit>,
    q: Query<&Role>,
    mut q_state: Query<&mut NumberFieldState>,
    units: Res<crate::WorkspaceUnits>,
    vars: Res<crate::variables_ui::ActiveVariables>,
    mut commands: Commands,
) {
    let Ok(role) = q.get(ev.entity).copied() else {
        return;
    };
    let text = ev.text.trim().to_string();
    // Publish geometry's name: text as typed.
    if role == Role::PublishName {
        let enter = ev.enter;
        change(&mut commands, "Name", move |k| {
            crate::publish_ui::set_name(k, &text)
        });
        if enter {
            commands.queue(|world: &mut World| {
                world.resource_mut::<InputFocus>().clear();
                crate::applied::accept(world);
            });
        }
        return;
    }
    // P3I.4: Flange, Hem and Make joint.
    if matches!(role, Role::Smf(_)) {
        let (entity, enter) = (ev.entity, ev.enter);
        commands.queue(move |world: &mut World| {
            crate::sheetmetal_features_ui::commit_number(world, entity, role, text, enter)
        });
        return;
    }
    // P3I.2: the Sheet metal model's numbers (zero allowed; out of range kept, shown red).
    if let Role::SmNumber(n) = role {
        let (entity, enter) = (ev.entity, ev.enter);
        commands.queue(move |world: &mut World| {
            crate::sheetmetal_ui::commit_number(world, entity, n, text, enter)
        });
        return;
    }
    // P3.10: the Draft angle, the fillet's second radius and variable radii, the hole's tap
    // clearance, offset and tolerances.
    if crate::draft_ui::owns_number(role) {
        let parsed = crate::draft_ui::parse_number(role, &text, &units.0, &vars.0);
        if let Ok(mut s) = q_state.get_mut(ev.entity) {
            s.error = parsed.is_none();
            if parsed.is_none() {
                s.text = text;
            }
        }
        let Some((v, expr)) = parsed else { return };
        let enter = ev.enter;
        change(
            &mut commands,
            crate::draft_ui::number_label(role),
            move |k| crate::draft_ui::set_number(k, role, v, expr),
        );
        if enter {
            commands.queue(|world: &mut World| {
                world.resource_mut::<InputFocus>().clear();
                crate::applied::accept(world);
            });
        }
        return;
    }
    // Rho and Magnitude are plain numbers between 0 and 1.
    if matches!(role, Role::Rho | Role::Magnitude) {
        let ok = text
            .parse::<f64>()
            .ok()
            .filter(|v| *v > 0.0 && (*v < 1.0 || (role == Role::Magnitude && *v == 1.0)));
        if let Ok(mut s) = q_state.get_mut(ev.entity) {
            s.error = ok.is_none();
            if ok.is_none() {
                s.text = text;
            }
        }
        let Some(v) = ok else { return };
        let enter = ev.enter;
        change(
            &mut commands,
            if role == Role::Rho {
                "Rho"
            } else {
                "Magnitude"
            },
            move |k| {
                if let FeatureKind::Fillet(x) = k {
                    if role == Role::Rho {
                        x.rho = v;
                    } else {
                        x.magnitude = v;
                    }
                }
            },
        );
        if enter {
            commands.queue(|world: &mut World| {
                world.resource_mut::<InputFocus>().clear();
                crate::applied::accept(world);
            });
        }
        return;
    }
    // P3.8: instance counts (whole numbers of at least 1) and a connector's move (any sign).
    if crate::pattern_dialog::is_count(role) || crate::pattern_dialog::is_signed(role) {
        let count = crate::pattern_dialog::is_count(role);
        let quantity = if crate::pattern_dialog::is_angle(role) {
            Quantity::Angle
        } else {
            Quantity::Length
        };
        let value = if count {
            // P3F.4: `#bolts` or `#n * 2` too, rounded.
            vars.eval(&units.0, &text, Quantity::Count)
                .ok()
                .map(f64::round)
                .filter(|v| *v >= 1.0 && *v <= 500.0)
        } else {
            vars.eval(&units.0, &text, quantity)
                .ok()
                .filter(|v| v.is_finite())
        };
        if let Ok(mut s) = q_state.get_mut(ev.entity) {
            s.error = value.is_none();
            if value.is_none() {
                s.text = text.clone();
            }
        }
        let Some(v) = value else { return };
        let expr = if count && !text.contains('#') {
            format!("{}", v as u32)
        } else if count {
            text
        } else if text.parse::<f64>().is_ok() {
            units.0.with_unit(v, quantity)
        } else {
            text
        };
        let enter = ev.enter;
        let label = crate::pattern_dialog::number_label(role).unwrap_or("Value");
        change(&mut commands, label, move |k| {
            crate::pattern_dialog::set_number(k, role, v, expr)
        });
        if enter {
            commands.queue(|world: &mut World| {
                world.resource_mut::<InputFocus>().clear();
                crate::applied::accept(world);
            });
        }
        return;
    }
    // The loft's magnitudes: plain numbers greater than zero.
    if crate::advanced_dialog::is_plain(role) {
        let ok = text
            .parse::<f64>()
            .ok()
            .filter(|v| *v > 0.0 && v.is_finite());
        if let Ok(mut s) = q_state.get_mut(ev.entity) {
            s.error = ok.is_none();
            if ok.is_none() {
                s.text = text.clone();
            }
        }
        let Some(v) = ok else { return };
        let enter = ev.enter;
        let label = crate::advanced_dialog::number_label(role).unwrap_or("Magnitude");
        change(&mut commands, label, move |k| {
            crate::advanced_dialog::set_number(k, role, v, plain(v))
        });
        if enter {
            commands.queue(|world: &mut World| {
                world.resource_mut::<InputFocus>().clear();
                crate::applied::accept(world);
            });
        }
        return;
    }
    let angle = matches!(role, Role::Angle | Role::TipAngle | Role::CsinkAngle)
        || crate::advanced_dialog::is_angle(role);
    let quantity = if angle {
        Quantity::Angle
    } else {
        Quantity::Length
    };
    let max = if role == Role::PlaneAngle {
        360.0
    } else if angle {
        180.0
    } else {
        f64::INFINITY
    };
    // A pattern's angle may be a whole turn (PS24.2).
    let fits = |v: f64| {
        if role == Role::PatternAngle {
            v <= 360.0
        } else {
            v < max
        }
    };
    let v = match vars.eval(&units.0, &text, quantity) {
        Ok(v) if v.is_finite() && v > 0.0 && fits(v) => v,
        _ => {
            if let Ok(mut s) = q_state.get_mut(ev.entity) {
                s.text = text;
                s.error = true;
            }
            return;
        }
    };
    if let Ok(mut s) = q_state.get_mut(ev.entity) {
        s.error = false;
    }
    let expr = if text.parse::<f64>().is_ok() {
        units.0.with_unit(v, quantity)
    } else {
        text
    };
    let enter = ev.enter;
    let len = Length {
        value: v,
        expr: expr.clone(),
    };
    let label: &'static str = match role {
        Role::Size1 => "Size",
        Role::Distance2 => "Distance 2",
        Role::Angle => "Angle",
        Role::Thickness => "Shell thickness",
        Role::Diameter => "Hole diameter",
        Role::Depth => "Hole depth",
        Role::TipAngle => "Tip angle",
        Role::CboreDiameter => "Counterbore diameter",
        Role::CboreDepth => "Counterbore depth",
        Role::CsinkDiameter => "Countersink diameter",
        Role::CsinkAngle => "Countersink angle",
        Role::TappedDepth => "Tapped depth",
        r => match crate::advanced_dialog::number_label(r) {
            Some(l) => l,
            None => return,
        },
    };
    commands.queue(move |world: &mut World| {
        if let Some(feature) = current(world) {
            let mut k = feature.kind.clone();
            match (&mut k, role) {
                (FeatureKind::Fillet(x), Role::Size1) => {
                    x.size = v;
                    x.size_expr = expr;
                }
                (FeatureKind::Chamfer(x), Role::Size1) => {
                    x.distance = v;
                    x.distance_expr = expr;
                }
                (FeatureKind::Chamfer(x), Role::Distance2) => {
                    x.distance2 = v;
                    x.distance2_expr = expr;
                }
                (FeatureKind::Chamfer(x), Role::Angle) => {
                    x.angle = v;
                    x.angle_expr = expr;
                }
                (FeatureKind::Shell(x), Role::Thickness) => {
                    x.thickness = v;
                    x.thickness_expr = expr;
                }
                (FeatureKind::Hole(h), r) => {
                    let s = &mut h.spec;
                    match r {
                        Role::Diameter => s.diameter = len,
                        Role::Depth => s.depth = len,
                        Role::TipAngle => s.tip_angle = len,
                        Role::CboreDiameter => s.cbore_diameter = len,
                        Role::CboreDepth => s.cbore_depth = len,
                        Role::CsinkDiameter => s.csink_diameter = len,
                        Role::CsinkAngle => s.csink_angle = len,
                        Role::TappedDepth => s.tapped_depth = len,
                        _ => {}
                    }
                }
                (k, r) => crate::advanced_dialog::set_number(k, r, v, expr),
            }
            if k != feature.kind {
                set(world, k, label);
            }
        }
        if enter {
            world.resource_mut::<InputFocus>().clear();
            crate::applied::accept(world);
        }
    });
}

fn on_button(a: On<Activate>, q: Query<&Role>, mut commands: Commands) {
    match q.get(a.entity) {
        // #493: every thread of the studio cosmetic or modelled.
        Ok(Role::ThreadsAll(cosmetic)) => {
            let cosmetic = *cosmetic;
            commands.queue(move |world: &mut World| {
                crate::thread_ui::set_all(world, cosmetic);
                world.resource_mut::<InputFocus>().clear();
            });
        }
        // P3.10: the next edge picked adds a point on it.
        Ok(Role::AddEdgePoint) => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.field = AppliedField::FilletEdgePoints;
            }
        }),
        Ok(Role::Flip) => change(&mut commands, "Flip direction", |k| match k {
            FeatureKind::Chamfer(x) => x.flip = !x.flip,
            // P3.10: the asymmetric fillet's flip, the Draft's opposite direction.
            FeatureKind::Fillet(x) => x.flip_asymmetric = !x.flip_asymmetric,
            FeatureKind::Draft(x) => x.flip = !x.flip,
            FeatureKind::Shell(x) => x.outward = !x.outward,
            FeatureKind::Hole(x) => x.flip = !x.flip,
            k => crate::advanced_dialog::flip(k, Role::Flip),
        }),
        Ok(r @ (Role::SmExtrudeFlip | Role::SmThicknessFlip)) => {
            let r = *r;
            let label = if r == Role::SmExtrudeFlip {
                "Opposite direction"
            } else {
                "Flip thickness direction"
            };
            change(&mut commands, label, move |k| {
                if let FeatureKind::SheetMetalModel(x) = k {
                    crate::sheetmetal_ui::flip(x, r);
                }
            });
            // A click leaves no focus box on it.
            commands.queue(|world: &mut World| world.resource_mut::<InputFocus>().clear());
        }
        Ok(r @ Role::Smf(_)) => {
            let r = *r;
            commands.queue(move |world: &mut World| {
                let Some(f) = current(world) else { return };
                let mut k = f.kind.clone();
                if let Some(label) = crate::sheetmetal_features_ui::flip(&mut k, r) {
                    set(world, k, label);
                }
            });
        }
        Ok(Role::FrameOverrideTurn(i)) => {
            let i = *i;
            change(&mut commands, "Next pair", move |k| {
                crate::frame_ui::flip(k, Role::FrameOverrideTurn(i))
            });
        }
        Ok(Role::FrameOverrideFlip(i)) => {
            let i = *i;
            change(&mut commands, "Flip corner", move |k| {
                crate::frame_ui::flip(k, Role::FrameOverrideFlip(i))
            });
        }
        Ok(Role::PartialFlip) => change(&mut commands, "Flip direction", |k| {
            if let FeatureKind::Fillet(x) = k {
                x.flip_partial = !x.flip_partial;
            }
        }),
        Ok(Role::HoleOffsetFlip) => change(&mut commands, "Flip offset", |k| {
            if let FeatureKind::Hole(x) = k
                && let Some(o) = x.spec.end_offset.as_mut()
            {
                o.value = -o.value;
            }
        }),
        Ok(Role::FlipWall) => change(&mut commands, "Flip wall", |k| {
            crate::advanced_dialog::flip(k, Role::FlipWall)
        }),
        Ok(Role::PatternFlip) => change(&mut commands, "Flip direction", |k| {
            crate::pattern_dialog::flip(k, Role::PatternFlip)
        }),
        Ok(Role::PatternFlip2) => change(&mut commands, "Flip direction", |k| {
            crate::pattern_dialog::flip(k, Role::PatternFlip2)
        }),
        Ok(Role::SkipClear) => change(&mut commands, "Clear skipped instances", |k| {
            if let FeatureKind::Pattern(x) = k {
                x.skipped.clear();
            }
        }),
        Ok(Role::ConnectorReorient) => change(&mut commands, "Reorient secondary axis", |k| {
            if let FeatureKind::MateConnector(x) = k {
                x.reorient = (x.reorient + 1) % 4;
            }
        }),
        Ok(r @ (Role::TransformFlipPrimary | Role::TransformReorient)) => {
            let r = *r;
            let label = if r == Role::TransformFlipPrimary {
                "Flip primary axis"
            } else {
                "Reorient secondary axis"
            };
            change(&mut commands, label, move |k| {
                crate::transform_ui::flip(k, r)
            });
        }
        Ok(Role::ConnectorFlip) => change(&mut commands, "Flip primary axis", |k| {
            if let FeatureKind::MateConnector(x) = k {
                x.flip_primary = !x.flip_primary;
            }
        }),
        // The mate connector button beside an axis or plane field: that field takes the picks
        // (explicit connectors, or an implicit one under the pointer).
        Ok(Role::ConnectorButton) => commands.queue(|world: &mut World| {
            let Some(f) = current(world) else { return };
            let field = match f.kind {
                FeatureKind::Pattern(_) => AppliedField::PatternAxis,
                FeatureKind::Mirror(_) => AppliedField::MirrorPlane,
                _ => return,
            };
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.field = field;
            }
        }),
        Ok(Role::HoleConnectorButton) => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.field = if s.field == AppliedField::HoleConnectors {
                    AppliedField::Points
                } else {
                    AppliedField::HoleConnectors
                };
            }
        }),
        Ok(Role::CreateSelectionFaces) => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.field = AppliedField::PatternEntities;
            }
            crate::create_selection::open_faces(world);
        }),
        Ok(Role::Final) => commands.queue(|world: &mut World| {
            if let Some(mut s) = world.get_resource_mut::<AppliedSession>() {
                s.show_final = !s.show_final;
            }
        }),
        _ => {}
    }
}

fn on_list_remove(ev: On<SelectionListRemove>, q: Query<&Role>, mut commands: Commands) {
    let i = ev.index;
    let Ok(role) = q.get(ev.entity).copied() else {
        return;
    };
    change(&mut commands, "Remove selection", move |k| {
        match (k, role) {
            (FeatureKind::Fillet(x), Role::Entities) if i < x.entities.len() => {
                x.entities.remove(i);
            }
            (FeatureKind::Chamfer(x), Role::Entities) if i < x.entities.len() => {
                x.entities.remove(i);
            }
            (FeatureKind::Chamfer(x), Role::Overrides) if i < x.overrides.len() => {
                x.overrides.remove(i);
            }
            (FeatureKind::Shell(x), Role::Faces) => {
                if x.hollow && i < x.parts.len() {
                    x.parts.remove(i);
                } else if !x.hollow && i < x.faces.len() {
                    x.faces.remove(i);
                }
            }
            (FeatureKind::Hole(x), Role::Points) => {
                if i < x.points.len() {
                    x.points.remove(i);
                } else if i - x.points.len() < x.sketches.len() {
                    let j = i - x.points.len();
                    x.sketches.remove(j);
                } else {
                    let j = i - x.points.len() - x.sketches.len();
                    crate::pattern_dialog::remove_hole_connector(x, j);
                }
            }
            (FeatureKind::Hole(x), Role::MergeScope) if i < x.merge_scope.len() => {
                x.merge_scope.remove(i);
            }
            (
                k @ (FeatureKind::Fillet(_) | FeatureKind::Hole(_)),
                r @ (Role::FilletVertices
                | Role::FilletEdgePoints
                | Role::HoleStartPlane
                | Role::HoleUpTo),
            ) => crate::draft_ui::remove(k, r, i),
            (FeatureKind::Fillet(x), Role::Side1) => x.side1.clear(),
            (FeatureKind::Fillet(x), Role::Center) => x.center.clear(),
            (FeatureKind::Fillet(x), Role::Side2) => x.side2.clear(),
            (FeatureKind::SheetMetalModel(x), r) => crate::sheetmetal_ui::remove(x, r, i),
            (k @ FeatureKind::SheetMetal(_), r) => crate::sheetmetal_features_ui::remove(k, r, i),
            (k, r) => crate::advanced_dialog::remove(k, r, i),
        }
    });
}

/// A loft profile dragged by its handle (PS20.2).
fn on_list_move(ev: On<SelectionListMove>, q: Query<&Role>, mut commands: Commands) {
    let Ok(role) = q.get(ev.entity).copied() else {
        return;
    };
    let (from, to) = (ev.from, ev.to);
    change(&mut commands, "Reorder profiles", move |k| {
        crate::advanced_dialog::move_item(k, role, from, to)
    });
}

fn on_list_activate(ev: On<SelectionListActivate>, q: Query<&Role>, mut commands: Commands) {
    let field = match q.get(ev.entity) {
        Ok(Role::Entities) => AppliedField::Entities,
        Ok(Role::Overrides) => AppliedField::Overrides,
        Ok(Role::Faces) => AppliedField::Faces,
        Ok(Role::Points) => AppliedField::Points,
        Ok(Role::MergeScope) => AppliedField::MergeScope,
        Ok(Role::Side1) => AppliedField::Side1,
        Ok(Role::Center) => AppliedField::Center,
        Ok(Role::Side2) => AppliedField::Side2,
        Ok(Role::HoleStartPlane) => AppliedField::HoleStartPlane,
        Ok(Role::HoleUpTo) => AppliedField::HoleUpTo,
        Ok(Role::FilletVertices) => AppliedField::FilletVertices,
        Ok(Role::FilletEdgePoints) => AppliedField::FilletEdgePoints,
        Ok(r) if crate::sheetmetal_ui::list_field(*r).is_some() => {
            crate::sheetmetal_ui::list_field(*r).expect("checked")
        }
        Ok(r) if crate::sheetmetal_features_ui::list_field(*r).is_some() => {
            crate::sheetmetal_features_ui::list_field(*r).expect("checked")
        }
        Ok(r) => match crate::advanced_dialog::list_field(*r) {
            Some(f) => f,
            None => return,
        },
        _ => return,
    };
    commands.queue(move |world: &mut World| {
        if let Some(mut s) = world.get_resource_mut::<AppliedSession>()
            && s.field != field
        {
            s.field = field;
        }
    });
}

/// A plain number for a field (Rho, Magnitude): no trailing zeros.
fn plain(v: f64) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The feature a toolbar button starts.
pub fn toolbar_kind(name: &str) -> Option<AppliedKind> {
    match name {
        "fillet" => Some(AppliedKind::Fillet),
        "chamfer" => Some(AppliedKind::Chamfer),
        "shell" => Some(AppliedKind::Shell),
        "dome" => Some(AppliedKind::Dome),
        "sketch-3d" => Some(AppliedKind::Sketch3d),
        "wrap" => Some(AppliedKind::Wrap),
        "hole" => Some(AppliedKind::Hole),
        "plane" => Some(AppliedKind::Plane),
        "sweep" => Some(AppliedKind::Sweep),
        "loft" => Some(AppliedKind::Loft),
        "split" => Some(AppliedKind::Split),
        "draft" => Some(AppliedKind::Draft),
        "pattern" | "linear-pattern" => Some(AppliedKind::Pattern(
            cadrs_core::pattern::PatternKind::Linear,
        )),
        "circular-pattern" => Some(AppliedKind::Pattern(
            cadrs_core::pattern::PatternKind::Circular,
        )),
        "curve-pattern" => Some(AppliedKind::Pattern(
            cadrs_core::pattern::PatternKind::Curve,
        )),
        "mirror" => Some(AppliedKind::Mirror),
        "mate-connector" => Some(AppliedKind::MateConnector),
        "transform" => Some(AppliedKind::Transform),
        "thicken" => Some(AppliedKind::Thicken),
        "helix" => Some(AppliedKind::Helix),
        "fill" => Some(AppliedKind::Fill),
        "enclose" => Some(AppliedKind::Enclose),
        "publish-geometry" => Some(AppliedKind::Publish),
        "thread" => Some(AppliedKind::Thread),
        "rib" => Some(AppliedKind::Rib),
        "gear" => Some(AppliedKind::Gear),
        "frame" => Some(AppliedKind::Frame),
        "sheet-metal-model" => Some(AppliedKind::SheetMetal),
        n => crate::sheetmetal_tools_ui::SmTool::named(n).map(AppliedKind::SheetMetalTool),
    }
}
