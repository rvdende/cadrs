//! Features computed ahead on other peers (P2P compute, issue #146).
//!
//! A rebuild computes the features that don't depend on each other side by side
//! ([`Rebuilder::compute_ahead`]). With peers computing for this machine, those its threads
//! can't start at once go to them, while it computes the rest:
//!
//! - **Only what the feature reads goes.** An extrude computed ahead reads only the parts its
//!   body reaches and its merge scope (that is what makes it computable ahead, [`super::ahead_ok`]),
//!   a Boolean its tools and targets, a Transform the parts it moves ([`super::reuse_ok`]); the
//!   parts sent are those ([`ForkView::ahead_input`]), with the swept geometry of their faces.
//!   The features above it go as references when the peer has them ([`super::process`]'s
//!   `Features`), and so do the bodies ([`super::process`]'s `Body`).
//! - **Only what it changed comes back** ([`ForkView::compute_for_another`]): the parts it
//!   changed or made, the ones it removed, its new swept geometry.
//! - **What it read is checked here.** What comes back is read into a fork of this session and
//!   becomes an [`Ahead`], taken only if nothing it read has changed since
//!   ([`Rebuilder::take_ahead`]). Its geometry is taken as it comes, as a peer's whole rebuild
//!   is: only computers trusted are listed.
//! - **Waiting is bounded.** Each of this machine's threads takes the next feature, its own
//!   first, then those sent out: the peer's answer if it is in; else, if it is due well before
//!   the thread could compute it (by the measured trip and its last time), waited for a little;
//!   else computed here ([`Rebuilder::compute_ahead`]). A late answer only measures the trip.

use std::sync::Arc;

use super::persist::{read_outputs, split_bodies, write_outputs};
use super::process::AheadDone;
use super::*;

/// A state's bare output (only its state), to write it to a blob.
fn bare(state: Arc<State>) -> Output {
    Output {
        state,
        error: None,
        warning: None,
        contacts: None,
        owned: Vec::new(),
        stage: None,
        axis: None,
        dots: None,
        uses: Vec::new(),
        arrows: Vec::new(),
    }
}

fn aabb_to(b: cadrs_kernel::Aabb) -> [f64; 6] {
    [b.min.x, b.min.y, b.min.z, b.max.x, b.max.y, b.max.z]
}

fn aabb_from(a: [f64; 6]) -> cadrs_kernel::Aabb {
    cadrs_kernel::Aabb {
        min: nalgebra::Point3::new(a[0], a[1], a[2]),
        max: nalgebra::Point3::new(a[3], a[4], a[5]),
    }
}

