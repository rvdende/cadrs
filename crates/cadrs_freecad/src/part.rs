//! The Part workbench's objects (primitives, booleans, extrusions, revolutions, fillets,
//! mirrors, sweeps, lofts) and App::Link copies as cadrs features. A Part object makes a part
//! of its own; the parts it takes in (a boolean's, a fillet's base) it changes, as FreeCAD
//! hides its inputs.

use cadrs_core::advanced::{LoftFeature, LoftProfile, SweepFeature};
use cadrs_core::applied::{ChamferFeature, EdgeOrFace, FilletFeature};
use cadrs_core::document::{
    BodyType, BooleanFeature, BooleanKind, BooleanOp, EndCondition, EndType, ExtrudeFeature,
    FeatureKind, RegionRef, RevolveFeature, RevolveType,
};
use cadrs_core::draft::{DraftStyle, ExtrudeDraft};
use cadrs_core::ids::PartId;
use cadrs_core::pattern::{MirrorFeature, MirrorPlane, PatternType};
use cadrs_core::transform::{TransformFeature, TransformType};

use crate::features::{Prim, Profile};
use crate::geom::{Frame, axis_angle, cross, fmt_num, mm, rotate, unit};
use crate::reader::{Object, Value};
use crate::{Dest, Importer, Outcome};
use cadrs_sketch::{DimensionKind, SketchOp, Vec2};

fn vector(o: &Object, prop: &str) -> Option<[f64; 3]> {
    match o.value(prop)? {
        Value::Vector(v) => Some(*v),
        _ => None,
    }
}

impl<'a> Importer<'a> {
    pub(crate) fn part(&mut self, o: &Object) -> Result<Outcome, String> {
        let t = o.type_name.trim_start_matches("Part::");
        match t {
            "Box" | "Cylinder" | "Sphere" | "Cone" | "Torus" | "Ellipsoid" | "Prism" => {
                self.primitive(o, t, Prim::New)
            }
            "Cut" => self.part_boolean(o, BooleanKind::Subtract, &["Base", "Tool"]),
            "Fuse" => self.part_boolean(o, BooleanKind::Union, &["Base", "Tool"]),
            "Common" => self.part_boolean(o, BooleanKind::Intersect, &["Base", "Tool"]),
            "MultiFuse" => self.part_boolean(o, BooleanKind::Union, &["Shapes"]),
            "MultiCommon" => self.part_boolean(o, BooleanKind::Intersect, &["Shapes"]),
            "Extrusion" => self.part_extrusion(o),
            "Revolution" => self.part_revolution(o),
            "Fillet" => self.part_blend(o, false),
            "Chamfer" => self.part_blend(o, true),
            "Mirroring" => self.part_mirror(o),
            "Sweep" => self.part_sweep(o),
            "Loft" => self.part_loft(o),
            "Compound" => self.compound(o),
            "Circle" | "RegularPolygon" | "Line" => self.part_curve(o, t),
            "Helix" => self.part_helix(o),
            "Plane" => self.part_plane(o),
            "Face" if !self.shown(&o.name) => Ok(Outcome::Partial(
                "a face of its sketches: what uses it is given the sketches".into(),
            )),
            "Face" => self.part_face(o),
            // A shape with no history in FreeCAD either (a STEP file it imported, a shape
            // made by a script): its shape is its translation.
            "Feature" | "FeaturePython" => self.import_shape(&o.name),
            _ => Err(format!("{} has no cadrs counterpart", o.type_name)),
        }
    }

    /// How many objects take `name` in.
    pub(crate) fn users(&self, name: &str) -> usize {
        self.doc
            .objects
            .iter()
            .filter(|o| {
                [
                    "Base", "Tool", "Shapes", "Source", "Sources", "Sections", "Links",
                ]
                .iter()
                .any(|p| o.links(p).iter().chain(o.link(p)).any(|l| l.object == name))
            })
            .count()
    }

    /// The part of input `name`.
    fn input(&self, name: &str) -> Result<PartId, String> {
        self.part_of
            .get(name)
            .copied()
            .filter(|p| self.s.parts(self.el).iter().any(|x| x.id == *p))
            .ok_or_else(|| format!("{} it uses was not imported", self.label_of(name)))
    }

    fn part_boolean(
        &mut self,
        o: &Object,
        op: BooleanKind,
        props: &[&str],
    ) -> Result<Outcome, String> {
        let mut inputs = Vec::new();
        for p in props {
            if let Some(l) = o.link(p) {
                inputs.push(self.input(&l.object)?);
            }
            for l in o.links(p) {
                let id = self.input(&l.object)?;
                if !inputs.contains(&id) {
                    inputs.push(id);
                }
            }
        }
        if inputs.len() < 2 {
            return Err("it has fewer than two shapes".into());
        }
        let target = inputs[0];
        // (a tool another object uses too stays)
        let shared = props.iter().any(|p| {
            o.links(p)
                .iter()
                .chain(o.link(p))
                .skip(1)
                .any(|l| self.users(&l.object) > 1)
        }) || o.link("Tool").is_some_and(|l| self.users(&l.object) > 1);
        let x = BooleanFeature {
            op,
            targets: vec![target],
            tools: inputs[1..].to_vec(),
            keep_tools: shared,
            ..BooleanFeature::default()
        };
        let mut readings = vec![FeatureKind::Boolean(x.clone())];
        if op == BooleanKind::Union {
            readings.push(FeatureKind::Boolean(BooleanFeature {
                targets: Vec::new(),
                tools: inputs.clone(),
                ..x
            }));
        }
        self.settle(
            &o.name,
            "Boolean",
            readings,
            Dest::Part(target),
            inputs,
            None,
        )
    }

