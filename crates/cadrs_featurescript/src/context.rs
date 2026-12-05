//! The modelling context: the bodies and sketches a script has made in a kernel session, the
//! queries that find their topology, and the standard library's operations (`op…`) and
//! evaluations (`ev…`) on them. FeatureScript's lengths are metres; the kernel's are mm.

use std::collections::HashMap;
use std::rc::Rc;

use cadrs_kernel::{
    Axis, BodyClass, BodyId, BoolOp, ChamferSpec, Curve2, CurveKind, DefaultKernel, EdgeId,
    EdgeInfo, ExtrudeEnd, ExtrudeSpec, FaceId, FaceInfo, Kernel, KernelError, Loop, Origin, Plane,
    Primitive, Profile, Region, SurfaceKind, VertexInfo,
};
use nalgebra::{
    Isometry3, Matrix3, Point2, Point3, Rotation3, Translation3, Unit, UnitQuaternion, Vector3,
};

use crate::interp::Interp;
use crate::query::{Entity, EntityType, Query};
use crate::stdlib::{self, angle, items, length, line_value, number, plane_value, vec3};
use crate::value::{Dim, Value};

/// Millimetres in a metre.
const MM: f64 = 1000.0;

const GEOMETRY: &[&str] = &[
    "qNothing",
    "qEverything",
    "qCreatedBy",
    "qOwnedByBody",
    "qUnion",
    "qIntersection",
    "qSubtraction",
    "qEntityFilter",
    "qBodyType",
    "qAdjacent",
    "qNthElement",
    "qSketchRegion",
    "qCapEntity",
    "qHasAttributeWithValue",
    "qAllModifiableSolidBodies",
    "evaluateQuery",
    "evVolume",
    "evArea",
    "evLength",
    "evBox3d",
    "evPlane",
    "evSurfaceDefinition",
    "evCurveDefinition",
    "evVertexPoint",
    "evApproximateCentroid",
    "evEdgeTangentLine",
    "evFaceTangentPlane",
    "evDistance",
    "fCuboid",
    "fCylinder",
    "fCone",
    "opSphere",
    "opTransform",
    "opPattern",
    "opBoolean",
    "opExtrude",
    "opRevolve",
    "opFillet",
    "opChamfer",
    "opShell",
    "opDraft",
    "opLoft",
    "opSweep",
    "opPolyline",
    "opDeleteBodies",
    "newSketchOnPlane",
    "skLineSegment",
    "skArc",
    "skCircle",
    "skEllipse",
    "skFitSpline",
    "skSolve",
    "setAttribute",
];

pub fn knows(name: &str) -> bool {
    GEOMETRY.contains(&name)
}

type R<T> = Result<T, String>;

/// An entity's attributes: name and value, as they print.
type Attributes = Vec<(Rc<str>, Rc<str>)>;

/// A closed loop of sketch curves and the polygon that stands for it.
type SketchLoop = (Vec<Curve2>, Vec<Point2<f64>>);

fn kernel<T>(r: Result<T, KernelError>) -> R<T> {
    r.map_err(|e| e.to_string())
}

/// A body's place in the context: it keeps its slot through the operations that change it.
#[derive(Default)]
struct Slot {
    body: Option<BodyId>,
    /// The id of the operation that made it.
    created: Vec<Rc<str>>,
    /// The body it is a piece of, where an operation cut that one apart.
    split_from: Option<u32>,
    faces: Option<Rc<Vec<FaceInfo>>>,
    edges: Option<Rc<Vec<EdgeInfo>>>,
    vertices: Option<Rc<Vec<VertexInfo>>>,
    /// The kernel's further edges along each edge that stands for several.
    chains: HashMap<u32, Vec<EdgeId>>,
}

struct Sketch {
    id: Vec<Rc<str>>,
    plane: Plane,
    curves: Vec<Curve2>,
    /// Its regions once solved, and how many loops each lies inside.
    regions: Vec<(Region, usize)>,
}

/// An extrude's caps: the operation, the body's slot, and its start and end faces.
struct Caps {
    id: Vec<Rc<str>>,
    slot: u32,
    start: Vec<FaceId>,
    end: Vec<FaceId>,
}

pub struct Context {
    pub kernel: DefaultKernel,
    slots: Vec<Slot>,
    sketches: Vec<Sketch>,
    caps: Vec<Caps>,
    attributes: HashMap<Entity, Attributes>,
}

impl Default for Context {
    fn default() -> Self {
        Self::new()
    }
}

fn id_of(v: &Value) -> R<Vec<Rc<str>>> {
    items(v)?
        .iter()
        .map(|p| match p {
            Value::Str(s) => Ok(s.clone()),
            other => Err(format!("an id with {} in it", other.kind())),
        })
        .collect()
}

fn query_of(v: &Value) -> R<Rc<Query>> {
    match v {
        Value::Query(q) => Ok(q.clone()),
        other => Err(format!("expected a query, not {}", other.kind())),
    }
}

fn entity_type(v: &Value) -> R<EntityType> {
    match v {
        Value::Enum(_, name) => {
            EntityType::parse(name).ok_or_else(|| format!("no entity type {name}"))
        }
        other => Err(format!("expected an EntityType, not {}", other.kind())),
    }
}

fn enum_name(v: Option<&Value>) -> Option<&str> {
    match v {
        Some(Value::Enum(_, name)) => Some(name),
        _ => None,
    }
}

fn field<'a>(def: &'a Value, name: &str) -> R<&'a Value> {
    match def.get(name) {
        Some(Value::Undefined) | None => Err(format!("needs `{name}`")),
        Some(v) => Ok(v),
    }
}

/// A point in the kernel's mm from a vector of lengths.
fn point(v: &Value) -> R<Point3<f64>> {
    let (p, d) = vec3(v)?;
    if d != Dim::LENGTH && p != [0.0; 3] {
        return Err(format!("expected a point with units, not {v}"));
    }
    Ok(Point3::new(p[0] * MM, p[1] * MM, p[2] * MM))
}

fn direction(v: &Value) -> R<Unit<Vector3<f64>>> {
    let (d, _) = vec3(v)?;
    let d = Vector3::new(d[0], d[1], d[2]);
    if d.norm() < 1e-300 {
        return Err("a direction of no length".into());
    }
    Ok(Unit::new_normalize(d))
}

fn point_value(p: &Point3<f64>) -> Value {
    Value::vector(&[p.x / MM, p.y / MM, p.z / MM], Dim::LENGTH)
}

fn dir_value(d: &Vector3<f64>) -> Value {
    Value::vector(&[d.x, d.y, d.z], Dim::NONE)
}

fn plane_of(v: &Value) -> R<Plane> {
    let normal = direction(field(v, "normal")?)?;
    let x = direction(field(v, "x")?)?;
    Ok(Plane {
        origin: point(field(v, "origin")?)?,
        x_dir: x,
        normal,
    })
}

fn plane_to_value(p: &Plane) -> Value {
    plane_value(
        point_value(&p.origin),
        dir_value(&p.normal),
        dir_value(&p.x_dir),
    )
}

fn coord_system(origin: &Point3<f64>, x: &Vector3<f64>, z: &Vector3<f64>) -> Value {
    Value::tagged_map(
        [
            ("origin", point_value(origin)),
            ("xAxis", dir_value(x)),
            ("zAxis", dir_value(z)),
        ],
        Some("CoordSystem"),
    )
}

/// Points along a sketch curve, for boxes and for telling which loop lies in which.
fn sample(c: &Curve2, n: usize) -> Vec<Point2<f64>> {
    let arc = |center: &Point2<f64>, rx: f64, ry: f64, rot: f64, start: f64, sweep: f64| {
        (0..=n)
            .map(|i| {
                let t = start + sweep * i as f64 / n as f64;
                let (x, y) = (rx * t.cos(), ry * t.sin());
                Point2::new(
                    center.x + x * rot.cos() - y * rot.sin(),
                    center.y + x * rot.sin() + y * rot.cos(),
                )
            })
            .collect()
    };
    match c {
        Curve2::Line { a, b, .. } => vec![*a, *b],
        Curve2::Arc {
            center,
            radius,
            start_angle,
            sweep,
            ..
        } => arc(center, *radius, *radius, 0.0, *start_angle, *sweep),
        Curve2::Circle { center, radius, .. } => arc(
            center,
            radius.abs(),
            radius.abs(),
            0.0,
            0.0,
            std::f64::consts::TAU,
        ),
        Curve2::EllipseArc {
            center,
            major_radius,
            minor_radius,
            rotation,
            start,
            sweep,
            ..
        } => arc(
            center,
            *major_radius,
            *minor_radius,
            *rotation,
            *start,
            *sweep,
        ),
        other => (0..=n)
            .map(|i| other.point_at(i as f64 / n as f64))
            .collect(),
    }
}

fn closed_alone(c: &Curve2) -> bool {
    match c {
        Curve2::Circle { .. } => true,
        Curve2::EllipseArc { sweep, .. } => (sweep.abs() - std::f64::consts::TAU).abs() < 1e-12,
        Curve2::Spline { .. } => (c.start() - c.end()).norm() < 1e-9,
        _ => false,
    }
}

fn polygon_area(p: &[Point2<f64>]) -> f64 {
    (0..p.len())
        .map(|i| {
            let (a, b) = (p[i], p[(i + 1) % p.len()]);
            0.5 * (a.x * b.y - b.x * a.y)
        })
        .sum()
}

fn inside(p: &Point2<f64>, poly: &[Point2<f64>]) -> bool {
    let mut hit = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            hit = !hit;
        }
    }
    hit
}

