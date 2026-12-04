//! Rebuilding a Part Studio's parts from its feature list (P3.1; parts and booleans since P3.3).
//!
//! - **Parts** are carried through the feature list: an extrude with New makes parts (one per
//!   separate solid), Add joins its body to the parts in its merge scope, Remove cuts it from
//!   them and Intersect keeps the overlap; the Boolean feature combines parts; Delete part
//!   removes them. A part keeps its [`PartId`] (and so its name) while later features change it;
//!   a part a boolean splits keeps its id on its largest piece, the other pieces become new
//!   parts, as in Onshape.
//! - **Merge scope** (PS5.4): Merge with all acts on every part; an explicit scope on those
//!   parts; an empty scope on the parts the new body touches (Add) or overlaps (Remove,
//!   Intersect). [`Build::contacts`] tells the Extrude dialog what the new body touches, so it
//!   can pick Add by itself (PS5.2).
//! - Every body goes through the solid-modelling kernel ([`cadrs_kernel`]'s native B-rep kernel,
//!   with the default `brep` feature; without it, only blind New extrudes, as the prism mesh of
//!   [`crate::solid`]).
//! - **Per-feature cache.** Each feature's result (the parts after it, with their kernel bodies,
//!   display meshes and mass properties, and its error) is cached under a key that chains the
//!   keys of all the features before it with its own parameters. An edit changes the keys from
//!   the edited feature on, so a rebuild recomputes from the first changed feature.
//! - **Off the main thread.** All kernel work runs on one worker thread, which owns the kernel
//!   session and the cache. [`request`] starts a rebuild and returns at once (the app shows the
//!   old parts until the new ones arrive); [`build`] waits for it.
//! - **Errors.** A feature that can't be built (the kernel refused, its regions are gone, …)
//!   gets an error message in [`Build::errors`] and leaves the parts as they were; the feature
//!   list shows it in red. Kernel exceptions come back as errors (see `cadrs_kernel`), and a
//!   panic while rebuilding fails that rebuild instead of the app.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;
use web_time::Instant;

use cadrs_kernel::BodyId;
use cadrs_sketch::geom::BezierGeom;
use cadrs_sketch::region::{Piece, Region};
use cadrs_sketch::{CurveId, CurveKind, Sketch, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::brep::{ChainGeom, ProfileGroup};
use crate::document::{BodyType, ExtrudeFeature, Feature, FeatureKind, RegionRef};
use crate::export::{StepFile, StepRequest};
use crate::ids::{FeatureId, PartId};
use crate::parts::{Part, PartKind};

/// Import and export jobs on the worker (P3F.2).
pub mod exchange;
/// Features computed ahead on other peers (P2P compute).
#[cfg(all(feature = "brep", not(target_arch = "wasm32")))]
mod offload;
#[cfg(feature = "brep")]
pub mod persist;
/// The kernel in a process of its own, so a crash in it isn't the app's.
pub mod process;
#[cfg(feature = "brep")]
pub mod session;
/// Work on the kernel session as named requests, which can run in the kernel process.
pub mod task;

/// The result of rebuilding a feature list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Build {
    /// Every part, in the order they were made ("Part 1", "Part 2", …).
    pub parts: Vec<Part>,
    /// The features that failed, with why.
    pub errors: Vec<(FeatureId, String)>,
    /// The features that built with a warning (P3.10, PS11.1: Onshape's yellow state), with why.
    pub warnings: Vec<(FeatureId, String)>,
    /// What each extrude's new body touches and overlaps among the parts before it.
    pub contacts: HashMap<FeatureId, Contacts>,
    /// The default name of every part the features made, including the ones a later feature
    /// joined to another or deleted (a Boolean's tools list still names them).
    pub names: Vec<(PartId, String)>,
    /// How long the rebuild took.
    pub elapsed: Duration,
    /// How many features were computed rather than taken from the cache.
    pub computed: usize,
    /// How many of those other peers computed (P2P compute, `rebuild::offload`).
    #[serde(default)]
    pub from_peers: usize,
    /// The last part feature's parts before it and its new body, if it is an extrude that
    /// joins parts (Add): the dialog previews the body over the parts as they were.
    pub stage: Option<(FeatureId, Stage)>,
    /// Each revolve's axis: its origin and unit direction (after its flip; the first end turns
    /// counter-clockwise about it), for the dialog's angle arrow. Each extrude's start and
    /// direction the same way (after its flip), for the dialog's depth arrow.
    pub axes: HashMap<FeatureId, (Vec3, Vec3)>,
    /// Each Plane feature's frame (P3.7), where it built.
    pub planes: HashMap<FeatureId, cadrs_sketch::PlaneFrame>,
    /// Each curve feature's curve (a Helix, a Projected curve), where it built.
    pub curves: HashMap<FeatureId, crate::surfacing::CurveGeom>,
    /// Each Mate connector feature's frame (P3.8), where it built.
    pub connectors: HashMap<FeatureId, cadrs_sketch::PlaneFrame>,
    /// Each pattern's instances with where their Skip dots go (P3.8, PS22.5).
    pub dots: HashMap<FeatureId, Vec<crate::pattern::InstanceDot>>,
    /// Each loft's picked directions as arrows (origin, unit direction; P3.11, PS20.4).
    pub arrows: HashMap<FeatureId, Vec<(Vec3, Vec3)>>,
    /// How long each part feature took to regenerate (P3.9, PS2.6), in list order: the time of
    /// the rebuild that computed it (a feature taken from the cache keeps its time).
    pub times: Vec<(FeatureId, Duration)>,
    /// P3.11 (PS11.2): per feature, the features it depended on that its references don't name
    /// (a fillet's tangent chain running over another fillet's faces), for Show dependencies.
    pub uses: HashMap<FeatureId, Vec<FeatureId>>,
    /// P3H.6: the composite parts (their parts are in `parts` too), in list order.
    pub composites: Vec<crate::transform::Composite>,
    /// Issue #456: the Publish geometry packages, in list order.
    #[serde(default)]
    pub published: Vec<crate::publish::Published>,
    /// P3D.1 (IR5.2): for each feature that failed or warned, the inputs that no longer resolve,
    /// as positions in its main selection list (an extrude's or revolve's regions, then its
    /// whole sketches, then its faces; a fillet's or chamfer's edges and faces). The dialog keeps
    /// them in their field as "Missing Face of Sketch 3" rather than dropping them.
    pub missing: HashMap<FeatureId, Vec<usize>>,
    /// P3G.4 (DV3.5): what each Derived feature brought in.
    pub derived: HashMap<FeatureId, crate::derived::DerivedOutput>,
    /// P3G.4: the derived sketches, placed (each a sketch on a frame of its own, named after the
    /// Derived feature): later features take their regions like any sketch's.
    pub derived_sketches: Vec<Feature>,
    /// P3I.2: each Sheet metal model's definition, flat pattern and parts (the "sheet metal
    /// contexts", SM1.3), in list order; a failed model keeps its context (the flat view shows
    /// why, SM1.5).
    pub sheet_metal: Vec<crate::sheetmetal::SheetMetalContext>,
    /// The members every Frame feature made (issue #266), in list order: their parts, sections,
    /// lengths and end cuts, for the cut list ([`crate::frame::cut_list`]). A member whose part a
    /// later feature joined to another or deleted is still listed: keep those of `parts`.
    #[serde(default)]
    pub frames: Vec<crate::frame::MemberInfo>,
    /// How many members meet at each Frame feature's corner overrides (the dialog offers the
    /// next pair where three or more do).
    #[serde(default)]
    pub frame_corners: Vec<crate::frame::OverrideCorners>,
    /// It was stopped before it finished ([`Pending::stop`], a newer request for the same list):
    /// its parts are those of the features before where it stopped. Never the list's result.
    pub stopped: bool,
}

/// P3D.1: how a feature came out of the last rebuild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeatureStatus {
    Ok,
    /// Built, but something it uses is gone or didn't take (Onshape's yellow state).
    Warning(String),
    /// Failed, with why.
    Error(String),
}

/// The parts before an Add extrude and the body it adds to them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub before: Vec<Part>,
    pub tool: Arc<crate::solid::Solid>,
    /// More bodies drawn with `tool`: a Sheet metal model's other folded parts (P3I.2), shown
    /// translucent over the part it converts while its edges to bend are picked.
    #[serde(default)]
    pub more: Vec<Arc<crate::solid::Solid>>,
    /// A Remove's preview: `before` are the parts after the cut, and `tool` with `more` the
    /// material it removes from them (drawn red through the see-through parts).
    #[serde(default)]
    pub remove: bool,
}

/// More faces than a CAD body has: an imported mesh's facets (as the kernel's own limit for
/// merging faces). Checks only for the dialogs' sake skip such a part.
const HUGE_FACES: usize = 10_000;

/// How close (mm) surfaces' edges must be for a surface Add to join them there (the curves of
/// projections, blends and lofts through them are fitted within about this).
const SURFACE_JOIN: f64 = 1e-4;

/// The parts an extrude's new body meets (before its boolean).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Contacts {
    /// Parts it touches or overlaps (joined by Add).
    pub touches: Vec<PartId>,
    /// Parts it overlaps (with volume: cut by Remove).
    pub overlaps: Vec<PartId>,
}

impl Build {
    /// Why a feature failed, if it did.
    pub fn error(&self, feature: FeatureId) -> Option<&str> {
        self.errors
            .iter()
            .find(|(f, _)| *f == feature)
            .map(|(_, e)| e.as_str())
    }

    /// Why a feature built with a warning (P3.10, PS11.1), if it did.
    pub fn warning(&self, feature: FeatureId) -> Option<&str> {
        self.warnings
            .iter()
            .find(|(f, _)| *f == feature)
            .map(|(_, e)| e.as_str())
    }

    /// P3D.1: the feature's status: failed, built with a warning, or fine.
    pub fn status(&self, feature: FeatureId) -> FeatureStatus {
        match (self.error(feature), self.warning(feature)) {
            (Some(e), _) => FeatureStatus::Error(e.to_string()),
            (None, Some(w)) => FeatureStatus::Warning(w.to_string()),
            _ => FeatureStatus::Ok,
        }
    }

    /// P3D.1: the positions of the feature's inputs that no longer resolve (see
    /// [`Build::missing`]).
    pub fn missing_inputs(&self, feature: FeatureId) -> &[usize] {
        self.missing.get(&feature).map_or(&[], |v| v.as_slice())
    }

    /// The part with this id.
    pub fn part(&self, id: PartId) -> Option<&Part> {
        self.parts.iter().find(|p| p.id == id)
    }

    /// A rebuild in which every part feature failed with `why`.
    fn failed(features: &[Feature], why: &str) -> Self {
        Self {
            errors: features
                .iter()
                .filter(|f| f.is_part_feature())
                .map(|f| (f.id, why.to_string()))
                .collect(),
            ..Self::default()
        }
    }
}

/// A part as the rebuild carries it: the part, its kernel body and its names. (The part shared:
/// every feature copies the parts it starts from, 629 of them in a house, and a part held here
/// whole made each copy a few hundred kilobytes of fresh pages.)
#[derive(Clone, Serialize, Deserialize)]
struct PartState {
    part: Arc<Part>,
    body: Option<BodyId>,
    names: Arc<cadrs_kernel::BodyNames>,
}

impl PartState {
    /// The part to change (copied first if another state shares it).
    fn part_mut(&mut self) -> &mut Part {
        Arc::make_mut(&mut self.part)
    }
}

/// The parts after a feature.
#[derive(Clone, Default, Serialize, Deserialize)]
struct State {
    parts: Vec<PartState>,
    /// The number the next new part gets ("Part N") and the next surface ("Surface N").
    next_part: u32,
    next_surface: u32,
    /// The swept geometry of every extrude so far (names, frames and silhouettes of faces).
    geoms: Arc<crate::brep::Geoms>,
    /// The frames of the Plane features so far (P3.7).
    planes: HashMap<FeatureId, cadrs_sketch::PlaneFrame>,
    /// The frames of the Mate connector features so far (P3.8).
    connectors: HashMap<FeatureId, cadrs_sketch::PlaneFrame>,
    /// The part owning each Mate connector (P3B.7): its frame is attached to that part's solid
    /// at the end of the rebuild, so it travels with the part into assemblies.
    connector_owners: HashMap<FeatureId, PartId>,
    /// The composite parts so far (P3H.6).
    composites: Vec<crate::transform::Composite>,
    /// The Publish geometry packages so far (issue #456).
    #[serde(default)]
    published: Vec<crate::publish::Published>,
    /// The curves of the curve features so far (a Helix, a Projected curve).
    curves: HashMap<FeatureId, crate::surfacing::CurveGeom>,
    /// P3G.4: what each Derived feature so far brought in, and its sketches (placed).
    derived: Arc<HashMap<FeatureId, crate::derived::DerivedOutput>>,
    derived_sketches: Arc<Vec<Feature>>,
    /// P3I.2: the sheet metal models so far (their definitions, flats and parts).
    #[serde(default)]
    sheet_metal: Arc<Vec<crate::sheetmetal::SheetMetalContext>>,
    /// The Frame features' members so far (issue #266).
    #[serde(default)]
    frames: Arc<Vec<crate::frame::MemberInfo>>,
    /// The Frame features' override corners so far.
    #[serde(default)]
    frame_corners: Arc<Vec<crate::frame::OverrideCorners>>,
}

/// Why a feature can't change a part with no kernel body: a derived board's component is a mesh
/// part, which modelling features leave alone.
fn no_body(p: &PartState) -> String {
    format!(
        "{} is a board component (a mesh, no solid): modelling features can't change it",
        p.part.name
    )
}

/// A mesh, the mate connectors added to it, the mesh with them, and the rebuild that last used
/// it ([`Rebuilder`]'s `with_connectors`).
type WithConnectors = (
    Arc<crate::solid::Solid>,
    Vec<crate::solid::SolidConnector>,
    Arc<crate::solid::Solid>,
    u64,
);

/// How many rebuilds a mesh with connectors is kept unused (the rebuilds of the features up to
/// each sketch on a face come between the whole list's).
const CONNECTORS_KEPT: u64 = 8;

/// With `CADRS_PROFILE` set (the kernel's profiler), reports a step of a feature's build and
/// its time since `t0`.
pub(crate) fn profiled(what: &str, t0: web_time::Instant) {
    if std::env::var_os("CADRS_PROFILE").is_some() {
        eprintln!("[profile] {what}: {:.1?}", t0.elapsed());
    }
}

/// A placed component mesh (`Rebuilder::placed_components`): the unplaced mesh it was made from,
/// the placed one and its volume properties.
type PlacedComponent = (
    Arc<crate::solid::Solid>,
    Arc<crate::solid::Solid>,
    Option<cadrs_kernel::MassProperties>,
);

impl Rebuilder {
    /// A part's kernel body; a board component (a mesh) has none, and is noted as left alone
    /// (the feature then builds with a warning naming it, [`Self::compute_noting_meshes`]).
    fn body_or_skip(&self, p: &PartState) -> Option<cadrs_kernel::BodyId> {
        if p.body.is_none() {
            let mut s = self.skipped_meshes.borrow_mut();
            if !s.contains(&p.part.name) {
                s.push(p.part.name.clone());
            }
        }
        p.body
    }

    /// [`Self::compute`], and the board components it left alone: a warning when it built,
    /// the reason when it failed (nothing else was picked).
    fn compute_noting_meshes(
        &mut self,
        before: &[Feature],
        f: &Feature,
        state: &Arc<State>,
    ) -> Output {
        self.skipped_meshes.borrow_mut().clear();
        let t0 = web_time::Instant::now();
        let mut o = self.compute(before, f, state);
        // (`CADRS_FEATURE_TIMES=1`: each feature's name and how long it took to build.)
        if std::env::var_os("CADRS_FEATURE_TIMES").is_some() {
            eprintln!(
                "[feature] {:>9.1?}  {} ({:?})",
                t0.elapsed(),
                f.name,
                std::mem::discriminant(&f.kind)
            );
        }
        let skipped = std::mem::take(&mut *self.skipped_meshes.borrow_mut());
        if !skipped.is_empty() {
            let (one, names) = (skipped.len() == 1, skipped.join(", "));
            // Nothing but components picked: nothing changed, which is a failure.
            let unchanged = o.state.parts.len() == state.parts.len()
                && o.state
                    .parts
                    .iter()
                    .zip(&state.parts)
                    .all(|(a, b)| a.part.id == b.part.id && a.part.solid.ptr_eq(&b.part.solid));
            if o.error.is_some() || unchanged {
                o.error = Some(if one {
                    format!(
                        "{names} is a board component (a mesh, no solid): modelling features can't change it"
                    )
                } else {
                    format!(
                        "{names} are board components (meshes, no solids): modelling features can't change them"
                    )
                });
            } else {
                let why = format!("Left alone (board components are meshes): {names}");
                o.warning = Some(match o.warning.take() {
                    Some(w) => format!("{w}; {why}"),
                    None => why,
                });
            }
        }
        o
    }
}

/// How many features are computed ahead at once, at most ([`Rebuilder::compute_ahead`]).
#[cfg(feature = "brep")]
const AHEAD_MAX: usize = 64;

/// A feature computed ahead of those before it, on the parts as they were then
/// ([`Rebuilder::compute_ahead`]).
#[cfg(feature = "brep")]
struct Ahead {
    /// The session it was computed in: its bodies are taken back with its result (none for a
    /// result computed before in this one, [`Rebuilder::reusable_for`]).
    kernel: Option<cadrs_kernel::DefaultKernel>,
    output: Output,
    time: Duration,
    /// The box of its body ([`Rebuilder::footprint`]).
    footprint: Option<cadrs_kernel::Aabb>,
    /// The parts it was computed on.
    snapshot: Arc<State>,
    /// Another peer computed it ([`offload`]).
    from_peer: bool,
}

/// What computing in a fork of a session reads of it ([`Rebuilder::fork_view`]): shared by the
/// threads computing features side by side (the session itself isn't).
#[cfg(feature = "brep")]
#[derive(Clone, Copy)]
struct ForkView<'a> {
    kernel: &'a cadrs_kernel::DefaultKernel,
    tools: &'a HashMap<FeatureId, Planned>,
    generation: u64,
    top_generation: u64,
    largest: usize,
}

#[cfg(feature = "brep")]
impl ForkView<'_> {
    /// A session of its own, forked.
    fn rebuilder(&self) -> Rebuilder {
        Rebuilder {
            kernel: self.kernel.fork(),
            generation: self.generation,
            top_generation: self.top_generation,
            largest: self.largest,
            ..Rebuilder::new()
        }
    }

    /// Feature `features[j]` computed ahead here, in a fork of the session.
    fn ahead_here(&self, features: &[Feature], j: usize, state: &Arc<State>) -> Ahead {
        process::crash_if_asked(&features[j]);
        let id = features[j].id;
        let mut w = Rebuilder {
            tools: self
                .tools
                .get(&id)
                .map(|t| (id, t.clone()))
                .into_iter()
                .collect(),
            ..self.rebuilder()
        };
        let t0 = Instant::now();
        let output = w.compute_noting_meshes(&features[..j], &features[j], state);
        Ahead {
            kernel: Some(w.kernel),
            output,
            time: t0.elapsed(),
            footprint: w.footprint,
            snapshot: state.clone(),
            from_peer: false,
        }
    }
}

/// An extrude's body made for planning the features computed ahead ([`Rebuilder::plan_ahead`]),
/// before its boolean.
#[cfg(feature = "brep")]
#[derive(Clone)]
struct Planned {
    tool: (BodyId, cadrs_kernel::BodyNames),
    /// The derived parts' sketches it was made with, besides the features above it (what else
    /// its regions can come from).
    sketches: Arc<Vec<Feature>>,
}

/// A feature's last result ([`ahead_ok`]), computed in order or ahead: the cache key of its
/// entry, the parts it was computed on and its body's box. An edit above it that leaves what it
/// reads alone (a window of a house, the parts away from it) gives it another cache key, and
/// this result is taken over ([`Rebuilder::reusable_for`], [`Rebuilder::take_ahead`]) instead
/// of computed again.
#[cfg(feature = "brep")]
struct Reusable {
    entry: u64,
    snapshot: Arc<State>,
    footprint: Option<cadrs_kernel::Aabb>,
}

