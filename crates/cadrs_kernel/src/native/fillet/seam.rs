//! Seams turned away from the edges a fillet picks. A strip can't be trimmed where its end wall
//! grows along a seam, nor where a seam leaves a piece of edge shorter than the strip's end runs
//! back over it; where a seam lies on its surface is arbitrary.

use super::*;

/// A body with the seams at its picked edges' ends turned away, and what that did to its indices.
pub(super) struct Turned {
    pub body: Body,
    /// The picked edges, as edges of `body` (pieces a seam had split are one again).
    pub laws: Vec<RadiusLaw>,
    pub slopes: Vec<Slopes>,
    pub ratios: Vec<Ratio>,
    /// The input's edge each of `laws` was (the first of its pieces).
    from: Vec<usize>,
    /// The input's vertex each vertex of `body` was.
    verts: Vec<Option<usize>>,
}

impl Turned {
    /// `src`, a blend of [`Turned::body`]'s, in the input's edges and vertices.
    pub fn in_input(&self, src: Vec<Vec<FaceSrc>>, input: BodyId) -> Vec<Vec<FaceSrc>> {
        let back = |s: FaceSrc| match s {
            FaceSrc::New(Origin::FromEdge { body, edge }) if body == input => {
                let i = self.laws.iter().position(|l| l.0 == edge.0 as usize);
                FaceSrc::New(Origin::FromEdge {
                    body,
                    edge: i.map_or(edge, |i| EdgeId(self.from[i] as _)),
                })
            }
            FaceSrc::New(Origin::FromVertex { body, vertex }) if body == input => {
                let v = self.verts.get(vertex.0 as usize).copied().flatten();
                FaceSrc::New(Origin::FromVertex {
                    body,
                    vertex: v.map_or(vertex, |v| VertexId(v as _)),
                })
            }
            s => s,
        };
        src.into_iter()
            .map(|s| s.into_iter().map(back).collect())
            .collect()
    }
}

/// Whether a seam of `s` can lie anywhere round it: a cylinder, a cone, a wall on an ellipse or
/// on a closed spline with no corner where it starts.
fn turns(s: &Surface) -> bool {
    match s {
        Surface::Cylinder { .. } | Surface::Cone { .. } => true,
        Surface::Extrusion {
            c: c @ Curve::Nurbs(n),
            ..
        } => {
            let (a, z) = n.range();
            let (t0, t1) = (c.tangent(a), c.tangent(z));
            crate::native::pcurve::closed_periods(s)[0].is_some()
                && t0.angle(&t1) < tol::ANGULAR_POINT
        }
        Surface::Extrusion { c, .. } => c.is_periodic(),
        _ => false,
    }
}

