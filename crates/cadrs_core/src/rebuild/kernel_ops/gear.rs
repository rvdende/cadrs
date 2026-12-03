//! Rebuilding the Gear feature (`crate::gear`): its plan's sections swept (extruded, or swept
//! along the axis with a twist and a scale) and either joined into the gear, cut from its
//! blank, or cut from the part the picked face is on. A child of `rebuild::kernel_ops`.

use super::*;
use cadrs_kernel::naming::{self, BodyNames};
use cadrs_kernel::{
    Axis, BodyKind, Curve2, Extent, Kernel, LoftEnd, LoftSection, LoftSpec, Loop, OpResult,
    PathCurve, Plane, Profile, Region, RigidStep, SolidMotion, SweepControl, SweepLaw, SweepSpec,
};
use nalgebra::{Point2, Point3, Unit, Vector3};

use crate::document::FaceRef;
use crate::gear::{
    self, Blank, Frame, GearFeature, Generated, Piece, Region2, Revolved, Seg, Sweep, Thread,
};

fn v(a: Vec3) -> Vector3<f64> {
    Vector3::new(a[0], a[1], a[2])
}

fn plane(f: &Frame) -> Plane {
    Plane {
        origin: Point3::from(f.origin),
        x_dir: Unit::new_normalize(v(f.x)),
        normal: Unit::new_normalize(v(f.normal)),
    }
}

/// A section's loop as kernel curves, each with a source of its own (`next` counts them over
/// the whole feature, so every face it makes has its own name).
fn kernel_loop(l: &[Seg], next: &mut u64) -> Loop {
    let p = |q: [f64; 2]| Point2::new(q[0], q[1]);
    let curves = l
        .iter()
        .map(|s| {
            *next += 1;
            let source = Some(*next);
            match s {
                Seg::Line { a, b } => Curve2::Line {
                    a: p(*a),
                    b: p(*b),
                    source,
                },
                Seg::Arc {
                    center,
                    radius,
                    start,
                    sweep,
                } => Curve2::Arc {
                    center: p(*center),
                    radius: *radius,
                    start_angle: *start,
                    sweep: *sweep,
                    source,
                },
                Seg::Spline { knots, poles } => Curve2::Spline {
                    degree: 3,
                    knots: knots.clone(),
                    poles: poles.iter().map(|q| p(*q)).collect(),
                    weights: Vec::new(),
                    source,
                },
                Seg::Circle { center, radius } => Curve2::Circle {
                    center: p(*center),
                    radius: *radius,
                    source,
                },
            }
        })
        .collect();
    Loop { curves }
}

fn kernel_regions(regions: &[Region2], next: &mut u64) -> Vec<Region> {
    regions
        .iter()
        .map(|r| {
            *next += 1;
            let source = Some(*next);
            Region {
                outer: kernel_loop(&r.outer, next),
                holes: r.holes.iter().map(|h| kernel_loop(h, next)).collect(),
                source,
            }
        })
        .collect()
}

fn polygon(points: &[[f64; 2]]) -> Region2 {
    Region2 {
        outer: (0..points.len())
            .map(|i| Seg::Line {
                a: points[i],
                b: points[(i + 1) % points.len()],
            })
            .collect(),
        holes: Vec::new(),
    }
}

/// The part and the index of its solid's face a gear's face reference names (by name on any
/// part first, then where the face was).
fn gear_face<'a>(state: &'a State, f: &FaceRef) -> Option<(&'a PartState, usize)> {
    let candidates: Vec<&PartState> = state
        .part(f.part)
        .into_iter()
        .chain(state.parts.iter().filter(|p| p.part.id != f.part))
        .collect();
    for by_name in [true, false] {
        for part in &candidates {
            if part.body.is_none() {
                continue;
            }
            let Ok((i, how)) = part.part.solid.resolve_face(&f.face, None, Some(f.seed)) else {
                continue;
            };
            if by_name && how == cadrs_kernel::naming::Match::Geometric {
                continue;
            }
            return Some((part, i));
        }
    }
    None
}