/// What `features[i]` makes its result from besides the parts it reads ([`Reusable`]): its id
/// and every parameter, and the sketches above it an extrude extrudes or a Transform turns about
/// (an edit of one changes the result, not the parts it reads). From the features' Debug texts as the rebuild's key loop wrote them (`texts[j]` of
/// `features[j]`; `first` each id's first index).
#[cfg(feature = "brep")]
fn content_key_texts(
    features: &[Feature],
    i: usize,
    texts: &[String],
    first: &HashMap<FeatureId, usize>,
) -> u64 {
    let f = &features[i];
    let mut k = chain_key_of(0x9e_37_79_b9_7f_4a_7c_15, f, &texts[i]);
    let mut ids: Vec<FeatureId> = match &f.kind {
        FeatureKind::Extrude(e) => e
            .regions
            .iter()
            .map(|r| r.sketch)
            .chain(e.sketches.iter().copied())
            .collect(),
        FeatureKind::Transform(x) => match x.axis {
            Some(crate::document::AxisRef::SketchCurve { sketch, .. }) => vec![sketch],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if let Some(&j) = first.get(&id).filter(|&&j| j < i) {
            k = chain_key_of(k, &features[j], &texts[j]);
        }
    }
    k
}

/// Whether `f` may be computed ahead of the features before it, on the parts as they were (its
/// result taken over if nothing it reads has changed since, [`Rebuilder::take_ahead`]): an
/// extrude made from its sketches alone (blind ends, no picked faces, direction or context),
/// which reads only the parts its body reaches and its merge scope (not merged with all).
#[cfg(feature = "brep")]
fn ahead_ok(f: &Feature) -> bool {
    use crate::document::EndType;
    let FeatureKind::Extrude(e) = &f.kind else {
        return false;
    };
    e.problem().is_none()
        && e.end == EndType::Blind
        && e.second.as_ref().is_none_or(|s| s.end == EndType::Blind)
        && e.faces.is_empty()
        && e.direction.is_none()
        && e.context.is_empty()
        && !e.merge_all
}

/// Whether `f`'s last result may be taken over after an edit above it that leaves what it reads
/// alone ([`Reusable`]): an extrude that may be computed ahead ([`ahead_ok`]); a Boolean, which
/// reads only its tools and targets (not one offsetting picked faces, found on any part); a
/// Transform that moves its parts (no copies, connectors or context) by XYZ or about a sketch
/// curve, which reads only them and that sketch. (A recomputed one gives its parts new solids,
/// so none of the features after it that read them could be taken over either: a house's deck
/// moved to its floor made every edit above it rebuild the deck's 300 features.)
#[cfg(feature = "brep")]
fn reuse_ok(f: &Feature) -> bool {
    use crate::transform::TransformType;
    match &f.kind {
        FeatureKind::Extrude(_) => ahead_ok(f),
        FeatureKind::Boolean(b) => b.problem().is_none() && b.offset.is_none(),
        FeatureKind::Transform(x) => {
            x.problem().is_none()
                && !x.copies()
                && x.connectors.is_empty()
                && x.context.is_empty()
                && x.sources.is_empty()
                && match x.transform_type {
                    TransformType::TranslateXyz => true,
                    TransformType::Rotate => {
                        matches!(x.axis, Some(crate::document::AxisRef::SketchCurve { .. }))
                    }
                    _ => false,
                }
        }
        _ => false,
    }
}

#[cfg(feature = "brep")]
impl Rebuilder {
    /// The features of `features` from `i` on that may be computed now, side by side, ahead of
    /// those before them ([`reuse_ok`]: extrudes of their own sketches, Booleans, Transforms
    /// moving parts), up to the next one uncached that may not and short of
    /// the last part feature `last` (its dialog's stage is made as it is computed). Cached ones,
    /// Plane features (which only add a plane, not read by these) and ones failing uncomputed
    /// are passed: what they change is checked as each result is taken.
    fn ahead_of(
        &self,
        features: &[Feature],
        keys: &[Option<(u64, Option<String>)>],
        i: usize,
        last: usize,
    ) -> Vec<usize> {
        let mut out = Vec::new();
        for (j, f) in features.iter().enumerate().take(last).skip(i) {
            let Some((k, below)) = &keys[j] else {
                continue;
            };
            if below.is_some()
                || self.entries.contains_key(k)
                || matches!(f.kind, FeatureKind::Plane(_))
            {
                continue;
            }
            if !reuse_ok(f) {
                break;
            }
            out.push(j);
            if out.len() == AHEAD_MAX {
                break;
            }
        }
        out
    }

    /// What each of the features `run` of `features` (from [`Self::ahead_of`]) waits for among
    /// those before it in the run, on the parts `state`: extrudes' bodies made first, side by
    /// side, for their boxes ([`Self::footprint_only`]), and kept for computing them
    /// ([`Self::tools`]). One waits for another that changes or makes a part it reads (an
    /// extrude's parts near its body and merge scope, a Boolean's tools and targets, a
    /// Transform's parts); an extrude adding, removing or intersecting also for one whose
    /// changes can reach near its body (an extrude's body and the parts it reads, a Boolean's
    /// parts, anywhere for a Transform). A New extrude waits for none. (What this misses,
    /// [`Self::ahead_valid`] catches.)
    fn plan_ahead(
        &mut self,
        features: &[Feature],
        run: &[usize],
        state: &Arc<State>,
    ) -> HashMap<usize, Vec<usize>> {
        use cadrs_kernel::Kernel;
        use rayon::prelude::*;
        let computing = process::computing_ahead();
        let (kernel, tools) = (&self.kernel, &self.tools);
        let made: Vec<_> = run
            .par_iter()
            .filter(|&&j| {
                matches!(features[j].kind, FeatureKind::Extrude(_))
                    && !tools.contains_key(&features[j].id)
            })
            .map(|&j| {
                process::crash_if_asked(&features[j]);
                let mut w = Rebuilder {
                    kernel: kernel.fork(),
                    footprint_only: true,
                    ..Rebuilder::new()
                };
                w.compute_noting_meshes(&features[..j], &features[j], state);
                (w.kernel, w.tools)
            })
            .collect();
        drop(computing);
        for (fork, tools) in made {
            self.kernel.absorb(fork);
            self.tools.extend(tools);
        }
        let kernel = &self.kernel;
        let boxes: Vec<Option<cadrs_kernel::Aabb>> = run
            .iter()
            .map(|&j| {
                let p = self.tools.get(&features[j].id)?;
                kernel.bounding_box(p.tool.0).ok()
            })
            .collect();
        let grow = |b: &cadrs_kernel::Aabb| {
            let t = 2e-6 * (1.0 + (b.max - b.min).norm());
            cadrs_kernel::Aabb {
                min: b.min - nalgebra::Vector3::repeat(t),
                max: b.max + nalgebra::Vector3::repeat(t),
            }
        };
        let meet = |a: &cadrs_kernel::Aabb, b: &cadrs_kernel::Aabb| {
            !(0..3).any(|i| a.min[i] > b.max[i] || b.min[i] > a.max[i])
        };
        let solids: Vec<(PartId, cadrs_kernel::Aabb)> = state
            .parts
            .iter()
            .filter(|p| p.part.kind == PartKind::Solid)
            .filter_map(|p| Some((p.part.id, kernel.bounding_box(p.body?).ok()?)))
            .collect();
        let boxes_of = |ids: &[PartId]| -> Option<cadrs_kernel::Aabb> {
            let mut out: Option<cadrs_kernel::Aabb> = None;
            for id in ids {
                let (_, b) = solids.iter().find(|(p, _)| p == id)?;
                out = Some(match out {
                    None => *b,
                    Some(mut u) => {
                        for k in 0..3 {
                            u.min[k] = u.min[k].min(b.min[k]);
                            u.max[k] = u.max[k].max(b.max[k]);
                        }
                        u
                    }
                });
            }
            out
        };
        let union = |a: &cadrs_kernel::Aabb, b: &cadrs_kernel::Aabb| {
            let mut u = *a;
            for k in 0..3 {
                u.min[k] = u.min[k].min(b.min[k]);
                u.max[k] = u.max[k].max(b.max[k]);
            }
            u
        };
        // What each one touches: the parts it reads (and may change); the box where what it
        // makes or changes can be (`None`: anywhere, a Transform's moved parts); whether it reads
        // geometry near it besides those parts (an extrude adding, removing or intersecting).
        struct Touch {
            reads: Vec<PartId>,
            reach: Option<cadrs_kernel::Aabb>,
            near: Option<cadrs_kernel::Aabb>,
            new: bool,
        }
        let touch: Vec<Option<Touch>> = run
            .iter()
            .zip(&boxes)
            .map(|(&j, b)| match &features[j].kind {
                FeatureKind::Extrude(e) => {
                    let b = grow(b.as_ref()?);
                    let new = e.op == crate::document::BooleanOp::New;
                    let reads: Vec<(PartId, cadrs_kernel::Aabb)> = if new {
                        Vec::new()
                    } else {
                        solids
                            .iter()
                            .filter(|(id, pb)| meet(&b, pb) || e.merge_scope.contains(id))
                            .copied()
                            .collect()
                    };
                    let reach = reads.iter().fold(b, |u, (_, pb)| union(&u, pb));
                    // (Its merge scope may name a part one before it in the run makes.)
                    let mut ids: Vec<PartId> = reads.iter().map(|(p, _)| *p).collect();
                    for p in &e.merge_scope {
                        if !ids.contains(p) {
                            ids.push(*p);
                        }
                    }
                    Some(Touch {
                        reads: ids,
                        reach: Some(reach),
                        near: (!new).then_some(b),
                        new,
                    })
                }
                FeatureKind::Boolean(x) => {
                    let reads: Vec<PartId> = x.tools.iter().chain(&x.targets).copied().collect();
                    Some(Touch {
                        reach: boxes_of(&reads).map(|b| grow(&b)),
                        reads,
                        near: None,
                        new: false,
                    })
                }
                FeatureKind::Transform(x) => Some(Touch {
                    reads: x.parts.clone(),
                    reach: None,
                    near: None,
                    new: false,
                }),
                _ => None,
            })
            .collect();
        let mut deps: HashMap<usize, Vec<usize>> = HashMap::new();
        for (x, &j) in run.iter().enumerate() {
            let mut waits = Vec::new();
            for (y, &i) in run[..x].iter().enumerate() {
                let waits_for = match (&touch[y], &touch[x]) {
                    (Some(ty), Some(tx)) => {
                        // A New extrude reads nothing that was there.
                        !tx.new
                            && (
                                // It reads a part that one changes, or makes.
                                tx.reads.iter().any(|p| {
                                    ty.reads.contains(p) || p.feature == features[i].id
                                })
                                // Or geometry near its body, where that one's can be.
                                || tx.near.is_some_and(|near| {
                                    ty.reach.is_none_or(|r| meet(&r, &near))
                                })
                            )
                    }
                    _ => true,
                };
                if waits_for {
                    waits.push(i);
                }
            }
            deps.insert(j, waits);
        }
        deps
    }

    /// Computes the features `batch` of `features` side by side, each in a fork of the session,
    /// on the parts `state` (as they are before the first), for [`Self::take_ahead`] as the
    /// rebuild reaches them.
    ///
    /// With peers computing for this machine ([`process::offload_lanes`]), what this machine's
    /// threads can't start at once goes to them ([`Self::offload_ahead`]). Each thread takes the
    /// next feature: this machine's own first, then those sent out, a peer's answer when it is
    /// in; one due well before the thread could compute it is waited for a little (a late one
    /// costs the thread at most ~⅝ of computing it); otherwise it is computed here (a late
    /// answer is dropped). What is sent is written out before this machine's threads start.
    fn compute_ahead(
        &self,
        features: &[Feature],
        batch: &[usize],
        state: &Arc<State>,
        times: &HashMap<usize, Duration>,
    ) -> HashMap<usize, Ahead> {
        #[cfg(target_arch = "wasm32")]
        {
            use rayon::prelude::*;
            let _ = times;
            let _computing = process::computing_ahead();
            let fork = self.fork_view();
            batch
                .par_iter()
                .map(|&j| (j, fork.ahead_here(features, j, state)))
                .collect()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let sent = self.offload_ahead(features, batch, state, times);
            let sent_at = web_time::Instant::now();
            let trip = process::offload_trip();
            let _computing = process::computing_ahead();
            let ids: Vec<u64> = sent.iter().map(|s| s.2).collect();
            let here: Vec<usize> = batch
                .iter()
                .copied()
                .filter(|j| !sent.iter().any(|s| s.0 == *j))
                .collect();
            // Each sent out: its place, the parts sent, where its answer comes, and the answer
            // once it is in.
            type Got = Result<process::AheadDone, String>;
            type Sent = (usize, Arc<State>, mpsc::Receiver<Got>, Option<Got>);
            let left: Mutex<Vec<Sent>> = Mutex::new(
                sent.into_iter()
                    .map(|(j, input, _, rx)| (j, input, rx, None))
                    .collect(),
            );
            let next = AtomicUsize::new(0);
            let theirs = AtomicUsize::new(0);
            let out: Mutex<HashMap<usize, Ahead>> = Mutex::new(HashMap::new());
            let fork = self.fork_view();
            let work = || {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if let Some(&j) = here.get(k) {
                        let a = fork.ahead_here(features, j, state);
                        out.lock().unwrap_or_else(|e| e.into_inner()).insert(j, a);
                        continue;
                    }
                    // The ones sent out: one whose answer is in first.
                    let item = {
                        let mut left = left.lock().unwrap_or_else(|e| e.into_inner());
                        for l in left.iter_mut().filter(|l| l.3.is_none()) {
                            l.3 = l.2.try_recv().ok();
                        }
                        let i = left
                            .iter()
                            .position(|l| matches!(l.3, Some(Ok(_))))
                            .unwrap_or(0);
                        (i < left.len()).then(|| left.swap_remove(i))
                    };
                    let Some((j, input, rx, mut got)) = item else {
                        break;
                    };
                    // Not in yet: waited for when it should come well before this thread could
                    // compute it (from what it took last time, there and here), and a little
                    // after; a late one costs this thread at most ~⅝ of computing it.
                    if got.is_none()
                        && let Some(&took) = times.get(&j)
                    {
                        let due = sent_at + trip + took;
                        let now = web_time::Instant::now();
                        if due < now + took / 2 {
                            let wait = due.saturating_duration_since(now) + took / 8;
                            got = rx.recv_timeout(wait).ok();
                        }
                    }
                    let from_peer = match got {
                        Some(Ok(d)) => fork.take_offloaded(input, d),
                        _ => None,
                    };
                    let a = match from_peer {
                        Some(a) => {
                            theirs.fetch_add(1, Ordering::Relaxed);
                            a
                        }
                        None => fork.ahead_here(features, j, state),
                    };
                    out.lock().unwrap_or_else(|e| e.into_inner()).insert(j, a);
                }
            };
            let workers = rayon::current_num_threads().min(batch.len()).max(1);
            rayon::scope(|s| {
                for _ in 1..workers {
                    s.spawn(|_| work());
                }
                work();
            });
            process::offloads_ended(&ids);
            let theirs = theirs.into_inner();
            #[cfg(test)]
            process::tests_offload::TAKEN.set(process::tests_offload::TAKEN.get() + theirs);
            if !ids.is_empty() && std::env::var_os("CADRS_PROFILE").is_some() {
                eprintln!(
                    "[profile] ahead: {} sent out, {theirs} of {} from peers",
                    ids.len(),
                    batch.len()
                );
            }
            out.into_inner().unwrap_or_else(|e| e.into_inner())
        }
    }

    /// What computing in forks of this session reads of it, to share between threads.
    fn fork_view(&self) -> ForkView<'_> {
        ForkView {
            kernel: &self.kernel,
            tools: &self.tools,
            generation: self.generation,
            top_generation: self.top_generation,
            largest: self.largest,
        }
    }

    /// The features of `batch` sent to peers to compute ([`Self::compute_ahead`]): each one's
    /// place, the parts sent ([`Self::ahead_input`]), its offload id and where its answer comes.
    /// Only what this machine's threads can't start at once, at most a share for each peer as
    /// for this machine, the longest first; none that took less than twice what a trip to a peer
    /// costs.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::type_complexity)]
    fn offload_ahead(
        &self,
        features: &[Feature],
        batch: &[usize],
        state: &Arc<State>,
        times: &HashMap<usize, Duration>,
    ) -> Vec<(
        usize,
        Arc<State>,
        u64,
        std::sync::mpsc::Receiver<Result<process::AheadDone, String>>,
    )> {
        use rayon::prelude::*;
        let lanes = process::offload_lanes() as usize;
        let spare = batch.len().saturating_sub(rayon::current_num_threads());
        if lanes == 0 || spare == 0 {
            return Vec::new();
        }
        let trip = process::offload_trip();
        let mut chosen: Vec<usize> = batch
            .iter()
            .copied()
            .filter(|j| times.get(j).is_none_or(|t| *t > trip * 2))
            .collect();
        chosen.sort_by_key(|j| std::cmp::Reverse(times.get(j).copied().unwrap_or(Duration::MAX)));
        chosen.truncate(spare.min(batch.len() * lanes / (lanes + 1)));
        let fork = self.fork_view();
        let jobs: Vec<(usize, Arc<State>, Vec<u8>, Vec<Vec<u8>>)> = chosen
            .par_iter()
            .filter_map(|&j| {
                let input = fork.ahead_input(&features[j], state)?;
                let (head, bodies) = fork.ahead_blob(&input).ok()?;
                Some((j, Arc::new(input), head, bodies))
            })
            .collect();
        let mut by_lane: Vec<Vec<(usize, Arc<State>, process::AheadJob)>> =
            (0..lanes).map(|_| Vec::new()).collect();
        for (k, (j, input, head, bodies)) in jobs.into_iter().enumerate() {
            let job = process::AheadJob::new(j as u32, head, bodies);
            by_lane[k % lanes].push((j, input, job));
        }
        let mut out = Vec::new();
        for (lane, group) in by_lane.into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            let upto = group.iter().map(|g| g.0 + 1).max().unwrap_or(0) as u32;
            let (places, jobs): (Vec<(usize, Arc<State>)>, Vec<process::AheadJob>) =
                group.into_iter().map(|(j, i, job)| ((j, i), job)).unzip();
            let ids: Vec<u64> = jobs.iter().map(|j| j.id).collect();
            let answers = process::offload(lane as u32, features, upto, jobs);
            out.extend(
                places
                    .into_iter()
                    .zip(ids)
                    .zip(answers)
                    .map(|(((j, input), id), rx)| (j, input, id, rx)),
            );
        }
        out
    }

    /// Whether feature `f`'s result computed ahead ([`Self::compute_ahead`]) is what computing
    /// it on the parts `now` would give: nothing it may have read changed since its snapshot (a
    /// part near its body or in its merge scope among `changed`, the parts that differ, the
    /// state besides the parts, planes and swept geometry), and it changed only parts it read.
    fn ahead_valid(&self, a: &Ahead, f: &Feature, now: &State, changed: &[Changed]) -> bool {
        use cadrs_kernel::Kernel;
        if !reuse_ok(f) {
            return false;
        }
        let (was, made) = (&*a.snapshot, &*a.output.state);
        let rest_same = |x: &State, y: &State| {
            Arc::ptr_eq(&x.derived, &y.derived)
                && Arc::ptr_eq(&x.derived_sketches, &y.derived_sketches)
                && Arc::ptr_eq(&x.sheet_metal, &y.sheet_metal)
                && Arc::ptr_eq(&x.frames, &y.frames)
                && Arc::ptr_eq(&x.frame_corners, &y.frame_corners)
                && x.connectors == y.connectors
                && x.connector_owners == y.connector_owners
                && x.composites == y.composites
                && x.published == y.published
                && x.curves == y.curves
        };
        if !rest_same(was, now) || !rest_same(was, made) || made.planes != was.planes {
            return false;
        }
        // What it may have read: the solids its body's box reaches (as `contacts` finds them),
        // and its merge scope. (A New reads none.)
        let reach = a.footprint.map(|b| {
            let tol = 2e-6 * (1.0 + (b.max - b.min).norm());
            (b, tol)
        });
        let near = |p: &PartState| -> bool {
            let (Some(body), PartKind::Solid) = (p.body, p.part.kind) else {
                return false;
            };
            let Some((b, tol)) = reach else {
                return true;
            };
            let Ok(pb) = self.kernel.bounding_box(body) else {
                return true;
            };
            !(0..3).any(|i| b.min[i] > pb.max[i] + tol || pb.min[i] > b.max[i] + tol)
        };
        let reads = |id: PartId, p: Option<&PartState>| match &f.kind {
            FeatureKind::Extrude(e) => {
                e.op != crate::document::BooleanOp::New
                    && (e.merge_scope.contains(&id) || p.is_some_and(near))
            }
            FeatureKind::Boolean(b) => b.tools.contains(&id) || b.targets.contains(&id),
            FeatureKind::Transform(x) => x.parts.contains(&id),
            _ => true,
        };
        if changed
            .iter()
            .any(|(id, then, now)| reads(*id, *then) || reads(*id, *now))
        {
            return false;
        }
        // A Transform moves the swept geometry of the operations whose faces are all on the
        // parts it moves (`transform_moves`): which those are, and their geometry, must be as
        // they were (no part it leaves that changed has faces of theirs).
        if let FeatureKind::Transform(x) = &f.kind {
            if !was.derived.is_empty() {
                return false;
            }
            let moved: rustc_hash::FxHashSet<cadrs_kernel::OpId> = x
                .parts
                .iter()
                .filter_map(|p| was.part(*p))
                .flat_map(|p| p.names.faces.iter().map(|n| n.op))
                .collect();
            let shares = |p: &Option<&PartState>| {
                p.is_some_and(|p| p.names.faces.iter().any(|n| moved.contains(&n.op)))
            };
            if changed
                .iter()
                .any(|(_, then, now)| shares(then) || shares(now))
            {
                return false;
            }
            let same = |op: &cadrs_kernel::OpId| match (was.geoms.get(op), now.geoms.get(op)) {
                (Some(x), Some(y)) => Arc::ptr_eq(x, y),
                (x, y) => x.is_none() && y.is_none(),
            };
            if !moved.iter().all(same) {
                return false;
            }
        }
        // Its changes: only to parts it read (changed or removed).
        !parts_changed(was, made)
            .iter()
            .any(|(id, then, _)| then.is_some_and(|t| !reads(*id, Some(t))))
    }

    /// Feature `f`'s result computed ahead as computing it on the parts `now` gives it, if
    /// [`Self::ahead_valid`]: its changes made to `now` (the parts it changed and removed, its
    /// new ones numbered on from the parts made since, as `finish` numbers them, its swept
    /// geometry), its bodies taken into the session.
    fn take_ahead(&mut self, a: Ahead, f: &Feature, now: &State) -> Option<(Output, Duration)> {
        let changed = parts_changed(&a.snapshot, now);
        if !self.ahead_valid(&a, f, now, &changed) {
            return None;
        }
        let (was, made) = (&*a.snapshot, &*a.output.state);
        let own = parts_changed(was, made);
        let gone: rustc_hash::FxHashSet<PartId> = own
            .iter()
            .filter(|(_, _, m)| m.is_none())
            .map(|(id, ..)| *id)
            .collect();
        let changed_by_it: rustc_hash::FxHashMap<PartId, &PartState> = own
            .iter()
            .filter(|(_, t, _)| t.is_some())
            .filter_map(|(id, _, m)| Some((*id, (*m)?)))
            .collect();
        let mut next = now.clone();
        if !gone.is_empty() {
            next.parts.retain(|p| !gone.contains(&p.part.id));
        }
        if !changed_by_it.is_empty() {
            for p in &mut next.parts {
                if let Some(c) = changed_by_it.get(&p.part.id) {
                    *p = (*c).clone();
                }
            }
        }
        let (mut solids, mut surfaces) = (was.next_part, was.next_surface);
        for p in own
            .iter()
            .filter(|(_, t, _)| t.is_none())
            .filter_map(|(_, _, m)| *m)
        {
            let (then, name) = match p.part.kind {
                PartKind::Solid => {
                    solids += 1;
                    next.next_part += 1;
                    (format!("Part {solids}"), format!("Part {}", next.next_part))
                }
                PartKind::Surface => {
                    surfaces += 1;
                    next.next_surface += 1;
                    (
                        format!("Surface {surfaces}"),
                        format!("Surface {}", next.next_surface),
                    )
                }
            };
            if p.part.name != then || p.part.palette + 1 != solids + surfaces {
                return None;
            }
            let mut q = p.clone();
            q.part_mut().name = name;
            q.part_mut().palette = next.next_part + next.next_surface - 1;
            next.parts.push(q);
        }
        if (solids, surfaces) != (made.next_part, made.next_surface) {
            return None;
        }
        if !Arc::ptr_eq(&made.geoms, &was.geoms) {
            let mut geoms = (*now.geoms).clone();
            if let FeatureKind::Transform(_) = &f.kind {
                // The swept geometry it moved (as it was in `now`, [`Self::ahead_valid`]).
                if made.geoms.len() != was.geoms.len() {
                    return None;
                }
                for (op, g) in made.geoms.iter() {
                    if !was.geoms.get(op).is_some_and(|w| Arc::ptr_eq(w, g)) {
                        geoms.insert(*op, g.clone());
                    }
                }
            } else {
                let op = f.id.0;
                let g = made.geoms.get(&op)?;
                if made.geoms.len() != was.geoms.len() + 1 {
                    return None;
                }
                geoms.insert(op, g.clone());
            }
            next.geoms = Arc::new(geoms);
        }
        if let Some(k) = a.kernel {
            self.kernel.absorb(k);
        }
        self.footprint = a.footprint;
        let output = Output {
            state: Arc::new(next),
            ..a.output
        };
        Some((output, a.time))
    }

    /// Feature `f`'s last result ([`Reusable`]), as a result computed ahead on the parts it was
    /// computed on, while its entry is still cached.
    fn reusable_for(&mut self, k: u64) -> Option<Ahead> {
        let r = self.reusable.get(&k)?;
        let Some(e) = self.entries.get(&r.entry) else {
            self.reusable.remove(&k);
            return None;
        };
        Some(Ahead {
            kernel: None,
            output: e.output.clone(),
            time: e.time,
            footprint: r.footprint,
            snapshot: r.snapshot.clone(),
            from_peer: false,
        })
    }

    /// Lets go of the body made for planning feature `id` ([`Self::tools`]), once it is computed
    /// as `o` (unless one of `o`'s parts is that body).
    fn drop_tool(&mut self, id: FeatureId, o: &Output) {
        use cadrs_kernel::Kernel;
        if let Some(p) = self.tools.remove(&id) {
            let b = p.tool.0;
            if !o.owned.contains(&b) && !o.state.parts.iter().any(|p| p.body == Some(b)) {
                self.kernel.release(b);
            }
        }
    }

    /// The features of `ahead` past `i` whose results are no longer valid on the parts `now`
    /// ([`Self::ahead_valid`]): to compute again, on these.
    fn ahead_stale(
        &self,
        ahead: &HashMap<usize, Ahead>,
        features: &[Feature],
        i: usize,
        now: &State,
    ) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        let mut changed: Option<(*const State, Vec<Changed>)> = None;
        let mut keys: Vec<&usize> = ahead.keys().filter(|j| **j > i).collect();
        keys.sort_unstable();
        for &j in keys {
            let a = &ahead[&j];
            // (The parts that differ from a snapshot, once per snapshot.)
            if changed
                .as_ref()
                .is_none_or(|(s, _)| *s != Arc::as_ptr(&a.snapshot))
            {
                changed = Some((Arc::as_ptr(&a.snapshot), parts_changed(&a.snapshot, now)));
            }
            let (_, c) = changed.as_ref().expect("just made");
            if !self.ahead_valid(a, &features[j], now, c) {
                out.push(j);
            }
        }
        out
    }
}

/// A part that differs between two states: its id, as it was in the first, as it is in the
/// second.
#[cfg(feature = "brep")]
type Changed<'a> = (PartId, Option<&'a PartState>, Option<&'a PartState>);

/// Whether two states' entries of a part are the same part, unchanged.
#[cfg(feature = "brep")]
fn same_part(x: &PartState, y: &PartState) -> bool {
    x.body == y.body
        && x.part.solid.ptr_eq(&y.part.solid)
        && Arc::ptr_eq(&x.names, &y.names)
        && x.part.name == y.part.name
}

/// The parts that differ between `was` and `now` ([`Changed`]): those new or changed in `now`'s
/// order, then those gone in `was`'s. (Parts are added at the end and changed in place, so the
/// two lists mostly agree place by place from either end: those places are compared in step, the
/// rest by id. A feature taken over compares two states of some 600 parts, three times; by id
/// alone that was a third of a big Part Studio's rebuild after an edit high in its list.)
#[cfg(feature = "brep")]
fn parts_changed<'a>(was: &'a State, now: &'a State) -> Vec<Changed<'a>> {
    let (w, n) = (&was.parts[..], &now.parts[..]);
    let head = w
        .iter()
        .zip(n)
        .take_while(|(a, b)| a.part.id == b.part.id)
        .count();
    let tail = w[head..]
        .iter()
        .rev()
        .zip(n[head..].iter().rev())
        .take_while(|(a, b)| a.part.id == b.part.id)
        .count();
    let (wm, nm) = (&w[head..w.len() - tail], &n[head..n.len() - tail]);
    let in_step = |(a, b): (&'a PartState, &'a PartState)| {
        (!same_part(a, b)).then_some((b.part.id, Some(a), Some(b)))
    };
    let was_by_id: rustc_hash::FxHashMap<PartId, &PartState> =
        wm.iter().map(|p| (p.part.id, p)).collect();
    let mut out: Vec<Changed<'a>> = w[..head]
        .iter()
        .zip(&n[..head])
        .filter_map(in_step)
        .collect();
    out.extend(nm.iter().filter_map(|p| {
        let then = was_by_id.get(&p.part.id).copied();
        then.is_none_or(|t| !same_part(t, p))
            .then_some((p.part.id, then, Some(p)))
    }));
    out.extend(
        w[w.len() - tail..]
            .iter()
            .zip(&n[n.len() - tail..])
            .filter_map(in_step),
    );
    if !wm.is_empty() {
        let now_ids: rustc_hash::FxHashSet<PartId> = nm.iter().map(|p| p.part.id).collect();
        out.extend(
            wm.iter()
                .filter(|p| !now_ids.contains(&p.part.id))
                .map(|p| (p.part.id, Some(p), None)),
        );
    }
    out
}

impl State {
    fn part(&self, id: PartId) -> Option<&PartState> {
        self.parts.iter().find(|p| p.part.id == id)
    }
}

/// What a feature produced.
#[derive(Clone, Serialize, Deserialize)]
struct Output {
    state: Arc<State>,
    error: Option<String>,
    /// P3.10 (PS11.1): built, but something the user picked is gone or didn't take (Onshape's
    /// yellow warning state).
    warning: Option<String>,
    contacts: Option<Contacts>,
    /// The kernel bodies this feature made that its state holds.
    owned: Vec<BodyId>,
    /// An Add extrude's parts before it and its new body (for the dialog's preview).
    stage: Option<Stage>,
    /// A revolve's axis, or where an extrude's first sweep starts and the way it goes (origin,
    /// unit direction; after its flip).
    axis: Option<(Vec3, Vec3)>,
    /// A pattern's instances, for Skip instances (P3.8).
    dots: Option<Vec<crate::pattern::InstanceDot>>,
    /// P3.11 (PS11.2): features it depends on that its references don't name (the faces along
    /// a fillet's tangent chain).
    uses: Vec<FeatureId>,
    /// P3.11 (PS20.4): direction arrows to draw while it is edited (origin, unit direction): a
    /// loft's picked start and end directions at its first and last profile.
    arrows: Vec<(Vec3, Vec3)>,
}

struct Entry {
    output: Output,
    /// How long computing it took.
    time: Duration,
    /// The rebuild that last used it.
    last_used: u64,
    /// For a Derived feature: the cache keys of its source's outputs (nested sources' too).
    /// They are used whenever it is ([`Rebuilder::rebuild`]), so they live as long as it does:
    /// a later sketch on a derived face, or a change below it, finds the source still built
    /// instead of importing a STEP file again.
    sources: Vec<u64>,
}

/// Cached outputs are dropped when this many rebuilds went by without using them (by default;
/// see [`keep_unused_for`]).
const KEEP_REBUILDS: u64 = 48;

static KEEP_UNUSED: AtomicU64 = AtomicU64::new(KEEP_REBUILDS);

/// Keeps cached outputs until `rebuilds` rebuilds went by without using them (still at most
/// [`MAX_ENTRIES`]). The Onshape importer rebuilds twice a feature and builds a Derived
/// feature's source tab long before the Derived feature: with the app's 48 the source (a STEP
/// import of seconds) was gone again by then.
pub fn keep_unused_for(rebuilds: u64) {
    KEEP_UNUSED.store(rebuilds, Ordering::Relaxed);
}
/// And the oldest are dropped beyond this many, or beyond twice the part features of the largest
/// rebuild so far if that is more: a Part Studio of over a thousand part features kept losing
/// its first outputs to the cap, so every rebuild of it (opening a feature's dialog, closing
/// it) computed them again.
const MAX_ENTRIES: usize = 1024;

/// A kernel session and the per-feature cache. The app uses the one on the worker thread
/// (through [`build`] and [`request`]); tests and benchmarks can own one.
pub struct Rebuilder {
    #[cfg(feature = "brep")]
    kernel: cadrs_kernel::DefaultKernel,
    /// Set while a rebuild may be stopped early: it stops before the next feature it would
    /// compute once this is set ([`Pending::stop`]).
    stop: Option<Arc<AtomicBool>>,
    /// A page's time slice ([`inline`]): once past it, a rebuild that has computed a feature
    /// stops before the next it would compute, showing its parts as far as it got, and goes on
    /// in the next frame from the cache.
    deadline: Option<Instant>,
    entries: HashMap<u64, Entry>,
    generation: u64,
    /// The feature whose [`Stage`] is worth meshing (the last part feature).
    stage_for: Option<FeatureId>,
    /// The parts after each part feature of the rebuild in progress (P3.8: a feature pattern
    /// without Reapply copies the difference the features made).
    trail: Vec<(FeatureId, Arc<State>)>,
    /// The parts after the last rebuild (with their kernel bodies, for exports).
    last: Arc<State>,
    /// P3G.4: how deep the Derived features' source rebuilds nest.
    depth: usize,
    /// The generation of the last top-level rebuild: the outputs it used (its Derived sources'
    /// too) have `last_used` at or after it ([`Self::used_keys`]).
    top_generation: u64,
    /// The most part features a top-level rebuild has had (the cache keeps twice as many).
    largest: usize,
    /// The board components (meshes) the feature being computed left alone
    /// ([`Self::body_or_skip`]).
    skipped_meshes: std::cell::RefCell<Vec<String>>,
    /// Derived boards' solids, newest first: (outline key, body, its curves, warnings)
    /// (`kernel_ops::derived`'s `board_body_cached`).
    board_bodies: Vec<(
        u64,
        BodyId,
        Vec<crate::pcb::board3d::TaggedCurve>,
        Vec<String>,
    )>,
    /// Derived boards' placed component meshes, by feature, copy, footprint and place, with
    /// the unplaced mesh they were made from.
    placed_components: HashMap<u64, PlacedComponent>,
    /// The parts' meshes with the mate connectors they own ([`Build::parts`]), by the mesh they
    /// were made from (held, so its address stays its): the same mesh with the same connectors
    /// is the same `Arc` every rebuild (the kernel process sends a mesh it hasn't sent before
    /// whole: four of pi7zoll-gehäuse's parts, 12 MB a rebuild).
    with_connectors: HashMap<usize, WithConnectors>,
    /// Footprint models as kernel solids, unplaced (by model), for exports and drawing views of
    /// derived boards (`model_bodies_cached`).
    #[cfg(feature = "brep")]
    model_bodies: Vec<(u64, Vec<BodyId>, f64)>,
    /// The box of the body the last extrude made: for one computed ahead, where the parts it
    /// can have read lie ([`Self::take_ahead`]).
    #[cfg(feature = "brep")]
    footprint: Option<cadrs_kernel::Aabb>,
    /// An extrude makes its body for [`Self::footprint`] alone, keeps it in [`Self::tools`] and
    /// fails, to plan the features computed ahead ([`Self::plan_ahead`]).
    #[cfg(feature = "brep")]
    footprint_only: bool,
    /// Extrudes' bodies made for planning ([`Self::plan_ahead`]), by feature: what the extrude
    /// starts from when computed (made from its sketches alone, the same on any parts,
    /// [`ahead_ok`]).
    #[cfg(feature = "brep")]
    tools: HashMap<FeatureId, Planned>,
    /// Whether features may be computed ahead, side by side ([`Self::compute_ahead`]); else one
    /// at a time, in order (to compare).
    #[cfg(feature = "brep")]
    ahead: bool,
    /// Set by the app's rebuild job: the outputs restored from the session snapshot (unless
    /// this session has them) once the rebuild's keys give the final one
    /// ([`Self::restore_snapshot_key`]), not from a pass of their own over the features.
    #[cfg(feature = "brep")]
    pub(crate) restore_first: bool,
    /// The last top-level rebuild's final key ([`final_key`] of its features), for its
    /// snapshot ([`Self::plan_save`]).
    #[cfg(feature = "brep")]
    last_final: Option<u64>,
    /// Extrudes' last results, by [`content_key_texts`] ([`Reusable`]).
    #[cfg(feature = "brep")]
    reusable: HashMap<u64, Reusable>,
    /// How many results computed ahead were taken.
    #[cfg(all(test, feature = "brep"))]
    taken: usize,
}

impl Default for Rebuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// How far the rebuild thread's current rebuild is: (part features done, part features in all),
/// for the app's "Rebuilding…" indicator. Only rebuilds on that thread count, and only the
/// top-level one (not a Derived feature's source rebuilt inside it).
pub fn progress() -> (usize, usize) {
    (
        PROGRESS_DONE.load(Ordering::Relaxed),
        PROGRESS_TOTAL.load(Ordering::Relaxed),
    )
}

static PROGRESS_DONE: AtomicUsize = AtomicUsize::new(0);
static PROGRESS_TOTAL: AtomicUsize = AtomicUsize::new(0);
/// The rebuild [`progress`] is of: its [`Pending::ticket`].
static PROGRESS_TICKET: AtomicU64 = AtomicU64::new(0);
/// The tickets [`request`] hands out.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);
/// The parts of the rebuild running as far as it has got, by its ticket ([`Pending::partial`]).
static PARTIAL: Mutex<Option<(u64, Arc<Vec<Part>>)>> = Mutex::new(None);

/// How long a rebuild runs before it shows its parts as it goes ([`Pending::partial`]), and how
/// often it shows them after that: quick ones never do (an edit at the end of a list would show
/// the parts as they were before it, then after). As often as the feature list turns its pages
/// (each costs the app's frame a mesh update: every 150 ms, a rebuild of 1,000 features a
/// second stuttered).
const PARTIAL_AFTER: Duration = Duration::from_millis(400);
const PARTIAL_EVERY: Duration = Duration::from_millis(400);

/// Starts the progress of the rebuild with this ticket: nothing done yet, no parts to show.
pub(crate) fn start_progress(ticket: u64) {
    PROGRESS_TICKET.store(ticket, Ordering::Relaxed);
    PROGRESS_DONE.store(0, Ordering::Relaxed);
    PROGRESS_TOTAL.store(0, Ordering::Relaxed);
    clear_partial();
}

/// Progress and parts as they come of rebuilds done by the kernel's lanes
/// ([`process::run_remote`]), by ticket: several go on at once (and one in two lanes).
static LANES: Mutex<Option<Lanes>> = Mutex::new(None);

#[derive(Default)]
struct Lanes {
    by_ticket: HashMap<u64, LaneRebuild>,
    /// The rebuilds done lately ([`end_lanes`]): what a lane that lost the race still says of
    /// one is dropped.
    ended: std::collections::VecDeque<u64>,
}

/// How many done rebuilds [`Lanes`] remembers.
const LANES_ENDED: usize = 256;

#[derive(Default)]
struct LaneRebuild {
    progress: Option<(usize, usize)>,
    partial: Option<Arc<Vec<Part>>>,
}

fn with_lane(ticket: u64, f: impl FnOnce(&mut LaneRebuild)) {
    if let Ok(mut l) = LANES.lock() {
        let l = l.get_or_insert_with(Lanes::default);
        if !l.ended.contains(&ticket) {
            f(l.by_ticket.entry(ticket).or_default());
        }
    }
}

/// A lane's progress on the rebuild `ticket`: the furthest of the lanes doing it is shown.
pub(crate) fn lane_progress(ticket: u64, done: usize, total: usize) {
    with_lane(ticket, |l| {
        let further = l.progress.is_none_or(|(d, t)| {
            // done / total ≥ d / t, without dividing by zero.
            done * t.max(1) >= d * total.max(1)
        });
        if further {
            l.progress = Some((done, total));
        }
    });
}

/// A lane's parts so far of the rebuild `ticket`.
pub(crate) fn keep_lane_partial(ticket: u64, parts: Vec<Part>) {
    // (The lane furthest on: what is shown never goes back as two lanes race.)
    with_lane(ticket, |l| {
        if l.partial.as_ref().is_none_or(|p| parts.len() >= p.len()) {
            l.partial = Some(Arc::new(parts));
        }
    });
}

/// The rebuild `ticket` is done in every lane.
pub(crate) fn end_lanes(ticket: u64) {
    if let Ok(mut l) = LANES.lock() {
        let l = l.get_or_insert_with(Lanes::default);
        l.by_ticket.remove(&ticket);
        l.ended.push_back(ticket);
        if l.ended.len() > LANES_ENDED {
            l.ended.pop_front();
        }
    }
}

fn lane_rebuild<T>(ticket: u64, f: impl FnOnce(&LaneRebuild) -> Option<T>) -> Option<T> {
    LANES
        .lock()
        .ok()?
        .as_ref()?
        .by_ticket
        .get(&ticket)
        .and_then(f)
}

/// Forgets the parts of the rebuild that was running (it finished).
pub(crate) fn clear_partial() {
    if let Ok(mut p) = PARTIAL.lock() {
        *p = None;
    }
}

/// Keeps `parts` as those of the rebuild running ([`Pending::partial`]): the kernel process
/// sends them to the app, which keeps them so.
pub(crate) fn keep_partial(parts: Vec<Part>) {
    if let Ok(mut p) = PARTIAL.lock() {
        *p = Some((PROGRESS_TICKET.load(Ordering::Relaxed), Arc::new(parts)));
    }
}

/// The parts a build of `state` lists: all but the members of a closed composite part (P3H.6),
/// without the connectors the finished build adds to them. What a rebuild still running shows.
fn listed_parts(state: &State) -> Vec<Part> {
    let absorbed: HashSet<PartId> = state
        .composites
        .iter()
        .filter(|c| c.closed && state.part(c.part).is_some())
        .flat_map(|c| c.members.iter().copied())
        .collect();
    state
        .parts
        .iter()
        .filter(|p| !absorbed.contains(&p.part.id))
        .map(|p| (*p.part).clone())
        .collect()
}

