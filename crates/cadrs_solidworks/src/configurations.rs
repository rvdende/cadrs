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
use cadrs_core::document::FeatureKind;
use cadrs_core::ids::{ConfigInputId, ConfigRowId, FeatureId};

use crate::Shape;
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
    driven: &[ParamTarget],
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
    // (A dimension an equation drives follows the equation, not the table.)
    for link in map.links.iter().filter(|l| !driven.contains(&l.target)) {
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
        if map.stood_in.contains(fid) {
            continue;
        }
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
    check_rows(s, el, sw, map, input_id, &configs, active, report);
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The shape of configuration `n`'s saved body (imported into a scratch Part Studio, removed
/// after).
fn saved_shape(s: &mut Studio, sw: &cadrs_sldprt::SwDocument, n: u32) -> Option<Shape> {
    // The partition with the bodies imported into it (a part may keep its body only there).
    let part = sw.partition(n).ok()?;
    let local_name = format!("Config-{n}-FeatureBodies/LocalBodies");
    let local: Vec<Vec<u8>> = sw
        .streams
        .streams
        .iter()
        .find(|(k, _)| k.ends_with(&local_name))
        .map(|(_, v)| cadrs_sldprt::container::embedded_sections(v))
        .unwrap_or_default();
    let mut pieces: Vec<&[u8]> = vec![&part.data];
    pieces.extend(local.iter().map(Vec::as_slice));
    let step = cadrs_parasolid::transmits_to_step(&pieces).ok()?;
    if step.bodies == 0 {
        return None;
    }
    let el = ElementId::new();
    s.run(&cadrs_core::commands::AddElement {
        id: el,
        kind: cadrs_core::commands::NewElementKind::PartStudio,
        name: Some(format!("Config-{n}")),
        after: None,
    })
    .ok()?;
    let ok = s
        .run(&cadrs_core::import::AddImport {
            element: el,
            feature: cadrs_core::ids::FeatureId::new(),
            file_name: format!("Config-{n}.step"),
            bytes: std::sync::Arc::new(step.step.into_bytes()),
            y_axis_up: true,
            units: None,
        })
        .is_ok();
    let shape = ok.then(|| Shape::of(&s.parts(el))).flatten();
    let _ = s.run(&cadrs_core::commands::DeleteElement { id: el });
    shape
}

/// The rows of input `input` whose rebuild is the configuration's saved body.
fn rows_matching(
    s: &mut Studio,
    el: ElementId,
    input: ConfigInputId,
    rows: &[ConfigRowId],
    saved: &[Option<Shape>],
) -> Vec<bool> {
    rows.iter()
        .zip(saved)
        .map(|(row, want)| {
            let _ = s.run(&SetActiveConfiguration {
                element: el,
                values: ConfigValues(vec![(input, InputValue::Row(*row))]),
            });
            let got = Shape::of(&s.parts(el));

            match (want, got) {
                (Some(w), Some(got)) => w.close(&got),
                _ => false,
            }
        })
        .collect()
}

/// `kind` with the configured fields of the feature as it is now kept: only where it starts
/// and which way it goes are taken from `kind` (an alternative of an extrude).
fn with_bindings(current: &FeatureKind, kind: &FeatureKind) -> FeatureKind {
    match (current, kind) {
        (FeatureKind::Extrude(now), FeatureKind::Extrude(alt)) => {
            let mut x = now.clone();
            x.start_offset = alt.start_offset.clone();
            x.flip = alt.flip;
            FeatureKind::Extrude(x)
        }
        _ => kind.clone(),
    }
}

fn set_kind(s: &mut Studio, el: ElementId, id: FeatureId, kind: &FeatureKind) {
    let Some(mut f) = s.doc.element(el).and_then(|e| e.feature(id)).cloned() else {
        return;
    };
    f.kind = with_bindings(&f.kind, kind);
    let _ = s.run(&cadrs_core::commands::ReplaceFeature {
        element: el,
        feature: f,
        label: "Edit".into(),
    });
}

/// Checks every row against its configuration's saved body, chooses between the replay's
/// alternatives by how many rows they rebuild, and reports which rows don't.
#[allow(clippy::too_many_arguments)]
pub fn check_rows(
    s: &mut Studio,
    el: ElementId,
    sw: &cadrs_sldprt::SwDocument,
    map: &ReplayMap,
    input: ConfigInputId,
    configs: &[(u32, String)],
    active: usize,
    report: &mut ImportReport,
) {
    let rows: Vec<ConfigRowId> = s
        .doc
        .element(el)
        .and_then(|e| e.configuration())
        .and_then(|c| c.inputs.iter().find(|i| i.id == input))
        .map(|i| match &i.kind {
            InputKind::List { rows, .. } => rows.iter().map(|r| r.id).collect(),
            _ => Vec::new(),
        })
        .unwrap_or_default();
    if rows.len() != configs.len() {
        return;
    }
    let saved: Vec<Option<Shape>> = configs
        .iter()
        .map(|(n, _)| saved_shape(s, sw, *n))
        .collect();
    let count = |v: &[bool]| v.iter().filter(|b| **b).count();
    let mut best = rows_matching(s, el, input, &rows, &saved);
    for (id, kinds) in &map.alternatives {
        let mut best_kind = None;
        for (k, kind) in kinds.iter().enumerate().skip(1) {
            set_kind(s, el, *id, kind);
            let m = rows_matching(s, el, input, &rows, &saved);
            if count(&m) > count(&best) {
                best = m;
                best_kind = Some(k);
            }
        }
        set_kind(s, el, *id, &kinds[best_kind.unwrap_or(0)]);
    }
    if std::env::var_os("CADRS_SW_DEBUG").is_some() {
        for (row, want) in rows.iter().zip(&saved) {
            let _ = s.run(&SetActiveConfiguration {
                element: el,
                values: ConfigValues(vec![(input, InputValue::Row(*row))]),
            });
            eprintln!(
                "row: saved {want:?}\n     built {:?}",
                Shape::of(&s.parts(el))
            );
            if let Some(b) = s.build(el) {
                for (f, e) in &b.errors {
                    eprintln!("     error {f:?}: {e}");
                }
            }
        }
    }
    // Back to the configuration SolidWorks saved.
    let _ = s.run(&SetActiveConfiguration {
        element: el,
        values: ConfigValues(vec![(input, InputValue::Row(rows[active]))]),
    });
    let off: Vec<&str> = configs
        .iter()
        .zip(&best)
        .filter(|(_, ok)| !**ok)
        .map(|(c, _)| c.1.as_str())
        .collect();
    report.notes.push(if off.is_empty() {
        format!(
            "every configuration ({}) rebuilds its saved body",
            configs.len()
        )
    } else {
        format!(
            "{} of {} configurations rebuild their saved body; not: {}",
            configs.len() - off.len(),
            configs.len(),
            off.join(", ")
        )
    });
}