/// A sweep of a gear's plan as the kernel takes it: its profile, its path and how the profile
/// keeps its orientation, and its law. Also whether it is a plain extrude, and how long.
fn sweep_parts(s: &Sweep, next: &mut u64) -> (Profile, SweepSpec, SweepLaw, Option<f64>) {
    let profile = Profile::new(plane(&s.frame), kernel_regions(&s.regions, next));
    let travel = v(s.travel);
    let length = travel.norm();
    let straight = travel.cross(&v(s.frame.normal)).norm() < 1e-12 * length.max(1.0);
    let law = SweepLaw {
        twist: s.twist,
        scale: s.scale,
        spiral: s.spiral,
    };
    let from = Point3::from(s.frame.origin);
    let spec = SweepSpec {
        body: BodyKind::Solid,
        path: vec![PathCurve::Bezier3 {
            poles: vec![from, from + travel],
            weights: Vec::new(),
        }],
        // Leaning (a rack's helical teeth): the section stays as drawn.
        control: if straight {
            SweepControl::None
        } else {
            SweepControl::KeepOrientation
        },
        corners: Default::default(),
        faces: Vec::new(),
    };
    let extrude = (law.is_identity() && straight).then_some(length);
    (profile, spec, law, extrude)
}

/// A Fast preview's mesh as a new part with no kernel body.
/// An output of `state` as it is (no part added yet).
fn preview_part_none(state: &Arc<State>) -> Output {
    Output {
        state: state.clone(),
        error: None,
        warning: None,
        contacts: None,
        owned: Vec::new(),
        stage: None,
        axis: None,
        arrows: Vec::new(),
        dots: None,
        uses: Vec::new(),
    }
}

fn preview_part(id: FeatureId, m: &gear::preview::Mesh, index: u32, state: &Arc<State>) -> Output {
    use crate::solid::{FaceName, FaceOrigin, Solid, SolidFace};
    let mut solid = Solid {
        positions: m.positions.clone(),
        normals: m.normals.clone(),
        indices: m.indices.clone(),
        ..Default::default()
    };
    solid.faces.push(SolidFace {
        name: FaceName::new(
            id.0,
            FaceOrigin::Side {
                region: 0,
                curve: 0,
            },
        ),
        plane: None,
        first_triangle: 0,
        triangle_count: m.indices.len() / 3,
        loops: Vec::new(),
        center: None,
        axis: None,
        area: None,
        kind: None,
        radius: None,
        fillet_radius: None,
    });
    let mut next = (**state).clone();
    next.next_part += 1;
    next.parts.push(PartState {
        part: Arc::new(Part {
            id: PartId::new(id, index),
            feature: id,
            name: format!("Part {}", next.next_part),
            kind: PartKind::Solid,
            palette: next.next_part + next.next_surface - 1,
            solid: Arc::new(solid).into(),
            mass: None,
            features: vec![id],
            source: None,
            derived: None,
        }),
        body: None,
        names: Arc::default(),
    });
    Output {
        state: Arc::new(next),
        error: None,
        warning: None,
        contacts: None,
        owned: Vec::new(),
        stage: None,
        axis: None,
        arrows: Vec::new(),
        dots: None,
        uses: Vec::new(),
    }
}

impl Rebuilder {
    /// One sweep of a gear's plan.
    fn gear_sweep(&mut self, s: &Sweep, next: &mut u64) -> cadrs_kernel::Result<OpResult> {
        let (profile, spec, law, extrude) = sweep_parts(s, next);
        match extrude {
            Some(length) => self.kernel.extrude(&profile, Extent::Blind(length)),
            None => self.kernel.sweep_with_law(&profile, &spec, &law),
        }
    }

    /// The solid a gear's teeth are cut from.
    fn gear_blank(&mut self, b: &Blank, next: &mut u64) -> cadrs_kernel::Result<OpResult> {
        match b {
            Blank::Revolve { frame, polygon: p } => {
                let profile = Profile::new(plane(frame), kernel_regions(&[polygon(p)], next));
                let axis = Axis {
                    origin: Point3::from(frame.origin),
                    dir: Unit::new_normalize(v(frame.y())),
                };
                self.kernel.revolve(&profile, axis, std::f64::consts::TAU)
            }
            Blank::Extrude {
                frame,
                polygon: p,
                depth,
            } => {
                let profile = Profile::new(plane(frame), kernel_regions(&[polygon(p)], next));
                self.kernel.extrude(&profile, Extent::Blind(*depth))
            }
        }
    }

