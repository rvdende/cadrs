//! Variables (P3F.4; `intro-to-parametric-cad.md` P5.2, P5.3, X2): the **Variable** feature
//! (`#name = expression`, with a type and a description) and the expressions that name
//! variables in the other features' fields.
//!
//! - **Where expressions live.** Every numeric field of a feature keeps the text it was typed as
//!   next to the value it evaluated to (`depth_expr` beside `depth`, a hole's
//!   [`crate::hole::Length`], a pattern's `count_expr` beside `count`); a sketch keeps the
//!   expressions of its driving dimensions in [`cadrs_sketch::Sketch::expressions`] (of which
//!   only those naming a variable are evaluated again, [`sketch_expressions`]). [`slots`]
//!   visits them all.
//! - **Order.** Variables are features: a use sees only the variables above it in the list
//!   (after suppression and the rollback bar). [`check`] finds the uses that name a variable
//!   defined below them (**used before it is defined**) or nowhere, and the expressions that no
//!   longer evaluate; the rebuild fails those features with the reason (P3D.1 error states).
//! - **Propagation.** [`refresh`] evaluates the variables top to bottom and writes the value of
//!   every expression that names one, re-solving the sketches whose dimensions changed. The
//!   command layer runs it after each edit of a Part Studio ([`crate::commands::refresh_studio`]),
//!   so changing `#piston_d` in its Variable dialog is one undo step that updates every use.
//! - **Uses.** [`uses`] lists the variables a feature's expressions name (the feature list's
//!   `:variable` filter, Show dependencies).
//! - **Suppress by variable** (IR5.5). A feature can carry a [`SuppressByVariable`]: an
//!   expression (`#withHole`) evaluated with the variables above the feature. It is suppressed
//!   while the value is 0 (false), or while it isn't when inverted. [`refresh`] skips it like a
//!   suppressed feature (so a suppressed Variable defines nothing below it),
//!   [`suppressed_by_variables`] gives the features left out of the rebuild
//!   ([`crate::document::Element::active_features`]), and [`check`] fails a feature whose
//!   expression names a variable that isn't defined above it (it then builds, with the error).

use cadrs_sketch::SketchOp;
use cadrs_sketch::units::{self, Quantity, Units, VarValue};
use serde::{Deserialize, Serialize};

use crate::document::{Feature, FeatureKind};
use crate::ids::FeatureId;

/// A feature's suppression variable (IR5.5, the feature menu's Dynamic suppression ▸ Suppress
/// by variable…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuppressByVariable {
    /// The expression, as picked: `#withHole`.
    pub expr: String,
    /// Suppressed while the value is non-zero (true) instead of while it is 0 (false).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
}

impl SuppressByVariable {
    /// Suppression by `#name` (suppressed while it is 0).
    pub fn variable(name: &str) -> Self {
        Self {
            expr: format!("#{name}"),
            invert: false,
        }
    }

    /// Whether it suppresses its feature with the variables above it (`env`); why not, when the
    /// expression can't be evaluated there (`later`: the variables defined below the feature).
    pub fn suppresses(&self, env: &[(String, VarValue)], later: &[String]) -> Result<bool, String> {
        for n in units::variable_names(&self.expr) {
            if !env.iter().any(|(k, _)| *k == n) {
                return Err(if later.contains(&n) {
                    format!(
                        "Suppression: #{n} is used before it is defined; move its Variable above this feature"
                    )
                } else {
                    format!("Suppression: #{n} is not defined")
                });
            }
        }
        // Whether a bare number is in mm or inches doesn't change whether it is 0.
        let v = units::eval_any(&self.expr, 1.0, &env).map_err(|e| format!("Suppression: {e}"))?;
        Ok((v.value.abs() < 1e-9) != self.invert)
    }

    /// How the feature list shows it: "#withHole", "not #withHole" when inverted.
    pub fn label(&self) -> String {
        if self.invert {
            format!("not {}", self.expr.trim())
        } else {
            self.expr.trim().to_string()
        }
    }
}

/// The features (of a whole list, in order) their suppression variable suppresses (IR5.5),
/// with the Variables' values as last evaluated; `suppressed` are the ones suppressed by
/// Suppress, `base` the variables defined above the list (the document's Variable Studios').
/// One whose expression can't be evaluated isn't suppressed ([`check`] fails it).
pub fn suppressed_by_variables(
    base: &[(String, VarValue)],
    features: &[Feature],
    suppressed: &[FeatureId],
) -> Vec<FeatureId> {
    let mut out = Vec::new();
    if features.iter().all(|f| f.suppress_by.is_none()) {
        return out;
    }
    let mut env: Vec<(String, VarValue)> = base.to_vec();
    for f in features {
        if suppressed.contains(&f.id) {
            continue;
        }
        if let Some(rule) = &f.suppress_by
            && rule.suppresses(&env, &[]) == Ok(true)
        {
            out.push(f.id);
            continue;
        }
        if let FeatureKind::Variable(v) = &f.kind
            && v.problem().is_none()
        {
            env.push((v.name.clone(), v.var_value()));
        }
    }
    out
}

