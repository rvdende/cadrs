//! Sketch patterns (#346): copies of seed curves in a row, a grid, or round a centre, kept
//! where the pattern puts them.
//!
//! A [`SketchPattern`] keeps its seed curves, its parameters ([`PatternKind`]) and its copies
//! ([`PatternCopy`]): ordinary curves of the sketch (regions, extrudes and dimensions see them
//! like any other), each of whose points is held by a hidden [`ConstraintOf::PatternCopy`]
//! where the pattern's transform puts the seed's point:
//!
//! - **Linear**: the seed point moved `i` spacings along the first direction and `j` along the
//!   second. A direction is a line of the sketch (a used part edge too) or a sketch axis, from
//!   its first point to its second; its spacing and count are the pattern's.
//! - **Circular**: the seed point turned about the centre point by `i` steps.
//!
//! So editing the seed (dragging it, its dimensions and constraints) moves every copy, and the
//! direction line or the centre point can be dimensioned like any other geometry. Changing a
//! count makes the copies again ([`set_pattern`]); deleting a seed takes its copies with it,
//! and deleting the pattern ([`remove_pattern`]) keeps or deletes them.

use serde::{Deserialize, Serialize};

use crate::constraint::{ConstraintOf, CurveRef, PointRef};
use crate::{CurveId, CurveKind, PatternId, PointId, Sketch, Vec2};

/// One direction of a linear pattern.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PatternDirection {
    /// The line (or sketch axis) the copies step along, from its first point to its second.
    pub axis: CurveRef,
    /// How many, the seed included.
    pub count: u32,
    /// The distance between neighbours (mm).
    pub spacing: f64,
    /// Step against the line's direction.
    #[serde(default)]
    pub flip: bool,
}

/// What a pattern does.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PatternKind {
    /// Copies along one direction, or a grid along two.
    Linear {
        first: PatternDirection,
        second: Option<PatternDirection>,
        /// The copies spread to both sides of the seed (the seed in the middle).
        #[serde(default)]
        centered: bool,
    },
    /// Copies round a centre.
    Circular {
        center: PointRef,
        /// How many, the seed included.
        count: u32,
        /// Degrees: the whole span the copies spread over (equal spacing; 360 a full turn,
        /// the last copy then one step short of the seed), or the angle between neighbours.
        angle: f64,
        /// `angle` is the whole span (else the step between neighbours).
        #[serde(default = "yes")]
        equal_spacing: bool,
        /// Turn clockwise.
        #[serde(default)]
        flip: bool,
    },
}

fn yes() -> bool {
    true
}

impl PatternKind {
    /// Where the copies are: their slots (`i`, `j`), the seed's (0, 0) left out.
    pub fn slots(&self) -> Vec<(i32, i32)> {
        match *self {
            PatternKind::Linear {
                first,
                second,
                centered,
            } => {
                let range = |n: u32| -> Vec<i32> {
                    let n = n.max(1) as i32;
                    let lo = if centered { -((n - 1) / 2) } else { 0 };
                    (lo..lo + n).collect()
                };
                let js = second.map_or(vec![0], |d| range(d.count));
                let mut out = Vec::new();
                for &j in &js {
                    for i in range(first.count) {
                        if (i, j) != (0, 0) {
                            out.push((i, j));
                        }
                    }
                }
                out
            }
            PatternKind::Circular { count, .. } => {
                (1..count.max(1) as i32).map(|i| (i, 0)).collect()
            }
        }
    }

    /// A circular pattern's step between neighbours (radians, signed: anticlockwise positive).
    pub fn step(&self) -> f64 {
        match *self {
            PatternKind::Circular {
                count,
                angle,
                equal_spacing,
                flip,
                ..
            } => {
                let n = count.max(1) as f64;
                let full = (angle.abs() - 360.0).abs() < 1e-9;
                let step = if !equal_spacing {
                    angle
                } else if full {
                    angle / n
                } else if n > 1.0 {
                    angle / (n - 1.0)
                } else {
                    0.0
                };
                step.to_radians() * if flip { -1.0 } else { 1.0 }
            }
            PatternKind::Linear { .. } => 0.0,
        }
    }

