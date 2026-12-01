//! The Dome feature's dialog (SolidWorks' Dome; [`cadrs_core::applied::DomeFeature`]), reached
//! through the end of [`crate::direct_edit_ui`]'s hand-on chain (and the surfacing dialogs'
//! checkboxes):
//!
//! - *Faces to dome*: flat faces, one dome on each.
//! - *Height* with the opposite direction arrow: flipped, the dome is sunk into the part (an
//!   indent).
//! - *Elliptical* (a circular face: half an ellipsoid, upright at the rim, instead of a spherical
//!   cap) and *Continuous* (a polygon: the smooth dome with no creases).
//!
//! The toolbar's Dome button starts it with the selected faces.

use bevy::prelude::*;
use cadrs_core::applied::DomeFeature;
use cadrs_core::document::FaceRef;
use cadrs_core::{Feature, FeatureKind};
use cadrs_ui::OptionRow;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;

use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column, list, number};
use crate::parts::PartCache;
use crate::viewport::Pick;

fn face_ref(cache: &PartCache, pick: Pick) -> Option<FaceRef> {
    match crate::applied::entity_of(cache, pick)? {
        cadrs_core::applied::EdgeOrFace::Face(f) => Some(f),
        _ => None,
    }
}

/// A new dome's base name, parameters and first field, from the selected faces.
pub fn initial(
    world: &World,
    kind: AppliedKind,
    picked: &[Pick],
) -> Option<(&'static str, FeatureKind, AppliedField)> {
    if kind != AppliedKind::Dome {
        return None;
    }
    let cache = world.resource::<PartCache>();
    let x = DomeFeature {
        faces: picked.iter().filter_map(|p| face_ref(cache, *p)).collect(),
        ..DomeFeature::default()
    };
    Some(("Dome", FeatureKind::Dome(x), AppliedField::DomeFaces))
}

/// A face picked into the faces field: added, or removed if it is there. False if it isn't a face.
pub fn pick(world: &mut World, kind: &mut FeatureKind, field: AppliedField, pick: Pick) -> bool {
    let (FeatureKind::Dome(x), AppliedField::DomeFaces) = (kind, field) else {
        return false;
    };
    let Some(f) = face_ref(world.resource::<PartCache>(), pick) else {
        return false;
    };
    match x.faces.iter().position(|g| g.face == f.face) {
        Some(i) => {
            x.faces.remove(i);
        }
        None => x.faces.push(f),
    }
    true
}

/// The picked faces, highlighted on the parts before the dome.
pub fn references(kind: &FeatureKind) -> Vec<Pick> {
    match kind {
        FeatureKind::Dome(x) => x.faces.iter().map(|g| Pick::Face(g.part, g.face)).collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// The dialog (called at the end of the applied dialogs' chain)

pub(crate) fn name(kind: &FeatureKind) -> Option<&'static str> {
    matches!(kind, FeatureKind::Dome(_))
        .then_some("dome")
        .or_else(|| crate::sketch3d_ui::name(kind))
}

pub(crate) fn layout(kind: &FeatureKind) -> Option<String> {
    match kind {
        // The flip button's icon shows the direction, so a flip rebuilds the rows.
        FeatureKind::Dome(x) => Some(format!(
            "dome {} {} {}",
            x.reverse, x.elliptical, x.continuous
        )),
        k => crate::sketch3d_ui::layout(k),
    }
}

fn op_name(features: &[Feature], op: cadrs_sketch::OpId) -> String {
    features
        .iter()
        .find(|f| f.id.0 == op)
        .map_or_else(|| tr("model-unknown-part"), |f| f.name.clone())
}

pub(crate) fn items(features: &[Feature], kind: &FeatureKind, role: Role) -> Option<Vec<String>> {
    match (kind, role) {
        (FeatureKind::Dome(x), Role::DomeFaces) => Some(
            x.faces
                .iter()
                .map(|f| tr_with("common-face-of", &[("name", &op_name(features, f.face.op))]))
                .collect(),
        ),
        (k, r) => crate::sketch3d_ui::items(features, k, r),
    }
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    (role == Role::DomeFaces)
        .then_some(AppliedField::DomeFaces)
        .or_else(|| crate::sketch3d_ui::list_field(role))
}

pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) {
    let FeatureKind::Dome(x) = kind else {
        return crate::sketch3d_ui::body(b, t, kind, field, items_of);
    };
    body_column(b, |b| {
        list(
            b,
            t,
            "dome-faces-field",
            &tr("model-dome-faces"),
            Role::DomeFaces,
            items_of(Role::DomeFaces),
            field == AppliedField::DomeFaces,
        );
        number(
            b,
            t,
            "dome-height",
            &tr("model-dome-height"),
            Role::DomeHeight,
            &x.height_expr,
            Some(x.reverse),
        );
        b.spawn(
            OptionRow::new("dome-elliptical", tr("model-dome-elliptical"))
                .checked(x.elliptical)
                .build(t),
        )
        .insert(Tooltip::new(tr("model-dome-elliptical-tip")));
        b.spawn(
            OptionRow::new("dome-continuous", tr("model-dome-continuous"))
                .checked(x.continuous)
                .build(t),
        )
        .insert(Tooltip::new(tr("model-dome-continuous-tip")));
    });
}

// ---------------------------------------------------------------------------------------------
// Keeping it in step and input

pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    match (kind, role) {
        (FeatureKind::Dome(x), Role::DomeHeight) => Some(x.height_expr.clone()),
        (k, r) => crate::sketch3d_ui::number_text(k, r),
    }
}

pub(crate) fn number_label(role: Role) -> Option<&'static str> {
    (role == Role::DomeHeight)
        .then_some("Height")
        .or_else(|| crate::sketch3d_ui::number_label(role))
}

pub(crate) fn set_number(k: &mut FeatureKind, role: Role, v: f64, expr: String) {
    match (k, role) {
        (FeatureKind::Dome(x), Role::DomeHeight) => {
            x.height = v;
            x.height_expr = expr;
        }
        (k, r) => crate::sketch3d_ui::set_number(k, r, v, expr),
    }
}

/// The opposite direction arrow: an indent instead of a dome.
pub(crate) fn flip(k: &mut FeatureKind, role: Role) {
    if let (FeatureKind::Dome(x), Role::Flip) = (k, role) {
        x.reverse = !x.reverse;
    }
}

/// An item's ✕.
pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) {
    match (k, role) {
        (FeatureKind::Dome(x), Role::DomeFaces) => {
            if i < x.faces.len() {
                x.faces.remove(i);
            }
        }
        (k, r) => crate::sketch3d_ui::remove(k, r, i),
    }
}

pub(crate) fn is_checkbox(name: &str) -> bool {
    matches!(
        name,
        "dome-elliptical-checkbox" | "dome-continuous-checkbox"
    )
}

pub(crate) fn checkbox(k: &mut FeatureKind, name: &str, on: bool) -> Option<&'static str> {
    let FeatureKind::Dome(x) = k else {
        return None;
    };
    Some(match name {
        "dome-elliptical-checkbox" => {
            x.elliptical = on;
            "Elliptical"
        }
        "dome-continuous-checkbox" => {
            x.continuous = on;
            "Continuous"
        }
        _ => return None,
    })
}
