//! Onshape's Thicken, Helix, Fill and Sweep features (`reference/onshape/surfacing.md`) onto
//! cadrs's. A child of `features`, so it shares its parameter helpers.

use cadrs_core::advanced::{
    PathRef, ProfileControl, SweepFeature, SweepScale, SweepTwist, TwistType,
};
use cadrs_core::command::CommandError;
use cadrs_core::document::{BodyType, BooleanOp, FaceRef, FeatureKind, ThinWall};
use cadrs_core::surfacing::{
    Continuity, FillEdge, FillFeature, HelixFeature, HelixPath, HelixType, ThickenFeature,
};
use cadrs_sketch::units::Quantity;
use serde_json::Value;

use super::op_of;
use crate::import::{PartStudio, Var, eval_expr};
use crate::query::Value as Q;
use crate::refs::{self, Pick, op_feature};
use crate::report::FeatureReport;
use crate::sketch::param;
use std::collections::HashMap;

impl PartStudio<'_> {
    /// Onshape's Face blend: a rolling ball between faces of surfaces, the walls trimmed to it.
    pub(crate) fn face_blend(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let mut sides: [Vec<cadrs_core::document::FaceRef>; 2] = [Vec::new(), Vec::new()];
        for (k, key) in ["side1", "side2"].into_iter().enumerate() {
            for p in refs::picks(param(f, key)) {
                let Pick::Query(q) = p else {
                    lost += 1;
                    continue;
                };
                let found = self.faces_of(&q);
                if found.is_empty() {
                    lost += 1;
                }
                for face in found {
                    if !sides[k].contains(&face) {
                        sides[k].push(face);
                    }
                }
            }
        }
        let [side1, side2] = sides;
        if side1.is_empty() || side2.is_empty() {
            return Err(CommandError::Invalid(
                "its faces could not be translated".into(),
            ));
        }
        if Self::text(f, "crossSection") != "ROLLING_BALL" {
            fr.notes.push(format!(
                "cross section {} imported as a rolling ball",
                Self::text(f, "crossSection")
            ));
        }
        if Self::text(f, "crossSectionShape") != "CIRCULAR" {
            fr.notes
                .push("cross section shape imported as circular".into());
        }
        if Self::text(f, "trim") != "WALLS" {
            fr.notes.push("trimmed to the walls".into());
        }
        let mut x = cadrs_core::surfacing::FaceBlendFeature {
            side1,
            side2,
            ..Default::default()
        };
        x.control = if Self::text(f, "blendControlType") == "WIDTH" {
            cadrs_core::surfacing::BlendControl::Width
        } else {
            cadrs_core::surfacing::BlendControl::Radius
        };
        (x.radius, x.radius_expr) = self.length_or(f, "radius", 5.0);
        (x.width, x.width_expr) = self.length_or(f, "width", 10.0);
        Self::lost_note(fr, lost, "face selections");
        self.add(f, fid, "Face blend", FeatureKind::FaceBlend(x), fr)
    }

    /// Onshape's Delete face: the faces taken away, their neighbours healed over the gap (a
    /// solid) or the hole left open (a surface).
    pub(crate) fn delete_face(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "deleteFaces")) {
            match p {
                Pick::Query(q) => {
                    let found = self.faces_of(&q);
                    if found.is_empty() {
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                            eprintln!("LOST {} | {}", f["name"], self.describe(&q));
                        }
                        lost += 1;
                    }
                    for face in found {
                        if !faces.contains(&face) {
                            faces.push(face);
                        }
                    }
                }
                _ => lost += 1,
            }
        }
        if faces.is_empty() {
            return Err(CommandError::Invalid(
                "its faces could not be translated".into(),
            ));
        }
        match Self::text(f, "healType").as_str() {
            // Leave open: the heal of a surface (a solid's faces are always healed).
            "" | "HEAL" | "VOID" => {}
            other => fr.notes.push(format!("heal type {other} not imported")),
        }
        Self::lost_note(fr, lost, "face selections");
        let x = cadrs_core::direct_edit::DirectEditFeature {
            kind: cadrs_core::direct_edit::DirectEditKind::DeleteFace,
            faces,
            ..Default::default()
        };
        self.add(f, fid, "Delete face", FeatureKind::DirectEdit(x), fr)
    }

    /// Onshape's Move face, Offset type: faces moved along their normals (the other types,
    /// Translate and Rotate, have no cadrs equivalent yet).
    pub(crate) fn move_face(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        match Self::text(f, "moveFaceType").as_str() {
            "OFFSET" => {}
            other => {
                return Err(CommandError::Invalid(format!(
                    "move face type {other} not imported yet"
                )));
            }
        }
        if Self::text(f, "limitType") != "BLIND" {
            fr.notes.push("its Up to limit is not imported".into());
        }
        let mut lost = 0;
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "moveFaces")) {
            match p {
                Pick::Query(q) => {
                    let found = self.faces_of(&q);
                    if found.is_empty() {
                        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                            eprintln!("LOST {} | {}", f["name"], self.describe(&q));
                        }
                        lost += 1;
                    }
                    for face in found {
                        if !faces.contains(&face) {
                            faces.push(face);
                        }
                    }
                }
                _ => lost += 1,
            }
        }
        if faces.is_empty() {
            return Err(CommandError::Invalid(
                "its faces could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "face selections");
        let (mut distance, mut distance_expr) =
            self.quantity(f, "offsetDistance", Quantity::Length)?;
        if Self::flag(f, "oppositeDirection") {
            distance = -distance;
            distance_expr = format!("-({distance_expr})");
        }
        let x = cadrs_core::direct_edit::DirectEditFeature {
            kind: cadrs_core::direct_edit::DirectEditKind::MoveFace,
            faces,
            distance,
            distance_expr,
        };
        self.add(f, fid, "Move face", FeatureKind::DirectEdit(x), fr)
    }

    /// Onshape's Projected curve, Curve to face type: curves projected onto faces along a
    /// direction (a curve feature, as a Helix).
    pub(crate) fn project_curves(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if Self::text(f, "curveProjectionType") != "CURVE_TO_FACE" {
            return Err(CommandError::Invalid(
                "projected curves of two sketches are not imported yet".into(),
            ));
        }
        let mut lost = 0;
        let curves = self.curve_refs(refs::picks(param(f, "dropTools")), &mut lost);
        if curves.is_empty() {
            return Err(CommandError::Invalid(
                "its curves could not be translated".into(),
            ));
        }
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "targets")) {
            match p {
                Pick::Query(q) => {
                    let found = self.faces_of(&q);
                    if found.is_empty() {
                        lost += 1;
                    }
                    for face in found {
                        if !faces.contains(&face) {
                            faces.push(face);
                        }
                    }
                }
                _ => lost += 1,
            }
        }
        if faces.is_empty() {
            return Err(CommandError::Invalid(
                "its faces could not be translated".into(),
            ));
        }
        let direction = if Self::text(f, "projectionType") == "DIRECTION" {
            Some(self.direction_param(f, "directionQuery").ok_or_else(|| {
                CommandError::Invalid("its direction could not be translated".into())
            })?)
        } else {
            None
        };
        Self::lost_note(fr, lost, "selections");
        let x = cadrs_core::surfacing::ProjectCurveFeature {
            curves,
            faces,
            direction,
            flip: Self::flag(f, "oppositeDirection"),
        };
        self.add(f, fid, "Projected curve", FeatureKind::ProjectCurve(x), fr)
    }

    /// A length, or `None` (with a note) when it can't be evaluated.
    fn length_or(&self, f: &Value, id: &str, fallback: f64) -> (f64, String) {
        self.quantity(f, id, Quantity::Length)
            .unwrap_or((fallback, format!("{fallback} mm")))
    }

    // -----------------------------------------------------------------------------------------
    // Thicken

    pub(crate) fn thicken(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = ThickenFeature {
            op: op_of(&Self::text(f, "operationType")),
            ..Default::default()
        };
        let mut lost = 0;
        let parts = self.parts();
        let same = |a: &[FaceRef], b: &[FaceRef]| {
            a.len() == b.len() && a.iter().all(|f| b.iter().any(|g| g.face == f.face))
        };
        // What each pick that matches several faces matches.
        let ambiguous: Vec<Vec<FaceRef>> = {
            let model = self.model(&parts);
            refs::picks(param(f, "entities"))
                .iter()
                .filter_map(|p| match p {
                    Pick::Query(q) if q.get("entityType").and_then(Q::as_str) == Some("FACE") => {
                        Some(model.faces(q))
                    }
                    _ => None,
                })
                .filter(|fs| fs.len() > 1)
                .collect()
        };
        for p in refs::picks(param(f, "entities")) {
            match p {
                Pick::WholeSketch(s, _) => match self.features.get(&s) {
                    Some(id) => x.sketches.push(*id),
                    None => lost += 1,
                },
                Pick::Query(q) => {
                    if q.get("entityType").and_then(Q::as_str) == Some("BODY") {
                        continue;
                    }
                    let rs = self.region_of(&q);
                    if !rs.is_empty() {
                        x.regions.extend(rs);
                        continue;
                    }
                    let model = self.model(&parts);
                    // Picks cadrs can't tell apart (the faces of one fillet, each named by
                    // the edge it rounded): as many picks as the faces they all match are
                    // those faces, one each.
                    let all = model.faces(&q);
                    if all.len() > 1
                        && ambiguous.iter().filter(|a| same(a, &all)).count() >= all.len()
                    {
                        for face in all {
                            if !x.faces.iter().any(|g| g.face == face.face) {
                                x.faces.push(face);
                            }
                        }
                        continue;
                    }
                    match model.face(&q) {
                        Some(face) if !x.faces.iter().any(|g| g.face == face.face) => {
                            x.faces.push(face)
                        }
                        Some(_) => {}
                        None => {
                            lost += 1;
                            if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                                eprintln!("LOSTFACE {} | {}", f["name"], self.describe(&q));
                            }
                        }
                    }
                }
                Pick::Opaque(_) => lost += 1,
            }
        }
        // Whole surface bodies.
        let has_bodies = refs::picks(param(f, "entities")).iter().any(|p| matches!(p, Pick::Query(q) if q.get("entityType").and_then(Q::as_str) == Some("BODY")));
        if has_bodies {
            let mut body_lost = 0;
            let ids = self.parts_param_where(f, "entities", "BODY", &mut body_lost);
            x.parts.extend(ids);
            lost += body_lost;
        }
        if x.is_empty() {
            return Err(CommandError::Invalid(format!(
                "none of its {} selections could be translated",
                refs::picks(param(f, "entities")).len()
            )));
        }
        Self::lost_note(fr, lost, "selections");
        x.mid_plane = Self::flag(f, "midplane");
        if x.mid_plane {
            (x.thickness1, x.thickness1_expr) = self.length_or(f, "thickness", 5.0);
            x.thickness2 = 0.0;
            x.thickness2_expr = "0 mm".into();
        } else {
            (x.thickness1, x.thickness1_expr) = self.length_or(f, "thickness1", 5.0);
            (x.thickness2, x.thickness2_expr) = self.length_or(f, "thickness2", 0.0);
        }
        // An extruded curve's side faces the curve's direction crossed with the extrude's in
        // Onshape, and the other way in cadrs (a surface joined to one, a fill or a fillet,
        // faces as it does): the same thickness lies on the other side, so the arrow is the
        // other one.
        let feats = self
            .s
            .doc
            .element(self.el)
            .map(|e| e.features().to_vec())
            .unwrap_or_default();
        let extruded_surface = |op: cadrs_core::FeatureId| {
            feats.iter().any(|g| {
                g.id == op
                    && matches!(&g.kind, FeatureKind::Extrude(e) if e.body == BodyType::Surface)
            })
        };
        let other_way = x.parts.iter().any(|p| extruded_surface(p.feature))
            || x.faces.iter().any(|g| {
                matches!(g.face.origin, cadrs_kernel::naming::FaceOrigin::Side { .. })
                    && extruded_surface(cadrs_core::FeatureId(g.face.op))
            });
        x.flip = Self::flag(f, "oppositeDirection") != other_way;
        x.keep_tools = Self::flag(f, "keepTools");
        if x.op != BooleanOp::New {
            let mut l = 0;
            x.merge_scope = self.parts_param(f, "booleanScope", &mut l);
            x.merge_all = Self::flag(f, "defaultScope");
        }
        self.add(f, fid, "Thicken", FeatureKind::Thicken(x), fr)?;
        self.debug_parts(f);
        Ok(())
    }

    /// Onshape's Enclose: the solid its surfaces close. cadrs encloses whole surfaces that close
    /// a volume by themselves; a plane or a face of a part as one of the walls is not taken.
    pub(crate) fn enclose(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let picks = refs::picks(param(f, "entities"));
        let bodies = picks
            .iter()
            .filter(|p| {
                matches!(p, Pick::Query(q) if q.get("entityType").and_then(Q::as_str) == Some("BODY"))
            })
            .count();
        let mut lost = 0;
        let parts = self.parts_param_where(f, "entities", "BODY", &mut lost);
        // The faces picked one by one: the whole surface each is of, when it is a surface's.
        let mut x = cadrs_core::surfacing::EncloseFeature {
            parts,
            op: op_of(&Self::text(f, "operationType")),
            keep_tools: Self::flag(f, "keepTools"),
            ..Default::default()
        };
        let mut walls = 0;
        let all = self.parts();
        for p in &picks {
            let Pick::Query(q) = p else {
                walls += 1;
                continue;
            };
            if q.get("entityType").and_then(Q::as_str) == Some("BODY") {
                continue;
            }
            match self.model(&all).face(q) {
                Some(face)
                    if all
                        .iter()
                        .any(|p| p.id == face.part && p.kind == cadrs_core::PartKind::Surface) =>
                {
                    if !x.parts.contains(&face.part) {
                        x.parts.push(face.part);
                    }
                }
                _ => walls += 1,
            }
        }
        if x.parts.is_empty() {
            return Err(CommandError::Invalid(format!(
                "none of its {} selections is a surface cadrs can enclose with",
                picks.len()
            )));
        }
        Self::lost_note(fr, lost.min(bodies), "surfaces");
        if walls > 0 {
            fr.notes.push(format!(
                "{walls} plane(s) or part face(s) among its walls not imported (cadrs encloses \
                 with surfaces)"
            ));
        }
        if x.op != BooleanOp::New {
            let mut l = 0;
            x.merge_scope = self.parts_param(f, "booleanScope", &mut l);
            x.merge_all = Self::flag(f, "defaultScope");
        }
        self.add(f, fid, "Enclose", FeatureKind::Enclose(x), fr)?;
        self.debug_parts(f);
        Ok(())
    }

    /// The parts a parameter's picks of `entity_type` name.
    fn parts_param_where(
        &mut self,
        f: &Value,
        id: &str,
        entity_type: &str,
        lost: &mut usize,
    ) -> Vec<cadrs_core::ids::PartId> {
        let mut only = f.clone();
        if let Some(params) = only["parameters"].as_array_mut()
            && let Some(p) = params
                .iter_mut()
                .find(|p| p["parameterId"].as_str() == Some(id))
            && let Some(qs) = p["queries"].as_array_mut()
        {
            qs.retain(|q| {
                let s = q["queryString"].as_str().unwrap_or_default();
                crate::query::decode(s)
                    .ok()
                    .flatten()
                    .is_some_and(|v| v.get("entityType").and_then(Q::as_str) == Some(entity_type))
            });
        }
        self.parts_param(&only, id, lost)
    }

    // -----------------------------------------------------------------------------------------
    // Helix

    pub(crate) fn helix(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = HelixFeature::default();
        match Self::text(f, "axisType").as_str() {
            "SURFACE" | "" => {
                x.helix_type = HelixType::CylinderCone;
                let parts = self.parts();
                let q = refs::picks(param(f, "entities"))
                    .into_iter()
                    .find_map(|p| match p {
                        Pick::Query(q) => Some(q),
                        _ => None,
                    });
                x.face = q.and_then(|q| self.model(&parts).face(&q));
                if x.face.is_none() {
                    return Err(CommandError::Invalid(
                        "its face could not be translated".into(),
                    ));
                }
            }
            "AXIS" => {
                x.helix_type = HelixType::Axis;
                x.axis = self.axis_param(f, "axis");
                (x.radius, x.radius_expr) = self.length_or(f, "startRadius", 25.0);
                if x.axis.is_none() {
                    return Err(CommandError::Invalid(
                        "its axis could not be translated".into(),
                    ));
                }
            }
            other => {
                x.helix_type = HelixType::Circle;
                x.axis = self.axis_param(f, "edge");
                if x.axis.is_none() {
                    return Err(CommandError::Invalid(format!(
                        "its {} could not be translated",
                        other.to_lowercase()
                    )));
                }
            }
        }
        x.path = match Self::text(f, "pathType").as_str() {
            "PITCH" => HelixPath::Pitch,
            "TURNS_PITCH" => HelixPath::TurnsAndPitch,
            _ => HelixPath::Turns,
        };
        let e = Self::expr(f, "revolutions");
        x.revolutions = crate::import::eval_expr(&e, Quantity::Count, &self.vars).unwrap_or(4.0);
        x.revolutions_expr = format!("{}", x.revolutions);
        (x.pitch, x.pitch_expr) = self.length_or(f, "helicalPitch", 25.0);
        (x.height, x.height_expr) = self.length_or(f, "height", 25.0);
        if Self::text(f, "startType") == "START_POINT" {
            fr.notes
                .push("start point not imported: start angle 0".into());
        } else if let Ok((a, ae)) = self.quantity(f, "startAngle", Quantity::Angle) {
            x.start_angle = a;
            x.start_angle_expr = ae;
        }
        if Self::text(f, "endType") == "END_POINT" {
            fr.notes
                .push("end point not imported: the face's height".into());
        }
        if Self::flag(f, "endRadToggle") {
            fr.notes.push("end radius not imported".into());
        }
        x.clockwise = Self::text(f, "handedness") != "CCW";
        x.flip = Self::flag(f, "oppositeDirection");
        let id = self.feature_id(fid);
        self.add(f, fid, "Helix", FeatureKind::Helix(x), fr)?;
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            let b = cadrs_core::rebuild::build(
                self.s
                    .doc
                    .element(self.el)
                    .map(|e| e.features())
                    .unwrap_or(&[]),
            );
            eprintln!("HELIX {} {:?}", f["name"], b.curves.get(&id));
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Fill

    pub(crate) fn fill(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = FillFeature {
            add: Self::text(f, "surfaceOperationType") == "ADD",
            ..Default::default()
        };
        let items: Vec<Value> = param(f, "edges")
            .and_then(|p| p["items"].as_array())
            .cloned()
            .unwrap_or_default();
        let mut lost = 0;
        let mut total = 0;
        let parts = self.parts();
        for item in &items {
            let continuity = match param(item, "continuity").and_then(|p| p["value"].as_str()) {
                Some("G1") => Continuity::Tangency,
                Some("G2") => Continuity::Curvature,
                _ => Continuity::Position,
            };
            for p in refs::picks(param(item, "entities")) {
                total += 1;
                let Pick::Query(q) = p else {
                    lost += 1;
                    continue;
                };
                if let Some((sketch, curve)) = self.sketch_curve(&q) {
                    x.edges.push(FillEdge::SketchCurve { sketch, curve });
                    x.continuity.push(continuity);
                    continue;
                }
                // The loop a sweep's free profile vertex traces: the surface's open boundary
                // through where the vertex is.
                let traced = self
                    .swept_vertex_point(&q)
                    .map(|(op, at)| self.model(&parts).boundary_loop_through(op, at))
                    .unwrap_or_default();
                if !traced.is_empty() {
                    for e in traced {
                        if !x
                            .edges
                            .iter()
                            .any(|g| matches!(g, FillEdge::Edge(h) if h.edge == e.edge))
                        {
                            x.edges.push(FillEdge::Edge(e));
                            x.continuity.push(continuity);
                        }
                    }
                    continue;
                }
                let mut found = self.model(&parts).edges(&q);
                if found.len() > 1 {
                    found = self.surface_cap_edges(&q, &parts, found);
                }
                if found.is_empty() {
                    lost += 1;
                }
                for e in found {
                    if !x
                        .edges
                        .iter()
                        .any(|g| matches!(g, FillEdge::Edge(h) if h.edge == e.edge))
                    {
                        x.edges.push(FillEdge::Edge(e));
                        x.continuity.push(continuity);
                    }
                }
            }
        }
        if x.edges.is_empty() {
            return Err(CommandError::Invalid(format!(
                "none of its {total} boundary selections could be translated"
            )));
        }
        Self::lost_note(fr, lost, "boundary selections");
        if x.continuity.iter().any(|c| *c != Continuity::Position) {
            fr.notes
                .push("tangency and curvature continuity built as position".into());
        }
        if Self::flag(f, "addGuides") {
            fr.notes.push("guides not imported".into());
        }
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            for e in &x.edges {
                if let FillEdge::Edge(r) = e
                    && let Some(p) = parts.iter().find(|p| p.solid.edge(&r.edge).is_some())
                {
                    let pts = &p.solid.edge(&r.edge).expect("found").points;
                    eprintln!(
                        "FILL {} edge {:?} → {:?}",
                        f["name"],
                        pts.first(),
                        pts.last()
                    );
                }
            }
        }
        if x.add && !Self::flag(f, "defaultSurfaceScope") {
            let mut l = 0;
            x.merge_scope = self.parts_param(f, "booleanSurfaceScope", &mut l);
        }
        self.add(f, fid, "Fill", FeatureKind::Fill(x), fr)?;
        self.debug_parts(f);
        Ok(())
    }

    /// The parts after a feature (`CADRS_ONSHAPE_DEBUG`).
    fn debug_parts(&mut self, f: &Value) {
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            eprintln!("AFTER {}", f["name"]);
            for p in self.parts() {
                eprintln!(
                    "   part {:?} {:?} {:.1} {:?}",
                    p.kind,
                    p.id.index,
                    p.mass.as_ref().map_or(0.0, |m| m.volume),
                    p.solid.bounds()
                );
            }
        }
    }

    /// A `CAP_EDGE` of a surface extrude (it has no cap faces, so the query finds the side
    /// face's edges): its open edges at the end the query names (`isStart`: on the sketch
    /// plane, else the far end).
    pub(crate) fn surface_cap_edges(
        &self,
        q: &Q,
        parts: &[cadrs_core::parts::Part],
        found: Vec<cadrs_core::EdgeRef>,
    ) -> Vec<cadrs_core::EdgeRef> {
        if q.get("queryType").and_then(Q::as_str) != Some("CAP_EDGE") {
            return found;
        }
        let Some(op) = q
            .get("operationId")
            .and_then(Q::as_str)
            .and_then(|o| self.features.get(op_feature(o)))
        else {
            return found;
        };
        let el = self.s.doc.element(self.el);
        let Some(FeatureKind::Extrude(x)) = el.and_then(|e| e.feature(*op)).map(|f| &f.kind) else {
            return found;
        };
        let Some(frame) = x
            .sketches()
            .first()
            .and_then(|s| el?.feature(*s)?.sketch()?.plane)
            .map(|p| p.frame())
        else {
            return found;
        };
        let model = self.model(parts);
        let open: Vec<cadrs_core::EdgeRef> = found
            .iter()
            .copied()
            .filter(|e| model.is_open_edge(e))
            .collect();
        if open.is_empty() {
            return found;
        }
        let height = |e: &cadrs_core::EdgeRef| frame.distance(e.seed).abs();
        let start = q.get("isStart").and_then(Q::as_bool).unwrap_or(false);
        let best = open
            .iter()
            .map(height)
            .fold(if start { f64::MAX } else { f64::MIN }, |a, h| {
                if start { a.min(h) } else { a.max(h) }
            });
        open.into_iter()
            .filter(|e| (height(e) - best).abs() < 1e-6 * (1.0 + best.abs()))
            .collect()
    }

    /// For a `SWEPT_EDGE` of a Sweep made by a profile sketch vertex: the sweep's op and where
    /// the vertex is (world mm).
    fn swept_vertex_point(&self, q: &Q) -> Option<(uuid::Uuid, [f64; 3])> {
        if q.get("queryType").and_then(Q::as_str) != Some("SWEPT_EDGE") {
            return None;
        }
        let op = *self
            .features
            .get(op_feature(q.get("operationId")?.as_str()?))?;
        let doc = &self.s.doc;
        let el = doc.element(self.el)?;
        if !matches!(el.feature(op)?.kind, FeatureKind::Sweep(_)) {
            return None;
        }
        for d in q
            .get("disambiguationData")
            .map(Q::items)
            .unwrap_or_default()
        {
            for o in d.get("originals").map(Q::items).unwrap_or_default() {
                if o.get("entityType").and_then(Q::as_str) != Some("VERTEX")
                    || o.get("queryType").and_then(Q::as_str) != Some("SKETCH_ENTITY")
                {
                    continue;
                }
                let (Some(sop), Some(id)) = (
                    o.get("operationId").and_then(Q::as_str),
                    o.get("sketchEntityId").and_then(Q::as_str),
                ) else {
                    continue;
                };
                let Some((map, g)) = self.sketches.get(op_feature(sop)) else {
                    continue;
                };
                let Some(p) = map.points.get(id).and_then(|p| g.points.get(*p)) else {
                    continue;
                };
                let Some(plane) = el
                    .feature(map.feature)
                    .and_then(|f| f.sketch())
                    .and_then(|s| s.plane)
                else {
                    continue;
                };
                return Some((op.0, plane.frame().to_world(p.pos)));
            }
        }
        None
    }

    // -----------------------------------------------------------------------------------------
    // Sweep

    pub(crate) fn sweep(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = SweepFeature {
            body: match Self::text(f, "bodyType").as_str() {
                "SURFACE" => BodyType::Surface,
                "THIN" => BodyType::Thin,
                _ => BodyType::Solid,
            },
            ..Default::default()
        };
        x.op = if x.body == BodyType::Surface {
            // A surface's Add joins it to the surfaces it meets edge to edge.
            match Self::text(f, "surfaceOperationType").as_str() {
                "ADD" => BooleanOp::Add,
                _ => BooleanOp::New,
            }
        } else {
            op_of(&Self::text(f, "operationType"))
        };
        if x.body == BodyType::Thin {
            let (t1, e1) = self.length_or(f, "thickness1", 5.0);
            let (t2, e2) = self.length_or(f, "thickness2", 0.0);
            x.thin = ThinWall {
                thickness1: t1,
                thickness1_expr: e1,
                thickness2: t2,
                thickness2_expr: e2,
                flip_wall: Self::flag(f, "flipWall"),
                mid_plane: Self::flag(f, "midplane"),
            };
            if x.thin.mid_plane {
                (x.thin.thickness1, x.thin.thickness1_expr) = self.length_or(f, "thickness", 5.0);
            }
        }
        // The profiles: regions, faces or whole sketches; a surface's sketch curves (whole
        // sketches).
        let mut lost = 0;
        let key = if x.body == BodyType::Solid {
            "profiles"
        } else if x.body == BodyType::Surface {
            "surfaceProfiles"
        } else {
            "wallShape"
        };
        let mut picks = refs::picks(param(f, key));
        if x.body == BodyType::Thin {
            picks.extend(refs::picks(param(f, "profiles")));
        }
        let parts = self.parts();
        for p in picks {
            match p {
                Pick::WholeSketch(s, _) => match self.features.get(&s) {
                    Some(id) => x.sketches.push(*id),
                    None => lost += 1,
                },
                Pick::Query(q) => {
                    if let Some((sketch, _)) = self.sketch_curve(&q) {
                        if !x.sketches.contains(&sketch) {
                            x.sketches.push(sketch);
                        }
                        continue;
                    }
                    // A surface's profile of part edges.
                    if x.body == BodyType::Surface
                        && q.get("entityType").and_then(Q::as_str) == Some("EDGE")
                    {
                        let found = self.model(&parts).edges(&q);
                        if found.is_empty() {
                            lost += 1;
                        }
                        for e in found {
                            let e = PathRef::Edge(e);
                            if !x.profile_curves.contains(&e) {
                                x.profile_curves.push(e);
                            }
                        }
                        continue;
                    }
                    let rs = self.region_of(&q);
                    if !rs.is_empty() {
                        x.regions.extend(rs);
                        continue;
                    }
                    match self.model(&parts).face(&q) {
                        Some(face) => x.faces.push(face),
                        None => lost += 1,
                    }
                }
                Pick::Opaque(_) => lost += 1,
            }
        }
        if x.regions.is_empty()
            && x.sketches.is_empty()
            && x.faces.is_empty()
            && x.profile_curves.is_empty()
        {
            return Err(CommandError::Invalid(
                "none of its profiles could be translated".into(),
            ));
        }
        // The path: sketch curves, part edges, or a curve feature's body (a Helix).
        let mut path_lost = 0;
        for p in refs::picks(param(f, "path")) {
            let Pick::Query(q) = p else {
                path_lost += 1;
                continue;
            };
            if q.get("entityType").and_then(Q::as_str) == Some("BODY")
                && let Some(op) = q.get("operationId").and_then(Q::as_str)
                && let Some(id) = self.features.get(op_feature(op))
            {
                x.path.push(PathRef::Curve(*id));
                continue;
            }
            if let Some((sketch, curve)) = self.sketch_curve(&q) {
                x.path.push(PathRef::SketchCurve { sketch, curve });
                continue;
            }
            let found = self.model(&parts).edges(&q);
            if found.is_empty() {
                path_lost += 1;
            }
            x.path.extend(found.into_iter().map(PathRef::Edge));
        }
        if x.path.is_empty() {
            return Err(CommandError::Invalid(
                "its path could not be translated".into(),
            ));
        }
        // A profile of several part edges (a blend's, all round it): those that touch the path.
        if x.profile_curves.len() > 1 {
            let ends = |r: &PathRef| -> Vec<[f64; 3]> {
                let PathRef::Edge(e) = r else {
                    return Vec::new();
                };
                parts
                    .iter()
                    .filter(|p| p.id == e.part)
                    .flat_map(|p| p.solid.edges.iter().filter(|s| s.name == e.edge))
                    .flat_map(|s| s.points.first().into_iter().chain(s.points.last()).copied())
                    .collect()
            };
            let path_ends: Vec<[f64; 3]> = x.path.iter().flat_map(ends).collect();
            let touching: Vec<PathRef> = x
                .profile_curves
                .iter()
                .filter(|c| {
                    ends(c).iter().any(|a| {
                        // (Within half a millimetre: the path's sketch was drawn to Onshape's
                        // blend, which cadrs builds a hair apart.)
                        path_ends.iter().any(|b| {
                            (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
                                < 0.25
                        })
                    })
                })
                .cloned()
                .collect();
            if !touching.is_empty() {
                x.profile_curves = touching;
            }
        }
        Self::lost_note(fr, lost, "profile selections");
        Self::lost_note(fr, path_lost, "path selections");
        x.control = match Self::text(f, "profileControl").as_str() {
            "KEEP_ORIENTATION" => ProfileControl::KeepOrientation,
            "LOCK_DIRECTION" => {
                x.lock_direction = self.direction_param(f, "lockDirectionQuery");
                ProfileControl::LockDirection
            }
            "NONE" | "" => ProfileControl::None,
            "LOCK_FACES" if !x.profile_curves.is_empty() => {
                for p in refs::picks(param(f, "lockFaces")) {
                    let Pick::Query(q) = p else { continue };
                    for face in self.faces_of(&q) {
                        if !x.lock_faces.contains(&face) {
                            x.lock_faces.push(face);
                        }
                    }
                }
                ProfileControl::LockFaces
            }
            other => {
                fr.notes.push(format!(
                    "profile control {} imported as none",
                    other.to_lowercase()
                ));
                ProfileControl::None
            }
        };
        if Self::flag(f, "hasTwist") {
            fr.notes.push("twist not imported".into());
        }
        if Self::flag(f, "hasScale") {
            fr.notes.push("scale not imported".into());
        }
        if x.op != BooleanOp::New {
            let mut l = 0;
            if x.body == BodyType::Surface {
                x.merge_scope = self.parts_param(f, "booleanSurfaceScope", &mut l);
                x.merge_all = Self::flag(f, "defaultSurfaceScope") || x.merge_scope.is_empty();
            } else {
                x.merge_scope = self.parts_param(f, "booleanScope", &mut l);
                x.merge_all = Self::flag(f, "defaultScope");
            }
        }
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            eprintln!(
                "SWEEP {} path {:?} op {:?} scope {:?}",
                f["name"], x.path, x.op, x.merge_scope
            );
            for c in &x.profile_curves {
                if let PathRef::Edge(e) = c {
                    eprintln!(
                        "   profile edge {:?} / {:?} #{} seed {:?}",
                        e.edge.faces[0].origin, e.edge.faces[1].origin, e.edge.index, e.seed
                    );
                }
            }
        }
        (x.twist, x.scale) = sweep_law(f, &self.vars)?;
        self.add(f, fid, "Sweep", FeatureKind::Sweep(x), fr)?;
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            for p in self.parts() {
                eprintln!(
                    "   part {:?} {:.1} {:?}",
                    p.id.index,
                    p.mass.as_ref().map_or(0.0, |m| m.volume),
                    p.solid.bounds()
                );
            }
        }
        Ok(())
    }
}

