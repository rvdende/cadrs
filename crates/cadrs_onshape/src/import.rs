//! One scraped Onshape document to one cadrs document.

use std::collections::HashMap;
use std::sync::Arc;

use cadrs_core::appearance::Appearance;
use cadrs_core::command::CommandError;
use cadrs_core::commands::{
    AddElement, AddExtrude, NewElementKind, RenameFeature, RenamePart, SetExtrude,
    SetPartAppearance, SetPartMaterial,
};
use cadrs_core::document::{
    BodyType, BooleanOp, Document, EndCondition, EndType, ExtrudeFeature, Offset, ThinWall, UpTo,
};
use cadrs_core::draft::ExtrudeDraft;
use cadrs_core::ids::{DocumentId, ElementId, FeatureId};
use cadrs_core::library::DocumentMeta;
use cadrs_core::parts::Part;
use cadrs_core::variables::{VariableFeature, VariableKind, VariableType};
use cadrs_sketch::units::{Quantity, Units, VarValue, eval};
use cadrs_sketch::{PlaneRef, Sketch};
use serde_json::Value;

use crate::ids::stable_u128;
use crate::raw::{RawDocument, RawElement, read_json};
use crate::refs::{self, Pick};
use crate::report::{DocumentReport, ElementReport, FeatureReport, Outcome, PartCheck};
use crate::sketch::{self, SketchMap, param};
use crate::studio::{DocStudio, Studio};

/// The imported document, its metadata and what happened.
pub struct Imported {
    pub doc: Document,
    pub meta: DocumentMeta,
    pub report: DocumentReport,
}

/// How to run an import.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Onshape feature ids to leave out (features whose rebuild hung in an earlier attempt).
    pub skip: std::collections::HashSet<String>,
    /// Where to write the id of the feature being imported, so a supervisor that has to kill
    /// a hung import knows which feature to skip next time.
    pub progress: Option<std::path::PathBuf>,
    /// Import only this Part Studio (Onshape element id) and those it derives from in the same
    /// document (for another document's Derived feature, which only needs its source).
    pub only: Option<String>,
    /// The store it imports into (another document's versions are read from it).
    pub store: Option<cadrs_core::Store>,
}

/// The skip list and progress file of the import a supervisor runs, for the imports it makes
/// of other documents along the way ([`Options::nested`]).
static SUPERVISED: std::sync::Mutex<
    Option<(
        std::collections::HashSet<String>,
        Option<std::path::PathBuf>,
    )>,
> = std::sync::Mutex::new(None);

impl Options {
    /// The options of an import of another document made during this one (a Derived feature's
    /// source, a linked instance's document): under the same supervision, so each of its
    /// features has the time limit to itself (it isn't counted against the feature that needed
    /// it) and a feature of it that hung is skipped next time.
    pub fn nested(only: Option<String>) -> Self {
        let (skip, progress) = SUPERVISED
            .lock()
            .ok()
            .and_then(|s| s.clone())
            .unwrap_or_default();
        Options {
            skip,
            progress,
            only,
            store: None,
        }
    }
}

/// Runs a nested import ([`Options::nested`]); afterwards the progress file names the feature
/// that asked for it again (a hang after it must skip that one, not the nested import's last).
pub(crate) fn nested_import<T>(f: impl FnOnce() -> T) -> T {
    let path = SUPERVISED
        .lock()
        .ok()
        .and_then(|s| s.as_ref().and_then(|(_, p)| p.clone()));
    let before = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok());
    let out = f();
    if let (Some(p), Some(b)) = (path, before) {
        std::fs::write(p, b).ok();
    }
    out
}

/// Imports `raw` as a new cadrs document (with a stable id, so a later import replaces it).
pub fn import_document(raw: &RawDocument, user: &str, options: &Options) -> Imported {
    if options.progress.is_some()
        && let Ok(mut s) = SUPERVISED.lock()
        && s.is_none()
    {
        *s = Some((options.skip.clone(), options.progress.clone()));
    }
    let json = raw.json().unwrap_or(Value::Null);
    let mut doc = Document::empty(raw.name.clone());
    doc.id = DocumentId::from_u128(stable_u128(&[&raw.id]));
    let mut report = DocumentReport {
        name: raw.name.clone(),
        onshape_id: raw.id.clone(),
        ..Default::default()
    };
    let now = timestamp(json["modifiedAt"].as_str()).unwrap_or(0);
    let mut meta = DocumentMeta::new(user, timestamp(json["createdAt"].as_str()).unwrap_or(now));
    meta.modified = now;

    let mut s = DocStudio::new(doc);
    let elements = raw.elements();
    let vars = variables(&elements);
    // Tabs first, in Onshape's order; then the Part Studios, those others derive from first.
    let mut reports: Vec<Option<ElementReport>> = Vec::new();
    let mut studios = Vec::new();
    for (i, el) in elements.iter().enumerate() {
        let mut er = ElementReport {
            name: el.name.clone(),
            kind: el.kind.clone(),
            ..Default::default()
        };
        let id = ElementId::from_u128(stable_u128(&[&raw.id, &el.id]));
        match el.kind.as_str() {
            "PARTSTUDIO" => {
                if let Err(e) = s.run(&AddElement {
                    id,
                    kind: NewElementKind::PartStudio,
                    name: Some(el.name.clone()),
                    after: None,
                }) {
                    er.notes.push(format!("cannot add the tab: {e}"));
                } else {
                    er.imported = true;
                    studios.push((i, id));
                }
            }
            "ASSEMBLY" => {
                if s.run(&AddElement {
                    id,
                    kind: NewElementKind::Assembly,
                    name: Some(el.name.clone()),
                    after: None,
                })
                .is_ok()
                {
                    er.imported = true;
                }
            }
            "VARIABLESTUDIO" => match variable_studio(&mut s, id, &raw.id, el, &elements) {
                Ok(notes) => {
                    er.imported = true;
                    er.notes.extend(notes);
                }
                Err(e) => er.notes.push(format!("cannot add the tab: {e}")),
            },
            "BILLOFMATERIALS" => {
                reports.push(None);
                continue;
            }
            _ => er.notes.push("no cadrs equivalent yet".into()),
        }
        reports.push(Some(er));
    }
    let needed = options.only.as_ref().map(|e| needed_studios(&elements, e));
    for (i, id) in derive_order(&elements, &studios) {
        let el = &elements[i];
        if needed.as_ref().is_some_and(|n| !n.contains(&el.id)) {
            continue;
        }
        let mut er = reports[i].take().unwrap_or_default();
        PartStudio::new(&mut s, id, &raw.id, el, vars.clone(), &mut er, options).run();
        reports[i] = Some(er);
    }
    // Assemblies once their Part Studios are there (not for a lone studio another document needs).
    if options.only.is_none() {
        crate::assembly::import_assemblies(&mut s, raw, &elements, &mut reports);
        // Part Studios Onshape designed in the context of an assembly here: each gets a context
        // of that assembly (around its instance, where Onshape places it) and is imported again
        // with it; then the assemblies again, for the parts that only build now.
        let mut again = false;
        // The frozen context entities each in-context studio names: a copy of a studio (a
        // duplicated tab) names the same ones, and has its context, though it isn't in the
        // assembly itself.
        let foreign: Vec<(usize, ElementId, std::collections::HashSet<String>)> = studios
            .iter()
            .filter_map(|&(i, id)| {
                let ids = in_context_entities(&elements[i]);
                (!ids.is_empty()).then_some((i, id, ids))
            })
            .collect();
        for (i, id, ids) in &foreign {
            let (i, id) = (*i, *id);
            let el = &elements[i];
            // Its own instance, else that of a studio naming the same context entities (whose
            // parts are then left out, as Onshape's context of it had them).
            let anchor = crate::assembly::context_anchor(raw, &elements, &el.id)
                .map(|a| (a, id))
                .or_else(|| {
                    foreign
                        .iter()
                        .filter(|(j, _, other)| *j != i && !other.is_disjoint(ids))
                        .find_map(|(j, other_id, _)| {
                            crate::assembly::context_anchor(raw, &elements, &elements[*j].id)
                                .map(|a| (a, *other_id))
                        })
                });
            let Some(((asm, inst, pose), left_out)) = anchor else {
                if let Some(er) = reports[i].as_mut() {
                    er.notes.push("made in context of an assembly that isn't in this document: its in-context features have no context".into());
                }
                continue;
            };
            let ctx = match cadrs_core::assembly::context::snapshot_with(
                &s.doc,
                asm,
                left_out,
                inst,
                pose.inverse(),
                0,
            ) {
                Ok(c) => c,
                Err(e) => {
                    if let Some(er) = reports[i].as_mut() {
                        er.notes.push(format!("its assembly context: {e}"));
                    }
                    continue;
                }
            };
            let Some(k) = s.doc.element_index(id) else {
                continue;
            };
            let mut fresh = cadrs_core::Element::part_studio(el.name.clone());
            fresh.id = id;
            // Onshape opens it in that context (the workspace's active one).
            fresh.open_context = Some(ctx.id);
            fresh.contexts = vec![ctx];
            s.doc.elements[k] = fresh;
            let mut er = ElementReport {
                name: el.name.clone(),
                kind: el.kind.clone(),
                imported: true,
                ..Default::default()
            };
            PartStudio::new(&mut s, id, &raw.id, el, vars.clone(), &mut er, options).run();
            reports[i] = Some(er);
            again = true;
        }
        if again {
            for e in s
                .doc
                .elements
                .iter_mut()
                .filter(|e| e.assembly_model().is_some())
            {
                e.assembly = Default::default();
            }
            for (i, el) in elements.iter().enumerate() {
                if el.kind == "ASSEMBLY" {
                    reports[i] = Some(ElementReport {
                        name: el.name.clone(),
                        kind: el.kind.clone(),
                        imported: true,
                        ..Default::default()
                    });
                }
            }
            crate::assembly::import_assemblies(&mut s, raw, &elements, &mut reports);
        }
    }
    report.elements.extend(reports.into_iter().flatten());
    if s.doc.elements.is_empty() {
        s.run(&AddElement {
            id: ElementId::from_u128(stable_u128(&[&raw.id, "empty"])),
            kind: NewElementKind::PartStudio,
            name: Some("Part Studio 1".into()),
            after: None,
        })
        .ok();
    }
    report.cadrs_id = Some(s.doc.id.0.to_string());
    Imported {
        doc: s.doc,
        meta,
        report,
    }
}

/// The Part Studios in an order where a studio another one derives from (in this document)
/// comes first; otherwise tab order.
/// Part Studio `el` and the studios of this document it derives from, directly or not.
fn needed_studios(elements: &[RawElement], el: &str) -> Vec<String> {
    let mut out = vec![el.to_string()];
    let mut i = 0;
    while i < out.len() {
        if let Some(e) = elements.iter().find(|e| e.id == out[i]) {
            for src in same_doc_sources(e) {
                if !out.contains(&src) {
                    out.push(src);
                }
            }
        }
        i += 1;
    }
    out
}

