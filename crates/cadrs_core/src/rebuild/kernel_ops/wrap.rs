//! Rebuilding the Wrap feature ([`crate::wrap`]): the regions rolled onto the cylinder as a
//! sheet lying on it (or moved onto the flat face's plane), thickened along the face's normal and
//! joined to or cut from the part. A child of
//! `rebuild::kernel_ops`, so it shares its helpers (face lookup, `per_part`).

use super::*;
use cadrs_kernel::{Curve2, FaceId, KernelError, Profile, SplitTool, SurfaceKind, ThickenSpec};

use crate::document::BodyType;
use crate::wrap::{WrapFeature, WrapKind};

/// How the sketch's plane goes onto the face: a projection onto a flat face, or the roll onto a
/// cylinder ([`crate::wrap`]).
enum Wrapping {
    /// Along the face's normal `n` onto the plane through `o`.
    Flat { o: Point3<f64>, n: Vector3<f64> },
    /// Rolled onto the cylinder of radius `r` about `a0` + t·`a`: `e1` from the axis toward the
    /// sketch plane's nearest line, `e2` = a × e1 the way the sketch's s runs.
    Cylinder {
        a0: Point3<f64>,
        a: Vector3<f64>,
        e1: Vector3<f64>,
        e2: Vector3<f64>,
        r: f64,
    },
}

impl Wrapping {
    /// The wrapping of points on the sketch plane `plane` onto the face `info`; an error if the
    /// plane doesn't suit it.
    fn new(info: &cadrs_kernel::FaceInfo, plane: &cadrs_kernel::Plane) -> Result<Self, String> {
        let ns = plane.normal.into_inner();
        match info.kind {
            SurfaceKind::Plane => {
                let fp = info.plane.ok_or("The flat face has no plane")?;
                let n = fp.normal.into_inner();
                if n.cross(&ns).norm() > 1e-6 {
                    return Err("The sketch must be on a plane parallel to the flat face".into());
                }
                Ok(Wrapping::Flat { o: fp.origin, n })
            }
            SurfaceKind::Cylinder => {
                let axis = info.axis.ok_or("The cylinder has no axis")?;
                let r = info.radius.ok_or("The cylinder has no radius")?;
                let a = axis.dir.into_inner();
                if a.dot(&ns).abs() > 1e-6 {
                    return Err(
                        "The sketch must be on a plane parallel to the cylinder's axis".into(),
                    );
                }
                let dist = (plane.origin - axis.origin).dot(&ns);
                let e1 = if dist < 0.0 { -ns } else { ns };
                let e2 = a.cross(&e1);
                Ok(Wrapping::Cylinder {
                    a0: axis.origin,
                    a,
                    e1,
                    e2,
                    r,
                })
            }
            _ => Err("A wrap goes onto a cylindrical or flat face".into()),
        }
    }
}

