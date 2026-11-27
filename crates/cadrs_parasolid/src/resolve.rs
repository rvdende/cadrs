//! Makes a [`Model`] writable as STEP: every edge gets a curve STEP can hold (line, circle,
//! ellipse or B-spline) and its two vertices, and every face at least one bound. Ported from
//! solidworks-converters `src/brep/procedural.js` and `seams.js` (Apache-2.0).
//!
//! - A ring edge (a closed edge without a vertex, the circle round a through hole) gets one
//!   vertex at the start of its curve, used as both ends.
//! - A face without a boundary (a whole sphere or torus) is cut in two halves (sphere) or four
//!   quarters (torus) along meridians and parallels, as SolidWorks' own STEP does.
//! - SP_CURVE edges: exact on a plane (an affine map of the 2D B-spline); elsewhere fitted
//!   ([`crate::fit`]). INTERSECTION edges are fitted.

use crate::fit;
use crate::geom::*;
use crate::model::*;

/// What was approximated.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub exact_edges: usize,
    pub fitted_curves: usize,
    pub fitted_surfaces: usize,
    /// The largest distance found between a fit and the exact geometry (m).
    pub max_error: f64,
    /// What that fit was (`edge N`, `face N`).
    pub worst: String,
    pub ring_vertices: usize,
    /// Intersection edges written through the chart's points (approximate).
    pub chart_edges: usize,
    /// Edges without a 3D curve, written along one face's curve; the largest such tolerance (m).
    pub tolerant_edges: usize,
    pub max_edge_tolerance: f64,
    pub split_faces: usize,
}

/// A resolved edge: a writable curve, the parameters it runs over (t1 < t0 against the curve).
#[derive(Debug, Clone)]
pub struct REdge {
    pub id: usize,
    pub v: [usize; 2],
    pub curve: CurveId,
    pub t0: f64,
    pub t1: f64,
}

#[derive(Debug, Clone)]
pub struct Resolved {
    pub model: Model,
    pub edges: std::collections::BTreeMap<usize, REdge>,
    pub report: Report,
}

fn writable(c: &Curve) -> bool {
    matches!(
        c,
        Curve::Line { .. } | Curve::Circle { .. } | Curve::Ellipse { .. }
    ) || matches!(c, Curve::BSpline(b) if b.dim == 3)
}

/// Offsets of analytic surfaces are analytic surfaces of the same kind (cadrs's STEP reader has
/// no OFFSET_SURFACE): rewritten in place. The offset runs along the basis's natural normal,
/// reversed by the basis's sense.
fn exact_offsets(m: &mut Model) {
    for i in 0..m.geo.surfaces.len() {
        let SurfKind::Offset { basis, d } = m.geo.surfaces[i].kind else {
            continue;
        };
        let d = if m.geo.surfaces[basis].sense < 0.0 {
            -d
        } else {
            d
        };
        let new = match m.geo.surfaces[basis].kind.clone() {
            SurfKind::Plane { p, n, x } => Some(SurfKind::Plane {
                p: add(p, mul(n, d)),
                n,
                x,
            }),
            SurfKind::Cylinder { p, a, x, r } if r + d > 0.0 => {
                Some(SurfKind::Cylinder { p, a, x, r: r + d })
            }
            SurfKind::Sphere { c, a, x, r } if r + d > 0.0 => {
                Some(SurfKind::Sphere { c, a, x, r: r + d })
            }
            SurfKind::Torus { c, a, x, big, r } if r + d > 0.0 => Some(SurfKind::Torus {
                c,
                a,
                x,
                big,
                r: r + d,
            }),
            SurfKind::Cone { p, a, x, r, angle } if r + d * angle.cos() >= 0.0 => {
                Some(SurfKind::Cone {
                    p: sub(p, mul(a, d * angle.sin())),
                    a,
                    x,
                    r: r + d * angle.cos(),
                    angle,
                })
            }
            _ => None,
        };
        if let Some(k) = new {
            m.geo.surfaces[i].kind = k;
        }
    }
}

