//! A read transmit file as a B-rep: vertices, edges, faces, bodies → regions → shells, and the
//! curves and surfaces they lie on. Ported from solidworks-converters `src/brep/native.js`
//! (Apache-2.0).
//!
//! Conventions (established by SLDPRT format research on its corpus):
//! - `EDGE.fin` is the edge's positive fin; a fin runs along its edge when its sense is `+`.
//! - `FIN.vertex` is the vertex at the fin's end, so an edge runs from `other(fin).vertex` to
//!   `fin.vertex`.
//! - An edge runs along its curve when the curve's sense is `+`; a TRIMMED_CURVE runs the way
//!   its basis does, so a `-` basis turns it round.
//! - A face's outward normal is the surface's natural normal, reversed once for a `-` surface
//!   sense and once for a `-` face sense.
//! - An edge without a curve (a tolerant edge) has a curve on each of its fins.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::geom::*;
use crate::xt::{self, Node, XtFile};

#[derive(Debug, Clone)]
pub struct Vertex {
    pub id: usize,
    pub p: V3,
    pub tolerance: f64,
}

#[derive(Debug, Clone)]
pub struct PCurve {
    pub face: usize,
    pub curve: CurveId,
    pub same_sense: bool,
}

#[derive(Debug, Clone)]
pub struct Edge {
    pub id: usize,
    /// Start and end; `None` for a closed ring edge without a vertex.
    pub v: Option<[usize; 2]>,
    pub curve: CurveId,
    pub same_sense: bool,
    pub tolerance: f64,
    pub pcurves: Vec<PCurve>,
    pub tolerant: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Coedge {
    pub edge: usize,
    pub sense: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Loop {
    pub coedges: Vec<Coedge>,
    /// A loop that is a lone vertex.
    pub vertex: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct Face {
    pub id: usize,
    /// The face this one was cut from (its Parasolid node id), for names.
    pub source: usize,
    pub surface: SurfId,
    pub same_sense: bool,
    pub loops: Vec<Loop>,
    /// RGBA, components 0 to 1, when the file colours the face (SolidWorks: `SDL/TYSA_COLOUR`).
    pub color: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Default)]
pub struct ShellFaces {
    pub faces: Vec<usize>,
    /// Faces whose front is this shell: in it reversed.
    pub reversed: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Region {
    pub solid: bool,
    pub shells: Vec<ShellFaces>,
}

#[derive(Debug, Clone)]
pub struct Body {
    /// 1 solid, 2 wire, 3 sheet, 6 general.
    pub body_type: i64,
    pub regions: Vec<Region>,
    /// The body's name (SolidWorks' solid-body name, else Parasolid's), or empty.
    pub name: String,
    /// The body's colour (RGBA, 0 to 1), for its faces without one of their own.
    pub color: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Default)]
pub struct Model {
    pub geo: Geo,
    pub vertices: BTreeMap<usize, Vertex>,
    pub edges: BTreeMap<usize, Edge>,
    pub faces: Vec<Face>,
    pub bodies: Vec<Body>,
    pub next_id: usize,
}

impl Model {
    pub fn new_id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }
    pub fn face(&self, id: usize) -> Option<&Face> {
        self.faces.iter().find(|f| f.id == id)
    }
}

/// The bodies SolidWorks marks as not part of the finished part: a BODY whose
/// `BODY_IN_LIGHTWEIGHT_PERM` attribute is 0 (an imported body a later feature used up, a sheet
/// kept for reference).
pub fn hidden_bodies(f: &XtFile) -> HashSet<usize> {
    let mut out = HashSet::new();
    for a in f.of_type(xt::ATTRIBUTE) {
        let owner = a.ptr("owner");
        if f.node(owner).map(|n| n.type_id) != Some(xt::BODY) {
            continue;
        }
        let def = f.node(a.ptr("definition"));
        let ident = def.and_then(|d| f.node(d.ptr("identifier")));
        let name = ident
            .and_then(|i| i.get("string").string())
            .unwrap_or_default();
        if name != "BODY_IN_LIGHTWEIGHT_PERM" {
            continue;
        }
        let value = a
            .ptrs("fields")
            .into_iter()
            .filter_map(|i| f.node(i))
            .find(|n| n.type_id == 82)
            .and_then(|n| n.ints("values").first().copied());
        if value == Some(0) {
            out.insert(owner);
        }
    }
    out
}

/// Every attribute of `owner` (a node index): (definition name, its value nodes).
fn attributes(f: &XtFile) -> HashMap<usize, Vec<(String, Vec<&Node>)>> {
    let mut out: HashMap<usize, Vec<(String, Vec<&Node>)>> = HashMap::new();
    for a in f.of_type(xt::ATTRIBUTE) {
        let name = f
            .node(a.ptr("definition"))
            .and_then(|d| f.node(d.ptr("identifier")))
            .and_then(|i| i.get("string").string())
            .unwrap_or_default();
        let vals = a
            .ptrs("fields")
            .into_iter()
            .filter_map(|i| f.node(i))
            .collect();
        out.entry(a.ptr("owner")).or_default().push((name, vals));
    }
    out
}

/// A text attribute's value: CHAR_VALUES, or UNICODE_VALUES (UTF-16).
fn text_of(f: &XtFile, vals: &[&Node]) -> Option<String> {
    for v in vals {
        match f.name(v.type_id) {
            "CHAR_VALUES" => return v.get("values").string(),
            "UNICODE_VALUES" => {
                let units: Vec<u16> = v.ints("values").into_iter().map(|x| x as u16).collect();
                return Some(
                    String::from_utf16_lossy(&units)
                        .trim_end_matches('\0')
                        .to_string(),
                );
            }
            _ => {}
        }
    }
    None
}

fn reals_of(f: &XtFile, vals: &[&Node]) -> Vec<f64> {
    vals.iter()
        .find(|v| f.name(v.type_id) == "REAL_VALUES")
        .map(|v| v.reals("values"))
        .unwrap_or_default()
}

/// The colour attributes of a node as RGBA: `colour` (three reals 0 to 1) and `translucency`.
fn color_of(
    f: &XtFile,
    attrs: &[(String, Vec<&Node>)],
    colour: &str,
    translucency: &str,
) -> Option<[f64; 4]> {
    let rgb = attrs
        .iter()
        .find(|(n, _)| n == colour)
        .map(|(_, v)| reals_of(f, v))?;
    if rgb.len() < 3 || rgb.iter().take(3).any(|x| !(0.0..=1.0).contains(x)) {
        return None;
    }
    let t = attrs
        .iter()
        .find(|(n, _)| n == translucency)
        .and_then(|(_, v)| reals_of(f, v).first().copied())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    Some([rgb[0], rgb[1], rgb[2], 1.0 - t])
}

/// A body's name: SolidWorks' solid-body name, else Parasolid's.
fn body_name(f: &XtFile, attrs: &[(String, Vec<&Node>)]) -> String {
    for key in [
        "SWIMPLICITBODYNAME_ID_U",
        "SWIMPLICITBODYNAME_ID",
        "SDL/TYSA_UNAME",
        "SDL/TYSA_NAME",
        "ATTRIB_XPARASOLID_NAME",
    ] {
        if let Some(t) = attrs
            .iter()
            .find(|(n, _)| n == key)
            .and_then(|(_, v)| text_of(f, v))
            && !t.trim().is_empty()
        {
            return t;
        }
    }
    String::new()
}

struct Builder<'a> {
    f: &'a XtFile,
    geo: Geo,
    curves: HashMap<usize, CurveId>,
    surfaces: HashMap<usize, SurfId>,
}

