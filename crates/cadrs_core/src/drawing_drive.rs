//! Driving dimensions: a drawing dimension's value typed on the sheet changes the part.
//!
//! A drawing dimension measures model edges, and each edge is named by the faces it separates
//! ([`cadrs_kernel::naming`]): a face names the feature that made it and, for a face swept from
//! a sketch curve, that curve. [`find`] looks through those features for the value that makes
//! the measured distance: a driving dimension of a sketch they were made from, or a Blind
//! extrude's depth. A candidate must have the measured value now (a diameter measured on the
//! sheet may be a radius in the sketch) and reach the measured faces: a dimension of a curve
//! that swept one of them, or a depth measured between its caps. A value that only happens to
//! be the same size elsewhere is not changed. When two candidates are as likely, or
//! the value comes from a variable, nothing is changed and the caller says why: a guess that
//! edits the wrong dimension is worse than none. A dimension that reaches every measured
//! face's curve (a width between the two sides it measures) wins over one that reaches only
//! some (a square's height, which ends on one of those sides).
//!
//! [`command`] is the edit (one undo step, as if the dimension had been typed in its sketch or
//! the extrude's dialog), so the studio rebuilds and the drawing's Update shows the new size.

use cadrs_kernel::naming::{FaceName, FaceOrigin};
use cadrs_sketch::{DimensionId, DimensionKind, SketchOp};
use slotmap::Key;

use crate::commands::{EditSketch, SetExtrude};
use crate::document::{Document, EndType, Feature, FeatureKind};
use crate::ids::{ElementId, FeatureId};

/// What a drawing dimension measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    Length,
    Diameter,
    Radius,
    /// Degrees.
    Angle,
}

/// The model value that sets a measured size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Driver {
    /// A driving sketch dimension; its value is `factor` times the measured one (½ for a
    /// radius measured as a diameter, −1 for a distance whose point is on the far side).
    SketchDimension {
        element: ElementId,
        sketch: FeatureId,
        id: DimensionId,
        factor: f64,
    },
    /// A Blind extrude's depth.
    ExtrudeDepth {
        element: ElementId,
        feature: FeatureId,
    },
}

/// What [`find`] found.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// The one value to change, and the name of its feature ("Sketch 1", "Extrude 1").
    Found(Driver, String),
    /// The value is set by an expression naming a variable (`#width`): change that instead.
    Variable(String),
    /// More than one value could make the size: their features' names.
    Ambiguous(Vec<String>),
    /// Nothing in the features that made these edges has the measured value.
    NotFound,
}

