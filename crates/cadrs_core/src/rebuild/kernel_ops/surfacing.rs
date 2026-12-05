//! Rebuilding the surfacing features (`crate::surfacing`): Thicken, Helix and Fill. A child
//! of `rebuild::kernel_ops`, so it shares its helpers (face lookup, merging).

use super::applied::edge_ids;
use super::*;
use cadrs_kernel::{FillCurve, FillSpec, Kernel, ThickenSpec};

use crate::surfacing::{
    EncloseFeature, FillEdge, FillFeature, HelixFeature, HelixGeom, HelixType, ThickenFeature,
};

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn scale(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: Vec3) -> Vec3 {
    let l = norm(a);
    if l < 1e-15 { a } else { scale(a, 1.0 / l) }
}

/// `v` made square to the unit `axis` (and unit), else a direction square to it.
/// The centre of sketch `sketch`'s drawn curves' bounding box (construction left out), in
/// model space.
fn profile_centre(before: &[Feature], sketch: FeatureId) -> Option<Vec3> {
    let (g, frame) = super::advanced::sketch_of(before, sketch)?;
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for (c, curve) in g.curves.iter() {
        if curve.construction {
            continue;
        }
        for q in cadrs_sketch::hit::curve_polyline(g, c) {
            let w = frame.to_world(q);
            for k in 0..3 {
                lo[k] = lo[k].min(w[k]);
                hi[k] = hi[k].max(w[k]);
            }
        }
    }
    lo[0]
        .is_finite()
        .then(|| [0, 1, 2].map(|k| (lo[k] + hi[k]) / 2.0))
}

fn square_to(v: Vec3, axis: Vec3) -> Vec3 {
    for c in [v, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
        let w = sub(c, scale(axis, dot(c, axis)));
        if norm(w) > 1e-6 {
            return unit(w);
        }
    }
    [1.0, 0.0, 0.0]
}

impl Rebuilder {
    // -----------------------------------------------------------------------------------------
    // Thicken

    pub(in crate::rebuild) fn thicken(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &ThickenFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let (along, against) = x.sides();
        let mut spec = ThickenSpec {
            bodies: Vec::new(),
            faces: Vec::new(),
            profiles: Vec::new(),
            along,
            against,
            sharp: false,
            source: id.0.as_u128() as u64,
        };
        let mut missing = 0;
        let mut consumed: Vec<PartId> = Vec::new();
        for p in &x.parts {
            match state.part(*p).and_then(|s| s.body) {
                Some(b) => {
                    spec.bodies.push(b);
                    consumed.push(*p);
                }
                None => missing += 1,
            }
        }
        for f in &x.faces {
            match face_ids(state, f) {
                Some((part, ids)) => {
                    let Some(body) = part.body else {
                        missing += 1;
                        continue;
                    };
                    for face in ids {
                        spec.faces.push(FaceInput {
                            body,
                            face,
                            source: 0,
                        });
                    }
                    if part.part.kind == PartKind::Surface && !consumed.contains(&part.part.id) {
                        consumed.push(part.part.id);
                    }
                }
                None => missing += 1,
            }
        }
        let (groups, lost_regions) = sweep_groups(before, &x.regions, &x.sketches, BodyType::Solid);
        missing += lost_regions;
        spec.profiles = groups.iter().map(crate::brep::profile).collect();
        if spec.bodies.is_empty() && spec.faces.is_empty() && spec.profiles.is_empty() {
            return Err("The selected surfaces or faces no longer exist".into());
        }
        let op = id.0;
        let r = self
            .kernel
            .thicken_surfaces(&spec)
            .map_err(|e| format!("Thicken failed: {e}"))?;
        let tool = self
            .name_new(state, op, &r)
            .map_err(|e| format!("Thicken failed: {e}"))?;
        let merge = Merge {
            op: x.op,
            merge_all: x.merge_all,
            scope: &x.merge_scope,
            scope_set: false,
            surface: false,
        };
        let geoms = state.geoms.clone();
        let mut o = self.combine(id, &merge, tool, state, geoms)?;
        if !x.keep_tools && !consumed.is_empty() {
            let mut next = (*o.state).clone();
            next.parts.retain(|p| !consumed.contains(&p.part.id));
            o.state = Arc::new(next);
        }
        if missing > 0 {
            o.warning = o
                .warning
                .or(Some("A selected surface or face no longer exists".into()));
        }
        Ok(o)
    }

