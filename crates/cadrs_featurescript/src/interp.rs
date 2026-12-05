//! The interpreter: a walk of the tree.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use crate::context::Context;
use crate::syntax::{Expr, ExprKind, Function, Item, Source, Stmt, StmtKind};
use crate::value::{Dim, Key, Value};

/// A run that failed: what was thrown, and the line it was thrown at.
#[derive(Debug, Clone)]
pub struct RunError {
    pub line: usize,
    pub value: Value,
}

impl RunError {
    pub fn new(line: usize, message: impl AsRef<str>) -> RunError {
        RunError {
            line,
            value: Value::str(message),
        }
    }
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.value)
    }
}

/// How a statement ends other than by running off its end.
pub enum Flow {
    Return(Value),
    Break,
    Continue,
    Throw(RunError),
}

impl From<RunError> for Flow {
    fn from(e: RunError) -> Flow {
        Flow::Throw(e)
    }
}

type Exec = Result<(), Flow>;
pub type Eval = Result<Value, RunError>;

#[derive(Debug)]
pub struct Scope {
    vars: RefCell<HashMap<Rc<str>, Value>>,
    parent: Option<Rc<Scope>>,
}

impl Scope {
    fn child(parent: &Rc<Scope>) -> Rc<Scope> {
        Rc::new(Scope {
            vars: RefCell::new(HashMap::new()),
            parent: Some(parent.clone()),
        })
    }

    fn get(&self, name: &str) -> Option<Value> {
        let mut s = self;
        loop {
            if let Some(v) = s.vars.borrow().get(name) {
                return Some(v.clone());
            }
            s = s.parent.as_deref()?;
        }
    }

    fn set(&self, name: &str, value: Value) -> bool {
        let mut s = self;
        loop {
            if let Some(slot) = s.vars.borrow_mut().get_mut(name) {
                *slot = value;
                return true;
            }
            match s.parent.as_deref() {
                Some(p) => s = p,
                None => return false,
            }
        }
    }

    fn declare(&self, name: Rc<str>, value: Value) {
        self.vars.borrow_mut().insert(name, value);
    }
}

/// A function and the scope it was written in.
#[derive(Debug)]
pub struct Closure {
    pub function: Rc<Function>,
    scope: Rc<Scope>,
    /// A predicate: its body's expressions are asserts, and it returns whether they hold.
    predicate: bool,
}

pub struct Interp {
    pub context: Context,
    globals: Rc<Scope>,
    /// A module's functions by name: several where they differ in their parameters' types.
    functions: HashMap<Rc<str>, Vec<Rc<Closure>>>,
    /// A module's types and the predicate that checks each.
    types: HashMap<Rc<str>, Rc<str>>,
    enums: HashMap<Rc<str>, Vec<Rc<str>>>,
    /// What `println` and `debug` wrote.
    pub output: Vec<String>,
    depth: usize,
}

impl Default for Interp {
    fn default() -> Self {
        Self::new()
    }
}

impl Interp {
    pub fn new() -> Interp {
        Interp {
            context: Context::new(),
            globals: Rc::new(Scope {
                vars: RefCell::new(HashMap::new()),
                parent: None,
            }),
            functions: HashMap::new(),
            types: HashMap::new(),
            enums: HashMap::new(),
            output: Vec::new(),
            depth: 0,
        }
    }

    /// Declares a module's items; for the one function `evalFeatureScript` takes, returns it.
    pub fn load(&mut self, source: &Source) -> Eval {
        match source {
            Source::Lambda(f) => Ok(self.closure(f, &self.globals.clone(), false)),
            Source::Module(items) => {
                for item in items {
                    match item {
                        Item::Function(f) | Item::Predicate(f) => {
                            let Value::Function(c) = self.closure(
                                f,
                                &self.globals.clone(),
                                matches!(item, Item::Predicate(_)),
                            ) else {
                                unreachable!()
                            };
                            let name = f.name.clone().unwrap();
                            self.functions.entry(name).or_default().push(c);
                        }
                        Item::Enum(name, values) => {
                            self.enums.insert(name.clone(), values.clone());
                        }
                        Item::Type(name, check) => {
                            self.types.insert(name.clone(), check.clone());
                        }
                        Item::Import(_) => {}
                        Item::Const(..) => {}
                    }
                }
                // Constants in order, once every function is known.
                for item in items {
                    if let Item::Const(name, e) = item {
                        let v = self.eval(e, &self.globals.clone())?;
                        self.globals.declare(name.clone(), v);
                    }
                }
                Ok(Value::Undefined)
            }
        }
    }