impl Rebuilder {
    /// The Wrap feature ([`crate::wrap`]): the regions rolled onto a cylinder as a sheet on it
    /// (kernel `wrap_sheet`), or on a flat face the regions moved onto its plane, thickened
    /// along the face's normal and joined to or cut from the part; a scribe splits the face with
    /// that relief's walls.
    pub(in crate::rebuild) fn wrap(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &WrapFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let fref = x.face.as_ref().ok_or("Select the face to wrap onto")?;
        let (part, ids) = face_ids(state, fref).ok_or("The face to wrap onto no longer exists")?;
        let body = part.body.ok_or("The part to wrap onto has no body")?;
        let face = *ids
            .first()
            .ok_or("The face to wrap onto no longer exists")?;
        let info = self
            .kernel
            .faces(body)
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|f| f.id == face)
            .ok_or("The face to wrap onto no longer exists")?;
        let (groups, _) = sweep_groups(before, &x.regions, &x.sketches, BodyType::Solid);
        let profiles: Vec<Profile> = groups.iter().map(crate::brep::profile).collect();
        if profiles.iter().all(|p| p.regions.is_empty()) {
            return Err("Select the sketch regions to wrap".into());
        }
        // Each profile as the kernel's wrap takes it: a cylinder's rolled regions (start, axis)
        // or the regions on the flat face's plane (and whether its normal is the face's).
        enum Onto {
            Roll(cadrs_kernel::WrapSheetSpec),
            Flat(Profile, bool),
        }
        let mut ontos = Vec::new();
        for prof in &profiles {
            match Wrapping::new(&info, &prof.plane)? {
                Wrapping::Flat { o, n } => {
                    let mut moved = prof.clone();
                    let pn = moved.plane.normal.into_inner();
                    moved.plane.origin -= n * (moved.plane.origin - o).dot(&n);
                    ontos.push(Onto::Flat(moved, pn.dot(&n) > 0.0));
                }
                Wrapping::Cylinder { a0, a, e1, e2, r } => {
                    // The rolled plane's (s, z): s along e2 and z along a, from the plane's
                    // point nearest the axis.
                    let pl = &prof.plane;
                    let px = pl.x_dir.into_inner();
                    let py = pl.normal.cross(&px);
                    let to_rolled = |q: nalgebra::Point2<f64>| {
                        let p = pl.origin + px * q.x + py * q.y;
                        nalgebra::Point2::new((p - a0).dot(&e2), (p - a0).dot(&a))
                    };
                    // The plane's axes in (s, z): an affine map, so lines stay lines and arcs
                    // arcs (it is a rotation or reflection, the plane being parallel to a).
                    let regions = prof
                        .regions
                        .iter()
                        .map(|rg| cadrs_kernel::Region {
                            outer: map_loop(&rg.outer, &to_rolled),
                            holes: rg.holes.iter().map(|h| map_loop(h, &to_rolled)).collect(),
                            source: rg.source,
                        })
                        .collect();
                    ontos.push(Onto::Roll(cadrs_kernel::WrapSheetSpec {
                        body,
                        face,
                        start: a0 + e1 * r,
                        axis: a,
                        regions,
                    }));
                }
            }
        }
        let kind = x.kind;
        let depth = x.depth;
        let source = id.0.as_u128() as u64;
        // The relief's thickness off the face and into it: a sliver past the face on the other
        // side, so the tool overlaps the part instead of only touching it.
        let sliver = 0.01 * depth.max(1e-3);
        let (out, inn) = match kind {
            WrapKind::Emboss => (depth, sliver),
            WrapKind::Deboss => (sliver, depth),
            WrapKind::Scribe => (sliver, sliver),
        };
        let ontos = &ontos;
        self.per_part(
            id,
            "Wrap",
            state,
            vec![(part.part.id, body)],
            |k, _, body| {
                let mut tools: Vec<BodyId> = Vec::new();
                for o in ontos {
                    let spec = match o {
                        Onto::Roll(w) => {
                            let sheet =
                                k.wrap_sheet(&cadrs_kernel::WrapSheetSpec { body, ..w.clone() })?;
                            ThickenSpec {
                                bodies: sheet.bodies.clone(),
                                faces: Vec::new(),
                                profiles: Vec::new(),
                                along: out,
                                against: inn,
                                sharp: false,
                                source,
                            }
                        }
                        Onto::Flat(p, same) => ThickenSpec {
                            bodies: Vec::new(),
                            faces: Vec::new(),
                            profiles: vec![p.clone()],
                            along: if *same { out } else { inn },
                            against: if *same { inn } else { out },
                            sharp: false,
                            source,
                        },
                    };
                    tools.extend(k.thicken_surfaces(&spec)?.bodies);
                }
                match kind {
                    WrapKind::Scribe => {
                        let mut cur: Option<OpResult> = None;
                        for t in &tools {
                            let on = cur.as_ref().map_or(body, |r| r.bodies[0]);
                            let faces: Vec<FaceId> = match &cur {
                                None => vec![face],
                                Some(r) => r
                                    .history
                                    .modified
                                    .iter()
                                    .filter(|(_, i)| i.face == face)
                                    .map(|(f, _)| *f)
                                    .collect(),
                            };
                            let r = k.split_faces(on, &faces, &SplitTool::Body(*t))?;
                            cur = Some(match cur {
                                None => r,
                                Some(prev) => chain(&prev, &r),
                            });
                        }
                        cur.ok_or_else(|| KernelError::InvalidParameter("Nothing to wrap".into()))
                    }
                    _ => {
                        let op = if kind == WrapKind::Emboss {
                            BoolOp::Union
                        } else {
                            BoolOp::Subtract
                        };
                        let r = k.boolean(op, body, &tools)?;
                        // The part's faces carry on; the relief's are new.
                        let history = cadrs_kernel::History {
                            generated: r
                                .history
                                .modified
                                .iter()
                                .filter(|(_, i)| i.body != body)
                                .map(|(f, _)| (*f, cadrs_kernel::Origin::EndCap { region: source }))
                                .chain(r.history.generated.iter().copied())
                                .collect(),
                            modified: r
                                .history
                                .modified
                                .iter()
                                .filter(|(_, i)| i.body == body)
                                .copied()
                                .collect(),
                            deleted: r.history.deleted.clone(),
                        };
                        Ok(OpResult {
                            bodies: r.bodies,
                            history,
                        })
                    }
                }
            },
        )
    }
}

/// A loop's curves through an affine map of the plane (lines to lines, arcs to arcs: the map is
/// a rotation or a reflection).
fn map_loop(
    lp: &cadrs_kernel::Loop,
    f: &dyn Fn(nalgebra::Point2<f64>) -> nalgebra::Point2<f64>,
) -> cadrs_kernel::Loop {
    let o = f(nalgebra::Point2::origin());
    let ex = f(nalgebra::Point2::new(1.0, 0.0)) - o;
    let ey = f(nalgebra::Point2::new(0.0, 1.0)) - o;
    // Turned (det +1) or mirrored (det −1): angles map by the rotation of ex, mirrored or not.
    let det = ex.x * ey.y - ex.y * ey.x;
    let rot = ex.y.atan2(ex.x);
    let ang = |t: f64| if det > 0.0 { rot + t } else { rot - t };
    let curves = lp
        .curves
        .iter()
        .map(|c| match c.clone() {
            Curve2::Line { a, b, source } => Curve2::Line {
                a: f(a),
                b: f(b),
                source,
            },
            Curve2::Arc {
                center,
                radius,
                start_angle,
                sweep,
                source,
            } => Curve2::Arc {
                center: f(center),
                radius,
                start_angle: ang(start_angle),
                sweep: if det > 0.0 { sweep } else { -sweep },
                source,
            },
            Curve2::Circle {
                center,
                radius,
                source,
            } => Curve2::Circle {
                center: f(center),
                radius: if det > 0.0 { radius } else { -radius },
                source,
            },
            other => other,
        })
        .collect();
    cadrs_kernel::Loop { curves }
}

/// Two face splits one after the other as one: the second's faces traced back through the
/// first to the part's.
fn chain(first: &OpResult, second: &OpResult) -> OpResult {
    let back = |g: FaceId| {
        first
            .history
            .modified
            .iter()
            .find(|(f, _)| *f == g)
            .map(|(_, i)| *i)
    };
    OpResult {
        bodies: second.bodies.clone(),
        history: cadrs_kernel::History {
            modified: second
                .history
                .modified
                .iter()
                .filter_map(|(f, i)| back(i.face).map(|j| (*f, j)))
                .collect(),
            generated: second.history.generated.clone(),
            deleted: first.history.deleted.clone(),
        },
    }
}
