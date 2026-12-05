//! The standard library's functions that need no geometry: numbers, units, vectors, matrices,
//! transforms, arrays, maps and strings. The rest are the context's ([`crate::context`]).

use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::rc::Rc;

use crate::interp::{Eval, Interp, RunError, binary};
use crate::value::{Dim, Key, Value};

const PURE: &[&str] = &[
    "size",
    "append",
    "concatenateArrays",
    "subArray",
    "vector",
    "norm",
    "squaredNorm",
    "normalize",
    "dot",
    "cross",
    "abs",
    "sqrt",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "atan2",
    "floor",
    "ceil",
    "round",
    "min",
    "max",
    "toString",
    "isIn",
    "sort",
    "mergeMaps",
    "matrix",
    "identityMatrix",
    "rotationMatrix3d",
    "transform",
    "identityTransform",
    "toWorld",
    "fromWorld",
    "coordSystem",
    "plane",
    "line",
    "rotationAround",
    "mirrorAcross",
    "regenError",
    "makeId",
    "newContextWithDefaults",
    "keys",
    "values",
    "last",
    "first",
    "reverse",
    "resize",
    "makeArray",
    "range",
    "filter",
    "mapArray",
    "println",
    "print",
    "debug",
    "inverse",
    "transpose",
    "perpendicularVector",
    "tolerantEquals",
    "length",
    "stringToNumber",
    "exp",
    "log",
    "log10",
    "yAxis",
    "isUndefinedOrEmptyString",
    "removeElementAt",
    "indexOf",
    "splitIntoCharacters",
    "replace",
    "toLowerCase",
    "toUpperCase",
    "sum",
    "average",
    "all",
    "any",
    "zeroVector",
    "scaleUniformly",
    "project",
];

pub fn knows(name: &str) -> bool {
    PURE.contains(&name) || crate::context::knows(name)
}

/// A constant of the standard library: a unit, π, a world plane.
pub fn constant(name: &str) -> Option<Value> {
    let len = |m: f64| Some(Value::Qty(m, Dim::LENGTH));
    match name {
        "meter" => len(1.0),
        "millimeter" => len(1e-3),
        "centimeter" => len(1e-2),
        "inch" => len(0.0254),
        "foot" => len(0.3048),
        "yard" => len(0.9144),
        "radian" => Some(Value::Qty(1.0, Dim::ANGLE)),
        "degree" => Some(Value::Qty(PI / 180.0, Dim::ANGLE)),
        "unitless" => Some(Value::Num(1.0)),
        "PI" => Some(Value::Num(PI)),
        "TOLERANCE" => Some(Value::map([
            ("zeroLength", Value::Num(1e-8)),
            ("zeroAngle", Value::Num(1e-11)),
        ])),
        "X_DIRECTION" => Some(Value::vector(&[1.0, 0.0, 0.0], Dim::NONE)),
        "Y_DIRECTION" => Some(Value::vector(&[0.0, 1.0, 0.0], Dim::NONE)),
        "Z_DIRECTION" => Some(Value::vector(&[0.0, 0.0, 1.0], Dim::NONE)),
        "WORLD_ORIGIN" => Some(Value::vector(&[0.0; 3], Dim::LENGTH)),
        "XY_PLANE" | "WORLD_COORD_SYSTEM" => {
            let origin = Value::vector(&[0.0; 3], Dim::LENGTH);
            let (x, z) = (
                Value::vector(&[1.0, 0.0, 0.0], Dim::NONE),
                Value::vector(&[0.0, 0.0, 1.0], Dim::NONE),
            );
            Some(if name == "XY_PLANE" {
                plane_value(origin, z, x)
            } else {
                Value::tagged_map(
                    [("origin", origin), ("xAxis", x), ("zAxis", z)],
                    Some("CoordSystem"),
                )
            })
        }
        _ => None,
    }
}

pub fn plane_value(origin: Value, normal: Value, x: Value) -> Value {
    Value::tagged_map(
        [("origin", origin), ("normal", normal), ("x", x)],
        Some("Plane"),
    )
}

pub fn line_value(origin: Value, direction: Value) -> Value {
    Value::tagged_map([("origin", origin), ("direction", direction)], Some("Line"))
}