/// The value driving the size `value` measured (as `kind`) between `faces` of Part Studio
/// `element`'s parts.
pub fn find(
    doc: &Document,
    element: ElementId,
    faces: &[FaceName],
    kind: Measured,
    value: f64,
) -> Lookup {
    let Some(el) = doc.element(element) else {
        return Lookup::NotFound;
    };
    let features = el.features();
    let feature = |id: FeatureId| features.iter().find(|f| f.id == id);
    let mut ops: Vec<FeatureId> = faces.iter().map(|f| FeatureId(f.op)).collect();
    ops.sort();
    ops.dedup();
    // Candidates with how likely each is.
    let mut found: Vec<(u32, Driver, String, Option<String>)> = Vec::new();
    // Each sketch once, with the curves that swept the measured faces of every feature made
    // from it (two extrudes of one sketch's regions: its dimensions reach both).
    let mut sketches: Vec<(FeatureId, Vec<u64>)> = Vec::new();
    for op in &ops {
        let Some(f) = feature(*op) else { continue };
        let swept: Vec<u64> = faces
            .iter()
            .filter(|n| n.op == op.0)
            .filter_map(|n| match n.origin {
                FaceOrigin::Side { curve, .. } => Some(curve),
                _ => None,
            })
            .collect();
        for s in f.input_sketches() {
            match sketches.iter_mut().find(|(k, _)| *k == s) {
                Some((_, w)) => w.extend(&swept),
                None => sketches.push((s, swept.clone())),
            }
        }
    }
    for (s, mut swept) in sketches {
        swept.sort();
        swept.dedup();
        let Some(sk) = feature(s) else { continue };
        let FeatureKind::Sketch(k) = &sk.kind else {
            continue;
        };
        let g = &k.geometry;
        for (id, d) in g.dimensions.iter() {
            if d.driven {
                continue;
            }
            let Some(factor) = factor(d.kind, d.value, kind, value) else {
                continue;
            };
            // Its curves, and the curves through its points.
            let mut curves = d.kind.curves();
            for p in d.kind.points() {
                curves.extend(g.curves.keys().filter(|c| g.curve_points(*c).contains(&p)));
            }
            // How many of the measured faces' curves it reaches: a width reaches both
            // sides it is measured between, a square's height only one of them.
            let reached = swept
                .iter()
                .filter(|w| curves.iter().any(|c| c.data().as_ffi() == **w))
                .count();
            let score = match reached {
                0 => 10,
                n if n == swept.len() => 30,
                _ => 20,
            };
            let driver = Driver::SketchDimension {
                element,
                sketch: s,
                id,
                factor,
            };
            let variable = g
                .expression(id)
                .filter(|e| cadrs_sketch::units::names_variable(e))
                .map(str::to_string);
            found.push((score, driver, sk.name.clone(), variable));
        }
    }
    for op in &ops {
        let Some(f) = feature(*op) else { continue };
        if let FeatureKind::Extrude(x) = &f.kind
            && kind == Measured::Length
            && x.end == EndType::Blind
            && x.second.is_none()
            && near(x.depth, value)
        {
            // Measured from cap to cap: the depth is the likeliest.
            let caps = faces
                .iter()
                .filter(|n| n.op == op.0 && matches!(n.origin, FaceOrigin::Cap { .. }))
                .count();
            let variable =
                cadrs_sketch::units::names_variable(&x.depth_expr).then(|| x.depth_expr.clone());
            found.push((
                if caps >= 2 { 40 } else { 5 },
                Driver::ExtrudeDepth {
                    element,
                    feature: f.id,
                },
                f.name.clone(),
                variable,
            ));
        }
    }
    // A value that touches none of the measured faces (a dimension elsewhere in the sketch, a
    // depth not measured between its caps) only happens to be the same size: not a driver.
    let Some(best) = found.iter().map(|c| c.0).max().filter(|b| *b >= LIKELY) else {
        return Lookup::NotFound;
    };
    let mut top: Vec<_> = found.into_iter().filter(|c| c.0 == best).collect();
    // (The same value found twice is one.)
    top.dedup_by(|a, b| a.1 == b.1);
    match top.as_slice() {
        [(_, _, _, Some(var))] => Lookup::Variable(var.clone()),
        [(_, d, name, None)] => Lookup::Found(*d, name.clone()),
        _ => {
            let mut names: Vec<String> = top.into_iter().map(|c| c.2).collect();
            names.dedup();
            Lookup::Ambiguous(names)
        }
    }
}

/// The least score of a candidate that is changed: one that reaches a measured face.
const LIKELY: u32 = 20;

/// Whether two sizes are the same, to the precision a rebuild keeps.
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
}