    fn part_extrusion(&mut self, o: &Object) -> Result<Outcome, String> {
        let base = o.link("Base").ok_or("it extrudes nothing")?.clone();
        let Profile {
            sketches,
            regions,
            faces,
            sketch,
            curves,
        } = self.profile_of(&base)?;
        let label = o.label().to_string();
        let (fwd, fwd_e) = self.quantity(o, "LengthFwd", "mm");
        let (rev, rev_e) = self.quantity(o, "LengthRev", "mm");
        let mode = self.enum_text(o, "DirMode");
        let mut x = ExtrudeFeature {
            sketches,
            regions,
            faces,
            op: BooleanOp::New,
            // (FreeCAD extrudes a face into a solid, Solid or not)
            body: if o.bool("Solid") == Some(true)
                || self
                    .obj(&base.object)
                    .is_some_and(|b| b.type_name == "Part::Face")
            {
                BodyType::Solid
            } else {
                BodyType::Surface
            },
            end: EndType::Blind,
            depth: fwd,
            depth_expr: fwd_e,
            symmetric: o.bool("Symmetric") == Some(true),
            profile_curves: curves,
            ..ExtrudeFeature::default()
        };
        if !x.profile_curves.is_empty() {
            x.body = BodyType::Surface;
        }
        let dir = vector(o, "Dir").unwrap_or([0.0, 0.0, 1.0]);
        if mode == "Custom" || mode == "Edge" {
            let w = rotate(&self.container_global(&o.name), dir);
            let (dr, against) = self.dir_from_vector(w, &label)?;
            x.direction = Some(dr);
            x.flip = against;
            if fwd.abs() < 1e-12 && rev.abs() < 1e-12 {
                // (no lengths: the direction's own)
                let l = crate::geom::norm(dir);
                x.depth = l;
                x.depth_expr = mm(l);
            }
        }
        if rev.abs() > 1e-12 {
            x.second = Some(EndCondition {
                end: EndType::Blind,
                depth: rev,
                depth_expr: rev_e,
                ..EndCondition::default()
            });
        }
        let (taper, taper_e) = self.quantity(o, "TaperAngle", "deg");
        if taper.abs() > 1e-12 {
            x.draft = Some(ExtrudeDraft {
                angle: taper.abs(),
                expr: taper_e,
                // (FreeCAD's positive taper widens away from the profile)
                flip: taper > 0.0,
                style: DraftStyle::InPlane,
            });
        }
        let (taper_rev, taper_rev_e) = self.quantity(o, "TaperAngleRev", "deg");
        // (not solid: the profile's curves swept as surfaces, open ones too)
        let of_face = self
            .obj(&base.object)
            .is_some_and(|b| b.type_name == "Part::Face");
        let drawn_sketch = match &sketch {
            Some(sk) => self.drawn.get(sk).map(|d| d.feature),
            // (a plain shape's edges drawn in a sketch)
            None if x.regions.is_empty() && x.faces.is_empty() => match x.sketches[..] {
                [f] => Some(f),
                _ => None,
            },
            None => None,
        };
        if o.bool("Solid") != Some(true)
            && !of_face
            && let Some(f) = drawn_sketch
            && let Some(geom) = crate::sketch::sketch_of(self, f)
        {
            x.curves = geom
                .curves
                .iter()
                .filter(|(_, c)| !c.construction)
                .map(|(k, _)| (f, k))
                .collect();
            x.sketches = vec![f];
            x.regions.clear();
        }
        let first = x.flip ^ (o.bool("Reversed") == Some(true));
        // FreeCAD's simple face maker fills each closed wire, the ones inside others too: the
        // sketch filled, and each region inside another (a hole of it) again, a solid of its
        // own overlapping it.
        let simple = self.obj(&base.object).is_some_and(|b| {
            b.type_name == "Part::Face"
                && b.str("FaceMakerClass")
                    .is_some_and(|c| c.contains("Simple"))
        });
        if simple
            && x.body == BodyType::Solid
            && x.regions.is_empty()
            && x.faces.is_empty()
            && let [f] = x.sketches[..]
            && let Some(geom) = crate::sketch::sketch_of(self, f)
        {
            let regions = cadrs_sketch::region::regions(&geom);
            let set = |v: &[cadrs_sketch::CurveId]| {
                let mut v = v.to_vec();
                v.sort();
                v
            };
            let holes: Vec<Vec<cadrs_sketch::CurveId>> = regions
                .iter()
                .flat_map(|r| r.hole_curves.iter().map(|h| set(h)))
                .collect();
            let inner: Vec<RegionRef> = regions
                .iter()
                .filter(|r| holes.contains(&set(&r.outer_curves)))
                .map(|r| RegionRef::new(f, r))
                .collect();
            if !inner.is_empty() {
                let mut y = x.clone();
                y.sketches.clear();
                y.regions = inner;
                y.flip = first;
                let id = self.add_helper(
                    &format!("{label} inner faces"),
                    "Extrude",
                    FeatureKind::Extrude(y),
                )?;
                if let Some(e) = self.s.error(self.el, id) {
                    self.delete(id);
                    return Err(e);
                }
                for p in self.s.parts(self.el).iter().filter(|p| p.id.feature == id) {
                    self.owner.insert(p.id, o.name.clone());
                }
                x.sketches.clear();
                x.regions = regions.iter().map(|r| RegionRef::new(f, r)).collect();
            }
        }
        // Tapered both ways: each side its own taper, the forward one a helper the back one
        // is added to.
        if !x.symmetric && rev.abs() > 1e-12 && (taper.abs() > 1e-12 || taper_rev.abs() > 1e-12) {
            let mut fwd_x = x.clone();
            fwd_x.second = None;
            fwd_x.flip = first;
            let id = self.add_helper(
                &format!("{label} forward"),
                "Extrude",
                FeatureKind::Extrude(fwd_x),
            )?;
            if let Some(e) = self.s.error(self.el, id) {
                self.delete(id);
                return Err(e);
            }
            let p = self
                .s
                .parts(self.el)
                .iter()
                .find(|q| q.id.feature == id)
                .map(|q| q.id)
                .ok_or("its forward side builds nothing")?;
            let mut back = x.clone();
            back.second = None;
            back.flip = !first;
            back.depth = rev;
            back.depth_expr = x
                .second
                .as_ref()
                .map(|e| e.depth_expr.clone())
                .unwrap_or_else(|| mm(rev));
            back.draft = (taper_rev.abs() > 1e-12).then(|| ExtrudeDraft {
                angle: taper_rev.abs(),
                expr: taper_rev_e.clone(),
                flip: taper_rev > 0.0,
                style: DraftStyle::InPlane,
            });
            back.op = BooleanOp::Add;
            back.merge_scope = vec![p];
            back.merge_scope_set = true;
            return self.settle(
                &o.name,
                "Extrude",
                vec![FeatureKind::Extrude(back)],
                Dest::Part(p),
                vec![p],
                None,
            );
        }
        let mut readings = Vec::new();
        for flip in [first, !first] {
            let mut y = x.clone();
            y.flip = flip;
            readings.push(FeatureKind::Extrude(y.clone()));
            if y.symmetric {
                y.depth = x.depth / 2.0;
                y.depth_expr = format!("({}) / 2", x.depth_expr);
                readings.push(FeatureKind::Extrude(y));
            }
        }
        let note = (x.symmetric && taper_rev.abs() > 1e-12)
            .then(|| "its reverse taper is left out".to_string());
        self.settle(&o.name, "Extrude", readings, Dest::New, Vec::new(), note)
    }