    fn closure(&self, f: &Rc<Function>, scope: &Rc<Scope>, predicate: bool) -> Value {
        Value::Function(Rc::new(Closure {
            function: f.clone(),
            scope: scope.clone(),
            predicate,
        }))
    }

    /// Calls a module's function by name.
    pub fn call_named(&mut self, name: &str, args: Vec<Value>) -> Eval {
        self.call_name(name, args, 0)
    }

    pub fn call(&mut self, f: &Value, args: Vec<Value>, line: usize) -> Eval {
        match f {
            Value::Function(c) => self.call_closure(c, args, line),
            Value::Builtin(name) => self.call_name(name, args, line),
            other => Err(RunError::new(
                line,
                format!("not a function: {}", other.kind()),
            )),
        }
    }

    fn call_name(&mut self, name: &str, args: Vec<Value>, line: usize) -> Eval {
        if let Some(overloads) = self.functions.get(name).cloned() {
            for c in &overloads {
                if c.function.params.len() == args.len()
                    && c.function
                        .params
                        .iter()
                        .zip(&args)
                        .all(|(p, a)| p.ty.as_ref().is_none_or(|t| self.is_type(a, t)))
                {
                    return self.call_closure(c, args, line);
                }
            }
            if !crate::stdlib::knows(name) {
                return Err(RunError::new(
                    line,
                    format!("no `{name}` takes these arguments"),
                ));
            }
        }
        match crate::stdlib::call(self, name, &args, line) {
            Some(r) => r,
            None => Err(RunError::new(line, format!("unknown function `{name}`"))),
        }
    }

    fn call_closure(&mut self, c: &Rc<Closure>, args: Vec<Value>, line: usize) -> Eval {
        let f = &c.function;
        if f.params.len() != args.len() {
            return Err(RunError::new(
                line,
                format!(
                    "{} takes {} arguments, not {}",
                    f.name.as_deref().unwrap_or("the function"),
                    f.params.len(),
                    args.len()
                ),
            ));
        }
        if self.depth > 400 {
            return Err(RunError::new(line, "the calls nest too deep"));
        }
        let scope = Scope::child(&c.scope);
        for (p, a) in f.params.iter().zip(args) {
            scope.declare(p.name.clone(), a);
        }
        self.depth += 1;
        let r = if c.predicate {
            self.run_predicate(&f.body, &scope)
        } else {
            match self.run_block(&f.body, &scope) {
                Ok(()) => Ok(Value::Undefined),
                Err(Flow::Return(v)) => Ok(v),
                Err(Flow::Throw(e)) => Err(e),
                Err(Flow::Break | Flow::Continue) => {
                    Err(RunError::new(f.line, "break or continue outside a loop"))
                }
            }
        };
        self.depth -= 1;
        r
    }

    /// A predicate's body: whether every expression statement in it holds.
    fn run_predicate(&mut self, body: &[Stmt], scope: &Rc<Scope>) -> Eval {
        for s in body {
            match &s.kind {
                StmtKind::Expr(e) => {
                    if self.eval(e, scope)? != Value::Bool(true) {
                        return Ok(Value::Bool(false));
                    }
                }
                _ => match self.exec(s, scope) {
                    Ok(()) => {}
                    Err(Flow::Throw(e)) => return Err(e),
                    Err(_) => return Ok(Value::Bool(false)),
                },
            }
        }
        Ok(Value::Bool(true))
    }

    fn run_block(&mut self, body: &[Stmt], scope: &Rc<Scope>) -> Exec {
        for s in body {
            self.exec(s, scope)?;
        }
        Ok(())
    }

