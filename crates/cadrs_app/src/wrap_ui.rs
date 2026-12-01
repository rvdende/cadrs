//! The Wrap feature's dialog (SolidWorks' Wrap; [`cadrs_core::wrap`]), reached through the end
//! of [`crate::sketch3d_ui`]'s hand-on chain (its tab through [`crate::flat_ui`]'s):
//!
//! - *Emboss* | *Deboss* | *Scribe*.
//! - *Sketch regions to wrap*: regions (or whole sketches) of a sketch on a plane parallel to the
//!   face (to a cylinder's axis).
//! - *Face to wrap onto*: a cylindrical or flat face.
//! - *Depth* (not for Scribe).
//!
//! The toolbar's Wrap button starts it with the selection (regions, sketches and a face).

use bevy::prelude::*;
use cadrs_core::document::{FaceRef, RegionRef};
use cadrs_core::wrap::{WrapFeature, WrapKind};
use cadrs_core::{Feature, FeatureId, FeatureKind};
use cadrs_ui::TabStrip;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;

use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column, list, number};
use crate::parts::PartCache;
use crate::viewport::Pick;

fn region_of(cache: &PartCache, sketch: FeatureId, index: u32) -> Option<RegionRef> {
    let r = cache
        .sketch_regions(sketch)?
        .regions
        .get(index as usize)?
        .clone();
    Some(RegionRef::new(sketch, &r))
}

fn face_ref(cache: &PartCache, pick: Pick) -> Option<FaceRef> {
    match crate::applied::entity_of(cache, pick)? {
        cadrs_core::applied::EdgeOrFace::Face(f) => Some(f),
        _ => None,
    }
}

fn is_sketch(world: &World, f: FeatureId) -> bool {
    world
        .get_resource::<crate::ActiveDocument>()
        .and_then(|d| d.active_element())
        .and_then(|e| e.feature(f))
        .is_some_and(|f| f.sketch().is_some())
}

/// A new wrap's base name, parameters and first field, from the selection.
pub fn initial(
    world: &World,
    kind: AppliedKind,
    picked: &[Pick],
) -> Option<(&'static str, FeatureKind, AppliedField)> {
    if kind != AppliedKind::Wrap {
        return None;
    }
    let cache = world.resource::<PartCache>();
    let mut x = WrapFeature::default();
    for p in picked {
        match *p {
            Pick::Region(s, i) => x.regions.extend(region_of(cache, s, i)),
            Pick::Feature(f) if is_sketch(world, f) => x.sketches.push(f),
            p => {
                if x.face.is_none() {
                    x.face = face_ref(cache, p);
                }
            }
        }
    }
    let field = if x.regions.is_empty() && x.sketches.is_empty() {
        AppliedField::WrapRegions
    } else {
        AppliedField::WrapFace
    };
    Some(("Wrap", FeatureKind::Wrap(x), field))
}

/// A pick into the regions or face field. False if it doesn't fit.
pub fn pick(world: &mut World, kind: &mut FeatureKind, field: AppliedField, pick: Pick) -> bool {
    let FeatureKind::Wrap(x) = kind else {
        return false;
    };
    let sketch = matches!(pick, Pick::Feature(f) if is_sketch(world, f));
    let cache = world.resource::<PartCache>();
    match (field, pick) {
        (AppliedField::WrapRegions, Pick::Region(s, i)) => {
            let Some(r) = region_of(cache, s, i) else {
                return false;
            };
            match x
                .regions
                .iter()
                .position(|y| y.sketch == r.sketch && y.curves == r.curves)
            {
                Some(k) => {
                    x.regions.remove(k);
                }
                None => x.regions.push(r),
            }
        }
        (AppliedField::WrapRegions, Pick::Feature(f)) if sketch => {
            match x.sketches.iter().position(|s| *s == f) {
                Some(k) => {
                    x.sketches.remove(k);
                }
                None => x.sketches.push(f),
            }
        }
        (AppliedField::WrapFace, p) => {
            let Some(f) = face_ref(cache, p) else {
                return false;
            };
            x.face = if x.face.as_ref().is_some_and(|g| g.face == f.face) {
                None
            } else {
                Some(f)
            };
        }
        _ => return false,
    }
    true
}

