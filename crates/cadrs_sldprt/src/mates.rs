//! An assembly's mates (`Contents/Config-N-MatesList`).
//!
//! The stream is an MFC archive like the feature tree: `u32` first index, `u16` mate count,
//! then one object per mate (`moMateCoincident`, `moMateConcentric`, `moMateParallel`,
//! `moMateLimitDistanceDim_c`, …), each starting with the shared node object (its name), then
//! its settings and its two references (`moPlaneRef_w`, `moCylinderRef_w`, `moPointRef_w`,
//! `moCircleRef_w` …). A reference names its component (`Body-2@Assem3`, the part instance and
//! the assembly) and carries the entity's surface as it was when the assembly was saved, **in
//! the assembly's coordinates** (metres): four parameters, a point, a unit direction (a
//! plane's normal, a cylinder's axis) and, for a cylinder, its radius.
//!
//! The layouts of these classes are not decoded field by field. What is read here is what the
//! replay needs, found by its form: each mate's class (from its class definition, else its
//! name: SolidWorks names mates after their type, `Concentric1`), its components (the
//! `name-N@assembly` strings), its references' surfaces (the last two surface records in the
//! mate: earlier ones are copies kept from when the mate was made, which can be stale), and a
//! limit mate's values (its `D1` dimension and the length that follows).
//!
//! Fitted on six SolidWorks 2016–2023 assemblies (VEX-CAD pneumatics); the component names
//! of a mate can be stale (an assembly renamed since, `Assem2`), so the replay matches
//! references to instances by their surfaces.

/// What kind of mate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MateType {
    Coincident,
    Concentric,
    Parallel,
    Perpendicular,
    Tangent,
    Distance,
    Angle,
    Lock,
    Width,
    Symmetric,
    Gear,
    /// A coincident whose class is `moMateCoordinate` (origins or coordinate systems).
    Coordinate,
    /// A limit distance: the references may be anywhere between [`Mate::min`] and
    /// [`Mate::max`] apart.
    LimitDistance,
    LimitAngle,
    /// A class not mapped (its name).
    Other(String),
}

impl MateType {
    fn of_class(c: &str) -> Option<Self> {
        let t = c.strip_prefix("moMate")?;
        Some(match t {
            "Coincident" => Self::Coincident,
            "Concentric" => Self::Concentric,
            "Parallel" => Self::Parallel,
            "Perpendicular" => Self::Perpendicular,
            "Tangent" => Self::Tangent,
            "Coordinate" => Self::Coordinate,
            "Lock" => Self::Lock,
            "Width" => Self::Width,
            "Symmetric" => Self::Symmetric,
            "Gear" => Self::Gear,
            _ if t.starts_with("LimitDistance") => Self::LimitDistance,
            _ if t.starts_with("LimitAngle") || t.starts_with("LimitPlanarAngle") => {
                Self::LimitAngle
            }
            _ if t.starts_with("Distance") || t.starts_with("LinearDim") => Self::Distance,
            _ if t.starts_with("Angle") || t.starts_with("Angular") => Self::Angle,
            _ => Self::Other(c.to_string()),
        })
    }

    /// From a mate's default name (`Concentric3`).
    fn of_name(n: &str) -> Option<Self> {
        let t = n.trim_end_matches(|c: char| c.is_ascii_digit());
        Some(match t {
            "Coincident" => Self::Coincident,
            "Concentric" => Self::Concentric,
            "Parallel" => Self::Parallel,
            "Perpendicular" => Self::Perpendicular,
            "Tangent" => Self::Tangent,
            "Distance" => Self::Distance,
            "Angle" => Self::Angle,
            "Lock" => Self::Lock,
            "Width" => Self::Width,
            "Symmetric" => Self::Symmetric,
            "Gear" => Self::Gear,
            "LimitDistance" => Self::LimitDistance,
            "LimitAngle" => Self::LimitAngle,
            _ => return None,
        })
    }
}

/// A referenced entity's surface, in the assembly's coordinates (metres).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Surface {
    Plane {
        point: [f64; 3],
        normal: [f64; 3],
    },
    Cylinder {
        point: [f64; 3],
        axis: [f64; 3],
        radius: f64,
    },
}

