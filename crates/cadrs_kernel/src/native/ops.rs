//! Split, face split, face tools and point queries built on the boolean machinery.

use super::boolean::{BoolOut, boolean_bodies, imprint};
use super::curve::Curve;
use super::features::Tagged;
use super::kernel::{NativeKernel, subset};
use super::math::*;
use super::surface::Surface;
use super::tol;
use super::topo::{Body, Coedge, Face, Shell, Solid};
use crate::*;

/// A plane as a large square sheet body (one face) through `o` with normal `n`, `size` across.
pub fn plane_sheet(o: P3, n: V3, size: f64) -> Body {
    let f = Frame::from_z(o, n);
    let mut b = Body::default();
    let c = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let vs: Vec<usize> = c
        .iter()
        .map(|(x, y)| b.add_vertex(f.o + f.x * (x * size) + f.y * (y * size)))
        .collect();
    let mut lp = Vec::new();
    for i in 0..4 {
        let (a, bb) = (b.verts[vs[i]].p, b.verts[vs[(i + 1) % 4]].p);
        let (line, len) = Curve::line(a, bb);
        let e = b.add_edge(line.clone(), 0.0, len, vs[i], vs[(i + 1) % 4]);
        let pc = super::pcurve::pcurve(&Surface::Plane { f }, &line, 0.0, len, None);
        lp.push(Coedge {
            edge: e,
            fwd: true,
            pc,
        });
    }
    b.faces.push(Face {
        surf: Surface::Plane { f },
        sense: true,
        loops: vec![lp],
    });
    b.shells.push(Shell {
        faces: vec![0],
        closed: false,
    });
    b
}

/// The plane of a split tool.
fn tool_plane(k: &NativeKernel, tool: &SplitTool) -> Result<(P3, V3)> {
    match tool {
        SplitTool::Plane(p) => Ok((p.origin, p.normal.into_inner())),
        SplitTool::Face { body, face } => {
            let b = k.get(*body)?;
            let f = b
                .faces
                .get(face.0 as usize)
                .ok_or_else(|| KernelError::InvalidParameter(format!("unknown {face:?}")))?;
            match &f.surf {
                Surface::Plane { f: fr } => Ok((fr.o, fr.x.cross(&fr.y))),
                _ => Err(KernelError::Unsupported("splitting by a curved face")),
            }
        }
        SplitTool::Body(_) => Err(KernelError::Unsupported("splitting by a surface body")),
        SplitTool::Curves(_) => Err(KernelError::Unsupported("splitting parts by curves")),
    }
}

/// The sheet of a split tool that isn't a plane: a surface body, or one curved face.
fn tool_sheet(k: &NativeKernel, tool: &SplitTool) -> Result<Option<Body>> {
    match tool {
        SplitTool::Body(b) => Ok(Some((**k.get(*b)?).clone())),
        SplitTool::Face { body, face } => {
            let b = k.get(*body)?;
            let f = b
                .faces
                .get(face.0 as usize)
                .ok_or_else(|| KernelError::InvalidParameter(format!("unknown {face:?}")))?;
            Ok((!matches!(f.surf, Surface::Plane { .. }))
                .then(|| subset(b, &[face.0 as usize], false)))
        }
        _ => Ok(None),
    }
}