    /// The directions' signed spacings: the offset of slot (i, j) is `i · first + j · second`
    /// along the unit directions.
    pub fn spacings(&self) -> (f64, f64) {
        match *self {
            PatternKind::Linear { first, second, .. } => {
                let s = |d: PatternDirection| d.spacing * if d.flip { -1.0 } else { 1.0 };
                (s(first), second.map_or(0.0, s))
            }
            PatternKind::Circular { .. } => (0.0, 0.0),
        }
    }

    /// The lines and the centre point it depends on.
    pub fn references(&self) -> (Vec<CurveRef>, Option<PointRef>) {
        match *self {
            PatternKind::Linear { first, second, .. } => {
                let mut v = vec![first.axis];
                if let Some(d) = second {
                    v.push(d.axis);
                }
                (v, None)
            }
            PatternKind::Circular { center, .. } => (Vec::new(), Some(center)),
        }
    }
}

/// Which copy a point belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PatternSlot {
    pub pattern: PatternId,
    pub i: i32,
    pub j: i32,
}

/// One copy of the seed: its slot, and the copy of each seed curve and point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatternCopy {
    pub i: i32,
    pub j: i32,
    /// (seed curve, its copy).
    pub curves: Vec<(CurveId, CurveId)>,
    /// (seed point, its copy).
    pub points: Vec<(PointId, PointId)>,
}

/// A sketch pattern: see the module docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchPattern {
    pub seeds: Vec<CurveId>,
    pub kind: PatternKind,
    pub copies: Vec<PatternCopy>,
}

impl SketchPattern {
    /// Every copy curve.
    pub fn copy_curves(&self) -> impl Iterator<Item = CurveId> + '_ {
        self.copies
            .iter()
            .flat_map(|c| c.curves.iter().map(|x| x.1))
    }
}

/// Where slot (i, j) of `kind` puts a seed point at `p`, the sketch as it is now.
pub fn place(s: &Sketch, kind: &PatternKind, i: i32, j: i32, p: Vec2) -> Option<Vec2> {
    match *kind {
        PatternKind::Linear { first, second, .. } => {
            let (s1, s2) = kind.spacings();
            let u1 = unit(s, first.axis)?;
            let u2 = match second {
                Some(d) => unit(s, d.axis)?,
                None => Vec2::new(0.0, 0.0),
            };
            Some(p + u1 * (i as f64 * s1) + u2 * (j as f64 * s2))
        }
        PatternKind::Circular { center, .. } => {
            let c = match center {
                PointRef::Origin => Vec2::new(0.0, 0.0),
                PointRef::Point(id) => s.points.get(id)?.pos,
            };
            let a = kind.step() * i as f64;
            let (sn, cs) = a.sin_cos();
            let d = p - c;
            Some(c + Vec2::new(d.x * cs - d.y * sn, d.x * sn + d.y * cs))
        }
    }
}

/// The unit direction of a line or sketch axis, first point to second.
pub fn unit(s: &Sketch, c: CurveRef) -> Option<Vec2> {
    let (a, b) = crate::dimension::line_ends(s, c)?;
    let d = b - a;
    let l = d.length();
    (l > 1e-12).then(|| d * (1.0 / l))
}

