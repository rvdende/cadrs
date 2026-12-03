//! Sweeps along paths (P3.7, PS19). The path's curves are chained end to end; where the
//! profile's plane crosses the path the sweep starts (both ways when that is part way along an
//! open path; a closed path is restarted there). Each path segment is swept exactly: a line
//! is a prism of the profile as it is placed there, an arc a revolve about the arc's axis; the
//! profile's placement is carried along rigidly, and the pieces are united (the caps at the
//! joints cancel). Other curves (and arcs the profile isn't square to) are swept with
//! sampled frames (see [`super::frames`]).

use super::corner::Corner;
use super::{Frames, Join, Prism, Revolve, sweep_full};
use crate::native::curve::Curve;
use crate::native::features::{Tagged, face_as_profile};
use crate::native::kernel::NativeKernel;
use crate::native::math::*;
use crate::native::profile::{self, MergedFace, Piece};
use crate::native::tol;
use crate::*;

/// A path segment in the direction the path runs: its curve on [t0, t1], run backwards when
/// `rev`.
#[derive(Debug, Clone)]
pub struct Seg {
    pub c: Curve,
    pub t0: f64,
    pub t1: f64,
    pub rev: bool,
}

impl Seg {
    pub fn start(&self) -> P3 {
        self.c.point(if self.rev { self.t1 } else { self.t0 })
    }
    pub fn end(&self) -> P3 {
        self.c.point(if self.rev { self.t0 } else { self.t1 })
    }
    /// Unit tangent in the direction of travel at fraction s.
    pub fn dir(&self, s: f64) -> V3 {
        let t = if self.rev {
            self.t1 + (self.t0 - self.t1) * s
        } else {
            self.t0 + (self.t1 - self.t0) * s
        };
        self.c.tangent(t).normalize() * if self.rev { -1.0 } else { 1.0 }
    }
    pub fn length(&self) -> f64 {
        self.c.length(self.t0, self.t1)
    }
    /// The piece of the segment between fractions a and b of its travel.
    pub fn part(&self, a: f64, b: f64) -> Seg {
        let at = |s: f64| {
            if self.rev {
                self.t1 + (self.t0 - self.t1) * s
            } else {
                self.t0 + (self.t1 - self.t0) * s
            }
        };
        let (x, y) = (at(a), at(b));
        Seg {
            c: self.c.clone(),
            t0: x.min(y),
            t1: x.max(y),
            rev: self.rev,
        }
    }
    pub fn reversed(&self) -> Seg {
        Seg {
            rev: !self.rev,
            ..self.clone()
        }
    }
    /// The travel fraction of a point on the segment.
    pub fn frac_of(&self, p: &P3) -> f64 {
        let t = self.c.closest(p, self.t0, self.t1);
        let f = (t - self.t0) / (self.t1 - self.t0);
        if self.rev { 1.0 - f } else { f }
    }
}

const PATH_JOIN: f64 = 1e-5;
const MIN_PATH_EDGE: f64 = 1e-4;

/// The path's curves as segments (not yet ordered).
pub fn path_segments(k: &NativeKernel, path: &[PathCurve]) -> Result<Vec<Seg>> {
    let mut out = Vec::new();
    for pc in path {
        match pc {
            PathCurve::Edge { body, edge } => {
                let b = k.get(*body)?;
                let e = b
                    .edges
                    .get(edge.0 as usize)
                    .ok_or_else(|| KernelError::InvalidParameter(format!("unknown {edge:?}")))?;
                if e.degenerate {
                    continue;
                }
                out.push(Seg {
                    c: e.curve.clone(),
                    t0: e.t[0],
                    t1: e.t[1],
                    rev: false,
                });
            }
            PathCurve::Sketch { plane, curve } => {
                let p = profile::piece_of(
                    curve,
                    profile::Src::Curve {
                        region: 0,
                        curve: 0,
                    },
                )?;
                let m = crate::native::build::plane_map(plane, &V3::zeros(), 0.0);
                out.push(Seg {
                    c: p.c.transformed(&m),
                    t0: p.t0,
                    t1: p.t1,
                    rev: p.rev,
                });
            }
            PathCurve::Bezier3 { poles, weights } => {
                let w = if weights.len() == poles.len() {
                    weights.clone()
                } else {
                    vec![1.0; poles.len()]
                };
                let n = crate::native::nurbs::NurbsCurve::bezier(poles, &w);
                out.push(Seg {
                    c: Curve::Nurbs(std::sync::Arc::new(n)),
                    t0: 0.0,
                    t1: 1.0,
                    rev: false,
                });
            }
            PathCurve::Bspline(b) => {
                if let Some(seg) = straight(&b.poles) {
                    out.push(seg);
                    continue;
                }
                let n = crate::native::nurbs::NurbsCurve::from_bspline(b)?;
                let (t0, t1) = n.range();
                out.push(Seg {
                    c: Curve::Nurbs(std::sync::Arc::new(n)),
                    t0,
                    t1,
                    rev: false,
                });
            }
        }
    }
    Ok(out)
}

/// A spline path whose control points all lie in order along the segment between its ends is
/// that segment: swept along it, a profile makes a prism of exact faces (the straight
/// knurl ring of an insert, flush with the sleeve it stands on).
fn straight(poles: &[P3]) -> Option<Seg> {
    let (a, z) = (*poles.first()?, *poles.last()?);
    let d = z - a;
    let len = d.norm();
    if poles.len() < 2 || !(len > 0.0) {
        return None;
    }
    let u = d / len;
    let mut last = 0.0;
    for p in poles {
        let s = (p - a).dot(&u);
        if (p - (a + u * s)).norm() > crate::native::tol::REL_FINE * len.max(1.0)
            || s < last - crate::native::tol::REL_FINE * len
        {
            return None;
        }
        last = s;
    }
    Some(Seg {
        c: Curve::Line { o: a, d: u },
        t0: 0.0,
        t1: len,
        rev: false,
    })
}

/// Orders and orients the segments into one chain; whether it closes.
pub fn chain(mut segs: Vec<Seg>) -> Result<(Vec<Seg>, bool)> {
    if segs.len() > 1 {
        segs.retain(|s| s.length() >= MIN_PATH_EDGE);
    }
    if segs.is_empty() {
        return Err(KernelError::InvalidParameter("Select a sweep path".into()));
    }
    let n = segs.len();
    let touches = |p: &P3, skip: usize, segs: &[Seg]| -> usize {
        (0..n)
            .filter(|&j| j != skip)
            .map(|j| {
                ((segs[j].start() - p).norm() < PATH_JOIN) as usize
                    + ((segs[j].end() - p).norm() < PATH_JOIN) as usize
            })
            .sum()
    };
    let mut first = (0usize, false);
    for (i, s) in segs.iter().enumerate() {
        if (s.start() - s.end()).norm() < PATH_JOIN {
            continue;
        }
        if touches(&s.start(), i, &segs) == 0 {
            first = (i, false);
            break;
        }
        if touches(&s.end(), i, &segs) == 0 {
            first = (i, true);
            break;
        }
    }
    let mut used = vec![false; n];
    let mut out = vec![if first.1 {
        segs[first.0].reversed()
    } else {
        segs[first.0].clone()
    }];
    used[first.0] = true;
    while let Some(at) = out.last().map(Seg::end) {
        let next = (0..n).filter(|&j| !used[j]).find_map(|j| {
            if (segs[j].start() - at).norm() < PATH_JOIN {
                Some((j, false))
            } else if (segs[j].end() - at).norm() < PATH_JOIN {
                Some((j, true))
            } else {
                None
            }
        });
        let Some((j, rev)) = next else { break };
        used[j] = true;
        out.push(if rev {
            segs[j].reversed()
        } else {
            segs[j].clone()
        });
    }
    if used.iter().any(|u| !u) {
        return Err(KernelError::InvalidParameter(
            "The sweep path must be one chain of connected curves".into(),
        ));
    }
    let closed = out
        .last()
        .is_some_and(|s| (s.end() - out[0].start()).norm() < PATH_JOIN);
    Ok((out, closed))
}