    fn part_revolution(&mut self, o: &Object) -> Result<Outcome, String> {
        let src = o.link("Source").ok_or("it revolves nothing")?.clone();
        let Profile {
            sketches,
            regions,
            faces,
            sketch,
            ..
        } = self.profile_of(&src)?;
        let drawn = sketch.as_ref().and_then(|s| self.drawn.get(s).cloned());
        let label = o.label().to_string();
        let (axis, against) = if o.link("AxisLink").is_some_and(|l| !l.object.is_empty()) {
            self.axis_ref(o, "AxisLink", drawn.as_ref())?
        } else {
            let g = self.container_global(&o.name);
            let base = g.apply(vector(o, "Base").unwrap_or([0.0; 3]));
            let dir = rotate(&g, vector(o, "Axis").ok_or("it has no axis")?);
            self.axis_from_line(base, dir, drawn.as_ref(), &label)?
        };
        let (a, a_e) = self.quantity(o, "Angle", "deg");
        let mut x = RevolveFeature {
            sketches,
            regions,
            faces,
            op: BooleanOp::New,
            body: if o.bool("Solid") == Some(true) {
                BodyType::Solid
            } else {
                BodyType::Surface
            },
            axis: Some(axis),
            flip: against,
            ..RevolveFeature::default()
        };
        if a.abs() >= 360.0 - 1e-9 {
            x.kind = RevolveType::Full;
        } else {
            x.kind = if o.bool("Symmetric") == Some(true) {
                RevolveType::Symmetric
            } else {
                RevolveType::Blind
            };
            x.angle = a.abs();
            x.angle_expr = a_e;
            x.flip ^= a < 0.0;
        }
        let readings = vec![
            FeatureKind::Revolve(x.clone()),
            FeatureKind::Revolve(RevolveFeature { flip: !x.flip, ..x }),
        ];
        self.settle(&o.name, "Revolve", readings, Dest::New, Vec::new(), None)
    }

    /// A Part fillet or chamfer: one feature per radius (FreeCAD gives each edge its own).
    fn part_blend(&mut self, o: &Object, chamfer: bool) -> Result<Outcome, String> {
        let base = o.link("Base").ok_or("it has no base")?.object.clone();
        let part = self.input(&base)?;
        let Some(Value::FilletEdges(edges)) = o.value("Edges") else {
            return Err("its edges are not read".into());
        };
        let edges = edges.clone();
        let mut groups: Vec<(f64, Vec<EdgeOrFace>)> = Vec::new();
        let mut missing = 0;
        let mut variable = false;
        for (n, r1, r2) in edges {
            variable |= (r1 - r2).abs() > 1e-9;
            let Some(e) = self.edge_ref(&base, &format!("Edge{n}"), Some(part)) else {
                missing += 1;
                continue;
            };
            match groups.iter_mut().find(|g| (g.0 - r1).abs() < 1e-12) {
                Some(g) => g.1.push(EdgeOrFace::Edge(e)),
                None => groups.push((r1, vec![EdgeOrFace::Edge(e)])),
            }
        }
        if groups.is_empty() {
            return Err("none of its edges is found".into());
        }
        let mut notes = Vec::new();
        if missing > 0 {
            notes.push(format!("{missing} of its edges were not found"));
        }
        if variable {
            notes.push("its varying sizes are taken as their first".into());
        }
        let label = o.label().to_string();
        let n = groups.len();
        let mut outcome = Outcome::Built;
        for (i, (r, entities)) in groups.into_iter().enumerate() {
            let kind = if chamfer {
                FeatureKind::Chamfer(ChamferFeature {
                    entities,
                    distance: r,
                    distance_expr: mm(r),
                    ..ChamferFeature::default()
                })
            } else {
                FeatureKind::Fillet(FilletFeature {
                    entities,
                    size: r,
                    size_expr: mm(r),
                    ..FilletFeature::default()
                })
            };
            let last = i + 1 == n;
            if last {
                self.no_check = false;
                outcome = self.settle(
                    &o.name,
                    if chamfer { "Chamfer" } else { "Fillet" },
                    vec![kind],
                    Dest::Part(part),
                    vec![part],
                    (!notes.is_empty()).then(|| notes.join("; ")),
                )?;
            } else {
                let id = self.add_helper(
                    &format!("{label} ({} mm)", fmt_num(r)),
                    if chamfer { "Chamfer" } else { "Fillet" },
                    kind,
                )?;
                if let Some(e) = self.s.error(self.el, id) {
                    self.delete(id);
                    return Err(e);
                }
            }
        }
        Ok(outcome)
    }

