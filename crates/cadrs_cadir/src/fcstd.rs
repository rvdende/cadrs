//! FreeCAD features cadmpeg leaves untyped (`unresolved`), built from the document's own
//! properties, which CADIR's native layer (`native.fcstd`) keeps: each object's type
//! (`PartDesign::Pad`, …) and its properties (`Length`, `Type`, `Profile`, …), as FreeCAD wrote
//! them. FreeCAD's lengths are in mm whatever the document's units.

use std::collections::HashMap;

use cadrs_core::document::{BooleanOp, EndCondition, EndType, ExtrudeFeature, FeatureKind};
use serde_json::Value;

use crate::{Builder, Outcome, arr, fmt_num, st};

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
