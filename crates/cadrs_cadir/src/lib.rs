//! Other CAD programs' files imported with their design history: cadmpeg
//! ([`cadrs_cadmpeg`]) reads a file's design into its neutral CADIR v11 document, and this crate
//! turns the records it holds into cadrs features, through the command layer, as a person would
//! draw them.
//!
//! - **What it reads.** The CADIR document's wire form (JSON, as `cadmpeg dump` writes it): its
//!   `design` arenas (the timeline container's features in order, their sketches, sketch
//!   entities and parameters). It is cadmpeg's versioned exchange format, so cadmpeg's internal
//!   types can change without this crate following.
//! - **What it builds.** Planar sketches (lines, arcs, circles, points, cubic Béziers), datum
//!   planes, extrudes and revolves; every other feature is listed in the [`Report`] as not
//!   imported yet, with the kind cadmpeg gave it.
//! - **Checked against the saved body.** The file's geometry (cadmpeg's STEP) is imported into a
//!   Part Studio of its own, and the history's result compared with it ([`Shape`]).
//! - **Coordinates.** CADIR keeps the source's axes. SolidWorks, Fusion and Inventor model +Y
//!   up, cadrs +Z up: their `(x, y, z)` is cadrs's `(x, −z, y)`, which puts their Front, Top
//!   and Right planes on cadrs's (as the SolidWorks import does).

mod f3d;
mod fcstd;

use std::collections::HashMap;
use std::sync::Arc;

use cadrs_core::command::{Command, CommandError, History};
use cadrs_core::commands::{
    AddElement, AddFeature, AddSketch, EditSketch, NewElementKind, RenameFeature,
};
use cadrs_core::document::{
    AxisRef, BooleanOp, Document, EndType, ExtrudeFeature, FeatureKind, RevolveFeature, RevolveType,
};
use cadrs_core::ids::{ElementId, FeatureId};
use cadrs_core::import::AddImport;
use cadrs_core::parts::Part;
use cadrs_core::plane::{PlaneFeature, PlaneType};
use cadrs_sketch::{CurveId, PlaneFrame, PlaneRef, Sketch, SketchOp, Vec2, Vec3};
use serde_json::Value;

/// A document being built: its commands go through the undo layer, as a person's would.
pub struct Studio {
    pub doc: Document,
    history: History,
}

impl Studio {
    pub fn new(doc: Document) -> Self {
        Self {
            doc,
            history: History::new(1),
        }
    }

    pub fn run(&mut self, c: &dyn Command) -> Result<(), CommandError> {
        self.history.execute(&mut self.doc, c)
    }

    /// `element`'s features rebuilt, as the Part Studio shows them.
    pub fn build(&self, element: ElementId) -> Option<Arc<cadrs_core::rebuild::Build>> {
        let el = self.doc.element(element)?;
        // What the Part Studio shows: above its rollback bar, not suppressed (by a
        // configuration too), after its configuration's values.
        Some(cadrs_core::rebuild::build(&el.active_features()))
    }

    /// The parts `element`'s features build, as a rebuild makes them.
    pub fn parts(&self, element: ElementId) -> Vec<Part> {
        self.build(element)
            .map(|b| b.parts.clone())
            .unwrap_or_default()
    }

    /// Feature `id`'s rebuild error in `element`, if it has one.
    pub fn error(&self, element: ElementId, id: FeatureId) -> Option<String> {
        self.build(element)?
            .errors
            .iter()
            .find(|(f, _)| *f == id)
            .map(|(_, e)| e.to_string())
    }
}

/// A body's volume, faces and extent: what a history's result is compared by with the saved
/// body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The solids' volume (mm³), or (`sheet`) the sheets' area (mm²).
    pub volume: f64,
    /// No solid, only sheets: `volume` is their area.
    pub sheet: bool,
    /// The mesh's area (mm²): what a sheet and a closed shell are compared by.
    pub area: f64,
    /// The solids' faces, together.
    pub faces: usize,
    /// min x, y, z, max x, y, z (mm).
    pub bbox: [f64; 6],
}

impl Shape {
    pub fn of(parts: &[Part]) -> Option<Self> {
        let solids: Vec<&Part> = parts
            .iter()
            .filter(|p| p.kind == cadrs_core::parts::PartKind::Solid && p.solid.volume() > 0.0)
            .collect();
        if solids.is_empty() {
            return Self::of_sheets(parts);
        }
        let volume = solids
            .iter()
            .map(|p| {
                // (the exact volume, unless its integration gave none: then the mesh's)
                p.mass
                    .as_ref()
                    .map(|m| m.volume)
                    .filter(|&v| v > 0.0)
                    .unwrap_or_else(|| p.solid.volume())
            })
            .sum();
        let mut bbox = [
            f64::INFINITY,
            f64::INFINITY,
            f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
        ];
        for p in &solids {
            let Some((lo, hi)) = p.solid.bounds() else {
                continue;
            };
            for k in 0..3 {
                bbox[k] = bbox[k].min(lo[k]);
                bbox[k + 3] = bbox[k + 3].max(hi[k]);
            }
        }
        let faces = solids.iter().map(|p| p.solid.faces.len()).sum();
        let area = Self::of_sheets(parts).map_or(0.0, |s| s.area);
        Some(Self {
            volume,
            sheet: false,
            area,
            faces,
            bbox,
        })
    }

    /// Sheets alone (no solid): their mesh's area, faces and extent.
    fn of_sheets(parts: &[Part]) -> Option<Self> {
        let tris = triangles(parts);
        if tris.is_empty() {
            return None;
        }
        let area = tris
            .iter()
            .map(|[a, b, c]| {
                let n = cross(sub(*b, *a), sub(*c, *a));
                0.5 * dot(n, n).sqrt()
            })
            .sum();
        let mut bbox = [
            f64::INFINITY,
            f64::INFINITY,
            f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
            -f64::INFINITY,
        ];
        for t in &tris {
            for p in t {
                for k in 0..3 {
                    bbox[k] = bbox[k].min(p[k]);
                    bbox[k + 3] = bbox[k + 3].max(p[k]);
                }
            }
        }
        Some(Self {
            volume: area,
            sheet: true,
            area,
            faces: parts.iter().map(|p| p.solid.faces.len()).sum(),
            bbox,
        })
    }

    fn dv_db(&self, other: &Shape) -> (f64, f64) {
        // (a sheet against anything: by area)
        let (a, b) = if self.sheet || other.sheet {
            (self.area, other.area)
        } else {
            (self.volume, other.volume)
        };
        let dv = (a - b).abs() / a.abs().max(1e-9);
        let db = self
            .bbox
            .iter()
            .zip(&other.bbox)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        (dv, db)
    }

    /// Whether `other` is the same shape: as many faces, volume within 0.1 % and extent within
    /// 0.05 mm (the display mesh the extent comes from sags on curved faces).
    pub fn matches(&self, other: &Shape) -> bool {
        let (dv, db) = self.dv_db(other);
        dv < 1e-3 && db < 0.05 && self.faces == other.faces
    }

    /// Whether `other` is the same shape with its faces split otherwise: the same extent and the
    /// volume within a millionth (a feature left out, however small, changes it more).
    pub fn same_but_faces(&self, other: &Shape) -> bool {
        let (dv, db) = self.dv_db(other);
        dv < 1e-6 && db < 0.05
    }

    /// Whether `other` is the same design built another way: the same extent, and as many faces
    /// with the volume within 0.5 %, or the volume within a millionth whatever the faces.
    pub fn close(&self, other: &Shape) -> bool {
        let (dv, db) = self.dv_db(other);
        db < 0.05 && ((dv < 5e-3 && self.faces == other.faces) || dv < 1e-6)
    }
}

/// What became of one of the file's features.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// Built as a cadrs feature.
    Built,
    /// Built, with something of it left out (said why).
    Partial(String),
    /// Not imported (said why: the kind cadmpeg gave it, or what's missing).
    Skipped(String),
}

/// One of the file's features and what became of it.
#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    /// The CADIR operation's kind ("sketch", "extrude", "unresolved", …).
    pub kind: String,
    pub outcome: Outcome,
}

