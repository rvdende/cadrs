//! PartDesign's features as cadrs features: each body one part, its first solid feature making
//! it and each later one adding to it or cutting it (its merge scope that part), the readings a
//! FreeCAD setting allows tried until one builds what FreeCAD stored.

use cadrs_core::advanced::{LoftFeature, LoftProfile, PathRef, ProfileControl, SweepFeature};
use cadrs_core::applied::{
    ChamferFeature, ChamferType, EdgeOrFace, FilletFeature, HoleFeature, HolePoint, ShellFeature,
};
use cadrs_core::commands::AddSketch;
use cadrs_core::document::{
    AxisRef, BooleanFeature, BooleanKind, BooleanOp, DirectionRef, EdgeRef, EndCondition, EndType,
    ExtrudeFeature, FaceRef, FeatureKind, Offset, OriginAxis, RegionRef, RevolveFeature,
    RevolveType, UpTo,
};
use cadrs_core::draft::{DraftFeature, DraftStyle, ExtrudeDraft};
use cadrs_core::hole::{HoleEnd, HoleSpec, HoleStart, HoleStyle, HoleType, Length};
use cadrs_core::ids::{FeatureId, PartId};
use cadrs_core::pattern::{
    LinearDirection, MirrorFeature, MirrorPlane, PatternFeature, PatternKind, PatternScale,
    PatternType, ScaleAbout,
};
use cadrs_core::surfacing::{HelixFeature, HelixPath, HelixStart, HelixType};
use cadrs_sketch::constraint::{ConstraintOf, CurveRef, PointRef};
use cadrs_sketch::{CurveId, CurveKind, Dimension, DimensionKind, PlaneRef, SketchOp, Vec2, Vec3};

use crate::geom::{Frame, add, cross, dot, fmt_num, norm, rotate, scale, sub, unit};
use crate::reader::{LinkRef, Object};
use crate::sketch::{Drawn, sketch_of};
use crate::studio::{edge_near, face_through, run};
use crate::{Dest, Importer, Outcome};

/// The number in an element name (`Edge12` → 12, `Body.Pad.Face3` → 3) of kind `kind`.
pub(crate) fn sub_index(elem: &str, kind: &str) -> Option<usize> {
    let last = elem.rsplit('.').next().unwrap_or(elem);
    last.strip_prefix(kind)?.parse().ok()
}

/// What a feature's profile is in cadrs.
#[derive(Debug, Clone, Default)]
pub(crate) struct Profile {
    pub sketches: Vec<FeatureId>,
    pub regions: Vec<RegionRef>,
    pub faces: Vec<FaceRef>,
    /// The FreeCAD sketch, when it is one.
    pub sketch: Option<String>,
    /// Curves in space (a helix, a plain shape's edges off any one plane).
    pub curves: Vec<cadrs_core::advanced::PathRef>,
}

/// The geometry of FreeCAD sketch `o` its shape's edges are (`Edge<n>` is the n-th): what isn't
/// construction, a point or a helper, in order.
pub(crate) fn shown_geometry(o: &Object) -> Vec<i32> {
    crate::reader::sketch::Sketch::of(o)
        .geometry
        .iter()
        .enumerate()
        .filter(|(_, g)| {
            !g.construction
                && g.internal == 0
                && !matches!(g.curve, crate::reader::sketch::Curve::Point { .. })
        })
        .map(|(i, _)| i as i32)
        .collect()
}

/// What a primitive does to its body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Prim {
    Add,
    Remove,
    New,
}

impl<'a> Importer<'a> {
    // References ----------------------------------------------------------------------------

    /// How a feature of body `body` joins it: its op and merge scope.
    pub(crate) fn merge(
        &self,
        body: Option<&str>,
        remove: bool,
    ) -> Result<(BooleanOp, Vec<PartId>), String> {
        let part = body.and_then(|b| self.body_part.get(b).copied());
        Ok(match (part, remove) {
            (Some(p), false) => (BooleanOp::Add, vec![p]),
            (Some(p), true) => (BooleanOp::Remove, vec![p]),
            (None, false) => (BooleanOp::New, Vec::new()),
            (None, true) => return Err("it cuts a body with nothing in it yet".into()),
        })
    }

    /// The parts an element name of `of`'s shape is looked for in: the part holding it now.
    fn scope_of(&self, of: &str) -> Option<PartId> {
        self.part_of.get(of).copied().or_else(|| {
            self.body_of(of)
                .and_then(|b| self.body_part.get(&b.name).copied())
        })
    }

    /// The cadrs edge FreeCAD's `Edge<n>` of `of` names (by its middle, which `of`'s stored
    /// shape gives), in part `only`.
    pub(crate) fn edge_ref(
        &mut self,
        of: &str,
        elem: &str,
        only: Option<PartId>,
    ) -> Option<EdgeRef> {
        let n = sub_index(elem, "Edge")?;
        let stored = self.stored(of)?;
        let p = *stored.edges.get(n.checked_sub(1)?)?;
        let parts = self.s.parts(self.el);
        let only = only.or_else(|| self.scope_of(of));
        [1e-4, 1e-3, 1e-2, 0.1, 0.5]
            .into_iter()
            .find_map(|tol| edge_near(&parts, only, p, tol))
    }

    /// The cadrs face FreeCAD's `Face<n>` of `of` names (the face its edges' middles bound).
    pub(crate) fn face_ref(
        &mut self,
        of: &str,
        elem: &str,
        only: Option<PartId>,
    ) -> Option<FaceRef> {
        let n = sub_index(elem, "Face")?;
        let stored = self.stored(of)?;
        let edges = stored.faces.get(n.checked_sub(1)?)?;
        let points: Vec<Vec3> = edges
            .iter()
            .filter_map(|e| stored.edges.get(*e).copied())
            .collect();
        if points.is_empty() {
            return None;
        }
        let parts = self.s.parts(self.el);
        let only = only.or_else(|| self.scope_of(of));
        [1e-4, 1e-3, 1e-2, 0.1, 0.5]
            .into_iter()
            .find_map(|tol| face_through(&parts, only, &points, tol))
    }

    /// The sketches (or regions, or faces) a feature's `Profile` names.
    pub(crate) fn profile(&mut self, o: &Object, prop: &str) -> Result<Profile, String> {
        let l = o.link(prop).ok_or("it has no profile")?.clone();
        self.profile_of(&l)
    }