    fn exec(&mut self, s: &Stmt, scope: &Rc<Scope>) -> Exec {
        match &s.kind {
            StmtKind::Let(name, init, _) => {
                let v = match init {
                    Some(e) => self.eval(e, scope)?,
                    None => Value::Undefined,
                };
                scope.declare(name.clone(), v);
            }
            StmtKind::Assign(target, op, e) => {
                let mut v = self.eval(e, scope)?;
                if *op != "=" {
                    let old = self.eval(target, scope)?;
                    let bin = &op[..op.len() - 1];
                    v = match bin {
                        "||" | "&&" => {
                            let (Some(a), Some(b)) = (old.truthy(), v.truthy()) else {
                                return Err(RunError::new(s.line, "not a boolean").into());
                            };
                            Value::Bool(if bin == "||" { a || b } else { a && b })
                        }
                        _ => binary(bin, &old, &v).map_err(|m| RunError::new(s.line, m))?,
                    };
                }
                self.assign(target, v, scope)?;
            }
            StmtKind::Expr(e) => {
                self.eval(e, scope)?;
            }
            StmtKind::If(c, then, other) => {
                if self.condition(c, scope)? {
                    self.exec(then, &Scope::child(scope))?;
                } else if let Some(o) = other {
                    self.exec(o, &Scope::child(scope))?;
                }
            }
            StmtKind::While(c, body) => {
                while self.condition(c, scope)? {
                    match self.exec(body, &Scope::child(scope)) {
                        Err(Flow::Break) => break,
                        Err(Flow::Continue) | Ok(()) => {}
                        Err(other) => return Err(other),
                    }
                }
            }
            StmtKind::For(init, cond, step, body) => {
                let scope = Scope::child(scope);
                if let Some(i) = init {
                    self.exec(i, &scope)?;
                }
                loop {
                    if let Some(c) = cond
                        && !self.condition(c, &scope)?
                    {
                        break;
                    }
                    match self.exec(body, &Scope::child(&scope)) {
                        Err(Flow::Break) => break,
                        Err(Flow::Continue) | Ok(()) => {}
                        Err(other) => return Err(other),
                    }
                    if let Some(st) = step {
                        self.exec(st, &scope)?;
                    }
                }
            }
            StmtKind::ForIn(a, b, e, body) => {
                let over = self.eval(e, scope)?;
                let items: Vec<(Value, Option<Value>)> = match (&over, b) {
                    (Value::Array(items, _), None) => {
                        items.iter().map(|v| (v.clone(), None)).collect()
                    }
                    (Value::Map(m, _), Some(_)) => m
                        .iter()
                        .map(|(k, v)| (k.value(), Some(v.clone())))
                        .collect(),
                    (Value::Map(m, _), None) => m
                        .iter()
                        .map(|(k, v)| {
                            let entry = Value::map([("key", k.value()), ("value", v.clone())]);
                            (entry, None)
                        })
                        .collect(),
                    (Value::Box(inner), _) => {
                        return Err(RunError::new(
                            s.line,
                            format!("can't loop over a box of {}", inner.borrow().kind()),
                        )
                        .into());
                    }
                    _ => {
                        return Err(RunError::new(
                            s.line,
                            format!("can't loop over {}", over.kind()),
                        )
                        .into());
                    }
                };
                for (x, y) in items {
                    let inner = Scope::child(scope);
                    inner.declare(a.clone(), x);
                    if let (Some(name), Some(y)) = (b, y) {
                        inner.declare(name.clone(), y);
                    }
                    match self.exec(body, &inner) {
                        Err(Flow::Break) => break,
                        Err(Flow::Continue) | Ok(()) => {}
                        Err(other) => return Err(other),
                    }
                }
            }
            StmtKind::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e, scope)?,
                    None => Value::Undefined,
                };
                return Err(Flow::Return(v));
            }
            StmtKind::Break => return Err(Flow::Break),
            StmtKind::Continue => return Err(Flow::Continue),
            StmtKind::Throw(e) => {
                let value = self.eval(e, scope)?;
                return Err(Flow::Throw(RunError {
                    line: s.line,
                    value,
                }));
            }
            StmtKind::Try(body, handler) => match self.run_block(body, &Scope::child(scope)) {
                Err(Flow::Throw(e)) => {
                    let Some((name, handler)) = handler else {
                        return Err(Flow::Throw(e));
                    };
                    let inner = Scope::child(scope);
                    if let Some(n) = name {
                        inner.declare(n.clone(), e.value);
                    }
                    self.run_block(handler, &inner)?;
                }
                other => other?,
            },
            StmtKind::Block(body) => self.run_block(body, &Scope::child(scope))?,
        }
        Ok(())
    }

    fn condition(&mut self, e: &Expr, scope: &Rc<Scope>) -> Result<bool, RunError> {
        let v = self.eval(e, scope)?;
        v.truthy()
            .ok_or_else(|| RunError::new(e.line, format!("a condition that is {}", v.kind())))
    }

    fn assign(&mut self, target: &Expr, value: Value, scope: &Rc<Scope>) -> Result<(), RunError> {
        match &target.kind {
            ExprKind::Name(name) => {
                if scope.set(name, value) {
                    Ok(())
                } else {
                    Err(RunError::new(
                        target.line,
                        format!("`{name}` is not declared"),
                    ))
                }
            }
            ExprKind::Deref(b) => match self.eval(b, scope)? {
                Value::Box(cell) => {
                    *cell.borrow_mut() = value;
                    Ok(())
                }
                other => Err(RunError::new(
                    target.line,
                    format!("`[]` of {}", other.kind()),
                )),
            },
            ExprKind::Index(base, _) | ExprKind::Member(base, _) => {
                let key = match &target.kind {
                    ExprKind::Index(_, i) => self.eval(i, scope)?,
                    ExprKind::Member(_, name) => Value::Str(name.clone()),
                    _ => unreachable!(),
                };
                let mut container = self.eval(base, scope)?;
                // Dropped from its variable first where it is one, so it changes in place.
                if let ExprKind::Name(name) = &base.kind {
                    scope.set(name, Value::Undefined);
                }
                set_in(&mut container, &key, value).map_err(|m| RunError::new(target.line, m))?;
                self.assign(base, container, scope)
            }
            _ => Err(RunError::new(target.line, "can't assign to that")),
        }
    }

    pub fn eval(&mut self, e: &Expr, scope: &Rc<Scope>) -> Eval {
        let err = |m: String| RunError::new(e.line, m);
        Ok(match &e.kind {
            ExprKind::Num(n) => Value::Num(*n),
            ExprKind::Str(s) => Value::Str(s.clone()),
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Undefined => Value::Undefined,
            ExprKind::Name(name) => self
                .lookup(name, scope)
                .ok_or_else(|| err(format!("`{name}` is not defined")))?,
            ExprKind::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    out.push(self.eval(i, scope)?);
                }
                Value::array(out)
            }
            ExprKind::Map(entries) => {
                let mut out = BTreeMap::new();
                for (k, v) in entries {
                    let k = self.eval(k, scope)?.key();
                    out.insert(k, self.eval(v, scope)?);
                }
                Value::Map(Rc::new(out), None)
            }
            ExprKind::NewBox(inner) => Value::Box(Rc::new(RefCell::new(self.eval(inner, scope)?))),
            ExprKind::Lambda(f) => self.closure(f, scope, false),
            ExprKind::Unary(op, inner) => {
                let v = self.eval(inner, scope)?;
                match (*op, &v) {
                    ("!", Value::Bool(b)) => Value::Bool(!b),
                    ("+", _) => v,
                    ("-", _) => binary("*", &Value::Num(-1.0), &v).map_err(err)?,
                    _ => return Err(err(format!("`{op}` of {}", v.kind()))),
                }
            }
            ExprKind::Binary(op, a, b) => {
                if *op == "&&" || *op == "||" {
                    let left = self.condition(a, scope)?;
                    if left == (*op == "||") {
                        return Ok(Value::Bool(left));
                    }
                    return Ok(Value::Bool(self.condition(b, scope)?));
                }
                let (x, y) = (self.eval(a, scope)?, self.eval(b, scope)?);
                // A module's own `operator` for its types.
                let name = format!("operator{op}");
                if self.functions.contains_key(name.as_str())
                    && let Ok(v) = self.call_name(&name, vec![x.clone(), y.clone()], e.line)
                {
                    return Ok(v);
                }
                binary(op, &x, &y).map_err(err)?
            }
            ExprKind::Ternary(c, a, b) => {
                if self.condition(c, scope)? {
                    self.eval(a, scope)?
                } else {
                    self.eval(b, scope)?
                }
            }
            ExprKind::Call(callee, args) => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.eval(a, scope)?);
                }
                match &callee.kind {
                    ExprKind::Name(name) => match scope.get(name) {
                        Some(f) => self.call(&f, values, e.line)?,
                        None => self.call_name(name, values, e.line)?,
                    },
                    _ => {
                        let f = self.eval(callee, scope)?;
                        self.call(&f, values, e.line)?
                    }
                }
            }
            ExprKind::Index(base, i) => {
                let (b, i) = (self.eval(base, scope)?, self.eval(i, scope)?);
                index(&b, &i).map_err(err)?
            }
            ExprKind::Member(base, name) => match self.eval(base, scope)? {
                Value::Map(m, _) => m
                    .get(&Key::Str(name.clone()))
                    .cloned()
                    .unwrap_or(Value::Undefined),
                // An enum's type, named: its value.
                Value::Enum(ty, v) if v.is_empty() => Value::Enum(ty, name.clone()),
                Value::Undefined => Value::Undefined,
                other => {
                    return Err(err(format!("`.{name}` of {}", other.kind())));
                }
            },
            ExprKind::Deref(b) => match self.eval(b, scope)? {
                Value::Box(cell) => cell.borrow().clone(),
                other => return Err(err(format!("`[]` of {}", other.kind()))),
            },
            ExprKind::Is(inner, ty) => {
                let v = self.eval(inner, scope)?;
                Value::Bool(self.is_type(&v, ty))
            }
            ExprKind::As(inner, ty) => match self.eval(inner, scope)? {
                Value::Array(a, _) => Value::Array(a, Some(ty.clone())),
                Value::Map(m, _) => Value::Map(m, Some(ty.clone())),
                other => other,
            },
            ExprKind::Try(inner) => self.eval(inner, scope).unwrap_or(Value::Undefined),
        })
    }

    fn lookup(&self, name: &str, scope: &Rc<Scope>) -> Option<Value> {
        if let Some(v) = scope.get(name) {
            return Some(v);
        }
        if self.functions.contains_key(name) || crate::stdlib::knows(name) {
            return Some(Value::Builtin(name.into()));
        }
        if let Some(v) = crate::stdlib::constant(name) {
            return Some(v);
        }
        // An enum's type: the standard library's are any name that starts with a capital.
        if self.enums.contains_key(name) || name.starts_with(|c: char| c.is_ascii_uppercase()) {
            return Some(Value::Enum(name.into(), "".into()));
        }
        None
    }

    pub fn is_type(&mut self, v: &Value, ty: &str) -> bool {
        if let Some(check) = self.types.get(ty).cloned() {
            let tagged = match v {
                Value::Array(_, Some(t)) | Value::Map(_, Some(t)) => &**t == ty,
                _ => false,
            };
            return tagged
                || (!check.is_empty()
                    && self
                        .call_name(&check, vec![v.clone()], 0)
                        .is_ok_and(|r| r == Value::Bool(true)));
        }
        match (ty, v) {
            ("number", Value::Num(_))
            | ("string", Value::Str(_))
            | ("boolean", Value::Bool(_))
            | ("array", Value::Array(..))
            | ("map", Value::Map(..))
            | ("box", Value::Box(_))
            | ("function", Value::Function(_) | Value::Builtin(_))
            | ("ValueWithUnits", Value::Qty(..))
            | ("Query", Value::Query(_))
            | ("Context", Value::Context)
            | ("Sketch", Value::Sketch(_))
            | ("Id", Value::Array(..)) => true,
            (_, Value::Array(_, Some(t)) | Value::Map(_, Some(t))) => &**t == ty,
            (_, Value::Enum(t, _)) => &**t == ty,
            _ => false,
        }
    }
}