fn reversed(c: &Curve2) -> Curve2 {
    match c.clone() {
        Curve2::Line { a, b, source } => Curve2::Line { a: b, b: a, source },
        Curve2::Arc {
            center,
            radius,
            start_angle,
            sweep,
            source,
        } => Curve2::Arc {
            center,
            radius,
            start_angle: start_angle + sweep,
            sweep: -sweep,
            source,
        },
        Curve2::Circle {
            center,
            radius,
            source,
        } => Curve2::Circle {
            center,
            radius: -radius,
            source,
        },
        Curve2::EllipseArc {
            center,
            major_radius,
            minor_radius,
            rotation,
            start,
            sweep,
            source,
        } => Curve2::EllipseArc {
            center,
            major_radius,
            minor_radius,
            rotation,
            start: start + sweep,
            sweep: -sweep,
            source,
        },
        Curve2::Spline {
            degree,
            knots,
            mut poles,
            mut weights,
            source,
        } => {
            let ends = knots.first().copied().unwrap_or(0.0) + knots.last().copied().unwrap_or(0.0);
            poles.reverse();
            weights.reverse();
            Curve2::Spline {
                degree,
                knots: knots.iter().rev().map(|k| ends - k).collect(),
                poles,
                weights,
                source,
            }
        }
        other => other,
    }
}

/// The closed loops a sketch's curves chain into, each counter-clockwise, with its polygon.
fn loops_of(curves: &[Curve2]) -> R<Vec<SketchLoop>> {
    const JOIN: f64 = 1e-6;
    let mut left: Vec<Curve2> = curves.to_vec();
    let mut out = Vec::new();
    while let Some(first) = left.pop() {
        let mut chain = vec![first];
        // (A chain that doesn't close bounds no region: a sweep's path, a construction line.)
        let mut open = false;
        if !closed_alone(&chain[0]) {
            loop {
                let pts = sample(&chain[0], 1);
                let start = pts[0];
                let end = *sample(chain.last().unwrap(), 1).last().unwrap();
                if chain.len() > 1 && (end - start).norm() < JOIN {
                    break;
                }
                let next = left.iter().position(|c| {
                    let p = sample(c, 1);
                    (p[0] - end).norm() < JOIN || (p[p.len() - 1] - end).norm() < JOIN
                });
                let Some(i) = next else {
                    open = true;
                    break;
                };
                let c = left.remove(i);
                let p = sample(&c, 1);
                chain.push(if (p[0] - end).norm() < JOIN {
                    c
                } else {
                    reversed(&c)
                });
            }
        }
        if open {
            continue;
        }
        let mut poly: Vec<Point2<f64>> = Vec::new();
        for c in &chain {
            let s = sample(c, 48);
            poly.extend_from_slice(&s[..s.len() - 1]);
        }
        if polygon_area(&poly) < 0.0 {
            chain = chain.iter().rev().map(reversed).collect();
            poly.reverse();
        }
        out.push((chain, poly));
    }
    Ok(out)
}

impl Context {
    pub fn new() -> Context {
        let mut kernel = DefaultKernel::new();
        // FeatureScript is Onshape's: its unions and tolerances are Parasolid's (process-wide).
        kernel
            .set_rules(cadrs_kernel::native::tol::KernelRules::Onshape)
            .expect("Onshape's tolerances are valid");
        Context {
            kernel,
            slots: Vec::new(),
            sketches: Vec::new(),
            caps: Vec::new(),
            attributes: HashMap::new(),
        }
    }

    /// The body with its faces on one surface merged, as Parasolid leaves a result (two halves
    /// of a disc are one face); the body as it is where they don't merge.
    fn merged(&mut self, body: BodyId) -> BodyId {
        match self.kernel.simplify(body) {
            Ok(r) if r.bodies.len() == 1 => {
                self.kernel.release(body);
                r.bodies[0]
            }
            _ => body,
        }
    }

    /// The bodies the script has left, in the order they were made.
    pub fn bodies_left(&self) -> Vec<BodyId> {
        self.slots.iter().filter_map(|s| s.body).collect()
    }

    fn body(&self, slot: u32) -> R<BodyId> {
        self.slots
            .get(slot as usize)
            .and_then(|s| s.body)
            .ok_or_else(|| "a body that is gone".to_string())
    }

    fn add(&mut self, body: BodyId, id: &[Rc<str>]) -> u32 {
        self.slots.push(Slot {
            body: Some(body),
            created: id.to_vec(),
            ..Slot::default()
        });
        self.slots.len() as u32 - 1
    }

    /// Puts another body in a slot (the same body, changed), or empties it.
    fn replace(&mut self, slot: u32, body: Option<BodyId>, keep_ids: bool) {
        let s = &mut self.slots[slot as usize];
        if let Some(old) = s.body
            && Some(old) != body
        {
            self.kernel.release(old);
        }
        s.body = body;
        s.faces = None;
        s.edges = None;
        s.vertices = None;
        if !keep_ids {
            self.attributes.retain(|e, _| e.body() != Some(slot));
            self.caps.retain(|c| c.slot != slot);
        }
    }

    fn faces(&mut self, slot: u32) -> R<Rc<Vec<FaceInfo>>> {
        if self.slots[slot as usize].faces.is_none() {
            let f = kernel(self.kernel.faces(self.body(slot)?))?;
            self.slots[slot as usize].faces = Some(Rc::new(f));
        }
        Ok(self.slots[slot as usize].faces.clone().unwrap())
    }

    /// The body's edges as Parasolid has them: none along a closed face's seam.
    fn edges(&mut self, slot: u32) -> R<Rc<Vec<EdgeInfo>>> {
        if self.slots[slot as usize].edges.is_none() {
            self.read_topology(slot)?;
        }
        Ok(self.slots[slot as usize].edges.clone().unwrap())
    }

    /// The body's vertices as Parasolid has them: none on a ring, none at a sphere's pole.
    fn vertices(&mut self, slot: u32) -> R<Rc<Vec<VertexInfo>>> {
        if self.slots[slot as usize].vertices.is_none() {
            self.read_topology(slot)?;
        }
        Ok(self.slots[slot as usize].vertices.clone().unwrap())
    }

    fn read_topology(&mut self, slot: u32) -> R<()> {
        let body = self.body(slot)?;
        let faces = self.faces(slot)?;
        let mut edges = kernel(self.kernel.edges(body))?;
        let mut vertices = kernel(self.kernel.vertices(body))?;
        let seam = |e: &EdgeInfo| {
            e.curve == CurveKind::Degenerate || (e.faces[0].is_some() && e.faces[0] == e.faces[1])
        };
        let seams: Vec<EdgeInfo> = edges.iter().filter(|e| seam(e)).cloned().collect();
        edges.retain(|e| !seam(e));
        let all_edges: Vec<Vec<EdgeId>> = vertices.iter().map(|v| v.edges.clone()).collect();
        for v in &mut vertices {
            v.edges.retain(|id| edges.iter().any(|e| e.id == *id));
        }
        // Two edges that run on through a vertex along one curve are one edge to Parasolid:
        // the vertex is only where the kernel's seam crosses.
        let mut chains: HashMap<u32, Vec<EdgeId>> = HashMap::new();
        let mut gone = vec![false; vertices.len()];
        for vi in 0..vertices.len() {
            let [a, b] = vertices[vi].edges[..] else {
                continue;
            };
            if a == b {
                continue;
            }
            let (Some(ia), Some(ib)) = (
                edges.iter().position(|e| e.id == a),
                edges.iter().position(|e| e.id == b),
            ) else {
                continue;
            };
            let (ea, eb) = (edges[ia].clone(), edges[ib].clone());
            let same_faces = (ea.faces[0] == eb.faces[0] && ea.faces[1] == eb.faces[1])
                || (ea.faces[0] == eb.faces[1] && ea.faces[1] == eb.faces[0]);
            if !same_faces || ea.curve != eb.curve {
                continue;
            }
            let at = vertices[vi].point;
            let near = |p: &Point3<f64>| (p - at).norm() < 1e-7;
            // `ea` run toward the vertex, `eb` away from it.
            let (start, start_tangent, into) = if near(&ea.end) {
                (ea.start, ea.start_tangent, ea.end_tangent)
            } else if near(&ea.start) {
                (ea.end, -ea.end_tangent, -ea.start_tangent)
            } else {
                continue;
            };
            let (end, end_tangent, out) = if near(&eb.start) {
                (eb.end, eb.end_tangent, eb.start_tangent)
            } else if near(&eb.end) {
                (eb.start, -eb.start_tangent, -eb.end_tangent)
            } else {
                continue;
            };
            if into.norm() < 1e-12
                || out.norm() < 1e-12
                || into.normalize().dot(&out.normalize()) < 1.0 - 1e-9
            {
                continue;
            }
            if let (Some(p), Some(q)) = (&ea.circle, &eb.circle)
                && ((p.center - q.center).norm() > 1e-5 || (p.radius - q.radius).abs() > 1e-5)
            {
                continue;
            }
            let length = ea.length + eb.length;
            let mid = match (&ea.curve, &ea.circle) {
                (CurveKind::Line, _) => nalgebra::center(&start, &end),
                (CurveKind::Circle, Some(c)) if c.radius > 0.0 => {
                    let r = start - c.center;
                    let turn = if c.normal.cross(&r).dot(&start_tangent) < 0.0 {
                        -1.0
                    } else {
                        1.0
                    };
                    let half = turn * length / (2.0 * c.radius);
                    c.center + Rotation3::from_axis_angle(&c.normal, half) * r
                }
                _ => at,
            };
            let merged = EdgeInfo {
                length,
                start,
                end,
                mid,
                start_tangent,
                end_tangent,
                ..ea
            };
            let mut chain = chains.remove(&(a.0 as u32)).unwrap_or_default();
            chain.push(b);
            chain.extend(chains.remove(&(b.0 as u32)).unwrap_or_default());
            chains.insert(a.0 as u32, chain);
            edges[ia] = merged;
            edges.remove(ib);
            gone[vi] = true;
            for v in &mut vertices {
                for id in &mut v.edges {
                    if *id == b {
                        *id = a;
                    }
                }
            }
        }
        let mut index = 0;
        vertices.retain(|v| {
            let i = index;
            index += 1;
            if gone[i] {
                return false;
            }
            let mut around = v.edges.clone();
            around.sort_by_key(|e| e.0);
            around.dedup();
            match around[..] {
                // Where only seams end: a cone's apex is a vertex, a pole is not.
                [] => seams
                    .iter()
                    .filter(|e| all_edges[i].contains(&e.id))
                    .flat_map(|e| e.faces.iter().flatten())
                    .filter_map(|f| faces.iter().find(|x| x.id == *f))
                    .any(|f| {
                        f.kind == SurfaceKind::Cone
                            && f.axis
                                .as_ref()
                                .is_some_and(|a| (v.point - a.origin).cross(&a.dir).norm() < 1e-7)
                    }),
                [one] => edges
                    .iter()
                    .find(|e| e.id == one)
                    .is_none_or(|e| (e.start - e.end).norm() > 1e-9),
                _ => true,
            }
        });
        self.slots[slot as usize].chains = chains;
        let s = &mut self.slots[slot as usize];
        s.edges = Some(Rc::new(edges));
        s.vertices = Some(Rc::new(vertices));
        Ok(())
    }

