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
    /// the part Pattern's Equal spacing. With `rotate` (the usual) each copy is the seed turned;
    /// without it the copy keeps the seed's orientation and only moves, as far as the seed's
    /// [`anchor`] goes round the centre.
    Circular {
        center: PointRef,
        count: u32,
        angle: f64,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        equal_spacing: bool,
        #[serde(default = "yes", skip_serializing_if = "is_true")]
        rotate: bool,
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
                ..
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

    /// Where instance `(i, j)` is, as the sketch is now; `anchor` is where the seed's
    /// [`anchor`] point is (what a circular pattern that keeps the seed's orientation moves by).
    pub fn transform(&self, s: &Sketch, i: u16, j: u16, anchor: Option<Vec2>) -> Option<Transform> {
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
                rotate,
            } => {
                let c = match center {
                    PointRef::Origin => Vec2::ZERO,
                    PointRef::Point(p) => s.points.get(p)?.pos,
                };
                let turn = Transform::Rotate {
                    center: c,
                    angle: Self::angle_step(count, angle, equal_spacing) * i,
                };
                match anchor {
                    Some(a) if !rotate => Some(Transform::Translate(turn.apply(a) - a)),
                    _ => Some(turn),
                }
            }
        }
    }

    /// The point the pattern turns round, if a sketch point.
    pub fn center_point(&self) -> Option<PointId> {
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

/// The seed's point a circular pattern that keeps the seed's orientation moves round the
/// centre (each copy goes as far as it does): the first curve's centre (a circle, arc or
/// ellipse), else its first point, else the first lone point. Its labels measure from the same
/// place ([`Seed::at`]).
pub fn anchor(s: &Sketch, curves: &[CurveId], points: &[PointId]) -> Option<PointId> {
    let first = curves.iter().find(|c| s.curves.contains_key(**c));
    match first.map(|c| (*c, s.curves[*c].kind)) {
        Some((
            _,
            CurveKind::Circle { center, .. }
            | CurveKind::Arc { center, .. }
            | CurveKind::Ellipse { center, .. }
            | CurveKind::EllipseArc { center, .. },
        )) => Some(center),
        Some((c, _)) => s.curve_points(c).first().copied(),
        None => points.iter().find(|q| s.points.contains_key(**q)).copied(),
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

/// What [`PatternKind::validate`] can't check without the seed: copies that keep the seed's
/// orientation move as far as its anchor goes round the centre, so with the anchor on the
/// centre they would all lie on the seed.
fn check_seed(
    s: &Sketch,
    kind: &PatternKind,
    curves: &[CurveId],
    points: &[PointId],
) -> Result<(), String> {
    let PatternKind::Circular {
        center,
        rotate: false,
        ..
    } = *kind
    else {
        return Ok(());
    };
    // A seed that shares the centre point turns about it whatever the option says (that end
    // stays on the centre while the rest goes round).
    if let PointRef::Point(c) = center
        && (points.contains(&c) || curves.iter().any(|k| s.curve_points(*k).contains(&c)))
    {
        return Err(
            "a seed that touches the centre turns with the pattern: keep Rotate instances on"
                .into(),
        );
    }
    if let (Some(a), Some(c)) = (
        anchor(s, curves, points),
        crate::dimension::point_pos(s, center),
    ) && s.pos(a).distance(c) < 1e-9
    {
        return Err(
            "the seed is placed on the centre, so copies that keep its orientation would not \
             move: keep Rotate instances on"
                .into(),
        );
    }
    Ok(())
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
    check_seed(s, &kind, &seeds, &lone)?;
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
    check_seed(s, &kind, &seeds, &lone)?;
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
    let anchor = anchor(s, &seeds, &lone).map(|q| s.pos(q));
    let mut instances = Vec::new();
    for (i, j) in p.kind.steps() {
        let Some(t) = p.kind.transform(s, i, j, anchor) else {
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

// ---------------------------------------------------------------------------------------------
// On the sketch: a pattern's numbers, shown beside its seed

/// One of the numbers a pattern shows on the sketch, each of which can be changed there: how
/// many instances a direction has (`4×`), the distance between them (drawn as a dimension from
/// the seed to its first neighbour), and a circular pattern's angle (an arc round its centre).
/// They are the pattern's own, not dimensions of the sketch: nothing solves or counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PatternField {
    /// A linear direction's count (`second`: the second direction's), or a circular pattern's.
    Count { second: bool },
    /// A linear direction's spacing.
    Spacing { second: bool },
    /// A circular pattern's angle: the whole span with Equal spacing, else the turn from one
    /// instance to the next.
    Angle,
}

impl PatternKind {
    /// The numbers shown on the sketch: each direction's count, and its spacing (or the
    /// angle) once there is more than one instance to space.
    pub fn fields(&self) -> Vec<PatternField> {
        let mut out = Vec::new();
        match *self {
            PatternKind::Linear { first, second } => {
                for (second, d) in [(false, Some(first)), (true, second)] {
                    let Some(d) = d else { continue };
                    out.push(PatternField::Count { second });
                    if d.count > 1 {
                        out.push(PatternField::Spacing { second });
                    }
                }
            }
            PatternKind::Circular { count, .. } => {
                out.push(PatternField::Count { second: false });
                if count > 1 {
                    out.push(PatternField::Angle);
                }
            }
        }
        out
    }

    fn direction(&self, second: bool) -> Option<Direction> {
        match *self {
            PatternKind::Linear { first, .. } if !second => Some(first),
            PatternKind::Linear { second: d, .. } => d,
            PatternKind::Circular { .. } => None,
        }
    }

    /// A field's value: a count, mm or degrees.
    pub fn value(&self, field: PatternField) -> Option<f64> {
        match (field, *self) {
            (PatternField::Count { second: false }, PatternKind::Circular { count, .. }) => {
                Some(count as f64)
            }
            (PatternField::Count { second }, _) => self.direction(second).map(|d| d.count as f64),
            (PatternField::Spacing { second }, _) => self.direction(second).map(|d| d.spacing),
            (PatternField::Angle, PatternKind::Circular { angle, .. }) => Some(angle),
            (PatternField::Angle, _) => None,
        }
    }

    /// The pattern with `field` set to `value` (a count is rounded, and at least 1 and at most
    /// [`MAX_INSTANCES`]). `None` if the pattern has no such field. Not checked:
    /// [`PatternKind::validate`] says whether the result can be made.
    pub fn with_value(&self, field: PatternField, value: f64) -> Option<PatternKind> {
        if !value.is_finite() {
            return None;
        }
        let n = value.round().clamp(1.0, MAX_INSTANCES as f64) as u32;
        let mut kind = *self;
        match (field, &mut kind) {
            (PatternField::Count { second: false }, PatternKind::Circular { count, .. }) => {
                *count = n
            }
            (PatternField::Angle, PatternKind::Circular { angle, .. }) => *angle = value,
            (
                PatternField::Count { second } | PatternField::Spacing { second },
                PatternKind::Linear { first, second: d },
            ) => {
                let d = if second { d.as_mut()? } else { first };
                match field {
                    PatternField::Count { .. } => d.count = n,
                    _ => d.spacing = value,
                }
            }
            _ => return None,
        }
        Some(kind)
    }

    /// True if it makes no copies: every count 1.
    pub fn single(&self) -> bool {
        match *self {
            PatternKind::Linear { first, second } => {
                first.count <= 1 && second.is_none_or(|d| d.count <= 1)
            }
            PatternKind::Circular { count, .. } => count <= 1,
        }
    }

    /// As it is kept: without a second direction of one instance.
    pub fn normalized(self) -> Self {
        match self {
            PatternKind::Linear { first, second } => PatternKind::Linear {
                first,
                second: second.filter(|d| d.count > 1),
            },
            k => k,
        }
    }
}

/// The edit that sets one of pattern `id`'s numbers from the sketch: its copies made again
/// ([`crate::SketchOp::EditPattern`]), or with every count 1 the pattern deleted, as its
/// dialog does. An error (and nothing to do) for a value the pattern cannot have.
pub fn set_field(
    s: &Sketch,
    id: PatternId,
    field: PatternField,
    value: f64,
) -> Result<crate::SketchOp, String> {
    let p = s.patterns.get(id).ok_or("the pattern is gone")?;
    let kind = p
        .kind
        .with_value(field, value)
        .ok_or("the pattern has no such value")?
        .normalized();
    if kind.single() {
        return Ok(crate::SketchOp::DeletePattern { id });
    }
    kind.validate(s)?;
    Ok(crate::SketchOp::EditPattern { id, kind })
}

/// A pattern's seed as its labels see it: the point they measure from (a circle's or arc's
/// centre, else its first curve's first point, else its first lone point), how far the seed
/// reaches from there, and its outline.
#[derive(Debug, Clone, PartialEq)]
pub struct Seed {
    pub at: Vec2,
    pub reach: f64,
    outline: Vec<Vec<Vec2>>,
}

impl Seed {
    pub fn of(s: &Sketch, curves: &[CurveId], points: &[PointId]) -> Option<Self> {
        let curves: Vec<CurveId> = curves
            .iter()
            .copied()
            .filter(|c| s.curves.contains_key(*c))
            .collect();
        let lone: Vec<Vec2> = points
            .iter()
            .filter_map(|q| s.points.get(*q).map(|p| p.pos))
            .collect();
        let at = match curves.first().map(|c| (*c, s.curves[*c].kind)) {
            Some((_, CurveKind::Circle { center, .. } | CurveKind::Arc { center, .. })) => {
                s.pos(center)
            }
            Some((c, _)) => match s.curve_points(c).first() {
                Some(q) => s.pos(*q),
                None => *crate::hit::curve_polyline(s, c).first()?,
            },
            None => *lone.first()?,
        };
        let mut outline: Vec<Vec<Vec2>> = curves
            .iter()
            .map(|c| crate::hit::curve_polyline(s, *c))
            .collect();
        outline.extend(lone.iter().map(|q| vec![*q]));
        let reach = outline
            .iter()
            .flatten()
            .map(|q| q.distance(at))
            .fold(0.0, f64::max);
        Some(Self { at, reach, outline })
    }

    /// The seed's point nearest `to`.
    fn nearest(&self, to: Vec2) -> Vec2 {
        let mut best = (f64::MAX, self.at);
        let mut take = |q: Vec2| {
            let d = q.distance(to);
            if d < best.0 {
                best = (d, q);
            }
        };
        for line in &self.outline {
            if let [q] = line[..] {
                take(q);
            }
            for w in line.windows(2) {
                let ab = w[1] - w[0];
                let l2 = ab.dot(ab);
                let t = if l2 < 1e-18 {
                    0.0
                } else {
                    ((to - w[0]).dot(ab) / l2).clamp(0.0, 1.0)
                };
                take(w[0] + ab * t);
            }
        }
        best.1
    }
}

/// How far (px) a pattern's spacing dimension and angle arc stand off its seed, and how far
/// beyond that its count labels do.
const LABEL_OFF: f64 = 24.0;
const COUNT_OFF: f64 = 22.0;
/// A count label sits this far (px) back from the seed, against its direction.
const COUNT_BACK: f64 = 28.0;

/// A linear direction on the sketch: the way from the seed to its first neighbour (a unit
/// vector, with the spacing's sign), and the side its labels are on (a unit vector across it:
/// away from the other direction's instances, else below or left).
/// True if two direction lines run the same way (either way along it).
pub fn parallel(s: &Sketch, a: CurveRef, b: CurveRef) -> bool {
    let unit = |c: CurveRef| {
        let (p, q) = crate::dimension::line_ends(s, c)?;
        (p.distance(q) > 1e-9).then(|| (q - p).normalize())
    };
    match (unit(a), unit(b)) {
        (Some(u), Some(v)) => u.cross(v).abs() < 1e-6,
        _ => false,
    }
}

/// The sketch axis a second direction takes when none was picked: the Y axis, or the X axis
/// when the first direction runs along Y (a second direction along the first would put its
/// instances, labels and arrow on the first's).
pub fn default_second_axis(s: &Sketch, first: CurveRef) -> CurveRef {
    if parallel(s, first, CurveRef::YAxis) {
        CurveRef::XAxis
    } else {
        CurveRef::YAxis
    }
}

fn direction_frame(s: &Sketch, kind: &PatternKind, second: bool) -> Option<(Vec2, Vec2)> {
    let unit = |d: Direction| {
        let (a, b) = crate::dimension::line_ends(s, d.axis)?;
        let v = (b - a) * if d.spacing < 0.0 { -1.0 } else { 1.0 };
        (v.length() > 1e-9).then(|| v.normalize())
    };
    let d = unit(kind.direction(second)?)?;
    let other = kind.direction(!second).and_then(unit);
    let mut n = d.perp();
    let down = |n: Vec2| n.y < -1e-9 || (n.y.abs() <= 1e-9 && n.x < 0.0);
    let flip = match other.map(|o| n.dot(o)) {
        Some(t) if t.abs() > 1e-6 => t > 0.0,
        // Along the same line as the first: on the other side of the row from the first's
        // labels, so both can be read and picked.
        Some(_) if second => down(n),
        _ => !down(n),
    };
    if flip {
        n = -n;
    }
    Some((d, n))
}

/// A circular pattern on the sketch: its centre, the direction (radians) from it to the seed,
/// the seed's distance from it, the turn its angle label shows (radians, signed) and the
/// radius of that label's arc.
struct Turn {
    center: Vec2,
    start: f64,
    seed_radius: f64,
    sweep: f64,
    radius: f64,
    /// The arc is outside the ring of instances (there is no room inside it).
    outside: bool,
}

fn turn(s: &Sketch, kind: &PatternKind, seed: &Seed, px: f64) -> Option<Turn> {
    let PatternKind::Circular {
        center,
        count,
        angle,
        equal_spacing,
        ..
    } = *kind
    else {
        return None;
    };
    let center = crate::dimension::point_pos(s, center)?;
    let seed_radius = seed.at.distance(center);
    let start = if seed_radius > 1e-9 {
        (seed.at - center).angle()
    } else {
        0.0
    };
    let sweep = if equal_spacing {
        angle.to_radians()
    } else {
        PatternKind::angle_step(count, angle, false)
    };
    // Inside the ring of instances where there is room, as an angle between two lines is drawn
    // near their corner; else round the outside.
    let inside = (0.45 * seed_radius).clamp(28.0 * px, 70.0 * px);
    let outside = seed_radius - seed.reach < inside + 12.0 * px;
    let radius = if outside {
        seed_radius + seed.reach + LABEL_OFF * px
    } else {
        inside
    };
    Some(Turn {
        center,
        start,
        seed_radius,
        sweep,
        radius,
        outside,
    })
}

/// Where a pattern's count label is: its centre, for a pattern of `kind` with the seed `seed`.
fn count_place(s: &Sketch, kind: &PatternKind, seed: &Seed, second: bool, px: f64) -> Option<Vec2> {
    match kind {
        PatternKind::Linear { .. } => {
            let (d, n) = direction_frame(s, kind, second)?;
            Some(seed.at - d * (COUNT_BACK * px) + n * (seed.reach + (LABEL_OFF + COUNT_OFF) * px))
        }
        PatternKind::Circular { .. } => {
            let t = turn(s, kind, seed, px)?;
            let out = Vec2::from_angle(t.start);
            let back = out.perp() * if t.sweep < 0.0 { 1.0 } else { -1.0 };
            let off = if t.outside {
                LABEL_OFF + COUNT_OFF
            } else {
                COUNT_OFF
            };
            Some(seed.at + out * (seed.reach + off * px) + back * (COUNT_BACK * px))
        }
    }
}

/// How one of a pattern's numbers is drawn on the sketch, for a pattern of `kind` with the
/// seed `seed` (a pattern in the sketch, or one being made): a spacing as the dimension from
/// the seed to its first neighbour, an angle as an angle dimension's arc round the centre, a
/// count as its text beside the seed with an arrow onto it. `st.label_half` is the text's.
pub fn field_layout(
    s: &Sketch,
    kind: &PatternKind,
    seed: &Seed,
    field: PatternField,
    st: crate::dimension::LayoutStyle,
) -> Option<crate::dimension::Layout> {
    use crate::dimension::{Layout, span_layout, sweep_layout};
    let px = 1.0 / st.px_per_mm;
    match field {
        PatternField::Count { second } => {
            let label = count_place(s, kind, seed, second, px)?;
            let target = seed.nearest(label);
            if target.distance(label) < 1e-9 {
                return None;
            }
            let dir = (target - label).normalize();
            let start = label + dir * (st.extent(dir) * px);
            let mut out = Layout {
                arrow_len: 9.0,
                label,
                ..Layout::default()
            };
            if (target - start).dot(dir) > 0.0 {
                out.lines.push((start, target));
            }
            out.arrows.push((target, dir));
            Some(out)
        }
        PatternField::Spacing { second } => {
            let (d, n) = direction_frame(s, kind, second)?;
            let step = kind.direction(second)?.spacing.abs();
            let offset = (seed.reach + LABEL_OFF * px) * d.perp().dot(n).signum();
            span_layout(seed.at, seed.at + d * step, offset, st)
        }
        PatternField::Angle => {
            let t = turn(s, kind, seed, px)?;
            let from = if t.outside {
                t.seed_radius + st.ext_gap * px
            } else {
                0.0
            };
            Some(sweep_layout(t.center, t.start, t.sweep, t.radius, from, st))
        }
    }
}

/// A drag handle stands this far (px) beyond the instance it is at.
const HANDLE_GAP: f64 = 8.0;

/// Where the handle that drags one of a pattern's numbers stands and the way it points (a
/// unit vector), for the arrows shown while a pattern is made or edited: a spacing's just
/// beyond the seed's first neighbour along its direction (beyond the seed itself while that
/// direction has one instance), an angle's beyond the instance its angle turns to (the next
/// one, or with Equal spacing the last), along the turn. A count has none.
pub fn handle(
    s: &Sketch,
    kind: &PatternKind,
    seed: &Seed,
    field: PatternField,
    px: f64,
) -> Option<(Vec2, Vec2)> {
    let gap = seed.reach + HANDLE_GAP * px;
    match field {
        PatternField::Count { .. } => None,
        PatternField::Spacing { second } => {
            let (d, n) = direction_frame(s, kind, second)?;
            let dir = kind.direction(second)?;
            let step = if dir.count > 1 {
                dir.spacing.abs()
            } else {
                0.0
            };
            // A second direction along the first: its arrow beside the row, not on the first's.
            let aside = match kind.direction(false) {
                Some(first) if second && parallel(s, first.axis, dir.axis) => n * gap,
                _ => Vec2::ZERO,
            };
            Some((seed.at + d * (step + gap) + aside, d))
        }
        PatternField::Angle => {
            let t = turn(s, kind, seed, px)?;
            let on = if t.sweep < 0.0 { -1.0 } else { 1.0 };
            let at = t.center + rotate(seed.at - t.center, t.sweep);
            let along = Vec2::from_angle(t.start + t.sweep).perp() * on;
            Some((at + along * gap, along))
        }
    }
}

/// The way a linear direction's spacing is measured: along its line from its first point to
/// its second (a unit vector), whatever the spacing's sign.
pub fn axis_unit(s: &Sketch, kind: &PatternKind, second: bool) -> Option<Vec2> {
    let (a, b) = crate::dimension::line_ends(s, kind.direction(second)?.axis)?;
    (a.distance(b) > 1e-9).then(|| (b - a).normalize())
}

/// The point a circular pattern turns round.
pub fn center_pos(s: &Sketch, kind: &PatternKind) -> Option<Vec2> {
    match *kind {
        PatternKind::Circular { center, .. } => crate::dimension::point_pos(s, center),
        PatternKind::Linear { .. } => None,
    }
}

/// The step dragged values are rounded to, for a drag in which the smallest move that shows is
/// `least` (a pixel or a few, in the value's unit): the next of 1, 2, 5, 10… up from it, so a
/// drag gives round numbers and a hand's tremble changes nothing.
pub fn drag_step(least: f64) -> f64 {
    if !(least.is_finite() && least > 0.0) {
        return 0.0;
    }
    let decade = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|k| k * decade)
        .find(|v| *v >= least * (1.0 - 1e-12))
        .unwrap_or(10.0 * decade)
}

fn rounded(v: f64, step: f64) -> f64 {
    if step > 0.0 {
        // (To the step, and free of the binary dust of the multiplication.)
        ((v / step).round() * step * 1e9).round() / 1e9
    } else {
        v
    }
}

/// The spacing a drag of its handle from `from` to `to` gives one that was `start`: moved by
/// the drag's length along `axis` (see [`axis_unit`]) and rounded to `step`. Dragged back
/// through the seed it is negative: the direction flipped. `None` for a spacing of nothing
/// (the handle on the seed), which the pattern cannot have: the last one stays.
pub fn dragged_spacing(start: f64, axis: Vec2, from: Vec2, to: Vec2, step: f64) -> Option<f64> {
    let v = rounded(start + (to - from).dot(axis), step);
    (v.is_finite() && v.abs() > 1e-6).then_some(v)
}

/// How far (degrees, anticlockwise positive, within half a turn either way) the pointer turned
/// round `center` in one move from `a` to `b`. `None` through the centre. A drag adds its moves
/// up, so it can turn past half a turn without flipping.
pub fn turn_between(center: Vec2, a: Vec2, b: Vec2) -> Option<f64> {
    let (a, b) = (a - center, b - center);
    if a.length() < 1e-9 || b.length() < 1e-9 {
        return None;
    }
    Some(a.cross(b).atan2(a.dot(b)).to_degrees())
}

/// The angle (degrees) a drag of its handle gives one that was `start`, the pointer having
/// turned `turned` degrees round the centre since the drag began (its moves added up,
/// [`turn_between`]): rounded to `step` and kept within a whole turn either way. `None` for
/// no angle at all.
pub fn dragged_angle(start: f64, turned: f64, step: f64) -> Option<f64> {
    let v = rounded(start + turned, step).clamp(-360.0, 360.0);
    (v.is_finite() && v.abs() > 1e-6).then_some(v)
}

/// Whether a pattern's marker and numbers can be read at a zoom of `px_per_mm`: its seed, or
/// the step to its first neighbour, is more than a few pixels on screen. One test for both, so
/// the way to edit a pattern never hides while its numbers show.
pub fn readable(s: &Sketch, kind: &PatternKind, seed: &Seed, px_per_mm: f64) -> bool {
    let step = match *kind {
        PatternKind::Linear { first, second } => std::iter::once(first)
            .chain(second)
            .filter(|d| d.count > 1)
            .map(|d| d.spacing.abs())
            .fold(0.0, f64::max),
        PatternKind::Circular { .. } => turn(s, kind, seed, 0.0).map_or(0.0, |t| {
            t.seed_radius * t.sweep.abs().min(std::f64::consts::PI)
        }),
    };
    seed.reach.max(step) * px_per_mm >= 6.0
}

/// Where a pattern's marker goes: the seed's point it stands beside, how far the seed reaches
/// from it, and the way (a unit vector) the marker is best put: clear of the labels and of the
/// copies.
pub fn marker_place(s: &Sketch, p: &SketchPattern) -> Option<(Vec2, f64, Vec2)> {
    let seed = Seed::of(s, &p.curves, &p.points)?;
    let way = match p.kind {
        PatternKind::Linear { second, .. } => {
            let (d1, n1) = direction_frame(s, &p.kind, false)?;
            match second.and(direction_frame(s, &p.kind, true)) {
                // Two directions: back from both, between the count labels.
                Some((d2, _)) if (d1 + d2).length() > 1e-6 => (-d1 - d2).normalize(),
                Some(_) => -n1,
                // One: across the row from its labels.
                None => -n1,
            }
        }
        PatternKind::Circular { .. } => {
            // Out from the centre and on round, the other way from the count label.
            let t = turn(s, &p.kind, &seed, 0.0)?;
            let out = Vec2::from_angle(t.start);
            let on = out.perp() * if t.sweep < 0.0 { -1.0 } else { 1.0 };
            (out + on).normalize()
        }
    };
    Some((seed.at, seed.reach, way))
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
            rotate: true,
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
            rotate: true,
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
            rotate: true,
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
                rotate: true,
            };
            assert!(stacked.validate(&s).is_err(), "{stacked:?}");
        }
        // 3 × 120° is the full circle, as 3 over 360° is.
        let thirds = PatternKind::Circular {
            center: PointRef::Origin,
            count: 3,
            angle: 120.0,
            equal_spacing: false,
            rotate: true,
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

    /// #346: a circular pattern with Rotate instances cleared moves each copy round the centre
    /// and keeps the seed's orientation (a vertical slot stays vertical all round), the copies
    /// still follow the seed, and the option is written only when cleared.
    #[test]
    fn circular_copies_can_keep_the_seeds_orientation() {
        let mut s = Sketch::new();
        let slot = s.add_line(Vec2::new(10.0, -1.0), Vec2::new(10.0, 1.0));
        let kind = |rotate| PatternKind::Circular {
            center: PointRef::Origin,
            count: 4,
            angle: 360.0,
            equal_spacing: true,
            rotate,
        };
        // (dx, dy) of each line, and where its first end is, rounded.
        let lines = |s: &Sketch| -> Vec<((i64, i64), (i64, i64))> {
            let r = |v: f64| (v * 1e6).round() as i64;
            let mut out: Vec<_> = s
                .curves
                .values()
                .filter_map(|c| match c.kind {
                    CurveKind::Line { a, b } => {
                        let (a, b) = (s.pos(a), s.pos(b));
                        Some(((r(b.x - a.x), r(b.y - a.y)), (r(a.x), r(a.y))))
                    }
                    _ => None,
                })
                .collect();
            out.sort();
            out
        };
        let id = add(&mut s, kind(false), &[slot], &[]).unwrap();
        let got = lines(&s);
        assert_eq!(got.len(), 4);
        // Every copy vertical and 2 long, its first end turned 0°, 90°, 180°, 270° round the
        // origin from (10, −1).
        assert!(got.iter().all(|(d, _)| *d == (0, 2_000_000)), "{got:?}");
        let mut ends: Vec<(i64, i64)> = got.iter().map(|g| g.1).collect();
        ends.sort();
        assert_eq!(
            ends,
            [
                (-10_000_000, 1_000_000),
                (-1_000_000, -10_000_000),
                (1_000_000, 10_000_000),
                (10_000_000, -1_000_000)
            ]
        );
        // Turned (the usual), the copy at 90° lies across.
        edit(&mut s, id, kind(true)).unwrap();
        assert!(
            lines(&s).iter().any(|(d, _)| *d == (-2_000_000, 0)),
            "{:?}",
            lines(&s)
        );
        edit(&mut s, id, kind(false)).unwrap();
        // The seed tilted: every copy tilts the same way and keeps its length.
        let CurveKind::Line { b, .. } = s.curves[slot].kind else {
            unreachable!()
        };
        SketchOp::MovePoints {
            moves: vec![(b, Vec2::new(11.0, 1.0))],
        }
        .apply(&mut s)
        .unwrap();
        let seed_d = {
            let CurveKind::Line { a, b } = s.curves[slot].kind else {
                unreachable!()
            };
            s.pos(b) - s.pos(a)
        };
        assert!(seed_d.x.abs() > 0.1, "the seed tilted: {seed_d:?}");
        for c in s.patterns[id].copies() {
            let CurveKind::Line { a, b } = s.curves[c].kind else {
                unreachable!()
            };
            let d = s.pos(b) - s.pos(a);
            assert!(d.distance(seed_d) < 1e-6, "{d:?} vs the seed's {seed_d:?}");
        }
        // The seed moved by its anchor (the line's first end): each copy's first end goes to
        // that point turned by its instance's angle.
        let CurveKind::Line { a, .. } = s.curves[slot].kind else {
            unreachable!()
        };
        SketchOp::MovePoints {
            moves: vec![(a, Vec2::new(12.0, -2.0))],
        }
        .apply(&mut s)
        .unwrap();
        let p = s.pos(a);
        for inst in s.patterns[id].instances.clone() {
            let CurveKind::Line { a: qa, .. } = s.curves[inst.curves[0]].kind else {
                unreachable!()
            };
            let turn = std::f64::consts::FRAC_PI_2 * inst.i as f64;
            let want = Vec2::new(
                p.x * turn.cos() - p.y * turn.sin(),
                p.x * turn.sin() + p.y * turn.cos(),
            );
            assert!(
                s.pos(qa).distance(want) < 1e-6,
                "instance {}: {:?}, not {want:?}",
                inst.i,
                s.pos(qa)
            );
        }
        // A seed whose anchor is the centre would put every copy on it.
        let mut t = Sketch::new();
        let round = hole(&mut t, 0.0, 0.0);
        assert!(add(&mut t, kind(false), &[round], &[]).is_err());
        assert!(add(&mut t, kind(true), &[round], &[]).is_ok());
        // A seed sharing the centre point would turn about it anyway.
        let mut t = Sketch::new();
        let spoke = t.add_line(Vec2::new(10.0, 0.0), Vec2::new(0.0, 0.0));
        let CurveKind::Line { b: hub, .. } = t.curves[spoke].kind else {
            unreachable!()
        };
        let about = |rotate| PatternKind::Circular {
            center: PointRef::Point(hub),
            count: 3,
            angle: 360.0,
            equal_spacing: true,
            rotate,
        };
        assert!(add(&mut t, about(false), &[spoke], &[]).is_err());
        assert!(add(&mut t, about(true), &[spoke], &[]).is_ok());
        // Written only when cleared, and read back.
        let text = ron::to_string(&kind(true)).unwrap();
        assert!(!text.contains("rotate"), "{text}");
        let text = ron::to_string(&kind(false)).unwrap();
        assert!(text.contains("rotate"), "{text}");
        assert_eq!(ron::from_str::<PatternKind>(&text).unwrap(), kind(false));
    }

    fn linear(count: u32, spacing: f64, second: Option<(u32, f64)>) -> PatternKind {
        PatternKind::Linear {
            first: Direction {
                axis: CurveRef::XAxis,
                spacing,
                count,
                centered: false,
            },
            second: second.map(|(count, spacing)| Direction {
                axis: CurveRef::YAxis,
                spacing,
                count,
                centered: false,
            }),
        }
    }

    /// #346: a pattern's numbers as the sketch shows them: a count per direction, a spacing
    /// where there is more than one instance, a circular pattern's count and angle.
    #[test]
    fn the_fields_a_pattern_shows() {
        use PatternField::*;
        assert_eq!(
            linear(4, 10.0, None).fields(),
            [Count { second: false }, Spacing { second: false }]
        );
        assert_eq!(
            linear(4, 10.0, Some((3, 8.0))).fields(),
            [
                Count { second: false },
                Spacing { second: false },
                Count { second: true },
                Spacing { second: true }
            ]
        );
        // A second direction of one instance (in the dialog): its count only.
        assert_eq!(
            linear(4, 10.0, Some((1, 8.0))).fields(),
            [
                Count { second: false },
                Spacing { second: false },
                Count { second: true }
            ]
        );
        let round = PatternKind::Circular {
            center: PointRef::Origin,
            count: 6,
            angle: 360.0,
            equal_spacing: true,
            rotate: true,
        };
        assert_eq!(round.fields(), [Count { second: false }, Angle]);
        assert_eq!(round.value(Angle), Some(360.0));
        assert_eq!(round.value(Count { second: false }), Some(6.0));
        assert_eq!(round.value(Spacing { second: false }), None);
        assert_eq!(
            linear(4, 10.0, Some((3, 8.0))).value(Spacing { second: true }),
            Some(8.0)
        );
    }

    /// #346: a number set from the sketch edits the pattern as its dialog would: the copies
    /// made again, a count of 1 everywhere deleting the pattern, a value it cannot have
    /// refused with the pattern left as it was.
    #[test]
    fn setting_a_field_edits_or_deletes_the_pattern() {
        use PatternField::*;
        let mut s = Sketch::new();
        let seed = hole(&mut s, 0.0, 0.0);
        let id = add(&mut s, linear(4, 10.0, Some((3, 8.0))), &[seed], &[]).unwrap();
        assert_eq!(s.curves.len(), 12);
        // The first count.
        let op = set_field(&s, id, Count { second: false }, 6.0).unwrap();
        assert!(matches!(op, SketchOp::EditPattern { .. }));
        op.apply(&mut s).unwrap();
        assert_eq!(s.curves.len(), 18);
        // The second spacing.
        set_field(&s, id, Spacing { second: true }, 20.0)
            .unwrap()
            .apply(&mut s)
            .unwrap();
        let top = s.points.values().map(|p| p.pos.y).fold(f64::MIN, f64::max);
        assert!((top - 40.0).abs() < 1e-9);
        // The second count to 1: the direction goes, the pattern stays.
        set_field(&s, id, Count { second: true }, 1.0)
            .unwrap()
            .apply(&mut s)
            .unwrap();
        assert_eq!(s.curves.len(), 6);
        assert_eq!(s.patterns[id].kind, linear(6, 10.0, None));
        // No spacing, no such field, not a number: refused.
        assert!(set_field(&s, id, Spacing { second: false }, 0.0).is_err());
        assert!(set_field(&s, id, Spacing { second: true }, 5.0).is_err());
        assert!(set_field(&s, id, Angle, 30.0).is_err());
        assert!(set_field(&s, id, Count { second: false }, f64::NAN).is_err());
        assert_eq!(s.curves.len(), 6);
        // The last count to 1: the pattern is deleted, its seed kept.
        let op = set_field(&s, id, Count { second: false }, 1.0).unwrap();
        assert_eq!(op, SketchOp::DeletePattern { id });
        op.apply(&mut s).unwrap();
        assert!(s.patterns.is_empty());
        assert_eq!(s.curves.keys().collect::<Vec<_>>(), [seed]);

        // A circular pattern's angle; one that stacks its instances is refused.
        let bolt = hole(&mut s, 10.0, 0.0);
        let round = PatternKind::Circular {
            center: PointRef::Origin,
            count: 4,
            angle: 360.0,
            equal_spacing: true,
            rotate: true,
        };
        let id = add(&mut s, round, &[bolt], &[]).unwrap();
        set_field(&s, id, Angle, 90.0)
            .unwrap()
            .apply(&mut s)
            .unwrap();
        let low = s.points.values().map(|p| p.pos.x).fold(f64::MAX, f64::min);
        assert!(
            low.abs() < 1e-9,
            "the last instance a quarter turn on: {low}"
        );
        assert!(set_field(&s, id, Angle, 0.0).is_err());
        assert!(set_field(&s, id, Angle, 1080.0).is_err());
    }

    /// #346: where the numbers are drawn: the spacing as a dimension from the seed's centre to
    /// its first neighbour's, on the side away from the second direction; the count beside
    /// the seed with its arrow on the seed's rim; the angle as an arc round the centre.
    #[test]
    fn the_labels_are_laid_out_from_the_seed() {
        use crate::dimension::LayoutStyle;
        use PatternField::*;
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 3.0);
        let st = LayoutStyle::new(10.0, (15.0, 6.5));
        let kind = linear(4, 10.0, Some((3, 8.0)));
        let sd = Seed::of(&s, &[seed], &[]).unwrap();
        assert_eq!(sd.at, Vec2::new(5.0, 3.0));
        assert!((sd.reach - 2.0).abs() < 1e-9);
        let lay = field_layout(&s, &kind, &sd, Spacing { second: false }, st).unwrap();
        // The arrowheads at the seed's x and its neighbour's, below the row (the second
        // direction goes up): 2 mm of hole and 24 px (2.4 mm) down.
        let mut tips: Vec<Vec2> = lay.arrows.iter().map(|(t, _)| *t).collect();
        tips.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert!(tips[0].distance(Vec2::new(5.0, -1.4)) < 1e-9, "{tips:?}");
        assert!(tips[1].distance(Vec2::new(15.0, -1.4)) < 1e-9, "{tips:?}");
        // The second direction's: left of the column.
        let lay = field_layout(&s, &kind, &sd, Spacing { second: true }, st).unwrap();
        assert!(lay.arrows.iter().all(|(t, _)| (t.x - 0.6).abs() < 1e-9));
        // A negative spacing measures the other way, still below.
        let back = linear(4, -10.0, None);
        let lay = field_layout(&s, &back, &sd, Spacing { second: false }, st).unwrap();
        let xs: Vec<f64> = lay.arrows.iter().map(|(t, _)| t.x).collect();
        assert!(xs.iter().any(|x| (x + 5.0).abs() < 1e-9), "{xs:?}");
        assert!(lay.arrows.iter().all(|(t, _)| (t.y + 1.4).abs() < 1e-9));
        // The counts: one each, apart, their arrows on the hole's rim.
        let c1 = field_layout(&s, &kind, &sd, Count { second: false }, st).unwrap();
        let c2 = field_layout(&s, &kind, &sd, Count { second: true }, st).unwrap();
        assert!(c1.label.distance(c2.label) > 2.0);
        for c in [&c1, &c2] {
            let (tip, _) = c.arrows[0];
            assert!((tip.distance(sd.at) - 2.0).abs() < 0.01, "{tip:?}");
            assert!(c.label.x < 5.0 && c.label.y < 3.0);
        }
        // The marker: back from both directions too, between them.
        let id = add(&mut s, kind, &[seed], &[]).unwrap();
        let (at, reach, way) = marker_place(&s, &s.patterns[id]).unwrap();
        assert_eq!(at, sd.at);
        assert!((reach - 2.0).abs() < 1e-9);
        assert!(way.distance(Vec2::new(-1.0, -1.0).normalize()) < 1e-9);
        // One direction: across the row from the labels.
        edit(&mut s, id, linear(4, 10.0, None)).unwrap();
        let (_, _, way) = marker_place(&s, &s.patterns[id]).unwrap();
        assert!(way.distance(Vec2::new(0.0, 1.0)) < 1e-9);

        // Circular, 4 over 90° with Equal spacing: the arc spans the 90°; without, a step.
        let mut s = Sketch::new();
        let bolt = hole(&mut s, 30.0, 0.0);
        let sd = Seed::of(&s, &[bolt], &[]).unwrap();
        let mut round = PatternKind::Circular {
            center: PointRef::Origin,
            count: 4,
            angle: 90.0,
            equal_spacing: true,
            rotate: true,
        };
        let sweep = |k: &PatternKind| -> f64 {
            let lay = field_layout(&s, k, &sd, Angle, st).unwrap();
            assert!(lay.arcs.iter().all(|a| a.center == Vec2::ZERO));
            // (The arc is in pieces either side of the value.)
            let a = lay.arcs.first().unwrap();
            let b = lay.arcs.last().unwrap();
            (b.start_angle + b.sweep - a.start_angle).to_degrees()
        };
        assert!((sweep(&round) - 90.0).abs() < 1e-6);
        if let PatternKind::Circular { equal_spacing, .. } = &mut round {
            *equal_spacing = false;
        }
        assert!((sweep(&round) - 90.0).abs() < 1e-6);
        if let PatternKind::Circular { angle, .. } = &mut round {
            *angle = 20.0;
        }
        assert!((sweep(&round) - 20.0).abs() < 1e-6);
        let c = field_layout(&s, &round, &sd, Count { second: false }, st).unwrap();
        assert!(c.label.x > 32.0 && c.label.y < 0.0, "{:?}", c.label);
    }

    /// #346: the drag arrows' arithmetic: a spacing follows its handle along the direction,
    /// rounded to the drag's step, goes negative back through the seed, and is never nothing;
    /// an angle turns with its handle round the centre.
    #[test]
    fn dragging_a_handle_sets_the_spacing_or_the_angle() {
        let x = Vec2::new(1.0, 0.0);
        let at = |x: f64| Vec2::new(x, 3.0);
        assert_eq!(
            dragged_spacing(10.0, x, at(24.0), at(29.02), 0.5),
            Some(15.0)
        );
        // Across the direction: nothing.
        assert_eq!(
            dragged_spacing(10.0, x, at(24.0), Vec2::new(24.0, 40.0), 0.5),
            Some(10.0)
        );
        // Back through the seed: the other way.
        assert_eq!(
            dragged_spacing(15.0, x, at(29.0), at(2.0), 0.5),
            Some(-12.0)
        );
        // Onto the seed: held.
        assert_eq!(dragged_spacing(10.0, x, at(24.0), at(14.1), 0.5), None);
        // A direction line the other way round measures the other way.
        assert_eq!(
            dragged_spacing(10.0, -x, at(24.0), at(29.0), 1.0),
            Some(5.0)
        );
        // Unrounded.
        assert_eq!(
            dragged_spacing(10.0, x, at(0.0), at(0.25), 0.0),
            Some(10.25)
        );
        // The step: the next of 1, 2, 5 up from a few pixels.
        assert_eq!(drag_step(0.33), 0.5);
        assert_eq!(drag_step(1.0), 1.0);
        assert_eq!(drag_step(1.2), 2.0);
        assert_eq!(drag_step(7.0), 10.0);
        assert_eq!(drag_step(0.0), 0.0);

        let o = Vec2::ZERO;
        let on = |deg: f64| Vec2::from_angle(deg.to_radians()) * 30.0;
        let near = |a: Option<f64>, b: f64| a.is_some_and(|a| (a - b).abs() < 1e-9);
        assert!(near(turn_between(o, on(30.0), on(45.2)), 15.2));
        assert!(near(turn_between(o, on(30.0), on(-20.0)), -50.0));
        assert_eq!(turn_between(o, on(30.0), o), None);
        assert!(near(dragged_angle(30.0, 15.2, 1.0), 45.0));
        assert!(near(dragged_angle(30.0, -50.0, 1.0), -20.0));
        // No more than a whole turn; not none.
        assert!(near(dragged_angle(360.0, 20.0, 1.0), 360.0));
        assert!(near(dragged_angle(360.0, -90.0, 1.0), 270.0));
        assert_eq!(dragged_angle(30.0, -29.8, 1.0), None);
        // Past half a turn, move by move: 185° on from 30° is 215°, not -145°.
        let mut turned = 0.0;
        for k in 0..37 {
            let (a, b) = (30.0 + 5.0 * k as f64, 35.0 + 5.0 * k as f64);
            turned += turn_between(o, on(a), on(b)).unwrap();
        }
        assert!(near(dragged_angle(30.0, turned, 1.0), 215.0), "{turned}");

        // Where the handles stand: beyond the first neighbour, pointing on; the second
        // direction's at the seed while it has one instance.
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 3.0);
        let sd = Seed::of(&s, &[seed], &[]).unwrap();
        let kind = linear(4, 10.0, Some((1, 8.0)));
        let (base, dir) =
            handle(&s, &kind, &sd, PatternField::Spacing { second: false }, 0.1).unwrap();
        assert!(base.distance(Vec2::new(17.8, 3.0)) < 1e-9, "{base:?}");
        assert_eq!(dir, x);
        let (base, dir) =
            handle(&s, &kind, &sd, PatternField::Spacing { second: true }, 0.1).unwrap();
        assert!(base.distance(Vec2::new(5.0, 5.8)) < 1e-9, "{base:?}");
        assert_eq!(dir, Vec2::new(0.0, 1.0));
        assert!(handle(&s, &kind, &sd, PatternField::Count { second: false }, 0.1).is_none());
        assert_eq!(axis_unit(&s, &linear(4, -10.0, None), false), Some(x));
        // A negative spacing: on the other side, pointing that way.
        let (base, dir) = handle(
            &s,
            &linear(4, -10.0, None),
            &sd,
            PatternField::Spacing { second: false },
            0.1,
        )
        .unwrap();
        assert!(base.distance(Vec2::new(-7.8, 3.0)) < 1e-9, "{base:?}");
        assert_eq!(dir, -x);
        // Circular, a step of 90° without Equal spacing: beyond the next instance, along the turn.
        let round = PatternKind::Circular {
            center: PointRef::Origin,
            count: 3,
            angle: 90.0,
            equal_spacing: false,
            rotate: true,
        };
        let bolt = hole(&mut s, 30.0, 0.0);
        let sd = Seed::of(&s, &[bolt], &[]).unwrap();
        let (base, dir) = handle(&s, &round, &sd, PatternField::Angle, 0.1).unwrap();
        assert!(base.distance(Vec2::new(-2.8, 30.0)) < 1e-9, "{base:?}");
        assert!(dir.distance(Vec2::new(-1.0, 0.0)) < 1e-9);
        assert_eq!(center_pos(&s, &round), Some(Vec2::ZERO));
    }

    /// #346: a second direction along the first. With none picked it defaults across the
    /// first (X when the first runs along Y); both in use along one line, the second's labels
    /// and arrow go to the other side of the row.
    #[test]
    fn a_second_direction_along_the_first_is_kept_apart() {
        use PatternField::*;
        let mut s = Sketch::new();
        let up = s.add_line(Vec2::new(40.0, 0.0), Vec2::new(40.0, 10.0));
        assert_eq!(default_second_axis(&s, CurveRef::XAxis), CurveRef::YAxis);
        assert_eq!(default_second_axis(&s, CurveRef::YAxis), CurveRef::XAxis);
        assert_eq!(
            default_second_axis(&s, CurveRef::Curve(up)),
            CurveRef::XAxis
        );
        assert!(parallel(&s, CurveRef::Curve(up), CurveRef::YAxis));
        assert!(!parallel(&s, CurveRef::Curve(up), CurveRef::XAxis));

        let seed = hole(&mut s, 5.0, 3.0);
        let sd = Seed::of(&s, &[seed], &[]).unwrap();
        let st = crate::dimension::LayoutStyle::new(10.0, (9.0, 6.5));
        let dir = |spacing, count| Direction {
            axis: CurveRef::YAxis,
            spacing,
            count,
            centered: false,
        };
        let kind = PatternKind::Linear {
            first: dir(10.0, 3),
            second: Some(dir(25.0, 2)),
        };
        let c1 = field_layout(&s, &kind, &sd, Count { second: false }, st).unwrap();
        let c2 = field_layout(&s, &kind, &sd, Count { second: true }, st).unwrap();
        assert!(
            c1.label.x < 5.0 && c2.label.x > 5.0,
            "{:?} {:?}",
            c1.label,
            c2.label
        );
        let (h1, _) = handle(&s, &kind, &sd, Spacing { second: false }, 0.1).unwrap();
        let (h2, _) = handle(&s, &kind, &sd, Spacing { second: true }, 0.1).unwrap();
        assert!((h1.x - 5.0).abs() < 1e-9 && h2.x > 7.0, "{h1:?} {h2:?}");
    }

    /// #346: the marker and the numbers show by one test: while the seed or its first step is
    /// more than a few pixels.
    #[test]
    fn a_pattern_is_readable_until_it_is_a_few_pixels() {
        let mut s = Sketch::new();
        let seed = hole(&mut s, 5.0, 3.0);
        let sd = Seed::of(&s, &[seed], &[]).unwrap();
        let kind = linear(4, 10.0, None);
        assert!(readable(&s, &kind, &sd, 4.0));
        assert!(readable(&s, &kind, &sd, 0.7));
        assert!(!readable(&s, &kind, &sd, 0.5));
        // (One instance: by the seed alone.)
        assert!(!readable(&s, &linear(1, 10.0, None), &sd, 2.0));
    }
}

#[cfg(test)]
mod big_tests {
    use super::*;
    use crate::solve::{Status, analyze};

    /// A grid of `n` × `n` copies of one lone point (a layout of places to insert instances
    /// on), its seed fixed when `fixed`.
    fn grid(n: u32, fixed: bool) -> Sketch {
        let mut s = Sketch::new();
        let seed = s.add_point(Vec2::new(0.0, 0.0));
        if fixed {
            s.add_constraint(crate::Constraint::FixPoint(PointRef::Point(seed)));
        }
        let dir = |axis, count| Direction {
            axis,
            spacing: 1000.0,
            count,
            centered: false,
        };
        let kind = PatternKind::Linear {
            first: dir(CurveRef::XAxis, n),
            second: Some(dir(CurveRef::YAxis, n)),
        };
        add(&mut s, kind, &[], &[seed]).unwrap();
        s
    }

    /// The definition status of a big pattern of points comes back quickly: the analysis is
    /// not cubic in the number of copies (a 50 × 50 grid froze the app for minutes).
    #[test]
    fn a_big_pattern_of_points_is_analysed_quickly() {
        for (n, fixed) in [(10, false), (30, false), (50, true), (50, false)] {
            let s = grid(n, fixed);
            assert_eq!(s.points.len(), (n * n) as usize);
            let t = std::time::Instant::now();
            let a = analyze(&s);
            let took = t.elapsed();
            let want = if fixed { Status::Full } else { Status::Under };
            assert!(
                a.points.values().all(|st| *st == want),
                "{n}: {:?}",
                a.points.values().next()
            );
            assert_eq!(a.dof, if fixed { 0 } else { 2 });
            assert!(took.as_secs_f64() < 2.0, "{n} x {n}: analyze took {took:?}");
        }
    }
}