/// The spines: one (the path from the profile) or two (forwards, and backwards from the
/// profile), each with whether it runs backwards.
pub(crate) fn spines(
    path: Vec<Seg>,
    closed: bool,
    plane: &Plane,
    center: &P3,
) -> Vec<(Vec<Seg>, bool)> {
    let o = plane.origin;
    let n = plane.normal.into_inner();
    let pl = crate::native::surface::Surface::Plane {
        f: crate::native::build::plane_frame(plane, V3::zeros()),
    };
    // Where the plane crosses the path, nearest the profile's centre.
    let mut best: Option<(f64, usize, f64)> = None;
    for (i, s) in path.iter().enumerate() {
        for t in crate::native::ssi::curve_surface(&s.c, s.t0, s.t1, &pl) {
            let p = s.c.point(t);
            let _ = o;
            let d = (p - center).norm();
            if best.is_none_or(|(bd, ..)| d < bd) {
                let f = (t - s.t0) / (s.t1 - s.t0);
                best = Some((d, i, if s.rev { 1.0 - f } else { f }));
            }
        }
    }
    // The path's ends where they lie on the plane, to within what a fitted path strays by (a
    // helix fitted to a sampled one starts 1e-9 past the profile's plane: the crossing there
    // falls just outside the path, and the next, a turn on, was taken).
    let last = path.len() - 1;
    for (i, end, p) in [(0, false, path[0].start()), (last, true, path[last].end())] {
        if (p - o).dot(&n).abs() <= 1e-6 * (1.0 + p.coords.norm()) {
            let d = (p - center).norm();
            if best.is_none_or(|(bd, ..)| d < bd) {
                best = Some((d, i, if end { 1.0 } else { 0.0 }));
            }
        }
    }
    let Some((_, i, f)) = best else {
        return vec![(path, false)];
    };
    let tol = tol::ROUNDOFF;
    if i == 0 && f < tol {
        return vec![(path, false)];
    }
    if !closed && i == last && f > 1.0 - tol {
        let back: Vec<Seg> = path.iter().rev().map(|s| s.reversed()).collect();
        return vec![(back, false)];
    }
    // Split there.
    let mut before: Vec<Seg> = path[..i].to_vec();
    let mut after: Vec<Seg> = Vec::new();
    if f < tol {
        after.extend(path[i..].iter().cloned());
    } else if f > 1.0 - tol {
        before.push(path[i].clone());
        after.extend(path[i + 1..].iter().cloned());
    } else {
        before.push(path[i].part(0.0, f));
        after.push(path[i].part(f, 1.0));
        after.extend(path[i + 1..].iter().cloned());
    }
    if closed {
        let mut all = after;
        all.extend(before);
        return vec![(all, false)];
    }
    let back: Vec<Seg> = before.iter().rev().map(|s| s.reversed()).collect();
    let mut out = Vec::new();
    if !after.is_empty() {
        out.push((after, false));
    }
    if !back.is_empty() {
        out.push((back, true));
    }
    out
}

/// The profile's centre (where the path should meet it).
pub(crate) fn profile_center(faces: &[MergedFace], chains: &[Vec<Piece>], plane: &Plane) -> P3 {
    let m = crate::native::build::plane_map(plane, &V3::zeros(), 0.0);
    let mut acc = V3::zeros();
    let mut n = 0.0;
    for p in faces
        .iter()
        .flat_map(|f| std::iter::once(&f.outer).chain(f.holes.iter()))
        .flatten()
        .chain(chains.iter().flatten())
    {
        for k in 0..8 {
            let q = p.at(k as f64 / 8.0);
            acc += m.point(&P3::new(q.x, q.y, 0.0)).coords;
            n += 1.0;
        }
    }
    if n == 0.0 {
        plane.origin
    } else {
        P3::from(acc / n)
    }
}

/// A rigid placement of the profile plane.
fn move_plane(p: &Plane, m: &Affine) -> Plane {
    Plane {
        origin: m.point(&p.origin),
        x_dir: nalgebra::Unit::new_normalize(m.vector(&p.x_dir)),
        normal: nalgebra::Unit::new_normalize(m.vector(&p.normal)),
    }
}

/// Sweeps the profile (faces and chains in `plane` coordinates) along one spine.
/// The pieces, each with the corner it starts at (none for the first, or where the path is
/// tangent: [`Join::None`] keeps the profile's placement round corners and records none).
/// A spine swept: its pieces, the corner before each (None: a smooth joint) and each one's
/// face group.
type Spine = (Vec<Tagged>, Vec<Option<Corner>>, Vec<u32>);

