//! Evaluates Onshape queries against the cadrs model.
//!
//! A decoded query ([`crate::query`]) says how Onshape found an entity: the operation that made
//! it (`operationId`), what kind of result it was (`queryType`: a `CAP_FACE`, a `SWEPT_FACE`,
//! the `INTERSECT`ion of two faces, …) and, where that is ambiguous, disambiguation data (made
//! from these sketch entities, next to these edges). The same questions can be asked of the
//! cadrs model rebuilt up to the feature that refers to it, since cadrs names faces by the
//! operation and sketch curves that made them and edges by their two faces:
//!
//! - candidates: the faces (or edges) the cadrs feature mapped from `operationId` made, of the
//!   kind the query type says (caps, sides), loosely where cadrs names them differently;
//! - `ORIGINAL_DEPENDENCY`: keep those made from the listed sketch entities;
//! - `TOPOLOGY`, `TRUE_DEPENDENCY`: keep those next to the listed entities (evaluated in turn);
//! - `INTERSECT`: the edges between the faces the operands evaluate to; `MERGE`, `SPLIT`,
//!   `COPY`: what they were derived from.
//!
//! Filters that would leave nothing are ignored, so a partly translatable query still finds
//! its entity when the rest is unambiguous.

use std::collections::{BTreeSet, HashMap, HashSet};

use cadrs_core::document::{EdgeRef, FaceRef, VertexRef};
use cadrs_core::ids::FeatureId;
use cadrs_core::parts::Part;
use cadrs_kernel::naming::{FaceName, FaceOrigin};
use cadrs_sketch::Sketch;

use crate::query::Value;
use crate::refs::{op_feature, region_with, sketch_entities};
use crate::sketch::SketchMap;

/// A face or edge of the model: (part index, face or edge index).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ent {
    Face(usize, usize),
    Edge(usize, usize),
}

/// A Derived feature's source Part Studio as the importer imported it: what its queries are
/// evaluated against (Onshape names geometry of derived parts by the source studio's history).
pub struct SourceCtx {
    pub features: HashMap<String, FeatureId>,
    pub sketches: HashMap<String, (SketchMap, Sketch)>,
    pub parts: Vec<Part>,
    /// The studio's own Derived features' sources (a query in it may reach through them).
    pub derived: DerivedSources,
    /// The studio's cadrs features (a copy's instance is numbered by them).
    pub studio: Vec<cadrs_core::document::Feature>,
}

type Sources = std::sync::Mutex<HashMap<(String, String), std::sync::Arc<SourceCtx>>>;

fn sources() -> &'static Sources {
    static S: std::sync::OnceLock<Sources> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// The imported Part Studio (Onshape document and element ids), if it was imported in this run.
pub fn source(doc: &str, element: &str) -> Option<std::sync::Arc<SourceCtx>> {
    sources()
        .lock()
        .ok()?
        .get(&(doc.to_string(), element.to_string()))
        .cloned()
}

/// Records an imported Part Studio for Derived features that come after it.
pub fn set_source(doc: &str, element: &str, ctx: SourceCtx) {
    if let Ok(mut s) = sources().lock() {
        s.insert(
            (doc.to_string(), element.to_string()),
            std::sync::Arc::new(ctx),
        );
    }
}

/// Onshape part id → (cadrs part, its offset in mm).
pub type PartMap = HashMap<String, (cadrs_core::ids::PartId, [f64; 3])>;

type PartMaps = std::sync::Mutex<HashMap<(String, String), std::sync::Arc<PartMap>>>;

fn part_maps() -> &'static PartMaps {
    static S: std::sync::OnceLock<PartMaps> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// Which cadrs part each Onshape part (by part id) of an imported Part Studio became (the parts
/// matched by volume and box, see the Part Studio's `name_parts`), and how far (mm) the cadrs part
/// sits from Onshape's, if it was imported in this run.
pub fn part_map(doc: &str, element: &str) -> Option<std::sync::Arc<PartMap>> {
    part_maps()
        .lock()
        .ok()?
        .get(&(doc.to_string(), element.to_string()))
        .cloned()
}

/// Records [`part_map`] for an imported Part Studio.
pub fn set_part_map(doc: &str, element: &str, map: PartMap) {
    if let Ok(mut s) = part_maps().lock() {
        s.insert(
            (doc.to_string(), element.to_string()),
            std::sync::Arc::new(map),
        );
    }
}

/// The `<feature>.derived.*.merge.` prefix of the first operation id in `q` that has one.
pub(crate) fn derived_prefix(q: &Value) -> Option<String> {
    match q {
        Value::Str(s) => s
            .find(".derived.*.merge.")
            .map(|i| s[..i + ".derived.*.merge.".len()].to_string()),
        Value::Typed(_, v) => derived_prefix(v),
        Value::Map(m) => m.iter().find_map(|(_, v)| derived_prefix(v)),
        Value::Array(a) => a.iter().find_map(derived_prefix),
        _ => None,
    }
}

/// The prefix Onshape puts on a Derived feature's source operations in `q`, as `q`'s own
/// operation has it: `<derived feature>.merge.` (the source's queries whole, a Derived feature
/// of the source's own after it) or `<derived feature>.derived.*.merge.`; else the first such
/// prefix anywhere in it.
pub(crate) fn source_prefix(q: &Value) -> Option<String> {
    if let Some(op) = q.get("operationId").and_then(Value::as_str) {
        let f = op.split('.').next().unwrap_or(op);
        for p in [format!("{f}.derived.*.merge."), format!("{f}.merge.")] {
            if op.starts_with(&p) {
                return Some(p);
            }
        }
    }
    derived_prefix(q)
}