/// The Part Studios of this document that `el` derives from.
fn same_doc_sources(el: &RawElement) -> Vec<String> {
    el.features()
        .and_then(|f| f["features"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter(|f| f["featureType"].as_str() == Some("importDerived"))
        .filter_map(|f| {
            let ns = crate::features::derived_namespace(f)?;
            match crate::features::namespace_ref(ns) {
                (None, Some(e)) => Some(e),
                _ => None,
            }
        })
        .collect()
}

fn derive_order(
    elements: &[RawElement],
    studios: &[(usize, ElementId)],
) -> Vec<(usize, ElementId)> {
    let sources = |el: &RawElement| -> Vec<String> {
        el.features()
            .and_then(|f| f["features"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|f| f["featureType"].as_str() == Some("importDerived"))
            .filter_map(|f| {
                let ns = crate::features::derived_namespace(f)?;
                match crate::features::namespace_ref(ns) {
                    (None, Some(e)) => Some(e),
                    _ => None,
                }
            })
            .collect()
    };
    let mut left: Vec<(usize, ElementId)> = studios.to_vec();
    let mut out = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|(i, _)| {
            sources(&elements[*i])
                .iter()
                .all(|src| !left.iter().any(|(j, _)| elements[*j].id == *src))
        });
        // A cycle: take them in tab order (the Derived features will report it).
        out.push(left.remove(ready.unwrap_or(0)));
    }
    out
}

/// The imported Part Studio `element` of scraped document `doc` (under `root`): from this run,
/// else imported now (only that studio and its same-document sources, not saved).
pub(crate) fn load_source(
    root: &std::path::Path,
    doc: &str,
    element: &str,
) -> Option<Arc<crate::eval::SourceCtx>> {
    if let Some(s) = crate::eval::source(doc, element) {
        return Some(s);
    }
    static BUSY: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if BUSY.lock().ok()?.contains(&doc.to_string()) {
        return None;
    }
    let raw = crate::raw::documents(root)
        .into_iter()
        .find(|d| d.id == doc)?;
    BUSY.lock().ok()?.push(doc.to_string());
    let _ = nested_import(|| {
        import_document(&raw, "import", &Options::nested(Some(element.to_string())))
    });
    BUSY.lock().ok()?.retain(|d| d != doc);
    crate::eval::source(doc, element)
}

/// Seconds since the epoch of an Onshape timestamp (`2026-09-14T08:31:12.345Z`).
fn timestamp(s: Option<&str>) -> Option<i64> {
    let s = s?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.trim_end_matches('Z').split(':');
    let (hh, mm) = (
        t.next()?.parse::<i64>().ok()?,
        t.next()?.parse::<i64>().ok()?,
    );
    let ss = t.next()?.split('.').next()?.parse::<i64>().ok()?;
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

/// A variable: its kind and expression.
#[derive(Debug, Clone)]
pub struct Var {
    kind: String,
    expr: String,
}

/// An Onshape Variable Studio, as a cadrs Variable Studio tab: the Part Studios name its
/// variables, and follow them. Rows it has from another Variable Studio (Insert Variable
/// Studio) come as rows of its own, unless a studio of the document defines them.
fn variable_studio(
    s: &mut DocStudio,
    id: ElementId,
    doc_id: &str,
    el: &RawElement,
    elements: &[RawElement],
) -> Result<Vec<String>, CommandError> {
    use cadrs_core::variable_studio::{SetVariableStudio, StudioVariable, VariableStudio};
    s.run(&AddElement {
        id,
        kind: NewElementKind::VariableStudio,
        name: Some(el.name.clone()),
        after: None,
    })?;
    let sets = |el: &RawElement| -> Vec<Value> {
        read_json(&el.dir.join("variables.json"))
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
    };
    // The names the document's studios define themselves.
    let own: Vec<String> = elements
        .iter()
        .filter(|e| e.kind == "VARIABLESTUDIO")
        .flat_map(&sets)
        .filter(|set| set["variableStudioReference"].is_null())
        .flat_map(|set| set["variables"].as_array().cloned().unwrap_or_default())
        .filter_map(|v| v["name"].as_str().map(String::from))
        .collect();
    let mut notes = Vec::new();
    let mut vars: HashMap<String, Var> = HashMap::new();
    let mut env: Vec<(String, VarValue)> = Vec::new();
    let mut rows = Vec::new();
    for set in sets(el) {
        let inserted = !set["variableStudioReference"].is_null();
        for var in set["variables"].as_array().into_iter().flatten() {
            let (Some(name), Some(expr)) = (var["name"].as_str(), var["expression"].as_str())
            else {
                continue;
            };
            let kind = var["type"].as_str().unwrap_or("ANY");
            vars.insert(
                name.to_string(),
                Var {
                    kind: kind.to_string(),
                    expr: expr.to_string(),
                },
            );
            if inserted && own.iter().any(|n| n == name) {
                continue;
            }
            let table: HashMap<String, String> = vars
                .iter()
                .map(|(k, v)| (k.clone(), v.expr.clone()))
                .collect();
            let (var_type, q) = match kind {
                "LENGTH" => (VariableType::Length, Quantity::Length),
                "ANGLE" => (VariableType::Angle, Quantity::Angle),
                "NUMBER" => (VariableType::Number, Quantity::Count),
                _ => (
                    VariableType::Any,
                    match crate::expr::eval(expr, &table) {
                        Ok(x) if x.angle => Quantity::Angle,
                        Ok(x) if x.len == 1 => Quantity::Length,
                        _ => Quantity::Count,
                    },
                ),
            };
            let Some(value) = eval_expr(expr, q, &vars) else {
                notes.push(format!("#{name}: cannot evaluate {expr:?}"));
                continue;
            };
            let x = VariableFeature {
                name: name.to_string(),
                var_type,
                expr: keep_expr(expr, q, value, &env),
                value,
                kind: VariableKind::of(q),
                description: var["description"].as_str().unwrap_or_default().to_string(),
            };
            if let Some(problem) = x.problem() {
                notes.push(format!("#{name}: {problem}"));
                continue;
            }
            env.push((name.to_string(), VarValue { value, quantity: q }));
            rows.push(StudioVariable {
                id: uuid::Uuid::from_u128(stable_u128(&[doc_id, &el.id, name])),
                var: x,
            });
        }
    }
    let studio = VariableStudio {
        variables: rows,
        ..Default::default()
    };
    let set = SetVariableStudio::new(s.document(), id, studio, "Variable Studio");
    s.run(&set)?;
    Ok(notes)
}

/// The document's Variable Studio variables.
fn variables(elements: &[RawElement]) -> HashMap<String, Var> {
    let mut out = HashMap::new();
    for el in elements.iter().filter(|e| e.kind == "VARIABLESTUDIO") {
        let Some(v) = read_json(&el.dir.join("variables.json")) else {
            continue;
        };
        for set in v.as_array().into_iter().flatten() {
            for var in set["variables"].as_array().into_iter().flatten() {
                if let (Some(name), Some(expr)) = (var["name"].as_str(), var["expression"].as_str())
                {
                    out.insert(
                        name.to_string(),
                        Var {
                            kind: var["type"].as_str().unwrap_or("ANY").to_string(),
                            expr: expr.to_string(),
                        },
                    );
                }
            }
        }
    }
    out
}

/// Evaluates an Onshape expression: `#name` variables are replaced by their values (with
/// units), then cadrs's evaluator reads it. Lengths in mm, angles in degrees.
pub fn eval_expr(expr: &str, q: Quantity, vars: &HashMap<String, Var>) -> Option<f64> {
    let table: HashMap<String, String> = vars
        .iter()
        .map(|(k, v)| (k.clone(), v.expr.clone()))
        .collect();
    if let Ok(x) = crate::expr::eval(expr, &table) {
        let plain = x.len == 0 && !x.angle;
        return match q {
            Quantity::Length if x.len == 1 || plain => Some(x.v),
            Quantity::Angle if x.angle => Some(x.v.to_degrees()),
            Quantity::Angle if plain => Some(x.v),
            Quantity::Count if plain => Some(x.v),
            _ => None,
        };
    }
    eval(&normalize(&substitute(expr, vars, 0)?), q).ok()
}

/// The text a cadrs field keeps for the Onshape expression `onshape`, which the importer read
/// as `value` (mm, degrees or a number): the expression itself, in cadrs's spelling, when cadrs
/// evaluates it to the same value with the variables defined above it (`env`), so that the field
/// follows them; else the number.
pub(crate) fn keep_expr(
    onshape: &str,
    q: Quantity,
    value: f64,
    env: &[(String, VarValue)],
) -> String {
    let literal = VariableKind::of(q).literal(value);
    let units = Units::default();
    let same = |t: &str, env: &[(String, VarValue)]| {
        units
            .eval_vars(t, q, &env)
            .is_ok_and(|x| (x - value).abs() <= 1e-9 * value.abs().max(1.0))
    };
    // (Onshape's `2 * inch` leaves two spaces.)
    let text = normalize(onshape.trim()).replace("  ", " ");
    let spellings = [
        Some(text.clone()),
        cadrs_sketch::units::without_unit_after_variable(&text),
    ];
    for t in spellings.into_iter().flatten() {
        if t.is_empty() || !same(&t, env) {
            continue;
        }
        // With a variable, the same now may not stay the same where the two read a function
        // differently (Onshape's trigonometry takes a plain number as radians, cadrs's as
        // degrees; its rounding of a length needs no step): such an expression stays a number.
        const DIFFER: [&str; 10] = [
            "sin(", "cos(", "tan(", "asin(", "acos(", "atan(", "atan2(", "floor(", "ceil(",
            "round(",
        ];
        if cadrs_sketch::units::names_variable(&t) && DIFFER.iter().any(|f| t.contains(f)) {
            continue;
        }
        return t;
    }
    literal
}

/// Onshape's unit spellings in cadrs's: units are values there (`9.6*mm`, `2 * inch`).
fn normalize(expr: &str) -> String {
    const UNITS: [(&str, &str); 14] = [
        ("millimeter", "mm"),
        ("centimeter", "cm"),
        ("meter", "m"),
        ("inch", "in"),
        ("foot", "ft"),
        ("feet", "ft"),
        ("degree", "deg"),
        ("radian", "rad"),
        ("mm", "mm"),
        ("cm", "cm"),
        ("in", "in"),
        ("ft", "ft"),
        ("deg", "deg"),
        ("rad", "rad"),
    ];
    let mut out = String::with_capacity(expr.len());
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // `*` followed by a unit word: drop the `*`.
        if b[i] == b'*' {
            let rest = expr[i + 1..].trim_start();
            let word: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphabetic())
                .collect();
            let unit = UNITS
                .iter()
                .find(|(from, _)| word == *from || word == format!("{from}s"))
                .map(|(_, to)| *to)
                .or((word == "m").then_some("m"));
            if let Some(u) = unit {
                out.push(' ');
                out.push_str(u);
                i = expr.len() - rest.len() + word.len();
                continue;
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn substitute(expr: &str, vars: &HashMap<String, Var>, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let mut out = String::new();
    let mut chars = expr.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '#' {
            out.push(c);
            continue;
        }
        let mut name = String::new();
        while let Some(&n) = chars.peek() {
            if n.is_alphanumeric() || n == '_' {
                name.push(n);
                chars.next();
            } else {
                break;
            }
        }
        let var = vars.get(&name)?;
        let inner = substitute(&var.expr, vars, depth + 1)?;
        let text = match var.kind.as_str() {
            "LENGTH" => format!("({} mm)", eval(&inner, Quantity::Length).ok()?),
            "ANGLE" => format!("({} deg)", eval(&inner, Quantity::Angle).ok()?),
            "NUMBER" => format!(
                "({})",
                eval(&inner, Quantity::Count)
                    .or_else(|_| eval(&inner, Quantity::Angle))
                    .ok()?
            ),
            // Anything: a length if it reads as one with units, else a plain number.
            _ => match eval(&inner, Quantity::Length) {
                Ok(v) if has_unit(&inner) => format!("({v} mm)"),
                Ok(v) => format!("({v})"),
                Err(_) => format!("({} deg)", eval(&inner, Quantity::Angle).ok()?),
            },
        };
        out.push_str(&text);
    }
    Some(out)
}

fn has_unit(s: &str) -> bool {
    ["mm", "cm", "m", "in", "ft", "\""]
        .iter()
        .any(|u| s.contains(u))
}

/// A Part Studio being imported.
pub(crate) struct PartStudio<'a> {
    pub(crate) s: &'a mut DocStudio,
    pub(crate) el: ElementId,
    doc_id: &'a str,
    pub(crate) raw: &'a RawElement,
    pub(crate) vars: HashMap<String, Var>,
    pub(crate) report: &'a mut ElementReport,
    /// Onshape feature id → cadrs feature.
    pub(crate) features: HashMap<String, FeatureId>,
    /// Onshape sketch feature id → its id maps and final geometry.
    pub(crate) sketches: HashMap<String, (SketchMap, Sketch)>,
    /// The model as of the last rebuild, and how many features it covers.
    /// (The features it was built from: an edit that keeps their count must rebuild too.)
    pub(crate) built: Option<(
        Vec<cadrs_core::document::Feature>,
        Arc<cadrs_core::rebuild::Build>,
    )>,
    pub(crate) options: &'a Options,
    /// Its Derived features' sources (to resolve queries on derived parts).
    pub(crate) derived: crate::eval::DerivedSources,
    /// The parts of its assembly contexts (`managed-in-context-design.md`), for the features
    /// Onshape made in context.
    context: Vec<Part>,
    /// Onshape's vertices and edges of the final parts by topology id (mm), from
    /// `bodydetails.json`: where a sketch's bare topology ids are.
    model_points: HashMap<String, Vec<[f64; 3]>>,
}

impl<'a> PartStudio<'a> {
    fn new(
        s: &'a mut DocStudio,
        el: ElementId,
        doc_id: &'a str,
        raw: &'a RawElement,
        vars: HashMap<String, Var>,
        report: &'a mut ElementReport,
        options: &'a Options,
    ) -> Self {
        let context = cadrs_core::assembly::context::parts(&s.doc, el, |_, f| {
            Some(cadrs_core::rebuild::build(f))
        })
        .0;
        let model_points = read_json(&raw.dir.join("bodydetails.json"))
            .map(|d| body_topology(&d))
            .unwrap_or_default();
        Self {
            s,
            el,
            doc_id,
            raw,
            vars,
            report,
            features: HashMap::new(),
            sketches: HashMap::new(),
            built: None,
            options,
            derived: HashMap::new(),
            context,
            model_points,
        }
    }

    /// A query model of `parts` with this studio's features, sketches and derived sources.
    pub(crate) fn model<'m>(&'m self, parts: &'m [Part]) -> crate::eval::Model<'m> {
        let doc = self
            .s
            .doc
            .element(self.el)
            .map(|e| e.features())
            .unwrap_or(&[]);
        let curves = self
            .built
            .as_ref()
            .map(|(_, b)| {
                b.curves
                    .iter()
                    .map(|(id, c)| (*id, c.polylines()))
                    .collect()
            })
            .unwrap_or_default();
        crate::eval::Model::new(parts, &self.features, &self.sketches)
            .with_derived(&self.derived)
            .with_doc(doc)
            .with_curves(curves)
    }

    /// A JSON file Onshape gave for this Part Studio (`bodydetails.json`, …).
    pub(crate) fn raw_json(&self, name: &str) -> Option<Value> {
        read_json(&self.raw.dir.join(name))
    }

    /// The folder of all scraped documents.
    pub(crate) fn raw_root(&self) -> Option<std::path::PathBuf> {
        Some(self.raw.dir.parent()?.parent()?.to_path_buf())
    }

    /// This document's Onshape id.
    pub(crate) fn doc_id(&self) -> &str {
        self.doc_id
    }

    /// A Blob tab of this document: its file name and bytes.
    pub(crate) fn blob(&self, element: &str) -> Option<(String, Vec<u8>)> {
        let doc_dir = self.raw.dir.parent()?;
        let elements = read_json(&doc_dir.join("elements.json"))?;
        let name = elements
            .as_array()?
            .iter()
            .find(|e| e["id"].as_str() == Some(element))?["name"]
            .as_str()?
            .to_string();
        let bytes = std::fs::read(doc_dir.join(element).join("blob.bin")).ok()?;
        Some((name, bytes))
    }

    pub(crate) fn feature_id(&self, onshape: &str) -> FeatureId {
        FeatureId::from_u128(stable_u128(&[self.doc_id, &self.raw.id, onshape]))
    }

    /// How many features the Part Studio has so far.
    fn feature_count(&self) -> usize {
        self.s
            .doc
            .element(self.el)
            .map_or(0, |e| e.features().len())
    }

    /// The parts as the features so far build them (those above the rollback bar, once the
    /// import has put it where Onshape's is).
    pub(crate) fn parts(&mut self) -> Vec<Part> {
        let feats = self
            .s
            .doc
            .element(self.el)
            .map(|e| {
                // (With the Variable Studios' variables it names, as the app builds it.)
                let mut feats = e.studio_features();
                feats.extend_from_slice(&e.features()[..e.rollback_index()]);
                feats
            })
            .unwrap_or_default();
        let fresh = matches!(&self.built, Some((f, _)) if *f == feats);
        if !fresh {
            // Debugging a rebuild that hangs: the features about to be built, as RON.
            // (`CADRS_ONSHAPE_DUMP_ELEMENT=<element id>`: that Part Studio's only; else the
            // last one rebuilt is what the file ends up holding.)
            if let Some(path) = std::env::var_os("CADRS_ONSHAPE_DUMP")
                && std::env::var("CADRS_ONSHAPE_DUMP_ELEMENT").map_or(true, |e| {
                    self.raw.dir.file_name().and_then(|n| n.to_str()) == Some(e.as_str())
                })
                && let Ok(text) = ron::ser::to_string(&feats)
            {
                std::fs::write(path, text).ok();
            }
            let started = std::time::Instant::now();
            let build = cadrs_core::rebuild::build(&feats);
            if std::env::var_os("CADRS_ONSHAPE_TRACE").is_some() {
                eprintln!(
                    "    rebuild of {} features: {:.3} s",
                    feats.len(),
                    started.elapsed().as_secs_f64()
                );
            }
            self.built = Some((feats, build));
        }
        self.built
            .as_ref()
            .map(|(_, b)| b.parts.clone())
            .unwrap_or_default()
    }

    /// The frame of mate connector feature `c` in the model as it is now.
    pub(crate) fn connector_frame(&mut self, c: FeatureId) -> Option<cadrs_sketch::PlaneFrame> {
        self.parts();
        self.built.as_ref()?.1.connectors.get(&c).copied()
    }

    /// The plane a pick is: a default plane, or a Plane feature imported before
    /// (`<feature>.planeOp`) where the model as built so far has it.
    pub(crate) fn plane_ref(&mut self, pick: &Pick) -> Option<PlaneRef> {
        if let Some(p) = pick.default_plane() {
            return Some(p);
        }
        let Pick::Query(q) = pick else { return None };
        let op = q.get("operationId")?.as_str()?;
        let id = *self.features.get(op.strip_suffix(".planeOp")?)?;
        self.parts();
        let frame = *self.built.as_ref()?.1.planes.get(&id)?;
        Some(PlaneRef::Feature(cadrs_sketch::FeaturePlane::new(
            id.0, frame,
        )))
    }

    /// A query in brief, for debugging: `TYPE:QUERY(op feature, imported?)` with what it was
    /// derived from.
    pub(crate) fn describe(&self, q: &crate::query::Value) -> String {
        use crate::query::Value as Q;
        let t = |k: &str| q.get(k).and_then(Q::as_str).unwrap_or("?").to_string();
        let op = q.get("operationId").and_then(Q::as_str).unwrap_or("");
        let fid = crate::refs::op_feature(op);
        let known = if op.is_empty() {
            String::new()
        } else if self.sketches.contains_key(fid) {
            "(sketch)".into()
        } else if self.features.contains_key(fid) {
            "(imported)".into()
        } else {
            "(NOT imported)".into()
        };
        let mut s = format!("{}:{}{}", t("entityType"), t("queryType"), known);
        let derived: Vec<&Q> = match q.get("derivedFrom") {
            Some(Q::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
            None => Vec::new(),
        };
        if !derived.is_empty() {
            s += &format!(
                "<{}>",
                derived
                    .iter()
                    .map(|d| self.describe(d))
                    .collect::<Vec<_>>()
                    .join(",")
            );
        }
        s
    }

    /// What a region query names: its sketch (Onshape and cadrs ids), the cadrs sketch, and
    /// the curves around the region: the sketch entities it mentions and, where it names model
    /// edges next to the region (a sketch curve crossing the face it is drawn on is cut by the
    /// face's edges, which cadrs imprints on the sketch), the imprinted edges they match.
    #[allow(clippy::type_complexity)]
    fn region_curves(
        &mut self,
        q: &crate::query::Value,
    ) -> Option<(
        String,
        FeatureId,
        SketchMap,
        cadrs_core::document::SketchFeature,
        std::collections::BTreeSet<cadrs_sketch::CurveId>,
    )> {
        use crate::query::Value as Q;
        let op = q.get("operationId").and_then(Q::as_str)?;
        let sk = refs::op_feature(op).to_string();
        let (map, _) = self.sketches.get(&sk)?;
        let (sid, map) = (map.feature, map.clone());
        let feature = self.s.doc.element(self.el)?.feature(sid)?.sketch()?.clone();
        let g = &feature.geometry;
        let mut ids = std::collections::BTreeSet::new();
        refs::sketch_entities(q, &sk, &mut ids);
        let mut curves: std::collections::BTreeSet<cadrs_sketch::CurveId> = ids
            .iter()
            .filter_map(|i| map.curves.get(i).copied())
            .collect();
        if !g.imprint.is_empty()
            && let Some(plane) = feature.plane
        {
            let frame = plane.frame();
            let n = cross(frame.u, frame.v);
            let mut edges = Vec::new();
            model_edges(q, &sk, &mut edges);
            let parts = self.parts();
            let model = self.model(&parts);
            for e in edges {
                for ent in model.eval(e) {
                    let crate::eval::Ent::Edge(pi, ei) = ent else {
                        continue;
                    };
                    let pts: Vec<cadrs_sketch::Vec2> = parts[pi].solid.edges[ei]
                        .points
                        .iter()
                        .filter_map(|p| {
                            let d = [
                                p[0] - frame.origin[0],
                                p[1] - frame.origin[1],
                                p[2] - frame.origin[2],
                            ];
                            (dot(d, n).abs() < 1e-3)
                                .then(|| cadrs_sketch::Vec2::new(dot(d, frame.u), dot(d, frame.v)))
                        })
                        .collect();
                    if pts.len() < 2 {
                        continue;
                    }
                    for im in &g.imprint {
                        if pts.iter().all(|p| imprint_distance(&im.shape, *p) < 1e-3) {
                            curves.insert(im.id);
                        }
                    }
                }
            }
        }
        Some((sk, sid, map, feature, curves))
    }

    /// A region query that names no drawn sketch curve: a region bounded only by the edges of
    /// the face(s) the sketch lies on, which Onshape offers but cadrs doesn't (a face's own
    /// outline is not a sketch region there). It is that face: the coplanar face whose
    /// outline has the imprinted edges the query names (or the sketch's own face).
    pub(crate) fn face_region(
        &mut self,
        q: &crate::query::Value,
        notes: &mut Vec<String>,
    ) -> Option<FaceOrRegion> {
        self.face_region_or_hole(q, notes, Hole::No)
    }

    /// The region inside a hole of the face a sketch is on, where a region query names model
    /// edges only and one hole of the face is the only loop with an edge for each of them
    /// (Onshape's region there has the hole's outline for its own; cadrs's sketch gets it
    /// drawn). To try before [`Self::region_of`], which finds the face's own region by the
    /// same edges.
    ///
    /// With `most`, the hole with the most of the named edges, where the others are on the
    /// face's other holes (Onshape names edges next to a region besides its own): for a query
    /// whose region by [`Self::region_of`] can't be Onshape's, see [`Self::outline_unnamed`].
    pub(crate) fn hole_region(
        &mut self,
        q: &crate::query::Value,
        notes: &mut Vec<String>,
        most: bool,
    ) -> Option<cadrs_core::document::RegionRef> {
        let hole = if most { Hole::Most } else { Hole::Only };
        match self.face_region_or_hole(q, notes, hole)? {
            FaceOrRegion::Region(r) => Some(r),
            FaceOrRegion::Face(_) => None,
        }
    }

    /// Whether a region cadrs found for a query can't be Onshape's: the query names none of the
    /// curves of its outline (Onshape names edges around a region, its own among them), or
    /// leaves out a drawn one.
    pub(crate) fn outline_unnamed(
        &mut self,
        q: &crate::query::Value,
        regions: &[cadrs_core::document::RegionRef],
    ) -> bool {
        let Some((_, _, _, _, curves)) = self.region_curves(q) else {
            return false;
        };
        regions.iter().any(|r| {
            !r.curves.iter().any(|c| curves.contains(c))
                || r.curves
                    .iter()
                    .any(|c| !cadrs_sketch::is_synthetic(*c) && !curves.contains(c))
        })
    }

    /// [`Self::face_region`]; with a `hole` to look for, [`Self::hole_region`].
    fn face_region_or_hole(
        &mut self,
        q: &crate::query::Value,
        notes: &mut Vec<String>,
        hole: Hole,
    ) -> Option<FaceOrRegion> {
        let only_hole = hole != Hole::No;
        let (sk, sid, _, feature, curves) = self.region_curves(q)?;
        let g = &feature.geometry;
        // Drawn curves named too: only when the named face edges can say which face (cadrs found
        // no region with those curves, so they don't bound it; Onshape names neighbours too).
        let drawn_named = curves
            .iter()
            .any(|c| g.curves.get(*c).is_some_and(|c| !c.construction));
        if drawn_named && !g.imprint.iter().any(|im| curves.contains(&im.id)) {
            return None;
        }
        let plane = feature.plane?;
        let frame = plane.frame();
        let n = cross(frame.u, frame.v);
        let parts = self.parts();
        let wanted: Vec<&cadrs_sketch::Imprint> = g
            .imprint
            .iter()
            .filter(|im| curves.contains(&im.id))
            .collect();
        // The model edges the query names, in the sketch's plane (their middles): where none
        // of them is imprinted on the sketch (cadrs imprints the edges of the face the sketch
        // is on, Onshape those of every face in its plane), they say which face.
        let named: Vec<cadrs_sketch::Vec2> = if wanted.is_empty() {
            let mut edges = Vec::new();
            model_edges(q, &sk, &mut edges);
            let model = self.model(&parts);
            edges
                .into_iter()
                .flat_map(|e| model.eval(e))
                .filter_map(|ent| {
                    let crate::eval::Ent::Edge(pi, ei) = ent else {
                        return None;
                    };
                    let pts = &parts[pi].solid.edges[ei].points;
                    let on = |p: &[f64; 3]| {
                        let d = [
                            p[0] - frame.origin[0],
                            p[1] - frame.origin[1],
                            p[2] - frame.origin[2],
                        ];
                        (dot(d, n).abs() < 1e-3)
                            .then(|| cadrs_sketch::Vec2::new(dot(d, frame.u), dot(d, frame.v)))
                    };
                    if !pts.iter().all(|p| on(p).is_some()) {
                        return None;
                    }
                    on(&pts[pts.len() / 2])
                })
                .collect()
        } else {
            Vec::new()
        };
        // Each model edge the query names, as the middles of the edges it may be (a query
        // cadrs can't narrow to one edge gives several).
        let groups: Vec<Vec<cadrs_sketch::Vec2>> = if only_hole {
            if curves.iter().any(|c| g.curves.get(*c).is_some()) {
                return None;
            }
            let mut edges = Vec::new();
            model_edges(q, &sk, &mut edges);
            let model = self.model(&parts);
            edges
                .into_iter()
                .map(|e| {
                    model
                        .eval(e)
                        .into_iter()
                        .filter_map(|ent| {
                            let crate::eval::Ent::Edge(pi, ei) = ent else {
                                return None;
                            };
                            let pts = &parts[pi].solid.edges[ei].points;
                            let p = pts.get(pts.len() / 2)?;
                            let d = [
                                p[0] - frame.origin[0],
                                p[1] - frame.origin[1],
                                p[2] - frame.origin[2],
                            ];
                            (dot(d, n).abs() < 1e-3)
                                .then(|| cadrs_sketch::Vec2::new(dot(d, frame.u), dot(d, frame.v)))
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        } else {
            Vec::new()
        };
        if only_hole && (groups.is_empty() || groups.iter().any(|g| g.is_empty())) {
            return None;
        }
        let mut best: Option<(usize, usize, usize)> = None;
        for (pi, part) in parts.iter().enumerate() {
            for (fi, face) in part.solid.faces.iter().enumerate() {
                let Some(pl) = face.plane else { continue };
                let fnrm = cross(pl.u, pl.v);
                let d = [
                    pl.origin[0] - frame.origin[0],
                    pl.origin[1] - frame.origin[1],
                    pl.origin[2] - frame.origin[2],
                ];
                if dot(fnrm, n) < 1.0 - 1e-6 || dot(d, n).abs() > 1e-3 {
                    continue;
                }
                let score = if wanted.is_empty() && named.is_empty() {
                    usize::from(matches!(plane, PlaneRef::Face(fp) if fp.face == face.name))
                } else {
                    let loops: Vec<Vec<cadrs_sketch::Vec2>> = face
                        .loops
                        .iter()
                        .map(|l| {
                            l.iter()
                                .map(|p| {
                                    let d = [
                                        p[0] - frame.origin[0],
                                        p[1] - frame.origin[1],
                                        p[2] - frame.origin[2],
                                    ];
                                    cadrs_sketch::Vec2::new(dot(d, frame.u), dot(d, frame.v))
                                })
                                .collect()
                        })
                        .collect();
                    wanted
                        .iter()
                        .filter(|im| on_loops(&loops, imprint_point(&im.shape)))
                        .count()
                        + named.iter().filter(|p| on_loops(&loops, **p)).count()
                };
                if score > 0 && best.is_none_or(|(s, _, _)| score > s) {
                    best = Some((score, pi, fi));
                }
            }
        }
        let (_, pi, fi) = best?;
        let part = &parts[pi];
        let face = &part.solid.faces[fi];
        let to2 = |p: &[f64; 3]| {
            let d = [
                p[0] - frame.origin[0],
                p[1] - frame.origin[1],
                p[2] - frame.origin[2],
            ];
            cadrs_sketch::Vec2::new(dot(d, frame.u), dot(d, frame.v))
        };
        let loops: Vec<Vec<cadrs_sketch::Vec2>> = face
            .loops
            .iter()
            .map(|l| l.iter().map(to2).collect())
            .collect();
        // The named edges all on one hole of the face: the region inside that hole, which
        // cadrs has once the hole's outline is drawn in the sketch.
        let outer = (0..loops.len()).max_by(|a, b| {
            polygon_area(&loops[*a])
                .abs()
                .total_cmp(&polygon_area(&loops[*b]).abs())
        });
        let hole = if only_hole {
            // How many of the named edges each loop has one for.
            let has: Vec<usize> = (0..loops.len())
                .map(|i| {
                    groups
                        .iter()
                        .filter(|g| {
                            g.iter()
                                .any(|p| on_loops(std::slice::from_ref(&loops[i]), *p))
                        })
                        .count()
                })
                .collect();
            let found = match hole {
                // The one loop with an edge for every named one.
                Hole::Only => {
                    let mut all = (0..loops.len()).filter(|i| has[*i] == groups.len());
                    all.next().filter(|_| all.next().is_none())
                }
                // The loop with the most, the outline with none and no named edge elsewhere.
                _ => {
                    let most = (0..loops.len()).max_by_key(|i| has[*i]);
                    most.filter(|m| {
                        has[*m] >= 2
                            && has.iter().filter(|h| **h == has[*m]).count() == 1
                            && outer.is_none_or(|o| has[o] == 0)
                            && groups.iter().all(|g| on_loops(&loops, g[0]))
                    })
                }
            };
            match found {
                Some(i) if Some(i) != outer => Some(i),
                _ => return None,
            }
        } else {
            (0..loops.len()).filter(|i| Some(*i) != outer).find(|i| {
                !wanted.is_empty()
                    && wanted.iter().all(|im| {
                        on_loops(std::slice::from_ref(&loops[*i]), imprint_point(&im.shape))
                    })
            })
        };
        if let Some(h) = hole {
            let outline: Vec<cadrs_sketch::ImprintShape> = g
                .imprint
                .iter()
                .filter(|im| on_loops(std::slice::from_ref(&loops[h]), imprint_point(&im.shape)))
                .map(|im| im.shape)
                .collect();
            let before: std::collections::HashSet<cadrs_sketch::CurveId> =
                g.curves.keys().collect();
            let ops: Vec<cadrs_sketch::SketchOp> = outline.iter().map(drawn).collect();
            self.s
                .run(&cadrs_core::commands::EditSketch {
                    element: self.el,
                    feature: sid,
                    op: cadrs_sketch::SketchOp::Batch(ops),
                })
                .ok()?;
            let g2 = sketch::sketch_of(self.s, self.el, sid).ok()?;
            let new: std::collections::BTreeSet<cadrs_sketch::CurveId> =
                g2.curves.keys().filter(|c| !before.contains(c)).collect();
            let r = refs::region_with(sid, &g2, &new)?;
            notes.push("a region inside a hole of the face was selected: the hole's outline is drawn in the sketch".into());
            return Some(FaceOrRegion::Region(r));
        }
        Some(FaceOrRegion::Face(cadrs_core::document::FaceRef {
            part: part.id,
            face: face.name,
            seed: part.solid.face_point(fi).unwrap_or([0.0; 3]),
        }))
    }

    /// The sketch region a region query picks. Besides the sketch entities around it, the
    /// query may name model edges next to it (a sketch curve crossing the face it is drawn on
    /// is cut by the face's edges, which cadrs imprints on the sketch): those are found in the
    /// model and matched to the sketch's imprinted edges.
    pub(crate) fn region_of(
        &mut self,
        q: &crate::query::Value,
    ) -> Vec<cadrs_core::document::RegionRef> {
        self.region_of_one(q).into_iter().flatten().collect()
    }

    /// See [`Self::region_of`]: `Some(regions)` (several when Onshape's one region is cut in
    /// pieces in cadrs).
    fn region_of_one(
        &mut self,
        q: &crate::query::Value,
    ) -> Option<Vec<cadrs_core::document::RegionRef>> {
        use crate::query::Value as Q;
        let (sk, sid, map, feature, curves) = self.region_curves(q)?;
        let g = &feature.geometry;
        // The side of each named sketch line the region is on (the ±1 of Onshape's topology
        // disambiguation).
        let mut sides: Vec<(cadrs_sketch::CurveId, f64)> = Vec::new();
        // The curves the region's own boundary entries name (not the ones nested in their
        // disambiguation, which name neighbours).
        let mut direct: std::collections::BTreeSet<cadrs_sketch::CurveId> =
            std::collections::BTreeSet::new();
        // The same, in the query's order.
        let mut order: Vec<cadrs_sketch::CurveId> = Vec::new();
        // Which piece of a named line bounds the region: (the line, the curve crossing it at
        // the piece's end, -1 for the piece's start or +1 for its end).
        let mut ends: Vec<(cadrs_sketch::CurveId, cadrs_sketch::CurveId, f64)> = Vec::new();
        // How many edges the query lists around the region (its boundary's size in Onshape).
        let mut entries = 0;
        // How many of those edges are on each sketch curve.
        let mut times: HashMap<cadrs_sketch::CurveId, usize> = HashMap::new();
        for d in q
            .get("disambiguationData")
            .map(Q::items)
            .unwrap_or_default()
        {
            if d.get("disambiguationType").and_then(Q::as_str) != Some("TOPOLOGY") {
                continue;
            }
            for e in d.get("entities").map(Q::items).unwrap_or_default() {
                entries += 1;
                let (eq, sign) = match e {
                    Q::Array(pair) => (pair.first(), pair.get(1).and_then(Q::as_f64)),
                    other => (Some(other), None),
                };
                let Some(c) = eq
                    .and_then(|eq| refs::own_sketch_entity(eq, &sk))
                    .and_then(|i| map.curves.get(&i).copied())
                else {
                    continue;
                };
                direct.insert(c);
                order.push(c);
                *times.entry(c).or_insert(0) += 1;
                // The boundary edge's own disambiguation: the vertex at one of its ends, as
                // the crossing of its curve with another (a line a circle cuts in pieces: the
                // piece that starts, -1, or ends, +1, at that crossing).
                if let Some(eq) = eq {
                    for d2 in eq
                        .get("disambiguationData")
                        .map(Q::items)
                        .unwrap_or_default()
                    {
                        if d2.get("disambiguationType").and_then(Q::as_str) != Some("TOPOLOGY") {
                            continue;
                        }
                        for v in d2.get("entities").map(Q::items).unwrap_or_default() {
                            let Q::Array(pair) = v else { continue };
                            let (Some(vq), Some(end)) =
                                (pair.first(), pair.get(1).and_then(Q::as_f64))
                            else {
                                continue;
                            };
                            let mut ids = std::collections::BTreeSet::new();
                            refs::sketch_entities(vq, &sk, &mut ids);
                            for other in ids.iter().filter_map(|i| map.curves.get(i).copied()) {
                                if other != c {
                                    ends.push((c, other, end));
                                }
                            }
                        }
                    }
                }
                if let Some(sign) = sign {
                    sides.push((
                        c,
                        if map.reversed.contains(&c) {
                            -sign
                        } else {
                            sign
                        },
                    ));
                }
            }
        }
        if std::env::var_os("CADRS_ONSHAPE_SIDE_STATS").is_some() {
            let r0 = refs::region_with(sid, g, &curves);
            if let Some(r0) = r0.as_ref().and_then(|r| r.resolve(g)) {
                let (l, rt) = refs::side_agreement(g, &r0, &sides);
                eprintln!("SIDES left {l} right {rt} of {}", sides.len());
            }
        }
        // (Which rule answered, for `CADRS_ONSHAPE_DEBUG_REGIONS`.)
        let by = |rule: &str| {
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_REGIONS").is_some() {
                eprintln!(
                    "REGION by {rule} ({entries} edges, {} sketch curves)",
                    direct.len()
                );
            }
        };
        // A curve named several times: the region it bounds along that many stretches.
        if let Some(r) = refs::region_by_piece_counts(sid, g, &curves, &times) {
            by("piece counts");
            return Some(vec![r]);
        }
        // Only model edges around it (none of the sketch's own curves): the region those
        // edges' imprint bounds by itself.
        if entries > 0
            && direct.is_empty()
            && let Some(r) = refs::region_of_imprint_alone(sid, g, &curves)
        {
            by("imprint alone");
            return Some(vec![r]);
        }
        if !ends.is_empty()
            && let Some(r) = refs::region_by_piece_ends(sid, g, &sides, &ends)
        {
            by("piece ends");
            return Some(vec![r]);
        }
        // A region Onshape bounds by sketch curves alone that cadrs cuts in pieces with a face's
        // imprinted edges: all the pieces.
        let pieces = refs::pieces_bounded_by(sid, g, &direct, entries);
        if pieces.len() > 1 {
            by("pieces bounded by");
            return Some(pieces);
        }
        // Every edge named is a sketch curve, and together they close a region the sketch's
        // other curves now cut in pieces: all of them.
        // (With the face's edges it names, imprinted.)
        let imprinted: std::collections::BTreeSet<cadrs_sketch::CurveId> = curves
            .iter()
            .copied()
            .filter(|c| cadrs_sketch::is_synthetic(*c))
            .collect();
        if entries == direct.len() + imprinted.len() {
            let pieces = refs::pieces_of_split_region(sid, g, &direct, &imprinted, &order);
            if !pieces.is_empty() {
                by("pieces of a split region");
                return Some(pieces);
            }
        }
        // Named curves that close no region now and bound several pieces alike: all of them.
        if entries == direct.len() {
            let pieces = refs::pieces_with_most_named(sid, g, &direct, &sides);
            if !pieces.is_empty() {
                by("pieces with the most named");
                return Some(pieces);
            }
        }
        let r = refs::region_with_sides(sid, g, &curves, &direct, &sides, entries);
        if std::env::var_os("CADRS_ONSHAPE_DEBUG_REGIONS").is_some() {
            eprintln!(
                "REGIONSKETCH curves {} imprint {:?} regions {} plane {:?}",
                g.curves.len(),
                g.imprint.iter().map(|i| i.shape).collect::<Vec<_>>(),
                cadrs_sketch::region::regions(g).len(),
                feature.plane.map(|p| std::mem::discriminant(&p))
            );
            for (_, c) in &g.curves {
                eprintln!("   curve {:?} construction {}", c.kind, c.construction);
            }
            for (id, p) in &g.points {
                eprintln!("   point {id:?} {:?}", p.pos);
            }
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_SHAPES").is_some() {
                for (_, c) in &g.curves {
                    match c.kind {
                        cadrs_sketch::CurveKind::Line { a, b } => {
                            eprintln!("    line {:?} {:?}", g.points[a].pos, g.points[b].pos)
                        }
                        cadrs_sketch::CurveKind::Arc { center, start, end } => {
                            eprintln!(
                                "    arc {:?} {:?} {:?}",
                                g.points[center].pos, g.points[start].pos, g.points[end].pos
                            )
                        }
                        cadrs_sketch::CurveKind::Circle { center, radius } => {
                            eprintln!("    circle {:?} {radius}", g.points[center].pos)
                        }
                        _ => {}
                    }
                }
                for im in &g.imprint {
                    eprintln!("    imprint {:?}", im.shape);
                }
            }
            let rev: HashMap<cadrs_sketch::CurveId, &String> =
                map.curves.iter().map(|(k, v)| (*v, k)).collect();
            let name = |c: &cadrs_sketch::CurveId| {
                rev.get(c)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("{c:?}"))
            };
            eprintln!(
                "REGION wants {:?}",
                curves.iter().map(name).collect::<Vec<_>>()
            );
            if let Some(r) = &r {
                // Its whole boundary: the outer curves, then the holes'.
                let holes: Vec<String> = r
                    .resolve(g)
                    .map(|x| x.hole_curves.iter().flatten().map(name).collect())
                    .unwrap_or_default();
                eprintln!(
                    "       got  {:?} holes {holes:?}",
                    r.curves.iter().map(name).collect::<Vec<_>>()
                );
            }
        }
        r.map(|r| vec![r])
    }

    /// The error the last rebuild reported for feature `id`, if any.
    pub(crate) fn rebuild_error(&self, id: FeatureId) -> Option<String> {
        let (_, b) = self.built.as_ref()?;
        b.errors
            .iter()
            .find(|(f, _)| *f == id)
            .map(|(_, e)| e.clone())
    }

    /// The face a query refers to, in the model as built so far.
    pub(crate) fn face_of(
        &mut self,
        q: &crate::query::Value,
    ) -> Option<cadrs_core::document::FaceRef> {
        let parts = self.parts();
        self.model(&parts).face(q)
    }

    /// Every face `q` refers to (an Onshape face cadrs made as several: a loft through curves
    /// parted at a guide).
    pub(crate) fn faces_of(
        &mut self,
        q: &crate::query::Value,
    ) -> Vec<cadrs_core::document::FaceRef> {
        let parts = self.parts();
        self.model(&parts).faces(q)
    }

    fn run(mut self) {
        let Some(json) = self.raw.features() else {
            self.report.notes.push("features.json missing".into());
            return;
        };
        let sketches_json = self.raw.sketches().unwrap_or(Value::Null);
        let trace = std::env::var_os("CADRS_ONSHAPE_TRACE").is_some();
        // Onshape's rollback bar: how many of its features are above it, and of cadrs's.
        let rollback = json["rollbackIndex"].as_u64().map(|i| i as usize);
        let mut bar = None;
        for (i, f) in json["features"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            if rollback == Some(i) {
                bar = Some(self.feature_count());
            }
            let started = std::time::Instant::now();
            let name = f["name"].as_str().unwrap_or_default().to_string();
            let kind = f["featureType"].as_str().unwrap_or_default().to_string();
            let fid = f["featureId"].as_str().unwrap_or_default().to_string();
            let mut fr = FeatureReport {
                name,
                kind: kind.clone(),
                outcome: Outcome::Full,
                notes: Vec::new(),
            };
            if f["suppressed"].as_bool() == Some(true) {
                fr.outcome = Outcome::Suppressed;
                self.report.features.push(fr);
                continue;
            }
            if self.options.skip.contains(&fid) {
                fr.outcome = Outcome::Skipped;
                fr.notes.push(
                    "left out: its rebuild hung or crashed in cadrs (a kernel bug to fix)".into(),
                );
                self.report.features.push(fr);
                continue;
            }
            if let Some(p) = &self.options.progress {
                std::fs::write(p, &fid).ok();
            }
            let result = match kind.as_str() {
                "newSketch" => self.sketch(f, &fid, &sketches_json, &mut fr),
                "extrude" => self.extrude(f, &fid, &mut fr),
                "booleanBodies" => self.boolean(f, &fid, &mut fr),
                "fillet" => self.fillet(f, &fid, &mut fr),
                "chamfer" => self.chamfer(f, &fid, &mut fr),
                "revolve" => self.revolve(f, &fid, &mut fr),
                "mirror" => self.mirror(f, &fid, &mut fr),
                "splitPart" => self.split(f, &fid, &mut fr),
                "linearPattern" | "circularPattern" => self.pattern(f, &fid, &mut fr),
                "mateConnector" => self.mate_connector(f, &fid, &mut fr),
                "cPlane" => self.plane(f, &fid, &mut fr),
                "deleteBodies" => self.delete_bodies(f, &fid, &mut fr),
                "loft" => self.loft(f, &fid, &mut fr),
                "hole" => self.hole(f, &fid, &mut fr),
                "shell" => self.shell(f, &fid, &mut fr),
                "transform" => self.transform(f, &fid, &mut fr),
                "importForeign" => self.import_foreign(f, &fid, &mut fr),
                "importDerived" => self.import_derived(f, &fid, &mut fr),
                "thicken" => self.thicken(f, &fid, &mut fr),
                "enclose" => self.enclose(f, &fid, &mut fr),
                "helix" => self.helix(f, &fid, &mut fr),
                "rib" => self.rib(f, &fid, &mut fr),
                "projectCurves" => self.project_curves(f, &fid, &mut fr),
                "deleteFace" => self.delete_face(f, &fid, &mut fr),
                "faceBlend" => self.face_blend(f, &fid, &mut fr),
                "fill" => self.fill(f, &fid, &mut fr),
                "sweep" => self.sweep(f, &fid, &mut fr),
                "frame" => self.frame(f, &fid, &mut fr),
                "frameTrim" => self.frame_trim(f, &fid, &mut fr),
                "cutlist" => self.cut_list(f, &fid, &mut fr),
                "sheetMetalStart" => self.sheet_metal_start(f, &fid, &mut fr),
                "draft" => self.draft(f, &fid, &mut fr),
                "moveFace" => self.move_face(f, &fid, &mut fr),
                "assignVariable" => self.variable(f, &fid, &mut fr),
                _ => {
                    fr.outcome = Outcome::Skipped;
                    fr.notes
                        .push("no importer for this feature type yet".into());
                    Ok(())
                }
            };
            // Debugging: the parts after each feature that makes or changes any.
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_AFTER").is_some()
                && !matches!(kind.as_str(), "newSketch" | "assignVariable")
            {
                eprintln!("AFTER {name_}", name_ = f["name"]);
                for p in self.parts() {
                    eprintln!(
                        "   part {:?} {:?} {:.1} {:?}",
                        p.kind,
                        p.id.index,
                        p.mass.as_ref().map_or(0.0, |m| m.volume),
                        p.solid.bounds()
                    );
                }
            }
            if let Err(e) = result {
                fr.outcome = Outcome::Skipped;
                fr.notes.push(e.to_string());
                let fails_there =
                    json["featureStates"][&fid]["featureStatus"].as_str() == Some("ERROR");
                if fails_there {
                    fr.notes.push("it fails in Onshape too".into());
                }
                // A mate connector stays in the list, with no origin to pick one in cadrs: in
                // error, as it is in Onshape when it fails there too (then that is the import).
                if kind == "mateConnector" {
                    let kind = cadrs_core::document::FeatureKind::MateConnector(
                        cadrs_core::mate::MateConnectorFeature::default(),
                    );
                    if self.add(f, &fid, "Mate connector", kind, &mut fr).is_ok() {
                        fr.outcome = if fails_there {
                            Outcome::Full
                        } else {
                            Outcome::Partial
                        };
                        fr.notes
                            .push("added without its origin: pick it in cadrs".into());
                    }
                }
            }
            if trace {
                eprintln!(
                    "  {:>8.3} s  {} ({}) {:?}",
                    started.elapsed().as_secs_f64(),
                    fr.name,
                    fr.kind,
                    fr.outcome
                );
                if std::env::var_os("CADRS_ONSHAPE_TRACE_PARTS").is_some() {
                    for p in self.parts() {
                        let b = bbox_of(p.solid.positions.iter().copied()).unwrap_or_default();
                        eprintln!(
                            "             {:<12} vol {:>10.1}  {:>4} faces  box [{:.9} {:.9} {:.9}] .. [{:.9} {:.9} {:.9}]",
                            p.name,
                            p.mass.as_ref().map_or(0.0, |m| m.volume),
                            p.solid.faces.len(),
                            b[0],
                            b[1],
                            b[2],
                            b[3],
                            b[4],
                            b[5]
                        );
                    }
                }
            }
            self.report.features.push(fr);
        }
        if let Some(index) = bar {
            self.report
                .notes
                .push("the rollback bar is above the end of the list, as in Onshape".into());
            if let Err(e) = self.s.run(&cadrs_core::commands::SetRollback {
                element: self.el,
                index: Some(index),
            }) {
                self.report.notes.push(format!("rollback bar not set: {e}"));
            }
        }
        self.name_parts();
        let parts = self.parts();
        crate::eval::set_source(
            self.doc_id,
            &self.raw.id,
            crate::eval::SourceCtx {
                features: self.features.clone(),
                sketches: self.sketches.clone(),
                parts,
                derived: self.derived.clone(),
                studio: self
                    .s
                    .doc
                    .element(self.el)
                    .map(|e| e.features().to_vec())
                    .unwrap_or_default(),
            },
        );
    }

    /// The cadrs variables defined in this Part Studio so far.
    pub(crate) fn cadrs_env(&self) -> Vec<(String, VarValue)> {
        self.s
            .doc
            .element(self.el)
            .map(|e| {
                cadrs_core::variables::defined_with(
                    &e.variable_base(),
                    e.features(),
                    &Units::default(),
                )
            })
            .unwrap_or_default()
    }

    /// The text a cadrs field keeps for an Onshape expression the importer read as `value`
    /// ([`keep_expr`], with the variables defined so far).
    pub(crate) fn keep(&self, onshape: &str, q: Quantity, value: f64) -> String {
        keep_expr(onshape, q, value, &self.cadrs_env())
    }

    /// An Onshape variable, as a cadrs variable: the features after it that name it follow it.
    fn variable(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let name = param(f, "name")
            .and_then(|p| p["value"].as_str())
            .unwrap_or_default()
            .to_string();
        let kind = param(f, "variableType")
            .and_then(|p| p["value"].as_str())
            .unwrap_or("ANY")
            .to_string();
        let value_param = match kind.as_str() {
            "LENGTH" => "lengthValue",
            "ANGLE" => "angleValue",
            "NUMBER" => "numberValue",
            _ => "anyValue",
        };
        let Some(expr) = param(f, value_param)
            .and_then(|p| p["expression"].as_str())
            .filter(|_| !name.is_empty())
            .map(String::from)
        else {
            return Err(CommandError::Invalid(
                "variable without a value expression".into(),
            ));
        };
        // Onshape's own reading of it goes on, for the expressions cadrs can't keep.
        self.vars.insert(
            name.clone(),
            Var {
                kind: kind.clone(),
                expr: expr.clone(),
            },
        );
        // What it measures: its type, or for "Any" what its expression comes to.
        let table: HashMap<String, String> = self
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), v.expr.clone()))
            .collect();
        let (var_type, q) = match kind.as_str() {
            "LENGTH" => (VariableType::Length, Quantity::Length),
            "ANGLE" => (VariableType::Angle, Quantity::Angle),
            "NUMBER" => (VariableType::Number, Quantity::Count),
            _ => (
                VariableType::Any,
                match crate::expr::eval(&expr, &table) {
                    Ok(x) if x.angle => Quantity::Angle,
                    Ok(x) if x.len == 1 => Quantity::Length,
                    _ => Quantity::Count,
                },
            ),
        };
        let value = eval_expr(&expr, q, &self.vars)
            .ok_or_else(|| CommandError::Invalid(format!("cannot evaluate {expr:?}")))?;
        let x = VariableFeature {
            name,
            var_type,
            expr: self.keep(&expr, q, value),
            value,
            kind: VariableKind::of(q),
            description: param(f, "description")
                .and_then(|p| p["value"].as_str())
                .unwrap_or_default()
                .to_string(),
        };
        if let Some(problem) = x.problem() {
            return Err(CommandError::Invalid(format!(
                "{problem}: its value is used where it appears"
            )));
        }
        self.add(f, fid, "Variable", cadrs_core::FeatureKind::Variable(x), fr)
    }

    fn sketch(
        &mut self,
        f: &Value,
        fid: &str,
        sketches: &Value,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let solved = sketch::Solved::find(sketches, fid)
            .ok_or_else(|| CommandError::Invalid("not in sketches.json".into()))?;
        let plane = match sketch::default_plane(f) {
            Some(p) => p,
            None => {
                // The faces the query could mean, keeping the first whose plane is the one
                // Onshape's sketch lies on (a query that matches several side faces must not
                // put the sketch on the wrong one).
                let (n, o) = sketch::world_plane(&solved)
                    .ok_or_else(|| CommandError::Invalid("sketch without a matrix".into()))?;
                let feats = self
                    .s
                    .doc
                    .element(self.el)
                    .map(|e| e.features().to_vec())
                    .unwrap_or_default();
                let parts = self.parts();
                let mut by_query = None;
                // A face the query names that is parallel and close, if none is exact (a model
                // a little off from Onshape's): the sketch still lands where Onshape's is.
                let mut near = None;
                // Why a Plane feature it names can't take it, if one can't.
                let mut plane_problem = None;
                for p in refs::picks(param(f, "sketchPlane")) {
                    // A Plane feature: as cadrs builds it, if that is where Onshape has it.
                    if let Some(pl) = self.plane_ref(&p) {
                        if plane_matches(&pl, n, o) {
                            by_query = Some(pl);
                            break;
                        }
                        if near.is_none() && plane_near(&pl, n, o, 1.0) {
                            near = Some(pl);
                        }
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                            let fr = pl.frame();
                            eprintln!(
                                "PLANE {}: cadrs origin {:?} normal {:?}; Onshape origin {o:?} normal {n:?}",
                                f["name"],
                                fr.origin,
                                fr.normal()
                            );
                        }
                        plane_problem = Some("its Plane feature is not where Onshape has it");
                        continue;
                    }
                    let Pick::Query(q) = p else { continue };
                    if q.get("operationId")
                        .and_then(crate::query::Value::as_str)
                        .is_some_and(|op| op.ends_with(".planeOp"))
                    {
                        plane_problem = Some("its Plane feature was not imported");
                        continue;
                    }
                    // A region of another sketch: that sketch's plane.
                    if let Some(op) = q.get("operationId").and_then(crate::query::Value::as_str)
                        && let Some((map, _)) = self.sketches.get(refs::op_feature(op))
                        && let Some(pl) = feats
                            .iter()
                            .find(|x| x.id == map.feature)
                            .and_then(|x| x.sketch())
                            .and_then(|x| x.plane)
                        && plane_matches(&pl, n, o)
                    {
                        // That sketch's face may since be cut in pieces (a ring two tabs cut
                        // in halves) and name one of them: the piece this sketch's geometry
                        // is on, whose edges bound its regions.
                        let pts = sketch::world_points(&solved);
                        let mut on: Option<(usize, PlaneRef)> = None;
                        let mut named = 0;
                        for part in &parts {
                            for fi in 0..part.solid.faces.len() {
                                let Some(face) = plane_on(&feats, part, fi) else {
                                    continue;
                                };
                                // (A piece of that face: made by the same feature the same
                                // way, apart from the cut.)
                                let piece = matches!(
                                    (&face, &pl),
                                    (PlaneRef::Face(a), PlaneRef::Face(b))
                                        if a.face.op == b.face.op && a.face.origin == b.face.origin
                                );
                                if !piece || !plane_matches(&face, n, o) {
                                    continue;
                                }
                                let score = points_on_face(part, fi, &pts);
                                if matches!((&face, &pl), (PlaneRef::Face(a), PlaneRef::Face(b)) if a.face == b.face)
                                {
                                    named = named.max(score);
                                }
                                if on.as_ref().is_none_or(|(s, _)| score > *s) {
                                    on = Some((score, face));
                                }
                            }
                        }
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some()
                            && let Some((score, PlaneRef::Face(face))) = &on
                            && *score > named
                        {
                            eprintln!(
                                "PLANE {}: on piece {:?} ({score} of {} points; {named} on the piece named)",
                                f["name"],
                                face.face,
                                pts.len()
                            );
                        }
                        by_query = Some(match on {
                            Some((score, face)) if score > named => face,
                            _ => pl,
                        });
                        break;
                    }
                    let model = self.model(&parts);
                    // Of the faces on the sketch's plane, the one the sketch's geometry is on.
                    let pts = sketch::world_points(&solved);
                    let mut best: Option<(usize, PlaneRef)> = None;
                    for e in model.eval(&q) {
                        let crate::eval::Ent::Face(pi, fi) = e else {
                            continue;
                        };
                        if let Some(pl) = plane_on(&feats, &parts[pi], fi) {
                            // A surface has two sides: Onshape's sketch may be on the one
                            // cadrs calls its back.
                            let pl = match pl {
                                PlaneRef::Face(face)
                                    if parts[pi].kind == cadrs_core::parts::PartKind::Surface
                                        && !plane_matches(&pl, n, o) =>
                                {
                                    let behind = PlaneRef::Face(
                                        cadrs_sketch::FacePlane { back: true, ..face }
                                            .with_frame(face.frame()),
                                    );
                                    if plane_matches(&behind, n, o) {
                                        behind
                                    } else {
                                        pl
                                    }
                                }
                                pl => pl,
                            };
                            if plane_matches(&pl, n, o) {
                                let score = points_on_face(&parts[pi], fi, &pts);
                                if best.as_ref().is_none_or(|(s, _)| score > *s) {
                                    best = Some((score, pl));
                                }
                            } else if near.is_none() && plane_near(&pl, n, o, 1.0) {
                                near = Some(pl);
                            }
                        }
                    }
                    if let Some((_, pl)) = best {
                        by_query = Some(pl);
                    }
                    if by_query.is_none() && std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                        eprintln!("PLANE {} | {}", f["name"], self.describe(&q));
                        let qop = q
                            .get("operationId")
                            .and_then(crate::query::Value::as_str)
                            .map(refs::op_feature)
                            .and_then(|o| self.features.get(o))
                            .map(|f| f.0);
                        for p in &parts {
                            for face in &p.solid.faces {
                                if Some(face.name.op) == qop {
                                    let fp = face.plane.map(|pl| {
                                        (
                                            cross(pl.u, pl.v),
                                            dot(
                                                [
                                                    o[0] - pl.origin[0],
                                                    o[1] - pl.origin[1],
                                                    o[2] - pl.origin[2],
                                                ],
                                                cross(pl.u, pl.v),
                                            ),
                                        )
                                    });
                                    eprintln!("      op face {:?} {fp:?}", face.name.origin);
                                }
                            }
                        }
                        let model = self.model(&parts);
                        for e in model.eval(&q) {
                            let crate::eval::Ent::Face(pi, fi) = e else {
                                continue;
                            };
                            let face = &parts[pi].solid.faces[fi];
                            let fp = face.plane.map(|pl| {
                                (
                                    cross(pl.u, pl.v),
                                    dot(
                                        [
                                            o[0] - pl.origin[0],
                                            o[1] - pl.origin[1],
                                            o[2] - pl.origin[2],
                                        ],
                                        cross(pl.u, pl.v),
                                    ),
                                )
                            });
                            eprintln!(
                                "      cand {:?} plane(n, dist)={fp:?} face_plane={}; want n={n:?}",
                                face.name.origin,
                                cadrs_core::parts::face_plane(
                                    &feats,
                                    FeatureId(face.name.op),
                                    face.name
                                )
                                .is_some()
                            );
                        }
                        // What the model has in the plane Onshape drew on.
                        for p in &parts {
                            for face in &p.solid.faces {
                                let Some(pl) = face.plane else { continue };
                                let m = cross(pl.u, pl.v);
                                let off = dot(
                                    [
                                        o[0] - pl.origin[0],
                                        o[1] - pl.origin[1],
                                        o[2] - pl.origin[2],
                                    ],
                                    m,
                                );
                                if dot(m, n).abs() > 0.999 && off.abs() < 1e-3 {
                                    eprintln!(
                                        "      in the plane: normal {m:?} {:?}",
                                        std::iter::once(face.name)
                                            .chain(
                                                p.solid
                                                    .face_aliases
                                                    .iter()
                                                    .filter(|a| a.face == face.name)
                                                    .map(|a| a.name)
                                            )
                                            .map(|x| (x.op.to_string()[..4].to_string(), x.origin))
                                            .collect::<Vec<_>>()
                                    );
                                }
                            }
                        }
                    }
                }
                // Made in context: the face of the assembly context it lies on.
                let in_context = is_in_context(f);
                // The features the plane's query names: among faces the sketch lies on equally
                // (it has nothing drawn yet), one of theirs.
                let mut ops = std::collections::BTreeSet::new();
                for p in refs::picks(param(f, "sketchPlane")) {
                    if let Pick::Query(q) = p {
                        refs::operations(&q, &mut ops);
                    }
                }
                let named: std::collections::HashSet<uuid::Uuid> = ops
                    .iter()
                    .filter_map(|o| self.features.get(o.as_str()))
                    .map(|f| f.0)
                    .collect();
                by_query
                    .or_else(|| self.face_plane(&solved, in_context, &named))
                    .or(near)
                    .ok_or_else(|| {
                        CommandError::Invalid(if let Some(why) = plane_problem {
                            format!("sketch plane: {why}")
                        } else if in_context {
                            "sketch plane is a face of an assembly context that isn't there (or has moved since)".into()
                        } else {
                            "sketch plane is not a default plane or a planar face of the model".into()
                        })
                    })?
            }
        };
        let id = self.feature_id(fid);
        let mut parts = self.parts();
        if is_in_context(f) {
            parts.extend(self.context.iter().cloned());
            fr.notes.push("in context of an assembly".into());
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_EDGES").is_some() {
                eprintln!(
                    "IN-CONTEXT {}: {} parts, {} of them the context's",
                    f["name"].as_str().unwrap_or_default(),
                    parts.len(),
                    self.context.len()
                );
            }
        }
        // Where the model's edges and vertices were when the sketch was made, if Onshape's
        // model just before it was scraped (`rollback/bodydetails-<n>.json`, the features
        // above the sketch): the ids a sketch names are often of parts later features
        // changed, which the final model no longer has.
        let then = self
            .raw_json("features.json")
            .and_then(|all| {
                all["features"]
                    .as_array()?
                    .iter()
                    .position(|x| x["featureId"].as_str() == Some(fid))
            })
            .and_then(|at| {
                read_json(
                    &self
                        .raw
                        .dir
                        .join("rollback")
                        .join(format!("bodydetails-{at:02}.json")),
                )
            })
            .map(|d| {
                let mut then = body_topology(&d);
                for (k, v) in &self.model_points {
                    then.entry(k.clone()).or_insert_with(|| v.clone());
                }
                then
            });
        let map = sketch::import(
            self.s,
            self.el,
            id,
            f,
            &solved,
            plane,
            &parts,
            then.as_ref().unwrap_or(&self.model_points),
            fr,
        )?;
        let g = sketch::sketch_of(self.s, self.el, id)?;
        self.features.insert(fid.to_string(), id);
        self.sketches.insert(fid.to_string(), (map, g));
        Ok(())
    }

    /// A planar face of the model the sketch lies on (same plane, facing the same way); with
    /// `in_context`, of the assembly context's parts too.
    fn face_plane(
        &mut self,
        solved: &sketch::Solved,
        in_context: bool,
        named: &std::collections::HashSet<uuid::Uuid>,
    ) -> Option<PlaneRef> {
        let (n, o) = sketch::world_plane(solved)?;
        let mut parts = self.parts();
        if in_context {
            parts.extend(self.context.iter().cloned());
        }
        let feats = self.s.doc.element(self.el)?.features().to_vec();
        // Of the faces on that plane, the one the sketch's geometry is on.
        let pts = sketch::world_points(solved);
        // (Scored by the points on the face, then by being of a feature the query names.)
        let mut best: Option<((usize, bool), PlaneRef)> = None;
        let mut behind: Option<((usize, bool), PlaneRef)> = None;
        for part in &parts {
            for (fi, f) in part.solid.faces.iter().enumerate() {
                let Some(pl) = f.plane else { continue };
                let fnrm = cross(pl.u, pl.v);
                let d = [
                    o[0] - pl.origin[0],
                    o[1] - pl.origin[1],
                    o[2] - pl.origin[2],
                ];
                if dot(d, fnrm).abs() > 1e-4 {
                    continue;
                }
                let of_named = std::iter::once(f.name)
                    .chain(
                        part.solid
                            .face_aliases
                            .iter()
                            .filter(|a| a.face == f.name)
                            .map(|a| a.name),
                    )
                    .any(|x| named.contains(&x.op));
                if dot(fnrm, n) > 1.0 - 1e-6
                    && let Some(p) = plane_on(&feats, part, fi)
                {
                    let score = (points_on_face(part, fi, &pts), of_named);
                    if best.as_ref().is_none_or(|(s, _)| score > *s) {
                        best = Some((score, p));
                    }
                }
                // A surface's face seen from its other side, if no face looks the sketch's way.
                if part.kind == cadrs_core::parts::PartKind::Surface
                    && dot(fnrm, n) < -(1.0 - 1e-6)
                    && let Some(PlaneRef::Face(face)) = plane_on(&feats, part, fi)
                {
                    let score = (points_on_face(part, fi, &pts), of_named);
                    if behind.as_ref().is_none_or(|(s, _)| score > *s) {
                        behind = Some((
                            score,
                            PlaneRef::Face(
                                cadrs_sketch::FacePlane { back: true, ..face }
                                    .with_frame(face.frame()),
                            ),
                        ));
                    }
                }
            }
        }
        best.or(behind).map(|(_, p)| p)
    }

    /// The cadrs sketch whose curve an edge query names (a `SKETCH_ENTITY` edge of a sketch's
    /// wire operation).
    fn edge_sketch(&self, q: &crate::query::Value) -> Option<FeatureId> {
        let op = q.get("operationId").and_then(crate::query::Value::as_str)?;
        if !op.ends_with("wireOp")
            || q.get("entityType").and_then(crate::query::Value::as_str) != Some("EDGE")
        {
            return None;
        }
        self.features.get(refs::op_feature(op)).copied()
    }

    fn extrude(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = ExtrudeFeature::default();
        let text = |id: &str| {
            param(f, id)
                .and_then(|p| p["value"].as_str())
                .unwrap_or_default()
                .to_string()
        };
        let flag = |id: &str| {
            param(f, id)
                .and_then(|p| p["value"].as_bool())
                .unwrap_or(false)
        };
        let expr = |id: &str| {
            param(f, id)
                .and_then(|p| p["expression"].as_str())
                .unwrap_or_default()
                .to_string()
        };

        x.body = match text("bodyType").as_str() {
            "SURFACE" => BodyType::Surface,
            "THIN" => BodyType::Thin,
            _ => BodyType::Solid,
        };
        if x.body == BodyType::Thin {
            // Onshape: Thickness 1 and 2 (flipped by Flip wall), or Mid plane's Thickness.
            let len = |id: &str| eval_expr(&expr(id), Quantity::Length, &self.vars);
            if flag("midplane") {
                if let Some(t) = len("thickness") {
                    x.thin = ThinWall {
                        thickness1: t,
                        thickness1_expr: format!("{t} mm"),
                        thickness2: 0.0,
                        thickness2_expr: "0 mm".into(),
                        flip_wall: false,
                        mid_plane: true,
                    };
                }
            } else if let (Some(t1), Some(t2)) = (len("thickness1"), len("thickness2")) {
                x.thin = ThinWall {
                    thickness1: t1,
                    thickness1_expr: format!("{t1} mm"),
                    thickness2: t2,
                    thickness2_expr: format!("{t2} mm"),
                    // Onshape's thickness 1 is on the other side of the curve from cadrs's
                    // (innerdoor_honda92's wall lands on Onshape's only so): its flip is
                    // cadrs's default.
                    flip_wall: !flag("flipWall"),
                    mid_plane: false,
                };
            } else {
                fr.notes
                    .push("thin walls imported with default thickness".into());
            }
        }
        x.op = match text("operationType").as_str() {
            "ADD" => BooleanOp::Add,
            "REMOVE" => BooleanOp::Remove,
            "INTERSECT" => BooleanOp::Intersect,
            _ => BooleanOp::New,
        };
        if x.body == BodyType::Surface {
            x.op = BooleanOp::New;
        }

        // What to extrude.
        let mut entities = refs::picks(param(
            f,
            if x.body == BodyType::Surface {
                "surfaceEntities"
            } else {
                "entities"
            },
        ));
        if x.body == BodyType::Thin {
            // Open sketch curves given a wall.
            entities.extend(refs::picks(param(f, "wallShape")));
        }
        let mut lost = 0;
        for p in &entities {
            match p {
                Pick::WholeSketch(s, outer) => match self.features.get(s) {
                    Some(id) => match self.outer_regions(*id, *outer) {
                        Some(rs) => x.regions.extend(rs),
                        None => x.sketches.push(*id),
                    },
                    None => lost += 1,
                },
                Pick::Query(q) => {
                    // The region inside a hole of the sketch's face, where the query can't
                    // be the region cadrs finds by its edges.
                    let mut rs = self.region_of(q);
                    if std::env::var_os("CADRS_ONSHAPE_DEBUG_REGIONS").is_some() {
                        eprintln!(
                            "EXTRUDE REGION {}: {} region(s) {:?}, outline unnamed {}",
                            f["name"],
                            rs.len(),
                            rs.iter()
                                .map(|r| (
                                    r.curves.len(),
                                    (r.seed.x * 10.0).round() / 10.0,
                                    (r.seed.y * 10.0).round() / 10.0
                                ))
                                .collect::<Vec<_>>(),
                            !rs.is_empty() && self.outline_unnamed(q, &rs)
                        );
                    }
                    if !rs.is_empty() && self.outline_unnamed(q, &rs) {
                        let hole = match self.hole_region(q, &mut fr.notes, false) {
                            Some(r) => Some(r),
                            None => self.hole_region(q, &mut fr.notes, true),
                        };
                        if let Some(r) = hole {
                            rs = vec![r];
                        }
                    }
                    if !rs.is_empty() {
                        for r in rs {
                            if !x
                                .regions
                                .iter()
                                .any(|x| x.key() == r.key() && x.seed == r.seed)
                            {
                                x.regions.push(r);
                            }
                        }
                    } else if let Some(r) = self.face_of(q) {
                        if !x.faces.iter().any(|f| f.face == r.face) {
                            x.faces.push(r);
                        }
                    } else if let Some(fr2) = self.face_region(q, &mut fr.notes) {
                        match fr2 {
                            FaceOrRegion::Face(r) => {
                                if !x.faces.iter().any(|f| f.face == r.face) {
                                    x.faces.push(r);
                                }
                            }
                            FaceOrRegion::Region(r) => {
                                if !x
                                    .regions
                                    .iter()
                                    .any(|x| x.key() == r.key() && x.seed == r.seed)
                                {
                                    x.regions.push(r);
                                }
                            }
                        }
                    } else if x.body != BodyType::Solid
                        && let Some(sk) = self.edge_sketch(q)
                    {
                        // A sketch curve (a surface or a thin wall along open curves): that
                        // curve if it is known, else the sketch's curves.
                        if !x.sketches.contains(&sk) {
                            x.sketches.push(sk);
                        }
                        if let Some(c) = self.sketch_curve(q)
                            && !x.curves.contains(&c)
                        {
                            x.curves.push(c);
                        }
                    } else {
                        lost += 1;
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                            eprintln!("LOST {} | {}", f["name"], self.describe(q));
                            let op = q
                                .get("operationId")
                                .and_then(crate::query::Value::as_str)
                                .unwrap_or_default();
                            let sk = crate::refs::op_feature(op);
                            if let Some((map, g)) = self.sketches.get(sk) {
                                let mut ids = std::collections::BTreeSet::new();
                                crate::refs::sketch_entities(q, sk, &mut ids);
                                let mapped: Vec<String> = ids
                                    .iter()
                                    .map(|i| {
                                        format!(
                                            "{i}{}",
                                            if map.curves.contains_key(i) {
                                                ""
                                            } else {
                                                "(unmapped)"
                                            }
                                        )
                                    })
                                    .collect();
                                eprintln!(
                                    "      wants {mapped:?}; sketch has {} curves, {} regions",
                                    g.curves.len(),
                                    cadrs_sketch::region::regions(g).len()
                                );
                            }
                        }
                    }
                }
                Pick::Opaque(_) => lost += 1,
            }
        }
        if x.is_empty() {
            return Err(CommandError::Invalid(format!(
                "none of its {} selections could be translated",
                entities.len()
            )));
        }
        if lost > 0 {
            fr.notes.push(format!(
                "{lost} of {} selections not translated",
                entities.len()
            ));
        }

        // First end.
        x.flip = flag("oppositeDirection");
        let end = text("endBound");
        // Onshape shows and applies "Symmetric" only for Blind and Through all.
        // (Older documents say it as the end itself, `SYMMETRIC`: blind, about the plane.)
        x.symmetric = end == "SYMMETRIC"
            || (flag("symmetric") && matches!(end.as_str(), "BLIND" | "THROUGH_ALL"));
        let depth = expr("depth");
        let (end_type, up_to) = self.end_bound(&end, f, "endBound", fr);
        x.end = end_type;
        x.up_to = up_to;
        if x.end == EndType::Blind {
            x.depth = eval_expr(&depth, Quantity::Length, &self.vars)
                .ok_or_else(|| CommandError::Invalid(format!("cannot evaluate depth {depth:?}")))?;
            x.depth_expr = self.keep(&depth, Quantity::Length, x.depth);
            // Onshape takes a negative depth as the other direction.
            if x.depth < 0.0 {
                x.depth = -x.depth;
                x.depth_expr = format!("{} mm", x.depth);
                x.flip = !x.flip;
            }
        }
        // Up to a default plane or a Plane feature (cadrs goes up to faces, parts and vertices):
        // the same as blind to where the plane is.
        if end == "UP_TO_SURFACE"
            && x.up_to.is_none()
            && let Some((d, flip)) = self.depth_to_plane(&x, f, "endBoundEntityFace", x.flip)
        {
            x.depth = d;
            x.depth_expr = format!("{d} mm");
            x.flip = flip;
            fr.notes
                .retain(|n| !n.starts_with("up-to face not translated"));
            fr.notes.push("up to a plane: blind to it".into());
        }
        // Up to a sketch's point: the same as blind to its height.
        if end == "UP_TO_VERTEX"
            && x.up_to.is_none()
            && let Some((d, flip)) = self.depth_to_point(&x, f, "endBoundEntityVertex", x.flip)
        {
            x.depth = d;
            x.depth_expr = format!("{d} mm");
            x.flip = flip;
            fr.notes
                .retain(|n| !n.starts_with("up-to vertex not translated"));
            fr.notes.push("up to a sketch point: blind to it".into());
        }
        if flag("hasOffset")
            && let Some(v) = eval_expr(&expr("offsetDistance"), Quantity::Length, &self.vars)
        {
            x.offset = Some(Offset {
                value: v,
                expr: self.keep(&expr("offsetDistance"), Quantity::Length, v),
                flip: flag("offsetOppositeDirection"),
            });
        }
        if flag("startOffset") {
            if text("startOffsetBound") == "BLIND" {
                if let Some(v) =
                    eval_expr(&expr("startOffsetDistance"), Quantity::Length, &self.vars)
                {
                    x.start_offset = Some(Offset {
                        value: v,
                        expr: self.keep(&expr("startOffsetDistance"), Quantity::Length, v),
                        // Onshape measures it along the sketch's normal whichever way the
                        // extrude goes; cadrs along the extrude's direction.
                        flip: flag("startOffsetOppositeDirection") != flag("oppositeDirection"),
                    });
                }
            } else if let Some(t) = self.start_offset_to(&x, f) {
                // Up to a plane or a face parallel to the sketch: blind to where it is.
                x.start_offset = Some(Offset {
                    value: t.abs(),
                    expr: format!("{} mm", t.abs()),
                    flip: t < 0.0,
                });
                fr.notes
                    .push("start offset up to an entity: blind to it".into());
            } else {
                fr.notes
                    .push("start offset to an entity not imported".into());
            }
        }
        if flag("hasExtrudeDirection") {
            match self.direction_param(f, "extrudeDirection") {
                Some(d) => x.direction = Some(d),
                None => fr
                    .notes
                    .push("custom extrude direction not translated".into()),
            }
        }
        // Draft: each end's own. Onshape's leans out as it leaves the sketch plane and in with
        // "Opposite direction"; cadrs's leans in and out when flipped, so the flip is turned.
        // (Checked against Onshape's volumes: a r 10 x 10 mm cylinder at 5 deg is 3424.46 mm3,
        // 2874.75 opposite.)
        let mut draft_of = |on: &str, angle: &str, pull: &str| -> Option<ExtrudeDraft> {
            if !flag(on) {
                return None;
            }
            let Some(a) = eval_expr(&expr(angle), Quantity::Angle, &self.vars) else {
                fr.notes
                    .push("draft not imported (its angle could not be read)".into());
                return None;
            };
            if x.body != BodyType::Solid {
                fr.notes
                    .push("draft not imported (cadrs drafts solid extrudes only)".into());
                return None;
            }
            // Onshape takes a negative angle as the other way.
            (a.abs() > 1e-9).then(|| ExtrudeDraft {
                angle: a.abs(),
                expr: format!("{} deg", a.abs()),
                flip: flag(pull) == (a < 0.0),
                ..Default::default()
            })
        };
        let draft = draft_of("hasDraft", "draftAngle", "draftPullDirection");
        let second_draft = if flag("hasSecondDirection") && !x.symmetric {
            draft_of(
                "hasSecondDirectionDraft",
                "secondDirectionDraftAngle",
                "secondDirectionDraftPullDirection",
            )
        } else {
            None
        };
        x.draft = draft;
        // (Onshape's second end has no draft unless it is given one; cadrs's takes the first's.)
        x.second_draft = match second_draft {
            Some(d) => cadrs_core::draft::SecondDraft::Own(d),
            None if x.draft.is_some() && flag("hasSecondDirection") && !x.symmetric => {
                cadrs_core::draft::SecondDraft::None
            }
            None => cadrs_core::draft::SecondDraft::AsFirst,
        };

        // Second end.
        if flag("hasSecondDirection") && !x.symmetric {
            let (end, up_to) =
                self.end_bound(&text("secondDirectionBound"), f, "secondDirectionBound", fr);
            let mut second = EndCondition {
                end,
                up_to,
                ..x.first_end()
            };
            if end == EndType::Blind {
                let d = expr("secondDirectionDepth");
                second.depth = eval_expr(&d, Quantity::Length, &self.vars).unwrap_or(x.depth);
                second.depth_expr = format!("{} mm", second.depth);
            }
            // The second direction runs against the first.
            if text("secondDirectionBound") == "UP_TO_SURFACE"
                && second.up_to.is_none()
                && let Some((d, flip)) =
                    self.depth_to_plane(&x, f, "secondDirectionBoundEntityFace", !x.flip)
                && flip != x.flip
            {
                second.depth = d;
                second.depth_expr = format!("{d} mm");
                fr.notes
                    .retain(|n| !n.starts_with("up-to face not translated"));
            }
            if text("secondDirectionBound") == "UP_TO_VERTEX"
                && second.up_to.is_none()
                && let Some((d, flip)) =
                    self.depth_to_point(&x, f, "secondDirectionBoundEntityVertex", !x.flip)
                && flip != x.flip
            {
                second.depth = d;
                second.depth_expr = format!("{d} mm");
                fr.notes
                    .retain(|n| !n.starts_with("up-to vertex not translated"));
                fr.notes.push("up to a sketch point: blind to it".into());
            }
            second.offset = None;
            // Each end's flag turns it against the sketch normal (the second's is on by default,
            // the first's off): equal flags put both ends on the same side of the sketch plane.
            // (Onshape data: a part whose ends are 27 and 24 mm with both flags on spans 3 mm.)
            if flag("oppositeDirection") == flag("secondDirectionOppositeDirection") {
                // Both ends on the same side of the sketch plane: the body between them, the
                // nearer end as a starting offset.
                if x.end == EndType::Blind
                    && second.end == EndType::Blind
                    && x.start_offset.is_none()
                    && (x.depth - second.depth).abs() > 1e-9
                {
                    let (near, far) = (x.depth.min(second.depth), x.depth.max(second.depth));
                    x.start_offset = Some(Offset {
                        value: near,
                        expr: format!("{near} mm"),
                        flip: false,
                    });
                    x.depth = far - near;
                    x.depth_expr = format!("{} mm", x.depth);
                    // (Where Onshape drafts from, with both ends on one side, isn't known.)
                    let second = std::mem::take(&mut x.second_draft);
                    if x.draft.take().is_some()
                        | matches!(second, cadrs_core::draft::SecondDraft::Own(_))
                    {
                        fr.notes
                            .push("draft not imported (both ends on one side)".into());
                    }
                } else {
                    x.second_draft = cadrs_core::draft::SecondDraft::AsFirst;
                    fr.notes
                        .push("second end on the first's side not imported".into());
                }
            } else {
                x.second = Some(second);
            }
        }

        // Boolean scope.
        if x.op != BooleanOp::New {
            if flag("defaultScope") {
                x.merge_all = true;
            } else {
                // The same lookup as every other part parameter (split pieces, copies, merged
                // bodies).
                let mut lost = 0;
                let scope = self.parts_param(f, "booleanScope", &mut lost);
                if lost > 0 {
                    fr.notes
                        .push(format!("{lost} merge scope part(s) not translated"));
                }
                if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                    eprintln!("SCOPE {} {:?}", f["name"], scope);
                }
                x.merge_scope = scope;
            }
        }

        let id = self.feature_id(fid);
        let volume_before = total_volume(&self.parts());
        self.s.run(&AddExtrude {
            element: self.el,
            feature: id,
            extrude: ExtrudeFeature::default(),
        })?;
        self.s.run(&SetExtrude {
            element: self.el,
            feature: id,
            extrude: x.clone(),
            label: "Extrude".into(),
        })?;
        // A Remove that removes nothing fails in Onshape, so one that does here goes the wrong
        // way: an edge picked as the direction runs the other way in cadrs.
        if x.op == BooleanOp::Remove && x.direction.is_some() {
            self.parts();
            let unchanged =
                (total_volume(&self.parts()) - volume_before).abs() < 1e-6 * volume_before.max(1.0);
            if unchanged || self.rebuild_error(id).is_some() {
                let mut flipped = x.clone();
                flipped.flip = !flipped.flip;
                self.s.run(&SetExtrude {
                    element: self.el,
                    feature: id,
                    extrude: flipped.clone(),
                    label: "Extrude".into(),
                })?;
                self.parts();
                if self.rebuild_error(id).is_none()
                    && (total_volume(&self.parts()) - volume_before).abs()
                        >= 1e-6 * volume_before.max(1.0)
                {
                    x = flipped;
                } else {
                    self.s.run(&SetExtrude {
                        element: self.el,
                        feature: id,
                        extrude: x.clone(),
                        label: "Extrude".into(),
                    })?;
                }
            }
        }
        if let Some(name) = f["name"].as_str() {
            self.s.run(&RenameFeature {
                element: self.el,
                feature: id,
                name: name.to_string(),
            })?;
        }
        self.features.insert(fid.to_string(), id);
        // It must build. Onshape's "Up to face" goes to the face's surface; cadrs's needs the
        // profile to land on the face itself: to a parallel plane, the same extrude is a blind
        // one that deep.
        self.parts();
        // Up to a vertex that doesn't build (the vertex found is not the one meant: the model
        // before it differs from Onshape's): the depth Onshape last had for it.
        if self.rebuild_error(id).is_some()
            && x.end == EndType::UpToVertex
            && let Some(d) = eval_expr(&depth, Quantity::Length, &self.vars).filter(|d| *d > 1e-6)
        {
            let mut blind = x.clone();
            blind.end = EndType::Blind;
            blind.up_to = None;
            blind.depth = d;
            blind.depth_expr = format!("{d} mm");
            self.s.run(&SetExtrude {
                element: self.el,
                feature: id,
                extrude: blind,
                label: "Extrude".into(),
            })?;
            self.parts();
            fr.notes
                .push("up-to vertex not translated: blind instead".into());
        }
        if self.rebuild_error(id).is_some()
            && let Some(blind) = self
                .up_to_as_blind(&x)
                .or_else(|| self.up_to_other_faces(&x, f))
        {
            if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                eprintln!("UPTO blind depth {} flip {}", blind.depth, blind.flip);
            }
            self.s.run(&SetExtrude {
                element: self.el,
                feature: id,
                extrude: blind,
                label: "Extrude".into(),
            })?;
            self.parts();
            if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                eprintln!("UPTO blind -> {:?}", self.rebuild_error(id));
            }
            if self.rebuild_error(id).is_none() {
                fr.notes.push(
                    "up to face imported as a blind depth (the profile goes past the face's edges)"
                        .into(),
                );
            }
        }
        // Still failing: the other faces the query could mean, as they are (a curved face the
        // profile lands on), the first that builds.
        if self.rebuild_error(id).is_some() && x.end == EndType::UpToFace {
            let tried = x.up_to;
            for face in self.up_to_candidates(f) {
                if tried.as_ref().is_some_and(
                    |t| matches!(t, UpTo::Face(r) if r.part == face.part && r.face == face.face),
                ) {
                    continue;
                }
                let mut y = x.clone();
                y.up_to = Some(UpTo::Face(face));
                self.s.run(&SetExtrude {
                    element: self.el,
                    feature: id,
                    extrude: y,
                    label: "Extrude".into(),
                })?;
                self.parts();
                if self.rebuild_error(id).is_none() {
                    fr.notes.push(
                        "up to another face the query names (the first one didn't build)".into(),
                    );
                    break;
                }
            }
            if self.rebuild_error(id).is_some() {
                self.s.run(&SetExtrude {
                    element: self.el,
                    feature: id,
                    extrude: x.clone(),
                    label: "Extrude".into(),
                })?;
                self.parts();
            }
        }
        if let Some(e) = self.rebuild_error(id) {
            fr.notes.push(format!("rebuild error: {e}"));
        }
        if !fr.notes.is_empty() {
            fr.outcome = Outcome::Partial;
        }
        Ok(())
    }

    /// [`Self::up_to_as_blind`] with the other faces the "up to" query could mean (a merged
    /// face's histories include faces of other shapes; the one the extrude meets is planar and
    /// parallel to the sketch).
    fn up_to_other_faces(&mut self, x: &ExtrudeFeature, f: &Value) -> Option<ExtrudeFeature> {
        if x.end != EndType::UpToFace {
            return None;
        }
        let faces = self.up_to_candidates(f);
        let parts = self.parts();
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            for fc in &faces {
                let pl = parts
                    .iter()
                    .find(|p| p.id == fc.part)
                    .and_then(|p| p.solid.face(&fc.face))
                    .and_then(|x| x.plane);
                eprintln!(
                    "UPTO cand {:?} plane {:?}",
                    fc.face.origin,
                    pl.map(|p| (cross(p.u, p.v), p.origin))
                );
            }
        }
        faces.into_iter().find_map(|face| {
            let mut y = x.clone();
            y.up_to = Some(UpTo::Face(face));
            self.up_to_as_blind(&y)
        })
    }

    /// The faces an extrude's "up to face" query could mean.
    fn up_to_candidates(&mut self, f: &Value) -> Vec<cadrs_core::document::FaceRef> {
        let parts = self.parts();
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "endBoundEntityFace")) {
            let Pick::Query(q) = p else { continue };
            for e in self.model(&parts).eval(&q) {
                if let crate::eval::Ent::Face(pi, fi) = e {
                    let part = &parts[pi];
                    faces.push(cadrs_core::document::FaceRef {
                        part: part.id,
                        face: part.solid.faces[fi].name,
                        seed: part.solid.face_point(fi).unwrap_or([0.0; 3]),
                    });
                }
            }
        }
        faces
    }

    /// An "Up to face" extrude to a planar face parallel to its sketch as the blind extrude
    /// that reaches the face's plane.
    fn up_to_as_blind(&mut self, x: &ExtrudeFeature) -> Option<ExtrudeFeature> {
        let Some(UpTo::Face(target)) = x.up_to else {
            return None;
        };
        if x.end != EndType::UpToFace || x.symmetric {
            return None;
        }
        let sketch = x
            .regions
            .first()
            .map(|r| r.sketch)
            .or_else(|| x.sketches.first().copied())?;
        let frame = self
            .s
            .doc
            .element(self.el)?
            .feature(sketch)?
            .sketch()?
            .plane?
            .frame();
        let n = cross(frame.u, frame.v);
        let n = if x.flip { [-n[0], -n[1], -n[2]] } else { n };
        let parts = self.parts();
        let part = parts.iter().find(|p| p.id == target.part)?;
        let face = part.solid.face(&target.face)?.plane?;
        let fnrm = cross(face.u, face.v);
        if dot(fnrm, n).abs() < 1.0 - 1e-9 {
            return None;
        }
        let d = [
            face.origin[0] - frame.origin[0],
            face.origin[1] - frame.origin[1],
            face.origin[2] - frame.origin[2],
        ];
        let t = dot(d, n);
        if t.abs() < 1e-6 {
            return None;
        }
        let mut b = x.clone();
        b.end = EndType::Blind;
        b.up_to = None;
        b.depth = t.abs();
        b.depth_expr = format!("{} mm", t.abs());
        if t < 0.0 {
            b.flip = !b.flip;
        }
        Some(b)
    }

    /// For a start offset up to an entity (a plane, or a flat face parallel to the sketch): how
    /// far its plane is from the sketch plane along the extrude's direction.
    /// A whole-sketch pick with "filter inner loops" (`outer`) as the regions it keeps, when
    /// it leaves some out (see [`refs::outer_regions`]).
    pub(crate) fn outer_regions(
        &self,
        sketch: cadrs_core::FeatureId,
        outer: bool,
    ) -> Option<Vec<cadrs_core::document::RegionRef>> {
        if !outer {
            return None;
        }
        let g = &self
            .s
            .doc
            .element(self.el)?
            .feature(sketch)?
            .sketch()?
            .geometry;
        refs::outer_regions(sketch, g)
    }

    fn start_offset_to(&mut self, x: &ExtrudeFeature, f: &Value) -> Option<f64> {
        let sketch = x
            .regions
            .first()
            .map(|r| r.sketch)
            .or_else(|| x.sketches.first().copied())?;
        let from = self
            .s
            .doc
            .element(self.el)?
            .feature(sketch)?
            .sketch()?
            .plane?
            .frame();
        let n = cross(from.u, from.v);
        let n = if x.flip { [-n[0], -n[1], -n[2]] } else { n };
        let pick = refs::picks(param(f, "startOffsetEntity"))
            .into_iter()
            .next()?;
        let targets = match self.plane_ref(&pick) {
            Some(p) => vec![p.frame()],
            None => {
                let Pick::Query(q) = pick else { return None };
                let parts = self.parts();
                // A vertex of the model: the plane through it, parallel to the sketch.
                let model = self.model(&parts);
                if let Some(at) = model
                    .vertex(&q)
                    .map(|v| v.point)
                    .or_else(|| model.cap_corner(&q))
                {
                    let t = dot(
                        [
                            at[0] - from.origin[0],
                            at[1] - from.origin[1],
                            at[2] - from.origin[2],
                        ],
                        n,
                    );
                    return Some(t);
                }
                self.model(&parts)
                    .eval(&q)
                    .into_iter()
                    .filter_map(|e| match e {
                        crate::eval::Ent::Face(pi, fi) => parts[pi].solid.faces[fi].plane,
                        crate::eval::Ent::Edge(..) => None,
                    })
                    .collect()
            }
        };
        // Every face the query could mean in the one plane.
        let mut t = None;
        for to in targets {
            if dot(cross(to.u, to.v), n).abs() < 1.0 - 1e-9 {
                return None;
            }
            let d = [
                to.origin[0] - from.origin[0],
                to.origin[1] - from.origin[1],
                to.origin[2] - from.origin[2],
            ];
            let here = dot(d, n);
            if t.is_some_and(|t: f64| (t - here).abs() > 1e-6) {
                return None;
            }
            t = Some(here);
        }
        t
    }

    /// For an end "up to" a default plane or a Plane feature (parameter `key`): the blind depth
    /// from the extrude's sketch plane to it along its direction (`flip`: against the sketch
    /// normal), and the direction that reaches it.
    fn depth_to_plane(
        &mut self,
        x: &ExtrudeFeature,
        f: &Value,
        key: &str,
        flip: bool,
    ) -> Option<(f64, bool)> {
        let target = refs::picks(param(f, key))
            .into_iter()
            .find_map(|p| self.plane_ref(&p))?;
        let sketch = x
            .regions
            .first()
            .map(|r| r.sketch)
            .or_else(|| x.sketches.first().copied());
        let from = match sketch {
            Some(sketch) => self
                .s
                .doc
                .element(self.el)?
                .feature(sketch)?
                .sketch()?
                .plane?
                .frame(),
            // A flat face of the model extruded: from its plane.
            None => {
                let face = x.faces.first()?;
                self.parts()
                    .iter()
                    .find(|p| p.id == face.part)?
                    .solid
                    .face(&face.face)?
                    .plane?
            }
        };
        let to = target.frame();
        let nt = cross(to.u, to.v);
        let mut d = cross(from.u, from.v);
        if flip {
            d = [-d[0], -d[1], -d[2]];
        }
        let along = dot(d, nt);
        if along.abs() < 1e-9 {
            return None;
        }
        let gap = [
            to.origin[0] - from.origin[0],
            to.origin[1] - from.origin[1],
            to.origin[2] - from.origin[2],
        ];
        let t = dot(gap, nt) / along;
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            eprintln!(
                "UPTO plane: from {:?} normal {d:?}, to {:?} normal {nt:?}: {t}",
                from.origin, to.origin
            );
        }
        if t.abs() < 1e-9 {
            return None;
        }
        Some(if t > 0.0 { (t, flip) } else { (-t, !flip) })
    }

    /// The blind depth (and flip) that takes `x` from its sketch plane to the height of the
    /// sketch point the parameter `key` picks, starting out with `flip`.
    fn depth_to_point(
        &mut self,
        x: &ExtrudeFeature,
        f: &Value,
        key: &str,
        flip: bool,
    ) -> Option<(f64, bool)> {
        let frame_of = |s: &Self, sketch: FeatureId| {
            Some(
                s.s.doc
                    .element(s.el)?
                    .feature(sketch)?
                    .sketch()?
                    .plane?
                    .frame(),
            )
        };
        let to = refs::picks(param(f, key)).into_iter().find_map(|p| {
            let Pick::Query(q) = p else { return None };
            if q.get("queryType")?.as_str()? != "SKETCH_ENTITY" {
                return None;
            }
            let (map, g) = self
                .sketches
                .get(refs::op_feature(q.get("operationId")?.as_str()?))?;
            let at = g
                .points
                .get(*map.points.get(q.get("sketchEntityId")?.as_str()?)?)?
                .pos;
            let fr = frame_of(self, map.feature)?;
            Some([
                fr.origin[0] + fr.u[0] * at.x + fr.v[0] * at.y,
                fr.origin[1] + fr.u[1] * at.x + fr.v[1] * at.y,
                fr.origin[2] + fr.u[2] * at.x + fr.v[2] * at.y,
            ])
        })?;
        let sketch = x
            .regions
            .first()
            .map(|r| r.sketch)
            .or_else(|| x.sketches.first().copied())?;
        let from = frame_of(self, sketch)?;
        let mut d = cross(from.u, from.v);
        if flip {
            d = [-d[0], -d[1], -d[2]];
        }
        let t = dot(
            [
                to[0] - from.origin[0],
                to[1] - from.origin[1],
                to[2] - from.origin[2],
            ],
            d,
        );
        if t.abs() < 1e-9 {
            return None;
        }
        Some(if t > 0.0 { (t, flip) } else { (-t, !flip) })
    }

    /// An end condition: its type and, for "up to", its target.
    pub(crate) fn end_bound(
        &mut self,
        bound: &str,
        f: &Value,
        prefix: &str,
        fr: &mut FeatureReport,
    ) -> (EndType, Option<UpTo>) {
        match bound {
            "THROUGH_ALL" => (EndType::ThroughAll, None),
            "UP_TO_NEXT" => (EndType::UpToNext, None),
            "UP_TO_SURFACE" => {
                let key = if prefix == "endBound" {
                    "endBoundEntityFace"
                } else {
                    "secondDirectionBoundEntityFace"
                };
                let target = refs::picks(param(f, key))
                    .into_iter()
                    .find_map(|p| match p {
                        Pick::Query(q) => self.face_of(&q),
                        _ => None,
                    });
                if std::env::var_os("CADRS_ONSHAPE_TRACE").is_some()
                    && let Some(t) = &target
                {
                    let parts = self.parts();
                    if let Some(p) = parts.iter().find(|p| p.id == t.part) {
                        let planar = p.solid.face(&t.face).map(|f| f.plane.is_some());
                        eprintln!(
                            "    [up to] face {:?} planar {planar:?}; its part has {} faces",
                            t.face.origin,
                            p.solid.faces.len()
                        );
                    }
                }
                match target {
                    Some(face) => (EndType::UpToFace, Some(UpTo::Face(face))),
                    None => {
                        fr.notes
                            .push("up-to face not translated: blind instead".into());
                        (EndType::Blind, None)
                    }
                }
            }
            "UP_TO_VERTEX" => {
                let key = if prefix == "endBound" {
                    "endBoundEntityVertex"
                } else {
                    "secondDirectionBoundEntityVertex"
                };
                // A vertex of the model; a sketch's point has no part, and is gone up to as a
                // depth by the caller ([`Self::depth_to_point`]).
                let parts = self.parts();
                let model = self.model(&parts);
                let target = refs::picks(param(f, key))
                    .into_iter()
                    .find_map(|p| match p {
                        Pick::Query(q) => model.vertex(&q),
                        _ => None,
                    });
                match target {
                    Some(v) => (EndType::UpToVertex, Some(UpTo::Vertex(v))),
                    None => {
                        fr.notes
                            .push("up-to vertex not translated: blind instead".into());
                        (EndType::Blind, None)
                    }
                }
            }
            "BLIND" | "SYMMETRIC" | "" => (EndType::Blind, None),
            other => {
                fr.notes
                    .push(format!("end type {other} not imported: blind instead"));
                (EndType::Blind, None)
            }
        }
    }

    /// Names the parts and sets their materials as in Onshape, matching parts by volume and
    /// centroid, and records how well each matched.
    fn name_parts(&mut self) {
        if std::env::var_os("CADRS_ONSHAPE_DEBUG_FACES").is_some() {
            let names: HashMap<uuid::Uuid, String> = self
                .s
                .doc
                .element(self.el)
                .map(|e| {
                    e.features()
                        .iter()
                        .map(|f| (f.id.0, f.name.clone()))
                        .collect()
                })
                .unwrap_or_default();
            for part in self.parts() {
                let mut planes: HashMap<(i64, i64, i64, i64), Vec<String>> = HashMap::new();
                for f in &part.solid.faces {
                    let Some(pl) = f.plane else { continue };
                    let n = cross(pl.u, pl.v);
                    let k = (
                        (n[0] * 1000.0).round() as i64,
                        (n[1] * 1000.0).round() as i64,
                        (n[2] * 1000.0).round() as i64,
                        (dot(n, pl.origin) * 1000.0).round() as i64,
                    );
                    planes.entry(k).or_default().push(
                        format!(
                            "{}:{:?}",
                            names.get(&f.name.op).cloned().unwrap_or_default(),
                            f.name.origin
                        )
                        .chars()
                        .take(60)
                        .collect(),
                    );
                }
                for (k, v) in planes.iter().filter(|(_, v)| v.len() > 1) {
                    eprintln!("COPLANAR {} {:?}: {} faces {:?}", part.name, k, v.len(), v);
                }
            }
        }
        let Some(mp) = read_json(&self.raw.dir.join("massproperties.json")) else {
            return;
        };
        let parts_json = read_json(&self.raw.dir.join("parts.json")).unwrap_or(Value::Null);
        let details = read_json(&self.raw.dir.join("bodydetails.json")).unwrap_or(Value::Null);
        let parts = self.parts();
        // Onshape's solid parts: id, name, volume (and its tolerance band), bounding box of
        // their vertices (the centroid is zero for parts without a material, so it can't match).
        struct Os {
            pid: String,
            name: String,
            volume: f64,
            band: (f64, f64),
            bbox: Option<[f64; 6]>,
            /// Its face count, from the body details.
            faces: Option<usize>,
            info: Option<Value>,
            /// A sheet (surface) body: matched by its box alone.
            sheet: bool,
        }
        let mut onshape = Vec::new();
        // Composite parts (an Import with "Create composite"): Onshape's one composite against
        // the parts the Import made here, summed.
        let imports: Vec<(String, FeatureId)> = self
            .raw
            .features()
            .and_then(|f| f["features"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|f| {
                f["featureType"].as_str() == Some("importForeign")
                    && param(f, "createComposite").and_then(|p| p["value"].as_bool()) == Some(true)
            })
            .filter_map(|f| {
                let name = param(f, "compositeName")
                    .and_then(|p| p["value"].as_str())
                    .unwrap_or_default()
                    .to_string();
                Some((name, *self.features.get(f["featureId"].as_str()?)?))
            })
            .collect();
        // (The composite parts the importer made of them are parts of their Composite features.)
        let imports: Vec<(String, FeatureId)> = imports
            .iter()
            .cloned()
            .chain(self.raw.features().into_iter().flat_map(|f| {
                f["features"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|f| {
                        f["featureType"].as_str() == Some("importForeign")
                            && param(f, "createComposite").and_then(|p| p["value"].as_bool())
                                == Some(true)
                    })
                    .filter_map(|f| {
                        let name = param(&f, "compositeName")
                            .and_then(|p| p["value"].as_str())
                            .unwrap_or_default()
                            .to_string();
                        Some((
                            name,
                            self.feature_id(&format!("{}.composite", f["featureId"].as_str()?)),
                        ))
                    })
                    .collect::<Vec<_>>()
            }))
            .collect();
        let mut in_composites: std::collections::HashSet<cadrs_core::ids::PartId> =
            std::collections::HashSet::new();
        for (pid, b) in mp["bodies"].as_object().into_iter().flatten() {
            let info = parts_json
                .as_array()
                .and_then(|a| a.iter().find(|p| p["partId"].as_str() == Some(pid)));
            if info.and_then(|p| p["bodyType"].as_str()) != Some("composite") {
                continue;
            }
            let name = info
                .and_then(|p| p["name"].as_str())
                .unwrap_or(pid)
                .to_string();
            let vol = b["volume"]
                .as_array()
                .and_then(|v| v.first())
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                * 1e9;
            let volume = |p: &&Part| {
                p.mass
                    .as_ref()
                    .map(|m| m.volume)
                    .unwrap_or_else(|| p.solid.volume())
            };
            let features: Vec<FeatureId> = imports
                .iter()
                .filter(|(n, _)| *n == name || imports.len() == 1)
                .map(|(_, f)| *f)
                .collect();
            let mut mine: Vec<&Part> = parts
                .iter()
                .filter(|p| {
                    features.contains(&p.id.feature)
                        || p.features.iter().any(|f| features.contains(f))
                })
                .collect();
            if mine.is_empty() {
                // A composite brought in by a Derived feature: the feature whose parts add up to
                // it best.
                let mut groups: HashMap<FeatureId, Vec<&Part>> = HashMap::new();
                for p in parts.iter().filter(|p| !in_composites.contains(&p.id)) {
                    groups.entry(p.id.feature).or_default().push(p);
                }
                if let Some((_, g)) = groups
                    .into_iter()
                    .filter(|(_, g)| g.len() > 1 || imports.is_empty())
                    .map(|(f, g)| {
                        let sum: f64 = g.iter().map(volume).sum();
                        ((sum - vol).abs() / vol.abs().max(1e-9), (f, g))
                    })
                    .filter(|(d, _)| *d < 0.05)
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, x)| x)
                {
                    mine = g;
                }
            }
            in_composites.extend(mine.iter().map(|p| p.id));
            let sum: f64 = mine.iter().map(volume).sum();
            self.report.parts.push(PartCheck {
                name,
                onshape_volume: vol,
                cadrs_volume: (!mine.is_empty()).then_some(sum),
                bbox_note: None,
                faces: None,
            });
        }
        for (pid, b) in mp["bodies"].as_object().into_iter().flatten() {
            if pid == "-all-" {
                continue;
            }
            let info = parts_json
                .as_array()
                .and_then(|a| a.iter().find(|p| p["partId"].as_str() == Some(pid)))
                .cloned();
            if info
                .as_ref()
                .is_some_and(|p| p["bodyType"].as_str().is_some_and(|t| t != "solid"))
            {
                continue;
            }
            let v = |i: usize| {
                b["volume"]
                    .as_array()
                    .and_then(|v| v.get(i))
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
                    * 1e9
            };
            let body = details["bodies"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["id"].as_str() == Some(pid)));
            let bbox = body.and_then(|b| {
                bbox_of(
                    b["vertices"]
                        .as_array()?
                        .iter()
                        .filter_map(|v| point_mm(&v["point"])),
                )
            });
            onshape.push(Os {
                pid: pid.clone(),
                name: info
                    .as_ref()
                    .and_then(|p| p["name"].as_str())
                    .unwrap_or(pid)
                    .to_string(),
                volume: v(0),
                band: (v(1), v(2)),
                bbox,
                faces: body.and_then(|b| b["faces"].as_array()).map(Vec::len),
                info,
                sheet: false,
            });
        }
        // Sheet bodies (silkscreen, a PCB's soldermask, …) have no mass properties: their boxes.
        let box_of = |pid: &str| {
            let body = details["bodies"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["id"].as_str() == Some(pid)))?;
            bbox_of(
                body["vertices"]
                    .as_array()?
                    .iter()
                    .filter_map(|v| point_mm(&v["point"])),
            )
        };
        for info in parts_json
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["bodyType"].as_str() == Some("sheet"))
        {
            let Some(pid) = info["partId"].as_str() else {
                continue;
            };
            if onshape.iter().any(|o| o.pid == pid) {
                continue;
            }
            let name = info["name"].as_str().unwrap_or(pid).to_string();
            onshape.push(Os {
                pid: pid.to_string(),
                name,
                volume: 0.0,
                band: (0.0, 0.0),
                bbox: box_of(pid),
                faces: None,
                info: Some(info.clone()),
                sheet: true,
            });
        }
        let cadrs: Vec<(usize, f64, Option<[f64; 6]>)> = parts
            .iter()
            .enumerate()
            .filter(|(_, p)| !in_composites.contains(&p.id))
            // The box of its vertices, as Onshape's is (a mesh reaches past them round a curve).
            .map(|(i, p)| {
                (
                    i,
                    p.mass
                        .as_ref()
                        .map(|m| m.volume)
                        .unwrap_or_else(|| p.solid.volume()),
                    bbox_of(p.solid.vertices.iter().map(|v| v.point))
                        .or_else(|| bbox_of(p.solid.positions.iter().copied())),
                )
            })
            .collect();
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            for o in &onshape {
                eprintln!("PARTS onshape {}: {:.1} mm³ {:?}", o.name, o.volume, o.bbox);
            }
            for (_, v, bb) in &cadrs {
                eprintln!("PARTS cadrs: {v:.1} mm³ {bb:?}");
            }
        }
        // Pair them best first: close boxes, close volumes. A sheet pairs with a part without
        // volume, by its box.
        let mut pairs = Vec::new();
        for (oi, o) in onshape.iter().enumerate() {
            for (ci, (i, v, bb)) in cadrs.iter().enumerate() {
                let surface = parts[*i].kind == cadrs_core::parts::PartKind::Surface;
                let db = match (o.bbox, bb) {
                    (Some(a), Some(b)) => (0..6).map(|k| (a[k] - b[k]).abs()).sum::<f64>(),
                    _ => 0.0,
                };
                let size = o
                    .bbox
                    .map(|a| (a[3] - a[0]) + (a[4] - a[1]) + (a[5] - a[2]))
                    .unwrap_or(1.0)
                    .max(1e-6);
                if o.sheet || surface {
                    if o.sheet && surface && o.bbox.is_some() && db / size < 0.2 {
                        pairs.push((db / size, oi, ci));
                    }
                    continue;
                }
                let dv = (v - o.volume).abs() / o.volume.abs().max(1e-9);
                if dv < 0.5 || db / size < 0.2 {
                    pairs.push((db / size + dv, oi, ci));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut matched: HashMap<usize, usize> = HashMap::new();
        let mut used = std::collections::HashSet::new();
        for (_, oi, ci) in pairs {
            if !matched.contains_key(&oi) && used.insert(ci) {
                matched.insert(oi, ci);
            }
        }
        // Sheets Onshape gives no geometry for (its body details list solids only): by name, in
        // order (Onshape numbers parts in the order it reads the file, as the reader here does),
        // when as many are left on each side.
        let mut sheets: Vec<(&str, Vec<usize>)> = Vec::new();
        for (oi, o) in onshape
            .iter()
            .enumerate()
            .filter(|(oi, o)| o.sheet && !matched.contains_key(oi))
        {
            match sheets.iter_mut().find(|(n, _)| *n == o.name) {
                Some((_, v)) => v.push(oi),
                None => sheets.push((&o.name, vec![oi])),
            }
        }
        for (name, ois) in sheets {
            let cis: Vec<usize> = cadrs
                .iter()
                .enumerate()
                .filter(|(ci, (i, ..))| {
                    !used.contains(ci)
                        && parts[*i].kind == cadrs_core::parts::PartKind::Surface
                        && same_product(&parts[*i].name, name)
                })
                .map(|(ci, _)| ci)
                .collect();
            if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() && cis.len() != ois.len() {
                let surfaces: Vec<&str> = cadrs
                    .iter()
                    .filter(|(i, ..)| parts[*i].kind == cadrs_core::parts::PartKind::Surface)
                    .map(|(i, ..)| parts[*i].name.as_str())
                    .take(8)
                    .collect();
                eprintln!(
                    "SHEETS {name}: {} in Onshape, {} here; surfaces here e.g. {surfaces:?}",
                    ois.len(),
                    cis.len()
                );
            }
            if cis.len() == ois.len() {
                for (oi, ci) in ois.into_iter().zip(cis) {
                    used.insert(ci);
                    matched.insert(oi, ci);
                }
            }
        }
        // For assemblies: which part each Onshape part became, and how far it sits from
        // Onshape's. A STEP import here places each part where the file's assembly puts it, while
        // Onshape keeps a part in its own coordinates and moves it in its assemblies; the vertex
        // boxes give that move (when they differ by a translation).
        let map: HashMap<String, (cadrs_core::ids::PartId, [f64; 3])> = matched
            .iter()
            .map(|(oi, ci)| {
                let part = &parts[cadrs[*ci].0];
                let ours = bbox_of(part.solid.vertices.iter().map(|v| v.point));
                (
                    onshape[*oi].pid.clone(),
                    (part.id, offset(onshape[*oi].bbox, ours)),
                )
            })
            .collect();
        crate::eval::set_part_map(self.doc_id, &self.raw.id, map);
        // Onshape's part colours, one command per colour.
        let mut colours: Vec<(Appearance, Vec<cadrs_core::ids::PartId>)> = Vec::new();
        for (oi, o) in onshape.iter().enumerate() {
            let m = matched.get(&oi).map(|ci| &cadrs[*ci]);
            let mut check = PartCheck {
                name: o.name.clone(),
                onshape_volume: o.volume,
                cadrs_volume: m.map(|c| c.1),
                bbox_note: None,
                faces: o.faces.zip(m.map(|c| parts[c.0].solid.faces.len())),
            };
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_FACES").is_some()
                && let (Some(c), Some((a, b))) = (m, check.faces)
                && a != b
            {
                face_diff(&o.name, &parts[c.0], &details, &o.pid);
            }
            // Within Onshape's own tolerance band counts as equal.
            if let Some(c) = m
                && c.1 >= o.band.0.min(o.volume)
                && c.1 <= o.band.1.max(o.volume)
            {
                check.cadrs_volume = Some(o.volume);
            }
            // Moved: Onshape's vertices reach outside the part's mesh here (its vertex box can
            // differ without that, where the kernels split a round face's seam differently).
            let inside = |a: [f64; 6], i: usize| {
                bbox_of(parts[i].solid.positions.iter().copied()).is_some_and(|b| {
                    (0..3).all(|k| a[k] >= b[k] - 0.01 && a[k + 3] <= b[k + 3] + 0.01)
                })
            };
            if let (Some(c), Some(a)) = (m, o.bbox)
                && let Some(b) = c.2
                && !inside(a, c.0)
            {
                let d: Vec<String> = ["x-", "y-", "z-", "x+", "y+", "z+"]
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| (a[*k] - b[*k]).abs() > 0.01)
                    .map(|(k, n)| format!("{n} {:+.2}", b[k] - a[k]))
                    .collect();
                if !d.is_empty() {
                    check.bbox_note = Some(format!("box differs (mm): {}", d.join(", ")));
                }
            }
            if let Some(c) = m {
                let part = &parts[c.0];
                self.s
                    .run(&RenamePart {
                        element: self.el,
                        part: part.id,
                        name: o.name.clone(),
                    })
                    .ok();
                let material = o
                    .info
                    .as_ref()
                    .and_then(|i| i["material"]["displayName"].as_str())
                    .and_then(cadrs_core::material::library);
                if material.is_some() {
                    self.s
                        .run(&SetPartMaterial {
                            element: self.el,
                            parts: vec![part.id],
                            material,
                        })
                        .ok();
                }
                if let Some(a) = o.info.as_ref().and_then(|i| appearance(&i["appearance"])) {
                    match colours.iter_mut().find(|(c, _)| *c == a) {
                        Some((_, ps)) => ps.push(part.id),
                        None => colours.push((a, vec![part.id])),
                    }
                }
            }
            self.report.parts.push(check);
        }
        for (a, parts) in colours {
            self.s
                .run(&SetPartAppearance {
                    element: self.el,
                    parts,
                    appearance: Some(a),
                })
                .ok();
        }
    }
}