    fn part_mirror(&mut self, o: &Object) -> Result<Outcome, String> {
        let src = o.link("Source").ok_or("it mirrors nothing")?.object.clone();
        let part = self.input(&src)?;
        let plane = if o.link("MirrorPlane").is_some_and(|l| !l.object.is_empty()) {
            self.mirror_plane(o, "MirrorPlane")?
        } else {
            let g = self.container_global(&o.name);
            let base = g.apply(vector(o, "Base").unwrap_or([0.0; 3]));
            let n = unit(rotate(&g, vector(o, "Normal").ok_or("it has no plane")?))
                .ok_or("a zero normal")?;
            let any = if n[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let x = unit(cross(n, any)).ok_or("a zero normal")?;
            let y = cross(n, x);
            let label = o.label().to_string();
            MirrorPlane::Plane(self.plane_for(
                &Frame { origin: base, x, y },
                &format!("{label} plane"),
                None,
            )?)
        };
        let x = MirrorFeature {
            mirror_type: PatternType::Part,
            parts: vec![part],
            plane: Some(plane),
            op: BooleanOp::New,
            ..MirrorFeature::default()
        };
        self.settle(
            &o.name,
            "Mirror",
            vec![FeatureKind::Mirror(x)],
            Dest::New,
            Vec::new(),
            None,
        )
    }

    fn part_sweep(&mut self, o: &Object) -> Result<Outcome, String> {
        let sections = o.links("Sections").to_vec();
        if sections.is_empty() {
            return Err("it has no profile".into());
        }
        let more = self.section_sketches(&sections[1..])?;
        let Profile {
            sketches,
            regions,
            faces,
            ..
        } = self.profile_of(&sections[0])?;
        let spine = o.link("Spine").ok_or("it has no path")?.clone();
        let path = self.path_of(&spine)?;
        let x = SweepFeature {
            sketches,
            regions,
            faces,
            path,
            op: BooleanOp::New,
            body: if o.bool("Solid") == Some(true) {
                BodyType::Solid
            } else {
                BodyType::Surface
            },
            sections: more,
            ..SweepFeature::default()
        };
        // (Frenet: cadrs's frames are Frenet's on a plane and along a helix, and the check
        // says where they differ.)
        let note = None;
        self.settle(
            &o.name,
            "Sweep",
            vec![FeatureKind::Sweep(x)],
            Dest::New,
            Vec::new(),
            note,
        )
    }

    fn part_loft(&mut self, o: &Object) -> Result<Outcome, String> {
        let mut profiles = Vec::new();
        for l in o.links("Sections").to_vec() {
            let q = self.profile_of(&l)?;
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
        let x = LoftFeature {
            profiles,
            op: BooleanOp::New,
            body: if o.bool("Solid") == Some(true) {
                BodyType::Solid
            } else {
                BodyType::Surface
            },
            ..LoftFeature::default()
        };
        let note =
            (o.bool("Ruled") == Some(true)).then(|| "it is lofted smooth, not ruled".to_string());
        self.settle(
            &o.name,
            "Loft",
            vec![FeatureKind::Loft(x)],
            Dest::New,
            Vec::new(),
            note,
        )
    }

    /// A compound: its parts are its now (shown as it is).
    fn compound(&mut self, o: &Object) -> Result<Outcome, String> {
        for l in o.links("Links") {
            if let Some(p) = self.part_of.get(&l.object).copied() {
                self.owner.insert(p, o.name.clone());
            }
        }
        Ok(Outcome::Built)
    }

    /// The parts holding `name`'s result: its own, or (an App::Part, a group) its members'.
    pub(crate) fn parts_in(&self, name: &str) -> Vec<PartId> {
        if let Some(p) = self.part_of.get(name) {
            let mut v = vec![*p];
            v.extend(
                self.owner
                    .iter()
                    .filter(|(q, o)| *o == name && *q != p)
                    .map(|(q, _)| *q),
            );
            return v;
        }
        let mut out = Vec::new();
        if let Some(o) = self.obj(name) {
            for l in o.links("Group") {
                for p in self.parts_in(&l.object) {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    /// An App::Link: a copy of what it links (a part, or an App::Part's), moved to where the
    /// link puts it; a link array's each element.
    pub(crate) fn link(&mut self, o: &Object) -> Result<Outcome, String> {
        let l = o.link("LinkedObject").ok_or("it links nothing")?.clone();
        if let Some(file) = &l.file {
            return self.external_link(o, file, &l.object);
        }
        let scale = vector(o, "ScaleVector")
            .or_else(|| o.f64("Scale").map(|s| [s; 3]))
            .unwrap_or([1.0; 3]);
        let scaled = scale.iter().any(|x| (x - 1.0).abs() > 1e-12);
        let target = l.object.clone();
        let mut parts: Vec<PartId> = self
            .parts_in(&target)
            .into_iter()
            .filter(|p| self.s.parts(self.el).iter().any(|x| x.id == *p))
            .collect();
        if parts.is_empty() {
            return Err(format!(
                "{} it links was not imported",
                self.label_of(&target)
            ));
        }
        // Where each copy goes: the link's place, or each of an array's elements'.
        let here = self.global(&o.name);
        let mut places = Vec::new();
        if o.i64("ElementCount").unwrap_or(0) > 0 {
            match o.value("PlacementList") {
                Some(Value::PlacementList(list)) => {
                    places.extend(list.iter().map(|p| here.multiply(p)))
                }
                _ => return Err("its array's placements are not read".into()),
            }
        } else {
            places.push(here);
        }
        let label = o.label().to_string();
        let target_g = self.global(&target);
        let owners: Vec<String> = parts
            .iter()
            .filter_map(|p| self.owner.get(p).cloned())
            .collect();
        // A scaled link: a copy scaled about the model's origin (along the linked object's own
        // axes, which a scale along all three equally or an unturned object makes the model's),
        // then moved as the link puts it, (1 − s)·P on where the object's origin P went.
        let mut shift = [0.0; 3];
        if scaled {
            let uniform = scale.iter().all(|x| (x - scale[0]).abs() < 1e-12);
            if !uniform && !target_g.rotation_is_identity(1e-12) {
                return Err(
                    "a link scaled unevenly along turned axes has no cadrs counterpart".into(),
                );
            }
            use cadrs_core::transform::{TransformFeature, TransformType};
            let x = if uniform {
                TransformFeature {
                    transform_type: TransformType::ScaleUniformly,
                    parts: parts.clone(),
                    copy: true,
                    scale: scale[0],
                    scale_expr: fmt_num(scale[0]),
                    ..TransformFeature::default()
                }
            } else {
                TransformFeature {
                    transform_type: TransformType::ScaleXyz,
                    parts: parts.clone(),
                    copy: true,
                    scale_xyz: scale,
                    scale_xyz_expr: scale.map(fmt_num),
                    ..TransformFeature::default()
                }
            };
            let id = self.add_helper(
                &format!("{label} scaled"),
                "Transform",
                FeatureKind::Transform(x),
            )?;
            if let Some(e) = self.s.error(self.el, id) {
                self.delete(id);
                return Err(e);
            }
            parts = self
                .s
                .parts(self.el)
                .iter()
                .filter(|p| p.id.feature == id)
                .map(|p| p.id)
                .collect();
            let p = target_g.position;
            shift = [0, 1, 2].map(|i| (1.0 - scale[i]) * p[i]);
        }
        let mut first = true;
        let last = places.len().saturating_sub(1);
        for (k, place) in places.iter().enumerate() {
            let m = place
                .multiply(&target_g.inverse())
                .multiply(&crate::reader::Placement::translation(shift));
            // (the scaled copy itself goes to the last place)
            let copy = !(scaled && k == last);
            let copies = self.copy_moved(o, &label, k, &parts, &m, first, copy)?;
            first = false;
            for p in copies {
                self.part_of.entry(o.name.clone()).or_insert(p);
                self.owner.insert(p, o.name.clone());
            }
            // (what FreeCAD shows there: the linked shapes (a linked link's), moved and scaled)
            let here = compose(&map_of(&m), &stretch(scale));
            let mut seen = std::collections::HashSet::new();
            for n in &owners {
                let shown = self
                    .body_of(n)
                    .map_or_else(|| n.clone(), |b| b.name.clone());
                if !seen.insert(shown.clone()) {
                    continue;
                }
                let sources = match self.link_sources.get(&shown) {
                    Some(v) => v.clone(),
                    None => self
                        .stored(&shown)
                        .map(|st| vec![(st, map_of(&crate::reader::Placement::IDENTITY))])
                        .unwrap_or_default(),
                };
                for (st, inner) in sources {
                    let total = compose(&here, &inner);
                    if let Some(sh) = mapped_shape(&st, &total) {
                        self.link_shapes.entry(o.name.clone()).or_default().push(sh);
                    }
                    self.link_sources
                        .entry(o.name.clone())
                        .or_default()
                        .push((st, total));
                }
            }
        }
        Ok(Outcome::Built)
    }

    /// Copies of `parts` moved by `m` (a turn about the origin, then a shift): the copies (or,
    /// not `copy`, the parts themselves moved).
    #[allow(clippy::too_many_arguments)]
    fn copy_moved(
        &mut self,
        o: &Object,
        label: &str,
        k: usize,
        parts: &[PartId],
        m: &crate::reader::Placement,
        first: bool,
        copy: bool,
    ) -> Result<Vec<PartId>, String> {
        let suffix = if k == 0 {
            String::new()
        } else {
            format!(" {}", k + 1)
        };
        let made = |imp: &Importer, id: cadrs_core::ids::FeatureId| -> Vec<PartId> {
            imp.s
                .parts(imp.el)
                .iter()
                .filter(|p| p.id.feature == id)
                .map(|p| p.id)
                .collect()
        };
        let mut copies: Option<Vec<PartId>> = None;
        let add = |imp: &mut Importer,
                   x: TransformFeature,
                   what: &str|
         -> Result<cadrs_core::ids::FeatureId, String> {
            let kind = FeatureKind::Transform(x);
            let id = if first && what.is_empty() {
                imp.add(&o.name, "Transform", kind)?
            } else {
                imp.add_helper(&format!("{label}{suffix}{what}"), "Transform", kind)?
            };
            match imp.s.error(imp.el, id) {
                Some(e) => Err(e),
                None => Ok(id),
            }
        };
        if let Some((axis, deg)) = axis_angle(m) {
            let (a, against) = self.axis_from_line([0.0; 3], axis, None, label)?;
            let id = add(
                self,
                TransformFeature {
                    transform_type: TransformType::Rotate,
                    parts: parts.to_vec(),
                    copy,
                    axis: Some(a),
                    angle: deg,
                    angle_expr: crate::geom::deg(deg),
                    flip: against,
                    ..TransformFeature::default()
                },
                "",
            )?;
            copies = Some(if copy { made(self, id) } else { parts.to_vec() });
        }
        let t = m.position;
        if t.iter().any(|v| v.abs() > 1e-12) || copies.is_none() {
            let x = TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: copies.clone().unwrap_or_else(|| parts.to_vec()),
                copy: copy && copies.is_none(),
                dx: t[0],
                dx_expr: mm(t[0]),
                dy: t[1],
                dy_expr: mm(t[1]),
                dz: t[2],
                dz_expr: mm(t[2]),
                ..TransformFeature::default()
            };
            let what = if copies.is_some() { " move" } else { "" };
            let id = add(self, x, what)?;
            if copies.is_none() {
                copies = Some(if copy { made(self, id) } else { parts.to_vec() });
            }
        }
        Ok(copies.unwrap_or_default())
    }

    /// Part::Circle, Part::RegularPolygon and Part::Line: a sketch of the curve, on the
    /// object's plane (what extrusions of it use).
    fn part_curve(&mut self, o: &Object, kind: &str) -> Result<Outcome, String> {
        let g = self.global(&o.name);
        let mut frame = Frame::of(&g);
        let label = o.label().to_string();
        let mut points: Vec<Vec2> = Vec::new();
        if kind == "Line" {
            let p = |k: &str| o.f64(k).unwrap_or(0.0);
            let a = g.apply([p("X1"), p("Y1"), p("Z1")]);
            let b = g.apply([p("X2"), p("Y2"), p("Z2")]);
            let d = crate::geom::sub(b, a);
            let x = unit(d).ok_or("a line of no length")?;
            let any = if x[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let y = unit(cross(cross(x, any), x)).ok_or("a line of no length")?;
            frame = Frame { origin: a, x, y };
            points = vec![Vec2::new(0.0, 0.0), Vec2::new(crate::geom::norm(d), 0.0)];
        }
        let f = self.helper_sketch(&frame, &label)?;
        self.built.insert(o.name.clone(), f);
        let mut curves = std::collections::HashMap::new();
        match kind {
            "Circle" => {
                let (r, r_e) = self.quantity(o, "Radius", "mm");
                let a1 = o.f64("Angle1").unwrap_or(0.0);
                let a2 = o.f64("Angle2").unwrap_or(360.0);
                let c = if (a2 - a1).abs() >= 360.0 - 1e-9 {
                    self.add_curve(
                        f,
                        SketchOp::AddCircle {
                            center: Vec2::new(0.0, 0.0),
                            radius: r,
                            construction: false,
                        },
                    )?
                } else {
                    let (s, e) = (a1.to_radians(), a2.to_radians());
                    self.add_curve(
                        f,
                        SketchOp::AddArc {
                            center: Vec2::new(0.0, 0.0),
                            start: Vec2::new(r * s.cos(), r * s.sin()),
                            end: Vec2::new(r * e.cos(), r * e.sin()),
                            construction: false,
                        },
                    )?
                }
                .ok_or("the circle was not drawn")?;
                self.dim(f, DimensionKind::Radius { curve: c }, &r_e);
                curves.insert(0, c);
            }
            "RegularPolygon" => {
                let n = o.i64("Polygon").unwrap_or(6).max(3) as usize;
                let r = o.f64("Circumradius").unwrap_or(1.0);
                let pts: Vec<Vec2> = (0..n)
                    .map(|k| {
                        let a = std::f64::consts::TAU * k as f64 / n as f64;
                        Vec2::new(r * a.cos(), r * a.sin())
                    })
                    .collect();
                for (i, c) in self.polygon(f, &pts)?.into_iter().enumerate() {
                    curves.insert(i as i32, c);
                }
            }
            _ => {
                let c = self
                    .add_curve(
                        f,
                        SketchOp::AddPolyline {
                            points,
                            closed: false,
                            construction: false,
                            label: "Add line",
                        },
                    )?
                    .ok_or("the line was not drawn")?;
                curves.insert(0, c);
            }
        }
        self.drawn.insert(
            o.name.clone(),
            crate::sketch::Drawn {
                feature: f,
                frame,
                curves,
                points: std::collections::HashMap::new(),
                centers: Vec::new(),
                axes: Vec::new(),
            },
        );
        Ok(Outcome::Built)
    }
}

/// `st`'s measures with its mesh moved by `m`.
/// An affine map: rows of its linear part, and its shift.
pub(crate) type Map3 = ([[f64; 3]; 3], [f64; 3]);

/// A placement as a map.
fn map_of(p: &crate::reader::Placement) -> Map3 {
    let c = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| rotate(p, e));
    ([0, 1, 2].map(|i| [c[0][i], c[1][i], c[2][i]]), p.position)
}

/// A stretch by `s` along the model's axes.
fn stretch(s: [f64; 3]) -> Map3 {
    (
        [[s[0], 0.0, 0.0], [0.0, s[1], 0.0], [0.0, 0.0, s[2]]],
        [0.0; 3],
    )
}

/// `a` after `b`.
fn compose(a: &Map3, b: &Map3) -> Map3 {
    let m = [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| a.0[i][k] * b.0[k][j]).sum()));
    (m, map_point(a, b.1))
}

fn map_point(m: &Map3, p: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| (0..3).map(|k| m.0[i][k] * p[k]).sum::<f64>() + m.1[i])
}

/// FreeCAD's stored shape under `m`: its extent from its mesh, its volume (area) by how much
/// the map stretches.
fn mapped_shape(st: &crate::studio::Stored, m: &Map3) -> Option<crate::Shape> {
    let mut sh = st.shape?;
    if st.tris.is_empty() {
        return None;
    }
    let mut bbox = [
        f64::INFINITY,
        f64::INFINITY,
        f64::INFINITY,
        -f64::INFINITY,
        -f64::INFINITY,
        -f64::INFINITY,
    ];
    for t in &st.tris {
        for p in t {
            let q = map_point(m, *p);
            for k in 0..3 {
                bbox[k] = bbox[k].min(q[k]);
                bbox[k + 3] = bbox[k + 3].max(q[k]);
            }
        }
    }
    let a = m.0;
    let det = (a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]))
        .abs();
    let k2 = det.powf(2.0 / 3.0);
    if sh.sheet {
        sh.volume *= k2;
    } else {
        sh.volume *= det;
    }
    sh.area *= k2;
    sh.bbox = bbox;
    Some(sh)
}