/// Checks a pattern's parameters against the sketch.
fn check(s: &Sketch, seeds: &[CurveId], kind: &PatternKind) -> Result<(), String> {
    if seeds.is_empty() {
        return Err("select the curves to pattern".into());
    }
    if let Some(c) = seeds.iter().find(|c| !s.curves.contains_key(**c)) {
        return Err(format!("curve {c:?} is not in the sketch"));
    }
    match *kind {
        PatternKind::Linear { first, second, .. } => {
            for d in std::iter::once(first).chain(second) {
                if unit(s, d.axis).is_none() {
                    return Err("a pattern direction must be a line".into());
                }
                if let CurveRef::Curve(c) = d.axis
                    && seeds.contains(&c)
                {
                    return Err("a pattern direction can't be one of the curves it copies".into());
                }
                if d.count == 0 || d.count > 1000 {
                    return Err("a pattern's count is between 1 and 1000".into());
                }
                if !d.spacing.is_finite() || d.spacing.abs() < 1e-9 {
                    return Err("a pattern's spacing must not be zero".into());
                }
            }
            if let Some(d) = second
                && let (Some(u), Some(v)) = (unit(s, first.axis), unit(s, d.axis))
                && (u.x * v.y - u.y * v.x).abs() < 1e-9
            {
                return Err("a pattern's two directions must not be parallel".into());
            }
        }
        PatternKind::Circular {
            center,
            count,
            angle,
            ..
        } => {
            if let PointRef::Point(p) = center
                && !s.points.contains_key(p)
            {
                return Err("the pattern's centre is not in the sketch".into());
            }
            if count == 0 || count > 1000 {
                return Err("a pattern's count is between 1 and 1000".into());
            }
            if !angle.is_finite() || angle.abs() < 1e-9 {
                return Err("a pattern's angle must not be zero".into());
            }
        }
    }
    Ok(())
}

/// Adds a pattern of `seeds` (curves of the sketch) and its copies. Returns its id.
pub fn add_pattern(
    s: &mut Sketch,
    seeds: &[CurveId],
    kind: PatternKind,
) -> Result<PatternId, String> {
    let mut seeds: Vec<CurveId> = seeds.to_vec();
    seeds.dedup();
    // A copy can't be a seed of another pattern of the same curves.
    if seeds.iter().any(|c| copy_of(s, *c).is_some()) {
        return Err("a pattern's copies can't be patterned again; pattern the seed".into());
    }
    check(s, &seeds, &kind)?;
    let id = s.patterns.insert(SketchPattern {
        seeds,
        kind,
        copies: Vec::new(),
    });
    make_copies(s, id);
    Ok(id)
}

/// Changes pattern `id`'s parameters (and seeds, if given): its copies are made again.
pub fn set_pattern(
    s: &mut Sketch,
    id: PatternId,
    kind: PatternKind,
    seeds: Option<&[CurveId]>,
) -> Result<(), String> {
    let p = s.patterns.get(id).ok_or("the pattern is gone")?;
    let seeds = seeds.map_or_else(|| p.seeds.clone(), <[CurveId]>::to_vec);
    check(s, &seeds, &kind)?;
    remove_copies(s, id);
    if let Some(p) = s.patterns.get_mut(id) {
        p.kind = kind;
        p.seeds = seeds;
    }
    make_copies(s, id);
    Ok(())
}

/// Removes pattern `id`; its copies are deleted, or kept as free curves (`keep_copies`).
pub fn remove_pattern(s: &mut Sketch, id: PatternId, keep_copies: bool) {
    if keep_copies {
        // The copies come free: their hidden ties to the seeds go (the radius ties too).
        let pairs: Vec<(CurveId, CurveId)> = s
            .patterns
            .get(id)
            .map(|p| {
                p.copies
                    .iter()
                    .flat_map(|c| c.curves.iter().copied())
                    .collect()
            })
            .unwrap_or_default();
        let quiet = s.quiet.constraints.clone();
        s.constraints.retain(|k, c| match *c {
            ConstraintOf::PatternCopy(_, _, slot) => slot.pattern != id,
            ConstraintOf::Equal(CurveRef::Curve(a), CurveRef::Curve(b)) if quiet.contains(&k) => {
                !pairs
                    .iter()
                    .any(|&(x, y)| (x, y) == (a, b) || (x, y) == (b, a))
            }
            _ => true,
        });
        s.patterns.remove(id);
    } else {
        remove_copies(s, id);
        s.patterns.remove(id);
    }
}

