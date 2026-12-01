//! SolidWorks equations (Tools › Equations) as cadrs variables and expressions.
//!
//! - A **global variable** (`"width" = 40`, `"H" = 0.866 * "Pitch"`) becomes a Variable feature
//!   at the top of the list, a plain number as SolidWorks' are (`#width = 40`).
//! - A **dimension driven by an equation** (`"D1@Boss-Extrude1" = "width" / 2`) gets the
//!   expression, in the document's units: `(#width / 2) * 25.4 mm` in an inch part, `* 1 deg`
//!   for an angle. The replay knows which cadrs parameter holds each dimension
//!   ([`crate::replay::DimLink`]).
//! - Lines that name another dimension (`"D2@Sketch1"` on the right) have no cadrs equivalent
//!   yet and are left out, with a note.

use cadrs_core::configuration::{ConnectDimension, ConnectParameter, ParamTarget};
use cadrs_core::document::FeatureKind;
use cadrs_core::ids::{ElementId, FeatureId};
use cadrs_core::variables::{VariableFeature, VariableType};
use cadrs_sketch::units::{Quantity, VarValue};
use cadrs_sldprt::equations::EquationTarget;
use cadrs_sldprt::features::FeatureTree;

use crate::Studio;
use crate::replay::{DimKey, ReplayMap};
use crate::report::ImportReport;

/// A cadrs variable name for a SolidWorks global (letters, digits and `_`).
pub fn var_name(sw: &str) -> String {
    let mut s: String = sw
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        s.insert(0, 'v');
    }
    s
}

