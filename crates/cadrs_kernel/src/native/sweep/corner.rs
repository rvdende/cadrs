//! Corner joins of a solid sweep (OCCT's `BRepFill_RightCorner` and `BRepFill_RoundCorner`):
//! where the path's tangent breaks, the piece before the corner and the piece after it (the
//! profile turned with the path by the least rotation) are joined mitred or round.
//!
//! - **Mitre**: each piece is extended past the corner by a prism of its cap and cut where
//!   the two meet, each point of the profile where its track along the piece before crosses its
//!   track along the piece after (Parasolid's mitre: the faces extended and intersected). For
//!   two straight pieces that is the plane bisecting the corner (normal `d1 + d2`); next to an
//!   arc it is the curve those tracks cross on, drawn across the turn and carried along its
//!   axis. The two cut faces coincide and the pieces unite there.
//! - **Round**: the pieces meet square to the path at the corner, overlapping inside it; the
//!   outside is filled by the half of the end cap away from the turn, turned about the corner's
//!   axis (`d1 × d2` through the corner) by the corner's angle.
//!
//! The cuts are booleans with boxes local to the corner (a few times the profile's reach), so
//! parts of the sweep elsewhere are untouched. Faces keep their names: an extension's side
//! faces are its profile curves', and a round knuckle's side faces take the names of the faces
//! its edges came from.

use super::path::glue;
use super::{BodyMove, Join, Prism, Turn, sweep_full};
use crate::native::features::{Tagged, tagged_bool};
use crate::native::math::*;
use crate::native::profile::{MergedFace, Piece};
use crate::native::tol;
use crate::native::topo::Body;
use crate::{BoolOp, KernelError, Loop, Origin, Plane, Profile, Region, Result};

/// The largest corner (radians) a sweep joins: past it the mitre plane runs almost along the
/// path.
const MAX_CORNER: f64 = 179.0 * PI / 180.0;

/// A corner of a path: its point, the path's direction into it and out of it, and the profile's
/// placement as it arrives (`end`) and as it leaves, turned (`start`); and the centres of the
/// pieces before and after it that are arcs about the corner's axis (None for a line, or any
/// other curve).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Corner {
    pub v: P3,
    pub d1: V3,
    pub d2: V3,
    pub end: Plane,
    pub start: Plane,
    pub before: Option<P3>,
    pub after: Option<P3>,
}

impl Corner {
    /// The corner as a sweep running the other way meets it.
    pub fn reversed(self) -> Corner {
        Corner {
            v: self.v,
            d1: -self.d2,
            d2: -self.d1,
            end: self.start,
            start: self.end,
            before: self.after,
            after: self.before,
        }
    }
}

