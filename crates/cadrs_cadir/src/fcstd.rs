//! FreeCAD features cadmpeg leaves untyped (`unresolved`), built from the document's own
//! properties, which CADIR's native layer (`native.fcstd`) keeps: each object's type
//! (`PartDesign::Pad`, …) and its properties (`Length`, `Type`, `Profile`, …), as FreeCAD wrote
//! them. FreeCAD's lengths are in mm whatever the document's units.

use std::collections::HashMap;

use cadrs_core::commands::AddSketch;
use cadrs_core::document::{
    AxisRef, BooleanOp, EndCondition, EndType, ExtrudeFeature, FeatureKind, OriginAxis,
    RevolveFeature, RevolveType,
};
use cadrs_sketch::{SketchOp, Vec2};
use serde_json::Value;

use crate::{Builder, Frame, Outcome, arr, cross, fmt_num, st};

/// A FreeCAD object: its type and its properties by name.
pub(crate) struct NativeObject<'a> {
    pub type_name: &'a str,
    pub props: HashMap<&'a str, &'a Value>,
}

/// The FreeCAD objects in CADIR's native layer, by id (`fcstd:native:object#Pad`).
pub(crate) fn objects(ir: &Value) -> HashMap<&str, NativeObject<'_>> {
    let mut out: HashMap<&str, NativeObject<'_>> = HashMap::new();
    for o in arr(ir, &["native", "fcstd", "objects"]) {
        if let (Some(id), Some(t)) = (st(o, &["id"]), st(o, &["type_name"])) {
            out.insert(
                id,
                NativeObject {
                    type_name: t,
                    props: HashMap::new(),
                },
            );
        }
    }
    for p in arr(ir, &["native", "fcstd", "properties"]) {
        if let (Some(owner), Some(name)) = (st(p, &["owner"]), st(p, &["name"]))
            && let Some(o) = out.get_mut(owner)
        {
            o.props.insert(name, p);
        }
    }
    out
}

/// `features` with each FreeCAD one after the features whose objects its object depends on
/// (a stable order otherwise).
pub(crate) fn dependency_order<'a>(ir: &'a Value, features: Vec<&'a Value>) -> Vec<&'a Value> {
    let deps: HashMap<&str, Vec<&str>> = arr(ir, &["native", "fcstd", "objects"])
        .iter()
        .filter_map(|o| {
            Some((
                st(o, &["id"])?,
                arr(o, &["dependencies"])
                    .iter()
                    .filter_map(|d| d.as_str())
                    .collect(),
            ))
        })
        .collect();
    if deps.is_empty() {
        return features;
    }
    let by_native: HashMap<&str, usize> = features
        .iter()
        .enumerate()
        .map(|(i, f)| (st(f, &["native_ref"]).unwrap_or(""), i))
        .collect();
    let mut out = Vec::with_capacity(features.len());
    let mut state = vec![0u8; features.len()];
    fn visit<'a>(
        i: usize,
        features: &[&'a Value],
        deps: &HashMap<&str, Vec<&str>>,
        by_native: &HashMap<&str, usize>,
        state: &mut [u8],
        out: &mut Vec<&'a Value>,
    ) {
        if state[i] != 0 {
            return;
        }
        state[i] = 1;
        let n = st(features[i], &["native_ref"]).unwrap_or("");
        for d in deps.get(n).map(Vec::as_slice).unwrap_or(&[]) {
            if let Some(&j) = by_native.get(d) {
                visit(j, features, deps, by_native, state, out);
            }
        }
        state[i] = 2;
        out.push(features[i]);
    }
    for i in 0..features.len() {
        visit(i, &features, &deps, &by_native, &mut state, &mut out);
    }
    out
}

