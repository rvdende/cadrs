//! Fusion features cadmpeg leaves untyped (`unresolved`), built from the records CADIR's native
//! layer (`native.f3d`) keeps: each feature's parameter scope (`design_parameter_scopes`), whose
//! extrude prologue gives its operation, extent and direction, its fixed parameters the
//! distances, and its profile the sketch (by the entity id the sketch's own scope has). Fusion's
//! lengths there are in cm.

use std::collections::HashMap;

use cadrs_core::document::{BooleanOp, EndCondition, EndType, ExtrudeFeature, FeatureKind};
use serde_json::Value;

use crate::{Builder, Outcome, arr, fmt_num, num, s, st};

/// Fusion's parameter scopes by id, each sketch scope's id by its entity id, and each sketch
/// curve's CADIR entity by Fusion's curve id (its identity's primary id).
pub(crate) struct Scopes<'a> {
    pub by_id: HashMap<&'a str, &'a Value>,
    pub sketch_by_entity: HashMap<&'a str, &'a str>,
    pub entity_by_curve: HashMap<i64, Vec<&'a str>>,
}

pub(crate) fn scopes(ir: &Value) -> Scopes<'_> {
    let mut by_id = HashMap::new();
    let mut sketch_by_entity = HashMap::new();
    for sc in arr(ir, &["native", "f3d", "design_parameter_scopes"]) {
        let Some(id) = st(sc, &["id"]) else { continue };
        by_id.insert(id, sc);
        if st(sc, &["kind"]) == Some("Sketch")
            && let Some(e) = st(sc, &["entity_id"])
        {
            sketch_by_entity.insert(e, id);
        }
    }
    let mut primary: HashMap<&str, i64> = HashMap::new();
    for c in arr(ir, &["native", "f3d", "sketch_curve_identities"]) {
        if let (Some(id), Some(p)) = (
            st(c, &["id"]),
            s(c, &["primary_id"]).and_then(|v| v.as_i64()),
        ) {
            primary.insert(id, p);
        }
    }
    let mut entity_by_curve: HashMap<i64, Vec<&str>> = HashMap::new();
    for e in arr(ir, &["design", "sketch_entities"]) {
        if let (Some(id), Some(n)) = (st(e, &["id"]), st(e, &["native_ref"]))
            && let Some(&p) = primary.get(n)
        {
            entity_by_curve.entry(p).or_default().push(id);
        }
    }
    Scopes {
        by_id,
        sketch_by_entity,
        entity_by_curve,
    }
}