/// Joins `next` onto `acc` (the sweep so far, ending at the corner `c`) as `join` asks.
pub(crate) fn join(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    acc: &Tagged,
    next: &Tagged,
    c: &Corner,
    join: Join,
) -> Result<Tagged> {
    let theta = c.d1.angle(&c.d2);
    if !(theta <= MAX_CORNER) {
        return Err(KernelError::InvalidParameter(
            "The sweep path turns back on itself at a corner".into(),
        ));
    }
    let failed = |why: &str| {
        KernelError::OpenResult(format!(
            "the sweep's corner at {:?} could not be joined: {why}",
            c.v
        ))
    };
    let (ends, reach, region) = end_cap(acc, &c.v).ok_or_else(|| failed("no end cap"))?;
    match join {
        Join::None => crate::native::features::tagged_union(acc, next),
        Join::Mitre if c.before.is_some() || c.after.is_some() => {
            mitre_curved(faces, chains, acc, next, c, &ends, reach, region)
                .map_err(|e| failed(&e.message()))
        }
        Join::Mitre => {
            let m = (c.d1 + c.d2).normalize();
            let ext = reach * (theta * 0.5).tan() * 1.05 + reach * 1e-3 + tol::point();
            let size = 4.0 * reach + 2.0 * ext;
            // The piece before: extended along d1, cut at the mitre plane.
            let ea = Tagged::from_built(sweep_full(
                faces,
                chains,
                &Prism {
                    plane: c.end,
                    dir: c.d1,
                },
                0.0,
                ext,
                false,
                true,
            )?);
            let a = glue(acc, &ea)
                .map_or_else(|| crate::native::features::tagged_union(acc, &ea), Ok)?;
            // (What lies past the mitre plane is the end of the last piece and its extension:
            // the end cap moved up to `ext` either way along the path. The box takes that
            // much, across the plane (along the turn's axis and square to it) and past it, and
            // no more: the sweep so far may come back near the corner beyond, a closed path's
            // first piece at its last corners.)
            let x =
                c.d1.cross(&c.d2)
                    .try_normalize(tol::DEGENERATE)
                    .unwrap_or_else(|| Frame::from_z(c.v, m).x);
            let y = m.cross(&x);
            let (mut hx, mut hy, mut deep) = (0.0f64, 0.0f64, 0.0f64);
            for &f in &ends {
                for p in boundary_points(&acc.body, f) {
                    for t in [-ext, 0.0, ext] {
                        let q = p + c.d1 * t - c.v;
                        hx = hx.max(q.dot(&x).abs());
                        hy = hy.max(q.dot(&y).abs());
                        deep = deep.max(q.dot(&m));
                    }
                }
            }
            let pad = |h: f64| h * 1.05 + reach * 1e-3 + tol::point();
            let a = tagged_bool(
                &a,
                &local_box_sized(
                    &c.v,
                    &m,
                    &x,
                    (pad(hx), pad(hy)),
                    pad(deep),
                    Origin::EndCap { region },
                )?,
                BoolOp::Subtract,
            )?;
            // The piece after: extended back along −d2 (its far cap a start cap), cut too.
            let start_region = start_region(next).unwrap_or(region);
            let mut eb = Tagged::from_built(sweep_full(
                faces,
                chains,
                &Prism {
                    plane: c.start,
                    dir: -c.d2,
                },
                0.0,
                ext,
                false,
                true,
            )?);
            super::path::swap_caps(&mut eb);
            let b = glue(&eb, next)
                .map_or_else(|| crate::native::features::tagged_union(&eb, next), Ok)?;
            let b = tagged_bool(
                &b,
                &local_box(
                    &c.v,
                    &-m,
                    size,
                    Origin::StartCap {
                        region: start_region,
                    },
                )?,
                BoolOp::Subtract,
            )?;
            // Both cut by the one mitre plane: their cut faces coincide, glued there where
            // their edges match (else united).
            glue(&a, &b).map_or_else(|| crate::native::features::tagged_union(&a, &b), Ok)
        }
        Join::Round => {
            let axis =
                c.d1.cross(&c.d2)
                    .try_normalize(tol::DEGENERATE)
                    .ok_or_else(|| failed("no turn"))?;
            // Towards the inside of the turn, square to d1.
            let inward = (c.d2 - c.d1 * c.d2.dot(&c.d1)).normalize();
            let cap = crate::native::kernel::subset(&acc.body, &ends, false);
            let size = 4.0 * reach + 1.0;
            let inner = local_box(&c.v, &inward, size, Origin::EndCap { region })?;
            let outer = crate::native::boolean::boolean_bodies(&cap, &inner.body, BoolOp::Subtract)
                .map_err(|e| failed(&e.message()))?
                .body;
            let x = (c.d1 - axis * c.d1.dot(&axis)).normalize();
            let turn = Turn {
                plane: Plane::top(),
                f: Frame {
                    o: c.v,
                    x,
                    y: axis.cross(&x),
                    z: axis,
                },
                up: true,
            };
            let built = super::sweep_body(&outer, &BodyMove::Turn(&turn), theta, false, 0)?;
            // Name the knuckle's side faces after the faces of `acc` their edges came from.
            let mut tags = vec![Vec::new(); built.body.faces.len()];
            for (f, o) in &built.origins {
                tags[*f] = match o {
                    Origin::FromEdge { edge, .. } => {
                        let e = &outer.edges[edge.0 as usize];
                        let p = e.point(e.mid_t());
                        side_tags(acc, &ends, &p, reach)
                    }
                    _ => vec![Origin::EndCap { region }],
                };
            }
            let knuckle = Tagged {
                body: built.body,
                tags,
            };
            let out = crate::native::features::tagged_union(acc, &knuckle)?;
            crate::native::features::tagged_union(&out, next)
        }
    }
}