impl NativeObject<'_> {
    /// A property's first value attribute (`value` of `<Float value="…"/>`, …).
    fn attr(&self, prop: &str, key: &str) -> Option<&str> {
        let p = self.props.get(prop)?;
        arr(p, &["values"])
            .first()
            .and_then(|v| st(v, &["attributes", key]))
    }
    fn f64(&self, prop: &str) -> Option<f64> {
        self.attr(prop, "value")?.parse().ok()
    }
    fn int(&self, prop: &str) -> Option<i64> {
        self.attr(prop, "value")?.parse().ok()
    }
    fn bool(&self, prop: &str) -> bool {
        self.attr(prop, "value") == Some("true")
    }
    /// The object a link property names.
    fn link(&self, prop: &str) -> Option<&str> {
        let p = self.props.get(prop)?;
        arr(p, &["links"]).iter().find_map(|l| st(l, &["object"]))
    }
}

impl Builder<'_> {
    /// A FreeCAD feature cadmpeg didn't type, from its object `obj`.
    pub(crate) fn fcstd(&mut self, f: &Value, name: &str, obj: &str) -> Result<Outcome, String> {
        let o = self
            .native
            .get(obj)
            .ok_or("its FreeCAD object is not in the file")?;
        let t = o.type_name;
        match t {
            "PartDesign::Pad" | "PartDesign::Pocket" => {
                self.pad(f, name, obj, t == "PartDesign::Pocket")
            }
            "PartDesign::AdditiveBox"
            | "PartDesign::SubtractiveBox"
            | "Part::Box"
            | "PartDesign::AdditiveCylinder"
            | "PartDesign::SubtractiveCylinder"
            | "Part::Cylinder" => self.primitive(f, name, obj),
            "Part::Cut" | "Part::Fuse" | "Part::MultiFuse" | "Part::Common"
            | "Part::MultiCommon" => self.part_boolean(f, name, obj),
            "PartDesign::Revolution" | "PartDesign::Groove" => {
                self.revolution(f, name, obj, t == "PartDesign::Groove")
            }
            "PartDesign::Fillet" | "PartDesign::Chamfer" => {
                self.blend(f, name, obj, t == "PartDesign::Chamfer")
            }
            _ => Err(format!("{t} is not imported yet")),
        }
    }

    /// The cadrs sketch of the FreeCAD sketch object `obj`.
    fn native_sketch(&mut self, obj: &str) -> Result<cadrs_core::ids::FeatureId, String> {
        let id = self
            .native_sketches
            .get(obj)
            .ok_or("its profile is not a sketch")?
            .to_string();
        self.sketch(&id, "")?;
        Ok(self
            .drawn
            .get(&id)
            .ok_or("its sketch was not drawn")?
            .feature)
    }

    /// A Pad (adds) or Pocket (removes): its profile sketch extruded by `Type` (0 a length, 1
    /// through all (a pad's "up to last"), 4 two lengths), `Midplane` both ways, `Reversed` the
    /// other way (a pocket goes into the material, against the sketch's normal).
    fn pad(&mut self, f: &Value, name: &str, obj: &str, pocket: bool) -> Result<Outcome, String> {
        let o = &self.native[obj];
        let profile = o
            .link("Profile")
            .ok_or("its profile is not linked")?
            .to_string();
        let ty = o.int("Type").unwrap_or(0);
        let length = o.f64("Length").unwrap_or(0.0);
        let length2 = o.f64("Length2").unwrap_or(0.0);
        let reversed = o.bool("Reversed");
        let midplane = o.bool("Midplane");
        let taper = o.f64("TaperAngle").unwrap_or(0.0);
        let offset = o.f64("Offset").unwrap_or(0.0);
        let sketch = self.native_sketch(&profile)?;
        let mut partial = None;
        if taper.abs() > 1e-12 {
            partial = Some(format!(
                "its taper ({} deg) is not imported yet",
                fmt_num(taper)
            ));
        }
        if offset.abs() > 1e-12 {
            partial = Some("its offset is not imported yet".into());
        }
        let op = if pocket {
            BooleanOp::Remove
        } else if self.s.parts(self.el).is_empty() {
            BooleanOp::New
        } else {
            BooleanOp::Add
        };
        let mut x = ExtrudeFeature {
            sketches: vec![sketch],
            op,
            flip: reversed ^ pocket,
            ..ExtrudeFeature::default()
        };
        let blind = |x: &mut ExtrudeFeature, d: f64| {
            x.end = EndType::Blind;
            x.depth = d;
            x.depth_expr = format!("{} mm", fmt_num(d));
        };
        match ty {
            0 => {
                blind(&mut x, length);
                x.symmetric = midplane;
            }
            1 => {
                x.end = EndType::ThroughAll;
                if !pocket {
                    partial = Some("up to the last face taken as through all".into());
                }
                x.symmetric = midplane && pocket;
            }
            4 => {
                blind(&mut x, length);
                x.second = Some(EndCondition {
                    end: EndType::Blind,
                    depth: length2,
                    depth_expr: format!("{} mm", fmt_num(length2)),
                    ..EndCondition::default()
                });
            }
            t => {
                let what = match (pocket, t) {
                    (_, 2) => "up to the first face",
                    (_, 3) => "up to a face",
                    (_, 5) => "up to a shape",
                    _ => "an end",
                };
                return Err(format!("{what} (Type {t}) is not imported yet"));
            }
        }
        let id = self.add(
            f,
            name,
            if pocket { "Pocket" } else { "Pad" },
            FeatureKind::Extrude(x.clone()),
        )?;
        if self.error(id).is_some() && !x.symmetric {
            let mut y = x.clone();
            y.flip = !y.flip;
            self.set_kind(id, FeatureKind::Extrude(y));
            if self.error(id).is_some() {
                self.set_kind(id, FeatureKind::Extrude(x));
            }
        }
        Ok(self.outcome(id, partial))
    }
}