    // -----------------------------------------------------------------------------------------
    // Enclose

    /// The solid its surfaces enclose: they are sewn where their edges meet, and must close.
    pub(in crate::rebuild) fn enclose(
        &mut self,
        id: FeatureId,
        x: &EncloseFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let mut bodies: Vec<BodyId> = Vec::new();
        let mut consumed: Vec<PartId> = Vec::new();
        let mut missing = 0;
        for p in &x.parts {
            match state.part(*p) {
                Some(s) if s.part.kind == PartKind::Surface => match s.body {
                    Some(b) => {
                        bodies.push(b);
                        consumed.push(*p);
                    }
                    None => missing += 1,
                },
                Some(_) => return Err("Enclose takes surfaces: a selected part is a solid".into()),
                None => missing += 1,
            }
        }
        if bodies.is_empty() {
            return Err("The selected surfaces no longer exist".into());
        }
        let sewn = self
            .kernel
            .sew_solid(&bodies, 1e-3)
            .map_err(|_| "Enclose failed: the surfaces don't close a volume between them")?;
        let tool = self
            .name_new(state, id.0, &sewn)
            .map_err(|e| format!("Enclose failed: {e}"))?;
        let merge = Merge {
            op: x.op,
            merge_all: x.merge_all,
            scope: &x.merge_scope,
            scope_set: false,
            surface: false,
        };
        let geoms = state.geoms.clone();
        let mut o = self.combine(id, &merge, tool, state, geoms)?;
        if !x.keep_tools {
            let mut next = (*o.state).clone();
            next.parts.retain(|p| !consumed.contains(&p.part.id));
            o.state = Arc::new(next);
        }
        if missing > 0 {
            o.warning = o
                .warning
                .or(Some("A selected surface no longer exists".into()));
        }
        Ok(o)
    }

    // -----------------------------------------------------------------------------------------
    // Helix