/// How sketch dimension `k` (of value `v`) relates to a measured size: the factor from the
/// measured value to its own, if it has that size.
fn factor(k: DimensionKind, v: f64, kind: Measured, value: f64) -> Option<f64> {
    use DimensionKind as K;
    match (kind, k) {
        (Measured::Diameter, K::Diameter { .. }) | (Measured::Radius, K::Radius { .. }) => {
            near(v, value).then_some(1.0)
        }
        (Measured::Diameter, K::Radius { .. }) => near(v, value / 2.0).then_some(0.5),
        (Measured::Radius, K::Diameter { .. }) => near(v, value * 2.0).then_some(2.0),
        (Measured::Angle, K::Angle { .. }) => {
            near(v.rem_euclid(360.0), value.rem_euclid(360.0)).then_some(1.0)
        }
        (Measured::Length, K::Sides { .. } | K::Angle { .. } | K::Diameter { .. })
        | (Measured::Length, K::Radius { .. }) => None,
        (Measured::Length, K::Diametral { .. } | K::EllipseRadius { .. }) => {
            near(v, value).then_some(1.0)
        }
        (Measured::Length, _) => near(v.abs(), value).then_some(if v < 0.0 { -1.0 } else { 1.0 }),
        _ => None,
    }
}

/// The edit giving `driver` the measured size `value` (mm, or degrees for an angle), one undo
/// step; `None` when the feature is gone.
pub fn command(doc: &Document, driver: Driver, value: f64) -> Option<Box<dyn crate::Command>> {
    match driver {
        Driver::SketchDimension {
            element,
            sketch,
            id,
            factor,
        } => {
            let el = doc.element(element)?;
            let FeatureKind::Sketch(k) = &el.features().iter().find(|f| f.id == sketch)?.kind
            else {
                return None;
            };
            k.geometry.dimensions.get(id)?;
            let set = SketchOp::SetDimensionValue {
                id,
                value: value * factor,
            };
            // A formula of constants ("100/2") is replaced by the value typed.
            let op = if k.geometry.expression(id).is_some() {
                SketchOp::Batch(vec![set, SketchOp::SetDimensionExpr { id, expr: None }])
            } else {
                set
            };
            Some(Box::new(EditSketch {
                element,
                feature: sketch,
                op,
            }))
        }
        Driver::ExtrudeDepth { element, feature } => {
            let el = doc.element(element)?;
            let f: &Feature = el.features().iter().find(|f| f.id == feature)?;
            let FeatureKind::Extrude(x) = &f.kind else {
                return None;
            };
            let mut x = x.clone();
            x.depth = value;
            // In the workspace's units, as the person would have typed it there.
            let unit = doc.units.length;
            x.depth_expr = format!("{} {}", plain(value / unit.mm()), unit.symbol());
            Some(Box::new(SetExtrude {
                element,
                feature,
                extrude: x,
                label: "Depth".into(),
            }))
        }
    }
}

/// `value` as a person writes it: no float noise from a unit conversion (1.1 in is
/// `27.94`, not `27.939999999999998`), no trailing zeros.
fn plain(value: f64) -> String {
    let t = format!("{value:.9}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".into() } else { t.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_depth_reads_as_typed() {
        assert_eq!(plain(1.1 * 25.4), "27.94");
        assert_eq!(plain(1.1 * 25.4 / 25.4), "1.1");
        assert_eq!(plain(12.0), "12");
        assert_eq!(plain(12.5), "12.5");
    }

    #[test]
    fn a_measured_size_matches_its_sketch_dimension() {
        let c = cadrs_sketch::CurveId::default();
        let dia = DimensionKind::Diameter { curve: c };
        let rad = DimensionKind::Radius { curve: c };
        assert_eq!(factor(dia, 10.0, Measured::Diameter, 10.0), Some(1.0));
        assert_eq!(factor(rad, 5.0, Measured::Diameter, 10.0), Some(0.5));
        assert_eq!(factor(dia, 10.0, Measured::Radius, 5.0), Some(2.0));
        assert_eq!(factor(dia, 10.0, Measured::Length, 10.0), None);
        assert_eq!(factor(dia, 12.0, Measured::Diameter, 10.0), None);
        let p = cadrs_sketch::PointId::default();
        let h = DimensionKind::Horizontal { a: p, b: p };
        assert_eq!(factor(h, -20.0, Measured::Length, 20.0), Some(-1.0));
        assert_eq!(factor(h, 20.0, Measured::Length, 20.0 + 1e-9), Some(1.0));
    }
}