/// Solid `a` split by `sheet`: the solids on either side of it, as one body, with each face's
/// source (0: `a`'s face, 1: the sheet's).
///
/// The part's faces are cut where the sheet crosses them and the sheet's pieces inside the part
/// kept ([`super::boolean::split_by_sheet`]). A piece of the sheet bounds the solid on each of
/// its sides, so each side of each piece joins the part's faces that leave its edges on that
/// side, and those sets of faces are the solids.
fn sheet_split(a: &Body, sheet: &Body) -> Result<(Body, Vec<(usize, usize)>)> {
    let miss = || KernelError::InvalidParameter("The split tool doesn't cross the part".into());
    let part =
        || KernelError::InvalidParameter("The split tool doesn't cut the part through".into());
    let r = super::boolean::split_by_sheet(a, sheet)?;
    let b = &r.body;
    let src: Vec<(usize, usize)> = r.from.iter().map(|s| s[0]).collect();
    let nf = b.faces.len();
    if !src.iter().any(|s| s.0 == 1) {
        return Err(miss());
    }
    // A node for each face of the part and for each side of each piece of the sheet: as it
    // faces (nf + f) and turned over (f).
    let mut parent: Vec<usize> = (0..2 * nf).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut join = |x: usize, y: usize| {
        let (x, y) = (root(&mut parent, x), root(&mut parent, y));
        parent[x] = y;
    };
    let mut uses: Vec<Vec<(usize, bool)>> = vec![Vec::new(); b.edges.len()];
    for (fi, f) in b.faces.iter().enumerate() {
        for c in f.loops.iter().flatten() {
            if !b.edges[c.edge].degenerate {
                uses[c.edge].push((fi, c.fwd));
            }
        }
    }
    for u in &uses {
        let (own, cut): (Vec<_>, Vec<_>) = u.iter().partition(|(f, _)| src[*f].0 == 0);
        match (own.as_slice(), cut.as_slice()) {
            ([], []) => {}
            ([(f, _), (g, _)], []) => join(*f, *g),
            // Two pieces of the sheet: the same sides meet when they run the edge both ways.
            ([], [(f, x), (g, y)]) => {
                let same = x != y;
                join(nf + f, if same { nf + g } else { *g });
                join(*f, if same { *g } else { nf + g });
            }
            // A cut: the part's face running the edge against the piece closes with the piece
            // as it faces, the one running with it with the piece turned over.
            ([(f, x), (g, y)], [(s, z)]) if x != y => {
                let (against, with) = if x != z { (f, g) } else { (g, f) };
                join(*against, nf + s);
                join(*with, *s);
            }
            // The sheet ends inside the part, or meets it some other way.
            _ => return Err(part()),
        }
    }
    let roots: Vec<usize> = (0..2 * nf).map(|i| root(&mut parent, i)).collect();
    let sheet_faces = || (0..nf).filter(|f| src[*f].0 == 1);
    // A piece with both its sides in one solid separates nothing.
    if sheet_faces().any(|f| roots[f] == roots[nf + f]) {
        return Err(part());
    }
    let mut cells: Vec<usize> = sheet_faces()
        .flat_map(|f| [roots[f], roots[nf + f]])
        .collect();
    cells.sort_unstable();
    cells.dedup();
    // (The part's faces no piece reaches: a void or a lump the sheet misses.)
    let untouched = usize::MAX;
    cells.push(untouched);
    let mut out = Body::default();
    let mut from = Vec::new();
    for cell in cells {
        let mut piece = Body {
            verts: b.verts.clone(),
            edges: b.edges.clone(),
            ..Body::default()
        };
        for f in 0..nf {
            if src[f].0 == 0 {
                let own = if cells_has(&roots, nf, &src, roots[f]) {
                    roots[f]
                } else {
                    untouched
                };
                if own == cell {
                    piece.faces.push(b.faces[f].clone());
                    from.push(src[f]);
                }
                continue;
            }
            for (node, turned) in [(nf + f, false), (f, true)] {
                if roots[node] == cell {
                    let mut face = b.faces[f].clone();
                    if turned {
                        Body::reverse_face(&mut face);
                    }
                    piece.faces.push(face);
                    from.push(src[f]);
                }
            }
        }
        if piece.faces.is_empty() {
            continue;
        }
        super::unify::compact(&mut piece);
        out.append(&piece);
    }
    super::boolean::assemble_shells(&mut out).map_err(|_| part())?;
    if out.solids.len() < 2 || out.shells.iter().any(|s| !s.closed) {
        return Err(part());
    }
    Ok((out, from))
}

/// Whether the solid of root `r` has a side of a piece of the sheet.
fn cells_has(roots: &[usize], nf: usize, src: &[(usize, usize)], r: usize) -> bool {
    (0..nf).any(|f| src[f].0 == 1 && (roots[f] == r || roots[nf + f] == r))
}

/// A box on one side of a plane, covering `bb`.
pub(crate) fn half_space_box(o: P3, n: V3, bb: &Bbox) -> Result<Body> {
    let size = bb.diagonal() * 2.0 + (bb.center() - o).norm() * 2.0 + 10.0;
    let f = Frame::from_z(o, n);
    let plane = Plane {
        origin: o,
        x_dir: nalgebra::Unit::new_normalize(f.x),
        normal: nalgebra::Unit::new_normalize(n),
    };
    let p2 = |x: f64, y: f64| nalgebra::Point2::new(x, y);
    let l = |a, b| Curve2::Line { a, b, source: None };
    let sq = Region {
        outer: Loop {
            curves: vec![
                l(p2(-size, -size), p2(size, -size)),
                l(p2(size, -size), p2(size, size)),
                l(p2(size, size), p2(-size, size)),
                l(p2(-size, size), p2(-size, -size)),
            ],
        },
        holes: vec![],
        source: None,
    };
    let prof = Profile::new(plane, vec![sq]);
    let regions = super::profile::regions(&prof)?;
    let mf = super::profile::merge_regions(&regions)?;
    let kind = super::sweep::Prism { plane, dir: n };
    Ok(super::sweep::sweep(&plane, &mf, &kind, 0.0, size, false)?.body)
}