/// `q` with `prefix` taken off every string that starts with it.
pub(crate) fn strip_prefix(q: &Value, prefix: &str) -> Value {
    match q {
        Value::Str(s) => Value::Str(s.strip_prefix(prefix).unwrap_or(s).to_string()),
        Value::Typed(t, v) => Value::Typed(t.clone(), Box::new(strip_prefix(v, prefix))),
        Value::Map(m) => Value::Map(
            m.iter()
                .map(|(k, v)| (k.clone(), strip_prefix(v, prefix)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(|v| strip_prefix(v, prefix)).collect()),
        other => other.clone(),
    }
}

/// The queries of the three faces a vertex query's vertex is the corner of: a `CAP_VERTEX`'s
/// cap face and the side faces its two sketch curves swept, each wrapped in the copies around it.
fn vertex_faces(q: &Value, depth: usize) -> Option<Vec<Value>> {
    if depth > 8 {
        return None;
    }
    let s = |x: &str| Value::Str(x.into());
    let map = |kv: Vec<(&str, Value)>| {
        Value::Map(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    match q.get("queryType")?.as_str()? {
        "COPY" => {
            let inner = q.get("derivedFrom")?;
            let inner = inner.items().first().unwrap_or(inner);
            let fields = match q {
                Value::Typed(_, v) => v.as_ref(),
                v => v,
            };
            let Value::Map(fields) = fields else {
                return None;
            };
            let faces = vertex_faces(inner, depth + 1)?;
            Some(
                faces
                    .into_iter()
                    .map(|f| {
                        let mut m: Vec<(String, Value)> = fields
                            .iter()
                            .filter(|(k, _)| k != "entityType" && k != "derivedFrom")
                            .cloned()
                            .collect();
                        m.push(("entityType".into(), s("FACE")));
                        m.push(("derivedFrom".into(), f));
                        Value::Map(m)
                    })
                    .collect(),
            )
        }
        "CAP_VERTEX" => {
            let op = q.get("operationId")?.clone();
            let mut originals: Vec<Value> = q
                .get("disambiguationData")
                .map(Value::items)
                .unwrap_or_default()
                .iter()
                .filter(|d| {
                    d.get("disambiguationType").and_then(Value::as_str)
                        == Some("ORIGINAL_DEPENDENCY")
                })
                .flat_map(|d| {
                    d.get("originals")
                        .map(Value::items)
                        .unwrap_or_default()
                        .iter()
                        .cloned()
                })
                .collect();
            if originals.len() != 2 {
                // The INTERSECT of the two curves it was derived from.
                let from = q.get("derivedFrom")?;
                let from = from.items().first().unwrap_or(from);
                originals = from.get("derivedFrom")?.items().to_vec();
            }
            if originals.len() != 2 {
                return None;
            }
            let mut cap = vec![
                ("queryType", s("CAP_FACE")),
                ("entityType", s("FACE")),
                ("operationId", op.clone()),
            ];
            if let Some(start) = q.get("isStart") {
                cap.push(("isStart", start.clone()));
            }
            let mut out = vec![map(cap)];
            for o in originals {
                let dis = map(vec![
                    ("disambiguationType", s("ORIGINAL_DEPENDENCY")),
                    ("originals", Value::Array(vec![o])),
                ]);
                out.push(map(vec![
                    ("queryType", s("SWEPT_FACE")),
                    ("entityType", s("FACE")),
                    ("operationId", op.clone()),
                    ("disambiguationData", Value::Array(vec![dis])),
                ]));
            }
            Some(out)
        }
        _ => None,
    }
}

/// The queries of the two faces either side of an edge query's edge: a `SWEPT_EDGE`'s side
/// faces swept by its two sketch curves, or a `CAP_EDGE`'s cap face and the side face its curve
/// swept.
fn edge_faces(q: &Value) -> Option<Vec<Value>> {
    let s = |x: &str| Value::Str(x.into());
    let map = |kv: Vec<(&str, Value)>| {
        Value::Map(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    let op = q.get("operationId")?.clone();
    let originals: Vec<Value> = q
        .get("disambiguationData")
        .map(Value::items)
        .unwrap_or_default()
        .iter()
        .filter(|d| {
            d.get("disambiguationType").and_then(Value::as_str) == Some("ORIGINAL_DEPENDENCY")
        })
        .flat_map(|d| {
            d.get("originals")
                .map(Value::items)
                .unwrap_or_default()
                .iter()
                .cloned()
        })
        .collect();
    let swept = |o: Value| {
        let dis = map(vec![
            ("disambiguationType", s("ORIGINAL_DEPENDENCY")),
            ("originals", Value::Array(vec![o])),
        ]);
        map(vec![
            ("queryType", s("SWEPT_FACE")),
            ("entityType", s("FACE")),
            ("operationId", op.clone()),
            ("disambiguationData", Value::Array(vec![dis])),
        ])
    };
    match (q.get("queryType")?.as_str()?, &originals[..]) {
        ("SWEPT_EDGE", [a, b]) => Some(vec![swept(a.clone()), swept(b.clone())]),
        ("CAP_EDGE", [a]) => {
            let mut cap = vec![
                ("queryType", s("CAP_FACE")),
                ("entityType", s("FACE")),
                ("operationId", op.clone()),
            ];
            if let Some(start) = q.get("isStart") {
                cap.push(("isStart", start.clone()));
            }
            Some(vec![map(cap), swept(a.clone())])
        }
        _ => None,
    }
}

/// A Derived feature's source, loaded the first time a query needs it (loading another
/// document's studio means importing it).
pub struct LazySource {
    pub root: std::path::PathBuf,
    pub doc: String,
    pub element: String,
    cell: std::sync::OnceLock<Option<std::sync::Arc<SourceCtx>>>,
}

impl LazySource {
    pub fn new(root: std::path::PathBuf, doc: String, element: String) -> Self {
        Self {
            root,
            doc,
            element,
            cell: std::sync::OnceLock::new(),
        }
    }

    pub fn get(&self) -> Option<std::sync::Arc<SourceCtx>> {
        self.cell
            .get_or_init(|| crate::import::load_source(&self.root, &self.doc, &self.element))
            .clone()
    }
}

/// Onshape Derived feature id → the cadrs feature and its source.
pub type DerivedSources = HashMap<String, (FeatureId, std::sync::Arc<LazySource>)>;

/// What queries are evaluated against.
pub struct Model<'a> {
    pub parts: &'a [Part],
    /// Onshape feature id → cadrs feature.
    pub features: &'a HashMap<String, FeatureId>,
    /// Onshape sketch feature id → its id maps and geometry.
    pub sketches: &'a HashMap<String, (SketchMap, Sketch)>,
    /// Per part: each face's edges, each edge's faces (indices), built once (imported meshes
    /// have thousands of faces).
    face_edges: Vec<Vec<Vec<usize>>>,
    edge_faces: Vec<Vec<Vec<usize>>>,
    /// The Part Studio's features, for numbering copies (see [`Model::with_doc`]).
    doc: &'a [cadrs_core::document::Feature],
    /// The studio's Derived features' sources.
    derived: Option<&'a DerivedSources>,
    /// The curve features' curves so far, as polylines (a Projected curve's imprint is found
    /// along it).
    curves: HashMap<FeatureId, Vec<Vec<[f64; 3]>>>,
}

impl<'a> Model<'a> {
    pub fn new(
        parts: &'a [Part],
        features: &'a HashMap<String, FeatureId>,
        sketches: &'a HashMap<String, (SketchMap, Sketch)>,
    ) -> Self {
        let mut face_edges = Vec::with_capacity(parts.len());
        let mut edge_faces = Vec::with_capacity(parts.len());
        for part in parts {
            let s = &part.solid;
            let index: HashMap<FaceName, usize> = s
                .faces
                .iter()
                .enumerate()
                .map(|(i, f)| (f.name, i))
                .collect();
            let mut fe = vec![Vec::new(); s.faces.len()];
            let mut ef = Vec::with_capacity(s.edges.len());
            for (e, edge) in s.edges.iter().enumerate() {
                let faces: Vec<usize> = edge
                    .name
                    .faces
                    .iter()
                    .filter_map(|n| index.get(n).copied())
                    .collect();
                for &f in &faces {
                    fe[f].push(e);
                }
                ef.push(faces);
            }
            face_edges.push(fe);
            edge_faces.push(ef);
        }
        Self {
            parts,
            features,
            sketches,
            face_edges,
            edge_faces,
            doc: &[],
            derived: None,
            curves: HashMap::new(),
        }
    }

    /// With the curve features' curves (polylines).
    pub fn with_curves(mut self, curves: HashMap<FeatureId, Vec<Vec<[f64; 3]>>>) -> Self {
        self.curves = curves;
        self
    }

    /// With the Part Studio's features, so `COPY` queries find the copy Onshape numbered (a
    /// pattern's instances are numbered differently in cadrs).
    pub fn with_doc(mut self, doc: &'a [cadrs_core::document::Feature]) -> Self {
        self.doc = doc;
        self
    }

    /// Resolves queries on derived parts through their sources.
    pub fn with_derived(mut self, derived: &'a DerivedSources) -> Self {
        self.derived = Some(derived);
        self
    }
}

impl Model<'_> {
    fn face_name(&self, e: Ent) -> Option<FaceName> {
        match e {
            Ent::Face(p, f) => Some(self.parts[p].solid.faces[f].name),
            Ent::Edge(..) => None,
        }
    }

    /// A face's name and the names of the faces merged into it (the kernel merges neighbouring
    /// faces on one surface, keeping one name; Onshape's queries can name any of them).
    fn face_names(&self, e: Ent) -> Vec<FaceName> {
        let Ent::Face(p, f) = e else {
            return Vec::new();
        };
        let s = &self.parts[p].solid;
        // (A split piece's too: its face's before the split.)
        let name = s.faces[f].name;
        std::iter::once(name)
            .chain(
                s.face_aliases
                    .iter()
                    .filter(|a| a.face == name || a.face == name.base())
                    .map(|a| a.name),
            )
            .collect()
    }

    /// The persistent hash of an edge's name (what `FaceOrigin::FromEdge` holds).
    fn edge_hash(&self, e: Ent) -> Option<u64> {
        match e {
            Ent::Edge(p, i) => Some(cadrs_kernel::naming::edge_hash(
                &self.parts[p].solid.edges[i].name,
            )),
            Ent::Face(..) => None,
        }
    }

    fn all_faces(&self) -> impl Iterator<Item = Ent> + '_ {
        self.parts
            .iter()
            .enumerate()
            .flat_map(|(p, part)| (0..part.solid.faces.len()).map(move |f| Ent::Face(p, f)))
    }

    fn all_edges(&self) -> impl Iterator<Item = Ent> + '_ {
        self.parts
            .iter()
            .enumerate()
            .flat_map(|(p, part)| (0..part.solid.edges.len()).map(move |e| Ent::Edge(p, e)))
    }

    /// The faces of edge `e`, or the edges of face `f`: what is next to it.
    fn adjacent(&self, e: Ent) -> Vec<Ent> {
        match e {
            Ent::Edge(p, i) => self.edge_faces[p][i]
                .iter()
                .map(|&f| Ent::Face(p, f))
                .collect(),
            Ent::Face(p, i) => self.face_edges[p][i]
                .iter()
                .map(|&e| Ent::Edge(p, e))
                .collect(),
        }
    }

    /// The faces on either side of edge `e`, each once (a free edge's one face).
    fn distinct_faces(&self, e: Ent) -> Vec<Ent> {
        let mut v = self.adjacent(e);
        v.sort();
        v.dedup();
        v
    }

    /// Faces or edges touching `e` through a shared edge or face (a face's neighbouring faces,
    /// an edge's faces' edges) and `e`'s own adjacent entities.
    fn near(&self, e: Ent) -> HashSet<Ent> {
        let mut out: HashSet<Ent> = self.adjacent(e).into_iter().collect();
        for a in self.adjacent(e) {
            out.extend(self.adjacent(a));
        }
        out
    }

    /// The cadrs curve sources (as face names hold them) of the sketch entities `q` names
    /// directly (its own `originals`, not those of queries it refers to).
    /// The plane an extrude's profile is drawn in.
    fn profile_frame(&self, op: Option<FeatureId>) -> Option<cadrs_sketch::PlaneFrame> {
        let f = self.doc.iter().find(|f| Some(f.id) == op)?;
        let sketch = match &f.kind {
            cadrs_core::document::FeatureKind::Extrude(x) => x
                .regions
                .first()
                .map(|r| r.sketch)
                .or(x.sketches.first().copied()),
            _ => None,
        }?;
        let sk = self.doc.iter().find(|f| f.id == sketch)?.sketch()?;
        Some(sk.plane?.frame())
    }

    /// A cap's edges by what in the profile they were swept from (a `TRUE_DEPENDENCY` on the
    /// sketch's imprint): a drawn curve, by the side face named after it; or a model edge
    /// used in the sketch, by the candidates straight above or below that edge.
    fn cap_edges_from_profile(
        &self,
        cands: &[Ent],
        d: &Value,
        op: Option<FeatureId>,
        depth: usize,
    ) -> Option<Vec<Ent>> {
        let refs: Vec<&Value> = match d.get("derivedFrom")? {
            Value::Array(a) => a.iter().collect(),
            v => vec![v],
        };
        let mut out = Vec::new();
        for r in refs {
            if r.get("queryType").and_then(Value::as_str) != Some("IMPRINT") {
                continue;
            }
            let Some(inner) = r.get("derivedFrom") else {
                continue;
            };
            let inner = inner.items().first().unwrap_or(inner);
            let curves = self.original_curves(std::slice::from_ref(inner));
            if !curves.is_empty() {
                out.extend(cands.iter().copied().filter(|e| {
                    self.adjacent(*e)
                        .iter()
                        .flat_map(|f| self.face_names(*f))
                        .any(|n| {
                            Some(FeatureId(n.op)) == op
                                && matches!(n.origin, FaceOrigin::Side { curve, .. } if curves.contains(&curve))
                        })
                }));
                continue;
            }
            let Some(frame) = self.profile_frame(op) else {
                continue;
            };
            let n = frame.normal();
            // An edge's box once flattened onto the profile's plane.
            let flat_box = |e: Ent| -> Option<[[f64; 3]; 2]> {
                let Ent::Edge(p, i) = e else { return None };
                let mut b = [[f64::MAX; 3], [f64::MIN; 3]];
                for q in &self.parts[p].solid.edges[i].points {
                    let h = q[0] * n[0] + q[1] * n[1] + q[2] * n[2];
                    for k in 0..3 {
                        let v = q[k] - h * n[k];
                        b[0][k] = b[0][k].min(v);
                        b[1][k] = b[1][k].max(v);
                    }
                }
                Some(b)
            };
            let same = |a: &[[f64; 3]; 2], b: &[[f64; 3]; 2]| {
                (0..2).all(|i| (0..3).all(|k| (a[i][k] - b[i][k]).abs() < 1e-3))
            };
            let sources: Vec<[[f64; 3]; 2]> = self
                .eval_depth(inner, depth + 1)
                .into_iter()
                .filter_map(flat_box)
                .collect();
            out.extend(
                cands
                    .iter()
                    .copied()
                    .filter(|e| flat_box(*e).is_some_and(|b| sources.iter().any(|s| same(s, &b)))),
            );
        }
        (!out.is_empty()).then_some(out)
    }

    fn original_curves(&self, originals: &[Value]) -> BTreeSet<u64> {
        let mut out = BTreeSet::new();
        for o in originals {
            if o.get("queryType").and_then(Value::as_str) != Some("SKETCH_ENTITY") {
                continue;
            }
            let (Some(op), Some(id)) = (
                o.get("operationId").and_then(Value::as_str),
                o.get("sketchEntityId").and_then(Value::as_str),
            ) else {
                continue;
            };
            if let Some((map, _)) = self.sketches.get(op_feature(op))
                && let Some(c) = map.curves.get(id)
            {
                out.insert(cadrs_core::brep::curve_source(*c));
            }
        }
        out
    }

    /// Whether face `i` of `part` (lying in the plane the line `a`–`b` swept along `n`) covers
    /// part of that sweep: points along the line, a little way off the sketch plane either way
    /// (the face's edge at the sketch plane may have been trimmed since).
    fn covers_sweep(part: &Part, i: usize, a: [f64; 3], b: [f64; 3], n: [f64; 3]) -> bool {
        [0.5, 0.25, 0.75].iter().any(|t| {
            let p = [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ];
            [
                1e-3, -1e-3, 1e-2, -1e-2, 0.1, -0.1, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5, 2.0, -2.0,
                3.0, -3.0, 5.0, -5.0,
            ]
            .iter()
            .any(|s| {
                part.solid
                    .face_contains(i, [p[0] + n[0] * s, p[1] + n[1] * s, p[2] + n[2] * s])
            })
        })
    }

    /// The faces lying where the sketch lines in `originals` were swept (the side faces an
    /// extrude of them made), found by geometry: the face in the plane through the line and
    /// its sketch's normal, over the line. For a face a later boolean merged into a coplanar one
    /// of another feature, keeping only that one's name (Onshape keeps both histories).
    /// The candidate edges that best fit the originals by place: an edge scores two for lying
    /// along one of their sketch curves and one for each end on one of their sketch points
    /// (`None` when none scores).
    fn edges_by_originals(&self, cands: &[Ent], originals: &[Value]) -> Vec<Ent> {
        let mut lines: Vec<Vec<[f64; 3]>> = Vec::new();
        let mut points: Vec<[f64; 3]> = Vec::new();
        for o in originals {
            if o.get("queryType").and_then(Value::as_str) != Some("SKETCH_ENTITY") {
                continue;
            }
            let (Some(op), Some(id)) = (
                o.get("operationId").and_then(Value::as_str),
                o.get("sketchEntityId").and_then(Value::as_str),
            ) else {
                continue;
            };
            let Some((map, g)) = self.sketches.get(op_feature(op)) else {
                continue;
            };
            let Some(frame) = self
                .doc
                .iter()
                .find(|f| f.id == map.feature)
                .and_then(|f| f.sketch()?.plane)
                .map(|p| p.frame())
            else {
                continue;
            };
            if let Some(c) = map.curves.get(id) {
                lines.push(
                    cadrs_sketch::hit::curve_polyline(g, *c)
                        .into_iter()
                        .map(|q| frame.to_world(q))
                        .collect(),
                );
            } else if let Some(q) = map.points.get(id).and_then(|p| g.points.get(*p)) {
                points.push(frame.to_world(q.pos));
            }
        }
        let d = |a: [f64; 3], b: [f64; 3]| {
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        let to_segment = |q: [f64; 3], a: [f64; 3], b: [f64; 3]| {
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            let t = if l2 > 0.0 {
                (((q[0] - a[0]) * ab[0] + (q[1] - a[1]) * ab[1] + (q[2] - a[2]) * ab[2]) / l2)
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            d(q, [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t])
        };
        let on_line =
            |q: [f64; 3], l: &[[f64; 3]]| l.windows(2).any(|w| to_segment(q, w[0], w[1]) < 0.05);
        let score = |e: Ent| -> usize {
            let Ent::Edge(p, i) = e else { return 0 };
            let pts = &self.parts[p].solid.edges[i].points;
            let (Some(&a), Some(&b)) = (pts.first(), pts.last()) else {
                return 0;
            };
            let along = lines.iter().any(|l| pts.iter().all(|q| on_line(*q, l)));
            let ends = [a, b]
                .iter()
                .filter(|q| points.iter().any(|x| d(**q, *x) < 1e-3))
                .count();
            2 * usize::from(along) + ends
        };
        let best = cands.iter().map(|e| score(*e)).max().unwrap_or(0);
        if best == 0 {
            return Vec::new();
        }
        cands
            .iter()
            .copied()
            .filter(|e| score(*e) == best)
            .collect()
    }

    /// The thickness of the Thicken whose far cap edge a swept face's query derives it from.
    /// At an open end of its sheet a Thicken has two edges for each of the sheet's: on the
    /// sheet's own side (`isStart`) and on the far one; a face swept from the far one is the
    /// thickness away from the sketch curve the sheet came from.
    fn thicken_offset(&self, q: &Value) -> Option<f64> {
        fn push<'v>(v: Option<&'v Value>, nodes: &mut Vec<&'v Value>) {
            match v {
                Some(Value::Array(a)) => nodes.extend(a.iter()),
                Some(v) => nodes.push(v),
                None => {}
            }
        }
        // (The edge a face was swept from is in its `derivedFromEdges`, or in the
        // `derivedFrom` of its true-dependency disambiguation.)
        fn from<'v>(n: &'v Value, nodes: &mut Vec<&'v Value>) {
            push(n.get("derivedFrom"), nodes);
            push(n.get("derivedFromEdges"), nodes);
            if let Some(Value::Array(ds)) = n.get("disambiguationData") {
                for d in ds {
                    push(d.get("derivedFrom"), nodes);
                }
            }
        }
        let mut nodes: Vec<&Value> = Vec::new();
        from(q, &mut nodes);
        let mut depth = 0;
        while let Some(n) = nodes.pop() {
            depth += 1;
            if depth > 64 {
                break;
            }
            if n.get("queryType").and_then(Value::as_str) == Some("CAP_EDGE")
                && let Some(start) = n.get("isStart").and_then(Value::as_bool)
                && let Some(f) = n
                    .get("operationId")
                    .and_then(Value::as_str)
                    .and_then(|o| self.features.get(op_feature(o)))
                && let Some(cadrs_core::document::FeatureKind::Thicken(x)) =
                    self.doc.iter().find(|d| d.id.0 == f.0).map(|d| &d.kind)
            {
                return Some(thicken_cap_offset(x, start, self.doc));
            }
            from(n, &mut nodes);
        }
        None
    }

    /// The world polyline of the sketch curve an original names (a `SKETCH_ENTITY`).
    fn original_polyline(&self, o: &Value) -> Option<Vec<[f64; 3]>> {
        if o.get("queryType")?.as_str()? != "SKETCH_ENTITY" {
            return None;
        }
        let op = o.get("operationId")?.as_str()?;
        let id = o.get("sketchEntityId")?.as_str()?;
        let (map, g) = self.sketches.get(op_feature(op))?;
        let c = *map.curves.get(id)?;
        let frame = self
            .doc
            .iter()
            .find(|f| f.id == map.feature)?
            .sketch()?
            .plane?
            .frame();
        let pts = cadrs_sketch::hit::curve_polyline(g, c);
        (pts.len() >= 2).then(|| pts.into_iter().map(|p| frame.to_world(p)).collect())
    }

    /// Of `cands`, a Thicken's cap `offset` from the sheet face its query's originals (the
    /// sheet's edges round it) bound: the face whose outline runs that far from every one of
    /// those edges (a wall at the rim runs along some of them only, at no distance). None
    /// when the originals aren't found or no face fits.
    fn thicken_cap(&self, cands: &[Ent], q: &Value, offset: f64, depth: usize) -> Option<Vec<Ent>> {
        let points: Vec<[f64; 3]> = q
            .get("disambiguationData")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .filter(|d| {
                d.get("disambiguationType").and_then(Value::as_str) == Some("ORIGINAL_DEPENDENCY")
            })
            .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
            .filter_map(|o| {
                // (Each edge a profile point swept along a path curve: where it runs beside
                // the curve's middle; else the edges it finds.)
                let own: Vec<Value> = o
                    .get("disambiguationData")
                    .map(Value::items)
                    .unwrap_or_default()
                    .iter()
                    .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
                    .cloned()
                    .collect();
                match self.vertex_track(&own) {
                    Some((p, _)) if p.len() == 1 => Some(p),
                    _ => {
                        let found = self.eval_depth(o, depth + 1);
                        (found.len() == 1).then(|| match found[0] {
                            Ent::Edge(p, i) => self.parts[p].solid.edges[i].points.clone(),
                            Ent::Face(..) => Vec::new(),
                        })
                    }
                }
            })
            .flatten()
            .collect();
        if points.is_empty() {
            return None;
        }
        // How far, on average, the face's outline runs from the sheet's edges.
        let off = |e: Ent| -> Option<f64> {
            let mut sum = 0.0;
            for x in &points {
                sum += (self.face_outline_distance(e, *x)? - offset).abs();
            }
            Some(sum / points.len() as f64)
        };
        let tol = 0.1 * offset + 1e-2;
        let scored: Vec<(Ent, f64)> = cands
            .iter()
            .filter_map(|&e| off(e).map(|s| (e, s)))
            .filter(|(_, s)| *s < tol)
            .collect();
        let best = scored.iter().map(|(_, s)| *s).fold(f64::MAX, f64::min);
        let kept: Vec<FaceName> = scored
            .into_iter()
            .filter(|(_, s)| *s <= best + 1e-6)
            .filter_map(|(e, _)| self.face_name(e))
            .collect();
        // (With the other pieces of that face a later feature split it into.)
        let kept: Vec<Ent> = cands
            .iter()
            .copied()
            .filter(|&e| {
                self.face_name(e)
                    .is_some_and(|n| kept.iter().any(|k| k.op == n.op && k.origin == n.origin))
            })
            .collect();
        (!kept.is_empty()).then_some(kept)
    }

    /// Of `cands` (edges), a Thicken's cap edge at the rim of its sheet that the query's
    /// originals (a sketch path curve and a profile point) swept: the edge that runs nearest
    /// `offset` from the rim beside the path curve's middle. None when the originals aren't
    /// such or no edge runs there.
    fn thicken_cap_edge(&self, cands: &[Ent], q: &Value, offset: f64) -> Option<Vec<Ent>> {
        let originals: Vec<Value> = q
            .get("disambiguationData")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .filter(|d| {
                d.get("disambiguationType").and_then(Value::as_str) == Some("ORIGINAL_DEPENDENCY")
            })
            .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
            .cloned()
            .collect();
        let (points, tol) = self.vertex_track(&originals)?;
        let [at] = points[..] else { return None };
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let dist = |e: Ent| -> Option<f64> {
            let Ent::Edge(p, i) = e else { return None };
            let pts = &self.parts.get(p)?.solid.edges.get(i)?.points;
            pts.windows(2)
                .map(|w| {
                    let ab = [w[1][0] - w[0][0], w[1][1] - w[0][1], w[1][2] - w[0][2]];
                    let ax = [at[0] - w[0][0], at[1] - w[0][1], at[2] - w[0][2]];
                    let t = (dot(ab, ax) / dot(ab, ab).max(1e-300)).clamp(0.0, 1.0);
                    let d = [ax[0] - ab[0] * t, ax[1] - ab[1] * t, ax[2] - ab[2] * t];
                    dot(d, d).sqrt()
                })
                .reduce(f64::min)
        };
        let scored: Vec<(Ent, f64)> = cands
            .iter()
            .filter_map(|&e| dist(e).map(|d| (e, (d - offset).abs())))
            .filter(|(_, s)| *s < tol + 0.1 * offset)
            .collect();
        let best = scored.iter().map(|(_, s)| *s).fold(f64::MAX, f64::min);
        let kept: Vec<Ent> = scored
            .into_iter()
            .filter(|(_, s)| *s <= best + 1e-6)
            .map(|(e, _)| e)
            .collect();
        (!kept.is_empty()).then_some(kept)
    }

    /// Of `cands`, the faces through the track that a profile point (a sketch point, one
    /// original) made along a curve of a planar sketch path (the other original), as a sweep
    /// moves it: at the same height above the path's plane and the same distance across the
    /// path, on the same side, as the point is where it lies beside the path. Found beside the
    /// path curve's middle. A Thicken of a swept sheet names its wall at the sheet's rim so.
    /// None when the originals aren't such a point and curve, or no face passes there.
    fn vertex_track_faces(&self, cands: &[Ent], originals: &[Value]) -> Option<Vec<Ent>> {
        let (points, tol) = self.vertex_track(originals)?;
        let found: Vec<Vec<Ent>> = points
            .iter()
            .map(|at| {
                cands
                    .iter()
                    .copied()
                    .filter(|&e| self.face_outline_distance(e, *at).is_some_and(|d| d < tol))
                    .collect::<Vec<_>>()
            })
            .filter(|f| !f.is_empty())
            .collect();
        match &found[..] {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// Whether the query's operation is a Thicken.
    fn is_thicken(&self, q: &Value) -> bool {
        q.get("operationId")
            .and_then(Value::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
            .and_then(|f| self.doc.iter().find(|d| d.id == *f))
            .is_some_and(|d| matches!(d.kind, cadrs_core::document::FeatureKind::Thicken(_)))
    }

    /// How near face `e`'s outline comes to `at` (mm).
    fn face_outline_distance(&self, e: Ent, at: [f64; 3]) -> Option<f64> {
        let Ent::Face(p, f) = e else { return None };
        let face = self.parts.get(p)?.solid.faces.get(f)?;
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        face.loops
            .iter()
            .flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()])))
            .map(|(a, b)| {
                let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let ax = [at[0] - a[0], at[1] - a[1], at[2] - a[2]];
                let t = (dot(ab, ax) / dot(ab, ab).max(1e-300)).clamp(0.0, 1.0);
                let d = [ax[0] - ab[0] * t, ax[1] - ab[1] * t, ax[2] - ab[2] * t];
                dot(d, d).sqrt()
            })
            .reduce(f64::min)
    }

    /// Where a profile point (a sketch point, one of `originals`) is as a sweep moves it along
    /// a curve of a planar sketch path (the other), beside the curve's middle: at the same
    /// height above the path's plane and the same distance across the path, on the same
    /// side, as the point is where it lies beside the path. One point where the path closes
    /// (the side is inside or outside it all round), the two sides' where it doesn't; and how
    /// near to take a face's outline as through it. None when the originals aren't such a
    /// point and curve.
    fn vertex_track(&self, originals: &[Value]) -> Option<(Vec<[f64; 3]>, f64)> {
        fn entity(o: &Value) -> Option<&str> {
            o.get("entityType").and_then(Value::as_str)
        }
        let vertex = originals.iter().find(|o| entity(o) == Some("VERTEX"))?;
        let edge = originals.iter().find(|o| entity(o) == Some("EDGE"))?;
        if originals.len() != 2 {
            return None;
        }
        // The point, in the world.
        let point = {
            let op = vertex.get("operationId")?.as_str()?;
            let id = vertex.get("sketchEntityId")?.as_str()?;
            let (map, g) = self.sketches.get(op_feature(op))?;
            let pid = *map.points.get(id)?;
            let frame = self
                .doc
                .iter()
                .find(|f| f.id == map.feature)?
                .sketch()?
                .plane?
                .frame();
            frame.to_world(g.pos(pid))
        };
        // The path: the curve, and every other drawn curve of its sketch (its plane's).
        let op = edge.get("operationId")?.as_str()?;
        let id = edge.get("sketchEntityId")?.as_str()?;
        let (map, g) = self.sketches.get(op_feature(op))?;
        let frame = self
            .doc
            .iter()
            .find(|f| f.id == map.feature)?
            .sketch()?
            .plane?
            .frame();
        let curve = *map.curves.get(id)?;
        let line = |c| -> Vec<[f64; 2]> {
            cadrs_sketch::hit::curve_polyline(g, c)
                .into_iter()
                .map(|p| [p.x, p.y])
                .collect()
        };
        let along = line(curve);
        let all: Vec<Vec<[f64; 2]>> = g
            .curves
            .iter()
            .filter(|(_, c)| !c.construction)
            .map(|(c, _)| line(c))
            .filter(|l| l.len() >= 2)
            .collect();
        if along.len() < 2 || all.is_empty() {
            return None;
        }
        let n = frame.normal();
        let rel = [
            point[0] - frame.origin[0],
            point[1] - frame.origin[1],
            point[2] - frame.origin[2],
        ];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let height = dot(rel, n);
        let flat = [dot(rel, frame.u), dot(rel, frame.v)];
        // The nearest point of a 2D polyline: its distance, the point, and the direction there.
        let nearest = |l: &[[f64; 2]], p: [f64; 2]| {
            let mut best = (f64::MAX, p, [1.0, 0.0]);
            for w in l.windows(2) {
                let ab = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
                let len2 = (ab[0] * ab[0] + ab[1] * ab[1]).max(1e-300);
                let t =
                    (((p[0] - w[0][0]) * ab[0] + (p[1] - w[0][1]) * ab[1]) / len2).clamp(0.0, 1.0);
                let q = [w[0][0] + ab[0] * t, w[0][1] + ab[1] * t];
                let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
                if d < best.0 {
                    let l = len2.sqrt();
                    best = (d, q, [ab[0] / l, ab[1] / l]);
                }
            }
            best
        };
        let (across, ..) = all
            .iter()
            .map(|l| nearest(l, flat))
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        // Which side: inside or outside the path where it closes (each side of the profile's
        // point is the same side of the path all round); either, where it doesn't.
        let crossings = |p: [f64; 2]| {
            all.iter()
                .flat_map(|l| l.windows(2))
                .filter(|w| {
                    (w[0][1] > p[1]) != (w[1][1] > p[1])
                        && p[0]
                            < w[0][0] + (p[1] - w[0][1]) * (w[1][0] - w[0][0]) / (w[1][1] - w[0][1])
                })
                .count()
                % 2
                == 1
        };
        let ends: Vec<[f64; 2]> = all.iter().flat_map(|l| [l[0], l[l.len() - 1]]).collect();
        let closed = ends.iter().all(|e| {
            ends.iter()
                .filter(|f| (e[0] - f[0]).hypot(e[1] - f[1]) < 1e-6)
                .count()
                >= 2
        });
        let total: f64 = along
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        let (mut run, mut mid, mut dir) = (0.0, along[0], [1.0, 0.0]);
        for w in along.windows(2) {
            let l = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            if run + l >= total / 2.0 && l > 0.0 {
                let t = (total / 2.0 - run) / l;
                mid = [
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ];
                dir = [(w[1][0] - w[0][0]) / l, (w[1][1] - w[0][1]) / l];
                break;
            }
            run += l;
        }
        let normal = [-dir[1], dir[0]];
        let mut sides = vec![1.0, -1.0];
        if closed && across > 1e-6 {
            let inside = crossings(flat);
            let step = 1e-3 * total.max(1.0);
            sides.retain(|s: &f64| {
                crossings([mid[0] + s * normal[0] * step, mid[1] + s * normal[1] * step]) == inside
            });
        }
        let points = sides
            .iter()
            .map(|s| {
                let w = frame.to_world(cadrs_sketch::Vec2::new(
                    mid[0] + s * normal[0] * across,
                    mid[1] + s * normal[1] * across,
                ));
                [
                    w[0] + n[0] * height,
                    w[1] + n[1] * height,
                    w[2] + n[2] * height,
                ]
            })
            .collect();
        Some((points, 0.02 * total + 1e-3))
    }

    /// A sweep's face that one profile curve swept along one curve of the path (a
    /// `SWEPT_FACE` whose originals are the two): of `cands`, those of the profile curve's
    /// name (the name of the faces of operation `op` that run along that curve where the
    /// sweep starts) lying along the path curve (nearest it away from its ends). A face of
    /// cadrs's that the path's own pieces split (the piece a closed path starts in, either side
    /// of the profile) is each of its parts. None when the originals aren't two such curves.
    fn sweep_faces_along(
        &self,
        cands: &[Ent],
        originals: &[Value],
        op: uuid::Uuid,
    ) -> Option<Vec<Ent>> {
        let lines: Vec<Vec<[f64; 3]>> = originals
            .iter()
            .filter_map(|o| self.original_polyline(o))
            .collect();
        let [x, y] = &lines[..] else {
            return None;
        };
        let d = |a: [f64; 3], b: [f64; 3]| {
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        // The nearest point of a polyline: its distance, and how far along (0…1) it is.
        let nearest = |line: &[[f64; 3]], p: [f64; 3]| {
            let lens: Vec<f64> = line.windows(2).map(|w| d(w[0], w[1])).collect();
            let total: f64 = lens.iter().sum::<f64>().max(1e-300);
            let (mut best, mut at, mut run) = (f64::MAX, 0.0, 0.0);
            for (w, l) in line.windows(2).zip(&lens) {
                let ab = [w[1][0] - w[0][0], w[1][1] - w[0][1], w[1][2] - w[0][2]];
                let ap = [p[0] - w[0][0], p[1] - w[0][1], p[2] - w[0][2]];
                let t = ((ab[0] * ap[0] + ab[1] * ap[1] + ab[2] * ap[2]) / (l * l).max(1e-300))
                    .clamp(0.0, 1.0);
                let q = [
                    w[0][0] + ab[0] * t,
                    w[0][1] + ab[1] * t,
                    w[0][2] + ab[2] * t,
                ];
                if d(p, q) < best {
                    best = d(p, q);
                    at = (run + l * t) / total;
                }
                run += l;
            }
            (best, at)
        };
        let middle = |line: &[[f64; 3]]| {
            let total: f64 = line.windows(2).map(|w| d(w[0], w[1])).sum();
            let mut run = 0.0;
            for w in line.windows(2) {
                let l = d(w[0], w[1]);
                if run + l >= total / 2.0 && l > 0.0 {
                    let t = (total / 2.0 - run) / l;
                    return [
                        w[0][0] + (w[1][0] - w[0][0]) * t,
                        w[0][1] + (w[1][1] - w[0][1]) * t,
                        w[0][2] + (w[1][2] - w[0][2]) * t,
                    ];
                }
                run += l;
            }
            line[0]
        };
        let face = |e: Ent| match e {
            Ent::Face(p, f) => self.parts.get(p)?.solid.faces.get(f),
            Ent::Edge(..) => None,
        };
        let points = |e: Ent| -> Vec<[f64; 3]> {
            face(e)
                .map(|f| {
                    f.loops
                        .iter()
                        .flatten()
                        .map(|q| [q[0], q[1], q[2]])
                        .collect()
                })
                .unwrap_or_default()
        };
        let curve_of = |e: Ent| {
            self.face_names(e).iter().find_map(|n| match n.origin {
                FaceOrigin::Side { curve, .. } if n.op == op => Some(curve),
                _ => None,
            })
        };
        for (profile, path) in [(x, y), (y, x)] {
            // The profile curve's name: the faces whose boundary runs along it (outlines are
            // drawn in chords: as near as a chord's sag, a fiftieth of the curve's length).
            let mid = middle(profile);
            let near = 0.02 * profile.windows(2).map(|w| d(w[0], w[1])).sum::<f64>() + 1e-3;
            let ids: HashSet<u64> = self
                .all_faces()
                .filter(|&f| {
                    face(f).is_some_and(|sf| {
                        sf.loops.iter().any(|l| {
                            let l: Vec<[f64; 3]> = l.iter().map(|q| [q[0], q[1], q[2]]).collect();
                            let mut closed = l.clone();
                            closed.extend(l.first().copied());
                            closed.len() >= 2 && nearest(&closed, mid).0 < near
                        })
                    })
                })
                .filter_map(curve_of)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let kept: Vec<Ent> = cands
                .iter()
                .copied()
                .filter(|&e| curve_of(e).is_some_and(|c| ids.contains(&c)))
                .filter(|&e| {
                    let pts = points(e);
                    if pts.is_empty() {
                        return false;
                    }
                    let n = pts.len() as f64;
                    let m = pts.iter().fold([0.0; 3], |a, q| {
                        [a[0] + q[0] / n, a[1] + q[1] / n, a[2] + q[2] / n]
                    });
                    let (_, at) = nearest(path, m);
                    at > 0.01 && at < 0.99
                })
                .collect();
            if !kept.is_empty() {
                return Some(kept);
            }
        }
        None
    }

    /// The flat faces a sketch line swept: in the plane through the line along the sketch's
    /// normal, or (`offset` > 0) in a plane that far to either side of it.
    fn swept_by_geometry(&self, originals: &[Value], offset: f64) -> Vec<Ent> {
        let unit = |v: [f64; 3]| {
            let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-300);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let mut out = Vec::new();
        for o in originals {
            if o.get("queryType").and_then(Value::as_str) != Some("SKETCH_ENTITY") {
                continue;
            }
            let (Some(op), Some(id)) = (
                o.get("operationId").and_then(Value::as_str),
                o.get("sketchEntityId").and_then(Value::as_str),
            ) else {
                continue;
            };
            let Some((map, g)) = self.sketches.get(op_feature(op)) else {
                continue;
            };
            let Some(cadrs_sketch::CurveKind::Line { a, b }) = map
                .curves
                .get(id)
                .and_then(|c| g.curves.get(*c))
                .map(|c| c.kind)
            else {
                continue;
            };
            let Some(frame) = self
                .doc
                .iter()
                .find(|f| f.id == map.feature)
                .and_then(|f| f.sketch()?.plane)
                .map(|p| p.frame())
            else {
                continue;
            };
            let (Some(pa), Some(pb)) = (g.points.get(a), g.points.get(b)) else {
                continue;
            };
            let (wa, wb) = (frame.to_world(pa.pos), frame.to_world(pb.pos));
            let n = unit(frame.normal());
            let m = unit(cross([wb[0] - wa[0], wb[1] - wa[1], wb[2] - wa[2]], n));
            let mid = [
                (wa[0] + wb[0]) / 2.0,
                (wa[1] + wb[1]) / 2.0,
                (wa[2] + wb[2]) / 2.0,
            ];
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                eprintln!("  swept line {id}: {wa:?} → {wb:?}, plane normal {m:?}");
            }
            for (p, part) in self.parts.iter().enumerate() {
                for (i, face) in part.solid.faces.iter().enumerate() {
                    let Some(pl) = face.plane else { continue };
                    let fnrm = unit(pl.normal());
                    let off = [
                        mid[0] - pl.origin[0],
                        mid[1] - pl.origin[1],
                        mid[2] - pl.origin[2],
                    ];
                    let d = dot(off, fnrm);
                    if dot(fnrm, m).abs() < 1.0 - 1e-6 || (d.abs() - offset).abs() > 1e-4 {
                        continue;
                    }
                    // Over the line (moved into the face's plane): just off the sketch plane,
                    // to either side.
                    let into =
                        |p: [f64; 3]| [p[0] - fnrm[0] * d, p[1] - fnrm[1] * d, p[2] - fnrm[2] * d];
                    let over = Self::covers_sweep(part, i, into(wa), into(wb), n);
                    if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                        eprintln!(
                            "  in plane: {:?} over the line {over} (line middle {mid:?}, sweep {n:?})",
                            face.name.origin
                        );
                    }
                    if over && !out.contains(&Ent::Face(p, i)) {
                        out.push(Ent::Face(p, i));
                    }
                }
            }
        }
        out
    }

    /// For a face query that is copies (by mirrors) and merges of a side face swept from a
    /// sketch line: where that face is now, by geometry. The line is reflected by each mirror
    /// along the way, and the face sought lies in the plane through it and its sweep, over it.
    /// Names can't find such a face once its original is gone (a later boolean consumed or
    /// renamed it) while its copy lives on. `None` when the query isn't such a chain.
    fn chain_by_geometry(&self, q: &Value) -> Option<Vec<Ent>> {
        self.chain_geo(q, Vec::new(), false)
    }

    /// [`Self::chain_by_geometry`] from `q` down, with the mirrors met above it (outermost
    /// first: a point on the plane and its unit normal), and whether there was one.
    fn chain_geo(
        &self,
        q: &Value,
        mut mirrors: Vec<([f64; 3], [f64; 3])>,
        mut copied: bool,
    ) -> Option<Vec<Ent>> {
        type V3 = [f64; 3];
        let sub = |a: V3, b: V3| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: V3, b: V3| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let unit = |v: V3| {
            let l = dot(v, v).sqrt().max(1e-300);
            [v[0] / l, v[1] / l, v[2] / l]
        };
        let cross = |a: V3, b: V3| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let mut node = q;
        loop {
            let qtype = node.get("queryType").and_then(Value::as_str)?;
            let derived = match node.get("derivedFrom") {
                Some(Value::Array(a)) if a.len() == 1 => Some(&a[0]),
                Some(Value::Array(_)) => None,
                Some(v) => Some(v),
                None => None,
            };
            match qtype {
                "COPY" => {
                    let fid = node
                        .get("operationId")
                        .and_then(Value::as_str)
                        .and_then(|o| self.features.get(op_feature(o)))?;
                    let f = self.doc.iter().find(|f| f.id == *fid)?;
                    match &f.kind {
                        cadrs_core::document::FeatureKind::Mirror(m) => {
                            mirrors.push(self.mirror_frame(m)?);
                            copied = true;
                        }
                        // A boolean's own copy of a face (an extrude's): where it was.
                        cadrs_core::document::FeatureKind::Extrude(_)
                        | cadrs_core::document::FeatureKind::Boolean(_) => {}
                        _ => return None,
                    }
                    node = derived?;
                }
                "MERGE" => match derived {
                    Some(d) => node = d,
                    // Several faces merged into one: whichever of them leads to a swept line.
                    None => {
                        let Some(Value::Array(all)) = node.get("derivedFrom") else {
                            return None;
                        };
                        return all.iter().find_map(|d| {
                            self.chain_geo(d, mirrors.clone(), copied)
                                .filter(|f| !f.is_empty())
                        });
                    }
                },
                "SWEPT_FACE" => {
                    // Only worth it where a copy is involved (else the names do).
                    if !copied {
                        return None;
                    }
                    let originals = node
                        .get("disambiguationData")
                        .map(Value::items)
                        .unwrap_or_default()
                        .iter()
                        .find(|d| {
                            d.get("disambiguationType").and_then(Value::as_str)
                                == Some("ORIGINAL_DEPENDENCY")
                        })
                        .map(|d| d.get("originals").map(Value::items).unwrap_or_default())?;
                    let o = originals.iter().find(|o| {
                        o.get("queryType").and_then(Value::as_str) == Some("SKETCH_ENTITY")
                    })?;
                    let (op, id) = (
                        o.get("operationId").and_then(Value::as_str)?,
                        o.get("sketchEntityId").and_then(Value::as_str)?,
                    );
                    let (map, g) = self.sketches.get(op_feature(op))?;
                    let cadrs_sketch::CurveKind::Line { a, b } =
                        g.curves.get(*map.curves.get(id)?)?.kind
                    else {
                        return None;
                    };
                    let frame = self
                        .doc
                        .iter()
                        .find(|f| f.id == map.feature)
                        .and_then(|f| f.sketch()?.plane)?
                        .frame();
                    let (mut wa, mut wb) = (
                        frame.to_world(g.points.get(a)?.pos),
                        frame.to_world(g.points.get(b)?.pos),
                    );
                    let mut n = unit(frame.normal());
                    // Innermost mirror first.
                    for (o, m) in mirrors.iter().rev() {
                        let reflect = |p: V3| {
                            let d = 2.0 * dot(sub(p, *o), *m);
                            [p[0] - d * m[0], p[1] - d * m[1], p[2] - d * m[2]]
                        };
                        let dn = 2.0 * dot(n, *m);
                        n = [n[0] - dn * m[0], n[1] - dn * m[1], n[2] - dn * m[2]];
                        (wa, wb) = (reflect(wa), reflect(wb));
                    }
                    let plane_n = unit(cross(sub(wb, wa), n));
                    let mid = [
                        (wa[0] + wb[0]) / 2.0,
                        (wa[1] + wb[1]) / 2.0,
                        (wa[2] + wb[2]) / 2.0,
                    ];
                    let mut out = Vec::new();
                    // The faces in that plane, and how near each comes to the line's middle.
                    let mut near: Vec<(f64, Ent)> = Vec::new();
                    for (p, part) in self.parts.iter().enumerate() {
                        for (i, face) in part.solid.faces.iter().enumerate() {
                            let Some(pl) = face.plane else { continue };
                            let fnrm = unit(pl.normal());
                            if dot(fnrm, plane_n).abs() < 1.0 - 1e-6
                                || dot(sub(mid, pl.origin), fnrm).abs() > 1e-4
                            {
                                continue;
                            }
                            let over = Self::covers_sweep(part, i, wa, wb, n);
                            if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                                eprintln!(
                                    "  chain in plane: {:?} over {over}",
                                    self.face_names(Ent::Face(p, i))
                                        .iter()
                                        .map(|n| n.origin)
                                        .collect::<Vec<_>>()
                                );
                            }
                            if over {
                                out.push(Ent::Face(p, i));
                            } else {
                                let d = face
                                    .loops
                                    .iter()
                                    .flatten()
                                    .map(|q| dot(sub(*q, mid), sub(*q, mid)).sqrt())
                                    .fold(f64::MAX, f64::min);
                                near.push((d, Ent::Face(p, i)));
                            }
                        }
                    }
                    // None over the line (the face it was merged with reshaped the part there):
                    // the face in that plane nearest it.
                    if out.is_empty()
                        && let Some((_, e)) = near.iter().min_by(|a, b| a.0.total_cmp(&b.0))
                    {
                        out.push(*e);
                    }
                    if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                        eprintln!(
                            "CHAIN {id} through {} mirror(s): line {wa:?} → {wb:?}, found {}",
                            mirrors.len(),
                            out.len()
                        );
                    }
                    return Some(out);
                }
                _ => return None,
            }
        }
    }

    /// A mirror's plane, as a point on it and its unit normal: a default or feature plane, or a
    /// part face (found by its name now).
    fn mirror_frame(&self, m: &cadrs_core::pattern::MirrorFeature) -> Option<([f64; 3], [f64; 3])> {
        let frame = match m.plane? {
            cadrs_core::pattern::MirrorPlane::Plane(p) => p.frame(),
            cadrs_core::pattern::MirrorPlane::Face(r) => match self
                .all_faces()
                .find(|e| self.face_names(*e).contains(&r.face))
            {
                Some(Ent::Face(p, i)) => self.parts[p].solid.faces[i].plane?,
                // Gone since: where it was when the mirror was made.
                _ => {
                    let at = self.doc.iter().position(|f| matches!(&f.kind, cadrs_core::document::FeatureKind::Mirror(x) if x == m))?;
                    let b = cadrs_core::rebuild::build(&self.doc[..at]);
                    let found = b.parts.iter().find_map(|p| {
                        let name = p.solid.canonical_face(&r.face);
                        p.solid.faces.iter().find(|f| f.name == name)
                    });
                    found?.plane?
                }
            },
            cadrs_core::pattern::MirrorPlane::Connector(_) => return None,
        };
        let n = frame.normal();
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-300);
        Some((frame.origin, [n[0] / l, n[1] / l, n[2] / l]))
    }

    /// The region key the sketch entities in `originals` bound, if they bound one.
    fn original_region(&self, originals: &[Value]) -> Option<u64> {
        let first = originals
            .iter()
            .find_map(|o| o.get("operationId").and_then(Value::as_str))?;
        let sketch = op_feature(first);
        let (map, g) = self.sketches.get(sketch)?;
        let mut ids = BTreeSet::new();
        for o in originals {
            sketch_entities(o, sketch, &mut ids);
        }
        let curves = ids
            .iter()
            .filter_map(|i| map.curves.get(i).copied())
            .collect();
        region_with(map.feature, g, &curves).map(|r| r.key())
    }

    /// The entities `q` refers to (possibly several, possibly none).
    pub fn eval(&self, q: &Value) -> Vec<Ent> {
        self.eval_depth(q, 0)
    }

    fn eval_depth(&self, q: &Value, depth: usize) -> Vec<Ent> {
        if depth > 12 {
            return Vec::new();
        }
        let entity_type = q
            .get("entityType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let qtype = q
            .get("queryType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let derived = || -> Vec<&Value> {
            match q.get("derivedFrom") {
                Some(Value::Array(a)) => a.iter().collect(),
                Some(v) => vec![v],
                None => Vec::new(),
            }
        };
        // A mirrored copy of a side face swept from a sketch line: by geometry, when it finds it.
        if entity_type == "FACE"
            && matches!(qtype, "COPY" | "MERGE")
            && let Some(found) = self.chain_by_geometry(q)
            && !found.is_empty()
        {
            return found;
        }
        // A sheet metal model's face standing in for the one of the body it was made from:
        // that one.
        if qtype == "SUBSTITUTION"
            && let Some(d) = derived().first()
        {
            let found = self.eval_depth(d, depth + 1);
            if !found.is_empty() {
                return found;
            }
        }
        // A query of a Derived feature's source as a whole, its operations named
        // `<derived feature>.merge.<op>`: evaluated in the source.
        if let Some(found) = self.derived_whole(q) {
            return found;
        }
        let mut cands: Vec<Ent> = match qtype {
            "COPY" => self.copies(q, &derived(), depth),
            "MERGE" | "SPLIT" => {
                // A merge is the one entity all its histories describe: what they have in common,
                // else (cadrs kept only one of the names) what the most precise of them describes
                // (a side face found by the curve that swept it, not every copy a pattern made).
                let sets: Vec<Vec<Ent>> = derived()
                    .into_iter()
                    .map(|d| self.eval_depth(d, depth + 1))
                    .collect();
                if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                    for (i, s) in sets.iter().enumerate() {
                        let names: Vec<String> = s
                            .iter()
                            .take(6)
                            .map(|e| format!("{:?}", self.face_name(*e).map(|n| n.origin)))
                            .collect();
                        eprintln!(
                            "MERGE depth {depth} branch {i}: {} candidate(s) {}",
                            s.len(),
                            names.join(" ; ")
                        );
                    }
                }
                let common: Vec<Ent> = match sets.split_first() {
                    Some((first, rest)) if qtype == "MERGE" => first
                        .iter()
                        .copied()
                        .filter(|e| rest.iter().all(|r| r.contains(e)))
                        .collect(),
                    _ => Vec::new(),
                };
                let none_found = sets.iter().all(Vec::is_empty);
                let mut v: Vec<Ent> = if !common.is_empty() {
                    common
                } else if qtype == "MERGE" {
                    sets.into_iter()
                        .filter(|s| !s.is_empty())
                        .min_by_key(Vec::len)
                        .unwrap_or_default()
                } else {
                    sets.into_iter().flatten().collect()
                };
                // None of its histories found (a face whose name a boolean merged away): the
                // faces of the operation that merged it, narrowed by its own disambiguation
                // below (cadrs named the merged face after the operation's piece of it).
                if none_found
                    && entity_type == "FACE"
                    && let Some(f) = q
                        .get("operationId")
                        .and_then(Value::as_str)
                        .and_then(|o| self.features.get(op_feature(o)))
                {
                    let op = f.0;
                    v = self
                        .all_faces()
                        .filter(|e| self.face_names(*e).iter().any(|n| n.op == op))
                        .collect();
                }
                v.sort();
                v.dedup();
                v
            }
            "INTERSECT" => {
                let sides: Vec<HashSet<Ent>> = derived()
                    .into_iter()
                    .map(|d| self.eval_depth(d, depth + 1).into_iter().collect())
                    .collect();
                if sides.len() < 2 {
                    return Vec::new();
                }
                if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                    for (i, s) in sides.iter().enumerate() {
                        eprintln!(
                            "INTERSECT side {i}: {:?}",
                            s.iter()
                                .map(|e| self
                                    .face_names(*e)
                                    .iter()
                                    .map(|n| n.origin)
                                    .collect::<Vec<_>>())
                                .collect::<Vec<_>>()
                        );
                    }
                }
                // The edges whose faces include one of each operand.
                self.all_edges()
                    .filter(|e| {
                        let faces: HashSet<Ent> = self.adjacent(*e).into_iter().collect();
                        sides.iter().all(|s| s.iter().any(|f| faces.contains(f)))
                    })
                    .collect()
            }
            // An edge a split of a face (by a curve) cut it along: between pieces of the face
            // it derives from, else (a piece deleted since) a free edge of one.
            "IMPRINT_ON_FACE" if entity_type == "EDGE" => {
                let faces: HashSet<Ent> = derived()
                    .first()
                    .map(|d| self.eval_depth(d, depth + 1))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|e| matches!(e, Ent::Face(..)))
                    .collect();
                let edges: Vec<Ent> = faces
                    .iter()
                    .flat_map(|f| self.adjacent(*f))
                    .collect::<HashSet<Ent>>()
                    .into_iter()
                    .collect();
                // Along the curve feature's curve it imprints, when it names one (a Projected
                // curve's).
                let along: Vec<Ent> = derived()
                    .iter()
                    .filter_map(|d| d.get("operationId").and_then(Value::as_str))
                    .filter_map(|o| self.features.get(op_feature(o)))
                    .filter_map(|f| self.curves.get(f))
                    .flat_map(|lines| {
                        edges.iter().copied().filter(|e| {
                            let Ent::Edge(p, i) = *e else { return false };
                            let pts = &self.parts[p].solid.edges[i].points;
                            !pts.is_empty()
                                && pts
                                    .iter()
                                    .all(|q| lines.iter().any(|l| near_polyline(*q, l, 0.05)))
                        })
                    })
                    .collect();
                if !along.is_empty() {
                    let mut v = along;
                    v.sort();
                    v.dedup();
                    return v;
                }
                let between: Vec<Ent> = edges
                    .iter()
                    .copied()
                    .filter(|e| {
                        let a = self.distinct_faces(*e);
                        a.len() == 2 && a.iter().all(|f| faces.contains(f))
                    })
                    .collect();
                let mut v: Vec<Ent> = if between.is_empty() {
                    edges
                        .into_iter()
                        .filter(|e| self.distinct_faces(*e).len() == 1)
                        .collect()
                } else {
                    between
                };
                v.sort();
                // Of a face split by several sketch lines, the edges this one's line made:
                // those lying in the plane the line sweeps.
                let sheets: Vec<([f64; 3], [f64; 3])> = derived()
                    .iter()
                    .filter_map(|d| self.line_sheet(d))
                    .collect();
                if !sheets.is_empty() {
                    let on_sheet: Vec<Ent> = v
                        .iter()
                        .copied()
                        .filter(|e| {
                            let Ent::Edge(p, i) = *e else { return false };
                            let pts = &self.parts[p].solid.edges[i].points;
                            !pts.is_empty()
                                && sheets.iter().any(|(o, n)| {
                                    pts.iter().all(|q| {
                                        ((q[0] - o[0]) * n[0]
                                            + (q[1] - o[1]) * n[1]
                                            + (q[2] - o[2]) * n[2])
                                            .abs()
                                            < 1e-6
                                    })
                                })
                        })
                        .collect();
                    if !on_sheet.is_empty() {
                        return on_sheet;
                    }
                }
                v
            }
            // A shell's inner face, by the sketch line whose sweep it is offset from. cadrs
            // names it as another piece of the face it came from: the piece (in a parallel
            // plane) that isn't the one through the line.
            "OFFSET_FACE" if entity_type == "FACE" => {
                let originals: Vec<Value> = q
                    .get("disambiguationData")
                    .map(Value::items)
                    .unwrap_or_default()
                    .iter()
                    .filter(|d| {
                        d.get("disambiguationType").and_then(Value::as_str)
                            == Some("ORIGINAL_DEPENDENCY")
                    })
                    .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
                    .cloned()
                    .collect();
                let outer = self.swept_by_geometry(&originals, 0.0);
                let mut inner = Vec::new();
                for o in &outer {
                    let Ent::Face(p, i) = *o else { continue };
                    let faces = &self.parts[p].solid.faces;
                    let (base, Some(pl)) = (faces[i].name.base(), faces[i].plane) else {
                        continue;
                    };
                    let n = pl.normal();
                    for (k, f) in faces.iter().enumerate() {
                        let e = Ent::Face(p, k);
                        let parallel = f.plane.is_some_and(|x| {
                            let m = x.normal();
                            (n[0] * m[0] + n[1] * m[1] + n[2] * m[2]).abs() > 1.0 - 1e-6
                        });
                        if f.name.base() == base
                            && parallel
                            && !outer.contains(&e)
                            && !inner.contains(&e)
                        {
                            inner.push(e);
                        }
                    }
                }
                return inner;
            }
            _ => {
                let Some(op) = q.get("operationId").and_then(Value::as_str) else {
                    return Vec::new();
                };
                let Some(f) = self.features.get(op_feature(op)) else {
                    return Vec::new();
                };
                let op = f.0;
                // An imported file's entity by Onshape's own tag for it, which cadrs can't
                // read: only when the import made just the one.
                if qtype == "IMPORT" {
                    let all: Vec<Ent> = match entity_type {
                        "FACE" => self
                            .all_faces()
                            .filter(|e| self.face_names(*e).iter().any(|n| n.op == op))
                            .collect(),
                        _ => Vec::new(),
                    };
                    return if all.len() == 1 { all } else { Vec::new() };
                }
                match entity_type {
                    "FACE" => self
                        .all_faces()
                        .filter(|e| self.face_names(*e).iter().any(|n| n.op == op))
                        .collect(),
                    // An edge named after a face of the operation, or (the operation's faces
                    // all merged into earlier ones, as a cut's walls flush with them: the edges
                    // it made keep the merged faces' names) between faces holding one of its
                    // names among their merged-away ones.
                    "EDGE" => {
                        let named: Vec<Ent> = self
                            .all_edges()
                            .filter(|e| {
                                let Ent::Edge(p, i) = *e else { return false };
                                self.parts[p].solid.edges[i]
                                    .name
                                    .faces
                                    .iter()
                                    .any(|n| n.op == op)
                            })
                            .collect();
                        if !named.is_empty() {
                            named
                        } else {
                            self.all_edges()
                                .filter(|e| {
                                    self.adjacent(*e)
                                        .iter()
                                        .any(|f| self.face_names(*f).iter().any(|n| n.op == op))
                                })
                                .collect()
                        }
                    }
                    _ => Vec::new(),
                }
            }
        };
        if cands.is_empty() {
            return cands;
        }

        // Narrow by what the query type says the entity is.
        let is_start = q.get("isStart").and_then(Value::as_bool);
        let op_id = q
            .get("operationId")
            .and_then(Value::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
            .map(|f| f.0);
        let narrow = |cands: Vec<Ent>, keep: &dyn Fn(Ent) -> bool| -> Vec<Ent> {
            let kept: Vec<Ent> = cands.iter().copied().filter(|e| keep(*e)).collect();
            if kept.is_empty() { cands } else { kept }
        };
        let cap_end = |n: &FaceName| match n.origin {
            FaceOrigin::Cap { end, .. } => Some(end),
            _ => None,
        };
        match qtype {
            // A Thicken's cap, by where it lies: as far from the sheet's face its edges bound
            // as that cap is (Thicken names its faces by number, not after the sheet's).
            "CAP_FACE"
                if let Some(start) = is_start
                    && let Some(cadrs_core::document::FeatureKind::Thicken(x)) = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .map(|f| &f.kind)
                    && let Some(kept) = self.thicken_cap(
                        &cands,
                        q,
                        thicken_cap_offset(x, start, self.doc),
                        depth,
                    ) =>
            {
                cands = kept;
            }
            "CAP_FACE" => {
                let end = is_start.map(|s| !s);
                // A face a boolean merged from several keeps all their names: the cap is
                // this operation's, not another's on a face that also has a side of this one.
                let own = |e: Ent| {
                    self.face_names(e).iter().any(|n| {
                        Some(n.op) == op_id
                            && cap_end(n).is_some_and(|x| end.is_none_or(|end| end == x))
                    })
                };
                cands = if cands.iter().any(|e| own(*e)) {
                    narrow(cands, &own)
                } else {
                    narrow(cands, &|e| {
                        self.face_name(e)
                            .and_then(|n| cap_end(&n))
                            .is_some_and(|x| end.is_none_or(|end| end == x))
                    })
                };
            }
            "SWEPT_FACE" => {
                cands = narrow(cands, &|e| {
                    self.face_names(e)
                        .iter()
                        .any(|n| Some(n.op) == op_id && cap_end(n).is_none())
                })
            }
            // A fill's own face: the one it made (a cap of the boundary it filled), also when
            // the fill closed the surfaces round it into a solid, whose faces it all names.
            "FILL" => {
                cands = narrow(cands, &|e| {
                    self.face_names(e)
                        .iter()
                        .any(|n| Some(n.op) == op_id && cap_end(n).is_some())
                })
            }
            // A Thicken's cap edge at a rim of its sheet: the edge that runs as far from the
            // rim (the track of the profile point the sheet's edge was swept from) as the cap
            // is from the sheet.
            "CAP_EDGE"
                if let Some(start) = is_start
                    && let Some(cadrs_core::document::FeatureKind::Thicken(x)) = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .map(|f| &f.kind)
                    && let Some(kept) = self.thicken_cap_edge(
                        &cands,
                        q,
                        thicken_cap_offset(x, start, self.doc),
                    ) =>
            {
                cands = kept;
            }
            // A sweep of curves' end: its face's edge through its profile (the start), or the
            // one across from that (the end).
            "CAP_EDGE"
                if let Some(cadrs_core::document::FeatureKind::Sweep(x)) = op_id
                    .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                    .map(|f| &f.kind)
                    && !x.profile_curves.is_empty() =>
            {
                let seeds: Vec<[f64; 3]> = x
                    .profile_curves
                    .iter()
                    .filter_map(|p| match p {
                        cadrs_core::advanced::PathRef::Edge(e) => Some(e.seed),
                        _ => None,
                    })
                    .collect();
                let points = |e: Ent| -> &[[f64; 3]] {
                    match e {
                        Ent::Edge(p, i) => &self.parts[p].solid.edges[i].points,
                        Ent::Face(..) => &[],
                    }
                };
                let start: Vec<Ent> = cands
                    .iter()
                    .copied()
                    .filter(|e| seeds.iter().any(|s| near_polyline(*s, points(*e), 0.05)))
                    .collect();
                let ends: Vec<[f64; 3]> = start
                    .iter()
                    .flat_map(|e| {
                        let p = points(*e);
                        p.first()
                            .into_iter()
                            .chain(p.last())
                            .copied()
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let d = |a: &[f64; 3], b: &[f64; 3]| {
                    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
                };
                cands = if is_start == Some(true) {
                    narrow(cands, &|e| start.contains(&e))
                } else {
                    narrow(cands, &|e| {
                        let p = points(e);
                        !start.contains(&e)
                            && !p.is_empty()
                            && [p[0], p[p.len() - 1]]
                                .iter()
                                .all(|q| ends.iter().all(|x| d(q, x) > 1e-3))
                    })
                };
            }
            "CAP_EDGE" => {
                let end = is_start.map(|s| !s);
                cands = narrow(cands, &|e| {
                    self.adjacent(e)
                        .iter()
                        .flat_map(|f| self.face_names(*f))
                        .any(|n| {
                            Some(n.op) == op_id
                                && cap_end(&n).is_some_and(|x| end.is_none_or(|end| end == x))
                        })
                });
                // Between the cap and a wall of the same operation, where there is one: not
                // the rim of a hole a later feature cut through the cap.
                cands = narrow(cands, &|e| {
                    let faces = self.distinct_faces(e);
                    let own = |f: &Ent, cap: bool| {
                        self.face_names(*f)
                            .iter()
                            .any(|n| Some(n.op) == op_id && cap_end(n).is_some() == cap)
                    };
                    faces.len() == 2
                        && faces.iter().any(|f| own(f, true))
                        && faces.iter().any(|f| own(f, false))
                });
                // An extrude of faces names its walls after the edges they rose from, not
                // after sketch curves, so the curve the query gives can't choose among the
                // cap's edges by name: the one along the wall that curve swept, by place.
                if cands.len() > 1 {
                    let originals: Vec<Value> = q
                        .get("disambiguationData")
                        .map(Value::items)
                        .unwrap_or_default()
                        .iter()
                        .filter(|d| {
                            d.get("disambiguationType").and_then(Value::as_str)
                                == Some("ORIGINAL_DEPENDENCY")
                        })
                        .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
                        .cloned()
                        .collect();
                    let offset = self.thicken_offset(q).unwrap_or(0.0);
                    let walls: Vec<Ent> = self
                        .swept_by_geometry(&originals, offset)
                        .into_iter()
                        .filter(|f| {
                            self.face_name(*f).is_some_and(|n| {
                                Some(n.op) == op_id
                                    && matches!(n.origin, FaceOrigin::FromEdge { .. })
                            })
                        })
                        .collect();
                    if !walls.is_empty() {
                        cands = narrow(cands, &|e| {
                            self.adjacent(e).iter().any(|f| walls.contains(f))
                        });
                        // The start cap's edge is in the plane the extrude's profile is
                        // drawn in, the end cap's is not (where the cap's own name is gone).
                        let profile = self.profile_frame(op_id.map(FeatureId));
                        if let (Some(fr), Some(start)) = (profile, is_start) {
                            let n = fr.normal();
                            let in_plane = |e: Ent| {
                                let Ent::Edge(p, i) = e else { return false };
                                self.parts[p].solid.edges[i].points.iter().all(|q| {
                                    ((q[0] - fr.origin[0]) * n[0]
                                        + (q[1] - fr.origin[1]) * n[1]
                                        + (q[2] - fr.origin[2]) * n[2])
                                        .abs()
                                        < 1e-4
                                })
                            };
                            cands = narrow(cands, &|e| in_plane(e) == start);
                        }
                    }
                }
            }
            "SWEPT_EDGE" => {
                cands = narrow(cands, &|e| {
                    // (A face's merged-away names count: the side a boolean merged into another.)
                    let faces = self.adjacent(e);
                    faces.len() == 2
                        && faces.iter().all(|f| {
                            self.face_names(*f)
                                .iter()
                                .any(|n| Some(n.op) == op_id && cap_end(n).is_none())
                        })
                });
                // An extrude's, swept from a point where two of the profile's curves meet: between
                // their two sides, not the rim of one (a surface's open end, whose edge has the
                // one face on both hands). (Not a loft's or a sweep's: a rail of theirs is such
                // an edge.)
                if q.get("operationId")
                    .and_then(Value::as_str)
                    .is_some_and(|o| o.ends_with("opExtrude"))
                {
                    cands = narrow(cands, &|e| self.distinct_faces(e).len() == 2);
                }
            }
            // A blend's edge across its end (its rails are shared with its walls).
            "BLEND_EDGE" => {
                cands = narrow(cands, &|e| {
                    let faces = self.distinct_faces(e);
                    faces.len() == 1
                        && self
                            .face_names(faces[0])
                            .iter()
                            .any(|n| Some(n.op) == op_id)
                });
            }
            // Where a split's tool cut the face it derives from: the edges along that face.
            "SPLIT_SURFACE_INTERSECT" => {
                let faces: HashSet<Ent> = derived()
                    .into_iter()
                    .flat_map(|d| self.eval_depth(d, depth + 1))
                    .collect();
                cands = narrow(cands, &|e| {
                    self.adjacent(e).iter().any(|f| faces.contains(f))
                });
            }
            _ => {}
        }

        // Disambiguation.
        for d in q
            .get("disambiguationData")
            .map(Value::items)
            .unwrap_or_default()
        {
            let kind = d
                .get("disambiguationType")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // One candidate left is the answer, unless the sketch curve it was swept from says
            // otherwise (the face it means was merged into another feature's and renamed).
            if cands.is_empty()
                || (cands.len() == 1 && (kind != "ORIGINAL_DEPENDENCY" || qtype != "SWEPT_FACE"))
            {
                break;
            }
            if kind == "TRUE_DEPENDENCY"
                && qtype == "CAP_EDGE"
                && let Some(kept) =
                    self.cap_edges_from_profile(&cands, d, op_id.map(FeatureId), depth)
            {
                cands = kept;
                continue;
            }
            match kind {
                "ORIGINAL_DEPENDENCY" => {
                    let originals = d.get("originals").map(Value::items).unwrap_or_default();
                    // A loft through curves' edges share their face's names: told apart by
                    // where they lie.
                    let curve_loft = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .is_some_and(|f| match &f.kind {
                            cadrs_core::document::FeatureKind::Loft(x) => x.through_curves(),
                            cadrs_core::document::FeatureKind::Sweep(x) => {
                                !x.profile_curves.is_empty()
                            }
                            _ => false,
                        });
                    // A sweep of curves' faces aren't named after the sketch curves its profile
                    // came from: its faces are its own.
                    let curve_sweep = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .is_some_and(|f| {
                            matches!(&f.kind, cadrs_core::document::FeatureKind::Sweep(x) if !x.profile_curves.is_empty())
                        });
                    // A sweep's face of one profile curve along one curve of its path (a path
                    // of several pieces sweeps a face along each).
                    let sweep = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .is_some_and(|f| {
                            matches!(&f.kind, cadrs_core::document::FeatureKind::Sweep(_))
                        });
                    if sweep
                        && qtype == "SWEPT_FACE"
                        && cands.iter().all(|e| matches!(e, Ent::Face(..)))
                        && let Some(op) = op_id
                        && let Some(kept) = self.sweep_faces_along(&cands, originals, op)
                    {
                        cands = kept;
                        break;
                    }
                    if curve_sweep && cands.iter().all(|e| matches!(e, Ent::Face(..))) {
                        break;
                    }
                    if curve_loft && cands.iter().all(|e| matches!(e, Ent::Edge(..))) {
                        let best = self.edges_by_originals(&cands, originals);
                        if !best.is_empty() {
                            cands = best;
                            continue;
                        }
                    }
                    let curves = self.original_curves(originals);
                    let region = self.original_region(originals);
                    // A side face's curve id is its sketch's own: a name with one of the curves'
                    // ids says the face was swept from one of them only when its extrude swept
                    // their sketch (a face merged with another extrude's, of another sketch's
                    // curve with the same id, holds that name too).
                    let sketches: HashSet<FeatureId> = originals
                        .iter()
                        .filter_map(|o| o.get("operationId").and_then(Value::as_str))
                        .filter_map(|o| self.sketches.get(op_feature(o)))
                        .map(|(m, _)| m.feature)
                        .collect();
                    let swept_theirs =
                        |op| match self.doc.iter().find(|f| f.id.0 == op).map(|f| &f.kind) {
                            Some(cadrs_core::document::FeatureKind::Extrude(x)) => {
                                let swept = x.sketches();
                                swept.is_empty() || swept.iter().any(|s| sketches.contains(s))
                            }
                            _ => true,
                        };
                    let from_curve = |n: &FaceName| {
                        matches!(n.origin, FaceOrigin::Side { curve, .. } if curves.contains(&curve))
                            && swept_theirs(n.op)
                    };
                    // A face an extrude of faces made from an edge (`FromEdge`): the edge is made
                    // from these curves when a side face along it is. The edge may be gone since
                    // (its faces merged with others): its name is the pair of face names, which
                    // the merged faces keep as aliases.
                    let mut from_curves: HashSet<u64> = self
                        .all_edges()
                        .filter(|e| {
                            self.adjacent(*e)
                                .iter()
                                .filter_map(|f| self.face_name(*f))
                                .any(|n| from_curve(&n))
                        })
                        .filter_map(|e| self.edge_hash(e))
                        .collect();
                    let names: Vec<FaceName> =
                        self.all_faces().flat_map(|f| self.face_names(f)).collect();
                    for a in names.iter().filter(|n| from_curve(n)) {
                        for b in names.iter().filter(|b| *b != a) {
                            for index in 0..4 {
                                from_curves.insert(cadrs_kernel::naming::edge_hash(
                                    &cadrs_kernel::naming::EdgeName::new(*a, *b, index),
                                ));
                            }
                        }
                    }
                    // `strict`: a side name only from an extrude of the curves' own sketch;
                    // else any with one of their ids (when no candidate has a strict name: the
                    // face it means may keep only another feature's name for the curve).
                    let named = |e: Ent, strict: bool| {
                        self.face_names(e).iter().any(|n| match n.origin {
                            FaceOrigin::Side { curve, .. } if !strict => curves.contains(&curve),
                            FaceOrigin::Side { .. } => from_curve(n),
                            FaceOrigin::Cap { region: r, .. } => region.is_some_and(|x| x == r),
                            FaceOrigin::FromEdge { edge } => from_curves.contains(&edge),
                            _ => false,
                        })
                    };
                    let by_name = |e: Ent| named(e, false);
                    // Curves of a sketch the extrude didn't sweep (another sketch's edges imprinted
                    // on its profile's plane): their ids are that sketch's, so a face named after
                    // the same id is another curve's. Found by where the curve swept to.
                    let foreign = op_id
                        .and_then(|op| self.doc.iter().find(|f| f.id.0 == op))
                        .and_then(|f| match &f.kind {
                            cadrs_core::document::FeatureKind::Extrude(x) => Some(x.sketches()),
                            _ => None,
                        })
                        .is_some_and(|swept| {
                            !swept.is_empty()
                                && originals
                                    .iter()
                                    .filter_map(|o| o.get("operationId").and_then(Value::as_str))
                                    .filter_map(|o| self.sketches.get(op_feature(o)))
                                    .all(|(m, _)| !swept.contains(&m.feature))
                        });
                    // A side face no face is named after any more: where the curve swept to.
                    if qtype == "SWEPT_FACE"
                        && (foreign
                            || !cands
                                .iter()
                                .any(|e| matches!(e, Ent::Face(..)) && by_name(*e)))
                    {
                        // (Of the faces in the plane the curve swept, the operation's own:
                        // a wall extruded down from a face's edge, not the face's own wall
                        // going up from the same edge.)
                        // (Swept from the edge a Thicken made on its far side: that far
                        // from the curve, where there is such a face.)
                        // (A face along the track one profile point made along one curve of
                        // a sketch path: a Thicken's wall at the rim of a swept sheet.)
                        if self.is_thicken(q)
                            && let Some(kept) = self.vertex_track_faces(&cands, originals)
                        {
                            cands = kept;
                            break;
                        }
                        let mut found = match self.thicken_offset(q) {
                            Some(t) => {
                                let far = self.swept_by_geometry(originals, t);
                                if far.iter().any(|e| cands.contains(e)) {
                                    far
                                } else {
                                    self.swept_by_geometry(originals, 0.0)
                                }
                            }
                            None => self.swept_by_geometry(originals, 0.0),
                        };
                        if found.iter().any(|e| cands.contains(e)) {
                            found.retain(|e| cands.contains(e));
                        }
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some() {
                            eprintln!(
                                "SWEPT by geometry: {} candidate(s) had no matching name; found {} face(s) {:?}",
                                cands.len(),
                                found.len(),
                                found
                                    .iter()
                                    .map(|e| self.face_name(*e).map(|n| n.origin))
                                    .collect::<Vec<_>>()
                            );
                        }
                        if !found.is_empty() {
                            cands = found;
                            continue;
                        }
                        // Not there by name nor by place: say so (a merge above it then looks
                        // at its own operation's faces) rather than guess another side face.
                        return Vec::new();
                    }
                    // Curve ids are a sketch's own: an edge along side faces the query's own
                    // operation swept from them, when there is one (not another sketch's curve
                    // with the same id); the edge whose faces were swept from the most of them
                    // (an edge where two of the curves meet, not one along just one of them).
                    // Each original with its sketch: a side face is swept from it when its
                    // curve has the id and its operation swept that sketch. The originals of
                    // an edge between this operation's side and an older feature's name both
                    // faces' curves, of different sketches, whose ids may be the same.
                    let by_sketch: Vec<(FeatureId, u64)> = originals
                        .iter()
                        .filter_map(|o| {
                            let op = o.get("operationId").and_then(Value::as_str)?;
                            let id = o.get("sketchEntityId").and_then(Value::as_str)?;
                            let (map, _) = self.sketches.get(op_feature(op))?;
                            let c = map.curves.get(id)?;
                            Some((map.feature, cadrs_core::brep::curve_source(*c)))
                        })
                        .collect();
                    let swept_sketch = |op, sketch: FeatureId| match self
                        .doc
                        .iter()
                        .find(|f| f.id.0 == op)
                        .map(|f| &f.kind)
                    {
                        Some(cadrs_core::document::FeatureKind::Extrude(x)) => {
                            let swept = x.sketches();
                            swept.is_empty() || swept.contains(&sketch)
                        }
                        _ => true,
                    };
                    let coverage = |e: Ent| {
                        let names: Vec<FaceName> = self
                            .adjacent(e)
                            .iter()
                            .flat_map(|f| self.face_names(*f))
                            .collect();
                        let own = names
                            .iter()
                            .any(|n| Some(n.op) == op_id && matches!(n.origin, FaceOrigin::Side { curve, .. } if curves.contains(&curve)));
                        if !own {
                            return 0;
                        }
                        by_sketch
                            .iter()
                            .filter(|(sk, c)| {
                                names.iter().any(|n| {
                                    matches!(n.origin, FaceOrigin::Side { curve, .. } if curve == *c)
                                        && swept_sketch(n.op, *sk)
                                })
                            })
                            .count()
                    };
                    let best = cands
                        .iter()
                        .copied()
                        .filter(|e| matches!(e, Ent::Edge(..)))
                        .map(coverage)
                        .max()
                        .unwrap_or(0);
                    let own: Vec<Ent> = if best == 0 {
                        Vec::new()
                    } else {
                        cands
                            .iter()
                            .copied()
                            .filter(|e| matches!(e, Ent::Edge(..)) && coverage(*e) == best)
                            .collect()
                    };
                    if !own.is_empty() {
                        cands = own;
                        continue;
                    }
                    let strict = cands
                        .iter()
                        .any(|e| matches!(e, Ent::Face(..)) && named(*e, true));
                    cands = narrow(cands, &|e| match e {
                        Ent::Face(..) => named(e, strict),
                        // An edge made from these curves: a side face of it is made from one.
                        Ent::Edge(..) => self
                            .adjacent(e)
                            .iter()
                            .flat_map(|f| self.face_names(*f))
                            .any(|n| match n.origin {
                                FaceOrigin::Side { curve, .. } => curves.contains(&curve),
                                FaceOrigin::FromEdge { edge } => from_curves.contains(&edge),
                                _ => false,
                            }),
                    });
                    // Caps: the region's own cap when the region is known.
                }
                "TOPOLOGY" | "TRUE_DEPENDENCY" => {
                    let mut near_all: Option<HashSet<Ent>> = None;
                    let refs: Vec<&Value> = match d.get("entities").or_else(|| d.get("derivedFrom"))
                    {
                        Some(Value::Array(a)) => a.iter().collect(),
                        Some(v) => vec![v],
                        None => Vec::new(),
                    };
                    for r in refs.iter().copied() {
                        // `[query, n]` pairs or plain queries.
                        let (qr, sign) = match r {
                            Value::Array(pair) if pair.len() == 2 => {
                                (&pair[0], pair[1].as_f64().unwrap_or(1.0))
                            }
                            v => (v, 1.0),
                        };
                        if sign < 0.0 {
                            continue;
                        }
                        let found = self.eval_depth(qr, depth + 1);
                        if found.is_empty() {
                            continue;
                        }
                        // A face made from one of these edges (an extrude of faces' side).
                        let hashes: HashSet<u64> =
                            found.iter().filter_map(|f| self.edge_hash(*f)).collect();
                        if !hashes.is_empty() {
                            let from: Vec<Ent> = cands
                                .iter()
                                .copied()
                                .filter(|c| self.face_name(*c).is_some_and(|n| matches!(n.origin, FaceOrigin::FromEdge { edge } if hashes.contains(&edge))))
                                .collect();
                            if !from.is_empty() {
                                cands = from;
                                continue;
                            }
                        }
                        let near: HashSet<Ent> = found
                            .iter()
                            .flat_map(|f| self.near(*f).into_iter().chain([*f]))
                            .collect();
                        // One that is next to none of the candidates tells nothing about
                        // them (the model differs there): the others still tell them apart.
                        if !cands.iter().any(|c| near.contains(c)) {
                            continue;
                        }
                        near_all = Some(match near_all {
                            None => near,
                            Some(prev) => prev.intersection(&near).copied().collect(),
                        });
                    }
                    if let Some(near) = near_all {
                        cands = narrow(cands, &|e| near.contains(&e));
                    }
                    // Still several (a face split in pieces along the same edges): the other
                    // listed entities, those of the other sense, tell its pieces apart.
                    if cands.len() > 1 {
                        let mut near_neg: Option<HashSet<Ent>> = None;
                        for r in &refs {
                            let Value::Array(pair) = r else { continue };
                            if pair.len() != 2 || pair[1].as_f64().unwrap_or(1.0) >= 0.0 {
                                continue;
                            }
                            let found = self.eval_depth(&pair[0], depth + 1);
                            if found.is_empty() {
                                continue;
                            }
                            let near: HashSet<Ent> = found
                                .iter()
                                .flat_map(|f| self.adjacent(*f).into_iter().chain([*f]))
                                .collect();
                            near_neg = Some(match near_neg {
                                None => near,
                                Some(prev) => prev.intersection(&near).copied().collect(),
                            });
                        }
                        if let Some(near) = near_neg {
                            cands = narrow(cands, &|e| near.contains(&e));
                        }
                    }
                }
                _ => {}
            }
        }
        if std::env::var_os("CADRS_ONSHAPE_DEBUG_MERGE").is_some()
            && matches!(qtype, "MERGE" | "COPY")
        {
            let names: Vec<String> = cands
                .iter()
                .take(6)
                .map(|e| {
                    format!(
                        "{:?}",
                        self.face_names(*e)
                            .iter()
                            .map(|n| n.origin)
                            .collect::<Vec<_>>()
                    )
                })
                .collect();
            eprintln!(
                "{qtype} depth {depth} result: {} {}",
                cands.len(),
                names.join(" ; ")
            );
        }
        cands
    }

    /// A `COPY` query: the copies a pattern, mirror or transform (its `operationId`) made of
    /// what it was derived from, in instance `instanceName` if that matches cadrs's numbering,
    /// else in any instance.
    /// A `COPY` by a Derived feature: the entities its source query finds in the source studio,
    /// under their derived names here.
    fn derived_copies(&self, fid: FeatureId, ctx: &SourceCtx, derived: &[&Value]) -> Vec<Ent> {
        // Inside, Onshape names the source's operations `<derived feature>.derived.*.merge.<op>`.
        let Some(prefix) = derived.iter().find_map(|d| source_prefix(d)) else {
            return Vec::new();
        };
        let derived: Vec<Value> = derived.iter().map(|d| strip_prefix(d, &prefix)).collect();
        self.in_source(fid, ctx, &derived)
    }

    /// A query whose own operation is `<derived feature>.merge.<op>` (how Onshape names a
    /// Derived feature's source operations when the whole query is the source's, a pattern of
    /// a Derived feature inside the source say): the source's answer, under its derived names.
    fn derived_whole(&self, q: &Value) -> Option<Vec<Ent>> {
        let op = q.get("operationId")?.as_str()?;
        let (feature, rest) = op.split_once(".merge.")?;
        if feature.contains('.') || rest.is_empty() {
            return None;
        }
        let (fid, lazy) = self.derived?.get(feature)?;
        let ctx = lazy.get()?;
        let inner = strip_prefix(q, &format!("{feature}.merge."));
        Some(self.in_source(*fid, &ctx, &[inner]))
    }

    /// What the queries `qs` find in Derived feature `fid`'s source `ctx`, under their derived
    /// names here.
    fn in_source(&self, fid: FeatureId, ctx: &SourceCtx, qs: &[Value]) -> Vec<Ent> {
        use cadrs_core::derived::face_name;
        let src = Model::new(&ctx.parts, &ctx.features, &ctx.sketches).with_derived(&ctx.derived);
        let mut out = Vec::new();
        for d in qs {
            for e in src.eval(d) {
                match e {
                    Ent::Face(p, f) => {
                        let n = face_name(fid, &ctx.parts[p].solid.faces[f].name);
                        out.extend(self.all_faces().filter(|x| self.face_name(*x) == Some(n)));
                    }
                    Ent::Edge(p, i) => {
                        let [a, b] = ctx.parts[p].solid.edges[i].name.faces;
                        let (a, b) = (face_name(fid, &a), face_name(fid, &b));
                        out.extend(self.all_edges().filter(|x| {
                            let Ent::Edge(p2, j) = *x else { return false };
                            let [c, d] = self.parts[p2].solid.edges[j].name.faces;
                            (c == a && d == b) || (c == b && d == a)
                        }));
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    fn copies(&self, q: &Value, derived: &[&Value], depth: usize) -> Vec<Ent> {
        if let Some(op) = q.get("operationId").and_then(Value::as_str)
            && let Some((fid, lazy)) = self.derived.and_then(|m| m.get(op_feature(op)))
        {
            return match lazy.get() {
                Some(ctx) => self.derived_copies(*fid, &ctx, derived),
                None => Vec::new(),
            };
        }
        let Some(op) = q
            .get("operationId")
            .and_then(Value::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
            .map(|f| f.0)
        else {
            return Vec::new();
        };
        let instance: Option<u32> = q
            .get("instanceName")
            .and_then(Value::as_str)
            .and_then(|s| crate::features::cadrs_instance(self.doc, FeatureId(op), s));
        // A copy of an edge between a cap and a side face, or two side faces: the edge between
        // the copies of those faces. That finds it where the original edge is gone (a later
        // feature reshaped the original body there while the copy lives on).
        if let [d] = derived
            && d.get("entityType").and_then(Value::as_str) == Some("EDGE")
            && let Some(faces) = edge_faces(d)
            && let [fa, fb] = &faces[..]
        {
            let seeds = |f: &Value| -> Vec<Ent> {
                let mut s = self.eval_depth(f, depth + 1);
                // A cap only where a face is named so (a query for a cap no face holds the name
                // of finds the operation's faces at large).
                if f.get("queryType").and_then(Value::as_str) == Some("CAP_FACE") {
                    let fop = f
                        .get("operationId")
                        .and_then(Value::as_str)
                        .and_then(|o| self.features.get(op_feature(o)))
                        .map(|f| f.0);
                    let end = f.get("isStart").and_then(Value::as_bool).map(|s| !s);
                    s.retain(|e| {
                        self.face_names(*e).iter().any(|n| {
                            Some(n.op) == fop
                                && matches!(n.origin, FaceOrigin::Cap { end: x, .. } if end.is_none_or(|e| e == x))
                        })
                    });
                }
                s
            };
            let (sa, sb) = (seeds(fa), seeds(fb));
            if !sa.is_empty() && !sb.is_empty() {
                let a: HashSet<Ent> = self.copied(op, instance, &sa).into_iter().collect();
                let b: HashSet<Ent> = self.copied(op, instance, &sb).into_iter().collect();
                let found: Vec<Ent> = self
                    .all_edges()
                    .filter(|e| {
                        let faces = self.adjacent(*e);
                        faces.iter().any(|f| a.contains(f)) && faces.iter().any(|f| b.contains(f))
                    })
                    .collect();
                if !found.is_empty() {
                    return found;
                }
            }
        }
        let seeds: Vec<Ent> = derived
            .iter()
            .flat_map(|d| self.eval_depth(d, depth + 1))
            .collect();
        let out = self.copied(op, instance, &seeds);
        // No copies named that way (the operation kept the seeds' names): the seeds themselves.
        if out.is_empty() { seeds } else { out }
    }

    /// The copies operation `op` made of `seeds` (in instance `instance`, else in any).
    fn copied(&self, op: uuid::Uuid, instance: Option<u32>, seeds: &[Ent]) -> Vec<Ent> {
        use cadrs_kernel::naming::face_hash;
        // A copy of seed face `s` in instance `k` (any instance when `k` is None).
        let copy_of = |n: &FaceName, s: &FaceName, k: Option<u32>| {
            n.op == op
                && matches!(n.origin, FaceOrigin::Instance { of, face, instance } if of == s.op && face == face_hash(s) && k.is_none_or(|k| k == instance))
        };
        for k in [instance, None] {
            let mut out = Vec::new();
            for seed in seeds {
                match *seed {
                    Ent::Face(..) => {
                        // By any of their names (a merged face answers to its pieces' names).
                        let seed_names = self.face_names(*seed);
                        out.extend(self.all_faces().filter(|f| {
                            self.face_names(*f)
                                .iter()
                                .any(|n| seed_names.iter().any(|s| copy_of(n, s, k)))
                        }));
                    }
                    Ent::Edge(p, i) => {
                        let [a, b] = self.parts[p].solid.edges[i].name.faces;
                        out.extend(self.all_edges().filter(|e| {
                            let Ent::Edge(p2, j) = *e else { return false };
                            let [c, d] = self.parts[p2].solid.edges[j].name.faces;
                            (copy_of(&c, &a, k) && copy_of(&d, &b, k))
                                || (copy_of(&c, &b, k) && copy_of(&d, &a, k))
                        }));
                    }
                }
            }
            if !out.is_empty() {
                out.sort();
                out.dedup();
                return out;
            }
        }
        Vec::new()
    }

    /// The face `q` refers to, as a reference.
    /// Every face `q` refers to, as references.
    pub fn faces(&self, q: &Value) -> Vec<FaceRef> {
        self.eval(q)
            .into_iter()
            .filter_map(|e| match e {
                Ent::Face(p, f) => {
                    let part = &self.parts[p];
                    Some(FaceRef {
                        part: part.id,
                        face: part.solid.faces[f].name,
                        seed: part.solid.face_point(f).unwrap_or([0.0; 3]),
                    })
                }
                Ent::Edge(..) => None,
            })
            .collect()
    }

    pub fn face(&self, q: &Value) -> Option<FaceRef> {
        self.eval(q).into_iter().find_map(|e| match e {
            Ent::Face(p, f) => {
                let part = &self.parts[p];
                Some(FaceRef {
                    part: part.id,
                    face: part.solid.faces[f].name,
                    seed: part.solid.face_point(f).unwrap_or([0.0; 3]),
                })
            }
            Ent::Edge(..) => None,
        })
    }

    /// The edges `q` refers to, as references.
    /// The open-boundary loop of the surface the operation `op` made that passes through
    /// `point` (world mm): its edges bounding only one face, chained end to end. The loop a
    /// sweep's free profile vertex traces (Onshape's `SWEPT_EDGE` of a vertex).
    pub fn boundary_loop_through(&self, op: uuid::Uuid, point: [f64; 3]) -> Vec<EdgeRef> {
        let d = |a: [f64; 3], b: [f64; 3]| {
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };
        for (p, part) in self.parts.iter().enumerate() {
            let s = &part.solid;
            let open: Vec<usize> = (0..s.edges.len())
                .filter(|&i| {
                    self.open_edge(p, i)
                        && self.edge_faces[p][i]
                            .first()
                            .is_some_and(|&f| s.faces[f].name.op == op)
                })
                .filter(|&i| s.edges[i].points.len() >= 2)
                .collect();
            let Some(&start) = open.iter().find(|&&i| s.edges[i].distance(point) < 1e-3) else {
                continue;
            };
            // Chain from the edge through the point both ways.
            let ends = |i: usize| {
                (
                    s.edges[i].points[0],
                    *s.edges[i].points.last().expect("two points"),
                )
            };
            let mut chain = vec![start];
            for dir in [true, false] {
                let (a, b) = ends(start);
                let mut at = if dir { b } else { a };
                loop {
                    let next = open.iter().copied().find(|&j| {
                        !chain.contains(&j) && {
                            let (x, y) = ends(j);
                            d(x, at) < 1e-4 || d(y, at) < 1e-4
                        }
                    });
                    let Some(j) = next else { break };
                    let (x, y) = ends(j);
                    at = if d(x, at) < 1e-4 { y } else { x };
                    chain.push(j);
                }
            }
            return chain
                .into_iter()
                .map(|i| {
                    let edge = &s.edges[i];
                    EdgeRef {
                        part: part.id,
                        edge: edge.name,
                        seed: edge.points[edge.points.len() / 2],
                    }
                })
                .collect();
        }
        Vec::new()
    }

    /// True if the edge bounds only one face (the open edge of a surface).
    pub fn is_open_edge(&self, r: &EdgeRef) -> bool {
        self.parts.iter().enumerate().any(|(p, part)| {
            part.solid
                .edges
                .iter()
                .position(|e| e.name == r.edge)
                .is_some_and(|i| self.open_edge(p, i))
        })
    }

    /// True if edge `i` of part `p` bounds one face only (its name may list that face twice).
    fn open_edge(&self, p: usize, i: usize) -> bool {
        let f = &self.edge_faces[p][i];
        !f.is_empty() && f.iter().all(|x| *x == f[0])
    }

    /// The vertex `q` refers to: a cap corner of an extrude (`CAP_VERTEX`, where the cap meets
    /// the side faces its two sketch curves swept), or a copy of one (a derived part's), found
    /// as the vertex of the three faces the same queries name.
    /// The plane a sketch line sweeps along its sketch's normal (a point of it and its unit
    /// normal), if `d` names a line of a sketch: where that line cuts the faces it splits.
    fn line_sheet(&self, d: &Value) -> Option<([f64; 3], [f64; 3])> {
        if d.get("queryType").and_then(Value::as_str) != Some("SKETCH_ENTITY") {
            return None;
        }
        let op = d.get("operationId").and_then(Value::as_str)?;
        let (map, _) = self.sketches.get(op_feature(op))?;
        let curve = *map
            .curves
            .get(d.get("sketchEntityId").and_then(Value::as_str)?)?;
        let sk = self.doc.iter().find(|f| f.id == map.feature)?.sketch()?;
        let frame = sk.plane?.frame();
        let cadrs_sketch::CurveKind::Line { a, b } = sk.geometry.curves.get(curve)?.kind else {
            return None;
        };
        let at = |p| {
            let q = sk.geometry.points.get(p)?.pos;
            Some([
                frame.origin[0] + frame.u[0] * q.x + frame.v[0] * q.y,
                frame.origin[1] + frame.u[1] * q.x + frame.v[1] * q.y,
                frame.origin[2] + frame.u[2] * q.x + frame.v[2] * q.y,
            ])
        };
        let (a, b) = (at(a)?, at(b)?);
        let (d, n) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], frame.normal());
        let m = [
            d[1] * n[2] - d[2] * n[1],
            d[2] * n[0] - d[0] * n[2],
            d[0] * n[1] - d[1] * n[0],
        ];
        let l = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
        (l > 1e-12).then(|| (a, [m[0] / l, m[1] / l, m[2] / l]))
    }

    /// A vertex a split of faces made (`IMPRINT_ON_FACE`): where the faces and edges it is
    /// derived from and the sketch lines that cut them (swept along their sketch's normal)
    /// meet. By geometry: the part's vertex on all of them (the one, else none).
    fn imprint_vertex(&self, q: &Value) -> Option<VertexRef> {
        let derived = match q.get("derivedFrom")? {
            Value::Array(a) => a.iter().collect::<Vec<_>>(),
            d => vec![d],
        };
        let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        // Planes the vertex lies on (a point and a unit normal): each sketch line's sweep.
        let mut sheets: Vec<([f64; 3], [f64; 3])> = Vec::new();
        let mut faces: Vec<HashSet<Ent>> = Vec::new();
        let mut edges: Vec<Vec<Ent>> = Vec::new();
        for d in derived {
            if d.get("queryType").and_then(Value::as_str) == Some("SKETCH_ENTITY") {
                sheets.push(self.line_sheet(d)?);
                continue;
            }
            let found = self.eval(d);
            match d.get("entityType").and_then(Value::as_str) {
                Some("FACE") => faces.push(found.into_iter().collect()),
                Some("EDGE") => edges.push(found),
                _ => {}
            }
        }
        if sheets.is_empty() {
            return None;
        }
        let tol = 1e-6;
        let near_edge = |v: [f64; 3], e: &Ent| {
            let Ent::Edge(p, i) = *e else { return false };
            let pts = &self.parts[p].solid.edges[i].points;
            pts.windows(2).any(|w| {
                let (ab, av) = (sub(w[1], w[0]), sub(v, w[0]));
                let t = (dot(av, ab) / dot(ab, ab).max(1e-300)).clamp(0.0, 1.0);
                let d = sub(av, [ab[0] * t, ab[1] * t, ab[2] * t]);
                dot(d, d).sqrt() < 1e-4
            })
        };
        let mut found: Vec<VertexRef> = Vec::new();
        for (p, part) in self.parts.iter().enumerate() {
            for v in &part.solid.vertices {
                let ok = sheets
                    .iter()
                    .all(|(o, n)| dot(sub(v.point, *o), *n).abs() < tol)
                    && faces.iter().filter(|s| !s.is_empty()).all(|s| {
                        s.iter().any(|e| {
                            matches!(*e, Ent::Face(fp, _) if fp == p)
                                && self.face_names(*e).iter().any(|n| v.name.faces.contains(n))
                        })
                    })
                    && edges
                        .iter()
                        .filter(|s| !s.is_empty())
                        .all(|s| s.iter().any(|e| near_edge(v.point, e)));
                if ok && !found.iter().any(|f| f.vertex == v.name) {
                    found.push(VertexRef {
                        part: part.id,
                        vertex: v.name,
                        point: v.point,
                    });
                }
            }
        }
        match found.len() {
            1 => found.pop(),
            _ => None,
        }
    }

    pub fn vertex(&self, q: &Value) -> Option<VertexRef> {
        if q.get("queryType").and_then(Value::as_str) == Some("IMPRINT_ON_FACE") {
            return self.imprint_vertex(q);
        }
        // A vertex a boolean merged of several: any of them, where it is now.
        if q.get("queryType").and_then(Value::as_str) == Some("MERGE") {
            let from = q.get("derivedFrom")?;
            let from = from.items();
            return from.iter().find_map(|v| self.vertex(v)).or_else(|| {
                // None left a vertex of its own: the vertex at the place one was.
                let at = from.iter().find_map(|v| self.cap_corner(v))?;
                self.parts.iter().find_map(|part| {
                    part.solid
                        .vertices
                        .iter()
                        .find(|v| (0..3).map(|i| (v.point[i] - at[i]).powi(2)).sum::<f64>() < 1e-12)
                        .map(|v| VertexRef {
                            part: part.id,
                            vertex: v.name,
                            point: v.point,
                        })
                })
            });
        }
        let mut sets: Vec<HashSet<Ent>> = match self.blend_vertex_faces(q) {
            Some(sets) => sets,
            None => vertex_faces(q, 0)?
                .iter()
                .map(|f| self.eval(f).into_iter().collect())
                .collect(),
        };
        let is_start = q.get("isStart").and_then(Value::as_bool);
        // The cap face of an extrude here (not a copy's): only by its name, since a cap that
        // merged into the face the extrude started from leaves none (its corner is still there).
        let op_id = q
            .get("operationId")
            .and_then(Value::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
            .map(|f| f.0);
        let direct = q.get("queryType").and_then(Value::as_str) == Some("CAP_VERTEX");
        if direct && let Some(cap) = sets.first_mut() {
            cap.retain(|e| {
                self.face_names(*e)
                    .iter()
                    .any(|n| Some(n.op) == op_id && matches!(n.origin, FaceOrigin::Cap { end, .. } if is_start.is_none_or(|s| s != end)))
            });
        }
        let on = |p: usize, v: &cadrs_core::solid::SolidVertex, s: &HashSet<Ent>| {
            s.iter().any(|e| {
                matches!(*e, Ent::Face(fp, _) if fp == p)
                    && self.face_names(*e).iter().any(|n| v.name.faces.contains(n))
            })
        };
        let at = |p: usize, v: &cadrs_core::solid::SolidVertex| VertexRef {
            part: self.parts[p].id,
            vertex: v.name,
            point: v.point,
        };
        if sets.iter().all(|s| !s.is_empty())
            && let Some(found) = self.parts.iter().enumerate().find_map(|(p, part)| {
                part.solid
                    .vertices
                    .iter()
                    .find(|v| sets.iter().all(|s| on(p, v, s)))
                    .map(|v| at(p, v))
            })
        {
            return Some(found);
        }
        if direct
            && sets.len() == 3
            && sets[1..].iter().any(HashSet::is_empty)
            && let Some(found) = self.cap_vertex_over_sketch_point(q, is_start)
        {
            return Some(found);
        }
        if !direct || sets.len() != 3 || sets[1..].iter().any(HashSet::is_empty) {
            return None;
        }
        // No cap by name: the corner of the two side faces nearest the sketch plane (the start
        // cap) or farthest from it (the end cap).
        let sketch_op = q
            .get("disambiguationData")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
            .find_map(|o| o.get("operationId").and_then(Value::as_str))?;
        let (map, _) = self.sketches.get(op_feature(sketch_op))?;
        let frame = self
            .doc
            .iter()
            .find(|f| f.id == map.feature)
            .and_then(|f| f.sketch()?.plane)?
            .frame();
        let (n, o) = (frame.normal(), frame.origin);
        let dist = |v: &cadrs_core::solid::SolidVertex| {
            ((v.point[0] - o[0]) * n[0] + (v.point[1] - o[1]) * n[1] + (v.point[2] - o[2]) * n[2])
                .abs()
        };
        let sides = (&sets[1], &sets[2]);
        let corners = self.parts.iter().enumerate().flat_map(|(p, part)| {
            part.solid
                .vertices
                .iter()
                .filter(move |v| on(p, v, sides.0) && on(p, v, sides.1))
                .map(move |v| (p, v))
        });
        let pick = if is_start == Some(false) {
            corners.max_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
        } else {
            corners.min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
        };
        pick.map(|(p, v)| at(p, v))
    }

    /// A cap corner whose side faces weren't found (the sketch lines made none of their own:
    /// faces merged, or the cut took them): the model vertex over the point its two sketch
    /// curves share, the nearest the sketch plane (the start cap) or the farthest (the end).
    fn cap_vertex_over_sketch_point(&self, q: &Value, is_start: Option<bool>) -> Option<VertexRef> {
        let (w, n) = self.cap_corner_line(q)?;
        // Its height over the sketch plane, and how far off the line through the point.
        let split = |v: &cadrs_core::solid::SolidVertex| {
            let d = [v.point[0] - w[0], v.point[1] - w[1], v.point[2] - w[2]];
            let h = d[0] * n[0] + d[1] * n[1] + d[2] * n[2];
            let off = [d[0] - h * n[0], d[1] - h * n[1], d[2] - h * n[2]];
            (
                h,
                (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt(),
            )
        };
        let over = self.parts.iter().flat_map(|part| {
            part.solid
                .vertices
                .iter()
                .filter(|v| split(v).1 < 1e-6)
                .map(move |v| (part.id, v))
        });
        let pick = if is_start == Some(false) {
            over.max_by(|x, y| split(x.1).0.abs().total_cmp(&split(y.1).0.abs()))
        } else {
            over.min_by(|x, y| split(x.1).0.abs().total_cmp(&split(y.1).0.abs()))
        };
        pick.map(|(part, v)| VertexRef {
            part,
            vertex: v.name,
            point: v.point,
        })
    }

    /// Where a cap corner (`CAP_VERTEX`) is, also when the model has no vertex there (the
    /// extrude merged into what was there, or cadrs split its faces another way): the point its
    /// two sketch curves share, moved along the sketch normal onto the extrude's cap face.
    pub fn cap_corner(&self, q: &Value) -> Option<[f64; 3]> {
        if q.get("queryType").and_then(Value::as_str) != Some("CAP_VERTEX") {
            return None;
        }
        let (w, n) = self.cap_corner_line(q)?;
        let is_start = q.get("isStart").and_then(Value::as_bool);
        let op_id = q
            .get("operationId")
            .and_then(Value::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
            .map(|f| f.0);
        let cap = vertex_faces(q, 0)?.into_iter().next()?;
        let mut heights = self.eval(&cap).into_iter().filter_map(|e| {
            let Ent::Face(p, f) = e else { return None };
            self.face_names(e).iter().any(|n| {
                Some(n.op) == op_id
                    && matches!(n.origin, FaceOrigin::Cap { end, .. } if is_start.is_none_or(|s| s != end))
            })
            .then_some(())?;
            let plane = self.parts[p].solid.faces[f].plane?;
            let m = plane.normal();
            let along = m[0] * n[0] + m[1] * n[1] + m[2] * n[2];
            (along.abs() > 1e-9).then(|| {
                ((plane.origin[0] - w[0]) * m[0]
                    + (plane.origin[1] - w[1]) * m[1]
                    + (plane.origin[2] - w[2]) * m[2])
                    / along
            })
        });
        let h = heights.next()?;
        Some([w[0] + h * n[0], w[1] + h * n[1], w[2] + h * n[2]])
    }

    /// The point a cap corner's two sketch curves share, in the world, and the sketch's normal.
    fn cap_corner_line(&self, q: &Value) -> Option<([f64; 3], [f64; 3])> {
        let originals: Vec<&Value> = q
            .get("disambiguationData")
            .map(Value::items)
            .unwrap_or_default()
            .iter()
            .flat_map(|d| d.get("originals").map(Value::items).unwrap_or_default())
            .collect();
        let [a, b] = originals.as_slice() else {
            return None;
        };
        let (map, g) = self
            .sketches
            .get(op_feature(a.get("operationId")?.as_str()?))?;
        let ends = |o: &Value| -> Option<Vec<cadrs_sketch::PointId>> {
            let id = o.get("sketchEntityId")?.as_str()?;
            Some(
                ["start", "end"]
                    .iter()
                    .filter_map(|e| map.points.get(&format!("{id}.{e}")).copied())
                    .collect(),
            )
        };
        let (ea, eb) = (ends(a)?, ends(b)?);

        let pos = |p: cadrs_sketch::PointId| g.points.get(p).map(|x| x.pos);
        // The point they share: the same point, or two at one place.
        let at = ea.iter().find_map(|&p| {
            let at = pos(p)?;
            eb.iter()
                .any(|&o| o == p || pos(o).is_some_and(|x| x.distance(at) < 1e-6))
                .then_some(at)
        })?;
        let frame = self
            .doc
            .iter()
            .find(|f| f.id == map.feature)
            .and_then(|f| f.sketch()?.plane)?
            .frame();
        let (n, o) = (frame.normal(), frame.origin);
        let w = [
            o[0] + frame.u[0] * at.x + frame.v[0] * at.y,
            o[1] + frame.u[1] * at.x + frame.v[1] * at.y,
            o[2] + frame.u[2] * at.x + frame.v[2] * at.y,
        ];
        Some((w, n))
    }

    /// The faces a fillet's or chamfer's corner (`BLEND_VERTEX`) is on: the face its operation
    /// made from the edge it rounded (`blendedFrom`; the one next to both of that edge's
    /// faces) and the faces the rounded edge ran into (`blendedInto`).
    fn blend_vertex_faces(&self, q: &Value) -> Option<Vec<HashSet<Ent>>> {
        if q.get("queryType")?.as_str()? != "BLEND_VERTEX" {
            return None;
        }
        let op = self
            .features
            .get(op_feature(q.get("operationId")?.as_str()?))?
            .0;
        let from = q.get("blendedFrom")?;
        let from = from.items().first().unwrap_or(from);
        let sides: Vec<HashSet<Ent>> = edge_faces(from)?
            .iter()
            .map(|f| self.eval(f).into_iter().collect())
            .collect();
        let blend: HashSet<Ent> = self
            .all_faces()
            .filter(|f| {
                self.face_names(*f)
                    .iter()
                    .any(|n| n.op == op && matches!(n.origin, FaceOrigin::FromEdge { .. }))
            })
            .filter(|f| {
                let near = self.near(*f);
                sides.iter().all(|s| s.iter().any(|x| near.contains(x)))
            })
            .collect();
        let mut sets = vec![blend];
        for into in q.get("blendedInto")?.items() {
            sets.push(self.eval(into).into_iter().collect());
        }
        Some(sets)
    }

    pub fn edges(&self, q: &Value) -> Vec<EdgeRef> {
        self.eval(q)
            .into_iter()
            .filter_map(|e| match e {
                Ent::Edge(p, i) => {
                    let part = &self.parts[p];
                    let edge = &part.solid.edges[i];
                    Some(EdgeRef {
                        part: part.id,
                        edge: edge.name,
                        seed: edge
                            .points
                            .get(edge.points.len() / 2)
                            .copied()
                            .unwrap_or([0.0; 3]),
                    })
                }
                Ent::Face(..) => None,
            })
            .collect()
    }
}

/// Whether `q` lies within `tol` of the polyline `l`.
fn near_polyline(q: [f64; 3], l: &[[f64; 3]], tol: f64) -> bool {
    l.windows(2).any(|w| {
        let (a, b) = (w[0], w[1]);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let l2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
        let t = if l2 > 0.0 {
            (((q[0] - a[0]) * ab[0] + (q[1] - a[1]) * ab[1] + (q[2] - a[2]) * ab[2]) / l2)
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        let c = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
        ((q[0] - c[0]).powi(2) + (q[1] - c[1]).powi(2) + (q[2] - c[2]).powi(2)).sqrt() < tol
    })
}

/// How far a Thicken's cap lies from its sheet: Onshape's start cap is on the side the sheet's
/// normal points to, as far as the Thicken reaches that way, its end cap on the other (a sheet
/// thickened against its normal starts at the sheet).
///
/// The importer turns a Thicken of an extruded surface's faces the other way (their normals
/// are the other way round in cadrs): its sides are swapped back here.
fn thicken_cap_offset(
    x: &cadrs_core::surfacing::ThickenFeature,
    start: bool,
    doc: &[cadrs_core::document::Feature],
) -> f64 {
    use cadrs_core::document::{BodyType, FeatureKind};
    let extruded_surface = |op: cadrs_core::FeatureId| {
        doc.iter().any(|g| {
            g.id == op && matches!(&g.kind, FeatureKind::Extrude(e) if e.body == BodyType::Surface)
        })
    };
    let other_way = x.parts.iter().any(|p| extruded_surface(p.feature))
        || x.faces.iter().any(|g| {
            matches!(g.face.origin, cadrs_kernel::naming::FaceOrigin::Side { .. })
                && extruded_surface(cadrs_core::FeatureId(g.face.op))
        });
    let (along, against) = x.sides();
    let (along, against) = if other_way {
        (against, along)
    } else {
        (along, against)
    };
    if start { along } else { against }
}