/// `b` with each seam of a face that [`turns`] that ends at an end of a picked edge on that face
/// turned to where no picked edge is. `None` when there is none, or it can't be turned.
pub(super) fn turned(
    b: &Body,
    laws: &[RadiusLaw],
    slopes: &[Slopes],
    ratios: &[Ratio],
) -> Option<Turned> {
    let picked: Vec<usize> = laws.iter().map(|l| l.0).collect();
    let mut nb = b.clone();
    let mut any = false;
    for fi in 0..b.faces.len() {
        if !turns(&b.faces[fi].surf) {
            continue;
        }
        let touches = |s: usize| {
            b.faces[fi].loops.iter().flatten().any(|c| {
                let e = &b.edges[c.edge];
                picked.contains(&c.edge)
                    && !e.closed()
                    && e.v.iter().any(|v| b.edges[s].v.contains(v))
            })
        };
        let mut seams = b.faces[fi]
            .loops
            .iter()
            .flatten()
            .map(|c| c.edge)
            .filter(|&e| is_seam(b, fi, e));
        let Some(s) = seams.next() else { continue };
        if picked.contains(&s) || seams.any(|e| e != s) || !touches(s) {
            continue;
        }
        any |= turn(&mut nb, fi, s, &picked).is_some();
    }
    if !any {
        return None;
    }
    crate::native::unify::merge_edges(&mut nb);
    let near = |p: &P3, q: &P3| (p - q).norm() <= tol::REL_POINT * (1.0 + p.coords.norm());
    let mut out = Turned {
        laws: Vec::new(),
        slopes: Vec::new(),
        ratios: Vec::new(),
        from: Vec::new(),
        verts: nb
            .verts
            .iter()
            .map(|v| b.verts.iter().position(|w| near(&v.p, &w.p)))
            .collect(),
        body: nb,
    };
    let nb = &out.body;
    for (i, (e, law)) in laws.iter().enumerate() {
        let ed = &b.edges[*e];
        let mid = ed.point(ed.mid_t());
        let mut on = faces_on(b, *e);
        on.sort();
        let ne = (0..nb.edges.len()).find(|&x| {
            let xd = &nb.edges[x];
            let mut f = faces_on(nb, x);
            f.sort();
            !xd.degenerate
                && f == on
                && near(&mid, &xd.point(xd.curve.closest(&mid, xd.t[0], xd.t[1])))
        })?;
        let slope = slopes.get(i).cloned().flatten();
        let Some(j) = out.laws.iter().position(|l| l.0 == ne) else {
            out.laws.push((ne, law.clone()));
            out.slopes.push(slope);
            out.ratios.push(ratios[i].clone());
            out.from.push(*e);
            continue;
        };
        // Pieces of one edge again: one law for both only where neither varies.
        let r = law[0].1;
        let same = out.laws[j].1.iter().chain(law).all(|x| x.1 == r)
            && out.ratios[j] == ratios[i]
            && ratios[i].1.is_none();
        if !same {
            return None;
        }
    }
    // An edge may also have come apart, or run together with one that isn't picked; and a law
    // that varies must still run the way its edge did.
    let length = |b: &Body, es: &[RadiusLaw]| es.iter().map(|l| ed_len(b, l.0)).sum::<f64>();
    let (was, is) = (length(b, laws), length(nb, &out.laws));
    if (was - is).abs() > 1e-6 * was {
        return None;
    }
    for (i, l) in out.laws.iter().enumerate() {
        let (x, y) = (&b.edges[out.from[i]], &nb.edges[l.0]);
        let constant = l.1.iter().all(|p| p.1 == l.1[0].1) && out.ratios[i].1.is_none();
        if !constant && !near(&x.point(x.t[0]), &y.point(y.t[0])) {
            return None;
        }
    }
    Some(out)
}

