//! The 3D sketch's dialog ([`cadrs_core::sketch3d`]), reached through the end of
//! [`crate::dome_ui`]'s hand-on chain:
//!
//! - *Points*: part vertices, sketch points and the origin picked in the view, or a point typed
//!   in *X*, *Y*, *Z* and added with *Add point*.
//! - *Line*, *Arc* and *Spline* make the points a curve (lines between each two in turn; an arc
//!   through start, middle and end; a spline through them all) and clear them.
//! - *Curves*: the sketch's curves, each with its ✕.
//!
//! The points are fixed (no 3D constraints). The sketch is a curve feature: a sweep's path, a
//! Frame's, as a Helix is.

use bevy::prelude::*;
use cadrs_core::sketch3d::{Make, Sketch3dFeature};
use cadrs_core::{Feature, FeatureKind};
use cadrs_ui::i18n::tr;
use cadrs_ui::prelude::*;

use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column, list, number};
use crate::parts::PartCache;
use crate::viewport::Pick;

/// A new 3D sketch's base name, parameters and first field.
pub fn initial(
    _world: &World,
    kind: AppliedKind,
    _picked: &[Pick],
) -> Option<(&'static str, FeatureKind, AppliedField)> {
    (kind == AppliedKind::Sketch3d).then(|| {
        (
            "3D sketch",
            FeatureKind::Sketch3d(Sketch3dFeature::default()),
            AppliedField::Sketch3dPoints,
        )
    })
}

/// Where a pick is in model space: a part's vertex, a sketch point, the origin.
fn point_of(world: &World, pick: Pick) -> Option<[f64; 3]> {
    let cache = world.resource::<PartCache>();
    match pick {
        Pick::Origin => Some([0.0; 3]),
        Pick::Vertex(part, v) => cache
            .part(part)
            .and_then(|p| p.solid.vertex(&v))
            .map(|v| v.point),
        Pick::SketchPoint(s, p) => {
            let doc = world.get_resource::<crate::ActiveDocument>()?;
            let el = doc.active_element()?;
            let sk = el.feature(s)?.sketch()?;
            Some(sk.plane?.frame().to_world(sk.geometry.points.get(p)?.pos))
        }
        _ => None,
    }
}

/// A point picked into the Points field: added at the end. False if it isn't a point.
pub fn pick(world: &mut World, kind: &mut FeatureKind, field: AppliedField, pick: Pick) -> bool {
    let (FeatureKind::Sketch3d(x), AppliedField::Sketch3dPoints) = (kind, field) else {
        return false;
    };
    let Some(p) = point_of(world, pick) else {
        return false;
    };
    x.pending.push(p);
    true
}

// ---------------------------------------------------------------------------------------------
// The dialog (called at the end of the applied dialogs' chain)

pub(crate) fn name(kind: &FeatureKind) -> Option<&'static str> {
    matches!(kind, FeatureKind::Sketch3d(_))
        .then_some("sketch-3d")
        .or_else(|| crate::wrap_ui::name(kind))
}

pub(crate) fn layout(kind: &FeatureKind) -> Option<String> {
    match kind {
        FeatureKind::Sketch3d(x) => {
            Some(format!("sketch-3d {} {}", x.curves.len(), x.pending.len()))
        }
        k => crate::wrap_ui::layout(k),
    }
}

