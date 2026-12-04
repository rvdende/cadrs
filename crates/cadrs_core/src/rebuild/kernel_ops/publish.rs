//! Rebuilding a Publish geometry feature (issue #456; the model is [`crate::publish`]). A child
//! of `rebuild::kernel_ops`, so it shares its helpers.
//!
//! The picked parts' bodies and copies of the picked faces (one surface body per part they lie
//! on) are gathered unmerged into one body (`Kernel::compound`), its faces named as instance 1
//! of a pattern under the feature (so they never clash with the faces they copy); the picked
//! edges become one curve under the feature's id; the record ([`Published`]) names the sketches
//! and mate connectors. The inputs are left as they were.

use super::*;
use cadrs_kernel::Kernel;
use cadrs_sketch::{FaceName, FaceOrigin};

use crate::publish::{PublishFeature, Published};

impl Rebuilder {
    /// The Publish geometry feature (see the module docs).
    pub(in crate::rebuild) fn publish(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &PublishFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        if let Some(p) = x.problem() {
            return Err(p.into());
        }
        let op = id.0;
        let mut next = (**state).clone();
        let n = next.published.len() + 1;
        let name = if x.name.trim().is_empty() {
            format!("Published {n}")
        } else {
            x.name.trim().to_string()
        };
        // Sketches and connectors: named, if they are still there.
        for s in &x.sketches {
            if !before
                .iter()
                .any(|f| f.id == *s && matches!(f.kind, FeatureKind::Sketch(_)))
            {
                return Err("A sketch to publish no longer exists".into());
            }
        }
        for c in &x.connectors {
            if !state.connectors.contains_key(c) {
                return Err("A mate connector to publish no longer exists".into());
            }
        }
        // Edges: one curve of their exact B-splines.
        let mut pieces: Vec<cadrs_kernel::Bspline3> = Vec::new();
        for e in &x.edges {
            let (part, ids) =
                super::applied::edge_ids(state, e).ok_or("An edge to publish no longer exists")?;
            let body = part.body.ok_or_else(|| super::super::no_body(part))?;
            for edge in ids {
                pieces.push(
                    self.kernel
                        .edge_bspline(body, edge)
                        .map_err(|e| format!("An edge can't be published: {e}"))?,
                );
            }
        }
        let curve = !pieces.is_empty();
        if curve {
            next.curves
                .insert(id, crate::surfacing::CurveGeom::Bspline(pieces));
        }
        // The bodies: the picked parts', then the faces' copies, part by part. Each input's
        // face `i` is named `instance_face(op, its name, 1)`.
        let mut owned: Vec<BodyId> = Vec::new();
        let release = |this: &mut Self, owned: &[BodyId]| {
            for b in owned {
                this.kernel.release(*b);
            }
        };
        // (body, the names of its faces in order)
        let mut inputs: Vec<(BodyId, Vec<Option<FaceName>>)> = Vec::new();
        let mut surface_only = true;
        let face_names = |ps: &PartState, n: usize| -> Vec<Option<FaceName>> {
            (0..n)
                .map(|i| ps.names.face(cadrs_kernel::FaceId(i as u64)))
                .collect()
        };
        for p in &x.parts {
            let ps = state.part(*p).ok_or("A part to publish no longer exists")?;
            let body = ps.body.ok_or_else(|| super::super::no_body(ps))?;
            let n = self.kernel.faces(body).map_err(|e| e.to_string())?.len();
            if ps.part.kind == PartKind::Solid {
                surface_only = false;
            }
            inputs.push((body, face_names(ps, n)));
        }
        // The faces, grouped by the part they are on (a face already in a picked part is left
        // out: the part brings it).
        let mut groups: Vec<(PartId, BodyId, Vec<cadrs_kernel::FaceId>)> = Vec::new();
        for f in &x.faces {
            if x.parts.contains(&f.part) {
                continue;
            }
            let (ps, ids) =
                super::face_ids(state, f).ok_or("A face to publish no longer exists")?;
            if x.parts.contains(&ps.part.id) {
                continue;
            }
            let body = ps.body.ok_or_else(|| super::super::no_body(ps))?;
            match groups.iter_mut().find(|g| g.0 == ps.part.id) {
                Some(g) => {
                    for i in ids {
                        if !g.2.contains(&i) {
                            g.2.push(i);
                        }
                    }
                }
                None => groups.push((ps.part.id, body, ids)),
            }
        }
        for (part, body, faces) in &groups {
            let r = match self.kernel.copy_faces(*body, faces) {
                Ok(r) => r,
                Err(e) => {
                    release(self, &owned);
                    return Err(format!("The faces can't be published: {e}"));
                }
            };
            let sheet = r.bodies[0];
            owned.push(sheet);
            let ps = state.part(*part).expect("found above");
            let mut names = vec![None; r.history.modified.len()];
            for (f, input) in &r.history.modified {
                if let Some(slot) = names.get_mut(f.0 as usize) {
                    *slot = ps.names.face(input.face);
                }
            }
            inputs.push((sheet, names));
        }
        let mut part = None;
        let mut out_parts: Vec<(PartId, Piece)> = Vec::new();
        if !inputs.is_empty() {
            let bodies: Vec<BodyId> = inputs.iter().map(|(b, _)| *b).collect();
            let r = match self.kernel.compound(&bodies) {
                Ok(r) => r,
                Err(e) => {
                    release(self, &owned);
                    return Err(format!("The package failed: {e}"));
                }
            };
            release(self, &owned);
            let body = r.bodies[0];
            let count = match self.kernel.faces(body) {
                Ok(f) => f.len(),
                Err(e) => {
                    self.kernel.release(body);
                    return Err(e.to_string());
                }
            };
            let mut faces: Vec<Option<FaceName>> = vec![None; count];
            for (f, input) in &r.history.modified {
                let source = inputs
                    .iter()
                    .find(|(b, _)| *b == input.body)
                    .and_then(|(_, n)| n.get(input.face.0 as usize).copied().flatten());
                if let (Some(slot), Some(sn)) = (faces.get_mut(f.0 as usize), source) {
                    *slot = Some(crate::pattern::instance_face(op, &sn, 1));
                }
            }
            let faces: Vec<FaceName> = faces
                .into_iter()
                .enumerate()
                .map(|(i, f)| {
                    f.unwrap_or_else(|| FaceName::new(op, FaceOrigin::Unnamed { index: i as u32 }))
                })
                .collect();
            let names = match self.names_from_faces(body, faces) {
                Ok(n) => n,
                Err(e) => {
                    self.kernel.release(body);
                    return Err(e);
                }
            };
            let volume = self
                .kernel
                .mass_properties(body)
                .map(|m| m.volume)
                .unwrap_or(0.0);
            let pid = Self::new_id(id, &next, &[]);
            part = Some(pid);
            out_parts.push((
                pid,
                Piece {
                    body,
                    names,
                    from: HashSet::new(),
                    volume,
                },
            ));
        }
        next.published.push(Published {
            feature: id,
            name: name.clone(),
            part,
            sketches: x.sketches.clone(),
            connectors: x.connectors.clone(),
            curve,
        });
        if out_parts.is_empty() {
            return Ok(Output {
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
            });
        }
        next.geoms = state.geoms.clone();
        let before = (next.next_part, next.next_surface);
        // Copied faces that close a volume are a solid.
        let closed = out_parts.iter().any(|(_, piece)| piece.volume > 1e-9);
        let kind = if surface_only && !closed {
            PartKind::Surface
        } else {
            PartKind::Solid
        };
        let mut out = self.finish(id, out_parts, next, op, state.geoms.clone(), kind)?;
        if let Some(st) = Arc::get_mut(&mut out.state) {
            // A package isn't counted among "Part N" or "Surface N".
            (st.next_part, st.next_surface) = before;
            if let Some(p) = st.parts.iter_mut().find(|q| Some(q.part.id) == part) {
                p.part_mut().name = name;
                let solid = p.part_mut().solid.make_mut();
                let look = crate::publish::look();
                solid.looks = solid.faces.iter().map(|f| (f.name, look)).collect();
            }
        }
        Ok(out)
    }
}