    /// A solid of revolution of a generated gear's plan, named as the feature's.
    fn gear_revolved(
        &mut self,
        r: &Revolved,
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        let profile = Profile::new(
            plane(&r.frame),
            kernel_regions(std::slice::from_ref(&r.region), next),
        );
        let axis = Axis {
            origin: Point3::from(r.frame.origin),
            dir: Unit::new_normalize(v(r.frame.y())),
        };
        let made = self.kernel.revolve(&profile, axis, std::f64::consts::TAU)?;
        let mut body = self.name_new(state, op, &made)?;
        if let Some((o, a, angle)) = r.turn {
            let about = Axis {
                origin: Point3::from(o),
                dir: Unit::new_normalize(v(a)),
            };
            let turned = self
                .kernel
                .transform_motion(body.0, &cadrs_kernel::Motion::rotation(&about, angle))?;
            self.kernel.release(body.0);
            body = self.name_new(state, op, &turned)?;
        }
        Ok(body)
    }

    /// A thread of a generated gear's plan: its section carried along its helix.
    fn gear_thread(
        &mut self,
        t: &Thread,
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        let (o, d, x) = (Point3::from(t.origin), v(t.dir), v(t.x));
        let plane = Plane::new(o, x, x.cross(&d));
        let section = Region2 {
            outer: (0..t.section.len())
                .map(|i| Seg::Line {
                    a: t.section[i],
                    b: t.section[(i + 1) % t.section.len()],
                })
                .collect(),
            holes: Vec::new(),
        };
        let profile = Profile::new(plane, kernel_regions(&[section], next));
        let helix = cadrs_kernel::Helix {
            axis: Axis {
                origin: o,
                dir: Unit::new_normalize(d),
            },
            x: Unit::new_normalize(x),
            r0: t.radius,
            r1: t.radius,
            height: t.lead * t.turns.abs(),
            turns: t.turns,
            start_angle: 0.0,
        };
        let made = self
            .kernel
            .sweep_with(&profile, &SweepSpec::solid(helix.path()))?;
        self.name_new(state, op, &made)
    }

    /// One piece of a generated gear's plan.
    fn gear_piece(
        &mut self,
        p: &Piece,
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        match p {
            Piece::Revolved(r) => self.gear_revolved(r, state, op, next),
            Piece::Thread(t) => self.gear_thread(t, state, op, next),
        }
    }

    /// The common part of some pieces.
    fn gear_common(
        &mut self,
        pieces: &[Piece],
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        let mut made: Vec<(BodyId, BodyNames)> = Vec::new();
        for p in pieces {
            match self.gear_piece(p, state, op, next) {
                Ok(b) => made.push(b),
                Err(e) => {
                    for (b, _) in made {
                        self.kernel.release(b);
                    }
                    return Err(e);
                }
            }
        }
        let first = made.remove(0);
        if made.is_empty() {
            return Ok(first);
        }
        let others: Vec<BodyId> = made.iter().map(|(b, _)| *b).collect();
        let common = self
            .kernel
            .boolean(cadrs_kernel::BoolOp::Intersect, first.0, &others);
        let named = common.and_then(|r| {
            let body = r.bodies[0];
            let mut inputs = vec![(first.0, &first.1)];
            inputs.extend(made.iter().map(|(b, n)| (*b, n)));
            Ok((
                body,
                naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
            ))
        });
        for b in others.into_iter().chain([first.0]) {
            self.kernel.release(b);
        }
        named
    }