pub fn resolve(mut m: Model, tol: f64) -> Result<Resolved, String> {
    let mut report = Report::default();
    exact_offsets(&mut m);
    // Blend surfaces become B-splines first: curves on them must see the fit.
    let mut fits = fit::BlendFits::default();
    let t = std::env::var_os("CADRS_PS_PROFILE").is_some().then(std::time::Instant::now);
    fit::fit_blend_faces(&mut m, tol, &mut report, &mut fits)?;
    if let Some(t) = t {
        eprintln!("spines + blend faces {:.2}s", t.elapsed().as_secs_f64());
    }

    let mut edges = std::collections::BTreeMap::new();
    // The edges that need a fit, fitted in parallel first.
    let basis_of = |m: &Model, c: CurveId| match m.geo.curves[c] {
        Curve::Trimmed { basis, .. } => basis,
        _ => c,
    };
    let to_fit: Vec<(usize, CurveId)> = m
        .edges
        .values()
        .map(|e| (e.id, basis_of(&m, e.curve)))
        .filter(|&(_, c)| {
            !writable(&m.geo.curves[c])
                && !matches!(&m.geo.curves[c], Curve::SpCurve { surface, .. } if matches!(m.geo.surfaces[*surface].kind, SurfKind::Plane { .. }))
        })
        .collect();
    let mut fitted: std::collections::HashMap<usize, Result<fit::EdgeFit, String>> = {
        let m = &m;
        let fits = &fits;
        let prof = std::env::var_os("CADRS_PS_PROFILE").is_some();
        let t0 = prof.then(std::time::Instant::now);
        let results = crate::par::map(&to_fit, |&(id, c)| {
            let t = prof.then(std::time::Instant::now);
            let r = fit::edge_curve(m, &m.edges[&id], c, tol, fits);
            if let Some(t) = t
                && t.elapsed().as_secs_f64() > 0.5
            {
                eprintln!("slow edge {id}: {:.2}s ({})", t.elapsed().as_secs_f64(), crate::model::describe(m, &m.edges[&id]));
            }
            r
        });
        if let Some(t) = t0 {
            eprintln!("edges {:.2}s", t.elapsed().as_secs_f64());
        }
        to_fit.iter().map(|x| x.0).zip(results).collect()
    };
    let ids: Vec<usize> = m.edges.keys().copied().collect();
    for id in ids {
        let e = m.edges[&id].clone();
        if e.tolerant {
            report.tolerant_edges += 1;
            report.max_edge_tolerance = report.max_edge_tolerance.max(e.tolerance);
        }
        let mut c = e.curve;
        if let Curve::Trimmed { basis, .. } = m.geo.curves[c] {
            c = basis;
        }
        let p = |m: &Model, v: usize| m.vertices[&v].p;
        let (curve, t0, t1) = if writable(&m.geo.curves[c]) {
            report.exact_edges += 1;
            let vtol = e.v.map_or(0.0, |v| {
                v.iter()
                    .map(|i| m.vertices[i].tolerance)
                    .fold(0.0, f64::max)
            });
            let (t0, t1) = range(
                &m.geo,
                c,
                e.same_sense,
                e.v.map(|v| (p(&m, v[0]), p(&m, v[1]))),
                &e,
                vtol,
            )?;
            (c, t0, t1)
        } else if let (Curve::SpCurve { surface, c2, .. }, true) = (
            &m.geo.curves[c],
            matches!(&m.geo.curves[c], Curve::SpCurve { surface, .. } if matches!(m.geo.surfaces[*surface].kind, SurfKind::Plane { .. })),
        ) {
            // On a plane the 2D B-spline maps to 3D by an affine map: exact.
            let SurfKind::Plane { p: o, n, x } = m.geo.surfaces[*surface].kind else {
                unreachable!()
            };
            let y = cross(n, x);
            let mut b = c2.clone();
            for q in &mut b.ctrl {
                *q = add(o, add(mul(x, q[0]), mul(y, q[1])));
            }
            b.dim = 3;
            let nc = m.geo.add_curve(Curve::BSpline(b));
            report.exact_edges += 1;
            let (t0, t1) = range(
                &m.geo,
                nc,
                e.same_sense,
                e.v.map(|v| (p(&m, v[0]), p(&m, v[1]))),
                &e,
                0.0,
            )?;
            (nc, t0, t1)
        } else {
            let r = fitted
                .remove(&e.id)
                .ok_or("edge fitted twice")?
                .map_err(|err| format!("edge {}: {err}", e.id))?;
            report.fitted_curves += 1;
            if std::env::var_os("CADRS_PS_PROFILE").is_some() && r.error > 1e-6 {
                eprintln!(
                    "edge {} error {:.2e} m ({})",
                    e.id,
                    r.error,
                    crate::model::describe(&m, &e)
                );
            }
            if r.from_chart {
                report.chart_edges += 1;
            } else {
                if r.error > report.max_error {
                    report.max_error = r.error;
                    report.worst = format!("edge {}", e.id);
                }
            }
            (m.geo.add_curve(Curve::BSpline(r.curve)), r.t0, r.t1)
        };
        // A ring edge gets a vertex at its start.
        let v = match e.v {
            Some(v) => v,
            None => {
                let vid = m.new_id();
                let pt = m.geo.curve_point(curve, t0);
                m.vertices.insert(
                    vid,
                    Vertex {
                        id: vid,
                        p: pt,
                        tolerance: 0.0,
                    },
                );
                report.ring_vertices += 1;
                [vid, vid]
            }
        };
        edges.insert(
            id,
            REdge {
                id,
                v,
                curve,
                t0,
                t1,
            },
        );
    }

    fit::orient_fitted_faces(&mut m, &edges)?;

    // Faces without a boundary: split along seams.
    let faces = std::mem::take(&mut m.faces);
    let mut out = Vec::new();
    for f in faces {
        // A whole sphere or torus stays one face with no bounds, as cadrs's own STEP writes it.
        if !f.loops.is_empty()
            || matches!(
                m.geo.surfaces[f.surface].kind,
                SurfKind::Sphere { .. } | SurfKind::Torus { .. }
            )
        {
            out.push(f);
            continue;
        }
        let pieces = match m.geo.surfaces[f.surface].kind.clone() {
            SurfKind::Sphere { c, a, x, r } => split_sphere(&mut m, &mut edges, &f, c, a, x, r),
            SurfKind::Torus { c, a, x, big, r } => {
                split_torus(&mut m, &mut edges, &f, c, a, x, big, r)
            }
            _ => return Err(format!("face {} has no boundary and no seam rule", f.id)),
        };
        report.split_faces += 1;
        // Shells refer to the face: refer to its pieces instead.
        for b in &mut m.bodies {
            for r in &mut b.regions {
                for s in &mut r.shells {
                    for list in [&mut s.faces, &mut s.reversed] {
                        if let Some(i) = list.iter().position(|&x| x == f.id) {
                            list.splice(i..=i, pieces.iter().map(|p| p.id));
                        }
                    }
                }
            }
        }
        out.extend(pieces);
    }
    m.faces = out;
    Ok(Resolved {
        model: m,
        edges,
        report,
    })
}

