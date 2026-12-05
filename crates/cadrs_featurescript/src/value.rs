//! FeatureScript's values: what an expression evaluates to.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::interp::Closure;
use crate::query::Query;

/// A map's key: maps are ordered by key, numbers before strings.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    Bool(bool),
    /// A number by its bits, ordered as the number (`total_cmp`).
    Num(OrdF64),
    Str(Rc<str>),
    /// Any other value, by how it prints.
    Other(Rc<str>),
}

#[derive(Debug, Clone, Copy)]
pub struct OrdF64(pub f64);

impl PartialEq for OrdF64 {
    fn eq(&self, o: &Self) -> bool {
        self.0.total_cmp(&o.0).is_eq()
    }
}
impl Eq for OrdF64 {}
impl PartialOrd for OrdF64 {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for OrdF64 {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

/// The powers of length and angle a quantity carries: metres and radians inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Dim {
    pub length: i8,
    pub angle: i8,
}

impl Dim {
    pub const NONE: Dim = Dim {
        length: 0,
        angle: 0,
    };
    pub const LENGTH: Dim = Dim {
        length: 1,
        angle: 0,
    };
    pub const ANGLE: Dim = Dim {
        length: 0,
        angle: 1,
    };

    pub fn plus(self, o: Dim) -> Dim {
        Dim {
            length: self.length + o.length,
            angle: self.angle + o.angle,
        }
    }

    pub fn times(self, n: i8) -> Dim {
        Dim {
            length: self.length * n,
            angle: self.angle * n,
        }
    }
}

pub type Tag = Option<Rc<str>>;

#[derive(Debug, Clone)]
pub enum Value {
    Undefined,
    Bool(bool),
    Num(f64),
    /// A number with units (`ValueWithUnits`), in metres and radians.
    Qty(f64, Dim),
    Str(Rc<str>),
    /// An array, and the type it is tagged with (`Vector`, `Matrix`, `Id`).
    Array(Rc<Vec<Value>>, Tag),
    /// A map, and the type it is tagged with (`Plane`, `Transform`, …).
    Map(Rc<BTreeMap<Key, Value>>, Tag),
    Box(Rc<RefCell<Value>>),
    Function(Rc<Closure>),
    /// A function of the standard library, by name.
    Builtin(Rc<str>),
    Query(Rc<Query>),
    /// A value of an enum: its type and name.
    Enum(Rc<str>, Rc<str>),
    /// The modelling context (there is one a run).
    Context,
    /// A sketch being drawn, by its index in the context.
    Sketch(usize),
}

impl Value {
    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(s.as_ref().into())
    }

    pub fn array(items: Vec<Value>) -> Value {
        Value::Array(Rc::new(items), None)
    }

    pub fn tagged_array(items: Vec<Value>, tag: &str) -> Value {
        Value::Array(Rc::new(items), Some(tag.into()))
    }

    pub fn vector(v: &[f64], dim: Dim) -> Value {
        Value::tagged_array(v.iter().map(|&x| Value::num(x, dim)).collect(), "Vector")
    }

    /// A number, with units where `dim` has any.
    pub fn num(x: f64, dim: Dim) -> Value {
        if dim == Dim::NONE {
            Value::Num(x)
        } else {
            Value::Qty(x, dim)
        }
    }

    pub fn map(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        Value::tagged_map(entries, None)
    }

    pub fn tagged_map(
        entries: impl IntoIterator<Item = (&'static str, Value)>,
        tag: Option<&str>,
    ) -> Value {
        Value::Map(
            Rc::new(
                entries
                    .into_iter()
                    .map(|(k, v)| (Key::Str(k.into()), v))
                    .collect(),
            ),
            tag.map(Into::into),
        )
    }

    pub fn truthy(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn key(&self) -> Key {
        match self {
            Value::Bool(b) => Key::Bool(*b),
            Value::Num(n) => Key::Num(OrdF64(*n)),
            Value::Str(s) => Key::Str(s.clone()),
            other => Key::Other(other.to_string().into()),
        }
    }

    /// The name `is` tests a value's own kind by.
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Bool(_) => "boolean",
            Value::Num(_) => "number",
            Value::Qty(..) => "ValueWithUnits",
            Value::Str(_) => "string",
            Value::Array(..) => "array",
            Value::Map(..) => "map",
            Value::Box(_) => "box",
            Value::Function(_) | Value::Builtin(_) => "function",
            Value::Query(_) => "Query",
            Value::Enum(..) => "enum",
            Value::Context => "Context",
            Value::Sketch(_) => "Sketch",
        }
    }

    /// A map's value at a string key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m, _) => m.get(&Key::Str(key.into())),
            _ => None,
        }
    }
}

impl Key {
    pub fn value(&self) -> Value {
        match self {
            Key::Bool(b) => Value::Bool(*b),
            Key::Num(n) => Value::Num(n.0),
            Key::Str(s) | Key::Other(s) => Value::Str(s.clone()),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, o: &Value) -> bool {
        match (self, o) {
            (Value::Undefined, Value::Undefined) | (Value::Context, Value::Context) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Num(a), Value::Num(b)) => a == b,
            (Value::Qty(a, d), Value::Qty(b, e)) => a == b && d == e,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Array(a, _), Value::Array(b, _)) => a == b,
            (Value::Map(a, _), Value::Map(b, _)) => a == b,
            (Value::Box(a), Value::Box(b)) => Rc::ptr_eq(a, b),
            (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
            (Value::Builtin(a), Value::Builtin(b)) => a == b,
            (Value::Query(a), Value::Query(b)) => a == b,
            (Value::Enum(t, a), Value::Enum(u, b)) => t == u && a == b,
            (Value::Sketch(a), Value::Sketch(b)) => a == b,
            _ => false,
        }
    }
}

/// A number as FeatureScript prints it: whole numbers without a fraction.
pub fn show_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Undefined => write!(f, "undefined"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Num(n) => write!(f, "{}", show_number(*n)),
            Value::Qty(n, d) => {
                write!(f, "{}", show_number(*n))?;
                for (unit, p) in [("meter", d.length), ("radian", d.angle)] {
                    match p {
                        0 => {}
                        1 => write!(f, " {unit}")?,
                        p => write!(f, " {unit}^{p}")?,
                    }
                }
                Ok(())
            }
            Value::Str(s) => write!(f, "{s}"),
            Value::Array(a, _) => {
                write!(f, "[")?;
                for (i, v) in a.iter().enumerate() {
                    write!(f, "{}{v}", if i > 0 { ", " } else { " " })?;
                }
                write!(f, " ]")
            }
            Value::Map(m, _) => {
                write!(f, "{{")?;
                for (i, (k, v)) in m.iter().enumerate() {
                    write!(f, "{}{} : {v}", if i > 0 { ", " } else { " " }, k.value())?;
                }
                write!(f, " }}")
            }
            Value::Box(b) => write!(f, "box({})", b.borrow()),
            Value::Function(_) | Value::Builtin(_) => write!(f, "function"),
            Value::Query(q) => write!(f, "{q}"),
            Value::Enum(_, name) => write!(f, "{name}"),
            Value::Context => write!(f, "Context"),
            Value::Sketch(i) => write!(f, "Sketch {i}"),
        }
    }
}