/// Turns seam `s` of face `fi` to the middle of the widest stretch clear of vertices, holes and
/// `picked` edges. The seam's new ends split the edges they come to.
fn turn(b: &mut Body, fi: usize, s: usize, picked: &[usize]) -> Option<()> {
    let f = &b.faces[fi];
    let li = f.loops.iter().position(|l| l.iter().any(|c| c.edge == s))?;
    // Along one side of the seam, round a rim, back along the other side, round the other rim.
    let parts = |l: &[Coedge]| -> Option<[Vec<Coedge>; 4]> {
        let i = l.iter().position(|c| c.edge == s)?;
        let mut l = l.to_vec();
        l.rotate_left(i);
        let k = 1 + l[1..].iter().position(|c| c.edge == s)?;
        Some([
            vec![l[0].clone()],
            l[1..k].to_vec(),
            vec![l[k].clone()],
            l[k + 1..].to_vec(),
        ])
    };
    let [s1, rim_a, s2, rim_b] = parts(&f.loops[li])?;
    let u_at = |c: &Coedge, x: f64| {
        let t = b.edges[c.edge].t;
        c.pc.point(t[0] + (t[1] - t[0]) * x).x
    };
    let (ua, ub) = (u_at(&s1[0], 0.5), u_at(&s2[0], 0.5));
    let w = ub - ua;
    let period = crate::native::pcurve::closed_periods(&f.surf)[0]?;
    if (w.abs() - period).abs() > 1e-6 * period {
        return None;
    }
    // Where edges cross u (or a turn from it): the edge and its parameter.
    let crossings = |cs: &[Coedge], u: f64| -> Vec<(usize, f64)> {
        const N: usize = 32;
        let mut found = Vec::new();
        for c in cs {
            let t = b.edges[c.edge].t;
            for i in 0..N {
                let (mut x, mut y) = (i as f64 / N as f64, (i + 1) as f64 / N as f64);
                for k in -2..=2 {
                    let u = u + period * k as f64;
                    let below = u_at(c, x) < u;
                    if below == (u_at(c, y) < u) {
                        continue;
                    }
                    for _ in 0..60 {
                        let m = 0.5 * (x + y);
                        if (u_at(c, m) < u) == below {
                            x = m;
                        } else {
                            y = m;
                        }
                    }
                    found.push((c.edge, t[0] + (t[1] - t[0]) * 0.5 * (x + y)));
                    break;
                }
            }
        }
        found
    };
    let holes: Vec<Coedge> = f
        .loops
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != li)
        .flat_map(|(_, l)| l.clone())
        .collect();
    // (Every vertex's turn from the seam, in the rims' direction.)
    let mut at: Vec<f64> = rim_a
        .iter()
        .chain(&rim_b)
        .chain(&holes)
        .flat_map(|c| [u_at(c, 0.0), u_at(c, 1.0)])
        .map(|u| ((u - ua) * w.signum()).rem_euclid(period))
        .chain([0.0, period])
        .collect();
    at.sort_by(f64::total_cmp);
    let mut gaps: Vec<(f64, f64)> = at
        .windows(2)
        .map(|g| (g[1] - g[0], 0.5 * (g[0] + g[1])))
        .filter(|g| g.0 > 1e-4 * period)
        .collect();
    gaps.sort_by(|x, y| y.0.total_cmp(&x.0));
    let open = |e: usize| picked.contains(&e) && !b.edges[e].closed();
    let (u, ca, cb) = gaps.into_iter().find_map(|(_, d)| {
        let u = ua + d * w.signum();
        let (ca, cb) = (crossings(&rim_a, u), crossings(&rim_b, u));
        let ([ca], [cb]) = (&ca[..], &cb[..]) else {
            return None;
        };
        (ca.0 != cb.0 && !open(ca.0) && !open(cb.0) && crossings(&holes, u).is_empty())
            .then_some((u, *ca, *cb))
    })?;
    let line = f.surf.iso_u(u)?;
    // A closed spline starts at its seam.
    let restarted = match &f.surf {
        Surface::Extrusion {
            c: Curve::Nurbs(n),
            d,
        } => {
            let from = u.min(u + w);
            Some(Surface::Extrusion {
                c: Curve::nurbs(n.restarted(u).ok()?.reparam(from, from + period)),
                d: *d,
            })
        }
        _ => None,
    };
    let va = split_edge(b, ca.0, ca.1);
    let vb = split_edge(b, cb.0, cb.1);
    let [s1, rim_a, s2, rim_b] = parts(&b.faces[fi].loops[li])?;
    let t_of = |v: usize| line.closest(&b.verts[v].p, -1e12, 1e12);
    let (ta, tb) = (t_of(va), t_of(vb));
    let up = tb < ta;
    let start = |rim: &[Coedge], v: usize| rim.iter().position(|c| b.co_start(c) == v);
    let (ia, ib) = (start(&rim_a, va)?, start(&rim_b, vb)?);
    let moved = |cs: &[Coedge]| -> Vec<Coedge> {
        let by = Affine::translation(V3::new(w, 0.0, 0.0));
        cs.iter()
            .map(|c| Coedge {
                pc: c.pc.transformed(&by),
                ..c.clone()
            })
            .collect()
    };
    let side = |c: &Coedge, u: f64, fwd: bool| Coedge {
        edge: c.edge,
        fwd,
        pc: Curve::Line {
            o: P3::new(u, 0.0, 0.0),
            d: V3::new(0.0, 1.0, 0.0),
        },
    };
    let mut l = vec![side(&s1[0], u, up)];
    l.extend_from_slice(&rim_a[ia..]);
    l.extend(moved(&rim_a[..ia]));
    l.push(side(&s2[0], u + w, !up));
    l.extend(moved(&rim_b[ib..]));
    l.extend_from_slice(&rim_b[..ib]);
    b.faces[fi].loops[li] = l;
    if let Some(surf) = restarted {
        let from = u.min(u + w);
        b.faces[fi].surf = surf;
        // (Its holes into the range it has now.)
        let mids: Vec<f64> = b.faces[fi]
            .loops
            .iter()
            .map(|l| {
                l.first()
                    .map_or(from, |c| c.pc.point(b.edges[c.edge].mid_t()).x)
            })
            .collect();
        for (i, l) in b.faces[fi].loops.iter_mut().enumerate() {
            let by = -((mids[i] - from) / period).floor() * period;
            if i != li && by != 0.0 {
                let by = Affine::translation(V3::new(by, 0.0, 0.0));
                l.iter_mut().for_each(|c| c.pc = c.pc.transformed(&by));
            }
        }
    }
    let e = &mut b.edges[s];
    e.curve = line;
    (e.t, e.v) = if up {
        ([tb, ta], [vb, va])
    } else {
        ([ta, tb], [va, vb])
    };
    Some(())
}