/// How an import went.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub file_name: String,
    /// cadmpeg's name for the format ("sldprt", "f3d", …).
    pub format: String,
    pub rows: Vec<Row>,
    /// The saved body (cadmpeg's geometry).
    pub exact: Option<Shape>,
    /// What the history builds.
    pub replayed: Option<Shape>,
    pub notes: Vec<String>,
}

impl Report {
    /// Whether the history builds the saved body.
    pub fn matches(&self) -> bool {
        matches!((self.exact, self.replayed), (Some(a), Some(b)) if a.matches(&b) || a.same_but_faces(&b))
    }

    pub fn count(&self, f: impl Fn(&Outcome) -> bool) -> usize {
        self.rows.iter().filter(|r| f(&r.outcome)).count()
    }

    /// The report as text, for a console.
    pub fn text(&self) -> String {
        let mut s = format!("{} ({})\n", self.file_name, self.format);
        for r in &self.rows {
            let o = match &r.outcome {
                Outcome::Built => "built".to_string(),
                Outcome::Partial(w) => format!("partly: {w}"),
                Outcome::Skipped(w) => format!("not imported: {w}"),
            };
            s += &format!("  {:<28} {:<12} {o}\n", r.name, r.kind);
        }
        for n in &self.notes {
            s += &format!("  note: {n}\n");
        }
        let shape = |x: &Option<Shape>| match x {
            Some(x) if x.sheet => format!("sheets of {:.3} mm², {} faces", x.volume, x.faces),
            Some(x) => format!("{:.3} mm³, {} faces", x.volume, x.faces),
            None => "none".into(),
        };
        s += &format!(
            "  {} of {} features built ({} partly); saved body {}; history {}; {}\n",
            self.count(|o| matches!(o, Outcome::Built)),
            self.rows.len(),
            self.count(|o| matches!(o, Outcome::Partial(_))),
            shape(&self.exact),
            shape(&self.replayed),
            if self.matches() {
                "the history builds the part"
            } else if self.exact.is_none() && self.replayed.is_none() {
                "no body saved or built"
            } else {
                "the history does not build the part"
            }
        );
        s
    }
}

/// An imported document: a Part Studio with the saved body, and one with the history.
pub struct Imported {
    pub doc: Document,
    pub report: Report,
}

/// Whether a format models +Y up.
fn y_up(format: &str) -> bool {
    matches!(
        format,
        "sldprt" | "f3d" | "inventor" | "solidedge" | "alibre"
    )
}

/// Imports the file `bytes` (named `file_name`) with its design history.
pub fn import(file_name: &str, bytes: &[u8]) -> Result<Imported, String> {
    let d = cadrs_cadmpeg::to_design(file_name, bytes)?;
    let ir: Value =
        serde_json::from_slice(&d.cadir).map_err(|e| format!("{file_name}: CADIR: {e}"))?;
    let stem = stem_of(file_name);
    let mut s = Studio::new(Document::empty(stem.clone()));
    let mut report = Report {
        file_name: file_name.to_string(),
        format: d.format.clone(),
        ..Default::default()
    };
    let up = y_up(&d.format);
    let mut saved_tris: Vec<[Vec3; 3]> = Vec::new();

    // The saved body, in a Part Studio of its own.
    if !d.step.is_empty() {
        let el = ElementId::new();
        run(
            &mut s,
            &AddElement {
                id: el,
                kind: NewElementKind::PartStudio,
                name: Some(stem.clone()),
                after: None,
            },
        )?;
        let id = FeatureId::new();
        run(
            &mut s,
            &AddImport {
                element: el,
                feature: id,
                file_name: format!("{stem}.step"),
                bytes: Arc::new(d.step.clone()),
                y_axis_up: up,
                units: None,
            },
        )?;
        run(
            &mut s,
            &RenameFeature {
                element: el,
                feature: id,
                name: "Saved body".into(),
            },
        )?;
        report.exact = Shape::of(&s.parts(el));
        saved_tris = triangles(&s.parts(el));
        if let Some(e) = s.error(el, id) {
            report.notes.push(format!("the saved body: {e}"));
        }
    }

    // The history.
    let el = ElementId::new();
    run(
        &mut s,
        &AddElement {
            id: el,
            kind: NewElementKind::PartStudio,
            name: Some(format!("{stem} (history)")),
            after: None,
        },
    )?;
    let mut b = Builder::new(&mut s, el, &ir, up);
    b.saved_step = &d.step;
    b.saved_tris = saved_tris;
    b.exact = report.exact;
    b.archive = bytes;
    b.run(&mut report);
    report.replayed = Shape::of(&s.parts(el));
    Ok(Imported { doc: s.doc, report })
}

fn run(s: &mut Studio, c: &dyn Command) -> Result<(), String> {
    s.run(c).map_err(|e| e.to_string())
}

/// A file name without its folders and extension.
fn stem_of(file_name: &str) -> String {
    let leaf = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    std::path::Path::new(leaf)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported part")
        .to_string()
}

// Geometry ---------------------------------------------------------------------------------

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn add_scaled(a: Vec3, b: Vec3, k: f64) -> Vec3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// A sketch's frame in cadrs's model space: its origin and in-plane axes.
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: Vec3,
    x: Vec3,
    y: Vec3,
}

impl Frame {
    fn normal(&self) -> Vec3 {
        cross(self.x, self.y)
    }
    fn world(&self, u: f64, v: f64) -> Vec3 {
        add_scaled(add_scaled(self.origin, self.x, u), self.y, v)
    }
}

/// A polynomial B-spline (degree 1 to 3, `knots` of length `pts.len() + deg + 1`, clamped or
/// not, a periodic one written out) as cubic Bézier pieces: each knot in its domain inserted up
/// to the degree (Boehm), each span then a Bézier, raised to cubic.
fn bezier_pieces(deg: usize, knots: &[f64], pts: &[Vec2]) -> Option<Vec<[Vec2; 4]>> {
    let n = pts.len();
    if !(1..=3).contains(&deg) || n <= deg || knots.len() != n + deg + 1 {
        return None;
    }
    if knots.windows(2).any(|w| w[1] < w[0]) {
        return None;
    }
    let (a, b) = (knots[deg], knots[n]);
    let eps = 1e-12 * (b - a).abs().max(1.0);
    let mut t = knots.to_vec();
    let mut c = pts.to_vec();
    let mut distinct: Vec<f64> = Vec::new();
    for &u in &knots[deg..=n] {
        if distinct.last().is_none_or(|&l| (u - l).abs() > eps) {
            distinct.push(u);
        }
    }
    for &u in &distinct {
        let m = t.iter().filter(|&&x| (x - u).abs() <= eps).count();
        for _ in m..deg {
            // the span holding u: t[k] <= u < t[k+1]
            // (at the domain's end, the span before it: t[k] < u <= t[k+1])
            let last = c.len() - 1;
            let k = (0..t.len() - 1)
                .rev()
                .find(|&k| k <= last && t[k] <= u + eps && u + eps < t[k + 1])
                .or_else(|| {
                    (0..t.len() - 1)
                        .rev()
                        .find(|&k| k <= last && t[k] < u - eps && u <= t[k + 1] + eps)
                })?;
            if k < deg {
                return None;
            }
            let mut q = Vec::with_capacity(deg);
            for i in k + 1 - deg..=k {
                let d = t[i + deg] - t[i];
                let al = if d.abs() < eps { 0.0 } else { (u - t[i]) / d };
                q.push(Vec2::new(
                    (1.0 - al) * c[i - 1].x + al * c[i].x,
                    (1.0 - al) * c[i - 1].y + al * c[i].y,
                ));
            }
            let mut nc = c[..=k - deg].to_vec();
            nc.extend(q);
            nc.extend_from_slice(&c[k..]);
            c = nc;
            t.insert(k + 1, u);
        }
    }
    let lerp = |p: Vec2, q: Vec2, s: f64| Vec2::new(p.x + (q.x - p.x) * s, p.y + (q.y - p.y) * s);
    let mut out = Vec::new();
    for j in deg..t.len() - deg - 1 {
        if t[j] + eps < a || t[j + 1] > b + eps || t[j + 1] - t[j] <= eps {
            continue;
        }
        let s = &c[j - deg..=j];
        out.push(match deg {
            1 => [
                s[0],
                lerp(s[0], s[1], 1.0 / 3.0),
                lerp(s[0], s[1], 2.0 / 3.0),
                s[1],
            ],
            2 => [
                s[0],
                lerp(s[0], s[1], 2.0 / 3.0),
                lerp(s[2], s[1], 2.0 / 3.0),
                s[2],
            ],
            _ => [s[0], s[1], s[2], s[3]],
        });
    }
    Some(out)
}

