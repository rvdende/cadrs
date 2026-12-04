//! The Rib feature's dialog (`cadrs_core::rib`), in the applied-feature dialogs' chain between
//! [`crate::thread_ui`] and [`crate::frame_ui`]:
//!
//! - *Sketch curves*: the lines and arcs the rib runs along (a sketch picked in the list takes
//!   all of its own).
//! - *Parts*: the parts it runs up to and is added to; none, every part.
//! - **Thickness**, and the direction, **Normal to sketch plane** or **Parallel to sketch
//!   plane**, with its flip (the side it runs to when both meet a part).
//! - **Extend to part** (a line's ends run on to the part), **Merge with part**.
//!
//! The toolbar's Rib button starts it with the selected sketch or curves.

use bevy::prelude::*;
use cadrs_core::rib::{RibDirection, RibFeature};
use cadrs_core::{Feature, FeatureId, FeatureKind};
use cadrs_sketch::{CurveId, CurveKind};
use cadrs_ui::OptionRow;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;

use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column, index_of, list, number, opts, select_row};
use crate::parts::PartCache;
use crate::viewport::Pick;

fn features_of(world: &World) -> Vec<Feature> {
    world
        .get_resource::<crate::ActiveDocument>()
        .and_then(|d| d.active_element())
        .map(|e| e.features().to_vec())
        .unwrap_or_default()
}

/// A sketch's own lines and arcs (its construction curves left out).
fn sketch_curves(features: &[Feature], sketch: FeatureId) -> Vec<(FeatureId, CurveId)> {
    let Some(sk) = features
        .iter()
        .find(|f| f.id == sketch)
        .and_then(|f| f.sketch())
    else {
        return Vec::new();
    };
    sk.geometry
        .curves
        .iter()
        .filter(|(_, c)| {
            !c.construction && matches!(c.kind, CurveKind::Line { .. } | CurveKind::Arc { .. })
        })
        .map(|(id, _)| (sketch, id))
        .collect()
}

/// The curves a pick names: a sketch curve, or a whole sketch's.
fn curves_of(features: &[Feature], pick: Pick) -> Vec<(FeatureId, CurveId)> {
    match pick {
        Pick::SketchCurve(s, c) => vec![(s, c)],
        Pick::Feature(s) => sketch_curves(features, s),
        _ => Vec::new(),
    }
}

/// A new feature's base name, parameters and first field, from the selection.
pub fn initial(
    world: &World,
    kind: AppliedKind,
    picked: &[Pick],
) -> Option<(&'static str, FeatureKind, AppliedField)> {
    if kind != AppliedKind::Rib {
        return None;
    }
    let features = features_of(world);
    let mut x = RibFeature::default();
    for p in picked {
        for c in curves_of(&features, *p) {
            if !x.curves.contains(&c) {
                x.curves.push(c);
            }
        }
    }
    let units = world.resource::<crate::WorkspaceUnits>().0;
    x.thickness_expr = units.with_unit(x.thickness, cadrs_sketch::units::Quantity::Length);
    let field = if x.curves.is_empty() {
        AppliedField::RibCurves
    } else {
        AppliedField::RibParts
    };
    Some(("Rib", FeatureKind::Rib(x), field))
}

/// A pick into the curves or the parts. Returns false if it doesn't fit.
pub fn pick(world: &mut World, kind: &mut FeatureKind, field: AppliedField, pick: Pick) -> bool {
    let FeatureKind::Rib(x) = kind else {
        return false;
    };
    match field {
        AppliedField::RibCurves => {
            let picked = curves_of(&features_of(world), pick);
            if picked.is_empty() {
                return false;
            }
            // A curve already there (or a sketch whose curves all are) is taken off.
            if picked.iter().all(|c| x.curves.contains(c)) {
                x.curves.retain(|c| !picked.contains(c));
            } else {
                for c in picked {
                    if !x.curves.contains(&c) {
                        x.curves.push(c);
                    }
                }
            }
            true
        }
        AppliedField::RibParts => {
            let Some(p) = pick.part() else {
                return false;
            };
            match x.parts.iter().position(|q| *q == p) {
                Some(i) => {
                    x.parts.remove(i);
                }
                None => x.parts.push(p),
            }
            true
        }
        _ => false,
    }
}

/// The curves and parts, shown selected in the view while the dialog is open.
pub fn references(kind: &FeatureKind, _cache: &PartCache) -> Vec<Pick> {
    let FeatureKind::Rib(x) = kind else {
        return Vec::new();
    };
    x.curves
        .iter()
        .map(|(s, c)| Pick::SketchCurve(*s, *c))
        .chain(x.parts.iter().map(|p| Pick::Part(*p)))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// The dialog

pub(crate) fn name(kind: &FeatureKind) -> Option<&'static str> {
    match kind {
        FeatureKind::Rib(_) => Some("rib"),
        k => crate::frame_ui::name(k),
    }
}

pub(crate) fn layout(kind: &FeatureKind) -> Option<String> {
    match kind {
        FeatureKind::Rib(x) => Some(format!("rib {:?}", x.direction)),
        k => crate::frame_ui::layout(k),
    }
}

fn name_of(features: &[Feature], id: FeatureId) -> String {
    features
        .iter()
        .find(|f| f.id == id)
        .map_or_else(|| tr("model-unknown-part"), |f| f.name.clone())
}

