//! The **Publish geometry** dialog (issue #456; the feature is
//! `cadrs_core::publish::PublishFeature`), one of the applied-feature dialogs, reached through
//! [`crate::surfacing_ui`]'s hand-on chain:
//!
//! - *Published name*: the package's (and its part's) name.
//! - *Surfaces and faces*, *Bodies*, *Curves and edges*, *Sketches*, *Mate connectors*: what
//!   goes in the package. Whichever list is active, a pick lands in the list for what it is (an
//!   edge in *Curves and edges*, a sketch or one of its curves in *Sketches*, a mate connector
//!   in *Mate connectors*); a face goes in *Surfaces and faces*, or its whole part in *Bodies*
//!   when that list is the active one. Parts picked in the Parts list go in *Bodies*.
//!
//! The toolbar's Publish geometry button inserts "Publish geometry N" with the selection.
//!
//! Names: `publish-geometry-dialog`, `publish-name` (its text: `publish-name-field`),
//! `publish-faces-field`,
//! `publish-parts-field`, `publish-edges-field`, `publish-sketches-field`,
//! `publish-connectors-field`.

use bevy::prelude::*;
use cadrs_core::publish::PublishFeature;
use cadrs_core::{Feature, FeatureId, FeatureKind, PartId};
use cadrs_ui::NumberField;
use cadrs_ui::i18n::{tr, tr_with};
use cadrs_ui::prelude::*;

use crate::ActiveDocument;
use crate::applied::{AppliedField, AppliedKind};
use crate::applied_dialog::{Role, body_column, list};
use crate::parts::PartCache;
use crate::viewport::Pick;

/// The lists, in the dialog's order: role, field, name, placeholder.
const LISTS: [(Role, AppliedField, &str, &str); 5] = [
    (
        Role::PublishFaces,
        AppliedField::PublishFaces,
        "publish-faces-field",
        "model-publish-faces",
    ),
    (
        Role::PublishParts,
        AppliedField::PublishParts,
        "publish-parts-field",
        "model-publish-parts",
    ),
    (
        Role::PublishEdges,
        AppliedField::PublishEdges,
        "publish-edges-field",
        "model-publish-edges",
    ),
    (
        Role::PublishSketches,
        AppliedField::PublishSketches,
        "publish-sketches-field",
        "model-publish-sketches",
    ),
    (
        Role::PublishConnectors,
        AppliedField::PublishConnectors,
        "publish-connectors-field",
        "model-publish-connectors",
    ),
];

/// Whether `f` is one of the dialog's fields.
pub fn is_field(f: AppliedField) -> bool {
    LISTS.iter().any(|(_, g, _, _)| *g == f)
}

fn toggle<T: PartialEq>(list: &mut Vec<T>, x: T) {
    if let Some(i) = list.iter().position(|y| *y == x) {
        list.remove(i);
    } else {
        list.push(x);
    }
}

fn kind_of(features: &[Feature], f: FeatureId) -> Option<&FeatureKind> {
    features.iter().find(|x| x.id == f).map(|x| &x.kind)
}

/// Puts `pick` in its list (or takes it out); false if it doesn't fit any.
fn route(
    features: &[Feature],
    cache: &PartCache,
    x: &mut PublishFeature,
    field: AppliedField,
    pick: Pick,
) -> bool {
    match pick {
        Pick::Face(part, _) if field == AppliedField::PublishParts => toggle(&mut x.parts, part),
        Pick::Face(..) => {
            let Some(cadrs_core::applied::EdgeOrFace::Face(f)) =
                crate::applied::entity_of(cache, pick)
            else {
                return false;
            };
            match x.faces.iter().position(|g| g.face == f.face) {
                Some(i) => {
                    x.faces.remove(i);
                }
                None => x.faces.push(f),
            }
        }
        Pick::Part(p) => toggle(&mut x.parts, p),
        Pick::Edge(..) => {
            let Some(cadrs_core::applied::EdgeOrFace::Edge(e)) =
                crate::applied::entity_of(cache, pick)
            else {
                return false;
            };
            match x.edges.iter().position(|g| g.edge == e.edge) {
                Some(i) => {
                    x.edges.remove(i);
                }
                None => x.edges.push(e),
            }
        }
        Pick::SketchCurve(s, _) | Pick::SketchPoint(s, _) | Pick::Region(s, _) => {
            toggle(&mut x.sketches, s)
        }
        Pick::Feature(f) => match kind_of(features, f) {
            Some(FeatureKind::Sketch(_)) => toggle(&mut x.sketches, f),
            Some(FeatureKind::MateConnector(_)) => toggle(&mut x.connectors, f),
            _ => return false,
        },
        _ => return false,
    }
    true
}

