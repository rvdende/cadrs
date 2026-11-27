//! The look of a transmit file's bodies: each body's name and colour, and the faces that carry a
//! colour of their own, each placed by a point on it, so a model rebuilt from its history can be
//! coloured like the file.
//!
//! Colours are SolidWorks' Parasolid attributes: `SDL/TYSA_COLOUR` (three reals 0 to 1) with
//! `SDL/TYSA_TRANSLUCENCY` on faces, `SDL/TYSA_COLOUR_2` with `_TRANSLUCENCY_2` on bodies
//! (`model::build` reads them).

use crate::geom::*;
use crate::model::Model;
use crate::resolve::Resolved;

/// A body's name and colour (RGBA, 0 to 1).
#[derive(Debug, Clone, PartialEq)]
pub struct BodyLook {
    pub name: String,
    pub colour: Option<[f32; 4]>,
    /// A point on one of the body's faces (metres, the file's model space), to tell which part
    /// of a rebuilt model is this body; `None` for a body without faces.
    pub point: Option<[f64; 3]>,
    /// The face's outward normal there.
    pub normal: Option<[f64; 3]>,
}

/// A face with a colour of its own, other than its body's.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceLook {
    /// Its body, an index into [`Appearances::bodies`].
    pub body: usize,
    /// A point inside the face (metres, the file's model space).
    pub point: [f64; 3],
    /// The face's outward normal there.
    pub normal: [f64; 3],
    pub colour: [f32; 4],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Appearances {
    /// Every body not hidden, in the file's order.
    pub bodies: Vec<BodyLook>,
    pub faces: Vec<FaceLook>,
}

fn rgba(c: [f64; 4]) -> [f32; 4] {
    c.map(|x| x as f32)
}

/// The looks of a resolved model's bodies and faces.
pub fn of_resolved(r: &Resolved) -> Result<Appearances, String> {
    let m = &r.model;
    // each face's body, and the faces of each body in shell order
    let mut body_of = std::collections::HashMap::new();
    let mut faces_of: Vec<Vec<usize>> = vec![Vec::new(); m.bodies.len()];
    for (bi, b) in m.bodies.iter().enumerate() {
        for reg in &b.regions {
            for sh in &reg.shells {
                for &f in sh.faces.iter().chain(&sh.reversed) {
                    body_of.insert(f, bi);
                    faces_of[bi].push(f);
                }
            }
        }
    }
    let mut out = Appearances {
        bodies: m
            .bodies
            .iter()
            .zip(&faces_of)
            .map(|(b, fs)| {
                let at = fs.iter().find_map(|&f| point_on_face(r, f));
                BodyLook {
                    name: b.name.clone(),
                    colour: b.color.map(rgba),
                    point: at.map(|x| x.0),
                    normal: at.map(|x| x.1),
                }
            })
            .collect(),
        faces: Vec::new(),
    };
    // a face split in pieces (or fitted) is listed once, by its first piece
    let mut seen = std::collections::HashSet::new();
    for f in &m.faces {
        let Some(c) = f.color else { continue };
        let Some(&bi) = body_of.get(&f.id) else {
            continue;
        };
        if m.bodies[bi].color == Some(c) || !seen.insert(f.source) {
            continue;
        }
        let Some((point, normal)) = point_on_face(r, f.id) else {
            return Err(format!("face {}: no point inside it found", f.source));
        };
        out.faces.push(FaceLook {
            body: bi,
            point,
            normal,
            colour: rgba(c),
        });
    }
    Ok(out)
}

/// The outward normal of face `fid` at the foot of `p`, and the foot.
fn foot(m: &Model, fid: usize, p: V3) -> Option<(V3, V3)> {
    let f = m.face(fid)?;
    let (u, v) = m.geo.surface_inverse(f.surface, p, None);
    let e = m.geo.surface_eval(f.surface, u, v);
    let n = unit(cross(e.du, e.dv));
    if norm(n) == 0.0 || !e.p.iter().all(|x| x.is_finite()) {
        return None;
    }
    Some((e.p, if f.same_sense { n } else { mul(n, -1.0) }))
}