pub fn split(
    k: &mut NativeKernel,
    body: BodyId,
    tool: &SplitTool,
    source: u64,
) -> Result<OpResult> {
    if let Some(sheet) = tool_sheet(k, tool)? {
        let (result, from) = sheet_split(&std::sync::Arc::clone(k.get(body)?), &sheet)?;
        let mut history = History::default();
        for (i, (owner, f)) in from.into_iter().enumerate() {
            let face = FaceId(i as u64);
            if owner == 0 {
                let input = InputFace {
                    body,
                    face: FaceId(f as u64),
                };
                history.modified.push((face, input));
            } else {
                history
                    .generated
                    .push((face, Origin::StartCap { region: source }));
            }
        }
        return Ok(OpResult {
            bodies: vec![k.insert(result)],
            history,
        });
    }
    let (o, n) = tool_plane(k, tool)?;
    let a = std::sync::Arc::clone(k.get(body)?);
    let bb = a.bbox();
    let hs = half_space_box(o, n, &bb)?;
    // The two sides side by side (each a boolean of the part with the half space).
    super::par::start();
    let (inn, out) = rayon::join(
        || boolean_bodies(&a, &hs, BoolOp::Intersect),
        || boolean_bodies(&a, &hs, BoolOp::Subtract),
    );
    let (Ok(inn), Ok(out)) = (inn, out) else {
        return Err(KernelError::InvalidParameter(
            "The split tool doesn't cross the part".into(),
        ));
    };
    // A face isn't extended: the cut must lie within it.
    if let SplitTool::Face { body: tb, face } = tool {
        let t = k.get(*tb)?;
        let tf = &t.faces[face.0 as usize];
        let polys = super::classify::face_polygons(t, tf);
        for r in [&inn, &out] {
            for (i, srcs) in r.from.iter().enumerate() {
                if !srcs.iter().any(|&(owner, _)| owner == 1) {
                    continue;
                }
                for c in r.body.faces[i].loops.iter().flatten() {
                    let e = &r.body.edges[c.edge];
                    for q in [e.point(e.t[0]), e.point(e.mid_t())] {
                        let (u, v) = tf.surf.project(&q, None);
                        if super::classify::in_face(&polys, &tf.surf, P2::new(u, v), tol::point())
                            == super::classify::InFace::Outside
                        {
                            return Err(KernelError::InvalidParameter(
                                "The split face doesn't reach across the part".into(),
                            ));
                        }
                    }
                }
            }
        }
    }
    let mut result = Body::default();
    let mut history = History::default();
    for r in [&inn, &out] {
        let (_, _, fo) = result.append(&r.body);
        for (i, srcs) in r.from.iter().enumerate() {
            for &(owner, f) in srcs {
                if owner == 0 {
                    history.modified.push((
                        FaceId((fo + i) as u64),
                        InputFace {
                            body,
                            face: FaceId(f as u64),
                        },
                    ));
                } else {
                    history
                        .generated
                        .push((FaceId((fo + i) as u64), Origin::StartCap { region: source }));
                }
            }
        }
    }
    let id = k.insert(result);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

pub fn split_faces(
    k: &mut NativeKernel,
    body: BodyId,
    faces: &[FaceId],
    tool: &SplitTool,
) -> Result<OpResult> {
    if let SplitTool::Curves(curves) = tool {
        return super::curve_split::split_faces_by_curves(k, body, faces, curves);
    }
    let a = std::sync::Arc::clone(k.get(body)?);
    let list: Vec<usize> = faces.iter().map(|f| f.0 as usize).collect();
    let r: BoolOut = if let Some(sheet) = tool_sheet(k, tool)? {
        // A surface body (a sketch's curves swept through the part) or a curved face: the
        // faces cut where it crosses them.
        imprint(&a, &sheet, Some(list.clone()))?
    } else {
        let (o, n) = tool_plane(k, tool)?;
        let bb = a.bbox();
        let sheet = plane_sheet(
            o,
            n,
            bb.diagonal() * 2.0 + (bb.center() - o).norm() * 2.0 + 10.0,
        );
        imprint(&a, &sheet, Some(list.clone()))?
    };
    if r.body.faces.len() == a.faces.len() {
        return Err(KernelError::InvalidParameter(
            "The split tool doesn't cross the faces".into(),
        ));
    }
    let mut history = History::default();
    for (i, srcs) in r.from.iter().enumerate() {
        for &(_, f) in srcs {
            history.modified.push((
                FaceId(i as u64),
                InputFace {
                    body,
                    face: FaceId(f as u64),
                },
            ));
        }
    }
    let id = k.insert(r.body);
    Ok(OpResult {
        bodies: vec![id],
        history,
    })
}

/// The solid bounded by the picked faces, capped flat across their free edges.
pub fn face_tool(
    k: &mut NativeKernel,
    body: BodyId,
    faces: &[FaceId],
    source: u64,
) -> Result<OpResult> {
    let a = k.get(body)?.clone();
    let list: Vec<usize> = faces.iter().map(|f| f.0 as usize).collect();
    let mut b = subset(&a, &list, false);
    // Free coedges: edges used once.
    let ef = b.edge_faces();
    let mut free: Vec<(usize, bool)> = Vec::new();
    for f in &b.faces {
        for l in &f.loops {
            for c in l {
                if ef[c.edge].len() == 1 && !b.edges[c.edge].degenerate {
                    free.push((c.edge, c.fwd));
                }
            }
        }
    }
    // Chain the free coedges reversed (the caps run the other way) into loops.
    let mut used = vec![false; free.len()];
    let mut caps: Vec<Vec<(usize, bool)>> = Vec::new();
    for s in 0..free.len() {
        if used[s] {
            continue;
        }
        used[s] = true;
        let rev = |(e, f): (usize, bool)| (e, !f);
        let mut lp = vec![rev(free[s])];
        let start = {
            let (e, f) = lp[0];
            if f { b.edges[e].v[0] } else { b.edges[e].v[1] }
        };
        while let Some(&(e, f)) = lp.last() {
            let end = if f { b.edges[e].v[1] } else { b.edges[e].v[0] };
            if end == start {
                break;
            }
            let nx = (0..free.len()).find(|&k| {
                if used[k] {
                    return false;
                }
                let (e2, f2) = rev(free[k]);
                let st = if f2 {
                    b.edges[e2].v[0]
                } else {
                    b.edges[e2].v[1]
                };
                st == end
            });
            let Some(nx) = nx else {
                return Err(KernelError::InvalidParameter(
                    "The faces' open edges don't form closed loops".into(),
                ));
            };
            used[nx] = true;
            lp.push(rev(free[nx]));
        }
        caps.push(lp);
    }
    // A planar cap for each loop.
    let mut cap_faces = Vec::new();
    for lp in caps {
        // The plane through the loop's points.
        let mut pts = Vec::new();
        for &(e, _) in &lp {
            let ed = &b.edges[e];
            for i in 0..8 {
                pts.push(ed.point(ed.t[0] + (ed.t[1] - ed.t[0]) * i as f64 / 8.0));
            }
        }
        let c = pts.iter().fold(V3::zeros(), |s, p| s + p.coords) / pts.len() as f64;
        let mut n = V3::zeros();
        for i in 0..pts.len() {
            let (p, q) = (pts[i].coords - c, pts[(i + 1) % pts.len()].coords - c);
            n += p.cross(&q);
        }
        if n.norm() < tol::DEGENERATE {
            return Err(KernelError::InvalidParameter(
                "An open loop of the faces isn't planar".into(),
            ));
        }
        let n = n.normalize();
        if pts
            .iter()
            .any(|p| (p.coords - c).dot(&n).abs() > tol::point())
        {
            return Err(KernelError::InvalidParameter(
                "An open loop of the faces isn't planar".into(),
            ));
        }
        let fr = Frame::from_z(P3::from(c), n);
        let surf = Surface::Plane { f: fr };
        let coedges: Vec<Coedge> = lp
            .iter()
            .map(|&(e, fwd)| {
                let ed = &b.edges[e];
                Coedge {
                    edge: e,
                    fwd,
                    pc: super::pcurve::pcurve(&surf, &ed.curve, ed.t[0], ed.t[1], None),
                }
            })
            .collect();
        let mut face = Face {
            surf,
            sense: true,
            loops: vec![coedges],
        };
        let area = super::build::loop_uv_area(&b, &face.loops[0]);
        face.sense = area > 0.0;
        cap_faces.push(face);
    }
    let n_picked = b.faces.len();
    b.faces.extend(cap_faces);
    b.shells = vec![Shell {
        faces: (0..b.faces.len()).collect(),
        closed: true,
    }];
    b.solids = vec![Solid { shells: vec![0] }];
    let mut v = super::mass::body_volume(&b);
    if v < 0.0 {
        for f in &mut b.faces {
            Body::reverse_face(f);
        }
        v = -v;
    }
    if v < tol::ROUNDOFF {
        return Err(KernelError::InvalidParameter(
            "The faces enclose no volume".into(),
        ));
    }
    let mut t = Tagged {
        tags: vec![Vec::new(); b.faces.len()],
        body: b,
    };
    for f in n_picked..t.body.faces.len() {
        t.tags[f].push(Origin::StartCap { region: source });
    }
    let mut r = t.into_result(k);
    for (i, f) in list.iter().enumerate() {
        r.history.modified.push((
            FaceId(i as u64),
            InputFace {
                body,
                face: FaceId(*f as u64),
            },
        ));
    }
    Ok(r)
}

/// The exact outward normals of a face at the points nearest the given ones.
/// The boundary's outward unit normal at each point within `within` of it, where it has a
/// tangent plane there: on a face, the face's; on an edge or a vertex, the faces' there when they
/// all agree (a seam, a fillet's rail: the faces meet tangentially), else None (a crease). None
/// for a point off the boundary.
pub fn boundary_normals(
    k: &NativeKernel,
    body: BodyId,
    points: &[P3],
    within: f64,
) -> Result<Vec<Option<V3>>> {
    let b = k.get(body)?;
    let ef = b.edge_faces();
    points
        .iter()
        .map(|p| {
            let r = k.min_distance(&DistanceTarget::Point(*p), &DistanceTarget::Body(body))?;
            if r.distance > within {
                return Ok(None);
            }
            let mut faces: Vec<usize> = match r.b_at {
                DistanceLocation::Face(f, ..) => vec![f.0 as usize],
                DistanceLocation::Edge(e, _) => ef[e.0 as usize].to_vec(),
                DistanceLocation::Vertex(v) => (0..b.edges.len())
                    .filter(|&e| b.edges[e].v.contains(&(v.0 as usize)))
                    .flat_map(|e| ef[e].iter().copied())
                    .collect(),
                DistanceLocation::Point => Vec::new(),
            };
            faces.sort_unstable();
            faces.dedup();
            let mut normals = Vec::with_capacity(faces.len());
            for f in faces {
                normals.extend(face_normals_at(k, body, FaceId(f as u64), &[*p])?);
            }
            let Some(first) = normals.first().and_then(|n| n.try_normalize(tol::TINY)) else {
                return Ok(None);
            };
            let agree = normals.iter().all(|n| {
                n.try_normalize(tol::TINY)
                    .is_some_and(|n| n.dot(&first) >= 1.0 - tol::ANGULAR_POINT)
            });
            Ok(agree.then(|| {
                let sum: V3 = normals.iter().sum();
                sum.normalize()
            }))
        })
        .collect()
}

pub fn face_normals_at(
    k: &NativeKernel,
    body: BodyId,
    face: FaceId,
    points: &[P3],
) -> Result<Vec<V3>> {
    let b = k.get(body)?;
    let f = b
        .faces
        .get(face.0 as usize)
        .ok_or_else(|| KernelError::InvalidParameter(format!("unknown {face:?}")))?;
    let polys = super::classify::face_polygons(b, f);
    let center = super::boolean::interior_of_polys(&polys).unwrap_or(P2::origin());
    Ok(points
        .iter()
        .map(|p| {
            // From the face's interior, and (a polar patch can lead Newton astray) from the
            // nearest point of a coarse grid when that lands closer.
            let mut uv = f.surf.project(p, Some((center.x, center.y)));
            if (f.surf.eval(uv.0, uv.1) - p).norm() > tol::ROUNDOFF {
                let w = f.surf.project(p, None);
                if (f.surf.eval(w.0, w.1) - p).norm() < (f.surf.eval(uv.0, uv.1) - p).norm() {
                    uv = w;
                }
            }
            let (u, v) = uv;
            f.surf.normal(u, v) * if f.sense { 1.0 } else { -1.0 }
        })
        .collect())
}