/// The variables a feature's suppression variable can name (IR5.5's picker): those defined
/// above it among `features` (the ones that build), after `base` (the Variable Studios'), with
/// their values.
pub fn in_scope(
    base: &[(String, VarValue)],
    features: &[Feature],
    feature: FeatureId,
    units: &Units,
) -> Vec<(String, VarValue)> {
    let end = features
        .iter()
        .position(|f| f.id == feature)
        .unwrap_or(features.len());
    let mut env = defined_with(base, &features[..end], units);
    // The last definition of a name wins: list each name once.
    let mut seen: Vec<String> = Vec::new();
    env.reverse();
    env.retain(|(n, _)| {
        let first = !seen.contains(n);
        seen.push(n.clone());
        first
    });
    env.reverse();
    env
}

pub use cadrs_vars::{VariableFeature, VariableKind, VariableType, eval_variable};

/// One numeric field of a feature: its label, the text it was typed as, its value and what it
/// measures. Counts are carried as `f64` and written back rounded.
pub struct Slot<'a> {
    pub label: &'static str,
    pub expr: &'a mut String,
    pub value: &'a mut f64,
    pub quantity: Quantity,
}

/// Visits every numeric field of a feature that keeps its expression (not a sketch's
/// dimensions, see [`sketch_expressions`]).
pub fn slots(kind: &mut FeatureKind, f: &mut dyn FnMut(Slot<'_>)) {
    use Quantity::{Angle as A, Count as C, Length as L};
    let mut s = |label: &'static str, expr: &mut String, value: &mut f64, quantity: Quantity| {
        f(Slot {
            label,
            expr,
            value,
            quantity,
        })
    };
    let count = |label: &'static str,
                 expr: &mut String,
                 n: &mut u32,
                 s: &mut dyn FnMut(&'static str, &mut String, &mut f64, Quantity)| {
        let mut v = *n as f64;
        s(label, expr, &mut v, C);
        *n = v.round().max(0.0) as u32;
    };
    match kind {
        FeatureKind::Extrude(e) => {
            s("Depth", &mut e.depth_expr, &mut e.depth, L);
            if let Some(o) = &mut e.offset {
                s("Offset distance", &mut o.expr, &mut o.value, L);
            }
            if let Some(o) = &mut e.start_offset {
                s("Starting offset", &mut o.expr, &mut o.value, L);
            }
            if let Some(c) = &mut e.second {
                s("Second depth", &mut c.depth_expr, &mut c.depth, L);
                if let Some(o) = &mut c.offset {
                    s("Second offset distance", &mut o.expr, &mut o.value, L);
                }
            }
            s(
                "Thickness 1",
                &mut e.thin.thickness1_expr,
                &mut e.thin.thickness1,
                L,
            );
            s(
                "Thickness 2",
                &mut e.thin.thickness2_expr,
                &mut e.thin.thickness2,
                L,
            );
            if let Some(d) = &mut e.draft {
                s("Draft angle", &mut d.expr, &mut d.angle, A);
            }
            if let crate::draft::SecondDraft::Own(d) = &mut e.second_draft {
                s("Second draft angle", &mut d.expr, &mut d.angle, A);
            }
        }
        FeatureKind::Revolve(r) => {
            s("Revolve angle", &mut r.angle_expr, &mut r.angle, A);
            if let Some(o) = &mut r.offset {
                s("Offset angle", &mut o.expr, &mut o.value, A);
            }
            if let Some(c) = &mut r.second {
                s("Second angle", &mut c.depth_expr, &mut c.depth, A);
                if let Some(o) = &mut c.offset {
                    s("Second offset angle", &mut o.expr, &mut o.value, A);
                }
            }
            s(
                "Thickness 1",
                &mut r.thin.thickness1_expr,
                &mut r.thin.thickness1,
                L,
            );
            s(
                "Thickness 2",
                &mut r.thin.thickness2_expr,
                &mut r.thin.thickness2,
                L,
            );
        }
        FeatureKind::Boolean(b) => {
            if let Some(o) = &mut b.offset {
                s("Offset distance", &mut o.expr, &mut o.distance, L);
            }
        }
        FeatureKind::Fillet(x) => {
            s("Radius", &mut x.size_expr, &mut x.size, L);
            s("Second radius", &mut x.second_expr, &mut x.second, L);
            for v in &mut x.vertices {
                s("Vertex radius", &mut v.expr, &mut v.radius, L);
            }
            for p in &mut x.edge_points {
                s("Point radius", &mut p.expr, &mut p.radius, L);
            }
            let q = if x.partial_bound == crate::applied::PartialBound::Length {
                L
            } else {
                C
            };
            s(
                "First bound",
                &mut x.partial_first_expr,
                &mut x.partial_first,
                q,
            );
            s(
                "Second bound",
                &mut x.partial_second_expr,
                &mut x.partial_second,
                q,
            );
        }
        FeatureKind::Chamfer(x) => {
            s("Distance", &mut x.distance_expr, &mut x.distance, L);
            s("Distance 2", &mut x.distance2_expr, &mut x.distance2, L);
            s("Angle", &mut x.angle_expr, &mut x.angle, A);
        }
        FeatureKind::Shell(x) => s("Thickness", &mut x.thickness_expr, &mut x.thickness, L),
        FeatureKind::Dome(x) => s("Height", &mut x.height_expr, &mut x.height, L),
        FeatureKind::Sketch3d(_) => {}
        FeatureKind::Wrap(x) => s("Depth", &mut x.depth_expr, &mut x.depth, L),
        FeatureKind::Sweep(x) => {
            if let Some(t) = &mut x.twist {
                let q = match t.kind {
                    crate::advanced::TwistType::Turns => C,
                    crate::advanced::TwistType::Angle => A,
                    crate::advanced::TwistType::Pitch => L,
                };
                s("Twist", &mut t.expr, &mut t.value, q);
            }
            if let Some(k) = &mut x.scale {
                s("Scale", &mut k.expr, &mut k.factor, C);
            }
        }
        FeatureKind::DirectEdit(x) if x.kind == crate::direct_edit::DirectEditKind::MoveFace => {
            s("Distance", &mut x.distance_expr, &mut x.distance, L)
        }
        FeatureKind::DirectEdit(_) => {}
        FeatureKind::Hole(h) => {
            let sp = &mut h.spec;
            for (label, l, q) in [
                ("Hole diameter", &mut sp.diameter, L),
                ("Hole depth", &mut sp.depth, L),
                ("Tip angle", &mut sp.tip_angle, A),
                ("Counterbore diameter", &mut sp.cbore_diameter, L),
                ("Counterbore depth", &mut sp.cbore_depth, L),
                ("Countersink diameter", &mut sp.csink_diameter, L),
                ("Countersink angle", &mut sp.csink_angle, A),
                ("Tapped depth", &mut sp.tapped_depth, L),
            ] {
                s(label, &mut l.expr, &mut l.value, q);
            }
            if let Some(l) = &mut sp.end_offset {
                s("Offset", &mut l.expr, &mut l.value, L);
            }
        }
        FeatureKind::Plane(x) => {
            s("Offset", &mut x.offset_expr, &mut x.offset, L);
            s("Angle", &mut x.angle_expr, &mut x.angle, A);
        }
        FeatureKind::Loft(x) => {
            s(
                "Start magnitude",
                &mut x.start_magnitude_expr,
                &mut x.start_magnitude,
                C,
            );
            s(
                "End magnitude",
                &mut x.end_magnitude_expr,
                &mut x.end_magnitude,
                C,
            );
        }
        FeatureKind::Pattern(x) => {
            s(
                "Distance",
                &mut x.first.distance_expr,
                &mut x.first.distance,
                L,
            );
            count(
                "Instance count",
                &mut x.first.count_expr,
                &mut x.first.count,
                &mut s,
            );
            s(
                "Second distance",
                &mut x.second.distance_expr,
                &mut x.second.distance,
                L,
            );
            count(
                "Second instance count",
                &mut x.second.count_expr,
                &mut x.second.count,
                &mut s,
            );
            s("Angle", &mut x.angle_expr, &mut x.angle, A);
            if let Some(k) = &mut x.scale {
                s("Scale", &mut k.expr, &mut k.factor, C);
            }
        }
        FeatureKind::Mirror(x) => {
            if let Some(k) = &mut x.scale {
                s("Scale", &mut k.expr, &mut k.factor, C);
            }
        }
        FeatureKind::Draft(x) => s("Draft angle", &mut x.angle_expr, &mut x.angle, A),
        FeatureKind::Transform(x) => {
            s("Distance", &mut x.distance_expr, &mut x.distance, L);
            s("X distance", &mut x.dx_expr, &mut x.dx, L);
            s("Y distance", &mut x.dy_expr, &mut x.dy, L);
            s("Z distance", &mut x.dz_expr, &mut x.dz, L);
            s("Angle", &mut x.angle_expr, &mut x.angle, A);
            s("Scale", &mut x.scale_expr, &mut x.scale, C);
            let [ex, ey, ez] = &mut x.scale_xyz_expr;
            let [vx, vy, vz] = &mut x.scale_xyz;
            s("X scale", ex, vx, C);
            s("Y scale", ey, vy, C);
            s("Z scale", ez, vz, C);
        }
        FeatureKind::MateConnector(x) => {
            for (i, label) in ["X translation", "Y translation", "Z translation"]
                .into_iter()
                .enumerate()
            {
                s(label, &mut x.offset_expr[i], &mut x.offset[i], L);
            }
            s("Rotation", &mut x.rotation_expr, &mut x.rotation, A);
        }
        FeatureKind::Thicken(x) => {
            s("Thickness 1", &mut x.thickness1_expr, &mut x.thickness1, L);
            s("Thickness 2", &mut x.thickness2_expr, &mut x.thickness2, L);
        }
        FeatureKind::Frame(x) => {
            s("Angle", &mut x.angle_expr, &mut x.angle, A);
            s("End offset", &mut x.end_offset_expr, &mut x.end_offset, L);
            for o in &mut x.member_overrides {
                s("Member angle", &mut o.angle_expr, &mut o.angle, A);
            }
            if x.end_caps {
                s(
                    "Cap thickness",
                    &mut x.cap_thickness_expr,
                    &mut x.cap_thickness,
                    L,
                );
            }
            if x.gussets || x.overrides.iter().any(|o| o.gusset == Some(true)) {
                s(
                    "Gusset size",
                    &mut x.gusset_size_expr,
                    &mut x.gusset_size,
                    L,
                );
                s(
                    "Gusset thickness",
                    &mut x.gusset_thickness_expr,
                    &mut x.gusset_thickness,
                    L,
                );
                s(
                    "Gusset chamfer",
                    &mut x.gusset_chamfer_expr,
                    &mut x.gusset_chamfer,
                    L,
                );
            }
        }
        FeatureKind::Gear(x) => {
            count("Teeth", &mut x.teeth_expr, &mut x.teeth, &mut s);
            s("Module", &mut x.module_expr, &mut x.module, L);
            s(
                "Pressure angle",
                &mut x.pressure_angle_expr,
                &mut x.pressure_angle,
                A,
            );
            s(
                "Helix angle",
                &mut x.helix_angle_expr,
                &mut x.helix_angle,
                A,
            );
            s("Face width", &mut x.width_expr, &mut x.width, L);
            s("Bore", &mut x.bore_expr, &mut x.bore, L);
            s("Rim thickness", &mut x.rim_expr, &mut x.rim, L);
            s(
                "Pitch angle",
                &mut x.pitch_angle_expr,
                &mut x.pitch_angle,
                A,
            );
            s("Length", &mut x.length_expr, &mut x.length, L);
            s("Body thickness", &mut x.height_expr, &mut x.height, L);
            s("Backlash", &mut x.backlash_expr, &mut x.backlash, L);
            let [px, py, pz] = &mut x.position;
            let [ex, ey, ez] = &mut x.position_expr;
            s("X", ex, px, L);
            s("Y", ey, py, L);
            s("Z", ez, pz, L);
            s("Rotation", &mut x.rotation_expr, &mut x.rotation, A);
            s(
                "Cutter radius",
                &mut x.cutter_radius_expr,
                &mut x.cutter_radius,
                L,
            );
            s(
                "Shaft angle",
                &mut x.shaft_angle_expr,
                &mut x.shaft_angle,
                A,
            );
            s("Tilt", &mut x.tilt_expr, &mut x.tilt, A);
            count(
                "Mate's teeth",
                &mut x.mate_teeth_expr,
                &mut x.mate_teeth,
                &mut s,
            );
            s("Offset", &mut x.offset_expr, &mut x.offset, L);
            s(
                "Pressure shift",
                &mut x.pressure_shift_expr,
                &mut x.pressure_shift,
                A,
            );
            s("End relief", &mut x.end_relief_expr, &mut x.end_relief, L);
            s("Mount", &mut x.mount_expr, &mut x.mount, L);
            s(
                "Diameter quotient",
                &mut x.worm_quotient_expr,
                &mut x.worm_quotient,
                C,
            );
            s("Ratio", &mut x.ratio_expr, &mut x.ratio, C);
        }
        FeatureKind::Rib(x) => s("Thickness", &mut x.thickness_expr, &mut x.thickness, L),
        FeatureKind::Thread(x) => {
            s("Length", &mut x.length_expr, &mut x.length, L);
            if x.custom {
                s("Diameter", &mut x.diameter_expr, &mut x.diameter, L);
                s("Pitch", &mut x.custom_pitch_expr, &mut x.custom_pitch, L);
            }
        }
        FeatureKind::FaceBlend(x) => match x.control {
            crate::surfacing::BlendControl::Radius => {
                s("Radius", &mut x.radius_expr, &mut x.radius, L)
            }
            crate::surfacing::BlendControl::Width => s("Width", &mut x.width_expr, &mut x.width, L),
        },
        FeatureKind::Helix(x) => {
            s(
                "Revolutions",
                &mut x.revolutions_expr,
                &mut x.revolutions,
                C,
            );
            s("Pitch", &mut x.pitch_expr, &mut x.pitch, L);
            s("Height", &mut x.height_expr, &mut x.height, L);
            s("Radius", &mut x.radius_expr, &mut x.radius, L);
            s(
                "Start angle",
                &mut x.start_angle_expr,
                &mut x.start_angle,
                A,
            );
            s("Taper", &mut x.taper_expr, &mut x.taper, A);
        }
        FeatureKind::SheetMetalModel(x) => {
            let e = &mut x.exprs;
            let p = &mut x.params;
            s("Thickness", &mut e.thickness, &mut p.thickness, L);
            s("Bend radius", &mut e.bend_radius, &mut p.bend_radius, L);
            s("Default bend K Factor", &mut e.k_factor, &mut p.k_factor, C);
            s(
                "Rolled K Factor",
                &mut e.rolled_k_factor,
                &mut p.rolled_k_factor,
                C,
            );
            s(
                "Bend allowance",
                &mut e.bend_allowance,
                &mut p.bend_allowance,
                L,
            );
            s(
                "Bend deduction",
                &mut e.bend_deduction,
                &mut p.bend_deduction,
                L,
            );
            s("Minimal gap", &mut e.minimal_gap, &mut p.minimal_gap, L);
            s(
                "Corner relief scale",
                &mut e.corner_relief_scale,
                &mut p.corner_relief.scale,
                C,
            );
            s(
                "Corner relief size",
                &mut e.corner_relief_size,
                &mut p.corner_relief.size,
                L,
            );
            s(
                "Bend relief depth scale",
                &mut e.bend_relief_depth_scale,
                &mut p.bend_relief.depth_scale,
                C,
            );
            s(
                "Bend relief width scale",
                &mut e.bend_relief_width_scale,
                &mut p.bend_relief.width_scale,
                C,
            );
            s(
                "Clearance from input",
                &mut x.clearance_expr,
                &mut x.clearance,
                L,
            );
            s("Depth", &mut x.depth_expr, &mut x.depth, L);
            if let Some(c) = &mut x.second {
                s("Second depth", &mut c.depth_expr, &mut c.depth, L);
            }
        }
        FeatureKind::ModifyJoint(x) => {
            s("Bend radius", &mut x.radius_expr, &mut x.radius, L);
            let q = if x.calc == cadrs_sheetmetal::BendCalc::KFactor {
                C
            } else {
                L
            };
            s(x.calc.label(), &mut x.value_expr, &mut x.value, q);
        }
        // P3I.9.
        FeatureKind::SheetMetalLoft(x) => {
            let e = &mut x.exprs;
            let p = &mut x.params;
            s(
                "Chordal tolerance",
                &mut x.chordal_tolerance_expr,
                &mut x.chordal_tolerance,
                L,
            );
            s("Thickness", &mut e.thickness, &mut p.thickness, L);
            s("Bend radius", &mut e.bend_radius, &mut p.bend_radius, L);
            s("Default bend K Factor", &mut e.k_factor, &mut p.k_factor, C);
            s(
                "Rolled K Factor",
                &mut e.rolled_k_factor,
                &mut p.rolled_k_factor,
                C,
            );
            s("Minimal gap", &mut e.minimal_gap, &mut p.minimal_gap, L);
        }
        FeatureKind::Form(x) => {
            for v in &mut x.variables {
                let q = if v.angle { Quantity::Angle } else { L };
                let label: &'static str = match v.name.as_str() {
                    "Length" => "Length",
                    "Width" => "Width",
                    "Height" => "Height",
                    "Diameter" => "Diameter",
                    "Angle" => "Angle",
                    _ => "Form variable",
                };
                s(label, &mut v.expr, &mut v.value, q);
            }
        }
        // P3I.4.
        FeatureKind::SheetMetal(x) => {
            for (label, expr, value, angle) in x.exprs_mut() {
                s(label, expr, value, if angle { A } else { L });
            }
        }
        // P3I.5: the sheet metal features after the model.
        FeatureKind::SheetMetalTool(t) => {
            use crate::sheetmetal_tools::SheetMetalTool as T;
            let bend =
                |b: &mut crate::sheetmetal_tools::BendFeature,
                 s: &mut dyn FnMut(&'static str, &mut String, &mut f64, Quantity)| {
                    s("Bend angle", &mut b.angle_expr, &mut b.angle, A);
                    s("Bend radius", &mut b.radius_expr, &mut b.radius, L);
                    s("K Factor", &mut b.k_expr, &mut b.k_factor, C);
                };
            match t {
                T::Bend(b) => bend(b, &mut s),
                T::Jog(j) => {
                    bend(&mut j.bend, &mut s);
                    s("Jog offset", &mut j.offset_expr, &mut j.offset, L);
                    s(
                        "Offset distance",
                        &mut j.up_to_offset_expr,
                        &mut j.up_to_offset,
                        L,
                    );
                    s("Thickness factor", &mut j.factor_expr, &mut j.factor, C);
                }
                T::Tab(x) => s("Subtraction offset", &mut x.offset_expr, &mut x.offset, L),
                T::Corner(x) => {
                    s(
                        "Corner relief scale",
                        &mut x.scale_expr,
                        &mut x.relief.scale,
                        C,
                    );
                    s(
                        "Corner relief size",
                        &mut x.size_expr,
                        &mut x.relief.size,
                        L,
                    );
                }
                T::BendRelief(x) => {
                    s(
                        "Bend relief depth scale",
                        &mut x.depth_scale_expr,
                        &mut x.relief.depth_scale,
                        C,
                    );
                    s(
                        "Bend relief width scale",
                        &mut x.width_scale_expr,
                        &mut x.relief.width_scale,
                        C,
                    );
                    s(
                        "Bend relief depth",
                        &mut x.depth_expr,
                        &mut x.relief.depth,
                        L,
                    );
                }
                T::CornerBreak(x) => {
                    s("Radius", &mut x.size_expr, &mut x.size, L);
                    s("Distance", &mut x.distance_expr, &mut x.distance, L);
                    s("Distance 2", &mut x.distance2_expr, &mut x.distance2, L);
                    s("Angle", &mut x.angle_expr, &mut x.angle, A);
                }
                T::Finish(_) => {}
            }
        }
        FeatureKind::TagForm(_)
        | FeatureKind::Variable(_)
        | FeatureKind::Fill(_)
        | FeatureKind::Enclose(_)
        | FeatureKind::ProjectCurve(_)
        | FeatureKind::Sketch(_)
        | FeatureKind::DeletePart(_)
        | FeatureKind::Split(_)
        | FeatureKind::Import(_)
        | FeatureKind::Image(_)
        | FeatureKind::Derived(_)
        | FeatureKind::Composite(_)
        | FeatureKind::Publish(_)
        | FeatureKind::FrameTrim(_)
        | FeatureKind::CutList(_)
        | FeatureKind::FlatExtrude(_) => {}
    }
}