/// Where the profile point `o` across the turn from the corner (along `z × d1` as it arrives,
/// `z × d2` as it leaves) crosses from its track along the piece before to its track along
/// the piece after: (the point, how far past the end of the piece before, how far short of the
/// start of the piece after). Each track is the piece's own (a line, or a circle about its
/// centre) up to the corner and its tangent past it, where the pieces are extended by prisms.
fn crossing(c: &Corner, z: &V3, o: f64, reach: f64) -> Option<(P3, f64, f64)> {
    let flat = |p: P3| p - z * (p - c.v).dot(z);
    let track = |d: &V3, centre: Option<P3>, s: f64, ahead: bool| -> Option<P3> {
        let q = c.v + z.cross(d) * o;
        match centre.map(flat) {
            Some(k) if ahead == (s < 0.0) => {
                let r = q - k;
                let big = r.norm();
                if big < 1e-9 * (1.0 + reach) {
                    return None;
                }
                let theta = s / big * d.dot(&z.cross(&r)).signum();
                Some(k + r * theta.cos() + z.cross(&r) * theta.sin())
            }
            _ => Some(q + d * s),
        }
    };
    // a(s): along the piece before (its own track for s < 0); b(t): the piece after (its own
    // for t > 0).
    let a = |s: f64| track(&c.d1, c.before, s, true);
    let b = |t: f64| track(&c.d2, c.after, t, false);
    let w = z.cross(&c.d1);
    let h = 1e-6 * (1.0 + reach);
    let (mut s, mut t) = (0.0f64, 0.0f64);
    for _ in 0..60 {
        let f = a(s)? - b(t)?;
        let (f1, f2) = (f.dot(&c.d1), f.dot(&w));
        if f1.hypot(f2) < 1e-12 * (1.0 + reach) {
            return (s.abs() < 20.0 * reach + 1.0 && t.abs() < 20.0 * reach + 1.0)
                .then(|| (a(s), s, -t))
                .and_then(|(p, s, t)| Some((p?, s, t)));
        }
        let da = (a(s + h)? - a(s - h)?) / (2.0 * h);
        let db = (b(t + h)? - b(t - h)?) / (2.0 * h);
        // [da, -db] [ds, dt]ᵀ = -f, in the turn's plane.
        let (a11, a21) = (da.dot(&c.d1), da.dot(&w));
        let (a12, a22) = (-db.dot(&c.d1), -db.dot(&w));
        let det = a11 * a22 - a12 * a21;
        if det.abs() < 1e-14 {
            return None;
        }
        s += (-f1 * a22 + a12 * f2) / det;
        t += (-a11 * f2 + a21 * f1) / det;
    }
    None
}