fn features(world: &World) -> Option<Vec<Feature>> {
    Some(
        world
            .get_resource::<ActiveDocument>()?
            .active_element()?
            .features()
            .to_vec(),
    )
}

/// A new Publish geometry's base name, parameters and first field, from the selection.
pub fn initial(
    world: &World,
    kind: AppliedKind,
    picked: &[Pick],
) -> Option<(&'static str, FeatureKind, AppliedField)> {
    if kind != AppliedKind::Publish {
        return None;
    }
    let features = features(world)?;
    let cache = world.resource::<PartCache>();
    let mut x = PublishFeature::default();
    for p in picked {
        route(&features, cache, &mut x, AppliedField::PublishFaces, *p);
    }
    Some((
        "Publish geometry",
        FeatureKind::Publish(x),
        AppliedField::PublishFaces,
    ))
}

/// A pick into the dialog's lists. Returns false if it doesn't fit.
pub fn pick(world: &mut World, kind: &mut FeatureKind, field: AppliedField, pick: Pick) -> bool {
    let FeatureKind::Publish(x) = kind else {
        return false;
    };
    if !is_field(field) {
        return false;
    }
    let Some(features) = features(world) else {
        return false;
    };
    let cache = world.resource::<PartCache>();
    route(&features, cache, x, field, pick)
}

/// The picks the viewport takes while a list is active: anything a package can hold (a face
/// picks its whole part while *Bodies* is active).
pub fn filter(field: AppliedField, none: crate::parts::PickFilter) -> crate::parts::PickFilter {
    crate::parts::PickFilter {
        faces: true,
        edges: field != AppliedField::PublishParts,
        sketch_curves: true,
        regions: true,
        connectors: true,
        whole_parts: field == AppliedField::PublishParts,
        ..none
    }
}

/// What the lists refer to, shown selected in the view while the dialog is open.
pub fn references(kind: &FeatureKind, cache: &PartCache) -> Vec<Pick> {
    let FeatureKind::Publish(x) = kind else {
        return Vec::new();
    };
    let mut v: Vec<Pick> = x
        .faces
        .iter()
        .filter_map(|f| {
            cache
                .parts
                .iter()
                .find(|p| p.solid.face(&f.face).is_some())
                .map(|p| Pick::Face(p.id, f.face))
        })
        .collect();
    v.extend(x.parts.iter().map(|p| Pick::Part(*p)));
    v.extend(x.edges.iter().filter_map(|e| {
        cache
            .parts
            .iter()
            .find(|p| p.solid.edge(&e.edge).is_some())
            .map(|p| Pick::Edge(p.id, e.edge))
    }));
    v.extend(x.sketches.iter().map(|s| Pick::Feature(*s)));
    v.extend(x.connectors.iter().map(|c| Pick::Feature(*c)));
    v
}

// ---------------------------------------------------------------------------------------------
// The dialog

pub(crate) fn name(kind: &FeatureKind) -> Option<&'static str> {
    matches!(kind, FeatureKind::Publish(_)).then_some("publish-geometry")
}

pub(crate) fn layout(kind: &FeatureKind) -> Option<String> {
    matches!(kind, FeatureKind::Publish(_)).then(|| "publish".to_string())
}