/// A sketch's dimension expressions that name variables: (dimension, expression, what it
/// measures). A formula of constants (#205: "100/2") is kept only as typed, and not evaluated
/// again: its bare numbers would read in whatever unit the workspace has by then.
pub fn sketch_expressions(
    g: &cadrs_sketch::Sketch,
) -> Vec<(cadrs_sketch::DimensionId, String, Quantity)> {
    g.expressions
        .iter()
        .filter(|(_, e)| units::names_variable(e))
        .filter_map(|(id, e)| Some((*id, e.clone(), g.dimensions.get(*id)?.kind.quantity())))
        .collect()
}

/// Every expression a feature holds that names a variable, with its label.
pub fn expressions(f: &Feature) -> Vec<(&'static str, String)> {
    match &f.kind {
        FeatureKind::Sketch(sk) => sketch_expressions(&sk.geometry)
            .into_iter()
            .map(|(_, e, _)| ("Dimension", e))
            .collect(),
        FeatureKind::Variable(v) => vec![("Value", v.expr.clone())],
        k => {
            let mut k = k.clone();
            let mut out = Vec::new();
            slots(&mut k, &mut |s| {
                if s.expr.contains('#') {
                    out.push((s.label, s.expr.clone()));
                }
            });
            out
        }
    }
}