/// The mitre of a corner beside an arc: each piece extended by a prism of its cap as far as
/// the profile's tracks cross ([`crossing`]), and cut there by a prism standing on the curve
/// they cross on (a spline through it, across the turn, carried along the turn's axis); the
/// two cut faces lie on that one surface, each profile point at its crossing.
#[allow(clippy::too_many_arguments)]
fn mitre_curved(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    acc: &Tagged,
    next: &Tagged,
    c: &Corner,
    ends: &[usize],
    reach: f64,
    region: u64,
) -> Result<Tagged> {
    let none = |why: &str| KernelError::OpenResult(why.into());
    let z =
        c.d1.cross(&c.d2)
            .try_normalize(tol::DEGENERATE)
            .ok_or_else(|| none("no turn"))?;
    let w = z.cross(&c.d1);
    // The profile's spread across the turn and along its axis.
    let pts: Vec<P3> = ends
        .iter()
        .flat_map(|&f| boundary_points(&acc.body, f))
        .collect();
    let (mut lo, mut hi, mut hz) = (f64::MAX, f64::MIN, 0.0f64);
    for p in &pts {
        let o = (p - c.v).dot(&w);
        lo = lo.min(o);
        hi = hi.max(o);
        hz = hz.max((p - c.v).dot(&z).abs());
    }
    if lo > hi {
        return Err(none("no end cap"));
    }
    let margin = 0.05 * (hi - lo) + reach * 1e-3 + 10.0 * tol::point();
    let (in_lo, in_hi) = (lo, hi);
    let (lo, hi) = (lo - margin, hi + margin);
    const N: usize = 24;
    let mut curve = Vec::with_capacity(N + 1);
    let (mut past, mut short) = (0.0f64, 0.0f64);
    for i in 0..=N + 2 {
        // The samples, and the profile's own extremes last (how far it reaches).
        let o = match i {
            i if i <= N => lo + (hi - lo) * i as f64 / N as f64,
            i if i == N + 1 => in_lo,
            _ => in_hi,
        };
        let (p, s, t) = crossing(c, &z, o, reach).ok_or_else(|| none("the tracks don't cross"))?;
        // (How far the pieces must reach: for the profile's own points, not the margin's.)
        if (in_lo..=in_hi).contains(&o) {
            past = past.max(s);
            short = short.max(t);
        }
        if i <= N {
            curve.push((o, p));
        }
    }
    // Through the corner itself (where the path is, o = 0: the tracks meet there), exactly: a
    // profile curve touching the path touches the cut there, and a hair off it would cross
    // twice.
    if let Some(k) = curve.iter().position(|(o, _)| *o > 0.0)
        && k > 0
    {
        let step = (hi - lo) / N as f64;
        if curve[k].0 < 0.25 * step {
            curve[k] = (0.0, c.v);
        } else if -curve[k - 1].0 < 0.25 * step {
            curve[k - 1] = (0.0, c.v);
        } else {
            curve.insert(k, (0.0, c.v));
        }
    }
    // (No extension where every point's tracks cross within the pieces, the profile wholly
    // inside the turn: then each piece's own end lies past the cut and goes whole, and no
    // joint is left on the corner, where a profile curve touching the path would graze it.)
    let ext = |x: f64| (x > tol::point()).then(|| x * 1.05 + reach * 1e-3 + tol::point());
    let (ext_a, ext_b) = (ext(past), ext(short));
    // The curve in the turn's plane (x along d1, y along w), and the cutting prism on it: the
    // curve closed `deep` along `side`, carried `hz` (padded) either way along the axis.
    let to2 = |p: &P3| nalgebra::Point2::new((p - c.v).dot(&c.d1), (p - c.v).dot(&w));
    let params: Vec<f64> = curve.iter().map(|(o, _)| *o).collect();
    let flat: Vec<P3> = curve
        .iter()
        .map(|(_, p)| {
            let q = to2(p);
            P3::new(q.x, q.y, 0.0)
        })
        .collect();
    let nc = crate::native::nurbs::NurbsCurve::interpolate(&flat, &params, 3, None, None);
    let poles: Vec<nalgebra::Point2<f64>> = nc
        .cps
        .iter()
        .map(|h| nalgebra::Point2::new(h[0] / h[3], h[1] / h[3]))
        .collect();
    let (first, last) = (to2(&curve[0].1), to2(&curve[curve.len() - 1].1));
    let pad_z = hz * 1.05 + reach * 1e-3 + tol::point();
    let cutter = |side: &V3, deep: f64, tag: Origin| -> Result<Tagged> {
        let d2 = nalgebra::Vector2::new(side.dot(&c.d1), side.dot(&w)) * deep;
        let l = |a, b| crate::Curve2::Line { a, b, source: None };
        let region = Region {
            outer: Loop {
                curves: vec![
                    crate::Curve2::Spline {
                        degree: nc.degree,
                        knots: nc.knots.clone(),
                        poles: poles.clone(),
                        weights: vec![],
                        source: None,
                    },
                    l(last, last + d2),
                    l(last + d2, first + d2),
                    l(first + d2, first),
                ],
            },
            holes: vec![],
            source: None,
        };
        let plane = Plane {
            origin: c.v - z * pad_z,
            x_dir: nalgebra::Unit::new_normalize(c.d1),
            normal: nalgebra::Unit::new_normalize(z),
        };
        let regions = crate::native::profile::regions(&Profile::new(plane, vec![region]))?;
        let mf = crate::native::profile::merge_regions(&regions)?;
        let built = sweep_full(
            &mf,
            &[],
            &Prism { plane, dir: z },
            0.0,
            2.0 * pad_z,
            false,
            true,
        )?;
        let tags = vec![vec![tag]; built.body.faces.len()];
        Ok(Tagged {
            body: built.body,
            tags,
        })
    };
    let m = (c.d1 + c.d2).normalize();
    // The piece before, extended along d1 and cut past the curve: only as deep as its end and
    // extension reach (the sweep so far may come back near the corner beyond).
    let a = match ext_a {
        Some(e) => {
            let ea = Tagged::from_built(sweep_full(
                faces,
                chains,
                &Prism {
                    plane: c.end,
                    dir: c.d1,
                },
                0.0,
                e,
                false,
                true,
            )?);
            glue(acc, &ea).map_or_else(|| crate::native::features::tagged_union(acc, &ea), Ok)?
        }
        None => acc.clone(),
    };
    let deep = pts
        .iter()
        .flat_map(|p| [0.0, ext_a.unwrap_or(0.0)].map(|t| (p + c.d1 * t - c.v).dot(&m)))
        .chain(curve.iter().map(|(_, p)| (c.v - p).dot(&m)))
        .fold(0.0f64, f64::max);
    let a = tagged_bool(
        &a,
        &cutter(
            &m,
            2.0 * deep + reach * 1e-3 + tol::point(),
            Origin::EndCap { region },
        )?,
        BoolOp::Subtract,
    )?;
    // The piece after: extended back along −d2 (its far cap a start cap), cut short of it.
    let start_region = start_region(next).unwrap_or(region);
    let b = match ext_b {
        Some(e) => {
            let mut eb = Tagged::from_built(sweep_full(
                faces,
                chains,
                &Prism {
                    plane: c.start,
                    dir: -c.d2,
                },
                0.0,
                e,
                false,
                true,
            )?);
            super::path::swap_caps(&mut eb);
            glue(&eb, next).map_or_else(|| crate::native::features::tagged_union(&eb, next), Ok)?
        }
        None => next.clone(),
    };
    let b = tagged_bool(
        &b,
        &cutter(
            &-m,
            4.0 * reach + 2.0 * ext_b.unwrap_or(0.0),
            Origin::StartCap {
                region: start_region,
            },
        )?,
        BoolOp::Subtract,
    )?;
    glue(&a, &b).map_or_else(|| crate::native::features::tagged_union(&a, &b), Ok)
}

