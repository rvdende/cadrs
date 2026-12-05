//! Curves on faces: curves projected onto faces along a direction (Onshape's Projected curve),
//! and faces split along curves that lie on them (Onshape's Split of faces by a curve).
//!
//! A projection casts a line along the direction from points of the curve, every few degrees
//! of it, and keeps where each first meets one of the faces; the points are approximated by a
//! cubic B-spline within a hair of them (a curve leaving the faces breaks there).
//!
//! A split takes the stretch of the curve that runs across the face (its points' feet on the
//! face's surface inside the face), from where it meets the face's boundary to where it leaves
//! it: those boundary edges are split there, the stretch is a new edge (its p-curve the feet's
//! (u, v) interpolated at the curve's parameters) and the face is traced into pieces along it
//! ([`super::heal_split::trace_pieces`]).

use std::sync::Arc;

use super::classify::{InFace, face_polygons, in_face};
use super::curve::Curve;
use super::kernel::NativeKernel;
use super::math::*;
use super::nurbs::{NurbsCurve, basis_ders, find_span};
use super::split::Arc as SArc;
use super::sweep::path::{Seg, chain, path_segments};
use super::tol;
use super::topo::{Body, Edge};
use crate::*;

fn invalid(why: &str) -> KernelError {
    KernelError::InvalidParameter(why.into())
}

/// Samples of each curve of a projection.
const PROJECT_SAMPLES: usize = 160;
/// Samples of a cut along its curve.
const CUT_SAMPLES: usize = 200;

/// The curves projected onto the faces (see the module docs): one B-spline per stretch that
/// lands on them.
pub fn project_curve(k: &NativeKernel, spec: &ProjectCurveSpec) -> Result<Vec<Bspline3>> {
    let d = spec
        .direction
        .try_normalize(tol::DEGENERATE)
        .ok_or_else(|| invalid("A projection needs a direction"))?;
    if spec.faces.is_empty() {
        return Err(invalid("Select the faces to project onto"));
    }
    let segs = path_segments(k, &spec.curves)?;
    let (segs, _) = chain(segs).map_err(|_| invalid("The curves must join end to end"))?;
    let mut targets: Vec<Target> = Vec::new();
    let mut size: f64 = 1.0;
    for (b, f) in &spec.faces {
        let body = k.get(*b)?.clone();
        let fi = f.0 as usize;
        if fi >= body.faces.len() {
            return Err(invalid("A face to project onto no longer exists"));
        }
        size = size.max(body.face_bbox(fi).diagonal());
        targets.push(Target::new(body, fi));
    }
    for s in &segs {
        size = size.max(s.start().coords.norm()).max(s.end().coords.norm());
    }
    let reach = 4.0 * size;
    let near = 1e-7 * size;
    let cast = |p: P3| -> Option<P3> {
        // The nearest hit along the direction, else the nearest the other way.
        let mut best: Option<(f64, P3)> = None;
        for target in &targets {
            for (t, q) in target.hits(p, d, near) {
                let key = if t >= -near { t } else { reach - t };
                if best.is_none_or(|(k, _)| key < k) {
                    best = Some((key, q));
                }
            }
        }
        best.map(|b| b.1)
    };
    // (A line through where two faces meet may miss both: a miss or two in a row is bridged.)
    let mut pieces: Vec<Vec<P3>> = vec![Vec::new()];
    let mut misses = 0;
    for (si, s) in segs.iter().enumerate() {
        for j in 0..=PROJECT_SAMPLES {
            if si > 0 && j == 0 {
                continue;
            }
            let p = point_at(s, j as f64 / PROJECT_SAMPLES as f64);
            match cast(p) {
                Some(q) => {
                    pieces.last_mut().unwrap().push(q);
                    misses = 0;
                }
                None => {
                    misses += 1;
                    if misses == 3 && !pieces.last().unwrap().is_empty() {
                        pieces.push(Vec::new());
                    }
                }
            }
        }
    }
    let out: Vec<Bspline3> = pieces
        .into_iter()
        .filter(|p| p.len() >= 4)
        .map(|pts| approximate(&pts, 1e-6 * size).to_bspline())
        .collect();
    if out.is_empty() {
        return Err(invalid("The curves don't land on the faces"));
    }
    Ok(out)
}