/// A SolidWorks expression in cadrs's syntax: `"name"` is `#name`, `sqr(` is `sqrt(`. `None`
/// when it names a dimension (`"D1@Sketch1"`), which cadrs can't refer to yet.
pub fn translate(expr: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = expr;
    while let Some(q) = rest.find('"') {
        out.push_str(&rest[..q]);
        let after = &rest[q + 1..];
        let end = after.find('"')?;
        let name = &after[..end];
        if name.contains('@') {
            return None;
        }
        out.push('#');
        out.push_str(&var_name(name));
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    // SolidWorks' function names that differ from cadrs's.
    let out = out.replace("sqr(", "sqrt(").replace("Sqr(", "sqrt(");
    Some(out.trim().to_string())
}

/// Adds the global variables of the active configuration's equations to the top of Part
/// Studio `el` (before the replay adds its features). Returns how many.
pub fn add_globals(
    s: &mut Studio,
    el: ElementId,
    sw: &cadrs_sldprt::SwDocument,
    report: &mut ImportReport,
) -> usize {
    let Some(eqs) = sw.active_config().and_then(|n| sw.equations(n)) else {
        return 0;
    };
    let mut n = 0;
    // The variables so far, for each expression's value and what it measures (SolidWorks
    // allows units: `"Pitch" = 0.45mm` is a length, `"H" = 0.866 * "Pitch"` too).
    let mut env: Vec<(String, VarValue)> = Vec::new();
    for line in &eqs.lines {
        let EquationTarget::Global(name) = &line.target else {
            continue;
        };
        let Some(expr) = translate(&line.expression) else {
            report.notes.push(format!(
                "equation left out (it names a dimension): {}",
                line.text
            ));
            continue;
        };
        let name = var_name(name);
        let value = cadrs_sketch::units::eval_any(&expr, 1.0, &env).ok();
        let t = match value.map(|v| v.quantity) {
            Some(Quantity::Length) => VariableType::Length,
            Some(Quantity::Angle) => VariableType::Angle,
            _ => VariableType::Number,
        };
        let mut v = VariableFeature::typed(t, &name, &expr);
        if let Some(val) = value {
            v.value = val.value;
            env.push((name.clone(), val));
        } else {
            report.notes.push(format!(
                "equation {}: its value could not be worked out",
                line.text
            ));
        }
        let id = FeatureId::new();
        if s.run(&cadrs_core::commands::AddFeature {
            element: el,
            feature: id,
            base_name: "Variable".into(),
            kind: FeatureKind::Variable(v),
        })
        .is_ok()
        {
            n += 1;
        }
    }
    n
}

/// Connects the dimensions the active configuration's equations drive to their expressions.
/// Returns the targets so driven (left out of the configuration table: the equation decides).
pub fn connect_dimensions(
    s: &mut Studio,
    el: ElementId,
    sw: &cadrs_sldprt::SwDocument,
    tree: &FeatureTree,
    map: &ReplayMap,
    report: &mut ImportReport,
) -> Vec<ParamTarget> {
    let mut driven = Vec::new();
    let Some(eqs) = sw.active_config().and_then(|n| sw.equations(n)) else {
        return driven;
    };
    // Lengths in the document's unit, as mm.
    let unit_mm = sw.length_unit().unwrap_or(0.001) * 1000.0;
    // The variables the globals made, for what an expression measures.
    let env: Vec<(String, VarValue)> = s
        .doc
        .element(el)
        .map(|e| {
            e.features()
                .iter()
                .filter_map(|f| match &f.kind {
                    FeatureKind::Variable(v) => Some((v.name.clone(), v.var_value())),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let (mut done, mut left) = (0, 0);
    for line in &eqs.lines {
        let EquationTarget::Dimension { dimension, feature } = &line.target else {
            continue;
        };
        let Some(f) = tree.features.iter().find(|f| &f.name == feature) else {
            left += 1;
            continue;
        };
        // The dimension: a feature's own (by name) or one of its sketch's.
        let sketch_index = match &f.kind {
            cadrs_sldprt::features::FeatureKind::Sketch(sk) => sk
                .dimensions
                .iter()
                .position(|d| d.dimension.as_ref().is_some_and(|d| &d.name == dimension)),
            _ => None,
        };
        let link = map.links.iter().find(|l| {
            l.sw_feature == f.id
                && match &l.key {
                    DimKey::Named(n) => n == dimension,
                    DimKey::Sketch(i) => Some(*i) == sketch_index,
                }
        });
        let (Some(link), Some(expr)) = (link, translate(&line.expression)) else {
            left += 1;
            continue;
        };
        // A plain number is in the document's units (degrees for an angle); an expression with
        // units of its own stands as it is.
        let quantity = cadrs_sketch::units::eval_any(&expr, 1.0, &env)
            .ok()
            .map(|v| v.quantity);
        let expr = match quantity {
            Some(Quantity::Length | Quantity::Angle) => expr,
            _ if link.angle => format!("({expr}) * 1 deg"),
            _ => format!("({expr}) * {} mm", fmt(unit_mm)),
        };
        let ok = match &link.target {
            ParamTarget::Field { feature, label, .. } => s
                .run(&ConnectParameter {
                    element: el,
                    feature: *feature,
                    slot: label.clone(),
                    expr,
                })
                .is_ok(),
            ParamTarget::Dimension { feature, dimension } => s
                .run(&ConnectDimension {
                    element: el,
                    feature: *feature,
                    dimension: *dimension,
                    expr,
                })
                .is_ok(),
            _ => false,
        };
        if ok {
            done += 1;
            driven.push(link.target.clone());
        } else {
            left += 1;
        }
    }
    if done + left > 0 {
        report.notes.push(format!(
            "equations: {done} dimensions driven by them{}",
            if left > 0 {
                format!(", {left} left out (a dimension not replayed, or one naming another)")
            } else {
                String::new()
            }
        ));
    }
    driven
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.9}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_translate() {
        assert_eq!(
            translate(r#"0.866 * "Pitch""#).as_deref(),
            Some("0.866 * #Pitch")
        );
        assert_eq!(
            translate(r#""outer dia" / 2 + sqr(4)"#).as_deref(),
            Some("#outer_dia / 2 + sqrt(4)")
        );
        assert_eq!(translate(r#""D1@Sketch1" * 2"#), None);
        assert_eq!(var_name("2nd width"), "v2nd_width");
    }
}