/// The end-cap faces of `t` (the profile where the sweep so far ends: at the corner, square
/// to the path or not), how far their boundary reaches from the corner `v`, and the region of
/// the first.
fn end_cap(t: &Tagged, v: &P3) -> Option<(Vec<usize>, f64, u64)> {
    let mut faces = Vec::new();
    let mut region = None;
    let mut reach: f64 = 0.0;
    for (f, tags) in t.tags.iter().enumerate() {
        let Some(r) = tags.iter().find_map(|o| {
            if let Origin::EndCap { region } = o {
                Some(*region)
            } else {
                None
            }
        }) else {
            continue;
        };
        reach = boundary_points(&t.body, f)
            .iter()
            .fold(reach, |m, p| m.max((p - v).norm()));
        region.get_or_insert(r);
        faces.push(f);
    }
    (!faces.is_empty() && reach > 0.0).then(|| (faces, reach, region.unwrap_or(0)))
}

/// The region of the first start cap of `t`.
fn start_region(t: &Tagged) -> Option<u64> {
    t.tags.iter().flatten().find_map(|o| {
        if let Origin::StartCap { region } = o {
            Some(*region)
        } else {
            None
        }
    })
}

/// Points along face `f`'s boundary (each edge's ends and three points between).
fn boundary_points(b: &Body, f: usize) -> Vec<P3> {
    let mut out = Vec::new();
    for c in b.faces[f].loops.iter().flatten() {
        let e = &b.edges[c.edge];
        for k in 0..=4 {
            out.push(e.point(e.t[0] + (e.t[1] - e.t[0]) * k as f64 / 4.0));
        }
    }
    out
}