impl NativeObject<'_> {
    /// Its `Placement`: the position and the rotation's local x and y axes (FreeCAD's
    /// quaternion Q0..Q3 is x, y, z, w).
    fn placement(&self) -> Option<([f64; 3], [f64; 3], [f64; 3])> {
        let g = |k: &str| -> Option<f64> { self.attr("Placement", k)?.parse().ok() };
        let p = [g("Px")?, g("Py")?, g("Pz")?];
        let (x, y, z, w) = (g("Q0")?, g("Q1")?, g("Q2")?, g("Q3")?);
        let ax = [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y + z * w),
            2.0 * (x * z - y * w),
        ];
        let ay = [
            2.0 * (x * y - z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z + x * w),
        ];
        Some((p, ax, ay))
    }
}

impl Builder<'_> {
    /// FreeCAD's coordinates (mm, Z up) in cadrs's model space.
    fn fc_point(&self, p: [f64; 3]) -> [f64; 3] {
        if self.up { [p[0], -p[2], p[1]] } else { p }
    }

    /// A box (Length × Width at its placement, Height along its z) or a cylinder (Radius at
    /// its placement, Height along its z): its base drawn in a sketch on the placement's plane
    /// and extruded; PartDesign's additive ones join the body, subtractive ones cut it, Part's
    /// make a part of their own.
    fn primitive(&mut self, f: &Value, name: &str, obj: &str) -> Result<Outcome, String> {
        let o = &self.native[obj];
        let t = o.type_name;
        let (p, ax, ay) = o.placement().ok_or("its placement is not read")?;
        let height = o.f64("Height").ok_or("its height is not read")?;
        let cylinder = t.ends_with("Cylinder");
        let (length, width, radius) = (
            o.f64("Length").unwrap_or(0.0),
            o.f64("Width").unwrap_or(0.0),
            o.f64("Radius").unwrap_or(0.0),
        );
        let angle = o.f64("Angle").unwrap_or(360.0);
        let mut partial = None;
        if cylinder && (angle - 360.0).abs() > 1e-9 {
            partial = Some(format!(
                "a {} deg sector taken as the whole cylinder",
                fmt_num(angle)
            ));
        }
        if cylinder && o.f64("FirstAngle").is_some_and(|a| a.abs() > 1e-9) {
            partial = Some("its tilted ends are not imported yet".into());
        }
        let frame = Frame {
            origin: self.fc_point(p),
            x: self.fc_point(ax),
            y: self.fc_point(ay),
        };
        let sketch_name = format!("{name} base");
        let plane = self.plane_for(&frame, &sketch_name)?;
        let sketch = cadrs_core::ids::FeatureId::new();
        crate::run(
            self.s,
            &AddSketch {
                element: self.el,
                feature: sketch,
                plane: Some(plane),
            },
        )?;
        self.rename(sketch, &sketch_name);
        let pf = plane.frame();
        let to2 = |u: f64, v: f64| -> Vec2 {
            let w = crate::sub(frame.world(u, v), pf.origin);
            Vec2::new(crate::dot(w, pf.u), crate::dot(w, pf.v))
        };
        let op = if cylinder {
            SketchOp::AddCircle {
                center: to2(0.0, 0.0),
                radius,
                construction: false,
            }
        } else {
            SketchOp::AddPolyline {
                points: vec![
                    to2(0.0, 0.0),
                    to2(length, 0.0),
                    to2(length, width),
                    to2(0.0, width),
                ],
                closed: true,
                construction: false,
                label: "Add rectangle",
            }
        };
        self.add_curve(sketch, op)?;
        // (the plane can face the other way from the placement's z)
        let along = crate::dot(cross(pf.u, pf.v), frame.normal()) < 0.0;
        let op = if t.contains("Subtractive") {
            BooleanOp::Remove
        } else if t.starts_with("Part::") || self.s.parts(self.el).is_empty() {
            BooleanOp::New
        } else {
            BooleanOp::Add
        };
        let x = ExtrudeFeature {
            sketches: vec![sketch],
            op,
            end: EndType::Blind,
            depth: height,
            depth_expr: format!("{} mm", fmt_num(height)),
            flip: along,
            ..ExtrudeFeature::default()
        };
        let base = if cylinder { "Cylinder" } else { "Box" };
        let id = self.add(f, name, base, FeatureKind::Extrude(x))?;
        Ok(self.outcome(id, partial))
    }
}

