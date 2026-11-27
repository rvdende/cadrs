//! A SolidWorks part's configurations as a cadrs configuration: one List input,
//! "Configuration", with a row per SolidWorks configuration, and a column for each dimension
//! whose value differs between them and for each feature suppressed in some of them (a Boolean
//! column: a checkbox per row). The row SolidWorks had active when it saved the part is the one
//! shown.
//!
//! Each configuration has a feature tree of its own (`Contents/Config-N-ResolvedFeatures`), the
//! same features with that configuration's values and suppression. The replay is of the active
//! one ([`crate::replay`]); its [`ReplayMap`] says which cadrs parameter holds each dimension, so
//! the other trees' values fill the table.

use cadrs_core::configuration::{
    CellValue, ConfigInput, ConfigValues, Configuration, ConfigureParameter, EditConfiguration,
    InputKind, InputValue, ParamTarget, SetActiveConfiguration,
};
use cadrs_core::ids::ElementId;
use cadrs_sldprt::features::{FeatureKind as SwKind, FeatureTree};

use crate::Studio;
use crate::replay::{DimKey, ReplayMap, feature_dims};
use crate::report::ImportReport;

/// The part's configurations: (N of `Config-N`, name), in N's order.
pub fn configurations(sw: &cadrs_sldprt::SwDocument) -> Vec<(u32, String)> {
    let mut ns: Vec<u32> = sw
        .streams
        .names()
        .filter_map(|n| {
            n.rsplit('/')
                .next()?
                .strip_prefix("Config-")?
                .strip_suffix("-ResolvedFeatures")?
                .parse()
                .ok()
        })
        .collect();
    ns.sort();
    ns.dedup();
    let names = sw.configuration_names();
    ns.into_iter()
        .map(|n| {
            let name = names
                .iter()
                .find(|(m, _)| *m == n)
                .map(|(_, s)| s.clone())
                .unwrap_or_else(|| format!("Configuration {}", n + 1));
            (n, name)
        })
        .collect()
}

/// A dimension's value (metres or radians) in a configuration's tree.
fn value_in(tree: &FeatureTree, sw_feature: u32, key: &DimKey) -> Option<f64> {
    let f = tree.features.iter().find(|f| f.id == sw_feature)?;
    match key {
        DimKey::Named(name) => feature_dims(&f.kind)
            .into_iter()
            .find(|(d, _)| &d.name == name)
            .map(|(d, _)| d.value),
        DimKey::Sketch(i) => match &f.kind {
            SwKind::Sketch(sk) => sk.dimensions.get(*i)?.dimension.as_ref().map(|d| d.value),
            _ => None,
        },
    }
}

/// Whether a feature is suppressed in a configuration's tree: so marked, or missing from a tree
/// that reads completely. `None` when the tree can't tell.
fn suppressed_in(tree: &FeatureTree, sw_feature: u32) -> Option<bool> {
    match tree.features.iter().find(|f| f.id == sw_feature) {
        Some(f) => Some(f.is_suppressed()),
        None => tree.error.is_none().then_some(true),
    }
}

/// Makes Part Studio `el`'s configuration from the part's (nothing when it has one).
pub fn configure(
    s: &mut Studio,
    el: ElementId,
    sw: &cadrs_sldprt::SwDocument,
    map: &ReplayMap,
    report: &mut ImportReport,
) {
    let configs = configurations(sw);
    if configs.len() < 2 {
        return;
    }
    let trees: Vec<Option<FeatureTree>> =
        configs.iter().map(|(n, _)| sw.feature_tree(*n)).collect();
    let active = sw
        .active_config()
        .and_then(|a| configs.iter().position(|(n, _)| *n == a))
        .unwrap_or(0);

    // The columns: (target, value per row).
    let mut columns: Vec<(ParamTarget, Vec<CellValue>)> = Vec::new();
    for link in &map.links {
        let values: Vec<Option<f64>> = trees
            .iter()
            .map(|t| {
                t.as_ref()
                    .and_then(|t| value_in(t, link.sw_feature, &link.key))
            })
            .collect();
        let Some(base) = values[active].or_else(|| values.iter().flatten().next().copied()) else {
            continue;
        };
        let values: Vec<f64> = values.iter().map(|v| v.unwrap_or(base)).collect();
        if values
            .iter()
            .all(|v| (v - base).abs() <= 1e-12 * base.abs().max(1.0))
        {
            continue;
        }
        let cells = values
            .iter()
            .map(|v| {
                CellValue::Expr(if link.angle {
                    format!("{} deg", fmt(v.to_degrees()))
                } else {
                    format!("{} mm", fmt(v * 1000.0))
                })
            })
            .collect();
        columns.push((link.target.clone(), cells));
    }
    let mut features: Vec<(&u32, &cadrs_core::ids::FeatureId)> = map.features.iter().collect();
    features.sort();
    for (sw_id, fid) in features {
        let states: Vec<Option<bool>> = trees
            .iter()
            .map(|t| t.as_ref().and_then(|t| suppressed_in(t, *sw_id)))
            .collect();
        let known: Vec<bool> = states.iter().flatten().copied().collect();
        if known.len() < 2 || known.iter().all(|b| *b == known[0]) {
            continue;
        }
        let cells = states
            .iter()
            .map(|b| CellValue::Bool(b.unwrap_or(false)))
            .collect();
        columns.push((ParamTarget::Suppressed { feature: *fid }, cells));
    }

    // The input, its columns, their values, and the active row.
    let names: Vec<&str> = configs.iter().map(|(_, n)| n.as_str()).collect();
    let input = ConfigInput::list("Configuration", &names);
    let input_id = input.id;
    let base = s
        .doc
        .element(el)
        .and_then(|e| e.configuration().cloned())
        .unwrap_or_default();
    let mut configuration = Configuration { ..base };
    configuration.inputs.push(input);
    if let Err(e) = s.run(&EditConfiguration {
        element: el,
        configuration,
        label: "Add configuration input".into(),
    }) {
        report.notes.push(format!("configurations: {e}"));
        return;
    }
    let mut configured = 0;
    for (target, _) in &columns {
        match s.run(&ConfigureParameter {
            element: el,
            input: input_id,
            target: target.clone(),
            name: None,
        }) {
            Ok(()) => configured += 1,
            Err(e) => report.notes.push(format!("configuring a parameter: {e}")),
        }
    }
    if let Some(mut c) = s.doc.element(el).and_then(|e| e.configuration().cloned()) {
        if let Some(i) = c.inputs.iter_mut().find(|i| i.id == input_id) {
            for (target, cells) in &columns {
                if let Some(p) = i.params.iter_mut().find(|p| &p.target == target) {
                    p.values = cells.clone();
                }
            }
        }
        let row = c
            .inputs
            .iter()
            .find(|i| i.id == input_id)
            .and_then(|i| match &i.kind {
                InputKind::List { rows, .. } => rows.get(active).map(|r| r.id),
                _ => None,
            });
        if let Err(e) = s.run(&EditConfiguration {
            element: el,
            configuration: c,
            label: "Edit configuration table".into(),
        }) {
            report.notes.push(format!("configurations: {e}"));
        }
        if let Some(row) = row {
            let _ = s.run(&SetActiveConfiguration {
                element: el,
                values: ConfigValues(vec![(input_id, InputValue::Row(row))]),
            });
        }
    }
    report.notes.push(format!(
        "{} configurations ({}), {configured} configured parameters; showing {}",
        configs.len(),
        names.join(", "),
        names[active]
    ));
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