/// Also each piece's face group (from `next_group` on): the path's faces, one per line or arc
/// and per tangent run of other curves; the quarter turns a sampled run is cut into continue
/// its group.
#[allow(clippy::too_many_arguments)]
fn sweep_spine(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    spine: &[Seg],
    frames: Frames,
    join: Join,
    solid: bool,
    next_group: &mut u32,
) -> Result<Spine> {
    let control = frames.control();
    let mut groups: Vec<u32> = Vec::new();
    // The next sampled piece continues the last one's face (a quarter turn gathered).
    let mut continues = false;
    // Each piece made gets a group: the last one's if it continues it, else a new one.
    let mut flushed = |out: &Vec<Tagged>, groups: &mut Vec<u32>, continues: &mut bool| {
        while groups.len() < out.len() {
            if !std::mem::take(continues) || groups.is_empty() {
                *next_group += 1;
            }
            groups.push(*next_group - 1);
        }
    };
    let mut place = plane;
    let mut out = Vec::new();
    let mut corners: Vec<Option<Corner>> = Vec::new();
    let mut pending: Option<Corner> = None;
    // Corners are joined for solids whose profile turns with the path.
    let joins = join != Join::None && solid && control == SweepControl::None;
    // Segments swept with sampled frames, gathered while they meet tangentially (one surface
    // per profile curve along the run).
    let mut run: Vec<Seg> = Vec::new();
    // The helix each tangent chain of general segments follows (one fit for the whole chain).
    let mut chain_helix: Vec<Option<super::frames::Helix>> = vec![None; spine.len()];
    {
        let mut i = 0;
        while i < spine.len() {
            let mut j = i + 1;
            while j < spine.len()
                && spine[j - 1].dir(1.0).dot(&spine[j].dir(0.0)) >= 1.0 - tol::ANGULAR
            {
                j += 1;
            }
            if j - i >= 2 {
                let h = super::frames::fit_helix_segs(&spine[i..j]);
                for x in &mut chain_helix[i..j] {
                    *x = h;
                }
            }
            i = j;
        }
    }
    // (A path given as a helix: that one for every segment.)
    if let SweepControl::Helix(h) = control {
        chain_helix = vec![Some(super::frames::Helix::of(&h)); spine.len()];
    }
    let mut run_helix: Option<super::frames::Helix> = None;
    // The first piece swept (its run, start, piece and end): a later run that is this one moved
    // rigidly (a helix's quarter turns, each the last screwed on) is this piece moved alike.
    let first: std::cell::RefCell<Option<FirstPiece>> = std::cell::RefCell::new(None);
    let flush = |run: &mut Vec<Seg>,
                 place: &mut Plane,
                 out: &mut Vec<Tagged>,
                 corners: &mut Vec<Option<Corner>>,
                 pending: &mut Option<Corner>,
                 helix: Option<super::frames::Helix>|
     -> Result<()> {
        if run.is_empty() {
            return Ok(());
        }
        let moved = first.borrow().as_ref().and_then(|(segs, start, b, end)| {
            let m = congruent(segs, start, run, place)?;
            let b = super::super::build::Built {
                body: b.body.transformed(&m),
                origins: b.origins.clone(),
            };
            Some((b, moved_plane(end, &m)))
        });
        let (b, end) = match moved {
            Some(r) => r,
            None => {
                let (b, end) =
                    super::frames::sweep_seg(faces, chains, *place, run, frames, solid, helix)?;
                if first.borrow().is_none() {
                    *first.borrow_mut() = Some((run.clone(), *place, b.clone(), end));
                }
                (b, end)
            }
        };
        out.push(Tagged::from_built(b));
        corners.push(pending.take());
        *place = end;
        run.clear();
        Ok(())
    };
    for (si, seg) in spine.iter().enumerate() {
        // A corner: the profile turns with the path about the corner (the least rotation from
        // one direction to the next) and the pieces either side are joined there.
        if joins && si > 0 {
            let (d1, d2) = (spine[si - 1].dir(1.0), seg.dir(0.0));
            if d1.dot(&d2) < 1.0 - tol::ANGULAR {
                flush(
                    &mut run,
                    &mut place,
                    &mut out,
                    &mut corners,
                    &mut pending,
                    run_helix,
                )?;
                flushed(&out, &mut groups, &mut continues);
                let v = seg.start();
                let end = place;
                place = move_plane(&place, &least_turn(&d1, &d2, &v));
                // An arc about the corner's axis, beside it: its centre.
                let axis = d1.cross(&d2);
                let centre = |g: &Seg| match &g.c {
                    Curve::Circle { c, x, y, .. }
                        if x.cross(y).cross(&axis).norm() <= 1e-9 * axis.norm() =>
                    {
                        Some(*c)
                    }
                    _ => None,
                };
                pending = Some(Corner {
                    v,
                    d1,
                    d2,
                    end,
                    start: place,
                    before: centre(&spine[si - 1]),
                    after: centre(seg),
                });
            }
        }
        let exact = match (&seg.c, control) {
            (
                Curve::Line { .. },
                SweepControl::None
                | SweepControl::KeepOrientation
                | SweepControl::LockDirection(_)
                | SweepControl::LockBinormal(_),
            ) => true,
            (_, SweepControl::Helix(_)) => false,
            (Curve::Circle { c, x, y, .. }, SweepControl::None) => {
                let axis = x.cross(y).normalize();
                // The axis must lie in the profile's plane (where it will be when the run ends:
                // only checked once the run is flushed, so be conservative).
                run.is_empty()
                    && axis.dot(&place.normal).abs() <= 1e-7
                    && (c - place.origin).dot(&place.normal).abs() <= tol::point()
            }
            _ => false,
        };
        if !exact {
            if let Some(last) = run.last() {
                // A break in tangent, or a quarter turn gathered: a new piece.
                let turned: f64 = run
                    .iter()
                    .map(|g| g.dir(0.0).angle(&g.dir(1.0)))
                    .sum::<f64>()
                    + seg.dir(0.0).angle(&seg.dir(1.0));
                let tangent = last.dir(1.0).dot(&seg.dir(0.0)) >= 1.0 - tol::ANGULAR;
                if !tangent || turned > PI / 2.0 + tol::ANGULAR {
                    flush(
                        &mut run,
                        &mut place,
                        &mut out,
                        &mut corners,
                        &mut pending,
                        run_helix,
                    )?;
                    flushed(&out, &mut groups, &mut continues);
                    continues = tangent;
                }
            }
            if run.is_empty() {
                run_helix = chain_helix[si];
            }
            run.push(seg.clone());
            continue;
        }
        flush(
            &mut run,
            &mut place,
            &mut out,
            &mut corners,
            &mut pending,
            run_helix,
        )?;
        flushed(&out, &mut groups, &mut continues);
        continues = false;
        match &seg.c {
            Curve::Line { d, .. } => {
                let dir = d.normalize() * if seg.rev { -1.0 } else { 1.0 };
                let len = seg.length();
                let kind = Prism { plane: place, dir };
                // The profile plane may sit anywhere along the line: sweep from it.
                let b = sweep_full(faces, chains, &kind, 0.0, len, false, solid)?;
                out.push(Tagged::from_built(b));
                corners.push(pending.take());
                flushed(&out, &mut groups, &mut continues);
                place = move_plane(&place, &Affine::translation(dir * len));
            }
            Curve::Circle { c, x, y, .. } => {
                // Turn about the arc's axis, counter-clockwise about z.
                let axis = x.cross(y).normalize() * if seg.rev { -1.0 } else { 1.0 };
                let span = seg.t1 - seg.t0;
                let start = seg.start();
                let radial = (start - c).normalize();
                let f = Frame {
                    o: *c,
                    x: radial,
                    y: axis.cross(&radial),
                    z: axis,
                };
                let kind = Revolve { plane: place, f };
                let whole = span >= TAU - tol::ANGULAR;
                let b = sweep_full(
                    faces,
                    chains,
                    &kind,
                    0.0,
                    if whole { TAU } else { span },
                    whole,
                    solid,
                )?;
                out.push(Tagged::from_built(b));
                corners.push(pending.take());
                flushed(&out, &mut groups, &mut continues);
                let r = nalgebra::Rotation3::from_axis_angle(
                    &nalgebra::Unit::new_normalize(axis),
                    span,
                )
                .into_inner();
                place = move_plane(
                    &place,
                    &Affine {
                        m: r,
                        t: c.coords - r * c.coords,
                    },
                );
            }
            _ => unreachable!(),
        }
    }
    flush(
        &mut run,
        &mut place,
        &mut out,
        &mut corners,
        &mut pending,
        run_helix,
    )?;
    flushed(&out, &mut groups, &mut continues);
    Ok((out, corners, groups))
}

