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
    /// Each scope's CADIR feature by the scope's record index (how a Combine names the feature
    /// that made a body).
    pub feature_by_record: HashMap<i64, &'a str>,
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
    let mut feature_of_scope: HashMap<&str, &str> = HashMap::new();
    for f in arr(ir, &["design", "features"]) {
        if let (Some(id), Some(n)) = (st(f, &["id"]), st(f, &["native_ref"])) {
            feature_of_scope.insert(n, id);
        }
    }
    let mut feature_by_record = HashMap::new();
    for (id, sc) in &by_id {
        if let (Some(r), Some(f)) = (
            s(sc, &["record_index"]).and_then(|v| v.as_i64()),
            feature_of_scope.get(id),
        ) {
            feature_by_record.insert(r, *f);
        }
    }
    Scopes {
        by_id,
        sketch_by_entity,
        entity_by_curve,
        feature_by_record,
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
            Some("Combine") => self.f3d_combine(f, name, sc),
            Some("WorkPlane") => self.f3d_work_plane(f, name, sc),
            Some("Fillet") => self.f3d_fillet(f, name),
            Some("R-Pattern") => self.f3d_rect_pattern(f, name, sc),
            Some("C-Pattern") => self.f3d_circ_pattern(f, name, sc),
            Some("Mirror") => self.f3d_mirror(f, name, sc),
            Some("RemoveBody") => self.f3d_remove_body(f, name),
            Some("Revolve") => self.f3d_revolve(f, name, sc),
            Some("Loft") => self.f3d_loft(f, name, sc),
            // (a mesh beside each body: no body in cadrs or in the saved body, until converted)
            Some("MeshTessellate") => {
                self.meshed = self.s.parts(self.el).iter().map(|p| p.id).collect();
                Ok(Outcome::Partial(
                    "a mesh of each body, which is no body until it is converted".into(),
                ))
            }
            Some("Convert Mesh") => self.f3d_mesh_copy(f, name),
            Some(k) => Err(format!("Fusion {k} is not imported yet")),
            None => Err("its Fusion record has no kind".into()),
        }
    }

    /// An extrude: its profile sketch (the whole sketch: the regions it picks are named by
    /// Fusion's curve ids, not mapped yet), its operation, one side, two sides or symmetric by
    /// distance, its direction.
    fn f3d_extrude(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        let p = s(sc, &["extrude_prologue"]).ok_or("its extrude data is not read")?;
        // (its profile's sketch, else (no profile recorded: an open profile's) the latest)
        let mut sketch_id = String::new();
        let sketch = match st(sc, &["extrude_profile", "entity_id"]) {
            Some(entity) => {
                let sketch_scope = *self
                    .f3d
                    .sketch_by_entity
                    .get(entity)
                    .ok_or("its profile is not a sketch")?;
                sketch_id = self
                    .native_sketches
                    .get(sketch_scope)
                    .ok_or("its profile sketch is not in the design")?
                    .to_string();
                self.sketch(&sketch_id, "")?;
                self.drawn
                    .get(&sketch_id)
                    .ok_or("its sketch was not drawn")?
                    .feature
            }
            None => self
                .s
                .doc
                .element(self.el)
                .and_then(|e| {
                    e.features()
                        .iter()
                        .rev()
                        .find(|y| y.sketch().is_some())
                        .map(|y| y.id)
                })
                .ok_or("its profile is not read")?,
        };
        let fixed = s(sc, &["fixed_extrude_parameters"]).unwrap_or(&Value::Null);
        // (cm; a parameter's scalar, or the value itself)
        let cm = |key: &str| {
            num(fixed, &[key, "scalar", "value"])
                .or_else(|| num(fixed, &[key, "value"]))
                .map(|v| v * 10.0)
        };
        let mut partial = None;
        // (its taper as the extrude's draft, its sign which way the sides lean)
        let taper = num(fixed, &["taper_angle", "value"])
            .or_else(|| num(fixed, &["taper_angle", "scalar", "value"]))
            .filter(|a| a.abs() > 1e-12);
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
            body: if s(p, &["solid_operation"]).and_then(|b| b.as_bool()) == Some(false) {
                cadrs_core::document::BodyType::Surface
            } else {
                cadrs_core::document::BodyType::Solid
            },
            op,
            flip: s(p, &["direction_reversed"]).and_then(|b| b.as_bool()) == Some(true),
            end: EndType::Blind,
            ..ExtrudeFeature::default()
        };
        if let Some(a) = taper {
            let deg = a.abs().to_degrees();
            x.draft = Some(cadrs_core::draft::ExtrudeDraft {
                angle: deg,
                expr: format!("{} deg", fmt_num(deg)),
                // (cadrs's draft leans out unless flipped.)
                flip: a >= 0.0,
            });
        }
        // (no fixed distances: parameter-driven ones; the last two lengths the feature owns are
        // its along and against distances, as a fixed one's parameters come)
        let owned = st(f, &["id"])
            .map(|fid| self.owned_lengths(fid))
            .unwrap_or_default();
        let from_params = cm("along_distance").is_none() && owned.len() >= 2;
        let (along, against) = if from_params {
            (Some(owned[owned.len() - 2]), Some(owned[owned.len() - 1]))
        } else {
            (cm("along_distance"), cm("against_distance"))
        };
        if from_params {
            partial = Some("its distances taken from the parameters it owns".into());
        }
        let d = along.ok_or("its distance is not read")?;
        let base_flip = x.flip;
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
                // (signed: it runs from −against to along on the normal; both on one side, a
                // start offset and a depth, the far way flipped)
                let d2 = against.ok_or("its second distance is not read")?;
                let (a, b) = ((-d2).min(d), (-d2).max(d));
                let mm = |v: f64| format!("{} mm", fmt_num(v));
                x.flip = base_flip;
                if a < 0.0 && b > 0.0 {
                    x.depth = b;
                    x.depth_expr = mm(b);
                    x.second = Some(EndCondition {
                        end: EndType::Blind,
                        depth: -a,
                        depth_expr: mm(-a),
                        ..EndCondition::default()
                    });
                } else {
                    let (start, far) = if a >= 0.0 { (a, b) } else { (-b, -a) };
                    x.flip ^= a < 0.0;
                    x.depth = far - start;
                    x.depth_expr = mm(far - start);
                    if start > 1e-9 {
                        x.start_offset = Some(cadrs_core::document::Offset {
                            value: start,
                            expr: mm(start),
                            flip: false,
                        });
                    }
                }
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
        let regions_unfound =
            partial.as_deref() == Some("the regions it picks were not found: the whole sketch");
        let id = self.add(f, name, "Extrude", FeatureKind::Extrude(x.clone()))?;
        // (the regions it picks not found: each region alone, then all but one, the set that
        // builds the saved body)
        if regions_unfound
            && let Some(want) = self.exact
            && let Some(g) = self.geometry(sketch)
        {
            let regs = cadrs_sketch::region::regions(&g);
            let n = regs.len();
            if (2..=12).contains(&n) {
                let mut sets: Vec<Vec<usize>> = (0..n).map(|i| vec![i]).collect();
                sets.extend((0..n).map(|k| (0..n).filter(|&i| i != k).collect()));
                // (then, adding material, the regions whose own result lies within the saved
                // body's extent: together, then every few of them)
                let mut inside: Vec<usize> = Vec::new();
                let mut chosen = None;
                let mut k = 0;
                while k < sets.len() {
                    let set = sets[k].clone();
                    k += 1;
                    let (ok, shape) = self.f3d_try_regions(id, &x, sketch, &regs, &set, &want);
                    if ok {
                        chosen = Some(set);
                        break;
                    }
                    if set.len() == 1
                        && x.op != BooleanOp::Remove
                        && shape.is_some_and(|g| {
                            (0..3).all(|j| {
                                g.bbox[j] >= want.bbox[j] - 0.05
                                    && g.bbox[j + 3] <= want.bbox[j + 3] + 0.05
                            })
                        })
                    {
                        inside.push(set[0]);
                    }
                    if k == n && inside.len() >= 2 && inside.len() <= 8 {
                        let m = inside.len();
                        let mut subsets: Vec<Vec<usize>> = (1u32..(1 << m))
                            .filter(|b| b.count_ones() >= 2)
                            .map(|b| {
                                (0..m)
                                    .filter(|&i| b & (1 << i) != 0)
                                    .map(|i| inside[i])
                                    .collect()
                            })
                            .collect();
                        subsets.sort_by_key(|v: &Vec<usize>| std::cmp::Reverse(v.len()));
                        for (j, sub) in subsets.into_iter().enumerate() {
                            sets.insert(k + j, sub);
                        }
                    }
                }
                if let Some(set) = chosen {
                    x.sketches.clear();
                    x.regions = set
                        .iter()
                        .map(|&i| cadrs_core::document::RegionRef::new(sketch, &regs[i]))
                        .collect();
                    partial = Some(format!(
                        "{} of its sketch's {n} regions, chosen against the saved body",
                        set.len()
                    ));
                }
                self.set_kind(id, FeatureKind::Extrude(x.clone()));
            }
        }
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