/// The names of the face of `t` beside the caps `ends` along the cap edge through `p` (a
/// point of an edge of the caps, as cut).
fn side_tags(t: &Tagged, ends: &[usize], p: &P3, reach: f64) -> Vec<Origin> {
    let tol = tol::REL_POINT * (1.0 + reach);
    let b = &t.body;
    let edge = ends
        .iter()
        .flat_map(|&f| b.faces[f].loops.iter().flatten())
        .map(|c| c.edge)
        .find(|&e| {
            let ed = &b.edges[e];
            !ed.degenerate && (ed.point(ed.curve.closest(p, ed.t[0], ed.t[1])) - p).norm() <= tol
        });
    let Some(edge) = edge else { return Vec::new() };
    (0..b.faces.len())
        .filter(|f| !ends.contains(f))
        .find(|&f| b.faces[f].loops.iter().flatten().any(|c| c.edge == edge))
        .map(|f| t.tags[f].clone())
        .unwrap_or_default()
}

/// A box on the `n` side of the plane through `o` square to `n`, `size` deep and `2 size`
/// wide, every face named `tag` (the face on the plane is what a cut by it leaves).
fn local_box(o: &P3, n: &V3, size: f64, tag: Origin) -> Result<Tagged> {
    local_box_sized(o, n, &Frame::from_z(*o, *n).x, (size, size), size, tag)
}

/// [`local_box`] with its own sizes: `2 hx` along `x` (square to `n`), `2 hy` along n × x, and
/// `deep` deep.
fn local_box_sized(
    o: &P3,
    n: &V3,
    x: &V3,
    (hx, hy): (f64, f64),
    deep: f64,
    tag: Origin,
) -> Result<Tagged> {
    let plane = Plane {
        origin: *o,
        x_dir: nalgebra::Unit::new_normalize(*x),
        normal: nalgebra::Unit::new_normalize(*n),
    };
    let p2 = nalgebra::Point2::new;
    let l = |a, b| crate::Curve2::Line { a, b, source: None };
    let c = [p2(-hx, -hy), p2(hx, -hy), p2(hx, hy), p2(-hx, hy)];
    let sq = Region {
        outer: Loop {
            curves: (0..4).map(|i| l(c[i], c[(i + 1) % 4])).collect(),
        },
        holes: vec![],
        source: None,
    };
    let regions = crate::native::profile::regions(&Profile::new(plane, vec![sq]))?;
    let mf = crate::native::profile::merge_regions(&regions)?;
    let built = sweep_full(&mf, &[], &Prism { plane, dir: *n }, 0.0, deep, false, true)?;
    let tags = vec![vec![tag]; built.body.faces.len()];
    Ok(Tagged {
        body: built.body,
        tags,
    })
}

