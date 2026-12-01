//! The equation manager (Tools › Equations): `moRelMgr_c` in a configuration's `Config-N`
//! stream, a u16 relation count and that many `moRelation_c` objects. A relation opens with its
//! class tag and its text, one line of the manager: `"D1@Boss-Extrude1" = "width" / 2` drives a
//! dimension, `"width" = 40` sets a global variable, and a line opening with an apostrophe is a
//! comment. The tokens of each side follow the text; a reference to a global variable in an
//! expression is preceded by the variable's evaluated value as decimal text. Layout from cadmpeg
//! (docs/formats/sldprt.md, the equation manager); numbers are in the document's units (lengths
//! in [`crate::SwDocument::length_unit`], angles in degrees).

/// One line of the equation manager.
#[derive(Debug, Clone, PartialEq)]
pub struct Equation {
    /// The line as written.
    pub text: String,
    pub target: EquationTarget,
    /// The expression (right of `=`), without the trailing comment; empty for a comment line.
    pub expression: String,
    /// A comment after the expression (after an apostrophe outside double quotes), or the text
    /// of a comment line.
    pub comment: Option<String>,
}

/// What a line assigns.
#[derive(Debug, Clone, PartialEq)]
pub enum EquationTarget {
    /// A comment line.
    Comment,
    /// A global variable (a name without `@`).
    Global(String),
    /// A dimension, `dimension@feature` (`D1@Boss-Extrude1`; the feature may be a sketch).
    Dimension { dimension: String, feature: String },
}

/// The equation manager of one configuration.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Equations {
    /// The lines, in the manager's order.
    pub lines: Vec<Equation>,
    /// Global variables' evaluated values, where the stream gives them (document units).
    pub values: Vec<(String, f64)>,
    /// The manager's relation count: [`Self::lines`] has as many when all were found.
    pub count: usize,
}

impl Equations {
    /// A global variable's evaluated value.
    pub fn value(&self, name: &str) -> Option<f64> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }
}

/// A counted UTF-16 string at `at` (`ff fe ff`, u8 count, or `ff` and a u16 count): the text
/// and its end.
pub(crate) fn counted_string(b: &[u8], at: usize) -> Option<(String, usize)> {
    if b.get(at..at + 3)? != [0xff, 0xfe, 0xff] {
        return None;
    }
    let (n, from) = match *b.get(at + 3)? {
        0xff => (
            usize::from(u16::from_le_bytes(b.get(at + 4..at + 6)?.try_into().ok()?)),
            at + 6,
        ),
        n => (usize::from(n), at + 4),
    };
    let s = b.get(from..from + 2 * n)?;
    let units: Vec<u16> = s
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    Some((String::from_utf16_lossy(&units), from + 2 * n))
}

/// Parses one line of the manager.
pub fn parse_line(text: &str) -> Option<Equation> {
    let t = text.trim();
    if let Some(c) = t.strip_prefix('\'') {
        return Some(Equation {
            text: text.to_string(),
            target: EquationTarget::Comment,
            expression: String::new(),
            comment: Some(c.trim().to_string()),
        });
    }
    let rest = t.strip_prefix('"')?;
    let close = rest.find('"')?;
    let name = &rest[..close];
    let rhs = rest[close + 1..].trim_start().strip_prefix('=')?;
    // a comment starts at an apostrophe outside double quotes
    let mut quoted = false;
    let mut cut = None;
    for (i, ch) in rhs.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            '\'' if !quoted => {
                cut = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (expression, comment) = match cut {
        Some(i) => (&rhs[..i], Some(rhs[i + 1..].trim().to_string())),
        None => (rhs, None),
    };
    let target = match name.split_once('@') {
        Some((d, f)) => EquationTarget::Dimension {
            dimension: d.to_string(),
            feature: f.to_string(),
        },
        None => EquationTarget::Global(name.to_string()),
    };
    Some(Equation {
        text: text.to_string(),
        target,
        expression: expression.trim().to_string(),
        comment,
    })
}

/// Whether a relation's text is a whole line (not a token of one): a comment, or a quoted name
/// and `=`.
fn is_line(t: &str) -> bool {
    let t = t.trim();
    t.starts_with('\'')
        || (t.starts_with('"')
            && t[1..]
                .find('"')
                .is_some_and(|c| t[1 + c + 1..].trim_start().starts_with('=')))
}

/// The equation manager in a `Config-N` stream (the first one with relations).
pub fn read_equations(b: &[u8]) -> Option<Equations> {
    const MGR: &[u8] = b"moRelMgr_c";
    const REL: &[u8] = b"\xff\xff\x01\x00\x0c\x00moRelation_c";
    let mut from = 0;
    while let Some(i) = crate::container::find_at(b, MGR, from) {
        from = i + 1;
        let at = i + MGR.len();
        let Some(n) = b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]])) else {
            continue;
        };
        if n == 0 || b.get(at + 2..at + 2 + REL.len()) != Some(REL) {
            continue;
        }
        return Some(read_relations(b, at + 2 + REL.len(), usize::from(n)));
    }
    None
}