    /// The sketches of a sweep's sections, one each.
    pub(crate) fn section_sketches(&mut self, links: &[LinkRef]) -> Result<Vec<FeatureId>, String> {
        let mut out = Vec::new();
        for l in links {
            let p = self.profile_of(l)?;
            let mut sk = p.sketches.clone();
            for r in &p.regions {
                if !sk.contains(&r.sketch) {
                    sk.push(r.sketch);
                }
            }
            match (&sk[..], p.faces.is_empty()) {
                ([s], true) => out.push(*s),
                _ => {
                    return Err(format!(
                        "its section {} is not one sketch",
                        self.label_of(&l.object)
                    ));
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn profile_of(&mut self, l: &LinkRef) -> Result<Profile, String> {
        let p = self
            .obj(&l.object)
            .ok_or("its profile is not in the file")?;
        // A curve the import made (a helix): the curve.
        if let Some(&f) = self.built.get(&l.object)
            && matches!(
                self.kind_of(f),
                Some(FeatureKind::Helix(_) | FeatureKind::Sketch3d(_))
            )
        {
            return Ok(Profile {
                curves: vec![cadrs_core::advanced::PathRef::Curve(f)],
                ..Profile::default()
            });
        }
        // A plain shape of edges (no faces): its edges drawn.
        if matches!(
            p.type_name.as_str(),
            "Part::Feature" | "Part::FeaturePython"
        ) && l.subs.is_empty()
            && let Some(profile) = self.edge_profile(&l.object)?
        {
            return Ok(profile);
        }
        // A face of sketches (Part::Face): its sketches.
        if p.type_name == "Part::Face" {
            let mut out = Profile::default();
            for s in p.links("Sources").to_vec() {
                let q = self.profile_of(&LinkRef {
                    object: s.object.clone(),
                    file: None,
                    subs: Vec::new(),
                })?;
                out.sketches.extend(q.sketches);
                out.regions.extend(q.regions);
                out.sketch = out.sketch.or(q.sketch);
            }
            return Ok(out);
        }
        let is_sketch = p.type_name.starts_with("Sketcher::") || self.drawn.contains_key(&l.object);
        let face_subs: Vec<String> = l
            .subs
            .iter()
            .map(|s| s.name.clone())
            .filter(|s| sub_index(s, "Face").is_some())
            .collect();
        if is_sketch && face_subs.is_empty() {
            let id = if self.drawn.contains_key(&l.object) {
                self.drawn[&l.object].feature
            } else {
                self.sketch(&l.object)?
            };
            let edges: Vec<usize> = l
                .subs
                .iter()
                .filter_map(|s| sub_index(&s.name, "Edge"))
                .collect();
            if !edges.is_empty()
                && let Some(regions) = self.chosen_regions(&l.object, id, &edges)
                && !regions.is_empty()
            {
                return Ok(Profile {
                    regions,
                    sketch: Some(l.object.clone()),
                    ..Profile::default()
                });
            }
            // (FreeCAD makes a face of each outer wire; a whole sketch in cadrs is one)
            if let Some(o) = self.obj(&l.object) {
                let all: Vec<usize> = (1..=shown_geometry(o).len()).collect();
                let picked = self.chosen_regions(&l.object, id, &all);
                if std::env::var_os("CADRS_FREECAD_DEBUG").is_some() {
                    eprintln!(
                        "[freecad] {}: {} shown, regions {:?}",
                        l.object,
                        all.len(),
                        picked.as_ref().map(|r| r.len())
                    );
                }
                if let Some(regions) = picked
                    && regions.len() > 1
                {
                    return Ok(Profile {
                        regions,
                        sketch: Some(l.object.clone()),
                        ..Profile::default()
                    });
                }
            }
            return Ok(Profile {
                sketches: vec![id],
                sketch: Some(l.object.clone()),
                ..Profile::default()
            });
        }
        let mut faces = Vec::new();
        for s in face_subs {
            faces
                .push(self.face_ref(&l.object, &s, None).ok_or_else(|| {
                    format!("its profile face {s} of {} is not found", p.label())
                })?);
        }
        if faces.is_empty() {
            // (a sheet the import made: its faces)
            if let Some(part) = self.part_of.get(&l.object).copied()
                && let Some(x) = self.s.parts(self.el).into_iter().find(|x| x.id == part)
                && x.kind == cadrs_core::parts::PartKind::Surface
            {
                for (i, f) in x.solid.faces.iter().enumerate() {
                    faces.push(FaceRef {
                        part,
                        face: f.name,
                        seed: crate::studio::point_on_face(&x, i).unwrap_or([0.0; 3]),
                    });
                }
            }
        }
        if faces.is_empty() {
            return Err(format!(
                "its profile ({}) has no cadrs counterpart",
                p.type_name
            ));
        }
        Ok(Profile {
            faces,
            ..Profile::default()
        })
    }

    /// The regions of sketch `name` (cadrs feature `f`) that FreeCAD's faces of its edges
    /// `edges` (`Edge<n>`: its shown curves in order) are: those bounded by them, a region in
    /// another's hole left out.
    fn chosen_regions(&self, name: &str, f: FeatureId, edges: &[usize]) -> Option<Vec<RegionRef>> {
        let o = self.obj(name)?;
        let d = self.drawn.get(name)?;
        let shown = shown_geometry(o);
        let mut chosen = std::collections::HashSet::new();
        for e in edges {
            let geo = *shown.get(e.checked_sub(1)?)?;
            chosen.insert(*d.curves.get(&geo)?);
        }
        let sk = sketch_of(self, f)?;
        let regions = cadrs_sketch::region::regions(&sk);
        let set = |v: &[CurveId]| -> Vec<CurveId> {
            let mut v = v.to_vec();
            v.sort();
            v.dedup();
            v
        };
        let picked: Vec<&cadrs_sketch::Region> = regions
            .iter()
            .filter(|r| {
                r.outer_curves.iter().all(|c| chosen.contains(c))
                    && r.hole_curves.iter().flatten().all(|c| chosen.contains(c))
            })
            .collect();
        let holes: Vec<Vec<CurveId>> = picked
            .iter()
            .flat_map(|r| r.hole_curves.iter().map(|h| set(h)))
            .collect();
        Some(
            picked
                .into_iter()
                .filter(|r| !holes.contains(&set(&r.outer_curves)))
                .map(|r| RegionRef::new(f, r))
                .collect(),
        )
    }

    /// The normal of a profile: its sketch's plane's, or its first face's.
    pub(crate) fn profile_normal(&self, sketches: &[FeatureId], faces: &[FaceRef]) -> Option<Vec3> {
        if let Some(f) = sketches.first() {
            let d = self.drawn.values().find(|d| d.feature == *f)?;
            return Some(d.frame.normal());
        }
        let fr = faces.first()?;
        let parts = self.s.parts(self.el);
        let part = parts.iter().find(|p| p.id == fr.part)?;
        let i = part.solid.faces.iter().position(|f| f.name == fr.face)?;
        let f = &part.solid.faces[i];
        let t = f.first_triangle * 3;
        let idx = part.solid.indices.get(t..t + 3)?;
        let p: Vec<Vec3> = idx
            .iter()
            .map(|&k| part.solid.positions[k as usize])
            .collect();
        unit(cross(sub(p[1], p[0]), sub(p[2], p[0])))
    }

    /// A direction as a cadrs reference: a default plane's normal, else a fixed plane's
    /// (made for it); and whether it goes against that reference.
    pub(crate) fn dir_from_vector(
        &mut self,
        v: Vec3,
        label: &str,
    ) -> Result<(DirectionRef, bool), String> {
        let v = unit(v).ok_or("a zero direction")?;
        for p in PlaneRef::ALL {
            let f = p.frame();
            let n = cross(f.u, f.v);
            let d = dot(n, v);
            if d.abs() > 1.0 - 1e-9 {
                return Ok((DirectionRef::PlaneNormal(p), d < 0.0));
            }
        }
        let any = if v[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let x = unit(cross(v, any)).ok_or("a zero direction")?;
        let y = cross(v, x);
        let plane = self.fixed_plane(
            &Frame {
                origin: [0.0; 3],
                x,
                y,
            },
            &format!("{label} direction"),
        )?;
        Ok((DirectionRef::PlaneNormal(plane), false))
    }

    /// The model-space direction of a link to an axis, a line, a plane (its normal) or a
    /// sketch's axis or line.
    pub(crate) fn link_direction(&mut self, l: &LinkRef) -> Option<Vec3> {
        let o = self.obj(&l.object)?;
        let elem = l.subs.first().map(|s| s.name.as_str()).unwrap_or("");
        let g = self.global(&l.object);
        let t = o.type_name.as_str();
        if t.starts_with("Sketcher::") {
            let f = Frame::of(&g);
            return match elem {
                "H_Axis" => Some(f.x),
                "V_Axis" => Some(f.y),
                "N_Axis" | "" => Some(f.normal()),
                s => {
                    let d = self.drawn.get(&l.object)?.clone();
                    let n = sub_index(s, "Edge").or_else(|| sub_index(s, "Axis").map(|a| a + 1))?;
                    let c = if s.contains("Axis") {
                        *d.axes.get(n - 1)?
                    } else {
                        *d.curves.get(&((n - 1) as i32))?
                    };
                    let sk = sketch_of(self, d.feature)?;
                    let (a, b) = sk.curve_ends(c)?;
                    let (a, b) = (sk.pos(a), sk.pos(b));
                    Some(sub(f.world(b.x, b.y), f.world(a.x, a.y)))
                }
            };
        }
        if t == "App::Line" {
            return Some(rotate(&g, [1.0, 0.0, 0.0]));
        }
        if t == "PartDesign::Line" {
            return Some(rotate(&g, [0.0, 0.0, 1.0]));
        }
        if t == "App::Plane" || t == "PartDesign::Plane" {
            return Some(rotate(&g, [0.0, 0.0, 1.0]));
        }
        None
    }

    /// A pattern's or extrude's direction (`prop`): a feature's edge or face as such, else a
    /// direction made from the axis or plane it names. With whether it is reversed.
    pub(crate) fn direction_ref(
        &mut self,
        o: &Object,
        prop: &str,
    ) -> Result<(DirectionRef, bool), String> {
        let l = o.link(prop).ok_or("it has no direction")?.clone();
        let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
        let target = self
            .obj(&l.object)
            .ok_or("its direction is not in the file")?;
        if !target.type_name.starts_with("Sketcher::") {
            if sub_index(&elem, "Edge").is_some() {
                let e = self
                    .edge_ref(&l.object, &elem, None)
                    .ok_or_else(|| format!("its direction {elem} is not found"))?;
                return Ok((DirectionRef::Edge(e), false));
            }
            if sub_index(&elem, "Face").is_some() {
                let f = self
                    .face_ref(&l.object, &elem, None)
                    .ok_or_else(|| format!("its direction {elem} is not found"))?;
                return Ok((DirectionRef::FaceNormal(f), false));
            }
        } else if let Some(n) = sub_index(&elem, "Edge")
            && let Some(d) = self.drawn.get(&l.object)
            && let Some(&c) = d.curves.get(&((n - 1) as i32))
        {
            return Ok((
                DirectionRef::SketchLine {
                    sketch: d.feature,
                    curve: c,
                },
                false,
            ));
        }
        let v = self.link_direction(&l).ok_or_else(|| {
            format!(
                "its direction ({}) has no cadrs counterpart",
                target.type_name
            )
        })?;
        let label = o.label().to_string();
        self.dir_from_vector(v, &label)
    }

    /// A construction line along `dir` through `base` (model space) in sketch `d`, None when
    /// the line isn't in its plane.
    pub(crate) fn line_in(
        &mut self,
        d: &Drawn,
        base: Vec3,
        dir: Vec3,
    ) -> Result<Option<CurveId>, String> {
        let n = d.frame.normal();
        let dir = unit(dir).ok_or("a zero axis")?;
        if dot(dir, n).abs() > 1e-9 || dot(sub(base, d.frame.origin), n).abs() > 1e-7 {
            return Ok(None);
        }
        let a = d.frame.local(base);
        let b = d.frame.local(add(base, scale(dir, 10.0)));
        self.add_curve(
            d.feature,
            SketchOp::AddPolyline {
                points: vec![a, b],
                closed: false,
                construction: true,
                label: "Add line",
            },
        )
    }

    /// An axis through `base` along `dir`: an origin axis when it is one, else a construction
    /// line in `profile` (when it lies there) or in a sketch of its own.
    pub(crate) fn axis_from_line(
        &mut self,
        base: Vec3,
        dir: Vec3,
        profile: Option<&Drawn>,
        label: &str,
    ) -> Result<(AxisRef, bool), String> {
        let d = unit(dir).ok_or("a zero axis")?;
        if norm(cross(base, d)) < 1e-9 {
            for (k, a) in [OriginAxis::X, OriginAxis::Y, OriginAxis::Z]
                .into_iter()
                .enumerate()
            {
                if d[k].abs() > 1.0 - 1e-12 {
                    return Ok((AxisRef::Origin(a), d[k] < 0.0));
                }
            }
        }
        if let Some(p) = profile
            && let Some(c) = self.line_in(p, base, d)?
        {
            return Ok((
                AxisRef::SketchCurve {
                    sketch: p.feature,
                    curve: c,
                },
                false,
            ));
        }
        self.helper_axis(base, d, label)
    }

    /// An axis through `base` along `d`: a construction line from `base` in a sketch of its own.
    pub(crate) fn helper_axis(
        &mut self,
        base: Vec3,
        d: Vec3,
        label: &str,
    ) -> Result<(AxisRef, bool), String> {
        let d = unit(d).ok_or("a zero axis")?;
        let any = if d[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let y = unit(cross(cross(d, any), d)).ok_or("a zero axis")?;
        let frame = Frame {
            origin: base,
            x: d,
            y,
        };
        let plane = self.plane_for(&frame, &format!("{label} axis"), None)?;
        let f = FeatureId::new();
        run(
            &mut self.s,
            &AddSketch {
                element: self.el,
                feature: f,
                plane: Some(plane),
            },
        )?;
        self.rename(f, &format!("{label} axis"));
        let c = self
            .add_curve(
                f,
                SketchOp::AddPolyline {
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)],
                    closed: false,
                    construction: true,
                    label: "Add line",
                },
            )?
            .ok_or("the axis line was not drawn")?;
        Ok((
            AxisRef::SketchCurve {
                sketch: f,
                curve: c,
            },
            false,
        ))
    }

    /// A revolve's or polar pattern's axis (`prop`), with whether it is reversed.
    pub(crate) fn axis_ref(
        &mut self,
        o: &Object,
        prop: &str,
        profile: Option<&Drawn>,
    ) -> Result<(AxisRef, bool), String> {
        let l = o.link(prop).ok_or("it has no axis")?.clone();
        let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
        let target = self.obj(&l.object).ok_or("its axis is not in the file")?;
        let label = o.label().to_string();
        if target.type_name.starts_with("Sketcher::") {
            let d = self
                .drawn
                .get(&l.object)
                .cloned()
                .ok_or("its axis's sketch is not drawn")?;
            let f = d.frame;
            match elem.as_str() {
                "H_Axis" | "V_Axis" | "N_Axis" | "" => {
                    let dir = match elem.as_str() {
                        "H_Axis" => f.x,
                        "V_Axis" => f.y,
                        _ => f.normal(),
                    };
                    return self.axis_from_line(f.origin, dir, Some(&d), &label);
                }
                s => {
                    let c = if let Some(n) = sub_index(s, "Axis") {
                        d.axes.get(n).copied()
                    } else if let Some(n) = sub_index(s, "Edge") {
                        d.curves.get(&((n - 1) as i32)).copied()
                    } else {
                        None
                    };
                    let c = c.ok_or_else(|| format!("its axis {s} is not drawn"))?;
                    return Ok((
                        AxisRef::SketchCurve {
                            sketch: d.feature,
                            curve: c,
                        },
                        false,
                    ));
                }
            }
        }
        if sub_index(&elem, "Edge").is_some() {
            let e = self
                .edge_ref(&l.object, &elem, None)
                .ok_or_else(|| format!("its axis {elem} is not found"))?;
            return Ok((AxisRef::Edge(e), false));
        }
        if sub_index(&elem, "Face").is_some() {
            let f = self
                .face_ref(&l.object, &elem, None)
                .ok_or_else(|| format!("its axis {elem} is not found"))?;
            return Ok((AxisRef::Face(f), false));
        }
        let g = self.global(&l.object);
        let dir = self
            .link_direction(&l)
            .ok_or_else(|| format!("its axis ({}) has no cadrs counterpart", target.type_name))?;
        self.axis_from_line(g.position, dir, profile, &label)
    }

    /// A mirror's plane (`prop`).
    pub(crate) fn mirror_plane(&mut self, o: &Object, prop: &str) -> Result<MirrorPlane, String> {
        let l = o.link(prop).ok_or("it has no mirror plane")?.clone();
        let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
        let target = self.obj(&l.object).ok_or("its plane is not in the file")?;
        let label = o.label().to_string();
        if let Some(p) = self.planes.get(&l.object) {
            return Ok(MirrorPlane::Plane(*p));
        }
        if target.type_name.starts_with("Sketcher::") {
            let d = self
                .drawn
                .get(&l.object)
                .cloned()
                .ok_or("its sketch is not drawn")?;
            let f = d.frame;
            let (origin, dir) = match elem.as_str() {
                "H_Axis" => (f.origin, f.x),
                "V_Axis" => (f.origin, f.y),
                "" | "N_Axis" => {
                    return Ok(MirrorPlane::Plane(self.plane_for(&f, &label, None)?));
                }
                s => {
                    let n = sub_index(s, "Edge")
                        .ok_or_else(|| format!("its plane {s} has no cadrs counterpart"))?;
                    let c = *d
                        .curves
                        .get(&((n - 1) as i32))
                        .ok_or("its line is not drawn")?;
                    let sk = sketch_of(self, d.feature).ok_or("no sketch")?;
                    let (a, b) = sk.curve_ends(c).ok_or("not a line")?;
                    let (a, b) = (sk.pos(a), sk.pos(b));
                    let (pa, pb) = (f.world(a.x, a.y), f.world(b.x, b.y));
                    (pa, sub(pb, pa))
                }
            };
            let x = unit(dir).ok_or("a zero line")?;
            let frame = Frame {
                origin,
                x,
                y: f.normal(),
            };
            return Ok(MirrorPlane::Plane(self.plane_for(
                &frame,
                &format!("{label} mirror"),
                None,
            )?));
        }
        if sub_index(&elem, "Face").is_some() {
            let fr = self
                .face_ref(&l.object, &elem, None)
                .ok_or_else(|| format!("its plane {elem} is not found"))?;
            return Ok(MirrorPlane::Face(fr));
        }
        if matches!(
            target.type_name.as_str(),
            "App::Plane" | "PartDesign::Plane"
        ) {
            let f = Frame::of(&self.global(&l.object));
            let p = self.plane_for(&f, &format!("{label} mirror"), None)?;
            return Ok(MirrorPlane::Plane(p));
        }
        Err(format!(
            "its plane ({}) has no cadrs counterpart",
            target.type_name
        ))
    }

    // Dispatch ----------------------------------------------------------------------------

    pub(crate) fn partdesign(&mut self, o: &Object) -> Result<Outcome, String> {
        let t = o.type_name.trim_start_matches("PartDesign::");
        match t {
            "Pad" => self.extrude(o, false),
            "Pocket" => self.extrude(o, true),
            "Revolution" => self.revolve(o, false),
            "Groove" => self.revolve(o, true),
            "Fillet" => self.fillet(o),
            "Chamfer" => self.chamfer(o),
            "Draft" => self.draft(o),
            "Thickness" => self.thickness(o),
            "Hole" => self.hole(o),
            "LinearPattern" | "PolarPattern" | "Mirrored" => self.transformed(o),
            "MultiTransform" => self.multi_transform(o),
            "Boolean" => self.pd_boolean(o),
            "AdditivePipe" => self.pipe(o, false),
            "SubtractivePipe" => self.pipe(o, true),
            "AdditiveLoft" => self.loft(o, false),
            "SubtractiveLoft" => self.loft(o, true),
            "Plane" => {
                let f = Frame::of(&self.global(&o.name));
                let label = o.label().to_string();
                let p = self.fixed_plane(&f, &label)?;
                self.planes.insert(o.name.clone(), p);
                Ok(Outcome::Built)
            }
            "Line" | "Point" | "CoordinateSystem" => Ok(Outcome::Partial(
                "reference geometry: cadrs uses its position where features name it".into(),
            )),
            "ShapeBinder" | "SubShapeBinder" => Ok(Outcome::Partial(
                "reference geometry: features that use it are given what it binds".into(),
            )),
            "FeatureBase" => {
                let base = o
                    .link("BaseFeature")
                    .map(|l| l.object.clone())
                    .ok_or("its base is not named")?;
                let p = *self.part_of.get(&base).ok_or("its base was not imported")?;
                let body = self
                    .body_of(&o.name)
                    .map(|b| b.name.clone())
                    .ok_or("not in a body")?;
                self.body_part.insert(body.clone(), p);
                self.part_of.insert(o.name.clone(), p);
                self.owner.insert(p, o.name.clone());
                Ok(Outcome::Built)
            }
            "AdditiveHelix" => self.helix(o, false),
            "SubtractiveHelix" => self.helix(o, true),
            t if t.starts_with("Additive") || t.starts_with("Subtractive") => {
                let remove = t.starts_with("Subtractive");
                let shape = t
                    .trim_start_matches("Additive")
                    .trim_start_matches("Subtractive");
                self.primitive(o, shape, if remove { Prim::Remove } else { Prim::Add })
            }
            _ => Err(format!("{} has no cadrs counterpart", o.type_name)),
        }
    }

    fn body_name(&self, o: &Object) -> Option<String> {
        self.body_of(&o.name).map(|b| b.name.clone())
    }

    fn dest_of(&self, o: &Object) -> Dest {
        match self.body_name(o) {
            Some(b) => Dest::Body(b),
            None => Dest::New,
        }
    }

    // Pad and Pocket ------------------------------------------------------------------------

    fn extrude(&mut self, o: &Object, remove: bool) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let Profile {
            sketches,
            regions,
            faces,
            ..
        } = self.profile(o, "Profile")?;
        let (op, scope) = self.merge(body.as_deref(), remove)?;
        let ty = self.enum_text(o, "Type");
        let side = self.enum_text(o, "SideType");
        let symmetric = o.bool("Midplane") == Some(true) || side == "Symmetric";
        let two = ty == "TwoLengths" || side == "Two sides";
        let reversed = o.bool("Reversed") == Some(true);
        let mut notes = Vec::new();
        let mut x = ExtrudeFeature {
            sketches,
            regions,
            faces,
            op,
            merge_scope: scope.clone(),
            merge_scope_set: !scope.is_empty(),
            ..ExtrudeFeature::default()
        };
        let (_, end) = self.end_of(o, &ty, "Length", "UpToFace", "Offset", &mut notes)?;
        apply_end(&mut x, end);
        x.symmetric = symmetric;
        let (taper, taper_e) = self.quantity(o, "TaperAngle", "deg");
        if taper.abs() > 1e-12 {
            x.draft = Some(ExtrudeDraft {
                angle: taper.abs(),
                expr: taper_e,
                flip: taper < 0.0,
                style: DraftStyle::InPlane,
            });
        }
        if two && o.f64("TaperAngle2").is_some_and(|a| a.abs() > 1e-12) {
            notes.push("its second side's taper is left out".into());
        }
        // (a custom direction's length taken along the sketch's normal: the depth along it)
        let mut along: Option<f64> = None;
        if o.bool("UseCustomVector") == Some(true)
            || o.link("ReferenceAxis")
                .is_some_and(|l| !l.object.is_empty())
        {
            let d = o.value("Direction").and_then(|v| match v {
                crate::reader::Value::Vector(d) => Some(*d),
                _ => None,
            });
            if let Some(d) = d {
                let body_g = body.as_deref().map(|b| self.global(b)).unwrap_or_default();
                let w = rotate(&body_g, d);
                let label = o.label().to_string();
                let (dr, against) = self.dir_from_vector(w, &label)?;
                x.direction = Some(dr);
                x.flip ^= against;
                if o.bool("AlongSketchNormal") != Some(false)
                    && let Some(n) = self.profile_normal(&x.sketches, &x.faces)
                    && let Some(u) = unit(w)
                {
                    let c = dot(u, n).abs();
                    if c > 1e-9 && c < 1.0 - 1e-12 {
                        along = Some(c);
                    }
                }
            }
        }
        if two {
            let ty2 = if ty == "TwoLengths" {
                "Length".to_string()
            } else {
                self.enum_text(o, "Type2")
            };
            let (_, mut e2) =
                self.end_of(o, &ty2, "Length2", "UpToFace2", "Offset2", &mut notes)?;
            if let Some(c) = along
                && e2.end == EndType::Blind
            {
                e2.depth /= c;
                e2.depth_expr = format!("({}) / {}", e2.depth_expr, fmt_num(c));
            }
            x.second = Some(e2);
        }
        // The readings: either way along the normal (FreeCAD pads along it and pockets
        // against it, Reversed the other way), a symmetric depth whole or halved, a taper
        // either way.
        let first_flip = x.flip ^ reversed ^ remove;
        let mut readings = Vec::new();
        for flip in [first_flip, !first_flip] {
            let mut depths = vec![(x.depth, x.depth_expr.clone())];
            if let Some(c) = along
                && x.end == EndType::Blind
            {
                depths.insert(
                    0,
                    (x.depth / c, format!("({}) / {}", x.depth_expr, fmt_num(c))),
                );
            }
            if symmetric && x.end == EndType::Blind {
                let halves: Vec<(f64, String)> = depths
                    .iter()
                    .map(|(d, e)| (d / 2.0, format!("({e}) / 2")))
                    .collect();
                depths.extend(halves);
            }
            for (d, e) in depths {
                let mut tapers = vec![x.draft.clone()];
                if let Some(dr) = &x.draft {
                    tapers.push(Some(ExtrudeDraft {
                        flip: !dr.flip,
                        style: DraftStyle::InPlane,
                        ..dr.clone()
                    }));
                }
                for t in tapers {
                    let mut y = x.clone();
                    y.flip = flip;
                    y.depth = d;
                    y.depth_expr = e.clone();
                    y.draft = t;
                    readings.push(FeatureKind::Extrude(y));
                }
            }
        }
        let into = self.dest_of(o);
        self.settle(
            &o.name,
            "Extrude",
            readings,
            into,
            Vec::new(),
            (!notes.is_empty()).then(|| notes.join("; ")),
        )
    }

    /// One end of a Pad or Pocket: its type, depth, the face it goes up to, its offset.
    fn end_of(
        &mut self,
        o: &Object,
        ty: &str,
        length: &str,
        upto: &str,
        offset: &str,
        notes: &mut Vec<String>,
    ) -> Result<(EndType, EndCondition), String> {
        let (len, len_e) = self.quantity(o, length, "mm");
        let mut e = EndCondition {
            end: EndType::Blind,
            depth: len,
            depth_expr: len_e,
            ..EndCondition::default()
        };
        match ty {
            "Length" | "" => {}
            "ThroughAll" | "UpToLast" => e.end = EndType::ThroughAll,
            "UpToFirst" => e.end = EndType::UpToNext,
            "UpToFace" => {
                let l = o.link(upto).ok_or("it goes up to no face")?.clone();
                let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
                let face = if sub_index(&elem, "Face").is_some() {
                    self.face_ref(&l.object, &elem, None)
                } else {
                    None
                };
                match face {
                    Some(f) => {
                        e.end = EndType::UpToFace;
                        e.up_to = Some(UpTo::Face(f));
                    }
                    None => {
                        return Err(format!(
                            "the face it goes up to ({} {elem}) is not found",
                            self.label_of(&l.object)
                        ));
                    }
                }
            }
            "UpToShape" => {
                let shape_prop = if upto.ends_with('2') {
                    "UpToShape2"
                } else {
                    "UpToShape"
                };
                let Some(l) = o.links(shape_prop).first().cloned() else {
                    // (no shape: up to its body's own)
                    let p = self
                        .body_of(&o.name)
                        .and_then(|b| self.body_part.get(&b.name).copied())
                        .ok_or("it goes up to no shape")?;
                    e.end = EndType::UpToPart;
                    e.up_to = Some(UpTo::Part(p));
                    return Ok((e.end, e));
                };
                let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
                if sub_index(&elem, "Face").is_some() {
                    let f = self.face_ref(&l.object, &elem, None).ok_or_else(|| {
                        format!(
                            "the face it goes up to ({} {elem}) is not found",
                            self.label_of(&l.object)
                        )
                    })?;
                    e.end = EndType::UpToFace;
                    e.up_to = Some(UpTo::Face(f));
                } else {
                    let p = self.scope_of(&l.object).ok_or_else(|| {
                        format!(
                            "the shape it goes up to ({}) was not imported",
                            self.label_of(&l.object)
                        )
                    })?;
                    e.end = EndType::UpToPart;
                    e.up_to = Some(UpTo::Part(p));
                }
            }
            other => return Err(format!("its type {other} has no cadrs counterpart")),
        }
        if e.end != EndType::Blind {
            let (off, off_e) = self.quantity(o, offset, "mm");
            if off.abs() > 1e-12 {
                e.offset = Some(Offset {
                    value: off.abs(),
                    expr: off_e,
                    flip: off < 0.0,
                });
            }
        }
        let _ = notes;
        Ok((e.end, e))
    }

    // Revolution and Groove ------------------------------------------------------------------

    fn revolve(&mut self, o: &Object, remove: bool) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let Profile {
            sketches,
            regions,
            faces,
            sketch,
            ..
        } = self.profile(o, "Profile")?;
        let drawn = sketch.as_ref().and_then(|s| self.drawn.get(s).cloned());
        let (op, scope) = self.merge(body.as_deref(), remove)?;
        let (axis, against) = match self.axis_ref(o, "ReferenceAxis", drawn.as_ref()) {
            Ok(a) => a,
            Err(_) => {
                // (the resolved axis, in the body's coordinates)
                let v = |p: &str| match o.value(p) {
                    Some(crate::reader::Value::Vector(d)) => Some(*d),
                    _ => None,
                };
                let g = body.as_deref().map(|b| self.global(b)).unwrap_or_default();
                let base = g.apply(v("Base").ok_or("it has no axis")?);
                let dir = rotate(&g, v("Axis").ok_or("it has no axis")?);
                let label = o.label().to_string();
                self.axis_from_line(base, dir, drawn.as_ref(), &label)?
            }
        };
        let ty = self.enum_text(o, "Type");
        let (angle, angle_e) = self.quantity(o, "Angle", "deg");
        let symmetric = o.bool("Midplane") == Some(true);
        let mut x = RevolveFeature {
            sketches,
            regions,
            faces,
            op,
            merge_scope: scope.clone(),
            merge_scope_set: !scope.is_empty(),
            axis: Some(axis),
            ..RevolveFeature::default()
        };
        match ty.as_str() {
            "Angle" | "" | "TwoAngles" => {
                if angle >= 360.0 - 1e-9 && ty != "TwoAngles" {
                    x.kind = RevolveType::Full;
                } else {
                    x.kind = if symmetric {
                        RevolveType::Symmetric
                    } else {
                        RevolveType::Blind
                    };
                    x.angle = angle;
                    x.angle_expr = angle_e.clone();
                }
                if ty == "TwoAngles" {
                    let (a2, a2_e) = self.quantity(o, "Angle2", "deg");
                    x.second = Some(EndCondition {
                        end: EndType::Blind,
                        depth: a2,
                        depth_expr: a2_e,
                        ..EndCondition::default()
                    });
                }
            }
            "UpToFirst" => x.kind = RevolveType::UpToNext,
            "ThroughAll" | "UpToLast" => x.kind = RevolveType::Full,
            "UpToFace" => {
                let l = o.link("UpToFace").ok_or("it turns up to no face")?.clone();
                let elem = l.subs.first().map(|s| s.name.clone()).unwrap_or_default();
                let f = self.face_ref(&l.object, &elem, None).ok_or_else(|| {
                    format!(
                        "the face it turns up to ({} {elem}) is not found",
                        self.label_of(&l.object)
                    )
                })?;
                x.kind = RevolveType::UpToFace;
                x.up_to = Some(UpTo::Face(f));
            }
            other => return Err(format!("its type {other} has no cadrs counterpart")),
        }
        let first = against ^ (o.bool("Reversed") == Some(true));
        let mut readings = Vec::new();
        for flip in [first, !first] {
            let mut y = x.clone();
            y.flip = flip;
            readings.push(FeatureKind::Revolve(y.clone()));
            if y.kind == RevolveType::Symmetric {
                y.angle = angle / 2.0;
                y.angle_expr = format!("({angle_e}) / 2");
                readings.push(FeatureKind::Revolve(y));
            }
        }
        let into = self.dest_of(o);
        self.settle(&o.name, "Revolve", readings, into, Vec::new(), None)
    }

    // Dress-ups ---------------------------------------------------------------------------

    /// The edges and faces a dress-up's `Base` names (all the body's edges for
    /// `UseAllEdges`), and how many were not found.
    fn dressed(&mut self, o: &Object) -> Result<(Vec<EdgeOrFace>, usize), String> {
        let body = self.body_name(o);
        let only = body.as_deref().and_then(|b| self.body_part.get(b).copied());
        if o.bool("UseAllEdges") == Some(true)
            && let Some(p) = only
        {
            let parts = self.s.parts(self.el);
            let part = parts.iter().find(|x| x.id == p).ok_or("its body is gone")?;
            let edges = part
                .solid
                .edges
                .iter()
                .filter(|e| !e.points.is_empty())
                .map(|e| {
                    EdgeOrFace::Edge(EdgeRef {
                        part: p,
                        edge: e.name,
                        seed: e.midpoint(),
                    })
                })
                .collect();
            return Ok((edges, 0));
        }
        let l = o.link("Base").ok_or("it names no edges")?.clone();
        let mut out = Vec::new();
        let mut missing = 0;
        for s in &l.subs {
            let r = if sub_index(&s.name, "Edge").is_some() {
                self.edge_ref(&l.object, &s.name, only)
                    .map(EdgeOrFace::Edge)
            } else if sub_index(&s.name, "Face").is_some() {
                self.face_ref(&l.object, &s.name, only)
                    .map(EdgeOrFace::Face)
            } else {
                None
            };
            match r {
                Some(r) => out.push(r),
                None => missing += 1,
            }
        }
        if out.is_empty() {
            return Err("none of the edges it names is found".into());
        }
        Ok((out, missing))
    }

    fn fillet(&mut self, o: &Object) -> Result<Outcome, String> {
        let (entities, missing) = self.dressed(o)?;
        let (r, r_e) = self.quantity(o, "Radius", "mm");
        let x = FilletFeature {
            entities,
            size: r,
            size_expr: r_e,
            ..FilletFeature::default()
        };
        let into = self.dest_of(o);
        let note = (missing > 0).then(|| format!("{missing} of its edges were not found"));
        self.settle(
            &o.name,
            "Fillet",
            vec![FeatureKind::Fillet(x)],
            into,
            Vec::new(),
            note,
        )
    }

    fn chamfer(&mut self, o: &Object) -> Result<Outcome, String> {
        let (entities, missing) = self.dressed(o)?;
        let (d1, d1_e) = self.quantity(o, "Size", "mm");
        let (d2, d2_e) = self.quantity(o, "Size2", "mm");
        let (a, a_e) = self.quantity(o, "Angle", "deg");
        let kind = match self.enum_text(o, "ChamferType").as_str() {
            "Two distances" => ChamferType::TwoDistances,
            "Distance and Angle" => ChamferType::DistanceAngle,
            _ => ChamferType::EqualDistance,
        };
        let x = ChamferFeature {
            entities,
            kind,
            distance: d1,
            distance_expr: d1_e,
            distance2: d2,
            distance2_expr: d2_e,
            angle: a,
            angle_expr: a_e,
            flip: o.bool("FlipDirection") == Some(true),
            ..ChamferFeature::default()
        };
        let mut readings = vec![FeatureKind::Chamfer(x.clone())];
        if kind != ChamferType::EqualDistance {
            readings.push(FeatureKind::Chamfer(ChamferFeature { flip: !x.flip, ..x }));
        }
        let into = self.dest_of(o);
        let note = (missing > 0).then(|| format!("{missing} of its edges were not found"));
        self.settle(&o.name, "Chamfer", readings, into, Vec::new(), note)
    }

    fn draft(&mut self, o: &Object) -> Result<Outcome, String> {
        let (entities, missing) = self.dressed(o)?;
        let faces: Vec<FaceRef> = entities
            .into_iter()
            .filter_map(|e| match e {
                EdgeOrFace::Face(f) => Some(f),
                EdgeOrFace::Edge(_) => None,
            })
            .collect();
        if faces.is_empty() {
            return Err("none of the faces it drafts is found".into());
        }
        let neutral = Some(self.neutral(o)?);
        let (a, a_e) = self.quantity(o, "Angle", "deg");
        let x = DraftFeature {
            neutral,
            faces,
            angle: a,
            angle_expr: a_e,
            flip: o.bool("Reversed") == Some(true),
            ..DraftFeature::default()
        };
        let mut notes = Vec::new();
        if o.link("PullDirection")
            .is_some_and(|l| !l.object.is_empty())
        {
            notes.push("its pull direction is taken as its neutral plane's normal".to_string());
        }
        if missing > 0 {
            notes.push(format!("{missing} of its faces were not found"));
        }
        let readings = vec![
            FeatureKind::Draft(x.clone()),
            FeatureKind::Draft(DraftFeature { flip: !x.flip, ..x }),
        ];
        let into = self.dest_of(o);
        self.settle(
            &o.name,
            "Draft",
            readings,
            into,
            Vec::new(),
            (!notes.is_empty()).then(|| notes.join("; ")),
        )
    }

    fn neutral(&mut self, o: &Object) -> Result<MirrorPlane, String> {
        self.mirror_plane(o, "NeutralPlane")
            .map_err(|e| e.replace("mirror plane", "neutral plane"))
    }

    fn thickness(&mut self, o: &Object) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let part = body
            .as_deref()
            .and_then(|b| self.body_part.get(b).copied())
            .ok_or("its body has nothing in it")?;
        let (entities, missing) = self.dressed(o)?;
        let faces: Vec<FaceRef> = entities
            .into_iter()
            .filter_map(|e| match e {
                EdgeOrFace::Face(f) => Some(f),
                EdgeOrFace::Edge(_) => None,
            })
            .collect();
        let (t, t_e) = self.quantity(o, "Value", "mm");
        let mode = self.enum_text(o, "Mode");
        if !mode.is_empty() && mode != "Skin" {
            return Err(format!("its mode {mode} has no cadrs counterpart"));
        }
        let rounded = self.enum_text(o, "Join") == "Arc";
        let outward = o.bool("Reversed") != Some(true);
        let x = ShellFeature {
            faces,
            parts: vec![part],
            thickness: t,
            thickness_expr: t_e,
            outward,
            rounded,
            ..ShellFeature::default()
        };
        let mut readings = Vec::new();
        for out in [outward, !outward] {
            for r in [rounded, !rounded] {
                readings.push(FeatureKind::Shell(ShellFeature {
                    outward: out,
                    rounded: r,
                    ..x.clone()
                }));
            }
        }
        let into = self.dest_of(o);
        let note = (missing > 0).then(|| format!("{missing} of its faces were not found"));
        self.settle(&o.name, "Shell", readings, into, Vec::new(), note)
    }

    // Hole --------------------------------------------------------------------------------

    fn hole(&mut self, o: &Object) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let (_, scope) = self.merge(body.as_deref(), true)?;
        let Profile { sketch, .. } = self.profile(o, "Profile")?;
        let sketch = sketch.ok_or("its profile is not a sketch")?;
        let d = self
            .drawn
            .get(&sketch)
            .cloned()
            .ok_or("its sketch is not drawn")?;
        // (the circles' centres: where FreeCAD drills)
        let geometry = sketch_of(self, d.feature).ok_or("no sketch")?;
        let mut points: Vec<HolePoint> = Vec::new();
        for (_, c) in geometry.curves.iter() {
            if c.construction {
                continue;
            }
            if let CurveKind::Circle { center, .. } | CurveKind::Arc { center, .. } = c.kind
                && !points.iter().any(|p| p.point == center)
            {
                points.push(HolePoint {
                    sketch: d.feature,
                    point: center,
                });
            }
        }
        if points.is_empty() {
            return Err("its sketch has no circles to drill at".into());
        }
        let (dia, dia_e) = self.quantity(o, "Diameter", "mm");
        let (depth, depth_e) = self.quantity(o, "Depth", "mm");
        let mut spec = HoleSpec::new(format!("{} mm", fmt_num(dia)));
        spec.diameter = Length {
            value: dia,
            expr: dia_e,
        };
        spec.start = HoleStart::SketchPlane;
        spec.end = if self.enum_text(o, "DepthType") == "ThroughAll" {
            HoleEnd::ThroughAll
        } else {
            HoleEnd::Blind
        };
        spec.depth = Length {
            value: depth,
            expr: depth_e,
        };
        if self.enum_text(o, "DrillPoint") == "Angled" {
            let (a, a_e) = self.quantity(o, "DrillPointAngle", "deg");
            spec.tip_angle = Length {
                value: a,
                expr: a_e,
            };
        } else {
            spec.tip_angle = Length::deg(180.0);
        }
        let cut = self.enum_text(o, "HoleCutType");
        let (cd, cd_e) = self.quantity(o, "HoleCutDiameter", "mm");
        let (cdepth, cdepth_e) = self.quantity(o, "HoleCutDepth", "mm");
        let (ca, ca_e) = self.quantity(o, "HoleCutCountersinkAngle", "deg");
        let sink = cut.contains("sink")
            || cut.contains("10642")
            || cut.contains("7046")
            || cut.contains("2009");
        if cut != "None" && !cut.is_empty() && cd > dia {
            if sink {
                spec.style = HoleStyle::Countersink;
                spec.csink_diameter = Length {
                    value: cd,
                    expr: cd_e,
                };
                spec.csink_angle = Length {
                    value: ca,
                    expr: ca_e,
                };
            } else {
                spec.style = HoleStyle::Counterbore;
                spec.cbore_diameter = Length {
                    value: cd,
                    expr: cd_e,
                };
                spec.cbore_depth = Length {
                    value: cdepth,
                    expr: cdepth_e,
                };
            }
        }
        let mut notes = Vec::new();
        if o.bool("Threaded") == Some(true) {
            // A cosmetic thread: cadrs's tapped hole, drilled at FreeCAD's diameter, its thread
            // in the callout.
            let kind = self.enum_text(o, "ThreadType");
            let size = self.enum_text(o, "ThreadSize");
            let (pitch, _) = self.quantity(o, "ThreadPitch", "mm");
            spec.hole_type = HoleType::Tapped;
            spec.pitch = thread_designation(&kind, &size, pitch);
            spec.left_hand = self.enum_text(o, "ThreadDirection") == "Left";
            let class = self.enum_text(o, "ThreadClass");
            if !class.is_empty() && class != "None" {
                spec.thread_class = true;
                spec.class = class;
            }
            spec.tapped_depth = if self.enum_text(o, "ThreadDepthType") == "Hole Depth" {
                spec.depth.clone()
            } else {
                let (v, e) = self.quantity(o, "ThreadDepth", "mm");
                Length { value: v, expr: e }
            };
            if o.bool("ModelThread") == Some(true) {
                notes.push(
                    "its modelled thread is drilled as a tapped hole of its diameter".to_string(),
                );
            }
        }
        if o.bool("Tapered") == Some(true) {
            notes.push("its taper is left out".to_string());
        }
        if cut == "Counterdrill" {
            notes.push("its counterdrill is made as a counterbore".to_string());
        }
        let x = HoleFeature {
            points,
            sketches: Vec::new(),
            merge_scope: scope,
            spec,
            flip: o.bool("Reversed") == Some(true),
            ..HoleFeature::default()
        };
        let readings = vec![
            FeatureKind::Hole(x.clone()),
            FeatureKind::Hole(HoleFeature { flip: !x.flip, ..x }),
        ];
        let into = self.dest_of(o);
        self.settle(
            &o.name,
            "Hole",
            readings,
            into,
            Vec::new(),
            (!notes.is_empty()).then(|| notes.join("; ")),
        )
    }