/// Closed forms for a 2 × 2 square carried round the corner of an L-shaped path (10 along x,
/// then 10 along y): mitred, volume A·L = 80 and area 168; round, the overlap inside the corner
/// (2) gone and a quarter cylinder of radius 1 and height 2 outside it.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::curve::Curve;
    use crate::native::sweep::path::{Seg, sweep_spines};
    use crate::native::topo::CheckLevel;
    use crate::{Curve2, SweepControl};

    fn square_on(plane: Plane) -> Vec<MergedFace> {
        let p2 = nalgebra::Point2::new;
        let c = [p2(-1.0, -1.0), p2(1.0, -1.0), p2(1.0, 1.0), p2(-1.0, 1.0)];
        let sq = Region {
            outer: Loop {
                curves: (0..4)
                    .map(|i| Curve2::Line {
                        a: c[i],
                        b: c[(i + 1) % 4],
                        source: None,
                    })
                    .collect(),
            },
            holes: vec![],
            source: None,
        };
        crate::native::profile::merge_regions(
            &crate::native::profile::regions(&Profile::new(plane, vec![sq])).unwrap(),
        )
        .unwrap()
    }

    fn seg(a: P3, b: P3) -> Seg {
        Seg {
            c: Curve::Line { o: a, d: b - a },
            t0: 0.0,
            t1: 1.0,
            rev: false,
        }
    }

    fn ell(join: Join) -> Tagged {
        // The profile square to the path at its start (its plane's normal +x).
        let plane = Plane {
            origin: P3::origin(),
            x_dir: V3::y_axis(),
            normal: V3::x_axis(),
        };
        let path = vec![
            seg(P3::new(0.0, 0.0, 0.0), P3::new(10.0, 0.0, 0.0)),
            seg(P3::new(10.0, 0.0, 0.0), P3::new(10.0, 10.0, 0.0)),
        ];
        sweep_spines(
            &square_on(plane),
            &[],
            plane,
            vec![(path, false)],
            SweepControl::None,
            join,
            true,
        )
        .unwrap()
    }

    #[test]
    fn mitred_corner() {
        let t = ell(Join::Mitre);
        let issues = t.body.check_with(CheckLevel::Full);
        assert!(issues.is_empty(), "{issues:?}");
        let m = crate::native::mass::body_mass(&t.body);
        assert!((m.volume - 80.0).abs() < 1e-6, "{}", m.volume);
        assert!((m.surface_area - 168.0).abs() < 1e-6, "{}", m.surface_area);
        // Every face keeps a name: a profile curve's side or a cap.
        assert!(t.tags.iter().all(|ts| !ts.is_empty()));
    }

    /// A 2 × 2 square along x for 10, then (a sharp quarter turn left) round a quarter of the
    /// circle of radius 10 about (20, 0) that turns it back right: each point of the profile, at
    /// `o` across the turn (along y), is cut where its line meets its circle, of radius 10 + o
    /// (inside the turn, o > 0: on both pieces; outside: on their extensions), so the volume
    /// is 2 ∫ length(o) do over o in [−1, 1], with length(o) = 10 − 2o + (10 + o)·π/2 outside
    /// and 20 − √(100 + 20o) + (10 + o)·(π/2 − atan(o / √(100 + 20o))) inside: 102.86219…
    #[test]
    fn mitre_beside_an_arc() {
        let plane = Plane {
            origin: P3::origin(),
            x_dir: V3::y_axis(),
            normal: V3::x_axis(),
        };
        let arc = Seg {
            c: Curve::Circle {
                c: P3::new(20.0, 0.0, 0.0),
                x: V3::x(),
                y: -V3::y(),
                r: 10.0,
            },
            t0: PI,
            t1: 1.5 * PI,
            rev: false,
        };
        let path = vec![seg(P3::new(0.0, 0.0, 0.0), P3::new(10.0, 0.0, 0.0)), arc];
        let t = sweep_spines(
            &square_on(plane),
            &[],
            plane,
            vec![(path, false)],
            SweepControl::None,
            Join::Mitre,
            true,
        )
        .unwrap();
        let issues = t.body.check_with(CheckLevel::Full);
        assert!(issues.is_empty(), "{issues:?}");
        let v = crate::native::mass::body_volume(&t.body);
        assert!((v - 102.862_193_779).abs() < 1e-5, "{v}");
        // The two cut faces glued away: only the sweep's own two caps are left.
        let caps = t
            .tags
            .iter()
            .filter(|ts| {
                ts.iter()
                    .any(|o| matches!(o, Origin::StartCap { .. } | Origin::EndCap { .. }))
            })
            .count();
        assert_eq!(caps, 2);
    }

    #[test]
    fn round_corner() {
        let t = ell(Join::Round);
        let issues = t.body.check_with(CheckLevel::Full);
        assert!(issues.is_empty(), "{issues:?}");
        let m = crate::native::mass::body_mass(&t.body);
        assert!((m.volume - (78.0 + PI / 2.0)).abs() < 1e-6, "{}", m.volume);
        assert!(
            (m.surface_area - (162.0 + 1.5 * PI)).abs() < 1e-6,
            "{}",
            m.surface_area
        );
        assert!(t.tags.iter().all(|ts| !ts.is_empty()));
    }

    #[test]
    fn no_join_keeps_the_old_behaviour() {
        // The profile kept square to x along the y leg sweeps nothing there: an error, never a
        // wrong body.
        let plane = Plane {
            origin: P3::origin(),
            x_dir: V3::y_axis(),
            normal: V3::x_axis(),
        };
        let path = vec![
            seg(P3::new(0.0, 0.0, 0.0), P3::new(10.0, 0.0, 0.0)),
            seg(P3::new(10.0, 0.0, 0.0), P3::new(10.0, 10.0, 0.0)),
        ];
        assert!(
            sweep_spines(
                &square_on(plane),
                &[],
                plane,
                vec![(path, false)],
                SweepControl::None,
                Join::None,
                true
            )
            .is_err()
        );
    }
}