/// A face a projection lands on, with a grid of its surface's points over its (u, v) box: the
/// starts for finding where a line crosses it (every crossing, though faces of one surface
/// share it).
struct Target {
    body: Arc<Body>,
    face: usize,
    polys: Vec<Vec<P2>>,
    grid: Vec<(P2, P3)>,
}

impl Target {
    const GRID: usize = 24;

    fn new(body: Arc<Body>, face: usize) -> Self {
        let polys = face_polygons(&body, &body.faces[face]);
        let f = &body.faces[face];
        let mut grid = Vec::new();
        if let Some(((u0, u1), (v0, v1))) = super::heal_split::face_uv_box(&body, face) {
            for i in 0..=Self::GRID {
                for j in 0..=Self::GRID {
                    let uv = P2::new(
                        u0 + (u1 - u0) * i as f64 / Self::GRID as f64,
                        v0 + (v1 - v0) * j as f64 / Self::GRID as f64,
                    );
                    grid.push((uv, f.surf.eval(uv.x, uv.y)));
                }
            }
        }
        Self {
            body,
            face,
            polys,
            grid,
        }
    }

    /// Where the line through `p` along the unit `d` crosses the face: (its parameter, the
    /// point), by Newton's method from the grid points nearest the line.
    fn hits(&self, p: P3, d: V3, tol: f64) -> Vec<(f64, P3)> {
        let f = &self.body.faces[self.face];
        let off = |q: &P3| {
            let w = q - p;
            (w - d * w.dot(&d)).norm()
        };
        let mut seeds: Vec<(f64, P2)> = self.grid.iter().map(|(uv, q)| (off(q), *uv)).collect();
        seeds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut out: Vec<(f64, P3)> = Vec::new();
        for (_, uv0) in seeds.into_iter().take(6) {
            let (mut u, mut v) = (uv0.x, uv0.y);
            let mut t = (f.surf.eval(u, v) - p).dot(&d);
            let mut done = false;
            for _ in 0..40 {
                let (q, su, sv) = f.surf.d1(u, v);
                let r = q - (p + d * t);
                if r.norm() < 1e-10 * (1.0 + q.coords.norm()) {
                    done = true;
                    break;
                }
                let m = nalgebra::Matrix3::from_columns(&[su, sv, -d]);
                let Some(x) = m.lu().solve(&(-r)) else { break };
                u += x[0];
                v += x[1];
                t += x[2];
            }
            if !done {
                continue;
            }
            let q = p + d * t;
            if in_face(&self.polys, &f.surf, P2::new(u, v), tol) == InFace::Outside {
                continue;
            }
            if !out.iter().any(|(s, _)| (s - t).abs() < 1e-6) {
                out.push((t, q));
            }
        }
        out
    }
}

/// The point a fraction `f` along a segment in its direction of travel.
fn point_at(s: &Seg, f: f64) -> P3 {
    let t = if s.rev {
        s.t1 + (s.t0 - s.t1) * f
    } else {
        s.t0 + (s.t1 - s.t0) * f
    };
    s.c.point(t)
}

/// A cubic B-spline through the ends of `pts` and within `tol` of the rest (at chord-length
/// parameters on [0, 1]): least squares on uniform spans, doubled until it fits.
pub(crate) fn approximate(pts: &[P3], tol: f64) -> NurbsCurve {
    let mut params = vec![0.0];
    for w in pts.windows(2) {
        params.push(params.last().unwrap() + (w[1] - w[0]).norm().max(tol::DEGENERATE));
    }
    let total = *params.last().unwrap();
    for p in &mut params {
        *p /= total;
    }
    let deg = 3;
    let mut spans = 4;
    loop {
        let c = least_squares(pts, &params, deg, spans);
        let worst = pts
            .iter()
            .zip(&params)
            .map(|(p, t)| (c.point(*t) - p).norm())
            .fold(0.0, f64::max);
        if worst <= tol || spans * 2 + deg >= pts.len() {
            return if worst <= tol {
                c
            } else {
                NurbsCurve::interpolate(pts, &params, deg, None, None)
            };
        }
        spans *= 2;
    }
}