thread_local! {
    /// Set on the rebuild thread: its rebuilds report [`progress`].
    static REPORTS_PROGRESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The geometry fingerprint this build was made with: a hash of the source that decides what a
/// rebuild makes (the kernel's included) and the compiler (see `build.rs`). Built geometry kept
/// across sessions is keyed by it, so a fix never reuses what older code built.
pub const GEOMETRY_FINGERPRINT: &str = env!("CADRS_GEOMETRY_FINGERPRINT");

/// The cache key [`Rebuilder::rebuild`] gives the last part feature of `features`: the chain of
/// every feature up to it (a snapshot of a rebuild is kept under it, [`session`]).
pub fn final_key(features: &[Feature]) -> u64 {
    chain_keys(features).last().copied().unwrap_or(CHAIN_SEED)
}

/// The cache keys [`Rebuilder::rebuild`] gives the part features of `features`, in order.
pub fn chain_keys(features: &[Feature]) -> Vec<u64> {
    let last = features.iter().rposition(Feature::is_part_feature);
    let var_errors = crate::variables::check(features, &cadrs_sketch::units::Units::default());
    let mut key = CHAIN_SEED;
    let mut keys = Vec::new();
    for i in 0..last.map_or(0, |l| l + 1) {
        let f = &features[i];
        key = chain_key(key, f);
        if !f.is_part_feature() {
            continue;
        }
        let below = parent_below(features, i).or_else(|| {
            var_errors
                .iter()
                .find(|(id, _)| *id == f.id)
                .map(|(_, w)| w.clone())
        });
        // As the rebuild: a feature that crashed the kernel process fails without being computed.
        let below =
            below.or_else(|| process::is_poisoned(key).then(|| process::CRASHED.to_string()));
        if let Some(why) = &below {
            key = chain_key_str(key, why);
        }
        keys.push(key);
    }
    keys
}

/// The cache keys of the outputs the Derived features among `features` build their sources
/// from, nested sources' too.
fn derived_source_keys(features: &[Feature]) -> Vec<u64> {
    fn go(features: &[Feature], out: &mut Vec<u64>, depth: usize) {
        for f in features {
            if let FeatureKind::Derived(d) = &f.kind
                && depth < 8
            {
                out.extend(chain_keys(&d.studio));
                go(&d.studio, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    go(features, &mut out, 0);
    out
}

/// The chain key before the first feature.
pub(crate) const CHAIN_SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// Feeds formatted text into a hasher.
struct HashWriter<'a>(&'a mut DefaultHasher);

impl std::fmt::Write for HashWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// Writes what a feature's cache key is made of: every parameter, as its derived Debug output
/// has them (floats in full precision). Not where a sketch's dimensions are written
/// ([`cadrs_sketch::Sketch::without_label_places`]): dragging a dimension's label aside changes
/// nothing that is built, and must not rebuild the sketch and everything after it.
fn write_key_text(out: &mut impl std::fmt::Write, kind: &FeatureKind) {
    let _ = match kind {
        FeatureKind::Sketch(s) if s.geometry.has_label_places() => {
            let plain = FeatureKind::Sketch(crate::SketchFeature {
                geometry: s.geometry.without_label_places(),
                ..s.clone()
            });
            write!(out, "{plain:?}")
        }
        _ => write!(out, "{kind:?}"),
    };
}

/// Whether two feature lists build the same: equal, but for where their sketches' dimensions
/// are written. The app asks for no rebuild when a command leaves them so.
pub fn builds_the_same(a: &[Feature], b: &[Feature]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a == b
                || match (&a.kind, &b.kind) {
                    (FeatureKind::Sketch(x), FeatureKind::Sketch(y)) => {
                        let same = |f: &Feature, s: &crate::SketchFeature| Feature {
                            kind: FeatureKind::Sketch(crate::SketchFeature {
                                geometry: s.geometry.without_label_places(),
                                ..s.clone()
                            }),
                            ..f.clone()
                        };
                        same(a, x) == same(b, y)
                    }
                    _ => false,
                }
        })
}

/// The cache key of a feature: its parameters chained onto the key of the features before it.
/// The cache key after feature `f`: its id and every parameter. (The id too: outputs are filed
/// under it, such as a Plane's frame, and two documents can hold features with equal parameters.)
pub(crate) fn chain_key(before: u64, f: &Feature) -> u64 {
    let mut h = DefaultHasher::new();
    before.hash(&mut h);
    f.id.0.hash(&mut h);
    write_key_text(&mut HashWriter(&mut h), &f.kind);
    h.finish()
}

/// [`chain_key`] with `f.kind`'s Debug output written already (`text`): the same key (the
/// hasher takes the text in one piece as in many).
fn chain_key_of(before: u64, f: &Feature, text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    before.hash(&mut h);
    f.id.0.hash(&mut h);
    h.write(text.as_bytes());
    h.finish()
}

fn chain_key_str(before: u64, s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    before.hash(&mut h);
    s.hash(&mut h);
    h.finish()
}

impl Rebuilder {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "brep")]
            kernel: cadrs_kernel::DefaultKernel::new(),
            stop: None,
            deadline: None,
            entries: HashMap::new(),
            generation: 0,
            stage_for: None,
            trail: Vec::new(),
            last: Arc::default(),
            depth: 0,
            top_generation: 0,
            largest: 0,
            skipped_meshes: Default::default(),
            board_bodies: Vec::new(),
            placed_components: HashMap::new(),
            with_connectors: HashMap::new(),
            #[cfg(feature = "brep")]
            model_bodies: Vec::new(),
            #[cfg(feature = "brep")]
            footprint: None,
            #[cfg(feature = "brep")]
            footprint_only: false,
            #[cfg(feature = "brep")]
            tools: HashMap::new(),
            #[cfg(feature = "brep")]
            ahead: true,
            #[cfg(feature = "brep")]
            restore_first: false,
            #[cfg(feature = "brep")]
            last_final: None,
            #[cfg(feature = "brep")]
            reusable: HashMap::new(),
            #[cfg(all(test, feature = "brep"))]
            taken: 0,
        }
    }

    /// P3G.4: rebuilds another feature list (a Derived feature's source) inside the rebuild in
    /// progress, in the same kernel session and cache (bodies can't move between sessions), and
    /// gives its build and its final parts with their kernel bodies. The rebuild in progress is
    /// left as it was.
    fn sub_build(&mut self, features: &[Feature]) -> Result<(Build, Arc<State>), String> {
        if self.depth >= 8 {
            return Err("Derived features nest too deeply".into());
        }
        let trail = std::mem::take(&mut self.trail);
        let stage_for = self.stage_for;
        let last = self.last.clone();
        // A source built in another session (another document imported earlier, a document
        // opened before) comes back from its snapshot instead of being rebuilt.
        #[cfg(feature = "brep")]
        self.restore_snapshot(features);
        self.depth += 1;
        let build = self.rebuild(features);
        self.depth -= 1;
        let state = std::mem::replace(&mut self.last, last);
        self.trail = trail;
        self.stage_for = stage_for;
        Ok((build, state))
    }

    /// The stage of feature `id` in `features` as its dialog shows it ([`Stage`]: the body an
    /// Add adds over the parts before it, the material a Remove takes out of them), worked out
    /// again on the cached parts before it; the cache and the last rebuild stay as they were.
    /// `None` for a feature without one (a New, a failing feature).
    pub fn stage_of(&mut self, features: &[Feature], id: FeatureId) -> Option<Stage> {
        let i = features.iter().position(|f| f.id == id)?;
        self.rebuild(&features[..i]);
        let before = self.last.clone();
        let stage_for = self.stage_for.replace(id);
        let output = catch_unwind(AssertUnwindSafe(|| {
            self.compute(&features[..i], &features[i], &before)
        }));
        self.stage_for = stage_for;
        // The parts it made are nobody's: only the stage is kept.
        if let Ok(o) = &output {
            for b in &o.owned {
                self.release(*b);
            }
        }
        self.rebuild(features);
        output.ok()?.stage
    }

    /// How many feature outputs are cached.
    pub fn cached(&self) -> usize {
        self.entries.len()
    }

    /// Rebuilds the parts of `features`, reusing every cached feature output up to the first
    /// changed feature.
    pub fn rebuild(&mut self, features: &[Feature]) -> Build {
        let start = Instant::now();
        self.generation += 1;
        let generation = self.generation;
        if self.depth == 0 {
            self.top_generation = generation;
        }
        let mut out = Build::default();
        // Nothing after the last part feature affects a part, so it isn't even hashed (a sketch
        // being drawn at the end of the list costs nothing here).
        let last = features.iter().rposition(Feature::is_part_feature);
        let mut key = CHAIN_SEED;
        let mut state = Arc::new(State::default());
        self.trail.clear();
        // P3F.4: expressions naming a variable defined below them, or nowhere, fail their
        // feature (the variables themselves and sketches are reported after the loop).
        // (Which unit a bare number is in changes values, not whether they evaluate.)
        let var_errors = crate::variables::check(features, &cadrs_sketch::units::Units::default());
        let total = features[..last.map_or(0, |l| l + 1)]
            .iter()
            .filter(|f| f.is_part_feature())
            .count();
        if self.depth == 0 {
            self.largest = self.largest.max(total);
        }
        let report = self.depth == 0 && REPORTS_PROGRESS.with(|r| r.get());
        if report {
            PROGRESS_DONE.store(0, Ordering::Relaxed);
            PROGRESS_TOTAL.store(total, Ordering::Relaxed);
            process::emit(&process::Event::Progress(0, total));
        }
        // When the parts were last shown as far as the rebuild had got, and what they were.
        let mut shown: Option<(Instant, Arc<State>)> = None;
        // Each part feature's cache key, and why it fails uncomputed: first, for the features
        // computed ahead too.
        let mut keys: Vec<Option<(u64, Option<String>)>> = Vec::new();
        // (Each feature's text kept for the extrudes' content keys, [`content_key_texts`].)
        #[cfg(feature = "brep")]
        let (mut texts, mut first): (Vec<String>, HashMap<FeatureId, usize>) = Default::default();
        for (i, f) in features[..last.map_or(0, |l| l + 1)].iter().enumerate() {
            let mut text = String::new();
            write_key_text(&mut text, &f.kind);
            key = chain_key_of(key, f, &text);
            #[cfg(feature = "brep")]
            {
                first.entry(f.id).or_insert(i);
                texts.push(text);
            }
            if !f.is_part_feature() {
                keys.push(None);
                continue;
            }
            // A parent below it in the list (PS11.3): it fails, and leaves the parts alone. The
            // chain key covers only what is above, so this outcome gets a key of its own (a
            // result cached while the parent was missing altogether must not stand for it).
            let below = parent_below(features, i).or_else(|| {
                var_errors
                    .iter()
                    .find(|(id, _)| *id == f.id)
                    .map(|(_, w)| w.clone())
            });
            // A feature that crashed the kernel process isn't computed again (until it, or a
            // feature above it, changes: its key changes).
            let below =
                below.or_else(|| process::is_poisoned(key).then(|| process::CRASHED.to_string()));
            if let Some(why) = &below {
                key = chain_key_str(key, why);
            }
            keys.push(Some((key, below)));
        }
        // (Known again once this rebuild completes: a stopped one's snapshot is keyed afresh.)
        #[cfg(feature = "brep")]
        if self.depth == 0 {
            self.last_final = None;
        }
        // (The app's rebuild: its outputs from the session snapshot when this session hasn't
        // them, under the final key just found. A snapshot that can't be read is passed over.)
        #[cfg(feature = "brep")]
        if self.depth == 0
            && std::mem::take(&mut self.restore_first)
            && last.is_some()
            && !self.entries.contains_key(&key)
        {
            // (The Part Studio's latest snapshot only for a session that has none of it: an edit
            // in one that has goes on from what it has, reading nothing.)
            let cold = !keys
                .iter()
                .flatten()
                .any(|(k, _)| self.entries.contains_key(k));
            let studio = features.first().map(|f| f.id).filter(|_| cold);
            let _ = catch_unwind(AssertUnwindSafe(|| self.restore_snapshot_key(key, studio)));
        }
        // The parts in `out.names` (a set: searching the list for each part after each feature
        // took a Part Studio of 600 parts and 1000 features most of a second).
        let mut named: rustc_hash::FxHashSet<PartId> = Default::default();
        let mut named_in: Option<Arc<State>> = None;
        // The features computed ahead of the one being reached ([`Self::compute_ahead`]), and
        // what each of the run under way waits for ([`Self::plan_ahead`]).
        #[cfg(feature = "brep")]
        let mut ahead: HashMap<usize, Ahead> = HashMap::new();
        #[cfg(feature = "brep")]
        let mut plan: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..last.map_or(0, |l| l + 1) {
            let f = &features[i];
            let Some((key, below)) = keys[i].clone() else {
                continue;
            };
            let before = state.clone();
            // A cached output showing a board's skin that has left the blob cache is made again
            // (an older layout's, or another document's with the same feature ids).
            if self.entries.get(&key).is_some_and(|e| {
                e.output
                    .state
                    .parts
                    .iter()
                    .any(|p| crate::pcb::board3d::shows_forgotten_skin(&p.part.solid))
            }) && let Some(e) = self.entries.remove(&key)
            {
                self.release_unheld(e.output.owned);
            }
            let computed = !self.entries.contains_key(&key);
            // Asked to stop (a newer request waits): before the next feature it would compute,
            // the parts as far as it got (those computed stay cached for the next one).
            if computed && self.depth == 0 {
                let asked = self
                    .stop
                    .as_ref()
                    .is_some_and(|s| s.load(Ordering::Relaxed));
                // (A page's slice: past it once a feature is computed, so each slice gets on.)
                let late = out.computed > 0 && self.deadline.is_some_and(|d| Instant::now() >= d);
                if asked || late {
                    if late && !asked && report {
                        let parts = listed_parts(&state);
                        if !process::send_partial(&parts) {
                            keep_partial(parts);
                        }
                    }
                    out.stopped = true;
                    break;
                }
            }
            if computed {
                out.computed += 1;
                // Only the last feature's stage is kept (the one a dialog edits).
                self.stage_for = (Some(i) == last).then_some(f.id);
                let t0 = Instant::now();
                let mut time = None;
                // (Computed: not failing uncomputed, as below its parent.)
                let computable = below.is_none();
                let output = match below {
                    Some(why) => Output {
                        state: state.clone(),
                        error: Some(why),
                        warning: None,
                        contacts: None,
                        owned: Vec::new(),
                        stage: None,
                        axis: None,
                        arrows: Vec::new(),
                        dots: None,
                        uses: Vec::new(),
                    },
                    None => {
                        // Computed ahead, if nothing it read has changed since. Else computed now
                        // with the features after it that may be, side by side: of the run of them
                        // from here ([`Self::plan_ahead`]), those not waiting for any still to come,
                        // not computed yet or no longer valid (again, on the parts now).
                        #[cfg(feature = "brep")]
                        {
                            self.footprint = None;
                        }
                        #[cfg(feature = "brep")]
                        let mut from_peer = false;
                        #[cfg(feature = "brep")]
                        let mut taken = ahead.remove(&i).and_then(|a| {
                            let peer = a.from_peer;
                            let t = self.take_ahead(a, f, &state);
                            from_peer = peer && t.is_some();
                            t
                        });
                        // As computed before an edit above it, if nothing it reads changed.
                        #[cfg(feature = "brep")]
                        if taken.is_none()
                            && self.depth == 0
                            && Some(i) != last
                            && state.sheet_metal.is_empty()
                            && reuse_ok(f)
                            && let Some(a) =
                                self.reusable_for(content_key_texts(features, i, &texts, &first))
                        {
                            taken = self
                                .take_ahead(a, f, &state)
                                .map(|(o, _)| (o, t0.elapsed()));
                        }
                        #[cfg(feature = "brep")]
                        if taken.is_none()
                            && self.depth == 0
                            && self.ahead
                            && cfg!(not(target_arch = "wasm32"))
                            && process::ahead_allowed()
                            && state.sheet_metal.is_empty()
                            && reuse_ok(f)
                        {
                            ahead.retain(|j, _| *j > i);
                            if !plan.contains_key(&i) {
                                let run = self.ahead_of(features, &keys, i, last.unwrap_or(0));
                                plan = if run.len() > 1 {
                                    self.plan_ahead(features, &run, &state)
                                } else {
                                    HashMap::new()
                                };
                                ahead.clear();
                            }
                            let stale = self.ahead_stale(&ahead, features, i, &state);
                            let mut batch: Vec<usize> = plan
                                .iter()
                                .filter(|(k, waits)| {
                                    **k == i
                                        || (**k > i
                                            && (!ahead.contains_key(k) || stale.contains(k))
                                            && waits.iter().all(|w| *w < i))
                                })
                                .map(|(k, _)| *k)
                                .collect();
                            batch.sort_unstable();
                            if batch.len() > 1 {
                                // How long each took last time, for what goes to peers.
                                let times: HashMap<usize, Duration> = if process::offload_lanes()
                                    > 0
                                {
                                    batch
                                        .iter()
                                        .filter_map(|&j| {
                                            let k = content_key_texts(features, j, &texts, &first);
                                            let r = self.reusable.get(&k)?;
                                            Some((j, self.entries.get(&r.entry)?.time))
                                        })
                                        .collect()
                                } else {
                                    HashMap::new()
                                };
                                ahead.extend(self.compute_ahead(features, &batch, &state, &times));
                                taken = ahead.remove(&i).and_then(|a| {
                                    let peer = a.from_peer;
                                    let t = self.take_ahead(a, f, &state);
                                    from_peer = peer && t.is_some();
                                    t
                                });
                            }
                        }
                        #[cfg(not(feature = "brep"))]
                        let taken: Option<(Output, Duration)> = None;
                        let o = match taken {
                            Some((o, t)) => {
                                #[cfg(all(test, feature = "brep"))]
                                {
                                    self.taken += 1;
                                }
                                if from_peer {
                                    out.from_peers += 1;
                                }
                                time = Some(t);
                                o
                            }
                            None => {
                                let _computing = process::computing(key, f);
                                self.compute_noting_meshes(&features[..i], f, &state)
                            }
                        };
                        #[cfg(feature = "brep")]
                        self.drop_tool(f.id, &o);
                        o
                    }
                };
                let sources = match &f.kind {
                    FeatureKind::Derived(_) => derived_source_keys(std::slice::from_ref(f)),
                    _ => Vec::new(),
                };
                #[cfg(feature = "brep")]
                if computable && self.depth == 0 && reuse_ok(f) {
                    let r = Reusable {
                        entry: key,
                        snapshot: state.clone(),
                        footprint: self.footprint.take(),
                    };
                    self.reusable
                        .insert(content_key_texts(features, i, &texts, &first), r);
                }
                self.entries.insert(
                    key,
                    Entry {
                        output,
                        time: time.unwrap_or_else(|| t0.elapsed()),
                        last_used: generation,
                        sources,
                    },
                );
            }
            if report {
                let done = PROGRESS_DONE.fetch_add(1, Ordering::Relaxed) + 1;
                process::emit(&process::Event::Progress(
                    done,
                    PROGRESS_TOTAL.load(Ordering::Relaxed),
                ));
            }
            let entry = self.entries.get_mut(&key).expect("just inserted");
            entry.last_used = generation;
            if !entry.sources.is_empty() {
                let sources = entry.sources.clone();
                for k in sources {
                    if let Some(e) = self.entries.get_mut(&k) {
                        e.last_used = generation;
                    }
                }
            }
            let entry = self.entries.get(&key).expect("just inserted");
            state = entry.output.state.clone();
            // A long rebuild shows its parts as it goes, after the features it computes.
            if report
                && computed
                && start.elapsed() >= PARTIAL_AFTER
                && shown
                    .as_ref()
                    .is_none_or(|(at, s)| at.elapsed() >= PARTIAL_EVERY && !Arc::ptr_eq(s, &state))
            {
                let parts = listed_parts(&state);
                if !process::send_partial(&parts) {
                    keep_partial(parts);
                }
                shown = Some((Instant::now(), state.clone()));
            }
            out.times.push((f.id, entry.time));
            self.trail.push((f.id, state.clone()));
            // (A state the feature before left as it is names no part anew, nor does a part
            // where the state before had the same one: both were named then.)
            if !named_in.as_ref().is_some_and(|s| Arc::ptr_eq(s, &state)) {
                let before = named_in.as_ref().map_or(&[][..], |s| &s.parts[..]);
                for (j, p) in state.parts.iter().enumerate() {
                    if before.get(j).is_some_and(|q| q.part.id == p.part.id) {
                        continue;
                    }
                    if named.insert(p.part.id) {
                        out.names.push((p.part.id, p.part.name.clone()));
                    }
                }
                named_in = Some(state.clone());
            }
            if let Some(e) = &entry.output.error {
                out.errors.push((f.id, e.clone()));
            } else if pattern_seeds(f)
                .iter()
                .any(|s| out.errors.iter().any(|(e, _)| e == s))
            {
                // P3D.4 (IR6.1, `ex1-step1.png`): a feature pattern or mirror of a feature
                // that failed fails too.
                out.errors
                    .push((f.id, "A feature to pattern failed".into()));
            }
            if let Some(w) = &entry.output.warning {
                out.warnings.push((f.id, w.clone()));
            }
            // P3D.1: which of a failed or warned feature's inputs are gone.
            if entry.output.error.is_some() || entry.output.warning.is_some() {
                let with: Vec<Feature>;
                let above: &[Feature] = if before.derived_sketches.is_empty() {
                    &features[..i]
                } else {
                    with = [&features[..i], &before.derived_sketches[..]].concat();
                    &with
                };
                let lost = missing_inputs(above, f, &before);
                if !lost.is_empty() {
                    out.missing.insert(f.id, lost);
                }
            }
            if let Some(c) = &entry.output.contacts {
                out.contacts.insert(f.id, c.clone());
            }
            if let Some(a) = entry.output.axis {
                out.axes.insert(f.id, a);
            }
            if let Some(d) = &entry.output.dots {
                out.dots.insert(f.id, d.clone());
            }
            if !entry.output.arrows.is_empty() {
                out.arrows.insert(f.id, entry.output.arrows.clone());
            }
            if !entry.output.uses.is_empty() {
                out.uses.insert(f.id, entry.output.uses.clone());
            }
            out.stage = entry.output.stage.clone().map(|s| (f.id, s));
        }
        // The bodies made for planning features not reached (a stop, a failure before).
        #[cfg(feature = "brep")]
        for (_, p) in std::mem::take(&mut self.tools) {
            cadrs_kernel::Kernel::release(&mut self.kernel, p.tool.0);
        }
        out.composites = state
            .composites
            .iter()
            .filter(|c| state.part(c.part).is_some())
            .cloned()
            .collect();
        out.published = state
            .published
            .iter()
            .cloned()
            .map(|mut q| {
                q.part = q.part.filter(|p| state.part(*p).is_some());
                q
            })
            .collect();
        for (id, why) in &var_errors {
            if !out.errors.iter().any(|(e, _)| e == id)
                && features.iter().any(|f| f.id == *id && !f.is_part_feature())
            {
                out.errors.push((*id, why.clone()));
            }
        }
        // P3H.6 (PCB7.9): a closed composite part is one part: its members aren't listed, shown,
        // picked or inserted on their own (they stay in the rebuild state for later features).
        let absorbed: HashSet<PartId> = out
            .composites
            .iter()
            .filter(|c| c.closed)
            .flat_map(|c| c.members.iter().copied())
            .collect();
        out.parts = state
            .parts
            .iter()
            .filter(|p| !absorbed.contains(&p.part.id))
            .map(|p| (*p.part).clone())
            .collect();
        out.planes = state.planes.clone();
        out.curves = state.curves.clone();
        out.connectors = state.connectors.clone();
        // P3B.7 (A22.2): each part carries the explicit connectors it owns, in list order; P3G.4:
        // and the mate connectors Derived features brought in, with their derived parts.
        let mut owned: HashMap<PartId, Vec<crate::solid::SolidConnector>> = HashMap::new();
        let mut own = |c: &FeatureId| {
            if let (Some(owner), Some(frame)) =
                (state.connector_owners.get(c), state.connectors.get(c))
            {
                owned
                    .entry(*owner)
                    .or_default()
                    .push(crate::solid::SolidConnector {
                        feature: *c,
                        frame: *frame,
                    });
            }
        };
        for f in features {
            own(&f.id);
        }
        for f in features {
            if let Some(d) = state.derived.get(&f.id) {
                for (c, _) in &d.connectors {
                    own(c);
                }
            }
        }
        for p in &mut out.parts {
            let Some(connectors) = owned.remove(&p.id) else {
                continue;
            };
            let at = p.solid.key();
            let with = match self.with_connectors.remove(&at) {
                Some((base, c, with, _)) if c == connectors => (base, c, with, generation),
                _ => {
                    let mut with = (*p.solid).clone();
                    with.connectors.extend(connectors.iter().copied());
                    (p.solid.arc(), connectors, Arc::new(with), generation)
                }
            };
            p.solid = with.2.clone().into();
            self.with_connectors.insert(at, with);
        }
        self.with_connectors
            .retain(|_, w| w.3 + CONNECTORS_KEPT > generation);
        out.derived = (*state.derived).clone();
        out.derived_sketches = (*state.derived_sketches).clone();
        out.sheet_metal = (*state.sheet_metal).clone();
        out.frames = (*state.frames).clone();
        out.frame_corners = (*state.frame_corners).clone();
        debug_assert!(
            self.depth != 0 || key == final_key(features),
            "final_key must follow the rebuild's keys"
        );
        #[cfg(feature = "brep")]
        if self.depth == 0 {
            self.last_final = Some(key);
        }
        self.trail.clear();
        self.last = state;
        self.evict();
        out.elapsed = start.elapsed();
        out
    }

    /// The cache keys of the outputs the last top-level rebuild used.
    pub fn used_keys(&self) -> Vec<u64> {
        self.entries
            .iter()
            .filter(|(_, e)| e.last_used >= self.top_generation)
            .map(|(k, _)| *k)
            .collect()
    }

    /// What a snapshot of rebuilding `features` holds: the outputs the last rebuild used, and
    /// its Derived features' sources' outputs, which it doesn't touch while the Derived output
    /// itself is cached (an edit of the Derived feature then needs them).
    pub fn snapshot_keys(&self, features: &[Feature]) -> Vec<u64> {
        let mut keys = self.used_keys();
        keys.extend(derived_source_keys(features));
        keys
    }

    /// Drops outputs no recent rebuild used, and releases the kernel bodies no remaining output
    /// holds.
    fn evict(&mut self) {
        let generation = self.generation;
        let mut stale: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                e.last_used
                    .saturating_add(KEEP_UNUSED.load(Ordering::Relaxed))
                    < generation
            })
            .map(|(k, _)| *k)
            .collect();
        let cap = MAX_ENTRIES.max(self.largest.saturating_mul(2));
        if self.entries.len() - stale.len() > cap {
            // The oldest first, never what the rebuild in progress (or the last) used.
            let mut all: Vec<(u64, u64)> = self
                .entries
                .iter()
                .filter(|(_, e)| e.last_used < self.top_generation)
                .map(|(k, e)| (*k, e.last_used))
                .collect();
            all.sort_by_key(|(_, used)| *used);
            let over = (self.entries.len() - cap).min(all.len());
            stale = all[..over].iter().map(|(k, _)| *k).collect();
        }
        if stale.is_empty() {
            return;
        }
        let mut released: Vec<BodyId> = Vec::new();
        for k in stale {
            if let Some(e) = self.entries.remove(&k) {
                released.extend(e.output.owned);
            }
        }
        self.release_unheld(released);
    }

    /// Releases those of `released` (bodies of dropped outputs) no remaining output holds.
    fn release_unheld(&mut self, released: Vec<BodyId>) {
        let held: HashSet<BodyId> = self
            .entries
            .values()
            .flat_map(|e| e.output.state.parts.iter().filter_map(|p| p.body))
            .collect();
        for b in released {
            if !held.contains(&b) {
                self.release(b);
            }
        }
    }

    #[cfg(feature = "brep")]
    fn release(&mut self, body: BodyId) {
        use cadrs_kernel::Kernel;
        self.kernel.release(body);
    }

    #[cfg(not(feature = "brep"))]
    fn release(&mut self, _body: BodyId) {}

    /// Rebuilds `features` and writes the requested parts (as they are after the last feature)
    /// to STEP: one file per part, or one file with them all (see [`crate::export`]).
    #[cfg(feature = "brep")]
    pub fn export_step(
        &mut self,
        features: &[Feature],
        req: &StepRequest,
    ) -> Result<Vec<StepFile>, String> {
        use cadrs_kernel::Kernel;
        if req.parts.is_empty() {
            return Err("No parts to export".into());
        }
        let build = self.rebuild(features);
        let state = self.last.clone();
        let mut bodies = Vec::new();
        // A derived board's components (mesh parts) go as their models' real solids, made here
        // and released after.
        let mut turned = Vec::new();
        for (id, name) in &req.parts {
            match state.part(*id).and_then(|p| p.body) {
                Some(body) => bodies.push((body, name.as_str())),
                None if build.part(*id).is_none() => {
                    return Err(format!("{name} no longer exists"));
                }
                None => match self.component_solids(features, &state, *id) {
                    Ok(made) if !made.is_empty() => {
                        for b in made {
                            turned.push(b);
                            bodies.push((b, name.as_str()));
                        }
                    }
                    other => {
                        turned.iter().for_each(|b| self.kernel.release(*b));
                        return Err(match other {
                            Err(e) => format!("{name}: {e}"),
                            Ok(_) => format!("{name} has no solid model to export"),
                        });
                    }
                },
            }
        }
        // Y up: turn -90° about X, so +Z (the Top plane's normal) becomes +Y.
        if req.y_up {
            let turn = cadrs_kernel::Transform::rotation(
                nalgebra::Vector3::x() * -std::f64::consts::FRAC_PI_2,
            );
            for (body, _) in &mut bodies {
                let r = self
                    .kernel
                    .transform(*body, &turn)
                    .map_err(|e| e.to_string());
                let new = r.and_then(|r| {
                    r.bodies
                        .first()
                        .copied()
                        .ok_or_else(|| "turning a part failed".into())
                });
                match new {
                    Ok(b) => {
                        turned.push(b);
                        *body = b;
                    }
                    Err(e) => {
                        turned.iter().for_each(|b| self.kernel.release(*b));
                        return Err(e);
                    }
                }
            }
        }
        let groups: Vec<&[(BodyId, &str)]> = if req.individual {
            bodies.chunks(1).collect()
        } else {
            vec![&bodies[..]]
        };
        let files = groups
            .into_iter()
            .map(|g| {
                let ids: Vec<BodyId> = g.iter().map(|(b, _)| *b).collect();
                let names: Vec<&str> = g.iter().map(|(_, n)| *n).collect();
                let bytes = self.kernel.export_step(&ids).map_err(|e| e.to_string())?;
                let text = String::from_utf8_lossy(&bytes);
                Ok(StepFile {
                    part: (g.len() == 1).then(|| names[0].to_string()),
                    bytes: crate::export::name_products(&text, &names).into_bytes(),
                })
            })
            .collect();
        for b in turned {
            self.kernel.release(b);
        }
        files
    }

    /// Solids for a drawing view of the board components among `parts` (one body each, the
    /// caller releases them); a component whose model can't be made is left out.
    #[cfg(feature = "brep")]
    fn view_solids(
        &mut self,
        features: &[Feature],
        state: &State,
        parts: &[&Part],
    ) -> HashMap<PartId, BodyId> {
        let mut made = HashMap::new();
        for p in parts
            .iter()
            .filter(|p| state.part(p.id).is_some_and(|s| s.body.is_none()))
        {
            if let Ok(b) = self.component_body(features, state, p.id) {
                made.insert(p.id, b);
            }
        }
        made
    }

    /// A board component's model as one body (its solids made one compound), the caller's to
    /// release ([`Self::component_solids`]).
    #[cfg(feature = "brep")]
    fn component_body(
        &mut self,
        features: &[Feature],
        state: &State,
        part: PartId,
    ) -> Result<BodyId, String> {
        use cadrs_kernel::Kernel;
        let bodies = self.component_solids(features, state, part)?;
        match bodies.len() {
            0 => Err("its model has no solids".into()),
            1 => Ok(bodies[0]),
            _ => {
                let r = self
                    .kernel
                    .compound(&bodies)
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.bodies.first().copied().ok_or_else(|| "no body".into()));
                bodies.iter().for_each(|b| self.kernel.release(*b));
                r
            }
        }
    }

    #[cfg(not(feature = "brep"))]
    fn view_solids(
        &mut self,
        _features: &[Feature],
        _state: &State,
        _parts: &[&Part],
    ) -> HashMap<PartId, BodyId> {
        HashMap::new()
    }

    /// A derived board's component part as its model's solids
    /// (a STEP export carries real solids, not the mesh the Part Studio shows), where the board
    /// copy puts it now. The caller releases them.
    #[cfg(feature = "brep")]
    fn component_solids(
        &mut self,
        features: &[Feature],
        state: &State,
        part: PartId,
    ) -> Result<Vec<BodyId>, String> {
        use cadrs_kernel::Kernel;
        for (fid, out) in state.derived.iter() {
            let Some(fp) = out
                .footprints
                .iter()
                .find(|(p, _)| *p == part)
                .map(|(_, f)| *f)
            else {
                continue;
            };
            // (Its board left out, a derive taking the components alone: its mesh, faceted.)
            let Some(copy) = out
                .boards
                .iter()
                .find(|b| out.components_of(b.part).contains(&part))
            else {
                return self.mesh_body(state, part).map(|b| vec![b]);
            };
            // (A board that came in with a derived Part Studio: its layout is in that studio's
            // features, as the Derived feature keeps them, at any depth.)
            let layout = features
                .iter()
                .find(|f| f.id == *fid)
                .and_then(|f| match &f.kind {
                    FeatureKind::Derived(d) => d
                        .board
                        .as_ref()
                        .map(|b| &b.layout)
                        .or_else(|| layout_with(&d.studio, fp)),
                    _ => None,
                });
            // (Not found: the mesh, faceted.)
            let Some(layout) = layout else {
                return self.mesh_body(state, part).map(|b| vec![b]);
            };
            let f = layout
                .footprints
                .iter()
                .find(|f| f.id == fp)
                .ok_or("its footprint is gone")?;
            let m = crate::pcb::model::shown_model(&f.footprint)
                .ok_or("its footprint shows no model")?;
            let (made, unit) = self.model_bodies_cached(m)?;
            // (Then as a Transform of its own moved it.)
            let mut motion = crate::pcb::model::model_motion(m, unit).then(
                &crate::pcb::frames::footprint_world(&copy.frame, copy.thickness, &f.placement),
            );
            if let Some(apart) = out.moved_apart(part) {
                motion = motion.then(&apart);
            }
            let mut out_bodies = vec![];
            for b in made {
                // (Copies: the cache keeps its bodies.)
                let r = self.kernel.transform_motion(b, &motion);
                match r.map_err(|e| e.to_string()).and_then(|r| {
                    r.bodies
                        .into_iter()
                        .next()
                        .ok_or_else(|| "no body".to_string())
                }) {
                    Ok(b) => out_bodies.push(b),
                    Err(e) => {
                        out_bodies.iter().for_each(|b| self.kernel.release(*b));
                        return Err(e);
                    }
                }
            }
            return Ok(out_bodies);
        }
        Err("it has no solid model".into())
    }

    /// A model's solids, unplaced, made once (by the model) and kept for later views and exports
    /// of its components: copy them, don't release them.
    #[cfg(feature = "brep")]
    fn model_bodies_cached(
        &mut self,
        m: &cadrs_eda::footprint::Model3d,
    ) -> Result<(Vec<BodyId>, f64), String> {
        use cadrs_kernel::Kernel;
        // (Whether its file is loaded too: until it is, the generated body stands in.)
        let loaded = m.blob.as_ref().is_some_and(|h| crate::blobs::contains(h));
        let key = cadrs_kernel::naming::stable_hash(
            format!("{:?}|{loaded}|{}|{:?}", m.blob, m.source, m.body).as_bytes(),
        );
        if let Some((_, bodies, unit)) = self.model_bodies.iter().find(|x| x.0 == key) {
            return Ok((bodies.clone(), *unit));
        }
        let (bodies, unit) = crate::pcb::model_solids::model_bodies(&mut self.kernel, m)?;
        self.model_bodies.push((key, bodies.clone(), unit));
        if self.model_bodies.len() > 256 {
            let (_, old, _) = self.model_bodies.remove(0);
            old.iter().for_each(|b| self.kernel.release(*b));
        }
        Ok((bodies, unit))
    }

    /// A mesh part as a faceted solid (its own triangles sewn), when its model can't be had.
    #[cfg(feature = "brep")]
    fn mesh_body(&mut self, state: &State, part: PartId) -> Result<BodyId, String> {
        use cadrs_kernel::Kernel;
        let s = &state.part(part).ok_or("it no longer exists")?.part.solid;
        let p = |i: u32| {
            let q = s.positions[i as usize];
            nalgebra::Point3::new(q[0], q[1], q[2])
        };
        let tris: Vec<[nalgebra::Point3<f64>; 3]> = s
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| [p(t[0]), p(t[1]), p(t[2])])
            .collect();
        self.kernel
            .mesh_solid(&tris, 1e-4)
            .map_err(|e| format!("its mesh doesn't make a solid: {e}"))
    }

    #[cfg(not(feature = "brep"))]
    pub fn export_step(
        &mut self,
        _features: &[Feature],
        _req: &StepRequest,
    ) -> Result<Vec<StepFile>, String> {
        Err("STEP export needs the solid-modelling kernel".into())
    }

    /// Rebuilds `features` and projects the requested parts for a drawing view (P3C.2): the
    /// kernel's hidden-line removal, the persistent names of each edge's source, and the shaded
    /// triangles when asked for.
    pub fn project_view(
        &mut self,
        features: &[Feature],
        req: &crate::views::ViewRequest,
    ) -> Result<crate::views::ViewGeometry, String> {
        let build = self.rebuild(features);
        // A flat pattern view (P3I.7): the part's flat, from its sheet metal model.
        if req.flat {
            return crate::flat_drawing::flat_geometry(&build.sheet_metal, req);
        }
        let state = self.last.clone();
        let mut parts = crate::views::view_parts(&build.parts, req.part);
        // A derived board shown as its layout: its components stay out (as in the Part Studio).
        for f in features {
            if let FeatureKind::Derived(d) = &f.kind
                && d.board
                    .as_ref()
                    .is_some_and(|b| b.options.view == crate::pcb::board3d::BoardView::Layout)
                && let Some(out) = build.derived.get(&f.id)
            {
                let hidden: Vec<PartId> = out
                    .boards
                    .iter()
                    .flat_map(|b| out.components_of(b.part))
                    .collect();
                parts.retain(|p| !hidden.contains(&p.id));
            }
        }
        if parts.is_empty() {
            return Err(match req.part {
                Some(_) => "The part no longer exists".into(),
                None => "The Part Studio has no parts".into(),
            });
        }
        let (edges, holes) = crate::views::model_data(&parts, features);
        let mut out = crate::views::ViewGeometry {
            parts: parts.iter().map(|p| p.id).collect(),
            bounds: crate::views::mesh_bounds(&parts, &req.frame),
            edges,
            holes,
            threads: crate::views::threads(&parts, features),
            chamfers: crate::views::chamfers(features),
            ..Default::default()
        };
        if req.shaded {
            out.shaded = crate::views::shade(&parts, &req.frame, &req.props, &req.appearances);
        }
        // Pictures (a board's layout) hidden by solids only: a board's components stand on it.
        let solids: Vec<&Part> = parts
            .iter()
            .copied()
            .filter(|p| state.part(p.id).is_some_and(|s| s.body.is_some()))
            .collect();
        // (Not in a section: the cut would have to cut the picture too.)
        if req.cut.is_none() {
            out.pictures = crate::views::pictures(&parts, &solids, &req.frame, !req.shaded);
        }
        // A derived board's components are meshes: projected as their models' solids, made for
        // the view (one body each) and released after.
        let made = self.view_solids(features, &state, &parts);
        // (A component whose model can't be made stays out of the view.)
        let every = parts.clone();
        let parts: Vec<&Part> = parts
            .into_iter()
            .filter(|p| {
                state.part(p.id).is_some_and(|s| s.body.is_some()) || made.contains_key(&p.id)
            })
            .collect();
        let r = self.project_parts(&state, &parts, req, &made);
        for b in made.values() {
            self.release(*b);
        }
        let (projection, hatch, from) = r?;
        // (A cut leaves a part out, or in pieces: the parts in the order of what was
        // projected.)
        out.parts = from.iter().map(|&i| parts[i].id).collect();
        // A part the cut took away whole isn't painted either, nor are its threads drawn.
        let gone: Vec<PartId> = (0..parts.len())
            .filter(|i| !from.contains(i))
            .map(|i| parts[i].id)
            .collect();
        if !gone.is_empty() {
            let left: Vec<&Part> = every
                .into_iter()
                .filter(|p| !gone.contains(&p.id))
                .collect();
            if req.shaded {
                out.shaded = crate::views::shade(&left, &req.frame, &req.props, &req.appearances);
            }
            out.threads = crate::views::threads(&left, features);
        }
        out.projection = projection;
        out.hatch = hatch;
        Ok(out)
    }

    /// Projects an assembly for a drawing view (P3C.5, see [`crate::drawing_assembly`]): each
    /// studio rebuilt, a moved copy of each shown occurrence's body made with the kernel, all
    /// projected together (so parts hide each other), and the shaded triangles in each studio's
    /// appearances. The geometry's parts are the occurrences (their ids as the feature), in the
    /// order of the projected edges' body indices.
    pub fn project_assembly(
        &mut self,
        st: &crate::drawing_assembly::AssemblyState,
        req: &crate::views::ViewRequest,
    ) -> Result<crate::views::ViewGeometry, String> {
        let mut out = crate::views::ViewGeometry::default();
        let mut moved: Vec<Part> = Vec::new();
        let mut tris: Vec<crate::views::ShadedTriangle> = Vec::new();
        // Each triangle's body (its index in `bodies`), for `hide_occluded_pieces`.
        let mut owners: Vec<Option<usize>> = Vec::new();
        #[cfg(feature = "brep")]
        let mut bodies: Vec<(BodyId, Arc<cadrs_kernel::BodyNames>)> = Vec::new();
        for (el, studio) in &st.studios {
            let occs: Vec<&crate::drawing_assembly::OccState> = st
                .occurrences
                .iter()
                .filter(|o| o.element == *el && !o.hidden)
                .collect();
            if occs.is_empty() {
                continue;
            }
            let build = self.rebuild(&studio.features);
            #[cfg(feature = "brep")]
            let kstate = self.last.clone();
            for o in occs {
                let Some(p) = build.part(o.part) else {
                    continue;
                };
                let mut q = p.clone();
                q.solid = Arc::new(crate::assembly::transform_solid(&p.solid, &o.pose)).into();
                // The triangles shade a shaded view, and give every assembly view the depths
                // that check its edges' visibility (`hide_occluded_pieces`).
                let shaded =
                    crate::views::shade(&[&q], &req.frame, &studio.props, &studio.appearances);
                // Owned by the body pushed below, if it is.
                #[cfg(feature = "brep")]
                let first = tris.len();
                owners.extend(std::iter::repeat_n(None, shaded.len()));
                tris.extend(shaded);
                #[cfg(feature = "brep")]
                {
                    use cadrs_kernel::Kernel;
                    let Some(s) = kstate.part(o.part) else {
                        continue;
                    };
                    let Some(body) = s.body else { continue };
                    let r = o.pose.rotation_matrix();
                    let rot = nalgebra::UnitQuaternion::from_rotation_matrix(
                        &nalgebra::Rotation3::from_matrix_unchecked(r),
                    );
                    let t = o.pose.translation;
                    let iso = cadrs_kernel::Transform::from_parts(
                        nalgebra::Translation3::new(t[0], t[1], t[2]),
                        rot,
                    );
                    match self
                        .kernel
                        .transform(body, &iso)
                        .map_err(|e| e.to_string())
                        .and_then(|r| {
                            r.bodies
                                .first()
                                .copied()
                                .ok_or_else(|| "moving a part failed".to_string())
                        }) {
                        Ok(b) => {
                            owners[first..].fill(Some(bodies.len()));
                            bodies.push((b, s.names.clone()));
                        }
                        Err(e) => {
                            for (b, _) in &bodies {
                                self.kernel.release(*b);
                            }
                            return Err(e);
                        }
                    }
                }
                out.parts.push(o.view_part());
                moved.push(q);
            }
        }
        if moved.is_empty() {
            return Err("The assembly has no parts to show".into());
        }
        let refs: Vec<&Part> = moved.iter().collect();
        out.bounds = crate::views::mesh_bounds(&refs, &req.frame);
        // (Only solids are here: a mesh part, such as a board's component, has no body to move.)
        if req.cut.is_none() {
            out.pictures = crate::views::pictures(&refs, &refs, &req.frame, !req.shaded);
        }
        // Farthest first, over every studio's triangles (with their owners).
        let mean =
            |t: &crate::views::ShadedTriangle| (t.depths[0] + t.depths[1] + t.depths[2]) / 3.0;
        let mut paired: Vec<(crate::views::ShadedTriangle, Option<usize>)> =
            tris.into_iter().zip(owners).collect();
        paired.sort_by(|a, b| mean(&b.0).total_cmp(&mean(&a.0)));
        let (tris, owners): (Vec<_>, Vec<_>) = paired.into_iter().unzip();
        #[cfg(feature = "brep")]
        {
            use cadrs_kernel::Kernel;
            let moved_ids: Vec<BodyId> = bodies.iter().map(|(b, _)| *b).collect();
            // A section or broken-out section (#267): the placed bodies with the cut material
            // removed, and the faces the cut leaves hatched, as a Part Studio's parts are
            // (`project_parts`). `names[i]` and `out.parts[i]` are of projected body `i`.
            let mut ids = moved_ids.clone();
            let mut names: Vec<Arc<cadrs_kernel::BodyNames>> =
                bodies.iter().map(|(_, n)| n.clone()).collect();
            let mut temps = Vec::new();
            if let Some(cut) = &req.cut {
                let named: Vec<(BodyId, &cadrs_kernel::BodyNames)> =
                    bodies.iter().map(|(b, n)| (*b, &**n)).collect();
                match crate::section::cut_bodies(&mut self.kernel, &named, &req.frame, cut) {
                    Ok(c) => {
                        ids = c.bodies;
                        names = c.names.into_iter().map(Arc::new).collect();
                        out.hatch = c.hatch;
                        out.parts = c.from.iter().map(|&i| out.parts[i]).collect();
                        temps = c.temps;
                    }
                    Err(e) => {
                        for b in &moved_ids {
                            self.kernel.release(*b);
                        }
                        return Err(e);
                    }
                }
            }
            let projected = self
                .kernel
                .project(&ids, &req.frame, &req.options)
                .map_err(|e| e.to_string());
            let mut projected = projected;
            // (Not in a cut view: the triangles are of the whole parts, and would hide what
            // shows where the cut took material away.)
            if let Ok(p) = &mut projected
                && req.cut.is_none()
            {
                hide_occluded_pieces(&self.kernel, &ids, &req.frame, &tris, Some(&owners), p);
                if req.intersections {
                    let extra =
                        part_intersections(&mut self.kernel, &ids, &req.frame, &req.options, &tris);
                    p.edges.extend(extra);
                }
            }
            for b in moved_ids.iter().chain(&temps) {
                self.kernel.release(*b);
            }
            let mut proj = projected?;
            for e in &mut proj.edges {
                if let Some(src) = &mut e.source
                    && let Some(n) = names.get(src.body)
                {
                    src.edge_name = src.edge.and_then(|id| n.edge(id));
                    src.face_name = src.face.and_then(|id| n.face(id));
                }
            }
            out.projection = proj;
        }
        // (A cut view isn't shaded: the triangles are of the whole parts.)
        if req.shaded && req.cut.is_none() {
            out.shaded = tris;
        }
        Ok(out)
    }

    #[cfg(feature = "brep")]
    fn project_parts(
        &mut self,
        state: &State,
        parts: &[&Part],
        req: &crate::views::ViewRequest,
        made: &std::collections::HashMap<PartId, BodyId>,
    ) -> Result<ProjectedParts, String> {
        use cadrs_kernel::Kernel;
        let mut bodies = Vec::new();
        let mut names = Vec::new();
        for p in parts {
            let s = state.part(p.id).ok_or("a part has no solid model")?;
            bodies.push(
                s.body
                    .or_else(|| made.get(&p.id).copied())
                    .ok_or_else(|| format!("{} has no solid model", p.name))?,
            );
            names.push(s.names.clone());
        }
        // Section and broken-out views: project the bodies with the cut material removed
        // (temporary bodies, released after), and hatch the faces the cut leaves (P3C.8).
        let mut hatch = Vec::new();
        let mut temps = Vec::new();
        // Which part each projected body is of.
        let mut from: Vec<usize> = (0..bodies.len()).collect();
        if let Some(cut) = &req.cut {
            let named: Vec<(cadrs_kernel::BodyId, &cadrs_kernel::naming::BodyNames)> = bodies
                .iter()
                .copied()
                .zip(names.iter().map(|n| &**n))
                .collect();
            let c = crate::section::cut_bodies(&mut self.kernel, &named, &req.frame, cut)?;
            bodies = c.bodies;
            names = c.names.into_iter().map(Arc::new).collect();
            hatch = c.hatch;
            temps = c.temps;
            from = c.from;
        }
        let projected = self
            .kernel
            .project(&bodies, &req.frame, &req.options)
            .map_err(|e| e.to_string());
        for b in temps {
            self.kernel.release(b);
        }
        let mut proj = projected?;
        for e in &mut proj.edges {
            if let Some(src) = &mut e.source
                && let Some(n) = names.get(src.body)
            {
                src.edge_name = src.edge.and_then(|id| n.edge(id));
                src.face_name = src.face.and_then(|id| n.face(id));
            }
        }
        Ok((proj, hatch, from))
    }

    #[cfg(not(feature = "brep"))]
    fn project_parts(
        &mut self,
        _state: &State,
        _parts: &[&Part],
        _req: &crate::views::ViewRequest,
        _made: &std::collections::HashMap<PartId, BodyId>,
    ) -> Result<ProjectedParts, String> {
        Err("Drawing views need the solid-modelling kernel".into())
    }

    /// Builds one feature from the parts before it.
    fn compute(&mut self, before: &[Feature], f: &Feature, state: &Arc<State>) -> Output {
        // P3G.4: derived sketches are there for the features after them, like any sketch.
        let with: Vec<Feature>;
        let before: &[Feature] = if state.derived_sketches.is_empty() {
            before
        } else {
            with = [before, &state.derived_sketches[..]].concat();
            &with
        };
        let fail = |why: String| Output {
            state: state.clone(),
            error: Some(why),
            warning: None,
            contacts: None,
            owned: Vec::new(),
            stage: None,
            axis: None,
            arrows: Vec::new(),
            dots: None,
            uses: Vec::new(),
        };
        // P3I.5 (SM1.6, SM12): Extrude → Remove, Fillet, Chamfer and Face patterns on an active
        // sheet metal model edit its definition.
        #[cfg(feature = "brep")]
        if let Some(r) = self.sheet_metal_aware(before, f, state) {
            return r.unwrap_or_else(fail);
        }
        match &f.kind {
            FeatureKind::Sketch(_) | FeatureKind::Variable(_) => fail(String::new()),
            FeatureKind::DeletePart(d) => {
                let mut next = (**state).clone();
                let missing = d.parts.iter().filter(|p| state.part(**p).is_none()).count();
                next.parts.retain(|p| !d.parts.contains(&p.part.id));
                Output {
                    state: Arc::new(next),
                    error: None,
                    // PS11.1: the other parts are deleted; a warning, as Onshape's yellow.
                    warning: (missing > 0).then(|| {
                        if missing == 1 {
                            "1 deleted part no longer exists".to_string()
                        } else {
                            format!("{missing} deleted parts no longer exist")
                        }
                    }),
                    contacts: None,
                    owned: Vec::new(),
                    stage: None,
                    axis: None,
                    arrows: Vec::new(),
                    dots: None,
                    uses: Vec::new(),
                }
            }
            // P3I.6 (SM14.3): an ordinary Extrude can't take a flat-pattern sketch.
            FeatureKind::Extrude(e) if crate::sheetmetal_flat::on_flat(before, &e.sketches()) => {
                fail(crate::sheetmetal_flat::MODEL_SPACE.into())
            }
            #[cfg(feature = "brep")]
            FeatureKind::Extrude(e) => match self.extrude(before, f.id, e, state) {
                Ok(o) => o,
                Err(why) => fail(why),
            },
            #[cfg(feature = "brep")]
            FeatureKind::Boolean(b) => match self.boolean(f.id, b, state) {
                Ok(o) => o,
                Err(why) => fail(why),
            },
            #[cfg(feature = "brep")]
            FeatureKind::Revolve(r) => match self.revolve(before, f.id, r, state) {
                Ok(o) => o,
                Err(why) => fail(why),
            },
            #[cfg(feature = "brep")]
            FeatureKind::Fillet(x) => self.fillet(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Chamfer(x) => self.chamfer(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Shell(x) => self.shell(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Dome(x) => self.dome(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::DirectEdit(x) => self.direct_edit(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Hole(x) => self.hole(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Plane(x) => self.plane(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Sweep(x) => self.sweep(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Loft(x) => self.loft(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Split(x) => self
                .split_parts(before, f.id, x, state)
                .unwrap_or_else(fail),
            FeatureKind::MateConnector(x) => self
                .mate_connector(before, f.id, x, state)
                .unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Pattern(x) => self.pattern(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Mirror(x) => self.mirror(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Draft(x) => self.draft(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Derived(x) => self.derived(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::Derived(_) => fail("This feature needs the solid-modelling kernel".into()),
            FeatureKind::Transform(x) => {
                self.transform(before, f.id, x, state).unwrap_or_else(fail)
            }
            #[cfg(feature = "brep")]
            FeatureKind::Composite(x) => self.composite(f.id, x, state).unwrap_or_else(fail),
            FeatureKind::Publish(x) => self.publish(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Import(x) => match self.import(f.id, x, state) {
                // (a stand-in for a feature an import couldn't translate: built, and in error)
                Ok(mut out) if x.import_error.is_some() && out.error.is_none() => {
                    out.error = x.import_error.clone();
                    out
                }
                r => r.unwrap_or_else(fail),
            },
            #[cfg(feature = "brep")]
            FeatureKind::Image(x) => self.picture(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Thicken(x) => self.thicken(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Enclose(x) => self.enclose(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Helix(x) => self.helix(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Sketch3d(x) => self.sketch3d(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Wrap(x) => self.wrap(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::ProjectCurve(x) => self
                .project_curve(before, f.id, x, state)
                .unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::FaceBlend(x) => self.face_blend(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Fill(x) => self.fill(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Thread(x) => self.thread(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Rib(x) => self.rib(f.id, x, before, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Gear(x) => self.gear(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Frame(x) => self.frame(before, f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::FrameTrim(x) => {
                self.frame_trim_groups(f.id, x, state).unwrap_or_else(fail)
            }
            #[cfg(feature = "brep")]
            FeatureKind::CutList(x) => self.cut_list(f.id, x, state).unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::SheetMetalModel(x) => self
                .sheet_metal_model(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::SheetMetalModel(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            #[cfg(feature = "brep")]
            FeatureKind::ModifyJoint(x) => self
                .modify_joint(f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::ModifyJoint(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            // P3I.9.
            #[cfg(feature = "brep")]
            FeatureKind::SheetMetalLoft(x) => self
                .sheet_metal_loft(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::Form(x) => self
                .sheet_metal_form(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(feature = "brep")]
            FeatureKind::TagForm(x) => self.tag_form(f.id, x, state).unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::SheetMetalLoft(_) | FeatureKind::Form(_) | FeatureKind::TagForm(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            // P3I.4.
            #[cfg(feature = "brep")]
            FeatureKind::SheetMetal(x) => self
                .sheet_metal_feature(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::SheetMetal(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            // P3I.5.
            #[cfg(feature = "brep")]
            FeatureKind::SheetMetalTool(x) => self
                .sheet_metal_tool(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::SheetMetalTool(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            // P3I.6.
            #[cfg(feature = "brep")]
            FeatureKind::FlatExtrude(x) => self
                .flat_extrude(before, f.id, &f.name, x, state)
                .unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::FlatExtrude(_) => {
                fail("Sheet metal needs the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Thicken(_)
            | FeatureKind::Enclose(_)
            | FeatureKind::Helix(_)
            | FeatureKind::Sketch3d(_)
            | FeatureKind::Wrap(_)
            | FeatureKind::ProjectCurve(_)
            | FeatureKind::FaceBlend(_)
            | FeatureKind::Fill(_)
            | FeatureKind::Thread(_)
            | FeatureKind::Rib(_)
            | FeatureKind::Gear(_)
            | FeatureKind::Frame(_)
            | FeatureKind::FrameTrim(_)
            | FeatureKind::CutList(_)
            | FeatureKind::Image(_) => fail("This feature needs the solid-modelling kernel".into()),
            #[cfg(not(feature = "brep"))]
            FeatureKind::Composite(_) | FeatureKind::Publish(_) => {
                fail("This feature needs the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Draft(_) | FeatureKind::Transform(_) => {
                fail("This feature needs the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Import(_) | FeatureKind::Derived(_) => {
                fail("Imports need the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Pattern(_) | FeatureKind::Mirror(_) => {
                fail("This feature needs the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Plane(_)
            | FeatureKind::Sweep(_)
            | FeatureKind::Loft(_)
            | FeatureKind::Split(_) => fail("This feature needs the solid-modelling kernel".into()),
            #[cfg(not(feature = "brep"))]
            FeatureKind::Fillet(_)
            | FeatureKind::Chamfer(_)
            | FeatureKind::Shell(_)
            | FeatureKind::Dome(_)
            | FeatureKind::Hole(_)
            | FeatureKind::DirectEdit(_) => {
                fail("This feature needs the solid-modelling kernel".into())
            }
            #[cfg(not(feature = "brep"))]
            FeatureKind::Revolve(_) => fail("Revolves need the solid-modelling kernel".into()),
            #[cfg(not(feature = "brep"))]
            FeatureKind::Extrude(e) => prism_fallback(before, f.id, e, state).unwrap_or_else(fail),
            #[cfg(not(feature = "brep"))]
            FeatureKind::Boolean(_) => fail("Booleans need the solid-modelling kernel".into()),
        }
    }
}

impl Rebuilder {
    /// A Mate connector feature (P3.8, X11): its frame, from its origin entity, placed.
    fn mate_connector(
        &mut self,
        before: &[Feature],
        id: FeatureId,
        x: &crate::mate::MateConnectorFeature,
        state: &Arc<State>,
    ) -> Result<Output, String> {
        let parts: Vec<Part> = state.parts.iter().map(|p| (*p.part).clone()).collect();
        #[allow(unused_mut)]
        let mut base = x.base_frame(before, &parts)?;
        // P3.11: the Alignment entity's direction is the primary axis.
        #[cfg(feature = "brep")]
        if let Some(d) = &x.alignment {
            let z = self.direction(before, state, d)?;
            base = crate::mate::aligned(base, [z.x, z.y, z.z]);
        }
        let frame = x.place(base);
        let mut next = (**state).clone();
        next.connectors.insert(id, frame);
        if let Some(owner) = x.owner_part(&parts) {
            next.connector_owners.insert(id, owner);
        }
        Ok(Output {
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
        })
    }
}

/// The frame of a mate connector a feature refers to, among the parts and connectors so far.
fn connector_frame(
    before: &[Feature],
    state: &State,
    c: &crate::mate::ConnectorRef,
) -> Result<cadrs_sketch::PlaneFrame, String> {
    let parts: Vec<Part> = state.parts.iter().map(|p| (*p.part).clone()).collect();
    crate::mate::frame(c, before, &parts, &state.connectors)
}

/// Why feature `i` can't be built where it is: a feature it refers to comes after it (dragged
/// above its parent, PS11.3).
fn parent_below(features: &[Feature], i: usize) -> Option<String> {
    let f = &features[i];
    f.parents().into_iter().find_map(|p| {
        let j = features.iter().position(|g| g.id == p)?;
        (j > i).then(|| {
            format!(
                "{} is below this feature in the list; move it back above",
                features[j].name
            )
        })
    })
}

/// Without a kernel: a blind New extrude as the prism mesh.
#[cfg(not(feature = "brep"))]
fn prism_fallback(
    before: &[Feature],
    id: FeatureId,
    e: &ExtrudeFeature,
    state: &Arc<State>,
) -> Result<Output, String> {
    if let Some(p) = e.problem() {
        return Err(p.into());
    }
    if e.op != crate::document::BooleanOp::New || e.end != crate::document::EndType::Blind {
        return Err("This extrude needs the solid-modelling kernel".into());
    }
    let (groups, _) = extrude_groups(before, e);
    let mut out: Option<crate::solid::Solid> = None;
    for g in &groups {
        let s = crate::solid::extrude(id.0, &g.frame, &g.regions, e.depth, e.flip);
        match &mut out {
            Some(o) => o.append(s),
            None => out = Some(s),
        }
    }
    let solid = out
        .filter(|s| !s.indices.is_empty())
        .ok_or("nothing to extrude")?;
    let mut next = (**state).clone();
    next.next_part += 1;
    next.parts.push(PartState {
        part: Part {
            id: PartId::new(id, 0),
            feature: id,
            name: format!("Part {}", next.next_part),
            kind: PartKind::Solid,
            palette: next.next_part + next.next_surface - 1,
            solid: Arc::new(solid),
            mass: None,
            features: vec![id],
            source: None,
            derived: None,
        },
        body: None,
        names: Arc::default(),
    });
    Ok(Output {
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
    })
}

/// The features a feature pattern or mirror copies (none for other features).
fn pattern_seeds(f: &Feature) -> Vec<FeatureId> {
    use crate::pattern::PatternType;
    match &f.kind {
        FeatureKind::Pattern(x) if x.pattern_type == PatternType::Feature => x.features.clone(),
        FeatureKind::Mirror(x) if x.mirror_type == PatternType::Feature => x.features.clone(),
        _ => Vec::new(),
    }
}

/// P3D.1 (IR5.2): the positions of `f`'s inputs that no longer resolve against the features
/// before it and the parts they made (see [`Build::missing`]; a Boolean's count its tools, then
/// its targets). Never guesses: a region is
/// missing when [`RegionRef::resolve`] finds nothing, an edge or face when no part has it.
fn missing_inputs(before: &[Feature], f: &Feature, state: &State) -> Vec<usize> {
    let region_gone = |r: &RegionRef| {
        before
            .iter()
            .find(|x| x.id == r.sketch)
            .and_then(|x| x.sketch())
            .is_none_or(|sk| sk.plane.is_none() || r.resolve(&sk.geometry).is_none())
    };
    let sketch_gone = |s: &FeatureId| {
        before
            .iter()
            .find(|x| x.id == *s)
            .and_then(|x| x.sketch())
            .is_none_or(|sk| sk.plane.is_none() || sk.geometry.curves.is_empty())
    };
    let mut out = Vec::new();
    let mut flags: Vec<bool> = Vec::new();
    match &f.kind {
        FeatureKind::Extrude(e) => {
            flags.extend(e.regions.iter().map(region_gone));
            flags.extend(e.sketches.iter().map(sketch_gone));
            flags.extend(e.faces.iter().map(|x| !face_resolves(state, x)));
        }
        FeatureKind::Revolve(r) => {
            flags.extend(r.regions.iter().map(region_gone));
            flags.extend(r.sketches.iter().map(sketch_gone));
            flags.extend(r.faces.iter().map(|x| !face_resolves(state, x)));
        }
        FeatureKind::Fillet(x) => {
            flags.extend(x.entities.iter().map(|e| !entity_resolves(state, e)))
        }
        FeatureKind::Chamfer(x) => {
            flags.extend(x.entities.iter().map(|e| !entity_resolves(state, e)))
        }
        // The tools, then the targets.
        FeatureKind::Boolean(b) => flags.extend(
            b.tools
                .iter()
                .chain(&b.targets)
                .map(|p| state.part(*p).is_none()),
        ),
        _ => {}
    }
    for (i, gone) in flags.into_iter().enumerate() {
        if gone {
            out.push(i);
        }
    }
    out
}

#[cfg(feature = "brep")]
fn face_resolves(state: &State, f: &crate::document::FaceRef) -> bool {
    kernel_ops::face_resolves(state, f)
}

#[cfg(not(feature = "brep"))]
fn face_resolves(state: &State, f: &crate::document::FaceRef) -> bool {
    state
        .parts
        .iter()
        .any(|p| p.part.solid.faces.iter().any(|x| x.name == f.face))
}

#[cfg(feature = "brep")]
fn entity_resolves(state: &State, e: &crate::applied::EdgeOrFace) -> bool {
    kernel_ops::entity_resolves(state, e)
}

#[cfg(not(feature = "brep"))]
fn entity_resolves(state: &State, e: &crate::applied::EdgeOrFace) -> bool {
    match e {
        crate::applied::EdgeOrFace::Edge(r) => state
            .parts
            .iter()
            .any(|p| p.part.solid.edges.iter().any(|x| x.name == r.edge)),
        crate::applied::EdgeOrFace::Face(f) => face_resolves(state, f),
    }
}

// ---------------------------------------------------------------------------------------------
// Extrude and Boolean through the kernel

#[cfg(feature = "brep")]
mod kernel_ops {
    use super::*;
    use cadrs_kernel::naming::{self, BodyNames};
    use cadrs_kernel::{
        BoolOp, ExtrudeEnd, ExtrudeSpec, FaceInput, Kernel, OpResult, RevolveEnd, RevolveSpec,
    };
    use nalgebra::{Point3, Unit, Vector3};

    use crate::document::{
        AxisRef, BooleanFeature, BooleanKind, BooleanOp, DirectionRef, EndType, Offset,
        RevolveFeature, RevolveType, UpTo,
    };

    /// A body a boolean made, split into its solids: each piece with its names and the input
    /// bodies it has faces of.
    struct Piece {
        body: BodyId,
        names: BodyNames,
        from: HashSet<BodyId>,
        volume: f64,
    }

    /// A new or changed part: its id and its piece.
    type Placed = (PartId, Piece);

    /// A [`Placed`] with its mesh and mass properties, ready for [`Rebuilder::finish_prepared`].
    type Prepared = (
        PartId,
        Piece,
        crate::solid::Solid,
        cadrs_kernel::MassProperties,
    );

    /// How a new body combines with the parts (an extrude's or a revolve's tabs).
    struct Merge<'a> {
        op: BooleanOp,
        merge_all: bool,
        scope: &'a [PartId],
        /// `scope` is the whole scope even when empty (not the parts found by themselves).
        scope_set: bool,
        surface: bool,
    }

    mod advanced;
    mod applied;
    mod context;
    mod derived;
    mod draft;
    mod frame;
    mod gear;
    mod import;
    mod linked;
    mod pattern;
    mod picture;
    mod publish;
    mod rib;
    mod sheetmetal;
    mod sheetmetal_features;
    mod sheetmetal_flat;
    mod sheetmetal_form;
    mod sheetmetal_joint;
    mod sheetmetal_loft;
    mod surfacing;
    mod thread;
    mod transform;
    mod wrap;
    pub(super) use advanced::plane_of;

    /// P3D.1: whether a face reference still finds its face (see `missing_inputs`).
    pub(super) fn face_resolves(state: &State, f: &crate::document::FaceRef) -> bool {
        face_ids(state, f).is_some()
    }

    /// P3D.1: whether a fillet's or chamfer's edge or face still resolves.
    pub(super) fn entity_resolves(state: &State, e: &crate::applied::EdgeOrFace) -> bool {
        match e {
            crate::applied::EdgeOrFace::Edge(r) => applied::edge_ids(state, r).is_some(),
            crate::applied::EdgeOrFace::Face(f) => face_ids(state, f).is_some(),
        }
    }

    /// Degrees to radians.
    fn rad(deg: f64) -> f64 {
        deg.to_radians()
    }

    impl Rebuilder {
        pub(super) fn extrude(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            e: &ExtrudeFeature,
            state: &Arc<State>,
        ) -> Result<Output, String> {
            // MC1.3: its ends may go up to assembly-context parts (released once it's built).
            let (ends, context) = self.with_context_targets(state, &e.context)?;
            let out = self.extrude_with(before, id, e, state, &ends);
            for b in context {
                self.kernel.release(b);
            }
            out
        }

        /// A surface extrude of curves in space: each along the direction, a blind depth (and
        /// a second one back, or half each way when symmetric).
        fn extrude_curves(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            e: &ExtrudeFeature,
            state: &Arc<State>,
        ) -> Result<Output, String> {
            let curves = self.path_curves(before, state, &e.profile_curves)?;
            let d = e
                .direction
                .map(|d| self.direction(before, state, &d))
                .transpose()?
                .ok_or("Select a direction to extrude the curves along")?;
            let dir = if e.flip {
                -d.into_inner()
            } else {
                d.into_inner()
            };
            let start = e.start_offset.as_ref().map_or(0.0, Offset::signed);
            let (from, to) = if e.symmetric {
                (start - e.depth / 2.0, start + e.depth / 2.0)
            } else {
                (
                    start - e.second.as_ref().map_or(0.0, |s| s.depth),
                    start + e.depth,
                )
            };
            let tool = self
                .kernel
                .extrude_curves(&curves, dir, from, to, naming::stable_hash(id.0.as_bytes()))
                .and_then(|r| self.name_new(state, id.0, &r))
                .map_err(|err| format!("Extrude failed: {err}"))?;
            let merge = Merge {
                op: e.op,
                merge_all: e.merge_all,
                scope: &e.merge_scope,
                scope_set: false,
                surface: true,
            };
            let geoms = state.geoms.clone();
            self.combine(id, &merge, tool, state, geoms)
        }

        /// The picked faces that resolve but aren't planar, by body.
        fn curved_faces(
            &self,
            faces: &[crate::document::FaceRef],
            state: &State,
        ) -> Vec<(BodyId, Vec<cadrs_kernel::FaceId>)> {
            let mut out: Vec<(BodyId, Vec<cadrs_kernel::FaceId>)> = Vec::new();
            for f in faces {
                let Some((part, ids)) = face_ids(state, f) else {
                    continue;
                };
                let Some(body) = part.body else {
                    continue;
                };
                if face_frame(part, f).is_some() {
                    continue;
                }
                match out.iter_mut().find(|(b, _)| *b == body) {
                    Some((_, v)) => v.extend(ids),
                    None => out.push((body, ids)),
                }
            }
            out
        }

        /// A solid extrude of curved faces along the direction, a blind depth (and a second
        /// back, or half each way when symmetric): FreeCAD's Part Extrusion of a face.
        fn extrude_curved(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            e: &ExtrudeFeature,
            state: &Arc<State>,
            curved: Vec<(BodyId, Vec<cadrs_kernel::FaceId>)>,
        ) -> Result<Output, String> {
            if e.body != BodyType::Solid {
                return Err("Curved faces extrude into a solid".into());
            }
            let blind = |t: EndType| t == EndType::Blind;
            if !blind(e.end) || e.second.as_ref().is_some_and(|s| !blind(s.end)) {
                return Err("Curved faces extrude a blind depth".into());
            }
            let d = e
                .direction
                .map(|d| self.direction(before, state, &d))
                .transpose()?
                .ok_or("Select a direction to extrude the faces along")?;
            let dir = if e.flip {
                -d.into_inner()
            } else {
                d.into_inner()
            };
            let start = e.start_offset.as_ref().map_or(0.0, Offset::signed);
            let (from, to) = if e.symmetric {
                (start - e.depth / 2.0, start + e.depth / 2.0)
            } else {
                (
                    start - e.second.as_ref().map_or(0.0, |s| s.depth),
                    start + e.depth,
                )
            };
            let source = naming::stable_hash(id.0.as_bytes());
            let mut made = Vec::new();
            for (body, faces) in &curved {
                match self
                    .kernel
                    .extrude_faces(*body, faces, dir, from, to, source)
                {
                    Ok(r) => made.push(r),
                    Err(err) => {
                        for r in made {
                            for b in r.bodies {
                                self.kernel.release(b);
                            }
                        }
                        return Err(format!("Extrude failed: {err}"));
                    }
                }
            }
            let r = if made.len() == 1 {
                made.pop().expect("one")
            } else {
                let bodies: Vec<BodyId> = made.iter().map(|r| r.bodies[0]).collect();
                let u = self
                    .kernel
                    .boolean(BoolOp::Union, bodies[0], &bodies[1..])
                    .map_err(|err| format!("Extrude failed: {err}"));
                for b in bodies {
                    self.kernel.release(b);
                }
                u?
            };
            let tool = self
                .name_new(state, id.0, &r)
                .map_err(|err| format!("Extrude failed: {err}"))?;
            let merge = Merge {
                op: e.op,
                merge_all: e.merge_all,
                scope: &e.merge_scope,
                scope_set: e.merge_scope_set,
                surface: false,
            };
            let geoms = state.geoms.clone();
            self.combine(id, &merge, tool, state, geoms)
        }

        /// [`Self::extrude`], its ends resolved in `ends`.
        fn extrude_with(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            e: &ExtrudeFeature,
            state: &Arc<State>,
            ends: &Arc<State>,
        ) -> Result<Output, String> {
            if let Some(p) = e.problem() {
                return Err(p.into());
            }
            if !e.profile_curves.is_empty() {
                return self.extrude_curves(before, id, e, state);
            }
            let (groups, missing) = extrude_groups(before, e);
            let faces = self.face_inputs(&e.faces, state)?;
            // Curved faces only (no plane to extrude from): along the direction, solid.
            if groups.is_empty() && faces.is_empty() && e.direction.is_some() {
                let curved = self.curved_faces(&e.faces, state);
                if !curved.is_empty() {
                    return self.extrude_curved(before, id, e, state, curved);
                }
            }
            if groups.is_empty() && faces.is_empty() {
                return Err(if e.faces.is_empty() {
                    "The selected sketch regions no longer exist".into()
                } else {
                    "The selected faces no longer exist".into()
                });
            }
            let missing_error = (missing > 0).then(|| {
                if missing == 1 {
                    "1 selected sketch region no longer exists".to_string()
                } else {
                    format!("{missing} selected sketch regions no longer exist")
                }
            });
            let op = id.0;
            let scene: Vec<BodyId> = state
                .parts
                .iter()
                .filter(|p| p.part.kind == PartKind::Solid)
                .filter_map(|p| p.body)
                .collect();
            let body_kind = match e.body {
                BodyType::Solid => cadrs_kernel::BodyKind::Solid,
                BodyType::Surface => cadrs_kernel::BodyKind::Surface,
                BodyType::Thin => {
                    let (left, right) = e.thin.sides();
                    cadrs_kernel::BodyKind::Thin { left, right }
                }
            };
            let explicit_dir = e
                .direction
                .map(|d| self.direction(before, state, &d))
                .transpose()?;
            let first = self.end_of(ends, e.end, e.depth, &e.up_to, &e.offset)?;
            let second = match (&e.second, e.symmetric) {
                (Some(s), false) => Some(self.end_of(ends, s.end, s.depth, &s.up_to, &s.offset)?),
                _ => None,
            };
            let start_offset = e.start_offset.as_ref().map_or(0.0, Offset::signed);
            // One sweep per sketch (and one per picked face), fused.
            let mut sweeps: Vec<(cadrs_kernel::Profile, Vec<FaceInput>)> = groups
                .iter()
                .map(|g| (crate::brep::profile(g), Vec::new()))
                .collect();
            for (plane, input) in faces {
                sweeps.push((cadrs_kernel::Profile::new(plane, vec![]), vec![input]));
            }
            // Its body made already, for planning the features computed ahead (from the same
            // sketches).
            let planned = if self.depth == 0 {
                self.tools.remove(&id)
            } else {
                None
            };
            let planned = planned.and_then(|p| {
                let (was, now) = (&p.sketches, &state.derived_sketches);
                if Arc::ptr_eq(was, now) || (was.is_empty() && now.is_empty()) {
                    Some(p.tool)
                } else {
                    self.kernel.release(p.tool.0);
                    None
                }
            });
            let mut made: Vec<(BodyId, BodyNames)> = Vec::new();
            let mut dir0 = None;
            for (profile, inputs) in &sweeps {
                let n = profile.plane.normal;
                let dir = explicit_dir.unwrap_or(n);
                let dir = if e.flip { -dir } else { dir };
                dir0.get_or_insert(dir);
                if planned.is_some() {
                    continue;
                }
                let spec = ExtrudeSpec {
                    body: body_kind,
                    direction: dir,
                    start_offset,
                    end: first,
                    symmetric: e.symmetric,
                    second,
                    scene: scene.clone(),
                    faces: inputs.clone(),
                };
                let names_of = |k: &mut dyn Kernel,
                                r: &OpResult|
                 -> cadrs_kernel::Result<(BodyId, BodyNames)> {
                    let body = r.bodies[0];
                    let inputs: Vec<(BodyId, &BodyNames)> = state
                        .parts
                        .iter()
                        .filter_map(|p| Some((p.body?, &*p.names)))
                        .collect();
                    Ok((body, naming::name_body(k, body, op, &r.history, &inputs)?))
                };
                // P3.10 (PS4.9): Draft leans the sides of a solid extrude.
                // (The second end's is the first's unless it has its own, or none.)
                let first_draft = e.draft.as_ref().map(|d| d.signed());
                let second_draft = match (e.symmetric, &e.second) {
                    (true, _) => first_draft,
                    (false, Some(_)) => e.second_end_draft().map(|d| d.signed()),
                    (false, None) => None,
                };
                let made_body = match &e.draft {
                    // (FreeCAD's taper, grown in the profile's plane)
                    Some(d)
                        if e.body == BodyType::Solid
                            && d.style == crate::draft::DraftStyle::InPlane =>
                    {
                        self.inplane_extrude(profile, &spec, d.signed())
                    }
                    _ if e.body == BodyType::Solid
                        && (first_draft.is_some() || second_draft.is_some()) =>
                    {
                        self.drafted_extrude(profile, &spec, first_draft, second_draft)
                    }
                    _ => self.kernel.extrude_with(profile, &spec),
                };
                match made_body.and_then(|r| names_of(&mut self.kernel, &r)) {
                    Ok(b) => made.push(b),
                    Err(err) => {
                        for (b, _) in made {
                            self.kernel.release(b);
                        }
                        return Err(format!("Extrude failed: {err}"));
                    }
                }
            }
            // The swept geometry of this extrude, for its faces' names, frames and silhouettes.
            let n0 = dir0.map_or([0.0, 0.0, 1.0], |d| [d.x, d.y, d.z]);
            // Where the first sweep starts and the way it goes (after the flip), for the
            // dialog's arrow: a Remove consumes the faces it starts from, so the parts after it
            // can't tell.
            let along = sweeps.first().zip(dir0).map(|((p, _), d)| {
                (
                    [p.plane.origin.x, p.plane.origin.y, p.plane.origin.z],
                    [d.x, d.y, d.z],
                )
            });
            let mut geoms = (*state.geoms).clone();
            geoms.insert(op, Arc::new(crate::brep::OpGeom::new(&groups, n0, e.depth)));
            let geoms = Arc::new(geoms);
            // One tool body.
            let tool = match (planned, made.len()) {
                (Some(t), _) => t,
                (None, 1) => made.pop().expect("one"),
                (None, _) => {
                    let (first_b, _) = made[0];
                    let rest: Vec<BodyId> = made[1..].iter().map(|(b, _)| *b).collect();
                    let merged = self
                        .kernel
                        .boolean(BoolOp::Union, first_b, &rest)
                        .and_then(|r| {
                            let body = r.bodies[0];
                            let inputs: Vec<(BodyId, &BodyNames)> =
                                made.iter().map(|(b, n)| (*b, n)).collect();
                            Ok((
                                body,
                                naming::name_body(&self.kernel, body, op, &r.history, &inputs)?,
                            ))
                        });
                    for (b, _) in &made {
                        self.kernel.release(*b);
                    }
                    merged.map_err(|err| format!("Extrude failed: {err}"))?
                }
            };
            self.footprint = self.kernel.bounding_box(tool.0).ok();
            if self.footprint_only {
                let sketches = state.derived_sketches.clone();
                self.tools.insert(id, Planned { tool, sketches });
                return Err(String::new());
            }
            let merge = Merge {
                op: e.op,
                merge_all: e.merge_all,
                scope: &e.merge_scope,
                scope_set: e.merge_scope_set,
                surface: e.body == BodyType::Surface,
            };
            self.combine(id, &merge, tool, state, geoms).map(|mut o| {
                o.warning = o.warning.or(missing_error);
                o.axis = along;
                o
            })
        }

        /// A new body's boolean with the parts (New, Add, Remove, Intersect), with what it
        /// touches (the automatic Add) and, for an Add being edited, the dialog's preview.
        fn combine(
            &mut self,
            id: FeatureId,
            e: &Merge,
            tool: (BodyId, BodyNames),
            state: &Arc<State>,
            geoms: Arc<crate::brep::Geoms>,
        ) -> Result<Output, String> {
            let op = id.0;
            let surface = e.surface;
            // A New only needs them while its dialog may be open (it picks Add once its body
            // touches a part), and they cost a boolean with each part near it (10 s by a
            // 265 000-facet mesh, issue #11).
            let wanted = !surface && (e.op != BooleanOp::New || self.stage_for == Some(id));
            let t0 = web_time::Instant::now();
            let contacts = if wanted {
                self.contacts(
                    tool.0,
                    state,
                    e.op == BooleanOp::New,
                    matches!(e.op, BooleanOp::Add | BooleanOp::New),
                )
            } else {
                Contacts::default()
            };
            // The dialog's preview of a Remove: the material it takes out of the parts.
            let removed = (self.stage_for == Some(id) && e.op == BooleanOp::Remove && !surface)
                .then(|| {
                    self.removed_volume(
                        id,
                        &[&tool],
                        &Self::scope(e, state, &contacts),
                        state,
                        &geoms,
                    )
                });
            // The dialog's preview of an Add: the new body over the parts as they were.
            let joins = e.merge_all || !e.scope.is_empty() || !contacts.touches.is_empty();
            let stage = (self.stage_for == Some(id) && e.op == BooleanOp::Add && !surface && joins)
                .then(|| {
                    crate::brep::solid_of(&self.kernel, tool.0, &tool.1, &geoms, Some(op)).ok()
                })
                .flatten()
                .map(|s| Stage {
                    before: state.parts.iter().map(|p| (*p.part).clone()).collect(),
                    tool: Arc::new(s),
                    more: Vec::new(),
                    remove: false,
                });
            crate::rebuild::profiled("contacts and stage", t0);
            let t0 = web_time::Instant::now();
            let result = self.apply_extrude_op(id, e, tool, state, &contacts, geoms);
            crate::rebuild::profiled("apply", t0);
            result.map(|mut o| {
                let cut = removed.and_then(|mut v| {
                    let first = (!v.is_empty()).then(|| v.remove(0))?;
                    Some(Stage {
                        before: o.state.parts.iter().map(|p| (*p.part).clone()).collect(),
                        tool: first,
                        more: v,
                        remove: true,
                    })
                });
                o.stage = stage.or(cut);
                o.contacts = (wanted || surface).then_some(contacts);
                o
            })
        }

        /// The parts a new body's boolean works on: all solids (Merge with all), the Merge
        /// scope's, else the ones it touches (Add) or overlaps (Remove, Intersect). An Add joins
        /// only those it touches, as Onshape's: parts of the scope that just overlap one another
        /// stay apart.
        fn scope(e: &Merge, state: &State, contacts: &Contacts) -> Vec<PartId> {
            // (A surface's Add joins surfaces.)
            let kind = if e.surface {
                PartKind::Surface
            } else {
                PartKind::Solid
            };
            let candidates: Vec<PartId> = state
                .parts
                .iter()
                .filter(|p| p.part.kind == kind)
                .map(|p| p.part.id)
                .collect();
            let mut scope = if e.merge_all {
                candidates
            } else if e.scope_set || !e.scope.is_empty() {
                e.scope
                    .iter()
                    .copied()
                    .filter(|p| candidates.contains(p))
                    .collect()
            } else {
                return match e.op {
                    BooleanOp::Add => contacts.touches.clone(),
                    _ => contacts.overlaps.clone(),
                };
            };
            if e.op == BooleanOp::Add && !e.surface {
                scope.retain(|p| contacts.touches.contains(p));
            }
            scope
        }

        /// The surfaces of `scope` that a free edge of the sheet `tool` lies along a free edge of:
        /// what a surface Add joins it to.
        fn sharing_edges(&self, tool: BodyId, scope: &[PartId], state: &State) -> Vec<PartId> {
            // (Ends and length: the same curve may run at another speed in each.)
            type Free = (nalgebra::Point3<f64>, nalgebra::Point3<f64>, f64);
            let free = |b: BodyId| -> Vec<Free> {
                self.kernel
                    .edges(b)
                    .map(|es| {
                        es.into_iter()
                            .filter(|e| e.faces.iter().any(Option::is_none))
                            .map(|e| (e.start, e.end, e.length))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let near = |a: &nalgebra::Point3<f64>, b: &nalgebra::Point3<f64>| {
                (a - b).norm() < SURFACE_JOIN * 10.0
            };
            let same = |a: &Free, b: &Free| {
                (a.2 - b.2).abs() < SURFACE_JOIN * 100.0
                    && ((near(&a.0, &b.0) && near(&a.1, &b.1))
                        || (near(&a.0, &b.1) && near(&a.1, &b.0)))
            };
            let mine = free(tool);
            scope
                .iter()
                .copied()
                .filter(|p| {
                    state.part(*p).and_then(|p| p.body).is_some_and(|b| {
                        let theirs = free(b);
                        mine.iter().any(|a| theirs.iter().any(|t| same(a, t)))
                    })
                })
                .collect()
        }

        /// What a Remove takes out of the `scope` parts: each tool's intersection with each,
        /// else (none worked out) the whole tools.
        fn removed_volume(
            &mut self,
            id: FeatureId,
            tools: &[&(BodyId, BodyNames)],
            scope: &[PartId],
            state: &State,
            geoms: &crate::brep::Geoms,
        ) -> Vec<Arc<crate::solid::Solid>> {
            let mut out = Vec::new();
            for part in scope {
                let Some(p) = state.part(*part) else { continue };
                let Some(body) = p.body else { continue };
                for tool in tools {
                    let Ok(r) = self.kernel.boolean(BoolOp::Intersect, body, &[tool.0]) else {
                        continue;
                    };
                    let inputs = [(body, &*p.names), (tool.0, &tool.1)];
                    for b in r.bodies {
                        let solid = naming::name_body(&self.kernel, b, id.0, &r.history, &inputs)
                            .map_err(|e| e.to_string())
                            .and_then(|names| {
                                crate::brep::solid_of(&self.kernel, b, &names, geoms, Some(id.0))
                            });
                        if let Ok(s) = solid
                            && !s.faces.is_empty()
                        {
                            out.push(Arc::new(s));
                        }
                        self.kernel.release(b);
                    }
                }
            }
            if out.is_empty() {
                for tool in tools {
                    if let Ok(s) =
                        crate::brep::solid_of(&self.kernel, tool.0, &tool.1, geoms, Some(id.0))
                    {
                        out.push(Arc::new(s));
                    }
                }
            }
            out
        }

        /// Applies a new body's boolean to the parts (`tool` is released).
        fn apply_extrude_op(
            &mut self,
            id: FeatureId,
            e: &Merge,
            tool: (BodyId, BodyNames),
            state: &Arc<State>,
            contacts: &Contacts,
            geoms: Arc<crate::brep::Geoms>,
        ) -> Result<Output, String> {
            let op = id.0;
            let surface = e.surface;
            let mut scope = Self::scope(e, state, contacts);
            if surface && e.op == BooleanOp::Add {
                scope = self.sharing_edges(tool.0, &scope, state);
            }
            let mut next = State {
                geoms: geoms.clone(),
                ..(**state).clone()
            };
            let result = (|| -> Result<Vec<Placed>, String> {
                if surface && !matches!(e.op, BooleanOp::New | BooleanOp::Add) {
                    return Err("Surfaces can only be New or Add".into());
                }
                match e.op {
                    BooleanOp::New => self.new_parts(id, &tool, &mut next),
                    BooleanOp::Add if scope.is_empty() => self.new_parts(id, &tool, &mut next),
                    BooleanOp::Add => self.add(id, &tool, &scope, surface, &mut next),
                    BooleanOp::Remove | BooleanOp::Intersect => {
                        if scope.is_empty() {
                            return Err(if e.op == BooleanOp::Remove {
                                "Nothing to remove: the extrude doesn't reach a part".into()
                            } else {
                                "Nothing to intersect: the extrude doesn't reach a part".into()
                            });
                        }
                        let kind = if e.op == BooleanOp::Remove {
                            BoolOp::Subtract
                        } else {
                            BoolOp::Intersect
                        };
                        let mut placed = Vec::new();
                        for part in &scope {
                            placed.extend(self.cut(id, *part, kind, &[&tool], &mut next)?);
                        }
                        Ok(placed)
                    }
                }
            })();
            self.kernel.release(tool.0);
            let placed = result?;
            self.finish(
                id,
                placed,
                next,
                op,
                geoms,
                if surface {
                    PartKind::Surface
                } else {
                    PartKind::Solid
                },
            )
        }

        /// Turns placed pieces into parts (meshes, mass properties) in `next`.
        fn finish(
            &mut self,
            id: FeatureId,
            placed: Vec<Placed>,
            next: State,
            op: cadrs_kernel::OpId,
            geoms: Arc<crate::brep::Geoms>,
            kind: PartKind,
        ) -> Result<Output, String> {
            // The pieces' meshes and mass properties side by side (a pattern's Add leaves ten
            // rows, 100 ms of tessellation each).
            use rayon::prelude::*;
            let t0 = web_time::Instant::now();
            let kernel = &self.kernel;
            let results: Vec<Result<Prepared, (BodyId, String)>> = placed
                .into_par_iter()
                .map(|(pid, piece)| {
                    let solid =
                        crate::brep::solid_of(kernel, piece.body, &piece.names, &geoms, Some(op));
                    let mass = kernel
                        .mass_properties(piece.body)
                        .map_err(|e| e.to_string());
                    match (solid, mass) {
                        (Ok(s), Ok(m)) => Ok((pid, piece, s, m)),
                        (Err(err), _) | (_, Err(err)) => Err((piece.body, err)),
                    }
                })
                .collect();
            let mut built = Vec::with_capacity(results.len());
            let mut failed: Option<String> = None;
            for r in results {
                match r {
                    Ok(b) => built.push(b),
                    Err((body, err)) => {
                        self.kernel.release(body);
                        failed.get_or_insert(err);
                    }
                }
            }
            if let Some(err) = failed {
                for (_, p, _, _) in built {
                    self.kernel.release(p.body);
                }
                return Err(format!("Failed: {err}"));
            }
            crate::rebuild::profiled("meshes and mass properties", t0);
            Ok(self.finish_prepared(id, built, next, kind))
        }

        /// [`Self::finish`] with each piece's mesh and mass properties already made: a pattern's
        /// copies have their seed's, moved (`kernel_ops::pattern`), not computed again.
        fn finish_prepared(
            &mut self,
            id: FeatureId,
            built: Vec<Prepared>,
            mut next: State,
            kind: PartKind,
        ) -> Output {
            let owned: Vec<BodyId> = built.iter().map(|(_, p, ..)| p.body).collect();
            for (pid, piece, solid, mass) in built {
                let names = Arc::new(piece.names);
                match next.parts.iter_mut().find(|p| p.part.id == pid) {
                    Some(p) => {
                        p.body = Some(piece.body);
                        p.names = names;
                        let part = p.part_mut();
                        part.solid = Arc::new(solid).into();
                        part.mass = Some(mass);
                        if !part.features.contains(&id) {
                            part.features.push(id);
                        }
                    }
                    None => {
                        let name = match kind {
                            PartKind::Solid => {
                                next.next_part += 1;
                                format!("Part {}", next.next_part)
                            }
                            PartKind::Surface => {
                                next.next_surface += 1;
                                format!("Surface {}", next.next_surface)
                            }
                        };
                        next.parts.push(PartState {
                            part: Arc::new(Part {
                                id: pid,
                                feature: pid.feature,
                                name,
                                kind,
                                palette: next.next_part + next.next_surface - 1,
                                solid: Arc::new(solid).into(),
                                mass: Some(mass),
                                features: vec![id],
                                source: None,
                                derived: None,
                            }),
                            body: Some(piece.body),
                            names,
                        });
                    }
                }
            }
            Output {
                state: Arc::new(next),
                error: None,
                warning: None,
                contacts: None,
                owned,
                stage: None,
                axis: None,
                arrows: Vec::new(),
                dots: None,
                uses: Vec::new(),
            }
        }

        /// A free id for a new part of feature `id`.
        fn new_id(id: FeatureId, next: &State, taken: &[PartId]) -> PartId {
            let mut i = 0;
            loop {
                let p = PartId::new(id, i);
                if next.part(p).is_none() && !taken.contains(&p) {
                    return p;
                }
                i += 1;
            }
        }

        /// New: one part per solid of the tool (a surface stays one body).
        fn new_parts(
            &mut self,
            id: FeatureId,
            tool: &(BodyId, BodyNames),
            next: &mut State,
        ) -> Result<Vec<Placed>, String> {
            let pieces = self.split(tool.0, id.0, &[(tool.0, &tool.1)])?;
            let mut placed: Vec<Placed> = Vec::new();
            for p in pieces {
                let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                placed.push((Self::new_id(id, next, &taken), p));
            }
            Ok(placed)
        }

        /// Add: the tool joined to the parts of `scope`. A piece keeps the id of the first part
        /// in the list it has faces of; the parts it absorbed are gone.
        fn add(
            &mut self,
            id: FeatureId,
            tool: &(BodyId, BodyNames),
            scope: &[PartId],
            surface: bool,
            next: &mut State,
        ) -> Result<Vec<Placed>, String> {
            let parts: Vec<PartState> = next
                .parts
                .iter()
                .filter(|p| scope.contains(&p.part.id))
                .cloned()
                .collect();
            let Some(first) = parts.first().and_then(|p| p.body) else {
                return self.new_parts(id, tool, next);
            };
            let mut others: Vec<BodyId> = parts[1..].iter().filter_map(|p| p.body).collect();
            others.push(tool.0);
            let mut inputs: Vec<(BodyId, &BodyNames)> = parts
                .iter()
                .filter_map(|p| Some((p.body?, &*p.names)))
                .collect();
            inputs.push((tool.0, &tool.1));
            // Surfaces join along their common edges (Onshape's surface Add).
            let r = if surface {
                let mut all = vec![first];
                all.extend(&others);
                self.kernel.sew_sheets(&all, SURFACE_JOIN)
            } else {
                let t0 = web_time::Instant::now();
                let r = self.kernel.boolean(BoolOp::Union, first, &others);
                crate::rebuild::profiled("add's union", t0);
                r
            }
            .map_err(|e| format!("Add failed: {e}"))?;
            let t0 = web_time::Instant::now();
            let pieces = self.split_result(r, id.0, &inputs)?;
            crate::rebuild::profiled("add's split", t0);
            let mut placed: Vec<Placed> = Vec::new();
            let mut used: Vec<PartId> = Vec::new();
            for piece in pieces {
                let owner = parts
                    .iter()
                    .find(|p| {
                        p.body.is_some_and(|b| piece.from.contains(&b))
                            && !used.contains(&p.part.id)
                    })
                    .map(|p| p.part.id);
                let pid = match owner {
                    Some(o) => o,
                    None => {
                        let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                        Self::new_id(id, next, &taken)
                    }
                };
                used.push(pid);
                placed.push((pid, piece));
            }
            // The parts it absorbed.
            next.parts
                .retain(|p| !scope.contains(&p.part.id) || used.contains(&p.part.id));
            Ok(placed)
        }

        /// Remove or Intersect `tools` with the part `part`: its largest piece keeps its id,
        /// the others are new parts; a part with nothing left is gone.
        fn cut(
            &mut self,
            id: FeatureId,
            part: PartId,
            kind: BoolOp,
            tools: &[&(BodyId, BodyNames)],
            next: &mut State,
        ) -> Result<Vec<Placed>, String> {
            let Some(p) = next.part(part).cloned() else {
                return Ok(Vec::new());
            };
            let Some(body) = p.body else {
                return Ok(Vec::new());
            };
            let tool_bodies: Vec<BodyId> = tools.iter().map(|t| t.0).collect();
            let mut inputs: Vec<(BodyId, &BodyNames)> = vec![(body, &*p.names)];
            inputs.extend(tools.iter().map(|t| (t.0, &t.1)));
            let what = if kind == BoolOp::Subtract {
                "Remove"
            } else {
                "Intersect"
            };
            let r = match self.kernel.boolean(kind, body, &tool_bodies) {
                Ok(r) => r,
                // Nothing left of the part (an empty result).
                Err(cadrs_kernel::KernelError::EmptyResult(_)) => {
                    next.parts.retain(|q| q.part.id != part);
                    return Ok(Vec::new());
                }
                Err(e) => return Err(format!("{what} failed: {e}")),
            };
            let mut pieces = self.split_result(r, id.0, &inputs)?;
            if pieces.is_empty() {
                next.parts.retain(|q| q.part.id != part);
                return Ok(Vec::new());
            }
            pieces.sort_by(|a, b| b.volume.total_cmp(&a.volume));
            let mut placed: Vec<Placed> = Vec::new();
            for (i, piece) in pieces.into_iter().enumerate() {
                let pid = if i == 0 {
                    part
                } else {
                    let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                    Self::new_id(id, next, &taken)
                };
                placed.push((pid, piece));
            }
            Ok(placed)
        }

        /// Names a boolean's result and splits it into its solids.
        fn split_result(
            &mut self,
            r: OpResult,
            op: cadrs_kernel::OpId,
            inputs: &[(BodyId, &BodyNames)],
        ) -> Result<Vec<Piece>, String> {
            let body = r.bodies[0];
            let names = naming::name_body(&self.kernel, body, op, &r.history, inputs)
                .map_err(|e| e.to_string());
            let names = match names {
                Ok(n) => n,
                Err(e) => {
                    self.kernel.release(body);
                    return Err(e);
                }
            };
            // Which input body each face of the result continues.
            let mut from_face: HashMap<u64, BodyId> = HashMap::new();
            for (f, input) in &r.history.modified {
                from_face.entry(f.0).or_insert(input.body);
            }
            let pieces = self.split_named(body, op, &names, &from_face);
            self.kernel.release(body);
            pieces
        }

        /// Splits a named body into its solids (each named from it), with the input bodies
        /// (`from_face`: by face of `body`) each piece has faces of.
        fn split_named(
            &mut self,
            body: BodyId,
            op: cadrs_kernel::OpId,
            names: &BodyNames,
            from_face: &HashMap<u64, BodyId>,
        ) -> Result<Vec<Piece>, String> {
            let parts = self.kernel.split_solids(body).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for r in parts {
                let b = r.bodies[0];
                let named = naming::name_body(&self.kernel, b, op, &r.history, &[(body, names)]);
                let volume = self
                    .kernel
                    .mass_properties(b)
                    .map(|m| m.volume)
                    .unwrap_or(0.0);
                match named {
                    Ok(n) => {
                        let from = r
                            .history
                            .modified
                            .iter()
                            .filter_map(|(_, input)| from_face.get(&input.face.0).copied())
                            .collect();
                        out.push(Piece {
                            body: b,
                            names: n,
                            from,
                            volume,
                        });
                    }
                    Err(e) => {
                        self.kernel.release(b);
                        for p in out {
                            self.kernel.release(p.body);
                        }
                        return Err(e.to_string());
                    }
                }
            }
            Ok(out)
        }

        /// Splits a new body into its solids.
        fn split(
            &mut self,
            body: BodyId,
            op: cadrs_kernel::OpId,
            inputs: &[(BodyId, &BodyNames)],
        ) -> Result<Vec<Piece>, String> {
            let names = &inputs[0].1;
            self.split_named(body, op, names, &HashMap::new())
        }

        /// Which parts the new body touches (Add) and overlaps (Remove, Intersect). `only_ui`:
        /// only for the dialog (a New picking Add by itself), so huge parts are left out.
        /// The parts a new body touches and overlaps. `adds`: a body that adds (or may: a New),
        /// whose overlaps only show: asked whether it touches first, the union that answers is
        /// the one its Add makes next, and says whether it overlaps too.
        fn contacts(&mut self, tool: BodyId, state: &State, only_ui: bool, adds: bool) -> Contacts {
            let mut out = Contacts::default();
            let Ok(tb) = self.kernel.bounding_box(tool) else {
                return out;
            };
            let tol = 1e-6 * (1.0 + tb.diagonal());
            let mut near: Vec<(PartId, BodyId)> = Vec::new();
            for p in &state.parts {
                let (Some(b), PartKind::Solid) = (p.body, p.part.kind) else {
                    continue;
                };
                // A Publish geometry package (#456) is reference geometry: what is built
                // after it doesn't join or cut it.
                if state.published.iter().any(|q| q.part == Some(p.part.id)) {
                    continue;
                }
                let Ok(pb) = self.kernel.bounding_box(b) else {
                    continue;
                };
                let apart =
                    (0..3).any(|i| tb.min[i] > pb.max[i] + tol || pb.min[i] > tb.max[i] + tol);
                if apart {
                    continue;
                }
                // A huge part (a mesh's facets) took 15 s, on every change of a New extrude's
                // depth beside an imported STL (issue #11): a New doesn't join it by itself.
                if only_ui && self.kernel.faces(b).is_ok_and(|f| f.len() > HUGE_FACES) {
                    continue;
                }
                near.push((p.part.id, b));
            }
            // Overlapping, else touching: their union is one solid. A body that adds is asked
            // whether it touches first (its union is the Add's); where that union fails or
            // falls apart, whether they overlap all the same (a boolean's trouble with them).
            // For the dialog alone (a New), one boolean run each: no retries of a union a
            // boolean can't make (a block touching a terrain along an edge, 0.3 s).
            let joins = |k: &mut cadrs_kernel::DefaultKernel, b: BodyId| {
                if only_ui {
                    k.joins_once(b, tool)
                } else {
                    k.joins(b, tool)
                }
                .unwrap_or(false)
            };
            let overlaps = |k: &mut cadrs_kernel::DefaultKernel, b: BodyId| {
                if only_ui {
                    k.overlaps_once(b, tool)
                } else {
                    k.overlaps(b, tool)
                }
                .unwrap_or(false)
            };
            // (A body that cuts is asked only whether it overlaps: what it touches beside isn't
            // read, its scope being the parts it overlaps.)
            let check = |k: &mut cadrs_kernel::DefaultKernel, b: BodyId| {
                let joined = adds && joins(k, b);
                if joined {
                    (true, overlaps(k, b))
                } else if overlaps(k, b) {
                    (true, true)
                } else {
                    (false, false)
                }
            };
            // The parts near it side by side, each in a fork of the session (a boolean each),
            // taken back in the parts' order with the unions they keep for the Add.
            let found: Vec<(bool, bool)> = if near.len() > 1 {
                use rayon::prelude::*;
                let kernel = &self.kernel;
                let forks: Vec<(cadrs_kernel::DefaultKernel, (bool, bool))> = near
                    .par_iter()
                    .map(|&(_, b)| {
                        let mut k = kernel.fork();
                        let r = check(&mut k, b);
                        (k, r)
                    })
                    .collect();
                forks
                    .into_iter()
                    .map(|(k, r)| {
                        self.kernel.absorb(k);
                        r
                    })
                    .collect()
            } else {
                near.iter()
                    .map(|&(_, b)| check(&mut self.kernel, b))
                    .collect()
            };
            for (&(pid, _), (touches, overlaps)) in near.iter().zip(found) {
                if touches {
                    out.touches.push(pid);
                }
                if overlaps {
                    out.overlaps.push(pid);
                }
            }
            out
        }

        /// The kernel end for an end type.
        fn end_of(
            &self,
            state: &State,
            end: EndType,
            depth: f64,
            up_to: &Option<UpTo>,
            offset: &Option<Offset>,
        ) -> Result<ExtrudeEnd, String> {
            let offset = offset.as_ref().map_or(0.0, Offset::signed);
            let lost = |what: &str| format!("The {what} to extrude up to no longer exists");
            Ok(match end {
                EndType::Blind => ExtrudeEnd::Blind(depth),
                EndType::ThroughAll => ExtrudeEnd::ThroughAll,
                EndType::UpToNext => ExtrudeEnd::UpToNext { offset },
                EndType::UpToPart => {
                    let Some(UpTo::Part(pid)) = up_to else {
                        return Err("Select a part to extrude up to".into());
                    };
                    let body = state
                        .part(*pid)
                        .and_then(|p| p.body)
                        .ok_or_else(|| lost("part"))?;
                    ExtrudeEnd::UpToPart { body, offset }
                }
                EndType::UpToFace => {
                    let Some(UpTo::Face(f)) = up_to else {
                        return Err("Select a face to extrude up to".into());
                    };
                    let (part, faces) = face_ids(state, f).ok_or_else(|| lost("face"))?;
                    let body = part.body.ok_or_else(|| lost("face"))?;
                    // The largest piece of the face.
                    let infos = self.kernel.faces(body).map_err(|e| e.to_string())?;
                    let face = faces
                        .iter()
                        .copied()
                        .max_by(|a, b| {
                            let area = |f: &cadrs_kernel::FaceId| {
                                infos.iter().find(|i| i.id == *f).map_or(0.0, |i| i.area)
                            };
                            area(a).total_cmp(&area(b))
                        })
                        .ok_or_else(|| lost("face"))?;
                    ExtrudeEnd::UpToFace { body, face, offset }
                }
                EndType::UpToVertex => {
                    let Some(UpTo::Vertex(v)) = up_to else {
                        return Err("Select a vertex to extrude up to".into());
                    };
                    let solid = state
                        .part(v.part)
                        .map(|p| p.part.solid.clone())
                        .ok_or_else(|| lost("vertex"))?;
                    let point = solid
                        .vertex(&v.vertex)
                        .map(|x| x.point)
                        .or_else(|| {
                            // Renamed: the vertex still at the stored point.
                            solid
                                .vertices
                                .iter()
                                .find(|x| crate::solid::dist3(x.point, v.point) < 1e-6)
                                .map(|x| x.point)
                        })
                        .ok_or_else(|| lost("vertex"))?;
                    ExtrudeEnd::UpToVertex {
                        point: Point3::from(point),
                        offset,
                    }
                }
            })
        }

        /// The picked faces as kernel inputs, each with its plane (the face's own frame).
        fn face_inputs(
            &self,
            faces: &[crate::document::FaceRef],
            state: &State,
        ) -> Result<Vec<(cadrs_kernel::Plane, FaceInput)>, String> {
            let mut out = Vec::new();
            for f in faces {
                let Some((part, ids)) = face_ids(state, f) else {
                    continue;
                };
                let (Some(body), Some(frame)) = (part.body, face_frame(part, f)) else {
                    continue;
                };
                let n = cadrs_sketch::Vec3::from(frame.normal());
                let plane = cadrs_kernel::Plane {
                    origin: Point3::from(frame.origin),
                    x_dir: Unit::new_normalize(Vector3::from(frame.u)),
                    normal: Unit::new_normalize(Vector3::from(n)),
                };
                let source = naming::stable_hash(format!("{:?}", f.face).as_bytes());
                for face in ids {
                    out.push((plane, FaceInput { body, face, source }));
                }
            }
            Ok(out)
        }

        /// The unit direction a Direction reference gives.
        pub(super) fn direction(
            &self,
            before: &[Feature],
            state: &State,
            d: &DirectionRef,
        ) -> Result<Unit<Vector3<f64>>, String> {
            let lost = || "The extrude direction no longer exists".to_string();
            let v: [f64; 3] = match d {
                DirectionRef::Edge(r) => {
                    let part = state.part(r.part).ok_or_else(lost)?;
                    let edge = part.part.solid.edge(&r.edge).ok_or_else(lost)?;
                    let (a, b) = (edge.points[0], *edge.points.last().ok_or_else(lost)?);
                    let straight = edge.points.iter().all(|p| {
                        let ab = crate::solid::sub3(b, a);
                        let ap = crate::solid::sub3(*p, a);
                        let c = crate::solid::cross3(ab, ap);
                        crate::solid::dot3(c, c).sqrt()
                            < 1e-6 * crate::solid::dot3(ab, ab).max(1e-12)
                    });
                    if !straight {
                        return Err("The extrude direction must be a straight edge".into());
                    }
                    crate::solid::sub3(b, a)
                }
                DirectionRef::SketchLine { sketch, curve } => {
                    let sk = before
                        .iter()
                        .find(|f| f.id == *sketch)
                        .and_then(|f| f.sketch())
                        .ok_or_else(lost)?;
                    let frame = sk.plane.ok_or_else(lost)?.frame();
                    let CurveKind::Line { a, b } =
                        sk.geometry.curves.get(*curve).ok_or_else(lost)?.kind
                    else {
                        return Err("The extrude direction must be a line".into());
                    };
                    crate::solid::sub3(
                        frame.to_world(sk.geometry.pos(b)),
                        frame.to_world(sk.geometry.pos(a)),
                    )
                }
                DirectionRef::FaceNormal(f) => {
                    let part = state.part(f.part).ok_or_else(lost)?;
                    face_frame(part, f).ok_or_else(lost)?.normal()
                }
                DirectionRef::PlaneNormal(p) => plane_of(state, p).ok_or_else(lost)?.normal(),
                DirectionRef::Connector(c) => connector_frame(before, state, c)?.normal(),
            };
            let v = Vector3::from(v);
            if v.norm() < 1e-12 {
                return Err(lost());
            }
            Ok(Unit::new_normalize(v))
        }

        /// A revolve (P3.4, PS7): the regions (or, for surface and thin revolves of whole
        /// sketches, the curves) turned about the axis, then combined with the parts like an
        /// extrude.
        pub(super) fn revolve(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            r: &RevolveFeature,
            state: &Arc<State>,
        ) -> Result<Output, String> {
            // MC1.3: its ends may go up to assembly-context parts (released once it's built).
            let (ends, context) = self.with_context_targets(state, &r.context)?;
            let out = self.revolve_with(before, id, r, state, &ends);
            for b in context {
                self.kernel.release(b);
            }
            out
        }

        /// [`Self::revolve`], its ends resolved in `ends`.
        fn revolve_with(
            &mut self,
            before: &[Feature],
            id: FeatureId,
            r: &RevolveFeature,
            state: &Arc<State>,
            ends: &Arc<State>,
        ) -> Result<Output, String> {
            if let Some(p) = r.problem() {
                return Err(p.into());
            }
            let (groups, missing) = sweep_groups(before, &r.regions, &r.sketches, r.body);
            let faces = self.face_inputs(&r.faces, state)?;
            if groups.is_empty() && faces.is_empty() {
                return Err(if r.faces.is_empty() {
                    "The selected sketch regions no longer exist".into()
                } else {
                    "The selected faces no longer exist".into()
                });
            }
            let missing_error = (missing > 0).then(|| {
                if missing == 1 {
                    "1 selected sketch region no longer exists".to_string()
                } else {
                    format!("{missing} selected sketch regions no longer exist")
                }
            });
            let op = id.0;
            let axis = self.axis(before, state, &r.axis.ok_or("Select a revolve axis")?)?;
            let axis = if r.flip {
                cadrs_kernel::Axis {
                    dir: -axis.dir,
                    ..axis
                }
            } else {
                axis
            };
            let scene: Vec<BodyId> = state
                .parts
                .iter()
                .filter(|p| p.part.kind == PartKind::Solid)
                .filter_map(|p| p.body)
                .collect();
            let body_kind = match r.body {
                BodyType::Solid => cadrs_kernel::BodyKind::Solid,
                BodyType::Surface => cadrs_kernel::BodyKind::Surface,
                BodyType::Thin => {
                    let (left, right) = r.thin.sides();
                    cadrs_kernel::BodyKind::Thin { left, right }
                }
            };
            let to_end = |this: &Self,
                          end: EndType,
                          angle: f64,
                          up_to: &Option<UpTo>,
                          offset: &Option<Offset>| {
                let offset = offset.as_ref().map_or(0.0, |o| rad(o.signed()));
                Ok::<_, String>(match this.end_of(ends, end, 1.0, up_to, &None)? {
                    ExtrudeEnd::UpToNext { .. } => RevolveEnd::UpToNext { offset },
                    ExtrudeEnd::UpToFace { body, face, .. } => {
                        RevolveEnd::UpToFace { body, face, offset }
                    }
                    ExtrudeEnd::UpToPart { body, .. } => RevolveEnd::UpToPart { body, offset },
                    ExtrudeEnd::UpToVertex { point, .. } => {
                        RevolveEnd::UpToVertex { point, offset }
                    }
                    ExtrudeEnd::Blind(_) | ExtrudeEnd::ThroughAll => RevolveEnd::Angle(rad(angle)),
                })
            };
            let end = to_end(self, r.kind.end_type(), r.angle, &r.up_to, &r.offset)?;
            let second = match (&r.second, r.kind.one_sided()) {
                (Some(s), true) => Some(to_end(self, s.end, s.depth, &s.up_to, &s.offset)?),
                _ => None,
            };
            let spec = RevolveSpec {
                body: body_kind,
                axis,
                full: r.kind == RevolveType::Full,
                end,
                symmetric: r.kind == RevolveType::Symmetric,
                second,
                scene,
                faces: Vec::new(),
            };
            // One revolve per sketch (and one per picked face), fused.
            let mut sweeps: Vec<(cadrs_kernel::Profile, Vec<FaceInput>)> = groups
                .iter()
                .map(|g| (crate::brep::profile(g), Vec::new()))
                .collect();
            for (plane, input) in faces {
                sweeps.push((cadrs_kernel::Profile::new(plane, vec![]), vec![input]));
            }
            let mut made: Vec<(BodyId, BodyNames)> = Vec::new();
            for (profile, inputs) in &sweeps {
                let spec = RevolveSpec {
                    faces: inputs.clone(),
                    ..spec.clone()
                };
                let named = self.kernel.revolve_with(profile, &spec).and_then(|res| {
                    let body = res.bodies[0];
                    let inputs: Vec<(BodyId, &BodyNames)> = state
                        .parts
                        .iter()
                        .filter_map(|p| Some((p.body?, &*p.names)))
                        .collect();
                    Ok((
                        body,
                        naming::name_body(&self.kernel, body, op, &res.history, &inputs)?,
                    ))
                });
                match named {
                    Ok(b) => made.push(b),
                    Err(err) => {
                        for (b, _) in made {
                            self.kernel.release(b);
                        }
                        return Err(format!("Revolve failed: {err}"));
                    }
                }
            }
            // The swept geometry: where the revolve starts and how far it turns (a whole turn
            // for the ends that stop at a target).
            let angle_of = |e: &RevolveEnd| match e {
                RevolveEnd::Angle(a) => *a,
                _ => std::f64::consts::TAU,
            };
            let (start, sweep) = if spec.full {
                (0.0, std::f64::consts::TAU)
            } else if spec.symmetric {
                (-angle_of(&spec.end) / 2.0, angle_of(&spec.end))
            } else {
                let b = spec.second.as_ref().map_or(0.0, angle_of);
                (-b, (angle_of(&spec.end) + b).min(std::f64::consts::TAU))
            };
            let mut geoms = (*state.geoms).clone();
            let (o, d) = (axis.origin, axis.dir);
            let o_ = o;
            geoms.insert(
                op,
                Arc::new(crate::brep::OpGeom::revolve(
                    &groups,
                    [o.x, o.y, o.z],
                    [d.x, d.y, d.z],
                    start,
                    sweep,
                )),
            );
            let geoms = Arc::new(geoms);
            let tool = match made.len() {
                1 => made.pop().expect("one"),
                _ => {
                    let (first_b, _) = made[0];
                    let rest: Vec<BodyId> = made[1..].iter().map(|(b, _)| *b).collect();
                    let merged =
                        self.kernel
                            .boolean(BoolOp::Union, first_b, &rest)
                            .and_then(|res| {
                                let body = res.bodies[0];
                                let inputs: Vec<(BodyId, &BodyNames)> =
                                    made.iter().map(|(b, n)| (*b, n)).collect();
                                Ok((
                                    body,
                                    naming::name_body(
                                        &self.kernel,
                                        body,
                                        op,
                                        &res.history,
                                        &inputs,
                                    )?,
                                ))
                            });
                    for (b, _) in &made {
                        self.kernel.release(*b);
                    }
                    merged.map_err(|err| format!("Revolve failed: {err}"))?
                }
            };
            let merge = Merge {
                op: r.op,
                merge_all: r.merge_all,
                scope: &r.merge_scope,
                scope_set: r.merge_scope_set,
                surface: r.body == BodyType::Surface,
            };
            self.combine(id, &merge, tool, state, geoms).map(|mut o| {
                o.warning = o.warning.or(missing_error);
                o.axis = Some(([o_.x, o_.y, o_.z], [d.x, d.y, d.z]));
                o
            })
        }

        /// The axis a revolve axis reference gives (exact, from the sketch or the kernel).
        fn axis(
            &self,
            before: &[Feature],
            state: &State,
            a: &AxisRef,
        ) -> Result<cadrs_kernel::Axis, String> {
            let lost = || "The revolve axis no longer exists".to_string();
            let make = |o: [f64; 3], d: [f64; 3]| -> Result<cadrs_kernel::Axis, String> {
                let d = Vector3::from(d);
                if d.norm() < 1e-12 {
                    return Err(lost());
                }
                Ok(cadrs_kernel::Axis {
                    origin: Point3::from(o),
                    dir: Unit::new_normalize(d),
                })
            };
            match a {
                AxisRef::SketchCurve { sketch, curve } => {
                    let sk = before
                        .iter()
                        .find(|f| f.id == *sketch)
                        .and_then(|f| f.sketch())
                        .ok_or_else(lost)?;
                    let frame = sk.plane.ok_or_else(lost)?.frame();
                    let g = &sk.geometry;
                    match g.curves.get(*curve).ok_or_else(lost)?.kind {
                        CurveKind::Line { a, b } => {
                            let (pa, pb) = (frame.to_world(g.pos(a)), frame.to_world(g.pos(b)));
                            make(pa, crate::solid::sub3(pb, pa))
                        }
                        CurveKind::Circle { center, .. } | CurveKind::Arc { center, .. } => {
                            make(frame.to_world(g.pos(center)), frame.normal())
                        }
                        CurveKind::Ellipse { .. }
                        | CurveKind::EllipseOffset { .. }
                        | CurveKind::EllipseArc { .. } => {
                            Err("An ellipse can't be a revolve axis".into())
                        }
                        CurveKind::Spline { .. } => Err("A spline can't be a revolve axis".into()),
                        CurveKind::Bezier { .. } => {
                            Err("A Bézier curve can't be a revolve axis".into())
                        }
                    }
                }
                AxisRef::Edge(r) => {
                    // The part with the edge (a boolean may have joined its part to another).
                    let part = state
                        .part(r.part)
                        .filter(|p| p.part.solid.edge(&r.edge).is_some())
                        .or_else(|| {
                            state
                                .parts
                                .iter()
                                .find(|p| p.part.solid.edge(&r.edge).is_some())
                        })
                        .ok_or_else(lost)?;
                    // The exact edge from the kernel.
                    if let Some(body) = part.body {
                        let ids = part.names.edges_named(&r.edge);
                        let infos = self.kernel.edges(body).map_err(|e| e.to_string())?;
                        if let Some(info) = ids
                            .first()
                            .and_then(|id| infos.iter().find(|i| i.id == *id))
                        {
                            if let Some(c) = info.circle {
                                let (o, n) = (c.center, c.normal.into_inner());
                                return make([o.x, o.y, o.z], [n.x, n.y, n.z]);
                            }
                            if info.curve == cadrs_kernel::CurveKind::Line {
                                let (s, e) = (info.start, info.end);
                                return make([s.x, s.y, s.z], [e.x - s.x, e.y - s.y, e.z - s.z]);
                            }
                            return Err(
                                "The revolve axis must be a straight or circular edge".into()
                            );
                        }
                    }
                    // Else from its polyline.
                    let edge = part.part.solid.edge(&r.edge).ok_or_else(lost)?;
                    match crate::links::edge_curve(edge).ok_or_else(lost)? {
                        crate::links::Curve3::Line(p, q) => make(p, crate::solid::sub3(q, p)),
                        crate::links::Curve3::Circle { center, normal, .. }
                        | crate::links::Curve3::Arc { center, normal, .. } => make(center, normal),
                        crate::links::Curve3::Ellipse { .. }
                        | crate::links::Curve3::EllipseArc { .. }
                        | crate::links::Curve3::Sampled { .. } => {
                            Err("Only a straight or circular edge can be a revolve axis".into())
                        }
                    }
                }
                AxisRef::Connector(c) => {
                    let f = connector_frame(before, state, c)?;
                    make(f.origin, f.normal())
                }
                AxisRef::Origin(axis) => make([0.0; 3], axis.dir()),
                AxisRef::Face(f) => {
                    let (part, ids) = face_ids(state, f).ok_or_else(lost)?;
                    let body = part.body.ok_or_else(lost)?;
                    let infos = self.kernel.faces(body).map_err(|e| e.to_string())?;
                    let axis = ids
                        .iter()
                        .find_map(|id| infos.iter().find(|i| i.id == *id)?.axis)
                        .ok_or("The revolve axis must be a cylindrical or conical face")?;
                    Ok(axis)
                }
            }
        }

        /// Intersect with targets: each target's overlap with each tool (pieces of their own)
        /// and, with Keep remainder parts, what of it is outside them all. The target's id goes
        /// to its largest remainder piece (else its largest overlap); the other pieces are new
        /// parts. A target the tools don't reach is left as it is with the remainder kept, and
        /// gone without it.
        fn intersect_targets(
            &mut self,
            id: FeatureId,
            b: &BooleanFeature,
            tools: &[PartState],
            state: &Arc<State>,
            next: &mut State,
        ) -> Result<Vec<Placed>, String> {
            let op = id.0;
            let mut placed: Vec<Placed> = Vec::new();
            let release = |this: &mut Self, pieces: &[Placed]| {
                for (_, p) in pieces {
                    this.kernel.release(p.body);
                }
            };
            for target in &b.targets {
                let t = state
                    .part(*target)
                    .ok_or("A selected part no longer exists")?;
                let Some(body) = t.body else {
                    release(self, &placed);
                    return Err(no_body(t));
                };
                // `kind` of the target with `with`: its pieces (none for an empty result).
                let pieces_of = |this: &mut Self,
                                 kind: BoolOp,
                                 with: &[&PartState]|
                 -> Result<Vec<Piece>, String> {
                    let bodies: Vec<BodyId> = with.iter().filter_map(|w| w.body).collect();
                    let mut inputs: Vec<(BodyId, &BodyNames)> = vec![(body, &*t.names)];
                    inputs.extend(with.iter().filter_map(|w| Some((w.body?, &*w.names))));
                    match this.kernel.boolean(kind, body, &bodies) {
                        Ok(r) => this.split_result(r, op, &inputs),
                        Err(cadrs_kernel::KernelError::EmptyResult(_)) => Ok(Vec::new()),
                        Err(e) => Err(format!("Intersect failed: {e}")),
                    }
                };
                let mut inside: Vec<Piece> = Vec::new();
                for tool in tools {
                    match pieces_of(self, BoolOp::Intersect, &[tool]) {
                        Ok(p) => inside.extend(p),
                        Err(e) => {
                            for p in inside {
                                self.kernel.release(p.body);
                            }
                            release(self, &placed);
                            return Err(e);
                        }
                    }
                }
                let mut outside: Vec<Piece> = Vec::new();
                if b.keep_remainder {
                    let all: Vec<&PartState> = tools.iter().collect();
                    match pieces_of(self, BoolOp::Subtract, &all) {
                        Ok(p) => outside = p,
                        Err(e) => {
                            for p in inside {
                                self.kernel.release(p.body);
                            }
                            release(self, &placed);
                            return Err(e);
                        }
                    }
                }
                if inside.is_empty() && outside.is_empty() {
                    next.parts.retain(|p| p.part.id != *target);
                    continue;
                }
                inside.sort_by(|x, y| y.volume.total_cmp(&x.volume));
                outside.sort_by(|x, y| y.volume.total_cmp(&x.volume));
                // The target's own piece first: its largest remainder, else its largest overlap.
                let (own, rest): (Vec<Piece>, Vec<Piece>) = if outside.is_empty() {
                    let mut it = inside.into_iter();
                    (it.next().into_iter().collect(), it.collect())
                } else {
                    let mut it = outside.into_iter();
                    let own: Vec<Piece> = it.next().into_iter().collect();
                    (own, it.chain(inside).collect())
                };
                for p in own {
                    placed.push((*target, p));
                }
                for p in rest {
                    let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                    placed.push((Self::new_id(id, next, &taken), p));
                }
            }
            if placed.is_empty() {
                return Err("Intersect: the tools don't reach the targets".into());
            }
            if !b.keep_tools {
                next.parts.retain(|p| !b.tools.contains(&p.part.id));
            }
            Ok(placed)
        }

        /// The Boolean feature (PS5.5).
        pub(super) fn boolean(
            &mut self,
            id: FeatureId,
            b: &BooleanFeature,
            state: &Arc<State>,
        ) -> Result<Output, String> {
            if let Some(p) = b.problem() {
                return Err(p.into());
            }
            let lost = |p: &PartId| state.part(*p).is_none();
            if b.tools.iter().chain(&b.targets).any(lost) {
                return Err("A selected part no longer exists".into());
            }
            let op = id.0;
            let mut next = (**state).clone();
            let tools: Vec<PartState> = b
                .tools
                .iter()
                .filter_map(|p| state.part(*p).cloned())
                .collect();
            let mut nothing_to_union = false;
            let placed = match b.op {
                BooleanKind::Intersect if !b.targets.is_empty() => {
                    self.intersect_targets(id, b, &tools, state, &mut next)?
                }
                BooleanKind::Union | BooleanKind::Intersect => {
                    let kind = if b.op == BooleanKind::Union {
                        BoolOp::Union
                    } else {
                        BoolOp::Intersect
                    };
                    let first = &tools[0];
                    let rest: Vec<BodyId> = tools[1..].iter().filter_map(|t| t.body).collect();
                    let inputs: Vec<(BodyId, &BodyNames)> = tools
                        .iter()
                        .filter_map(|t| Some((t.body?, &*t.names)))
                        .collect();
                    let r = self
                        .kernel
                        .boolean(kind, first.body.ok_or_else(|| no_body(first))?, &rest)
                        .map_err(|e| format!("{} failed: {e}", b.op.label()))?;
                    let mut pieces = self.split_result(r, op, &inputs)?;
                    if pieces.is_empty() {
                        return Err(format!("{}: nothing is left", b.op.label()));
                    }
                    pieces.sort_by(|x, y| y.volume.total_cmp(&x.volume));
                    // Each piece takes the identity of the first tool it is made of (a union of
                    // parts that don't touch leaves them as they were, as Onshape does); the
                    // tools that went into another part's piece are gone.
                    let mut placed: Vec<Placed> = Vec::new();
                    let mut merged = false;
                    for piece in pieces {
                        let owners: Vec<PartId> = tools
                            .iter()
                            .filter(|t| t.body.is_some_and(|b| piece.from.contains(&b)))
                            .map(|t| t.part.id)
                            .collect();
                        merged |= owners.len() > 1;
                        let taken: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                        let pid = owners
                            .iter()
                            .copied()
                            .find(|p| !taken.contains(p))
                            .unwrap_or_else(|| Self::new_id(id, &next, &taken));
                        placed.push((pid, piece));
                    }
                    if !b.keep_tools {
                        let kept: Vec<PartId> = placed.iter().map(|(p, _)| *p).collect();
                        next.parts
                            .retain(|p| !b.tools.contains(&p.part.id) || kept.contains(&p.part.id));
                    }
                    if b.op == BooleanKind::Union && !merged && tools.len() > 1 {
                        nothing_to_union = true;
                    }
                    placed
                }
                BooleanKind::Subtract => {
                    let mut tool_refs: Vec<(BodyId, BodyNames)> = tools
                        .iter()
                        .filter_map(|t| Some((t.body?, (*t.names).clone())))
                        .collect();
                    // P3.10 (PS5.5): the offset tools cut instead (their faces keep the tools'
                    // names).
                    let mut offset_bodies: Vec<BodyId> = Vec::new();
                    if let Some(o) = &b.offset {
                        let mut grown = Vec::new();
                        for (t, (body, names)) in tools.iter().zip(&tool_refs) {
                            let faces: Vec<(cadrs_kernel::FaceId, f64)> = if o.all {
                                Vec::new()
                            } else {
                                o.faces
                                    .iter()
                                    .filter_map(|f| face_ids(state, f))
                                    .filter(|(p, _)| p.part.id == t.part.id)
                                    .flat_map(|(_, ids)| ids.into_iter().map(|i| (i, o.signed())))
                                    .collect()
                            };
                            if !o.all && faces.is_empty() {
                                continue;
                            }
                            let spec = cadrs_kernel::OffsetSpec {
                                distance: if o.all { o.signed() } else { 0.0 },
                                faces,
                                sharp: true,
                            };
                            let made = self.kernel.offset(*body, &spec).and_then(|r| {
                                let nb = r.bodies[0];
                                Ok((
                                    nb,
                                    naming::name_body(
                                        &self.kernel,
                                        nb,
                                        op,
                                        &r.history,
                                        &[(*body, names)],
                                    )?,
                                ))
                            });
                            match made {
                                Ok(x) => {
                                    offset_bodies.push(x.0);
                                    grown.push(x);
                                }
                                Err(e) => {
                                    for b in offset_bodies {
                                        self.kernel.release(b);
                                    }
                                    return Err(format!("Subtract failed: the offset: {e}"));
                                }
                            }
                        }
                        if !o.all {
                            // Tools with no picked face cut as they are.
                            for (t, r) in tools.iter().zip(tool_refs.iter()) {
                                let picked = o
                                    .faces
                                    .iter()
                                    .filter_map(|f| face_ids(state, f))
                                    .any(|(p, _)| p.part.id == t.part.id);
                                if !picked {
                                    grown.push(r.clone());
                                }
                            }
                        }
                        tool_refs = grown;
                    }
                    let refs: Vec<&(BodyId, BodyNames)> = tool_refs.iter().collect();
                    let mut placed = Vec::new();
                    for target in &b.targets {
                        match self.cut(id, *target, BoolOp::Subtract, &refs, &mut next) {
                            Ok(p) => placed.extend(p),
                            Err(e) => {
                                for b in &offset_bodies {
                                    self.kernel.release(*b);
                                }
                                return Err(e);
                            }
                        }
                    }
                    for b in &offset_bodies {
                        self.kernel.release(*b);
                    }
                    if !b.keep_tools {
                        next.parts.retain(|p| !b.tools.contains(&p.part.id));
                    }
                    placed
                }
            };
            let geoms = state.geoms.clone();
            self.finish(id, placed, next, op, geoms, PartKind::Solid)
                .map(|mut o| {
                    if nothing_to_union {
                        o.warning = Some("The parts don't touch: nothing was joined".into());
                    }
                    o
                })
        }
    }

    /// The part a face reference is on and the face's kernel ids (by its current name).
    fn face_ids<'a>(
        state: &'a State,
        f: &crate::document::FaceRef,
    ) -> Option<(&'a PartState, Vec<cadrs_kernel::FaceId>)> {
        let candidates: Vec<&PartState> = state
            .part(f.part)
            .into_iter()
            .chain(state.parts.iter().filter(|p| p.part.id != f.part))
            .collect();
        // By name on any part first (a face can move to another part: the funnel's loft faces
        // when the loft goes from Add to New, PS21.11), then where the face was.
        for by_name in [true, false] {
            for part in &candidates {
                let solid = &part.part.solid;
                let Ok((i, how)) = solid.resolve_face(&f.face, None, Some(f.seed)) else {
                    continue;
                };
                if by_name && how == cadrs_kernel::naming::Match::Geometric {
                    continue;
                }
                // A board component's face (a mesh, no kernel faces): found, with nothing the
                // kernel can change (the feature leaves it alone, `Rebuilder::body_or_skip`).
                if by_name && part.body.is_none() {
                    return Some((part, Vec::new()));
                }
                let name = solid.faces[i].name;
                let ids = part.names.faces_named(&name);
                if !ids.is_empty() {
                    return Some((part, ids));
                }
            }
        }
        None
    }

    /// A planar face's frame (u × v is its outward normal).
    fn face_frame(
        part: &PartState,
        f: &crate::document::FaceRef,
    ) -> Option<cadrs_sketch::PlaneFrame> {
        let solid = &part.part.solid;
        let (i, _) = solid.resolve_face(&f.face, None, Some(f.seed)).ok()?;
        let pl = solid.faces[i].plane?;
        // Out of the material, as Onshape extrudes a face: a cut's faces carry the frame of the
        // tool that made them (a pocket's wall faces into the part), so it is checked against
        // the mesh.
        Some(match solid.face_normal(i) {
            Some(n)
                if {
                    let m = pl.normal();
                    n[0] * m[0] + n[1] * m[1] + n[2] * m[2]
                } < 0.0 =>
            {
                cadrs_sketch::PlaneFrame {
                    origin: pl.origin,
                    u: pl.u,
                    v: [-pl.v[0], -pl.v[1], -pl.v[2]],
                }
            }
            _ => pl,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Profiles

/// The regions (and, for surface and thin extrudes of whole sketches, the curve chains) an
/// extrude refers to, grouped by sketch with the sketch's plane, and how many of its regions
/// could not be found (their sketch is gone, has no plane, or the region is gone).
pub fn extrude_groups(features: &[Feature], e: &ExtrudeFeature) -> (Vec<ProfileGroup>, usize) {
    sweep_groups_of(features, &e.regions, &e.sketches, &e.curves, e.body)
}

/// False when a loft profile's regions (or its whole sketch) make more than one closed contour
/// (PS20.5: the Loft dialog shows it red). Faces and points are one section each.
pub fn loft_profile_is_one_contour(features: &[Feature], p: &crate::advanced::LoftProfile) -> bool {
    use crate::advanced::LoftProfile;
    let groups = match p {
        LoftProfile::Regions { regions, .. } => {
            sweep_groups(features, regions, &[], BodyType::Solid).0
        }
        LoftProfile::Sketch(s) => sweep_groups(features, &[], &[*s], BodyType::Solid).0,
        _ => return true,
    };
    groups
        .first()
        .is_none_or(|g| cadrs_kernel::loft::section_loop(&crate::brep::profile(g)).is_ok())
}

/// [`extrude_groups`] for any feature that takes sketch regions and whole sketches (an extrude
/// or a revolve).
pub fn sweep_groups(
    features: &[Feature],
    regions: &[RegionRef],
    sketches: &[FeatureId],
    body: BodyType,
) -> (Vec<ProfileGroup>, usize) {
    sweep_groups_of(features, regions, sketches, &[], body)
}

/// [`sweep_groups`] with sketch curves picked one by one (a surface's or thin wall's): a sketch
/// with curves among them gives the chains of only those.
pub fn sweep_groups_of(
    features: &[Feature],
    regions: &[RegionRef],
    sketches: &[FeatureId],
    curves: &[(FeatureId, CurveId)],
    body: BodyType,
) -> (Vec<ProfileGroup>, usize) {
    struct E<'a> {
        regions: &'a [RegionRef],
        sketches: &'a [FeatureId],
        body: BodyType,
    }
    let e = E {
        regions,
        sketches,
        body,
    };
    let mut out: Vec<(FeatureId, ProfileGroup)> = Vec::new();
    let mut missing = 0;
    let group = |out: &mut Vec<(FeatureId, ProfileGroup)>, sketch: FeatureId, frame| -> usize {
        match out.iter().position(|(id, _)| *id == sketch) {
            Some(i) => i,
            None => {
                out.push((sketch, ProfileGroup::new(frame, Vec::new())));
                out.len() - 1
            }
        }
    };
    for r in e.regions {
        let Some(sk) = features
            .iter()
            .find(|f| f.id == r.sketch)
            .and_then(|f| f.sketch())
        else {
            missing += 1;
            continue;
        };
        let (Some(plane), Some(region)) = (sk.plane, r.resolve(&sk.geometry)) else {
            missing += 1;
            continue;
        };
        let i = group(&mut out, r.sketch, plane.frame());
        let region = crate::brep::join_runs(&region, &curve_stops(&sk.geometry));
        out[i].1.regions.push((r.key(), region));
    }
    for &s in e.sketches {
        let Some(sk) = features.iter().find(|f| f.id == s).and_then(|f| f.sketch()) else {
            missing += 1;
            continue;
        };
        let Some(plane) = sk.plane else {
            missing += 1;
            continue;
        };
        let i = group(&mut out, s, plane.frame());
        if e.body == BodyType::Solid {
            let stops = curve_stops(&sk.geometry);
            for r in whole_sketch_regions(&sk.geometry) {
                let key = RegionRef::new(s, &r).key();
                if !out[i].1.regions.iter().any(|(k, _)| *k == key) {
                    out[i]
                        .1
                        .regions
                        .push((key, crate::brep::join_runs(&r, &stops)));
                }
            }
        } else if curves.iter().any(|(k, _)| *k == s) {
            // Only the picked curves, chained among themselves.
            let mut g = sk.geometry.clone();
            for (id, c) in g.curves.iter_mut() {
                if !curves.contains(&(s, id)) {
                    c.construction = true;
                }
            }
            out[i].1.chains.extend(sketch_chains(s, &g));
        } else {
            out[i].1.chains.extend(sketch_chains(s, &sk.geometry));
        }
        if out[i].1.regions.is_empty() && out[i].1.chains.is_empty() {
            out.remove(i);
            missing += 1;
        }
    }
    (out.into_iter().map(|(_, g)| g).collect(), missing)
}

/// Where the sketch's own curves end (not its construction curves, not a face's imprinted
/// edges): the points its edges are split at ([`crate::brep::join_runs`]).
fn curve_stops(g: &Sketch) -> Vec<Vec2> {
    g.curves
        .iter()
        .filter(|(_, c)| !c.construction)
        .filter_map(|(id, _)| g.curve_ends(id))
        .flat_map(|(a, b)| [g.pos(a), g.pos(b)])
        .collect()
}

/// The regions a whole sketch extrudes (PS1.1): its outer boundaries less the loops inside them.
/// A region is kept when no other region's outer boundary encloses it, as Onshape's
/// `qSketchRegion(sketch, true)`: a disc inside a plate is its hole, and so is a boss inside
/// that hole (pick it to extrude it too).
pub fn whole_sketch_regions(g: &Sketch) -> Vec<Region> {
    // The sketch's own curves: a face's imprinted edges (S21) don't split a whole sketch (P3.4:
    // the Reducer Coupling's second flange, drawn on the revolve's end face, is one region with
    // its bore and holes left out, not split along the face's rim).
    let own;
    let g = if g.imprint.is_empty() {
        g
    } else {
        let mut c = g.clone();
        c.imprint.clear();
        own = c;
        &own
    };
    let all = cadrs_sketch::region::regions_shared(g);
    let inside = |poly: &[Vec2], p: Vec2| -> bool {
        let mut c = false;
        let n = poly.len();
        for i in 0..n {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                c = !c;
            }
        }
        c
    };
    let seeds: Vec<Vec2> = all.iter().map(crate::document::interior_point).collect();
    all.iter()
        .enumerate()
        .filter(|(i, _)| {
            let depth = all
                .iter()
                .enumerate()
                .filter(|(j, other)| j != i && inside(&other.outer, seeds[*i]))
                .count();
            depth == 0
        })
        .map(|(_, r)| r.clone())
        .collect()
}

/// A sketch's (non-construction) curves joined end to end into chains: closed ones (whole
/// circles and ellipses, and lines and arcs that come back to their start) and open ones.
pub fn sketch_chains(sketch: FeatureId, g: &Sketch) -> Vec<ChainGeom> {
    use cadrs_sketch::geom::ArcGeom;
    use slotmap::Key;
    let tau = std::f64::consts::TAU;
    let key = |c: CurveId| {
        let mut bytes = sketch.0.as_bytes().to_vec();
        bytes.extend_from_slice(&c.data().as_ffi().to_le_bytes());
        cadrs_kernel::naming::stable_hash(&bytes)
    };
    let mut out = Vec::new();
    // Ends of the lines and arcs, to chain them.
    let mut open: Vec<(CurveId, cadrs_sketch::PointId, cadrs_sketch::PointId)> = Vec::new();
    for (id, c) in &g.curves {
        if c.construction {
            continue;
        }
        match c.kind {
            CurveKind::Circle { center, radius } => out.push(ChainGeom {
                source: key(id),
                pieces: vec![(
                    Piece::Arc(ArcGeom {
                        center: g.pos(center),
                        radius,
                        start_angle: 0.0,
                        sweep: tau,
                    }),
                    id,
                )],
                closed: true,
            }),
            CurveKind::Ellipse { .. } | CurveKind::EllipseOffset { .. } => {
                if let Some(e) = g.ellipse_geom(id) {
                    out.push(ChainGeom {
                        source: key(id),
                        pieces: vec![(
                            Piece::Ellipse {
                                g: e,
                                t0: 0.0,
                                sweep: tau,
                            },
                            id,
                        )],
                        closed: true,
                    });
                }
            }
            CurveKind::Line { a, b } | CurveKind::Bezier { a, b, .. } => open.push((id, a, b)),
            CurveKind::Arc { start, end, .. } | CurveKind::EllipseArc { start, end, .. } => {
                open.push((id, start, end))
            }
            CurveKind::Spline { start, end } if start == end => {
                let pieces: Vec<(Piece, CurveId)> = g
                    .spline_spans(id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|b| (Piece::Bezier(BezierGeom::new(b)), id))
                    .collect();
                if !pieces.is_empty() {
                    out.push(ChainGeom {
                        source: key(id),
                        pieces,
                        closed: true,
                    });
                }
            }
            CurveKind::Spline { start, end } => open.push((id, start, end)),
        }
    }
    let piece = |id: CurveId, forward: bool| -> Option<Vec<Piece>> {
        let p = match g.curves.get(id)?.kind {
            CurveKind::Line { a, b } => vec![Piece::Line(g.pos(a), g.pos(b))],
            CurveKind::Arc { .. } => vec![Piece::Arc(g.arc_geom(id)?)],
            CurveKind::EllipseArc { .. } => {
                let e = g.ellipse_arc_geom(id)?;
                vec![Piece::Ellipse {
                    g: e.e,
                    t0: e.t0,
                    sweep: e.sweep,
                }]
            }
            CurveKind::Spline { .. } => g
                .spline_spans(id)?
                .into_iter()
                .map(|b| Piece::Bezier(BezierGeom::new(b)))
                .collect(),
            CurveKind::Bezier { .. } => vec![Piece::Bezier(g.bezier_geom(id)?)],
            _ => return None,
        };
        Some(if forward {
            p
        } else {
            p.iter().rev().map(Piece::reversed).collect()
        })
    };
    while let Some((first, a, b)) = open.pop() {
        let mut ids = vec![(first, true)];
        let (start, mut end) = (a, b);
        // Extend forward from the end, then see if it closed.
        while let Some(i) = open.iter().position(|(_, x, y)| *x == end || *y == end) {
            let (id, x, y) = open.swap_remove(i);
            if x == end {
                ids.push((id, true));
                end = y;
            } else {
                ids.push((id, false));
                end = x;
            }
            if end == start {
                break;
            }
        }
        let closed = end == start && ids.len() > 1;
        let mut start = start;
        if !closed {
            // Extend backward from the start too.
            while let Some(i) = open.iter().position(|(_, x, y)| *x == start || *y == start) {
                let (id, x, y) = open.swap_remove(i);
                if y == start {
                    ids.insert(0, (id, true));
                    start = x;
                } else {
                    ids.insert(0, (id, false));
                    start = y;
                }
            }
        }
        let pieces: Vec<(Piece, CurveId)> = ids
            .iter()
            .flat_map(|(id, fwd)| {
                piece(*id, *fwd)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| (p, *id))
            })
            .collect();
        if !pieces.is_empty() {
            out.push(ChainGeom {
                source: key(ids[0].0),
                pieces,
                closed,
            });
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The worker thread

enum Job {
    Rebuild {
        features: Arc<[Feature]>,
        /// Which request it is ([`Pending::ticket`]).
        ticket: u64,
        reply: mpsc::Sender<Arc<Build>>,
        cancelled: Arc<AtomicBool>,
        /// The app's rebuild of a Part Studio: restored from and saved to the session
        /// snapshots ([`session`]); not a rebuild of part of a list (a lost-face check).
        persist: bool,
    },
    Export {
        features: Vec<Feature>,
        request: StepRequest,
        reply: mpsc::Sender<Result<Vec<StepFile>, String>>,
    },
    /// P3B.9: work on the kernel session (interference, assembly export), see [`run_on_worker`].
    Run(Box<dyn FnOnce(&mut Rebuilder) + Send>),
    /// A [`task::Task`] for the kernel process: its name and encoded parameters, and what to do
    /// with its encoded output (`None`: it failed).
    Task {
        name: &'static str,
        input: Vec<u8>,
        done: Box<dyn FnOnce(Option<Vec<u8>>) + Send>,
    },
    Project {
        features: Vec<Feature>,
        request: Box<crate::views::ViewRequest>,
        reply: mpsc::Sender<Result<Arc<crate::views::ViewGeometry>, String>>,
        cancelled: Arc<AtomicBool>,
    },
    /// A drawing view of an assembly (P3C.5).
    ProjectAssembly {
        state: Box<crate::drawing_assembly::AssemblyState>,
        request: Box<crate::views::ViewRequest>,
        reply: mpsc::Sender<Result<Arc<crate::views::ViewGeometry>, String>>,
        cancelled: Arc<AtomicBool>,
    },
}

fn worker() -> &'static Mutex<mpsc::Sender<Job>> {
    static WORKER: OnceLock<Mutex<mpsc::Sender<Job>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        // A page has one thread: the jobs run on it as they are sent ([`inline`]).
        #[cfg(target_arch = "wasm32")]
        inline::start(rx);
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::Builder::new()
            .name("cadrs-rebuild".into())
            // With the kernel in its own process, this thread hands the jobs to it.
            .spawn(move || {
                if process::enabled() {
                    process::run_remote(rx)
                } else {
                    run(rx)
                }
            })
            .expect("failed to start the rebuild thread");
        Mutex::new(tx)
    })
}

/// Queues `job` for the kernel (`false`: the worker is gone).
fn submit(job: Job) -> bool {
    let sent = worker()
        .lock()
        .map(|tx| tx.send(job).is_ok())
        .unwrap_or(false);
    #[cfg(target_arch = "wasm32")]
    inline::drain(true);
    sent
}

// A page runs the jobs [`inline`]; the kernel process's loop is still built there, unused.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn run(rx: mpsc::Receiver<Job>) {
    REPORTS_PROGRESS.with(|r| r.set(true));
    let mut rebuilder = Rebuilder::new();
    // The snapshot of the last app rebuild, written once the thread has been idle a while.
    #[cfg(feature = "brep")]
    let mut pending_save: Option<session::PendingSave> = None;
    #[cfg(not(feature = "brep"))]
    let mut pending_save = ();
    loop {
        #[cfg(feature = "brep")]
        let job = match rx.recv_timeout(session::save_after()) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(save) = pending_save.take() {
                    let _ = catch_unwind(AssertUnwindSafe(|| rebuilder.save_snapshot(save)));
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        #[cfg(not(feature = "brep"))]
        let Ok(job) = rx.recv() else { break };
        run_job(&mut rebuilder, job, &mut pending_save, &mut None);
    }
}

/// The kernel in a page: no thread to run on, so the page's own runs the jobs. [`submit`] runs
/// them as they are sent, and [`tick`] at the start of each frame, but a rebuild only for a
/// slice of the frame ([`SLICE`]): it stops once past it (after a feature at least), shows its
/// parts as far as it got ([`Pending::partial`]) and goes on in the next frame from the cache,
/// so a document opens at once and its parts come in as they are built. A wait for a result
/// with no limit ([`build`], [`PendingJob::wait`]) runs everything to the end. A job that
/// queues another (a task that rebuilds) leaves it for the drain already running. The session
/// snapshots are not written (they only spare rebuilds in later runs).
#[cfg(target_arch = "wasm32")]
mod inline {
    use std::cell::{Cell, RefCell};
    use std::sync::mpsc;
    use std::time::Duration;

    use web_time::Instant;

    use super::{Job, Rebuilder};

    /// How much of a frame the kernel may have: its rebuilds stop for the frame once past it.
    pub(super) const SLICE: Duration = Duration::from_millis(30);

    thread_local! {
        static QUEUE: RefCell<Option<mpsc::Receiver<Job>>> = const { RefCell::new(None) };
        static REBUILDER: RefCell<Option<Rebuilder>> = const { RefCell::new(None) };
        static DRAINING: Cell<bool> = const { Cell::new(false) };
        /// A rebuild that ran out of its slice: it goes on before the jobs queued after it.
        static RESUME: RefCell<Option<Job>> = const { RefCell::new(None) };
        /// When this frame's slice ends ([`super::tick`] starts one).
        static SLICE_END: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub(super) fn start(rx: mpsc::Receiver<Job>) {
        QUEUE.with(|q| *q.borrow_mut() = Some(rx));
    }

    /// Starts a frame's slice.
    pub(super) fn new_slice() {
        SLICE_END.with(|e| e.set(Some(Instant::now() + SLICE)));
    }

    /// Runs the queued jobs: rebuilds within the frame's slice (`sliced`), or all to the end.
    pub(super) fn drain(sliced: bool) {
        if DRAINING.with(|d| d.replace(true)) {
            return;
        }
        super::REPORTS_PROGRESS.with(|r| r.set(true));
        let mut rebuilder = REBUILDER
            .with(|r| r.borrow_mut().take())
            .unwrap_or_else(Rebuilder::new);
        #[cfg(feature = "brep")]
        let mut pending_save = None;
        #[cfg(not(feature = "brep"))]
        let mut pending_save = ();
        // (No frame started one yet: a slice from now.)
        let end = SLICE_END.with(|e| *e.get().get_or_insert_with(|| Instant::now() + SLICE));
        loop {
            let Some(job) = RESUME
                .with(|r| r.borrow_mut().take())
                .or_else(|| QUEUE.with(|q| q.borrow().as_ref().and_then(|rx| rx.try_recv().ok())))
            else {
                break;
            };
            // The frame's slice spent: a rebuild waits for the next (the jobs after it too).
            if sliced && matches!(job, Job::Rebuild { .. }) && Instant::now() >= end {
                RESUME.with(|r| *r.borrow_mut() = Some(job));
                break;
            }
            rebuilder.deadline = sliced.then_some(end);
            let mut resume = None;
            super::run_job(&mut rebuilder, job, &mut pending_save, &mut resume);
            rebuilder.deadline = None;
            if resume.is_some() {
                RESUME.with(|r| *r.borrow_mut() = resume);
                break;
            }
        }
        REBUILDER.with(|r| *r.borrow_mut() = Some(rebuilder));
        DRAINING.with(|d| d.set(false));
    }
}

/// The start of a frame: a page ([`inline`]) gives the kernel a slice of it, to go on with the
/// rebuilds under way. Elsewhere the kernel has a thread (or a process) of its own: nothing.
pub fn tick() {
    #[cfg(target_arch = "wasm32")]
    {
        inline::new_slice();
        inline::drain(true);
    }
}

/// A page: runs every job queued, to the end, for a caller that waits with no limit.
fn finish_inline() {
    #[cfg(target_arch = "wasm32")]
    inline::drain(false);
}

#[cfg(feature = "brep")]
type PendingSave = Option<session::PendingSave>;
#[cfg(not(feature = "brep"))]
type PendingSave = ();

/// Runs one job on the kernel session, starting a fresh session after a panic. A rebuild that
/// stopped at the session's [`Rebuilder::deadline`] (a page's slice) is left in `resume`, to go
/// on later; it replies only when it is done.
fn run_job(
    rebuilder: &mut Rebuilder,
    job: Job,
    pending_save: &mut PendingSave,
    resume: &mut Option<Job>,
) {
    #[cfg(not(feature = "brep"))]
    let _ = pending_save;
    match job {
        Job::Rebuild {
            features,
            ticket,
            reply,
            cancelled,
            persist,
        } => {
            if cancelled.load(Ordering::Relaxed) {
                let _ = reply.send(Arc::new(Build {
                    stopped: true,
                    ..Build::default()
                }));
                return;
            }
            // (A page's rebuild going on in another slice keeps the parts it has shown.)
            if PROGRESS_TICKET.load(Ordering::Relaxed) != ticket {
                start_progress(ticket);
            }
            // (Restored from the session snapshot once the rebuild has the final key.)
            #[cfg(feature = "brep")]
            {
                rebuilder.restore_first = persist;
            }
            #[cfg(not(feature = "brep"))]
            let _ = persist;
            rebuilder.stop = Some(cancelled.clone());
            let result = catch_unwind(AssertUnwindSafe(|| rebuilder.rebuild(&features)));
            rebuilder.stop = None;
            // Out of time, not asked to stop: the rest in a later slice, from the cache.
            if rebuilder.deadline.is_some()
                && !cancelled.load(Ordering::Relaxed)
                && result.as_ref().is_ok_and(|b| b.stopped)
            {
                *resume = Some(Job::Rebuild {
                    features,
                    ticket,
                    reply,
                    cancelled,
                    persist: false,
                });
                return;
            }
            let build = match result {
                Ok(b) => b,
                Err(_) => {
                    // The session may be inconsistent after a panic: start a fresh one.
                    *rebuilder = Rebuilder::new();
                    Build::failed(&features, "Internal error while rebuilding")
                }
            };
            #[cfg(feature = "brep")]
            if persist && build.computed > 0 && !build.stopped {
                *pending_save = rebuilder.plan_save(&features);
            }
            clear_partial();
            let _ = reply.send(Arc::new(build));
        }
        Job::Export {
            features,
            request,
            reply,
        } => {
            let result = catch_unwind(AssertUnwindSafe(|| {
                rebuilder.export_step(&features, &request)
            }));
            let files = result.unwrap_or_else(|_| {
                *rebuilder = Rebuilder::new();
                Err("Internal error while exporting".into())
            });
            let _ = reply.send(files);
        }
        Job::Run(f) => {
            if catch_unwind(AssertUnwindSafe(|| f(rebuilder))).is_err() {
                *rebuilder = Rebuilder::new();
            }
        }
        Job::Task { name, input, done } => {
            match catch_unwind(AssertUnwindSafe(|| {
                task::run_named(name, &input, rebuilder)
            })) {
                Ok(out) => done(out.ok()),
                Err(_) => {
                    *rebuilder = Rebuilder::new();
                    done(None);
                }
            }
        }
        Job::Project {
            features,
            request,
            reply,
            cancelled,
        } => {
            // Nobody waits for it any more (the view was deleted or changed again).
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let result = catch_unwind(AssertUnwindSafe(|| {
                rebuilder.project_view(&features, &request)
            }));
            let view = result.unwrap_or_else(|_| {
                *rebuilder = Rebuilder::new();
                Err("Internal error while projecting the view".into())
            });
            let _ = reply.send(view.map(Arc::new));
        }
        Job::ProjectAssembly {
            state,
            request,
            reply,
            cancelled,
        } => {
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let result = catch_unwind(AssertUnwindSafe(|| {
                rebuilder.project_assembly(&state, &request)
            }));
            let view = result.unwrap_or_else(|_| {
                *rebuilder = Rebuilder::new();
                Err("Internal error while projecting the assembly".into())
            });
            let _ = reply.send(view.map(Arc::new));
        }
    }
}

/// How many results of rebuilds and jobs ([`Pending`], [`PendingJob`]) are still to come: while
/// any is, the app keeps drawing frames, so it sees the result as soon as it's there instead of
/// at the next input (#298: the app sleeps while idle).
static AWAITED: AtomicUsize = AtomicUsize::new(0);

/// The number of results still to come ([`AWAITED`]).
pub fn awaited() -> usize {
    AWAITED.load(Ordering::Relaxed)
}

/// A result still to come, counted in [`AWAITED`] until it arrives or its handle is dropped.
struct Awaited(AtomicBool);

impl Awaited {
    fn new() -> Self {
        AWAITED.fetch_add(1, Ordering::Relaxed);
        Awaited(AtomicBool::new(true))
    }

    /// The result arrived: no longer counted.
    fn arrived(&self) {
        if self.0.swap(false, Ordering::Relaxed) {
            AWAITED.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Awaited {
    fn drop(&mut self) {
        self.arrived();
    }
}

/// Work queued on the kernel thread (P3B.9, [`run_on_worker`]).
pub struct PendingJob<T> {
    rx: Mutex<mpsc::Receiver<T>>,
    awaited: Awaited,
}

impl<T> PendingJob<T> {
    /// A job whose result comes on `rx`.
    pub(crate) fn new(rx: mpsc::Receiver<T>) -> Self {
        PendingJob {
            rx: Mutex::new(rx),
            awaited: Awaited::new(),
        }
    }

    /// The result, once it is done (`Some(None)`: the job failed or the worker stopped).
    pub fn poll(&self) -> Option<Option<T>> {
        let got = match self.rx.lock().ok()?.try_recv() {
            Ok(r) => Some(Some(r)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
        };
        if got.is_some() {
            self.awaited.arrived();
        }
        got
    }

    /// Waits for the result (`None`: the job failed or the worker stopped).
    pub fn wait(self) -> Option<T> {
        let rx = self.rx.into_inner().ok()?;
        // A page runs it now, with the jobs before it ([`inline`]).
        if cfg!(target_arch = "wasm32") {
            finish_inline();
            return rx.try_recv().ok();
        }
        rx.recv().ok()
    }
}

/// Runs `f` on the kernel thread, with the rebuild session (its cached parts and kernel bodies),
/// after the jobs queued before it (P3B.9: Check interference, assembly export).
pub fn run_on_worker<T: Send + 'static>(
    f: impl FnOnce(&mut Rebuilder) -> T + Send + 'static,
) -> PendingJob<T> {
    let (reply, rx) = mpsc::channel();
    let job = Job::Run(Box::new(move |r: &mut Rebuilder| {
        let _ = reply.send(f(r));
    }));
    submit(job);
    PendingJob::new(rx)
}

/// Runs `f` on a thread of its own, for work that only needs rebuilds ([`build`]) besides its own
/// (they queue on the worker, wherever the kernel runs).
pub fn run_in_background<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> PendingJob<T> {
    let (reply, rx) = mpsc::channel();
    // A page has no other thread: the work is done by the time this returns.
    #[cfg(target_arch = "wasm32")]
    let _ = reply.send(f());
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || {
        let _ = reply.send(f());
    });
    PendingJob::new(rx)
}

/// Works out the stage of feature `id` (an Add's or a Remove's change, [`Rebuilder::stage_of`])
/// on the kernel thread: the feature list's hover shows it.
pub fn request_stage(features: Vec<Feature>, id: FeatureId) -> PendingJob<Option<Stage>> {
    task::run(StageOf {
        features: process::Features::of(features),
        id,
    })
}

/// [`request_stage`] as a [`task::Task`].
#[derive(Serialize, Deserialize)]
pub(crate) struct StageOf {
    features: process::Features,
    id: FeatureId,
}

impl task::Task for StageOf {
    const NAME: &'static str = "stage-of";
    type Output = Option<Stage>;
    fn run(self, r: &mut Rebuilder) -> Option<Stage> {
        r.stage_of(&self.features.into_list(), self.id)
    }
}

/// The part `part` of the Part Studio `features` meshed at the coarser display qualities
/// ([`crate::display::DisplayQuality::COARSER`], in that order), on the kernel thread: what a
/// big scene draws of a part that is small on screen. Empty for a part with no exact geometry
/// (an imported mesh), which has only the mesh it is.
pub fn request_display_levels(
    features: Vec<Feature>,
    part: PartId,
) -> PendingJob<Vec<crate::solid::Solid>> {
    task::run(DisplayLevels {
        features: process::Features::of(features),
        part,
    })
}

/// [`request_display_levels`] as a [`task::Task`].
#[derive(Serialize, Deserialize)]
pub(crate) struct DisplayLevels {
    features: process::Features,
    part: PartId,
}

impl task::Task for DisplayLevels {
    const NAME: &'static str = "display-levels";
    type Output = Vec<crate::solid::Solid>;
    fn run(self, r: &mut Rebuilder) -> Self::Output {
        r.display_levels(&self.features.into_list(), self.part)
    }
}

impl Rebuilder {
    /// See [`request_display_levels`].
    #[cfg(feature = "brep")]
    pub fn display_levels(
        &mut self,
        features: &[Feature],
        part: PartId,
    ) -> Vec<crate::solid::Solid> {
        self.rebuild(features);
        let state = self.last.clone();
        let Some(p) = state.part(part) else {
            return Vec::new();
        };
        let Some(body) = p.body else {
            return Vec::new();
        };
        let op = p.part.features.last().map(|f| f.0);
        let levels: Vec<crate::solid::Solid> = crate::display::DisplayQuality::COARSER
            .into_iter()
            .filter_map(|q| {
                crate::brep::solid_of_at(&self.kernel, body, &p.names, &state.geoms, op, q).ok()
            })
            .collect();
        // All of them or none: they are told apart by their place.
        if levels.len() == crate::display::DisplayQuality::COARSER.len() {
            levels
        } else {
            Vec::new()
        }
    }

    #[cfg(not(feature = "brep"))]
    pub fn display_levels(&mut self, _: &[Feature], _: PartId) -> Vec<crate::solid::Solid> {
        Vec::new()
    }
}

/// The Document menu's Full rebuild: drops everything the rebuild thread has cached (it starts
/// a new kernel session) and no longer restores the session snapshots written so far, so the
/// next rebuild of each Part Studio (and its Derived sources) computes every feature.
pub fn clear_cache() {
    // Peers computing for this machine start afresh too (with its next request).
    #[cfg(not(target_arch = "wasm32"))]
    process::cache_cleared();
    // Later requests queue behind it, so they find the new session.
    let _ = task::run(ClearCache);
}

/// [`clear_cache`] as a [`task::Task`] (the snapshots written are the kernel process's).
#[derive(Serialize, Deserialize)]
pub(crate) struct ClearCache;

impl task::Task for ClearCache {
    const NAME: &'static str = "clear-cache";
    type Output = ();
    fn run(self, r: &mut Rebuilder) {
        #[cfg(feature = "brep")]
        session::forget_written();
        *r = Rebuilder::new();
    }
}

/// Rebuilds `features` (from the cache, mostly) and writes their session snapshot now, instead
/// of once the rebuild thread goes idle: the Onshape importer runs each document in its own
/// process, and a later document's Derived feature restores this one's Part Studio from it.
/// Nothing is written without a snapshot store ([`session::set_store`]).
#[cfg(feature = "brep")]
pub fn save_snapshot_now(features: Vec<Feature>) {
    task::run(SaveSnapshotNow { features }).wait();
}

/// [`save_snapshot_now`] as a [`task::Task`].
#[derive(Serialize, Deserialize)]
pub(crate) struct SaveSnapshotNow {
    features: Vec<Feature>,
}

impl task::Task for SaveSnapshotNow {
    const NAME: &'static str = "save-snapshot-now";
    type Output = ();
    fn run(self, r: &mut Rebuilder) {
        #[cfg(feature = "brep")]
        {
            r.rebuild(&self.features);
            if let Some(save) = r.plan_save(&self.features) {
                r.save_snapshot(save);
            }
        }
        #[cfg(not(feature = "brep"))]
        let _ = (r, self.features);
    }
}

/// P3B.9: kernel bodies of placed parts, for work across Part Studios (an assembly's
/// interference and export). The bodies it returns are the caller's to release.
#[cfg(feature = "brep")]
impl Rebuilder {
    /// A copy of the part `part` of the Part Studio `features` (rebuilt, mostly from the cache)
    /// moved by the rotation `rotation` (rows) and `translation` (mm).
    pub fn placed_body(
        &mut self,
        features: &[Feature],
        part: PartId,
        rotation: [[f64; 3]; 3],
        translation: [f64; 3],
    ) -> Result<BodyId, String> {
        use cadrs_kernel::Kernel;
        self.rebuild(features);
        let state = self.last.clone();
        let p = state
            .part(part)
            .ok_or_else(|| "the part no longer exists".to_string())?;
        // A derived board's component (a mesh): its model's solids, made for this.
        let (body, temp) = match p.body {
            Some(b) => (b, false),
            None => (
                self.component_body(features, &state, part)
                    .map_err(|e| format!("{}: {e}", p.part.name))?,
                true,
            ),
        };
        let r = nalgebra::Matrix3::from_row_slice(&rotation.concat());
        // Exactly: `from_matrix` iterates from the identity, and stays there for a half turn.
        let q = nalgebra::UnitQuaternion::from_rotation_matrix(
            &nalgebra::Rotation3::from_matrix_unchecked(r),
        );
        let iso = nalgebra::Isometry3::from_parts(
            nalgebra::Translation3::new(translation[0], translation[1], translation[2]),
            q,
        );
        let out = self.kernel.transform(body, &iso).map_err(|e| e.to_string());
        if temp {
            self.kernel.release(body);
        }
        out?.bodies
            .first()
            .copied()
            .ok_or_else(|| "moving the part failed".to_string())
    }

    /// [`Rebuilder::placed_body`] with the part's persistent face and edge names (CAM Studio
    /// names the faces and edges a toolpath drives by them). The body's faces and edges are
    /// the part's, moved, so the names index them alike.
    pub fn placed_body_named(
        &mut self,
        features: &[Feature],
        part: PartId,
        rotation: [[f64; 3]; 3],
        translation: [f64; 3],
    ) -> Result<(BodyId, Arc<cadrs_kernel::BodyNames>), String> {
        let body = self.placed_body(features, part, rotation, translation)?;
        let names = self
            .last
            .part(part)
            .map(|p| p.names.clone())
            .unwrap_or_default();
        Ok((body, names))
    }

    /// The kernel, for queries on bodies from [`Rebuilder::placed_body`] (P3H.5: PCB Studio's
    /// Sync reads the board part's faces and edges).
    pub fn kernel(&self) -> &dyn cadrs_kernel::Kernel {
        &self.kernel
    }

    /// The kernel, to make and query temporary bodies (P3E.3a: a section view's caps).
    pub fn kernel_mut(&mut self) -> &mut dyn cadrs_kernel::Kernel {
        &mut self.kernel
    }

    /// The volume (mm³) two bodies share: their boolean Intersect's (0 when they don't meet).
    pub fn common_volume(&mut self, a: BodyId, b: BodyId) -> Result<f64, String> {
        use cadrs_kernel::Kernel;
        // Bodies that don't meet (or only touch) give no solid: an error, which is no volume.
        let Ok(out) = self
            .kernel
            .boolean(cadrs_kernel::BoolOp::Intersect, a, &[b])
        else {
            return Ok(0.0);
        };
        let mut v = 0.0;
        for body in &out.bodies {
            v += self
                .kernel
                .mass_properties(*body)
                .map(|m| m.volume)
                .unwrap_or(0.0);
            self.kernel.release(*body);
        }
        Ok(v)
    }

    /// [`Self::common_volume`] and the shared volume's triangles (to draw it).
    pub fn common_volume_mesh(
        &mut self,
        a: BodyId,
        b: BodyId,
    ) -> Result<(f64, Vec<Triangle32>), String> {
        use cadrs_kernel::Kernel;
        let Ok(out) = self
            .kernel
            .boolean(cadrs_kernel::BoolOp::Intersect, a, &[b])
        else {
            return Ok((0.0, Vec::new()));
        };
        let mut v = 0.0;
        let mut tris = Vec::new();
        for body in &out.bodies {
            v += self
                .kernel
                .mass_properties(*body)
                .map(|m| m.volume)
                .unwrap_or(0.0);
            if let Ok(m) = self.kernel.tessellate(
                *body,
                cadrs_kernel::Tessellation {
                    deflection: 0.05,
                    angle: std::f64::consts::PI / 36.0,
                },
            ) {
                let p = |i: u32| {
                    let q = m.positions[i as usize];
                    [q.x as f32, q.y as f32, q.z as f32]
                };
                tris.extend(m.indices.iter().map(|t| [p(t[0]), p(t[1]), p(t[2])]));
            }
            self.kernel.release(*body);
        }
        Ok((v, tris))
    }

    /// Bounding box (min, max) of a body.
    pub fn body_box(&self, body: BodyId) -> Option<([f64; 3], [f64; 3])> {
        use cadrs_kernel::Kernel;
        let b = self.kernel.bounding_box(body).ok()?;
        Some(([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]))
    }

    /// STEP text of `bodies` with their products named `names`.
    pub fn step_of(&mut self, bodies: &[BodyId], names: &[&str]) -> Result<Vec<u8>, String> {
        use cadrs_kernel::Kernel;
        let bytes = self.kernel.export_step(bodies).map_err(|e| e.to_string())?;
        Ok(crate::export::name_products(&String::from_utf8_lossy(&bytes), names).into_bytes())
    }

    /// Releases a body `placed_body` made.
    pub fn release_body(&mut self, body: BodyId) {
        self.release(body);
    }
}

/// A rebuild in progress on the worker thread. Dropping it cancels the rebuild if it hasn't
/// started yet.
pub struct Pending {
    rx: Mutex<mpsc::Receiver<Arc<Build>>>,
    cancelled: Arc<AtomicBool>,
    done: Option<Arc<Build>>,
    ticket: u64,
    awaited: Awaited,
}

impl Pending {
    /// Which request it is: [`progress`] and the parts shown as it goes are of one at a time.
    pub fn ticket(&self) -> u64 {
        self.ticket
    }

    /// Stops it early, a newer request waiting: before the next feature it would compute (not
    /// at all if it hasn't started). Its result is then [`Build::stopped`].
    pub fn stop(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// How far it is (part features done, part features in all) while it runs: `None` before
    /// it starts (another rebuild still running) and once it is done.
    pub fn progress(&self) -> Option<(usize, usize)> {
        if self.done.is_some() {
            return None;
        }
        lane_rebuild(self.ticket, |l| l.progress)
            .or_else(|| (PROGRESS_TICKET.load(Ordering::Relaxed) == self.ticket).then(progress))
    }

    /// Its parts as far as it has got, while it runs for longer than a moment: after the
    /// features it computed, so often (the same list again until it gets further).
    pub fn partial(&self) -> Option<Arc<Vec<Part>>> {
        if self.done.is_some() {
            return None;
        }
        if let Some(parts) = lane_rebuild(self.ticket, |l| l.partial.clone()) {
            return Some(parts);
        }
        let p = PARTIAL.lock().ok()?;
        p.as_ref()
            .filter(|(t, _)| *t == self.ticket)
            .map(|(_, parts)| parts.clone())
    }

    /// The result, if the rebuild finished.
    pub fn poll(&mut self) -> Option<Arc<Build>> {
        self.wait(Some(Duration::ZERO))
    }

    /// Waits up to `timeout` (forever with `None`) for the result.
    pub fn wait(&mut self, timeout: Option<Duration>) -> Option<Arc<Build>> {
        if self.done.is_none() {
            let rx = self.rx.lock().ok()?;
            let got = match timeout {
                // A page builds it a slice per frame ([`inline`], [`tick`]), or now for a wait
                // with no limit (it can't block, or tell the time the std way).
                None if cfg!(target_arch = "wasm32") => {
                    finish_inline();
                    rx.try_recv().ok()
                }
                _ if cfg!(target_arch = "wasm32") => rx.try_recv().ok(),
                None => rx.recv().ok(),
                Some(d) if d.is_zero() => rx.try_recv().ok(),
                Some(d) => rx.recv_timeout(d).ok(),
            };
            drop(rx);
            self.done = got;
            if self.done.is_some() {
                self.awaited.arrived();
            }
        }
        self.done.clone()
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Starts rebuilding `features` on the worker thread.
pub fn request(features: Vec<Feature>) -> Pending {
    request_with(features.into(), false)
}

/// Starts the app's rebuild of a Part Studio's `features` on the worker thread: restored from
/// a session snapshot when the session doesn't have their outputs, and snapshotted afterwards
/// ([`session`]).
pub fn request_persisted(features: Vec<Feature>) -> Pending {
    request_with(features.into(), true)
}

/// [`request_persisted`] of features shared with the caller (who reads them too, without a
/// copy of its own).
pub fn request_persisted_shared(features: Arc<[Feature]>) -> Pending {
    request_with(features, true)
}

fn request_with(features: Arc<[Feature]>, persist: bool) -> Pending {
    let (reply, rx) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
    let job = Job::Rebuild {
        features,
        ticket,
        reply,
        cancelled: cancelled.clone(),
        persist,
    };
    let sent = submit(job);
    let mut pending = Pending {
        rx: Mutex::new(rx),
        cancelled,
        done: None,
        ticket,
        awaited: Awaited::new(),
    };
    if !sent {
        pending.done = Some(Arc::new(Build::default()));
        pending.awaited.arrived();
    }
    pending
}

/// Rebuilds `features` and waits for the result (fast when the features before the first
/// change are cached).
pub fn build(features: &[Feature]) -> Arc<Build> {
    if !features.iter().any(Feature::is_part_feature) {
        return Arc::new(Build::default());
    }
    request(features.to_vec())
        .wait(None)
        .unwrap_or_else(|| Arc::new(Build::failed(features, "The rebuild thread stopped")))
}

/// A STEP export in progress on the worker thread.
pub struct PendingExport {
    rx: Mutex<mpsc::Receiver<Result<Vec<StepFile>, String>>>,
}

impl PendingExport {
    /// The files (or why the export failed), once it is done.
    pub fn poll(&self) -> Option<Result<Vec<StepFile>, String>> {
        match self.rx.lock().ok()?.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("The rebuild thread stopped".into())),
        }
    }

    /// Waits for the files.
    pub fn wait(self) -> Result<Vec<StepFile>, String> {
        let rx = self
            .rx
            .into_inner()
            .map_err(|_| "The rebuild thread stopped".to_string())?;
        // A page runs it now, with the jobs before it ([`inline`]).
        finish_inline();
        rx.recv()
            .unwrap_or_else(|_| Err("The rebuild thread stopped".into()))
    }
}

/// Starts exporting parts of `features` to STEP on the worker thread (after the rebuilds
/// requested before it).
pub fn export_step(features: Vec<Feature>, request: StepRequest) -> PendingExport {
    let (reply, rx) = mpsc::channel();
    let job = Job::Export {
        features,
        request,
        reply,
    };
    // If the worker is gone, the reply sender is dropped and `poll` reports it.
    submit(job);
    PendingExport { rx: Mutex::new(rx) }
}

/// Starts projecting a drawing view on the worker thread (see [`crate::views::request`]); it
/// is skipped if `cancelled` is set before it starts.
pub(crate) fn project_view(
    features: Vec<Feature>,
    request: crate::views::ViewRequest,
    cancelled: Arc<AtomicBool>,
) -> mpsc::Receiver<Result<Arc<crate::views::ViewGeometry>, String>> {
    let (reply, rx) = mpsc::channel();
    let job = Job::Project {
        features,
        request: Box::new(request),
        reply,
        cancelled,
    };
    submit(job);
    rx
}

/// Starts projecting an assembly view on the worker thread (P3C.5).
pub(crate) fn project_assembly_view(
    state: crate::drawing_assembly::AssemblyState,
    request: crate::views::ViewRequest,
    cancelled: Arc<AtomicBool>,
) -> mpsc::Receiver<Result<Arc<crate::views::ViewGeometry>, String>> {
    let (reply, rx) = mpsc::channel();
    let job = Job::ProjectAssembly {
        state: Box::new(state),
        request: Box::new(request),
        reply,
        cancelled,
    };
    submit(job);
    rx
}

/// A triangle's corners (f32, assembly coordinates).
pub type Triangle32 = [[f32; 3]; 3];

/// OCCT's HLR of several separate solids (an assembly view) classifies each piece of an edge
/// as a whole and splits edges only where they cross in 2D, so where parts overlap (the Ex3
/// stand-in after the course's edits: the grown Handle Plate runs into the enclosure) pieces of
/// edges that another part hides stay visible, some in short alternating pieces: stray dashes in
/// a shaded view (P3C wrap-up). Each visible piece of an edge is checked against the parts'
/// triangles (`tris`, a depth buffer): points every half millimetre along it are lifted back
/// onto the 3D edge (the point of its polyline that projects nearest) and a point is hidden when
/// a triangle covers it more than 0.05 mm nearer the eye. Runs of hidden points become hidden
/// pieces; nothing hidden is made visible.
///
/// With `owners` (each triangle's index in `ids`), an edge is checked against the *other* parts'
/// triangles only: HLR already hides a part's edges behind its own faces, and its coarse display
/// mesh lying a hair nearer than the true surface cut visible outlines into stubs (Final
/// regression judge: `course_drw_ex3_update` 29–32, the cut-out ring and the screw outlines).
#[cfg(feature = "brep")]
fn hide_occluded_pieces(
    k: &dyn cadrs_kernel::Kernel,
    ids: &[BodyId],
    frame: &cadrs_kernel::ViewFrame,
    tris: &[crate::views::ShadedTriangle],
    owners: Option<&[Option<usize>]>,
    proj: &mut cadrs_kernel::Projection,
) {
    use cadrs_kernel::{ProjEdge, ProjVisibility};
    use nalgebra::{Point2, Point3};
    if ids.is_empty() || tris.is_empty() {
        return;
    }
    // A grid of the triangles' 2D boxes.
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for t in tris {
        for p in &t.points {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
    }
    let cell = 2.0f64;
    let (nx, ny) = (
        (((hi[0] - lo[0]) / cell).ceil() as usize).clamp(1, 2048),
        (((hi[1] - lo[1]) / cell).ceil() as usize).clamp(1, 2048),
    );
    let ix = |x: f64| (((x - lo[0]) / cell).floor().max(0.0) as usize).min(nx - 1);
    let iy = |y: f64| (((y - lo[1]) / cell).floor().max(0.0) as usize).min(ny - 1);
    let mut grid: Vec<Vec<u32>> = vec![Vec::new(); nx * ny];
    for (i, t) in tris.iter().enumerate() {
        let (x0, x1) = (
            t.points.iter().map(|p| p[0]).fold(f64::MAX, f64::min),
            t.points.iter().map(|p| p[0]).fold(f64::MIN, f64::max),
        );
        let (y0, y1) = (
            t.points.iter().map(|p| p[1]).fold(f64::MAX, f64::min),
            t.points.iter().map(|p| p[1]).fold(f64::MIN, f64::max),
        );
        for gy in iy(y0)..=iy(y1) {
            for gx in ix(x0)..=ix(x1) {
                grid[gy * nx + gx].push(i as u32);
            }
        }
    }
    let covered_nearer = |q: Point2<f64>, depth: f64, own: usize| -> bool {
        if q.x < lo[0] || q.x > hi[0] || q.y < lo[1] || q.y > hi[1] {
            return false;
        }
        grid[iy(q.y) * nx + ix(q.x)].iter().any(|&i| {
            if owners.is_some_and(|o| o.get(i as usize).copied().flatten() == Some(own)) {
                return false;
            }
            let t = &tris[i as usize];
            let [a, b, c] = t.points;
            let det = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
            if det.abs() < 1e-14 {
                return false;
            }
            let l1 = ((b[1] - c[1]) * (q.x - c[0]) + (c[0] - b[0]) * (q.y - c[1])) / det;
            let l2 = ((c[1] - a[1]) * (q.x - c[0]) + (a[0] - c[0]) * (q.y - c[1])) / det;
            let l3 = 1.0 - l1 - l2;
            let e = -1e-9;
            l1 >= e
                && l2 >= e
                && l3 >= e
                && l1 * t.depths[0] + l2 * t.depths[1] + l3 * t.depths[2] < depth - 0.05
        })
    };
    let mut polys: HashMap<usize, HashMap<cadrs_kernel::EdgeId, Vec<Point3<f64>>>> = HashMap::new();
    let mut out: Vec<ProjEdge> = Vec::with_capacity(proj.edges.len());
    for e in std::mem::take(&mut proj.edges) {
        let src = e
            .source
            .as_ref()
            .and_then(|s| s.edge.map(|id| (s.body, id)));
        let (true, Some((body, eid))) = (e.visibility == ProjVisibility::Visible, src) else {
            out.push(e);
            continue;
        };
        let Some(&bid) = ids.get(body) else {
            out.push(e);
            continue;
        };
        let edges = polys.entry(body).or_insert_with(|| {
            k.tessellate(
                bid,
                cadrs_kernel::Tessellation {
                    deflection: 0.02,
                    angle: std::f64::consts::PI / 72.0,
                },
            )
            .map(|m| m.edges.into_iter().collect())
            .unwrap_or_default()
        });
        let Some(poly) = edges.get(&eid).filter(|p| p.len() >= 2) else {
            out.push(e);
            continue;
        };
        let lift = |q: Point2<f64>| -> Point3<f64> {
            let mut best = (f64::MAX, poly[0]);
            for w in poly.windows(2) {
                let (a, b) = (frame.to_2d(&w[0]), frame.to_2d(&w[1]));
                let d = b - a;
                let l2 = d.norm_squared();
                let t = if l2 > 1e-18 {
                    ((q - a).dot(&d) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dist = (a + d * t - q).norm();
                if dist < best.0 {
                    best = (dist, w[0] + (w[1] - w[0]) * t);
                }
            }
            best.1
        };
        let len = e.length();
        let n = ((len / 0.5).ceil() as usize).clamp(2, 400);
        // Hidden at each sample (the samples sit mid-way in n equal steps).
        let hidden: Vec<bool> = (0..n)
            .map(|i| {
                let t = (i as f64 + 0.5) / n as f64;
                let q = e.point_at(t);
                covered_nearer(q, frame.depth(&lift(q)), body)
            })
            .collect();
        if !hidden.iter().any(|h| *h) {
            out.push(e);
            continue;
        }
        // Runs of one visibility (a lone sample doesn't make a run).
        let mut runs: Vec<(usize, usize, bool)> = Vec::new();
        for (i, h) in hidden.iter().enumerate() {
            match runs.last_mut() {
                Some(r) if r.2 == *h => r.1 = i + 1,
                _ => runs.push((i, i + 1, *h)),
            }
        }
        let mut merged: Vec<(usize, usize, bool)> = Vec::new();
        for r in runs {
            match merged.last_mut() {
                Some(m) if r.1 - r.0 < 2 || m.2 == r.2 => m.1 = r.1,
                _ => merged.push(r),
            }
        }
        for (a, b, h) in merged {
            let (t0, t1) = (a as f64 / n as f64, b as f64 / n as f64);
            let mut piece = e.clone();
            piece.points = sub_polyline(&e.points, t0 * len, t1 * len);
            if h {
                piece.visibility = ProjVisibility::Hidden;
            }
            if piece.points.len() >= 2 {
                out.push(piece);
            }
        }
    }
    proj.edges = out;
}

/// **Show part intersections** (X6): the curves where parts run into each other. Each pair of
/// parts whose boxes overlap is intersected (the kernel's Intersect of copies; the parts stay),
/// and the edges of each common volume are projected on their own and kept where no part's
/// triangles hide them: the curves on the parts' surfaces where one part enters another (edges
/// of the common inside a part are hidden by that part's faces). They are drawn as visible
/// edges with no source (nothing attaches to them).
#[cfg(feature = "brep")]
fn part_intersections(
    k: &mut cadrs_kernel::DefaultKernel,
    ids: &[BodyId],
    frame: &cadrs_kernel::ViewFrame,
    opts: &cadrs_kernel::ProjectOptions,
    tris: &[crate::views::ShadedTriangle],
) -> Vec<cadrs_kernel::ProjEdge> {
    use cadrs_kernel::{BoolOp, Kernel, ProjVisibility};
    let boxes: Vec<Option<cadrs_kernel::Aabb>> =
        ids.iter().map(|b| k.bounding_box(*b).ok()).collect();
    let tol = 1e-3;
    let overlap = |a: &cadrs_kernel::Aabb, b: &cadrs_kernel::Aabb| {
        (0..3).all(|i| a.min[i] < b.max[i] - tol && b.min[i] < a.max[i] - tol)
    };
    let mut out = Vec::new();
    for i in 0..ids.len() {
        for j in i + 1..ids.len() {
            let (Some(a), Some(b)) = (boxes[i], boxes[j]) else {
                continue;
            };
            if !overlap(&a, &b) {
                continue;
            }
            let Ok(r) = k.boolean(BoolOp::Intersect, ids[i], &[ids[j]]) else {
                continue;
            };
            for c in r.bodies {
                if k.solid_count(c).unwrap_or(0) > 0
                    && let Ok(mut p) = k.project(&[c], frame, opts)
                {
                    p.edges.retain(|e| {
                        e.visibility == ProjVisibility::Visible
                            && e.source.as_ref().is_some_and(|s| s.edge.is_some())
                    });
                    hide_occluded_pieces(k, &[c], frame, tris, None, &mut p);
                    out.extend(
                        p.edges
                            .into_iter()
                            .filter(|e| e.visibility == ProjVisibility::Visible)
                            .map(|mut e| {
                                e.source = None;
                                e
                            }),
                    );
                }
                k.release(c);
            }
        }
    }
    out
}

/// The part of polyline `pts` from arc length `s0` to `s1`.
#[cfg(feature = "brep")]
fn sub_polyline(pts: &[nalgebra::Point2<f64>], s0: f64, s1: f64) -> Vec<nalgebra::Point2<f64>> {
    let mut out = Vec::new();
    let mut s = 0.0;
    for w in pts.windows(2) {
        let l = (w[1] - w[0]).norm();
        let (a, b) = (s, s + l);
        if b >= s0 && a <= s1 && l > 0.0 {
            let p = |x: f64| w[0] + (w[1] - w[0]) * ((x - a) / l).clamp(0.0, 1.0);
            if out.is_empty() {
                out.push(p(s0.max(a)));
            }
            out.push(p(s1.min(b)));
        }
        s = b;
    }
    out
}

/// A view's projection, its hatch loops (P3C.8), and which of the parts each projected body is of.
type ProjectedParts = (cadrs_kernel::Projection, Vec<Vec<[f64; 2]>>, Vec<usize>);

/// The layout of a derived board among `features` (or in the features of Part Studios they
/// derive, at any depth) that has the footprint `fp`.
#[cfg(feature = "brep")]
fn layout_with(features: &[Feature], fp: uuid::Uuid) -> Option<&cadrs_eda::board::Board> {
    features.iter().find_map(|f| match &f.kind {
        FeatureKind::Derived(d) => d
            .board
            .as_ref()
            .map(|b| &b.layout)
            .filter(|l| l.footprints.iter().any(|x| x.id == fp))
            .or_else(|| layout_with(&d.studio, fp)),
        _ => None,
    })
}

#[cfg(all(test, feature = "brep"))]
mod ahead_tests {
    use super::*;
    use crate::History;
    use crate::commands::{AddExtrude, AddSketch, EditSketch, SetExtrude};
    use crate::document::{BooleanOp, Document};
    use cadrs_sketch::{PlaneRef, SketchOp};

    /// A sketch on Top of the rectangle `x0..x1` × `y0..y1`, extruded `depth` with `op`.
    fn block(d: &mut Document, h: &mut History, rect: [f64; 4], depth: f64, op: BooleanOp) {
        let el = d.elements[0].id;
        let [x0, y0, x1, y1] = rect;
        let s = FeatureId::new();
        let add = AddSketch {
            element: el,
            feature: s,
            plane: Some(PlaneRef::Top),
        };
        h.execute(d, &add).unwrap();
        let points = vec![
            Vec2::new(x0, y0),
            Vec2::new(x1, y0),
            Vec2::new(x1, y1),
            Vec2::new(x0, y1),
        ];
        let edit = EditSketch {
            element: el,
            feature: s,
            op: SketchOp::AddPolyline {
                points,
                closed: true,
                construction: false,
                label: "Add",
            },
        };
        h.execute(d, &edit).unwrap();
        let g = &d
            .element(el)
            .unwrap()
            .feature(s)
            .unwrap()
            .sketch()
            .unwrap()
            .geometry;
        let seed = Vec2::new((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        let regions = crate::samples::region_refs(s, g, &[seed]);
        let e = FeatureId::new();
        let add = AddExtrude {
            element: el,
            feature: e,
            extrude: ExtrudeFeature::default(),
        };
        h.execute(d, &add).unwrap();
        let set = SetExtrude {
            element: el,
            feature: e,
            extrude: ExtrudeFeature {
                regions,
                depth,
                depth_expr: format!("{depth} mm"),
                op,
                ..ExtrudeFeature::default()
            },
            label: "Extrude".into(),
        };
        h.execute(d, &set).unwrap();
    }

    /// What a build made, to compare: each part's name, colour, features and shape, and the
    /// errors.
    fn made(b: &Build) -> Vec<String> {
        let mut out: Vec<String> = b
            .parts
            .iter()
            .map(|p| {
                format!(
                    "{} {:?} palette {} features {:?} volume {:.9} faces {} edges {}",
                    p.name,
                    p.id,
                    p.palette,
                    p.features,
                    p.mass.map_or(0.0, |m| m.volume),
                    p.solid.faces.len(),
                    p.solid.edges.len()
                )
            })
            .collect();
        out.extend(b.errors.iter().map(|(f, e)| format!("error {f:?}: {e}")));
        out
    }

    /// An edit in the middle of the list takes over the results of the features after it that
    /// read nothing it changed, and gives what a rebuild from scratch does.
    #[test]
    fn results_taken_over_after_an_edit_as_from_scratch() {
        let mut d = Document::new("Blocks");
        let mut h = History::default();
        for i in 0..8 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x, 0.0, x + 10.0, 10.0],
                10.0,
                BooleanOp::New,
            );
        }
        for i in 0..3 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x + 5.0, 2.0, x + 25.0, 8.0],
                5.0,
                BooleanOp::Add,
            );
        }
        for i in 4..7 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x + 3.0, 3.0, x + 7.0, 7.0],
                10.0,
                BooleanOp::Remove,
            );
        }
        let features = d.elements[0].features().to_vec();
        let mut r = Rebuilder {
            ahead: false,
            ..Rebuilder::new()
        };
        r.rebuild(&features);
        // The second block 3 mm deeper: the bar on it changes, the cuts far off don't.
        let mut edited = features.clone();
        let k = edited
            .iter()
            .position(|f| matches!(&f.kind, FeatureKind::Extrude(_)))
            .and_then(|first| {
                edited[first + 1..]
                    .iter()
                    .position(|f| matches!(&f.kind, FeatureKind::Extrude(_)))
                    .map(|n| first + 1 + n)
            })
            .expect("two extrudes");
        if let FeatureKind::Extrude(e) = &mut edited[k].kind {
            e.depth += 3.0;
            e.depth_expr = format!("{} mm", e.depth);
        }
        r.taken = 0;
        let again = r.rebuild(&edited);
        let fresh = Rebuilder {
            ahead: false,
            ..Rebuilder::new()
        }
        .rebuild(&edited);
        assert!(r.taken > 0, "nothing was taken over");
        assert_eq!(made(&again), made(&fresh));
    }

    /// Booleans and Transforms computed ahead too (a heavy Part Studio's slow features are
    /// often its Booleans): three pairs of overlapping blocks, each pair joined by a Union that
    /// waits only for its own two blocks, so the three Unions are computed side by side; a
    /// Transform moving the first pair up; a cut through the third pair. The same as in order,
    /// here and with some sent to a peer.
    #[test]
    fn booleans_and_transforms_computed_ahead_as_in_order() {
        use crate::document::{BooleanFeature, BooleanKind};
        use crate::transform::{TransformFeature, TransformType};
        let mut d = Document::new("Pairs");
        let mut h = History::default();
        let last = |d: &Document| d.elements[0].features().last().expect("a feature").id;
        let mut blocks = Vec::new();
        for k in 0..3 {
            let x = 40.0 * k as f64;
            for [x0, x1] in [[x, x + 12.0], [x + 8.0, x + 20.0]] {
                block(&mut d, &mut h, [x0, 0.0, x1, 10.0], 10.0, BooleanOp::New);
                blocks.push(last(&d));
            }
        }
        let part = |f: FeatureId| PartId::new(f, 0);
        let mut features = d.elements[0].features().to_vec();
        let mut unions = Vec::new();
        for k in 0..3 {
            let union = Feature {
                id: FeatureId::new(),
                name: format!("Union {k}"),
                kind: FeatureKind::Boolean(BooleanFeature {
                    op: BooleanKind::Union,
                    tools: vec![part(blocks[2 * k]), part(blocks[2 * k + 1])],
                    targets: Vec::new(),
                    keep_tools: false,
                    keep_remainder: false,
                    offset: None,
                }),
                suppress_by: None,
            };
            unions.push(union.id);
            features.push(union);
        }
        features.push(Feature {
            id: FeatureId::new(),
            name: "Up".into(),
            kind: FeatureKind::Transform(TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: vec![part(blocks[0])],
                dz: 30.0,
                dz_expr: "30 mm".into(),
                ..TransformFeature::default()
            }),
            suppress_by: None,
        });
        // A cut through the third pair, and a block apart, last.
        block(
            &mut d,
            &mut h,
            [88.0, 3.0, 92.0, 7.0],
            20.0,
            BooleanOp::Remove,
        );
        block(&mut d, &mut h, [0.0, 40.0, 10.0, 50.0], 4.0, BooleanOp::New);
        let all = d.elements[0].features().to_vec();
        // (Each a sketch and its extrude.)
        features.extend(all[all.len() - 4..].iter().cloned());
        let mut in_order = Rebuilder {
            ahead: false,
            ..Rebuilder::new()
        };
        let a = in_order.rebuild(&features);
        assert!(a.errors.is_empty(), "{:?}", a.errors);
        let mut ahead = Rebuilder::new();
        let b = ahead.rebuild(&features);
        assert_eq!(made(&b), made(&a));
        // The six blocks and at least two Unions beside the first.
        assert!(ahead.taken >= 8, "only {} computed ahead", ahead.taken);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .build()
                .expect("a pool");
            let (c, taken) = pool.install(|| {
                process::tests_offload::TAKEN.set(0);
                process::tests_offload::ON.set(true);
                let c = Rebuilder::new().rebuild(&features);
                process::tests_offload::ON.set(false);
                (c, process::tests_offload::TAKEN.get())
            });
            assert!(taken > 0, "no answer from the peer was taken");
            assert_eq!(made(&c), made(&a));
        }
        // Three parts and the block apart: the first pair moved up, the third cut.
        let volumes: Vec<f64> = a
            .parts
            .iter()
            .map(|p| p.mass.map_or(0.0, |m| m.volume))
            .collect();
        assert_eq!(volumes.len(), 4, "{volumes:?}");
        assert!((volumes[0] - 2000.0).abs() < 1e-6, "{volumes:?}");
        assert!((volumes[2] - (2000.0 - 160.0)).abs() < 1e-6, "{volumes:?}");
    }

    /// Features computed ahead, side by side, give what computing them in order does: blocks
    /// apart (New), bars joining neighbours (Adds that wait for each other), an Add touching
    /// nothing (a new part, numbered as the parts before it are), cuts and an overlapping New.
    #[test]
    fn computed_ahead_as_in_order() {
        let mut d = Document::new("Blocks");
        let mut h = History::default();
        for i in 0..6 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x, 0.0, x + 10.0, 10.0],
                10.0,
                BooleanOp::New,
            );
        }
        for i in 0..5 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x + 5.0, 2.0, x + 25.0, 8.0],
                5.0,
                BooleanOp::Add,
            );
        }
        block(&mut d, &mut h, [0.0, 40.0, 10.0, 50.0], 4.0, BooleanOp::Add);
        for i in 0..3 {
            let x = 40.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x + 3.0, 3.0, x + 7.0, 7.0],
                10.0,
                BooleanOp::Remove,
            );
        }
        block(&mut d, &mut h, [5.0, 5.0, 15.0, 15.0], 3.0, BooleanOp::New);
        block(
            &mut d,
            &mut h,
            [60.0, 40.0, 70.0, 50.0],
            4.0,
            BooleanOp::Add,
        );
        let features = d.elements[0].features().to_vec();
        let mut in_order = Rebuilder {
            ahead: false,
            ..Rebuilder::new()
        };
        let mut ahead = Rebuilder::new();
        let (a, b) = (in_order.rebuild(&features), ahead.rebuild(&features));
        assert!(ahead.taken > 0, "nothing was computed ahead");
        assert_eq!(made(&b), made(&a));
        // Some of them computed by a peer (P2P compute): the same.
        #[cfg(not(target_arch = "wasm32"))]
        {
            // (Two threads here: what they can't start at once goes out.)
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .build()
                .expect("a pool");
            let (c, taken) = pool.install(|| {
                process::tests_offload::ON.set(true);
                let mut shared = Rebuilder::new();
                let c = shared.rebuild(&features);
                process::tests_offload::ON.set(false);
                (c, process::tests_offload::TAKEN.get())
            });
            assert!(taken > 0, "no answer from the peer was taken");
            assert_eq!(made(&c), made(&a));
        }
        assert!(b.errors.is_empty(), "{:?}", b.errors);
        // The blocks, bars and cuts one part; the other three numbered on.
        let parts: Vec<(&str, u32, f64)> = b
            .parts
            .iter()
            .map(|p| (&*p.name, p.palette, p.mass.map_or(0.0, |m| m.volume)))
            .collect();
        let want = [
            ("Part 1", 0, 7020.0),
            ("Part 7", 6, 400.0),
            ("Part 8", 7, 300.0),
            ("Part 9", 8, 400.0),
        ];
        assert_eq!(parts.len(), want.len(), "{parts:?}");
        for ((name, palette, volume), (n, c, v)) in parts.iter().zip(want) {
            assert_eq!((*name, *palette), (n, c));
            assert!((volume - v).abs() < 1e-6, "{name}: {volume}");
        }
    }

    /// A Boolean and a Transform are taken over after an edit above them that leaves their parts
    /// alone (and so are the features after them reading the parts they made), and computed
    /// again after one that changes them: each as a rebuild from scratch gives it.
    #[test]
    fn booleans_and_transforms_taken_over_as_from_scratch() {
        use crate::document::{BooleanFeature, BooleanKind};
        use crate::transform::{TransformFeature, TransformType};
        let mut d = Document::new("Blocks");
        let mut h = History::default();
        let last = |d: &Document| d.elements[0].features().last().expect("a feature").id;
        let mut blocks = Vec::new();
        for i in 0..8 {
            let x = 20.0 * i as f64;
            block(
                &mut d,
                &mut h,
                [x, 0.0, x + 10.0, 10.0],
                10.0,
                BooleanOp::New,
            );
            blocks.push(last(&d));
        }
        // A block across the third and fourth, joined to the third.
        block(&mut d, &mut h, [45.0, 2.0, 65.0, 8.0], 6.0, BooleanOp::New);
        let across = last(&d);
        // A cut through the sixth block once it is moved up; and one more block, last.
        block(
            &mut d,
            &mut h,
            [103.0, 3.0, 107.0, 7.0],
            50.0,
            BooleanOp::Remove,
        );
        block(&mut d, &mut h, [0.0, 40.0, 10.0, 50.0], 4.0, BooleanOp::New);
        let mut features = d.elements[0].features().to_vec();
        let at = features
            .iter()
            .position(|f| f.id == across)
            .expect("the block across")
            + 1;
        let part = |f: FeatureId| PartId::new(f, 0);
        let union = Feature {
            id: FeatureId::new(),
            name: "Union".into(),
            kind: FeatureKind::Boolean(BooleanFeature {
                op: BooleanKind::Union,
                tools: vec![part(blocks[2]), part(across)],
                targets: Vec::new(),
                keep_tools: false,
                keep_remainder: false,
                offset: None,
            }),
            suppress_by: None,
        };
        let up = Feature {
            id: FeatureId::new(),
            name: "Up".into(),
            kind: FeatureKind::Transform(TransformFeature {
                transform_type: TransformType::TranslateXyz,
                parts: vec![part(blocks[5]), part(blocks[6])],
                dz: 30.0,
                dz_expr: "30 mm".into(),
                ..TransformFeature::default()
            }),
            suppress_by: None,
        };
        features.insert(at, up);
        features.insert(at, union);
        let first = Rebuilder::new().rebuild(&features);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        let deeper = |features: &[Feature], id: FeatureId| -> Vec<Feature> {
            let mut out = features.to_vec();
            for f in &mut out {
                if f.id == id
                    && let FeatureKind::Extrude(e) = &mut f.kind
                {
                    e.depth += 3.0;
                    e.depth_expr = format!("{} mm", e.depth);
                }
            }
            out
        };
        // Each edit, and how many of the part features after it are taken over: all of them but
        // the last (computed for its dialog's stage) after the second block; after the sixth,
        // not the Transform moving it nor the cut through it; after the block across, not the
        // Boolean joining it.
        for (id, computed) in [(blocks[1], 1), (blocks[5], 3), (across, 2)] {
            let edited = deeper(&features, id);
            let k = edited.iter().position(|f| f.id == id).expect("edited");
            let after = edited[k + 1..]
                .iter()
                .filter(|f| f.is_part_feature())
                .count();
            let mut r = Rebuilder {
                ahead: false,
                ..Rebuilder::new()
            };
            r.rebuild(&features);
            r.taken = 0;
            let again = r.rebuild(&edited);
            let fresh = Rebuilder {
                ahead: false,
                ..Rebuilder::new()
            }
            .rebuild(&edited);
            assert_eq!(made(&again), made(&fresh));
            assert_eq!(r.taken, after - computed, "after {id:?}");
        }
    }
}

#[cfg(all(test, feature = "brep"))]
mod slice_tests {
    use super::*;

    /// A page's rebuild (`inline`) stops once past its slice, after a feature at least, and
    /// goes on from the cache: run again and again, it gets to the same parts as one run.
    #[test]
    fn a_rebuild_past_its_slice_stops_and_goes_on_from_the_cache() {
        let features = crate::samples::scale::studio_features(3, 1);
        let whole = Rebuilder::new().rebuild(&features);
        assert!(!whole.stopped);

        let mut r = Rebuilder::new();
        // (Always past it: one feature computed per run.)
        r.deadline = Some(Instant::now());
        let mut runs = 0;
        let last = loop {
            runs += 1;
            let b = r.rebuild(&features);
            if !b.stopped {
                break b;
            }
            assert_eq!(b.computed, 1, "a stopped slice computes one feature");
            assert!(runs < 100, "it never finished");
        };
        assert!(runs > 1, "the slice never stopped it");
        let ids = |b: &Build| b.parts.iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(ids(&last), ids(&whole));
    }
}