    /// The helix's geometry from its inputs.
    fn helix_geom(
        &self,
        before: &[Feature],
        state: &State,
        x: &HelixFeature,
    ) -> Result<HelixGeom, String> {
        let lost = || "The helix's face or axis no longer exists".to_string();
        let start_angle = x.start_angle.to_radians();
        match x.helix_type {
            HelixType::CylinderCone => {
                let f = x
                    .face
                    .as_ref()
                    .ok_or("Select a cylindrical or conical face")?;
                let (part, _) = face_ids(state, f).ok_or_else(lost)?;
                let solid = &part.part.solid;
                let (i, _) = solid
                    .resolve_face(&f.face, None, Some(f.seed))
                    .map_err(|_| lost())?;
                let face = &solid.faces[i];
                let (o, d) = face.axis.ok_or("The face must be cylindrical or conical")?;
                let d = unit(d);
                // The face's extent along its axis and its radius at each end.
                let pts: Vec<Vec3> = face.loops.iter().flatten().copied().collect();
                if pts.is_empty() {
                    return Err("The face has no boundary".into());
                }
                let t = |p: &Vec3| dot(sub(*p, o), d);
                let (tmin, tmax) = pts
                    .iter()
                    .map(t)
                    .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
                let height = tmax - tmin;
                if height < 1e-6 {
                    return Err("The face has no height along its axis".into());
                }
                let radius_near = |t0: f64| {
                    let near: Vec<f64> = pts
                        .iter()
                        .filter(|p| (t(p) - t0).abs() < 1e-6 * (1.0 + height))
                        .map(|p| norm(sub(sub(*p, o), scale(d, t(p)))))
                        .collect();
                    if near.is_empty() {
                        None
                    } else {
                        Some(near.iter().sum::<f64>() / near.len() as f64)
                    }
                };
                let (rmin, rmax) = (
                    radius_near(tmin).ok_or_else(lost)?,
                    radius_near(tmax).ok_or_else(lost)?,
                );
                // It starts at the end on the sketch plane of the extrude (or revolve) that made
                // the face, with angle 0 along that sketch's x axis.
                let frame = state.geoms.get(&f.face.op).and_then(|g| g.sketch_frame());
                let (lo, hi) = (add(o, scale(d, tmin)), add(o, scale(d, tmax)));
                let mut start_low = true;
                let mut x_ref = square_to([1.0, 0.0, 0.0], d);
                if let Some(fr) = frame {
                    let n = unit(fr.normal());
                    let off = |p: Vec3| dot(sub(p, fr.origin), n).abs();
                    start_low = off(lo) <= off(hi);
                    x_ref = square_to(fr.u, d);
                }
                if x.flip {
                    start_low = !start_low;
                }
                let (origin, axis, r0, r1) = if start_low {
                    (lo, d, rmin, rmax)
                } else {
                    (hi, scale(d, -1.0), rmax, rmin)
                };
                let (turns, h) = x.turns_and_height(height);
                // Past the face's end (Turns and pitch): a cone keeps its taper.
                let r_end = r0 + (r1 - r0) * h / height;
                Ok(HelixGeom {
                    origin,
                    axis,
                    x: x_ref,
                    r0,
                    r1: r_end,
                    height: h,
                    turns,
                    start_angle,
                    clockwise: x.clockwise,
                })
            }
            HelixType::Axis | HelixType::Circle => {
                let a = x.axis.as_ref().ok_or("Select an axis")?;
                let ax = self.axis(before, state, a)?;
                let d0 = [ax.dir.x, ax.dir.y, ax.dir.z];
                let d = if x.flip { scale(d0, -1.0) } else { d0 };
                let origin = [ax.origin.x, ax.origin.y, ax.origin.z];
                let radius = if x.helix_type == HelixType::Circle {
                    self.circle_radius(before, state, a)
                        .ok_or("Select a circle")?
                } else {
                    x.radius
                };
                let (turns, h) = x.turns_and_height(x.height);
                let (mut origin, mut radius, mut x_ref) =
                    (origin, radius, square_to([1.0, 0.0, 0.0], d));
                if let crate::surfacing::HelixStart::ProfileCentre(sketch) = x.start {
                    let c = profile_centre(before, sketch)
                        .ok_or("The helix's profile sketch no longer exists")?;
                    let rel = sub(c, origin);
                    let along = dot(rel, d);
                    let radial = sub(rel, scale(d, along));
                    radius = norm(radial);
                    if radius <= 1e-9 {
                        return Err("The profile's centre lies on the helix's axis".into());
                    }
                    origin = [0, 1, 2].map(|i| origin[i] + d[i] * along);
                    x_ref = unit(radial);
                }
                let r1 = radius + h * x.taper.to_radians().tan();
                if r1 <= 1e-9 {
                    return Err("The helix's taper takes its radius to zero".into());
                }
                Ok(HelixGeom {
                    origin,
                    axis: d,
                    x: x_ref,
                    r0: radius,
                    r1,
                    height: h,
                    turns,
                    start_angle,
                    clockwise: x.clockwise,
                })
            }
        }
    }

    /// The radius of a circle an axis reference names (a sketch circle or arc, a circular edge).
    fn circle_radius(&self, before: &[Feature], state: &State, a: &AxisRef) -> Option<f64> {
        match a {
            AxisRef::SketchCurve { sketch, curve } => {
                let sk = before.iter().find(|f| f.id == *sketch)?.sketch()?;
                let g = &sk.geometry;
                match g.curves.get(*curve)?.kind {
                    CurveKind::Circle { radius, .. } => Some(radius),
                    CurveKind::Arc { .. } => Some(g.arc_geom(*curve)?.radius),
                    _ => None,
                }
            }
            AxisRef::Edge(r) => {
                let (part, _) = edge_ids(state, r)?;
                Some(part.part.solid.edge(&r.edge)?.circle?.radius)
            }
            _ => None,
        }
    }

    pub(in crate::rebuild) fn helix(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &HelixFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let g = self.helix_geom(before, state, x)?;
        if !(g.height.abs() > 1e-9 && g.turns > 0.0 && g.r0 > 0.0) {
            return Err("The helix has no size".into());
        }
        let mut next = (**state).clone();
        next.curves
            .insert(id, crate::surfacing::CurveGeom::Helix(g));
        Ok(Output {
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
        })
    }

