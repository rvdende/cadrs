//! The 3D sketch's dialog ([`cadrs_core::sketch3d`]), reached through the end of
//! [`crate::dome_ui`]'s hand-on chain: its name, ✓ and ✕, and a line saying how to draw. The
//! sketch itself is drawn and edited in the view ([`crate::sketch3d_mode`]).
//!
//! The sketch is a curve feature: a sweep's path, a Frame's, as a Helix is.

use bevy::prelude::*;
use cadrs_core::sketch3d::Sketch3dFeature;
use cadrs_core::{Feature, FeatureKind};
use cadrs_ui::i18n::tr;
use cadrs_ui::prelude::*;

use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column};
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
            // (Drawn in the view, its loops are filled.)
            FeatureKind::Sketch3d(Sketch3dFeature {
                surfaces: true,
                ..Default::default()
            }),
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
        FeatureKind::Sketch3d(_) => Some("sketch-3d".into()),
        k => crate::wrap_ui::layout(k),
    }
}

pub(crate) fn items(features: &[Feature], kind: &FeatureKind, role: Role) -> Option<Vec<String>> {
    crate::wrap_ui::items(features, kind, role)
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    crate::wrap_ui::list_field(role)
}

pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) {
    if !matches!(kind, FeatureKind::Sketch3d(_)) {
        return crate::wrap_ui::body(b, t, kind, field, items_of);
    }
    body_column(b, |b| {
        b.spawn((
            Name::new("sketch-3d-hint"),
            Node {
                width: Val::Percent(100.0),
                ..default()
            },
            t.text(
                tr("model-sketch-3d-hint"),
                t.font_sm,
                bevy::text::FontWeight::NORMAL,
                t.muted_foreground,
            ),
        ));
    });
}

pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    crate::wrap_ui::number_text(kind, role)
}

pub(crate) fn number_label(role: Role) -> Option<&'static str> {
    crate::wrap_ui::number_label(role)
}

pub(crate) fn set_number(k: &mut FeatureKind, role: Role, v: f64, expr: String) {
    crate::wrap_ui::set_number(k, role, v, expr)
}

pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) {
    crate::wrap_ui::remove(k, role, i)
}