/// Whether a cadrs import piece named `ours` ("<product>", "<product> (3)") is of the product
/// Onshape named `theirs` (the product's name, which Onshape may give a suffix: "…__NONE").
fn same_product(ours: &str, theirs: &str) -> bool {
    let base = match ours.rsplit_once(" (") {
        Some((b, k))
            if k.strip_suffix(')')
                .is_some_and(|k| k.parse::<u32>().is_ok()) =>
        {
            b
        }
        _ => ours,
    };
    theirs == base
        || theirs
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with("__"))
}

/// How far box `b` sits from box `a` when it is `a` moved (zero otherwise, or without both).
fn offset(a: Option<[f64; 6]>, b: Option<[f64; 6]>) -> [f64; 3] {
    let (Some(a), Some(b)) = (a, b) else {
        return [0.0; 3];
    };
    let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    if (0..3).all(|k| (b[k + 3] - a[k + 3] - d[k]).abs() < 1e-3) {
        d
    } else {
        [0.0; 3]
    }
}

/// An Onshape part appearance (`{"color": {"red", "green", "blue"}, "opacity"}`, 0–255).
fn appearance(v: &Value) -> Option<Appearance> {
    let c = &v["color"];
    let ch = |k: &str| c[k].as_u64().map(|x| x.min(255) as u8);
    let alpha = v["opacity"].as_u64().map_or(255, |x| x.min(255) as u8);
    Some(Appearance::rgb(ch("red")?, ch("green")?, ch("blue")?).with_alpha(alpha))
}