impl Builder<'_> {
    /// The part the Fusion feature recorded at `record` made (the first of its parts now).
    fn f3d_body(&self, record: i64) -> Option<cadrs_core::ids::PartId> {
        let f = self.f3d.feature_by_record.get(&record)?;
        let fid = *self.built.get(*f)?;
        self.s
            .parts(self.el)
            .iter()
            .map(|p| p.id)
            .find(|p| p.feature == fid)
    }

    /// A Combine: its target body joined with, cut by or intersected with its tools (each body
    /// named by the feature that made it), the tools kept where it says.
    fn f3d_combine(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::document::{BooleanFeature, BooleanKind};
        let c = s(sc, &["combine_operation"]).ok_or("its combine data is not read")?;
        let body = |b: &Value| {
            s(b, &["body_node", "creating_scope_record_index"]).and_then(|v| v.as_i64())
        };
        let target = s(c, &["target"])
            .and_then(body)
            .and_then(|r| self.f3d_body(r))
            .ok_or("its target body was not built")?;
        let tools: Vec<cadrs_core::ids::PartId> = arr(c, &["tools"])
            .iter()
            .map(|t| body(t).and_then(|r| self.f3d_body(r)))
            .collect::<Option<_>>()
            .ok_or("a tool body was not built")?;
        if tools.is_empty() {
            return Err("it has no tools".into());
        }
        // (into a new component: the result made there, the target left as it was)
        let new_component = st(c, &["destination", "kind"]) == Some("new_component");
        let keep_tools = s(c, &["keep_tools"]).and_then(|b| b.as_bool()) == Some(true);
        let target = if new_component {
            // (a copy of the target combined, the target itself left)
            use cadrs_core::transform::{TransformFeature, TransformType};
            let before: Vec<cadrs_core::ids::PartId> =
                self.s.parts(self.el).iter().map(|p| p.id).collect();
            let copy = TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: vec![target],
                copy: true,
                dx_expr: "0 mm".into(),
                dy_expr: "0 mm".into(),
                dz_expr: "0 mm".into(),
                ..TransformFeature::default()
            };
            self.add(
                f,
                &format!("{name} (copy)"),
                "Transform",
                FeatureKind::Transform(copy),
            )?;
            self.s
                .parts(self.el)
                .iter()
                .map(|p| p.id)
                .find(|p| !before.contains(p))
                .ok_or("the target's copy was not made")?
        } else {
            target
        };
        let x = match st(c, &["operation"]) {
            Some("join") => BooleanFeature {
                op: BooleanKind::Union,
                tools: std::iter::once(target).chain(tools).collect(),
                keep_tools,
                ..BooleanFeature::default()
            },
            Some("cut") => BooleanFeature {
                op: BooleanKind::Subtract,
                targets: vec![target],
                tools,
                keep_tools,
                ..BooleanFeature::default()
            },
            Some("intersect") => BooleanFeature {
                op: BooleanKind::Intersect,
                targets: vec![target],
                tools,
                keep_tools,
                ..BooleanFeature::default()
            },
            o => return Err(format!("a combine {o:?} is not imported yet")),
        };
        let id = self.add(f, name, "Boolean", FeatureKind::Boolean(x))?;
        Ok(self.outcome(id, None))
    }
}