fn fmt(p: &[f64; 3]) -> String {
    let n = |v: f64| {
        let s = format!("{v:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    format!("({}, {}, {})", n(p[0]), n(p[1]), n(p[2]))
}

pub(crate) fn items(features: &[Feature], kind: &FeatureKind, role: Role) -> Option<Vec<String>> {
    let FeatureKind::Sketch3d(x) = kind else {
        return crate::wrap_ui::items(features, kind, role);
    };
    match role {
        Role::Sketch3dPoints => Some(x.pending.iter().map(fmt).collect()),
        Role::Sketch3dCurves => Some(
            x.curves
                .iter()
                .map(|c| {
                    let pts = c.points();
                    let ends = match (pts.first(), pts.last()) {
                        (Some(a), Some(b)) if pts.len() > 1 => format!("{} → {}", fmt(a), fmt(b)),
                        (Some(a), _) => fmt(a),
                        _ => String::new(),
                    };
                    format!("{} {ends}", tr(curve_key(c.label())))
                })
                .collect(),
        ),
        _ => None,
    }
}

fn curve_key(label: &str) -> &'static str {
    match label {
        "Line" => "model-sketch-3d-line",
        "Arc" => "model-sketch-3d-arc",
        "Circle" => "model-sketch-3d-circle",
        "Spline" => "model-sketch-3d-spline",
        _ => "model-sketch-3d-bspline",
    }
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    matches!(role, Role::Sketch3dPoints | Role::Sketch3dCurves)
        .then_some(AppliedField::Sketch3dPoints)
        .or_else(|| crate::wrap_ui::list_field(role))
}

pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) {
    let FeatureKind::Sketch3d(x) = kind else {
        return crate::wrap_ui::body(b, t, kind, field, items_of);
    };
    body_column(b, |b| {
        list(
            b,
            t,
            "sketch-3d-points-field",
            &tr("model-sketch-3d-points"),
            Role::Sketch3dPoints,
            items_of(Role::Sketch3dPoints),
            field == AppliedField::Sketch3dPoints,
        );
        for (i, (name, role)) in [
            ("sketch-3d-x", Role::Sketch3dX),
            ("sketch-3d-y", Role::Sketch3dY),
            ("sketch-3d-z", Role::Sketch3dZ),
        ]
        .into_iter()
        .enumerate()
        {
            let label = ["X", "Y", "Z"][i];
            number(b, t, name, label, role, &mm(x.entry[i]), None);
        }
        let button = |b: &mut ChildSpawner, role: Role, name: &'static str, key: &str| {
            b.spawn((
                role,
                cadrs_ui::Button::new(name)
                    .label(tr(key))
                    .outline()
                    .small()
                    .width(Val::Percent(100.0))
                    .build(t),
            ));
        };
        button(
            b,
            Role::Sketch3dAdd,
            "sketch-3d-add-point",
            "model-sketch-3d-add-point",
        );
        b.spawn(Node {
            flex_direction: FlexDirection::Row,
            column_gap: Val::Px(4.0),
            width: Val::Percent(100.0),
            ..default()
        })
        .with_children(|r| {
            for (k, name, key) in [
                (0u8, "sketch-3d-make-line", "model-sketch-3d-line"),
                (1, "sketch-3d-make-arc", "model-sketch-3d-arc"),
                (2, "sketch-3d-make-spline", "model-sketch-3d-spline"),
            ] {
                r.spawn((
                    Role::Sketch3dMake(k),
                    cadrs_ui::Button::new(name)
                        .label(tr(key))
                        .outline()
                        .small()
                        .build(t),
                ));
            }
        });
        list(
            b,
            t,
            "sketch-3d-curves-field",
            &tr("model-sketch-3d-curves"),
            Role::Sketch3dCurves,
            items_of(Role::Sketch3dCurves),
            false,
        );
    });
}

fn mm(v: f64) -> String {
    let s = format!("{v:.4}");
    format!("{} mm", s.trim_end_matches('0').trim_end_matches('.'))
}

// ---------------------------------------------------------------------------------------------
// Keeping it in step and input

fn axis(role: Role) -> Option<usize> {
    match role {
        Role::Sketch3dX => Some(0),
        Role::Sketch3dY => Some(1),
        Role::Sketch3dZ => Some(2),
        _ => None,
    }
}

pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    match (kind, axis(role)) {
        (FeatureKind::Sketch3d(x), Some(i)) => Some(mm(x.entry[i])),
        (k, _) => crate::wrap_ui::number_text(k, role),
    }
}

/// The coordinates: any sign.
pub(crate) fn is_signed(role: Role) -> bool {
    axis(role).is_some()
}

pub(crate) fn number_label(role: Role) -> Option<&'static str> {
    axis(role)
        .map(|i| ["X", "Y", "Z"][i])
        .or_else(|| crate::wrap_ui::number_label(role))
}

pub(crate) fn set_number(k: &mut FeatureKind, role: Role, v: f64, expr: String) {
    match (k, axis(role)) {
        (FeatureKind::Sketch3d(x), Some(i)) => x.entry[i] = v,
        (k, _) => crate::wrap_ui::set_number(k, role, v, expr),
    }
}

/// An item's ✕: a point or a curve.
pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) {
    let FeatureKind::Sketch3d(x) = k else {
        return crate::wrap_ui::remove(k, role, i);
    };
    match role {
        Role::Sketch3dPoints if i < x.pending.len() => {
            x.pending.remove(i);
        }
        Role::Sketch3dCurves if i < x.curves.len() => {
            x.curves.remove(i);
        }
        _ => {}
    }
}

/// The Add point and Line / Arc / Spline buttons; the change's undo label, or why nothing
/// changed.
pub(crate) fn button(k: &mut FeatureKind, role: Role) -> Result<&'static str, &'static str> {
    let FeatureKind::Sketch3d(x) = k else {
        return Err("");
    };
    match role {
        Role::Sketch3dAdd => {
            x.pending.push(x.entry);
            Ok("Add point")
        }
        Role::Sketch3dMake(i) => {
            let how = [Make::Lines, Make::Arc, Make::Spline][usize::from(i).min(2)];
            x.make(how)?;
            Ok(match how {
                Make::Lines => "Add line",
                Make::Arc => "Add arc",
                Make::Spline => "Add spline",
            })
        }
        _ => Err(""),
    }
}