    /// A 3D sketch ([`crate::sketch3d`]): its curves as a curve feature's, exact B-spline pieces.
    pub(in crate::rebuild) fn sketch3d(
        &mut self,
        id: FeatureId,
        x: &crate::sketch3d::Sketch3dFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let mut next = (**state).clone();
        next.curves
            .insert(id, crate::surfacing::CurveGeom::Bspline(x.pieces()));
        let state = Arc::new(next);
        let curves_only = |warning: Option<String>| Output {
            state: state.clone(),
            error: None,
            warning,
            contacts: None,
            owned: Vec::new(),
            stage: None,
            axis: None,
            arrows: Vec::new(),
            dots: None,
            uses: Vec::new(),
        };
        if !x.surfaces {
            return Ok(curves_only(None));
        }
        let (grids, patches) = x.surfaces();
        if grids.is_empty() && patches.is_empty() {
            return Ok(curves_only(None));
        }
        // The grids' and loops' surfaces, one sheet where they share sides; a grid that fails
        // is filled a cell at a time, and the curves stay if that fails too.
        let op = id.0;
        let spec = |grids, patches| cadrs_kernel::CurvePatchesSpec {
            patches,
            grids,
            tolerance: 1e-4,
            source: op.as_u128() as u64,
        };
        let grids = grids
            .into_iter()
            .map(|(rows, columns)| cadrs_kernel::CurveGrid { rows, columns })
            .collect();
        let made = self
            .kernel
            .curve_patches(&spec(grids, patches))
            .or_else(|_| self.kernel.curve_patches(&spec(Vec::new(), x.patches())))
            .and_then(|r| self.name_new(&state, op, &r));
        let tool = match made {
            Ok(tool) => tool,
            Err(e) => return Ok(curves_only(Some(format!("The surfaces failed: {e}")))),
        };
        let merge = Merge {
            op: BooleanOp::New,
            merge_all: false,
            scope: &[],
            scope_set: false,
            surface: true,
        };
        let geoms = state.geoms.clone();
        self.combine(id, &merge, tool, &state, geoms)
    }

    // -----------------------------------------------------------------------------------------
    // Face blend

    /// A Face blend: the walls' surfaces trimmed to the blend and joined with it, as the first
    /// wall's part (the second's, if another, is used up).
    pub(in crate::rebuild) fn face_blend(
        &mut self,
        id: FeatureId,
        x: &crate::surfacing::FaceBlendFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let side = |fs: &[crate::document::FaceRef]| -> Result<(PartId, BodyId, cadrs_kernel::FaceId), String> {
            let f = fs.first().ok_or("Select a face on each side")?;
            let (part, ids) = face_ids(state, f).ok_or("A face to blend no longer exists")?;
            let body = part.body.ok_or_else(|| super::super::no_body(part))?;
            Ok((part.part.id, body, *ids.first().ok_or("A face to blend no longer exists")?))
        };
        let (p1, b1, f1) = side(&x.side1)?;
        let (p2, b2, f2) = side(&x.side2)?;
        let spec = cadrs_kernel::FaceBlendSpec {
            side1: (b1, f1),
            side2: (b2, f2),
            size: match x.control {
                crate::surfacing::BlendControl::Radius => cadrs_kernel::BlendSize::Radius(x.radius),
                crate::surfacing::BlendControl::Width => cadrs_kernel::BlendSize::Width(x.width),
            },
            source: cadrs_kernel::naming::stable_hash(id.0.as_bytes()),
        };
        let r = self
            .kernel
            .face_blend(&spec)
            .map_err(|e| format!("Face blend failed: {e}"))?;
        let names1 = state.part(p1).map(|p| p.names.clone()).unwrap_or_default();
        let names2 = state.part(p2).map(|p| p.names.clone()).unwrap_or_default();
        let mut inputs: Vec<(BodyId, &cadrs_kernel::BodyNames)> = vec![(b1, &names1)];
        if b2 != b1 {
            inputs.push((b2, &names2));
        }
        let pieces = self.split_result(r, id.0, &inputs)?;
        let mut next = State {
            geoms: state.geoms.clone(),
            ..(**state).clone()
        };
        let mut placed: Vec<Placed> = Vec::new();
        for piece in pieces {
            let pid = if placed.is_empty() {
                p1
            } else {
                let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                Self::new_id(id, &next, &taken)
            };
            placed.push((pid, piece));
        }
        if p2 != p1 {
            next.parts.retain(|p| p.part.id != p2);
        }
        let geoms = state.geoms.clone();
        self.finish(id, placed, next, id.0, geoms, PartKind::Surface)
    }