impl Builder<'_> {
    /// A Fusion point or direction (cm, Fusion's axes) in cadrs's model space (mm).
    fn f3d_vec(&self, v: [f64; 3], point: bool) -> Option<[f64; 3]> {
        let k = if point { 10.0 / self.scale } else { 1.0 };
        let j = serde_json::json!({"x": v[0] * k, "y": v[1] * k, "z": v[2] * k});
        if point { self.point(&j) } else { self.dir(&j) }
    }

    /// A construction plane: its transform's origin and x, y axes, as a fixed plane.
    fn f3d_work_plane(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::plane::{PlaneFeature, PlaneType};
        let t = arr(sc, &["work_plane_transform"]);
        let row = |i: usize| -> Option<[f64; 4]> {
            let r = t.get(i)?.as_array()?;
            Some([
                r.first()?.as_f64()?,
                r.get(1)?.as_f64()?,
                r.get(2)?.as_f64()?,
                r.get(3)?.as_f64()?,
            ])
        };
        let (r0, r1, r2) = (
            row(0).ok_or("its transform is not read")?,
            row(1).ok_or("its transform is not read")?,
            row(2).ok_or("its transform is not read")?,
        );
        let origin = self
            .f3d_vec([r0[3], r1[3], r2[3]], true)
            .ok_or("bad origin")?;
        let u = self
            .f3d_vec([r0[0], r1[0], r2[0]], false)
            .ok_or("bad axis")?;
        let v = self
            .f3d_vec([r0[1], r1[1], r2[1]], false)
            .ok_or("bad axis")?;
        let id = self.add(
            f,
            name,
            "Plane",
            FeatureKind::Plane(PlaneFeature {
                kind: PlaneType::Fixed,
                fixed: Some(cadrs_sketch::PlaneFrame { origin, u, v }),
                ..PlaneFeature::default()
            }),
        )?;
        Ok(self.outcome(id, None))
    }

    /// A rectangular pattern cadmpeg didn't type: each direction's displacement (its length
    /// the spacing), the counts; the seed the only body there is.
    fn f3d_rect_pattern(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::document::DirectionRef;
        use cadrs_core::pattern::{LinearDirection, PatternFeature, PatternKind, PatternType};
        use cadrs_sketch::PlaneRef;
        let c =
            s(sc, &["rectangular_pattern_construction"]).ok_or("its pattern data is not read")?;
        // (seed kind 2: bodies, the only one there is; 1: features, taken as the last extrude or
        // revolve before it, as Fusion's selection isn't mapped yet)
        let dist = s(c, &["distribution"]).unwrap_or(&Value::Null);
        let features = num(dist, &["seed_kind", "value"]) != Some(2.0);
        let mut partial = None;
        let (parts_seed, feature_seed) = if features {
            let last = self
                .order
                .iter()
                .rev()
                .find(|id| {
                    self.s
                        .doc
                        .element(self.el)
                        .and_then(|e| e.feature(**id))
                        .is_some_and(|x| {
                            matches!(x.kind, FeatureKind::Extrude(_) | FeatureKind::Revolve(_))
                        })
                })
                .copied()
                .ok_or("no feature before it to pattern")?;
            partial = Some("the feature it patterns taken as the last one before it".into());
            (Vec::new(), vec![last])
        } else {
            let parts = self.s.parts(self.el);
            let [seed] = parts.as_slice() else {
                return Err(format!("its seeds are not named ({} bodies)", parts.len()));
            };
            (vec![seed.id], Vec::new())
        };
        let centered = s(dist, &["symmetric", "value"]).and_then(|b| b.as_bool()) == Some(true);
        let dirs = arr(c, &["directions"]);
        let dir_of = |b: &Self, d: &Value| -> Option<(DirectionRef, bool, f64)> {
            let v: Vec<f64> = arr(d, &["displacement"])
                .iter()
                .filter_map(|x| x.as_f64())
                .collect();
            let [x, y, z] = v.as_slice() else { return None };
            let len = (x * x + y * y + z * z).sqrt();
            if len < 1e-12 {
                return None;
            }
            let r = b.f3d_vec([x / len, y / len, z / len], false)?;
            let k = (0..3).find(|&k| r[k].abs() > 1.0 - 1e-9)?;
            let plane = [PlaneRef::Right, PlaneRef::Front, PlaneRef::Top][k];
            let n = plane.frame().normal();
            Some((
                DirectionRef::PlaneNormal(plane),
                crate::dot(n, r) < 0.0,
                len * 10.0,
            ))
        };
        let count = |key: &str| s(c, &[key]).and_then(|v| v.as_u64()).unwrap_or(1) as u32;
        // (the spacing: the extent, cm, between instances, or from the first to the last)
        let total = s(c, &["distribution", "total_extent", "value"]).and_then(|b| b.as_bool())
            == Some(true);
        let spacing = |key: &str, n: u32| {
            num(c, &[key]).map(|e| {
                let e = e * 10.0;
                if total && n > 1 {
                    e / f64::from(n - 1)
                } else {
                    e
                }
            })
        };
        let first = dirs.first().ok_or("its direction is not read")?;
        let (d1, f1, _) = dir_of(self, first).ok_or("its direction is not an axis")?;
        // (one instance along the first, one direction recorded: that direction the second's,
        // its count and extent)
        let along_second = count("u_count") <= 1 && count("v_count") > 1 && dirs.len() == 1;
        let (uc, ue) = if along_second {
            ("v_count", "v_extent")
        } else {
            ("u_count", "u_extent")
        };
        let p1 = spacing(ue, count(uc)).ok_or("its spacing is not read")?;
        let mut x = PatternFeature {
            kind: PatternKind::Linear,
            pattern_type: if features {
                PatternType::Feature
            } else {
                PatternType::Part
            },
            parts: parts_seed,
            features: feature_seed,
            first: LinearDirection {
                direction: Some(d1),
                distance: p1,
                distance_expr: format!("{} mm", fmt_num(p1)),
                count: count(uc),
                flip: f1,
                centered,
                ..LinearDirection::default()
            },
            ..PatternFeature::default()
        };
        if count("v_count") > 1
            && let Some(second) = dirs.get(1)
        {
            let (d2, f2, _) = dir_of(self, second).ok_or("its second direction is not an axis")?;
            let p2 = spacing("v_extent", count("v_count")).ok_or("its spacing is not read")?;
            x.second_on = true;
            x.second = LinearDirection {
                direction: Some(d2),
                distance: p2,
                distance_expr: format!("{} mm", fmt_num(p2)),
                count: count("v_count"),
                flip: f2,
                ..LinearDirection::default()
            };
        }
        let (u_count, v_count) = (x.first.count, if x.second_on { x.second.count } else { 1 });
        let id = self.add(f, name, "Pattern", FeatureKind::Pattern(x.clone()))?;
        // (its suppressed instances: Fusion's numbers for them aren't decoded, so the instances
        // left out that build the saved body, where one set of that many does)
        let suppressed = arr(dist, &["suppressed", "value"]).len();
        if (1..=2).contains(&suppressed)
            && let Some(want) = self.exact
        {
            let cells: Vec<[u32; 2]> = (0..u_count)
                .flat_map(|i| (0..v_count).map(move |j| [i, j]))
                .filter(|c| *c != [0, 0])
                .collect();
            let mut sets: Vec<Vec<[u32; 2]>> = Vec::new();
            // (that many, then (an index Fusion numbers past the grid) fewer)
            for (a, &ca) in cells.iter().enumerate() {
                if suppressed == 2 {
                    for &cb in &cells[a + 1..] {
                        sets.push(vec![ca, cb]);
                    }
                }
            }
            sets.extend(cells.iter().map(|&c| vec![c]));
            let mut found = false;
            for set in sets {
                let mut y = x.clone();
                y.skip_on = true;
                y.skipped = set;
                self.set_kind(id, FeatureKind::Pattern(y));
                if crate::Shape::of(&self.s.parts(self.el)).is_some_and(|g| want.matches(&g)) {
                    found = true;
                    break;
                }
            }
            if found {
                partial = Some("its suppressed instances chosen against the saved body".into());
            } else {
                self.set_kind(id, FeatureKind::Pattern(x));
                partial = Some(format!(
                    "its {suppressed} suppressed instances are not read (no set builds the saved body)"
                ));
            }
        }
        Ok(self.outcome(id, partial))
    }
}