/// The triangles of `parts`' meshes.
fn triangles(parts: &[Part]) -> Vec<[Vec3; 3]> {
    parts
        .iter()
        .flat_map(|p| {
            let s = &p.solid;
            s.indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    [
                        s.positions[t[0] as usize],
                        s.positions[t[1] as usize],
                        s.positions[t[2] as usize],
                    ]
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

pub(crate) fn point_triangle_distance(p: Vec3, t: &[Vec3; 3]) -> f64 {
    let [a, b, c] = *t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    let closest = |q: Vec3| norm3(sub(p, q));
    if d1 <= 0.0 && d2 <= 0.0 {
        return closest(a);
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return closest(b);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return closest(add(a, scale3(ab, v)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return closest(c);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return closest(add(a, scale3(ac, w)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return closest(add(b, scale3(sub(c, b), w)));
    }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    closest(add(a, add(scale3(ab, v), scale3(ac, w))))
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn norm3(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

fn fmt_num(x: f64) -> String {
    let r = (x * 1e9).round() / 1e9;
    let s = format!("{r}");
    if s == "-0" { "0".into() } else { s }
}

// The builder ------------------------------------------------------------------------------

/// A sketch drawn in cadrs: its feature, plane, frame and each CADIR entity's curve.
struct Drawn {
    feature: FeatureId,
    curves: HashMap<String, CurveId>,
}

struct Builder<'a> {
    s: &'a mut Studio,
    el: ElementId,
    up: bool,
    /// mm per CADIR length unit.
    scale: f64,
    features: Vec<&'a Value>,
    sketches: HashMap<&'a str, &'a Value>,
    /// Each sketch's entities.
    entities: HashMap<&'a str, Vec<&'a Value>>,
    /// Each parameter's value (in CADIR units: lengths in its length unit, angles in radians).
    params: HashMap<&'a str, f64>,
    drawn: HashMap<String, Drawn>,
    /// Each built CADIR feature's cadrs feature.
    built: HashMap<String, FeatureId>,
    /// FreeCAD's objects (CADIR's native layer), by id.
    native: HashMap<&'a str, fcstd::NativeObject<'a>>,
    /// Each native sketch object's CADIR sketch.
    native_sketches: HashMap<&'a str, &'a str>,
    /// Fusion's parameter scopes (CADIR's native layer).
    f3d: f3d::Scopes<'a>,
    /// The cadrs features added, in order.
    order: Vec<FeatureId>,
    /// The saved body (STEP), for a stored shape that is the part's only body.
    saved_step: &'a [u8],
    /// The CADIR document.
    ir: &'a Value,
    /// The saved body's shape, to choose among readings of what the records don't settle.
    exact: Option<Shape>,
    /// The file itself (a FreeCAD archive's stored shapes are read from it).
    archive: &'a [u8],
    /// The bodies tessellated into meshes (none in cadrs, nor in the saved body) until a
    /// conversion makes them solids.
    meshed: Vec<cadrs_core::ids::PartId>,
    /// The saved body's triangles, to find the edges a feature rounded off it.
    saved_tris: Vec<[Vec3; 3]>,
    /// Each cadrs feature's component (CADIR's `component` of the feature it was built for).
    component_of: HashMap<FeatureId, String>,
    /// The occurrences: their component and transform (3 rows of rotation and translation).
    occurrences: Vec<(&'a str, &'a Value)>,
}

fn s<'v>(v: &'v Value, path: &[&str]) -> Option<&'v Value> {
    let mut v = v;
    for k in path {
        v = v.get(*k)?;
    }
    Some(v)
}
fn st<'v>(v: &'v Value, path: &[&str]) -> Option<&'v str> {
    s(v, path)?.as_str()
}
fn num(v: &Value, path: &[&str]) -> Option<f64> {
    s(v, path)?.as_f64()
}
fn arr<'v>(v: &'v Value, path: &[&str]) -> &'v [Value] {
    s(v, path)
        .and_then(|x| x.as_array())
        .map_or(&[], |a| a.as_slice())
}

impl<'a> Builder<'a> {
    fn new(s: &'a mut Studio, el: ElementId, ir: &'a Value, up: bool) -> Self {
        let scale = match st(ir, &["units", "length"]) {
            Some("meter") => 1000.0,
            Some("centimeter") => 10.0,
            Some("inch") => 25.4,
            Some("foot") => 304.8,
            _ => 1.0,
        };
        let design = s_or_null(ir, "design");
        let mut by_feature = HashMap::new();
        for f in arr(design, &["features"]) {
            if let Some(id) = st(f, &["id"]) {
                by_feature.insert(id, f);
            }
        }
        let mut sketches = HashMap::new();
        for k in arr(design, &["sketches"]) {
            if let Some(id) = st(k, &["id"]) {
                sketches.insert(id, k);
            }
        }
        let mut entities: HashMap<&str, Vec<&Value>> = HashMap::new();
        for e in arr(design, &["sketch_entities"]) {
            if let Some(k) = st(e, &["sketch"]) {
                entities.entry(k).or_default().push(e);
            }
        }
        let mut params = HashMap::new();
        for p in arr(design, &["parameters"]) {
            if let (Some(id), Some(v)) = (st(p, &["id"]), num(p, &["value", "value"])) {
                params.insert(id, v);
            }
        }
        // The history's order: the ordered containers' members, depth first; then the features
        // no container lists, in the arena's order.
        let containers: HashMap<&str, &Value> = arr(design, &["containers"])
            .iter()
            .filter_map(|c| Some((st(c, &["value", "id"])?, c)))
            .collect();
        let mut order: Vec<&str> = Vec::new();
        fn walk<'v>(
            c: &'v Value,
            containers: &HashMap<&str, &'v Value>,
            out: &mut Vec<&'v str>,
            depth: usize,
        ) {
            if depth > 64 {
                return;
            }
            for m in arr(c, &["value", "members"]) {
                match (st(m, &["kind"]), st(m, &["value"])) {
                    (Some("feature"), Some(id)) => out.push(id),
                    (Some("container"), Some(id)) => {
                        if let Some(c) = containers.get(id) {
                            walk(c, containers, out, depth + 1);
                        }
                    }
                    _ => {}
                }
            }
        }
        let roots: Vec<&str> = arr(design, &["scopes"])
            .iter()
            .flat_map(|sc| arr(sc, &["roots"]).iter().filter_map(|r| r.as_str()))
            .collect();
        for r in &roots {
            if let Some(c) = containers.get(r)
                && st(c, &["kind"]) == Some("ordered")
            {
                walk(c, &containers, &mut order, 0);
            }
        }
        let mut features: Vec<&Value> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in order {
            if let Some(f) = by_feature.get(id)
                && seen.insert(id)
            {
                features.push(f);
            }
        }
        for f in arr(design, &["features"]) {
            if let Some(id) = st(f, &["id"])
                && seen.insert(id)
            {
                features.push(f);
            }
        }
        // (FreeCAD's objects outside a body come in the file's order: each after the objects it
        // depends on)
        let features = fcstd::dependency_order(ir, features);
        // (a sketch feature's native object, for the features that name it natively)
        let mut native_sketches = HashMap::new();
        for f in arr(design, &["features"]) {
            if st(f, &["definition", "operation", "kind"]) == Some("sketch")
                && let (Some(n), Some(k)) = (
                    st(f, &["native_ref"]),
                    st(f, &["definition", "operation", "value"]),
                )
            {
                native_sketches.insert(n, k);
            }
        }
        Self {
            s,
            el,
            up,
            scale,
            features,
            sketches,
            entities,
            params,
            drawn: HashMap::new(),
            built: HashMap::new(),
            native: fcstd::objects(ir),
            native_sketches,
            f3d: f3d::scopes(ir),
            order: Vec::new(),
            saved_step: &[],
            saved_tris: Vec::new(),
            ir,
            exact: None,
            archive: &[],
            meshed: Vec::new(),
            component_of: HashMap::new(),
            occurrences: arr(ir, &["model", "occurrences"])
                .iter()
                .filter_map(|o| Some((st(o, &["prototype"])?, o.get("transform")?)))
                .collect(),
        }
    }

    /// A CADIR point (its units, its axes) in cadrs's model space.
    fn point(&self, p: &Value) -> Option<Vec3> {
        let (x, y, z) = (num(p, &["x"])?, num(p, &["y"])?, num(p, &["z"])?);
        let k = self.scale;
        Some(if self.up {
            [x * k, -z * k, y * k]
        } else {
            [x * k, y * k, z * k]
        })
    }

    /// A CADIR direction in cadrs's model space.
    fn dir(&self, p: &Value) -> Option<Vec3> {
        let (x, y, z) = (num(p, &["x"])?, num(p, &["y"])?, num(p, &["z"])?);
        Some(if self.up { [x, -z, y] } else { [x, y, z] })
    }

    fn run(&mut self, report: &mut Report) {
        self.run_features(report);
        // (where the parts already are the saved body, its occurrences hold them in place)
        let now = Shape::of(&self.s.parts(self.el));
        let in_place = report
            .exact
            .zip(now)
            .is_some_and(|(e, g)| e.matches(&g) || e.same_but_faces(&g));
        if in_place {
            if !self.occurrences.is_empty() {
                report.notes.push(
                    "the components' occurrence placements left out: the saved body has their bodies in place"
                        .into(),
                );
            }
        } else {
            self.place_occurrences(report);
        }
    }

    /// The parts the features of component `c` made.
    fn parts_of(&self, c: &str) -> Vec<cadrs_core::ids::PartId> {
        self.s
            .parts(self.el)
            .iter()
            .map(|p| p.id)
            .filter(|p| self.component_of.get(&p.feature).is_some_and(|x| x == c))
            .collect()
    }

    /// A translation (mm, cadrs's axes) of `t`'s 3×4 transform, when it doesn't rotate.
    fn translation(&self, t: &Value) -> Option<Vec3> {
        let rows: Vec<Vec<f64>> = t
            .as_array()?
            .iter()
            .map(|r| {
                r.as_array()
                    .map(|r| r.iter().filter_map(|x| x.as_f64()).collect())
                    .unwrap_or_default()
            })
            .collect();
        if rows.len() != 3 || rows.iter().any(|r| r.len() != 4) {
            return None;
        }
        let identity =
            (0..3).all(|i| (0..3).all(|j| (rows[i][j] - f64::from(u8::from(i == j))).abs() < 1e-9));
        if !identity {
            return None;
        }
        self.point(&serde_json::json!({"x": rows[0][3], "y": rows[1][3], "z": rows[2][3]}))
    }

    /// Each component's bodies placed as its occurrences place it: moved by the first one's
    /// translation, copied for each further one (Fusion's components, made in their own space).
    fn place_occurrences(&mut self, report: &mut Report) {
        use cadrs_core::transform::{TransformFeature, TransformType};
        let mut by_component: Vec<(&str, Vec<&Value>)> = Vec::new();
        for (c, t) in &self.occurrences {
            match by_component.iter_mut().find(|(x, _)| x == c) {
                Some((_, v)) => v.push(*t),
                None => by_component.push((*c, vec![*t])),
            }
        }
        for (c, ts) in by_component {
            let parts = self.parts_of(c);
            if parts.is_empty() {
                continue;
            }
            let Some(moves) = ts
                .iter()
                .map(|t| self.translation(t))
                .collect::<Option<Vec<Vec3>>>()
            else {
                report.rows.push(Row {
                    name: "(component placement)".into(),
                    kind: "occurrence".into(),
                    outcome: Outcome::Skipped("a rotated occurrence is not imported yet".into()),
                });
                continue;
            };
            let first = moves[0];
            let step =
                |d: Vec3, copy: bool, parts: Vec<cadrs_core::ids::PartId>| TransformFeature {
                    transform_type: TransformType::TranslateXyz,
                    parts,
                    copy,
                    dx: d[0],
                    dx_expr: format!("{} mm", fmt_num(d[0])),
                    dy: d[1],
                    dy_expr: format!("{} mm", fmt_num(d[1])),
                    dz: d[2],
                    dz_expr: format!("{} mm", fmt_num(d[2])),
                    ..TransformFeature::default()
                };
            let mut rows = Vec::new();
            if first.iter().any(|v| v.abs() > 1e-9) {
                rows.push(step(first, false, parts.clone()));
            }
            for m in &moves[1..] {
                rows.push(step(sub(*m, first), true, parts.clone()));
            }
            for (k, t) in rows.into_iter().enumerate() {
                let id = FeatureId::new();
                let name = format!("Occurrence {}", k + 1);
                if run(
                    self.s,
                    &AddFeature {
                        element: self.el,
                        feature: id,
                        base_name: "Transform".into(),
                        kind: FeatureKind::Transform(t),
                    },
                )
                .is_ok()
                {
                    self.rename(id, &name);
                    let outcome = self.outcome(id, None);
                    report.rows.push(Row {
                        name,
                        kind: "occurrence".into(),
                        outcome,
                    });
                }
            }
        }
    }

    /// Fusion's copy of bodies into a component (Copy/Paste, a Base Feature): the bodies the
    /// other components' features made, copied in place, now this feature's component's.
    fn insert_bodies(&mut self, f: &Value, name: &str) -> Result<Outcome, String> {
        use cadrs_core::transform::{TransformFeature, TransformType};
        let here = st(f, &["component"]).ok_or("its component is not named")?;
        // (the copies keep their bodies' place in the assembly: each source component's copied
        // as one of its own features, so its placement moves them with it)
        let mut by_source: Vec<(String, Vec<cadrs_core::ids::PartId>)> = Vec::new();
        for p in self.s.parts(self.el) {
            let Some(c) = self.component_of.get(&p.feature).filter(|c| *c != here) else {
                continue;
            };
            match by_source.iter_mut().find(|(x, _)| x == c) {
                Some((_, v)) => v.push(p.id),
                None => by_source.push((c.clone(), vec![p.id])),
            }
        }
        if by_source.is_empty() {
            return Err("no bodies to copy".into());
        }
        let mut last = None;
        for (c, parts) in by_source {
            let x = TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts,
                copy: true,
                dx_expr: "0 mm".into(),
                dy_expr: "0 mm".into(),
                dz_expr: "0 mm".into(),
                ..TransformFeature::default()
            };
            let id = self.add(f, name, "Transform", FeatureKind::Transform(x))?;
            self.component_of.insert(id, c);
            last = Some(id);
        }
        Ok(self.outcome(
            last.expect("one copy at least"),
            Some("the bodies of the other components taken as those it copies".into()),
        ))
    }

    fn run_features(&mut self, report: &mut Report) {
        let features = self.features.clone();
        for f in features {
            let name = st(f, &["name"]).unwrap_or("").to_string();
            let op = s(f, &["definition", "operation"]).unwrap_or(&Value::Null);
            let kind = st(op, &["kind"]).unwrap_or("?").to_string();
            let suppressed = s(f, &["suppressed", "value"]).and_then(|v| v.as_bool()) == Some(true);
            // (a Fusion feature after the timeline marker: not in the saved state)
            let rolled_back = st(f, &["native_ref"])
                .and_then(|n| self.f3d.by_id.get(n))
                .and_then(|sc| s(sc, &["tail_flags", "rolled_back"]))
                .and_then(|b| b.as_bool())
                == Some(true);
            let outcome = if suppressed {
                Outcome::Skipped("suppressed".into())
            } else if rolled_back {
                Outcome::Skipped("rolled back (after the timeline marker)".into())
            } else {
                match self.feature(f, &name, &kind, op) {
                    Ok(o) => o,
                    Err(e) => Outcome::Skipped(e),
                }
            };
            report.rows.push(Row {
                name,
                kind,
                outcome,
            });
        }
    }

    fn feature(
        &mut self,
        f: &Value,
        name: &str,
        kind: &str,
        op: &Value,
    ) -> Result<Outcome, String> {
        let v = s(op, &["value"]).unwrap_or(&Value::Null);
        match kind {
            "sketch" => {
                let id = v.as_str().ok_or("its sketch is not named")?;
                self.sketch(id, name)
            }
            "datum" => self.datum(f, name, v),
            "extrude" => self.extrude(f, name, v),
            "revolve" => self.revolve(f, name, v),
            "pattern" => self.pattern(f, name, v),
            "stored" => self.stored(f, name),
            // (a component begun: its features follow, placed by its occurrence)
            "native" if st(v, &["kind"]) == Some("f3d:NewComponent") => Ok(Outcome::Partial(
                "a component begun: its features follow, placed by its occurrence".into(),
            )),
            // (Fusion records cadmpeg leaves untyped, read from the record itself)
            "native"
                if matches!(st(v, &["kind"]), Some("f3d:Extrude" | "f3d:MeshTessellate"))
                    && st(f, &["native_ref"]).is_some_and(|n| self.f3d.by_id.contains_key(n)) =>
            {
                let n = st(f, &["native_ref"]).unwrap_or_default().to_string();
                self.f3d(f, name, &n)
            }
            // (a surface's normals turned: nothing changes in cadrs' geometry)
            "native" if st(v, &["kind"]) == Some("f3d:reverse_shape") => Ok(Outcome::Partial(
                "it turns a surface's normals, which changes nothing in cadrs".into(),
            )),
            "native" if st(v, &["kind"]) == Some("f3d:insert_bodies") => {
                self.insert_bodies(f, name)
            }
            "native" => Err(format!(
                "{} (not typed by cadmpeg)",
                st(v, &["kind"]).unwrap_or("a native feature")
            )),
            "unresolved" => match st(f, &["native_ref"]) {
                Some(n) if n.starts_with("fcstd:native:object#") => {
                    let n = n.to_string();
                    self.fcstd(f, name, &n)
                }
                Some(n) if n.starts_with("f3d:") && n.contains(":design-parameter-scope#") => {
                    let n = n.to_string();
                    self.f3d(f, name, &n)
                }
                _ => Err("not typed by cadmpeg".into()),
            },
            k => Err(format!("{k} is not imported yet")),
        }
    }

    // Sketches -------------------------------------------------------------------------------

    /// The plane a sketch in `frame` is drawn on: a default plane through it, else a fixed
    /// plane feature (named after the sketch).
    fn plane_for(&mut self, frame: &Frame, name: &str) -> Result<PlaneRef, String> {
        let n = frame.normal();
        if let Some(d) = PlaneRef::ALL.into_iter().find(|p| {
            let pn = p.frame().normal();
            dot(pn, n).abs() > 1.0 - 1e-9 && dot(frame.origin, pn).abs() < 1e-6
        }) {
            return Ok(d);
        }
        let id = FeatureId::new();
        run(
            self.s,
            &AddFeature {
                element: self.el,
                feature: id,
                base_name: "Plane".into(),
                kind: FeatureKind::Plane(PlaneFeature {
                    kind: PlaneType::Fixed,
                    fixed: Some(PlaneFrame {
                        origin: frame.origin,
                        u: frame.x,
                        v: frame.y,
                    }),
                    ..PlaneFeature::default()
                }),
            },
        )?;
        self.rename(id, &format!("{name} plane"));
        let b = self.s.build(self.el).ok_or("no rebuild")?;
        let pf = *b.planes.get(&id).ok_or("the plane did not build")?;
        Ok(PlaneRef::Feature(cadrs_sketch::FeaturePlane::new(id.0, pf)))
    }

    fn rename(&mut self, id: FeatureId, name: &str) {
        if !name.is_empty() {
            let _ = self.s.run(&RenameFeature {
                element: self.el,
                feature: id,
                name: name.to_string(),
            });
        }
    }

    fn geometry(&self, sketch: FeatureId) -> Option<Sketch> {
        self.s
            .doc
            .element(self.el)?
            .feature(sketch)?
            .sketch()
            .map(|s| s.geometry.clone())
    }

    fn add_curve(&mut self, sketch: FeatureId, op: SketchOp) -> Result<Option<CurveId>, String> {
        let before: std::collections::HashSet<CurveId> = self
            .geometry(sketch)
            .map(|g| g.curves.keys().collect())
            .unwrap_or_default();
        run(
            self.s,
            &EditSketch {
                element: self.el,
                feature: sketch,
                op,
            },
        )?;
        Ok(self
            .geometry(sketch)
            .and_then(|g| g.curves.keys().find(|c| !before.contains(c))))
    }

    /// Draws CADIR sketch `id` (once).
    fn sketch(&mut self, id: &str, name: &str) -> Result<Outcome, String> {
        if self.drawn.contains_key(id) {
            return Ok(Outcome::Built);
        }
        let sk = *self
            .sketches
            .get(id)
            .ok_or("its sketch is not in the document")?;
        let r = s(sk, &["plane", "resolved"]).ok_or("its plane is not resolved")?;
        let frame = Frame {
            origin: self
                .point(s(r, &["origin"]).ok_or("no plane origin")?)
                .ok_or("bad origin")?,
            x: self
                .dir(s(r, &["x_axis"]).ok_or("no plane axis")?)
                .ok_or("bad axis")?,
            y: self
                .dir(s(r, &["y_axis"]).ok_or("no plane axis")?)
                .ok_or("bad axis")?,
        };
        let name = if name.is_empty() {
            st(sk, &["name"]).unwrap_or("Sketch").to_string()
        } else {
            name.to_string()
        };
        let plane = self.plane_for(&frame, &name)?;
        let feature = FeatureId::new();
        run(
            self.s,
            &AddSketch {
                element: self.el,
                feature,
                plane: Some(plane),
            },
        )?;
        self.rename(feature, &name);
        let pf = plane.frame();
        // A plane facing the other way sees the sketch's counter-clockwise arcs clockwise.
        let mirrored = dot(cross(pf.u, pf.v), frame.normal()) < 0.0;
        let k = self.scale;
        let to2 = |u: f64, v: f64| -> Vec2 {
            let w = sub(frame.world(u * k, v * k), pf.origin);
            Vec2::new(dot(w, pf.u), dot(w, pf.v))
        };
        let uv = |p: &Value| -> Option<Vec2> { Some(to2(num(p, &["u"])?, num(p, &["v"])?)) };
        let mut curves = HashMap::new();
        let mut left = 0usize;
        let entities = self.entities.get(id).cloned().unwrap_or_default();
        for e in entities {
            let eid = st(e, &["id"]).unwrap_or("").to_string();
            let construction = s(e, &["construction"])
                .and_then(|c| c.as_bool())
                .unwrap_or(false);
            let g = s(e, &["definition", "value"]).unwrap_or(&Value::Null);
            if st(e, &["definition", "kind"]) != Some("free") {
                left += 1;
                continue;
            }
            let gv = s(g, &["value"]).unwrap_or(&Value::Null);
            let op = match st(g, &["kind"]) {
                Some("line") => {
                    let (Some(a), Some(b)) =
                        (s(gv, &["start"]).and_then(uv), s(gv, &["end"]).and_then(uv))
                    else {
                        left += 1;
                        continue;
                    };
                    if a.distance(b) < 1e-9 {
                        continue;
                    }
                    SketchOp::AddPolyline {
                        points: vec![a, b],
                        closed: false,
                        construction,
                        label: "Add line",
                    }
                }
                Some("circle") => {
                    let (Some(c), Some(r)) =
                        (s(gv, &["center"]).and_then(uv), num(gv, &["radius"]))
                    else {
                        left += 1;
                        continue;
                    };
                    SketchOp::AddCircle {
                        center: c,
                        radius: r * k,
                        construction,
                    }
                }
                Some("arc") => {
                    let (Some(cu), Some(cv), Some(r), Some(a0), Some(a1)) = (
                        num(gv, &["center", "u"]),
                        num(gv, &["center", "v"]),
                        num(gv, &["radius"]),
                        num(gv, &["start"]),
                        num(gv, &["end"]),
                    ) else {
                        left += 1;
                        continue;
                    };
                    let c = to2(cu, cv);
                    let p0 = to2(cu + r * a0.cos(), cv + r * a0.sin());
                    let p1 = to2(cu + r * a1.cos(), cv + r * a1.sin());
                    if (a1 - a0).abs() >= std::f64::consts::TAU - 1e-9 {
                        SketchOp::AddCircle {
                            center: c,
                            radius: r * k,
                            construction,
                        }
                    } else {
                        let (start, end) = if mirrored { (p1, p0) } else { (p0, p1) };
                        SketchOp::AddArc {
                            center: c,
                            start,
                            end,
                            construction,
                        }
                    }
                }
                Some("point") => {
                    // (a curve's end is its curve's: only a point of its own is drawn)
                    if !arr(e, &["roles"]).is_empty() {
                        continue;
                    }
                    let Some(p) = uv(gv) else {
                        left += 1;
                        continue;
                    };
                    SketchOp::AddPoint { pos: p }
                }
                Some("nurbs") => {
                    let poles = arr(gv, &["poles", "points"]);
                    let deg = num(gv, &["degree"]).unwrap_or(0.0) as usize;
                    let weights_one = poles
                        .iter()
                        .all(|p| num(p, &["weight"]).is_none_or(|w| (w - 1.0).abs() < 1e-12));
                    let pts: Vec<Vec2> = poles
                        .iter()
                        .filter_map(|p| s(p, &["point"]).or(Some(p)).and_then(uv))
                        .collect();
                    let knots: Vec<f64> = arr(gv, &["knots"])
                        .iter()
                        .filter_map(|k| k.as_f64())
                        .collect();
                    // (one cubic Bézier as it is; any polynomial B-spline up to cubic as its
                    // Bézier pieces, an affine map keeping it the same curve)
                    let pieces = if deg == 3 && pts.len() == 4 && knots.is_empty() {
                        Some(vec![[pts[0], pts[1], pts[2], pts[3]]])
                    } else if weights_one && pts.len() == poles.len() {
                        bezier_pieces(deg, &knots, &pts)
                    } else {
                        None
                    };
                    let Some(mut pieces) = pieces.filter(|v| !v.is_empty()) else {
                        left += 1;
                        continue;
                    };
                    let last = pieces.pop().unwrap();
                    for points in pieces {
                        if self
                            .add_curve(
                                feature,
                                SketchOp::AddBezier {
                                    points,
                                    construction,
                                },
                            )
                            .is_err()
                        {
                            left += 1;
                        }
                    }
                    SketchOp::AddBezier {
                        points: last,
                        construction,
                    }
                }
                _ => {
                    left += 1;
                    continue;
                }
            };
            match self.add_curve(feature, op) {
                Ok(Some(c)) => {
                    curves.insert(eid, c);
                }
                Ok(None) => {}
                Err(_) => left += 1,
            }
        }
        self.drawn.insert(id.to_string(), Drawn { feature, curves });
        if let Some(owner) = st(sk, &["owner"]) {
            self.built.insert(owner.to_string(), feature);
        }
        Ok(if left > 0 {
            Outcome::Partial(format!("{left} entities not drawn"))
        } else {
            Outcome::Built
        })
    }

    /// The sketches a profile names, drawn (once): their cadrs features.
    fn profile_sketches(&mut self, v: &Value) -> Result<Vec<FeatureId>, String> {
        let mut out = Vec::new();
        for p in arr(v, &["profile", "picks", "value"]) {
            match (st(p, &["target", "kind"]), st(p, &["target", "value"])) {
                (Some("sketch"), Some(id)) => {
                    let id = id.to_string();
                    self.sketch(&id, "")?;
                    if let Some(d) = self.drawn.get(&id)
                        && !out.contains(&d.feature)
                    {
                        out.push(d.feature);
                    }
                }
                (k, _) => return Err(format!("a profile pick of kind {k:?} is not imported yet")),
            }
        }
        if out.is_empty() {
            return Err("its profile is not read".into());
        }
        Ok(out)
    }

    /// A length or angle as CADIR gives it: a literal, or a parameter's value.
    fn amount(&self, a: &Value) -> Option<f64> {
        match st(a, &["kind"]) {
            Some("parameter") => self.params.get(st(a, &["value"])?).copied(),
            Some("literal") | Some("number") => num(a, &["value"]),
            _ => num(a, &["value", "value"]).or_else(|| a.as_f64()),
        }
    }

    fn boolean(v: &Value) -> BooleanOp {
        match st(v, &["output", "boolean", "op", "kind"]) {
            Some("join") | Some("add") | Some("union") => BooleanOp::Add,
            Some("cut") | Some("subtract") | Some("remove") => BooleanOp::Remove,
            Some("intersect") => BooleanOp::Intersect,
            _ => BooleanOp::New,
        }
    }

    fn add(
        &mut self,
        f: &Value,
        name: &str,
        base: &str,
        kind: FeatureKind,
    ) -> Result<FeatureId, String> {
        let id = FeatureId::new();
        run(
            self.s,
            &AddFeature {
                element: self.el,
                feature: id,
                base_name: base.into(),
                kind,
            },
        )?;
        self.rename(id, name);
        if let Some(fid) = st(f, &["id"]) {
            self.built.insert(fid.to_string(), id);
        }
        self.order.push(id);
        if let Some(c) = st(f, &["component"]) {
            self.component_of.insert(id, c.to_string());
        }
        Ok(id)
    }

    fn error(&self, id: FeatureId) -> Option<String> {
        self.s.error(self.el, id)
    }

    fn outcome(&self, id: FeatureId, partial: Option<String>) -> Outcome {
        match (self.error(id), partial) {
            (Some(e), _) => Outcome::Partial(format!("rebuild error: {e}")),
            (None, Some(p)) => Outcome::Partial(p),
            (None, None) => Outcome::Built,
        }
    }

    // Features -------------------------------------------------------------------------------

    fn datum(&mut self, _f: &Value, _name: &str, v: &Value) -> Result<Outcome, String> {
        let el = s(v, &["element"]).ok_or("no datum element")?;
        match st(el, &["kind"]) {
            // The origin and the default planes and axes are cadrs's own.
            Some(k) if is_principal(el) => Err(format!("the default {k} (cadrs's own)")),
            Some(k) => Err(format!("a datum {k} is not imported yet")),
            None => Err("no datum kind".into()),
        }
    }

    fn extrude(&mut self, f: &Value, name: &str, v: &Value) -> Result<Outcome, String> {
        let sketches = self.profile_sketches(v)?;
        let span = s(v, &["span"]).ok_or("no span")?;
        let mut partial = None;
        let k = self.scale;
        let mut x = ExtrudeFeature {
            sketches,
            op: Self::boolean(v),
            ..ExtrudeFeature::default()
        };
        if st(v, &["direction", "kind"]).is_some_and(|d| d != "profile_normal") {
            partial = Some(format!(
                "its direction ({}) taken as the sketch's normal",
                st(v, &["direction", "kind"]).unwrap_or("")
            ));
        }
        if st(v, &["direction", "reversed"]).is_some()
            || s(v, &["direction", "flip"]).and_then(|b| b.as_bool()) == Some(true)
        {
            x.flip = true;
        }
        match st(span, &["kind"]) {
            Some("between") => {
                if st(span, &["start", "kind"]) != Some("at_origin") {
                    partial = Some("its start offset is not imported yet".into());
                }
                let end = s(span, &["end"]).ok_or("no end")?;
                match st(end, &["kind"]) {
                    Some("amount") => {
                        let d = self
                            .amount(s(end, &["value"]).ok_or("no depth")?)
                            .ok_or("its depth is not read")?
                            * k;
                        x.end = EndType::Blind;
                        x.flip ^= d < 0.0;
                        x.depth = d.abs();
                        x.depth_expr = format!("{} mm", fmt_num(d.abs()));
                    }
                    Some("through_all") => x.end = EndType::ThroughAll,
                    Some(e) => return Err(format!("an end {e} is not imported yet")),
                    None => return Err("no end kind".into()),
                }
            }
            Some("symmetric") => {
                let mut d = self
                    .amount(s(span, &["amount"]).ok_or("no depth")?)
                    .ok_or("its depth is not read")?
                    * k;
                if st(span, &["measure"]) == Some("half") {
                    d *= 2.0;
                }
                x.end = EndType::Blind;
                x.symmetric = true;
                x.depth = d.abs();
                x.depth_expr = format!("{} mm", fmt_num(d.abs()));
            }
            Some(e) => return Err(format!("a span {e} is not imported yet")),
            None => return Err("no span kind".into()),
        }
        let id = self.add(f, name, "Extrude", FeatureKind::Extrude(x.clone()))?;
        // A cut that removes nothing the way it points, or a boss that the saved direction
        // doesn't say: the other way is tried when the first fails to rebuild.
        if self.error(id).is_some() && !x.symmetric {
            let mut y = x.clone();
            y.flip = !y.flip;
            self.set_kind(id, FeatureKind::Extrude(y));
            if self.error(id).is_some() {
                self.set_kind(id, FeatureKind::Extrude(x));
            }
        }
        Ok(self.outcome(id, partial))
    }

    /// A linear pattern of bodies: each direction (its resolved vector, as the default plane
    /// facing that way), count and pitch. The seed bodies a format names natively (Fusion's
    /// operand groups) are taken as the only body there is.
    fn pattern(&mut self, f: &Value, name: &str, v: &Value) -> Result<Outcome, String> {
        use cadrs_core::document::DirectionRef;
        use cadrs_core::pattern::{LinearDirection, PatternFeature, PatternKind, PatternType};
        let seeds_kind = st(v, &["seeds", "kind"]);
        if !matches!(seeds_kind, Some("bodies" | "features")) {
            return Err(format!(
                "a pattern of {} is not imported yet",
                seeds_kind.unwrap_or("?")
            ));
        }
        // (features: the cadrs features of those picked)
        let seed_features: Vec<FeatureId> = arr(v, &["seeds", "features", "picks", "value"])
            .iter()
            .filter_map(|p| st(p, &["target", "value"]))
            .filter_map(|id| self.built.get(id).copied())
            .collect();
        if seeds_kind == Some("features") && seed_features.is_empty() {
            return Err("the features it patterns were not built".into());
        }
        if st(v, &["layout", "kind"]) != Some("linear") {
            return Err(format!(
                "a {} pattern is not imported yet",
                st(v, &["layout", "kind"]).unwrap_or("?")
            ));
        }
        let parts = self.s.parts(self.el);
        // (bodies named natively: the only one there is, else (several) each alone and then all,
        // the set that builds the saved body chosen once the pattern is in)
        let mut seed_sets: Vec<Vec<cadrs_core::ids::PartId>> = Vec::new();
        let seed = match (seeds_kind, parts.as_slice()) {
            (Some("features"), _) => None,
            (_, [seed]) => Some(seed.id),
            (_, many) if many.len() > 1 && many.len() <= 8 && self.exact.is_some() => {
                seed_sets = many.iter().map(|p| vec![p.id]).collect();
                seed_sets.push(many.iter().map(|p| p.id).collect());
                // (else the latest body, as Fusion's selection would have it)
                Some(many[many.len() - 1].id)
            }
            _ => {
                return Err(format!(
                    "its seed bodies are not named ({} bodies)",
                    parts.len()
                ));
            }
        };
        let lay = s(v, &["layout", "value"]).unwrap_or(&Value::Null);
        let dir_of = |b: &Self, d: &Value| -> Option<(DirectionRef, bool)> {
            let r = b.dir(s(d, &["direction", "resolved"])?)?;
            let k = (0..3).find(|&k| r[k].abs() > 1.0 - 1e-9)?;
            let plane = match k {
                0 => PlaneRef::Right,
                1 => PlaneRef::Front,
                _ => PlaneRef::Top,
            };
            let n = plane.frame().normal();
            Some((DirectionRef::PlaneNormal(plane), dot(n, r) < 0.0))
        };
        let run_of = |b: &Self, d: &Value| -> Option<(u32, f64)> {
            let sp = s(d, &["run", "spacing"])?;
            let count = b.amount(s(sp, &["value", "count"])?)? as u32;
            // (a pitch between instances, or the span from the first to the last)
            let pitch = match st(sp, &["kind"])? {
                "pitch" => b.amount(s(sp, &["value", "pitch"])?)?,
                // (a symmetric run's span given per side: the whole is twice it)
                "span" if count > 1 => {
                    let per_side = st(d, &["run", "sides", "kind"]) == Some("symmetric")
                        && st(d, &["run", "sides", "value", "extent"]) == Some("per_side");
                    let span = b.amount(s(sp, &["value", "span"])?)?;
                    (if per_side { 2.0 * span } else { span }) / f64::from(count - 1)
                }
                "span" => 0.0,
                _ => return None,
            } * b.scale;
            Some((count, pitch))
        };
        // (spread both ways from the seed: the count the total, else each side's)
        let centered = |d: &Value| -> (bool, bool) {
            let sym = st(d, &["run", "sides", "kind"]) == Some("symmetric");
            let total = st(d, &["run", "sides", "value", "count"]) != Some("per_side");
            (sym, total)
        };
        let both = |count: u32, d: &Value| -> (u32, bool) {
            match centered(d) {
                (true, true) => (count, true),
                (true, false) => (2 * count - 1, true),
                _ => (count, false),
            }
        };
        let mut first = s(lay, &["first"]).ok_or("its first direction is not read")?;
        let mut second_dir = s(lay, &["second"]);
        // (a first direction of one instance, the pattern all along the second: the second
        // taken as the first)
        if run_of(self, first).is_some_and(|(c, _)| c <= 1)
            && let Some(sd) = second_dir
            && run_of(self, sd).is_some_and(|(c, _)| c > 1)
        {
            first = sd;
            second_dir = None;
        }
        let (dir, flip) = dir_of(self, first).ok_or("its direction is not an axis")?;
        let (count, pitch) = run_of(self, first).ok_or("its spacing is not read")?;
        let (count, centered1) = both(count, first);
        let mut x = PatternFeature {
            kind: PatternKind::Linear,
            pattern_type: if seed.is_some() {
                PatternType::Part
            } else {
                PatternType::Feature
            },
            parts: seed.into_iter().collect(),
            features: seed_features,
            first: LinearDirection {
                direction: Some(dir),
                distance: pitch,
                distance_expr: format!("{} mm", fmt_num(pitch)),
                count,
                flip,
                centered: centered1,
                ..LinearDirection::default()
            },
            ..PatternFeature::default()
        };
        if let Some(second) = second_dir
            && let Some((c2, p2)) = run_of(self, second)
            && c2 > 1
        {
            let (d2, f2) = dir_of(self, second).ok_or("its second direction is not an axis")?;
            let (c2, centered2) = both(c2, second);
            x.second_on = true;
            x.second = LinearDirection {
                direction: Some(d2),
                distance: p2,
                distance_expr: format!("{} mm", fmt_num(p2)),
                count: c2,
                flip: f2,
                centered: centered2,
                ..LinearDirection::default()
            };
        }
        let id = self.add(f, name, "Pattern", FeatureKind::Pattern(x.clone()))?;
        let mut partial = None;
        if !seed_sets.is_empty()
            && let Some(want) = self.exact
        {
            let mut found = false;
            for set in &seed_sets {
                let mut y = x.clone();
                y.parts = set.clone();
                self.set_kind(id, FeatureKind::Pattern(y));
                if Shape::of(&self.s.parts(self.el)).is_some_and(|g| want.matches(&g)) {
                    found = true;
                    break;
                }
            }
            if found {
                partial = Some("the bodies it patterns chosen against the saved body".into());
            } else {
                self.set_kind(id, FeatureKind::Pattern(x));
                partial = Some("the bodies it patterns are not named: the latest taken".into());
            }
        }
        Ok(self.outcome(id, partial))
    }

    /// A shape stored as it is (no history of its own): where it's the part's only feature that
    /// makes a body, the saved body (an Import).
    fn stored(&mut self, f: &Value, name: &str) -> Result<Outcome, String> {
        let n = self
            .features
            .iter()
            .filter(|x| {
                !matches!(
                    st(x, &["definition", "operation", "kind"]),
                    Some("sketch" | "datum" | "spreadsheet" | "place")
                )
            })
            .count();
        if n != 1 || self.saved_step.is_empty() {
            // (a FreeCAD object's own shape, stored beside the document)
            if let Some(obj) = st(f, &["native_ref"]).filter(|o| self.native.contains_key(o)) {
                return self.stored_brp(f, name, obj);
            }
            return Err("a stored shape among other features is not imported yet".into());
        }
        let id = FeatureId::new();
        run(
            self.s,
            &AddImport {
                element: self.el,
                feature: id,
                file_name: format!("{name}.step"),
                bytes: Arc::new(self.saved_step.to_vec()),
                y_axis_up: self.up,
                units: None,
            },
        )?;
        self.rename(id, name);
        if let Some(fid) = st(f, &["id"]) {
            self.built.insert(fid.to_string(), id);
        }
        self.order.push(id);
        Ok(self.outcome(id, Some("a stored shape: the saved body".into())))
    }

    fn set_kind(&mut self, id: FeatureId, kind: FeatureKind) {
        let Some(mut feature) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .cloned()
        else {
            return;
        };
        feature.kind = kind;
        let _ = self.s.run(&cadrs_core::commands::ReplaceFeature {
            element: self.el,
            feature,
            label: "Edit".into(),
        });
    }

    fn revolve(&mut self, f: &Value, name: &str, v: &Value) -> Result<Outcome, String> {
        let sketches = self.profile_sketches(v)?;
        let mut partial = None;
        // Its axis: a sketch line of the profile's, else its resolved line.
        let axis = arr(v, &["axis", "inputs"])
            .iter()
            .find_map(|i| {
                arr(i, &["reference", "value", "picks", "value"])
                    .iter()
                    .find_map(|p| {
                        (st(p, &["target", "kind"]) == Some("sketch_entity"))
                            .then(|| st(p, &["target", "value"]))
                            .flatten()
                    })
            })
            .and_then(|eid| {
                self.drawn.values().find_map(|d| {
                    d.curves.get(eid).map(|&c| AxisRef::SketchCurve {
                        sketch: d.feature,
                        curve: c,
                    })
                })
            });
        let axis = match axis {
            Some(a) => a,
            None => {
                let r = s(v, &["axis", "resolved"]).ok_or("its axis is not read")?;
                let o = self
                    .point(s(r, &["origin"]).ok_or("no axis origin")?)
                    .ok_or("bad axis")?;
                let d = self
                    .dir(s(r, &["direction"]).ok_or("no axis direction")?)
                    .ok_or("bad axis")?;
                // The model's axes through the origin.
                let on_origin = o.iter().all(|c| c.abs() < 1e-6);
                let k = (0..3).find(|&k| d[k].abs() > 1.0 - 1e-9);
                match (on_origin, k) {
                    (true, Some(0)) => AxisRef::Origin(cadrs_core::document::OriginAxis::X),
                    (true, Some(1)) => AxisRef::Origin(cadrs_core::document::OriginAxis::Y),
                    (true, Some(2)) => AxisRef::Origin(cadrs_core::document::OriginAxis::Z),
                    _ => return Err("its axis is not a sketch line or a model axis".into()),
                }
            }
        };
        let span = s(v, &["span"]).ok_or("no span")?;
        let (kind, angle) = match st(span, &["kind"]) {
            Some("full") | Some("full_turn") => (RevolveType::Full, 360.0),
            Some("between") => {
                let end = s(span, &["end"]).ok_or("no end")?;
                let a = self
                    .amount(s(end, &["value"]).ok_or("no angle")?)
                    .ok_or("its angle is not read")?
                    .to_degrees();
                if (a.abs() - 360.0).abs() < 1e-9 {
                    (RevolveType::Full, 360.0)
                } else {
                    (RevolveType::Blind, a)
                }
            }
            Some("symmetric") => {
                partial = Some("symmetric revolve taken one way".into());
                let a = self
                    .amount(s(span, &["amount"]).ok_or("no angle")?)
                    .ok_or("its angle is not read")?
                    .to_degrees();
                (RevolveType::Blind, a)
            }
            Some(e) => return Err(format!("a revolve span {e} is not imported yet")),
            None => return Err("no span kind".into()),
        };
        let x = RevolveFeature {
            sketches,
            op: Self::boolean(v),
            axis: Some(axis),
            kind,
            angle: angle.abs(),
            angle_expr: format!("{} deg", fmt_num(angle.abs())),
            flip: angle < 0.0,
            ..RevolveFeature::default()
        };
        let id = self.add(f, name, "Revolve", FeatureKind::Revolve(x.clone()))?;
        if self.error(id).is_some() && kind != RevolveType::Full {
            let mut y = x.clone();
            y.flip = !y.flip;
            self.set_kind(id, FeatureKind::Revolve(y));
            if self.error(id).is_some() {
                self.set_kind(id, FeatureKind::Revolve(x));
            }
        }
        Ok(self.outcome(id, partial))
    }
}