/// The least-squares cubic on `spans` uniform spans through `pts` at `params`, its ends on the
/// first and last point.
fn least_squares(pts: &[P3], params: &[f64], deg: usize, spans: usize) -> NurbsCurve {
    let mut knots = vec![0.0; deg + 1];
    knots.extend((1..spans).map(|i| i as f64 / spans as f64));
    knots.extend(std::iter::repeat_n(1.0, deg + 1));
    let n = knots.len() - deg - 1;
    let mut a = nalgebra::DMatrix::<f64>::zeros(pts.len(), n);
    let mut rhs = nalgebra::DMatrix::<f64>::zeros(pts.len(), 3);
    for (r, (p, &t)) in pts.iter().zip(params).enumerate() {
        // The ends weigh as much as all the rest, so the curve runs through them.
        let w = if r == 0 || r + 1 == pts.len() {
            1e4
        } else {
            1.0
        };
        let span = find_span(n - 1, deg, t, &knots);
        let b = basis_ders(span, t, deg, 0, &knots);
        for (j, x) in b[0].iter().enumerate() {
            a[(r, span - deg + j)] = x * w;
        }
        for c in 0..3 {
            rhs[(r, c)] = p[c] * w;
        }
    }
    let sol = a
        .svd(true, true)
        .solve(&rhs, tol::ROUNDOFF_FINE)
        .unwrap_or_else(|_| nalgebra::DMatrix::zeros(n, 3));
    let mut cps: Vec<P3> = (0..n)
        .map(|i| P3::new(sol[(i, 0)], sol[(i, 1)], sol[(i, 2)]))
        .collect();
    cps[0] = pts[0];
    cps[n - 1] = pts[pts.len() - 1];
    NurbsCurve {
        degree: deg,
        knots,
        cps: cps.iter().map(|p| super::nurbs::hom(p, 1.0)).collect(),
    }
}

