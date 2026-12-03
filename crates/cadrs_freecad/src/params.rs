//! FreeCAD's parameters as cadrs variables: spreadsheets' cells (by alias, or by address where
//! an expression names them), VarSets' properties, and the sketch constraints other
//! expressions name (`Sketch.Constraints.width`); then each feature's bound expressions
//! (`ExpressionEngine`) in cadrs's grammar, naming those variables.
//!
//! Every variable a file's expressions name is found before the features are built: cadrs
//! evaluates its variables top to bottom, so they all come first in the Part Studio.

use std::collections::{HashMap, HashSet};

use cadrs_core::variables::{VariableFeature, VariableType};

use crate::expr;
use crate::geom::fmt_num;
use crate::reader::expression::{Component, Expr, Reference};
use crate::reader::sketch::{ConstraintType, Sketch};
use crate::reader::spreadsheet::{Content, Sheet, is_sheet};
use crate::reader::{Document, Object, Value};

/// A variable to make.
#[derive(Debug, Clone)]
pub(crate) struct Var {
    pub name: String,
    pub expr: String,
    pub ty: VariableType,
    pub deps: Vec<usize>,
    /// Where it comes from ("Spreadsheet B2", "Params.depth"), for its description.
    pub source: String,
}

/// What a reference names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// A spreadsheet's cell, by its address.
    Cell(String, String),
    /// A VarSet's property.
    Prop(String, String),
    /// A sketch's constraint, by its index.
    Constraint(String, usize),
}

#[derive(Default)]
pub(crate) struct Params {
    pub vars: Vec<Var>,
    by_key: HashMap<Key, usize>,
    names: HashSet<String>,
    /// Expressions that didn't translate (shown in the report).
    pub problems: Vec<String>,
}

fn is_varset(o: &Object) -> bool {
    o.type_name == "App::VarSet"
}

fn is_sketch(o: &Object) -> bool {
    o.type_name == "Sketcher::SketchObject" || o.type_name.ends_with("SketchObjectPython")
}

/// The unit a property's type carries.
pub(crate) fn unit_of(type_name: &str) -> Option<&'static str> {
    match type_name {
        "App::PropertyLength" | "App::PropertyDistance" | "App::PropertyLengthList" => Some("mm"),
        "App::PropertyAngle" => Some("deg"),
        _ => None,
    }
}

/// An object's bound expression for property path `path` (`Length`, `.Constraints.w`).
pub(crate) fn bound_text<'a>(o: &'a Object, path: &str) -> Option<&'a str> {
    let Some(Value::Expressions(list)) = o.value("ExpressionEngine") else {
        return None;
    };
    let want = path.trim_start_matches('.');
    list.iter()
        .find(|e| e.path.trim_start_matches('.') == want)
        .map(|e| e.expression.as_str())
}

/// The object a reference made in `own` names, and the rest of its path.
fn target<'d>(
    doc: &'d Document,
    own: &'d Object,
    r: &Reference,
) -> Option<(&'d Object, Vec<Component>)> {
    if r.document.is_some() {
        return None;
    }
    if let Some(l) = &r.label {
        let o = doc.objects.iter().find(|o| o.label() == l)?;
        return Some((o, r.path.clone()));
    }
    if r.relative {
        return Some((own, r.path.clone()));
    }
    if let Some(Component::Name(n)) = r.path.first()
        && let Some(o) = doc
            .object(n)
            .or_else(|| doc.objects.iter().find(|o| o.label() == n))
        && r.path.len() > 1
    {
        return Some((o, r.path[1..].to_vec()));
    }
    Some((own, r.path.clone()))
}

fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