impl NativeObject<'_> {
    fn vector(&self, prop: &str) -> Option<[f64; 3]> {
        let g = |k: &str| -> Option<f64> { self.attr(prop, k)?.parse().ok() };
        Some([g("valueX")?, g("valueY")?, g("valueZ")?])
    }
}

impl Builder<'_> {
    /// A Revolution (adds) or Groove (removes): its profile sketch about its axis (`Base`,
    /// `Axis`, FreeCAD's resolved line: an origin axis, else a construction line drawn along it in
    /// the profile's sketch), by `Type` (0 an angle, 4 two angles), `Midplane` both ways.
    fn revolution(
        &mut self,
        f: &Value,
        name: &str,
        obj: &str,
        groove: bool,
    ) -> Result<Outcome, String> {
        let o = &self.native[obj];
        let profile = o
            .link("Profile")
            .ok_or("its profile is not linked")?
            .to_string();
        let ty = o.int("Type").unwrap_or(0);
        let angle = o.f64("Angle").unwrap_or(360.0);
        let angle2 = o.f64("Angle2").unwrap_or(0.0);
        let midplane = o.bool("Midplane");
        let reversed = o.bool("Reversed");
        let base = o.vector("Base").ok_or("its axis is not read")?;
        let dir = o.vector("Axis").ok_or("its axis is not read")?;
        let sketch = self.native_sketch(&profile)?;
        let (base, dir) = (self.fc_point(base), self.fc_point(dir));
        let on_origin = base.iter().all(|c| c.abs() < 1e-9);
        let k = (0..3).find(|&k| dir[k].abs() > 1.0 - 1e-9);
        let axis = match (on_origin, k) {
            (true, Some(0)) => AxisRef::Origin(OriginAxis::X),
            (true, Some(1)) => AxisRef::Origin(OriginAxis::Y),
            (true, Some(2)) => AxisRef::Origin(OriginAxis::Z),
            _ => {
                let plane = self
                    .s
                    .doc
                    .element(self.el)
                    .and_then(|e| e.feature(sketch))
                    .and_then(|x| x.sketch())
                    .and_then(|x| x.plane)
                    .ok_or("its sketch has no plane")?;
                let pf = plane.frame();
                let to2 = |p: [f64; 3]| {
                    let w = crate::sub(p, pf.origin);
                    Vec2::new(crate::dot(w, pf.u), crate::dot(w, pf.v))
                };
                let a = to2(base);
                let b = to2([
                    base[0] + dir[0] * 10.0,
                    base[1] + dir[1] * 10.0,
                    base[2] + dir[2] * 10.0,
                ]);
                let curve = self
                    .add_curve(
                        sketch,
                        SketchOp::AddPolyline {
                            points: vec![a, b],
                            closed: false,
                            construction: true,
                            label: "Add line",
                        },
                    )?
                    .ok_or("its axis line was not drawn")?;
                AxisRef::SketchCurve { sketch, curve }
            }
        };
        let partial = None;
        let (kind, a, second) = match ty {
            0 if midplane => (RevolveType::Symmetric, angle, None),
            0 if (angle - 360.0).abs() < 1e-9 => (RevolveType::Full, 360.0, None),
            0 => (RevolveType::Blind, angle, None),
            4 => (RevolveType::Blind, angle, Some(angle2)),
            t => return Err(format!("a revolution of Type {t} is not imported yet")),
        };
        // (the second angle the other way from the profile)
        let second = second.filter(|a2| a2.abs() > 1e-9).map(|a2| EndCondition {
            end: EndType::Blind,
            depth: a2,
            depth_expr: format!("{} deg", fmt_num(a2)),
            ..EndCondition::default()
        });
        let op = if groove {
            BooleanOp::Remove
        } else if self.s.parts(self.el).is_empty() {
            BooleanOp::New
        } else {
            BooleanOp::Add
        };
        let x = RevolveFeature {
            sketches: vec![sketch],
            op,
            axis: Some(axis),
            kind,
            angle: a,
            angle_expr: format!("{} deg", fmt_num(a)),
            flip: reversed,
            second,
            ..RevolveFeature::default()
        };
        let id = self.add(
            f,
            name,
            if groove { "Groove" } else { "Revolve" },
            FeatureKind::Revolve(x.clone()),
        )?;
        if self.error(id).is_some() && kind == RevolveType::Blind {
            let mut y = x.clone();
            y.flip = !y.flip;
            self.set_kind(id, FeatureKind::Revolve(y));
            if self.error(id).is_some() {
                self.set_kind(id, FeatureKind::Revolve(x));
            }
        }
        Ok(self.outcome(id, partial))
    }
}