/// The model edges a region query names (edges not made by sketch `sketch`), outermost ones:
/// what they were derived from is not searched further.
fn model_edges<'q>(
    q: &'q crate::query::Value,
    sketch: &str,
    out: &mut Vec<&'q crate::query::Value>,
) {
    use crate::query::Value as Q;
    match q {
        Q::Typed(_, v) => {
            let is_edge = q.get("entityType").and_then(Q::as_str) == Some("EDGE");
            let qtype = q.get("queryType").and_then(Q::as_str).unwrap_or_default();
            let op = q
                .get("operationId")
                .and_then(Q::as_str)
                .map(refs::op_feature);
            if is_edge
                && !matches!(qtype, "SKETCH_ENTITY" | "IMPRINT")
                && op.is_some_and(|o| o != sketch)
            {
                out.push(q);
                return;
            }
            model_edges(v, sketch, out);
        }
        Q::Map(m) => m.iter().for_each(|(_, v)| model_edges(v, sketch, out)),
        Q::Array(a) => a.iter().for_each(|v| model_edges(v, sketch, out)),
        _ => {}
    }
}

/// Which region inside a hole of a face [`PartStudio::hole_region`] looks for, if any.
#[derive(Clone, Copy, PartialEq)]
enum Hole {
    No,
    Only,
    Most,
}