impl Builder<'_> {
    /// A constant fillet: its radius the length parameter it owns; its edges those of the parts
    /// now that the saved body no longer has (Fusion names them by faces of the saved body).
    fn f3d_fillet(&mut self, f: &Value, name: &str) -> Result<Outcome, String> {
        use cadrs_core::applied::FilletFeature;
        let fid = st(f, &["id"]).ok_or("no id")?;
        let r = self
            .owned_lengths(fid)
            .first()
            .copied()
            .ok_or("its radius is not read")?;
        let entities = self.edges_off_saved(r)?;
        let n = entities.len();
        let x = FilletFeature {
            entities,
            size: r,
            size_expr: format!("{} mm", fmt_num(r)),
            tangent_propagation: true,
            ..FilletFeature::default()
        };
        let id = self.add(f, name, "Fillet", FeatureKind::Fillet(x))?;
        Ok(self.outcome(id, Some(format!("its {n} edges found from the saved body"))))
    }

    /// The edges of the bodies there now that lie off the saved body (a blend of `r` takes
    /// them away): what a fillet or chamfer the file names by its own topology rounds.
    pub(crate) fn edges_off_saved(
        &self,
        r: f64,
    ) -> Result<Vec<cadrs_core::applied::EdgeOrFace>, String> {
        use cadrs_core::applied::EdgeOrFace;
        if self.saved_tris.is_empty() {
            return Err("no saved body to find its edges on".into());
        }
        let away = (0.1 * r).max(1e-3);
        let mut entities = Vec::new();
        for part in self.s.parts(self.el) {
            for e in &part.solid.edges {
                if e.points.is_empty() {
                    continue;
                }
                let m = e.midpoint();
                let d = self
                    .saved_tris
                    .iter()
                    .map(|t| crate::point_triangle_distance(m, t))
                    .fold(f64::INFINITY, f64::min);
                if d > away {
                    entities.push(EdgeOrFace::Edge(cadrs_core::document::EdgeRef {
                        part: part.id,
                        edge: e.name,
                        seed: m,
                    }));
                }
            }
        }
        if entities.is_empty() {
            return Err("none of its edges was found off the saved body".into());
        }
        Ok(entities)
    }

    /// The length parameters (mm) feature `fid` owns, in order.
    fn owned_lengths(&self, fid: &str) -> Vec<f64> {
        arr(self.ir, &["design", "parameters"])
            .iter()
            .filter(|p| st(p, &["owner", "value"]) == Some(fid))
            .filter(|p| num(p, &["kind", "value", "length"]) == Some(1.0))
            .filter_map(|p| num(p, &["value", "value"]))
            .map(|v| v * self.scale)
            .collect()
    }
}