fn feature_name(features: &[Feature], id: FeatureId) -> String {
    features
        .iter()
        .find(|f| f.id == id)
        .map_or_else(|| tr("model-unknown-sketch"), |f| f.name.clone())
}

fn op_name(features: &[Feature], op: cadrs_sketch::OpId) -> String {
    features
        .iter()
        .find(|f| f.id.0 == op)
        .map_or_else(|| tr("model-unknown-part"), |f| f.name.clone())
}

pub(crate) fn items(
    features: &[Feature],
    cache: &PartCache,
    kind: &FeatureKind,
    role: Role,
) -> Option<Vec<String>> {
    let FeatureKind::Publish(x) = kind else {
        return None;
    };
    Some(match role {
        Role::PublishFaces => x
            .faces
            .iter()
            .map(|f| tr_with("common-face-of", &[("name", &op_name(features, f.face.op))]))
            .collect(),
        Role::PublishParts => crate::applied::part_names(cache, &x.parts),
        Role::PublishEdges => x
            .edges
            .iter()
            .map(|e| {
                tr_with(
                    "common-edge-of",
                    &[(
                        "name",
                        &op_name(features, crate::parts::edge_maker(features, &e.edge)),
                    )],
                )
            })
            .collect(),
        Role::PublishSketches => x
            .sketches
            .iter()
            .map(|s| feature_name(features, *s))
            .collect(),
        Role::PublishConnectors => x
            .connectors
            .iter()
            .map(|c| feature_name(features, *c))
            .collect(),
        _ => return None,
    })
}

pub(crate) fn list_field(role: Role) -> Option<AppliedField> {
    LISTS
        .iter()
        .find(|(r, _, _, _)| *r == role)
        .map(|(_, f, _, _)| *f)
}

/// The name, then the five lists. Returns false for another feature.
pub(crate) fn body(
    b: &mut ChildSpawner,
    t: &Theme,
    kind: &FeatureKind,
    field: AppliedField,
    items_of: &dyn Fn(Role) -> Vec<String>,
) -> bool {
    let FeatureKind::Publish(x) = kind else {
        return false;
    };
    body_column(b, |b| {
        b.spawn((
            Role::PublishName,
            NumberField::new("publish-name", tr("model-publish-name"))
                .text(x.name.clone())
                .label_width(96.0)
                .build(t),
        ))
        .entry::<Node>()
        .and_modify(|mut n| n.width = Val::Percent(100.0));
        for (role, f, name, placeholder) in LISTS {
            list(
                b,
                t,
                name,
                &tr(placeholder),
                role,
                items_of(role),
                field == f,
            );
        }
    });
    true
}

/// The name field's text.
pub(crate) fn number_text(kind: &FeatureKind, role: Role) -> Option<String> {
    match (kind, role) {
        (FeatureKind::Publish(x), Role::PublishName) => Some(x.name.clone()),
        _ => None,
    }
}

/// Sets the package's name (as typed).
pub(crate) fn set_name(k: &mut FeatureKind, name: &str) {
    if let FeatureKind::Publish(x) = k {
        x.name = name.trim().to_string();
    }
}

/// An item's ✕. Returns false for another feature.
pub(crate) fn remove(k: &mut FeatureKind, role: Role, i: usize) -> bool {
    let FeatureKind::Publish(x) = k else {
        return false;
    };
    fn drop<T>(v: &mut Vec<T>, i: usize) {
        if i < v.len() {
            v.remove(i);
        }
    }
    match role {
        Role::PublishFaces => drop(&mut x.faces, i),
        Role::PublishParts => drop::<PartId>(&mut x.parts, i),
        Role::PublishEdges => drop(&mut x.edges, i),
        Role::PublishSketches => drop(&mut x.sketches, i),
        Role::PublishConnectors => drop(&mut x.connectors, i),
        _ => {}
    }
    true
}