/// A sweep's twist and scale. Onshape keeps the three ways of giving a twist side by side
/// (`turns`, `angle`, `pitch`) and says which counts in `twistType`; they and `scaleFactor`
/// hold their dialog defaults when `hasTwist` and `hasScale` are off.
pub(crate) fn sweep_law(
    f: &Value,
    vars: &HashMap<String, Var>,
) -> Result<(Option<SweepTwist>, Option<SweepScale>), CommandError> {
    let flag = |id: &str| param(f, id).and_then(|p| p["value"].as_bool()) == Some(true);
    let number = |id: &str, q: Quantity| -> Result<(f64, String), CommandError> {
        let e = param(f, id)
            .and_then(|p| p["expression"].as_str())
            .unwrap_or_default();
        let v = eval_expr(e, q, vars)
            .ok_or_else(|| CommandError::Invalid(format!("cannot evaluate {id} {e:?}")))?;
        let unit = match q {
            Quantity::Angle => " deg",
            Quantity::Length => " mm",
            _ => "",
        };
        Ok((
            v,
            if e.contains('#') {
                format!("{v}{unit}")
            } else {
                e.to_string()
            },
        ))
    };
    let twist = if flag("hasTwist") {
        let kind = param(f, "twistType")
            .and_then(|p| p["value"].as_str())
            .unwrap_or_default();
        let (kind, (value, expr)) = if kind.contains("PITCH") {
            (TwistType::Pitch, number("pitch", Quantity::Length)?)
        } else if kind.contains("TURN") {
            (TwistType::Turns, number("turns", Quantity::Count)?)
        } else {
            (TwistType::Angle, number("angle", Quantity::Angle)?)
        };
        Some(SweepTwist {
            kind,
            value,
            expr,
            ccw: flag("ccw"),
        })
    } else {
        None
    };
    let scale = if flag("hasScale") {
        let (factor, expr) = number("scaleFactor", Quantity::Count)?;
        Some(SweepScale { factor, expr })
    } else {
        None
    };
    Ok((twist, scale))
}