/// A mate.
#[derive(Debug, Clone, PartialEq)]
pub struct Mate {
    pub name: String,
    pub kind: MateType,
    /// The archive class, when the mate defines it.
    pub class: Option<String>,
    /// The components it names, in order (`Body-2`, the `@assembly` dropped). These can be
    /// stale (a component or assembly renamed since): match by [`Self::surfaces`] first.
    pub components: Vec<String>,
    /// The components whose origin it uses (`Origin@…`).
    pub origins: Vec<String>,
    /// Candidate surfaces of its references, in the assembly's coordinates (metres): every
    /// point-and-unit-direction the mate's data holds (its references' faces as saved, older
    /// copies of them, and some that only look like one). A replay keeps those that lie on a
    /// face of a component.
    pub surfaces: Vec<Surface>,
    /// A distance or angle mate's value, a limit's nominal one (metres or radians).
    pub value: Option<f64>,
    /// A limit mate's variation from [`Self::value`] (the two pistons sampled: 25 and 75 mm,
    /// their strokes).
    pub max: Option<f64>,
    /// Suppressed in this configuration.
    pub suppressed: bool,
}

impl Mate {
    /// A limit mate's range: from its value to its value plus the variation, smallest first.
    pub fn range(&self) -> Option<(f64, f64)> {
        let (a, b) = (self.value?, self.value? + self.max?);
        Some((a.min(b), a.max(b)))
    }
}

/// The mates of a `Config-N-MatesList` stream.
pub fn read_mates(b: &[u8]) -> Vec<Mate> {
    let starts = mate_starts(b);
    let strings = strings(b);
    let records = records(b);
    let mut out = Vec::new();
    // Class tags of repeated mates → their type, learnt from mates named after their type.
    let mut by_tag: std::collections::HashMap<u16, MateType> = Default::default();
    for (i, s) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(b.len(), |n| n.at);
        let kind = match &s.class {
            Some(c) => MateType::of_class(c).unwrap_or_else(|| MateType::Other(c.clone())),
            None => MateType::of_name(&s.name)
                .or_else(|| by_tag.get(&s.tag).cloned())
                .unwrap_or_else(|| MateType::Other(format!("tag {:#06x}", s.tag))),
        };
        if s.class.is_none() && MateType::of_name(&s.name).is_some() {
            by_tag.entry(s.tag).or_insert_with(|| kind.clone());
        }
        // Components: the `name-N@assembly` strings, in order (a component's origin names it
        // too, as `Origin@name-N@assembly`).
        let mut components: Vec<String> = Vec::new();
        let mut origins: Vec<String> = Vec::new();
        for (_, t) in strings.iter().filter(|(at, _)| *at > s.at && *at < end) {
            if !t.contains('@') || t.contains('\\') {
                continue;
            }
            let (origin, path) = match t.strip_prefix("Origin@") {
                Some(rest) => (true, rest),
                None => (false, t.as_str()),
            };
            let comp = path.split('@').next().unwrap_or("").to_string();
            if origin && !origins.contains(&comp) {
                origins.push(comp.clone());
            }
            if !components.contains(&comp) {
                components.push(comp);
            }
        }
        let mut surfaces: Vec<Surface> = Vec::new();
        for (_, srf) in records.iter().filter(|(at, _)| *at > s.at && *at < end) {
            if !surfaces.iter().any(|t| same(t, srf)) {
                surfaces.push(*srf);
            }
        }
        let (value, max) = limit_values(b, &s.dims);
        out.push(Mate {
            name: s.name.clone(),
            kind,
            class: s.class.clone(),
            components,
            origins,
            surfaces,
            value,
            max,
            suppressed: s.suppressed,
        });
    }
    out
}

struct Start {
    at: usize,
    name: String,
    /// The class tag before the node (`0xffff` with a class definition).
    tag: u16,
    class: Option<String>,
    /// Where each `D<n>` dimension node inside the mate ends its name.
    dims: Vec<usize>,
    /// The node's second byte after the name: 1 active, 0 suppressed (in this configuration).
    suppressed: bool,
}