impl Importer<'_> {
    /// A Part::Helix: a cadrs Helix about its placement's Z axis, from its X axis.
    pub(crate) fn part_helix(&mut self, o: &Object) -> Result<Outcome, String> {
        use cadrs_core::surfacing::{HelixFeature, HelixPath, HelixType};
        let label = o.label().to_string();
        let g = self.global(&o.name);
        let base = g.apply([0.0; 3]);
        let d = rotate(&g, [0.0, 0.0, 1.0]);
        let (axis, against) = self.helper_axis(base, d, &label)?;
        let (pitch, pitch_e) = self.quantity(o, "Pitch", "mm");
        let (height, height_e) = self.quantity(o, "Height", "mm");
        let (radius, radius_e) = self.quantity(o, "Radius", "mm");
        let (taper, taper_e) = self.quantity(o, "Angle", "deg");
        // Where it starts: its X axis, as an angle from cadrs's reference direction about the
        // axis (the global X made square to it).
        let xl = rotate(&g, [1.0, 0.0, 0.0]);
        let any = if crate::geom::dot(d, [1.0, 0.0, 0.0]).abs() < 1.0 - 1e-6 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let xr = unit(crate::geom::sub(
            any,
            crate::geom::scale(d, crate::geom::dot(any, d)),
        ))
        .ok_or("a zero axis")?;
        let start = crate::geom::dot(cross(xr, xl), d)
            .atan2(crate::geom::dot(xr, xl))
            .to_degrees();
        let left = self.enum_text(o, "LocalCoord").starts_with("Left");
        let x = HelixFeature {
            helix_type: HelixType::Axis,
            axis: Some(axis),
            path: HelixPath::Pitch,
            revolutions: height / pitch.max(1e-9),
            revolutions_expr: fmt_num(height / pitch.max(1e-9)),
            pitch,
            pitch_expr: pitch_e,
            height,
            height_expr: height_e,
            radius,
            radius_expr: radius_e,
            start_angle: start,
            start_angle_expr: format!("{} deg", fmt_num(start)),
            clockwise: !left,
            flip: against,
            taper,
            taper_expr: if taper.abs() > 1e-12 {
                taper_e
            } else {
                String::new()
            },
            ..HelixFeature::default()
        };
        let id = self.add(&o.name, "Helix", FeatureKind::Helix(x))?;
        match self.s.error(self.el, id) {
            Some(e) => Err(e),
            None => Ok(Outcome::Built),
        }
    }

    /// A plain shape's loose edges (it has no faces) as a profile: a sketch on their plane when
    /// they are lines and arcs in one, else a 3D sketch of them. None for a shape with faces.
    pub(crate) fn edge_profile(&mut self, name: &str) -> Result<Option<Profile>, String> {
        use crate::geom::{dot, norm, scale, sub};
        use cadrs_kernel::exchange::FreeCurve;
        let Some(bytes) = self.fc.shape_data(name).map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        if self.stored(name).is_some_and(|s| s.shape.is_some()) {
            return Ok(None);
        }
        let Ok(curves) = cadrs_kernel::exchange::occt_free_curves(&bytes) else {
            return Ok(None);
        };
        if curves.is_empty() {
            return Ok(None);
        }
        let g = self.container_global(name);
        let at = |p: [f64; 3]| g.apply(p);
        let dir = |v: [f64; 3]| rotate(&g, v);
        let label = format!("{} edges", self.label_of(name));
        // Their plane: through their points, square to the arcs' axes and the lines' span.
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let mut normal: Option<[f64; 3]> = None;
        let mut flat = true;
        for c in &curves {
            match c {
                FreeCurve::Line(a, b) => pts.extend([at(*a), at(*b)]),
                FreeCurve::Arc {
                    center,
                    x,
                    y,
                    radius,
                    ..
                } => {
                    let (x, y) = (dir(*x), dir(*y));
                    let c0 = at(*center);
                    pts.extend([
                        c0,
                        crate::geom::add(c0, scale(x, *radius)),
                        crate::geom::add(c0, scale(y, *radius)),
                    ]);
                    normal.get_or_insert(cross(x, y));
                }
                FreeCurve::Spline(_) => flat = false,
            }
        }
        if flat && normal.is_none() {
            let o = pts[0];
            'find: for (i, a) in pts.iter().enumerate() {
                for b in &pts[i + 1..] {
                    let n = cross(sub(*a, o), sub(*b, o));
                    if norm(n) > 1e-6 * (1.0 + norm(sub(*a, o)) * norm(sub(*b, o))) {
                        normal = Some(n);
                        break 'find;
                    }
                }
            }
        }
        let plane = normal
            .and_then(unit)
            .filter(|n| flat && pts.iter().all(|p| dot(sub(*p, pts[0]), *n).abs() < 1e-7));
        if let Some(n) = plane {
            let any = if n[0].abs() < 0.9 {
                [1.0, 0.0, 0.0]
            } else {
                [0.0, 1.0, 0.0]
            };
            let x = unit(sub(any, scale(n, dot(any, n)))).ok_or("a zero normal")?;
            let frame = Frame {
                origin: pts[0],
                x,
                y: cross(n, x),
            };
            let f = self.helper_sketch(&frame, &label)?;
            let to2 = |p: [f64; 3]| {
                let w = sub(p, frame.origin);
                Vec2::new(dot(w, frame.x), dot(w, frame.y))
            };
            for c in &curves {
                let op = match c {
                    FreeCurve::Line(a, b) => SketchOp::AddPolyline {
                        points: vec![to2(at(*a)), to2(at(*b))],
                        closed: false,
                        construction: false,
                        label: "Add line",
                    },
                    FreeCurve::Arc {
                        center,
                        x,
                        y,
                        radius,
                        t0,
                        t1,
                    } => {
                        let (cx, cy) = (dir(*x), dir(*y));
                        let c0 = at(*center);
                        if (t1 - t0).abs() >= std::f64::consts::TAU - 1e-9 {
                            SketchOp::AddCircle {
                                center: to2(c0),
                                radius: *radius,
                                construction: false,
                            }
                        } else {
                            let p = |t: f64| {
                                crate::geom::add(
                                    c0,
                                    crate::geom::add(
                                        scale(cx, radius * t.cos()),
                                        scale(cy, radius * t.sin()),
                                    ),
                                )
                            };
                            // (counter-clockwise about the sketch's normal)
                            let (s, e) = if dot(cross(cx, cy), n) > 0.0 {
                                (*t0, *t1)
                            } else {
                                (*t1, *t0)
                            };
                            SketchOp::AddArc {
                                center: to2(c0),
                                start: to2(p(s)),
                                end: to2(p(e)),
                                construction: false,
                            }
                        }
                    }
                    FreeCurve::Spline(_) => unreachable!("a flat shape of lines and arcs"),
                };
                self.add_curve(f, op)?.ok_or("an edge was not drawn")?;
            }
            return Ok(Some(Profile {
                sketches: vec![f],
                ..Profile::default()
            }));
        }
        use cadrs_core::sketch3d::{Sketch3dCurve, Sketch3dFeature};
        let mut x = Sketch3dFeature::default();
        for c in &curves {
            x.curves.push(match c {
                FreeCurve::Line(a, b) => Sketch3dCurve::Line {
                    start: at(*a),
                    end: at(*b),
                },
                FreeCurve::Arc {
                    center,
                    x: cx,
                    y: cy,
                    radius,
                    t0,
                    t1,
                } => {
                    let (cx, cy, c0) = (dir(*cx), dir(*cy), at(*center));
                    if (t1 - t0).abs() >= std::f64::consts::TAU - 1e-9 {
                        Sketch3dCurve::Circle {
                            center: c0,
                            normal: cross(cx, cy),
                            radius: *radius,
                        }
                    } else {
                        let p = |t: f64| {
                            crate::geom::add(
                                c0,
                                crate::geom::add(
                                    scale(cx, radius * t.cos()),
                                    scale(cy, radius * t.sin()),
                                ),
                            )
                        };
                        Sketch3dCurve::Arc {
                            start: p(*t0),
                            mid: p((t0 + t1) / 2.0),
                            end: p(*t1),
                        }
                    }
                }
                FreeCurve::Spline(b) => {
                    let mut b = b.clone();
                    for q in &mut b.poles {
                        let w = at([q.x, q.y, q.z]);
                        *q = nalgebra::Point3::new(w[0], w[1], w[2]);
                    }
                    Sketch3dCurve::Bspline(b)
                }
            });
        }
        let f = self.add_helper(&label, "3D sketch", FeatureKind::Sketch3d(x))?;
        if let Some(e) = self.s.error(self.el, f) {
            self.delete(f);
            return Err(e);
        }
        Ok(Some(Profile {
            curves: vec![cadrs_core::advanced::PathRef::Curve(f)],
            ..Profile::default()
        }))
    }
}