impl ForkView<'_> {
    /// What another peer needs to compute `f` ahead on the parts `state` has: those it reads
    /// (near its planned body, [`Self::plan_ahead`], or in its merge scope; none for a New) and
    /// the swept geometry of their faces, with the rest of the state. `None`: it can't go (a
    /// state with derived parts or sheet metal, which aren't worth their bytes, or not an
    /// extrude computable ahead).
    pub(super) fn ahead_input(&self, f: &Feature, state: &State) -> Option<State> {
        use cadrs_kernel::Kernel;
        if !reuse_ok(f) || !state.derived.is_empty() || !state.sheet_metal.is_empty() {
            return None;
        }
        // A Boolean reads its tools and targets, a Transform the parts it moves: only those go.
        let named: Option<Vec<PartId>> = match &f.kind {
            FeatureKind::Boolean(b) => Some(b.tools.iter().chain(&b.targets).copied().collect()),
            FeatureKind::Transform(x) => Some(x.parts.clone()),
            _ => None,
        };
        if let Some(named) = named {
            // A Transform moves the swept geometry of its parts' operations: when a part it
            // leaves has faces of one (a multi-body extrude, a cut through several), its result
            // depends on parts not sent, and wouldn't be taken. It stays here.
            if let FeatureKind::Transform(_) = &f.kind {
                let ops: rustc_hash::FxHashSet<cadrs_kernel::OpId> = state
                    .parts
                    .iter()
                    .filter(|p| named.contains(&p.part.id))
                    .flat_map(|p| p.names.faces.iter().map(|n| n.op))
                    .collect();
                if state
                    .parts
                    .iter()
                    .filter(|p| !named.contains(&p.part.id))
                    .any(|p| p.names.faces.iter().any(|n| ops.contains(&n.op)))
                {
                    return None;
                }
            }
            return Some(Self::input_of(state, |p| named.contains(&p.part.id)));
        }
        let FeatureKind::Extrude(e) = &f.kind else {
            return None;
        };
        let new = e.op == crate::document::BooleanOp::New;
        // Its body's box (planned): the parts it may read are near it. (Wider than
        // `ahead_valid`'s reach: one part too many costs bytes, one too few a recompute.)
        let reach = match self.tools.get(&f.id) {
            Some(p) => {
                let b = self.kernel.bounding_box(p.tool.0).ok()?;
                let tol = 2e-5 * (1.0 + (b.max - b.min).norm());
                Some((b, tol))
            }
            None if new => None,
            None => return None,
        };
        let reads = |p: &PartState| -> bool {
            if e.merge_scope.contains(&p.part.id) {
                return true;
            }
            if new {
                return false;
            }
            let (Some(body), PartKind::Solid, Some((b, tol))) = (p.body, p.part.kind, reach) else {
                return false;
            };
            let Ok(pb) = self.kernel.bounding_box(body) else {
                return true;
            };
            !(0..3).any(|i| b.min[i] > pb.max[i] + tol || pb.min[i] > b.max[i] + tol)
        };
        Some(Self::input_of(state, reads))
    }

    /// `state` with only the parts `reads` keeps, and the swept geometry of their faces.
    fn input_of(state: &State, reads: impl Fn(&PartState) -> bool) -> State {
        let parts: Vec<PartState> = state.parts.iter().filter(|p| reads(p)).cloned().collect();
        let ops: rustc_hash::FxHashSet<cadrs_kernel::OpId> = parts
            .iter()
            .flat_map(|p| p.names.faces.iter().map(|n| n.op))
            .collect();
        let geoms: crate::brep::Geoms = ops
            .iter()
            .filter_map(|op| Some((*op, state.geoms.get(op)?.clone())))
            .collect();
        State {
            parts,
            geoms: Arc::new(geoms),
            ..state.clone()
        }
    }

    /// `input` as a blob for another peer: what comes before its bodies, and its bodies. The
    /// meshes of parts with a body stay here: computing reads the bodies, the parts it changes
    /// come back with new meshes, and those it leaves are taken from `input` here
    /// ([`Self::take_offloaded`]).
    pub(super) fn ahead_blob(&self, input: &State) -> Result<(Vec<u8>, Vec<Vec<u8>>), String> {
        let parts = input
            .parts
            .iter()
            .map(|p| match p.body {
                Some(_) => PartState {
                    part: Arc::new(Part {
                        solid: Default::default(),
                        ..(*p.part).clone()
                    }),
                    ..p.clone()
                },
                None => p.clone(),
            })
            .collect();
        let bare_input = State {
            parts,
            ..input.clone()
        };
        let blob = write_outputs(self.kernel, &[(0, 0, &bare(Arc::new(bare_input)))])?;
        split_bodies(&blob)
    }

    /// Computes `features[index]` for another peer on the parts of `blob` (an
    /// [`Self::ahead_input`] as [`Self::ahead_blob`] wrote it), in a fork of this session: what
    /// it changed, as [`Self::take_offloaded`] reads it there.
    pub(crate) fn compute_for_another(
        &self,
        features: &[Feature],
        index: usize,
        blob: &[u8],
    ) -> Result<AheadDone, String> {
        let f = features
            .get(index)
            .ok_or("no such feature in the list sent")?;
        if !reuse_ok(f) {
            return Err(format!("{} can't be computed ahead", f.name));
        }
        let mut w = self.rebuilder();
        let (_, _, input) = read_outputs(&mut w.kernel, blob, |_| false)?
            .pop()
            .ok_or("nothing to compute on")?;
        let state = input.state;
        let t0 = web_time::Instant::now();
        let output = w.compute_noting_meshes(&features[..index], f, &state);
        let nanos = t0.elapsed().as_nanos() as u64;
        let changed = parts_changed(&state, &output.state);
        let removed: Vec<PartId> = changed
            .iter()
            .filter(|(_, _, now)| now.is_none())
            .map(|(id, ..)| *id)
            .collect();
        let made: rustc_hash::FxHashSet<PartId> = changed
            .iter()
            .filter(|(_, _, now)| now.is_some())
            .map(|(id, ..)| *id)
            .collect();
        let parts: Vec<PartState> = output
            .state
            .parts
            .iter()
            .filter(|p| made.contains(&p.part.id))
            .cloned()
            .collect();
        let geoms: crate::brep::Geoms = output
            .state
            .geoms
            .iter()
            .filter(|(op, g)| !state.geoms.get(op).is_some_and(|w| Arc::ptr_eq(w, g)))
            .map(|(op, g)| (*op, g.clone()))
            .collect();
        let diff = Output {
            state: Arc::new(State {
                parts,
                geoms: Arc::new(geoms),
                ..(*output.state).clone()
            }),
            ..output
        };
        let blob = write_outputs(&w.kernel, &[(0, nanos, &diff)])?;
        Ok(AheadDone {
            blob: serde_bytes::ByteBuf::from(blob),
            removed,
            footprint: w.footprint.map(aabb_to),
            nanos,
        })
    }

    /// Another peer's answer for a feature it computed ahead on `input` (this machine's
    /// [`Self::ahead_input`]): its result on `input`, read into a fork of this session, as one
    /// computed here would be.
    pub(super) fn take_offloaded(&self, input: Arc<State>, done: AheadDone) -> Option<Ahead> {
        let mut fork = self.kernel.fork();
        let (_, _, diff) = read_outputs(&mut fork, &done.blob, |_| false).ok()?.pop()?;
        let mut made = (*input).clone();
        if !done.removed.is_empty() {
            made.parts.retain(|p| !done.removed.contains(&p.part.id));
        }
        let mut new = Vec::new();
        for p in &diff.state.parts {
            match made.parts.iter_mut().find(|q| q.part.id == p.part.id) {
                Some(q) => *q = p.clone(),
                None => new.push(p.clone()),
            }
        }
        made.parts.extend(new);
        made.next_part = diff.state.next_part;
        made.next_surface = diff.state.next_surface;
        if !diff.state.geoms.is_empty() {
            let mut geoms = (*input.geoms).clone();
            geoms.extend(diff.state.geoms.iter().map(|(op, g)| (*op, g.clone())));
            made.geoms = Arc::new(geoms);
        }
        // What `ahead_valid` compares by value comes as it was there (a change is seen).
        made.planes = diff.state.planes.clone();
        made.connectors = diff.state.connectors.clone();
        made.connector_owners = diff.state.connector_owners.clone();
        made.composites = diff.state.composites.clone();
        made.published = diff.state.published.clone();
        made.curves = diff.state.curves.clone();
        let output = Output {
            state: Arc::new(made),
            ..diff
        };
        Some(Ahead {
            kernel: Some(fork),
            output,
            time: Duration::from_nanos(done.nanos),
            footprint: done.footprint.map(aabb_from),
            snapshot: input,
            from_peer: true,
        })
    }
}

impl Rebuilder {
    /// Computes features ahead for another peer, side by side ([`Self::compute_for_another`]),
    /// each answer sent as it is done; once `cancelled`, the rest are answered as stopped.
    pub(crate) fn compute_for_others(
        &self,
        features: &[Feature],
        jobs: Vec<(u64, usize, Vec<u8>)>,
        cancelled: &std::sync::atomic::AtomicBool,
    ) {
        use rayon::prelude::*;
        let _computing = process::computing_ahead();
        let fork = self.fork_view();
        jobs.into_par_iter().for_each(|(id, index, blob)| {
            let stopped = || cancelled.load(std::sync::atomic::Ordering::Relaxed);
            let done = if stopped() {
                Err("stopped".into())
            } else {
                // (One computed after the requester stopped wanting it isn't sent.)
                fork.compute_for_another(features, index, &blob)
                    .and_then(|d| {
                        if stopped() {
                            Err("stopped".into())
                        } else {
                            Ok(d)
                        }
                    })
            };
            process::emit(&process::Event::AheadOne(id, done));
        });
    }
}