impl Builder<'_> {
    /// A circular pattern of features: its axis (inline in the record: an origin axis, else a
    /// construction line drawn along it), its count and angle (the instances spread evenly over
    /// a whole turn); the feature it patterns, and any suppressed instances, chosen against the
    /// saved body (Fusion's numbers for them aren't decoded), else the last extrude or revolve.
    fn f3d_circ_pattern(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::document::{AxisRef, OriginAxis};
        use cadrs_core::pattern::{LinearDirection, PatternFeature, PatternKind, PatternType};
        use cadrs_sketch::{SketchOp, Vec2};
        let c = s(sc, &["circular_pattern_construction"]).ok_or("its pattern data is not read")?;
        let count = s(c, &["count"])
            .and_then(|v| v.as_u64())
            .ok_or("its count is not read")? as u32;
        let angle = num(c, &["angle"])
            .ok_or("its angle is not read")?
            .to_degrees();
        let v3 = |k: &str| -> Option<[f64; 3]> {
            let a: Vec<f64> = arr(c, &["axis", k])
                .iter()
                .filter_map(|x| x.as_f64())
                .collect();
            (a.len() == 3).then(|| [a[0], a[1], a[2]])
        };
        let (o, d) = (
            v3("origin").ok_or("its axis is not read")?,
            v3("direction").ok_or("its axis is not read")?,
        );
        let (o, d) = (
            self.f3d_vec(o, true).ok_or("bad axis")?,
            self.f3d_vec(d, false).ok_or("bad axis")?,
        );
        let on_origin = o.iter().all(|x| x.abs() < 1e-9);
        let k = (0..3).find(|&k| d[k].abs() > 1.0 - 1e-9);
        let axis = match (on_origin, k) {
            (true, Some(0)) if d[0] > 0.0 => AxisRef::Origin(OriginAxis::X),
            (true, Some(1)) if d[1] > 0.0 => AxisRef::Origin(OriginAxis::Y),
            (true, Some(2)) if d[2] > 0.0 => AxisRef::Origin(OriginAxis::Z),
            _ => {
                // a plane through the axis, the axis its x
                let t = if d[2].abs() < 0.9 {
                    [0.0, 0.0, 1.0]
                } else {
                    [1.0, 0.0, 0.0]
                };
                let y = crate::cross(t, d);
                let n = crate::dot(y, y).sqrt();
                let y = [y[0] / n, y[1] / n, y[2] / n];
                let frame = crate::Frame { origin: o, x: d, y };
                let sk_name = format!("{name} axis");
                let plane = self.plane_for(&frame, &sk_name)?;
                let sketch = cadrs_core::ids::FeatureId::new();
                crate::run(
                    self.s,
                    &cadrs_core::commands::AddSketch {
                        element: self.el,
                        feature: sketch,
                        plane: Some(plane),
                    },
                )?;
                self.rename(sketch, &sk_name);
                let pf = plane.frame();
                let to2 = |p: [f64; 3]| {
                    let w = crate::sub(p, pf.origin);
                    Vec2::new(crate::dot(w, pf.u), crate::dot(w, pf.v))
                };
                let b = [o[0] + d[0] * 10.0, o[1] + d[1] * 10.0, o[2] + d[2] * 10.0];
                let curve = self
                    .add_curve(
                        sketch,
                        SketchOp::AddPolyline {
                            points: vec![to2(o), to2(b)],
                            closed: false,
                            construction: true,
                            label: "Add line",
                        },
                    )?
                    .ok_or("its axis line was not drawn")?;
                AxisRef::SketchCurve { sketch, curve }
            }
        };
        let solids: Vec<cadrs_core::ids::FeatureId> = self
            .order
            .iter()
            .rev()
            .filter(|f| {
                self.s
                    .doc
                    .element(self.el)
                    .and_then(|e| e.feature(**f))
                    .is_some_and(|y| {
                        matches!(y.kind, FeatureKind::Extrude(_) | FeatureKind::Revolve(_))
                    })
            })
            .copied()
            .collect();
        let seed = *solids.first().ok_or("no feature before it to pattern")?;
        let symmetric = s(c, &["symmetric", "value"]).and_then(|b| b.as_bool()) == Some(true);
        let full = (angle - 360.0).abs() < 1e-6;
        let x = PatternFeature {
            kind: PatternKind::Circular,
            pattern_type: PatternType::Feature,
            features: vec![seed],
            axis: Some(axis),
            angle,
            angle_expr: format!("{} deg", fmt_num(angle)),
            equal_spacing: full,
            first: LinearDirection {
                count,
                centered: symmetric,
                ..LinearDirection::default()
            },
            ..PatternFeature::default()
        };
        let id = self.add(f, name, "Pattern", FeatureKind::Pattern(x.clone()))?;
        let mut partial =
            Some("the feature it patterns taken as the last one before it".to_string());
        if let Some(want) = self.exact {
            let suppressed = arr(c, &["suppressed", "value"]).len();
            let skips: Vec<Vec<[u32; 2]>> = match suppressed {
                0 => vec![Vec::new()],
                1 => (1..count).map(|i| vec![[i, 0]]).collect(),
                2 => (1..count)
                    .flat_map(|i| (i + 1..count).map(move |j| vec![[i, 0], [j, 0]]))
                    .collect(),
                _ => Vec::new(),
            };
            let mut found = false;
            'seeds: for &sd in &solids {
                for set in &skips {
                    let mut y = x.clone();
                    y.features = vec![sd];
                    y.skip_on = !set.is_empty();
                    y.skipped = set.clone();
                    self.set_kind(id, FeatureKind::Pattern(y));
                    if crate::Shape::of(&self.s.parts(self.el)).is_some_and(|g| want.matches(&g)) {
                        found = true;
                        break 'seeds;
                    }
                }
            }
            if found {
                partial = Some("the feature it patterns and its suppressed instances chosen against the saved body".into());
            } else {
                self.set_kind(id, FeatureKind::Pattern(x));
            }
        }
        Ok(self.outcome(id, partial))
    }
}