impl Importer<'_> {
    /// A Part::Plane: its Length × Width rectangle in a sketch at its placement, filled.
    pub(crate) fn part_plane(&mut self, o: &Object) -> Result<Outcome, String> {
        let g = Frame::of(&self.global(&o.name));
        let label = o.label().to_string();
        let (l, l_e) = self.quantity(o, "Length", "mm");
        let (w, w_e) = self.quantity(o, "Width", "mm");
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
        self.fill_sketches(o, &[f])
    }

    /// A Part::Face shown (one hidden is its sketches to what uses it): each sketch's closed
    /// loop filled.
    pub(crate) fn part_face(&mut self, o: &Object) -> Result<Outcome, String> {
        let mut sketches = Vec::new();
        for s in o.links("Sources").to_vec() {
            let p = self.profile_of(&crate::reader::LinkRef {
                object: s.object.clone(),
                file: None,
                subs: Vec::new(),
            })?;
            if !p.faces.is_empty() || !p.curves.is_empty() {
                return Err("a face of faces or curves in space has no cadrs counterpart".into());
            }
            sketches.extend(p.sketches);
            for r in p.regions {
                if !sketches.contains(&r.sketch) {
                    sketches.push(r.sketch);
                }
            }
        }
        self.fill_sketches(o, &sketches)
    }

    /// A Fill of each sketch's curves (one closed loop each), as `o`'s result.
    fn fill_sketches(
        &mut self,
        o: &Object,
        sketches: &[cadrs_core::ids::FeatureId],
    ) -> Result<Outcome, String> {
        use cadrs_core::surfacing::{Continuity, FillEdge, FillFeature};
        let mut readings = Vec::new();
        let mut fills = Vec::new();
        for &f in sketches {
            let geom = crate::sketch::sketch_of(self, f).ok_or("its sketch is not drawn")?;
            let edges: Vec<FillEdge> = geom
                .curves
                .iter()
                .filter(|(_, c)| !c.construction)
                .map(|(curve, _)| FillEdge::SketchCurve { sketch: f, curve })
                .collect();
            fills.push(FillFeature {
                continuity: vec![Continuity::Position; edges.len()],
                edges,
                ..FillFeature::default()
            });
        }
        let last = fills.pop().ok_or("it has no sketch to fill")?;
        let label = o.label().to_string();
        for (i, x) in fills.into_iter().enumerate() {
            let id =
                self.add_helper(&format!("{label} {}", i + 1), "Fill", FeatureKind::Fill(x))?;
            if let Some(e) = self.s.error(self.el, id) {
                self.delete(id);
                return Err(e);
            }
            for p in self.s.parts(self.el).iter().filter(|p| p.id.feature == id) {
                self.owner.insert(p.id, o.name.clone());
            }
        }
        readings.push(FeatureKind::Fill(last));
        self.settle(&o.name, "Fill", readings, Dest::New, Vec::new(), None)
    }
}