    // Patterns ----------------------------------------------------------------------------

    /// The cadrs features of a transformation's originals.
    fn originals(&self, o: &Object) -> Result<Vec<FeatureId>, String> {
        let mut out = Vec::new();
        for l in o.links("Originals") {
            let id = self.built.get(&l.object).copied().ok_or_else(|| {
                format!("{} it repeats was not translated", self.label_of(&l.object))
            })?;
            if self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(id))
                .is_some_and(|f| matches!(f.kind, FeatureKind::Import(_)))
            {
                return Err(format!(
                    "{} it repeats stands in as FreeCAD's shape",
                    self.label_of(&l.object)
                ));
            }
            out.push(id);
        }
        Ok(out)
    }

    /// A LinearPattern, PolarPattern or Mirrored (`o`, its settings) of `features`, or of the
    /// whole body: its readings.
    fn transform_kinds(
        &mut self,
        o: &Object,
        features: Vec<FeatureId>,
        body: Option<&str>,
    ) -> Result<Vec<FeatureKind>, String> {
        let part = body.and_then(|b| self.body_part.get(b).copied());
        let whole = matches!(
            self.enum_text(o, "TransformMode").as_str(),
            "Transform body" | "Whole shape"
        );
        let (pattern_type, parts, features) = if whole || features.is_empty() {
            (
                PatternType::Part,
                part.into_iter().collect::<Vec<_>>(),
                Vec::new(),
            )
        } else {
            (PatternType::Feature, Vec::new(), features)
        };
        let scope: Vec<PartId> = part.into_iter().collect();
        let op = if pattern_type == PatternType::Part {
            BooleanOp::Add
        } else {
            BooleanOp::default()
        };
        let t = o.type_name.trim_start_matches("PartDesign::");
        match t {
            "LinearPattern" => {
                let (dir, against) = self.direction_ref(o, "Direction")?;
                let first = self.linear_direction(o, "", dir, against)?;
                let mut x = PatternFeature {
                    kind: PatternKind::Linear,
                    pattern_type,
                    parts,
                    features,
                    first,
                    op,
                    merge_scope: scope,
                    ..PatternFeature::default()
                };
                if o.i64("Occurrences2").unwrap_or(1) > 1
                    && o.link("Direction2").is_some_and(|l| !l.object.is_empty())
                {
                    let (dir2, against2) = self.direction_ref(o, "Direction2")?;
                    x.second = self.linear_direction(o, "2", dir2, against2)?;
                    x.second_on = true;
                }
                let mut readings = vec![FeatureKind::Pattern(x.clone())];
                let mut y = x.clone();
                y.first.flip = !y.first.flip;
                readings.push(FeatureKind::Pattern(y));
                Ok(readings)
            }
            "PolarPattern" => {
                let (axis, against) = self.axis_ref(o, "Axis", None)?;
                let (n, n_e) = self.count(o, "Occurrences");
                let mode = self.enum_text(o, "Mode").to_ascii_lowercase();
                let (angle, angle_e, equal) = if mode == "offset" || mode == "spacing" {
                    let (a, e) = self.quantity(o, "Offset", "deg");
                    (a, e, false)
                } else {
                    let (a, e) = self.quantity(o, "Angle", "deg");
                    (a, e, true)
                };
                let x = PatternFeature {
                    kind: PatternKind::Circular,
                    pattern_type,
                    parts,
                    features,
                    axis: Some(axis),
                    angle,
                    angle_expr: angle_e,
                    equal_spacing: equal,
                    first: LinearDirection {
                        count: n,
                        count_expr: n_e,
                        flip: against ^ (o.bool("Reversed") == Some(true)),
                        ..LinearDirection::default()
                    },
                    op,
                    merge_scope: scope,
                    ..PatternFeature::default()
                };
                let mut y = x.clone();
                y.first.flip = !y.first.flip;
                Ok(vec![FeatureKind::Pattern(x), FeatureKind::Pattern(y)])
            }
            "Mirrored" => {
                let plane = self.mirror_plane(o, "MirrorPlane")?;
                Ok(vec![FeatureKind::Mirror(MirrorFeature {
                    mirror_type: pattern_type,
                    parts,
                    features,
                    plane: Some(plane),
                    op,
                    merge_scope: scope,
                    ..MirrorFeature::default()
                })])
            }
            "Scaled" => {
                // (alone or first: copies in place, each instance its own run)
                let (n, n_e) = self.count(o, "Occurrences");
                let (factor, expr) = self.quantity(o, "Factor", "");
                Ok(vec![FeatureKind::Pattern(PatternFeature {
                    kind: PatternKind::Scale,
                    pattern_type,
                    parts,
                    features,
                    first: LinearDirection {
                        count: n,
                        count_expr: n_e,
                        ..LinearDirection::default()
                    },
                    scale: Some(PatternScale {
                        factor,
                        expr,
                        runs: 0,
                        about: self.scale_about(o, body),
                    }),
                    op,
                    merge_scope: scope,
                    ..PatternFeature::default()
                })])
            }
            other => Err(format!("{other} has no cadrs counterpart")),
        }
    }

    /// What a Scaled transformation scales about: a whole body about its Body's origin, a
    /// feature's copies each about its own centre.
    fn scale_about(&self, o: &Object, body: Option<&str>) -> ScaleAbout {
        let whole = matches!(
            self.enum_text(o, "TransformMode").as_str(),
            "Transform body" | "Whole shape"
        ) || self.obj(&o.name).is_some_and(|_| self.multi_whole(o));
        match body {
            Some(b) if whole => ScaleAbout::Point(self.global(b).position),
            _ => ScaleAbout::OwnCentre,
        }
    }

    /// Whether the MultiTransform holding transformation `o` works on the whole body.
    fn multi_whole(&self, o: &Object) -> bool {
        self.doc
            .objects
            .iter()
            .filter(|m| m.type_name == "PartDesign::MultiTransform")
            .filter(|m| {
                m.links("Transformations")
                    .iter()
                    .any(|l| l.object == o.name)
            })
            .any(|m| {
                matches!(
                    self.enum_text(m, "TransformMode").as_str(),
                    "Transform body" | "Whole shape"
                )
            })
    }

    /// An integer property and its expression.
    fn count(&mut self, o: &Object, prop: &str) -> (u32, String) {
        let (v, e) = self.quantity(o, prop, "");
        let n = o.i64(prop).map_or(v, |i| i as f64).max(1.0) as u32;
        // (FreeCAD rounds an expression's value to the count)
        let e = if e.parse::<f64>().is_ok() {
            e
        } else {
            format!("round({e})")
        };
        (n, e)
    }

    /// One direction of a linear pattern (`k` "" or "2").
    fn linear_direction(
        &mut self,
        o: &Object,
        k: &str,
        dir: DirectionRef,
        against: bool,
    ) -> Result<LinearDirection, String> {
        let (n, n_e) = self.count(o, &format!("Occurrences{k}"));
        let mode = self.enum_text(o, &format!("Mode{k}")).to_ascii_lowercase();
        let (distance, distance_expr) = if mode == "spacing" || mode == "offset" {
            self.quantity(o, &format!("Offset{k}"), "mm")
        } else {
            // (FreeCAD's extent: the first to the last)
            let (l, l_e) = self.quantity(o, &format!("Length{k}"), "mm");
            let steps = (n.max(2) - 1) as f64;
            (l / steps, format!("({l_e}) / ({n_e} - 1)"))
        };
        Ok(LinearDirection {
            direction: Some(dir),
            distance,
            distance_expr,
            count: n,
            count_expr: n_e,
            flip: against ^ (o.bool(&format!("Reversed{k}")) == Some(true)),
            ..LinearDirection::default()
        })
    }

    fn transformed(&mut self, o: &Object) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let features = self.originals(o)?;
        let readings = self.transform_kinds(o, features, body.as_deref())?;
        let base = if o.type_name.ends_with("Mirrored") {
            "Mirror"
        } else {
            "Pattern"
        };
        let into = self.dest_of(o);
        self.settle(&o.name, base, readings, into, Vec::new(), None)
    }

    /// A MultiTransform: its transformations one after another, each repeating what the ones
    /// before made (FreeCAD's product of them). Checked as a whole.
    fn multi_transform(&mut self, o: &Object) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let originals = self.originals(o)?;
        let steps: Vec<String> = o
            .links("Transformations")
            .iter()
            .map(|l| l.object.clone())
            .collect();
        if steps.is_empty() {
            return Err("it has no transformations".into());
        }
        let before = (
            self.body_part.clone(),
            self.part_of.clone(),
            self.owner.clone(),
        );
        let into = self.dest_of(o);
        // The transformations planned first: a Scaled one scales the instances of the one before
        // it (FreeCAD scales the copies made so far, in runs).
        let mut plan: Vec<(Vec<String>, Vec<FeatureKind>)> = Vec::new();
        for step in &steps {
            let so = self
                .obj(step)
                .ok_or("a transformation is not in the file")?;
            let readings = self.transform_kinds(so, originals.clone(), body.as_deref())?;
            if so.type_name.ends_with("Scaled") && !plan.is_empty() {
                let (n, _) = self.count(so, "Occurrences");
                let (factor, expr) = self.quantity(so, "Factor", "");
                let fc_1x = self.doc.version().at_least(1, 0);
                // (FreeCAD 1.0 and later leave out the copies of the first run but the original)
                if let Some(merged) = merge_linear(&plan, n) {
                    plan.truncate(plan.len() - 2);
                    let mut names: Vec<String> = merged.0;
                    names.push(step.clone());
                    plan.push((names, merged.1));
                } else {
                    plan.last_mut().expect("one").0.push(step.clone());
                }
                let copied_before = plan.len() > 1;
                let about = self.scale_about(so, body.as_deref());
                let last = plan.last_mut().expect("one");
                for r in &mut last.1 {
                    scale_reading(
                        r,
                        n,
                        PatternScale {
                            factor,
                            expr: expr.clone(),
                            runs: n,
                            about,
                        },
                        fc_1x,
                        copied_before,
                    )
                    .map_err(|e| format!("{}: {e}", so.label()))?;
                }
                continue;
            }
            plan.push((vec![step.clone()], readings));
        }
        let mut features = originals.clone();
        let mut made: Vec<FeatureId> = Vec::new();
        let count = plan.len();
        for (i, (names, readings)) in plan.into_iter().enumerate() {
            let mut kind = readings[0].clone();
            match &mut kind {
                FeatureKind::Pattern(x) if x.pattern_type == PatternType::Feature => {
                    x.features = features.clone()
                }
                FeatureKind::Mirror(x) if x.mirror_type == PatternType::Feature => {
                    x.features = features.clone()
                }
                _ => {}
            }
            let base = if matches!(kind, FeatureKind::Mirror(_)) {
                "Mirror"
            } else {
                "Pattern"
            };
            let id = self.add(&names[0], base, kind)?;
            if let Some(e) = self.s.error(self.el, id) {
                return Err(format!("{}: {e}", self.label_of(&names[0])));
            }
            for n in &names {
                self.track(n, id, &into);
            }
            made.push(id);
            if i + 1 < count {
                features.push(id);
            }
        }
        self.track(&o.name, *made.last().unwrap(), &into);
        match self.check(&o.name) {
            crate::Check::Agrees | crate::Check::Unknown => {
                if let Some(&last) = made.last() {
                    self.built.insert(o.name.clone(), last);
                }
                Ok(Outcome::Built)
            }
            crate::Check::Close(d) => {
                if let Some(&last) = made.last() {
                    self.built.insert(o.name.clone(), last);
                }
                Ok(Outcome::Partial(d))
            }
            crate::Check::Differs(why) => {
                let _ = self.s.run(&cadrs_core::commands::SetSuppressed {
                    element: self.el,
                    features: made,
                    suppressed: true,
                    label: "Suppress".into(),
                });
                (self.body_part, self.part_of, self.owner) = before;
                Ok(self.stand_in(&o.name, &why, &into, Vec::new()))
            }
        }
    }

    // Boolean, pipe and loft ----------------------------------------------------------------

    fn pd_boolean(&mut self, o: &Object) -> Result<Outcome, String> {
        let body = self.body_name(o).ok_or("not in a body")?;
        let target = *self
            .body_part
            .get(&body)
            .ok_or("its body has nothing in it")?;
        let mut tools = Vec::new();
        for l in o.links("Group") {
            tools.push(
                *self.part_of.get(&l.object).ok_or_else(|| {
                    format!("{} it uses was not imported", self.label_of(&l.object))
                })?,
            );
        }
        let op = match self.enum_text(o, "Type").as_str() {
            "Cut" => BooleanKind::Subtract,
            "Common" => BooleanKind::Intersect,
            _ => BooleanKind::Union,
        };
        let x = BooleanFeature {
            op,
            tools: tools.clone(),
            targets: vec![target],
            keep_tools: false,
            ..BooleanFeature::default()
        };
        let mut readings = vec![FeatureKind::Boolean(x.clone())];
        if op == BooleanKind::Union {
            let mut all = vec![target];
            all.extend(tools);
            readings.insert(
                0,
                FeatureKind::Boolean(BooleanFeature {
                    tools: all,
                    targets: Vec::new(),
                    ..x
                }),
            );
        }
        self.settle(
            &o.name,
            "Boolean",
            readings,
            Dest::Body(body),
            Vec::new(),
            None,
        )
    }

    /// A pipe's or sweep's path: the edges of `l` it names, or the whole sketch.
    pub(crate) fn path_of(&mut self, l: &LinkRef) -> Result<Vec<PathRef>, String> {
        let o = self.obj(&l.object).ok_or("its path is not in the file")?;
        if o.type_name.starts_with("Sketcher::") {
            let f = self.sketch(&l.object)?;
            let d = self
                .drawn
                .get(&l.object)
                .cloned()
                .ok_or("its path's sketch is not drawn")?;
            let edges: Vec<usize> = l
                .subs
                .iter()
                .filter_map(|s| sub_index(&s.name, "Edge"))
                .collect();
            if edges.is_empty() {
                return Ok(vec![PathRef::Sketch(f)]);
            }
            let shown = shown_geometry(o);
            let mut out = Vec::new();
            for e in edges {
                let geo = *shown
                    .get(e - 1)
                    .ok_or("its path names an edge the sketch hasn't")?;
                let c = *d.curves.get(&geo).ok_or("its path's curve is not drawn")?;
                out.push(PathRef::SketchCurve {
                    sketch: f,
                    curve: c,
                });
            }
            return Ok(out);
        }
        let mut out = Vec::new();
        for s in &l.subs {
            out.push(PathRef::Edge(
                self.edge_ref(&l.object, &s.name, None)
                    .ok_or_else(|| format!("its path edge {} is not found", s.name))?,
            ));
        }
        if out.is_empty() {
            return Err(format!(
                "its path ({}) has no cadrs counterpart",
                o.type_name
            ));
        }
        Ok(out)
    }

    fn pipe(&mut self, o: &Object, remove: bool) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let (op, scope) = self.merge(body.as_deref(), remove)?;
        let Profile {
            sketches,
            regions,
            faces,
            ..
        } = self.profile(o, "Profile")?;
        let section_links = o.links("Sections").to_vec();
        let sections = self.section_sketches(&section_links)?;
        // (FreeCAD 1.1 renamed AuxillerySpine and AuxilleryCurvelinear)
        let aux_link = ["AuxiliarySpine", "AuxillerySpine"]
            .iter()
            .find_map(|p| o.link(p).filter(|l| !l.object.is_empty()).cloned());
        let curvilinear = ["AuxiliaryCurvilinear", "AuxilleryCurvelinear"]
            .iter()
            .find_map(|p| o.bool(p))
            .unwrap_or(true);
        let spine = o.link("Spine").ok_or("it has no path")?.clone();
        let path = self.path_of(&spine)?;
        let mut x = SweepFeature {
            sketches,
            regions,
            faces,
            path,
            op,
            merge_scope: scope,
            sections,
            ..SweepFeature::default()
        };
        let notes: Vec<String> = Vec::new();
        // (Standard and Frenet: cadrs's frames, rotation-minimizing, Frenet's on a plane and
        // along a helix.)
        match self.enum_text(o, "Mode").as_str() {
            "Fixed" => x.control = ProfileControl::KeepOrientation,
            "Auxiliary" => {
                let l = aux_link.ok_or("its auxiliary spine is missing")?;
                x.auxiliary = self.path_of(&l)?;
                x.auxiliary_curvilinear = curvilinear;
            }
            "Binormal" => {
                // FreeCAD's binormal is in the pipe's placement, which 1.0 and later take from
                // its profile.
                let b = match o.value("Binormal") {
                    Some(crate::reader::Value::Vector(d)) => *d,
                    _ => return Err("its binormal is missing".into()),
                };
                let pl = match o.link("Profile") {
                    Some(l) if self.doc.version().at_least(1, 0) => self.global(&l.object.clone()),
                    _ => self.global(&o.name),
                };
                let (d, _) = self.dir_from_vector(rotate(&pl, b), o.label())?;
                x.control = ProfileControl::LockDirection;
                x.lock_direction = Some(d);
                x.lock_style = cadrs_core::advanced::LockStyle::Tilted;
            }
            _ => {}
        }
        let into = self.dest_of(o);
        self.settle(
            &o.name,
            "Sweep",
            vec![FeatureKind::Sweep(x)],
            into,
            Vec::new(),
            (!notes.is_empty()).then(|| notes.join("; ")),
        )
    }

    /// An additive or subtractive helix: its profile swept along a Helix about its axis that
    /// starts at the profile's centre (as FreeCAD's path does), the profile's plane keeping
    /// the axis.
    fn helix(&mut self, o: &Object, remove: bool) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let (op, scope) = self.merge(body.as_deref(), remove)?;
        let Profile {
            sketches,
            regions,
            faces,
            sketch,
            ..
        } = self.profile(o, "Profile")?;
        let drawn = sketch.as_ref().and_then(|s| self.drawn.get(s).cloned());
        let mode = self.enum_text(o, "Mode");
        let (angle, _) = self.quantity(o, "Angle", "deg");
        let (growth, _) = self.quantity(o, "Growth", "mm");
        if angle.abs() > 1e-9 || (mode.contains("growth") && growth.abs() > 1e-9) {
            return Err("a conical or growing helix has no cadrs counterpart".into());
        }
        // FreeCAD's axis, resolved, in the body's coordinates.
        let v = |p: &str| match o.value(p) {
            Some(crate::reader::Value::Vector(d)) => Some(*d),
            _ => None,
        };
        let g = body.as_deref().map(|b| self.global(b)).unwrap_or_default();
        let base = g.apply(v("Base").ok_or("it has no axis")?);
        let dir = unit(rotate(&g, v("Axis").ok_or("it has no axis")?)).ok_or("a zero axis")?;
        let label = o.label().to_string();
        let (axis, against) = match self.axis_ref(o, "ReferenceAxis", drawn.as_ref()) {
            Ok(a) => a,
            Err(_) => self.axis_from_line(base, dir, drawn.as_ref(), &label)?,
        };
        let reversed = o.bool("Reversed") == Some(true);
        let d = drawn.as_ref().ok_or("its profile is not a sketch")?;
        let profile_sketch = d.feature;
        let (pitch, pitch_e) = self.quantity(o, "Pitch", "mm");
        let (height, height_e) = self.quantity(o, "Height", "mm");
        let (turns, turns_e) = self.quantity(o, "Turns", "");
        let path = if mode.starts_with("pitch-height") {
            HelixPath::Pitch
        } else if mode.starts_with("pitch-turns") {
            HelixPath::TurnsAndPitch
        } else {
            HelixPath::Turns
        };
        // (FreeCAD reverses a helix by mirroring it across the plane square to its axis: the
        // other hand)
        let right = (o.bool("LeftHanded") != Some(true)) ^ reversed;
        let mut readings = Vec::new();
        let helix_kind = |clockwise: bool| HelixFeature {
            helix_type: HelixType::Axis,
            axis: Some(axis),
            path,
            revolutions: turns,
            revolutions_expr: turns_e.clone(),
            pitch,
            pitch_expr: pitch_e.clone(),
            height,
            height_expr: height_e.clone(),
            // (FreeCAD's helix starts at its profile's centre)
            start: HelixStart::ProfileCentre(profile_sketch),
            start_angle: 0.0,
            start_angle_expr: "0 deg".into(),
            clockwise,
            flip: against ^ reversed,
            ..HelixFeature::default()
        };
        let helix = self.add_helper(
            &format!("{label} helix"),
            "Helix",
            FeatureKind::Helix(helix_kind(right)),
        )?;
        if let Some(e) = self.s.error(self.el, helix) {
            self.delete(helix);
            return Err(e);
        }
        let (lock, _) = self.dir_from_vector(dir, &label)?;
        let sweep = SweepFeature {
            sketches,
            regions,
            faces,
            path: vec![PathRef::Curve(helix)],
            op,
            merge_scope: scope,
            control: ProfileControl::LockDirection,
            lock_direction: Some(lock),
            ..SweepFeature::default()
        };
        readings.push(FeatureKind::Sweep(sweep.clone()));
        readings.push(FeatureKind::Sweep(SweepFeature {
            control: ProfileControl::None,
            lock_direction: None,
            ..sweep
        }));
        let into = self.dest_of(o);
        self.settle(&o.name, "Sweep", readings, into, Vec::new(), None)
    }

    fn loft(&mut self, o: &Object, remove: bool) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let (op, scope) = self.merge(body.as_deref(), remove)?;
        let mut links = vec![o.link("Profile").ok_or("it has no profile")?.clone()];
        links.extend(o.links("Sections").iter().cloned());
        let mut profiles = Vec::new();
        for l in &links {
            let q = self.profile_of(l)?;
            profiles.extend(q.sketches.into_iter().map(LoftProfile::Sketch));
            profiles.extend(q.faces.into_iter().map(LoftProfile::Face));
            for r in q.regions {
                profiles.push(LoftProfile::Regions {
                    sketch: r.sketch,
                    regions: vec![r],
                });
            }
        }
        if o.bool("Closed") == Some(true) {
            return Err("cadrs's loft doesn't close back on its first profile".into());
        }
        let note =
            (o.bool("Ruled") == Some(true)).then(|| "it is lofted smooth, not ruled".to_string());
        let x = LoftFeature {
            profiles,
            op,
            merge_scope: scope,
            ..LoftFeature::default()
        };
        let into = self.dest_of(o);
        self.settle(
            &o.name,
            "Loft",
            vec![FeatureKind::Loft(x)],
            into,
            Vec::new(),
            note,
        )
    }

    // Primitives --------------------------------------------------------------------------

    /// A sketch named `label` on the plane of `frame`.
    pub(crate) fn helper_sketch(
        &mut self,
        frame: &Frame,
        label: &str,
    ) -> Result<FeatureId, String> {
        let plane = self.plane_for(frame, label, None)?;
        let f = FeatureId::new();
        run(
            &mut self.s,
            &AddSketch {
                element: self.el,
                feature: f,
                plane: Some(plane),
            },
        )?;
        self.rename(f, label);
        Ok(f)
    }

    /// A closed polygon through `points` in sketch `f`: its edges.
    pub(crate) fn polygon(
        &mut self,
        f: FeatureId,
        points: &[Vec2],
    ) -> Result<Vec<CurveId>, String> {
        let before: std::collections::HashSet<CurveId> = sketch_of(self, f)
            .map(|s| s.curves.keys().collect())
            .unwrap_or_default();
        let mut pts: Vec<Vec2> = Vec::new();
        for p in points {
            if pts.last().is_none_or(|q| q.distance(*p) > 1e-9) {
                pts.push(*p);
            }
        }
        if pts.len() > 2 && pts[0].distance(pts[pts.len() - 1]) <= 1e-9 {
            pts.pop();
        }
        self.edit(
            f,
            SketchOp::AddPolyline {
                points: pts,
                closed: true,
                construction: false,
                label: "Add polyline",
            },
        )?;
        let s = sketch_of(self, f).ok_or("no sketch")?;
        Ok(s.curves.keys().filter(|c| !before.contains(c)).collect())
    }

    /// A dimension of sketch `f` with expression `expr` (its value what the geometry
    /// measures); nothing when it would move the geometry.
    pub(crate) fn dim(&mut self, f: FeatureId, kind: DimensionKind, expr: &str) {
        let Some(s) = sketch_of(self, f) else {
            return;
        };
        let Some(v) = cadrs_sketch::dimension::measure(&s, kind) else {
            return;
        };
        let keys: std::collections::HashSet<_> = s.dimensions.keys().collect();
        if self
            .edit(
                f,
                SketchOp::SetDimension {
                    dimension: Dimension::new(kind, v, 8.0),
                    moves: Vec::new(),
                    radii: Vec::new(),
                },
            )
            .is_err()
        {
            return;
        }
        if let Some(id) =
            sketch_of(self, f).and_then(|s| s.dimensions.keys().find(|k| !keys.contains(k)))
        {
            let _ = self.edit(
                f,
                SketchOp::SetDimensionExpr {
                    id,
                    expr: Some(expr.to_string()),
                },
            );
        }
    }

    fn add_constraints(&mut self, f: FeatureId, c: Vec<cadrs_sketch::constraint::Constraint>) {
        let _ = self.edit(
            f,
            SketchOp::AddConstraint {
                constraints: c,
                label: "Constraint",
            },
        );
    }

    /// A primitive (`shape`: Box, Cylinder, Sphere, Cone, Torus, Ellipsoid, Prism) as a
    /// sketch and an extrude or revolve, its sizes dimensions naming the variables.
    pub(crate) fn primitive(
        &mut self,
        o: &Object,
        shape: &str,
        prim: Prim,
    ) -> Result<Outcome, String> {
        let body = self.body_name(o);
        let (op, scope) = match prim {
            Prim::New => (BooleanOp::New, Vec::new()),
            Prim::Add => self.merge(body.as_deref(), false)?,
            Prim::Remove => self.merge(body.as_deref(), true)?,
        };
        let g = Frame::of(&self.global(&o.name));
        let label = o.label().to_string();
        let z = g.normal();
        // Revolved shapes: drawn on the plane through the axis (u radial, v along the axis).
        let side = Frame {
            origin: g.origin,
            x: g.x,
            y: z,
        };
        let readings: Vec<FeatureKind>;
        let base: &str;
        match shape {
            "Box" => {
                let (l, l_e) = self.quantity(o, "Length", "mm");
                let (w, w_e) = self.quantity(o, "Width", "mm");
                let (h, h_e) = self.quantity(o, "Height", "mm");
                let f = self.helper_sketch(&g, &format!("{label} sketch"))?;
                let e = self.polygon(
                    f,
                    &[
                        Vec2::new(0.0, 0.0),
                        Vec2::new(l, 0.0),
                        Vec2::new(l, w),
                        Vec2::new(0.0, w),
                    ],
                )?;
                if e.len() == 4 {
                    self.rect_constraints(f, &e, &l_e, &w_e);
                }
                readings = self.extrusions(f, h, &h_e, op, &scope);
                base = "Extrude";
            }
            "Prism" => {
                let n = o.i64("Polygon").unwrap_or(6).max(3) as usize;
                let (r, _) = self.quantity(o, "Circumradius", "mm");
                let (h, h_e) = self.quantity(o, "Height", "mm");
                if o.f64("FirstAngle").is_some_and(|a| a.abs() > 1e-12)
                    || o.f64("SecondAngle").is_some_and(|a| a.abs() > 1e-12)
                {
                    return Err("a skewed prism has no cadrs counterpart".into());
                }
                let f = self.helper_sketch(&g, &format!("{label} sketch"))?;
                let pts: Vec<Vec2> = (0..n)
                    .map(|k| {
                        let a = std::f64::consts::TAU * k as f64 / n as f64;
                        Vec2::new(r * a.cos(), r * a.sin())
                    })
                    .collect();
                self.polygon(f, &pts)?;
                readings = self.extrusions(f, h, &h_e, op, &scope);
                base = "Extrude";
            }
            "Cylinder" => {
                let (r, r_e) = self.quantity(o, "Radius", "mm");
                let (h, h_e) = self.quantity(o, "Height", "mm");
                let (a, a_e) = self.quantity(o, "Angle", "deg");
                if o.f64("FirstAngle").is_some_and(|a| a.abs() > 1e-12)
                    || o.f64("SecondAngle").is_some_and(|a| a.abs() > 1e-12)
                {
                    return Err("a skewed cylinder has no cadrs counterpart".into());
                }
                if a >= 360.0 - 1e-9 {
                    let f = self.helper_sketch(&g, &format!("{label} sketch"))?;
                    let c = self
                        .add_curve(
                            f,
                            SketchOp::AddCircle {
                                center: Vec2::new(0.0, 0.0),
                                radius: r,
                                construction: false,
                            },
                        )?
                        .ok_or("the circle was not drawn")?;
                    self.dim(f, DimensionKind::Radius { curve: c }, &r_e);
                    readings = self.extrusions(f, h, &h_e, op, &scope);
                    base = "Extrude";
                } else {
                    let f = self.helper_sketch(&side, &format!("{label} sketch"))?;
                    let e = self.polygon(
                        f,
                        &[
                            Vec2::new(0.0, 0.0),
                            Vec2::new(r, 0.0),
                            Vec2::new(r, h),
                            Vec2::new(0.0, h),
                        ],
                    )?;
                    if e.len() == 4 {
                        self.rect_constraints(f, &e, &r_e, &h_e);
                    }
                    readings = self.revolutions(f, a, &a_e, op, &scope)?;
                    base = "Revolve";
                }
            }
            "Cone" => {
                let (r1, _) = self.quantity(o, "Radius1", "mm");
                let (r2, _) = self.quantity(o, "Radius2", "mm");
                let (h, _) = self.quantity(o, "Height", "mm");
                let (a, a_e) = self.quantity(o, "Angle", "deg");
                let f = self.helper_sketch(&side, &format!("{label} sketch"))?;
                self.polygon(
                    f,
                    &[
                        Vec2::new(0.0, 0.0),
                        Vec2::new(r1, 0.0),
                        Vec2::new(r2, h),
                        Vec2::new(0.0, h),
                    ],
                )?;
                readings = self.revolutions(f, a, &a_e, op, &scope)?;
                base = "Revolve";
            }
            "Sphere" => {
                let (r, r_e) = self.quantity(o, "Radius", "mm");
                let a1 = o.f64("Angle1").unwrap_or(-90.0).to_radians();
                let a2 = o.f64("Angle2").unwrap_or(90.0).to_radians();
                let (a3, a3_e) = self.quantity(o, "Angle3", "deg");
                let f = self.helper_sketch(&side, &format!("{label} sketch"))?;
                let p1 = Vec2::new(r * a1.cos(), r * a1.sin());
                let p2 = Vec2::new(r * a2.cos(), r * a2.sin());
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddArc {
                            center: Vec2::new(0.0, 0.0),
                            start: p1,
                            end: p2,
                            construction: false,
                        },
                    )?
                    .ok_or("the arc was not drawn")?;
                self.dim(f, DimensionKind::Radius { curve: c }, &r_e);
                let mut back = vec![p2, Vec2::new(0.0, p2.y), Vec2::new(0.0, p1.y), p1];
                back.dedup_by(|a, b| a.distance(*b) <= 1e-9);
                if back.len() >= 2 {
                    self.edit(
                        f,
                        SketchOp::AddPolyline {
                            points: back,
                            closed: false,
                            construction: false,
                            label: "Add polyline",
                        },
                    )?;
                }
                readings = self.revolutions(f, a3, &a3_e, op, &scope)?;
                base = "Revolve";
            }
            "Torus" => {
                let (r1, r1_e) = self.quantity(o, "Radius1", "mm");
                let (r2, r2_e) = self.quantity(o, "Radius2", "mm");
                let (a3, a3_e) = self.quantity(o, "Angle3", "deg");
                if o.f64("Angle1").is_some_and(|a| (a + 180.0).abs() > 1e-9)
                    || o.f64("Angle2").is_some_and(|a| (a - 180.0).abs() > 1e-9)
                {
                    return Err("a torus cut across its tube has no cadrs counterpart".into());
                }
                let f = self.helper_sketch(&side, &format!("{label} sketch"))?;
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddCircle {
                            center: Vec2::new(r1, 0.0),
                            radius: r2,
                            construction: false,
                        },
                    )?
                    .ok_or("the circle was not drawn")?;
                self.dim(f, DimensionKind::Radius { curve: c }, &r2_e);
                if let Some(CurveKind::Circle { center, .. }) =
                    sketch_of(self, f).and_then(|s| s.curves.get(c).map(|x| x.kind))
                {
                    self.add_constraints(
                        f,
                        vec![ConstraintOf::PointOnCurve(
                            PointRef::Point(center),
                            CurveRef::XAxis,
                        )],
                    );
                    self.dim(
                        f,
                        DimensionKind::PointLine {
                            p: PointRef::Point(center),
                            line: CurveRef::YAxis,
                        },
                        &r1_e,
                    );
                }
                readings = self.revolutions(f, a3, &a3_e, op, &scope)?;
                base = "Revolve";
            }
            "Ellipsoid" => {
                // FreeCAD's ellipsoid: a ball of Radius2 (its latitudes Angle1 to Angle2,
                // turned Angle3) stretched to Radius1 along its axis and Radius3 (unless 0)
                // along its Y.
                let (r1, _) = self.quantity(o, "Radius1", "mm");
                let (r2, _) = self.quantity(o, "Radius2", "mm");
                let (r3, _) = self.quantity(o, "Radius3", "mm");
                let lat = |k: &str, d: f64| o.f64(k).unwrap_or(d).clamp(-90.0, 90.0).to_radians();
                let (t1, t2) = (lat("Angle1", -90.0), lat("Angle2", 90.0));
                if t2 <= t1 + 1e-9 {
                    return Err("an ellipsoid between latitudes that leave nothing".into());
                }
                let (a3, a3_e) = self.quantity(o, "Angle3", "deg");
                let f = self.helper_sketch(&side, &format!("{label} sketch"))?;
                let (major, minor) = if r2 >= r1 {
                    (Vec2::new(r2, 0.0), r1)
                } else {
                    (Vec2::new(0.0, r1), r2)
                };
                let at = |t: f64| {
                    let (x, y) = (r2 * t.cos(), r1 * t.sin());
                    Vec2::new(if x.abs() < 1e-9 { 0.0 } else { x }, y)
                };
                let (p1, p2) = (at(t1), at(t2));
                self.edit(
                    f,
                    SketchOp::AddEllipseArc {
                        center: Vec2::new(0.0, 0.0),
                        major,
                        minor,
                        start: p1,
                        end: p2,
                        construction: false,
                    },
                )?;
                let mut back = vec![p2];
                for q in [Vec2::new(0.0, p2.y), Vec2::new(0.0, p1.y), p1] {
                    if (q - *back.last().expect("one")).length() > 1e-9 {
                        back.push(q);
                    }
                }
                self.edit(
                    f,
                    SketchOp::AddPolyline {
                        points: back,
                        closed: false,
                        construction: false,
                        label: "Add polyline",
                    },
                )?;
                if r3 > 1e-12 && (r3 - r2).abs() > 1e-12 {
                    return self.stretched_ellipsoid(o, f, r2, r3, a3, &a3_e, prim);
                }
                readings = self.revolutions(f, a3, &a3_e, op, &scope)?;
                base = "Revolve";
            }
            other => return Err(format!("a {other} primitive has no cadrs counterpart")),
        }
        let into = match prim {
            Prim::New => Dest::New,
            _ => self.dest_of(o),
        };
        self.settle(&o.name, base, readings, into, Vec::new(), None)
    }

    /// An ellipsoid with three radii: its sketch `f` (a section of radii Radius2 and Radius1)
    /// revolved, then stretched to `r3` along FreeCAD's Y (Scale by XYZ along the sketch's
    /// axes), and added to (or cut from) its body.
    #[allow(clippy::too_many_arguments)]
    fn stretched_ellipsoid(
        &mut self,
        o: &Object,
        f: FeatureId,
        r2: f64,
        r3: f64,
        a3: f64,
        a3_e: &str,
        prim: Prim,
    ) -> Result<Outcome, String> {
        use cadrs_core::mate::{ConnectorOrigin, ConnectorRef};
        use cadrs_core::transform::{TransformFeature, TransformType};
        let label = o.label().to_string();
        let centre = sketch_of(self, f)
            .and_then(|s| {
                s.curves.iter().find_map(|(_, c)| match c.kind {
                    CurveKind::EllipseArc { center, .. } => Some(center),
                    _ => None,
                })
            })
            .ok_or("the ellipse was not drawn")?;
        let revolve = self
            .revolutions(f, a3, a3_e, BooleanOp::New, &[])?
            .into_iter()
            .next()
            .ok_or("nothing to revolve")?;
        let rid = self.add_helper(&format!("{label} section revolved"), "Revolve", revolve)?;
        if let Some(e) = self.s.error(self.el, rid) {
            self.delete(rid);
            return Err(e);
        }
        let part = self
            .s
            .parts(self.el)
            .iter()
            .find(|p| p.id.feature == rid)
            .map(|p| p.id)
            .ok_or("its section revolves to nothing")?;
        // (the sketch's axes: X FreeCAD's X, Y its axis, Z against its Y)
        let k = r3 / r2;
        let (r2_e, r3_e) = (
            self.quantity(o, "Radius2", "mm").1,
            self.quantity(o, "Radius3", "mm").1,
        );
        let scale = TransformFeature {
            transform_type: TransformType::ScaleXyz,
            parts: vec![part],
            scale_point: Some(ConnectorRef::Implicit(ConnectorOrigin::SketchPoint {
                sketch: f,
                point: centre,
            })),
            scale_local: true,
            scale_xyz: [1.0, 1.0, k],
            scale_xyz_expr: ["1".into(), "1".into(), format!("({r3_e}) / ({r2_e})")],
            ..TransformFeature::default()
        };
        let body = self.body_name(o);
        let into = match prim {
            Prim::New => Dest::New,
            _ => self.dest_of(o),
        };
        let target = body.as_deref().and_then(|b| self.body_part.get(b).copied());
        match (prim, target) {
            (Prim::New, _) => self.settle(
                &o.name,
                "Transform",
                vec![FeatureKind::Transform(scale)],
                Dest::Part(part),
                Vec::new(),
                None,
            ),
            // (the body's first solid: the stretched part)
            (Prim::Add, None) => {
                let out = self.settle(
                    &o.name,
                    "Transform",
                    vec![FeatureKind::Transform(scale)],
                    Dest::Part(part),
                    Vec::new(),
                    None,
                )?;
                if let Some(b) = body
                    && self.built.contains_key(&o.name)
                {
                    self.body_part.insert(b.clone(), part);
                    self.part_of.insert(b, part);
                }
                Ok(out)
            }
            (Prim::Remove, None) => Err("it cuts a body with nothing in it yet".into()),
            (_, Some(t)) => {
                let sid = self.add_helper(
                    &format!("{label} stretched"),
                    "Transform",
                    FeatureKind::Transform(scale),
                )?;
                if let Some(e) = self.s.error(self.el, sid) {
                    self.delete(sid);
                    return Err(e);
                }
                let b = if matches!(prim, Prim::Remove) {
                    BooleanFeature {
                        op: BooleanKind::Subtract,
                        tools: vec![part],
                        targets: vec![t],
                        ..BooleanFeature::default()
                    }
                } else {
                    BooleanFeature {
                        op: BooleanKind::Union,
                        tools: vec![t, part],
                        ..BooleanFeature::default()
                    }
                };
                self.settle(
                    &o.name,
                    "Boolean",
                    vec![FeatureKind::Boolean(b)],
                    into,
                    vec![part],
                    None,
                )
            }
        }
    }

    /// A rectangle's horizontal and vertical edges, its corner at the origin, its sizes.
    pub(crate) fn rect_constraints(&mut self, f: FeatureId, e: &[CurveId], w_e: &str, h_e: &str) {
        use cadrs_sketch::constraint::Orient;
        self.add_constraints(
            f,
            vec![
                ConstraintOf::Horizontal(Orient::Line(CurveRef::Curve(e[0]))),
                ConstraintOf::Vertical(Orient::Line(CurveRef::Curve(e[1]))),
                ConstraintOf::Horizontal(Orient::Line(CurveRef::Curve(e[2]))),
                ConstraintOf::Vertical(Orient::Line(CurveRef::Curve(e[3]))),
            ],
        );
        let Some(s) = sketch_of(self, f) else {
            return;
        };
        if let Some((a, _)) = s.curve_ends(e[0]) {
            self.add_constraints(
                f,
                vec![ConstraintOf::Coincident(
                    PointRef::Point(a),
                    PointRef::Origin,
                )],
            );
        }
        if let Some((a, b)) = s.curve_ends(e[0]) {
            self.dim(f, DimensionKind::Horizontal { a, b }, w_e);
        }
        if let Some((a, b)) = s.curve_ends(e[1]) {
            self.dim(f, DimensionKind::Vertical { a, b }, h_e);
        }
    }

    /// A primitive's extrude of sketch `f` by `h`: either way along its normal.
    fn extrusions(
        &mut self,
        f: FeatureId,
        h: f64,
        h_e: &str,
        op: BooleanOp,
        scope: &[PartId],
    ) -> Vec<FeatureKind> {
        let x = ExtrudeFeature {
            sketches: vec![f],
            op,
            merge_scope: scope.to_vec(),
            merge_scope_set: !scope.is_empty(),
            end: EndType::Blind,
            depth: h,
            depth_expr: h_e.to_string(),
            ..ExtrudeFeature::default()
        };
        vec![
            FeatureKind::Extrude(x.clone()),
            FeatureKind::Extrude(ExtrudeFeature { flip: true, ..x }),
        ]
    }

    /// A primitive's revolve of sketch `f` about its v axis by `a` degrees (360: whole).
    fn revolutions(
        &mut self,
        f: FeatureId,
        a: f64,
        a_e: &str,
        op: BooleanOp,
        scope: &[PartId],
    ) -> Result<Vec<FeatureKind>, String> {
        let c = self
            .add_curve(
                f,
                SketchOp::AddPolyline {
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(0.0, 10.0)],
                    closed: false,
                    construction: true,
                    label: "Add line",
                },
            )?
            .ok_or("the axis was not drawn")?;
        let mut x = RevolveFeature {
            sketches: vec![f],
            op,
            merge_scope: scope.to_vec(),
            merge_scope_set: !scope.is_empty(),
            axis: Some(AxisRef::SketchCurve {
                sketch: f,
                curve: c,
            }),
            ..RevolveFeature::default()
        };
        if a >= 360.0 - 1e-9 {
            x.kind = RevolveType::Full;
        } else {
            x.kind = RevolveType::Blind;
            x.angle = a;
            x.angle_expr = a_e.to_string();
        }
        Ok(vec![
            FeatureKind::Revolve(x.clone()),
            FeatureKind::Revolve(RevolveFeature { flip: true, ..x }),
        ])
    }
}