impl Builder<'_> {
    /// A mirror of bodies about its plane (origin and normal in the record; a plane through the
    /// origin along an axis as that default plane, else a fixed plane), each body there now
    /// mirrored as a new one (its seeds are named natively).
    fn f3d_mirror(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::pattern::{MirrorFeature, MirrorPlane, PatternType};
        let m = s(sc, &["mirror_construction"]).ok_or("its mirror data is not read")?;
        let n = self
            .dir(s(m, &["plane_normal"]).ok_or("its plane is not read")?)
            .ok_or("bad plane")?;
        let o = s(m, &["plane_origin"])
            .and_then(|p| {
                let k = 10.0 / self.scale;
                let j = serde_json::json!({"x": num(p, &["x"])? * k, "y": num(p, &["y"])? * k, "z": num(p, &["z"])? * k});
                self.point(&j)
            })
            .ok_or("its plane is not read")?;
        let t = if n[2].abs() < 0.9 {
            [0.0, 0.0, 1.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        let u = crate::cross(t, n);
        let l = crate::dot(u, u).sqrt();
        let u = [u[0] / l, u[1] / l, u[2] / l];
        let v = crate::cross(n, u);
        let plane = self.plane_for(
            &crate::Frame {
                origin: o,
                x: u,
                y: v,
            },
            &format!("{name} plane"),
        )?;
        let parts: Vec<cadrs_core::ids::PartId> =
            self.s.parts(self.el).iter().map(|p| p.id).collect();
        if parts.is_empty() {
            return Err("no body to mirror".into());
        }
        let x = MirrorFeature {
            mirror_type: PatternType::Part,
            parts,
            plane: Some(MirrorPlane::Plane(plane)),
            op: cadrs_core::document::BooleanOp::New,
            ..MirrorFeature::default()
        };
        let id = self.add(f, name, "Mirror", FeatureKind::Mirror(x))?;
        Ok(self.outcome(
            id,
            Some("the bodies it mirrors taken as every body there".into()),
        ))
    }

    /// A body removed (Fusion names it only as "Body1" and the like): the body whose removal
    /// builds the saved body, else none.
    fn f3d_remove_body(&mut self, f: &Value, name: &str) -> Result<Outcome, String> {
        use cadrs_core::document::DeletePartFeature;
        let want = self
            .exact
            .ok_or("no saved body to choose the body it removes by")?;
        let parts: Vec<cadrs_core::ids::PartId> =
            self.s.parts(self.el).iter().map(|p| p.id).collect();
        let first = *parts.first().ok_or("no body to remove")?;
        let id = self.add(
            f,
            name,
            "Delete part",
            FeatureKind::DeletePart(DeletePartFeature { parts: vec![first] }),
        )?;
        for p in &parts {
            self.set_kind(
                id,
                FeatureKind::DeletePart(DeletePartFeature { parts: vec![*p] }),
            );
            if crate::Shape::of(&self.s.parts(self.el)).is_some_and(|g| want.matches(&g)) {
                return Ok(self.outcome(
                    id,
                    Some("the body it removes chosen against the saved body".into()),
                ));
            }
        }
        self.set_kind(
            id,
            FeatureKind::DeletePart(DeletePartFeature { parts: vec![first] }),
        );
        Ok(self.outcome(
            id,
            Some("the body it removes is not named: the first taken".into()),
        ))
    }
}

impl Builder<'_> {
    /// A revolve: the latest sketch before it (the record names no profile), its angles (one
    /// side, or symmetric), solid or surface; its axis (not in the record) the one of the
    /// model's axes or the sketch's lines that builds the saved body, else the model's Z.
    fn f3d_revolve(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::document::{AxisRef, BodyType, OriginAxis, RevolveFeature, RevolveType};
        let c = s(sc, &["path_feature_construction"]).ok_or("its revolve data is not read")?;
        let sketch = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| {
                e.features()
                    .iter()
                    .rev()
                    .find(|y| y.sketch().is_some())
                    .map(|y| y.id)
            })
            .ok_or("no sketch before it")?;
        let a1 = num(c, &["angle"])
            .ok_or("its angle is not read")?
            .to_degrees();
        let second = s(c, &["second_side"]);
        let symmetric = second
            .and_then(|x| s(x, &["symmetric"]))
            .and_then(|b| b.as_bool())
            == Some(true);
        let a2 = second.and_then(|x| num(x, &["angle"])).map(f64::to_degrees);
        let (kind, angle) = if symmetric {
            (RevolveType::Symmetric, a1 + a2.unwrap_or(a1))
        } else if (a1.abs() - 360.0).abs() < 1e-6 {
            (RevolveType::Full, 360.0)
        } else {
            (RevolveType::Blind, a1.abs())
        };
        let op = match st(c, &["operation"]) {
            Some("join") => BooleanOp::Add,
            Some("cut") => BooleanOp::Remove,
            Some("intersect") => BooleanOp::Intersect,
            _ => BooleanOp::New,
        };
        let solid = s(c, &["solid"]).and_then(|b| b.as_bool()) != Some(false);
        let mut axes = vec![
            AxisRef::Origin(OriginAxis::Z),
            AxisRef::Origin(OriginAxis::X),
            AxisRef::Origin(OriginAxis::Y),
        ];
        if let Some(g) = self.geometry(sketch) {
            for (id, cv) in &g.curves {
                if matches!(cv.kind, cadrs_sketch::CurveKind::Line { .. }) {
                    axes.push(AxisRef::SketchCurve { sketch, curve: id });
                }
            }
        }
        let x = RevolveFeature {
            sketches: vec![sketch],
            body: if solid {
                BodyType::Solid
            } else {
                BodyType::Surface
            },
            op,
            axis: Some(axes[0]),
            kind,
            angle,
            angle_expr: format!("{} deg", fmt_num(angle)),
            ..RevolveFeature::default()
        };
        let id = self.add(f, name, "Revolve", FeatureKind::Revolve(x.clone()))?;
        if let Some(want) = self.exact {
            for axis in &axes {
                for flip in [false, true] {
                    let mut y = x.clone();
                    y.axis = Some(*axis);
                    y.flip = flip;
                    self.set_kind(id, FeatureKind::Revolve(y));
                    if self.error(id).is_none()
                        && crate::Shape::of(&self.s.parts(self.el))
                            .is_some_and(|g| want.matches(&g))
                    {
                        return Ok(
                            self.outcome(id, Some("its axis chosen against the saved body".into()))
                        );
                    }
                }
            }
            // (none builds it, other features to come: the axis whose result lies within the
            // saved body's extent, the most of its area without passing it)
            let mut best: Option<(f64, AxisRef, bool)> = None;
            for axis in &axes {
                for flip in [false, true] {
                    let mut y = x.clone();
                    y.axis = Some(*axis);
                    y.flip = flip;
                    self.set_kind(id, FeatureKind::Revolve(y));
                    if self.error(id).is_some() {
                        continue;
                    }
                    let Some(g) = crate::Shape::of(&self.s.parts(self.el)) else {
                        continue;
                    };
                    let inside = (0..3).all(|k| {
                        g.bbox[k] >= want.bbox[k] - 0.05 && g.bbox[k + 3] <= want.bbox[k + 3] + 0.05
                    });
                    if inside
                        && g.area <= want.area * 1.001
                        && best.as_ref().is_none_or(|b| g.area > b.0)
                    {
                        best = Some((g.area, *axis, flip));
                    }
                }
            }
            if let Some((_, axis, flip)) = best {
                let mut y = x;
                y.axis = Some(axis);
                y.flip = flip;
                self.set_kind(id, FeatureKind::Revolve(y));
                return Ok(self.outcome(
                    id,
                    Some("its axis the one whose result fits within the saved body".into()),
                ));
            }
            self.set_kind(id, FeatureKind::Revolve(x));
        }
        Ok(self.outcome(
            id,
            Some("its axis is not in the record: the model's Z taken".into()),
        ))
    }
}