    fn face(&mut self, slot: u32, face: u32) -> R<FaceInfo> {
        self.faces(slot)?
            .iter()
            .find(|f| f.id.0 as u32 == face)
            .cloned()
            .ok_or_else(|| "a face that is gone".to_string())
    }

    fn edge(&mut self, slot: u32, edge: u32) -> R<EdgeInfo> {
        self.edges(slot)?
            .iter()
            .find(|e| e.id.0 as u32 == edge)
            .cloned()
            .ok_or_else(|| "an edge that is gone".to_string())
    }

    /// A body's parts of one type.
    fn parts(&mut self, slot: u32, ty: EntityType) -> R<Vec<Entity>> {
        if self.slots[slot as usize].body.is_none() {
            return Ok(Vec::new());
        }
        Ok(match ty {
            EntityType::Body => vec![Entity::Body(slot)],
            EntityType::Face => self
                .faces(slot)?
                .iter()
                .map(|f| Entity::Face(slot, f.id.0 as u32))
                .collect(),
            EntityType::Edge => self
                .edges(slot)?
                .iter()
                .filter(|e| e.curve != CurveKind::Degenerate)
                .map(|e| Entity::Edge(slot, e.id.0 as u32))
                .collect(),
            EntityType::Vertex => self
                .vertices(slot)?
                .iter()
                .map(|v| Entity::Vertex(slot, v.id.0 as u32))
                .collect(),
        })
    }

    fn parts_of_types(&mut self, slot: u32, ty: Option<EntityType>) -> R<Vec<Entity>> {
        match ty {
            Some(t) => self.parts(slot, t),
            None => {
                let mut out = Vec::new();
                for t in [
                    EntityType::Body,
                    EntityType::Face,
                    EntityType::Edge,
                    EntityType::Vertex,
                ] {
                    out.extend(self.parts(slot, t)?);
                }
                Ok(out)
            }
        }
    }

    fn live(&self, e: &Entity) -> bool {
        match e {
            Entity::Region(s, r) => self
                .sketches
                .get(*s as usize)
                .is_some_and(|sk| (*r as usize) < sk.regions.len()),
            Entity::Curve(s, c) => self
                .sketches
                .get(*s as usize)
                .is_some_and(|sk| (*c as usize) < sk.curves.len()),
            other => other
                .body()
                .and_then(|b| self.slots.get(b as usize))
                .is_some_and(|s| s.body.is_some()),
        }
    }

    /// What a query finds now, in order and once each.
    pub fn evaluate(&mut self, q: &Query) -> R<Vec<Entity>> {
        let mut out = self.evaluate_raw(q)?;
        let mut seen = std::collections::HashSet::new();
        out.retain(|e| seen.insert(*e));
        Ok(out)
    }

    fn evaluate_raw(&mut self, q: &Query) -> R<Vec<Entity>> {
        Ok(match q {
            Query::Nothing => Vec::new(),
            Query::Everything(ty) => {
                let mut out = Vec::new();
                for slot in 0..self.slots.len() as u32 {
                    out.extend(self.parts_of_types(slot, *ty)?);
                }
                out
            }
            Query::Entities(list) => {
                let mut out = Vec::new();
                for e in list.iter().filter(|e| self.live(e)) {
                    out.push(*e);
                    if let Entity::Body(b) = e {
                        out.extend(
                            (0..self.slots.len() as u32)
                                .filter(|s| {
                                    let s = &self.slots[*s as usize];
                                    s.split_from == Some(*b) && s.body.is_some()
                                })
                                .map(Entity::Body),
                        );
                    }
                }
                out
            }
            Query::CreatedBy(id, ty) => {
                let mut out = Vec::new();
                for slot in 0..self.slots.len() as u32 {
                    if self.slots[slot as usize].created.starts_with(id) {
                        out.extend(self.parts_of_types(slot, *ty)?);
                    }
                }
                if ty.is_none_or(|t| t == EntityType::Face) {
                    for (s, sk) in self.sketches.iter().enumerate() {
                        if sk.id.starts_with(id) {
                            out.extend(
                                (0..sk.regions.len()).map(|r| Entity::Region(s as u32, r as u32)),
                            );
                        }
                    }
                }
                if ty.is_none_or(|t| t == EntityType::Edge) {
                    for (s, sk) in self.sketches.iter().enumerate() {
                        if sk.id.starts_with(id) {
                            out.extend(
                                (0..sk.curves.len()).map(|c| Entity::Curve(s as u32, c as u32)),
                            );
                        }
                    }
                }
                out
            }
            Query::OwnedByBody(inner, ty) => {
                let mut out = Vec::new();
                let mut bodies = Vec::new();
                for e in self.evaluate(inner)? {
                    if let Some(b) = e.body()
                        && !bodies.contains(&b)
                    {
                        bodies.push(b);
                    }
                }
                for b in bodies {
                    out.extend(self.parts_of_types(b, *ty)?);
                }
                out
            }
            Query::Union(parts) => {
                let mut out = Vec::new();
                for p in parts {
                    out.extend(self.evaluate(p)?);
                }
                out
            }
            Query::Intersection(parts) => {
                let mut out: Option<Vec<Entity>> = None;
                for p in parts {
                    let found = self.evaluate(p)?;
                    out = Some(match out {
                        None => found,
                        Some(prev) => prev.into_iter().filter(|e| found.contains(e)).collect(),
                    });
                }
                out.unwrap_or_default()
            }
            Query::Subtraction(a, b) => {
                let minus = self.evaluate(b)?;
                let mut out = self.evaluate(a)?;
                out.retain(|e| !minus.contains(e));
                out
            }
            Query::EntityFilter(inner, ty) => {
                let mut out = self.evaluate(inner)?;
                out.retain(|e| e.entity_type() == *ty);
                out
            }
            Query::BodyType(inner, kind) => {
                let mut out = Vec::new();
                for e in self.evaluate(inner)? {
                    let Entity::Body(b) = e else { continue };
                    let class = kernel(self.kernel.body_class(self.body(b)?))?;
                    let name = match class {
                        BodyClass::Solid => "SOLID",
                        BodyClass::Sheet => "SHEET",
                        BodyClass::Wire => "WIRE",
                        BodyClass::Point => "POINT",
                        _ => "",
                    };
                    if name == &**kind {
                        out.push(e);
                    }
                }
                out
            }
            Query::Nth(inner, n) => self.evaluate(inner)?.into_iter().skip(*n).take(1).collect(),
            Query::Adjacent(inner, _by_edge, ty) => {
                let mut out = Vec::new();
                for e in self.evaluate(inner)? {
                    out.extend(self.adjacent(e, *ty)?);
                }
                out
            }
            Query::SketchRegion(id, outermost) => {
                let mut out = Vec::new();
                for (s, sk) in self.sketches.iter().enumerate() {
                    if !sk.id.starts_with(id) {
                        continue;
                    }
                    for (r, (_, depth)) in sk.regions.iter().enumerate() {
                        if !*outermost || *depth == 0 {
                            out.push(Entity::Region(s as u32, r as u32));
                        }
                    }
                }
                out
            }
            Query::CapEntity(id, start, ty) => {
                if ty.is_some_and(|t| t != EntityType::Face) {
                    return Ok(Vec::new());
                }
                let mut out = Vec::new();
                for c in &self.caps {
                    if c.id.starts_with(id) {
                        let faces = if *start { &c.start } else { &c.end };
                        out.extend(faces.iter().map(|f| Entity::Face(c.slot, f.0 as u32)));
                    }
                }
                out
            }
            Query::HasAttributeWithValue(inner, name, value) => {
                let mut out = self.evaluate(inner)?;
                out.retain(|e| {
                    self.attributes
                        .get(e)
                        .is_some_and(|a| a.iter().any(|(n, v)| n == name && v == value))
                });
                out
            }
        })
    }

    fn adjacent(&mut self, e: Entity, ty: EntityType) -> R<Vec<Entity>> {
        let Some(slot) = e.body() else {
            return Ok(Vec::new());
        };
        let (edges, vertices) = (self.edges(slot)?, self.vertices(slot)?);
        let edges_of_face = |f: u32| -> Vec<u32> {
            edges
                .iter()
                .filter(|ed| {
                    ed.curve != CurveKind::Degenerate
                        && ed.faces.iter().flatten().any(|x| x.0 as u32 == f)
                })
                .map(|ed| ed.id.0 as u32)
                .collect()
        };
        let vertices_of_edges = |es: &[u32]| -> Vec<u32> {
            vertices
                .iter()
                .filter(|v| v.edges.iter().any(|x| es.contains(&(x.0 as u32))))
                .map(|v| v.id.0 as u32)
                .collect()
        };
        Ok(match (e, ty) {
            (Entity::Face(_, f), EntityType::Edge) => edges_of_face(f)
                .into_iter()
                .map(|i| Entity::Edge(slot, i))
                .collect(),
            (Entity::Face(_, f), EntityType::Vertex) => vertices_of_edges(&edges_of_face(f))
                .into_iter()
                .map(|i| Entity::Vertex(slot, i))
                .collect(),
            (Entity::Face(_, f), EntityType::Face) => {
                let mine = edges_of_face(f);
                let mut out = Vec::new();
                for ed in edges.iter().filter(|ed| mine.contains(&(ed.id.0 as u32))) {
                    for x in ed.faces.iter().flatten() {
                        if x.0 as u32 != f {
                            out.push(Entity::Face(slot, x.0 as u32));
                        }
                    }
                }
                out
            }
            (Entity::Edge(_, i), EntityType::Vertex) => vertices_of_edges(&[i])
                .into_iter()
                .map(|v| Entity::Vertex(slot, v))
                .collect(),
            (Entity::Edge(_, i), EntityType::Face) => edges
                .iter()
                .filter(|ed| ed.id.0 as u32 == i)
                .flat_map(|ed| ed.faces.iter().flatten())
                .map(|f| Entity::Face(slot, f.0 as u32))
                .collect(),
            (Entity::Vertex(_, v), EntityType::Edge) => vertices
                .iter()
                .filter(|x| x.id.0 as u32 == v)
                .flat_map(|x| x.edges.iter())
                .map(|ed| Entity::Edge(slot, ed.0 as u32))
                .collect(),
            _ => Vec::new(),
        })
    }