/// The parameters of an exact curve between the edge's vertices, in the edge's direction.
fn range(
    g: &Geo,
    c: CurveId,
    same: bool,
    ends: Option<(V3, V3)>,
    e: &Edge,
    vtol: f64,
) -> Result<(f64, f64), String> {
    let Some((p0, p1)) = ends else {
        let [a, b] = match g.curves[c] {
            Curve::Circle { .. } | Curve::Ellipse { .. } => [0.0, TAU],
            _ => g.curve_range(c),
        };
        return Ok(if same { (a, b) } else { (b, a) });
    };
    let (a, da) = g.curve_project(c, p0);
    let (b, db) = g.curve_project(c, p1);
    let gap = da.max(db);
    // A tolerant vertex may sit off its curve by its tolerance; beyond that up to 10 µm it is
    // still written (and counted in the report), further off the edge is refused.
    if gap > 1e-5_f64.max(e.tolerance * 2.0).max(vtol) {
        return Err(format!(
            "edge {}: its vertices are {gap:.2e} m off its curve",
            e.id
        ));
    }
    let (t0, mut t1) = (a, b);
    match &g.curves[c] {
        Curve::Circle { .. } | Curve::Ellipse { .. } => {
            if same {
                t1 = t0 + modp(t1 - t0, TAU);
                if t1 - t0 < 1e-12 {
                    t1 = t0 + TAU;
                }
            } else {
                t1 = t0 - modp(t0 - t1, TAU);
                if t0 - t1 < 1e-12 {
                    t1 = t0 - TAU;
                }
            }
        }
        Curve::BSpline(bc) if bc.closed && e.v.is_some_and(|v| v[0] == v[1]) => {
            let [x, y] = bc.range();
            return Ok(if same { (x, y) } else { (y, x) });
        }
        Curve::BSpline(bc) => {
            // A curve closed in space with a vertex at its seam: the projection can land at
            // either end of the range; take the end the edge's direction needs.
            let [lo, hi] = bc.range();
            let closed = dist(bc.eval(lo).0, bc.eval(hi).0) < 1e-9;
            let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (hi - lo).abs().max(1.0);
            let mut t0 = t0;
            if closed && (t1 > t0) != same {
                if same {
                    if near(t0, hi) {
                        t0 = lo;
                    } else if near(t1, lo) {
                        t1 = hi;
                    }
                } else if near(t0, lo) {
                    t0 = hi;
                } else if near(t1, hi) {
                    t1 = lo;
                }
            }
            if (t1 > t0) != same {
                return Err(format!(
                    "edge {} runs against its sense ({t0} -> {t1})",
                    e.id
                ));
            }
            return Ok((t0, t1));
        }
        _ => {
            if (t1 > t0) != same {
                return Err(format!(
                    "edge {} runs against its sense ({t0} -> {t1})",
                    e.id
                ));
            }
        }
    }
    Ok((t0, t1))
}

/// A loop listed counter-clockwise in (u, v) bounds the face on its natural normal's side;
/// reversed when the face's outward side is the other one.
fn orient(f: &Face, co: Vec<Coedge>) -> Vec<Coedge> {
    if f.same_sense {
        co
    } else {
        co.into_iter()
            .rev()
            .map(|c| Coedge {
                edge: c.edge,
                sense: !c.sense,
            })
            .collect()
    }
}