/// The pattern curve `c` is a copy of, if it is one.
pub fn copy_of(s: &Sketch, c: CurveId) -> Option<PatternId> {
    s.patterns
        .iter()
        .find(|(_, p)| p.copy_curves().any(|x| x == c))
        .map(|(k, _)| k)
}

/// The pattern curve `c` is a seed of, if it is one.
pub fn seed_of(s: &Sketch, c: CurveId) -> Option<PatternId> {
    s.patterns
        .iter()
        .find(|(_, p)| p.seeds.contains(&c))
        .map(|(k, _)| k)
}

/// The pattern curve `c` belongs to (seed or copy).
pub fn pattern_of(s: &Sketch, c: CurveId) -> Option<PatternId> {
    seed_of(s, c).or_else(|| copy_of(s, c))
}

fn remove_copies(s: &mut Sketch, id: PatternId) {
    let Some(p) = s.patterns.get_mut(id) else {
        return;
    };
    let copies = std::mem::take(&mut p.copies);
    s.constraints
        .retain(|_, c| !matches!(c, ConstraintOf::PatternCopy(_, _, slot) if slot.pattern == id));
    for copy in copies {
        for (_, c) in copy.curves {
            s.remove_curve(c);
        }
        for (_, p) in copy.points {
            if s.points.contains_key(p) && !s.point_in_use(p) {
                s.remove_point(p);
            }
        }
    }
}

/// Makes pattern `id`'s copies where its parameters put them.
fn make_copies(s: &mut Sketch, id: PatternId) {
    let Some(p) = s.patterns.get(id).cloned() else {
        return;
    };
    // The seeds' points, each once (corners shared by two seed curves stay shared in a copy).
    let mut seed_points: Vec<PointId> = Vec::new();
    for &c in &p.seeds {
        for q in s.curve_points(c) {
            if !seed_points.contains(&q) {
                seed_points.push(q);
            }
        }
    }
    let mut copies = Vec::new();
    for (i, j) in p.kind.slots() {
        let mut points = Vec::new();
        for &q in &seed_points {
            let Some(at) = place(s, &p.kind, i, j, s.pos(q)) else {
                continue;
            };
            points.push((q, s.points.insert(crate::Point { pos: at })));
        }
        let map = |q: PointId| points.iter().find(|x| x.0 == q).map_or(q, |x| x.1);
        let mut curves = Vec::new();
        for &c in &p.seeds {
            let Some(curve) = s.curves.get(c).copied() else {
                continue;
            };
            let kind = curve.kind.map_points(map);
            let copy = s.curves.insert(crate::Curve {
                kind,
                construction: curve.construction,
            });
            if let CurveKind::Spline { .. } = curve.kind
                && let Some(mut d) = s.splines.get(c).cloned()
            {
                d.points = d.points.iter().map(|q| map(*q)).collect();
                // Turned with the copy.
                let turn = match p.kind {
                    PatternKind::Circular { .. } => p.kind.step() * i as f64,
                    PatternKind::Linear { .. } => 0.0,
                };
                let (sn, cs) = turn.sin_cos();
                let rot = |v: Vec2| Vec2::new(v.x * cs - v.y * sn, v.x * sn + v.y * cs);
                d.start_tangent = d.start_tangent.map(rot);
                d.end_tangent = d.end_tangent.map(rot);
                s.splines.insert(copy, d);
            }
            // A circle's radius (an ellipse's minor radius) is the seed's.
            if curve.kind.scalar().is_some() {
                s.add_quiet_constraint(ConstraintOf::Equal(
                    CurveRef::Curve(c),
                    CurveRef::Curve(copy),
                ));
            }
            curves.push((c, copy));
        }
        let slot = PatternSlot { pattern: id, i, j };
        for &(seed, copy) in &points {
            let k = s.constraints.insert(ConstraintOf::PatternCopy(
                PointRef::Point(copy),
                PointRef::Point(seed),
                slot,
            ));
            s.quiet.constraints.insert(k);
        }
        copies.push(PatternCopy {
            i,
            j,
            curves,
            points,
        });
    }
    if let Some(p) = s.patterns.get_mut(id) {
        p.copies = copies;
    }
}