    // -----------------------------------------------------------------------------------------
    // Projected curve

    /// A Projected curve: the curves projected onto the faces, kept as a curve feature's curve.
    pub(in crate::rebuild) fn project_curve(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &crate::surfacing::ProjectCurveFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let curves = self.path_curves(before, state, &x.curves)?;
        let mut faces = Vec::new();
        for f in &x.faces {
            let (part, ids) =
                face_ids(state, f).ok_or("A face to project onto no longer exists")?;
            let body = part.body.ok_or_else(|| super::super::no_body(part))?;
            faces.extend(ids.into_iter().map(|i| (body, i)));
        }
        let mut d = match &x.direction {
            Some(d) => self.direction(before, state, d)?.into_inner(),
            None => {
                let sketch = x
                    .curves
                    .iter()
                    .find_map(crate::advanced::PathRef::sketch)
                    .ok_or("Select a direction to project along")?;
                let (_, frame) = super::advanced::sketch_of(before, sketch)
                    .ok_or("The curves' sketch no longer exists")?;
                Vector3::from(frame.normal())
            }
        };
        if x.flip {
            d = -d;
        }
        let pieces = self
            .kernel
            .project_curve(&cadrs_kernel::ProjectCurveSpec {
                curves,
                faces,
                direction: d,
            })
            .map_err(|e| format!("Projected curve failed: {e}"))?;
        let mut next = (**state).clone();
        next.curves
            .insert(id, crate::surfacing::CurveGeom::Bspline(pieces));
        Ok(Output {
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
        })
    }

    // -----------------------------------------------------------------------------------------
    // Fill