fn add_vertex(m: &mut Model, p: V3) -> usize {
    let id = m.new_id();
    m.vertices.insert(
        id,
        Vertex {
            id,
            p,
            tolerance: 0.0,
        },
    );
    id
}

fn add_edge(
    m: &mut Model,
    edges: &mut std::collections::BTreeMap<usize, REdge>,
    curve: Curve,
    t0: f64,
    t1: f64,
    v0: usize,
    v1: usize,
) -> usize {
    let id = m.new_id();
    let c = m.geo.add_curve(curve);
    edges.insert(
        id,
        REdge {
            id,
            v: [v0, v1],
            curve: c,
            t0,
            t1,
        },
    );
    id
}

#[allow(clippy::too_many_arguments)]
fn split_sphere(
    m: &mut Model,
    edges: &mut std::collections::BTreeMap<usize, REdge>,
    f: &Face,
    c: V3,
    z: V3,
    x: V3,
    r: f64,
) -> Vec<Face> {
    let y = cross(z, x);
    let s = add_vertex(m, sub(c, mul(z, r)));
    let n = add_vertex(m, add(c, mul(z, r)));
    let mut meridian = |m: &mut Model, u: f64| {
        let d = add(mul(x, u.cos()), mul(y, u.sin()));
        add_edge(
            m,
            edges,
            Curve::Circle {
                c,
                n: cross(d, z),
                x: d,
                r,
            },
            -PI / 2.0,
            PI / 2.0,
            s,
            n,
        )
    };
    let m0 = meridian(m, 0.0);
    let m1 = meridian(m, PI);
    let co = |e: usize, sense: bool| Coedge { edge: e, sense };
    let mk = |m: &mut Model, loop_: Vec<Coedge>| Face {
        id: m.new_id(),
        source: f.source,
        surface: f.surface,
        same_sense: f.same_sense,
        loops: vec![Loop {
            coedges: orient(f, loop_),
            vertex: None,
        }],
    };
    vec![
        mk(m, vec![co(m1, true), co(m0, false)]),
        mk(m, vec![co(m0, true), co(m1, false)]),
    ]
}

#[allow(clippy::too_many_arguments)]
fn split_torus(
    m: &mut Model,
    edges: &mut std::collections::BTreeMap<usize, REdge>,
    f: &Face,
    c: V3,
    z: V3,
    x: V3,
    big: f64,
    r: f64,
) -> Vec<Face> {
    let y = cross(z, x);
    let dir = |u: f64| add(mul(x, u.cos()), mul(y, u.sin()));
    let p = |u: f64, v: f64| add(c, add(mul(dir(u), big + r * v.cos()), mul(z, r * v.sin())));
    let mut vs = [[0usize; 2]; 2];
    for (u, row) in vs.iter_mut().enumerate() {
        for (v, slot) in row.iter_mut().enumerate() {
            *slot = add_vertex(m, p(u as f64 * PI, v as f64 * PI));
        }
    }
    // meridian at u (the tube's circle, parameter v), parallel at v (round the axis, parameter u)
    let mut mer = [[0usize; 2]; 2];
    let mut par = [[0usize; 2]; 2];
    for u in 0..2 {
        for h in 0..2 {
            let d = dir(u as f64 * PI);
            let curve = Curve::Circle {
                c: add(c, mul(d, big)),
                n: cross(d, z),
                x: d,
                r,
            };
            mer[u][h] = add_edge(
                m,
                edges,
                curve,
                h as f64 * PI,
                (h + 1) as f64 * PI,
                vs[u][h],
                vs[u][(h + 1) % 2],
            );
        }
    }
    for v in 0..2 {
        for h in 0..2 {
            let vv = v as f64 * PI;
            let curve = Curve::Circle {
                c: add(c, mul(z, r * vv.sin())),
                n: z,
                x,
                r: big + r * vv.cos(),
            };
            par[v][h] = add_edge(
                m,
                edges,
                curve,
                h as f64 * PI,
                (h + 1) as f64 * PI,
                vs[h][v],
                vs[(h + 1) % 2][v],
            );
        }
    }
    let co = |e: usize, sense: bool| Coedge { edge: e, sense };
    let mut out = Vec::new();
    for hu in 0..2 {
        for hv in 0..2 {
            let u1 = (hu + 1) % 2;
            let l = vec![
                co(par[hv][hu], true),
                co(mer[u1][hv], true),
                co(par[(hv + 1) % 2][hu], false),
                co(mer[hu][hv], false),
            ];
            out.push(Face {
                id: m.new_id(),
                source: f.source,
                surface: f.surface,
                same_sense: f.same_sense,
                loops: vec![Loop {
                    coedges: orient(f, l),
                    vertex: None,
                }],
            });
        }
    }
    out
}