fn index(base: &Value, i: &Value) -> Result<Value, String> {
    match (base, i) {
        (Value::Array(a, _), Value::Num(n)) => {
            if n.fract() != 0.0 || *n < 0.0 || *n as usize >= a.len() {
                return Err(format!("index {n} of an array of {}", a.len()));
            }
            Ok(a[*n as usize].clone())
        }
        (Value::Map(m, _), k) => Ok(m.get(&k.key()).cloned().unwrap_or(Value::Undefined)),
        (Value::Str(s), Value::Num(n)) => s
            .chars()
            .nth(*n as usize)
            .map(|c| Value::str(c.to_string()))
            .ok_or_else(|| format!("index {n} of a string")),
        (Value::Undefined, _) => Ok(Value::Undefined),
        _ => Err(format!("{}[{}]", base.kind(), i.kind())),
    }
}

fn set_in(container: &mut Value, key: &Value, value: Value) -> Result<(), String> {
    match (container, key) {
        (Value::Array(a, _), Value::Num(n)) => {
            let a = Rc::make_mut(a);
            let i = *n as usize;
            if n.fract() != 0.0 || *n < 0.0 || i > a.len() {
                return Err(format!("index {n} of an array of {}", a.len()));
            }
            if i == a.len() {
                a.push(value);
            } else {
                a[i] = value;
            }
            Ok(())
        }
        (Value::Map(m, _), k) => {
            Rc::make_mut(m).insert(k.key(), value);
            Ok(())
        }
        (c, k) => Err(format!("can't set [{}] of {}", k.kind(), c.kind())),
    }
}