impl Params {
    fn fresh(&mut self, want: &str) -> String {
        let base = sanitize(want);
        let mut name = base.clone();
        let mut k = 2;
        while self.names.contains(&name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        self.names.insert(name.clone());
        name
    }

    /// The key a reference made in `own` names, if it names a parameter.
    fn key_of(doc: &Document, own: &Object, r: &Reference) -> Option<Key> {
        let (o, rest) = target(doc, own, r)?;
        let first = match rest.first()? {
            Component::Name(n) => n.clone(),
            Component::Index(_) => return None,
        };
        if is_sheet(&o.type_name) {
            let sheet = Sheet::of(o);
            let cell = sheet.named(&first)?;
            return Some(Key::Cell(o.name.clone(), cell.address.clone()));
        }
        if is_varset(o) {
            return Some(Key::Prop(o.name.clone(), first));
        }
        if is_sketch(o) && first == "Constraints" {
            let sk = Sketch::of(o);
            let i = match rest.get(1)? {
                Component::Name(n) => sk.constraints.iter().position(|c| &c.name == n)?,
                Component::Index(i) => usize::try_from(*i).ok()?,
            };
            return Some(Key::Constraint(o.name.clone(), i));
        }
        None
    }

    /// Finds every parameter `doc`'s expressions name (and every alias and VarSet property),
    /// and works out each one's cadrs expression.
    pub(crate) fn collect(doc: &Document) -> Params {
        let mut p = Params::default();
        let mut queue: Vec<Key> = Vec::new();
        for o in &doc.objects {
            if is_sheet(&o.type_name) {
                for c in &Sheet::of(o).cells {
                    if c.alias.is_some() {
                        queue.push(Key::Cell(o.name.clone(), c.address.clone()));
                    }
                }
            } else if is_varset(o) {
                for prop in &o.properties {
                    if prop.group.is_some() && prop.value.as_f64().is_some() {
                        queue.push(Key::Prop(o.name.clone(), prop.name.clone()));
                    }
                }
            }
            // (every reference of every bound expression)
            if let Some(Value::Expressions(list)) = o.value("ExpressionEngine") {
                for e in list {
                    if let Ok(x) = Expr::parse(&e.expression) {
                        for r in &expr::all_references(&x) {
                            if let Some(k) = Self::key_of(doc, o, r) {
                                queue.push(k);
                            }
                        }
                    }
                }
            }
        }
        // Each key's variable, the keys its expression names after it (a worklist: a cell's
        // expression can name cells no alias or feature does).
        let mut i = 0;
        while i < queue.len() {
            let k = queue[i].clone();
            i += 1;
            if p.by_key.contains_key(&k) {
                continue;
            }
            let idx = p.vars.len();
            p.by_key.insert(k.clone(), idx);
            let (name, source) = match &k {
                Key::Cell(sheet, addr) => {
                    let o = doc.object(sheet).expect("a sheet named by a key");
                    let s = Sheet::of(o);
                    let alias = s.cell(addr).and_then(|c| c.alias.clone());
                    let n = alias.unwrap_or_else(|| format!("{}_{addr}", o.label()));
                    (n, format!("{} {addr}", o.label()))
                }
                Key::Prop(vs, prop) => {
                    let o = doc.object(vs).expect("a VarSet named by a key");
                    (prop.clone(), format!("{}.{prop}", o.label()))
                }
                Key::Constraint(sk, c) => {
                    let o = doc.object(sk).expect("a sketch named by a key");
                    let s = Sketch::of(o);
                    let cn = s
                        .constraints
                        .get(*c)
                        .map(|c| c.name.clone())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| format!("Constraint{}", c + 1));
                    (
                        format!("{}_{cn}", o.label()),
                        format!("{}.Constraints.{cn}", o.label()),
                    )
                }
            };
            let name = p.fresh(&name);
            p.vars.push(Var {
                name,
                expr: String::new(),
                ty: VariableType::Number,
                deps: Vec::new(),
                source,
            });
            // Its expression: the keys it names queued.
            let (text, own) = match &k {
                Key::Cell(sheet, addr) => {
                    let o = doc.object(sheet).unwrap();
                    let s = Sheet::of(o);
                    let c = s.cell(addr).cloned();
                    let t = match c.as_ref().map(|c| c.content()) {
                        Some(Content::Expression(e)) => e.to_string(),
                        Some(Content::Number(n)) => n.to_string(),
                        _ => "0".into(),
                    };
                    (t, o)
                }
                Key::Prop(vs, prop) => {
                    let o = doc.object(vs).unwrap();
                    let t = bound_text(o, prop).map(str::to_string).unwrap_or_else(|| {
                        let pr = o.property(prop);
                        let v = pr.and_then(|x| x.value.as_f64()).unwrap_or(0.0);
                        match pr.and_then(|x| unit_of(&x.type_name)) {
                            Some(u) => format!("{} {u}", fmt_num(v)),
                            None => fmt_num(v),
                        }
                    });
                    (t, o)
                }
                Key::Constraint(sk, c) => {
                    let o = doc.object(sk).unwrap();
                    let s = Sketch::of(o);
                    let con = s.constraints.get(*c);
                    let own = bound_text(o, &format!("Constraints[{c}]"))
                        .or_else(|| {
                            con.filter(|x| !x.name.is_empty())
                                .and_then(|x| bound_text(o, &format!("Constraints.{}", x.name)))
                        })
                        .or_else(|| s.expression(*c));
                    let t = match (own, con) {
                        (Some(e), _) => e.to_string(),
                        (None, Some(x)) if x.kind == ConstraintType::Angle => {
                            format!("{} deg", fmt_num(x.value.to_degrees()))
                        }
                        (None, Some(x)) if x.kind.is_dimension() => {
                            format!("{} mm", fmt_num(x.value))
                        }
                        (None, Some(x)) => fmt_num(x.value),
                        (None, None) => "0".into(),
                    };
                    (t, o)
                }
            };
            if let Ok(x) = Expr::parse(text.trim_start_matches('=')) {
                for r in &expr::all_references(&x) {
                    if let Some(k2) = Self::key_of(doc, own, r) {
                        queue.push(k2);
                    }
                }
            }
            p.vars[idx].expr = text;
        }
        // Now every key has its variable: the expressions in cadrs's grammar, and their types.
        for idx in 0..p.vars.len() {
            let key = p
                .by_key
                .iter()
                .find(|(_, v)| **v == idx)
                .map(|(k, _)| k.clone())
                .unwrap();
            let own_name = match &key {
                Key::Cell(o, _) | Key::Prop(o, _) | Key::Constraint(o, _) => o.clone(),
            };
            let own = doc.object(&own_name).unwrap();
            let text = p.vars[idx].expr.clone();
            let mut deps = Vec::new();
            let translated = {
                let by_key = &p.by_key;
                let vars = &p.vars;
                let mut name = |r: &Reference| -> Option<String> {
                    let k = Self::key_of(doc, own, r)?;
                    let j = *by_key.get(&k)?;
                    deps.push(j);
                    Some(format!("#{}", vars[j].name))
                };
                expr::translate_text(&text, &mut name)
            };
            match translated {
                Some(t) => p.vars[idx].expr = t,
                None => {
                    p.problems.push(format!(
                        "{}: its expression \"{text}\" has no cadrs counterpart: 0 taken",
                        p.vars[idx].source
                    ));
                    p.vars[idx].expr = "0".into();
                }
            }
            p.vars[idx].deps = deps;
            p.vars[idx].ty = match &key {
                Key::Prop(_, prop) => {
                    match own.property(prop).and_then(|x| unit_of(&x.type_name)) {
                        Some("mm") => VariableType::Length,
                        Some("deg") => VariableType::Angle,
                        _ => VariableType::Number,
                    }
                }
                Key::Constraint(_, c) => {
                    match Sketch::of(own).constraints.get(*c).map(|x| x.kind) {
                        Some(ConstraintType::Angle) => VariableType::Angle,
                        Some(k) if k.is_dimension() => VariableType::Length,
                        _ => VariableType::Number,
                    }
                }
                Key::Cell(..) => VariableType::Number,
            };
        }
        // A cell's type: what its expression measures, as cadrs reads it (in their order).
        use cadrs_sketch::units::{Quantity, VarValue, eval_any};
        let mut known: Vec<(String, VarValue)> = Vec::new();
        for idx in p.order() {
            let quantity = match p.vars[idx].ty {
                VariableType::Length => Some(Quantity::Length),
                VariableType::Angle => Some(Quantity::Angle),
                _ => None,
            };
            let got = eval_any(&p.vars[idx].expr, 1.0, &known);
            if matches!(p.vars[idx].ty, VariableType::Number)
                && let Ok(v) = &got
            {
                p.vars[idx].ty = match v.quantity {
                    Quantity::Length => VariableType::Length,
                    Quantity::Angle => VariableType::Angle,
                    Quantity::Count => VariableType::Number,
                };
            }
            let value = got.map(|v| v.value).unwrap_or(0.0);
            let quantity = quantity.unwrap_or(match p.vars[idx].ty {
                VariableType::Length => Quantity::Length,
                VariableType::Angle => Quantity::Angle,
                _ => Quantity::Count,
            });
            known.push((p.vars[idx].name.clone(), VarValue { value, quantity }));
        }
        p
    }