/// An MFC string (`ff fe ff`, a u8 length, UTF-16) at `at`: its text and end.
fn mfc_string(b: &[u8], at: usize) -> Option<(String, usize)> {
    if b.get(at..at + 3)? != [0xff, 0xfe, 0xff] {
        return None;
    }
    let n = *b.get(at + 3)? as usize;
    let s = at + 4;
    let units: Vec<u16> = b
        .get(s..s + 2 * n)?
        .chunks(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let t = String::from_utf16(&units).ok()?;
    Some((t, s + 2 * n))
}

/// Every printable MFC string in the stream, by where it starts.
fn strings(b: &[u8]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= b.len() {
        if b[i] == 0xff
            && b[i + 1] == 0xfe
            && b[i + 2] == 0xff
            && let Some((t, end)) = mfc_string(b, i)
            && !t.is_empty()
            && t.chars().all(|c| !c.is_control())
        {
            out.push((i, t));
            i = end;
            continue;
        }
        i += 1;
    }
    out
}

/// Where the mates start: the node object (a new object of the pre-loaded node class, `k 80`)
/// with the mate's name, right after the mate's class tag.
fn mate_starts(b: &[u8]) -> Vec<Start> {
    // The node class: the tag before the first name in the stream (after the first class
    // definition).
    let mut node: Option<u16> = None;
    let mut out: Vec<Start> = Vec::new();
    for (at, name) in strings(b) {
        if at < 4 {
            continue;
        }
        let tag_at = at - 2;
        let tag = u16::from_le_bytes([b[tag_at], b[tag_at + 1]]);
        if tag & 0x8000 == 0 || tag == 0xffff {
            continue;
        }
        // The class: a definition ending right before the node tag, or a new-object tag.
        let class = class_def_ending_at(b, tag_at);
        let ctag = if class.is_some() {
            0xffff
        } else {
            u16::from_le_bytes([b[tag_at - 2], b[tag_at - 1]])
        };
        let is_dim = name.len() >= 2
            && name.starts_with('D')
            && name[1..].chars().all(|c| c.is_ascii_digit());
        if is_dim {
            if let Some(last) = out.last_mut()
                && Some(tag) == node
            {
                last.dims.push(at);
            }
            continue;
        }
        let mate_class = class.as_deref().is_some_and(|c| c.starts_with("moMate"))
            && !class
                .as_deref()
                .is_some_and(|c| c.contains("Analysis") || c.contains("Group"));
        let first = node.is_none() && mate_class;
        if first {
            node = Some(tag);
        }
        if Some(tag) != node {
            continue;
        }
        if class.is_some() && !mate_class {
            continue;
        }
        if class.is_none() && (ctag & 0x8000 == 0 || ctag == 0xffff) {
            continue;
        }
        let suppressed = mfc_string(b, at).is_some_and(|(_, end)| b.get(end + 1) == Some(&0));
        out.push(Start {
            at: tag_at,
            name,
            tag: ctag,
            class,
            dims: Vec::new(),
            suppressed,
        });
    }
    out
}

/// The class defined by `ff ff, u16 schema, u16 length, name` ending at `end`, if one does.
fn class_def_ending_at(b: &[u8], end: usize) -> Option<String> {
    for len in 4..64usize {
        let Some(start) = end.checked_sub(len + 6) else {
            break;
        };
        if b[start..start + 2] == [0xff, 0xff]
            && u16::from_le_bytes([b[start + 4], b[start + 5]]) as usize == len
        {
            let name = &b[start + 6..end];
            if name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                return Some(String::from_utf8_lossy(name).into_owned());
            }
        }
    }
    None
}

fn f64_at(b: &[u8], at: usize) -> Option<f64> {
    b.get(at..at + 8)
        .map(|s| f64::from_le_bytes(s.try_into().unwrap()))
}

/// Whether the 8 bytes at `at` are a plausible coordinate, direction or parameter.
fn plausible(b: &[u8], at: usize) -> Option<f64> {
    let v = f64_at(b, at)?;
    let bits = u64::from_le_bytes(b[at..at + 8].try_into().ok()?);
    if bits == 0 || bits == 1 << 63 {
        return Some(0.0);
    }
    // Rounding leaves tiny numbers (1e-20) where a coordinate is 0: they count as 0.
    if !v.is_finite() || v.abs() >= 1e4 || (bits >> 52) & 0x7ff < 0x380 {
        return None;
    }
    Some(if v.abs() < 1e-12 { 0.0 } else { v })
}