/// What a region query can turn out to be.
pub(crate) enum FaceOrRegion {
    Face(cadrs_core::document::FaceRef),
    Region(cadrs_core::document::RegionRef),
}

/// Debugging a face count that differs from Onshape's: the faces only one side has, by plane
/// (its normal and offset, mm) or as curved, and area (mm²).
fn face_diff(name: &str, part: &Part, details: &Value, pid: &str) {
    // Planes by their normal pointing one fixed way (Onshape's isn't always the outward one).
    let key = |plane: Option<([f64; 3], f64)>, area: f64| match plane {
        Some((n, d)) => {
            let flip = n.iter().find(|c| c.abs() > 1e-6).is_some_and(|c| *c < 0.0);
            let (n, d) = if flip { (n.map(|c| -c), -d) } else { (n, d) };
            // (No "-0.00": a component that rounds to nothing is 0.)
            let n = n.map(|c| if c.abs() < 5e-3 { 0.0 } else { c });
            format!(
                "plane ({:.2}, {:.2}, {:.2}) {:.1}, {:.0} mm²",
                n[0], n[1], n[2], d, area
            )
        }
        None => format!("curved, {area:.0} mm²"),
    };
    let s = &part.solid;
    let named: Vec<(String, &cadrs_sketch::FaceName)> = s
        .faces
        .iter()
        .map(|f| {
            let area: f64 = (0..f.triangle_count)
                .map(|t| {
                    let i = 3 * (f.first_triangle + t);
                    let [a, b, c] = [0, 1, 2].map(|k| s.positions[s.indices[i + k] as usize]);
                    let x = cross(
                        [b[0] - a[0], b[1] - a[1], b[2] - a[2]],
                        [c[0] - a[0], c[1] - a[1], c[2] - a[2]],
                    );
                    dot(x, x).sqrt() / 2.0
                })
                .sum();
            let plane = f.plane.map(|p| {
                let n = cross(p.u, p.v);
                (n, dot(n, p.origin))
            });
            (key(plane, area), &f.name)
        })
        .collect();
    let mut ours: Vec<String> = named.iter().map(|x| x.0.clone()).collect();
    let mut theirs: Vec<String> = details["bodies"]
        .as_array()
        .and_then(|a| a.iter().find(|b| b["id"].as_str() == Some(pid)))
        .and_then(|b| b["faces"].as_array())
        .into_iter()
        .flatten()
        .map(|f| {
            let s = &f["surface"];
            let area = f["area"].as_f64().unwrap_or(0.0) * 1e6;
            let plane = (s["type"].as_str() == Some("PLANE"))
                .then(|| {
                    let n = point_mm(&s["normal"])?.map(|c| c / 1000.0);
                    let o = point_mm(&s["origin"])?;
                    Some((n, dot(n, o)))
                })
                .flatten();
            key(plane, area)
        })
        .collect();
    ours.sort();
    theirs.sort();
    let only = |a: &[String], b: &[String]| {
        let mut b = b.to_vec();
        a.iter()
            .filter(|x| match b.iter().position(|y| y == *x) {
                Some(i) => {
                    b.remove(i);
                    false
                }
                None => true,
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    for f in only(&ours, &theirs) {
        let names: Vec<String> = named
            .iter()
            .filter(|x| x.0 == f)
            .map(|x| format!("{:?}", x.1))
            .collect();
        eprintln!("FACES {name}: only here: {f} ({})", names.join("; "));
    }
    for f in only(&theirs, &ours) {
        eprintln!("FACES {name}: only in Onshape: {f}");
    }
}

/// A polygon's signed area.
fn polygon_area(p: &[cadrs_sketch::Vec2]) -> f64 {
    (0..p.len())
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        / 2.0
}

/// The sketch op drawing an imprinted edge as a sketch curve.
fn drawn(shape: &cadrs_sketch::ImprintShape) -> cadrs_sketch::SketchOp {
    use cadrs_sketch::{ImprintShape, SketchOp, Vec2};
    match *shape {
        ImprintShape::Line(a, b) => SketchOp::AddPolyline {
            points: vec![a, b],
            closed: false,
            construction: false,
            label: "Add line",
        },
        ImprintShape::Circle(c, r) => SketchOp::AddCircle {
            center: c,
            radius: r,
            construction: false,
        },
        ImprintShape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            let at = |t: f64| Vec2::new(center.x + radius * t.cos(), center.y + radius * t.sin());
            SketchOp::AddArc {
                center,
                start: at(start_angle),
                end: at(start_angle + sweep),
                construction: false,
            }
        }
        ImprintShape::Ellipse {
            center,
            major,
            minor,
        } => SketchOp::AddEllipse {
            center,
            major,
            minor,
            construction: false,
        },
    }
}

/// A point on an imprinted edge (its middle).
fn imprint_point(shape: &cadrs_sketch::ImprintShape) -> cadrs_sketch::Vec2 {
    use cadrs_sketch::ImprintShape;
    match *shape {
        ImprintShape::Line(a, b) => cadrs_sketch::Vec2::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
        ImprintShape::Circle(c, r) => cadrs_sketch::Vec2::new(c.x + r, c.y),
        ImprintShape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            let t = start_angle + sweep / 2.0;
            cadrs_sketch::Vec2::new(center.x + radius * t.cos(), center.y + radius * t.sin())
        }
        ImprintShape::Ellipse { major, .. } => major,
    }
}

/// Whether `p` lies on one of the closed polylines `loops`.
fn on_loops(loops: &[Vec<cadrs_sketch::Vec2>], p: cadrs_sketch::Vec2) -> bool {
    loops.iter().any(|l| {
        (0..l.len()).any(|i| {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            imprint_distance(&cadrs_sketch::ImprintShape::Line(a, b), p) < 1e-2
        })
    })
}

/// How far `p` is from an imprinted edge's curve.
fn imprint_distance(shape: &cadrs_sketch::ImprintShape, p: cadrs_sketch::Vec2) -> f64 {
    use cadrs_sketch::ImprintShape;
    match *shape {
        ImprintShape::Line(a, b) => {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len2 = (dx * dx + dy * dy).max(1e-18);
            let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
            p.distance(cadrs_sketch::Vec2::new(a.x + t * dx, a.y + t * dy))
        }
        ImprintShape::Circle(c, r)
        | ImprintShape::Arc {
            center: c,
            radius: r,
            ..
        } => (p.distance(c) - r).abs(),
        ImprintShape::Ellipse {
            center,
            major,
            minor,
        } => cadrs_sketch::geom::EllipseGeom::new(center, major, minor).distance(p),
    }
}

/// A sketch plane on face `fi` of `part` as the model is now (the app's face plane: the
/// feature that made the face if it is a part feature, else the part's; the face's frame and a
/// point on it). Unlike `parts::face_plane` it doesn't rebuild up to that feature, so a face a
/// later feature split (and renamed) still works.
/// The frozen context entities (`foreignId`s of "In context entity" subfeatures) the features of
/// Part Studio `el` name.
fn in_context_entities(el: &RawElement) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let Some(json) = el.features() else {
        return out;
    };
    for f in json["features"].as_array().into_iter().flatten() {
        for sf in f["subFeatures"].as_array().into_iter().flatten() {
            if param(sf, "isInContext").and_then(|p| p["value"].as_bool()) == Some(true)
                && let Some(id) = param(sf, "foreignId").and_then(|p| p["foreignId"].as_str())
            {
                out.insert(id.to_string());
            }
        }
    }
    out
}