/// The least rotation about `o` taking direction `a` to `b`.
fn least_turn(a: &V3, b: &V3, o: &P3) -> Affine {
    let r = match a.cross(b).try_normalize(tol::DEGENERATE) {
        Some(axis) => {
            nalgebra::Rotation3::from_axis_angle(&nalgebra::Unit::new_unchecked(axis), a.angle(b))
                .into_inner()
        }
        None => nalgebra::Matrix3::identity(),
    };
    Affine {
        m: r,
        t: o.coords - r * o.coords,
    }
}

pub(super) fn swap_caps(t: &mut Tagged) {
    for ts in &mut t.tags {
        for x in ts.iter_mut() {
            *x = match *x {
                Origin::StartCap { region } => Origin::EndCap { region },
                Origin::EndCap { region } => Origin::StartCap { region },
                o => o,
            };
        }
    }
}

pub fn sweep_with(k: &mut NativeKernel, profile: &Profile, spec: &SweepSpec) -> Result<OpResult> {
    sweep_with_law(k, profile, spec, &SweepLaw::default())
}

/// [`sweep_with`], the profile twisting and scaling along the path by `law`
/// ([`crate::Kernel::sweep_with_law`]).
pub fn sweep_with_law(
    k: &mut NativeKernel,
    profile: &Profile,
    spec: &SweepSpec,
    law: &SweepLaw,
) -> Result<OpResult> {
    Ok(sweep_law_tagged(k, profile, spec, law, &[], None)?.into_result(k))
}

/// A sweep through sections: the profile becomes each of `sections` (each the profile scaled,
/// turned or moved in its plane) where it lies along the path, blending between them.
pub fn sweep_sections(
    k: &mut NativeKernel,
    profile: &Profile,
    spec: &SweepSpec,
    sections: &[Profile],
) -> Result<OpResult> {
    Ok(sweep_law_tagged(k, profile, spec, &SweepLaw::default(), sections, None)?.into_result(k))
}

/// A sweep whose profile turns to face an auxiliary spine (and passes through `sections`, if
/// any): see [`super::frames::AuxSpine`].
pub fn sweep_auxiliary(
    k: &mut NativeKernel,
    profile: &Profile,
    spec: &SweepSpec,
    sections: &[Profile],
    aux: &[PathCurve],
    curvilinear: bool,
) -> Result<OpResult> {
    let (segs, _) = chain(path_segments(k, aux)?)?;
    Ok(sweep_law_tagged(
        k,
        profile,
        spec,
        &SweepLaw::default(),
        sections,
        Some((segs, curvilinear)),
    )?
    .into_result(k))
}

/// [`sweep_with_law`]'s body with its faces' origins, not yet the kernel's.
pub(crate) fn sweep_law_tagged(
    k: &mut NativeKernel,
    profile: &Profile,
    spec: &SweepSpec,
    law: &SweepLaw,
    sections: &[Profile],
    aux: Option<(Vec<Seg>, bool)>,
) -> Result<Tagged> {
    if !(law.scale > 0.0 && law.scale.is_finite() && law.twist.is_finite()) {
        return Err(KernelError::InvalidParameter(
            "The sweep's scale must be positive".into(),
        ));
    }
    let segs = path_segments(k, &spec.path)?;
    if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
        for (i, g) in segs.iter().enumerate() {
            eprintln!(
                "path {i}: {:?} {:?} -> {:?} ({} long)",
                std::mem::discriminant(&g.c),
                g.start(),
                g.end(),
                g.length()
            );
        }
        eprintln!(
            "profile plane {:?}, {} regions, control {:?}",
            profile.plane,
            profile.regions.len(),
            spec.control
        );
        eprintln!("first path curve {:?}", spec.path.first());
        eprintln!("profile {:?}", profile.regions.first().map(|r| &r.outer));
    }
    let (path, closed) = chain(segs)?;
    let (used, solid) = match spec.body {
        BodyKind::Thin { left, right } => (crate::thin::thin_profile(profile, left, right)?, true),
        BodyKind::Solid => (profile.clone(), true),
        BodyKind::Surface => (profile.clone(), false),
    };
    let regions = profile::regions(&used)?;
    let mut faces = if regions.is_empty() {
        Vec::new()
    } else {
        profile::merge_regions(&regions)?
    };
    let mut plane = profile.plane;
    if !spec.faces.is_empty() {
        if !solid {
            return Err(KernelError::InvalidParameter(
                "Surface sweeps take sketch curves, not faces".into(),
            ));
        }
        if profile.regions.is_empty() {
            // The first face's own plane.
            let info = k
                .faces(spec.faces[0].body)?
                .into_iter()
                .find(|i| i.id == spec.faces[0].face);
            if let Some(pl) = info.and_then(|i| i.plane) {
                plane = pl;
            }
        }
        let p2 = Profile::new(plane, vec![]);
        for f in &spec.faces {
            faces.push(face_as_profile(k, &p2, f)?);
        }
    }
    let chains: Vec<Vec<Piece>> = if solid {
        Vec::new()
    } else {
        let mut out = Vec::new();
        for (i, ch) in used.chains.iter().enumerate() {
            let region = ch.source.unwrap_or((used.regions.len() + i) as u64);
            let mut ps = Vec::new();
            for (ci, c) in ch.curves.iter().enumerate() {
                ps.push(profile::piece_of(
                    c,
                    profile::Src::Curve {
                        region,
                        curve: c.source().unwrap_or(unsourced_curve(0, ci)),
                    },
                )?);
            }
            out.push(profile::chain_loop_open(ps)?);
        }
        out
    };
    if faces.is_empty() && chains.is_empty() {
        return Err(KernelError::InvalidProfile(
            "the profile has nothing to sweep".into(),
        ));
    }
    let center = profile_center(&faces, &chains, &plane);
    let sp = spines(path, closed, &plane, &center);
    if !sections.is_empty() || aux.is_some() {
        if !chains.is_empty()
            || !spec.faces.is_empty()
            || matches!(spec.body, BodyKind::Thin { .. })
        {
            return Err(KernelError::Unsupported(
                "a sweep through sections of curves, faces or a thin wall",
            ));
        }
        let mut secs = Vec::with_capacity(sections.len());
        for p in sections {
            let r = profile::regions(p)?;
            secs.push((profile::merge_regions(&r)?, p.plane));
        }
        let [(spine, false)] = &sp[..] else {
            return Err(KernelError::Unsupported(
                "a sweep through sections or along an auxiliary spine whose profile lies partway along its path",
            ));
        };
        let aux = aux.map(|(segs, c)| super::frames::AuxSpine::new(segs, spine[0].start(), c));
        // (an auxiliary spine sets the frames: no helix's screw)
        let frames = if aux.is_some() {
            Frames::Control(SweepControl::KeepOrientation)
        } else {
            Frames::Control(spec.control)
        };
        let (b, _) = super::frames::sweep_seg_sections(
            &faces,
            &chains,
            plane,
            spine,
            frames,
            solid,
            &secs,
            aux.as_ref(),
        )?;
        return Ok(Tagged::from_built(b));
    }
    if !law.is_identity() {
        // One run of path from the profile, without a corner, swept with the law in its motion
        // (lines and arcs too: their exact motions are rigid).
        let [(spine, false)] = &sp[..] else {
            return Err(KernelError::Unsupported(
                "a sweep that twists or scales along a path the profile lies partway along",
            ));
        };
        if spine
            .windows(2)
            .any(|w| w[0].dir(1.0).dot(&w[1].dir(0.0)) < 1.0 - tol::ANGULAR)
        {
            return Err(KernelError::Unsupported(
                "a sweep that twists or scales round a corner of its path",
            ));
        }
        let (mut b, _) = super::frames::sweep_seg_law(
            &faces,
            &chains,
            plane,
            spine,
            Frames::Control(spec.control),
            solid,
            *law,
        )?;
        if let ([seg], 1.0) = (spine.as_slice(), law.scale)
            && let Curve::Line { o, d } = &seg.c
            && !crate::native::env_flag!("CADRS_NO_TWIST_CYLINDERS")
        {
            exact_cylinders(&mut b.body, *o, d.normalize());
        }
        return Ok(Tagged::from_built(b));
    }
    let join = match spec.corners {
        SweepCorners::Mitre => Join::Mitre,
        SweepCorners::Round => Join::Round,
    };
    // By Onshape's rules a sheet round a sharp corner of its path is joined there as a solid
    // is (the others leave its pieces apart there).
    if !solid
        && tol::rules() == tol::KernelRules::Onshape
        && spec.control == SweepControl::None
        && faces.is_empty()
    {
        let breaks = |a: &Seg, b: &Seg| a.dir(1.0).dot(&b.dir(0.0)) < 1.0 - tol::ANGULAR;
        let cornered = sp.iter().any(|(spine, _)| {
            spine.windows(2).any(|w| breaks(&w[0], &w[1]))
                || (closed
                    && matches!((spine.last(), spine.first()), (Some(a), Some(b)) if breaks(a, b)))
        });
        if cornered && let Some(t) = cornered_sheet(k, profile, spec) {
            return Ok(t);
        }
    }
    sweep_spines(&faces, &chains, plane, sp, spec.control, join, solid)
}