impl Builder<'_> {
    /// A loft through its sections (the record numbers them, not mapped yet: the latest that
    /// many sketches, in order), no rails; solid or surface (not read) the one that builds the
    /// saved body, else solid.
    fn f3d_loft(&mut self, f: &Value, name: &str, sc: &Value) -> Result<Outcome, String> {
        use cadrs_core::advanced::{LoftFeature, LoftProfile};
        use cadrs_core::document::BodyType;
        let c = s(sc, &["path_feature_construction"]).ok_or("its loft data is not read")?;
        if !arr(c, &["rail_groups"]).is_empty() {
            return Err("its rails are not imported yet".into());
        }
        let n = arr(c, &["section_records"]).len();
        if n < 2 {
            return Err("its sections are not read".into());
        }
        let sketches: Vec<cadrs_core::ids::FeatureId> = self
            .s
            .doc
            .element(self.el)
            .map(|e| {
                e.features()
                    .iter()
                    .filter(|y| y.sketch().is_some())
                    .map(|y| y.id)
                    .collect()
            })
            .unwrap_or_default();
        if sketches.len() < n {
            return Err("fewer sketches before it than its sections".into());
        }
        let op = match st(c, &["operation"]) {
            Some("join") => BooleanOp::Add,
            Some("cut") => BooleanOp::Remove,
            Some("intersect") => BooleanOp::Intersect,
            _ => BooleanOp::New,
        };
        let x = LoftFeature {
            profiles: sketches[sketches.len() - n..]
                .iter()
                .map(|&k| LoftProfile::Sketch(k))
                .collect(),
            op,
            ..LoftFeature::default()
        };
        let id = self.add(f, name, "Loft", FeatureKind::Loft(x.clone()))?;
        if let Some(want) = self.exact {
            for body in [BodyType::Solid, BodyType::Surface] {
                let mut y = x.clone();
                y.body = body;
                self.set_kind(id, FeatureKind::Loft(y));
                if self.error(id).is_none()
                    && crate::Shape::of(&self.s.parts(self.el)).is_some_and(|g| want.matches(&g))
                {
                    return Ok(self.outcome(id, Some("its sections the latest sketches; solid or surface chosen against the saved body".into())));
                }
            }
            self.set_kind(id, FeatureKind::Loft(x));
        }
        Ok(self.outcome(id, Some("its sections taken as the latest sketches".into())))
    }
}