/// Sets an extrude's first end.
fn apply_end(x: &mut ExtrudeFeature, e: EndCondition) {
    x.end = e.end;
    x.depth = e.depth;
    x.depth_expr = e.depth_expr;
    x.up_to = e.up_to;
    x.offset = e.offset;
}

/// A Scaled transformation after two single patterns (linear, or polar then linear) whose runs
/// don't fall on the second's instances (each copy of both scaled on its own): the two as one
/// pattern of two directions, the first counting fastest as FreeCAD's copies do. With the names
/// of both.
fn merge_linear(
    plan: &[(Vec<String>, Vec<FeatureKind>)],
    runs: u32,
) -> Option<(Vec<String>, Vec<FeatureKind>)> {
    let [.., (n1, r1), (n2, r2)] = plan else {
        return None;
    };
    let (FeatureKind::Pattern(a), FeatureKind::Pattern(b)) = (&r1[0], &r2[0]) else {
        return None;
    };
    // (a polar pattern then a linear one: a circular pattern with a second, linear direction)
    let single = |x: &PatternFeature, polar: bool| {
        (x.kind == PatternKind::Linear || (polar && x.kind == PatternKind::Circular))
            && !x.second_on
            && x.scale.is_none()
    };
    if !single(a, true)
        || !single(b, false)
        || b.first.count.max(1) % runs.max(1) == 0
        || plan.len() != 2
    {
        return None;
    }
    let mut x = a.clone();
    x.second_on = true;
    x.second = b.first.clone();
    let mut y = x.clone();
    y.first.flip = !y.first.flip;
    let mut names = n1.clone();
    names.extend(n2.iter().cloned());
    Some((
        names,
        vec![FeatureKind::Pattern(x), FeatureKind::Pattern(y)],
    ))
}