/// Whether Onshape made feature `f` in the context of an assembly: it has "In context entity"
/// subfeatures (`importForeign` with `isInContext`), whose frozen geometry isn't exported.
pub(crate) fn is_in_context(f: &Value) -> bool {
    f["subFeatures"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|sf| param(sf, "isInContext").and_then(|p| p["value"].as_bool()) == Some(true))
}

fn plane_on(
    features: &[cadrs_core::document::Feature],
    part: &Part,
    fi: usize,
) -> Option<PlaneRef> {
    let face = &part.solid.faces[fi];
    let frame = face.plane?;
    let maker = FeatureId(face.name.op);
    let feature = if features
        .iter()
        .any(|f| f.id == maker && f.is_part_feature())
    {
        maker
    } else {
        part.id.feature
    };
    Some(PlaneRef::Face(cadrs_sketch::FacePlane {
        feature: feature.0,
        face: face.name,
        origin: frame.origin,
        u: frame.u,
        v: frame.v,
        seed: part.solid.face_point(fi),
        upright: false,
        back: false,
    }))
}

/// The total volume of the solid parts (mm³).
fn total_volume(parts: &[Part]) -> f64 {
    parts
        .iter()
        .map(|p| {
            p.mass
                .as_ref()
                .map(|m| m.volume)
                .unwrap_or_else(|| p.solid.volume())
        })
        .sum()
}