/// The source given to the chord that closes an open chain in [`cornered_sheet`].
const CHORD: u64 = u64::MAX - 0x5eed;

/// A sheet swept round sharp corners of its path: each open chain of the profile closed by a
/// chord sweeps a solid, joined at the corners as [`SweepSpec::corners`] says, and the sheet is
/// that solid's faces the chain's own curves swept (not the chord's, not the end caps). None
/// when a chain is closed or the closed profile doesn't sweep (the chord crosses the chain):
/// the pieces are then left unjoined, as before.
fn cornered_sheet(k: &mut NativeKernel, profile: &Profile, spec: &SweepSpec) -> Option<Tagged> {
    let mut regions = Vec::with_capacity(profile.chains.len());
    for (i, ch) in profile.chains.iter().enumerate() {
        let (a, b) = (ch.curves.first()?.start(), ch.curves.last()?.end());
        if (a - b).norm() < tol::point() {
            return None;
        }
        let mut curves = ch.curves.clone();
        curves.push(Curve2::Line {
            a: b,
            b: a,
            source: Some(CHORD),
        });
        regions.push(Region {
            outer: Loop { curves },
            holes: Vec::new(),
            source: Some(ch.source.unwrap_or((profile.regions.len() + i) as u64)),
        });
    }
    let closed = Profile::new(profile.plane, regions);
    let solid = SweepSpec {
        body: BodyKind::Solid,
        ..spec.clone()
    };
    let t = match sweep_law_tagged(k, &closed, &solid, &SweepLaw::default(), &[], None) {
        Ok(t) => t,
        Err(e) => {
            if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
                eprintln!("sweep: the sheet's corners could not be joined: {e}");
            }
            return None;
        }
    };
    let keep: Vec<usize> = (0..t.body.faces.len())
        .filter(|&f| {
            let tags = &t.tags[f];
            tags.iter()
                .any(|o| matches!(o, Origin::ProfileCurve { .. }))
                && !tags.iter().any(|o| {
                    matches!(
                        o,
                        Origin::ProfileCurve { curve: CHORD, .. }
                            | Origin::StartCap { .. }
                            | Origin::EndCap { .. }
                    )
                })
        })
        .collect();
    if keep.is_empty() {
        return None;
    }
    Some(Tagged {
        body: crate::native::kernel::subset(&t.body, &keep, false),
        tags: keep.iter().map(|&f| t.tags[f].clone()).collect(),
    })
}

/// A piece swept: its run, the plane it starts at, the piece and the plane it ends at.
type FirstPiece = (Vec<Seg>, Plane, crate::native::build::Built, Plane);

/// The rigid motion taking plane `a` (its origin and axes) to plane `b`, when it also takes each
/// of segments `sa` onto the matching one of `sb` (their ends and middles within a hundredth of
/// a micron per millimetre): then a piece swept along `sa` from `a`, so moved, is the piece
/// along `sb` from `b`.
fn congruent(sa: &[Seg], a: &Plane, sb: &[Seg], b: &Plane) -> Option<Affine> {
    if sa.len() != sb.len() {
        return None;
    }
    let axes = |p: &Plane| {
        let (x, n) = (p.x_dir.into_inner(), p.normal.into_inner());
        nalgebra::Matrix3::from_columns(&[x, n.cross(&x), n])
    };
    let m = axes(b) * axes(a).transpose();
    let t = b.origin.coords - m * a.origin.coords;
    let map = Affine { m, t };
    let at = |g: &Seg, s: f64| {
        let (t0, t1) = if g.rev { (g.t1, g.t0) } else { (g.t0, g.t1) };
        g.c.point(t0 + (t1 - t0) * s)
    };
    let fits = sa.iter().zip(sb).all(|(g, h)| {
        [0.0, 0.5, 1.0].iter().all(|&s| {
            let (p, q) = (at(g, s), at(h, s));
            (map.point(&p) - q).norm() <= 1e-8 * (1.0 + q.coords.norm())
        })
    });
    fits.then_some(map)
}

/// Plane `p` moved by the rigid motion `m`.
fn moved_plane(p: &Plane, m: &Affine) -> Plane {
    Plane {
        origin: m.point(&p.origin),
        x_dir: nalgebra::Unit::new_normalize(m.m * p.x_dir.into_inner()),
        normal: nalgebra::Unit::new_normalize(m.m * p.normal.into_inner()),
    }
}