/// A reading of the transformation before a Scaled one of `n` occurrences, its instances
/// scaled in `n` runs. `skip_first`: the first run's copies left out (FreeCAD 1.0 and later);
/// `copied_before`: transformations before this one made copies the first run holds.
fn scale_reading(
    r: &mut FeatureKind,
    n: u32,
    k: PatternScale,
    skip_first: bool,
    copied_before: bool,
) -> Result<(), String> {
    match r {
        FeatureKind::Pattern(x) if x.scale.is_none() && x.kind != PatternKind::Scale => {
            let width = x.first.count.max(1);
            let total = width
                * if x.second_on {
                    x.second.count.max(1)
                } else {
                    1
                };
            if n == 0 || total % n != 0 {
                return Err(format!(
                    "cadrs scales a pattern's instances in runs of whole instances; FreeCAD's {n} runs split its {total}"
                ));
            }
            let per = total / n;
            // (FreeCAD 1.0 and later also leave out copies an earlier transformation made in the
            // first run, which cadrs keeps as FreeCAD 0.21 did: the check calls it close)
            if skip_first && per > 1 && !copied_before {
                x.skip_on = true;
                x.skipped.extend((1..per).map(|p| [p % width, p / width]));
            }
            x.scale = Some(k);
            Ok(())
        }
        FeatureKind::Mirror(x) if x.scale.is_none() => {
            if n != 2 {
                return Err(format!(
                    "a mirror makes one copy, not {}",
                    n.saturating_sub(1)
                ));
            }
            x.scale = Some(k);
            Ok(())
        }
        _ => Err("cadrs has no scaled copies of this transformation".into()),
    }
}

