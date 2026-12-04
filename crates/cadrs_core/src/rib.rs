//! Rib: a wall of even thickness along sketch curves, reaching from them to the part.
//!
//! - **Normal to the sketch plane**: the curve's wall (thickness across it, in the plane) runs
//!   out of the plane until it meets the part, as a rib under a lid.
//! - **Parallel to the sketch plane**: the curve runs across the plane to the part, filling
//!   the space between them (a gusset in a corner), its thickness across the plane, half each
//!   side.
//!
//! The wall stops where the part does: what is left of it, outside the part, next to the curve.
//! A side that meets nothing is not taken: the rib runs the other way, and fails if both do.
//! With *Extend to part* a line's ends run on along it to the part first (a line drawn short of
//! the walls still meets them). Its rebuild is in `rebuild/kernel_ops/rib.rs`.

use serde::{Deserialize, Serialize};

use crate::ids::{FeatureId, PartId};
use cadrs_sketch::CurveId;

/// Which way a rib runs from its curves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RibDirection {
    /// Out of the sketch's plane.
    #[default]
    Normal,
    /// Across the sketch's plane.
    Parallel,
}

impl RibDirection {
    pub const ALL: [RibDirection; 2] = [RibDirection::Normal, RibDirection::Parallel];

    pub fn label(self) -> &'static str {
        match self {
            RibDirection::Normal => "Normal to sketch plane",
            RibDirection::Parallel => "Parallel to sketch plane",
        }
    }
}

fn yes() -> bool {
    true
}

/// A Rib feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RibFeature {
    /// The sketch curves (lines and arcs) the rib runs along.
    #[serde(default)]
    pub curves: Vec<(FeatureId, CurveId)>,
    /// The parts it runs up to (and is added to); none: every part.
    #[serde(default)]
    pub parts: Vec<PartId>,
    pub thickness: f64,
    #[serde(default)]
    pub thickness_expr: String,
    #[serde(default)]
    pub direction: RibDirection,
    /// Run to the other side of the curve (normal: against the plane's normal; parallel: to
    /// the curve's right).
    #[serde(default)]
    pub flip: bool,
    /// Run lines on along themselves to the part.
    #[serde(default = "yes")]
    pub extend: bool,
    /// Add the rib to the parts (else it is a part of its own).
    #[serde(default = "yes")]
    pub merge: bool,
}

impl Default for RibFeature {
    fn default() -> Self {
        Self {
            curves: Vec::new(),
            parts: Vec::new(),
            thickness: 2.0,
            thickness_expr: "2 mm".into(),
            direction: RibDirection::Normal,
            flip: false,
            extend: true,
            merge: true,
        }
    }
}

impl RibFeature {
    pub fn problem(&self) -> Option<&'static str> {
        if self.curves.is_empty() {
            Some("Select the sketch curves the rib runs along")
        } else if self.thickness <= 0.0 {
            Some("The thickness must be above zero")
        } else {
            None
        }
    }

    pub fn parents(&self) -> Vec<FeatureId> {
        let mut out: Vec<FeatureId> = self.curves.iter().map(|(s, _)| *s).collect();
        out.extend(self.parts.iter().map(|p| p.feature));
        out.dedup();
        out
    }
}