/// Sweeps the profile (`faces` and `chains` in `plane` coordinates) along each spine (with
/// whether it runs backwards, from [`spines`]) and joins the pieces: the caps at the joints are
/// glued away (pieces that meet anywhere else, a two-way sweep's halves, are united); sheets are
/// kept side by side.
pub(crate) fn sweep_spines(
    faces: &[MergedFace],
    chains: &[Vec<Piece>],
    plane: Plane,
    sp: Vec<(Vec<Seg>, bool)>,
    frames: impl Into<Frames>,
    join: Join,
    solid: bool,
) -> Result<Tagged> {
    let frames = frames.into();
    let prof = crate::native::env_flag!("CADRS_PROFILE");
    let t0 = web_time::Instant::now();
    let path_len: usize = sp.iter().map(|s| s.0.len()).sum();
    let mut pieces: Vec<Tagged> = Vec::new();
    if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
        for (spine, backward) in &sp {
            eprintln!(
                "spine of {} segments, backward {backward}, from {:?}",
                spine.len(),
                spine[0].start()
            );
        }
    }
    // A backward spine's pieces go first, last piece first: each then ends (its caps swapped)
    // where the next starts, so the joints glue.
    let mut backs: Vec<Tagged> = Vec::new();
    let mut back_corners: Vec<Option<Corner>> = Vec::new();
    let mut corners: Vec<Option<Corner>> = Vec::new();
    // The path's faces so far (one per line or arc, per tangent run of other curves).
    let mut next_group = 0;
    for (spine, backward) in sp {
        let (mut these, mut at, groups) = sweep_spine(
            faces,
            chains,
            plane,
            &spine,
            frames,
            join,
            solid,
            &mut next_group,
        )?;
        for (p, g) in these.iter_mut().zip(&groups) {
            p.tags.iter_mut().for_each(|t| {
                if t.iter().any(|o| matches!(o, Origin::ProfileCurve { .. })) {
                    t.push(Origin::PathSegment { segment: *g });
                }
            });
        }
        if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
            for t in &these {
                eprintln!(
                    "piece: volume {} faces {} solids {} check {:?}",
                    crate::native::mass::body_volume(&t.body),
                    t.body.faces.len(),
                    t.body.solids.len(),
                    t.body.check()
                );
                for (fi, f) in t.body.faces.iter().enumerate() {
                    let q = crate::native::mass::face_integrals(&t.body, f, &V3::zeros());
                    let pcs: Vec<String> = f
                        .loops
                        .iter()
                        .flatten()
                        .map(|c| match &c.pc {
                            Curve::Line { d, .. } => format!("L({:.2e},{:.2e})", d.x, d.y),
                            Curve::Nurbs(n) => format!("N{}", n.cps.len()),
                            _ => "?".into(),
                        })
                        .collect();
                    eprintln!(
                        "   face {fi} {:?} area {} vol-term {} pcs {pcs:?}",
                        f.surf.kind(),
                        q[0],
                        q[4]
                    );
                }
            }
        }
        if backward {
            these.iter_mut().for_each(swap_caps);
            these.reverse();
            these.append(&mut backs);
            backs = these;
            // In forward order the corner before piece j is the one after it as swept.
            let n = at.len();
            let mut fwd: Vec<Option<Corner>> = (0..n)
                .map(|j| {
                    if j == 0 {
                        None
                    } else {
                        at[n - j].map(|c| c.reversed())
                    }
                })
                .collect();
            fwd.append(&mut back_corners);
            back_corners = fwd;
            continue;
        }
        pieces.extend(these);
        corners.append(&mut at);
    }
    backs.append(&mut pieces);
    let mut pieces = backs;
    if let Some(first) = corners.first_mut() {
        // The forward pieces start where the backward ones end: at the profile.
        *first = None;
    }
    back_corners.append(&mut corners);
    let mut corners = back_corners;
    if prof {
        eprintln!(
            "sweep: {} pieces swept in {:?} (path {} segments)",
            pieces.len(),
            t0.elapsed(),
            path_len
        );
    }
    let t1 = web_time::Instant::now();
    // Join the pieces: the caps at the joints are glued away (pieces that meet anywhere else,
    // a two-way sweep's halves, are united).
    if pieces.is_empty() {
        return Err(KernelError::InvalidParameter("Select a sweep path".into()));
    }
    // A path of one face: its sides are named as before, by their profile curves alone.
    if next_group <= 1 {
        for p in &mut pieces {
            for t in &mut p.tags {
                t.retain(|o| !matches!(o, Origin::PathSegment { .. }));
            }
        }
    }
    let mut acc = pieces.remove(0);
    corners.remove(0);
    for (p, corner) in pieces.into_iter().zip(corners) {
        acc = if let (true, Some(c)) = (solid, corner) {
            super::corner::join(faces, chains, &acc, &p, &c, join)?
        } else if solid {
            match glue(&acc, &p) {
                Some(g) => g,
                None => {
                    if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
                        eprintln!("join: glue failed, united");
                    }
                    crate::native::features::tagged_union(&acc, &p)?
                }
            }
        } else {
            compound(acc, p)
        };
        if crate::native::env_flag!("CADRS_SWEEP_DEBUG") {
            eprintln!(
                "join: volume {} faces {}",
                crate::native::mass::body_volume(&acc.body),
                acc.body.faces.len()
            );
        }
    }
    // A closed path: the last piece's end cap meets the first piece's start cap.
    if solid && let Some(g) = glue_self(&acc) {
        acc = g;
    }
    if prof {
        eprintln!("sweep: joined in {:?}", t1.elapsed());
    }
    Ok(acc)
}

/// Faces of `t` that are caps (`end`: end caps, else start caps), with their area centroids.
fn caps(t: &Tagged, end: bool) -> Vec<(usize, P3, f64)> {
    (0..t.body.faces.len())
        .filter(|&f| {
            t.tags[f].iter().any(|o| {
                if end {
                    matches!(o, Origin::EndCap { .. })
                } else {
                    matches!(o, Origin::StartCap { .. })
                }
            })
        })
        .map(|f| {
            let (a, c) = crate::native::mass::face_area(&t.body, f);
            (f, c, a)
        })
        .collect()
}