/// Keeps the patterns whole after curves were removed: a removed seed takes its copies with
/// it, a pattern without seeds goes, and one whose direction line or centre is gone keeps its
/// copies as free curves. Called by [`Sketch::remove_curve`].
pub(crate) fn curve_removed(s: &mut Sketch, removed: CurveId) {
    let ids: Vec<PatternId> = s.patterns.keys().collect();
    for id in ids {
        let Some(p) = s.patterns.get(id).cloned() else {
            continue;
        };
        if p.seeds.contains(&removed) {
            let seeds: Vec<CurveId> = p.seeds.iter().copied().filter(|c| *c != removed).collect();
            if seeds.is_empty() {
                remove_pattern(s, id, false);
            } else {
                // Its copies go; the others stay where they are.
                let mut gone = Vec::new();
                if let Some(p) = s.patterns.get_mut(id) {
                    p.seeds = seeds;
                    for copy in &mut p.copies {
                        copy.curves.retain(|(seed, c)| {
                            if *seed == removed {
                                gone.push(*c);
                                false
                            } else {
                                true
                            }
                        });
                    }
                }
                for c in gone {
                    s.remove_curve(c);
                }
            }
            continue;
        }
        if p.kind.references().0.contains(&CurveRef::Curve(removed)) {
            remove_pattern(s, id, true);
            continue;
        }
        // A copy deleted on its own: no longer part of the pattern.
        if let Some(p) = s.patterns.get_mut(id) {
            for copy in &mut p.copies {
                copy.curves.retain(|(_, c)| *c != removed);
            }
        }
    }
}