/// The distance from `p` to the nearest point of face `fid`'s boundary, by sampling.
fn boundary_distance(r: &Resolved, fid: usize, p: V3, skip: Option<(usize, f64)>) -> f64 {
    let m = &r.model;
    let Some(f) = m.face(fid) else { return 0.0 };
    let mut best = f64::INFINITY;
    for l in &f.loops {
        for co in &l.coedges {
            let e = &r.edges[&co.edge];
            let at = |s: f64| m.geo.curve_point(e.curve, e.t0 + (e.t1 - e.t0) * s);
            let skipped =
                |s: f64| matches!(skip, Some((id, a)) if id == co.edge && (s - a).abs() < 0.2);
            // samples, then a golden-section search round the nearest
            let mut near = (0.0, f64::INFINITY);
            for k in 0..=32 {
                let s = k as f64 / 32.0;
                if skipped(s) {
                    continue;
                }
                let d = dist(p, at(s));
                if d < near.1 {
                    near = (s, d);
                }
            }
            if near.1.is_finite() {
                let (mut a, mut b) = (
                    (near.0 - 1.0 / 32.0).max(0.0),
                    (near.0 + 1.0 / 32.0).min(1.0),
                );
                for _ in 0..40 {
                    let (m1, m2) = (a + (b - a) * 0.382, a + (b - a) * 0.618);
                    if dist(p, at(m1)) < dist(p, at(m2)) {
                        b = m2;
                    } else {
                        a = m1;
                    }
                }
                let s = (a + b) / 2.0;
                if !skipped(s) {
                    near.1 = near.1.min(dist(p, at(s)));
                }
            }
            best = best.min(near.1);
        }
    }
    best
}

/// A point inside face `fid` and its outward normal: off the middle of its longest edge, a step
/// to the face's side (a loop runs with its face on the left, seen from outside), snapped back
/// onto the surface, the step shortened until the point is clear of the face's other edges.
pub fn point_on_face(r: &Resolved, fid: usize) -> Option<([f64; 3], [f64; 3])> {
    let m = &r.model;
    let f = m.face(fid)?;
    // the edges of the face, longest first
    let mut edges: Vec<(f64, usize, bool)> = Vec::new();
    for l in &f.loops {
        for co in &l.coedges {
            let e = &r.edges[&co.edge];
            let mut len = 0.0;
            let mut prev = m.geo.curve_point(e.curve, e.t0);
            for k in 1..=16 {
                let q = m
                    .geo
                    .curve_point(e.curve, e.t0 + (e.t1 - e.t0) * k as f64 / 16.0);
                len += dist(prev, q);
                prev = q;
            }
            edges.push((len, co.edge, co.sense));
        }
    }
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    if edges.is_empty() {
        // a whole sphere or torus: any point of the surface
        let p = m.geo.surface_eval(f.surface, 0.3, 0.3).p;
        return foot(m, fid, p);
    }
    for &(len, eid, sense) in edges.iter().take(4) {
        let e = &r.edges[&eid];
        for at in [0.5, 0.3, 0.7] {
            let t = e.t0 + (e.t1 - e.t0) * at;
            let (q, d) = m.geo.curve_eval(e.curve, t);
            // the coedge's direction: the edge's, or against it
            let mut tan = unit(d);
            if (e.t1 < e.t0) == sense {
                tan = mul(tan, -1.0);
            }
            let (_, n) = foot(m, fid, q)?;
            let inward = unit(cross(n, tan));
            // no further than half the way to the face's nearest other edge (a strip's far side)
            let room = boundary_distance(r, fid, q, Some((eid, at)));
            let mut step = (len * 0.1).min(1e-3).min(0.5 * room);
            for _ in 0..12 {
                if let Some((p, nn)) = foot(m, fid, add(q, mul(inward, step))) {
                    // inside: further from the boundary than from where it started, and on the
                    // face's side of the edge
                    let clear = boundary_distance(r, fid, p, Some((eid, at)));
                    let from_edge = dist(p, q);
                    // and the way there crosses no boundary: every point of it is clear of the
                    // face's edges by a share of how far it has come
                    let crossed = (1..8).any(|k| {
                        let s = step * k as f64 / 8.0;
                        let x = add(q, mul(inward, s));
                        boundary_distance(r, fid, x, Some((eid, at))) < 0.2 * s
                    });
                    if !crossed
                        && clear > 0.4 * step
                        && from_edge > 0.5 * step
                        && dot(sub(p, q), inward) > 0.0
                    {
                        return Some((p, nn));
                    }
                }
                step *= 0.5;
            }
        }
    }
    None
}