/// Glues `b` onto `a` where an end cap of `a` and a start cap of `b` coincide: both caps go,
/// their edges become one.
pub(crate) fn glue(a: &Tagged, b: &Tagged) -> Option<Tagged> {
    let ea = caps(a, true);
    let sb = caps(b, false);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (fa, ca, aa) in &ea {
        for (fb, cb, ab) in &sb {
            if (ca - cb).norm() < tol::point() && (aa - ab).abs() < tol::REL_POINT * (1.0 + aa) {
                pairs.push((*fa, *fb));
            }
        }
    }
    if pairs.is_empty() {
        return None;
    }
    let mut body = a.body.clone();
    let (vo, eo, fo) = body.append(&b.body);
    let _ = vo;
    let drop: Vec<usize> = pairs.iter().flat_map(|&(fa, fb)| [fa, fb + fo]).collect();
    // Identify b's cap edges with a's.
    let mut emap: std::collections::HashMap<usize, (usize, bool)> = Default::default();
    let mut vmap: std::collections::HashMap<usize, usize> = Default::default();
    for &(fa, fb) in &pairs {
        let ea_list: Vec<usize> = body.faces[fa]
            .loops
            .iter()
            .flatten()
            .map(|c| c.edge)
            .collect();
        for c in body.faces[fb + fo].loops.iter().flatten() {
            let e = &body.edges[c.edge];
            let m = e.point(e.mid_t());
            let found = ea_list.iter().copied().find(|&x| {
                let o = &body.edges[x];
                let om = o.point(o.mid_t());
                (om - m).norm() < tol::point()
                    && ((body.verts[o.v[0]].p - body.verts[e.v[0]].p).norm() < tol::point()
                        || (body.verts[o.v[0]].p - body.verts[e.v[1]].p).norm() < tol::point())
            });
            let x = found?;
            let o = &body.edges[x];
            let same = (body.verts[o.v[0]].p - body.verts[e.v[0]].p).norm() < tol::point()
                && (o.v[0] != o.v[1]
                    || o.curve.tangent(o.mid_t()).dot(&e.curve.tangent(e.mid_t())) > 0.0);
            emap.insert(c.edge, (x, same));
            for k in 0..2 {
                let ov = if same { o.v[k] } else { o.v[1 - k] };
                vmap.insert(e.v[k], ov);
            }
        }
    }
    let _ = eo;
    // Repoint b's faces (re-parametrizing the p-curves onto a's edges).
    let nf = body.faces.len();
    for fi in fo..nf {
        if drop.contains(&fi) {
            continue;
        }
        let surf = body.faces[fi].surf.clone();
        for li in 0..body.faces[fi].loops.len() {
            for ci in 0..body.faces[fi].loops[li].len() {
                let c = body.faces[fi].loops[li][ci].clone();
                if let Some(&(x, same)) = emap.get(&c.edge) {
                    let old = body.edges[c.edge].clone();
                    let new = body.edges[x].clone();
                    let fwd = if same { c.fwd } else { !c.fwd };
                    // Keep the p-curve's chart: align its start with the old coedge's start.
                    let (ot0, _) = crate::native::topo::co_range(&old, c.fwd);
                    let sp = c.pc.point(ot0);
                    let mut pc = transfer_pcurve(&old, &c.pc, &new).unwrap_or_else(|| {
                        crate::native::pcurve::pcurve(&surf, &new.curve, new.t[0], new.t[1], None)
                    });
                    let (nt0, _) = crate::native::topo::co_range(&new, fwd);
                    let q = pc.point(nt0);
                    let du = if surf.u_periodic() {
                        ((sp.x - q.x) / TAU).round() * TAU
                    } else {
                        0.0
                    };
                    let dv = if surf.v_periodic() {
                        ((sp.y - q.y) / TAU).round() * TAU
                    } else {
                        0.0
                    };
                    if du != 0.0 || dv != 0.0 {
                        pc = pc.transformed(&Affine::translation(V3::new(du, dv, 0.0)));
                    }
                    body.faces[fi].loops[li][ci] = crate::native::topo::Coedge { edge: x, fwd, pc };
                }
            }
        }
    }
    // Merge the vertices of b's other edges.
    for e in body.edges.iter_mut() {
        for ev in e.v.iter_mut() {
            if let Some(&v) = vmap.get(ev) {
                *ev = v;
            }
        }
    }
    let mut tags: Vec<Vec<Origin>> = a.tags.clone();
    tags.extend(b.tags.iter().cloned());
    let keep: Vec<usize> = (0..nf).filter(|f| !drop.contains(f)).collect();
    body.faces = keep.iter().map(|&f| body.faces[f].clone()).collect();
    let tags = keep.iter().map(|&f| tags[f].clone()).collect();
    crate::native::unify::compact(&mut body);
    crate::native::boolean::assemble_shells(&mut body).ok()?;
    if body.solids.len() != 1 {
        return None;
    }
    Some(Tagged { body, tags })
}

/// A closed sweep: glues its own end cap to its start cap.
pub(crate) fn glue_self(t: &Tagged) -> Option<Tagged> {
    let e = caps(t, true);
    let s = caps(t, false);
    for (fe, ce, ae) in &e {
        for (fs, cs, as_) in &s {
            if (ce - cs).norm() < tol::point() && (ae - as_).abs() < tol::REL_POINT * (1.0 + ae) {
                // A body without the two caps, their edges identified.
                return glue_within(t, *fe, *fs);
            }
        }
    }
    None
}

/// Removes two coincident faces of one body and identifies their edges.
fn glue_within(t: &Tagged, fa: usize, fb: usize) -> Option<Tagged> {
    let mut body = t.body.clone();
    let ea_list: Vec<usize> = body.faces[fa]
        .loops
        .iter()
        .flatten()
        .map(|c| c.edge)
        .collect();
    let mut emap: std::collections::HashMap<usize, (usize, bool)> = Default::default();
    let mut vmap: std::collections::HashMap<usize, usize> = Default::default();
    for c in body.faces[fb].loops.iter().flatten() {
        let e = &body.edges[c.edge];
        let m = e.point(e.mid_t());
        let x = ea_list.iter().copied().find(|&x| {
            let o = &body.edges[x];
            (o.point(o.mid_t()) - m).norm() < tol::point()
        })?;
        let o = &body.edges[x];
        let same = (body.verts[o.v[0]].p - body.verts[e.v[0]].p).norm() < tol::point()
            && (o.v[0] != o.v[1]
                || o.curve.tangent(o.mid_t()).dot(&e.curve.tangent(e.mid_t())) > 0.0);
        emap.insert(c.edge, (x, same));
        for k in 0..2 {
            vmap.insert(e.v[k], if same { o.v[k] } else { o.v[1 - k] });
        }
    }
    let nf = body.faces.len();
    for fi in 0..nf {
        if fi == fa || fi == fb {
            continue;
        }
        let surf = body.faces[fi].surf.clone();
        for li in 0..body.faces[fi].loops.len() {
            for ci in 0..body.faces[fi].loops[li].len() {
                let c = body.faces[fi].loops[li][ci].clone();
                if let Some(&(x, same)) = emap.get(&c.edge) {
                    if x == c.edge {
                        continue;
                    }
                    let old = body.edges[c.edge].clone();
                    let new = body.edges[x].clone();
                    let fwd = if same { c.fwd } else { !c.fwd };
                    let (ot0, _) = crate::native::topo::co_range(&old, c.fwd);
                    let sp = c.pc.point(ot0);
                    let mut pc = transfer_pcurve(&old, &c.pc, &new).unwrap_or_else(|| {
                        crate::native::pcurve::pcurve(&surf, &new.curve, new.t[0], new.t[1], None)
                    });
                    let (nt0, _) = crate::native::topo::co_range(&new, fwd);
                    let q = pc.point(nt0);
                    let du = if surf.u_periodic() {
                        ((sp.x - q.x) / TAU).round() * TAU
                    } else {
                        0.0
                    };
                    let dv = if surf.v_periodic() {
                        ((sp.y - q.y) / TAU).round() * TAU
                    } else {
                        0.0
                    };
                    if du != 0.0 || dv != 0.0 {
                        pc = pc.transformed(&Affine::translation(V3::new(du, dv, 0.0)));
                    }
                    body.faces[fi].loops[li][ci] = crate::native::topo::Coedge { edge: x, fwd, pc };
                }
            }
        }
    }
    for e in body.edges.iter_mut() {
        for ev in e.v.iter_mut() {
            if let Some(&v) = vmap.get(ev) {
                *ev = v;
            }
        }
    }
    let keep: Vec<usize> = (0..nf).filter(|&f| f != fa && f != fb).collect();
    body.faces = keep.iter().map(|&f| body.faces[f].clone()).collect();
    let tags = keep.iter().map(|&f| t.tags[f].clone()).collect();
    crate::native::unify::compact(&mut body);
    crate::native::boolean::assemble_shells(&mut body).ok()?;
    if body.solids.len() != 1 {
        return None;
    }
    Some(Tagged { body, tags })
}

