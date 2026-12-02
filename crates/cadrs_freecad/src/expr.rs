//! FreeCAD's expressions (`Spreadsheet.width * 2 + 3 mm`, `<<Params>>.depth`,
//! `Sketch.Constraints.w`) as cadrs's (`#width * 2 + 3 mm`): the references become the cadrs
//! variables the import made for them ([`crate::params`]), the rest is written in cadrs's
//! grammar (`cadrs_sketch::units`). Trigonometry takes degrees in both.

use crate::geom::fmt_num;
use crate::reader::expression::{BinaryOp, Component, Constant, Expr, Reference, range_cells};

/// `e` in cadrs's grammar, `name` giving each reference's cadrs expression (a `#variable`, or
/// a literal value for what has no variable); None when something has no cadrs counterpart.
pub(crate) fn translate(
    e: &Expr,
    name: &mut dyn FnMut(&Reference) -> Option<String>,
) -> Option<String> {
    Some(match e {
        Expr::Number(n) => fmt_num(*n),
        Expr::WithUnit(x, units) => {
            // (masses: plain numbers of kilograms, cadrs's variables having no mass)
            let mass = |n: &str| match n {
                "kg" => Some(1.0),
                "g" => Some(0.001),
                "mg" => Some(1e-6),
                "t" => Some(1000.0),
                "lb" | "lbm" => Some(0.453_592_37),
                "oz" => Some(0.028_349_523_125),
                _ => None,
            };
            if let [u] = &units[..]
                && u.power == 1
                && let Some(k) = mass(&u.name)
            {
                return Some(match x.as_ref() {
                    Expr::Number(n) => fmt_num(n * k),
                    other => format!("(({}) * {})", translate(other, name)?, fmt_num(k)),
                });
            }
            // (a unit raised to a power, or several: their product, each as (1 unit) ^ power)
            if units.len() > 1 || units.iter().any(|u| u.power != 1) {
                let mut factors = Vec::new();
                for u in units {
                    let n = match u.name.as_str() {
                        "mm" | "cm" | "m" | "km" | "in" | "ft" | "deg" | "rad" => u.name.as_str(),
                        "\"" => "in",
                        "'" => "ft",
                        "°" => "deg",
                        _ => return None,
                    };
                    factors.push(if u.power == 1 {
                        format!("1 {n}")
                    } else {
                        format!("(1 {n}) ^ ({})", u.power)
                    });
                }
                let inner = match x.as_ref() {
                    Expr::Number(n) => fmt_num(*n),
                    other => translate(other, name)?,
                };
                return Some(format!("(({inner}) * {})", factors.join(" * ")));
            }
            let mut unit = String::new();
            for u in units {
                let n = match u.name.as_str() {
                    "mm" => "mm",
                    "cm" => "cm",
                    "m" => "m",
                    "in" | "\"" => "in",
                    "ft" | "'" => "ft",
                    "deg" | "°" => "deg",
                    "rad" => "rad",
                    "um" | "µm" => {
                        // (no micrometre in cadrs: as mm)
                        let inner = translate(x, name)?;
                        return Some(format!("(({inner}) * 0.001 mm)"));
                    }
                    "km" => "km",
                    "thou" | "mil" => {
                        let inner = translate(x, name)?;
                        return Some(format!("(({inner}) * 0.0254 mm)"));
                    }
                    _ => return None,
                };
                if u.power != 1 || !unit.is_empty() {
                    return None;
                }
                unit = n.to_string();
            }
            match x.as_ref() {
                Expr::Number(n) => format!("{} {unit}", fmt_num(*n)),
                other => format!("(({}) * 1 {unit})", translate(other, name)?),
            }
        }
        Expr::Constant(Constant::Pi) => "pi".into(),
        Expr::Constant(Constant::E) => "2.718281828459045".into(),
        Expr::Reference(r) => name(r)?,
        Expr::Range(..) | Expr::Text(_) => return None,
        Expr::Negate(x) => format!("(-1 * ({}))", translate(x, name)?),
        Expr::Plus(x) => translate(x, name)?,
        Expr::Binary(op, a, b) => {
            let (a, b) = (translate(a, name)?, translate(b, name)?);
            let sym = match op {
                BinaryOp::Add => "+",
                BinaryOp::Sub => "-",
                BinaryOp::Mul => "*",
                BinaryOp::Div => "/",
                BinaryOp::Pow => "^",
                BinaryOp::Eq => "==",
                BinaryOp::Ne => "!=",
                BinaryOp::Lt => "<",
                BinaryOp::Gt => ">",
                BinaryOp::Le => "<=",
                BinaryOp::Ge => ">=",
                BinaryOp::Mod => return Some(format!("(({a}) - floor(({a}) / ({b})) * ({b}))")),
            };
            format!("({a} {sym} {b})")
        }
        Expr::Conditional(c, a, b) => format!(
            "({} ? {} : {})",
            translate(c, name)?,
            translate(a, name)?,
            translate(b, name)?
        ),
        Expr::Call(f, args) => {
            // (a cell range stands for each of its cells)
            let mut flat: Vec<String> = Vec::new();
            for a in args {
                match a {
                    Expr::Range(r, to) => {
                        let Some(Component::Name(from)) = r.path.last() else {
                            return None;
                        };
                        for cell in range_cells(from, to)? {
                            let mut c = r.clone();
                            *c.path.last_mut()? = Component::Name(cell);
                            flat.push(name(&c)?);
                        }
                    }
                    a => flat.push(translate(a, name)?),
                }
            }
            let args = flat;
            let f = f.to_ascii_lowercase();
            match (f.as_str(), args.len()) {
                (
                    "sqrt" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "abs" | "floor"
                    | "ceil" | "round" | "exp" | "log10",
                    1,
                ) => format!("{f}({})", args[0]),
                // (FreeCAD's log is the natural one, as cadrs's)
                ("log", 1) => format!("log({})", args[0]),
                ("atan2", 2) => format!("atan2({}, {})", args[0], args[1]),
                ("pow", 2) => format!("(({}) ^ ({}))", args[0], args[1]),
                ("min" | "max", n) if n >= 1 => {
                    // (cadrs's min and max take two: folded)
                    let mut acc = args[0].clone();
                    for a in &args[1..] {
                        acc = format!("{f}({acc}, {a})");
                    }
                    acc
                }
                ("trunc", 1) => format!("(({0}) < 0 ? ceil({0}) : floor({0}))", args[0]),
                ("mod", 2) => format!("(({0}) - floor(({0}) / ({1})) * ({1}))", args[0], args[1]),
                ("hypot", 2) => format!("sqrt(({0}) ^ 2 + ({1}) ^ 2)", args[0], args[1]),
                ("cath", 2) => format!("sqrt(({0}) ^ 2 - ({1}) ^ 2)", args[0], args[1]),
                ("cbrt", 1) => format!("cbrt({})", args[0]),
                ("sinh", 1) => format!("((exp({0}) - exp(-1 * ({0}))) / 2)", args[0]),
                ("cosh", 1) => format!("((exp({0}) + exp(-1 * ({0}))) / 2)", args[0]),
                ("tanh", 1) => format!(
                    "((exp({0}) - exp(-1 * ({0}))) / (exp({0}) + exp(-1 * ({0}))))",
                    args[0]
                ),
                ("count", n) => n.to_string(),
                ("sum", n) if n >= 1 => format!("({})", args.join(" + ")),
                ("average", n) if n >= 1 => format!("(({}) / {n})", args.join(" + ")),
                _ => return None,
            }
        }
    })
}