/// How many of `pts` (world, near the face's plane) lie inside face `fi` of `part` (its
/// boundary loops, even-odd), seen along its normal.
fn points_on_face(part: &Part, fi: usize, pts: &[[f64; 3]]) -> usize {
    let face = &part.solid.faces[fi];
    let Some(frame) = face.plane else { return 0 };
    let to2 = |p: &[f64; 3]| {
        let d = [
            p[0] - frame.origin[0],
            p[1] - frame.origin[1],
            p[2] - frame.origin[2],
        ];
        (dot(d, frame.u), dot(d, frame.v))
    };
    let loops: Vec<Vec<(f64, f64)>> = face
        .loops
        .iter()
        .map(|l| l.iter().map(to2).collect())
        .collect();
    pts.iter()
        .filter(|p| {
            let (x, y) = to2(p);
            let mut inside = false;
            for l in &loops {
                for i in 0..l.len() {
                    let (a, b) = (l[i], l[(i + 1) % l.len()]);
                    if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1) {
                        inside = !inside;
                    }
                }
            }
            inside
        })
        .count()
}

/// Whether sketch plane `p` faces along `n` and lies within `tol` mm of `o`.
fn plane_near(p: &PlaneRef, n: [f64; 3], o: [f64; 3], tol: f64) -> bool {
    let f = p.frame();
    let fnrm = cross(f.u, f.v);
    let d = [o[0] - f.origin[0], o[1] - f.origin[1], o[2] - f.origin[2]];
    dot(fnrm, n) > 1.0 - 1e-6 && dot(d, fnrm).abs() < tol
}