fn is_matrix(a: &[Value]) -> bool {
    a.first().is_some_and(|r| matches!(r, Value::Array(..)))
}

fn scalar(v: &Value) -> Option<(f64, Dim)> {
    match v {
        Value::Num(n) => Some((*n, Dim::NONE)),
        Value::Qty(n, d) => Some((*n, *d)),
        _ => None,
    }
}

/// Arithmetic and comparison of two values.
pub fn binary(op: &str, a: &Value, b: &Value) -> Result<Value, String> {
    let fail = || Err(format!("{} {op} {}", a.kind(), b.kind()));
    match op {
        "==" => return Ok(Value::Bool(a == b)),
        "!=" => return Ok(Value::Bool(a != b)),
        "~" => return Ok(concat(a, b)),
        _ => {}
    }
    if let (Some((x, dx)), Some((y, dy))) = (scalar(a), scalar(b)) {
        return Ok(match op {
            "+" | "-" | "<" | ">" | "<=" | ">=" | "%" => {
                // (Zero is zero in any units.)
                if dx != dy && x != 0.0 && y != 0.0 {
                    return Err(format!("the units of {a} and {b} differ"));
                }
                let d = if dx == Dim::NONE { dy } else { dx };
                match op {
                    "+" => Value::num(x + y, d),
                    "-" => Value::num(x - y, d),
                    "%" => Value::num(x.rem_euclid(y), d),
                    "<" => Value::Bool(x < y),
                    ">" => Value::Bool(x > y),
                    "<=" => Value::Bool(x <= y),
                    _ => Value::Bool(x >= y),
                }
            }
            "*" => Value::num(x * y, dx.plus(dy)),
            "/" => Value::num(x / y, dx.plus(dy.times(-1))),
            "^" => {
                if dy != Dim::NONE {
                    return fail();
                }
                if dx != Dim::NONE && y.fract() != 0.0 {
                    return Err("a quantity to a power that isn't whole".into());
                }
                Value::num(x.powf(y), dx.times(y as i8))
            }
            _ => return fail(),
        });
    }
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => Ok(Value::Bool(match op {
            "<" => x < y,
            ">" => x > y,
            "<=" => x <= y,
            ">=" => x >= y,
            _ => return fail(),
        })),
        // An id and the name of an operation under it.
        (Value::Array(x, tag), Value::Str(_)) if op == "+" => {
            let mut out = (**x).clone();
            out.push(b.clone());
            Ok(Value::Array(Rc::new(out), tag.clone()))
        }
        (Value::Array(x, tag), Value::Array(y, _)) if !is_matrix(x) && !is_matrix(y) => match op {
            "+" | "-" => {
                if x.len() != y.len() {
                    return Err(format!("vectors of {} and {}", x.len(), y.len()));
                }
                let out: Result<Vec<Value>, String> = x
                    .iter()
                    .zip(y.iter())
                    .map(|(p, q)| binary(op, p, q))
                    .collect();
                Ok(Value::Array(Rc::new(out?), tag.clone()))
            }
            _ => fail(),
        },
        (Value::Array(x, tag), Value::Array(y, tag2)) if is_matrix(x) => match op {
            "*" if is_matrix(y) => {
                let cols = match &y[0] {
                    Value::Array(r, _) => r.len(),
                    _ => 0,
                };
                let mut out = Vec::new();
                for row in x.iter() {
                    let mut r = Vec::new();
                    for j in 0..cols {
                        let col: Vec<Value> = y
                            .iter()
                            .map(|yr| index(yr, &Value::Num(j as f64)).unwrap_or(Value::Undefined))
                            .collect();
                        r.push(dot_values(row, &col)?);
                    }
                    out.push(Value::array(r));
                }
                Ok(Value::Array(Rc::new(out), tag.clone()))
            }
            "*" => {
                let out: Result<Vec<Value>, String> =
                    x.iter().map(|row| dot_values(row, y)).collect();
                Ok(Value::Array(
                    Rc::new(out?),
                    tag2.clone().or(Some("Vector".into())),
                ))
            }
            "+" | "-" if is_matrix(y) => {
                let out: Result<Vec<Value>, String> = x
                    .iter()
                    .zip(y.iter())
                    .map(|(p, q)| binary(op, p, q))
                    .collect();
                Ok(Value::Array(Rc::new(out?), tag.clone()))
            }
            _ => fail(),
        },
        (Value::Array(x, tag), s) if scalar(s).is_some() && (op == "*" || op == "/") => {
            let out: Result<Vec<Value>, String> = x.iter().map(|p| binary(op, p, s)).collect();
            Ok(Value::Array(Rc::new(out?), tag.clone()))
        }
        (s, Value::Array(y, tag)) if scalar(s).is_some() && op == "*" => {
            let out: Result<Vec<Value>, String> = y.iter().map(|p| binary(op, s, p)).collect();
            Ok(Value::Array(Rc::new(out?), tag.clone()))
        }
        // A transform of a point, and two transforms one after the other (the right one first).
        (Value::Map(t, Some(tag)), _) if &**tag == "Transform" && op == "*" => {
            let (Some(linear), Some(translation)) = (
                t.get(&Key::Str("linear".into())),
                t.get(&Key::Str("translation".into())),
            ) else {
                return fail();
            };
            match b {
                Value::Array(..) => binary("+", &binary("*", linear, b)?, translation),
                Value::Map(u, Some(tag2)) if &**tag2 == "Transform" => {
                    let (Some(l2), Some(t2)) = (
                        u.get(&Key::Str("linear".into())),
                        u.get(&Key::Str("translation".into())),
                    ) else {
                        return fail();
                    };
                    Ok(Value::tagged_map(
                        [
                            ("linear", binary("*", linear, l2)?),
                            (
                                "translation",
                                binary("+", &binary("*", linear, t2)?, translation)?,
                            ),
                        ],
                        Some("Transform"),
                    ))
                }
                _ => fail(),
            }
        }
        _ => fail(),
    }
}

fn dot_values(row: &Value, v: &[Value]) -> Result<Value, String> {
    let Value::Array(r, _) = row else {
        return Err("a matrix row that is no array".into());
    };
    if r.len() != v.len() {
        return Err(format!(
            "a row of {} times a vector of {}",
            r.len(),
            v.len()
        ));
    }
    let mut sum = Value::Num(0.0);
    for (p, q) in r.iter().zip(v) {
        sum = binary("+", &sum, &binary("*", p, q)?)?;
    }
    Ok(sum)
}

fn concat(a: &Value, b: &Value) -> Value {
    Value::str(format!("{a}{b}"))
}