impl Builder<'_> {
    /// Meshes converted into solids: an exact copy of each body tessellated (the converted
    /// mesh's faces are its triangles; the copy is the more accurate).
    fn f3d_mesh_copy(&mut self, f: &Value, name: &str) -> Result<Outcome, String> {
        use cadrs_core::transform::{TransformFeature, TransformType};
        let parts = std::mem::take(&mut self.meshed);
        if parts.is_empty() {
            return Err("no mesh to convert".into());
        }
        let x = TransformFeature {
            transform_type: TransformType::TranslateXyz,
            parts,
            copy: true,
            dx_expr: "0 mm".into(),
            dy_expr: "0 mm".into(),
            dz_expr: "0 mm".into(),
            ..TransformFeature::default()
        };
        let id = self.add(f, name, "Transform", FeatureKind::Transform(x))?;
        Ok(self.outcome(
            id,
            Some("each mesh made as an exact copy of its body".into()),
        ))
    }
}

impl Builder<'_> {
    /// Extrude `id` (`x`) of `set` of `regs` instead: whether it builds `want`, and what it
    /// builds.
    fn f3d_try_regions(
        &mut self,
        id: cadrs_core::ids::FeatureId,
        x: &ExtrudeFeature,
        sketch: cadrs_core::ids::FeatureId,
        regs: &[cadrs_sketch::region::Region],
        set: &[usize],
        want: &crate::Shape,
    ) -> (bool, Option<crate::Shape>) {
        let mut y = x.clone();
        y.sketches.clear();
        y.regions = set
            .iter()
            .map(|&i| cadrs_core::document::RegionRef::new(sketch, &regs[i]))
            .collect();
        self.set_kind(id, FeatureKind::Extrude(y));
        if self.error(id).is_some() {
            return (false, None);
        }
        let g = crate::Shape::of(&self.s.parts(self.el));
        (g.is_some_and(|g| want.matches(&g)), g)
    }
}