/// Whether sketch plane `p` is the plane through `o` with normal `n` (world, mm).
fn plane_matches(p: &PlaneRef, n: [f64; 3], o: [f64; 3]) -> bool {
    let f = p.frame();
    let fnrm = cross(f.u, f.v);
    let d = [o[0] - f.origin[0], o[1] - f.origin[1], o[2] - f.origin[2]];
    dot(fnrm, n) > 1.0 - 1e-6 && dot(d, fnrm).abs() < 1e-4
}

/// The bounding box (min xyz, max xyz) of points.
fn bbox_of(points: impl Iterator<Item = [f64; 3]>) -> Option<[f64; 6]> {
    let mut b: Option<[f64; 6]> = None;
    for p in points {
        let x = b.get_or_insert([p[0], p[1], p[2], p[0], p[1], p[2]]);
        for k in 0..3 {
            x[k] = x[k].min(p[k]);
            x[k + 3] = x[k + 3].max(p[k]);
        }
    }
    b
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// A point of Onshape's body details in mm: `{x, y, z}` or `[x, y, z]` (m), as the API versions
/// give it.
pub(crate) fn point_mm(p: &Value) -> Option<[f64; 3]> {
    match p {
        Value::Array(a) => Some([
            a.first()?.as_f64()? * 1000.0,
            a.get(1)?.as_f64()? * 1000.0,
            a.get(2)?.as_f64()? * 1000.0,
        ]),
        _ => Some([
            p["x"].as_f64()? * 1000.0,
            p["y"].as_f64()? * 1000.0,
            p["z"].as_f64()? * 1000.0,
        ]),
    }
}

/// Onshape's vertices and edges of the final parts in `bodydetails.json`: topology id → a
/// vertex's position, or an edge's start, middle and end (mm). Ids are a body's own: a solid's
/// win over a sheet's that happen to match.
fn body_topology(details: &Value) -> HashMap<String, Vec<[f64; 3]>> {
    let mm = point_mm;
    let mut out = HashMap::new();
    // Solids first.
    let mut bodies: Vec<&Value> = details["bodies"].as_array().into_iter().flatten().collect();
    bodies.sort_by_key(|b| {
        !b["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("solid"))
    });
    for b in bodies {
        for v in b["vertices"].as_array().into_iter().flatten() {
            if let (Some(id), Some(p)) = (v["id"].as_str(), mm(&v["point"])) {
                out.entry(id.to_string()).or_insert_with(|| vec![p]);
            }
        }
        for e in b["edges"].as_array().into_iter().flatten() {
            let g = &e["geometry"];
            if let (Some(id), Some(a), Some(m), Some(z)) = (
                e["id"].as_str(),
                mm(&g["startPoint"]),
                mm(&g["midPoint"]),
                mm(&g["endPoint"]),
            ) {
                out.entry(id.to_string()).or_insert_with(|| vec![a, m, z]);
            }
        }
    }
    out
}

/// The cadrs id of Onshape version `version` of document `doc`.
pub fn version_id(doc: &str, version: &str) -> cadrs_core::history_log::VersionId {
    cadrs_core::history_log::VersionId(uuid::Uuid::from_u128(stable_u128(&[
        doc, "version", version,
    ])))
}

/// The imported document's history with Onshape's versions whose Part Studios were scraped
/// (`versions/<version>/<element>/features.json`): each a state of the document whose
/// Part Studios hold the features they had then (the feature lists Onshape's versions keep are
/// a prefix of today's, the features since added after them), then today's. So another
/// document's Derived feature can pin one, as Onshape's does. `None` when no version was scraped
/// or one isn't a prefix of today's features.
pub fn history_with_versions(
    raw: &RawDocument,
    doc: &Document,
    meta: &DocumentMeta,
    user: &str,
) -> Option<cadrs_core::history_log::HistoryLog> {
    let versions_json = read_json(&raw.dir.join("versions.json"))?;
    let mut states: Vec<(i64, String, String, Document)> = Vec::new();
    for v in versions_json.as_array().into_iter().flatten() {
        let (Some(vid), Some(name)) = (v["id"].as_str(), v["name"].as_str()) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(raw.dir.join("versions").join(vid)) else {
            continue;
        };
        let mut at = doc.clone();
        // One folder per Part Studio, with its feature list at the version.
        for dir in files.flatten() {
            let Some(el_id) = dir.file_name().to_str().map(String::from) else {
                continue;
            };
            let Some(list) = read_json(&dir.path().join("features.json")) else {
                continue;
            };
            let ids: Vec<cadrs_core::ids::FeatureId> = list["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|f| {
                    f["featureId"]
                        .as_str()
                        .or_else(|| f["message"]["featureId"].as_str())
                })
                .map(|fid| {
                    cadrs_core::ids::FeatureId::from_u128(stable_u128(&[&raw.id, &el_id, fid]))
                })
                .collect();
            let element = ElementId::from_u128(stable_u128(&[&raw.id, &el_id]));
            let el = at.elements.iter_mut().find(|e| e.id == element)?;
            let cadrs_core::document::ElementKind::PartStudio { features, .. } = &mut el.kind
            else {
                return None;
            };
            // Up to the last of its features; every one of them must be there.
            let last = features.iter().rposition(|f| ids.contains(&f.id))?;
            if ids
                .iter()
                .any(|id| !features[..=last].iter().any(|f| f.id == *id))
            {
                return None;
            }
            features.truncate(last + 1);
        }
        states.push((
            timestamp(v["createdAt"].as_str()).unwrap_or(meta.created),
            vid.to_string(),
            name.to_string(),
            at,
        ));
    }
    if states.is_empty() {
        return None;
    }
    states.sort_by_key(|s| s.0);
    let mut log = cadrs_core::history_log::HistoryLog::start(&states[0].3, states[0].0, user);
    for (time, vid, name, at) in &states {
        log.catch_up(at, *time, user);
        log.create_version_with_id(version_id(&raw.id, vid), name, "", *time, user);
    }
    log.catch_up(
        doc,
        meta.modified.max(states.last().map_or(0, |s| s.0)),
        user,
    );
    Some(log)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What cadrs keeps for an Onshape expression read as `value`, with `#side` 30 mm and
    /// `#count` 3 defined.
    fn kept(onshape: &str, q: Quantity, value: f64) -> String {
        let env = vec![
            (
                "side".to_string(),
                VarValue {
                    value: 30.0,
                    quantity: Quantity::Length,
                },
            ),
            (
                "count".to_string(),
                VarValue {
                    value: 3.0,
                    quantity: Quantity::Count,
                },
            ),
        ];
        keep_expr(onshape, q, value, &env)
    }

    #[test]
    fn an_expression_cadrs_reads_the_same_is_kept() {
        // A variable, and arithmetic on variables: the field follows them.
        assert_eq!(kept("#side", Quantity::Length, 30.0), "#side");
        assert_eq!(kept("#side / 2", Quantity::Length, 15.0), "#side / 2");
        assert_eq!(kept("#count", Quantity::Count, 3.0), "#count");
        assert_eq!(
            kept("#side + #side*2", Quantity::Length, 90.0),
            "#side + #side*2"
        );
        // Onshape's units are values (`9.6*mm`); cadrs's follow the number.
        assert_eq!(kept("9.6*mm", Quantity::Length, 9.6), "9.6 mm");
        assert_eq!(kept("2 * inch", Quantity::Length, 50.8), "2 in");
    }

    #[test]
    fn an_expression_cadrs_reads_otherwise_becomes_its_value() {
        // A variable cadrs doesn't have (a failed or unsupported one in Onshape).
        assert_eq!(kept("#gone * 2", Quantity::Length, 12.0), "12.0 mm");
        // Onshape's reading and cadrs's differ: the value Onshape had.
        assert_eq!(kept("#side / 2", Quantity::Length, 20.0), "20.0 mm");
        // Trigonometry of a plain number means radians in Onshape and degrees in cadrs: the
        // same today (0 either way) is not the same tomorrow.
        assert_eq!(kept("#side * sin(0)", Quantity::Length, 0.0), "0.0 mm");
        assert_eq!(kept("45 deg", Quantity::Angle, 45.0), "45 deg");
    }

    #[test]
    fn expressions_with_variables() {
        let vars: HashMap<String, Var> = [
            ("padding", "LENGTH", "5 mm"),
            ("count", "NUMBER", "5"),
            (
                "pitch",
                "ANY",
                "((42mm*2)-((#padding+#padding)*2))/(#count-1)",
            ),
        ]
        .into_iter()
        .map(|(n, k, e)| {
            (
                n.to_string(),
                Var {
                    kind: k.into(),
                    expr: e.into(),
                },
            )
        })
        .collect();
        assert_eq!(eval_expr("25 mm", Quantity::Length, &vars), Some(25.0));
        assert_eq!(
            eval_expr("#padding * 2", Quantity::Length, &vars),
            Some(10.0)
        );
        assert_eq!(eval_expr("#pitch", Quantity::Length, &vars), Some(16.0));
        assert_eq!(eval_expr("#missing", Quantity::Length, &vars), None);
        assert_eq!(eval_expr("9.6*mm", Quantity::Length, &vars), Some(9.6));
        assert_eq!(eval_expr("2 * inch", Quantity::Length, &vars), Some(50.8));
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(Some("1970-01-01T00:00:00Z")), Some(0));
        assert_eq!(
            timestamp(Some(
                "2026-09-24T15:30:00.000+00:00"
                    .replace("+00:00", "Z")
                    .as_str()
            )),
            Some(1_790_263_800)
        );
    }
}