/// The faces of `body` split along the curves (see the module docs): each face, and the pieces
/// earlier curves cut it into, cut where a curve runs across it.
pub fn split_faces_by_curves(
    k: &mut NativeKernel,
    body: BodyId,
    faces: &[FaceId],
    curves: &[PathCurve],
) -> Result<OpResult> {
    let segs = path_segments(k, curves)?;
    let mut b = (**k.get(body)?).clone();
    // The face of `body` each face is (a piece of).
    let mut from: Vec<usize> = (0..b.faces.len()).collect();
    let mut cut = false;
    for f in faces {
        let fi = f.0 as usize;
        if fi >= b.faces.len() {
            return Err(invalid("A face to split no longer exists"));
        }
        for s in &segs {
            let pieces: Vec<usize> = (0..b.faces.len()).filter(|&g| from[g] == fi).collect();
            for g in pieces {
                if let Some(out) = split_face_drawn(&mut b, g, &s.c, s.t0, s.t1) {
                    from.extend(out[1..].iter().map(|_| fi));
                    cut = true;
                }
            }
        }
    }
    // No curve alone runs across a face: the curves joined end to end, as one (a line drawn in
    // several pieces from edge to edge).
    if !cut
        && segs.len() > 1
        && let Ok((ordered, false)) = chain(segs)
    {
        const PER: usize = 32;
        let mut points: Vec<P3> = Vec::new();
        for s in &ordered {
            for i in 0..=PER {
                let w = i as f64 / PER as f64;
                let t = if s.rev {
                    s.t1 + (s.t0 - s.t1) * w
                } else {
                    s.t0 + (s.t1 - s.t0) * w
                };
                let p = s.c.point(t);
                if points.last().is_none_or(|q| (q - p).norm() > tol::point()) {
                    points.push(p);
                }
            }
        }
        if points.len() >= 4 {
            let mut ts = vec![0.0];
            for w in points.windows(2) {
                ts.push(ts[ts.len() - 1] + (w[1] - w[0]).norm());
            }
            let total = ts[ts.len() - 1];
            let whole = Curve::Nurbs(Arc::new(NurbsCurve::interpolate(
                &points, &ts, 3, None, None,
            )));
            for f in faces {
                let fi = f.0 as usize;
                let pieces: Vec<usize> = (0..b.faces.len()).filter(|&g| from[g] == fi).collect();
                for g in pieces {
                    if let Some(out) = split_face_drawn(&mut b, g, &whole, 0.0, total) {
                        from.extend(out[1..].iter().map(|_| fi));
                        cut = true;
                    }
                }
            }
        }
    }
    if !cut {
        return Err(invalid("The split curve doesn't run across the faces"));
    }
    b.fit_tolerances(1e-3);
    let history = History {
        modified: from
            .iter()
            .enumerate()
            .map(|(i, f)| {
                (
                    FaceId(i as u64),
                    InputFace {
                        body,
                        face: FaceId(*f as u64),
                    },
                )
            })
            .collect(),
        ..History::default()
    };
    let id = k.insert(b);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// Splits face `fi` of `b` along the stretch of curve `c` (over [t0, t1]) that runs across it,
/// boundary to boundary. Returns the faces it became (`fi` first); `None`, leaving `b` as it
/// was, when the curve doesn't run across the face.
pub(crate) fn split_face_curve(
    b: &mut Body,
    fi: usize,
    c: &Curve,
    t0: f64,
    t1: f64,
) -> Option<Vec<usize>> {
    split_face(b, fi, c, t0, t1, false)
}

/// [`split_face_curve`] for a curve a person drew, which may run near the face rather than on
/// it.
fn split_face_drawn(b: &mut Body, fi: usize, c: &Curve, t0: f64, t1: f64) -> Option<Vec<usize>> {
    split_face(b, fi, c, t0, t1, true)
}

fn split_face(
    b: &mut Body,
    fi: usize,
    c: &Curve,
    t0: f64,
    t1: f64,
    near: bool,
) -> Option<Vec<usize>> {
    let mut trial = b.clone();
    let out = split_in(&mut trial, fi, c, t0, t1, near)?;
    *b = trial;
    Some(out)
}

fn split_in(
    b: &mut Body,
    fi: usize,
    c: &Curve,
    t0: f64,
    t1: f64,
    near: bool,
) -> Option<Vec<usize>> {
    let f = b.faces[fi].clone();
    let surf = f.surf.clone();
    let polys = face_polygons(b, &f);
    let size = b.face_bbox(fi).diagonal().max(tol::point());
    // (A curve fitted to points on the face, as a blend's rail, strays a little between them.)
    let on = 1e-4 * size;
    let at = |i: usize| t0 + (t1 - t0) * i as f64 / CUT_SAMPLES as f64;
    // A curve drawn near the face (through points picked on it, straight between them): its
    // feet on the surface are the cut.
    let fitted;
    let c = if !near {
        c
    } else {
        let mut hint: Option<(f64, f64)> = None;
        let feet: Vec<P3> = (0..=CUT_SAMPLES)
            .map(|i| {
                let (u, v) = surf.project(&c.point(at(i)), hint);
                hint = Some((u, v));
                surf.eval(u, v)
            })
            .collect();
        let stray = (0..=CUT_SAMPLES)
            .map(|i| (feet[i] - c.point(at(i))).norm())
            .fold(0.0, f64::max);
        if stray > on && stray < 0.05 * size {
            let ts: Vec<f64> = (0..=CUT_SAMPLES).map(at).collect();
            fitted = Curve::Nurbs(Arc::new(NurbsCurve::interpolate(&feet, &ts, 3, None, None)));
            &fitted
        } else {
            c
        }
    };
    // 1. Which samples of the curve lie on the face.
    let mut hint: Option<(f64, f64)> = None;
    let mut inside = Vec::with_capacity(CUT_SAMPLES + 1);
    for i in 0..=CUT_SAMPLES {
        let p = c.point(at(i));
        let (u, v) = surf.project(&p, hint);
        hint = Some((u, v));
        let lies = (surf.eval(u, v) - p).norm() < on
            && in_face(&polys, &surf, P2::new(u, v), on) != InFace::Outside;
        inside.push(lies);
    }
    let first = inside.iter().position(|x| *x)?;
    let last = inside.iter().rposition(|x| *x)?;
    if last <= first || inside[first..=last].iter().any(|x| !x) {
        return None;
    }
    // Where it enters and leaves the face, between an outside sample and an inside one.
    let lies = |t: f64| -> bool {
        let p = c.point(t);
        let (u, v) = surf.project(&p, None);
        (surf.eval(u, v) - p).norm() < on
            && in_face(&polys, &surf, P2::new(u, v), on) != InFace::Outside
    };
    let edge_of = |out: f64, inn: f64| -> f64 { super::math::bisect(out, inn, |m| !lies(m)).1 };
    let ta = if first == 0 {
        t0
    } else {
        edge_of(at(first - 1), at(first))
    };
    let tb = if last == CUT_SAMPLES {
        t1
    } else {
        edge_of(at(last + 1), at(last))
    };
    // 2. The boundary edges split where it meets them (each end moved onto its edge: where
    // the curve comes nearest it).
    let mut ends = [0usize; 2];
    let mut at_ends = [ta, tb];
    let window = 2.0 * (t1 - t0) / CUT_SAMPLES as f64;
    for (k, t) in [ta, tb].into_iter().enumerate() {
        let p = c.point(t);
        let mut best: Option<(f64, usize, f64)> = None;
        for co in b.faces[fi].loops.iter().flatten() {
            let e = &b.edges[co.edge];
            if e.degenerate {
                continue;
            }
            let (lo, hi) = (e.t[0].min(e.t[1]), e.t[0].max(e.t[1]));
            let s = e.curve.closest(&p, lo, hi);
            let d = (e.point(s) - p).norm();
            if best.is_none_or(|(bd, ..)| d < bd) {
                best = Some((d, co.edge, s));
            }
        }
        let (d, e, mut s) = best?;
        if d > 1e-3 * size {
            // It ends inside the face: no cut.
            return None;
        }
        let ed = &b.edges[e];
        let (lo, hi) = (ed.t[0].min(ed.t[1]), ed.t[0].max(ed.t[1]));
        let mut t = t;
        for _ in 0..30 {
            let near = c.closest(&ed.point(s), (t - window).max(t0), (t + window).min(t1));
            let s2 = ed.curve.closest(&c.point(near), lo, hi);
            let done = (near - t).abs() < 1e-14 * (1.0 + t.abs()) && (s2 - s).abs() < 1e-14;
            t = near;
            s = s2;
            if done {
                break;
            }
        }
        at_ends[k] = t;
        ends[k] = if (ed.point(s) - b.verts[ed.v[0]].p).norm() < on {
            ed.v[0]
        } else if (ed.point(s) - b.verts[ed.v[1]].p).norm() < on {
            ed.v[1]
        } else {
            super::unify::split_edge(b, e, s)
        };
    }
    if ends[0] == ends[1] {
        return None;
    }
    let [ta, tb] = at_ends;
    // 3. The cut: the curve between, its p-curve its feet's (u, v).
    let m = 64;
    let ts: Vec<f64> = (0..=m)
        .map(|i| ta + (tb - ta) * i as f64 / m as f64)
        .collect();
    let mut hint: Option<(f64, f64)> = None;
    let uv: Vec<P3> = ts
        .iter()
        .map(|t| {
            let (u, v) = surf.project(&c.point(*t), hint);
            hint = Some((u, v));
            P3::new(u, v, 0.0)
        })
        .collect();
    let pc = Curve::Nurbs(Arc::new(NurbsCurve::interpolate(&uv, &ts, 3, None, None)));
    b.edges.push(Edge {
        curve: c.clone(),
        t: [ta, tb],
        v: ends,
        degenerate: false,
        tol: super::topo::TOL_MIN,
    });
    let cut = SArc {
        edge: b.edges.len() - 1,
        fwd: true,
        pc,
        t: [ta, tb],
        v: ends,
        cut: true,
        deg: false,
    };
    super::heal_split::trace_pieces(b, fi, vec![cut])
}

/// A body whose solids are pinched along a line, with each side its own: where two faces touch
/// along a straight line between two vertices of both (a slot's flat end tangent to a hole),
/// each is split along it and each half joined to the other face's half on its side, so the
/// material either side holds together through no edge. None where there is no such line.
pub(crate) fn unpinch(b: &Body) -> Option<Body> {
    use std::collections::{BTreeMap, BTreeSet};
    let verts_of = |f: &super::topo::Face| -> BTreeSet<usize> {
        f.loops
            .iter()
            .flatten()
            .flat_map(|c| b.edges[c.edge].v)
            .collect()
    };
    let mut at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (fi, f) in b.faces.iter().enumerate() {
        for v in verts_of(f) {
            at.entry(v).or_default().push(fi);
        }
    }
    let mut shared: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (v, faces) in &at {
        for (i, &f) in faces.iter().enumerate() {
            for &g in &faces[i + 1..] {
                shared.entry((f, g)).or_default().push(*v);
            }
        }
    }
    // The lines: two faces, and two vertices of both with no edge of either between them.
    let mut lines: Vec<(usize, usize, usize, usize)> = Vec::new();
    for ((f, g), vs) in &shared {
        if vs.len() < 2 || b.faces[*f].surf == b.faces[*g].surf {
            continue;
        }
        let joined = |fi: usize, a: usize, c: usize| {
            b.faces[fi].loops.iter().flatten().any(|co| {
                let v = b.edges[co.edge].v;
                (v[0] == a && v[1] == c) || (v[0] == c && v[1] == a)
            })
        };
        for (i, &va) in vs.iter().enumerate() {
            for &vb in &vs[i + 1..] {
                if joined(*f, va, vb) || joined(*g, va, vb) {
                    continue;
                }
                let (pa, pb) = (b.verts[va].p, b.verts[vb].p);
                let len = (pb - pa).norm();
                if len < tol::point() {
                    continue;
                }
                // On both faces, inside them, and tangent all along.
                let touches = [0.25, 0.5, 0.75].iter().all(|s| {
                    let p = pa + (pb - pa) * *s;
                    let mut normals = Vec::new();
                    for fi in [*f, *g] {
                        let face = &b.faces[fi];
                        let (u, v) = face.surf.project(&p, None);
                        if (face.surf.eval(u, v) - p).norm() > tol::point()
                            || in_face(
                                &face_polygons(b, face),
                                &face.surf,
                                P2::new(u, v),
                                1e-9 * len,
                            ) != InFace::Inside
                        {
                            return false;
                        }
                        normals.push(face.surf.normal(u, v));
                    }
                    normals[0].cross(&normals[1]).norm() < 1e-9
                });
                if touches {
                    lines.push((*f, *g, va, vb));
                }
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let mut out = b.clone();
    let mut changed = false;
    let mut cut_surfaces = Vec::new();
    for (f, g, va, vb) in lines {
        let (pa, pb) = (out.verts[va].p, out.verts[vb].p);
        let line = Curve::Line { o: pa, d: pb - pa };
        let mut trial = out.clone();
        // (A face cut by an earlier line: the piece of it this line crosses.)
        let cut = |trial: &mut Body, fi: usize| -> Option<usize> {
            let surf = trial.faces[fi].surf.clone();
            let mid = pa + (pb - pa) * 0.5;
            let on = (0..trial.faces.len())
                .filter(|&i| trial.faces[i].surf == surf)
                .find(|&i| {
                    let face = &trial.faces[i];
                    let (u, v) = face.surf.project(&mid, None);
                    in_face(&face_polygons(trial, face), &face.surf, P2::new(u, v), 1e-9)
                        == InFace::Inside
                })?;
            split_in(trial, on, &line, 0.0, 1.0, false)?;
            Some(trial.edges.len() - 1)
        };
        let Some(ef) = cut(&mut trial, f) else {
            continue;
        };
        let Some(eg) = cut(&mut trial, g) else {
            continue;
        };
        if trial.edges[ef].v != trial.edges[eg].v {
            continue;
        }
        // Each use of the two new edges, with the way its face runs from the line.
        let uses = |trial: &Body, e: usize| -> Vec<(usize, usize, usize, V3)> {
            let mut found = Vec::new();
            for (fi, face) in trial.faces.iter().enumerate() {
                for (li, l) in face.loops.iter().enumerate() {
                    for (ci, co) in l.iter().enumerate() {
                        if co.edge != e {
                            continue;
                        }
                        let p = pa + (pb - pa) * 0.5;
                        let (u, v) = face.surf.project(&p, None);
                        let n = face.surf.normal(u, v) * if face.sense { 1.0 } else { -1.0 };
                        let t = (pb - pa) * if co.fwd { 1.0 } else { -1.0 };
                        found.push((fi, li, ci, n.cross(&t)));
                    }
                }
            }
            found
        };
        let (uf, ug) = (uses(&trial, ef), uses(&trial, eg));
        if uf.len() != 2 || ug.len() != 2 {
            continue;
        }
        // The half of `g` on the side of `f`'s first half takes `f`'s edge; `f`'s other half
        // takes `g`'s.
        let with_first = if uf[0].3.dot(&ug[0].3) > 0.0 { 0 } else { 1 };
        let (g1, f2) = (ug[with_first], uf[1]);
        let fwd = |trial: &Body, u: (usize, usize, usize, V3)| trial.faces[u.0].loops[u.1][u.2].fwd;
        if fwd(&trial, uf[0]) == fwd(&trial, g1) {
            continue;
        }
        trial.edges[eg].t = trial.edges[ef].t;
        trial.faces[g1.0].loops[g1.1][g1.2].edge = ef;
        trial.faces[f2.0].loops[f2.1][f2.2].edge = eg;
        for fi in [f, g] {
            if !cut_surfaces.contains(&b.faces[fi].surf) {
                cut_surfaces.push(b.faces[fi].surf.clone());
            }
        }
        out = trial;
        changed = true;
    }
    if !changed {
        return None;
    }
    // (A piece cut in two where the face's seam ran is one face again; not in a body with
    // voids, whose shells the merge would leave to sort out.)
    if out.shells.len() != out.solids.len() {
        return Some(out);
    }
    let surfaces: Vec<_> = out.faces.iter().map(|f| f.surf.clone()).collect();
    let from = vec![Vec::new(); out.faces.len()];
    super::unify::merge_faces(&mut out, from, &|f, g| {
        surfaces[f] == surfaces[g] && cut_surfaces.contains(&surfaces[f])
    });
    // The shells again, of the faces as they now are: those that hold together through edges.
    let by_edge = out.edge_faces();
    let mut shell_of = vec![usize::MAX; out.faces.len()];
    let mut shells: Vec<Vec<usize>> = Vec::new();
    for start in 0..out.faces.len() {
        if shell_of[start] != usize::MAX {
            continue;
        }
        shell_of[start] = shells.len();
        let (mut stack, mut faces) = (vec![start], Vec::new());
        while let Some(f) = stack.pop() {
            faces.push(f);
            for co in out.faces[f].loops.iter().flatten() {
                for &g in by_edge[co.edge].iter() {
                    if shell_of[g] == usize::MAX {
                        shell_of[g] = shells.len();
                        stack.push(g);
                    }
                }
            }
        }
        faces.sort_unstable();
        shells.push(faces);
    }
    out.solids = (0..shells.len())
        .map(|s| super::topo::Solid { shells: vec![s] })
        .collect();
    out.shells = shells
        .into_iter()
        .map(|faces| super::topo::Shell {
            faces,
            closed: true,
        })
        .collect();
    Some(out)
}