/// Every reference of `e`, a cell range's each cell.
pub(crate) fn all_references(e: &Expr) -> Vec<Reference> {
    let mut out = Vec::new();
    fn walk(e: &Expr, out: &mut Vec<Reference>) {
        match e {
            Expr::Reference(r) => out.push(r.clone()),
            Expr::Range(r, to) => {
                out.push(r.clone());
                if let Some(Component::Name(from)) = r.path.last()
                    && let Some(cells) = range_cells(from, to)
                {
                    for cell in cells {
                        let mut c = r.clone();
                        if let Some(last) = c.path.last_mut() {
                            *last = Component::Name(cell);
                        }
                        out.push(c);
                    }
                }
            }
            Expr::WithUnit(x, _) | Expr::Negate(x) | Expr::Plus(x) => walk(x, out),
            Expr::Binary(_, a, b) => {
                walk(a, out);
                walk(b, out);
            }
            Expr::Conditional(c, a, b) => {
                walk(c, out);
                walk(a, out);
                walk(b, out);
            }
            Expr::Call(_, args) => args.iter().for_each(|a| walk(a, out)),
            Expr::Number(_) | Expr::Constant(_) | Expr::Text(_) => {}
        }
    }
    walk(e, &mut out);
    out
}

/// FreeCAD's expression text `text` in cadrs's grammar ([`translate`]).
pub(crate) fn translate_text(
    text: &str,
    name: &mut dyn FnMut(&Reference) -> Option<String>,
) -> Option<String> {
    let text = text.trim().trim_start_matches('=');
    let e = Expr::parse(text).ok()?;
    translate(&e, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(r: &Reference) -> Option<String> {
        let n = r.names();
        Some(format!("#{}", n.last()?))
    }

    #[test]
    fn references_units_and_functions() {
        let t = |s: &str| translate_text(s, &mut vars);
        assert_eq!(t("Spreadsheet.width * 2").as_deref(), Some("(#width * 2)"));
        assert_eq!(t("10 mm + 2").as_deref(), Some("(10 mm + 2)"));
        assert_eq!(t("=sin(30)").as_deref(), Some("sin(30)"));
        assert_eq!(t("max(1; 2; 3)").as_deref(), Some("max(max(1, 2), 3)"));
        assert_eq!(t("pi").as_deref(), Some("pi"));
        // (unit powers, masses as kilograms, and cbrt, each giving what cadrs evaluates)
        let units = cadrs_sketch::units::Units::new(cadrs_sketch::units::LengthUnit::Millimeter, 3);
        let eval = |s: &str, q| units.eval(&t(s).unwrap(), q).unwrap();
        use cadrs_sketch::units::Quantity;
        assert!((eval("sqrt(16 (mm ^ 2))", Quantity::Length) - 4.0).abs() < 1e-9);
        assert!((eval("cbrt(-8 (mm ^ 3))", Quantity::Length) + 2.0).abs() < 1e-9);
        assert_eq!(t("10 kg").as_deref(), Some("10"));
        assert_eq!(t("500 mg").as_deref(), Some("0.0005"));
        let _ = Component::Index(0);
    }
}
