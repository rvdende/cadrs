//! Sketch patterns (#346): copies of sketch entities in a row, a grid or round a centre, made
//! in the sketch itself (before there is any solid to pattern).
//!
//! A pattern is a record in [`Sketch::patterns`]: what it copies (its *seeds*: curves and lone
//! points), how ([`PatternKind`]: linear along one or two directions, or circular round a
//! point) and the copies it made, instance by instance. Each copy's points are tied to the
//! seed's by a hidden [`ConstraintOf::Patterned`] constraint (the copy is the seed's point
//! moved by the instance's step: `i · spacing` along the direction line, or turned `i · step`
//! round the centre), and each copied circle or ellipse keeps the seed's radius
//! ([`ConstraintOf::PatternedRadius`]). So the copies are ordinary curves the solver moves:
//! editing the seed (its dimensions, its constraints, dragging it) moves every copy, a
//! direction line turned or the centre moved moves them all, and they can be extruded like
//! anything else.
//!
//! Changing the pattern's count, spacing, direction or angle ([`edit`]) makes its copies again
//! from the seed as it is; deleting the pattern ([`delete`]) removes the copies and keeps the
//! seed. Each is one [`crate::SketchOp`], so one undo step.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::constraint::{ConstraintOf, CurveRef, PointRef};
use crate::{Curve, CurveId, CurveKind, PatternId, PointId, Sketch, Vec2};

/// The most copies one pattern makes (a typo of 1000 × 1000 must not hang the app).
pub const MAX_INSTANCES: usize = 2500;

/// One direction of a linear pattern.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Direction {
    /// The line (a sketch line or a sketch axis) the copies step along, from its first point
    /// to its second.
    pub axis: CurveRef,
    /// The distance between neighbouring instances (mm; negative steps the other way).
    pub spacing: f64,
    /// The number of instances along it, the seed included (at least 1).
    pub count: u32,
    /// The seed in the middle of the row instead of at its start (with an even count, one more
    /// on the far side), as the part Pattern's Centered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub centered: bool,
}

impl Direction {
    /// Which of its instances (from 0) is the seed's own.
    pub fn seed_index(&self) -> u16 {
        if self.centered {
            (self.count.saturating_sub(1) / 2).min(u16::MAX as u32) as u16
        } else {
            0
        }
    }
}

fn yes() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// How a pattern places its copies.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PatternKind {
    /// Rows (and, with a second direction, columns) of copies, `spacing` apart.
    Linear {
        first: Direction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        second: Option<Direction>,
    },
    /// `count` instances (the seed included) turned round `center` (anticlockwise; a negative
    /// angle turns clockwise). With `equal_spacing` (the usual) they are spread over `angle`
    /// degrees in all: a full turn spaces them evenly round the circle, a part turn puts the
    /// last one at `angle`. Without it `angle` is the turn from one instance to the next, as
    /// the part Pattern's Equal spacing.
    Circular {
        center: PointRef,
        count: u32,
        angle: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        equal_spacing: bool,
    },
}

/// Which instance of which pattern a [`ConstraintOf::Patterned`] constraint ties a copy to:
/// the `i`th along the first direction (or round the centre) and the `j`th along the second,
/// counted from 0. The seed's own is `(0, 0)` unless a direction is centered
/// ([`PatternKind::seed`]); [`PatternKind::offset`] gives the steps from the seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PatternStep {
    pub pattern: PatternId,
    pub i: u16,
    pub j: u16,
}

/// The copies of one instance: of each seed curve (in the seed's order) and of each lone
/// point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub i: u16,
    pub j: u16,
    pub curves: Vec<CurveId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<PointId>,
}

/// A sketch pattern: see the module docs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SketchPattern {
    pub kind: PatternKind,
    /// The seed's curves.
    pub curves: Vec<CurveId>,
    /// The seed's lone points (sketch points no curve uses).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<PointId>,
    /// The copies, instance by instance (not the seed's own).
    #[serde(default)]
    pub instances: Vec<Instance>,
}

impl SketchPattern {
    /// True if the curve is one of the pattern's seeds or copies.
    pub fn has_curve(&self, c: CurveId) -> bool {
        self.curves.contains(&c) || self.instances.iter().any(|i| i.curves.contains(&c))
    }