/// The p-curve of `new` (an edge on the same curve as `old`, its parameter an affine function
/// of old's) from old's p-curve: no re-fit (a re-fit on a closed B-spline face can land on the
/// wrong side of its seam).
fn transfer_pcurve(
    old: &crate::native::topo::Edge,
    pc: &Curve,
    new: &crate::native::topo::Edge,
) -> Option<Curve> {
    let at = |f: f64| new.t[0] + (new.t[1] - new.t[0]) * f;
    let (t1, t2) = (at(0.25), at(0.75));
    let u1 = old.curve.closest(&new.point(t1), old.t[0], old.t[1]);
    let u2 = old.curve.closest(&new.point(t2), old.t[0], old.t[1]);
    let a = (u2 - u1) / (t2 - t1);
    let b = u1 - a * t1;
    if !(a.abs() > tol::DEGENERATE) {
        return None;
    }
    for f in [0.0, 0.125, 0.5, 0.875, 1.0] {
        let t = at(f);
        if (old.point(a * t + b) - new.point(t)).norm() > tol::ROUNDOFF {
            return None;
        }
    }
    match pc {
        Curve::Line { o, d } => Some(Curve::Line {
            o: o + d * b,
            d: d * a,
        }),
        Curve::Nurbs(n) => {
            let (r0, r1) = n.range();
            if a > 0.0 {
                Some(Curve::Nurbs(std::sync::Arc::new(
                    n.reparam((r0 - b) / a, (r1 - b) / a),
                )))
            } else {
                // orig(a t + b) = rev(r0 + r1 − a t − b): rev at a' t + b', a' = −a > 0.
                let (a2, b2) = (-a, r0 + r1 - b);
                let rev = n.reversed();
                Some(Curve::Nurbs(std::sync::Arc::new(
                    rev.reparam((r0 - b2) / a2, (r1 - b2) / a2),
                )))
            }
        }
        _ => None,
    }
}

fn compound(mut a: Tagged, b: Tagged) -> Tagged {
    a.body.append(&b.body);
    a.tags.extend(b.tags);
    a
}

/// The faces of a sweep along the line through `o` along the unit `axis` (twisted, not scaled)
/// that lie on a cylinder about that line, as a profile's arc centred on it sweeps: given that
/// cylinder, their p-curves projected onto it (their edges lie on it already). A knurl's inner
/// faces then meet the sleeve they stand on as the same surface.
fn exact_cylinders(b: &mut crate::native::topo::Body, o: P3, axis: V3) {
    use crate::native::surface::Surface;
    let tol = crate::native::tol::point();
    for fi in 0..b.faces.len() {
        let s = b.faces[fi].surf.clone();
        if !matches!(s, Surface::Nurbs(_)) {
            continue;
        }
        let ((u0, u1), (v0, v1)) = s.param_box();
        let mut pts = Vec::new();
        for i in 0..=6 {
            for j in 0..=6 {
                let (u, v) = (
                    u0 + (u1 - u0) * i as f64 / 6.0,
                    v0 + (v1 - v0) * j as f64 / 6.0,
                );
                pts.push((u, v, s.eval(u, v)));
            }
        }
        let radial = |p: &P3| {
            let w = p - o;
            w - axis * w.dot(&axis)
        };
        let r = radial(&pts[0].2).norm();
        if !(r > 1e-6)
            || pts
                .iter()
                .any(|(_, _, p)| (radial(p).norm() - r).abs() > tol)
        {
            continue;
        }
        // (The edges too, all along.)
        let on = b.faces[fi].loops.iter().flatten().all(|c| {
            let e = &b.edges[c.edge];
            (0..=8).all(|k| {
                let p = e.point(e.t[0] + (e.t[1] - e.t[0]) * k as f64 / 8.0);
                (radial(&p).norm() - r).abs() <= tol.max(e.tol)
            })
        });
        if !on {
            continue;
        }
        let x = radial(&pts[0].2).normalize();
        let cyl = Surface::Cylinder {
            f: Frame {
                o,
                x,
                y: axis.cross(&x),
                z: axis,
            },
            r,
        };
        // The face's side: the old normal's against the cylinder's at a point.
        let (u, v, p) = pts[24];
        let (cu, cv) = cyl.project(&p, None);
        let flip = s.normal(u, v).dot(&cyl.normal(cu, cv)) < 0.0;
        let mut loops = b.faces[fi].loops.clone();
        let mut ok = true;
        for l in loops.iter_mut() {
            let mut at: Option<P2> = None;
            for c in l.iter_mut() {
                let e = &b.edges[c.edge];
                let pc = crate::native::pcurve::pcurve(&cyl, &e.curve, e.t[0], e.t[1], None);
                // (Continuous round the loop: each p-curve a whole turn over where it must be.)
                let (t0, t1) = crate::native::topo::co_range(e, c.fwd);
                let start = pc.point(t0);
                let du = at.map_or(0.0, |a| ((a.x - start.x) / TAU).round() * TAU);
                let pc = if du == 0.0 {
                    pc
                } else {
                    pc.transformed(&Affine::translation(V3::new(du, 0.0, 0.0)))
                };
                let end = pc.point(t1);
                at = Some(P2::new(end.x, end.y));
                c.pc = pc;
            }
            // The loop closes in (u, v).
            if let (Some(a), Some(c)) = (at, l.first()) {
                let e = &b.edges[c.edge];
                let (t0, _) = crate::native::topo::co_range(e, c.fwd);
                let q = c.pc.point(t0);
                ok &= (a.x - q.x).abs() < 1e-6 && (a.y - q.y).abs() < 1e-6;
            }
        }
        if !ok {
            continue;
        }
        b.faces[fi].surf = cyl;
        b.faces[fi].loops = loops;
        if flip {
            b.faces[fi].sense = !b.faces[fi].sense;
        }
    }
}