    /// A gear made of solids (a worm): the union of each list's common part, one at a time in
    /// order (a worm's threads, then its core: cut by them all at once, its cylinder splits
    /// cleanly into the bands between them; joined to them one by one it doesn't).
    fn gear_made(
        &mut self,
        lists: &[Vec<Piece>],
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        let mut at: Option<(BodyId, BodyNames)> = None;
        for l in lists {
            let piece = match self.gear_common(l, state, op, next) {
                Ok(b) => b,
                Err(e) => {
                    if let Some((b, _)) = at {
                        self.kernel.release(b);
                    }
                    return Err(e);
                }
            };
            let Some(so_far) = at.take() else {
                at = Some(piece);
                continue;
            };
            let united = self
                .kernel
                .boolean(cadrs_kernel::BoolOp::Union, so_far.0, &[piece.0])
                .and_then(|r| {
                    let body = r.bodies[0];
                    let inputs = [(so_far.0, &so_far.1), (piece.0, &piece.1)];
                    Ok((
                        body,
                        naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
                    ))
                });
            self.kernel.release(so_far.0);
            self.kernel.release(piece.0);
            at = Some(united?);
        }
        at.ok_or(cadrs_kernel::KernelError::Unsupported(
            "a gear of no solids",
        ))
    }

    /// A generated gear (a hypoid pair's member): its blank less its tool rolled through it at
    /// every tooth.
    /// A generated gear, as well as it can be made: its blank less its tool rolled through it
    /// at every tooth, else (where that cut can't be made exactly) its fallback tool's, else
    /// its blank alone; with why where it isn't the first (a warning, not a failure). With
    /// `preview` its blank alone, at once.
    fn gear_generated(
        &mut self,
        g: &Generated,
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
        preview: bool,
    ) -> cadrs_kernel::Result<((BodyId, BodyNames), Option<String>)> {
        if preview {
            return Ok((
                self.gear_revolved(&g.blank, state, op, next)?,
                Some(
                    "Fast preview: only the blank is shown, its teeth couldn't be followed here"
                        .into(),
                ),
            ));
        }
        // The roll as planned, else longer or shorter (a short one leaves the tool in the blank
        // at its ends; a long one brings a big cutter round into a small member again, and is
        // harder to follow), the generated motion's turns kept in step.
        let rolled = |by: f64| Generated {
            turns: g.turns.map(|(o, a, from, to)| (o, a, from * by, to * by)),
            ..g.clone()
        };
        // (A member that turns far over the roll, a small pinion, the shorter roll first.)
        let far = (g.turns[1].3 - g.turns[1].2).abs() / 2.0 > 125f64.to_radians();
        let rolls: Vec<Generated> = if g.starts > 1 || g.copies <= 1 {
            vec![g.clone()]
        } else if far {
            gear::ROLLS.iter().rev().map(|&by| rolled(by)).collect()
        } else {
            gear::ROLLS.iter().map(|&by| rolled(by)).collect()
        };
        let mut first_err = None;
        for r in &rolls {
            match self.gear_cut(r, &r.tool, state, op, next) {
                Ok(b) => return Ok((b, None)),
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
        let first_err = first_err.expect("a roll was tried");
        if let Some(tool) = &g.fallback {
            for r in &rolls {
                if let Ok(b) = self.gear_cut(r, tool, state, op, next) {
                    return Ok((
                        b,
                        Some(
                            "The teeth's root fillets are left sharp here: the rounded cutter's cut couldn't be made exactly"
                                .into(),
                        ),
                    ));
                }
            }
        }
        Ok((
            self.gear_revolved(&g.blank, state, op, next)?,
            Some(format!(
                "Only the blank is shown: the teeth couldn't be cut exactly here ({first_err})"
            )),
        ))
    }

    /// A generated gear's blank less `tool` rolled through it at every tooth.
    fn gear_cut(
        &mut self,
        g: &Generated,
        tool_pieces: &[Piece],
        state: &State,
        op: cadrs_kernel::OpId,
        next: &mut u64,
    ) -> cadrs_kernel::Result<(BodyId, BodyNames)> {
        let mut at = self.gear_revolved(&g.blank, state, op, next)?;
        let tool = match self.gear_common(tool_pieces, state, op, next) {
            Ok(t) => t,
            Err(e) => {
                self.kernel.release(at.0);
                return Err(e);
            }
        };
        let step = |(o, a, from, to): (Vec3, Vec3, f64, f64)| {
            RigidStep::turn(
                Axis {
                    origin: Point3::from(o),
                    dir: Unit::new_normalize(v(a)),
                },
                from,
                to,
            )
        };
        let motion = SolidMotion::rigid(vec![step(g.turns[0]), step(g.turns[1])]);
        let (o, a, ..) = g.turns[0];
        let tool_axis = Axis {
            origin: Point3::from(o),
            dir: Unit::new_normalize(v(a)),
        };
        // Each start of the tool (a hob's), a whole turn over the starts apart about its axis.
        for k in 0..g.starts.max(1) {
            let turned = if k == 0 {
                Ok(tool.0)
            } else {
                let angle = std::f64::consts::TAU * k as f64 / g.starts as f64;
                self.kernel
                    .transform_motion(tool.0, &cadrs_kernel::Motion::rotation(&tool_axis, angle))
                    .and_then(|r| r.first())
            };
            let cut = turned.and_then(|t| {
                let r = self.kernel.cut_swept_indexed(at.0, t, &motion, g.copies);
                if t != tool.0 {
                    self.kernel.release(t);
                }
                let r = r?;
                let body = r.bodies[0];
                let inputs = [(at.0, &at.1), (tool.0, &tool.1)];
                Ok((
                    body,
                    naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
                ))
            });
            self.kernel.release(at.0);
            match cut {
                Ok(c) => at = c,
                Err(e) => {
                    self.kernel.release(tool.0);
                    return Err(e);
                }
            }
        }
        self.kernel.release(tool.0);
        Ok(at)
    }

    pub(in crate::rebuild) fn gear(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &GearFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let op = id.0;
        let target = match &x.face {
            Some(r) => {
                let (part, i) = gear_face(state, r).ok_or("The gear's face no longer exists")?;
                let t = gear::target(&part.part.solid, i)
                    .ok_or("Select a cylinder, a hole, a cone or a flat face")?;
                Some((part.part.id, t))
            }
            None => None,
        };
        // A hypoid pair's member on its shafts, where both are picked.
        let plan = match (&x.shaft, &x.mate_shaft) {
            (Some(a), Some(b))
                if matches!(x.gear_type, gear::GearType::Hypoid | gear::GearType::Pair) =>
            {
                let line =
                    |this: &Self, r: &crate::document::AxisRef| -> Result<gear::Shaft, String> {
                        let a = this
                            .axis(before, state, r)
                            .map_err(|e| e.replace("revolve axis", "shaft"))?;
                        // A cylinder's axis has no way of its own: toward the cylinder's middle.
                        let toward = match r {
                            crate::document::AxisRef::Face(f) => gear_face(state, f)
                                .and_then(|(part, i)| part.part.solid.faces[i].center),
                            _ => None,
                        };
                        let (o, d) = (
                            [a.origin.x, a.origin.y, a.origin.z],
                            [a.dir.x, a.dir.y, a.dir.z],
                        );
                        // A cylinder's ends: its boundary's furthest each way along the axis.
                        let ends = match r {
                            crate::document::AxisRef::Face(f) => {
                                gear_face(state, f).and_then(|(part, i)| {
                                    gear::axis_ends(&part.part.solid.faces[i].loops, o, d)
                                })
                            }
                            _ => None,
                        };
                        Ok((o, d, toward, ends))
                    };
                gear::plan_on_shafts(x, &[line(self, a)?, line(self, b)?])?
            }
            _ => gear::plan(x, target.as_ref().map(|t| &t.1))?,
        };
        let mut next = 0u64;
        // What about the design isn't as it should be (the members' own, once).
        let mut design: Vec<String> = Vec::new();
        for w in [
            &plan.warning,
            &plan.second.as_ref().and_then(|s| s.warning.clone()),
        ]
        .into_iter()
        .flatten()
        {
            for part in w.split("; ") {
                if !design.iter().any(|d| d == part) {
                    design.push(part.to_string());
                }
            }
        }
        let with_design = |mut o: Output| {
            if !design.is_empty() {
                let d = design.join("; ");
                o.warning = Some(match o.warning.take() {
                    Some(w) => format!("{d}; {w}"),
                    None => d,
                });
            }
            o
        };
        // Fast preview: the gear's teeth straight from their equations, a part of mesh alone
        // (no kernel body), at once.
        // (A gear pair's members each with its preview: a part each.)
        let members: Vec<&gear::Plan> = std::iter::once(&plan)
            .chain(plan.second.as_deref())
            .collect();
        if x.fast_preview && members.iter().all(|p| p.preview.is_some()) {
            let mut out = preview_part(id, plan.preview.as_ref().unwrap(), 0, state);
            if let Some(second) = &plan.second {
                out = preview_part(id, second.preview.as_ref().unwrap(), 1, &out.state);
            }
            return Ok(with_design(out));
        }
        let mut bodies: Vec<((BodyId, BodyNames), Option<String>)> = Vec::new();
        // Members whose teeth couldn't be cut exactly: their fast preview shown instead of
        // their blank (which member, and why).
        let mut previewed: Vec<(usize, String)> = Vec::new();
        for (i, member) in members.iter().enumerate() {
            let made = match (&member.generated, &member.made) {
                (Some(g), _) => Some(self.gear_generated(g, state, op, &mut next, x.fast_preview)),
                // (Best effort: where its pieces can't be united, its last alone: a worm's
                // core.)
                (None, Some(lists)) => Some(match self.gear_made(lists, state, op, &mut next) {
                    Ok(b) => Ok((b, None)),
                    Err(e) if lists.len() > 1 => self
                        .gear_made(&lists[lists.len() - 1..], state, op, &mut next)
                        .map(|b| {
                            (
                                b,
                                Some(format!(
                                    "Only the core is shown: its threads couldn't be joined to it exactly here ({e})"
                                )),
                            )
                        }),
                    Err(e) => Err(e),
                }),
                _ => None,
            };
            match made {
                Some(Ok((b, Some(w))))
                    if w.starts_with("Only the blank is shown") && member.preview.is_some() =>
                {
                    self.kernel.release(b.0);
                    previewed.push((
                        i,
                        w.replacen(
                            "Only the blank is shown",
                            "Only the fast preview is shown",
                            1,
                        ),
                    ));
                }
                Some(Ok(b)) => bodies.push(b),
                Some(Err(err)) => {
                    for ((b, _), _) in bodies {
                        self.kernel.release(b);
                    }
                    return Err(format!("Gear failed: {err}"));
                }
                None => {}
            }
        }
        let made = match bodies.len() {
            0 => None,
            1 => bodies.pop().map(Ok),
            // A pair's members, one body of two solids (the New makes a part of each).
            _ => {
                let ids: Vec<BodyId> = bodies.iter().map(|((b, _), _)| *b).collect();
                let warning = bodies
                    .iter()
                    .filter_map(|(_, w)| w.clone())
                    .reduce(|a, b| format!("{a}; {b}"));
                let both = self.kernel.compound(&ids).and_then(|r| {
                    let body = r.bodies[0];
                    let inputs: Vec<(BodyId, &BodyNames)> =
                        bodies.iter().map(|((b, n), _)| (*b, n)).collect();
                    Ok((
                        body,
                        naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
                    ))
                });
                for b in ids {
                    self.kernel.release(b);
                }
                Some(both.map(|b| (b, warning)))
            }
        };
        // The previewed members' meshes, each a part (after the cut ones), and why.
        let add_previews = |mut o: Output| {
            for (i, why) in &previewed {
                let mesh = members[*i].preview.as_ref().expect("a preview");
                let w = o.warning.take();
                o = preview_part(id, mesh, 100 + *i as u32, &o.state);
                o.warning = Some(match w {
                    Some(w) => format!("{w}; {why}"),
                    None => why.clone(),
                });
            }
            o
        };
        if made.is_none() && !previewed.is_empty() {
            return Ok(with_design(add_previews(preview_part_none(state))));
        }
        if let Some(body) = made {
            let (body, warning) = body.map_err(|err| format!("Gear failed: {err}"))?;
            let merge = Merge {
                op: BooleanOp::New,
                merge_all: false,
                scope: &[],
                scope_set: false,
                surface: false,
            };
            let geoms = state.geoms.clone();
            return self
                .apply_extrude_op(id, &merge, body, state, &Contacts::default(), geoms)
                .map(|mut o| {
                    o.warning = o.warning.or(warning);
                    with_design(add_previews(o))
                });
        }
        let mut made: Vec<(BodyId, BodyNames)> = Vec::new();
        // A gear's halves that twist (herringbone teeth): each starts on the section the one
        // before ends on, so the kernel joins them there as it sweeps them, with no boolean.
        let chained =
            plan.sweeps.len() > 1 && plan.sweeps.iter().all(|s| s.twist != 0.0 && s.scale == 1.0);
        if chained {
            let pieces: Vec<(Profile, SweepSpec, SweepLaw)> = plan
                .sweeps
                .iter()
                .map(|s| {
                    let (profile, spec, law, _) = sweep_parts(s, &mut next);
                    (profile, spec, law)
                })
                .collect();
            let joined = self
                .kernel
                .sweep_chain(&pieces)
                .and_then(|r| self.name_new(state, op, &r))
                .map_err(|err| format!("Gear failed: {err}"))?;
            made.push(joined);
        }
        for s in plan.sweeps.iter().filter(|_| !chained) {
            match self
                .gear_sweep(s, &mut next)
                .and_then(|r| self.name_new(state, op, &r))
            {
                Ok(b) => made.push(b),
                Err(err) => {
                    for (b, _) in made {
                        self.kernel.release(b);
                    }
                    return Err(format!("Gear failed: {err}"));
                }
            }
        }
        let mut loose: Vec<(BodyId, BodyNames)> = Vec::new();
        let mut teeth = if made.is_empty() {
            None
        } else {
            Some(self.fuse_made(op, "Gear", made)?)
        };
        // A face-milled bevel's spaces are its first turned about the gear's axis a tooth at a
        // time (each section's frame on the axis, its region turned in it): only the first is
        // lofted, and the kernel cuts it and its turned copies (`subtract_turned`: one tooth's
        // sector, turned round).
        let turned: Option<(Axis, usize)> =
            (plan.blank.is_some() && target.is_none() && teeth.is_none() && plan.lofts.len() > 1)
                .then(|| {
                    let f = &plan.lofts[0].sections.first()?.0;
                    Some((
                        Axis {
                            origin: Point3::from(v(f.origin)),
                            dir: Unit::new_normalize(v(f.normal)),
                        },
                        plan.lofts.len(),
                    ))
                })
                .flatten();
        // Tooth spaces lofted through their sections (a face-milled bevel's), gathered into one
        // body of solids apart.
        if !plan.lofts.is_empty() {
            let mut spaces: Vec<(BodyId, BodyNames)> = Vec::with_capacity(plan.lofts.len());
            let mut failed = None;
            let lofted = if turned.is_some() {
                1
            } else {
                plan.lofts.len()
            };
            for l in &plan.lofts[..lofted] {
                let sections = l
                    .sections
                    .iter()
                    .map(|(f, r)| {
                        LoftSection::Profile(Profile::new(
                            plane(f),
                            kernel_regions(std::slice::from_ref(r), &mut next),
                        ))
                    })
                    .collect();
                next += 1;
                let spec = LoftSpec {
                    body: BodyKind::Solid,
                    sections,
                    start: LoftEnd::default(),
                    end: LoftEnd::default(),
                    source: next,
                };
                match self
                    .kernel
                    .loft_with(&spec)
                    .and_then(|r| self.name_new(state, op, &r))
                {
                    Ok(b) => spaces.push(b),
                    Err(err) => {
                        failed = Some(format!("Gear failed: {err}"));
                        break;
                    }
                }
            }
            let ids: Vec<BodyId> = spaces.iter().map(|(b, _)| *b).collect();
            let gathered = match failed {
                Some(err) => Err(err),
                None => self
                    .kernel
                    .compound(&ids)
                    .and_then(|r| {
                        let body = r.bodies[0];
                        let inputs: Vec<(BodyId, &BodyNames)> =
                            spaces.iter().map(|(b, n)| (*b, n)).collect();
                        Ok((
                            body,
                            naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
                        ))
                    })
                    .map_err(|err| format!("Gear failed: {err}")),
            };
            // (Kept for cutting one at a time, should the blank's cut by them all fail.)
            if plan.blank.is_some() && target.is_none() && gathered.is_ok() && turned.is_none() {
                loose = spaces;
            } else {
                for b in ids {
                    self.kernel.release(b);
                }
            }
            teeth = Some(gathered?);
        }
        let teeth = teeth.ok_or("The gear has no teeth")?;
        let geoms = state.geoms.clone();
        // The gear knows the part it cuts, and a gear made whole is a part of its own: neither
        // asks what the new body touches, nor previews what it adds or removes (each a boolean
        // with every part near it, several times the gear's own).
        let none = Contacts::default();
        // Cut into the picked face's part.
        if let Some((part, _)) = target {
            for (b, _) in loose.drain(..) {
                self.kernel.release(b);
            }
            let scope = [part];
            let merge = Merge {
                op: BooleanOp::Remove,
                merge_all: false,
                scope: &scope,
                scope_set: true,
                surface: false,
            };
            return self.apply_extrude_op(id, &merge, teeth, state, &none, geoms);
        }
        let mut warning = None;
        let body = match &plan.blank {
            None => teeth,
            Some(blank) => {
                let blank = self
                    .gear_blank(blank, &mut next)
                    .and_then(|r| self.name_new(state, op, &r));
                let blank = match blank {
                    Ok(b) => b,
                    Err(err) => {
                        self.kernel.release(teeth.0);
                        for (b, _) in loose {
                            self.kernel.release(b);
                        }
                        return Err(format!("Gear failed: {err}"));
                    }
                };
                let subtract = |this: &mut Self,
                                from: &(BodyId, BodyNames),
                                tool: &(BodyId, BodyNames)|
                 -> cadrs_kernel::Result<(BodyId, BodyNames)> {
                    let res = this.kernel.boolean(BoolOp::Subtract, from.0, &[tool.0])?;
                    let body = res.bodies[0];
                    let inputs = [(from.0, &from.1), (tool.0, &tool.1)];
                    Ok((
                        body,
                        naming::name_body(&this.kernel, body, op, &res.history, &inputs)?,
                    ))
                };
                let all = match turned {
                    Some((axis, n)) => self
                        .kernel
                        .subtract_turned(blank.0, teeth.0, axis, n)
                        .and_then(|res| {
                            let body = res.bodies[0];
                            let inputs = [(blank.0, &blank.1), (teeth.0, &teeth.1)];
                            Ok((
                                body,
                                naming::name_body(&self.kernel, body, op, &res.history, &inputs)?,
                            ))
                        }),
                    None => subtract(self, &blank, &teeth),
                };
                self.kernel.release(teeth.0);
                // Best effort: where the blank can't be cut by every space at once, a space at a
                // time; where not even that, the blank alone, with why (a warning).
                let made = match all {
                    Ok(b) => Ok(b),
                    Err(first) if !loose.is_empty() => {
                        let mut at = (blank.0, blank.1.clone());
                        let mut owned = false;
                        let mut failed = None;
                        for space in &loose {
                            match subtract(self, &at, space) {
                                Ok(b) => {
                                    if owned {
                                        self.kernel.release(at.0);
                                    }
                                    at = b;
                                    owned = true;
                                }
                                Err(e) => {
                                    failed = Some(e);
                                    break;
                                }
                            }
                        }
                        match failed {
                            None => Ok(at),
                            Some(e) => {
                                if owned {
                                    self.kernel.release(at.0);
                                }
                                Err(format!("{first}; a space at a time: {e}"))
                            }
                        }
                    }
                    Err(first) => Err(first.to_string()),
                };
                for (b, _) in loose {
                    self.kernel.release(b);
                }
                match made {
                    Ok(b) => {
                        self.kernel.release(blank.0);
                        b
                    }
                    Err(e) => {
                        warning = Some(format!(
                            "Only the blank is shown: the teeth couldn't be cut exactly here ({e})"
                        ));
                        blank
                    }
                }
            }
        };
        let merge = Merge {
            op: BooleanOp::New,
            merge_all: false,
            scope: &[],
            scope_set: false,
            surface: false,
        };
        self.apply_extrude_op(id, &merge, body, state, &none, geoms)
            .map(|mut o| {
                o.warning = o.warning.or(warning);
                o
            })
    }
}