    /// The variables in an order where each comes after those it names (a cycle left as it is).
    pub(crate) fn order(&self) -> Vec<usize> {
        let mut out = Vec::new();
        let mut state = vec![0u8; self.vars.len()];
        fn visit(i: usize, p: &Params, state: &mut [u8], out: &mut Vec<usize>) {
            if state[i] != 0 {
                return;
            }
            state[i] = 1;
            for &d in &p.vars[i].deps {
                visit(d, p, state, out);
            }
            state[i] = 2;
            out.push(i);
        }
        for i in 0..self.vars.len() {
            visit(i, self, &mut state, &mut out);
        }
        out
    }

    /// The variable features to add, in order.
    pub(crate) fn features(&self) -> Vec<VariableFeature> {
        self.order()
            .into_iter()
            .map(|i| {
                let v = &self.vars[i];
                let mut f = VariableFeature::typed(v.ty, &v.name, &v.expr);
                f.description = format!("FreeCAD: {}", v.source);
                f
            })
            .collect()
    }

    /// The cadrs expression for a reference made in `own`: a `#variable`, or the value of the
    /// property it names; None when it names nothing the import knows.
    pub(crate) fn reference(&self, doc: &Document, own: &Object, r: &Reference) -> Option<String> {
        if let Some(k) = Self::key_of(doc, own, r)
            && let Some(&i) = self.by_key.get(&k)
        {
            return Some(format!("#{}", self.vars[i].name));
        }
        // Another object's property: its value as it is (not linked).
        let (o, rest) = target(doc, own, r)?;
        let Component::Name(prop) = rest.first()? else {
            return None;
        };
        let pr = o.property(prop)?;
        let v = pr.value.as_f64()?;
        Some(match unit_of(&pr.type_name) {
            Some(u) => format!("{} {u}", fmt_num(v)),
            None => fmt_num(v),
        })
    }

    /// The variable made for constraint `c` of sketch object `sketch`, if any.
    pub(crate) fn constraint_var(&self, sketch: &str, c: usize) -> Option<&str> {
        let i = *self.by_key.get(&Key::Constraint(sketch.to_string(), c))?;
        Some(&self.vars[i].name)
    }

    /// `o`'s bound expression for `path` in cadrs's grammar: None when nothing is bound, Err
    /// with the FreeCAD text when it doesn't translate.
    pub(crate) fn bound(
        &self,
        doc: &Document,
        o: &Object,
        path: &str,
    ) -> Option<Result<String, String>> {
        let text = bound_text(o, path)?;
        let mut name = |r: &Reference| self.reference(doc, o, r);
        Some(expr::translate_text(text, &mut name).ok_or_else(|| text.to_string()))
    }
}
