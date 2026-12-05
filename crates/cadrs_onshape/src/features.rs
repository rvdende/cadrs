//! Part Studio features other than sketches and extrudes: Boolean, Fillet, Chamfer, Revolve,
//! Mirror, Linear and Circular pattern. Each maps its Onshape parameters onto the cadrs
//! feature of the same name and adds it through the command layer.

use crate::ids::stable_u128;
use cadrs_core::advanced::{
    LoftCondition, LoftFeature, LoftProfile, PathRef, SplitFeature, SplitToolRef, SplitType,
};
use cadrs_core::applied::{
    ChamferFeature, ChamferType, EdgeOrFace, FilletControl, FilletFeature, FilletMeasurement,
    FilletType,
};
use cadrs_core::command::CommandError;
use cadrs_core::commands::{AddFeature, RenameFeature};
use cadrs_core::derived::DerivedFeature;
use cadrs_core::document::{
    AxisRef, BodyType, BooleanFeature, BooleanKind, BooleanOp, DirectionRef, FeatureKind,
    RevolveFeature, RevolveType,
};
use cadrs_core::ids::{DocumentId, ElementId};
use cadrs_core::ids::{FeatureId, PartId};
use cadrs_core::import::{AddImport, ImportUnit};
use cadrs_core::mate::{ConnectorOrigin, ConnectorRef, MateConnectorFeature};
use cadrs_core::pattern::{MirrorFeature, MirrorPlane, PatternFeature, PatternKind, PatternType};
use cadrs_core::plane::{PlaneEntity, PlaneFeature, PlaneType};
use cadrs_core::transform::{SecondaryAxis, TransformFeature, TransformType};
use cadrs_sketch::CurveId;
use cadrs_sketch::units::Quantity;
use serde_json::Value;
use std::collections::HashMap;

use crate::import::{PartStudio, eval_expr};
use crate::query::Value as Q;
use crate::refs::{self, Pick, op_feature};
use crate::report::{FeatureReport, Outcome};
use crate::sketch::param;
use crate::studio::Studio;

#[path = "frames.rs"]
mod frames;
#[path = "sheetmetal.rs"]
mod sheetmetal;
#[path = "surfacing.rs"]
mod surfacing;