    pub(in crate::rebuild) fn fill(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &FillFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let lost = || "A boundary edge or curve no longer exists".to_string();
        let mut curves = Vec::new();
        // The surfaces the boundary edges are on (Add sews into them).
        let mut touched: Vec<PartId> = Vec::new();
        for e in &x.edges {
            match e {
                FillEdge::Edge(r) => {
                    let (part, ids) = edge_ids(state, r).ok_or_else(lost)?;
                    let body = part.body.ok_or_else(|| super::super::no_body(part))?;
                    if part.part.kind == PartKind::Surface && !touched.contains(&part.part.id) {
                        touched.push(part.part.id);
                    }
                    for edge in ids {
                        curves.push(FillCurve::Edge { body, edge });
                    }
                }
                FillEdge::SketchCurve { sketch, curve } => {
                    let sk = before
                        .iter()
                        .find(|f| f.id == *sketch)
                        .and_then(|f| f.sketch())
                        .ok_or_else(lost)?;
                    let frame = sk.plane.ok_or_else(lost)?.frame();
                    let plane = cadrs_kernel::Plane {
                        origin: Point3::from(frame.origin),
                        x_dir: Unit::new_normalize(Vector3::from(frame.u)),
                        normal: Unit::new_normalize(Vector3::from(frame.normal())),
                    };
                    for c in
                        super::advanced::sketch_curves2(&sk.geometry, *curve).ok_or_else(lost)?
                    {
                        curves.push(FillCurve::Sketch { plane, curve: c });
                    }
                }
            }
        }
        let op = id.0;
        let r = self
            .kernel
            .fill(&FillSpec {
                curves,
                source: op.as_u128() as u64,
            })
            .map_err(|e| format!("Fill failed: {e}"))?;
        let tool = self
            .name_new(state, op, &r)
            .map_err(|e| format!("Fill failed: {e}"))?;
        if x.add {
            // Sewn with the surfaces in the merge scope (or those the fill meets, and the ones
            // they meet in turn): a solid when they close.
            let scope: Vec<PartId> = if x.merge_scope.is_empty() {
                self.connected_surfaces(state, &touched)
            } else {
                x.merge_scope.clone()
            };
            let bodies: Vec<BodyId> = scope.iter().filter_map(|p| state.part(*p)?.body).collect();
            if !bodies.is_empty() {
                let mut all = bodies.clone();
                all.push(tool.0);
                if let Ok(sewn) = self.kernel.sew_solid(&all, 1e-3) {
                    let mut solid = self
                        .name_new(state, op, &sewn)
                        .map_err(|e| format!("Fill failed: {e}"))?;
                    // The faces sewn keep their names from before as aliases (sewing keeps them
                    // in the inputs' order), so what refers to a face of the surfaces filled
                    // still finds it; their own names stay this fill's.
                    let inputs: Vec<&cadrs_kernel::BodyNames> = scope
                        .iter()
                        .filter_map(|p| state.part(*p))
                        .filter(|p| p.body.is_some())
                        .map(|p| &*p.names)
                        .chain([&tool.1])
                        .collect();
                    let before: Vec<cadrs_kernel::naming::FaceName> = inputs
                        .iter()
                        .flat_map(|n| n.faces.iter().copied())
                        .collect();
                    if before.len() == solid.1.faces.len() {
                        let add = |names: &mut cadrs_kernel::BodyNames, old, new| {
                            if old != new
                                && !names.faces.contains(&old)
                                && !names.aliases.iter().any(|(a, _)| *a == old)
                            {
                                names.aliases.push((old, new));
                            }
                        };
                        for (i, old) in before.iter().enumerate() {
                            let new = solid.1.faces[i];
                            add(&mut solid.1, *old, new);
                        }
                        for (a, p) in inputs.iter().flat_map(|n| n.aliases.iter()) {
                            if let Some(i) = before.iter().position(|n| n == p) {
                                let new = solid.1.faces[i];
                                add(&mut solid.1, *a, new);
                            }
                        }
                    }
                    self.kernel.release(tool.0);
                    let merge = Merge {
                        op: BooleanOp::New,
                        merge_all: false,
                        scope: &[],
                        scope_set: false,
                        surface: false,
                    };
                    let geoms = state.geoms.clone();
                    let mut o = self.combine(id, &merge, solid, state, geoms)?;
                    let mut next = (*o.state).clone();
                    next.parts.retain(|p| !scope.contains(&p.part.id));
                    o.state = Arc::new(next);
                    return Ok(o);
                }
                // Still open (a box's walls given their floor): joined into one surface along
                // the edges they share.
                let merge = Merge {
                    op: BooleanOp::Add,
                    merge_all: false,
                    scope: &scope,
                    scope_set: true,
                    surface: true,
                };
                if let Ok(o) = self.combine(id, &merge, tool.clone(), state, state.geoms.clone())
                    && o.state.parts.len() < state.parts.len() + 1
                {
                    return Ok(o);
                }
            }
        }
        let merge = Merge {
            op: BooleanOp::New,
            merge_all: false,
            scope: &[],
            scope_set: false,
            surface: true,
        };
        let geoms = state.geoms.clone();
        let mut o = self.combine(id, &merge, tool, state, geoms)?;
        if x.add {
            o.warning = Some(
                "The fill doesn't close the surfaces it meets: it is a surface of its own".into(),
            );
        }
        Ok(o)
    }

    /// The surface parts connected to `seed` (sharing boundary points), `seed` included.
    fn connected_surfaces(&self, state: &State, seed: &[PartId]) -> Vec<PartId> {
        let surfaces: Vec<&PartState> = state
            .parts
            .iter()
            .filter(|p| p.part.kind == PartKind::Surface)
            .collect();
        let ends = |p: &PartState| -> Vec<Vec3> {
            p.part
                .solid
                .edges
                .iter()
                .flat_map(|e| [e.points[0], *e.points.last().unwrap_or(&e.points[0])])
                .collect()
        };
        let mut out: Vec<PartId> = seed.to_vec();
        loop {
            let pts: Vec<Vec3> = surfaces
                .iter()
                .filter(|p| out.contains(&p.part.id))
                .flat_map(|p| ends(p))
                .collect();
            let more: Vec<PartId> = surfaces
                .iter()
                .filter(|p| !out.contains(&p.part.id))
                .filter(|p| {
                    ends(p)
                        .iter()
                        .any(|q| pts.iter().any(|r| norm(sub(*q, *r)) < 1e-4))
                })
                .map(|p| p.part.id)
                .collect();
            if more.is_empty() {
                break;
            }
            out.extend(more);
        }
        out
    }
}