fn read_relations(b: &[u8], first: usize, n: usize) -> Equations {
    let mut lines = Vec::new();
    let Some((text, mut p)) = counted_string(b, first) else {
        return Equations {
            count: n,
            ..Equations::default()
        };
    };
    lines.extend(parse_line(&text));
    // later relations open with the class's repeat tag (bit 15 set) and their text: the tag is
    // the one before the first further whole line
    let mut tag: Option<[u8; 2]> = None;
    let mut end = p;
    while lines.len() < n && p + 5 < b.len() {
        let Some(q) = crate::container::find_at(b, &[0xff, 0xfe, 0xff], p) else {
            break;
        };
        p = q + 1;
        if q < 2 || b[q - 1] & 0x80 == 0 {
            continue;
        }
        let t = [b[q - 2], b[q - 1]];
        if tag.is_some_and(|k| k != t) {
            continue;
        }
        let Some((text, e)) = counted_string(b, q) else {
            continue;
        };
        if !is_line(&text) {
            continue;
        }
        tag = Some(t);
        lines.extend(parse_line(&text));
        p = e;
        end = e;
    }
    // global variables' values: a counted string of decimal text just before a name token
    let mut values: Vec<(String, f64)> = Vec::new();
    let mut prev: Option<(String, usize)> = None;
    let mut p = first;
    let stop = (end + 4096).min(b.len());
    while let Some(q) = crate::container::find_at(&b[..stop], &[0xff, 0xfe, 0xff], p) {
        p = q + 1;
        let Some((s, e)) = counted_string(b, q) else {
            continue;
        };
        if let (Some((v, pe)), Some(name)) = (
            &prev,
            s.strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .filter(|x| !x.contains('@') && !x.contains('"')),
        ) && q - pe <= 8
            && let Ok(v) = v.trim().parse::<f64>()
            && !values.iter().any(|(n, _)| n == name)
        {
            values.push((name.to_string(), v));
        }
        prev = Some((s, e));
        p = e.max(p);
    }
    Equations {
        lines,
        values,
        count: n,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let e = parse_line("\"D1@Boss-Extrude1\" = \"width\" / 2 'half").unwrap();
        assert_eq!(
            e.target,
            EquationTarget::Dimension {
                dimension: "D1".into(),
                feature: "Boss-Extrude1".into()
            }
        );
        assert_eq!(e.expression, "\"width\" / 2");
        assert_eq!(e.comment.as_deref(), Some("half"));
        let g = parse_line("\"len\"=125").unwrap();
        assert_eq!(g.target, EquationTarget::Global("len".into()));
        assert_eq!(g.expression, "125");
        assert_eq!(
            parse_line("' a note").unwrap().target,
            EquationTarget::Comment
        );
        assert!(is_line("\"mm\"=35") && !is_line("\"mm\"") && !is_line("="));
    }
}
