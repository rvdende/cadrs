//! Wrap (SolidWorks' Wrap): a closed sketch's regions wrapped onto a cylindrical or flat face of
//! a part, then embossed (raised `depth` off the face), debossed (sunk `depth` into it) or only
//! scribed (the face split along them). Its rebuild is in `rebuild/kernel_ops/wrap.rs`.
//!
//! **The wrap.** On a flat face the sketch (on a plane parallel to it) is projected onto it along
//! its normal, exactly. On a cylinder the sketch's plane must be parallel to the axis; a sketch
//! point at distance `s` across the plane (from the line of the plane nearest the axis, square
//! to it) and `z` along the axis goes to the cylinder's point at angle `s / R` from that line and
//! the same `z`, so lengths along the circumference are kept (the sketch rolled onto the
//! cylinder). The rolled curves are exact in the cylinder's parameters (lines and ellipse arcs in
//! (u, v)); their space curves are cubics a fraction of a micron off (the roll is transcendental).
//!
//! **The relief.** The rolled regions (a sheet lying on the cylinder, or the regions on the flat
//! face's plane) are thickened along the face's normal, outward by `depth` (Emboss: the relief's
//! top the cylinder of radius R + depth, its walls square to the face) or inward (Deboss), and
//! joined to or cut from the part; Scribe splits the face along the outlines (by the walls of a
//! thin relief).

use serde::{Deserialize, Serialize};

use crate::FeatureId;
use crate::document::{FaceRef, RegionRef};

/// What a Wrap does with the wrapped regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum WrapKind {
    /// Raised off the face.
    #[default]
    Emboss,
    /// Sunk into it.
    Deboss,
    /// Only the face split along their outlines.
    Scribe,
}

impl WrapKind {
    pub const ALL: [WrapKind; 3] = [WrapKind::Emboss, WrapKind::Deboss, WrapKind::Scribe];

    pub fn label(self) -> &'static str {
        match self {
            WrapKind::Emboss => "Emboss",
            WrapKind::Deboss => "Deboss",
            WrapKind::Scribe => "Scribe",
        }
    }
}

/// The Wrap feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WrapFeature {
    #[serde(default)]
    pub kind: WrapKind,
    /// The sketch regions to wrap...
    #[serde(default)]
    pub regions: Vec<RegionRef>,
    /// ...and whole sketches (all their regions).
    #[serde(default)]
    pub sketches: Vec<FeatureId>,
    /// The cylindrical or flat face they wrap onto.
    #[serde(default)]
    pub face: Option<FaceRef>,
    /// How far the relief stands off (or sinks into) the face (mm; not for Scribe).
    pub depth: f64,
    pub depth_expr: String,
}

impl Default for WrapFeature {
    fn default() -> Self {
        Self {
            kind: WrapKind::Emboss,
            regions: Vec::new(),
            sketches: Vec::new(),
            face: None,
            depth: 1.0,
            depth_expr: "1 mm".into(),
        }
    }
}

impl WrapFeature {
    pub fn problem(&self) -> Option<&'static str> {
        if self.regions.is_empty() && self.sketches.is_empty() {
            return Some("Select the sketch regions to wrap");
        }
        if self.face.is_none() {
            return Some("Select the cylindrical or flat face to wrap onto");
        }
        if self.kind != WrapKind::Scribe && !(self.depth > 0.0 && self.depth.is_finite()) {
            return Some("The depth must be greater than zero");
        }
        None
    }

    /// The sketches it takes regions of.
    pub fn sketch_ids(&self) -> Vec<FeatureId> {
        let mut v: Vec<FeatureId> = self.regions.iter().map(|r| r.sketch).collect();
        v.extend(self.sketches.iter().copied());
        v.sort();
        v.dedup();
        v
    }
}