/// A plain number.
pub fn number(v: &Value) -> Result<f64, String> {
    match v {
        Value::Num(n) => Ok(*n),
        other => Err(format!("expected a number, not {}", other.kind())),
    }
}

/// A number with any units, as it is inside.
pub fn any_number(v: &Value) -> Result<(f64, Dim), String> {
    match v {
        Value::Num(n) => Ok((*n, Dim::NONE)),
        Value::Qty(n, d) => Ok((*n, *d)),
        other => Err(format!("expected a number, not {}", other.kind())),
    }
}

/// A length in metres.
pub fn length(v: &Value) -> Result<f64, String> {
    match v {
        Value::Qty(n, d) if *d == Dim::LENGTH => Ok(*n),
        // Zero needs no units.
        Value::Num(n) if *n == 0.0 => Ok(0.0),
        other => Err(format!("expected a length, not {other}")),
    }
}

/// An angle in radians.
pub fn angle(v: &Value) -> Result<f64, String> {
    match v {
        Value::Qty(n, d) if *d == Dim::ANGLE => Ok(*n),
        Value::Num(n) => Ok(*n),
        other => Err(format!("expected an angle, not {other}")),
    }
}

pub fn items(v: &Value) -> Result<&[Value], String> {
    match v {
        Value::Array(a, _) => Ok(a),
        other => Err(format!("expected an array, not {}", other.kind())),
    }
}

/// A vector's numbers and the units they share.
pub fn vector_of(v: &Value) -> Result<(Vec<f64>, Dim), String> {
    let a = items(v)?;
    let mut dim = Dim::NONE;
    let mut out = Vec::with_capacity(a.len());
    for x in a {
        let (n, d) = any_number(x)?;
        if d != Dim::NONE {
            dim = d;
        }
        out.push(n);
    }
    Ok((out, dim))
}

pub fn vec3(v: &Value) -> Result<([f64; 3], Dim), String> {
    let (a, d) = vector_of(v)?;
    match a[..] {
        [x, y, z] => Ok(([x, y, z], d)),
        _ => Err(format!("expected a vector of 3, not {}", a.len())),
    }
}

/// A 3 × 3 matrix by rows.
pub fn matrix3(v: &Value) -> Result<[[f64; 3]; 3], String> {
    let rows = items(v)?;
    if rows.len() != 3 {
        return Err("expected a 3 × 3 matrix".into());
    }
    let mut out = [[0.0; 3]; 3];
    for (i, r) in rows.iter().enumerate() {
        out[i] = vec3(r)?.0;
    }
    Ok(out)
}

pub fn matrix_value(m: &[[f64; 3]; 3]) -> Value {
    Value::tagged_array(
        m.iter()
            .map(|r| Value::array(r.iter().map(|&x| Value::Num(x)).collect()))
            .collect(),
        "Matrix",
    )
}

pub fn transform_value(linear: &[[f64; 3]; 3], translation: [f64; 3]) -> Value {
    Value::tagged_map(
        [
            ("linear", matrix_value(linear)),
            ("translation", Value::vector(&translation, Dim::LENGTH)),
        ],
        Some("Transform"),
    )
}