impl PartStudio<'_> {
    /// Onshape's Rib: walls along sketch curves up to the parts, normal or parallel to the
    /// sketch's plane (cadrs' Rib).
    pub(crate) fn rib(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        use cadrs_core::rib::{RibDirection, RibFeature};
        let mut lost = 0;
        let mut curves = Vec::new();
        for p in refs::picks(param(f, "profiles")) {
            match p {
                Pick::Query(q) => match self.sketch_curve(&q) {
                    Some(c) if !curves.contains(&c) => curves.push(c),
                    Some(_) => {}
                    None => lost += 1,
                },
                _ => lost += 1,
            }
        }
        if curves.is_empty() {
            return Err(CommandError::Invalid(
                "none of its profiles is a sketch curve cadrs found".into(),
            ));
        }
        let mut l = 0;
        let parts = self.parts_param(f, "parts", &mut l);
        let (thickness, thickness_expr) = self.length_or(f, "thickness", 2.0);
        let x = RibFeature {
            curves,
            parts,
            thickness,
            thickness_expr,
            direction: if Self::text(f, "ribExtrusionDirection") == "PARALLEL_TO_SKETCH_PLANE" {
                RibDirection::Parallel
            } else {
                RibDirection::Normal
            },
            flip: Self::flag(f, "oppositeDirection"),
            extend: Self::flag(f, "extendProfilesUpToPart"),
            merge: Self::flag(f, "mergeRibs"),
        };
        Self::lost_note(fr, lost, "profiles");
        Self::lost_note(fr, l, "parts");
        self.add(f, fid, "Rib", FeatureKind::Rib(x), fr)?;
        self.debug_parts(f);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A sweep's twist and scale come across only when their boxes are ticked, the twist by
    /// the one of its three values `twistType` names.
    #[test]
    fn a_sweep_twist_and_scale_are_read_when_they_are_on() {
        let sweep = |twist: bool, kind: &str, scale: bool| {
            json!({"featureType": "sweep", "parameters": [
                {"parameterId": "hasTwist", "value": twist},
                {"parameterId": "twistType", "value": kind},
                {"parameterId": "turns", "expression": "1.5"},
                {"parameterId": "angle", "expression": "40 deg"},
                {"parameterId": "pitch", "expression": "25 mm"},
                {"parameterId": "ccw", "value": true},
                {"parameterId": "hasScale", "value": scale},
                {"parameterId": "scaleFactor", "expression": "0.5"},
            ]})
        };
        let vars = HashMap::new();
        assert_eq!(
            sweep_law(&sweep(false, "TURNS", false), &vars).unwrap(),
            (None, None)
        );
        for (kind, want, value) in [
            ("TURNS", TwistType::Turns, 1.5),
            ("PITCH", TwistType::Pitch, 25.0),
            ("ANGLE", TwistType::Angle, 40.0),
        ] {
            let (t, s) = sweep_law(&sweep(true, kind, true), &vars).unwrap();
            let t = t.unwrap();
            assert_eq!((t.kind, t.ccw), (want, true), "{kind}");
            assert!((t.value - value).abs() < 1e-9, "{kind}: {}", t.value);
            assert!((s.unwrap().factor - 0.5).abs() < 1e-12);
        }
    }
}