/// A FreeCAD hole's thread as cadrs writes it ("M6x1", "1/4-20 UNC", "G 1/4", "5v1"). FreeCAD
/// stores the size alone and looks the pitch up in its tables: so does this.
fn thread_designation(kind: &str, size: &str, pitch: f64) -> String {
    match kind {
        "ISOMetricProfile" | "ISOMetricFineProfile" => match size.split_once('x') {
            Some((d, p)) => format!("{d}x{}", p.trim_end_matches(".0")),
            None if pitch > 0.0 => format!("{size}x{}", fmt_num(pitch)),
            None => size.to_string(),
        },
        "UNC" | "UNF" | "UNEF" | "NPT" => match threads_per_inch(kind, size) {
            Some(tpi) => format!("{size}-{} {kind}", fmt_num(tpi)),
            None => format!("{size} {kind}"),
        },
        "BSP" => format!("G {size}"),
        "BSW" | "BSF" => format!("{size} {kind}"),
        _ => size.to_string(),
    }
}

/// Threads per inch of a Unified or NPT size (ASME B1.1, B1.20.1).
fn threads_per_inch(kind: &str, size: &str) -> Option<f64> {
    let table: &[(&str, f64)] = match kind {
        "UNC" => &[
            ("#1", 64.0),
            ("#2", 56.0),
            ("#3", 48.0),
            ("#4", 40.0),
            ("#5", 40.0),
            ("#6", 32.0),
            ("#8", 32.0),
            ("#10", 24.0),
            ("#12", 24.0),
            ("1/4", 20.0),
            ("5/16", 18.0),
            ("3/8", 16.0),
            ("7/16", 14.0),
            ("1/2", 13.0),
            ("9/16", 12.0),
            ("5/8", 11.0),
            ("3/4", 10.0),
            ("7/8", 9.0),
            ("1", 8.0),
            ("1 1/8", 7.0),
            ("1 1/4", 7.0),
            ("1 3/8", 6.0),
            ("1 1/2", 6.0),
            ("1 3/4", 5.0),
            ("2", 4.5),
            ("2 1/4", 4.5),
            ("2 1/2", 4.0),
            ("2 3/4", 4.0),
            ("3", 4.0),
            ("3 1/4", 4.0),
            ("3 1/2", 4.0),
            ("3 3/4", 4.0),
            ("4", 4.0),
        ],
        "UNF" => &[
            ("#0", 80.0),
            ("#1", 72.0),
            ("#2", 64.0),
            ("#3", 56.0),
            ("#4", 48.0),
            ("#5", 44.0),
            ("#6", 40.0),
            ("#8", 36.0),
            ("#10", 32.0),
            ("#12", 28.0),
            ("1/4", 28.0),
            ("5/16", 24.0),
            ("3/8", 24.0),
            ("7/16", 20.0),
            ("1/2", 20.0),
            ("9/16", 18.0),
            ("5/8", 18.0),
            ("3/4", 16.0),
            ("7/8", 14.0),
            ("1", 12.0),
            ("1 1/8", 12.0),
            ("1 3/16", 12.0),
            ("1 1/4", 12.0),
            ("1 3/8", 12.0),
            ("1 1/2", 12.0),
        ],
        "UNEF" => &[
            ("#12", 32.0),
            ("1/4", 32.0),
            ("5/16", 32.0),
            ("3/8", 32.0),
            ("7/16", 28.0),
            ("1/2", 28.0),
            ("9/16", 24.0),
            ("5/8", 24.0),
            ("11/16", 24.0),
            ("3/4", 20.0),
            ("13/16", 20.0),
            ("7/8", 20.0),
            ("15/16", 20.0),
            ("1", 20.0),
            ("1 1/16", 18.0),
            ("1 1/8", 18.0),
            ("1 3/16", 18.0),
            ("1 1/4", 18.0),
            ("1 5/16", 18.0),
            ("1 3/8", 18.0),
            ("1 7/16", 18.0),
            ("1 1/2", 18.0),
            ("1 9/16", 18.0),
            ("1 5/8", 18.0),
            ("1 11/16", 18.0),
        ],
        "NPT" => &[
            ("1/16", 27.0),
            ("1/8", 27.0),
            ("1/4", 18.0),
            ("3/8", 18.0),
            ("1/2", 14.0),
            ("3/4", 14.0),
            ("1", 11.5),
            ("1 1/4", 11.5),
            ("1 1/2", 11.5),
            ("2", 11.5),
            ("2 1/2", 8.0),
            ("3", 8.0),
            ("3 1/2", 8.0),
            ("4", 8.0),
            ("5", 8.0),
            ("6", 8.0),
            ("8", 8.0),
            ("10", 8.0),
            ("12", 8.0),
        ],
        _ => &[],
    };
    table.iter().find(|(s, _)| *s == size).map(|(_, t)| *t)
}