/// The variables a feature's expressions name, in order (a Variable's own name not included).
pub fn uses(f: &Feature) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, e) in expressions(f) {
        for n in units::variable_names(&e) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// The variables a list names: those its features' expressions name, and their suppression
/// variables' (what of the Variable Studios' a Part Studio needs, see
/// [`crate::variable_studio`]).
pub fn names_used(features: &[Feature]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in features {
        if !has_hash(&f.kind) && f.suppress_by.is_none() {
            continue;
        }
        let rule = f
            .suppress_by
            .as_ref()
            .map(|r| units::variable_names(&r.expr));
        for n in uses(f).into_iter().chain(rule.into_iter().flatten()) {
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// The variables defined by the features, top to bottom, each evaluated with those above it
/// (a later definition of a name wins below it).
pub fn defined(features: &[Feature], units: &Units) -> Vec<(String, VarValue)> {
    defined_with(&[], features, units)
}

/// [`defined`] after `base`: the variables defined above the list (the Variable Studios').
pub fn defined_with(
    base: &[(String, VarValue)],
    features: &[Feature],
    units: &Units,
) -> Vec<(String, VarValue)> {
    let mut env: Vec<(String, VarValue)> = base.to_vec();
    for f in features {
        if let FeatureKind::Variable(v) = &f.kind {
            if v.problem().is_some() {
                continue;
            }
            let value = eval_variable(v.var_type, &v.expr, units, &env)
                .map(|(value, kind)| VarValue {
                    value,
                    quantity: kind.quantity(),
                })
                .unwrap_or_else(|_| v.var_value());
            env.push((v.name.clone(), value));
        }
    }
    env
}

/// Why an expression can't be used here: a name defined only below, not at all, or an
/// evaluation error.
fn why(
    label: &str,
    expr: &str,
    q: Quantity,
    units: &Units,
    env: &[(String, VarValue)],
    later: &[String],
) -> Option<String> {
    for n in units::variable_names(expr) {
        if !env.iter().any(|(k, _)| *k == n) {
            return Some(if later.contains(&n) {
                format!(
                    "{label}: #{n} is used before it is defined; move its Variable above this feature"
                )
            } else {
                format!("{label}: #{n} is not defined")
            });
        }
    }
    match units.eval_vars(expr, q, &env) {
        Ok(_) => None,
        Err(e) => Some(format!("{label}: {e}")),
    }
}

/// The features whose expressions can't be evaluated where they are (P3F.4): a variable used
/// above its definition ("used before it is defined"), one defined nowhere, an expression
/// that no longer evaluates (a Length variable in an angle field), or a sketch dimension's
/// value it can't take (#96: a 0 length). `features` are the ones
/// that build (suppressed and rolled-back ones left out), in order.
pub fn check(features: &[Feature], units: &Units) -> Vec<(FeatureId, String)> {
    // Fast path: nothing names a variable and nothing defines one.
    let names: Vec<String> = features
        .iter()
        .filter_map(|f| match &f.kind {
            FeatureKind::Variable(v) => Some(v.name.clone()),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    let mut env: Vec<(String, VarValue)> = Vec::new();
    let mut inputs: Vec<String> = Vec::new();
    for (i, f) in features.iter().enumerate() {
        let later: Vec<String> = features[i + 1..]
            .iter()
            .filter_map(|g| match &g.kind {
                FeatureKind::Variable(v) => Some(v.name.clone()),
                _ => None,
            })
            .collect();
        // IR5.5: a suppression variable that isn't defined above (it would have left the
        // feature out of `features` if it suppressed it).
        if let Some(rule) = &f.suppress_by
            && let Err(w) = rule.suppresses(&env, &later)
        {
            out.push((f.id, w));
        }
        match &f.kind {
            FeatureKind::Variable(v) => {
                if let Some(p) = v.problem() {
                    out.push((f.id, p.to_string()));
                    continue;
                }
                // A configuration's input (`crate::configuration`): a Variable may not take its
                // name, or the presets would stop reaching the features below it.
                if f.name.starts_with(crate::configuration::INPUT_FEATURE) {
                    inputs.push(v.name.clone());
                } else if inputs.contains(&v.name) {
                    out.push((
                        f.id,
                        format!(
                            "#{} is a configuration input: give this Variable another name",
                            v.name
                        ),
                    ));
                }
                let mut value = v.var_value();
                match (units::variable_names(&v.expr).iter().find(|n| !env.iter().any(|(k, _)| k == *n)), eval_variable(v.var_type, &v.expr, units, &env)) {
                    (Some(n), _) => out.push((
                        f.id,
                        if later.contains(n) || (*n != v.name && names.contains(n)) {
                            format!("#{n} is used before it is defined; move its Variable above this one")
                        } else {
                            format!("#{n} is not defined")
                        },
                    )),
                    (None, Err(e)) => out.push((f.id, e.to_string())),
                    (None, Ok((x, kind))) => value = VarValue { value: x, quantity: kind.quantity() },
                }
                env.push((v.name.clone(), value));
            }
            FeatureKind::Sketch(sk) => {
                for (id, e, q) in sketch_expressions(&sk.geometry) {
                    // (Evaluated, and a value its dimension can take: #96, a 0 length would
                    // leave the sketch as it was without a word.)
                    let w = why("Dimension", &e, q, units, &env, &later).or_else(|| {
                        let d = sk.geometry.dimensions.get(id)?;
                        let v = units.eval_vars(&e, q, &env).ok()?;
                        let bad = cadrs_sketch::ops::check_value(d, v).err()?;
                        Some(format!("Dimension {e} = {}: {bad}", units.with_unit(v, q)))
                    });
                    if let Some(w) = w {
                        out.push((f.id, w));
                        break;
                    }
                }
            }
            k => {
                if names.is_empty() && !has_hash(k) {
                    continue;
                }
                let mut k = k.clone();
                let mut first: Option<String> = None;
                slots(&mut k, &mut |s| {
                    if first.is_none() && s.expr.contains('#') {
                        first = why(s.label, s.expr, s.quantity, units, &env, &later);
                    }
                });
                if let Some(w) = first {
                    out.push((f.id, w));
                }
            }
        }
    }
    out
}

/// Whether any of a feature's fields names a variable (cheaply: without cloning a sketch).
fn has_hash(k: &FeatureKind) -> bool {
    match k {
        FeatureKind::Sketch(sk) => sk
            .geometry
            .expressions
            .iter()
            .any(|(_, e)| units::names_variable(e)),
        FeatureKind::Variable(_) => true,
        k => {
            let mut k = k.clone();
            let mut any = false;
            slots(&mut k, &mut |s| any |= s.expr.contains('#'));
            any
        }
    }
}

/// Re-evaluates the variables and every expression that names one, top to bottom, writing the
/// values (P3F.4: a changed `#piston_d` reaches the bore dimension, the depths and the counts).
/// Sketch dimensions that change are set through the sketch's own edit (and solve). Features
/// that fail to evaluate keep their last values ([`check`] reports them). Returns whether
/// anything changed. `base` are the variables defined above the list (the document's Variable
/// Studios', [`crate::variable_studio`]).
pub fn refresh(
    base: &[(String, VarValue)],
    features: &mut [Feature],
    suppressed: &[FeatureId],
    units: &Units,
) -> bool {
    if !features.iter().any(|f| has_hash(&f.kind)) {
        return false;
    }
    let mut changed = false;
    let mut env: Vec<(String, VarValue)> = base.to_vec();
    for f in features.iter_mut() {
        if suppressed.contains(&f.id) {
            continue;
        }
        // IR5.5: suppressed by its variable (with the values just evaluated above it).
        if let Some(rule) = &f.suppress_by
            && rule.suppresses(&env, &[]) == Ok(true)
        {
            continue;
        }
        match &mut f.kind {
            FeatureKind::Variable(v) => {
                let before = (v.value, v.kind);
                if v.problem().is_none() && v.evaluate(units, &env).is_ok() {
                    changed |= before != (v.value, v.kind);
                }
                if v.problem().is_none() {
                    env.push((v.name.clone(), v.var_value()));
                }
            }
            FeatureKind::Sketch(sk) => {
                let g = &mut sk.geometry;
                let mut ops = Vec::new();
                for (id, e, q) in sketch_expressions(g) {
                    let Ok(value) = units.eval_vars(&e, q, &env) else {
                        continue;
                    };
                    if g.dimensions
                        .get(id)
                        .is_some_and(|d| (d.value - value).abs() > 1e-12 && !d.driven)
                    {
                        ops.push(SketchOp::SetDimensionValue { id, value });
                    }
                }
                if !ops.is_empty() {
                    let before = g.clone();
                    if SketchOp::Batch(ops.clone()).apply(g).is_ok() {
                        changed = true;
                    } else {
                        // One value the sketch can't take (#96: [`check`] reports it): the
                        // others still apply, each on its own.
                        *g = before;
                        for op in ops {
                            let before = g.clone();
                            if op.apply(g).is_ok() {
                                changed = true;
                            } else {
                                *g = before;
                            }
                        }
                    }
                }
            }
            k => {
                slots(k, &mut |s| {
                    if s.expr.contains('#')
                        && let Ok(v) = units.eval_vars(s.expr, s.quantity, &env)
                        && (*s.value - v).abs() > 1e-12
                    {
                        *s.value = v;
                        changed = true;
                    }
                });
            }
        }
    }
    changed
}