impl Importer<'_> {
    /// A link to an object of another file: its shape (a Body's, or an App::Part's contents')
    /// as FreeCAD stored it there, imported where the link puts it.
    fn external_link(&mut self, o: &Object, file: &str, target: &str) -> Result<Outcome, String> {
        use crate::reader::Placement;
        let other = match self.other_files.get(file) {
            Some(f) => f.clone(),
            None => {
                let f = (self.linked)(file)
                    .and_then(|b| crate::reader::FcstdFile::from_bytes(b).ok())
                    .map(std::rc::Rc::new);
                self.other_files.insert(file.to_string(), f.clone());
                f
            }
        };
        let other =
            other.ok_or_else(|| format!("it links {target} in {file}, which was not found"))?;
        let doc = &other.document;
        let find = |n: &str| doc.objects.iter().find(|x| x.name == n);
        let t = find(target).ok_or_else(|| format!("{file} has no {target}"))?;
        // (each shape with where it sits in the linked object's frame)
        let mut shapes: Vec<(Vec<u8>, Placement)> = Vec::new();
        let own = t.placement().unwrap_or_default();
        if let Some(b) = other.shape_data(target).ok().flatten() {
            // (a Body's shape carries its placement: back to the Body's frame)
            shapes.push((b, own.inverse()));
        } else {
            let mut stack: Vec<(String, Placement)> = t
                .links("Group")
                .iter()
                .map(|c| (c.object.clone(), Placement::IDENTITY))
                .collect();
            while let Some((n, at)) = stack.pop() {
                let Some(c) = find(&n) else { continue };
                if c.type_name == "App::Part" || c.type_name == "App::DocumentObjectGroup" {
                    let p = at.multiply(&c.placement().unwrap_or_default());
                    stack.extend(c.links("Group").iter().map(|g| (g.object.clone(), p)));
                    continue;
                }
                // (a body's features are in its shape; its sketches and origin show nothing)
                if c.type_name.starts_with("App::Origin")
                    || c.type_name.starts_with("Sketcher::")
                    || doc.objects.iter().any(|b| {
                        b.type_name == "PartDesign::Body"
                            && b.links("Group").iter().any(|g| g.object == n)
                    })
                {
                    continue;
                }
                if let Some(b) = other.shape_data(&n).ok().flatten() {
                    shapes.push((b, at));
                }
            }
        }
        if shapes.is_empty() {
            return Err(format!("{file}'s {target} stores no shape"));
        }
        let here = self.global(&o.name);
        let label = o.label().to_string();
        let tlabel = t.label().to_string();
        for (k, (bytes, inner)) in shapes.into_iter().enumerate() {
            let place = here.multiply(&inner);
            if let Ok(st) = crate::studio::Stored::read(bytes.clone(), &place)
                && let Some(sh) = st.shape
            {
                self.link_shapes.entry(o.name.clone()).or_default().push(sh);
            }
            let mut x =
                cadrs_core::import::ImportFeature::from_file(&format!("{tlabel}.brp"), bytes)?;
            if !place.is_identity(1e-12) {
                x.placement = Some((place.position, place.rotation));
            }
            let kind = FeatureKind::Import(x);
            let id = if k == 0 {
                self.add(&o.name, "Import", kind)?
            } else {
                self.add_helper(&format!("{label} {}", k + 1), "Import", kind)?
            };
            if let Some(e) = self.s.error(self.el, id) {
                return Err(e);
            }
            for p in self.s.parts(self.el).iter().filter(|p| p.id.feature == id) {
                self.part_of.entry(o.name.clone()).or_insert(p.id);
                self.owner.insert(p.id, o.name.clone());
            }
        }
        Ok(Outcome::Partial(format!(
            "links {tlabel} in {file}: its shape comes in (its history is that file's)"
        )))
    }
}