type R<T> = Result<T, String>;

impl<'a> Builder<'a> {
    fn node(&self, i: usize) -> R<&'a Node> {
        self.f.node(i).ok_or_else(|| format!("missing node {i}"))
    }
    fn name(&self, n: &Node) -> &'a str {
        self.f.name(n.type_id)
    }
    fn v3(n: &Node, k: &str) -> R<V3> {
        n.vec3(k)
            .ok_or_else(|| format!("node {} has no {k}", n.index))
    }

    fn nurbs_curve(&self, nc: &Node) -> R<BCurve> {
        let dim = nc.int("vertex_dim") as usize;
        let rational = nc.get("rational").bool();
        let flat = self.node(nc.ptr("bspline_vertices"))?.reals("vertices");
        let mult = self.node(nc.ptr("knot_mult"))?.ints("mult");
        let kn = self.node(nc.ptr("knots"))?.reals("knots");
        let nk = nc.int("n_knots") as usize;
        let space = if rational { dim - 1 } else { dim };
        if space != 2 && space != 3 {
            return Err(format!("B-curve with vertex_dim {dim}"));
        }
        let n = nc.int("n_vertices") as usize;
        if flat.len() < n * dim {
            return Err("B-curve control points cut short".into());
        }
        let mut ctrl = Vec::with_capacity(n);
        let mut weights = rational.then(Vec::new);
        for i in 0..n {
            let q = &flat[i * dim..i * dim + dim];
            let w = if rational { q[dim - 1] } else { 1.0 };
            if let Some(ws) = weights.as_mut() {
                ws.push(w);
            }
            ctrl.push([q[0] / w, q[1] / w, if space == 3 { q[2] / w } else { 0.0 }]);
        }
        let mut knots = Vec::new();
        for (i, &k) in mult.iter().take(nk).enumerate() {
            for _ in 0..k {
                knots.push(kn[i]);
            }
        }
        let degree = nc.int("degree") as usize;
        if degree > MAX_DEGREE {
            return Err(format!("B-curve of degree {degree}"));
        }
        Ok(BCurve {
            degree,
            ctrl,
            weights,
            knots,
            closed: nc.get("closed").bool(),
            periodic: nc.get("periodic").bool(),
            dim: space,
        })
    }

    fn nurbs_surface(&self, ns: &Node) -> R<BSurf> {
        let dim = ns.int("vertex_dim") as usize;
        let rational = ns.get("rational").bool();
        let flat = self.node(ns.ptr("bspline_vertices"))?.reals("vertices");
        let knots = |mk: &str, kk: &str, nk: &str| -> R<Vec<f64>> {
            let mult = self.node(ns.ptr(mk))?.ints("mult");
            let kn = self.node(ns.ptr(kk))?.reals("knots");
            let mut out = Vec::new();
            for (i, &k) in mult.iter().take(ns.int(nk) as usize).enumerate() {
                for _ in 0..k {
                    out.push(kn[i]);
                }
            }
            Ok(out)
        };
        let (nu, nv) = (
            ns.int("n_u_vertices") as usize,
            ns.int("n_v_vertices") as usize,
        );
        if flat.len() < nu * nv * dim {
            return Err("B-surface control points cut short".into());
        }
        let mut ctrl = Vec::with_capacity(nu);
        let mut weights = rational.then(Vec::new);
        for i in 0..nu {
            let mut row = Vec::with_capacity(nv);
            let mut wrow = Vec::new();
            for j in 0..nv {
                let o = (i * nv + j) * dim;
                let q = &flat[o..o + dim];
                if rational {
                    let w = q[dim - 1];
                    wrow.push(w);
                    row.push([q[0] / w, q[1] / w, q[2] / w]);
                } else {
                    row.push([q[0], q[1], q[2]]);
                }
            }
            ctrl.push(row);
            if let Some(ws) = weights.as_mut() {
                ws.push(wrow);
            }
        }
        let (du, dv) = (ns.int("u_degree") as usize, ns.int("v_degree") as usize);
        if du.max(dv) > MAX_DEGREE {
            return Err(format!("B-surface of degree {du}×{dv}"));
        }
        Ok(BSurf {
            du,
            dv,
            ctrl,
            weights,
            ku: knots("u_knot_mult", "u_knots", "n_u_knots")?,
            kv: knots("v_knot_mult", "v_knots", "n_v_knots")?,
            u_periodic: ns.get("u_periodic").bool(),
            v_periodic: ns.get("v_periodic").bool(),
            u_closed: ns.get("u_closed").bool(),
            v_closed: ns.get("v_closed").bool(),
            grid: Default::default(),
        })
    }

    fn limit(&self, i: usize) -> R<Option<Limit>> {
        if i == 0 {
            return Ok(None);
        }
        let n = self.node(i)?;
        Ok(Some(Limit {
            kind: n.get("type").char().unwrap_or('?'),
            hvec: n.vecs("hvec"),
        }))
    }

    fn curve(&mut self, i: usize) -> R<CurveId> {
        if let Some(&c) = self.curves.get(&i) {
            return Ok(c);
        }
        let n = self.node(i)?;
        let c = match self.name(n) {
            "LINE" => Curve::Line {
                p: Self::v3(n, "pvec")?,
                d: unit(Self::v3(n, "direction")?),
            },
            "CIRCLE" => Curve::Circle {
                c: Self::v3(n, "centre")?,
                n: unit(Self::v3(n, "normal")?),
                x: unit(Self::v3(n, "x_axis")?),
                r: n.real("radius"),
            },
            "ELLIPSE" => Curve::Ellipse {
                c: Self::v3(n, "centre")?,
                n: unit(Self::v3(n, "normal")?),
                x: unit(Self::v3(n, "x_axis")?),
                r1: n.real("major_radius"),
                r2: n.real("minor_radius"),
            },
            "B_CURVE" => {
                let b = self.nurbs_curve(self.node(n.ptr("nurbs"))?)?;
                if b.dim != 3 {
                    return Err(format!("2D B_CURVE used as a 3D curve (node {i})"));
                }
                Curve::BSpline(b)
            }
            "TRIMMED_CURVE" => {
                let b = n.ptr("basis_curve");
                let basis_sense = self.node(b)?.sense();
                let basis = self.curve(b)?;
                Curve::Trimmed {
                    basis,
                    basis_sense,
                    t0: n.real("parm_1"),
                    t1: n.real("parm_2"),
                }
            }
            "SP_CURVE" => {
                let bc = self.node(n.ptr("b_curve"))?;
                let mut c2 = self.nurbs_curve(self.node(bc.ptr("nurbs"))?)?;
                if c2.dim != 2 {
                    return Err(format!("SP_CURVE with a 3D B-curve (node {i})"));
                }
                let surface = self.surface(n.ptr("surface"))?;
                match &self.geo.surfaces[surface].kind {
                    // Parasolid's spun surface has the profile parameter as u, ours as v.
                    SurfKind::Spun { .. } => {
                        for q in &mut c2.ctrl {
                            *q = [q[1], q[0], 0.0];
                        }
                    }
                    // Its cone has v along the axis, ours along the generator.
                    SurfKind::Cone { angle, .. } => {
                        let k = 1.0 / angle.cos();
                        for q in &mut c2.ctrl {
                            q[1] *= k;
                        }
                    }
                    _ => {}
                }
                Curve::SpCurve {
                    surface,
                    c2,
                    tolerance: n.real("tolerance_to_original"),
                }
            }
            "INTERSECTION" => {
                let ch = self.node(n.ptr("chart"))?;
                let ss = n.ptrs("surface");
                if ss.len() != 2 {
                    return Err(format!("intersection {i} without two surfaces"));
                }
                let s0 = self.surface(ss[0])?;
                let s1 = self.surface(ss[1])?;
                Curve::Intersection {
                    surfaces: [s0, s1],
                    chart: ch.vecs("hvec"),
                    chordal: ch.real("chordal_error"),
                    start: self.limit(n.ptr("start"))?,
                    end: self.limit(n.ptr("end"))?,
                }
            }
            other => return Err(format!("unsupported curve {other} (node {i})")),
        };
        let id = self.geo.add_curve(c);
        self.curves.insert(i, id);
        Ok(id)
    }

    fn surface(&mut self, i: usize) -> R<SurfId> {
        if let Some(&s) = self.surfaces.get(&i) {
            return Ok(s);
        }
        let n = self.node(i)?;
        let sense = n.sense();
        let node = n.int("node_id");
        let kind = match self.name(n) {
            "PLANE" => SurfKind::Plane {
                p: Self::v3(n, "pvec")?,
                n: unit(Self::v3(n, "normal")?),
                x: unit(Self::v3(n, "x_axis")?),
            },
            "CYLINDER" => SurfKind::Cylinder {
                p: Self::v3(n, "pvec")?,
                a: unit(Self::v3(n, "axis")?),
                x: unit(Self::v3(n, "x_axis")?),
                r: n.real("radius"),
            },
            "CONE" => SurfKind::Cone {
                p: Self::v3(n, "pvec")?,
                a: unit(Self::v3(n, "axis")?),
                x: unit(Self::v3(n, "x_axis")?),
                r: n.real("radius"),
                angle: n.real("sin_half_angle").atan2(n.real("cos_half_angle")),
            },
            "SPHERE" => SurfKind::Sphere {
                c: Self::v3(n, "centre")?,
                a: unit(Self::v3(n, "axis")?),
                x: unit(Self::v3(n, "x_axis")?),
                r: n.real("radius"),
            },
            "TORUS" => SurfKind::Torus {
                c: Self::v3(n, "centre")?,
                a: unit(Self::v3(n, "axis")?),
                x: unit(Self::v3(n, "x_axis")?),
                big: n.real("major_radius"),
                r: n.real("minor_radius"),
            },
            "B_SURFACE" => SurfKind::BSpline(self.nurbs_surface(self.node(n.ptr("nurbs"))?)?),
            "SWEPT_SURF" => SurfKind::Swept {
                curve: self.curve(n.ptr("section"))?,
                d: unit(Self::v3(n, "sweep")?),
            },
            "SPUN_SURF" => SurfKind::Spun {
                curve: self.curve(n.ptr("profile"))?,
                c: Self::v3(n, "base")?,
                a: unit(Self::v3(n, "axis")?),
            },
            "OFFSET_SURF" => SurfKind::Offset {
                basis: self.surface(n.ptr("surface"))?,
                d: n.real("offset"),
            },
            "BLENDED_EDGE" => {
                // Blends may refer to each other: register a placeholder first.
                let id = self.geo.add_surface(Surface {
                    kind: SurfKind::BlendBound {
                        boundary: 0,
                        blend: 0,
                    },
                    sense,
                    node,
                    fitted: false,
                });
                self.surfaces.insert(i, id);
                let ss = n.ptrs("surface");
                if ss.len() != 2 {
                    return Err(format!("blend {i} without two supports"));
                }
                let senses = [self.node(ss[0])?.sense(), self.node(ss[1])?.sense()];
                let s0 = self.surface(ss[0])?;
                let s1 = self.surface(ss[1])?;
                let spine_sense = self.node(n.ptr("spine"))?.sense();
                let spine = self.curve(n.ptr("spine"))?;
                let r = n.reals("range");
                self.geo.surfaces[id].kind = SurfKind::Blend {
                    blend_type: n.get("blend_type").char().unwrap_or('?'),
                    surfaces: [s0, s1],
                    senses,
                    spine,
                    spine_sense,
                    range: [
                        r.first().copied().unwrap_or(0.0),
                        r.get(1).copied().unwrap_or(0.0),
                    ],
                    start: self.limit(n.ptr("start"))?,
                    end: self.limit(n.ptr("end"))?,
                };
                return Ok(id);
            }
            "BLEND_BOUND" => {
                let id = self.geo.add_surface(Surface {
                    kind: SurfKind::BlendBound {
                        boundary: 0,
                        blend: 0,
                    },
                    sense,
                    node,
                    fitted: false,
                });
                self.surfaces.insert(i, id);
                let blend = self.surface(n.ptr("blend"))?;
                self.geo.surfaces[id].kind = SurfKind::BlendBound {
                    boundary: n.int("boundary"),
                    blend,
                };
                return Ok(id);
            }
            other => return Err(format!("unsupported surface {other} (node {i})")),
        };
        let id = self.geo.add_surface(Surface {
            kind,
            sense,
            node,
            fitted: false,
        });
        self.surfaces.insert(i, id);
        Ok(id)
    }
}

