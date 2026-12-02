//! The Part workbench's objects (primitives, booleans, extrusions, revolutions, fillets,
//! mirrors, sweeps, lofts) and App::Link copies as cadrs features. A Part object makes a part
//! of its own; the parts it takes in (a boolean's, a fillet's base) it changes, as FreeCAD
//! hides its inputs.

use cadrs_core::advanced::{LoftFeature, LoftProfile, SweepFeature};
use cadrs_core::applied::{ChamferFeature, EdgeOrFace, FilletFeature};
use cadrs_core::document::{
    BodyType, BooleanFeature, BooleanKind, BooleanOp, EndCondition, EndType, ExtrudeFeature,
    FeatureKind, RevolveFeature, RevolveType,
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
            "Face" if !self.shown(&o.name) => Ok(Outcome::Partial(
                "a face of its sketches: what uses it is given the sketches".into(),
            )),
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
            ..ExtrudeFeature::default()
        };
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
        if o.bool("Solid") != Some(true)
            && !of_face
            && let Some(sk) = &sketch
            && let Some(d) = self.drawn.get(sk)
            && let Some(geom) = crate::sketch::sketch_of(self, d.feature)
        {
            x.curves = geom
                .curves
                .iter()
                .filter(|(_, c)| !c.construction)
                .map(|(k, _)| (d.feature, k))
                .collect();
            x.sketches = vec![d.feature];
            x.regions.clear();
        }
        let first = x.flip ^ (o.bool("Reversed") == Some(true));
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
        if sections.len() != 1 {
            return Err("cadrs's sweep takes one profile".into());
        }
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
            ..SweepFeature::default()
        };
        let note = (o.bool("Frenet") == Some(true))
            .then(|| "its Frenet orientation is taken as cadrs's default".to_string());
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
        if l.file.is_some() {
            return Err(format!("it links {} in another file", l.object));
        }
        if o.f64("Scale").is_some_and(|s| (s - 1.0).abs() > 1e-12)
            || vector(o, "ScaleVector").is_some_and(|v| v.iter().any(|x| (x - 1.0).abs() > 1e-12))
        {
            return Err("a scaled link has no cadrs counterpart".into());
        }
        let target = l.object.clone();
        let parts: Vec<PartId> = self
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
        let mut first = true;
        for (k, place) in places.iter().enumerate() {
            let m = place.multiply(&target_g.inverse());
            let copies = self.copy_moved(o, &label, k, &parts, &m, first)?;
            first = false;
            for p in copies {
                self.part_of.entry(o.name.clone()).or_insert(p);
                self.owner.insert(p, o.name.clone());
            }
            // (what FreeCAD shows there: the linked shapes, moved)
            for n in &owners {
                let shown = self
                    .body_of(n)
                    .map_or_else(|| n.clone(), |b| b.name.clone());
                if let Some(st) = self.stored(&shown)
                    && let Some(sh) = moved_shape(&st, &m)
                {
                    self.link_shapes.entry(o.name.clone()).or_default().push(sh);
                }
            }
        }
        Ok(Outcome::Built)
    }

    /// Copies of `parts` moved by `m` (a turn about the origin, then a shift): the copies.
    fn copy_moved(
        &mut self,
        o: &Object,
        label: &str,
        k: usize,
        parts: &[PartId],
        m: &crate::reader::Placement,
        first: bool,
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
                    copy: true,
                    axis: Some(a),
                    angle: deg,
                    angle_expr: crate::geom::deg(deg),
                    flip: against,
                    ..TransformFeature::default()
                },
                "",
            )?;
            copies = Some(made(self, id));
        }
        let t = m.position;
        if t.iter().any(|v| v.abs() > 1e-12) || copies.is_none() {
            let x = TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: copies.clone().unwrap_or_else(|| parts.to_vec()),
                copy: copies.is_none(),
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
                copies = Some(made(self, id));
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
fn moved_shape(st: &crate::studio::Stored, m: &crate::reader::Placement) -> Option<crate::Shape> {
    let mut sh = st.shape?;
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
            let q = m.apply(*p);
            for k in 0..3 {
                bbox[k] = bbox[k].min(q[k]);
                bbox[k + 3] = bbox[k + 3].max(q[k]);
            }
        }
    }
    if st.tris.is_empty() {
        return None;
    }
    sh.bbox = bbox;
    Some(sh)
}