    /// True if the point is one of the pattern's lone seed points or their copies.
    pub fn has_point(&self, p: PointId) -> bool {
        self.points.contains(&p) || self.instances.iter().any(|i| i.points.contains(&p))
    }

    /// Every copy the pattern made.
    pub fn copies(&self) -> impl Iterator<Item = CurveId> + '_ {
        self.instances.iter().flat_map(|i| i.curves.iter().copied())
    }
}

/// How one instance is placed relative to the seed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Transform {
    Translate(Vec2),
    /// Turned `angle` radians (anticlockwise) round `center`.
    Rotate {
        center: Vec2,
        angle: f64,
    },
}

impl Transform {
    pub fn apply(self, p: Vec2) -> Vec2 {
        match self {
            Transform::Translate(d) => p + d,
            Transform::Rotate { center, angle } => center + rotate(p - center, angle),
        }
    }

    /// A direction (a spline's end tangent) turned with the copy.
    pub fn apply_dir(self, v: Vec2) -> Vec2 {
        match self {
            Transform::Translate(_) => v,
            Transform::Rotate { angle, .. } => rotate(v, angle),
        }
    }
}

fn rotate(v: Vec2, a: f64) -> Vec2 {
    let (s, c) = a.sin_cos();
    Vec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

impl PatternKind {
    /// Checks the counts and sizes, and that the direction or centre exists.
    pub fn validate(&self, s: &Sketch) -> Result<(), String> {
        let n = match *self {
            PatternKind::Linear { first, second } => {
                let mut n = 1usize;
                for d in std::iter::once(first).chain(second) {
                    if d.count == 0 {
                        return Err("a pattern needs at least one instance".into());
                    }
                    if !d.spacing.is_finite() {
                        return Err("the spacing is not a number".into());
                    }
                    if d.count > 1 && d.spacing.abs() < 1e-9 {
                        return Err("the instances need a distance between them".into());
                    }
                    let Some((a, b)) = crate::dimension::line_ends(s, d.axis) else {
                        return Err("the pattern direction is not a line".into());
                    };
                    if a.distance(b) < 1e-9 {
                        return Err("the pattern direction has no length".into());
                    }
                    n = n.saturating_mul(d.count as usize);
                }
                n
            }
            PatternKind::Circular {
                center,
                count,
                angle,
                equal_spacing,
            } => {
                if count == 0 {
                    return Err("a pattern needs at least one instance".into());
                }
                if !angle.is_finite() {
                    return Err("the angle is not a number".into());
                }
                if count > 1 && angle.abs() < 1e-9 {
                    return Err("the instances need an angle between them".into());
                }
                // No instance a whole turn (or several) on from another: it would lie on it.
                let step = Self::angle_step(count, angle, equal_spacing).to_degrees();
                let stacked = (1..count.min(MAX_INSTANCES as u32 + 1)).any(|k| {
                    let t = (k as f64 * step).rem_euclid(360.0);
                    t < 1e-7 || 360.0 - t < 1e-7
                });
                if stacked {
                    return Err("the instances would lie on each other".into());
                }
                if let PointRef::Point(p) = center
                    && !s.points.contains_key(p)
                {
                    return Err("the pattern centre is gone".into());
                }
                count as usize
            }
        };
        if n > MAX_INSTANCES {
            return Err(format!("a pattern makes at most {MAX_INSTANCES} instances"));
        }
        Ok(())
    }

    /// Which instance `(i, j)` is the seed's own: `(0, 0)` unless a direction is centered.
    pub fn seed(&self) -> (u16, u16) {
        match *self {
            PatternKind::Linear { first, second } => {
                (first.seed_index(), second.map_or(0, |d| d.seed_index()))
            }
            PatternKind::Circular { .. } => (0, 0),
        }
    }

    /// How many steps instance `(i, j)` is from the seed along each direction (negative before
    /// it, in a centered direction).
    pub fn offset(&self, i: u16, j: u16) -> (f64, f64) {
        let (si, sj) = self.seed();
        (i as f64 - si as f64, j as f64 - sj as f64)
    }

    /// The instances besides the seed's own, `(i, j)`.
    pub fn steps(&self) -> Vec<(u16, u16)> {
        let (n1, n2) = match *self {
            PatternKind::Linear { first, second } => (first.count, second.map_or(1, |d| d.count)),
            PatternKind::Circular { count, .. } => (count, 1),
        };
        let seed = self.seed();
        let mut out = Vec::new();
        for j in 0..n2.min(u16::MAX as u32) as u16 {
            for i in 0..n1.min(u16::MAX as u32) as u16 {
                if (i, j) != seed {
                    out.push((i, j));
                }
            }
        }
        out
    }

    /// The angle (radians) between neighbouring instances of a circular pattern: `angle`
    /// itself, or with `equal_spacing` what spreads `count` instances over it.
    pub fn angle_step(count: u32, angle: f64, equal_spacing: bool) -> f64 {
        if !equal_spacing {
            return angle.to_radians();
        }
        let full = (angle.abs() - 360.0).abs() < 1e-9;
        let gaps = if full { count } else { count.saturating_sub(1) }.max(1);
        (angle / gaps as f64).to_radians()
    }

    /// Where instance `(i, j)` is, as the sketch is now.
    pub fn transform(&self, s: &Sketch, i: u16, j: u16) -> Option<Transform> {
        let (i, j) = self.offset(i, j);
        match *self {
            PatternKind::Linear { first, second } => {
                let unit = |d: Direction| {
                    let (a, b) = crate::dimension::line_ends(s, d.axis)?;
                    Some((b - a).normalize() * d.spacing)
                };
                let mut v = unit(first)? * i;
                if let Some(d) = second {
                    v += unit(d)? * j;
                }
                Some(Transform::Translate(v))
            }
            PatternKind::Circular {
                center,
                count,
                angle,
                equal_spacing,
            } => {
                let c = match center {
                    PointRef::Origin => Vec2::ZERO,
                    PointRef::Point(p) => s.points.get(p)?.pos,
                };
                Some(Transform::Rotate {
                    center: c,
                    angle: Self::angle_step(count, angle, equal_spacing) * i,
                })
            }
        }
    }

    /// The point the pattern turns round, if a sketch point.
    fn center_point(&self) -> Option<PointId> {
        match *self {
            PatternKind::Circular {
                center: PointRef::Point(p),
                ..
            } => Some(p),
            _ => None,
        }
    }

    /// The direction lines the pattern steps along.
    pub fn axes(&self) -> Vec<CurveRef> {
        match *self {
            PatternKind::Linear { first, second } => std::iter::once(first.axis)
                .chain(second.map(|d| d.axis))
                .collect(),
            PatternKind::Circular { .. } => Vec::new(),
        }
    }
}

/// True if a curve can be a pattern's seed (an offset ellipse follows a dimension of its own,
/// a text box's lines its text).
fn patternable(s: &Sketch, c: CurveId) -> bool {
    s.curves
        .get(c)
        .is_some_and(|x| !matches!(x.kind, CurveKind::EllipseOffset { .. }))
        && crate::text::text_of_curve(s, c).is_none()
}

/// The pattern a curve is a seed or copy of.
pub fn pattern_of_curve(s: &Sketch, c: CurveId) -> Option<PatternId> {
    s.patterns
        .iter()
        .find(|(_, p)| p.has_curve(c))
        .map(|(k, _)| k)
}

/// What of `curves` and `points` `kind` can pattern: not its direction lines or its centre (they
/// place the pattern), nor what has no copy here.
fn seeds_for(
    s: &Sketch,
    kind: &PatternKind,
    curves: &[CurveId],
    points: &[PointId],
) -> (Vec<CurveId>, Vec<PointId>) {
    let axes = kind.axes();
    let mut seeds: Vec<CurveId> = Vec::new();
    for &c in curves {
        // (A direction line steps the pattern; it is not part of it.)
        if patternable(s, c) && !axes.contains(&CurveRef::Curve(c)) && !seeds.contains(&c) {
            seeds.push(c);
        }
    }
    let mut lone: Vec<PointId> = Vec::new();
    for &p in points {
        if s.points.contains_key(p)
            && !s.point_in_use(p)
            && Some(p) != kind.center_point()
            && !lone.contains(&p)
        {
            lone.push(p);
        }
    }
    (seeds, lone)
}

/// Patterns `curves` and lone `points` as `kind` describes. Returns the new pattern.
pub fn add(
    s: &mut Sketch,
    kind: PatternKind,
    curves: &[CurveId],
    points: &[PointId],
) -> Result<PatternId, String> {
    kind.validate(s)?;
    let (seeds, lone) = seeds_for(s, &kind, curves, points);
    if seeds.is_empty() && lone.is_empty() {
        return Err("nothing to pattern".into());
    }
    let id = s.patterns.insert(SketchPattern {
        kind,
        curves: seeds,
        points: lone,
        instances: Vec::new(),
    });
    build(s, id);
    Ok(id)
}

/// Changes a pattern's placement: its copies are made again from the seed as it is.
pub fn edit(s: &mut Sketch, id: PatternId, kind: PatternKind) -> Result<(), String> {
    if !s.patterns.contains_key(id) {
        return Err("the pattern is gone".into());
    }
    kind.validate(s)?;
    let p = &s.patterns[id];
    let (seeds, lone) = seeds_for(s, &kind, &p.curves.clone(), &p.points.clone());
    if seeds.is_empty() && lone.is_empty() {
        return Err("nothing to pattern".into());
    }
    remove_instances(s, id);
    if let Some(p) = s.patterns.get_mut(id) {
        p.kind = kind;
        p.curves = seeds;
        p.points = lone;
    }
    build(s, id);
    Ok(())
}

/// Deletes a pattern and its copies; the seed stays.
pub fn delete(s: &mut Sketch, id: PatternId) -> Result<(), String> {
    if !s.patterns.contains_key(id) {
        return Err("the pattern is gone".into());
    }
    remove_instances(s, id);
    s.patterns.remove(id);
    Ok(())
}

/// Removes a pattern's copies (and the constraints tying them to the seed).
fn remove_instances(s: &mut Sketch, id: PatternId) {
    let Some(p) = s.patterns.get_mut(id) else {
        return;
    };
    let instances = std::mem::take(&mut p.instances);
    for inst in instances {
        for c in inst.curves {
            s.remove_curve(c);
        }
        for q in inst.points {
            if s.points.contains_key(q) {
                s.remove_point(q);
            }
        }
    }
    let stale: Vec<_> = s
        .constraints
        .iter()
        .filter(|(_, c)| step_of(c).is_some_and(|st| st.pattern == id))
        .map(|(k, _)| k)
        .collect();
    for k in stale {
        s.constraints.remove(k);
        s.quiet.constraints.remove(&k);
    }
}

/// The pattern step a constraint ties a copy with.
pub fn step_of(c: &crate::Constraint) -> Option<PatternStep> {
    match *c {
        ConstraintOf::Patterned(_, _, st) | ConstraintOf::PatternedRadius(_, _, st) => Some(st),
        _ => None,
    }
}

/// Makes a pattern's copies from its seed as the sketch is now.
fn build(s: &mut Sketch, id: PatternId) {
    let Some(p) = s.patterns.get(id).cloned() else {
        return;
    };
    let seeds: Vec<CurveId> = p
        .curves
        .iter()
        .copied()
        .filter(|c| s.curves.contains_key(*c))
        .collect();
    let lone: Vec<PointId> = p
        .points
        .iter()
        .copied()
        .filter(|q| s.points.contains_key(*q))
        .collect();
    let fixed = p.kind.center_point();
    let mut instances = Vec::new();
    for (i, j) in p.kind.steps() {
        let Some(t) = p.kind.transform(s, i, j) else {
            continue;
        };
        let step = PatternStep { pattern: id, i, j };
        let mut map: HashMap<PointId, PointId> = HashMap::new();
        let image = |s: &mut Sketch, map: &mut HashMap<PointId, PointId>, q: PointId| -> PointId {
            if Some(q) == fixed {
                return q;
            }
            *map.entry(q).or_insert_with(|| {
                let pos = t.apply(s.pos(q));
                s.add_point(pos)
            })
        };
        let mut inst = Instance {
            i,
            j,
            curves: Vec::new(),
            points: Vec::new(),
        };
        for &c in &seeds {
            let curve = s.curves[c];
            let pts = s.curve_points(c);
            let mut spline = s.splines.get(c).cloned();
            for q in &pts {
                image(s, &mut map, *q);
            }
            if let Some(d) = spline.as_mut() {
                d.points = d.points.iter().map(|q| image(s, &mut map, *q)).collect();
                d.start_tangent = d.start_tangent.map(|v| t.apply_dir(v));
                d.end_tangent = d.end_tangent.map(|v| t.apply_dir(v));
            }
            let kind = curve.kind.map_points(|q| {
                if Some(q) == fixed {
                    q
                } else {
                    map.get(&q).copied().unwrap_or(q)
                }
            });
            let copy = s.curves.insert(Curve {
                kind,
                construction: curve.construction,
            });
            if let Some(d) = spline {
                s.splines.insert(copy, d);
            }
            if matches!(
                curve.kind,
                CurveKind::Circle { .. } | CurveKind::Ellipse { .. } | CurveKind::EllipseArc { .. }
            ) {
                let k = s.constraints.insert(ConstraintOf::PatternedRadius(
                    CurveRef::Curve(c),
                    CurveRef::Curve(copy),
                    step,
                ));
                s.quiet.constraints.insert(k);
            }
            inst.curves.push(copy);
        }
        for &q in &lone {
            let copy = image(s, &mut map, q);
            inst.points.push(copy);
        }
        // Every copied point follows its seed point.
        let mut pairs: Vec<(PointId, PointId)> = map.into_iter().collect();
        pairs.sort_by_key(|(a, _)| inst_order(&seeds, s, *a));
        for (a, b) in pairs {
            let k = s.constraints.insert(ConstraintOf::Patterned(
                PointRef::Point(a),
                PointRef::Point(b),
                step,
            ));
            s.quiet.constraints.insert(k);
        }
        instances.push(inst);
    }
    if let Some(p) = s.patterns.get_mut(id) {
        p.instances = instances;
    }
}

/// A stable order for a seed point (so a pattern's constraints come out the same each time).
fn inst_order(seeds: &[CurveId], s: &Sketch, p: PointId) -> (usize, u64) {
    use slotmap::Key;
    let curve = seeds
        .iter()
        .position(|c| s.curve_points(*c).contains(&p))
        .unwrap_or(usize::MAX);
    (curve, p.data().as_ffi())
}

impl Sketch {
    /// Forgets a removed curve in the patterns that list it; a pattern whose seed is all gone
    /// is dropped (its copies stay, as free geometry).
    pub(crate) fn forget_in_patterns(&mut self, c: Option<CurveId>, q: Option<PointId>) {
        if self.patterns.is_empty() {
            return;
        }
        for p in self.patterns.values_mut() {
            if let Some(c) = c {
                p.curves.retain(|x| *x != c);
                for i in &mut p.instances {
                    i.curves.retain(|x| *x != c);
                }
            }
            if let Some(q) = q {
                p.points.retain(|x| *x != q);
                for i in &mut p.instances {
                    i.points.retain(|x| *x != q);
                }
            }
        }
        // A pattern whose seed is gone, or the direction line or centre that placed it: its
        // copies stay, as free geometry.
        let gone: Vec<PatternId> = self
            .patterns
            .iter()
            .filter(|(_, p)| {
                (p.curves.is_empty() && p.points.is_empty())
                    || c.is_some_and(|c| p.kind.axes().contains(&CurveRef::Curve(c)))
                    || (q.is_some() && q == p.kind.center_point())
            })
            .map(|(k, _)| k)
            .collect();
        for k in gone {
            self.patterns.remove(k);
            self.constraints
                .retain(|_, c| step_of(c).is_none_or(|st| st.pattern != k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SketchOp;

    fn hole(s: &mut Sketch, x: f64, y: f64) -> CurveId {
        let before: Vec<CurveId> = s.curves.keys().collect();
        SketchOp::AddCircle {
            center: Vec2::new(x, y),
            radius: 2.0,
            construction: false,
        }
        .apply(s)
        .unwrap();
        s.curves.keys().find(|k| !before.contains(k)).unwrap()
    }

    /// Deleting the line a pattern steps along (or the point it turns round) ends the
    /// pattern: its copies stay, free, and no hidden constraint is left naming it.
    #[test]
    fn deleting_the_direction_or_centre_ends_the_pattern() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 0.0);
        let dir = s.add_line(Vec2::new(0.0, -5.0), Vec2::new(10.0, -5.0));
        let kind = PatternKind::Linear {
            first: Direction {
                axis: CurveRef::Curve(dir),
                spacing: 8.0,
                count: 3,
                centered: false,
            },
            second: None,
        };
        add(&mut s, kind, &[seed], &[]).unwrap();
        assert_eq!(s.curves.len(), 4);
        s.remove_curve(dir);
        assert!(s.patterns.is_empty());
        assert_eq!(s.curves.len(), 3);
        assert!(!s.constraints.values().any(|c| step_of(c).is_some()));

        let mut s = Sketch::new();
        let bolt = hole(&mut s, 0.0, 0.0);
        let seed = hole(&mut s, 10.0, 0.0);
        let CurveKind::Circle { center, .. } = s.curves[bolt].kind else {
            unreachable!()
        };
        let kind = PatternKind::Circular {
            center: PointRef::Point(center),
            count: 4,
            angle: 360.0,
            equal_spacing: true,
        };
        add(&mut s, kind, &[seed], &[]).unwrap();
        s.remove_curve(bolt);
        assert!(s.patterns.is_empty());
        assert!(!s.constraints.values().any(|c| step_of(c).is_some()));
    }

    /// No zero steps: the copies would sit on the seed.
    #[test]
    fn a_zero_spacing_or_angle_is_refused() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 0.0);
        let linear = PatternKind::Linear {
            first: Direction {
                axis: CurveRef::XAxis,
                spacing: 0.0,
                count: 3,
                centered: false,
            },
            second: None,
        };
        assert!(add(&mut s, linear, &[seed], &[]).is_err());
        let circular = PatternKind::Circular {
            center: PointRef::Origin,
            count: 3,
            angle: 0.0,
            equal_spacing: true,
        };
        assert!(add(&mut s, circular, &[seed], &[]).is_err());
    }

    /// An edit that makes a seed the direction line leaves it out of the seed, rather than
    /// copying it along itself.
    #[test]
    fn an_edit_takes_the_new_direction_out_of_the_seed() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 0.0);
        let line = s.add_line(Vec2::new(0.0, -5.0), Vec2::new(10.0, -5.0));
        let first = Direction {
            axis: CurveRef::XAxis,
            spacing: 20.0,
            count: 2,
            centered: false,
        };
        let id = add(
            &mut s,
            PatternKind::Linear {
                first,
                second: None,
            },
            &[seed, line],
            &[],
        )
        .unwrap();
        assert_eq!(s.curves.len(), 4);
        let first = Direction {
            axis: CurveRef::Curve(line),
            ..first
        };
        edit(
            &mut s,
            id,
            PatternKind::Linear {
                first,
                second: None,
            },
        )
        .unwrap();
        assert_eq!(s.patterns[id].curves, vec![seed]);
        assert_eq!(s.curves.len(), 3);
    }
    /// The x of every circle's centre, sorted.
    fn hole_xs(s: &Sketch) -> Vec<f64> {
        let mut xs: Vec<f64> = s
            .curves
            .values()
            .filter_map(|c| match c.kind {
                CurveKind::Circle { center, .. } => Some((s.pos(center).x * 1e6).round() / 1e6),
                _ => None,
            })
            .collect();
        xs.sort_by(f64::total_cmp);
        xs
    }

    /// #346: a centered direction puts the seed in the middle of its row (with an even count,
    /// one more on the far side), and the copies still follow the seed when it moves.
    #[test]
    fn a_centered_direction_has_the_seed_in_the_middle() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 0.0);
        let first = Direction {
            axis: CurveRef::XAxis,
            spacing: 10.0,
            count: 5,
            centered: true,
        };
        let kind = |first| PatternKind::Linear {
            first,
            second: None,
        };
        let id = add(&mut s, kind(first), &[seed], &[]).unwrap();
        assert_eq!(hole_xs(&s), [-15.0, -5.0, 5.0, 15.0, 25.0]);
        assert_eq!(kind(first).seed(), (2, 0));
        // An even count: two before the seed would not fit, so one before and two after.
        let even = Direction { count: 4, ..first };
        edit(&mut s, id, kind(even)).unwrap();
        assert_eq!(hole_xs(&s), [-5.0, 5.0, 15.0, 25.0]);
        // Not centered again: the seed first.
        let plain = Direction {
            centered: false,
            ..even
        };
        edit(&mut s, id, kind(plain)).unwrap();
        assert_eq!(hole_xs(&s), [5.0, 15.0, 25.0, 35.0]);
        // Centered, the seed moved: the row goes with it, still 10 mm apart with the seed in
        // the middle.
        edit(&mut s, id, kind(first)).unwrap();
        let CurveKind::Circle { center, .. } = s.curves[seed].kind else {
            unreachable!()
        };
        SketchOp::MovePoints {
            moves: vec![(center, Vec2::new(7.0, 0.0))],
        }
        .apply(&mut s)
        .unwrap();
        let xs = hole_xs(&s);
        let seed_x = s.pos(center).x;
        assert!(
            (seed_x - 5.0).abs() > 0.1,
            "the seed did not move: {seed_x}"
        );
        for (k, x) in xs.iter().enumerate() {
            let want = seed_x + (k as f64 - 2.0) * 10.0;
            assert!((x - want).abs() < 1e-5, "{xs:?} round {seed_x}");
        }
    }

    /// #346: both directions centered: the seed in the middle of the grid.
    #[test]
    fn a_grid_centered_both_ways_is_round_the_seed() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 0.0, 0.0);
        let kind = PatternKind::Linear {
            first: Direction {
                axis: CurveRef::XAxis,
                spacing: 10.0,
                count: 3,
                centered: true,
            },
            second: Some(Direction {
                axis: CurveRef::YAxis,
                spacing: 4.0,
                count: 3,
                centered: true,
            }),
        };
        add(&mut s, kind, &[seed], &[]).unwrap();
        assert_eq!(kind.seed(), (1, 1));
        let mut at: Vec<(i32, i32)> = s
            .curves
            .values()
            .filter_map(|c| match c.kind {
                CurveKind::Circle { center, .. } => {
                    let p = s.pos(center);
                    Some((p.x.round() as i32, p.y.round() as i32))
                }
                _ => None,
            })
            .collect();
        at.sort();
        let want: Vec<(i32, i32)> = [-10, 0, 10]
            .into_iter()
            .flat_map(|x| [-4, 0, 4].map(|y| (x, y)))
            .collect();
        assert_eq!(at, want);
    }

    /// #346: without equal spacing a circular pattern's angle is between neighbouring
    /// instances, not the whole span; with it (and in a document written before the option)
    /// it is the whole span.
    #[test]
    fn a_circular_angle_between_instances() {
        let angles = |s: &Sketch| -> Vec<i32> {
            let mut a: Vec<i32> = s
                .curves
                .values()
                .filter_map(|c| match c.kind {
                    CurveKind::Circle { center, .. } => {
                        let p = s.pos(center);
                        Some(p.y.atan2(p.x).to_degrees().round() as i32)
                    }
                    _ => None,
                })
                .collect();
            a.sort();
            a
        };
        let mut s = Sketch::new();
        let seed = hole(&mut s, 10.0, 0.0);
        let kind = |equal_spacing| PatternKind::Circular {
            center: PointRef::Origin,
            count: 4,
            angle: 30.0,
            equal_spacing,
        };
        let id = add(&mut s, kind(false), &[seed], &[]).unwrap();
        assert_eq!(angles(&s), [0, 30, 60, 90]);
        edit(&mut s, id, kind(true)).unwrap();
        assert_eq!(angles(&s), [0, 10, 20, 30]);
        // A step that brings an instance round onto another is refused: 3 × 360°, 4 × 120°
        // (the fourth on the seed), and a span of two turns over 3.
        for (count, angle, equal_spacing) in
            [(3, 360.0, false), (4, 120.0, false), (3, 720.0, true)]
        {
            let stacked = PatternKind::Circular {
                center: PointRef::Origin,
                count,
                angle,
                equal_spacing,
            };
            assert!(stacked.validate(&s).is_err(), "{stacked:?}");
        }
        // 3 × 120° is the full circle, as 3 over 360° is.
        let thirds = PatternKind::Circular {
            center: PointRef::Origin,
            count: 3,
            angle: 120.0,
            equal_spacing: false,
        };
        assert!(thirds.validate(&s).is_ok());
        // The options are not written while they are the usual, and read as the usual.
        let text = ron::to_string(&kind(true)).unwrap();
        assert!(!text.contains("equal_spacing"), "{text}");
        assert_eq!(ron::from_str::<PatternKind>(&text).unwrap(), kind(true));
        let text = ron::to_string(&kind(false)).unwrap();
        assert_eq!(ron::from_str::<PatternKind>(&text).unwrap(), kind(false));
        let plain = Direction {
            axis: CurveRef::XAxis,
            spacing: 10.0,
            count: 2,
            centered: false,
        };
        assert!(!ron::to_string(&plain).unwrap().contains("centered"));
    }
}