    /// The slots of the bodies a query finds (a body's parts name their body).
    fn bodies(&mut self, q: &Value) -> R<Vec<u32>> {
        let mut out = Vec::new();
        for e in self.evaluate(&*query_of(q)?)? {
            if let Entity::Body(b) = e
                && !out.contains(&b)
            {
                out.push(b);
            }
        }
        Ok(out)
    }

    fn one(&mut self, q: &Value, what: &str) -> R<Entity> {
        self.evaluate(&*query_of(q)?)?
            .first()
            .copied()
            .ok_or_else(|| format!("no {what} found"))
    }

    /// A sketch region's points in space.
    fn region_points(&self, s: u32, r: u32) -> Vec<Point3<f64>> {
        let sk = &self.sketches[s as usize];
        let y = sk.plane.normal.cross(&sk.plane.x_dir);
        sk.regions[r as usize]
            .0
            .outer
            .curves
            .iter()
            .flat_map(|c| sample(c, 48))
            .map(|p| sk.plane.origin + sk.plane.x_dir.into_inner() * p.x + y * p.y)
            .collect()
    }

    /// Points along a sketch's curve in space.
    fn curve_points(&self, s: u32, c: u32) -> Vec<Point3<f64>> {
        let sk = &self.sketches[s as usize];
        sample(&sk.curves[c as usize], 256)
            .into_iter()
            .map(|p| sk.plane.to_model(p))
            .collect()
    }

    /// What a sweep runs along: a sketch's curves, a wire's edges.
    fn path(&mut self, q: &Value) -> R<Vec<cadrs_kernel::PathCurve>> {
        let mut out = Vec::new();
        for e in self.evaluate(&*query_of(q)?)? {
            out.push(match e {
                Entity::Curve(s, c) => cadrs_kernel::PathCurve::Sketch {
                    plane: self.sketches[s as usize].plane,
                    curve: self.sketches[s as usize].curves[c as usize].clone(),
                },
                Entity::Edge(b, i) => cadrs_kernel::PathCurve::Edge {
                    body: self.body(b)?,
                    edge: EdgeId(i as _),
                },
                Entity::Body(b) => {
                    for ed in self.edges(b)?.iter() {
                        out.push(cadrs_kernel::PathCurve::Edge {
                            body: self.body(b)?,
                            edge: ed.id,
                        });
                    }
                    continue;
                }
                _ => return Err("a path that is no edge".into()),
            });
        }
        if out.is_empty() {
            return Err("no path".into());
        }
        Ok(out)
    }

    /// The profile of sketch regions that share a sketch.
    fn profile(&self, regions: &[Entity]) -> R<Profile> {
        let mut sketch = None;
        let mut out = Vec::new();
        for e in regions {
            let Entity::Region(s, r) = *e else {
                return Err("only sketch regions can be swept yet, not a body's faces".into());
            };
            if sketch.is_some_and(|x| x != s) {
                return Err("regions of several sketches in one operation".into());
            }
            sketch = Some(s);
            out.push(self.sketches[s as usize].regions[r as usize].0.clone());
        }
        let s = sketch.ok_or("no regions to sweep")?;
        Ok(Profile::new(self.sketches[s as usize].plane, out))
    }

    fn isometry(
        m: &[[f64; 3]; 3],
        t: [f64; 3],
    ) -> (Matrix3<f64>, Vector3<f64>, Option<Isometry3<f64>>) {
        let mat = Matrix3::from_fn(|i, j| m[i][j]);
        let tr = Vector3::new(t[0] * MM, t[1] * MM, t[2] * MM);
        let rigid =
            (mat * mat.transpose() - Matrix3::identity()).norm() < 1e-9 && mat.determinant() > 0.0;
        let iso = rigid.then(|| {
            Isometry3::from_parts(
                Translation3::from(tr),
                UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(mat)),
            )
        });
        (mat, tr, iso)
    }

    /// A copy of the body in `slot`, moved.
    fn moved(&mut self, slot: u32, transform: &Value) -> R<BodyId> {
        let (m, t) = stdlib::transform_of(transform)?;
        let (mat, tr, iso) = Self::isometry(&m, t);
        let body = self.body(slot)?;
        let r = match iso {
            Some(iso) => kernel(self.kernel.transform(body, &iso))?,
            None => kernel(self.kernel.transform_affine(body, mat, tr))?,
        };
        r.bodies
            .first()
            .copied()
            .ok_or("the move made nothing".into())
    }

    fn measure(&mut self, e: Entity) -> R<(f64, Point3<f64>)> {
        Ok(match e {
            Entity::Body(b) => {
                let m = kernel(self.kernel.mass_properties(self.body(b)?))?;
                (m.volume, m.center_of_mass)
            }
            Entity::Face(b, f) => {
                let f = self.face(b, f)?;
                (f.area, f.center)
            }
            Entity::Edge(b, i) => {
                let ed = self.edge(b, i)?;
                let mut c = ed.mid;
                // An arc's centroid lies inside its middle, toward the centre.
                if let Some(circle) = &ed.circle
                    && circle.radius > 0.0
                {
                    let half = ed.length / (2.0 * circle.radius);
                    let out = ed.mid - circle.center;
                    if half > 1e-12 && out.norm() > 1e-12 {
                        c = circle.center + out * (half.sin() / half);
                    }
                }
                (ed.length, c)
            }
            Entity::Vertex(b, v) => {
                let p = self
                    .vertices(b)?
                    .iter()
                    .find(|x| x.id.0 as u32 == v)
                    .map(|x| x.point)
                    .ok_or("a vertex that is gone")?;
                (1.0, p)
            }
            Entity::Region(s, r) => {
                let pts = self.region_points(s, r);
                let n = pts.len().max(1) as f64;
                let c = pts.iter().fold(Vector3::zeros(), |a, p| a + p.coords) / n;
                (0.0, Point3::from(c))
            }
            Entity::Curve(s, c) => {
                let pts = self.curve_points(s, c);
                let length: f64 = pts.windows(2).map(|w| (w[1] - w[0]).norm()).sum();
                let mid = pts.windows(2).fold(Vector3::zeros(), |a, w| {
                    a + (w[0].coords + w[1].coords) * 0.5 * (w[1] - w[0]).norm()
                });
                (length, Point3::from(mid / length.max(1e-300)))
            }
        })
    }

    fn edge_tangent(&mut self, slot: u32, edge: u32, at: f64) -> R<(Point3<f64>, Vector3<f64>)> {
        let ed = self.edge(slot, edge)?;
        if at <= 0.0 {
            return Ok((ed.start, ed.start_tangent.normalize()));
        }
        if at >= 1.0 {
            return Ok((ed.end, ed.end_tangent.normalize()));
        }
        let along = ed.end - ed.start;
        let mut t = match &ed.circle {
            Some(c) => c.normal.cross(&(ed.mid - c.center)),
            None => along,
        };
        if t.norm() < 1e-12 {
            t = ed.start_tangent;
        }
        // The way the edge runs: with its chord, or for a whole circle against its start.
        let ahead = if along.norm() > 1e-9 {
            t.dot(&along)
        } else {
            -t.dot(&ed.start_tangent)
        };
        if ahead < 0.0 {
            t = -t;
        }
        Ok((ed.mid, t.normalize()))
    }
}

fn definition(args: &[Value], i: usize) -> R<&Value> {
    args.get(i)
        .ok_or_else(|| "needs its definition".to_string())
}

pub fn call(interp: &mut Interp, name: &str, args: &[Value], _line: usize) -> Option<R<Value>> {
    if !GEOMETRY.contains(&name) {
        return None;
    }
    let r = geometry(&mut interp.context, name, args);
    if name.starts_with("op") && trace() {
        let id = args.get(1).map(Value::to_string).unwrap_or_default();
        match &r {
            Ok(_) => eprintln!("{name} {id}"),
            Err(e) => eprintln!("{name} {id}: {e}"),
        }
    }
    Some(r)
}

/// `CADRS_FS_TRACE=1` prints every operation as it runs, and what failed.
fn trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CADRS_FS_TRACE").is_some())
}

fn query(q: Query) -> Value {
    Value::Query(Rc::new(q))
}

