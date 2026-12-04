//! Rebuilding the Thread feature (`crate::thread`): the thread's groove swept along a helix
//! and subtracted from the part the picked edge is on. A child of `rebuild::kernel_ops`.

use super::applied::edge_ids;
use super::*;
use cadrs_kernel::{BodyKind, Curve2, Loop, PathCurve, Plane, Profile, Region};
use cadrs_kernel::{SweepControl, SweepSpec};
use nalgebra::Point2;

use crate::surfacing::HelixGeom;
use crate::thread::{ThreadEnd, ThreadFeature, ThreadMethod, groove, ridge};

impl Rebuilder {
    pub(in crate::rebuild) fn thread(
        &mut self,
        id: FeatureId,
        x: &ThreadFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let r = x.edge.as_ref().ok_or("Select an edge")?;
        let lost = || "The thread's edge no longer exists".to_string();
        let (part, _) = edge_ids(state, r).ok_or_else(lost)?;
        let solid = &part.part.solid;
        let i = solid
            .resolve_edge(&r.edge, |e| Some(e.distance(r.seed)))
            .map_err(|_| lost())?
            .0;
        let cyl = crate::thread::cylinder(solid, i)
            .ok_or("Select a circular edge at the end of a cylinder or a hole")?;
        let (d, p) = (
            x.major().ok_or("Unknown thread size")?,
            x.pitch_mm().ok_or("Unknown thread pitch")?,
        );
        let add = x.method == ThreadMethod::Add;
        // Cut: the groove, subtracted; added (#377): the ridge, joined.
        let section = if add {
            ridge(d, p, cyl.radius, cyl.external)?
        } else {
            groove(d, p, cyl.radius, cyl.external)?
        };
        // A cosmetic thread (#493) leaves the part as it is: it is only drawn
        // (`crate::views::threads`), once its size is known to fit the cylinder.
        if x.cosmetic {
            return Ok(Output {
                state: state.clone(),
                error: None,
                warning: (!x.matches(2.0 * cyl.radius, cyl.external))
                    .then(|| "Exact match for thread size not found".into()),
                contacts: None,
                owned: Vec::new(),
                stage: None,
                axis: Some((cyl.start, cyl.dir)),
                arrows: Vec::new(),
                dots: None,
                uses: Vec::new(),
            });
        }
        // Cut: a pitch outside the edge, to the end of its length (less the groove's half
        // width, so the full thread is as long as asked) or a pitch past the cylinder's far end.
        // Added: within the cylinder (a ridge past its end would stand out of it), its centre
        // from half a pitch in (the ridge is under a pitch wide) to half a pitch from the end;
        // the grooves between its turns are where a cut thread's would be, at whole pitches
        // from the edge at angle 0, as the cosmetic thread's texture shows them.
        let (start, height) = if add {
            let end = match x.end {
                ThreadEnd::Blind => x.length.min(cyl.height),
                ThreadEnd::Full => cyl.height,
            };
            (p / 2.0, end - p)
        } else {
            let length = match x.end {
                ThreadEnd::Blind => x.length,
                ThreadEnd::Full => cyl.height + p,
            };
            (-p, p + length - p / 2.0)
        };
        if height <= (if add { 0.0 } else { p }) {
            return Err("The thread is shorter than its pitch".into());
        }
        let at = |t: f64| [0, 1, 2].map(|k| cyl.start[k] + cyl.dir[k] * t);
        let helix = HelixGeom {
            origin: at(start),
            axis: cyl.dir,
            x: cyl.x,
            r0: d / 2.0,
            r1: d / 2.0,
            height,
            turns: height / p,
            start_angle: 0.0,
            clockwise: x.clockwise,
        };
        // The section carried by the helix's screw (the kernel's exact sides of a screw: the
        // thread's faces meet a cylinder about its axis in closed form), along the helix.
        let v3 = |a: [f64; 3]| Vector3::new(a[0], a[1], a[2]);
        let screw = cadrs_kernel::Helix {
            axis: cadrs_kernel::Axis {
                origin: Point3::from(helix.origin),
                dir: Unit::new_normalize(v3(helix.axis)),
            },
            x: Unit::new_normalize(v3(helix.x)),
            r0: helix.r0,
            r1: helix.r1,
            height: helix.height,
            // The kernel's turns are right-handed about the axis when positive, as a
            // right-hand (clockwise) thread is: a turn clockwise seen from its entry advances
            // it along `cyl.dir`, into the part (`a_right_hand_thread_is_right_handed`).
            turns: if helix.clockwise {
                helix.turns
            } else {
                -helix.turns
            },
            start_angle: helix.start_angle,
        };
        let path: Vec<PathCurve> = screw.path();
        // The section in the plane through the axis and the helix's start: x outward, y along
        // the axis (normal × x).
        let v = |a: [f64; 3]| Vector3::new(a[0], a[1], a[2]);
        let x_dir = Unit::new_normalize(v(cyl.x));
        let axis = Unit::new_normalize(v(cyl.dir));
        let plane = Plane {
            origin: Point3::from(helix.origin),
            x_dir,
            normal: Unit::new_normalize(x_dir.cross(&axis)),
        };
        let pts: Vec<Point2<f64>> = section.iter().map(|c| Point2::new(c[0], c[1])).collect();
        let profile = Profile::new(
            plane,
            vec![Region {
                outer: Loop {
                    curves: (0..pts.len())
                        .map(|k| Curve2::Line {
                            a: pts[k],
                            b: pts[(k + 1) % pts.len()],
                            source: None,
                        })
                        .collect(),
                },
                holes: Vec::new(),
                source: None,
            }],
        );
        let op = id.0;
        let target = part.part.id;
        let tool = self
            .kernel
            .sweep_with(
                &profile,
                &SweepSpec {
                    body: BodyKind::Solid,
                    path,
                    control: SweepControl::Helix(screw),
                    corners: Default::default(),
                    faces: Vec::new(),
                },
            )
            .and_then(|r| self.name_new(state, op, &r))
            .map_err(|e| format!("Thread failed: {e}"))?;
        let scope = [target];
        let merge = Merge {
            op: if add {
                BooleanOp::Add
            } else {
                BooleanOp::Remove
            },
            merge_all: false,
            scope: &scope,
            scope_set: true,
            surface: false,
        };
        let geoms = state.geoms.clone();
        let mut o = self.combine(id, &merge, tool, state, geoms)?;
        if !x.matches(2.0 * cyl.radius, cyl.external) {
            o.warning = o
                .warning
                .or(Some("Exact match for thread size not found".into()));
        }
        Ok(o)
    }
}