/// The picked face, highlighted on the part before the wrap.
pub fn references(kind: &FeatureKind) -> Vec<Pick> {
    match kind {
        FeatureKind::Wrap(x) => x.face.iter().map(|g| Pick::Face(g.part, g.face)).collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------------
// The dialog (called at the end of the applied dialogs' chain)

pub(crate) fn name(kind: &FeatureKind) -> Option<&'static str> {
    matches!(kind, FeatureKind::Wrap(_)).then_some("wrap")
}

pub(crate) fn layout(kind: &FeatureKind) -> Option<String> {
    match kind {
        FeatureKind::Wrap(x) => Some(format!("wrap {:?}", x.kind)),
        _ => None,
    }
}

fn name_of(features: &[Feature], id: FeatureId) -> String {
    features
        .iter()
        .find(|f| f.id == id)
        .map_or_else(|| tr("model-unknown-sketch"), |f| f.name.clone())
}

pub(crate) fn items(features: &[Feature], kind: &FeatureKind, role: Role) -> Option<Vec<String>> {
    let FeatureKind::Wrap(x) = kind else {
        return None;
    };
    match role {
        Role::WrapRegions => {
            let mut v: Vec<String> = x
                .regions
                .iter()
                .map(|r| tr_with("common-face-of", &[("name", &name_of(features, r.sketch))]))
                .collect();
            v.extend(x.sketches.iter().map(|s| name_of(features, *s)));
            Some(v)
        }
        Role::WrapFace => Some(
            x.face
                .iter()
                .map(|f| {
                    let name = features
                        .iter()
                        .find(|g| g.id.0 == f.face.op)
                        .map_or_else(|| tr("model-unknown-part"), |g| g.name.clone());
                    tr_with("common-face-of", &[("name", &name)])
                })
                .collect(),
        ),
        _ => None,
    }
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    match role {
        Role::WrapRegions => Some(AppliedField::WrapRegions),
        Role::WrapFace => Some(AppliedField::WrapFace),
        _ => None,
    }
}

pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) {
    let FeatureKind::Wrap(x) = kind else {
        return;
    };
    b.spawn((
        Role::OpTab,
        TabStrip::new("wrap-type")
            .compact()
            .tab(tr("model-wrap-emboss"))
            .tab(tr("model-wrap-deboss"))
            .tab(tr("model-wrap-scribe"))
            .selected(WrapKind::ALL.iter().position(|k| *k == x.kind).unwrap_or(0))
            .build(t),
    ));
    body_column(b, |b| {
        list(
            b,
            t,
            "wrap-regions-field",
            &tr("model-wrap-regions"),
            Role::WrapRegions,
            items_of(Role::WrapRegions),
            field == AppliedField::WrapRegions,
        );
        list(
            b,
            t,
            "wrap-face-field",
            &tr("model-wrap-face"),
            Role::WrapFace,
            items_of(Role::WrapFace),
            field == AppliedField::WrapFace,
        );
        if x.kind != WrapKind::Scribe {
            number(
                b,
                t,
                "wrap-depth",
                &tr("model-wrap-depth"),
                Role::WrapDepth,
                &x.depth_expr,
                None,
            );
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Keeping it in step and input

pub(crate) fn tab(k: &mut FeatureKind, role: Role, i: usize) {
    if let (FeatureKind::Wrap(x), Role::OpTab) = (k, role) {
        x.kind = WrapKind::ALL[i.min(2)];
    }
}

pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    match (kind, role) {
        (FeatureKind::Wrap(x), Role::WrapDepth) => Some(x.depth_expr.clone()),
        _ => None,
    }
}

pub(crate) fn number_label(role: Role) -> Option<&'static str> {
    (role == Role::WrapDepth).then_some("Depth")
}

pub(crate) fn set_number(k: &mut FeatureKind, role: Role, v: f64, expr: String) {
    if let (FeatureKind::Wrap(x), Role::WrapDepth) = (k, role) {
        x.depth = v;
        x.depth_expr = expr;
    }
}

/// An item's ✕.
pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) {
    let FeatureKind::Wrap(x) = k else {
        return;
    };
    match role {
        Role::WrapRegions => {
            if i < x.regions.len() {
                x.regions.remove(i);
            } else if i - x.regions.len() < x.sketches.len() {
                x.sketches.remove(i - x.regions.len());
            }
        }
        Role::WrapFace => x.face = None,
        _ => {}
    }
}