/// Builds the B-rep of every body not in `hidden`.
pub fn build(f: &XtFile, hidden: &HashSet<usize>) -> Result<Model, String> {
    let mut b = Builder {
        f,
        geo: Geo::default(),
        curves: HashMap::new(),
        surfaces: HashMap::new(),
    };
    let attrs = attributes(f);
    let shell_body = |s: usize| f.node(s).map(|n| n.ptr("body")).unwrap_or(0);
    let face_body = |n: &Node| {
        let s = shell_body(n.ptr("shell"));
        if s != 0 {
            s
        } else {
            shell_body(n.ptr("front_shell"))
        }
    };
    let body_of = |n: &Node| {
        if n.type_id == xt::FACE {
            face_body(n)
        } else {
            n.ptr("owner")
        }
    };

    // node_ids are unique within a body, not a partition: repeats get fresh ids above the
    // highest, visible bodies first.
    let mut next = 1usize;
    for n in &f.nodes {
        let id = n.int("node_id");
        if id >= next as i64 {
            next = id as usize + 1;
        }
    }
    let mut id_of: HashMap<usize, usize> = HashMap::new();
    for t in [xt::FACE, xt::EDGE, xt::VERTEX] {
        let mut ns: Vec<&Node> = f.of_type(t).collect();
        ns.sort_by_key(|n| (hidden.contains(&body_of(n)), n.index));
        let mut seen = HashSet::new();
        for n in ns {
            let own = n.int("node_id").max(0) as usize;
            let id = if seen.insert(own) {
                own
            } else {
                next += 1;
                next - 1
            };
            id_of.insert(n.index, id);
        }
    }

    let mut m = Model::default();
    let vertex = |m: &mut Model, i: usize| -> R<Option<usize>> {
        if i == 0 {
            return Ok(None);
        }
        let n = f.node(i).ok_or("missing vertex")?;
        let id = id_of[&i];
        if let std::collections::btree_map::Entry::Vacant(e) = m.vertices.entry(id) {
            let p = f
                .node(n.ptr("point"))
                .and_then(|pt| pt.vec3("pvec"))
                .ok_or_else(|| format!("vertex {id} has no point"))?;
            e.insert(Vertex {
                id,
                p,
                tolerance: n.get("tolerance").real().unwrap_or(0.0),
            });
        }
        Ok(Some(id))
    };

    for e in f.of_type(xt::EDGE) {
        if hidden.contains(&e.ptr("owner")) {
            continue;
        }
        let fin = b.node(e.ptr("fin"))?;
        if fin.get("sense").char() != Some('+') {
            return Err(format!(
                "edge {}: its positive fin has sense -",
                e.int("node_id")
            ));
        }
        let other = b.node(fin.ptr("other"))?;
        let start = vertex(&mut m, other.ptr("vertex"))?;
        let end = vertex(&mut m, fin.ptr("vertex"))?;
        let mut pcurves = Vec::new();
        for fn_ in [fin, other] {
            if fn_.ptr("curve") != 0 && fn_.ptr("loop") != 0 {
                let cn = b.node(fn_.ptr("curve"))?;
                let face = b.node(fn_.ptr("loop"))?.ptr("face");
                let curve = b.curve(fn_.ptr("curve"))?;
                // a trimmed curve runs the way its basis does, here as on an edge
                let bs = match b.geo.curves[curve] {
                    Curve::Trimmed { basis_sense, .. } => basis_sense,
                    _ => 1.0,
                };
                pcurves.push(PCurve {
                    face: id_of.get(&face).copied().unwrap_or(0),
                    curve,
                    same_sense: cn.sense() * fn_.sense() * bs > 0.0,
                });
            }
        }
        let (curve, same, tolerant) = if e.ptr("curve") != 0 {
            let cn = b.node(e.ptr("curve"))?;
            let c = b.curve(e.ptr("curve"))?;
            let bs = match b.geo.curves[c] {
                Curve::Trimmed { basis_sense, .. } => basis_sense,
                _ => 1.0,
            };
            (c, cn.sense() * bs > 0.0, false)
        } else if let Some(pc) = pcurves.first() {
            (pc.curve, pc.same_sense, true)
        } else {
            return Err(format!("edge {} has no curve", e.int("node_id")));
        };
        let id = id_of[&e.index];
        m.edges.insert(
            id,
            Edge {
                id,
                v: match (start, end) {
                    (None, None) => None,
                    (Some(a), Some(z)) => Some([a, z]),
                    _ => return Err(format!("edge {id} has one vertex")),
                },
                curve,
                same_sense: same,
                tolerance: e.get("tolerance").real().unwrap_or(0.0),
                pcurves,
                tolerant,
            },
        );
    }

    let mut face_shell = HashMap::new();
    for fnode in f.of_type(xt::FACE) {
        if hidden.contains(&face_body(fnode)) {
            continue;
        }
        let sn = b.node(fnode.ptr("surface"))?;
        let surface = b.surface(fnode.ptr("surface"))?;
        let mut loops = Vec::new();
        let mut l = fnode.ptr("loop");
        let mut guard = 0;
        while l != 0 {
            let ln = b.node(l)?;
            let first = ln.ptr("fin");
            let mut x = first;
            let mut lp = Loop::default();
            loop {
                let fin = b.node(x)?;
                if fin.ptr("edge") != 0 {
                    lp.coedges.push(Coedge {
                        edge: id_of[&fin.ptr("edge")],
                        sense: fin.get("sense").char() == Some('+'),
                    });
                } else {
                    lp.vertex = vertex(&mut m, fin.ptr("vertex"))?;
                }
                x = fin.ptr("forward");
                guard += 1;
                if x == first || x == 0 || guard > 10_000_000 {
                    break;
                }
            }
            loops.push(lp);
            l = ln.ptr("next");
        }
        let id = id_of[&fnode.index];
        face_shell.insert(id, (fnode.ptr("shell"), fnode.ptr("front_shell")));
        let color = attrs
            .get(&fnode.index)
            .and_then(|a| color_of(f, a, "SDL/TYSA_COLOUR", "SDL/TYSA_TRANSLUCENCY"));
        m.faces.push(Face {
            id,
            source: id,
            surface,
            same_sense: sn.sense() * fnode.sense() > 0.0,
            loops,
            color,
        });
    }
    for v in f.of_type(xt::VERTEX) {
        if !hidden.contains(&v.ptr("owner")) {
            vertex(&mut m, v.index)?;
        }
    }
    if !hidden.is_empty() {
        let used: HashSet<usize> = m
            .faces
            .iter()
            .flat_map(|f| {
                f.loops
                    .iter()
                    .flat_map(|l| l.coedges.iter().map(|c| c.edge))
            })
            .collect();
        m.edges.retain(|id, _| used.contains(id));
    }

    for bn in f.of_type(xt::BODY) {
        if hidden.contains(&bn.index) {
            continue;
        }
        let mut regions = Vec::new();
        let mut r = bn.ptr("region");
        while r != 0 {
            let rn = b.node(r)?;
            let mut shells = Vec::new();
            let mut s = rn.ptr("shell");
            while s != 0 {
                let mut sf = ShellFaces::default();
                for face in &m.faces {
                    let (back, front) = face_shell[&face.id];
                    if back == s {
                        sf.faces.push(face.id);
                    } else if front == s {
                        sf.reversed.push(face.id);
                    }
                }
                shells.push(sf);
                s = b.node(s)?.ptr("next");
            }
            regions.push(Region {
                solid: rn.get("type").char() == Some('S'),
                shells,
            });
            r = rn.ptr("next");
        }
        regions.retain(|r| r.solid || !r.shells.is_empty());
        let a = attrs.get(&bn.index).map(Vec::as_slice).unwrap_or(&[]);
        m.bodies.push(Body {
            body_type: bn.int("body_type"),
            regions,
            name: body_name(f, a),
            color: color_of(f, a, "SDL/TYSA_COLOUR_2", "SDL/TYSA_TRANSLUCENCY_2")
                .or_else(|| color_of(f, a, "SDL/TYSA_COLOUR", "SDL/TYSA_TRANSLUCENCY")),
        });
    }
    m.geo = b.geo;
    m.next_id = next
        .max(m.vertices.keys().max().copied().unwrap_or(0))
        .max(m.edges.keys().max().copied().unwrap_or(0))
        .max(m.faces.iter().map(|f| f.id).max().unwrap_or(0));
    Ok(m)
}

/// What an edge's curve is, for reports: `SpCurve on Blend`, `Intersection of Offset × Plane`.
pub fn describe(m: &Model, e: &Edge) -> String {
    let surf = |s: SurfId| {
        let k = &m.geo.surfaces[s].kind;
        let name = format!("{k:?}");
        let name: String = name.chars().take_while(|c| c.is_alphanumeric()).collect();
        if m.geo.surfaces[s].fitted {
            format!("fitted {name}")
        } else {
            name
        }
    };
    let mut c = e.curve;
    if let Curve::Trimmed { basis, .. } = m.geo.curves[c] {
        c = basis;
    }
    let what = match &m.geo.curves[c] {
        Curve::SpCurve { surface, .. } => format!("SP-curve on {}", surf(*surface)),
        Curve::Intersection { surfaces, .. } => format!(
            "intersection of {} × {}",
            surf(surfaces[0]),
            surf(surfaces[1])
        ),
        other => format!("{other:?}").chars().take(20).collect(),
    };
    format!("{what}{}", if e.tolerant { ", tolerant" } else { "" })
}