impl NativeObject<'_> {
    /// The objects a link or link-list property names.
    fn links(&self, prop: &str) -> Vec<&str> {
        self.props
            .get(prop)
            .map(|p| {
                arr(p, &["links"])
                    .iter()
                    .filter_map(|l| st(l, &["object"]))
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl Builder<'_> {
    /// The part the feature of FreeCAD object `obj` made (the first of its parts now).
    fn part_of_object(&self, obj: &str) -> Option<cadrs_core::ids::PartId> {
        let f = self
            .features
            .iter()
            .find(|f| st(f, &["native_ref"]) == Some(obj))?;
        let fid = *self.built.get(st(f, &["id"])?)?;
        self.s
            .parts(self.el)
            .iter()
            .map(|p| p.id)
            .find(|p| p.feature == fid)
    }

    /// Part's Cut (`Base` less `Tool`), Fuse and Common (of `Base` and `Tool`, or the `Shapes`
    /// list) as a Boolean; the inputs used up, as FreeCAD hides them.
    fn part_boolean(&mut self, f: &Value, name: &str, obj: &str) -> Result<Outcome, String> {
        use cadrs_core::document::{BooleanFeature, BooleanKind};
        let o = &self.native[obj];
        let t = o.type_name;
        let mut inputs: Vec<&str> = o.links("Base");
        inputs.extend(o.links("Tool"));
        if inputs.is_empty() {
            inputs = o.links("Shapes");
        }
        let inputs: Vec<String> = inputs.into_iter().map(str::to_string).collect();
        let parts: Vec<cadrs_core::ids::PartId> = inputs
            .iter()
            .map(|i| self.part_of_object(i))
            .collect::<Option<_>>()
            .ok_or("a body it combines was not built")?;
        if parts.len() < 2 {
            return Err("it combines fewer than two bodies".into());
        }
        let x = match t {
            "Part::Cut" => BooleanFeature {
                op: BooleanKind::Subtract,
                targets: vec![parts[0]],
                tools: parts[1..].to_vec(),
                ..BooleanFeature::default()
            },
            "Part::Common" | "Part::MultiCommon" => BooleanFeature {
                op: BooleanKind::Intersect,
                tools: parts,
                ..BooleanFeature::default()
            },
            _ => BooleanFeature {
                op: BooleanKind::Union,
                tools: parts,
                ..BooleanFeature::default()
            },
        };
        let id = self.add(f, name, "Boolean", FeatureKind::Boolean(x))?;
        Ok(self.outcome(id, None))
    }
}

impl Builder<'_> {
    /// A fillet (`Radius`) or chamfer (`Size`, equal distances): FreeCAD names its edges by its
    /// own topology ("Edge5"), so they are the edges of the body there that lie off the saved
    /// body.
    fn blend(
        &mut self,
        f: &Value,
        name: &str,
        obj: &str,
        chamfer: bool,
    ) -> Result<Outcome, String> {
        use cadrs_core::applied::{ChamferFeature, FilletFeature};
        let o = self
            .native
            .get(obj)
            .ok_or("its FreeCAD object is not in the file")?;
        let r = o
            .f64(if chamfer { "Size" } else { "Radius" })
            .ok_or("its size is not read")?;
        let entities = self.edges_off_saved(r)?;
        let n = entities.len();
        let kind = if chamfer {
            FeatureKind::Chamfer(ChamferFeature {
                entities,
                distance: r,
                distance_expr: format!("{} mm", fmt_num(r)),
                tangent_propagation: true,
                ..ChamferFeature::default()
            })
        } else {
            FeatureKind::Fillet(FilletFeature {
                entities,
                size: r,
                size_expr: format!("{} mm", fmt_num(r)),
                tangent_propagation: true,
                ..FilletFeature::default()
            })
        };
        let id = self.add(f, name, if chamfer { "Chamfer" } else { "Fillet" }, kind)?;
        Ok(self.outcome(id, Some(format!("its {n} edges found from the saved body"))))
    }
}

impl Builder<'_> {
    /// A FreeCAD object's stored shape: its `.brp` in the archive (OpenCASCADE's text format,
    /// placed already), imported as it is.
    pub(crate) fn stored_brp(
        &mut self,
        f: &Value,
        name: &str,
        obj: &str,
    ) -> Result<Outcome, String> {
        use std::io::Read;
        let o = self
            .native
            .get(obj)
            .ok_or("its FreeCAD object is not in the file")?;
        let file = o
            .attr("Shape", "file")
            .ok_or("its stored shape is not named")?
            .to_string();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(self.archive))
            .map_err(|e| format!("the archive: {e}"))?;
        let mut bytes = Vec::new();
        z.by_name(&file)
            .map_err(|e| format!("{file}: {e}"))?
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{file}: {e}"))?;
        let id = cadrs_core::ids::FeatureId::new();
        crate::run(
            self.s,
            &crate::AddImport {
                element: self.el,
                feature: id,
                file_name: format!("{name}.brp"),
                bytes: std::sync::Arc::new(bytes),
                y_axis_up: self.up,
                units: None,
            },
        )?;
        self.rename(id, name);
        if let Some(fid) = st(f, &["id"]) {
            self.built.insert(fid.to_string(), id);
        }
        self.order.push(id);
        Ok(self.outcome(
            id,
            Some("its stored shape imported (no history in the file)".into()),
        ))
    }
}