impl PartStudio<'_> {
    fn text(f: &Value, id: &str) -> String {
        param(f, id)
            .and_then(|p| p["value"].as_str())
            .unwrap_or_default()
            .to_string()
    }

    fn flag(f: &Value, id: &str) -> bool {
        param(f, id)
            .and_then(|p| p["value"].as_bool())
            .unwrap_or(false)
    }

    fn expr(f: &Value, id: &str) -> String {
        param(f, id)
            .and_then(|p| p["expression"].as_str())
            .unwrap_or_default()
            .to_string()
    }

    /// A length or angle parameter's value (mm or degrees) and its expression as cadrs keeps
    /// it: Onshape's where cadrs reads that the same (so it follows its variables), else the
    /// number.
    fn quantity(&self, f: &Value, id: &str, q: Quantity) -> Result<(f64, String), CommandError> {
        let e = Self::expr(f, id);
        let v = eval_expr(&e, q, &self.vars)
            .ok_or_else(|| CommandError::Invalid(format!("cannot evaluate {id} {e:?}")))?;
        Ok((v, self.keep(&e, q, v)))
    }

    fn count(&self, f: &Value, id: &str) -> Result<u32, CommandError> {
        let e = Self::expr(f, id);
        eval_expr(&e, Quantity::Count, &self.vars)
            .map(|v| v.round().max(1.0) as u32)
            .ok_or_else(|| CommandError::Invalid(format!("cannot evaluate {id} {e:?}")))
    }

    /// A count's expression where it names a variable cadrs reads to the same count (so the
    /// count follows it); empty for a plain count.
    fn count_expr(&self, f: &Value, id: &str, count: u32) -> String {
        let kept = self.keep(&Self::expr(f, id), Quantity::Count, count as f64);
        if cadrs_sketch::units::names_variable(&kept) {
            kept
        } else {
            String::new()
        }
    }

    /// The parts a body parameter picks (the bodies an operation made, or has since merged
    /// into).
    pub(crate) fn parts_param(&mut self, f: &Value, id: &str, lost: &mut usize) -> Vec<PartId> {
        let parts = self.parts();
        let doc = self
            .s
            .doc
            .element(self.el)
            .map(|e| e.features().to_vec())
            .unwrap_or_default();
        // Each pick's candidate parts and, where several, how strongly its topology points at
        // each.
        let mut picks: Vec<(Vec<PartId>, HashMap<PartId, f64>)> = Vec::new();
        // The picks that name a body of an imported file by Onshape's tag for it, which cadrs
        // can't read: which of the import's bodies each means is unknown.
        let mut tagged: Vec<usize> = Vec::new();
        for p in refs::picks(param(f, id)) {
            let Pick::Query(q) = p else {
                *lost += 1;
                continue;
            };
            // A frame's member, named by the path curve it was swept along.
            if let Some(member) = self.frame_member(&q) {
                picks.push((vec![member], HashMap::new()));
                continue;
            }
            let mut found = match self.derived_bodies(&q, &parts) {
                Some(found) => found,
                None => body_parts_in(&q, &self.features, &parts, &doc),
            };
            // A piece of a split body: every part the splitting operation touched is a candidate.
            if q.get("queryType").and_then(Q::as_str) == Some("SPLIT")
                && let Some(op) = q
                    .get("operationId")
                    .and_then(Q::as_str)
                    .and_then(|o| self.features.get(op_feature(o)))
            {
                for p in parts
                    .iter()
                    .filter(|p| p.features.contains(op) || p.id.feature == *op)
                {
                    if !found.contains(&p.id) {
                        found.push(p.id);
                    }
                }
            }
            // Nothing by history (a later boolean merged the body into another part): the part
            // its named faces and edges are on now.
            if found.is_empty() {
                found = parts.iter().map(|p| p.id).collect();
            }
            let votes = if found.len() > 1 {
                self.topology_votes(&q, &parts, &found)
            } else {
                HashMap::new()
            };
            if std::env::var_os("CADRS_ONSHAPE_DEBUG_BODIES").is_some() {
                let short = |p: &PartId| format!("{}#{}", &p.feature.0.to_string()[..4], p.index);
                eprintln!(
                    "BODY {} {id}: {} candidates {:?} votes {:?}",
                    f["name"],
                    self.describe(&q),
                    found.iter().map(short).collect::<Vec<_>>(),
                    votes
                        .iter()
                        .map(|(p, v)| (short(p), *v))
                        .collect::<Vec<_>>()
                );
            }
            if q.get("queryType").and_then(Q::as_str) == Some("IMPORT")
                && q.get("importTag").is_some()
            {
                tagged.push(picks.len());
            }
            picks.push((found, votes));
        }
        // Picks of several candidates get distinct parts, strongest evidence first (a boolean's
        // tools are different bodies).
        let mut chosen: Vec<Option<PartId>> = picks
            .iter()
            .map(|(found, _)| (found.len() == 1).then(|| found[0]))
            .collect();
        let mut offers: Vec<(f64, usize, PartId)> = picks
            .iter()
            .enumerate()
            .filter(|(i, _)| chosen[*i].is_none())
            .flat_map(|(i, (_, v))| v.iter().map(move |(p, s)| (*s, i, *p)))
            .collect();
        // (Ties in the parts' order, not the votes' hash order: the same import every run.)
        offers.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        for (_, i, p) in offers {
            if chosen[i].is_none() && !chosen.contains(&Some(p)) {
                chosen[i] = Some(p);
            }
        }
        let mut out = Vec::new();
        for (i, c) in chosen.into_iter().enumerate() {
            let ids: Vec<PartId> = match c {
                Some(p) => vec![p],
                // No evidence: the candidates by history, unless that was every part.
                None if picks[i].0.len() < parts.len() => picks[i].0.clone(),
                // As many tagged picks as the import has bodies: all of them.
                None if tagged.contains(&i)
                    && tagged.iter().filter(|j| picks[**j].0 == picks[i].0).count()
                        >= picks[i].0.len() =>
                {
                    picks[i].0.clone()
                }
                None => Vec::new(),
            };
            if ids.is_empty() {
                *lost += 1;
            }
            for id in ids {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// The parts a Derived feature's `COPY` of bodies means: what its source query finds in
    /// the source studio, as the parts the Derived feature made of them here. `None` when the
    /// query isn't one, or nothing of it is found.
    fn derived_bodies(&self, q: &Q, parts: &[cadrs_core::parts::Part]) -> Option<Vec<PartId>> {
        derived_bodies_in(q, &self.derived, parts)
    }

    /// How strongly the entities in the query's TOPOLOGY disambiguation point at each of the
    /// candidate parts `among`: each entity shares one vote between the candidates it is on.
    fn topology_votes(
        &self,
        q: &Q,
        parts: &[cadrs_core::parts::Part],
        among: &[PartId],
    ) -> HashMap<PartId, f64> {
        let model = self.model(parts);
        let mut votes: HashMap<PartId, f64> = HashMap::new();
        for d in q
            .get("disambiguationData")
            .map(Q::items)
            .unwrap_or_default()
        {
            // TOPOLOGY names entities of the body; ORIGINAL_DEPENDENCY the sketch curves it was
            // swept from (a SWEPT_BODY of an extrude that made several), which are its sides.
            let ents = match d.get("disambiguationType").and_then(Q::as_str) {
                Some("TOPOLOGY") => d.get("entities"),
                Some("ORIGINAL_DEPENDENCY") => d.get("originals"),
                _ => continue,
            };
            for e in ents.map(Q::items).unwrap_or_default() {
                let e = match e {
                    Q::Array(pair) if !pair.is_empty() => &pair[0],
                    e => e,
                };
                // An original of a swept body: the side face the body's operation swept it to.
                let swept;
                let e = match (
                    d.get("disambiguationType").and_then(Q::as_str),
                    q.get("queryType").and_then(Q::as_str),
                    q.get("operationId"),
                ) {
                    (Some("ORIGINAL_DEPENDENCY"), Some("SWEPT_BODY"), Some(op)) => {
                        let m = |kv: Vec<(&str, Q)>| {
                            Q::Map(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                        };
                        swept = m(vec![
                            ("queryType", Q::Str("SWEPT_FACE".into())),
                            ("entityType", Q::Str("FACE".into())),
                            ("operationId", op.clone()),
                            (
                                "disambiguationData",
                                Q::Array(vec![m(vec![
                                    ("disambiguationType", Q::Str("ORIGINAL_DEPENDENCY".into())),
                                    ("originals", Q::Array(vec![e.clone()])),
                                ])]),
                            ),
                        ]);
                        &swept
                    }
                    _ => e,
                };
                let mut on: Vec<PartId> = Vec::new();
                for ent in model.eval(e) {
                    let (crate::eval::Ent::Face(pi, _) | crate::eval::Ent::Edge(pi, _)) = ent;
                    let id = parts[pi].id;
                    if among.contains(&id) && !on.contains(&id) {
                        on.push(id);
                    }
                }
                if std::env::var_os("CADRS_ONSHAPE_DEBUG_VOTES").is_some() {
                    eprintln!("  VOTE {} -> {:?}", self.describe(e), on);
                }
                for id in &on {
                    *votes.entry(*id).or_default() += 1.0 / on.len() as f64;
                }
            }
        }
        votes
    }

    /// The edges (or faces, for all their edges) a parameter picks.
    fn edges_param(&mut self, f: &Value, id: &str, lost: &mut usize) -> Vec<EdgeOrFace> {
        let parts = self.parts();
        let model = self.model(&parts);
        let mut out = Vec::new();
        for p in refs::picks(param(f, id)) {
            let Pick::Query(q) = p else {
                *lost += 1;
                if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                    eprintln!("LOSTEDGE {} {id} | not a query: {p:?}", f["name"]);
                }
                continue;
            };
            let found: Vec<EdgeOrFace> = if q.get("entityType").and_then(Q::as_str) == Some("FACE")
            {
                model.face(&q).map(EdgeOrFace::Face).into_iter().collect()
            } else {
                model.edges(&q).into_iter().map(EdgeOrFace::Edge).collect()
            };
            if found.is_empty() {
                *lost += 1;
                if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                    eprintln!("LOSTEDGE {} {id} | {}", f["name"], self.describe(&q));
                    let derived: Vec<&Q> = match q.get("derivedFrom") {
                        Some(Q::Array(a)) => a.iter().collect(),
                        Some(v) => vec![v],
                        None => Vec::new(),
                    };
                    for d in derived {
                        let found = model.eval(d);
                        let names: Vec<String> = found
                            .iter()
                            .filter_map(|e| match e {
                                crate::eval::Ent::Face(p, i) => {
                                    Some(format!("{:?}", parts[*p].solid.faces[*i].name.origin))
                                }
                                _ => None,
                            })
                            .collect();
                        eprintln!("      side {} → {:?}", self.describe(d), names);
                    }
                }
            } else if std::env::var_os("CADRS_ONSHAPE_DEBUG_EDGES").is_some() {
                eprintln!(
                    "EDGES {} {id}: {} | {}",
                    f["name"],
                    found.len(),
                    self.describe(&q)
                );
                for e in &found {
                    if let EdgeOrFace::Edge(r) = e {
                        eprintln!(
                            "      {:?} at {:?}",
                            r.edge.faces.map(|n| n.origin),
                            r.seed.map(|v| (v * 100.0).round() / 100.0)
                        );
                    }
                }
            }
            out.extend(found);
        }
        out
    }

    /// A sketch curve a query names directly (a sketch line picked as an axis or direction).
    pub(crate) fn sketch_curve(&self, q: &Q) -> Option<(FeatureId, CurveId)> {
        if q.get("queryType")?.as_str()? != "SKETCH_ENTITY" {
            return None;
        }
        let sketch = op_feature(q.get("operationId")?.as_str()?);
        let (map, _) = self.sketches.get(sketch)?;
        Some((
            map.feature,
            *map.curves.get(q.get("sketchEntityId")?.as_str()?)?,
        ))
    }

    /// A curve of a sketch a Derived feature brought in (a `COPY` by the Derived feature of the
    /// source's `SKETCH_ENTITY`): the derived copy of that sketch, which keeps its curves' ids.
    /// The Derived feature is made to bring that sketch in if it chose its parts.
    fn derived_sketch_curve(&mut self, q: &Q) -> Option<(FeatureId, CurveId)> {
        let (fid, lazy) = self
            .derived
            .get(op_feature(q.get("operationId")?.as_str()?))?
            .clone();
        // The source's sketch entity whole (`<derived feature>.merge.<sketch op>`), or a copy
        // by the Derived feature of it.
        let (from, inner) = match q.get("queryType")?.as_str()? {
            "SKETCH_ENTITY" => {
                let op = q.get("operationId")?.as_str()?;
                (q, op.split_once(".merge.")?.1)
            }
            "COPY" => {
                let from = q.get("derivedFrom")?;
                let from = from.items().first().unwrap_or(from);
                if from.get("queryType")?.as_str()? != "SKETCH_ENTITY" {
                    return None;
                }
                let op = from.get("operationId")?.as_str()?;
                (
                    from,
                    &op[op.find(".derived.*.merge.")? + ".derived.*.merge.".len()..],
                )
            }
            _ => return None,
        };
        let ctx = lazy.get()?;
        let (map, _) = ctx.sketches.get(op_feature(inner))?;
        let curve = *map.curves.get(from.get("sketchEntityId")?.as_str()?)?;
        let source = map.feature;
        let x = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(fid))
            .and_then(|f| match &f.kind {
                FeatureKind::Derived(x) => Some((**x).clone()),
                _ => None,
            })?;
        if !x.includes_sketch(source) {
            let mut x = x;
            x.selection.sketches.push(source);
            self.s
                .run(&cadrs_core::commands::SetFeature {
                    element: self.el,
                    feature: fid,
                    kind: FeatureKind::Derived(Box::new(x)),
                    label: "Derived".into(),
                })
                .ok()?;
        }
        Some((cadrs_core::derived::derived_entity(fid, source, 0), curve))
    }

    /// A Mate connector feature a query picks (its axes: `<feature>.mateConnectorOp`).
    fn connector_of(&self, q: &Q) -> Option<ConnectorRef> {
        let op = q.get("operationId")?.as_str()?;
        if !op.ends_with(".mateConnectorOp") {
            return None;
        }
        self.features
            .get(op_feature(op))
            .map(|id| ConnectorRef::Feature(*id))
    }

    /// An axis parameter: a sketch line or circle, a part edge, or a face of revolution.
    fn axis_param(&mut self, f: &Value, id: &str) -> Option<AxisRef> {
        let q = refs::picks(param(f, id))
            .into_iter()
            .find_map(|p| match p {
                Pick::Query(q) => Some(q),
                _ => None,
            })?;
        if let Some((sketch, curve)) = self
            .sketch_curve(&q)
            .or_else(|| self.derived_sketch_curve(&q))
        {
            return Some(AxisRef::SketchCurve { sketch, curve });
        }
        if let Some(c) = self.connector_of(&q) {
            return Some(AxisRef::Connector(c));
        }
        let parts = self.parts();
        let model = self.model(&parts);
        if let Some(e) = model.edges(&q).into_iter().next() {
            return Some(AxisRef::Edge(e));
        }
        model.face(&q).map(AxisRef::Face)
    }

    /// A direction parameter: a sketch line, a part edge, a face's normal or a plane's.
    pub(crate) fn direction_param(&mut self, f: &Value, id: &str) -> Option<DirectionRef> {
        let pick = refs::picks(param(f, id)).into_iter().next()?;
        if let Some(p) = self.plane_ref(&pick) {
            return Some(DirectionRef::PlaneNormal(p));
        }
        let Pick::Query(q) = pick else { return None };
        if let Some((sketch, curve)) = self
            .sketch_curve(&q)
            .or_else(|| self.derived_sketch_curve(&q))
        {
            return Some(DirectionRef::SketchLine { sketch, curve });
        }
        if let Some(c) = self.connector_of(&q) {
            return Some(DirectionRef::Connector(c));
        }
        // A cap edge an extrude made of one sketch line: along that line, as Onshape reads it
        // (a model edge's own direction is cadrs's choice).
        if q.get("queryType").and_then(Q::as_str) == Some("CAP_EDGE")
            && let [o] = &q
                .get("disambiguationData")
                .map(Q::items)
                .unwrap_or_default()
                .iter()
                .filter(|d| {
                    d.get("disambiguationType").and_then(Q::as_str) == Some("ORIGINAL_DEPENDENCY")
                })
                .flat_map(|d| d.get("originals").map(Q::items).unwrap_or_default())
                .collect::<Vec<_>>()[..]
            && let Some((sketch, curve)) = self
                .sketch_curve(o)
                .or_else(|| self.derived_sketch_curve(o))
        {
            return Some(DirectionRef::SketchLine { sketch, curve });
        }
        let parts = self.parts();
        let model = self.model(&parts);
        if let Some(e) = model.edges(&q).into_iter().next() {
            return Some(DirectionRef::Edge(e));
        }
        model.face(&q).map(DirectionRef::FaceNormal)
    }

    /// Adds a finished feature and names it as in Onshape.
    pub(crate) fn add(
        &mut self,
        f: &Value,
        fid: &str,
        base: &str,
        kind: FeatureKind,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let id = self.feature_id(fid);
        self.s.run(&AddFeature {
            element: self.el,
            feature: id,
            base_name: base.into(),
            kind,
        })?;
        if let Some(name) = f["name"].as_str() {
            self.s.run(&RenameFeature {
                element: self.el,
                feature: id,
                name: name.to_string(),
            })?;
        }
        self.features.insert(fid.to_string(), id);
        self.parts();
        if let Some(e) = self.rebuild_error(id) {
            fr.notes.push(format!("rebuild error: {e}"));
        }
        if !fr.notes.is_empty() && fr.outcome == Outcome::Full {
            fr.outcome = Outcome::Partial;
        }
        Ok(())
    }

    fn lost_note(fr: &mut FeatureReport, lost: usize, what: &str) {
        if lost > 0 {
            fr.notes.push(format!("{lost} {what} not translated"));
        }
    }

    pub(crate) fn boolean(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let op = match Self::text(f, "operationType").as_str() {
            "SUBTRACTION" => BooleanKind::Subtract,
            "INTERSECTION" => BooleanKind::Intersect,
            _ => BooleanKind::Union,
        };
        let tools = self.parts_param(f, "tools", &mut lost);
        let targets = if op == BooleanKind::Subtract {
            self.parts_param(f, "targets", &mut lost)
        } else {
            Vec::new()
        };
        if tools.is_empty() || (op == BooleanKind::Subtract && targets.is_empty()) {
            return Err(CommandError::Invalid(
                "its parts could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "part selections");
        if Self::flag(f, "offset") {
            fr.notes.push("offset not imported".into());
        }
        let b = BooleanFeature {
            op,
            tools,
            targets,
            keep_tools: Self::flag(f, "keepTools"),
            keep_remainder: false,
            offset: None,
        };
        self.add(f, fid, "Boolean", FeatureKind::Boolean(b), fr)
    }

    /// The faces a parameter picks, in the model as built so far (each once).
    fn faces_param(
        &mut self,
        f: &Value,
        id: &str,
        lost: &mut usize,
    ) -> Vec<cadrs_core::document::FaceRef> {
        let mut out: Vec<cadrs_core::document::FaceRef> = Vec::new();
        for p in refs::picks(param(f, id)) {
            let found = match p {
                Pick::Query(q) => self.faces_of(&q),
                _ => Vec::new(),
            };
            if found.is_empty() {
                *lost += 1;
            }
            for r in found {
                if !out.iter().any(|o| o.part == r.part && o.face == r.face) {
                    out.push(r);
                }
            }
        }
        out
    }

    /// The features a feature pattern or mirror copies (`instanceFunction`), those imported.
    fn features_param(
        &self,
        f: &Value,
        fr: &mut FeatureReport,
    ) -> Result<Vec<FeatureId>, CommandError> {
        let ids: Vec<&str> = param(f, "instanceFunction")
            .and_then(|p| p["featureIds"].as_array())
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let features: Vec<FeatureId> = ids
            .iter()
            .filter_map(|i| self.features.get(*i).copied())
            .collect();
        if features.is_empty() {
            return Err(CommandError::Invalid(
                "none of its features were imported".into(),
            ));
        }
        Self::lost_note(fr, ids.len() - features.len(), "features (not imported)");
        Ok(features)
    }

    pub(crate) fn fillet(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if Self::text(f, "filletType") == "FULL_ROUND" {
            // A face for each side and the one between them, which the round replaces.
            let mut lost = 0;
            let side1 = self.faces_param(f, "side1Face", &mut lost);
            let center = self.faces_param(f, "centerFaces", &mut lost);
            let side2 = self.faces_param(f, "side2Face", &mut lost);
            let (Some(side1), Some(mid), Some(side2)) =
                (side1.first(), center.first(), side2.first())
            else {
                return Err(CommandError::Invalid(
                    "a full round's faces could not be translated".into(),
                ));
            };
            if center.len() > 1 {
                fr.notes
                    .push("a full round over several center faces: the first imported".into());
            }
            Self::lost_note(fr, lost, "face selections");
            let x = FilletFeature {
                kind: FilletType::FullRound,
                side1: vec![*side1],
                center: vec![*mid],
                side2: vec![*side2],
                ..FilletFeature::default()
            };
            return self.add(f, fid, "Fillet", FeatureKind::Fillet(x), fr);
        }
        let mut lost = 0;
        let entities = self.edges_param(f, "entities", &mut lost);
        if entities.is_empty() {
            return Err(CommandError::Invalid(
                "none of its edges could be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "edge selections");
        // A conic or curvature section keeps its radius apart from the circular one's, and a
        // fillet by width its width.
        let section = Self::text(f, "crossSection");
        let control = match section.as_str() {
            "CONIC" => FilletControl::Conic,
            "CURVATURE" => FilletControl::Curvature,
            _ => FilletControl::Distance,
        };
        let by_width = Self::text(f, "blendControlType") == "WIDTH";
        let (size, size_expr) = self.quantity(
            f,
            if by_width {
                "width"
            } else if control == FilletControl::Distance {
                "radius"
            } else {
                "nonCircularRadius"
            },
            Quantity::Length,
        )?;
        let number = |id: &str| {
            eval_expr(&Self::expr(f, id), Quantity::Count, &self.vars).filter(|v| *v > 0.0)
        };
        let x = FilletFeature {
            entities,
            size,
            size_expr,
            measurement: if by_width {
                FilletMeasurement::Width
            } else {
                FilletMeasurement::Radius
            },
            control,
            rho: number("rho").filter(|r| *r < 1.0).unwrap_or(0.5),
            magnitude: number("magnitude").filter(|m| *m <= 1.0).unwrap_or(0.5),
            tangent_propagation: Self::flag(f, "tangentPropagation"),
            allow_overflow: param(f, "allowEdgeOverflow")
                .and_then(|p| p["value"].as_bool())
                .unwrap_or(true),
            ..FilletFeature::default()
        };
        self.add(f, fid, "Fillet", FeatureKind::Fillet(x.clone()), fr)?;
        // cadrs builds conic and curvature sections on straight edges between flat faces:
        // elsewhere the same fillet with a circular section, said so.
        let id = self.feature_id(fid);
        if control != FilletControl::Distance && self.rebuild_error(id).is_some() {
            let circular = FilletFeature {
                control: FilletControl::Distance,
                ..x
            };
            self.s.run(&cadrs_core::commands::SetFeature {
                element: self.el,
                feature: id,
                kind: FeatureKind::Fillet(circular),
                label: "Fillet".into(),
            })?;
            self.parts();
            fr.notes.retain(|n| !n.starts_with("rebuild error"));
            fr.notes.push(format!(
                "{} cross section imported as circular",
                section.to_lowercase()
            ));
            if let Some(e) = self.rebuild_error(id) {
                fr.notes.push(format!("rebuild error: {e}"));
            }
            fr.outcome = Outcome::Partial;
        }
        Ok(())
    }

    pub(crate) fn chamfer(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let entities = self.edges_param(f, "entities", &mut lost);
        if entities.is_empty() {
            return Err(CommandError::Invalid(
                "none of its edges could be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "edge selections");
        let mut x = ChamferFeature {
            entities,
            tangent_propagation: Self::flag(f, "tangentPropagation"),
            flip: Self::flag(f, "oppositeDirection"),
            // Onshape's chamfers cut a corner flat.
            corners: cadrs_core::applied::ChamferCornerStyle::Flattened,
            ..ChamferFeature::default()
        };
        match Self::text(f, "chamferType").as_str() {
            "OFFSET_ANGLE" => {
                x.kind = ChamferType::DistanceAngle;
                (x.distance, x.distance_expr) = self.quantity(f, "width", Quantity::Length)?;
                (x.angle, x.angle_expr) = self.quantity(f, "angle", Quantity::Angle)?;
            }
            "TWO_OFFSETS" => {
                x.kind = ChamferType::TwoDistances;
                (x.distance, x.distance_expr) = self.quantity(f, "width1", Quantity::Length)?;
                (x.distance2, x.distance2_expr) = self.quantity(f, "width2", Quantity::Length)?;
            }
            _ => {
                x.kind = ChamferType::EqualDistance;
                (x.distance, x.distance_expr) = self.quantity(f, "width", Quantity::Length)?;
            }
        }
        self.add(f, fid, "Chamfer", FeatureKind::Chamfer(x), fr)
    }

    /// How far a revolve turns. Onshape has stored it two ways: as `revolveType` (`FULL`,
    /// `ONE_DIRECTION`, `SYMMETRIC`, `TWO_DIRECTIONS`), and as the flags `fullRevolve` and
    /// `symmetric`. A full revolve still carries an `angle`, the dialog's 30 degrees, that
    /// means nothing.
    fn revolve_kind(f: &Value) -> RevolveType {
        match Self::text(f, "revolveType").as_str() {
            "FULL" => RevolveType::Full,
            "SYMMETRIC" => RevolveType::Symmetric,
            "ONE_DIRECTION" | "TWO_DIRECTIONS" => RevolveType::Blind,
            _ if Self::flag(f, "fullRevolve") => RevolveType::Full,
            _ if Self::flag(f, "symmetric") => RevolveType::Symmetric,
            _ => RevolveType::Blind,
        }
    }

    pub(crate) fn revolve(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = RevolveFeature {
            op: op_of(&Self::text(f, "operationType")),
            ..RevolveFeature::default()
        };
        let mut lost = 0;
        for p in refs::picks(param(f, "entities")) {
            match p {
                Pick::WholeSketch(s, outer) => match self.features.get(&s) {
                    Some(id) => match self.outer_regions(*id, outer) {
                        Some(rs) => x.regions.extend(rs),
                        None => x.sketches.push(*id),
                    },
                    None => lost += 1,
                },
                Pick::Query(q) => {
                    let rs = self.region_of(&q);
                    if !rs.is_empty() {
                        x.regions.extend(rs);
                    } else if let Some(r) = self.face_of(&q) {
                        x.faces.push(r);
                    } else if let Some(fr2) = self.face_region(&q, &mut fr.notes) {
                        // A region bounded only by the sketch plane's face edges: that face.
                        match fr2 {
                            crate::import::FaceOrRegion::Face(r) => x.faces.push(r),
                            crate::import::FaceOrRegion::Region(r) => x.regions.push(r),
                        }
                    } else {
                        lost += 1;
                    }
                }
                Pick::Opaque(_) => lost += 1,
            }
        }
        if x.regions.is_empty() && x.sketches.is_empty() && x.faces.is_empty() {
            return Err(CommandError::Invalid(
                "its regions could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "region selections");
        x.axis = Some(
            self.axis_param(f, "axis")
                .ok_or_else(|| CommandError::Invalid("its axis could not be translated".into()))?,
        );
        x.flip = Self::flag(f, "oppositeDirection");
        x.kind = Self::revolve_kind(f);
        if x.kind != RevolveType::Full {
            (x.angle, x.angle_expr) = self.quantity(f, "angle", Quantity::Angle)?;
        }
        if x.op != BooleanOp::New {
            let mut lost = 0;
            x.merge_scope = self.parts_param(f, "booleanScope", &mut lost);
            x.merge_all = Self::flag(f, "defaultScope");
        }
        self.add(f, fid, "Revolve", FeatureKind::Revolve(x), fr)
    }

    /// A Shell: the faces it opens (or, hollow, the parts it hollows), its wall and which way
    /// the wall grows.
    pub(crate) fn shell(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let (thickness, thickness_expr) = self.quantity(f, "thickness", Quantity::Length)?;
        let mut x = cadrs_core::applied::ShellFeature {
            hollow: Self::flag(f, "isHollow"),
            thickness,
            thickness_expr,
            outward: Self::flag(f, "oppositeDirection"),
            ..Default::default()
        };
        let mut lost = 0;
        if x.hollow {
            x.parts = self.parts_param(f, "parts", &mut lost);
            if x.parts.is_empty() {
                return Err(CommandError::Invalid(
                    "its parts could not be translated".into(),
                ));
            }
            Self::lost_note(fr, lost, "part selections");
        } else {
            for p in refs::picks(param(f, "entities")) {
                let found = match p {
                    Pick::Query(q) => self.faces_of(&q),
                    _ => Vec::new(),
                };
                if found.is_empty() {
                    lost += 1;
                }
                for face in found {
                    if !x.faces.contains(&face) {
                        x.faces.push(face);
                    }
                }
            }
            if x.faces.is_empty() {
                return Err(CommandError::Invalid(
                    "its faces could not be translated".into(),
                ));
            }
            Self::lost_note(fr, lost, "face selections");
        }
        self.add(f, fid, "Shell", FeatureKind::Shell(x), fr)
    }

    pub(crate) fn mirror(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mirror_type = match Self::text(f, "patternType").as_str() {
            "PART" => PatternType::Part,
            "FEATURE" => PatternType::Feature,
            _ => {
                return Err(CommandError::Invalid(
                    "face mirrors are not imported yet".into(),
                ));
            }
        };
        let (mut parts, mut features) = (Vec::new(), Vec::new());
        if mirror_type == PatternType::Part {
            let mut lost = 0;
            parts = self.parts_param(f, "entities", &mut lost);
            if parts.is_empty() {
                return Err(CommandError::Invalid(
                    "its parts could not be translated".into(),
                ));
            }
            Self::lost_note(fr, lost, "part selections");
        } else {
            features = self.features_param(f, fr)?;
        }
        let plane = match refs::picks(param(f, "mirrorPlane")).into_iter().next() {
            Some(p) => match self.plane_ref(&p) {
                Some(pl) => Some(MirrorPlane::Plane(pl)),
                None => match p {
                    Pick::Query(q) => self.face_of(&q).map(MirrorPlane::Face),
                    _ => None,
                },
            },
            None => None,
        };
        let plane = plane.ok_or_else(|| {
            CommandError::Invalid("its mirror plane could not be translated".into())
        })?;
        let op = op_of(&Self::text(f, "operationType"));
        let mut lost = 0;
        let merge_scope = if op == BooleanOp::New {
            Vec::new()
        } else {
            self.parts_param(f, "booleanScope", &mut lost)
        };
        let x = MirrorFeature {
            mirror_type,
            parts,
            features,
            plane: Some(plane),
            op,
            merge_all: Self::flag(f, "defaultScope"),
            merge_scope,
            // Onshape's "Reapply features".
            reapply: Self::flag(f, "fullFeaturePattern"),
            ..MirrorFeature::default()
        };
        self.add(f, fid, "Mirror", FeatureKind::Mirror(x), fr)
    }

    /// The plane of the sketch a query's entity belongs to (a region or a curve of a sketch).
    pub(crate) fn sketch_plane(&self, q: &Q) -> Option<cadrs_sketch::PlaneRef> {
        let op = q.get("operationId").and_then(Q::as_str)?;
        let (map, _) = self.sketches.get(op_feature(op))?;
        let el = self.s.doc.element(self.el)?;
        el.features()
            .iter()
            .find(|x| x.id == map.feature)?
            .sketch()?
            .plane
    }

    /// Onshape's Draft, Neutral plane type: faces turned about where they meet a plane.
    pub(crate) fn draft(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if Self::text(f, "draftFeatureType") != "NEUTRAL_PLANE" {
            return Err(CommandError::Invalid(
                "parting line drafts are not imported yet".into(),
            ));
        }
        let neutral = match refs::picks(param(f, "neutralPlane")).into_iter().next() {
            Some(p) => match self.plane_ref(&p) {
                Some(pl) => Some(MirrorPlane::Plane(pl)),
                None => match p {
                    Pick::Query(q) => self
                        .face_of(&q)
                        .map(MirrorPlane::Face)
                        // A region of a sketch: the sketch's plane.
                        .or_else(|| self.sketch_plane(&q).map(MirrorPlane::Plane)),
                    _ => None,
                },
            },
            None => None,
        };
        let neutral = neutral.ok_or_else(|| {
            CommandError::Invalid("its neutral plane could not be translated".into())
        })?;
        let mut lost = 0;
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "draftFaces")) {
            let found = match p {
                Pick::Query(q) => self.faces_of(&q),
                _ => Vec::new(),
            };
            if found.is_empty() {
                lost += 1;
            }
            for face in found {
                if !faces.contains(&face) {
                    faces.push(face);
                }
            }
        }
        if faces.is_empty() {
            return Err(CommandError::Invalid(
                "its faces could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "face selections");
        let (angle, angle_expr) = self.quantity(f, "angle", Quantity::Angle)?;
        let x = cadrs_core::draft::DraftFeature {
            neutral: Some(neutral),
            faces,
            angle,
            angle_expr,
            flip: Self::flag(f, "pullDirection"),
            tangent_propagation: Self::flag(f, "tangentPropagation"),
            ..Default::default()
        };
        self.add(f, fid, "Draft", FeatureKind::Draft(x), fr)
    }

    /// A Split of parts by a plane or a face (Onshape's Split, Part type).
    pub(crate) fn split(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if Self::text(f, "splitType") == "FACE" {
            return self.split_faces(f, fid, fr);
        }
        if Self::text(f, "splitType") != "PART" {
            return Err(CommandError::Invalid(format!(
                "{} splits are not imported yet",
                Self::text(f, "splitType").to_lowercase()
            )));
        }
        let mut lost = 0;
        let parts = self.parts_param(f, "targets", &mut lost);
        if parts.is_empty() {
            return Err(CommandError::Invalid(
                "its parts could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "part selections");
        let tool = match refs::picks(param(f, "tool")).into_iter().next() {
            Some(p) => match self.plane_ref(&p) {
                Some(pl) => Some(SplitToolRef::Plane(pl)),
                None => match p {
                    Pick::Query(q) => self.face_of(&q).map(SplitToolRef::Face),
                    _ => None,
                },
            },
            None => None,
        };
        let tool =
            tool.ok_or_else(|| CommandError::Invalid("its tool could not be translated".into()))?;
        let x = SplitFeature {
            parts,
            tool: Some(tool),
            split_type: SplitType::Part,
            keep_tools: Self::flag(f, "keepTools"),
            trim: Self::flag(f, "useTrimmed"),
            keep_both: Self::flag(f, "keepBothSides"),
            flip: !Self::flag(f, "keepFront"),
            ..SplitFeature::default()
        };
        self.add(f, fid, "Split", FeatureKind::Split(x), fr)
    }

    /// A Split of faces (Onshape's Face type) by a curve feature's curve, a plane or a face.
    fn split_faces(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let mut faces = Vec::new();
        for p in refs::picks(param(f, "faceTargets")) {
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
        let mut tool = None;
        for p in refs::picks(param(f, "faceTools")) {
            if let Some(pl) = self.plane_ref(&p) {
                tool = Some(SplitToolRef::Plane(pl));
                break;
            }
            let Pick::Query(q) = p else { continue };
            // A curve feature's body (a Projected curve).
            if q.get("entityType").and_then(Q::as_str) == Some("BODY")
                && let Some(op) = q.get("operationId").and_then(Q::as_str)
                && let Some(id) = self.features.get(op_feature(op))
            {
                tool = Some(SplitToolRef::Curve(*id));
                break;
            }
            if let Some(face) = self.face_of(&q) {
                tool = Some(SplitToolRef::Face(face));
                break;
            }
            // Curves of a sketch: the sketch (its curves swept through the faces).
            if let Some((sketch, _)) = self.sketch_curve(&q) {
                tool = Some(SplitToolRef::Sketch(sketch));
                break;
            }
        }
        let tool =
            tool.ok_or_else(|| CommandError::Invalid("its tool could not be translated".into()))?;
        if Self::text(f, "projectionType") != "NORMAL_TO_TARGET"
            && matches!(tool, SplitToolRef::Curve(_))
        {
            fr.notes
                .push("the curve split along its own projection direction".into());
        }
        Self::lost_note(fr, lost, "face selections");
        let x = SplitFeature {
            tool: Some(tool),
            split_type: SplitType::Face,
            faces,
            keep_tools: Self::flag(f, "keepToolSurfaces"),
            ..SplitFeature::default()
        };
        self.add(f, fid, "Split", FeatureKind::Split(x), fr)
    }

    pub(crate) fn pattern(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let circular = f["featureType"].as_str() == Some("circularPattern");
        let mut lost = 0;
        // What it copies: parts, features (those imported), or faces.
        let (pattern_type, mut parts, mut features, mut faces) = (
            Self::text(f, "patternType"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let pattern_type = match pattern_type.as_str() {
            "FEATURE" => {
                features = self.features_param(f, fr)?;
                PatternType::Feature
            }
            "FACE" => {
                faces = self.faces_param(f, "faces", &mut lost);
                if faces.is_empty() {
                    return Err(CommandError::Invalid(
                        "its faces could not be translated".into(),
                    ));
                }
                Self::lost_note(fr, lost, "face selections");
                PatternType::Face
            }
            _ => {
                parts = self.parts_param(f, "entities", &mut lost);
                if parts.is_empty() {
                    return Err(CommandError::Invalid(
                        "its parts could not be translated".into(),
                    ));
                }
                Self::lost_note(fr, lost, "part selections");
                PatternType::Part
            }
        };
        let mut x = PatternFeature {
            kind: if circular {
                PatternKind::Circular
            } else {
                PatternKind::Linear
            },
            pattern_type,
            parts,
            features,
            faces,
            // A feature pattern that builds each copy again, not a copy of what the seed made.
            reapply: pattern_type == PatternType::Feature && Self::flag(f, "fullFeaturePattern"),
            ..PatternFeature::default()
        };
        // (Only a part pattern has an operation: features and faces act on their own parts.)
        if pattern_type == PatternType::Part {
            x.op = op_of(&Self::text(f, "operationType"));
        }
        x.first.count = self.count(f, "instanceCount")?;
        x.first.count_expr = self.count_expr(f, "instanceCount", x.first.count);
        x.first.flip = Self::flag(f, "oppositeDirection");
        if circular {
            let axis = match self.axis_param(f, "axis") {
                Some(a) => Some(a),
                // A mate connector, possibly one made in the dialog (a subfeature).
                None => {
                    let subs: HashMap<String, Value> = f["subFeatures"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|s| Some((s["featureId"].as_str()?.to_string(), s.clone())))
                        .collect();
                    self.connector_ref(f, "axis", &subs, fr)
                        .map(AxisRef::Connector)
                }
            };
            x.axis =
                Some(axis.ok_or_else(|| {
                    CommandError::Invalid("its axis could not be translated".into())
                })?);
            (x.angle, x.angle_expr) = self.quantity(f, "angle", Quantity::Angle)?;
            x.equal_spacing = Self::flag(f, "equalSpace");
        } else {
            x.first.direction = Some(self.direction_param(f, "directionOne").ok_or_else(|| {
                CommandError::Invalid("its direction could not be translated".into())
            })?);
            (x.first.distance, x.first.distance_expr) =
                self.quantity(f, "distance", Quantity::Length)?;
            // Onshape's Centered puts `count - 1` instances on each side of the seed (its
            // instances are named -1, 1, …); cadrs's spreads `count` instances in all about it.
            let centered = |d: &mut cadrs_core::pattern::LinearDirection| {
                d.centered = true;
                d.count = 2 * d.count - 1;
            };
            if Self::flag(f, "isCentered") {
                centered(&mut x.first);
            }
            if Self::flag(f, "hasSecondDir") {
                x.second_on = true;
                x.second.direction = self.direction_param(f, "directionTwo");
                (x.second.distance, x.second.distance_expr) =
                    self.quantity(f, "distanceTwo", Quantity::Length)?;
                x.second.count = self.count(f, "instanceCountTwo")?;
                x.second.count_expr = self.count_expr(f, "instanceCountTwo", x.second.count);
                x.second.flip = Self::flag(f, "oppositeDirectionTwo");
                if Self::flag(f, "isCenteredTwo") {
                    centered(&mut x.second);
                }
            }
        }
        if x.op != BooleanOp::New {
            let mut lost = 0;
            x.merge_scope = self.parts_param(f, "booleanScope", &mut lost);
            x.merge_all = Self::flag(f, "defaultScope");
        }
        // Along an edge: which way the edge runs is Onshape's to choose and isn't in the
        // document, so the other way is tried too.
        let other = (!circular
            && !x.first.centered
            && matches!(x.first.direction, Some(DirectionRef::Edge(_))))
        .then(|| {
            let mut o = x.clone();
            o.first.flip = !o.first.flip;
            o
        });
        let label = if circular {
            "Circular pattern"
        } else {
            "Linear pattern"
        };
        let moved: Vec<_> = x.parts.iter().chain(&x.merge_scope).copied().collect();
        let as_read = x.clone();
        self.add(f, fid, label, FeatureKind::Pattern(x), fr)?;
        if let Some(other) = other {
            self.settle(
                fid,
                FeatureKind::Pattern(as_read),
                FeatureKind::Pattern(other),
                moved,
                label,
            )?;
        }
        Ok(())
    }
}

impl PartStudio<'_> {
    /// What a mate connector origin (or axis) query picks: a sketch point or curve, a face or
    /// an edge of the model.
    fn connector_origin(&mut self, q: &Q) -> Option<ConnectorOrigin> {
        if q.get("queryType").and_then(Q::as_str) == Some("SKETCH_ENTITY") {
            let sketch = op_feature(q.get("operationId")?.as_str()?);
            let (map, _) = self.sketches.get(sketch)?;
            let id = q.get("sketchEntityId")?.as_str()?;
            if let Some(p) = map.points.get(id) {
                return Some(ConnectorOrigin::SketchPoint {
                    sketch: map.feature,
                    point: *p,
                });
            }
            return map.curves.get(id).map(|c| ConnectorOrigin::SketchCurve {
                sketch: map.feature,
                curve: *c,
            });
        }
        // A sketch region bounded by one circle: the circle (its centre is the region's).
        if q.get("queryType").and_then(Q::as_str) == Some("IMPRINT")
            && q.get("entityType").and_then(Q::as_str) == Some("FACE")
            && let [region] = self.region_of(q).as_slice()
            && let [curve] = region.curves.as_slice()
            && self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(region.sketch))
                .and_then(|f| f.sketch())
                .and_then(|s| s.geometry.curves.get(*curve))
                .is_some_and(|c| matches!(c.kind, cadrs_sketch::CurveKind::Circle { .. }))
        {
            return Some(ConnectorOrigin::SketchCurve {
                sketch: region.sketch,
                curve: *curve,
            });
        }
        // Any other sketch region: the region (its centre is where Onshape's connector is).
        if q.get("queryType").and_then(Q::as_str) == Some("IMPRINT")
            && q.get("entityType").and_then(Q::as_str) == Some("FACE")
            && let [region] = self.region_of(q).as_slice()
        {
            return Some(ConnectorOrigin::SketchRegion {
                sketch: region.sketch,
                seed: region.seed,
            });
        }
        // A region bounded by the edges of a face the sketch lies on: that face, which is the
        // sketch's region in Onshape (a point of it in the sketch says which).
        if q.get("queryType").and_then(Q::as_str) == Some("IMPRINT")
            && q.get("entityType").and_then(Q::as_str) == Some("FACE")
            && let Some(sketch) = q
                .get("operationId")
                .and_then(Q::as_str)
                .and_then(|o| self.sketches.get(op_feature(o)))
                .map(|(map, _)| map.feature)
            && let Some(frame) = self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(sketch))
                .and_then(|f| f.sketch())
                .and_then(|s| s.plane)
                .map(|p| p.frame())
        {
            let mut notes = Vec::new();
            match self.face_region(q, &mut notes) {
                Some(crate::import::FaceOrRegion::Face(face)) => {
                    return Some(ConnectorOrigin::SketchRegion {
                        sketch,
                        seed: frame.to_sketch(face.seed),
                    });
                }
                Some(crate::import::FaceOrRegion::Region(r)) => {
                    return Some(ConnectorOrigin::SketchRegion {
                        sketch: r.sketch,
                        seed: r.seed,
                    });
                }
                None => {}
            }
        }
        let parts = self.parts();
        let model = self.model(&parts);
        match q.get("entityType").and_then(Q::as_str) {
            Some("FACE") => model.face(q).map(ConnectorOrigin::Face),
            Some("EDGE") => model.edges(q).into_iter().next().map(ConnectorOrigin::Edge),
            Some("VERTEX") => model.vertex(q).map(ConnectorOrigin::Vertex),
            _ => None,
        }
    }

    fn connector_param(&mut self, f: &Value, id: &str) -> Option<ConnectorOrigin> {
        let pick = refs::picks(param(f, id)).into_iter().next()?;
        if pick.is_origin() {
            return Some(ConnectorOrigin::Origin);
        }
        match pick {
            Pick::Query(q) => {
                let r = self
                    .connector_origin(&q)
                    .or_else(|| self.connector_by_geometry(f, id));
                if r.is_none() && std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                    let parts = self.parts();
                    let found = self.model(&parts).eval(&q);
                    eprintln!(
                        "CONNECTOR {} {id} | {} → {} entities",
                        f["name"],
                        self.describe(&q),
                        found.len()
                    );
                    let op = q
                        .get("operationId")
                        .and_then(Q::as_str)
                        .map(op_feature)
                        .and_then(|o| self.features.get(o))
                        .map(|f| f.0);
                    for p in &parts {
                        for face in &p.solid.faces {
                            if Some(face.name.op) == op {
                                eprintln!("      face of op: {:?}", face.name.origin);
                            }
                        }
                    }
                }
                r
            }
            _ => None,
        }
    }

    pub(crate) fn mate_connector(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if Self::text(f, "originType") != "ON_ENTITY" {
            return Err(CommandError::Invalid(format!(
                "origin type {} not imported yet",
                Self::text(f, "originType")
            )));
        }
        let origin = self
            .connector_param(f, "originQuery")
            .ok_or_else(|| CommandError::Invalid("its origin could not be translated".into()))?;
        let mut x = MateConnectorFeature {
            origin: Some(origin),
            ..MateConnectorFeature::default()
        };
        // On a sketch line, Onshape's connector has Z along the line (cadrs's implicit one has
        // the sketch's axes): align it.
        if let ConnectorOrigin::SketchCurve { sketch, curve } = origin
            && self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(sketch))
                .and_then(|f| f.sketch())
                .and_then(|s| s.geometry.curves.get(curve))
                .is_some_and(|c| matches!(c.kind, cadrs_sketch::CurveKind::Line { .. }))
        {
            x.alignment = Some(DirectionRef::SketchLine { sketch, curve });
        }
        if Self::flag(f, "realign") {
            x.realign = true;
            x.primary_axis = self.connector_param(f, "primaryAxisQuery");
            x.secondary_axis = self.connector_param(f, "secondaryAxisQuery");
        }
        let mut lost = 0;
        if let Some(owner) = self.parts_param(f, "ownerPart", &mut lost).first() {
            x.owner_on = true;
            x.owner = Some(*owner);
        }
        x.flip_primary = Self::flag(f, "flipPrimary");
        x.reorient = match Self::text(f, "secondaryAxisType").as_str() {
            "PLUS_Y" => 1,
            "MINUS_X" => 2,
            "MINUS_Y" => 3,
            _ => 0,
        };
        // An axis along an edge runs the way Onshape has the edge (its start to its end), cadrs's
        // the way its own edge happens to: where Onshape's model says they differ, the
        // connector is turned to Onshape's (Z reversed is its flip; X reversed a half turn).
        let primary = x
            .primary_axis
            .is_some_and(|o| self.edge_against_onshape(fid, &o) == Some(true));
        let secondary = x
            .secondary_axis
            .is_some_and(|o| self.edge_against_onshape(fid, &o) == Some(true));
        if primary {
            x.flip_primary = !x.flip_primary;
        }
        if secondary {
            x.reorient = (x.reorient + 2) % 4;
        }
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() && (primary || secondary) {
            eprintln!(
                "CONNECTOR {}: axis edges against Onshape's: primary {primary}, secondary {secondary}",
                f["name"]
            );
        }
        x.move_on = Self::flag(f, "transform");
        if x.move_on {
            for (i, id) in ["translationX", "translationY", "translationZ"]
                .iter()
                .enumerate()
            {
                (x.offset[i], x.offset_expr[i]) = self.quantity(f, id, Quantity::Length)?;
            }
            (x.rotation, x.rotation_expr) = self.quantity(f, "rotation", Quantity::Angle)?;
            if Self::text(f, "rotationType") != "ABOUT_Z" {
                fr.notes.push(format!(
                    "rotation {} imported as about Z",
                    Self::text(f, "rotationType")
                ));
            }
        }
        // The point Onshape inferred on the entity (a face's corner): the second origin query.
        let inferred = param(f, "secondaryOriginQuery")
            .and_then(|p| p["queries"].as_array())
            .is_some_and(|a| !a.is_empty());
        if inferred {
            x.at = self.connector_param(f, "secondaryOriginQuery");
        }
        // On a sketch point alone, Onshape's connector has the Part Studio's axes (cadrs's
        // implicit one has the sketch's): the origin's axes, at the point. (piboxv7's Mate
        // connector 4, on a point of a sketch on Front: the screws Transform 12 moves onto it
        // stand up.)
        if let ConnectorOrigin::SketchPoint { .. } = origin
            && !inferred
            && !x.realign
        {
            x.origin = Some(ConnectorOrigin::Origin);
            x.at = Some(origin);
        }
        if Self::text(f, "entityInferenceType") == "POINT"
            && x.at.is_none()
            && !matches!(
                origin,
                ConnectorOrigin::SketchPoint { .. } | ConnectorOrigin::Vertex(_)
            )
        {
            fr.notes.push(
                "placed at cadrs's implicit point of the entity (Onshape picked a point on it)"
                    .into(),
            );
        }
        // (Its frame, to compare with Onshape's `evMateConnector`.)
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            let parts = self.parts();
            let features = self
                .s
                .doc
                .element(self.el)
                .map(|e| e.features().to_vec())
                .unwrap_or_default();
            match x.frame(&features, &parts) {
                Ok(c) => eprintln!(
                    "CONNECTOR {} frame at {:.3?} x {:.3?} z {:.3?}",
                    f["name"],
                    c.origin,
                    c.u,
                    c.normal()
                ),
                Err(e) => eprintln!("CONNECTOR {} no frame: {e}", f["name"]),
            }
        }
        self.add(f, fid, "Mate connector", FeatureKind::MateConnector(x), fr)
    }

    /// A Plane (`cPlane`). A point Onshape made in its dialog (an "Edge point" subfeature)
    /// becomes the point along that edge.
    pub(crate) fn plane(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let kind = match Self::text(f, "cplaneType").as_str() {
            "OFFSET" => PlaneType::Offset,
            "PLANE_POINT" => PlaneType::PlanePoint,
            "LINE_ANGLE" => PlaneType::LineAngle,
            "LINE_POINT" => PlaneType::PointNormal,
            "THREE_POINT" => PlaneType::ThreePoint,
            "MID_PLANE" => PlaneType::MidPlane,
            "CURVE_POINT" => PlaneType::CurvePoint,
            t => {
                return Err(CommandError::Invalid(format!(
                    "plane type {t} not imported yet"
                )));
            }
        };
        let subs: HashMap<&str, &Value> = f["subFeatures"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["featureId"].as_str()?, s)))
            .collect();
        let queries = param(f, "entities")
            .and_then(|p| p["queries"].as_array())
            .cloned()
            .unwrap_or_default();
        let picks = refs::picks(param(f, "entities"));
        let mut entities = Vec::new();
        let mut lost = 0;
        for (q, pick) in queries.iter().zip(&picks) {
            match self.plane_entity(q, pick, &subs) {
                Some(e) => entities.push(e),
                None => lost += 1,
            }
        }
        // A plane missing one of its entities would be built somewhere else.
        if lost > 0 {
            return Err(CommandError::Invalid(format!(
                "{lost} of its {} entities could not be translated",
                queries.len()
            )));
        }
        let mut x = PlaneFeature {
            kind,
            entities,
            flip: Self::flag(f, "oppositeDirection"),
            flip_normal: Self::flag(f, "flipNormal"),
            flip_alignment: Self::flag(f, "flipAlignment"),
            ..PlaneFeature::default()
        };
        // Onshape's Line angle plane by a reference plane faces against that plane's normal
        // (three planes of "Frames - Cut List", f2db7b31…, by their sketches' matrices: by
        // Front, whose normal is -Y, it faces +Y); cadrs's faces along it.
        if kind == PlaneType::LineAngle
            && x.entities
                .iter()
                .any(|e| matches!(e, PlaneEntity::Plane(_) | PlaneEntity::Face(_)))
        {
            x.flip_normal = !x.flip_normal;
        }
        // Onshape keeps both values whatever the type; only the type's own one must evaluate.
        match self.quantity(f, "offset", Quantity::Length) {
            Ok(v) => (x.offset, x.offset_expr) = v,
            Err(e) if kind == PlaneType::Offset => return Err(e),
            Err(_) => {}
        }
        match self.quantity(f, "angle", Quantity::Angle) {
            Ok(v) => (x.angle, x.angle_expr) = v,
            Err(e) if kind == PlaneType::LineAngle => return Err(e),
            Err(_) => {}
        }
        if let Some(why) = x.problem() {
            return Err(CommandError::Invalid(format!(
                "its entities don't fit the plane type: {why}"
            )));
        }
        self.add(f, fid, "Plane", FeatureKind::Plane(x.clone()), fr)?;
        // Which way it faces, by a sketch drawn on it: as Onshape's (a three point plane's
        // normal, say, follows the order Onshape evaluates its points in).
        if self.faces_against_its_sketch(fid) == Some(true) {
            x.flip_normal = !x.flip_normal;
            let id = self.feature_id(fid);
            if let Some(mut feature) = self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(id))
                .cloned()
            {
                feature.kind = FeatureKind::Plane(x);
                self.s.run(&cadrs_core::commands::ReplaceFeature {
                    element: self.el,
                    feature,
                    label: "Flip plane".into(),
                })?;
                self.built = None;
                self.parts();
            }
        }
        Ok(())
    }

    /// Whether the Plane feature `fid`, as built, faces the other way than the first Onshape
    /// sketch drawn on it does (`None` with no such sketch, or if they are not one plane).
    fn faces_against_its_sketch(&mut self, fid: &str) -> Option<bool> {
        let id = *self.features.get(fid)?;
        self.parts();
        let frame = *self.built.as_ref()?.1.planes.get(&id)?;
        let (features, sketches) = (self.raw.features()?, self.raw.sketches()?);
        let op = format!("{fid}.planeOp");
        for f in features["features"].as_array()? {
            if f["featureType"].as_str() != Some("newSketch") {
                continue;
            }
            let on_it = refs::picks(param(f, "sketchPlane")).iter().any(|p| {
                matches!(p, Pick::Query(q) if q.get("operationId").and_then(Q::as_str) == Some(&op))
            });
            if !on_it {
                continue;
            }
            let solved = crate::sketch::Solved::find(&sketches, f["featureId"].as_str()?)?;
            let (n, o) = crate::sketch::world_plane(&solved)?;
            let fnrm = frame.normal();
            let dot = fnrm[0] * n[0] + fnrm[1] * n[1] + fnrm[2] * n[2];
            let off = (0..3)
                .map(|k| (o[k] - frame.origin[k]) * fnrm[k])
                .sum::<f64>()
                .abs();
            if dot.abs() < 1.0 - 1e-6 || off > 1e-4 {
                return None;
            }
            return Some(dot < 0.0);
        }
        None
    }

    /// What one of a Plane's entity queries picks (`q` the query as Onshape stores it, `subs`
    /// the Plane's subfeatures by id).
    fn plane_entity(
        &mut self,
        q: &Value,
        pick: &Pick,
        subs: &HashMap<&str, &Value>,
    ) -> Option<PlaneEntity> {
        if let Some(p) = self.plane_ref(pick) {
            return Some(PlaneEntity::Plane(p));
        }
        if pick.is_origin() {
            return Some(PlaneEntity::Origin);
        }
        // A point made in the dialog: `qCreatedBy(id + "<subfeature>", EntityType.VERTEX)`.
        let qs = q["queryString"].as_str().unwrap_or_default();
        if let Some(i) = qs.find("id + \"") {
            let sub = subs.get(qs[i + 6..].split('"').next()?)?;
            return self.edge_point(sub);
        }
        let Pick::Query(q) = pick else { return None };
        Some(match self.connector_origin(q)? {
            ConnectorOrigin::Origin => PlaneEntity::Origin,
            ConnectorOrigin::Face(f) => PlaneEntity::Face(f),
            ConnectorOrigin::Edge(e) => PlaneEntity::Edge(e),
            ConnectorOrigin::Vertex(v) => PlaneEntity::Vertex(v),
            ConnectorOrigin::SketchPoint { sketch, point } => {
                PlaneEntity::SketchPoint { sketch, point }
            }
            ConnectorOrigin::SketchCurve { sketch, curve } => {
                PlaneEntity::SketchCurve { sketch, curve }
            }
            // (A plane has no sketch region entity.)
            ConnectorOrigin::SketchRegion { .. } => return None,
        })
    }

    /// An "Edge point" (a `cPoint` subfeature): the point a fraction `parameter` along its
    /// edge.
    fn edge_point(&mut self, sub: &Value) -> Option<PlaneEntity> {
        if sub["featureType"].as_str() != Some("cPoint") {
            return None;
        }
        let Pick::Query(q) = refs::picks(param(sub, "entities")).into_iter().next()? else {
            return None;
        };
        let t = eval_expr(&Self::expr(sub, "parameter"), Quantity::Count, &self.vars)?;
        let parts = self.parts();
        let edge = self.model(&parts).edges(&q).into_iter().next()?;
        Some(PlaneEntity::EdgePoint { edge, t })
    }

    pub(crate) fn delete_bodies(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut lost = 0;
        let parts = self.parts_param(f, "entities", &mut lost);
        if parts.is_empty() {
            return Err(CommandError::Invalid(
                "its parts could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost, "part selections");
        self.add(
            f,
            fid,
            "Delete part",
            FeatureKind::DeletePart(cadrs_core::document::DeletePartFeature { parts }),
            fr,
        )
    }
}

impl PartStudio<'_> {
    pub(crate) fn loft(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let mut x = LoftFeature::default();
        let surface = Self::text(f, "bodyType") == "SURFACE";
        x.body = if surface {
            BodyType::Surface
        } else {
            BodyType::Solid
        };
        if surface {
            // A surface's Add joins it to the surfaces it meets edge to edge.
            x.op = match Self::text(f, "surfaceOperationType").as_str() {
                "ADD" => BooleanOp::Add,
                _ => BooleanOp::New,
            };
        } else {
            x.op = op_of(&Self::text(f, "operationType"));
        }
        let items: Vec<Value> = param(f, "sheetProfilesArray")
            .and_then(|p| p["items"].as_array())
            .cloned()
            .unwrap_or_default();
        // (A solid loft's profiles are the sheet profiles alone, a point among them too: its
        // wire profiles are what a surface loft of the same feature had, kept but not used.)
        let wires: Vec<Value> = param(f, "wireProfilesArray")
            .and_then(|p| p["items"].as_array())
            .filter(|_| surface)
            .cloned()
            .unwrap_or_default();
        let mut lost = 0;
        if surface && !wires.is_empty() {
            // Curves (or points, first and last).
            for item in &wires {
                let picks = refs::picks(param(item, "wireProfileEntities"));
                if let [Pick::Query(q)] = &picks[..]
                    && q.get("entityType").and_then(Q::as_str) == Some("VERTEX")
                {
                    let parts = self.parts();
                    let v = self.model(&parts).vertex(q).ok_or_else(|| {
                        CommandError::Invalid("a point profile could not be translated".into())
                    })?;
                    x.profiles.push(LoftProfile::Vertex(v));
                    continue;
                }
                let curves = self.curve_refs(picks, &mut lost);
                if curves.is_empty() {
                    return Err(CommandError::Invalid(
                        "a curve profile could not be translated".into(),
                    ));
                }
                x.profiles.push(LoftProfile::Wire(curves));
            }
            if param(f, "addGuides").and_then(|p| p["value"].as_bool()) != Some(false) {
                for item in param(f, "guidesArray")
                    .and_then(|p| p["items"].as_array())
                    .cloned()
                    .unwrap_or_default()
                {
                    let curves =
                        self.curve_refs(refs::picks(param(&item, "guideEntities")), &mut lost);
                    if curves.is_empty() {
                        return Err(CommandError::Invalid(
                            "a guide could not be translated".into(),
                        ));
                    }
                    if Self::text(&item, "guideDerivativeType") != "DEFAULT"
                        && !Self::text(&item, "guideDerivativeType").is_empty()
                    {
                        fr.notes.push("guide tangency not imported".into());
                    }
                    x.guides.push(curves);
                }
            }
        }
        for item in &items {
            let mut regions: Vec<(FeatureId, cadrs_core::document::RegionRef)> = Vec::new();
            let mut profile = None;
            for p in refs::picks(param(item, "sheetProfileEntities")) {
                match p {
                    Pick::WholeSketch(s, _) => {
                        profile = self.features.get(&s).map(|id| LoftProfile::Sketch(*id))
                    }
                    Pick::Query(q) => {
                        let rs = self.region_of(&q);
                        if !rs.is_empty() {
                            regions.extend(rs.into_iter().map(|r| (r.sketch, r)));
                        } else if let Some(point) = self.point_profile(&q) {
                            profile = Some(point);
                        } else if let Some(face) = self.face_of(&q) {
                            profile = Some(LoftProfile::Face(face));
                        }
                    }
                    Pick::Opaque(_) => {}
                }
            }
            if let Some((sketch, _)) = regions.first() {
                let sketch = *sketch;
                profile = Some(LoftProfile::Regions {
                    sketch,
                    regions: regions.into_iter().map(|(_, r)| r).collect(),
                });
            }
            if wires.is_empty() || profile.is_some() {
                x.profiles.push(profile.ok_or_else(|| {
                    CommandError::Invalid("a profile could not be translated".into())
                })?);
            }
        }
        if x.profiles.len() < 2 {
            return Err(CommandError::Invalid("fewer than two profiles".into()));
        }
        // End conditions (Match tangent of a curve profile: to the faces picked along it).
        for (end, key) in [(0, "start"), (1, "end")] {
            let condition = match Self::text(f, &format!("{key}Condition")).as_str() {
                "" | "DEFAULT" => LoftCondition::None,
                "NORMAL_TO_PROFILE" => LoftCondition::NormalToProfile,
                "TANGENT_TO_PROFILE" => LoftCondition::TangentToProfile,
                "MATCH_TANGENT" => LoftCondition::MatchTangent,
                "MATCH_CURVATURE" => LoftCondition::MatchCurvature,
                other => {
                    fr.notes
                        .push(format!("{key} condition {other} not imported"));
                    LoftCondition::None
                }
            };
            let (m, m_expr) = self
                .quantity(f, &format!("{key}Magnitude"), Quantity::Count)
                .unwrap_or((1.0, "1".into()));
            let mut faces = Vec::new();
            let cap = |s: &str| format!("{}{}", s[..1].to_uppercase(), &s[1..]);
            for p in refs::picks(param(f, &format!("adjacentFaces{}", cap(key)))) {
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
            if end == 0 {
                x.start = condition;
                (x.start_magnitude, x.start_magnitude_expr) = (m, m_expr);
                x.start_faces = faces;
            } else {
                x.end = condition;
                (x.end_magnitude, x.end_magnitude_expr) = (m, m_expr);
                x.end_faces = faces;
            }
        }
        if !x.through_curves()
            && (x.start == LoftCondition::MatchTangent || x.end == LoftCondition::MatchTangent)
        {
            fr.notes
                .push("match tangent of face profiles not imported".into());
            if x.start == LoftCondition::MatchTangent {
                x.start = LoftCondition::None;
            }
            if x.end == LoftCondition::MatchTangent {
                x.end = LoftCondition::None;
            }
        }
        if !x.through_curves()
            && param(f, "guidesArray")
                .and_then(|p| p["items"].as_array())
                .is_some_and(|a| !a.is_empty())
        {
            fr.notes.push("guides not imported".into());
        }
        if x.op != BooleanOp::New {
            if surface {
                x.merge_scope = self.parts_param(f, "booleanSurfaceScope", &mut lost);
                x.merge_all = Self::flag(f, "defaultSurfaceScope") || x.merge_scope.is_empty();
            } else {
                x.merge_scope = self.parts_param(f, "booleanScope", &mut lost);
                x.merge_all = Self::flag(f, "defaultScope");
            }
        }
        Self::lost_note(fr, lost, "selections");
        self.add(f, fid, "Loft", FeatureKind::Loft(x), fr)
    }

    /// The curves a parameter picks, as path references: sketch curves, part edges, or a curve
    /// feature's curve (a Helix, a Projected curve).
    pub(crate) fn curve_refs(&mut self, picks: Vec<Pick>, lost: &mut usize) -> Vec<PathRef> {
        let parts = self.parts();
        let mut out: Vec<PathRef> = Vec::new();
        let push = |out: &mut Vec<PathRef>, p: PathRef| {
            if !out.contains(&p) {
                out.push(p);
            }
        };
        for p in picks {
            let Pick::Query(q) = p else {
                *lost += 1;
                continue;
            };
            if q.get("entityType").and_then(Q::as_str) == Some("BODY")
                && let Some(op) = q.get("operationId").and_then(Q::as_str)
                && let Some(id) = self.features.get(op_feature(op))
            {
                push(&mut out, PathRef::Curve(*id));
                continue;
            }
            if let Some((sketch, curve)) = self.sketch_curve(&q) {
                push(&mut out, PathRef::SketchCurve { sketch, curve });
                continue;
            }
            let found = self.model(&parts).edges(&q);
            let found = self.surface_cap_edges(&q, &parts, found);
            if found.is_empty() {
                *lost += 1;
            }
            if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
                eprintln!("CURVEREF {} edges | {}", found.len(), self.describe(&q));
                for e in &found {
                    eprintln!("    {:?}", e.seed);
                }
            }
            for e in found {
                push(&mut out, PathRef::Edge(e));
            }
        }
        out
    }
}

impl PartStudio<'_> {
    /// A mate connector a Transform (or other feature) parameter picks: a Mate connector
    /// feature, possibly one stored inside the feature itself (Onshape keeps connectors made in
    /// a dialog as subfeatures; they are imported as Mate connector features just before it).
    fn connector_ref(
        &mut self,
        f: &Value,
        id: &str,
        subs: &HashMap<String, Value>,
        fr: &mut FeatureReport,
    ) -> Option<ConnectorRef> {
        let p = param(f, id)?;
        let q = p["queries"].as_array()?.first()?;
        let qs = q["queryString"].as_str().unwrap_or_default();
        // `qCreatedBy(id + "<feature>", …)` or a query on `<feature>.mateConnectorOp`.
        let fid = if let Some(i) = qs.find("id + \"") {
            qs[i + 6..].split('"').next().map(String::from)
        } else {
            match crate::query::decode(qs).ok().flatten() {
                Some(v) => v
                    .get("operationId")
                    .and_then(Q::as_str)
                    .map(|o| op_feature(o).to_string()),
                None => None,
            }
        }?;
        if let Some(id) = self.features.get(&fid) {
            return Some(ConnectorRef::Feature(*id));
        }
        let sub = subs.get(&fid)?.clone();
        let mut sr = FeatureReport {
            name: sub["name"].as_str().unwrap_or_default().into(),
            kind: "mateConnector".into(),
            outcome: Outcome::Full,
            notes: Vec::new(),
        };
        match self.mate_connector(&sub, &fid, &mut sr) {
            Ok(()) => self.features.get(&fid).map(|id| ConnectorRef::Feature(*id)),
            Err(e) => {
                fr.notes
                    .push(format!("its mate connector could not be imported: {e}"));
                None
            }
        }
    }

    pub(crate) fn transform(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let kind = Self::text(f, "transformType");
        // Onshape's enum says TRANSFORM_MATE_CONNECTORS; cadrs keeps the singular.
        let t = TransformType::from_onshape(kind.trim_end_matches('S'))
            .or_else(|| TransformType::from_onshape(&kind))
            .ok_or_else(|| {
                CommandError::Invalid(format!("transform type {kind} not imported yet"))
            })?;
        let mut lost = 0;
        let parts = self.parts_param(f, "entities", &mut lost);
        // Mate connectors (a feature's, or a Transform's copy of one) are transformed too.
        let connectors = if parts.is_empty() {
            self.connector_entities(f)
        } else {
            Vec::new()
        };
        if parts.is_empty() && connectors.is_empty() {
            return Err(CommandError::Invalid(
                "its parts could not be translated".into(),
            ));
        }
        Self::lost_note(fr, lost.saturating_sub(connectors.len()), "part selections");
        let subs: HashMap<String, Value> = f["subFeatures"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["featureId"].as_str()?.to_string(), s.clone())))
            .collect();
        let mut x = TransformFeature::new(t);
        x.parts = parts;
        x.connectors = connectors;
        x.copy = Self::flag(f, "makeCopy");
        x.flip = Self::flag(f, "oppositeDirection");
        let missing =
            |what: &str| CommandError::Invalid(format!("its {what} could not be translated"));
        match t {
            TransformType::TranslateXyz => {
                (x.dx, x.dx_expr) = self.quantity(f, "dx", Quantity::Length)?;
                (x.dy, x.dy_expr) = self.quantity(f, "dy", Quantity::Length)?;
                (x.dz, x.dz_expr) = self.quantity(f, "dz", Quantity::Length)?;
            }
            TransformType::Rotate => {
                x.axis = Some(
                    self.axis_param(f, "transformAxis")
                        .ok_or_else(|| missing("axis"))?,
                );
                (x.angle, x.angle_expr) = self.quantity(f, "angle", Quantity::Angle)?;
            }
            TransformType::TranslateByDistance => {
                x.direction = Some(
                    self.direction_param(f, "transformDirection")
                        .or_else(|| self.direction_param(f, "transformAxis"))
                        .ok_or_else(|| missing("direction"))?,
                );
                (x.distance, x.distance_expr) = self.quantity(f, "distance", Quantity::Length)?;
            }
            TransformType::TranslateByLine => {
                let line = self
                    .direction_param(f, "transformLine")
                    .or_else(|| self.direction_param(f, "transformAxis"));
                x.line = Some(match line {
                    Some(line) => line,
                    None => {
                        let (line, flip) = self
                            .solve_translation_line(&x)
                            .ok_or_else(|| missing("line"))?;
                        x.flip = flip;
                        fr.notes.push("its line is an imported entity Onshape names by its own tag: an edge that carries the parts to where Onshape's final model has them".into());
                        line
                    }
                });
            }
            TransformType::MateConnectors => {
                x.from = Some(
                    self.connector_ref(f, "baseConnector", &subs, fr)
                        .ok_or_else(|| missing("base mate connector"))?,
                );
                x.to = Some(
                    self.connector_ref(f, "destinationConnector", &subs, fr)
                        .ok_or_else(|| missing("destination mate connector"))?,
                );
                x.flip_primary = Self::flag(f, "oppositeDirectionMateAxis");
                x.secondary = SecondaryAxis::from_onshape(&Self::text(f, "secondaryAxisType"))
                    .unwrap_or_default();
                self.solve_base_connector(&x);
            }
            TransformType::ScaleUniformly | TransformType::ScaleXyz => {
                if !param(f, "uniform")
                    .and_then(|p| p["value"].as_bool())
                    .unwrap_or(true)
                {
                    // Onshape's non-uniform scale: a factor along each axis (cadrs' Scale by
                    // XYZ).
                    x.transform_type = TransformType::ScaleXyz;
                    for (i, name) in ["xScale", "yScale", "zScale"].into_iter().enumerate() {
                        (x.scale_xyz[i], x.scale_xyz_expr[i]) =
                            self.quantity(f, name, Quantity::Count)?;
                    }
                } else {
                    (x.scale, x.scale_expr) = self.quantity(f, "scale", Quantity::Count)?;
                }
                if param(f, "scalePoint")
                    .and_then(|p| p["queries"].as_array())
                    .is_some_and(|a| !a.is_empty())
                {
                    x.scale_point = Some(
                        self.connector_ref(f, "scalePoint", &subs, fr)
                            .ok_or_else(|| missing("scale point"))?,
                    );
                }
            }
            TransformType::CopyInPlace => {}
        }
        // A rotation about an edge or a face's axis turns about its direction, which is
        // Onshape's to choose and isn't in the document: the other way round is tried too.
        let other = (t == TransformType::Rotate
            && matches!(x.axis, Some(AxisRef::Edge(_) | AxisRef::Face(_))))
        .then(|| TransformFeature {
            flip: !x.flip,
            ..x.clone()
        });
        let as_read = x.clone();
        self.add(f, fid, "Transform", FeatureKind::Transform(x), fr)?;
        if let Some(other) = other {
            self.settle_rotation(fid, as_read, other)?;
        }
        Ok(())
    }
}

/// A reference parameter's `namespace`: `d<doc>::v<version>::e<element>::m<microversion>`, or
/// `e<element>::m<microversion>` within this document. Returns (document, element).
/// The namespace a Derived feature names its source Part Studio with: its `partStudio`
/// parameter's, or, as documents from before that parameter say it, its `buildFunction`'s.
pub(crate) fn derived_namespace(f: &Value) -> Option<&str> {
    ["partStudio", "buildFunction"].into_iter().find_map(|id| {
        let ns = param(f, id)?["namespace"].as_str()?;
        namespace_ref(ns).1.is_some().then_some(ns)
    })
}

pub(crate) fn namespace_ref(ns: &str) -> (Option<String>, Option<String>) {
    let mut doc = None;
    let mut el = None;
    for part in ns.split("::") {
        match part.split_at_checked(1) {
            Some(("d", rest)) => doc = Some(rest.to_string()),
            Some(("e", rest)) => el = Some(rest.to_string()),
            _ => {}
        }
    }
    (doc, el)
}

impl PartStudio<'_> {
    /// Onshape's Import (`importForeign`): the CAD file is a Blob tab of this document.
    pub(crate) fn import_foreign(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let ns = param(f, "blobData")
            .and_then(|p| p["namespace"].as_str())
            .unwrap_or_default();
        let (_, el) = namespace_ref(ns);
        let el = el.ok_or_else(|| CommandError::Invalid("no file reference".into()))?;
        let (name, bytes) = self
            .blob(&el)
            .ok_or_else(|| CommandError::Invalid(format!("the file (tab {el}) was not scraped")))?;
        let units = if Self::flag(f, "specifyUnits") {
            match Self::text(f, "unit").as_str() {
                "CENTIMETER" => Some(ImportUnit::Centimeter),
                "METER" => Some(ImportUnit::Meter),
                "INCH" => Some(ImportUnit::Inch),
                "FOOT" => Some(ImportUnit::Foot),
                _ => Some(ImportUnit::Millimeter),
            }
        } else {
            None
        };
        let id = self.feature_id(fid);
        self.s.run(&AddImport {
            element: self.el,
            feature: id,
            file_name: name,
            bytes: std::sync::Arc::new(bytes),
            y_axis_up: Self::flag(f, "yAxisIsUp"),
            units,
        })?;
        // Without Flatten, Onshape's Part Studio holds each distinct part of a STEP assembly
        // once, in its own coordinates (its assembly places them), and its assemblies' instances
        // are placed for that: read it the same way.
        let current = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(id))
            .and_then(|x| match &x.kind {
                FeatureKind::Import(x) => Some(x.clone()),
                _ => None,
            });
        if let Some(mut x) = current
            && !Self::flag(f, "flatten")
            && x.format == cadrs_core::import::ImportFormat::Step
        {
            x.structure = Some(cadrs_core::import::ImportMode::AtOrigin);
            self.s.run(&cadrs_core::commands::SetFeature {
                element: self.el,
                feature: id,
                kind: FeatureKind::Import(x),
                label: "Import".into(),
            })?;
        }
        self.finish_added(f, fid, id, fr)?;
        // "Create composite": the parts it made as one closed composite part, under its name.
        if Self::flag(f, "createComposite") {
            let members: Vec<PartId> = self
                .parts()
                .iter()
                .filter(|p| p.id.feature == id)
                .map(|p| p.id)
                .collect();
            if members.is_empty() {
                return Ok(());
            }
            let cid = self.feature_id(&format!("{fid}.composite"));
            self.s.run(&AddFeature {
                element: self.el,
                feature: cid,
                base_name: "Composite part".into(),
                kind: FeatureKind::Composite(cadrs_core::transform::CompositeFeature {
                    parts: members,
                    closed: true,
                }),
            })?;
            let name = Self::text(f, "compositeName");
            let made = self
                .parts()
                .iter()
                .find(|p| p.id.feature == cid)
                .map(|p| p.id);
            if let Some(part) = made
                && !name.is_empty()
            {
                self.s
                    .run(&cadrs_core::commands::RenamePart {
                        element: self.el,
                        part,
                        name,
                    })
                    .ok();
            }
            if let Some(e) = self.rebuild_error(cid) {
                fr.notes.push(format!("composite part: {e}"));
                fr.outcome = Outcome::Partial;
            }
        }
        Ok(())
    }

    /// A loft's point profile: a sketch's point, or a vertex of the model.
    fn point_profile(&mut self, q: &Q) -> Option<LoftProfile> {
        if q.get("entityType").and_then(Q::as_str) != Some("VERTEX") {
            return None;
        }
        if q.get("queryType").and_then(Q::as_str) == Some("SKETCH_ENTITY") {
            let (map, _) = self
                .sketches
                .get(refs::op_feature(q.get("operationId")?.as_str()?))?;
            let point = *map.points.get(q.get("sketchEntityId")?.as_str()?)?;
            return Some(LoftProfile::SketchPoint {
                sketch: map.feature,
                point,
            });
        }
        let parts = self.parts();
        self.model(&parts).vertex(q).map(LoftProfile::Vertex)
    }

    /// Onshape's Derived (`importDerived`): parts of another Part Studio, of this document or
    /// another (imported to the same store, with ids derived the same way).
    pub(crate) fn import_derived(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        let ns = derived_namespace(f)
            .ok_or_else(|| CommandError::Invalid("no Part Studio reference".into()))?;
        let null = Value::Null;
        let p = param(f, "partStudio").unwrap_or(&null);
        let (doc, el) = namespace_ref(ns);
        let el = el.ok_or_else(|| CommandError::Invalid("no Part Studio reference".into()))?;
        let src_doc = doc.clone().unwrap_or_else(|| self.doc_id().to_string());
        // Another document's: at the version Onshape pins, when that document's import has it.
        let version = ns
            .split("::")
            .find_map(|s| s.strip_prefix('v'))
            .map(String::from);
        let pinned = match (&doc, &version, &self.options.store) {
            (Some(d), Some(v), Some(store)) => {
                let document = DocumentId::from_u128(stable_u128(&[d]));
                let vid = crate::import::version_id(d, v);
                cadrs_core::history_log::HistoryLog::load(store, document)
                    .ok()
                    .flatten()
                    .filter(|log| log.version(vid).is_some())
                    .map(|_| (store.clone(), document, vid))
            }
            _ => None,
        };
        if doc.is_some() && pinned.is_none() {
            fr.notes.push(
                "from another document, at its current state (Onshape pins a version)".into(),
            );
        }
        if Self::text(f, "placement") != "AT_ORIGIN" && !Self::text(f, "placement").is_empty() {
            fr.notes.push(format!(
                "placement {} imported as at origin",
                Self::text(f, "placement")
            ));
        }
        let document = doc.map(|d| DocumentId::from_u128(stable_u128(&[&d])));
        let element = ElementId::from_u128(stable_u128(&[&src_doc, &el]));
        // The parts it picks: those the picked bodies' features made (or went into) in the source
        // studio, found among the source's parts once the reference resolves.
        let mut wanted = Vec::new();
        // An Import with "Create composite" there: its feature, and its composite part's (which
        // is then the part to take, not its members).
        let mut composites: Vec<(FeatureId, FeatureId)> = Vec::new();
        for q in p["partQuery"]["queries"].as_array().into_iter().flatten() {
            let Some(v) = q["queryString"]
                .as_str()
                .and_then(|s| crate::query::decode(s).ok().flatten())
            else {
                continue;
            };
            if let Some(op) = v.get("operationId").and_then(Q::as_str) {
                wanted.push(FeatureId::from_u128(stable_u128(&[
                    &src_doc,
                    &el,
                    op_feature(op),
                ])));
                composites.push((
                    *wanted.last().expect("just pushed"),
                    FeatureId::from_u128(stable_u128(&[
                        &src_doc,
                        &el,
                        &format!("{}.composite", op_feature(op)),
                    ])),
                ));
            }
        }
        let mut x = DerivedFeature::new(document, element);
        x.include_connectors = Self::flag(f, "includeMateConnectors");
        let id = self.feature_id(fid);
        match pinned {
            Some((store, document, vid)) => {
                let r = cadrs_core::external::SourceRef::version(Some(document), element, vid);
                let mut res = cadrs_core::external::Resolver::new(store);
                let got = cadrs_core::derived::resolve(&mut res, &self.s.doc, None, x, r)
                    .map_err(CommandError::from)?;
                self.s.run(&cadrs_core::derived::AddDerived {
                    element: self.el,
                    feature: id,
                    derived: got.derived,
                    links: got.links,
                })?;
            }
            None => self.s.run(&AddFeature::derived(self.el, id, x))?,
        }
        if let Some(root) = self.raw_root() {
            let lazy = crate::eval::LazySource::new(root, src_doc.clone(), el.clone());
            self.derived
                .insert(fid.to_string(), (id, std::sync::Arc::new(lazy)));
        }
        if !wanted.is_empty() {
            let resolved = self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(id))
                .and_then(|f| match &f.kind {
                    FeatureKind::Derived(x) => Some((**x).clone()),
                    _ => None,
                });
            if let Some(mut x) = resolved {
                let source = cadrs_core::derived::source_parts(&x).unwrap_or_default();
                for (import, composite) in &composites {
                    if source.iter().any(|(p, _)| p.feature == *composite) {
                        wanted.retain(|w| w != import);
                        wanted.push(*composite);
                    }
                }
                let picked: Vec<PartId> = source
                    .iter()
                    .map(|(p, _)| *p)
                    .filter(|p| wanted.contains(&p.feature))
                    .collect();
                if picked.is_empty() {
                    fr.notes
                        .push("its part selection could not be matched: all parts derived".into());
                } else if picked.len() < source.len() {
                    x.selection = cadrs_core::derived::DerivedSelection {
                        all: false,
                        parts: picked,
                        ..Default::default()
                    };
                    self.s.run(&cadrs_core::commands::SetFeature {
                        element: self.el,
                        feature: id,
                        kind: FeatureKind::Derived(Box::new(x)),
                        label: "Derived".into(),
                    })?;
                }
            }
        }
        self.finish_added(f, fid, id, fr)
    }

    /// Names a feature added by its own command as in Onshape and checks it built.
    fn finish_added(
        &mut self,
        f: &Value,
        fid: &str,
        id: FeatureId,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        if let Some(name) = f["name"].as_str() {
            self.s.run(&RenameFeature {
                element: self.el,
                feature: id,
                name: name.to_string(),
            })?;
        }
        self.features.insert(fid.to_string(), id);
        self.parts();
        if let Some(e) = self.rebuild_error(id) {
            fr.notes.push(format!("rebuild error: {e}"));
        }
        if !fr.notes.is_empty() && fr.outcome == Outcome::Full {
            fr.outcome = Outcome::Partial;
        }
        Ok(())
    }
}

impl PartStudio<'_> {
    /// Onshape's Hole: holes at sketch points, simple, counterbored or countersunk, blind, through
    /// all or up to next.
    pub(crate) fn hole(
        &mut self,
        f: &Value,
        fid: &str,
        fr: &mut FeatureReport,
    ) -> Result<(), CommandError> {
        use cadrs_core::applied::{HoleFeature, HolePoint};
        use cadrs_core::hole::{HoleEnd, HoleSpec, HoleStart, HoleStyle, HoleType, Length};
        let mut x = HoleFeature::default();
        let mut lost: usize = 0;
        // Holes at mate connectors (the Hole's own, its sub-features, or others'): each is
        // drilled along its connector's −Z, as in Onshape.
        let subs: HashMap<String, Value> = f["subFeatures"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["featureId"].as_str()?.to_string(), s.clone())))
            .collect();
        let at_connectors: Vec<String> = param(f, "locations")
            .and_then(|p| p["queries"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|q| {
                let qs = q["queryString"].as_str()?;
                if !qs.contains("BodyType.MATE_CONNECTOR") {
                    return None;
                }
                let i = qs.find("id + \"")?;
                qs[i + 6..].split('"').next().map(String::from)
            })
            .collect();
        for c in &at_connectors {
            if !self.features.contains_key(c)
                && let Some(sub) = subs.get(c).cloned()
            {
                let mut sr = FeatureReport {
                    name: sub["name"].as_str().unwrap_or_default().into(),
                    kind: "mateConnector".into(),
                    outcome: Outcome::Full,
                    notes: Vec::new(),
                };
                if let Err(e) = self.mate_connector(&sub, c, &mut sr) {
                    fr.notes
                        .push(format!("its mate connector could not be imported: {e}"));
                }
            }
            if let Some(id) = self.features.get(c) {
                x.connectors.push(ConnectorRef::Feature(*id));
            }
        }
        for p in refs::picks(param(f, "locations")) {
            let Pick::Query(q) = p else {
                lost += 1;
                continue;
            };
            let found = (|| {
                if q.get("queryType").and_then(Q::as_str) != Some("SKETCH_ENTITY") {
                    return None;
                }
                let (map, _) = self
                    .sketches
                    .get(op_feature(q.get("operationId")?.as_str()?))?;
                let point = *map.points.get(q.get("sketchEntityId")?.as_str()?)?;
                Some(HolePoint {
                    sketch: map.feature,
                    point,
                })
            })();
            match found {
                Some(h) if !x.points.contains(&h) => x.points.push(h),
                Some(_) => {}
                None => lost += 1,
            }
        }
        // (The connectors' picks are no sketch points.)
        lost = lost.saturating_sub(x.connectors.len());
        if x.points.is_empty() && x.connectors.is_empty() {
            return Err(CommandError::Invalid(
                "its locations could not be translated".into(),
            ));
        }
        // Onshape drills each hole square to the face at its point (`locationSignatures`); cadrs
        // along the sketch's normal. Only holes that agree can be imported.
        let normals: Vec<[f64; 3]> = x
            .points
            .iter()
            .filter_map(|h| {
                self.s
                    .doc
                    .element(self.el)?
                    .feature(h.sketch)?
                    .sketch()?
                    .plane
            })
            .map(|p| {
                let fr = p.frame();
                [
                    fr.u[1] * fr.v[2] - fr.u[2] * fr.v[1],
                    fr.u[2] * fr.v[0] - fr.u[0] * fr.v[2],
                    fr.u[0] * fr.v[1] - fr.u[1] * fr.v[0],
                ]
            })
            .collect();
        let sigs = param(f, "locationSignatures")
            .and_then(|p| p["expression"].as_str().or_else(|| p["value"].as_str()))
            .unwrap_or_default()
            .to_string();
        for dir in sigs.split("\"direction\"").skip(1) {
            let nums: Vec<f64> = dir
                .split(']')
                .next()
                .unwrap_or_default()
                .trim_start_matches([' ', ':', '['])
                .split(',')
                .filter_map(|v| v.trim().parse().ok())
                .collect();
            if nums.len() == 3
                && x.connectors.is_empty()
                && !normals
                    .iter()
                    .any(|n| (n[0] * nums[0] + n[1] * nums[1] + n[2] * nums[2]).abs() > 1.0 - 1e-6)
            {
                return Err(CommandError::Invalid("its holes go square to faces, not along the sketch's normal (cadrs drills along the normal)".into()));
            }
        }
        Self::lost_note(fr, lost, "locations");
        let len = |this: &Self, id: &str| -> Result<Length, CommandError> {
            let (v, _) = this.quantity(f, id, Quantity::Length)?;
            Ok(Length::mm(v))
        };
        let deg = |this: &Self, id: &str| -> Result<Length, CommandError> {
            let (v, _) = this.quantity(f, id, Quantity::Angle)?;
            Ok(Length::deg(v))
        };
        let v3 = |id: &str| {
            if param(f, &format!("{id}V3")).is_some() {
                format!("{id}V3")
            } else {
                id.to_string()
            }
        };
        let mut spec = HoleSpec::new(String::new());
        spec.style = match Self::text(f, "style").as_str() {
            "C_BORE" => HoleStyle::Counterbore,
            "C_SINK" => HoleStyle::Countersink,
            _ => HoleStyle::Simple,
        };
        spec.diameter = len(self, &v3("holeDiameter"))?;
        spec.size = spec.diameter.expr.clone();
        spec.depth = len(self, &v3("holeDepth"))?;
        spec.tip_angle = deg(self, &v3("tipAngle")).unwrap_or(Length::deg(118.0));
        if spec.style == HoleStyle::Counterbore {
            spec.cbore_diameter = len(self, &v3("cBoreDiameter"))?;
            spec.cbore_depth = len(self, &v3("cBoreDepth"))?;
        }
        if spec.style == HoleStyle::Countersink {
            spec.csink_diameter = len(self, &v3("cSinkDiameter"))?;
            spec.csink_angle = deg(self, &v3("cSinkAngle"))?;
        }
        spec.end = match Self::text(f, "endStyle").as_str() {
            "THROUGH" => HoleEnd::ThroughAll,
            "UP_TO_NEXT" => HoleEnd::UpToNext,
            "BLIND" => HoleEnd::Blind,
            other => {
                fr.notes.push(format!("end {other} imported as blind"));
                HoleEnd::Blind
            }
        };
        spec.start = match Self::text(f, "startStyle").as_str() {
            "SKETCH" => HoleStart::SketchPlane,
            // From a picked plane or flat face.
            "PLANE" => {
                let pick = refs::picks(param(f, "startBoundEntity")).into_iter().next();
                // A region of a sketch: that sketch's plane.
                let on_sketch = matches!(&pick, Some(Pick::Query(q))
                if q.get("queryType").and_then(Q::as_str) == Some("IMPRINT")
                    && q.get("operationId").and_then(Q::as_str).is_some_and(|o| {
                        self.sketches.contains_key(op_feature(o))
                    }));
                x.start_plane = pick.and_then(|p| match self.plane_ref(&p) {
                    Some(plane) => Some(MirrorPlane::Plane(plane)),
                    None => match p {
                        Pick::Query(q) => self.face_of(&q).map(MirrorPlane::Face),
                        _ => None,
                    },
                });
                if on_sketch && !x.points.is_empty() {
                    x.start_plane = None;
                    HoleStart::SketchPlane
                } else if x.start_plane.is_some() {
                    HoleStart::SelectedPlane
                } else {
                    fr.notes
                        .push("its start plane was not translated: from the part".into());
                    HoleStart::Part
                }
            }
            _ => HoleStart::Part,
        };
        // The fastener a tapped or clearance hole is for, where cadrs' tables have it.
        match hole_thread(param(f, "standardTappedOrClearance").map(|p| &p["value"])) {
            Some(Ok(t)) => {
                spec.standard = t.standard;
                spec.hole_type = t.hole_type;
                spec.size = t.size;
                spec.pitch = t.pitch;
                spec.fit = t.fit;
                if t.hole_type == HoleType::Tapped {
                    // The tap drill is what is cut; the thread's depth is for the callout.
                    if let Ok(d) = len(self, &v3("tapDrillDiameter")) {
                        spec.diameter = d;
                    }
                    spec.tapped_depth =
                        if spec.end == HoleEnd::ThroughAll && Self::flag(f, "isTappedThrough") {
                            spec.depth.clone()
                        } else {
                            len(self, &v3("tappedDepth")).unwrap_or_else(|_| spec.depth.clone())
                        };
                }
            }
            Some(Err(why)) => fr.notes.push(why),
            None => {
                if Self::text(f, "holeType") == "TAPPED" || Self::text(f, "styleV2").contains("TAP")
                {
                    fr.notes.push("tapped hole imported as drilled".into());
                }
            }
        }
        x.spec = spec;
        x.flip = Self::flag(f, "oppositeDirection");
        let mut lost = 0;
        x.merge_scope = self.parts_param(f, "scope", &mut lost);
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            eprintln!("HOLESCOPE {:?}", x.merge_scope);
        }
        self.add(f, fid, "Hole", FeatureKind::Hole(x), fr)
    }
}

/// The fastener a hole is for, as cadrs names it.
#[derive(Debug, PartialEq)]
pub(crate) struct HoleThread {
    standard: cadrs_core::hole::HoleStandard,
    hole_type: cadrs_core::hole::HoleType,
    size: String,
    /// A tapped hole's thread ("M4x0.7", "1/4-20 UNC"); empty for a clearance hole.
    pitch: String,
    fit: cadrs_core::hole::Fit,
}

/// The fastener of a hole's `standardTappedOrClearance` (`{"standard": "ISO", "type":
/// "Tapped", "size": "M4", "pitch": "0.7 mm"}`): None for a plain drilled hole (no type, or a
/// custom size), an error saying why where cadrs has no such size or thread (the hole then
/// comes across drilled, at its diameter).
pub(crate) fn hole_thread(v: Option<&Value>) -> Option<Result<HoleThread, String>> {
    use cadrs_core::hole::{Fit, HoleSpec, HoleStandard, HoleType, ansi, fmt, iso};
    let v = v?;
    let text = |k: &str| v[k].as_str().map(str::trim).unwrap_or_default();
    let hole_type = match text("type") {
        "Tapped" => HoleType::Tapped,
        "Clearance" => HoleType::Clearance,
        "" => return None,
        other => return Some(Err(format!("{other} hole imported as drilled"))),
    };
    let standard = match text("standard") {
        "ISO" => HoleStandard::Iso,
        "ANSI" => HoleStandard::Ansi,
        other => return Some(Err(format!("{other} hole standard imported as drilled"))),
    };
    let size = text("size").to_string();
    let known = match standard {
        HoleStandard::Iso => iso(&size).is_some(),
        HoleStandard::Ansi => ansi(&size).is_some(),
    };
    if !known {
        return Some(Err(format!("hole size {size:?} imported as drilled")));
    }
    let fit = match text("fit") {
        "Close" => Fit::Close,
        "Loose" | "Free" => Fit::Loose,
        _ => Fit::Normal,
    };
    let mut pitch = String::new();
    if hole_type == HoleType::Tapped {
        // "0.7 mm" (metric) or "20 tpi" (inch): the thread of that size with that pitch.
        let number: Option<f64> = text("pitch")
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok());
        let threads = HoleSpec::pitches(standard, &size);
        let found = number.and_then(|n| {
            threads.iter().find(|t| match standard {
                HoleStandard::Iso => **t == format!("{size}x{}", fmt(n)),
                HoleStandard::Ansi => t.starts_with(&format!("{size}-{} ", fmt(n))),
            })
        });
        match found {
            Some(t) => pitch = t.clone(),
            None => {
                return Some(Err(format!(
                    "thread {size} {} imported as drilled",
                    text("pitch")
                )));
            }
        }
    }
    Some(Ok(HoleThread {
        standard,
        hole_type,
        size,
        pitch,
        fit,
    }))
}

fn op_of(s: &str) -> BooleanOp {
    match s {
        "ADD" => BooleanOp::Add,
        "REMOVE" => BooleanOp::Remove,
        "INTERSECT" => BooleanOp::Intersect,
        _ => BooleanOp::New,
    }
}

/// The parts a body query names: those the operation made, else those it went into.
/// The cadrs instance number of the copy Onshape names `name` (its `instanceName`) in the
/// pattern, mirror or transform `op`. A cadrs pattern numbers its instances by grid position
/// (`index + 1`, the seed being index 0, or the middle one when centered); Onshape by offset
/// from the seed (1, 2, …, and -1, -2, … on the other side of a centered one). Mirrors and
/// transforms make instance 1.
pub(crate) fn cadrs_instance(
    doc: &[cadrs_core::document::Feature],
    op: FeatureId,
    name: &str,
) -> Option<u32> {
    let o: i64 = name.parse().ok()?;
    match doc.iter().find(|f| f.id == op).map(|f| &f.kind) {
        Some(FeatureKind::Pattern(x))
            if matches!(x.kind, PatternKind::Linear | PatternKind::Circular) =>
        {
            let n = i64::from(x.first.count.max(1));
            let shift = if x.first.centered { (n - 1) / 2 } else { 0 };
            u32::try_from(o + shift + 1).ok()
        }
        _ => u32::try_from(o).ok(),
    }
}

/// The parts here a `COPY` by a Derived feature (one of `derived`) of bodies of its source
/// picks: those bodies found in the source (through its own Derived features too), under
/// their derived ids.
fn derived_bodies_in(
    q: &Q,
    derived: &crate::eval::DerivedSources,
    parts: &[cadrs_core::parts::Part],
) -> Option<Vec<PartId>> {
    use cadrs_core::derived::{derived_part, legacy_part_id, part_id};
    let op = q.get("operationId")?.as_str()?;
    let feature = op_feature(op);
    let (fid, lazy) = derived.get(feature)?;
    // The source's query whole (`<derived feature>.merge.<op>`), or a copy by the Derived
    // feature of what its `derivedFrom` picks there.
    let whole = format!("{feature}.merge.");
    let inner: Vec<Q> = if op.starts_with(&whole) {
        vec![crate::eval::strip_prefix(q, &whole)]
    } else if q.get("queryType")?.as_str()? == "COPY" {
        let from = q.get("derivedFrom")?;
        let from: Vec<&Q> = match from {
            Q::Array(a) => a.iter().collect(),
            v => vec![v],
        };
        let prefix = from.iter().find_map(|d| crate::eval::source_prefix(d))?;
        from.iter()
            .map(|d| crate::eval::strip_prefix(d, &prefix))
            .collect()
    } else {
        return None;
    };
    let ctx = lazy.get()?;
    let mut out = Vec::new();
    for d in inner {
        let found = derived_bodies_in(&d, &ctx.derived, &ctx.parts)
            .unwrap_or_else(|| body_parts_in(&d, &ctx.features, &ctx.parts, &ctx.studio));
        if std::env::var_os("CADRS_ONSHAPE_DEBUG_BODIES").is_some() {
            eprintln!(
                "  IN SOURCE {:?} {:?} instance {:?}: {:?} of {} parts, {} derived",
                d.get("queryType"),
                d.get("operationId"),
                d.get("instanceName"),
                found,
                ctx.parts.len(),
                ctx.derived.len()
            );
        }
        for src in found {
            let here = [
                derived_part(*fid, src, 0),
                part_id(*fid, src),
                legacy_part_id(*fid, src),
            ];
            if let Some(p) = parts.iter().find(|p| here.contains(&p.id))
                && !out.contains(&p.id)
            {
                out.push(p.id);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn body_parts_in(
    q: &Q,
    features: &std::collections::HashMap<String, FeatureId>,
    parts: &[cadrs_core::parts::Part],
    doc: &[cadrs_core::document::Feature],
) -> Vec<PartId> {
    // A copy a pattern, mirror or transform made: the copies (of the seeds it was derived
    // from) in instance `instanceName` (their faces carry the instance number), else all
    // copies of those seeds.
    if q.get("queryType").and_then(Q::as_str) == Some("COPY")
        && let Some(f) = q
            .get("operationId")
            .and_then(Q::as_str)
            .and_then(|op| features.get(op_feature(op)))
    {
        let derived: Vec<&Q> = match q.get("derivedFrom") {
            Some(Q::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
            None => Vec::new(),
        };
        let seeds: Vec<PartId> = derived
            .into_iter()
            .flat_map(|d| body_parts_in(d, features, parts, doc))
            .collect();
        let copies: Vec<&cadrs_core::parts::Part> = parts
            .iter()
            .filter(|p| p.id.feature == *f && p.source.is_some_and(|s| seeds.contains(&s)))
            .collect();
        let k: Option<u32> = q
            .get("instanceName")
            .and_then(Q::as_str)
            .and_then(|s| cadrs_instance(doc, *f, s));
        let in_k: Vec<PartId> = copies
            .iter()
            .filter(|p| {
                k.is_some_and(|k| {
                    p.solid.faces.iter().any(|x| matches!(x.name.origin, cadrs_kernel::naming::FaceOrigin::Instance { instance, .. } if instance == k))
                })
            })
            .map(|p| p.id)
            .collect();
        if !in_k.is_empty() {
            return in_k;
        }
        if !copies.is_empty() {
            return copies.iter().map(|p| p.id).collect();
        }
    }
    // A body derived from others (a boolean's result, a copy): what it came from.
    let qtype = q.get("queryType").and_then(Q::as_str);
    if matches!(qtype, Some("MERGE" | "COPY" | "SPLIT")) {
        let derived: Vec<&Q> = match q.get("derivedFrom") {
            Some(Q::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
            None => Vec::new(),
        };
        let mut out: Vec<PartId> = derived
            .into_iter()
            .flat_map(|d| body_parts_in(d, features, parts, doc))
            .collect();
        out.dedup();
        // A copy (a pattern's, a mirror's, a Transform's Copy part): the parts the copying
        // feature made of those seeds, in the instance named if there are several.
        if qtype == Some("COPY")
            && let Some(f) = q
                .get("operationId")
                .and_then(Q::as_str)
                .and_then(|op| features.get(op_feature(op)))
        {
            let made: Vec<&cadrs_core::parts::Part> =
                parts.iter().filter(|p| p.id.feature == *f).collect();
            let of_seeds: Vec<&cadrs_core::parts::Part> = made
                .iter()
                .copied()
                .filter(|p| p.source.is_some_and(|s| out.contains(&s)))
                .collect();
            let copies = if of_seeds.is_empty() { made } else { of_seeds };
            if !copies.is_empty() {
                let k: Option<usize> = q
                    .get("instanceName")
                    .and_then(Q::as_str)
                    .and_then(|s| s.parse().ok());
                // A body of an imported file by Onshape's tag for it (which cadrs can't read):
                // any of the copies, not the instance's (a Derived feature's one instance
                // holds them all).
                let tagged = q.get("derivedFrom").is_some_and(|d| {
                    let d = d.items().first().unwrap_or(d);
                    d.get("importTag").is_some()
                });
                if tagged {
                    return copies.iter().map(|p| p.id).collect();
                }
                if copies.len() > 1
                    && let Some(p) = k.and_then(|k| copies.get(k.saturating_sub(1)))
                {
                    return vec![p.id];
                }
                return copies.iter().map(|p| p.id).collect();
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    let Some(op) = q.get("operationId").and_then(Q::as_str) else {
        return Vec::new();
    };
    let Some(f) = features.get(op_feature(op)) else {
        return Vec::new();
    };
    let made: Vec<PartId> = parts
        .iter()
        .filter(|p| p.id.feature == *f)
        .map(|p| p.id)
        .collect();
    if !made.is_empty() {
        return made;
    }
    parts
        .iter()
        .filter(|p| p.features.contains(f))
        .map(|p| p.id)
        .collect()
}

impl PartStudio<'_> {
    /// A Transform along a line cadrs can't name (an edge of an imported file, by Onshape's own
    /// tag): the move is read off Onshape's final model (the same shift takes most of the moved
    /// parts onto a body of theirs there), and the line is a straight edge of a moved part with
    /// that vector. The edge, and whether it runs the other way.
    fn solve_translation_line(&mut self, x: &TransformFeature) -> Option<(DirectionRef, bool)> {
        let parts = self.parts();
        let details = self.raw_json("bodydetails.json")?;
        let mm = crate::import::point_mm;
        let boxes = |vs: &[[f64; 3]]| {
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            for v in vs {
                for i in 0..3 {
                    lo[i] = lo[i].min(v[i]);
                    hi[i] = hi[i].max(v[i]);
                }
            }
            (vs.len(), lo, hi)
        };
        let targets: Vec<(usize, [f64; 3], [f64; 3])> = details["bodies"]
            .as_array()?
            .iter()
            .map(|b| {
                let vs: Vec<[f64; 3]> = b["vertices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| mm(&v["point"]))
                    .collect();
                boxes(&vs)
            })
            .filter(|t| t.0 > 0)
            .collect();
        let moved: Vec<&cadrs_core::parts::Part> =
            parts.iter().filter(|p| x.parts.contains(&p.id)).collect();
        // Each moved part votes for the shifts that take it onto a body of its size.
        let mut votes: HashMap<[i64; 3], usize> = HashMap::new();
        for p in &moved {
            let vs: Vec<[f64; 3]> = p.solid.vertices.iter().map(|v| v.point).collect();
            let (n, lo, hi) = boxes(&vs);
            let mut seen = std::collections::HashSet::new();
            for t in targets.iter().filter(|t| t.0 == n) {
                if (0..3).any(|i| ((t.2[i] - t.1[i]) - (hi[i] - lo[i])).abs() > 1e-3) {
                    continue;
                }
                let key = [0, 1, 2].map(|i| ((t.1[i] - lo[i]) * 1e3).round() as i64);
                if seen.insert(key) {
                    *votes.entry(key).or_default() += 1;
                }
            }
        }
        let (key, n) = votes.into_iter().max_by_key(|(k, n)| (*n, *k))?;
        if n * 2 < moved.len() || key == [0; 3] {
            return None;
        }
        let v = key.map(|k| k as f64 / 1e3);
        for p in &moved {
            for e in &p.solid.edges {
                let (Some(a), Some(b)) = (e.points.first(), e.points.last()) else {
                    continue;
                };
                let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let fits = |s: f64| (0..3).all(|i| (d[i] * s - v[i]).abs() < 1.5e-3);
                let straight = e.points.len() == 2;
                if straight && (fits(1.0) || fits(-1.0)) {
                    let seed = [0, 1, 2].map(|i| (a[i] + b[i]) / 2.0);
                    return Some((
                        DirectionRef::Edge(cadrs_core::document::EdgeRef {
                            part: p.id,
                            edge: e.name,
                            seed,
                        }),
                        !fits(1.0),
                    ));
                }
            }
        }
        None
    }

    /// A Transform by mate connectors whose base connector cadrs couldn't place (it is on an
    /// entity of an imported file, named by Onshape's own tag): the vertex and flat face of the
    /// moved part it must be on, found as the ones whose connector carries the part onto where
    /// Onshape's final model has it. Places the connector there; false when none does.
    fn solve_base_connector(&mut self, x: &TransformFeature) -> bool {
        let (Some(ConnectorRef::Feature(base)), Some(ConnectorRef::Feature(dest))) = (x.from, x.to)
        else {
            return false;
        };
        let Some(FeatureKind::MateConnector(mc)) = self
            .s
            .doc
            .element(self.el)
            .and_then(|e| e.feature(base))
            .map(|f| f.kind.clone())
        else {
            return false;
        };
        if mc.origin.is_some() {
            return false;
        }
        let parts = self.parts();
        let Some(dest_frame) = self.connector_frame(dest) else {
            return false;
        };
        let features: Vec<cadrs_core::document::Feature> = self
            .s
            .doc
            .element(self.el)
            .map(|e| e.features().to_vec())
            .unwrap_or_default();
        // Onshape's final bodies: their vertices.
        let Some(details) = self.raw_json("bodydetails.json") else {
            return false;
        };
        let mm = crate::import::point_mm;
        let bodies: Vec<Vec<[f64; 3]>> = details["bodies"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| {
                b["vertices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| mm(&v["point"]))
                    .collect()
            })
            .collect();
        let summary = |vs: &[[f64; 3]]| {
            let n = vs.len().max(1) as f64;
            let mut c = [0.0; 3];
            let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
            for v in vs {
                for i in 0..3 {
                    c[i] += v[i] / n;
                    lo[i] = lo[i].min(v[i]);
                    hi[i] = hi[i].max(v[i]);
                }
            }
            (vs.len(), c, lo, hi)
        };
        let targets: Vec<_> = bodies.iter().map(|b| summary(b)).collect();
        // The destination frame as the transform uses it (flipped, turned).
        let (mut du, mut dv) = (dest_frame.u, dest_frame.v);
        if x.flip_primary {
            dv = [-dv[0], -dv[1], -dv[2]];
        }
        let turn = x.secondary.degrees().to_radians();
        let (s, c) = turn.sin_cos();
        (du, dv) = (
            [
                du[0] * c + dv[0] * s,
                du[1] * c + dv[1] * s,
                du[2] * c + dv[2] * s,
            ],
            [
                dv[0] * c - du[0] * s,
                dv[1] * c - du[1] * s,
                dv[2] * c - du[2] * s,
            ],
        );
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let dn = cross(du, dv);
        let fits = |a: &(usize, [f64; 3], [f64; 3], [f64; 3]),
                    b: &(usize, [f64; 3], [f64; 3], [f64; 3])| {
            a.0 == b.0
                && (0..3).all(|i| {
                    (a.1[i] - b.1[i]).abs() < 1e-3
                        && (a.2[i] - b.2[i]).abs() < 1e-3
                        && (a.3[i] - b.3[i]).abs() < 1e-3
                })
        };
        for pid in &x.parts {
            let Some(part) = parts.iter().find(|p| p.id == *pid) else {
                continue;
            };
            let n = part.solid.vertices.len();
            if !targets.iter().any(|t| t.0 == n) {
                continue;
            }
            for v in &part.solid.vertices {
                for face in &part.solid.faces {
                    if face.plane.is_none() || !v.name.faces.contains(&face.name) {
                        continue;
                    }
                    let fref = cadrs_core::document::FaceRef {
                        part: part.id,
                        face: face.name,
                        seed: v.point,
                    };
                    let vref = cadrs_core::document::VertexRef {
                        part: part.id,
                        vertex: v.name,
                        point: v.point,
                    };
                    let cand = MateConnectorFeature {
                        origin: Some(ConnectorOrigin::Face(fref)),
                        at: Some(ConnectorOrigin::Vertex(vref)),
                        ..mc.clone()
                    };
                    let Ok(b) = cand.frame(&features, &parts) else {
                        continue;
                    };
                    let bn = cross(b.u, b.v);
                    // Where the part's vertices go: into the base frame, out of the destination's.
                    let moved: Vec<[f64; 3]> = part
                        .solid
                        .vertices
                        .iter()
                        .map(|p| {
                            let d = [
                                p.point[0] - b.origin[0],
                                p.point[1] - b.origin[1],
                                p.point[2] - b.origin[2],
                            ];
                            let (l0, l1, l2) = (dot(d, b.u), dot(d, b.v), dot(d, bn));
                            [0, 1, 2].map(|i| {
                                dest_frame.origin[i] + du[i] * l0 + dv[i] * l1 + dn[i] * l2
                            })
                        })
                        .collect();
                    let got = summary(&moved);
                    if targets.iter().any(|t| fits(t, &got)) {
                        let kind = FeatureKind::MateConnector(cand);
                        if self
                            .s
                            .run(&cadrs_core::commands::SetFeature {
                                element: self.el,
                                feature: base,
                                kind,
                                label: "Mate connector".into(),
                            })
                            .is_ok()
                        {
                            // The connector's own report: placed (by the part its Transform moves).
                            let name = self
                                .s
                                .doc
                                .element(self.el)
                                .and_then(|e| e.feature(base))
                                .map(|f| f.name.clone())
                                .unwrap_or_default();
                            if let Some(r) = self
                                .report
                                .features
                                .iter_mut()
                                .rev()
                                .find(|r| r.name == name && r.kind == "mateConnector")
                            {
                                r.outcome = crate::report::Outcome::Full;
                                r.notes = vec!["on an imported entity Onshape names by its own tag: placed where its final model puts the part a Transform moves by it".into()];
                            }
                            return true;
                        }
                        return false;
                    }
                }
            }
        }
        false
    }
}

impl PartStudio<'_> {
    /// Onshape's model at feature `fid`: its bodies as they were just before it, if that was
    /// scraped (`rollback/bodydetails-<n>.json`, n the feature's place in the list), then the
    /// final model's (`bodydetails.json`, `bodydetails-extra.json` for sheet bodies).
    fn bodies_at(&self, fid: &str) -> Vec<Value> {
        let mut bodies: Vec<Value> = Vec::new();
        let then = self
            .raw_json("features.json")
            .and_then(|all| {
                all["features"].as_array()?.iter().position(|x| {
                    let m = if x["message"].is_object() {
                        &x["message"]
                    } else {
                        x
                    };
                    m["featureId"].as_str() == Some(fid)
                })
            })
            .and_then(|at| {
                crate::raw::read_json(
                    &self
                        .raw
                        .dir
                        .join("rollback")
                        .join(format!("bodydetails-{at:02}.json")),
                )
            });
        if let Some(d) = then {
            bodies.extend(d["bodies"].as_array().into_iter().flatten().cloned());
        }
        for file in ["bodydetails.json", "bodydetails-extra.json"] {
            if let Some(d) = self.raw_json(file) {
                bodies.extend(d["bodies"].as_array().into_iter().flatten().cloned());
            }
        }
        bodies
    }

    /// Whether the straight model edge `o` runs against Onshape's edge between the same two
    /// points (its `startPoint` to its `endPoint`, the direction an axis along it takes) in
    /// Onshape's model at feature `fid`. `None` when `o` is no straight edge, or Onshape's
    /// model has no edge there (or two that disagree).
    fn edge_against_onshape(&mut self, fid: &str, o: &ConnectorOrigin) -> Option<bool> {
        let ConnectorOrigin::Edge(e) = o else {
            return None;
        };
        let parts = self.parts();
        let (part, i) = cadrs_core::mate::find_edge(&parts, e)?;
        let edge = &part.solid.edges[i];
        if edge.circle.is_some() {
            return None;
        }
        let (a, b) = (*edge.points.first()?, *edge.points.last()?);
        let dot = |p: [f64; 3], q: [f64; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = dot(d, d).sqrt();
        // (Straight: every point of it on the chord.)
        let straight = edge.points.iter().all(|p| {
            let q = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let t = dot(q, d) / (len * len);
            (0..3).all(|k| (q[k] - t * d[k]).abs() < 1e-6)
        });
        if len < 1e-6 || !straight {
            return None;
        }
        let near = |p: [f64; 3], q: [f64; 3]| (0..3).all(|k| (p[k] - q[k]).abs() < 1e-4);
        let mm = crate::import::point_mm;
        let mut found: Option<bool> = None;
        for body in self.bodies_at(fid) {
            for oe in body["edges"].as_array().into_iter().flatten() {
                let g = &oe["geometry"];
                let (Some(s), Some(t)) = (mm(&g["startPoint"]), mm(&g["endPoint"])) else {
                    continue;
                };
                let against = if near(s, a) && near(t, b) {
                    false
                } else if near(s, b) && near(t, a) {
                    true
                } else {
                    continue;
                };
                // A straight one too (its middle on the chord).
                if mm(&g["midPoint"]).is_none_or(|m| {
                    !near(
                        m,
                        [
                            (a[0] + b[0]) / 2.0,
                            (a[1] + b[1]) / 2.0,
                            (a[2] + b[2]) / 2.0,
                        ],
                    )
                }) {
                    continue;
                }
                if found.is_some_and(|f| f != against) {
                    return None;
                }
                found = Some(against);
            }
        }
        found
    }

    /// A connector parameter's entity by Onshape's topology id for it (`features-geometry.json`)
    /// and where Onshape's model has that (as it was at the feature, `rollback/bodydetails-<n>.json`,
    /// else the final one, `bodydetails.json`, `bodydetails-extra.json` for sheet bodies, and the
    /// owner part's own, `parts/bodydetails-<id>.json`), in the owner part's body: for an entity cadrs can't name otherwise (an
    /// imported file's, by Onshape's own tag). A vertex at that point; a flat face in that plane
    /// (through the connector's own vertex, if it has one).
    fn connector_by_geometry(&mut self, f: &Value, param_id: &str) -> Option<ConnectorOrigin> {
        let geometry = self.raw_json("features-geometry.json")?;
        let fid = f["featureId"].as_str()?;
        fn find<'v>(fs: &'v Value, fid: &str) -> Option<&'v Value> {
            for x in fs.as_array().into_iter().flatten() {
                let m = if x["message"].is_object() {
                    &x["message"]
                } else {
                    x
                };
                if m["featureId"].as_str() == Some(fid) {
                    return Some(m);
                }
                if let Some(s) = find(&m["subFeatures"], fid) {
                    return Some(s);
                }
            }
            None
        }
        let feature = find(&geometry["features"], fid)?;
        let ids_of = |pid: &str| -> Vec<String> {
            feature["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    if p["message"].is_object() {
                        &p["message"]
                    } else {
                        p
                    }
                })
                .find(|p| p["parameterId"].as_str() == Some(pid))
                .and_then(|p| p["queries"].as_array())
                .map(|qs| {
                    qs.iter()
                        .map(|q| {
                            if q["message"].is_object() {
                                &q["message"]
                            } else {
                                q
                            }
                        })
                        .flat_map(|q| {
                            q["geometryIds"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(Value::as_str)
                                .map(String::from)
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let ids = ids_of(param_id);
        if std::env::var_os("CADRS_ONSHAPE_DEBUG").is_some() {
            eprintln!("GEOMETRY {fid} {param_id}: ids {ids:?}");
        }
        let [id] = ids.try_into().ok()?;
        let owner = ids_of("ownerPart").into_iter().next();
        // Onshape's model as it was at this feature comes first: a later feature that moves
        // or changes the body gives its entities new ids.
        let mut bodies = self.bodies_at(fid);
        // The owner part's own details, scraped where a Part Studio of very many bodies has
        // its details cut short (`parts/bodydetails-<part id>.json`).
        if let Some(o) = &owner
            && !bodies.iter().any(|b| b["id"].as_str() == Some(o))
        {
            let name: String = o
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let file = self
                .raw
                .dir
                .join("parts")
                .join(format!("bodydetails-{name}.json"));
            if let Some(d) = crate::raw::read_json(&file) {
                bodies.extend(d["bodies"].as_array().into_iter().flatten().cloned());
            }
        }
        let mm = crate::import::point_mm;
        // The entity, in the owner's body when that is known (ids are a body's own).
        let in_body = |b: &Value| owner.as_deref().is_none_or(|o| b["id"].as_str() == Some(o));
        let entity = |kind: &str, id: &str| {
            bodies.iter().filter(|b| in_body(b)).find_map(|b| {
                b[kind]
                    .as_array()?
                    .iter()
                    .find(|x| x["id"].as_str() == Some(id))
                    .cloned()
            })
        };
        let parts = self.parts();
        let near = |a: [f64; 3], b: [f64; 3]| {
            (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt() < 1e-3
        };
        let vertex_at = |p: [f64; 3]| {
            parts.iter().find_map(|part| {
                part.solid
                    .vertices
                    .iter()
                    .find(|v| near(v.point, p))
                    .map(|v| (part, v))
            })
        };
        if let Some(v) = entity("vertices", &id) {
            let p = mm(&v["point"])?;
            let (part, v) = vertex_at(p)?;
            return Some(ConnectorOrigin::Vertex(cadrs_core::document::VertexRef {
                part: part.id,
                vertex: v.name,
                point: v.point,
            }));
        }
        // An edge: the cadrs edge through its start, quarter, middle and end, of its length.
        if let Some(e) = entity("edges", &id) {
            let g = &e["geometry"];
            let on: Vec<[f64; 3]> = ["startPoint", "quarterPoint", "midPoint", "endPoint"]
                .iter()
                .filter_map(|k| mm(&g[*k]))
                .collect();
            let length = g["length"].as_f64().map(|l| l * 1000.0);
            if on.len() < 3 {
                return None;
            }
            let mut best: Option<(f64, ConnectorOrigin)> = None;
            for part in &parts {
                for edge in &part.solid.edges {
                    if edge.smooth || edge.points.len() < 2 {
                        continue;
                    }
                    let along: f64 = edge
                        .points
                        .windows(2)
                        .map(|w| {
                            (0..3)
                                .map(|i| (w[1][i] - w[0][i]).powi(2))
                                .sum::<f64>()
                                .sqrt()
                        })
                        .sum();
                    // (A curve's points are chords: a little short of its length.)
                    if length.is_some_and(|l| (along - l).abs() > 0.02 * l + 1e-3) {
                        continue;
                    }
                    let off = on
                        .iter()
                        .map(|p| polyline_distance(&edge.points, *p))
                        .fold(0.0, f64::max);
                    if off > 0.05 + 0.002 * along {
                        continue;
                    }
                    if best.as_ref().is_none_or(|(d, _)| off < *d) {
                        best = Some((
                            off,
                            ConnectorOrigin::Edge(cadrs_core::document::EdgeRef {
                                part: part.id,
                                edge: edge.name,
                                seed: edge.points[edge.points.len() / 2],
                            }),
                        ));
                    }
                }
            }
            return best.map(|(_, o)| o);
        }
        let face = entity("faces", &id)?;
        let s = &face["surface"];
        if !s["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("plane"))
        {
            return None;
        }
        let (o, n) = (
            mm(&s["origin"])?,
            mm(&s["normal"]).map(|v| v.map(|x| x / 1000.0))?,
        );
        // The connector's own vertex picks the face among those in the plane.
        let at = ids_of("secondaryOriginQuery")
            .into_iter()
            .next()
            .and_then(|v| entity("vertices", &v))
            .and_then(|v| mm(&v["point"]));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        parts.iter().find_map(|part| {
            part.solid.faces.iter().enumerate().find_map(|(i, x)| {
                let pl = x.plane?;
                let pn = pl.normal();
                let len = dot(pn, pn).sqrt();
                if (dot(pn, n) / len).abs() < 1.0 - 1e-6
                    || (dot(
                        [
                            pl.origin[0] - o[0],
                            pl.origin[1] - o[1],
                            pl.origin[2] - o[2],
                        ],
                        n,
                    ))
                    .abs()
                        > 1e-3
                {
                    return None;
                }
                let on = match at {
                    Some(p) => part
                        .solid
                        .vertices
                        .iter()
                        .any(|v| near(v.point, p) && v.name.faces.contains(&x.name)),
                    None => true,
                };
                on.then(|| {
                    ConnectorOrigin::Face(cadrs_core::document::FaceRef {
                        part: part.id,
                        face: x.name,
                        seed: part.solid.face_point(i).unwrap_or(o),
                    })
                })
            })
        })
    }
}

impl PartStudio<'_> {
    /// Keeps the way round a rotation turns that puts more of the parts it moved or copied on
    /// vertices of Onshape's finished model (`bodydetails.json`); as read where neither does.
    fn settle_rotation(
        &mut self,
        fid: &str,
        as_read: TransformFeature,
        other: TransformFeature,
    ) -> Result<(), CommandError> {
        let moved = as_read.parts.clone();
        self.settle(
            fid,
            FeatureKind::Transform(as_read),
            FeatureKind::Transform(other),
            moved,
            "Transform",
        )
    }

    /// Of two readings of a feature that differ in a sense Onshape chooses and its document
    /// doesn't say (which way an edge runs), keeps the one that puts more of the feature's
    /// parts and of `moved` on vertices of Onshape's finished model (`bodydetails.json`);
    /// `as_read`, already added, where neither does.
    fn settle(
        &mut self,
        fid: &str,
        as_read: FeatureKind,
        other: FeatureKind,
        moved: Vec<cadrs_core::PartId>,
        label: &str,
    ) -> Result<(), CommandError> {
        let details =
            crate::raw::read_json(&self.raw.dir.join("bodydetails.json")).unwrap_or(Value::Null);
        let finished: Vec<[f64; 3]> = details["bodies"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|b| b["vertices"].as_array().into_iter().flatten())
            .filter_map(|v| crate::import::point_mm(&v["point"]))
            .collect();
        if finished.is_empty() {
            return Ok(());
        }
        let id = self.feature_id(fid);
        let on_finished = |s: &mut Self| -> usize {
            s.parts()
                .iter()
                .filter(|p| p.id.feature == id || moved.contains(&p.id))
                .flat_map(|p| p.solid.vertices.iter().map(|v| v.point))
                .filter(|p| {
                    finished
                        .iter()
                        .any(|q| (0..3).all(|k| (p[k] - q[k]).abs() < 1e-3))
                })
                .count()
        };
        let set = |s: &mut Self, kind: FeatureKind| {
            s.s.run(&cadrs_core::commands::SetFeature {
                element: s.el,
                feature: id,
                kind,
                label: label.into(),
            })
        };
        let before = on_finished(self);
        set(self, other)?;
        if on_finished(self) <= before {
            set(self, as_read)?;
            self.parts();
        }
        Ok(())
    }
}

/// How far `p` is from a polyline (mm).
fn polyline_distance(points: &[[f64; 3]], p: [f64; 3]) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    points
        .windows(2)
        .map(|w| {
            let (d, r) = (sub(w[1], w[0]), sub(p, w[0]));
            let len = dot(d, d);
            let t = if len > 0.0 {
                (dot(r, d) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let off = sub(r, [d[0] * t, d[1] * t, d[2] * t]);
            dot(off, off).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

impl PartStudio<'_> {
    /// The mate connectors a parameter's queries pick: a Mate connector feature's
    /// (`<id>.mateConnectorOp`), or the copy a Transform made of one (`<id>.opPattern`).
    fn connector_entities(&self, f: &Value) -> Vec<ConnectorRef> {
        let mut out = Vec::new();
        for q in param(f, "entities")
            .and_then(|p| p["queries"].as_array())
            .into_iter()
            .flatten()
        {
            let Some(v) = q["queryString"]
                .as_str()
                .and_then(|s| crate::query::decode(s).ok().flatten())
            else {
                continue;
            };
            let Some(op) = v.get("operationId").and_then(Q::as_str) else {
                continue;
            };
            let Some(id) = self.features.get(op_feature(op)) else {
                continue;
            };
            let kind = self
                .s
                .doc
                .element(self.el)
                .and_then(|e| e.feature(*id))
                .map(|x| &x.kind);
            let connector = match kind {
                Some(FeatureKind::MateConnector(_)) => true,
                Some(FeatureKind::Transform(t)) => !t.connectors.is_empty() && t.copies(),
                _ => false,
            };
            if connector && !out.contains(&ConnectorRef::Feature(*id)) {
                out.push(ConnectorRef::Feature(*id));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A mate connector on an edge is matched to cadrs's edge by Onshape's points on it: the
    /// distance is to the polyline's nearest segment, not to its nearest vertex.
    #[test]
    fn a_point_s_distance_from_a_polyline_is_to_its_segments() {
        let line = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
        assert!((polyline_distance(&line, [5.0, 0.0, 3.0]) - 3.0).abs() < 1e-12);
        assert!((polyline_distance(&line, [12.0, 5.0, 0.0]) - 2.0).abs() < 1e-12);
        assert!((polyline_distance(&line, [-3.0, 4.0, 0.0]) - 5.0).abs() < 1e-12);
        assert!(polyline_distance(&line[..1], [1.0, 0.0, 0.0]).is_infinite());
    }

    /// A tapped hole comes across tapped, with the thread cadrs' tables name; a clearance hole
    /// as one; a custom size, or a thread the tables lack, drilled (and the import says so).
    #[test]
    fn a_hole_keeps_its_thread() {
        use cadrs_core::hole::{Fit, HoleStandard, HoleType};
        let tapped = json!({"standard": "ISO", "type": "Tapped", "size": "M4", "pitch": "0.7 mm"});
        assert_eq!(
            hole_thread(Some(&tapped)),
            Some(Ok(HoleThread {
                standard: HoleStandard::Iso,
                hole_type: HoleType::Tapped,
                size: "M4".into(),
                pitch: "M4x0.7".into(),
                fit: Fit::Normal,
            }))
        );
        let inch = json!({"standard": "ANSI", "type": "Tapped", "size": "1/4", "pitch": "20 tpi"});
        let t = hole_thread(Some(&inch)).unwrap().unwrap();
        assert_eq!(
            (t.standard, t.pitch.as_str()),
            (HoleStandard::Ansi, "1/4-20 UNC")
        );
        let clear = json!({"standard": "ISO", "type": "Clearance", "size": "M6", "fit": "Close"});
        let c = hole_thread(Some(&clear)).unwrap().unwrap();
        assert_eq!(
            (c.hole_type, c.fit, c.pitch.as_str()),
            (HoleType::Clearance, Fit::Close, "")
        );
        // A custom hole has no type: drilled, and nothing to say.
        assert_eq!(hole_thread(Some(&json!({"standard": "Custom"}))), None);
        assert_eq!(hole_thread(None), None);
        // A thread the tables lack: drilled, with a note.
        let odd = json!({"standard": "ISO", "type": "Tapped", "size": "M4", "pitch": "0.33 mm"});
        assert!(hole_thread(Some(&odd)).unwrap().is_err());
    }

    /// A revolve whose dialog says Full is a whole turn however Onshape stored that: issue 355's
    /// came across as the 30 degrees its unused `angle` holds, a twelfth of the part.
    #[test]
    fn a_full_revolve_is_full_however_it_is_stored() {
        let revolve = |ps: Value| json!({"featureType": "revolve", "parameters": ps});
        let angle = json!({"parameterId": "angle", "expression": "30 deg"});
        for (ps, want) in [
            (
                json!([{"parameterId": "revolveType", "value": "FULL"}, angle]),
                RevolveType::Full,
            ),
            (
                json!([{"parameterId": "revolveType", "value": "ONE_DIRECTION"}, angle]),
                RevolveType::Blind,
            ),
            (
                json!([{"parameterId": "revolveType", "value": "SYMMETRIC"}, angle]),
                RevolveType::Symmetric,
            ),
            (
                json!([{"parameterId": "fullRevolve", "value": true},
                       {"parameterId": "endBound", "value": "BLIND"}, angle]),
                RevolveType::Full,
            ),
            (
                json!([{"parameterId": "fullRevolve", "value": false},
                       {"parameterId": "symmetric", "value": true}, angle]),
                RevolveType::Symmetric,
            ),
            (
                json!([{"parameterId": "fullRevolve", "value": false}, angle]),
                RevolveType::Blind,
            ),
        ] {
            assert_eq!(PartStudio::revolve_kind(&revolve(ps.clone())), want, "{ps}");
        }
    }
}