/// A transform's matrix by rows and its translation in metres.
pub fn transform_of(v: &Value) -> Result<([[f64; 3]; 3], [f64; 3]), String> {
    let (Some(l), Some(t)) = (v.get("linear"), v.get("translation")) else {
        return Err(format!("expected a transform, not {}", v.kind()));
    };
    Ok((matrix3(l)?, vec3(t)?.0))
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit3(a: [f64; 3]) -> Result<[f64; 3], String> {
    let n = dot3(a, a).sqrt();
    if n < 1e-300 {
        return Err("a zero vector has no direction".into());
    }
    Ok([a[0] / n, a[1] / n, a[2] / n])
}

/// A direction square to `n` (the standard library's choice: across the axis `n` is least along).
pub fn perpendicular(n: [f64; 3]) -> [f64; 3] {
    let a = n.map(f64::abs);
    let least = if a[0] <= a[1] && a[0] <= a[2] {
        [1.0, 0.0, 0.0]
    } else if a[1] <= a[2] {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    unit3(cross3(n, least)).unwrap_or([1.0, 0.0, 0.0])
}

fn rotation(axis: [f64; 3], angle: f64) -> Result<[[f64; 3]; 3], String> {
    let [x, y, z] = unit3(axis)?;
    let (s, c) = angle.sin_cos();
    let t = 1.0 - c;
    Ok([
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
    ])
}

fn mat_vec(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [dot3(m[0], v), dot3(m[1], v), dot3(m[2], v)]
}

const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

pub fn call(interp: &mut Interp, name: &str, args: &[Value], line: usize) -> Option<Eval> {
    if !PURE.contains(&name) {
        return crate::context::call(interp, name, args, line)
            .map(|r| r.map_err(|m| RunError::new(line, format!("{name}: {m}"))));
    }
    Some(pure(interp, name, args, line).map_err(|m| RunError::new(line, format!("{name}: {m}"))))
}

fn arg(args: &[Value], i: usize) -> Result<&Value, String> {
    args.get(i)
        .ok_or_else(|| format!("needs {} arguments, got {}", i + 1, args.len()))
}

fn unary_math(args: &[Value], f: impl Fn(f64) -> f64) -> Result<Value, String> {
    let (x, d) = any_number(arg(args, 0)?)?;
    Ok(Value::num(f(x), d))
}

fn pure(interp: &mut Interp, name: &str, args: &[Value], line: usize) -> Result<Value, String> {
    Ok(match name {
        "size" => match arg(args, 0)? {
            Value::Array(a, _) => Value::Num(a.len() as f64),
            Value::Map(m, _) => Value::Num(m.len() as f64),
            other => return Err(format!("of {}", other.kind())),
        },
        "length" => match arg(args, 0)? {
            Value::Str(s) => Value::Num(s.chars().count() as f64),
            other => return Err(format!("of {}", other.kind())),
        },
        "append" => {
            let Value::Array(a, tag) = arg(args, 0)? else {
                return Err("to something that is no array".into());
            };
            let mut out = (**a).clone();
            out.push(arg(args, 1)?.clone());
            Value::Array(Rc::new(out), tag.clone())
        }
        "concatenateArrays" => {
            let mut out = Vec::new();
            for a in items(arg(args, 0)?)? {
                out.extend_from_slice(items(a)?);
            }
            Value::array(out)
        }
        "subArray" => {
            let a = items(arg(args, 0)?)?;
            let from = number(arg(args, 1)?)? as usize;
            let to = match args.get(2) {
                Some(v) => number(v)? as usize,
                None => a.len(),
            };
            if from > to || to > a.len() {
                return Err(format!("{from}..{to} of an array of {}", a.len()));
            }
            Value::array(a[from..to].to_vec())
        }
        "removeElementAt" => {
            let mut a = items(arg(args, 0)?)?.to_vec();
            let i = number(arg(args, 1)?)? as usize;
            if i >= a.len() {
                return Err(format!("{i} of an array of {}", a.len()));
            }
            a.remove(i);
            Value::array(a)
        }
        "first" => items(arg(args, 0)?)?
            .first()
            .cloned()
            .ok_or("of an empty array")?,
        "last" => items(arg(args, 0)?)?
            .last()
            .cloned()
            .ok_or("of an empty array")?,
        "reverse" => Value::array(items(arg(args, 0)?)?.iter().rev().cloned().collect()),
        "resize" | "makeArray" => {
            let (mut a, n, fill) = if name == "resize" {
                (
                    items(arg(args, 0)?)?.to_vec(),
                    number(arg(args, 1)?)? as usize,
                    args.get(2).cloned().unwrap_or(Value::Undefined),
                )
            } else {
                (
                    Vec::new(),
                    number(arg(args, 0)?)? as usize,
                    args.get(1).cloned().unwrap_or(Value::Undefined),
                )
            };
            a.resize(n, fill);
            Value::array(a)
        }
        "range" => {
            let (from, to) = (number(arg(args, 0)?)?, number(arg(args, 1)?)?);
            let step = match args.get(2) {
                Some(s) => number(s)?,
                None => 1.0,
            };
            if step <= 0.0 {
                return Err("a step that isn't positive".into());
            }
            let n = ((to - from) / step + 1e-9).floor().max(-1.0) as i64;
            Value::array(
                (0..=n)
                    .map(|i| Value::Num(from + step * i as f64))
                    .collect(),
            )
        }
        "isIn" => Value::Bool(items(arg(args, 1)?)?.contains(arg(args, 0)?)),
        "indexOf" => match (arg(args, 0)?, arg(args, 1)?) {
            (Value::Array(a, _), x) => {
                Value::Num(a.iter().position(|v| v == x).map_or(-1.0, |i| i as f64))
            }
            (Value::Str(s), Value::Str(x)) => {
                Value::Num(s.find(&**x).map_or(-1.0, |i| s[..i].chars().count() as f64))
            }
            _ => return Err("of that".into()),
        },
        "keys" | "values" => {
            let Value::Map(m, _) = arg(args, 0)? else {
                return Err("of something that is no map".into());
            };
            Value::array(if name == "keys" {
                m.keys().map(Key::value).collect()
            } else {
                m.values().cloned().collect()
            })
        }
        "mergeMaps" => {
            let (Value::Map(a, tag), Value::Map(b, _)) = (arg(args, 0)?, arg(args, 1)?) else {
                return Err("needs two maps".into());
            };
            let mut out: BTreeMap<Key, Value> = (**a).clone();
            out.extend(b.iter().map(|(k, v)| (k.clone(), v.clone())));
            Value::Map(Rc::new(out), tag.clone())
        }
        "sort" => {
            let mut a = items(arg(args, 0)?)?.to_vec();
            let f = arg(args, 1)?.clone();
            let mut failed = None;
            a.sort_by(|x, y| {
                if failed.is_some() {
                    return std::cmp::Ordering::Equal;
                }
                match interp.call(&f, vec![x.clone(), y.clone()], line) {
                    Ok(v) => match any_number(&v) {
                        Ok((n, _)) => n.total_cmp(&0.0),
                        Err(m) => {
                            failed = Some(m);
                            std::cmp::Ordering::Equal
                        }
                    },
                    Err(e) => {
                        failed = Some(e.to_string());
                        std::cmp::Ordering::Equal
                    }
                }
            });
            if let Some(m) = failed {
                return Err(m);
            }
            Value::array(a)
        }
        "filter" | "mapArray" | "all" | "any" => {
            let a = items(arg(args, 0)?)?.to_vec();
            let f = arg(args, 1)?.clone();
            let mut out = Vec::new();
            let mut hits = 0;
            for x in &a {
                let r = interp
                    .call(&f, vec![x.clone()], line)
                    .map_err(|e| e.to_string())?;
                match name {
                    "mapArray" => out.push(r),
                    _ => {
                        if r == Value::Bool(true) {
                            hits += 1;
                            out.push(x.clone());
                        }
                    }
                }
            }
            match name {
                "all" => Value::Bool(hits == a.len()),
                "any" => Value::Bool(hits > 0),
                _ => Value::array(out),
            }
        }
        "sum" | "average" => {
            let a = items(arg(args, 0)?)?;
            let mut total = a.first().cloned().ok_or("of an empty array")?;
            for x in &a[1..] {
                total = binary("+", &total, x)?;
            }
            if name == "average" {
                total = binary("/", &total, &Value::Num(a.len() as f64))?;
            }
            total
        }
        "vector" => {
            let parts: Vec<Value> = match args {
                [Value::Array(a, _)] => (**a).clone(),
                _ => args.to_vec(),
            };
            Value::tagged_array(parts, "Vector")
        }
        "zeroVector" => Value::vector(&vec![0.0; number(arg(args, 0)?)? as usize], Dim::NONE),
        "norm" | "squaredNorm" => {
            let (v, d) = vector_of(arg(args, 0)?)?;
            let sq: f64 = v.iter().map(|x| x * x).sum();
            if name == "norm" {
                Value::num(sq.sqrt(), d)
            } else {
                Value::num(sq, d.times(2))
            }
        }
        "normalize" => {
            let (v, _) = vector_of(arg(args, 0)?)?;
            let n: f64 = v.iter().map(|x| x * x).sum::<f64>().sqrt();
            if n < 1e-300 {
                return Err("of a zero vector".into());
            }
            Value::vector(&v.iter().map(|x| x / n).collect::<Vec<_>>(), Dim::NONE)
        }
        "dot" => {
            let ((a, da), (b, db)) = (vector_of(arg(args, 0)?)?, vector_of(arg(args, 1)?)?);
            if a.len() != b.len() {
                return Err(format!("of vectors of {} and {}", a.len(), b.len()));
            }
            Value::num(a.iter().zip(&b).map(|(x, y)| x * y).sum(), da.plus(db))
        }
        "cross" => {
            let ((a, da), (b, db)) = (vec3(arg(args, 0)?)?, vec3(arg(args, 1)?)?);
            Value::vector(&cross3(a, b), da.plus(db))
        }
        "perpendicularVector" => Value::vector(&perpendicular(vec3(arg(args, 0)?)?.0), Dim::NONE),
        "yAxis" => {
            let v = arg(args, 0)?;
            let (z, x) = match (v.get("normal"), v.get("zAxis")) {
                (Some(n), _) => (n, v.get("x")),
                (_, Some(z)) => (z, v.get("xAxis")),
                _ => return Err("of something that is no plane".into()),
            };
            Value::vector(
                &cross3(vec3(z)?.0, vec3(x.ok_or("a plane without its x")?)?.0),
                Dim::NONE,
            )
        }
        "project" => {
            // A point onto a plane, or onto a line.
            let (target, p) = (arg(args, 0)?, arg(args, 1)?);
            let ((pt, d), origin) = (
                vec3(p)?,
                vec3(
                    target
                        .get("origin")
                        .ok_or("onto something with no origin")?,
                )?
                .0,
            );
            let rel = [pt[0] - origin[0], pt[1] - origin[1], pt[2] - origin[2]];
            let out = if let Some(n) = target.get("normal") {
                let n = vec3(n)?.0;
                let h = dot3(rel, n);
                [pt[0] - n[0] * h, pt[1] - n[1] * h, pt[2] - n[2] * h]
            } else {
                let dir = vec3(target.get("direction").ok_or("onto that")?)?.0;
                let h = dot3(rel, dir);
                [
                    origin[0] + dir[0] * h,
                    origin[1] + dir[1] * h,
                    origin[2] + dir[2] * h,
                ]
            };
            Value::vector(&out, d)
        }
        "abs" => unary_math(args, f64::abs)?,
        "floor" => unary_math(args, f64::floor)?,
        "ceil" => unary_math(args, f64::ceil)?,
        "round" => match args.get(1) {
            // To a multiple of the second argument.
            Some(m) => {
                let ((x, d), (m, _)) = (any_number(arg(args, 0)?)?, any_number(m)?);
                Value::num((x / m).round() * m, d)
            }
            None => unary_math(args, f64::round)?,
        },
        "sqrt" => {
            let (x, d) = any_number(arg(args, 0)?)?;
            if d.length % 2 != 0 || d.angle % 2 != 0 {
                return Err("of units that have no root".into());
            }
            Value::num(
                x.sqrt(),
                Dim {
                    length: d.length / 2,
                    angle: d.angle / 2,
                },
            )
        }
        "exp" => Value::Num(number(arg(args, 0)?)?.exp()),
        "log" => Value::Num(number(arg(args, 0)?)?.ln()),
        "log10" => Value::Num(number(arg(args, 0)?)?.log10()),
        "sin" => Value::Num(angle(arg(args, 0)?)?.sin()),
        "cos" => Value::Num(angle(arg(args, 0)?)?.cos()),
        "tan" => Value::Num(angle(arg(args, 0)?)?.tan()),
        "asin" => Value::Qty(number(arg(args, 0)?)?.asin(), Dim::ANGLE),
        "acos" => Value::Qty(number(arg(args, 0)?)?.acos(), Dim::ANGLE),
        "atan" => Value::Qty(number(arg(args, 0)?)?.atan(), Dim::ANGLE),
        "atan2" => {
            let ((y, _), (x, _)) = (any_number(arg(args, 0)?)?, any_number(arg(args, 1)?)?);
            Value::Qty(y.atan2(x), Dim::ANGLE)
        }
        "min" | "max" => {
            let list: Vec<Value> = match args {
                [Value::Array(a, _)] => (**a).clone(),
                _ => args.to_vec(),
            };
            let mut best = list.first().cloned().ok_or("of nothing")?;
            for x in &list[1..] {
                let op = if name == "min" { "<" } else { ">" };
                if binary(op, x, &best)? == Value::Bool(true) {
                    best = x.clone();
                }
            }
            best
        }
        "tolerantEquals" => {
            let (a, b) = (arg(args, 0)?, arg(args, 1)?);
            match (a, b) {
                (Value::Array(..), Value::Array(..)) => {
                    let ((x, _), (y, _)) = (vector_of(a)?, vector_of(b)?);
                    Value::Bool(
                        x.len() == y.len()
                            && x.iter()
                                .zip(&y)
                                .map(|(p, q)| (p - q).powi(2))
                                .sum::<f64>()
                                .sqrt()
                                < 1e-8,
                    )
                }
                _ => Value::Bool((any_number(a)?.0 - any_number(b)?.0).abs() < 1e-8),
            }
        }
        "toString" => Value::str(arg(args, 0)?.to_string()),
        "stringToNumber" => match arg(args, 0)? {
            Value::Str(s) => Value::Num(s.trim().parse().map_err(|_| format!("of {s:?}"))?),
            other => return Err(format!("of {}", other.kind())),
        },
        "splitIntoCharacters" => match arg(args, 0)? {
            Value::Str(s) => Value::array(s.chars().map(|c| Value::str(c.to_string())).collect()),
            other => return Err(format!("of {}", other.kind())),
        },
        "toLowerCase" | "toUpperCase" => match arg(args, 0)? {
            Value::Str(s) if name == "toLowerCase" => Value::str(s.to_lowercase()),
            Value::Str(s) => Value::str(s.to_uppercase()),
            other => return Err(format!("of {}", other.kind())),
        },
        "replace" => match (arg(args, 0)?, arg(args, 1)?, arg(args, 2)?) {
            (Value::Str(s), Value::Str(from), Value::Str(to)) => Value::str(s.replace(&**from, to)),
            _ => return Err("needs three strings".into()),
        },
        "isUndefinedOrEmptyString" => Value::Bool(match arg(args, 0)? {
            Value::Undefined => true,
            Value::Str(s) => s.is_empty(),
            _ => false,
        }),
        "println" | "print" | "debug" => {
            let text = args
                .iter()
                .rev()
                .take(1)
                .map(Value::to_string)
                .collect::<String>();
            interp.output.push(text);
            Value::Undefined
        }
        "regenError" => Value::str(arg(args, 0)?.to_string()),
        "makeId" => Value::tagged_array(vec![arg(args, 0)?.clone()], "Id"),
        "newContextWithDefaults" => Value::Context,
        "matrix" => Value::Array(
            Rc::new(items(arg(args, 0)?)?.to_vec()),
            Some("Matrix".into()),
        ),
        "identityMatrix" => {
            let n = number(arg(args, 0)?)? as usize;
            Value::tagged_array(
                (0..n)
                    .map(|i| {
                        Value::array((0..n).map(|j| Value::Num((i == j) as u8 as f64)).collect())
                    })
                    .collect(),
                "Matrix",
            )
        }
        "transpose" => {
            let m = matrix3(arg(args, 0)?)?;
            matrix_value(&std::array::from_fn(|i| std::array::from_fn(|j| m[j][i])))
        }
        "rotationMatrix3d" => {
            matrix_value(&rotation(vec3(arg(args, 0)?)?.0, angle(arg(args, 1)?)?)?)
        }
        "identityTransform" => transform_value(&IDENTITY, [0.0; 3]),
        "transform" => match args {
            [t] => transform_value(&IDENTITY, vec3(t)?.0),
            [l, t] => transform_value(&matrix3(l)?, vec3(t)?.0),
            _ => return Err("needs a translation, or a matrix and one".into()),
        },
        "scaleUniformly" => {
            let s = number(arg(args, 0)?)?;
            transform_value(&IDENTITY.map(|r| r.map(|x| x * s)), [0.0; 3])
        }
        "inverse" => {
            let v = arg(args, 0)?;
            let (m, t) = match v {
                Value::Map(..) => transform_of(v)?,
                _ => (matrix3(v)?, [0.0; 3]),
            };
            let c = [cross3(m[1], m[2]), cross3(m[2], m[0]), cross3(m[0], m[1])];
            let det = dot3(m[0], c[0]);
            if det.abs() < 1e-300 {
                return Err("of a matrix that has none".into());
            }
            let inv: [[f64; 3]; 3] =
                std::array::from_fn(|i| std::array::from_fn(|j| c[j][i] / det));
            match v {
                Value::Map(..) => transform_value(&inv, mat_vec(&inv, t).map(|x| -x)),
                _ => matrix_value(&inv),
            }
        }
        "coordSystem" => {
            let (origin, x, z) = match args {
                [plane] => (
                    plane
                        .get("origin")
                        .ok_or("of something that is no plane")?
                        .clone(),
                    plane.get("x").ok_or("a plane without its x")?.clone(),
                    plane
                        .get("normal")
                        .ok_or("a plane without its normal")?
                        .clone(),
                ),
                _ => (
                    arg(args, 0)?.clone(),
                    arg(args, 1)?.clone(),
                    arg(args, 2)?.clone(),
                ),
            };
            Value::tagged_map(
                [("origin", origin), ("xAxis", x), ("zAxis", z)],
                Some("CoordSystem"),
            )
        }
        "toWorld" | "fromWorld" => {
            let cs = arg(args, 0)?;
            let (o, x, z) = (
                vec3(
                    cs.get("origin")
                        .ok_or("of something that is no coordinate system")?,
                )?
                .0,
                unit3(vec3(cs.get("xAxis").or(cs.get("x")).ok_or("no x axis")?)?.0)?,
                unit3(vec3(cs.get("zAxis").or(cs.get("normal")).ok_or("no z axis")?)?.0)?,
            );
            let y = cross3(z, x);
            // Columns x, y, z take local to world.
            let m: [[f64; 3]; 3] = std::array::from_fn(|i| [x[i], y[i], z[i]]);
            if name == "toWorld" {
                transform_value(&m, o)
            } else {
                let inv = [x, y, z];
                transform_value(&inv, mat_vec(&inv, o).map(|v| -v))
            }
        }
        "plane" => {
            let origin = arg(args, 0)?.clone();
            let normal = unit3(vec3(arg(args, 1)?)?.0)?;
            let x = match args.get(2) {
                Some(x) => unit3(vec3(x)?.0)?,
                None => perpendicular(normal),
            };
            plane_value(
                origin,
                Value::vector(&normal, Dim::NONE),
                Value::vector(&x, Dim::NONE),
            )
        }
        "line" => line_value(
            arg(args, 0)?.clone(),
            Value::vector(&unit3(vec3(arg(args, 1)?)?.0)?, Dim::NONE),
        ),
        "rotationAround" => {
            let l = arg(args, 0)?;
            let (o, d) = (
                vec3(l.get("origin").ok_or("needs a line")?)?.0,
                vec3(l.get("direction").ok_or("needs a line")?)?.0,
            );
            let m = rotation(d, angle(arg(args, 1)?)?)?;
            let ro = mat_vec(&m, o);
            transform_value(&m, [o[0] - ro[0], o[1] - ro[1], o[2] - ro[2]])
        }
        "mirrorAcross" => {
            let p = arg(args, 0)?;
            let (o, n) = (
                vec3(p.get("origin").ok_or("needs a plane")?)?.0,
                unit3(vec3(p.get("normal").ok_or("needs a plane")?)?.0)?,
            );
            let m: [[f64; 3]; 3] = std::array::from_fn(|i| {
                std::array::from_fn(|j| (i == j) as u8 as f64 - 2.0 * n[i] * n[j])
            });
            let h = 2.0 * dot3(o, n);
            transform_value(&m, [n[0] * h, n[1] * h, n[2] * h])
        }
        _ => return Err("is not written yet".into()),
    })
}