pub(crate) fn items(
    features: &[Feature],
    cache: &PartCache,
    kind: &FeatureKind,
    role: Role,
) -> Option<Vec<String>> {
    match (kind, role) {
        (FeatureKind::Rib(x), Role::RibCurves) => Some(
            x.curves
                .iter()
                .map(|(s, _)| tr_with("common-curve-of", &[("name", &name_of(features, *s))]))
                .collect(),
        ),
        (FeatureKind::Rib(x), Role::RibParts) => Some(
            x.parts
                .iter()
                .map(|p| {
                    cache
                        .parts
                        .iter()
                        .find(|q| q.id == *p)
                        .map(|q| cadrs_core::parts::display_name(q, &cache.props).to_string())
                        .unwrap_or_else(|| tr("model-unknown-part"))
                })
                .collect(),
        ),
        (k, r) => crate::frame_ui::items(features, cache, k, r),
    }
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    match role {
        Role::RibCurves => Some(AppliedField::RibCurves),
        Role::RibParts => Some(AppliedField::RibParts),
        r => crate::frame_ui::list_field(r),
    }
}

fn direction_text(d: RibDirection) -> String {
    tr(match d {
        RibDirection::Normal => "model-rib-normal",
        RibDirection::Parallel => "model-rib-parallel",
    })
}

pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) {
    let FeatureKind::Rib(x) = kind else {
        crate::frame_ui::body(b, t, kind, field, items_of);
        return;
    };
    body_column(b, |b| {
        list(
            b,
            t,
            "rib-curves-field",
            &tr("model-rib-curves"),
            Role::RibCurves,
            items_of(Role::RibCurves),
            field == AppliedField::RibCurves,
        );
        list(
            b,
            t,
            "rib-parts-field",
            &tr("model-rib-parts"),
            Role::RibParts,
            items_of(Role::RibParts),
            field == AppliedField::RibParts,
        );
        number(
            b,
            t,
            "rib-thickness",
            &tr("common-thickness"),
            Role::RibThickness,
            &x.thickness_expr,
            None,
        );
        let directions = opts(&RibDirection::ALL, direction_text, |_| true);
        select_row(
            b,
            t,
            "rib-direction",
            &tr("common-direction"),
            Role::RibDirection,
            &directions,
            index_of(&RibDirection::ALL, &x.direction),
            Some(x.flip),
        );
        b.spawn(
            OptionRow::new("rib-extend", tr("model-rib-extend"))
                .checked(x.extend)
                .build(t),
        );
        b.spawn(
            OptionRow::new("rib-merge", tr("model-rib-merge"))
                .checked(x.merge)
                .build(t),
        );
    });
}

// ---------------------------------------------------------------------------------------------
// Keeping it in step and input

pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    match (kind, role) {
        (FeatureKind::Rib(x), Role::RibThickness) => Some(x.thickness_expr.clone()),
        (k, r) => crate::frame_ui::number_text(k, r),
    }
}

pub(crate) fn select_index(kind: &FeatureKind, role: Role) -> Option<usize> {
    match (kind, role) {
        (FeatureKind::Rib(x), Role::RibDirection) => {
            Some(index_of(&RibDirection::ALL, &x.direction))
        }
        (FeatureKind::Rib(_), _) => None,
        (k, r) => crate::frame_ui::select_index(k, r),
    }
}

pub(crate) fn select(k: &mut FeatureKind, role: Role, i: usize) {
    match (k, role) {
        (FeatureKind::Rib(x), Role::RibDirection) => {
            x.direction = RibDirection::ALL[i.min(RibDirection::ALL.len() - 1)]
        }
        (FeatureKind::Rib(_), _) => {}
        (k, r) => crate::frame_ui::select(k, r, i),
    }
}

pub(crate) fn tab(k: &mut FeatureKind, role: Role, i: usize) {
    crate::frame_ui::tab(k, role, i)
}

pub(crate) fn is_checkbox(name: &str) -> bool {
    name == "rib-extend-checkbox"
        || name == "rib-merge-checkbox"
        || crate::frame_ui::is_checkbox(name)
}

pub(crate) fn checkbox(k: &mut FeatureKind, name: &str, on: bool) -> Option<&'static str> {
    match (k, name) {
        (FeatureKind::Rib(x), "rib-extend-checkbox") => {
            x.extend = on;
            Some("Extend to part")
        }
        (FeatureKind::Rib(x), "rib-merge-checkbox") => {
            x.merge = on;
            Some("Merge with part")
        }
        (k, n) => crate::frame_ui::checkbox(k, n, on),
    }
}

pub(crate) fn is_signed(role: Role) -> bool {
    crate::frame_ui::is_signed(role)
}

pub(crate) fn is_plain(role: Role) -> bool {
    crate::frame_ui::is_plain(role)
}

pub(crate) fn is_angle(role: Role) -> bool {
    crate::frame_ui::is_angle(role)
}

pub(crate) fn number_label(role: Role) -> Option<&'static str> {
    match role {
        Role::RibThickness => Some("Thickness"),
        r => crate::frame_ui::number_label(r),
    }
}

pub(crate) fn set_number(k: &mut FeatureKind, role: Role, v: f64, expr: String) {
    match (k, role) {
        (FeatureKind::Rib(x), Role::RibThickness) => {
            x.thickness = v;
            x.thickness_expr = expr;
        }
        (k, r) => crate::frame_ui::set_number(k, r, v, expr),
    }
}

pub(crate) fn flip(k: &mut FeatureKind, role: Role) {
    match (k, role) {
        (FeatureKind::Rib(x), Role::Flip) => x.flip = !x.flip,
        (k, r) => crate::frame_ui::flip(k, r),
    }
}

/// An item's ✕.
pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) {
    match (k, role) {
        (FeatureKind::Rib(x), Role::RibCurves) => {
            if i < x.curves.len() {
                x.curves.remove(i);
            }
        }
        (FeatureKind::Rib(x), Role::RibParts) => {
            if i < x.parts.len() {
                x.parts.remove(i);
            }
        }
        (k, r) => crate::frame_ui::remove(k, r, i),
    }
}
