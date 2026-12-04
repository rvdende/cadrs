//! **Publish geometry** (issue #456): the references a top-down design passes down, packed
//! into one package that another Part Studio derives with a single pick.
//!
//! - **What it holds.** A [`PublishFeature`] names its package ([`PublishFeature::name`]) and
//!   lists what goes in it: faces, whole parts (solids or surfaces), edges, sketches and mate
//!   connectors of the Part Studio.
//! - **What the rebuild makes** (`rebuild::kernel_ops::publish`). One part named after the
//!   package, listed with the composite parts and drawn see-through in the package colour
//!   ([`look`]): the picked parts' bodies and copies of the picked faces (a surface body per
//!   part they lie on, `Kernel::copy_faces`), gathered without merging (`Kernel::compound`).
//!   Its faces are named as a pattern instance's under the feature, so they never clash with
//!   the faces they copy. The edges become one curve (`Build::curves` under the feature's id,
//!   each edge's exact B-spline), drawn and picked like a Helix's. The sketches and connectors
//!   stay where they are: the package names them. A package of only sketches, connectors or
//!   edges has no part. Nothing upstream changes: the parts and faces it copies stay as they
//!   were. The rebuild's record of each package is a [`Published`] (`Build::published`).
//! - **Downstream.** A Derived feature that picks a package
//!   ([`crate::derived::DerivedSelection::packages`]) brings in all of it: the part, the
//!   curve, the sketches and the mate connectors, placed like everything else it derives.
//!   Editing the package upstream (adding a reference to it) reaches every Part Studio deriving
//!   it: live at the workspace, at the next update from a version.

use serde::{Deserialize, Serialize};

use crate::document::{EdgeRef, FaceRef};
use crate::ids::{FeatureId, PartId};

/// A Publish geometry feature (see the module docs).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PublishFeature {
    /// The package's name (its part's); empty: "Published N".
    #[serde(default)]
    pub name: String,
    /// Faces (surfaces), copied into the package.
    #[serde(default)]
    pub faces: Vec<FaceRef>,
    /// Whole parts (bodies), copied into the package.
    #[serde(default)]
    pub parts: Vec<PartId>,
    /// Edges, published as curves.
    #[serde(default)]
    pub edges: Vec<EdgeRef>,
    /// Sketches.
    #[serde(default)]
    pub sketches: Vec<FeatureId>,
    /// Mate connector features.
    #[serde(default)]
    pub connectors: Vec<FeatureId>,
}

impl PublishFeature {
    pub fn problem(&self) -> Option<&'static str> {
        self.is_empty().then_some("Select geometry to publish")
    }

    /// Nothing picked.
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty()
            && self.parts.is_empty()
            && self.edges.is_empty()
            && self.sketches.is_empty()
            && self.connectors.is_empty()
    }

    /// The features it refers to.
    pub fn parents(&self) -> Vec<FeatureId> {
        let mut out: Vec<FeatureId> = Vec::new();
        let mut add = |f: FeatureId| {
            if !out.contains(&f) {
                out.push(f);
            }
        };
        for f in &self.faces {
            add(FeatureId(f.face.op));
        }
        for p in &self.parts {
            if !crate::assembly::context::is_context(p.feature) {
                add(p.feature);
            }
        }
        for e in &self.edges {
            add(FeatureId(e.edge.faces[0].op));
            add(FeatureId(e.edge.faces[1].op));
        }
        self.sketches.iter().for_each(|s| add(*s));
        self.connectors.iter().for_each(|c| add(*c));
        out
    }
}

/// A package as the rebuild made it: what a Derived feature picking it brings in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Published {
    /// The Publish geometry feature.
    pub feature: FeatureId,
    /// Its name ("Published 1" when the feature gives none).
    pub name: String,
    /// Its part (the bodies and faces), if it has any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<PartId>,
    /// The sketches it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sketches: Vec<FeatureId>,
    /// The mate connector features it names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connectors: Vec<FeatureId>,
    /// Its edges made a curve (in `Build::curves` under [`Published::feature`]).
    #[serde(default)]
    pub curve: bool,
}

/// The package colour: a see-through magenta, so a package reads as references, not as a part
/// to make.
pub fn look() -> crate::appearance::Appearance {
    crate::appearance::Appearance::rgb(0xd8, 0x33, 0xc0).with_alpha(90)
}

/// The package whose part is `part`, if it is one.
pub fn package_of(published: &[Published], part: PartId) -> Option<&Published> {
    published.iter().find(|p| p.part == Some(part))
}

/// `b` moved by the rigid motion `m`.
pub fn moved_bspline(
    m: &cadrs_kernel::Motion,
    b: &cadrs_kernel::Bspline3,
) -> cadrs_kernel::Bspline3 {
    cadrs_kernel::Bspline3 {
        poles: b
            .poles
            .iter()
            .map(|p| nalgebra::Point3::from(m.linear * p.coords + m.translation))
            .collect(),
        ..b.clone()
    }
}