fn geometry(cx: &mut Context, name: &str, args: &[Value]) -> R<Value> {
    let arg = |i: usize| {
        args.get(i)
            .ok_or_else(|| format!("needs {} arguments", i + 1))
    };
    Ok(match name {
        "qNothing" => query(Query::Nothing),
        "qEverything" => query(Query::Everything(match args.first() {
            Some(t) => Some(entity_type(t)?),
            None => None,
        })),
        "qAllModifiableSolidBodies" => query(Query::BodyType(
            Rc::new(Query::Everything(Some(EntityType::Body))),
            "SOLID".into(),
        )),
        "qCreatedBy" => query(Query::CreatedBy(
            id_of(arg(0)?)?,
            match args.get(1) {
                Some(t) => Some(entity_type(t)?),
                None => None,
            },
        )),
        "qOwnedByBody" => match args.get(1) {
            // Of the first query's, those the second's bodies own.
            Some(Value::Query(body)) => query(Query::Intersection(vec![
                query_of(arg(0)?)?,
                Rc::new(Query::OwnedByBody(body.clone(), None)),
            ])),
            Some(t) => query(Query::OwnedByBody(
                query_of(arg(0)?)?,
                Some(entity_type(t)?),
            )),
            None => query(Query::OwnedByBody(query_of(arg(0)?)?, None)),
        },
        "qUnion" | "qIntersection" => {
            let parts: R<Vec<Rc<Query>>> = match args {
                [Value::Array(a, _)] => a.iter().map(query_of).collect(),
                _ => args.iter().map(query_of).collect(),
            };
            query(if name == "qUnion" {
                Query::Union(parts?)
            } else {
                Query::Intersection(parts?)
            })
        }
        "qSubtraction" => query(Query::Subtraction(query_of(arg(0)?)?, query_of(arg(1)?)?)),
        "qEntityFilter" => query(Query::EntityFilter(
            query_of(arg(0)?)?,
            entity_type(arg(1)?)?,
        )),
        "qBodyType" => query(Query::BodyType(
            query_of(arg(0)?)?,
            enum_name(args.get(1)).ok_or("needs a BodyType")?.into(),
        )),
        "qNthElement" => {
            let n = match arg(1)? {
                Value::Num(n) if *n >= 0.0 && n.fract() == 0.0 => *n as usize,
                other => return Err(format!("an index of {other}")),
            };
            query(Query::Nth(query_of(arg(0)?)?, n))
        }
        "qAdjacent" => query(Query::Adjacent(
            query_of(arg(0)?)?,
            enum_name(args.get(1)) == Some("EDGE"),
            entity_type(arg(2)?)?,
        )),
        "qSketchRegion" => query(Query::SketchRegion(
            id_of(arg(0)?)?,
            args.get(1) == Some(&Value::Bool(true)),
        )),
        "qCapEntity" => query(Query::CapEntity(
            id_of(arg(0)?)?,
            enum_name(args.get(1)) == Some("START"),
            match args.get(2) {
                Some(t) => Some(entity_type(t)?),
                None => None,
            },
        )),
        "qHasAttributeWithValue" => {
            let (q, n, v) = match args {
                [q, n, v] => (query_of(q)?, n, v),
                [n, v] => (Rc::new(Query::Everything(None)), n, v),
                _ => return Err("needs a name and a value".into()),
            };
            query(Query::HasAttributeWithValue(
                q,
                n.to_string().into(),
                v.to_string().into(),
            ))
        }
        "evaluateQuery" => Value::array(
            cx.evaluate(&*query_of(arg(1)?)?)?
                .into_iter()
                .map(|e| query(Query::Entities(vec![e])))
                .collect(),
        ),
        "setAttribute" => {
            let def = definition(args, 1)?;
            let (n, v): (Rc<str>, Rc<str>) = (
                field(def, "name")?.to_string().into(),
                field(def, "attribute")?.to_string().into(),
            );
            for e in cx.evaluate(&*query_of(field(def, "entities")?)?)? {
                let list = cx.attributes.entry(e).or_default();
                list.retain(|(name, _)| *name != n);
                list.push((n.clone(), v.clone()));
            }
            Value::Undefined
        }
        "evVolume" => {
            let mut total = 0.0;
            for b in cx.bodies(field(definition(args, 1)?, "entities")?)? {
                total += kernel(cx.kernel.mass_properties(cx.body(b)?))?.volume;
            }
            Value::Qty(total / MM.powi(3), Dim::LENGTH.times(3))
        }
        "evArea" => {
            let mut total = 0.0;
            for e in cx.evaluate(&*query_of(field(definition(args, 1)?, "entities")?)?)? {
                total += match e {
                    Entity::Face(b, f) => cx.face(b, f)?.area,
                    Entity::Body(b) => kernel(cx.kernel.mass_properties(cx.body(b)?))?.surface_area,
                    Entity::Region(s, r) => {
                        let sk = &cx.sketches[s as usize];
                        let area = |l: &Loop| {
                            let mut poly = Vec::new();
                            for c in &l.curves {
                                let p = sample(c, 720);
                                poly.extend_from_slice(&p[..p.len() - 1]);
                            }
                            polygon_area(&poly).abs()
                        };
                        let reg = &sk.regions[r as usize].0;
                        area(&reg.outer) - reg.holes.iter().map(area).sum::<f64>()
                    }
                    _ => 0.0,
                };
            }
            Value::Qty(total / MM.powi(2), Dim::LENGTH.times(2))
        }
        "evLength" => {
            let mut total = 0.0;
            for e in cx.evaluate(&*query_of(field(definition(args, 1)?, "entities")?)?)? {
                match e {
                    Entity::Edge(b, i) => total += cx.edge(b, i)?.length,
                    Entity::Curve(..) => total += cx.measure(e)?.0,
                    _ => {}
                }
            }
            Value::Qty(total / MM, Dim::LENGTH)
        }
        "evBox3d" => {
            let (mut lo, mut hi) = (
                Vector3::repeat(f64::INFINITY),
                Vector3::repeat(-f64::INFINITY),
            );
            let mut grow = |p: &Point3<f64>| {
                lo = lo.inf(&p.coords);
                hi = hi.sup(&p.coords);
            };
            for e in cx.evaluate(&*query_of(field(definition(args, 1)?, "topology")?)?)? {
                match e {
                    Entity::Body(b) => {
                        let bb = kernel(cx.kernel.bounding_box(cx.body(b)?))?;
                        grow(&bb.min);
                        grow(&bb.max);
                    }
                    Entity::Face(b, f) => {
                        let body = cx.body(b)?;
                        let sheet = kernel(cx.kernel.copy_faces(body, &[FaceId(f as _)]))?;
                        for s in &sheet.bodies {
                            let bb = kernel(cx.kernel.bounding_box(*s))?;
                            grow(&bb.min);
                            grow(&bb.max);
                            cx.kernel.release(*s);
                        }
                    }
                    Entity::Edge(b, i) => {
                        let ed = cx.edge(b, i)?;
                        for p in [ed.start, ed.mid, ed.end] {
                            grow(&p);
                        }
                    }
                    Entity::Vertex(..) => grow(&cx.measure(e)?.1),
                    Entity::Region(s, r) => {
                        for p in cx.region_points(s, r) {
                            grow(&p);
                        }
                    }
                    Entity::Curve(s, c) => {
                        for p in cx.curve_points(s, c) {
                            grow(&p);
                        }
                    }
                }
            }
            if lo.x > hi.x {
                return Err("of nothing".into());
            }
            Value::tagged_map(
                [
                    ("minCorner", point_value(&Point3::from(lo))),
                    ("maxCorner", point_value(&Point3::from(hi))),
                ],
                Some("Box3d"),
            )
        }
        "evPlane" => match cx.one(field(definition(args, 1)?, "face")?, "face")? {
            Entity::Face(b, f) => {
                let info = cx.face(b, f)?;
                let p = info.plane.ok_or("of a face that isn't flat")?;
                plane_to_value(&p)
            }
            Entity::Region(s, _) => plane_to_value(&cx.sketches[s as usize].plane),
            _ => return Err("of something that is no face".into()),
        },
        "evSurfaceDefinition" => match cx.one(field(definition(args, 1)?, "face")?, "face")? {
            Entity::Face(b, f) => {
                let info = cx.face(b, f)?;
                let axis_system = |a: &Option<Axis>| {
                    let (o, z) = match a {
                        Some(a) => (a.origin, a.dir.into_inner()),
                        None => (info.center, Vector3::z()),
                    };
                    let x = stdlib::perpendicular([z.x, z.y, z.z]);
                    coord_system(&o, &Vector3::new(x[0], x[1], x[2]), &z)
                };
                let radius = Value::Qty(info.radius.unwrap_or(0.0) / MM, Dim::LENGTH);
                match info.kind {
                    SurfaceKind::Plane => {
                        plane_to_value(&info.plane.ok_or("a flat face without its plane")?)
                    }
                    SurfaceKind::Cylinder => Value::tagged_map(
                        [("coordSystem", axis_system(&info.axis)), ("radius", radius)],
                        Some("Cylinder"),
                    ),
                    SurfaceKind::Cone => {
                        Value::tagged_map([("coordSystem", axis_system(&info.axis))], Some("Cone"))
                    }
                    SurfaceKind::Sphere => Value::tagged_map(
                        [("coordSystem", axis_system(&info.axis)), ("radius", radius)],
                        Some("Sphere"),
                    ),
                    SurfaceKind::Torus => Value::tagged_map(
                        [("coordSystem", axis_system(&info.axis)), ("radius", radius)],
                        Some("Torus"),
                    ),
                    SurfaceKind::Other => Value::tagged_map([], Some("BSplineSurface")),
                }
            }
            Entity::Region(s, _) => plane_to_value(&cx.sketches[s as usize].plane),
            _ => return Err("of something that is no face".into()),
        },
        "evCurveDefinition" => {
            let Entity::Edge(b, i) = cx.one(field(definition(args, 1)?, "edge")?, "edge")? else {
                return Err("of something that is no edge".into());
            };
            let ed = cx.edge(b, i)?;
            match (&ed.curve, &ed.circle, &ed.ellipse) {
                (CurveKind::Line, ..) => line_value(
                    point_value(&ed.start),
                    dir_value(&ed.start_tangent.normalize()),
                ),
                (CurveKind::Circle, Some(c), _) => {
                    let x = stdlib::perpendicular([c.normal.x, c.normal.y, c.normal.z]);
                    Value::tagged_map(
                        [
                            (
                                "coordSystem",
                                coord_system(&c.center, &Vector3::new(x[0], x[1], x[2]), &c.normal),
                            ),
                            ("radius", Value::Qty(c.radius / MM, Dim::LENGTH)),
                        ],
                        Some("Circle"),
                    )
                }
                (CurveKind::Ellipse, _, Some(e)) => Value::tagged_map(
                    [
                        (
                            "coordSystem",
                            coord_system(
                                &e.center,
                                &e.major.normalize(),
                                &e.major.cross(&e.minor).normalize(),
                            ),
                        ),
                        ("majorRadius", Value::Qty(e.major.norm() / MM, Dim::LENGTH)),
                        ("minorRadius", Value::Qty(e.minor.norm() / MM, Dim::LENGTH)),
                    ],
                    Some("Ellipse"),
                ),
                _ => Value::tagged_map([], Some("BSplineCurve")),
            }
        }
        "evVertexPoint" => {
            let e = cx.one(field(definition(args, 1)?, "vertex")?, "vertex")?;
            point_value(&cx.measure(e)?.1)
        }
        "evApproximateCentroid" => {
            let (mut weight, mut sum) = (0.0, Vector3::zeros());
            let found = cx.evaluate(&*query_of(field(definition(args, 1)?, "entities")?)?)?;
            for e in &found {
                let (w, c) = cx.measure(*e)?;
                let w = if found.len() == 1 { 1.0 } else { w };
                weight += w;
                sum += c.coords * w;
            }
            if weight == 0.0 {
                return Err("of nothing".into());
            }
            point_value(&Point3::from(sum / weight))
        }
        "evEdgeTangentLine" => {
            let def = definition(args, 1)?;
            let Entity::Edge(b, i) = cx.one(field(def, "edge")?, "edge")? else {
                return Err("of something that is no edge".into());
            };
            let (p, t) = cx.edge_tangent(b, i, number(field(def, "parameter")?)?)?;
            line_value(point_value(&p), dir_value(&t))
        }
        "evFaceTangentPlane" => {
            let def = definition(args, 1)?;
            let Entity::Face(b, f) = cx.one(field(def, "face")?, "face")? else {
                return Err("of something that is no face".into());
            };
            // A point of the face stands for its parameter (see evDistance); the face's middle
            // for any other.
            let at = match def.get("parameter") {
                Some(p) if items(p).is_ok_and(|a| a.len() == 3) => point(p)?,
                _ => cx.face(b, f)?.center,
            };
            let body = cx.body(b)?;
            let n = kernel(cx.kernel.face_normals_at(body, FaceId(f as _), &[at]))?;
            let n = n.first().ok_or("the face has no normal there")?;
            let x = stdlib::perpendicular([n.x, n.y, n.z]);
            plane_value(point_value(&at), dir_value(n), Value::vector(&x, Dim::NONE))
        }
        "evDistance" => {
            let def = definition(args, 1)?;
            let mut target = |v: &Value| -> R<cadrs_kernel::DistanceTarget> {
                use cadrs_kernel::DistanceTarget as T;
                if let Value::Query(_) = v {
                    Ok(match cx.one(v, "entity")? {
                        Entity::Body(b) => T::Body(cx.body(b)?),
                        Entity::Face(b, f) => T::Face(cx.body(b)?, FaceId(f as _)),
                        Entity::Edge(b, i) => T::Edge(cx.body(b)?, EdgeId(i as _)),
                        e => T::Point(cx.measure(e)?.1),
                    })
                } else {
                    Ok(T::Point(point(v)?))
                }
            };
            let (a, b) = (target(field(def, "side0")?)?, target(field(def, "side1")?)?);
            let r = kernel(cx.kernel.min_distance(&a, &b))?;
            let side = |p: &Point3<f64>| {
                Value::map([("point", point_value(p)), ("parameter", point_value(p))])
            };
            Value::map([
                ("distance", Value::Qty(r.distance / MM, Dim::LENGTH)),
                ("sides", Value::array(vec![side(&r.a), side(&r.b)])),
            ])
        }
        "fCuboid" | "fCylinder" | "fCone" | "opSphere" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let between = |from: &str, to: &str| -> R<(Point3<f64>, Unit<Vector3<f64>>, f64)> {
                let (a, b) = (point(field(def, from)?)?, point(field(def, to)?)?);
                let h = (b - a).norm();
                if h < 1e-12 {
                    return Err("its ends are one point".into());
                }
                Ok((a, Unit::new_normalize(b - a), h))
            };
            let p = match name {
                "fCuboid" => {
                    let (a, b) = (
                        point(field(def, "corner1")?)?,
                        point(field(def, "corner2")?)?,
                    );
                    Primitive::Box {
                        min: Point3::from(a.coords.inf(&b.coords)),
                        max: Point3::from(a.coords.sup(&b.coords)),
                    }
                }
                "fCylinder" => {
                    let (base, axis, height) = between("bottomCenter", "topCenter")?;
                    Primitive::Cylinder {
                        base,
                        axis,
                        radius: length(field(def, "radius")?)? * MM,
                        height,
                    }
                }
                "fCone" => {
                    let (base, axis, height) = between("bottomCenter", "topCenter")?;
                    Primitive::Cone {
                        base,
                        axis,
                        base_radius: length(field(def, "bottomRadius")?)? * MM,
                        top_radius: length(field(def, "topRadius")?)? * MM,
                        height,
                    }
                }
                _ => Primitive::Sphere {
                    center: point(field(def, "center")?)?,
                    radius: length(field(def, "radius")?)? * MM,
                    axis: Vector3::z_axis(),
                    seam: Vector3::x_axis(),
                },
            };
            for b in kernel(cx.kernel.primitive(&p))?.bodies {
                cx.add(b, &id);
            }
            Value::Undefined
        }
        "opTransform" => {
            let def = definition(args, 2)?;
            let t = field(def, "transform")?;
            for slot in cx.bodies(field(def, "bodies")?)? {
                let moved = cx.moved(slot, t)?;
                cx.replace(slot, Some(moved), true);
            }
            Value::Undefined
        }
        "opPattern" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let sources = cx.bodies(field(def, "entities")?)?;
            for t in items(field(def, "transforms")?)? {
                for &slot in &sources {
                    let copy = cx.moved(slot, t)?;
                    let new = cx.add(copy, &id);
                    // The copy's parts keep their numbers, and so what is attached to them.
                    let carried: Vec<(Entity, Attributes)> = cx
                        .attributes
                        .iter()
                        .filter(|(e, _)| e.body() == Some(slot))
                        .map(|(e, a)| {
                            let moved = match *e {
                                Entity::Body(_) => Entity::Body(new),
                                Entity::Face(_, i) => Entity::Face(new, i),
                                Entity::Edge(_, i) => Entity::Edge(new, i),
                                Entity::Vertex(_, i) => Entity::Vertex(new, i),
                                r => r,
                            };
                            (moved, a.clone())
                        })
                        .collect();
                    cx.attributes.extend(carried);
                }
            }
            Value::Undefined
        }
        "opDeleteBodies" => {
            for slot in cx.bodies(field(definition(args, 2)?, "entities")?)? {
                cx.replace(slot, None, false);
            }
            Value::Undefined
        }
        "opBoolean" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let tools = cx.bodies(field(def, "tools")?)?;
            let targets = match def.get("targets") {
                Some(Value::Undefined) | None => Vec::new(),
                Some(t) => cx.bodies(t)?,
            };
            let kind = enum_name(def.get("operationType")).ok_or("needs an operationType")?;
            let keep_tools = def.get("keepTools") == Some(&Value::Bool(true));
            let tool_ids: R<Vec<BodyId>> = tools.iter().map(|t| cx.body(*t)).collect();
            let tool_ids = tool_ids?;
            // The solids of a result, one body each as in Onshape.
            let solids = |cx: &mut Context,
                          r: Result<cadrs_kernel::OpResult, KernelError>|
             -> R<Vec<BodyId>> {
                let out = match r {
                    Ok(out) => out,
                    Err(KernelError::EmptyResult(_)) => return Ok(Vec::new()),
                    Err(e) => return Err(e.to_string()),
                };
                let mut pieces = Vec::new();
                for b in out.bodies {
                    let split = kernel(cx.kernel.split_solids(b))?;
                    pieces.extend(split.into_iter().flat_map(|r| r.bodies));
                    cx.kernel.release(b);
                }
                Ok(pieces)
            };
            // The pieces a body was cut into are all that body to a query that found it.
            let settle = |cx: &mut Context, slot: u32, pieces: Vec<BodyId>| {
                let mut pieces = pieces.into_iter();
                cx.replace(slot, pieces.next(), false);
                let created = cx.slots[slot as usize].created.clone();
                let root = cx.slots[slot as usize].split_from.unwrap_or(slot);
                for extra in pieces {
                    let new = cx.add(extra, &created);
                    cx.slots[new as usize].split_from = Some(root);
                }
            };
            match (kind, targets.is_empty()) {
                ("UNION", _) => {
                    let mut all = targets.clone();
                    all.extend(tools.iter().filter(|t| !targets.contains(t)));
                    if all.len() > 1 {
                        let ids: R<Vec<BodyId>> = all.iter().map(|t| cx.body(*t)).collect();
                        let ids = ids?;
                        let r = cx.kernel.boolean(BoolOp::Union, ids[0], &ids[1..]);
                        let pieces = solids(cx, r)?;
                        // Each piece is the first of the bodies that joined into it.
                        let mut owner: Vec<Option<u32>> = vec![None; pieces.len()];
                        let mut boxes = Vec::new();
                        if pieces.len() > 1 {
                            for p in &pieces {
                                boxes.push(kernel(cx.kernel.bounding_box(*p))?);
                            }
                        }
                        for (i, &slot) in all.iter().enumerate() {
                            let piece = if pieces.len() == 1 {
                                Some(0)
                            } else {
                                let bb = kernel(cx.kernel.bounding_box(ids[i]))?;
                                let holds: Vec<usize> = (0..pieces.len())
                                    .filter(|&j| {
                                        (0..3).all(|k| {
                                            boxes[j].min[k] <= bb.min[k] + 1e-6
                                                && boxes[j].max[k] >= bb.max[k] - 1e-6
                                        })
                                    })
                                    .collect();
                                // (By its edges' middles, none outside the piece: a body
                                // that only touches a larger one lies in that one's box too.)
                                let mut on: Vec<Point3<f64>> = kernel(cx.kernel.edges(ids[i]))?
                                    .iter()
                                    .filter(|e| e.length > 0.0)
                                    .map(|e| e.mid)
                                    .collect();
                                if on.is_empty() {
                                    on.push(bb.min + (bb.max - bb.min) * 0.5);
                                }
                                let mut found = None;
                                for &j in &holds {
                                    let classes =
                                        kernel(cx.kernel.classify_many(pieces[j], &on, 1e-5))?;
                                    if !classes.contains(&cadrs_kernel::PointClass::Outside) {
                                        found = Some(j);
                                        break;
                                    }
                                }
                                found
                            };
                            if let Some(j) = piece
                                && owner[j].is_none()
                            {
                                owner[j] = Some(slot);
                            }
                        }
                        for &slot in &all {
                            match owner.iter().position(|o| *o == Some(slot)) {
                                Some(j) => cx.replace(slot, Some(pieces[j]), false),
                                None => cx.replace(slot, None, false),
                            }
                        }
                        for (j, o) in owner.iter().enumerate() {
                            if o.is_none() {
                                cx.add(pieces[j], &id);
                            }
                        }
                    }
                }
                ("INTERSECTION", true) => {
                    let Some((&first, rest)) = tools.split_first() else {
                        return Ok(Value::Undefined);
                    };
                    if !rest.is_empty() {
                        let r = cx
                            .kernel
                            .boolean(BoolOp::Intersect, tool_ids[0], &tool_ids[1..]);
                        let pieces = solids(cx, r)?;
                        settle(cx, first, pieces);
                        for &t in rest {
                            cx.replace(t, None, false);
                        }
                    }
                }
                ("SUBTRACTION", false) | ("SUBTRACT_COMPLEMENT", false) => {
                    let op = if kind == "SUBTRACTION" {
                        BoolOp::Subtract
                    } else {
                        BoolOp::Intersect
                    };
                    // What lies inside any tool: the tools as one where there are several.
                    let mut with = tool_ids.clone();
                    let mut joined = None;
                    if kind == "SUBTRACT_COMPLEMENT" && with.len() > 1 {
                        let u = kernel(cx.kernel.boolean(BoolOp::Union, with[0], &with[1..]))?;
                        if u.bodies.len() != 1 {
                            return Err("tools that don't join into one".into());
                        }
                        joined = Some(u.bodies[0]);
                        with = vec![u.bodies[0]];
                    }
                    for &t in &targets {
                        let body = cx.body(t)?;
                        let r = cx.kernel.boolean(op, body, &with);
                        let pieces = solids(cx, r)?;
                        settle(cx, t, pieces);
                    }
                    if let Some(j) = joined {
                        cx.kernel.release(j);
                    }
                    if !keep_tools {
                        for &t in &tools {
                            if !targets.contains(&t) {
                                cx.replace(t, None, false);
                            }
                        }
                    }
                }
                _ => return Err(format!("{kind} with these bodies is not written yet")),
            }
            Value::Undefined
        }
        "newSketchOnPlane" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            cx.sketches.push(Sketch {
                id,
                plane: plane_of(field(def, "sketchPlane")?)?,
                curves: Vec::new(),
                regions: Vec::new(),
            });
            Value::Sketch(cx.sketches.len() - 1)
        }
        "skLineSegment" | "skArc" | "skCircle" | "skEllipse" => {
            let Value::Sketch(s) = arg(0)? else {
                return Err("needs a sketch".into());
            };
            let def = definition(args, 2)?;
            let p2 = |name: &str| -> R<Point2<f64>> {
                let (v, _) = stdlib::vector_of(field(def, name)?)?;
                match v[..] {
                    [x, y] => Ok(Point2::new(x * MM, y * MM)),
                    _ => Err(format!("`{name}` is no 2D point")),
                }
            };
            let curve = match name {
                "skLineSegment" => Curve2::Line {
                    a: p2("start")?,
                    b: p2("end")?,
                    source: None,
                },
                "skCircle" => Curve2::Circle {
                    center: p2("center")?,
                    radius: length(field(def, "radius")?)? * MM,
                    source: None,
                },
                "skEllipse" => {
                    let (axis, _) = stdlib::vector_of(field(def, "majorAxis")?)?;
                    Curve2::EllipseArc {
                        center: p2("center")?,
                        major_radius: length(field(def, "majorRadius")?)? * MM,
                        minor_radius: length(field(def, "minorRadius")?)? * MM,
                        rotation: axis[1].atan2(axis[0]),
                        start: 0.0,
                        sweep: std::f64::consts::TAU,
                        source: None,
                    }
                }
                _ => {
                    let (a, m, b) = (p2("start")?, p2("mid")?, p2("end")?);
                    // The circle through the three points.
                    let (u, v) = (m - a, b - a);
                    let d = 2.0 * (u.x * v.y - u.y * v.x);
                    if d.abs() < 1e-14 {
                        return Err("an arc through points in a line".into());
                    }
                    let (uu, vv) = (u.norm_squared(), v.norm_squared());
                    let center = Point2::new(
                        a.x + (v.y * uu - u.y * vv) / d,
                        a.y + (u.x * vv - v.x * uu) / d,
                    );
                    let ang = |p: Point2<f64>| (p.y - center.y).atan2(p.x - center.x);
                    let (sa, ma, ea) = (ang(a), ang(m), ang(b));
                    let tau = std::f64::consts::TAU;
                    let ccw = (ea - sa).rem_euclid(tau);
                    // Counter-clockwise where the middle point lies on the way round.
                    let sweep = if (ma - sa).rem_euclid(tau) < ccw {
                        ccw
                    } else {
                        ccw - tau
                    };
                    Curve2::Arc {
                        center,
                        radius: (a - center).norm(),
                        start_angle: sa,
                        sweep,
                        source: None,
                    }
                }
            };
            cx.sketches[*s].curves.push(curve);
            Value::Undefined
        }
        "skSolve" => {
            let Value::Sketch(s) = arg(0)? else {
                return Err("needs a sketch".into());
            };
            let loops = loops_of(&cx.sketches[*s].curves)?;
            // A loop's region: inside it and outside the loops that lie directly in it.
            let within = |i: usize, j: usize| i != j && inside(&loops[i].1[0], &loops[j].1);
            let depth: Vec<usize> = (0..loops.len())
                .map(|i| (0..loops.len()).filter(|&j| within(i, j)).count())
                .collect();
            let mut regions = Vec::new();
            for i in 0..loops.len() {
                let holes = (0..loops.len())
                    .filter(|&j| within(j, i) && depth[j] == depth[i] + 1)
                    .map(|j| Loop {
                        curves: loops[j].0.iter().rev().map(reversed).collect(),
                    })
                    .collect();
                regions.push((
                    Region {
                        outer: Loop {
                            curves: loops[i].0.clone(),
                        },
                        holes,
                        source: None,
                    },
                    depth[i],
                ));
            }
            cx.sketches[*s].regions = regions;
            Value::Undefined
        }
        "opExtrude" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let regions = cx.evaluate(&*query_of(field(def, "entities")?)?)?;
            let profile = cx.profile(&regions)?;
            let dir = direction(field(def, "direction")?)?;
            let depth = |name: &str| -> R<Option<f64>> {
                match def.get(name) {
                    Some(Value::Undefined) | None => Ok(None),
                    Some(v) => Ok(Some(length(v)? * MM)),
                }
            };
            let mut spec = ExtrudeSpec::blind(dir, depth("endDepth")?.ok_or("needs `endDepth`")?);
            if let Some(back) = depth("startDepth")? {
                spec.second = Some(ExtrudeEnd::Blind(back));
            }
            let out = kernel(cx.kernel.extrude_with(&profile, &spec))?;
            for b in &out.bodies {
                let slot = cx.add(*b, &id);
                let caps = |start: bool| -> Vec<FaceId> {
                    out.history
                        .generated
                        .iter()
                        .filter(|(_, o)| match o {
                            Origin::StartCap { .. } => start,
                            Origin::EndCap { .. } => !start,
                            _ => false,
                        })
                        .map(|(f, _)| *f)
                        .collect()
                };
                cx.caps.push(Caps {
                    id: id.clone(),
                    slot,
                    start: caps(true),
                    end: caps(false),
                });
            }
            Value::Undefined
        }
        "opRevolve" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let regions = cx.evaluate(&*query_of(field(def, "entities")?)?)?;
            let profile = cx.profile(&regions)?;
            let axis = field(def, "axis")?;
            let axis = Axis {
                origin: point(field(axis, "origin")?)?,
                dir: direction(field(axis, "direction")?)?,
            };
            let sweep = angle(field(def, "angleForward")?)?;
            for b in kernel(cx.kernel.revolve(&profile, axis, sweep))?.bodies {
                let b = cx.merged(b);
                cx.add(b, &id);
            }
            Value::Undefined
        }
        "opFillet" | "opChamfer" => {
            let def = definition(args, 2)?;
            let mut by_body: Vec<(u32, Vec<EdgeId>)> = Vec::new();
            // (A face stands for the edges round it.)
            let mut picked_edges = Vec::new();
            for e in cx.evaluate(&*query_of(field(def, "entities")?)?)? {
                match e {
                    Entity::Edge(..) => picked_edges.push(e),
                    Entity::Face(..) => picked_edges.extend(cx.adjacent(e, EntityType::Edge)?),
                    _ => return Err("only edges and faces can be blended".into()),
                }
            }
            for e in picked_edges {
                let Entity::Edge(b, i) = e else { continue };
                cx.edges(b)?;
                let mut picked = vec![EdgeId(i as _)];
                picked.extend(cx.slots[b as usize].chains.get(&i).into_iter().flatten());
                match by_body.iter_mut().find(|(slot, _)| *slot == b) {
                    Some((_, list)) => {
                        for e in picked {
                            if !list.contains(&e) {
                                list.push(e);
                            }
                        }
                    }
                    None => by_body.push((b, picked)),
                }
            }
            for (slot, edges) in by_body {
                let body = cx.body(slot)?;
                if trace() {
                    eprintln!("  {name} of {} edges: {:?}", edges.len(), edges);
                }
                let out = if name == "opFillet" {
                    kernel(
                        cx.kernel
                            .fillet(body, &edges, length(field(def, "radius")?)? * MM),
                    )?
                } else {
                    let spec = match enum_name(def.get("chamferType")) {
                        Some("EQUAL_OFFSETS") => {
                            ChamferSpec::EqualDistance(length(field(def, "width")?)? * MM)
                        }
                        Some("TWO_OFFSETS") => {
                            let a = length(field(def, "width1")?)? * MM;
                            let b = length(field(def, "width2")?)? * MM;
                            if def.get("oppositeDirection") == Some(&Value::Bool(true)) {
                                ChamferSpec::TwoDistances(b, a)
                            } else {
                                ChamferSpec::TwoDistances(a, b)
                            }
                        }
                        Some("OFFSET_ANGLE") => {
                            let distance = length(field(def, "width")?)? * MM;
                            let a = angle(field(def, "angle")?)?;
                            if def.get("oppositeDirection") == Some(&Value::Bool(true)) {
                                // (From the other face: what it cuts of that one, and its
                                // angle to it; right where the faces meet square.)
                                ChamferSpec::DistanceAngle {
                                    distance: distance * a.tan(),
                                    angle: std::f64::consts::FRAC_PI_2 - a,
                                }
                            } else {
                                ChamferSpec::DistanceAngle { distance, angle: a }
                            }
                        }
                        other => return Err(format!("a chamfer of type {other:?}")),
                    };
                    // Onshape's chamfers cut a corner flat.
                    let opts = cadrs_kernel::ChamferOpts {
                        corners: cadrs_kernel::ChamferCorners::Flat,
                        ..cadrs_kernel::ChamferOpts::new(spec)
                    };
                    kernel(cx.kernel.chamfer_with(body, &edges, &opts))?
                };
                cx.replace(slot, out.bodies.first().copied(), false);
            }
            Value::Undefined
        }
        "opShell" => {
            let def = definition(args, 2)?;
            let thickness = length(field(def, "thickness")?)? * MM;
            let mut by_body: Vec<(u32, Vec<FaceId>)> = Vec::new();
            for e in cx.evaluate(&*query_of(field(def, "entities")?)?)? {
                let (slot, face) = match e {
                    Entity::Face(b, f) => (b, Some(FaceId(f as _))),
                    Entity::Body(b) => (b, None),
                    _ => return Err("needs faces or bodies".into()),
                };
                let i = match by_body.iter().position(|(s, _)| *s == slot) {
                    Some(i) => i,
                    None => {
                        by_body.push((slot, Vec::new()));
                        by_body.len() - 1
                    }
                };
                by_body[i].1.extend(face);
            }
            for (slot, faces) in by_body {
                let body = cx.body(slot)?;
                // Negative hollows the body inward, positive walls it outward.
                let out = if thickness > 0.0 {
                    let spec = cadrs_kernel::ShellSpec {
                        remove: faces,
                        thickness,
                        outward: true,
                        hollow: false,
                        sharp: false,
                        nothing_hollowed: Default::default(),
                    };
                    kernel(cx.kernel.shell_with(body, &spec))?
                } else {
                    kernel(cx.kernel.shell(body, &faces, -thickness))?
                };
                cx.replace(slot, out.bodies.first().copied(), false);
            }
            Value::Undefined
        }
        "opDraft" => {
            let def = definition(args, 2)?;
            if enum_name(def.get("draftType")) != Some("NEUTRAL_PLANE") {
                return Err("only NEUTRAL_PLANE drafts are written yet".into());
            }
            let Entity::Face(nb, nf) = cx.one(field(def, "neutralPlane")?, "neutral plane")? else {
                return Err("the neutral plane is no face".into());
            };
            let neutral = cx
                .face(nb, nf)?
                .plane
                .ok_or("a neutral plane that isn't flat")?;
            let mut by_body: Vec<(u32, Vec<FaceId>)> = Vec::new();
            for e in cx.evaluate(&*query_of(field(def, "draftFaces")?)?)? {
                let Entity::Face(b, f) = e else {
                    return Err("only faces can be drafted".into());
                };
                match by_body.iter_mut().find(|(slot, _)| *slot == b) {
                    Some((_, list)) => list.push(FaceId(f as _)),
                    None => by_body.push((b, vec![FaceId(f as _)])),
                }
            }
            let spec = |faces: Vec<FaceId>| -> R<cadrs_kernel::DraftSpec> {
                let pull = direction(field(def, "pullVec")?)?;
                Ok(cadrs_kernel::DraftSpec {
                    faces,
                    angle: angle(field(def, "angle")?)?,
                    pull,
                    neutral: neutral.origin,
                    // Along the pull, either way, is the kernel's plain neutral plane.
                    neutral_normal: (neutral.normal.cross(&pull).norm() > 1e-9)
                        .then_some(neutral.normal),
                    tangent_propagation: def.get("tangentPropagation") == Some(&Value::Bool(true)),
                })
            };
            for (slot, faces) in by_body {
                let body = cx.body(slot)?;
                let out = kernel(cx.kernel.draft(body, &spec(faces)?))?;
                cx.replace(slot, out.bodies.first().copied(), false);
            }
            Value::Undefined
        }
        "skFitSpline" => {
            let Value::Sketch(s) = arg(0)? else {
                return Err("needs a sketch".into());
            };
            let def = definition(args, 2)?;
            let p2 = |v: &Value| -> R<nalgebra::Vector3<f64>> {
                let (v, _) = stdlib::vector_of(v)?;
                match v[..] {
                    [x, y] => Ok(Vector3::new(x * MM, y * MM, 0.0)),
                    _ => Err("a spline point that isn't 2D".into()),
                }
            };
            let mut pts: Vec<Point3<f64>> = Vec::new();
            for p in items(field(def, "points")?)? {
                pts.push(Point3::from(p2(p)?));
            }
            let closed = def.get("closed") == Some(&Value::Bool(true))
                || (pts.len() > 2 && (pts[0] - pts[pts.len() - 1]).norm() < 1e-9);
            if closed && (pts[0] - pts[pts.len() - 1]).norm() < 1e-9 {
                pts.pop();
            }
            if pts.len() < 2 {
                return Err("a spline through fewer than two points".into());
            }
            // Through the points at their chord lengths, a cubic where there are enough.
            let mut params = vec![0.0];
            for w in pts.windows(2) {
                params.push(params[params.len() - 1] + (w[1] - w[0]).norm());
            }
            use cadrs_kernel::native::NurbsCurve;
            let curve = if closed {
                params.push(params[params.len() - 1] + (pts[0] - pts[pts.len() - 1]).norm());
                NurbsCurve::interpolate_periodic(&pts, &params, 3.min(pts.len() - 1))
                    .ok_or("the closed spline through these points has no solution")?
            } else {
                let end = |name: &str| -> R<Option<Vector3<f64>>> {
                    match def.get(name) {
                        Some(Value::Undefined) | None => Ok(None),
                        Some(v) => Ok(Some(p2(v)?)),
                    }
                };
                NurbsCurve::interpolate(
                    &pts,
                    &params,
                    3.min(pts.len() - 1),
                    end("startDerivative")?,
                    end("endDerivative")?,
                )
            };
            cx.sketches[*s].curves.push(Curve2::Spline {
                degree: curve.degree,
                knots: curve.knots.clone(),
                poles: curve
                    .cps
                    .iter()
                    .map(|h| Point2::new(h.x / h.w, h.y / h.w))
                    .collect(),
                weights: Vec::new(),
                source: None,
            });
            Value::Undefined
        }
        "opPolyline" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let mut pts = Vec::new();
            for p in items(field(def, "points")?)? {
                pts.push(point(p)?);
            }
            if pts.len() < 2 {
                return Err("needs two points or more".into());
            }
            let segments: Vec<cadrs_kernel::PathCurve> = pts
                .windows(2)
                .map(|w| cadrs_kernel::PathCurve::Bezier3 {
                    poles: vec![w[0], w[1]],
                    weights: Vec::new(),
                })
                .collect();
            for b in kernel(cx.kernel.create_wire(&segments))?.bodies {
                cx.add(b, &id);
            }
            Value::Undefined
        }
        "opSweep" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let regions = cx.evaluate(&*query_of(field(def, "profiles")?)?)?;
            let profile = cx.profile(&regions)?;
            let spec = cadrs_kernel::SweepSpec {
                body: cadrs_kernel::BodyKind::Solid,
                path: cx.path(field(def, "path")?)?,
                control: Default::default(),
                faces: Vec::new(),
                corners: Default::default(),
            };
            for b in kernel(cx.kernel.sweep_with(&profile, &spec))?.bodies {
                cx.add(b, &id);
            }
            Value::Undefined
        }
        "opLoft" => {
            let (id, def) = (id_of(arg(1)?)?, definition(args, 2)?);
            let mut sections = Vec::new();
            for q in items(field(def, "profileSubqueries")?)? {
                let found = cx.evaluate(&*query_of(q)?)?;
                sections.push(match found[..] {
                    [Entity::Vertex(..)] => {
                        cadrs_kernel::LoftSection::Point(cx.measure(found[0])?.1)
                    }
                    [Entity::Face(b, f)] => {
                        cadrs_kernel::LoftSection::Face(cadrs_kernel::FaceInput {
                            body: cx.body(b)?,
                            face: FaceId(f as _),
                            source: sections.len() as u64,
                        })
                    }
                    _ => cadrs_kernel::LoftSection::Profile(cx.profile(&found)?),
                });
            }
            let spec = cadrs_kernel::LoftSpec {
                body: cadrs_kernel::BodyKind::Solid,
                sections,
                start: Default::default(),
                end: Default::default(),
                source: 0,
            };
            for b in kernel(cx.kernel.loft_with(&spec))?.bodies {
                cx.add(b, &id);
            }
            Value::Undefined
        }
        _ => return Err("is not written yet".into()),
    })
}