/// Keeps the patterns whole after a point was removed (a circular pattern's centre: the
/// pattern goes, its copies stay).
pub(crate) fn point_removed(s: &mut Sketch, removed: PointId) {
    let ids: Vec<PatternId> = s
        .patterns
        .iter()
        .filter(|(_, p)| p.kind.references().1 == Some(PointRef::Point(removed)))
        .map(|(k, _)| k)
        .collect();
    for id in ids {
        remove_pattern(s, id, true);
    }
    for p in s.patterns.values_mut() {
        for copy in &mut p.copies {
            copy.points.retain(|(a, b)| *a != removed && *b != removed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dimension, DimensionKind, SketchOp};

    fn v(x: f64, y: f64) -> Vec2 {
        Vec2::new(x, y)
    }

    fn run(s: &mut Sketch, op: SketchOp) {
        op.apply(s).unwrap();
    }

    fn new_curves(s: &Sketch, before: &[CurveId]) -> Vec<CurveId> {
        s.curves.keys().filter(|c| !before.contains(c)).collect()
    }

    /// A rectangle 10 × 5 at the origin, a circle in it, and a construction line along +X.
    fn seed() -> (Sketch, Vec<CurveId>, CurveId, CurveId) {
        let mut s = Sketch::new();
        run(
            &mut s,
            SketchOp::AddPolyline {
                points: vec![v(0.0, 0.0), v(10.0, 0.0), v(10.0, 5.0), v(0.0, 5.0)],
                closed: true,
                construction: false,
                label: "Add rectangle",
            },
        );
        let rect: Vec<CurveId> = s.curves.keys().collect();
        run(
            &mut s,
            SketchOp::AddCircle {
                center: v(5.0, 2.5),
                radius: 1.0,
                construction: false,
            },
        );
        let circle = new_curves(&s, &rect)[0];
        let mut before: Vec<CurveId> = s.curves.keys().collect();
        run(
            &mut s,
            SketchOp::AddPolyline {
                points: vec![v(-20.0, -20.0), v(0.0, -20.0)],
                closed: false,
                construction: true,
                label: "Add line",
            },
        );
        let line = new_curves(&s, &before)[0];
        before.push(line);
        let mut seeds = rect;
        seeds.push(circle);
        (s, seeds, circle, line)
    }

    fn grid(line: CurveId) -> PatternKind {
        PatternKind::Linear {
            first: PatternDirection {
                axis: CurveRef::Curve(line),
                count: 4,
                spacing: 20.0,
                flip: false,
            },
            second: Some(PatternDirection {
                axis: CurveRef::YAxis,
                count: 3,
                spacing: 10.0,
                flip: false,
            }),
            centered: false,
        }
    }

    fn circle_centers(s: &Sketch) -> Vec<Vec2> {
        let mut out: Vec<Vec2> = s
            .curves
            .values()
            .filter_map(|c| match c.kind {
                CurveKind::Circle { center, .. } => Some(s.pos(center)),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| (a.y, a.x).partial_cmp(&(b.y, b.x)).unwrap());
        out
    }

    #[test]
    fn a_linear_grid_copies_the_seed() {
        let (mut s, seeds, _, line) = seed();
        let n = s.curves.len();
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds: seeds.clone(),
                kind: grid(line),
            },
        );
        // 11 copies of 5 curves.
        assert_eq!(s.curves.len(), n + 11 * 5);
        let centers = circle_centers(&s);
        assert_eq!(centers.len(), 12);
        for (k, c) in centers.iter().enumerate() {
            let (i, j) = (k % 4, k / 4);
            assert!(
                c.distance(v(5.0 + 20.0 * i as f64, 2.5 + 10.0 * j as f64)) < 1e-9,
                "{k}: {c:?}"
            );
        }
        // Each copy of the rectangle is closed: its corners shared.
        let p = s.patterns.values().next().unwrap();
        for copy in &p.copies {
            assert_eq!(copy.points.len(), 5, "4 corners and a centre");
        }
        // Regions: the 12 rectangles, each with its hole.
        let regions = crate::region::regions_shared(&s);
        assert!(regions.len() >= 12, "{}", regions.len());
    }

    #[test]
    fn editing_the_seed_moves_the_copies() {
        let (mut s, seeds, circle, line) = seed();
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds,
                kind: grid(line),
            },
        );
        // The seed circle's diameter set by a dimension: every copy follows.
        let d = Dimension::new(DimensionKind::Diameter { curve: circle }, 2.0, 0.0);
        run(
            &mut s,
            SketchOp::SetDimension {
                dimension: d,
                moves: Vec::new(),
                radii: Vec::new(),
            },
        );
        let id = s.dimensions.keys().next().unwrap();
        run(&mut s, SketchOp::SetDimensionValue { id, value: 3.0 });
        for c in s.curves.values() {
            if let CurveKind::Circle { radius, .. } = c.kind {
                assert!((radius - 1.5).abs() < 1e-7, "{radius}");
            }
        }
        // The seed moved: the copies keep their offsets from it.
        let centre = match s.curves[circle].kind {
            CurveKind::Circle { center, .. } => center,
            _ => unreachable!(),
        };
        run(
            &mut s,
            SketchOp::MovePoints {
                moves: vec![(centre, v(6.0, 3.0))],
            },
        );
        let seed_c = s.pos(centre);
        let centers = circle_centers(&s);
        // (The free direction line may turn a hair as the solve spreads the move.)
        assert!(seed_c.distance(v(6.0, 3.0)) < 1e-3, "{seed_c:?}");
        assert!(
            centers
                .iter()
                .any(|c| c.distance(seed_c + v(60.0, 20.0)) < 1e-3),
            "{centers:?}"
        );
    }

    #[test]
    fn a_bolt_circle() {
        let mut s = Sketch::new();
        run(
            &mut s,
            SketchOp::AddCircle {
                center: v(20.0, 0.0),
                radius: 3.0,
                construction: false,
            },
        );
        let hole = s.curves.keys().next().unwrap();
        let kind = PatternKind::Circular {
            center: PointRef::Origin,
            count: 3,
            angle: 360.0,
            equal_spacing: true,
            flip: false,
        };
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds: vec![hole],
                kind,
            },
        );
        let centers = circle_centers(&s);
        assert_eq!(centers.len(), 3);
        for a in [0.0f64, 120.0, 240.0] {
            let p = v(20.0 * a.to_radians().cos(), 20.0 * a.to_radians().sin());
            assert!(
                centers.iter().any(|c| c.distance(p) < 1e-9),
                "{a}: {centers:?}"
            );
        }
        // More holes: the copies are made again.
        let id = s.patterns.keys().next().unwrap();
        let kind = PatternKind::Circular {
            center: PointRef::Origin,
            count: 6,
            angle: 360.0,
            equal_spacing: true,
            flip: false,
        };
        run(
            &mut s,
            SketchOp::EditPattern {
                pattern: id,
                kind,
                seeds: None,
            },
        );
        assert_eq!(circle_centers(&s).len(), 6);
        // The analysis: copies are fully held by the seed.
        let a = crate::solve::analyze(&s);
        assert!(!a.has_conflicts());
        // Deleted keeping the copies: they come free (no hidden ties left).
        run(
            &mut s,
            SketchOp::DeletePattern {
                pattern: id,
                keep_copies: true,
            },
        );
        assert_eq!(circle_centers(&s).len(), 6);
        assert!(s.patterns.is_empty());
        assert!(
            !s.constraints
                .values()
                .any(|c| matches!(c, ConstraintOf::PatternCopy(..) | ConstraintOf::Equal(..)))
        );
    }

    #[test]
    fn deleting_the_seed_deletes_its_copies() {
        let (mut s, seeds, circle, line) = seed();
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds,
                kind: grid(line),
            },
        );
        run(
            &mut s,
            SketchOp::Delete {
                curves: vec![circle],
                points: Vec::new(),
                dimensions: Vec::new(),
                constraints: Vec::new(),
            },
        );
        assert!(circle_centers(&s).is_empty());
        let p = s.patterns.values().next().unwrap();
        assert_eq!(p.seeds.len(), 4);
        assert!(p.copies.iter().all(|c| c.curves.len() == 4));
        // The direction line deleted: the pattern goes, the copies stay as free curves.
        let n = s.curves.len();
        run(
            &mut s,
            SketchOp::Delete {
                curves: vec![line],
                points: Vec::new(),
                dimensions: Vec::new(),
                constraints: Vec::new(),
            },
        );
        assert!(s.patterns.is_empty());
        assert_eq!(s.curves.len(), n - 1);
        assert!(
            !s.constraints
                .values()
                .any(|c| matches!(c, ConstraintOf::PatternCopy(..)))
        );
    }

    #[test]
    fn a_pattern_survives_saving() {
        let (mut s, seeds, _, line) = seed();
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds,
                kind: grid(line),
            },
        );
        let text = ron::to_string(&s).unwrap();
        let back: Sketch = ron::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.patterns.len(), 1);
    }

    #[test]
    fn a_centered_row() {
        let mut s = Sketch::new();
        run(
            &mut s,
            SketchOp::AddCircle {
                center: v(0.0, 0.0),
                radius: 1.0,
                construction: false,
            },
        );
        let c = s.curves.keys().next().unwrap();
        let kind = PatternKind::Linear {
            first: PatternDirection {
                axis: CurveRef::XAxis,
                count: 5,
                spacing: 4.0,
                flip: false,
            },
            second: None,
            centered: true,
        };
        run(
            &mut s,
            SketchOp::AddPattern {
                seeds: vec![c],
                kind,
            },
        );
        let xs: Vec<f64> = circle_centers(&s).iter().map(|p| p.x).collect();
        assert_eq!(xs, vec![-8.0, -4.0, 0.0, 4.0, 8.0]);
    }
}