/// Every surface record candidate: in a run of doubles, a point and a unit direction (a
/// plane), and with a radius after them, a cylinder. Runs that hold a transform (nine rotation
/// numbers, a translation) are left out.
fn records(b: &[u8]) -> Vec<(usize, Surface)> {
    let mut out = Vec::new();
    // The run before (its start, values, end): a plane is also kept as its point, then, a few
    // bytes on, a frame (three orthonormal rows) whose third row is its normal.
    let mut prev: Option<(usize, Vec<f64>, usize)> = None;
    let mut i = 0;
    while i + 8 <= b.len() {
        if plausible(b, i).is_none() {
            i += 1;
            continue;
        }
        let mut vals = Vec::new();
        let mut p = i;
        while let Some(v) = plausible(b, p) {
            vals.push(v);
            p += 8;
        }
        if vals.len() >= 9
            && let Some((_, pv, end)) = &prev
            && pv.len() >= 3
            && i >= *end
            && i - end <= 40
            && is_frame(&vals[..9])
        {
            let n = pv.len();
            let point = [pv[n - 3], pv[n - 2], pv[n - 1]];
            out.push((
                i,
                Surface::Plane {
                    point,
                    normal: [vals[6], vals[7], vals[8]],
                },
            ));
        }
        if vals.len() >= 3 {
            prev = Some((i, vals.clone(), p));
        }
        if vals.len() >= 6 && !vals.iter().all(|v| *v == 0.0) && !is_transform(&vals) {
            let unit = |k: usize| {
                let d = &vals[k..k + 3];
                ((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() - 1.0).abs() < 1e-9
            };
            for k in 0..=vals.len() - 6 {
                if !unit(k + 3)
                    || vals[k..k + 3].iter().all(|v| v.abs() == 1.0 || *v == 0.0) && unit(k)
                {
                    continue;
                }
                let point = [vals[k], vals[k + 1], vals[k + 2]];
                let dir = [vals[k + 3], vals[k + 4], vals[k + 5]];
                out.push((i + 8 * k, Surface::Plane { point, normal: dir }));
                if let Some(&radius) = vals.get(k + 6).filter(|r| **r > 1e-7 && **r < 10.0) {
                    out.push((
                        i + 8 * k,
                        Surface::Cylinder {
                            point,
                            axis: dir,
                            radius,
                        },
                    ));
                }
            }
        }
        i += if vals.len() >= 3 { 8 * vals.len() } else { 1 };
    }
    out
}

/// The same surface (to a micron).
fn same(a: &Surface, b: &Surface) -> bool {
    let close = |x: [f64; 3], y: [f64; 3]| (0..3).all(|k| (x[k] - y[k]).abs() < 1e-9);
    match (a, b) {
        (
            Surface::Plane {
                point: p,
                normal: n,
            },
            Surface::Plane {
                point: q,
                normal: m,
            },
        ) => close(*p, *q) && close(*n, *m),
        (
            Surface::Cylinder {
                point: p,
                axis: a,
                radius: r,
            },
            Surface::Cylinder {
                point: q,
                axis: c,
                radius: s,
            },
        ) => close(*p, *q) && close(*a, *c) && (r - s).abs() < 1e-9,
        _ => false,
    }
}

/// Nine numbers forming three orthonormal rows.
fn is_frame(r: &[f64]) -> bool {
    let row = |i: usize| [r[3 * i], r[3 * i + 1], r[3 * i + 2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    (0..3).all(|i| (dot(row(i), row(i)) - 1.0).abs() < 1e-9)
        && dot(row(0), row(1)).abs() < 1e-9
        && dot(row(1), row(2)).abs() < 1e-9
        && dot(row(0), row(2)).abs() < 1e-9
}

/// Nine numbers forming a rotation (orthonormal rows), then a translation.
fn is_transform(v: &[f64]) -> bool {
    (0..v.len().saturating_sub(11)).any(|s| {
        let r = &v[s..s + 9];
        let row = |i: usize| [r[3 * i], r[3 * i + 1], r[3 * i + 2]];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        (0..3).all(|i| (dot(row(i), row(i)) - 1.0).abs() < 1e-9)
            && dot(row(0), row(1)).abs() < 1e-9
            && dot(row(1), row(2)).abs() < 1e-9
    })
}

/// A limit or dimension mate's values: its first dimension's value (a double 22 bytes past
/// the `D1` name) and the next plausible length after it.
fn limit_values(b: &[u8], dims: &[usize]) -> (Option<f64>, Option<f64>) {
    let Some(&d) = dims.first() else {
        return (None, None);
    };
    let Some((_, end)) = mfc_string(b, d) else {
        return (None, None);
    };
    let value = f64_at(b, end + 22).filter(|v| v.is_finite() && v.abs() < 1e3);
    let max = (end + 30..end + 120).find_map(|at| {
        plausible(b, at).filter(|v| *v != 0.0 && v.abs() < 10.0 && Some(*v) != value)
    });
    (value, max)
}