impl Builder<'_> {
    /// A Fusion feature cadmpeg didn't type, from its parameter scope `scope`.
    pub(crate) fn f3d(&mut self, f: &Value, name: &str, scope: &str) -> Result<Outcome, String> {
        let sc = *self
            .f3d
            .by_id
            .get(scope)
            .ok_or("its Fusion record is not in the file")?;
        match st(sc, &["kind"]) {
            Some("Extrude") => self.f3d_extrude(f, name, sc),
            Some(k) => Err(format!("Fusion {k} is not imported yet")),
            None => Err("its Fusion record has no kind".into()),
        }
    }

    /// An extrude: its profile sketch (the whole sketch: the regions it picks are named by
    /// Fusion's curve ids, not mapped yet), its operation, one side, two sides or symmetric by
    /// distance, its direction.
    fn f3d_extrude(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        let p = s(sc, &["extrude_prologue"]).ok_or("its extrude data is not read")?;
        let entity = st(sc, &["extrude_profile", "entity_id"]).ok_or("its profile is not read")?;
        let sketch_scope = *self
            .f3d
            .sketch_by_entity
            .get(entity)
            .ok_or("its profile is not a sketch")?;
        let sketch_id = self
            .native_sketches
            .get(sketch_scope)
            .ok_or("its profile sketch is not in the design")?
            .to_string();
        self.sketch(&sketch_id, "")?;
        let sketch = self
            .drawn
            .get(&sketch_id)
            .ok_or("its sketch was not drawn")?
            .feature;
        let fixed = s(sc, &["fixed_extrude_parameters"]).unwrap_or(&Value::Null);
        // (cm; a parameter's scalar, or the value itself)
        let cm = |key: &str| {
            num(fixed, &[key, "scalar", "value"])
                .or_else(|| num(fixed, &[key, "value"]))
                .map(|v| v * 10.0)
        };
        let mut partial = None;
        if num(fixed, &["taper_angle", "value"])
            .or_else(|| num(fixed, &["taper_angle", "scalar", "value"]))
            .is_some_and(|a| a.abs() > 1e-12)
        {
            partial = Some("its taper is not imported yet".into());
        }
        if fixed.get("side_one_offset").is_some() {
            partial = Some("its start offset is not imported yet".into());
        }
        let op = match st(p, &["operation"]) {
            Some("join") => BooleanOp::Add,
            Some("cut") => BooleanOp::Remove,
            Some("intersect") => BooleanOp::Intersect,
            _ => BooleanOp::New,
        };
        let mut x = ExtrudeFeature {
            sketches: vec![sketch],
            op,
            flip: s(p, &["direction_reversed"]).and_then(|b| b.as_bool()) == Some(true),
            end: EndType::Blind,
            ..ExtrudeFeature::default()
        };
        let d = cm("along_distance").ok_or("its distance is not read")?;
        x.flip ^= d < 0.0;
        x.depth = d.abs();
        x.depth_expr = format!("{} mm", fmt_num(d.abs()));
        match st(p, &["extent"]) {
            Some("one_sided_distance") => {}
            Some("symmetric_distance") => {
                // (Fusion's symmetric distance is each side's: the whole is twice it)
                x.symmetric = true;
                x.depth = 2.0 * d.abs();
                x.depth_expr = format!("{} mm", fmt_num(x.depth));
            }
            Some("two_sided_distance") => {
                let d2 = cm("against_distance").ok_or("its second distance is not read")?;
                x.second = Some(EndCondition {
                    end: EndType::Blind,
                    depth: d2.abs(),
                    depth_expr: format!("{} mm", fmt_num(d2.abs())),
                    ..EndCondition::default()
                });
            }
            Some(e) => return Err(format!("an extent {e} is not imported yet")),
            None => return Err("its extent is not read".into()),
        }
        // The regions it picks: each the cadrs region bounded by those curves.
        let picked = self.f3d_regions(sc, &sketch_id, sketch);
        if !picked.is_empty() {
            x.sketches.clear();
            x.regions = picked;
        } else if !arr(sc, &["extrude_profile", "region_selection", "regions"]).is_empty() {
            partial = Some("the regions it picks were not found: the whole sketch".into());
        }
        let id = self.add(f, name, "Extrude", FeatureKind::Extrude(x.clone()))?;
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

impl Builder<'_> {
    /// The cadrs regions of `sketch` (CADIR sketch `sketch_id`) an extrude's region selection
    /// names: each Fusion region's curves, the cadrs region bounded by exactly those.
    fn f3d_regions(
        &self,
        sc: &Value,
        sketch_id: &str,
        sketch: cadrs_core::ids::FeatureId,
    ) -> Vec<cadrs_core::document::RegionRef> {
        use std::collections::BTreeSet;
        let Some(drawn) = self.drawn.get(sketch_id) else {
            return Vec::new();
        };
        let Some(g) = self.geometry(sketch) else {
            return Vec::new();
        };
        let regs = cadrs_sketch::region::regions(&g);
        let mut out = Vec::new();
        for r in arr(sc, &["extrude_profile", "region_selection", "regions"]) {
            let want: BTreeSet<cadrs_sketch::CurveId> = arr(r, &["members"])
                .iter()
                .filter_map(|m| s(m, &["curve_primary_id"]).and_then(|v| v.as_i64()))
                .flat_map(|p| {
                    self.f3d
                        .entity_by_curve
                        .get(&p)
                        .cloned()
                        .unwrap_or_default()
                })
                .filter_map(|e| drawn.curves.get(e).copied())
                .collect();
            if want.is_empty() {
                return Vec::new();
            }
            let found = regs.iter().find(|reg| {
                let have: BTreeSet<cadrs_sketch::CurveId> = reg
                    .outer_curves
                    .iter()
                    .chain(reg.hole_curves.iter().flatten())
                    .copied()
                    .collect();
                have == want
            });
            match found {
                Some(reg) => out.push(cadrs_core::document::RegionRef::new(sketch, reg)),
                None => return Vec::new(),
            }
        }
        out
    }
}