fn s_or_null<'v>(v: &'v Value, k: &str) -> &'v Value {
    static NULL: Value = Value::Null;
    v.get(k).unwrap_or(&NULL)
}

/// Whether a datum element names only the model's principal entities (its origin, its default
/// planes and axes).
fn is_principal(el: &Value) -> bool {
    let picks: Vec<&Value> = arr(el, &["value"])
        .iter()
        .flat_map(|x| arr(x, &["inputs"]))
        .flat_map(|i| arr(i, &["reference", "value", "picks", "value"]))
        .collect();
    !picks.is_empty()
        && picks
            .iter()
            .all(|p| st(p, &["target", "kind"]) == Some("principal"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_bezier(b: &[Vec2; 4], t: f64) -> Vec2 {
        let m = 1.0 - t;
        let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
        Vec2::new(
            (0..4).map(|i| w[i] * b[i].x).sum(),
            (0..4).map(|i| w[i] * b[i].y).sum(),
        )
    }

    /// A periodic quadratic B-spline (FreeCAD's, written out) becomes four Bézier pieces that
    /// join end to end, each from one edge's middle to the next's.
    #[test]
    fn periodic_quadratic_bspline_as_bezier_pieces() {
        let p = |x: f64, y: f64| Vec2::new(x, y);
        let pts = [
            p(-10., -10.),
            p(10., -10.),
            p(10., 10.),
            p(-10., 10.),
            p(-10., -10.),
            p(10., -10.),
        ];
        let knots = [-2.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let pieces = bezier_pieces(2, &knots, &pts).unwrap();
        assert_eq!(pieces.len(), 4);
        for w in pieces.windows(2) {
            assert!((w[0][3].x - w[1][0].x).abs() < 1e-9 && (w[0][3].y - w[1][0].y).abs() < 1e-9);
        }
        assert!((pieces[0][0].x - 0.0).abs() < 1e-9 && (pieces[0][0].y + 10.0).abs() < 1e-9);
        // (a quadratic piece's middle: a quarter of each end and half its control point)
        let mid = eval_bezier(&pieces[0], 0.5);
        assert!(
            (mid.x - 7.5).abs() < 1e-9 && (mid.y + 7.5).abs() < 1e-9,
            "{mid:?}"
        );
    }

    /// A clamped cubic with one interior knot: two pieces through the same ends.
    #[test]
    fn clamped_cubic_bspline_as_bezier_pieces() {
        let p = |x: f64, y: f64| Vec2::new(x, y);
        let pts = [p(0., 0.), p(1., 2.), p(3., 2.), p(4., 0.), p(6., -1.)];
        let knots = [0.0, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0];
        let pieces = bezier_pieces(3, &knots, &pts).unwrap();
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0][0], pts[0]);
        assert_eq!(pieces[1][3], pts[4]);
    }
}
