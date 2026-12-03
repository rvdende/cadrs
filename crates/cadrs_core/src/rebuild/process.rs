//! The kernel in a process of its own, so that a crash in OpenCASCADE (a segfault, which no
//! `catch_unwind` stops) costs a rebuild, not the app.
//!
//! **Off by default**: the jobs run on the kernel thread of this process ([`super::run`]), as
//! tests and tools want. The app turns it on at start ([`use_process`]), and its executable
//! runs as the kernel process when started with `--kernel-process` ([`main`]).
//!
//! - **The kernel process** is the same worker loop as the thread ([`super::run`], with the
//!   rebuild session, its cache and the session snapshots), fed by requests from the app.
//!   Every job of [`super::Job`] is one request and one reply; a closure ([`super::Job::Run`])
//!   can't be sent, so kernel work other than rebuilds, exports and drawing views is a
//!   [`super::task::Task`].
//! - **The connection** is a TCP socket on the loopback interface: the app listens on a port
//!   of its own, starts the kernel process with the port and a random token, and takes the one
//!   connection that sends the token. (Not the process's stdout: OpenCASCADE writes messages to
//!   stdout.) Messages are MessagePack with named fields (they carry document types, whose
//!   optional fields are skipped when empty), each after its length.
//! - **While it works** the kernel process reports progress (the "Rebuilding…" indicator), the
//!   feature it is computing, and the files it adds to its blob cache (a board's skin), which
//!   the app needs too. Before each request the app sends the files of its blob cache the
//!   kernel process doesn't have yet (imports, pictures, footprint models).
//! - **A crash** closes the connection. A rebuild that crashed while computing a feature
//!   *poisons* that feature's cache key (the feature with everything above it): the app starts
//!   a new kernel process, tells it the poisoned keys, and asks again; that feature now fails
//!   with "The geometry kernel crashed" instead of being computed, and the rest of the list
//!   rebuilds (up to [`MAX_CRASHES`] times per request). Changing the feature, or anything above
//!   it, gives it a new key, so it is computed again. Other jobs that crash fail (no result).
//! - **A page** (the browser build) starts no processes: its jobs run inline
//!   (`super::inline`), and only the messages' encoding here is used.
//! - **On another machine** (P2P compute, issue #146): the app can hand a way to reach another
//!   peer's kernel ([`compute_elsewhere`], set by `cadrs_net::compute` with the *P2P Compute
//!   Use* flag); while that peer answers, the connection is to a kernel process it starts for
//!   this app ([`serve`], with *P2P Compute Provide*), and the messages are the same. Both ends
//!   must have built the same geometry ([`Hello`]: the release and
//!   `CADRS_GEOMETRY_FINGERPRINT`), or the peer says why not and the work stays here. The peer
//!   gets no folder of this machine's (no Derived feature from another document, no session
//!   snapshots there). A peer that can't be reached, refuses, or is lost in the middle of a
//!   job leaves the work to this machine's kernel process (the job asked again here), and is
//!   tried again after [`RETRY_ELSEWHERE`]; a crash there is not a feature's (nothing is
//!   poisoned by it). [`compute_status`] says where the work goes.

// The app's side of the connection is unused in a page.
#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak, mpsc};
use std::time::Duration;
use web_time::Instant;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Build, Job, Rebuilder};
use crate::document::Feature;
use crate::export::{StepFile, StepRequest};

/// The argument that makes the app's executable the kernel process (followed by the port and
/// the token).
pub const ARG: &str = "--kernel-process";

/// How many times one rebuild may crash the kernel process (each time poisoning another
/// feature) before it is given up.
pub const MAX_CRASHES: usize = 8;

/// What a feature the kernel crashed on fails with.
pub const CRASHED: &str = "The geometry kernel crashed while building this feature";

/// How long a new kernel process has to connect.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------------------------
// Encoding

/// `x` as a message body.
pub(crate) fn encode<T: Serialize + ?Sized>(x: &T) -> Result<Vec<u8>, String> {
    rmp_serde::to_vec_named(x).map_err(|e| e.to_string())
}

/// A message body as a `T`.
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    rmp_serde::from_slice(bytes).map_err(|e| e.to_string())
}

fn write_msg<T: Serialize + ?Sized>(w: &mut impl Write, x: &T) -> io::Result<()> {
    let body = encode(x).map_err(io::Error::other)?;
    w.write_all(&(body.len() as u64).to_le_bytes())?;
    w.write_all(&body)?;
    w.flush()
}

fn read_msg<T: DeserializeOwned>(r: &mut impl Read) -> io::Result<T> {
    read_msg_capped(r, u64::MAX)
}

/// [`read_msg`] of a message of at most `cap` bytes (one longer is refused unread).
fn read_msg_capped<T: DeserializeOwned>(r: &mut impl Read, cap: u64) -> io::Result<T> {
    let mut len = [0u8; 8];
    r.read_exact(&mut len)?;
    let len = u64::from_le_bytes(len);
    if len > cap {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too long"));
    }
    // Grown as the bytes come, not as the length says: another peer's kernel process could
    // name any length.
    let mut body = Vec::with_capacity(len.min(1 << 26) as usize);
    r.take(len).read_to_end(&mut body)?;
    if (body.len() as u64) < len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    decode(&body).map_err(io::Error::other)
}

/// A feature list as sent to the kernel process: the features, and what their saved form leaves
/// out ([`crate::sheetmetal::SheetMetalModelFeature::picking`]: the Sheet metal models a dialog
/// takes picks on, built without making parts).
#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Features {
    /// The features sent whole, in the list's order.
    list: Vec<Feature>,
    picking: Vec<crate::ids::FeatureId>,
    /// The features the kernel process has been sent before as they are now ([`Conn::shrink`]):
    /// each one's place in the whole list, and its id. (An edit to a long list, or a list
    /// rebuilt again, sends what changed; over a slow link to another peer that is the
    /// difference between a moment and seconds.)
    #[serde(default)]
    before: Vec<(u32, crate::ids::FeatureId)>,
}

/// A feature's contents as a hash: sent before as it is now, it goes as its id.
fn feature_hash(f: &Feature) -> u64 {
    let bytes = encode(f).unwrap_or_default();
    let h = blake3::hash(&bytes);
    u64::from_le_bytes(h.as_bytes()[..8].try_into().expect("eight bytes"))
}

impl Features {
    pub(crate) fn of(list: Vec<Feature>) -> Self {
        let picking = list
            .iter()
            .filter(|f| matches!(&f.kind, crate::document::FeatureKind::SheetMetalModel(x) if x.picking))
            .map(|f| f.id)
            .collect();
        Self {
            list,
            picking,
            before: Vec::new(),
        }
    }

    /// The same list, with the features `sent` has as they are now as references to them (and
    /// the others noted as sent).
    fn shrunk(&self, sent: &mut std::collections::HashMap<crate::ids::FeatureId, u64>) -> Self {
        let mut out = Features {
            list: Vec::new(),
            picking: self.picking.clone(),
            before: Vec::new(),
        };
        for (i, f) in self.list.iter().enumerate() {
            let h = feature_hash(f);
            if sent.get(&f.id) == Some(&h) {
                out.before.push((i as u32, f.id));
            } else {
                sent.insert(f.id, h);
                out.list.push(f.clone());
            }
        }
        out
    }

    /// The whole list, with the features sent before from `known` (where the ones sent whole
    /// are kept for next time); `Err` with the id of one it doesn't have.
    fn into_list_with(
        self,
        known: &mut std::collections::HashMap<crate::ids::FeatureId, Feature>,
    ) -> Result<Vec<Feature>, crate::ids::FeatureId> {
        let n = self.list.len() + self.before.len();
        let mut whole = self.list.into_iter();
        let mut before = self.before.into_iter().peekable();
        let mut list = Vec::with_capacity(n);
        for i in 0..n {
            if let Some(&(at, id)) = before.peek()
                && at as usize == i
            {
                before.next();
                list.push(known.get(&id).cloned().ok_or(id)?);
            } else if let Some(f) = whole.next() {
                known.insert(f.id, f.clone());
                list.push(f);
            }
        }
        Ok(Features {
            list,
            picking: self.picking,
            before: Vec::new(),
        }
        .into_list())
    }

    pub(crate) fn into_list(mut self) -> Vec<Feature> {
        for f in &mut self.list {
            if let crate::document::FeatureKind::SheetMetalModel(x) = &mut f.kind
                && self.picking.contains(&f.id)
            {
                x.picking = true;
            }
        }
        self.list
    }
}

/// The app to the kernel process.
#[derive(Serialize, Deserialize)]
enum Request {
    /// Where the documents (a Derived feature's sources in other documents) and the session
    /// snapshots are.
    Configure {
        documents: Option<PathBuf>,
        snapshots: Option<PathBuf>,
        /// How many peers compute features ahead for it ([`offload_lanes`]).
        #[serde(default)]
        offload: u32,
        /// What a trip to those peers costs, as the app measures it (ns; 0: not yet).
        #[serde(default)]
        trip_ns: u64,
        /// Writes snapshots soon after a rebuild: this machine computes for others too, and
        /// their requests read them ([`set_providing`]).
        #[serde(default)]
        save_soon: bool,
        /// How long ago (ms) the app cleared its cache ([`cache_cleared`]): a kernel process
        /// for another peer then starts afresh, and restores no snapshot written before it.
        #[serde(default)]
        cleared_ms_ago: Option<u64>,
        /// How many times the app cleared its cache: a clear is acted on once, however often
        /// it is told again (a slow link's delay can't make one look new).
        #[serde(default)]
        clears: u64,
    },
    /// Files of the app's blob cache.
    Blobs(Vec<(String, Vec<u8>)>),
    /// Cache keys of features not to compute (they crashed it).
    Poison(Vec<u64>),
    /// Stop the rebuild running early ([`super::Pending::stop`]); sent while it runs, so it is
    /// read as it comes, not after.
    Stop,
    Rebuild {
        features: Features,
        persist: bool,
    },
    Export {
        features: Features,
        request: StepRequest,
    },
    Project {
        features: Features,
        request: crate::views::ViewRequest,
    },
    ProjectAssembly {
        state: crate::drawing_assembly::AssemblyState,
        request: crate::views::ViewRequest,
    },
    Task {
        name: String,
        input: Vec<u8>,
    },
    /// The app couldn't read a reply's meshes: none of the meshes sent so far counts as sent
    /// ([`SentSolids::forget`]), so the next reply has them whole again.
    Forget,
    /// Features to compute ahead for another peer (`Rebuilder::compute_for_another`), the
    /// list's features up to the last of them: each answered as it is done
    /// ([`Event::AheadOne`]), then [`Event::AheadAll`].
    Ahead {
        features: Features,
        jobs: Vec<AheadJob>,
    },
    /// A peer's answer for a feature this kernel process sent out ([`Event::Offload`]); read
    /// as it comes, while the rebuild that sent it runs.
    Offloaded {
        id: u64,
        done: Result<AheadDone, String>,
    },
}

/// A body of a blob for another peer: whole, or by its hash when that peer has been sent it
/// on this connection (a part near many features goes once).
#[derive(Serialize, Deserialize, Clone)]
pub(super) enum Body {
    Whole(serde_bytes::ByteBuf),
    Known(u128),
}

fn body_hash(b: &[u8]) -> u128 {
    u128::from_le_bytes(
        blake3::hash(b).as_bytes()[..16]
            .try_into()
            .expect("16 bytes"),
    )
}

/// A feature for another peer to compute ahead: its place in the list, and the parts it reads
/// (`Rebuilder::ahead_input`) as a blob, its bodies apart.
#[derive(Serialize, Deserialize, Clone)]
pub(super) struct AheadJob {
    pub id: u64,
    pub index: u32,
    pub head: serde_bytes::ByteBuf,
    pub bodies: Vec<Body>,
}

impl AheadJob {
    pub(super) fn new(index: u32, head: Vec<u8>, bodies: Vec<Vec<u8>>) -> AheadJob {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        AheadJob {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            index,
            head: serde_bytes::ByteBuf::from(head),
            bodies: bodies
                .into_iter()
                .map(|b| Body::Whole(serde_bytes::ByteBuf::from(b)))
                .collect(),
        }
    }
}

/// A feature another peer computed ahead (`Rebuilder::compute_for_another`): what it changed,
/// as a blob; the parts it removed; its body's box; how long it took there.
#[derive(Serialize, Deserialize)]
pub(crate) struct AheadDone {
    pub blob: serde_bytes::ByteBuf,
    pub removed: Vec<crate::ids::PartId>,
    pub footprint: Option<[f64; 6]>,
    pub nanos: u64,
}

impl Request {
    /// Its features (none for a request without).
    fn feature_list(&self) -> Vec<Feature> {
        match self {
            Request::Rebuild { features, .. }
            | Request::Export { features, .. }
            | Request::Project { features, .. }
            | Request::Ahead { features, .. } => features.list.clone(),
            _ => Vec::new(),
        }
    }

    /// The same request with its features shrunk for a connection ([`Features::shrunk`]);
    /// `None`: it has none.
    fn shrunk(
        &self,
        sent: &mut std::collections::HashMap<crate::ids::FeatureId, u64>,
        bodies: &mut HashSet<u128>,
    ) -> Option<Request> {
        Some(match self {
            Request::Ahead { features, jobs } => Request::Ahead {
                features: features.shrunk(sent),
                jobs: jobs
                    .iter()
                    .map(|j| AheadJob {
                        bodies: j
                            .bodies
                            .iter()
                            .map(|b| match b {
                                Body::Whole(bytes) => {
                                    let h = body_hash(bytes);
                                    if bodies.insert(h) {
                                        b.clone()
                                    } else {
                                        Body::Known(h)
                                    }
                                }
                                Body::Known(_) => b.clone(),
                            })
                            .collect(),
                        ..j.clone()
                    })
                    .collect(),
            },
            Request::Rebuild { features, persist } => Request::Rebuild {
                features: features.shrunk(sent),
                persist: *persist,
            },
            Request::Export { features, request } => Request::Export {
                features: features.shrunk(sent),
                request: request.clone(),
            },
            Request::Project { features, request } => Request::Project {
                features: features.shrunk(sent),
                request: request.clone(),
            },
            _ => return None,
        })
    }
}

/// The kernel process to the app: what it is doing, then the reply.
#[derive(Serialize, Deserialize)]
pub(super) enum Event {
    /// The token it was started with (its first message).
    Hello(String),
    /// [`super::progress`].
    Progress(usize, usize),
    /// The cache key of the feature it is computing now (`None`: none).
    Computing(Option<u64>),
    /// A file it added to its blob cache.
    Blob(String, Vec<u8>),
    /// The build, its parts' meshes taken out ([`each_solid`]): in the same order, each mesh's
    /// id and the mesh, or only the id of one sent before ([`SOLID_WINDOW`]).
    Rebuilt(Arc<Build>, SentMeshes),
    /// The parts of the rebuild running, as far as it has got ([`super::Pending::partial`]): a
    /// build of only its parts, their meshes sent as [`Event::Rebuilt`]'s are.
    Partial(Arc<Build>, SentMeshes),
    Exported(Result<Vec<StepFile>, String>),
    Projected(Result<Arc<crate::views::ViewGeometry>, String>),
    TaskDone(Result<Vec<u8>, String>),
    /// A request named a feature or body sent before that it doesn't have: the app sends it
    /// whole.
    Forgotten,
    /// Features this kernel process would have other peers compute ahead
    /// (`Rebuilder::compute_ahead`): the `lane`th of those peers, the list's first `upto`
    /// features (the request's), the jobs. Their answers come as [`Request::Offloaded`].
    Offload {
        lane: u32,
        upto: u32,
        jobs: Vec<AheadJob>,
    },
    /// A feature of a [`Request::Ahead`] computed (or why not).
    AheadOne(u64, Result<AheadDone, String>),
    /// A [`Request::Ahead`] done.
    AheadAll,
}

// ---------------------------------------------------------------------------------------------
// The parts' meshes, sent once

/// How many of the meshes sent last both sides keep: the kernel process sends one of them again
/// as its id alone, and the app keeps them (by id) to hand out again. A rebuild sends only the
/// meshes the features it computed made (as the kernel thread hands out its cached parts' meshes
/// again), so an edit at the end of a long list costs little.
const SOLID_WINDOW: u64 = 4096;

/// A build's meshes as sent ([`Event::Rebuilt`]): each one's id, and the mesh unless sent before.
type SentMeshes = Vec<(u64, SentMesh)>;

/// A mesh as sent. The meshes are nearly all of a build's bytes, so each goes as one byte
/// string of bincode (as MessagePack with field names, like the rest of a message, they took
/// longer to write and read than to build), and a pattern's copy of a mesh sent before goes as
/// the seed's id and its pose ([`crate::solid::Solid::instance_of`]): a pattern of thousands
/// sends one mesh.
#[derive(Serialize, Deserialize)]
pub(super) enum SentMesh {
    /// Sent before, by this id.
    Before,
    Bytes(serde_bytes::ByteBuf),
    Instance {
        seed: u64,
        pose: crate::assembly::Pose,
        op: cadrs_sketch::OpId,
        instance: u32,
    },
}

/// A mesh as sent.
fn mesh_bytes(s: &crate::solid::Solid) -> SentMesh {
    SentMesh::Bytes(serde_bytes::ByteBuf::from(
        bincode::serialize(s).expect("a mesh serializes"),
    ))
}

/// A sent mesh.
fn mesh_from_bytes(bytes: &[u8]) -> Result<crate::solid::Solid, String> {
    bincode::deserialize(bytes).map_err(|e| format!("the geometry kernel sent a bad mesh: {e}"))
}

/// Every mesh of `b` the app tells changes by (the parts', the stage's), in one order.
fn each_solid(b: &mut Build, mut f: impl FnMut(&mut Arc<crate::solid::Solid>)) {
    for p in &mut b.parts {
        f(p.solid.arc_mut());
    }
    if let Some((_, st)) = &mut b.stage {
        for p in &mut st.before {
            f(p.solid.arc_mut());
        }
        f(&mut st.tool);
        for m in &mut st.more {
            f(m);
        }
    }
}

/// The meshes the kernel process has sent (by their address there, which they keep while held
/// here), with their ids.
#[derive(Default)]
struct SentSolids {
    by_ptr: HashMap<usize, (u64, Arc<crate::solid::Solid>)>,
    next: u64,
}

impl SentSolids {
    /// Nothing counts as sent any more (the ids go on, so an old one is never used again).
    fn forget(&mut self) {
        self.by_ptr.clear();
    }

    /// `b` without its meshes, and the meshes in [`each_solid`]'s order: the ones sent before
    /// (within the window) as ids.
    fn strip(&mut self, b: &Build) -> (Build, SentMeshes) {
        let empty = Arc::new(crate::solid::Solid::default());
        let mut b = b.clone();
        let mut out = Vec::new();
        each_solid(&mut b, |s| {
            let solid = std::mem::replace(s, empty.clone());
            let ptr = Arc::as_ptr(&solid) as usize;
            let next = self.next;
            let sent = move |id: &u64| id + SOLID_WINDOW > next;
            match self.by_ptr.get(&ptr) {
                Some((id, _)) if sent(id) => out.push((*id, SentMesh::Before)),
                _ => {
                    let id = self.next;
                    self.next += 1;
                    // A pattern's copy of a mesh sent (its seed comes before it in the parts).
                    let instance = solid.instance_of.0.as_ref().and_then(|i| {
                        let (op, instance) = i.pattern?;
                        let (seed, _) = self.by_ptr.get(&(Arc::as_ptr(&i.seed) as usize))?;
                        sent(seed).then_some(SentMesh::Instance {
                            seed: *seed,
                            pose: i.pose,
                            op,
                            instance,
                        })
                    });
                    out.push((id, instance.unwrap_or_else(|| mesh_bytes(&solid))));
                    self.by_ptr.insert(ptr, (id, solid));
                }
            }
        });
        let next = self.next;
        self.by_ptr.retain(|_, (id, _)| *id + SOLID_WINDOW > next);
        (b, out)
    }
}

/// The meshes the app received from the kernel process now running, by id.
#[derive(Default)]
struct ReceivedSolids {
    by_id: std::collections::BTreeMap<u64, Arc<crate::solid::Solid>>,
}

impl ReceivedSolids {
    /// Puts the meshes back into `b`.
    fn restore(
        &mut self,
        b: &mut Build,
        solids: SentMeshes,
        recent: &Mutex<Recent>,
    ) -> Result<(), String> {
        use rayon::prelude::*;
        // The meshes sent whole, read side by side; then the copies, moved from their seeds side
        // by side (a seed is sent whole, or was sent before).
        let whole: Vec<(u64, Arc<crate::solid::Solid>)> = solids
            .par_iter()
            .filter_map(|(id, m)| match m {
                SentMesh::Bytes(bytes) => Some(mesh_from_bytes(bytes).map(|s| (*id, Arc::new(s)))),
                _ => None,
            })
            .collect::<Result<_, _>>()?;
        // (Read before the lock: another lane's reply isn't held up meanwhile.)
        let mut recent = recent.lock().unwrap_or_else(|e| e.into_inner());
        // Enough for the whole build twice over: which lane answers changes nothing drawn.
        recent.cap = recent.cap.max(2 * solids.len());
        for (id, new) in whole {
            // A mesh equal to one of an earlier kernel process's keeps its pointer too.
            self.by_id.insert(id, recent.solid(&new));
        }
        drop(recent);
        let copies: Vec<(u64, Arc<crate::solid::Solid>)> = solids
            .par_iter()
            .filter_map(|(id, m)| match m {
                SentMesh::Instance {
                    seed,
                    pose,
                    op,
                    instance,
                } => Some(match self.by_id.get(seed) {
                    Some(seed) => Ok((
                        *id,
                        Arc::new(crate::solid::Solid::instance(seed, pose, *op, *instance)),
                    )),
                    None => Err(format!(
                        "the geometry kernel sent a copy of an unknown mesh ({seed})"
                    )),
                }),
                _ => None,
            })
            .collect::<Result<_, _>>()?;
        self.by_id.extend(copies);
        let mut it = solids.iter();
        let mut missing = None;
        each_solid(b, |s| match it.next() {
            Some((id, _)) => match self.by_id.get(id) {
                Some(mesh) => *s = mesh.clone(),
                None => missing = Some(*id),
            },
            None => missing = Some(u64::MAX),
        });
        if let Some(&last) = self.by_id.keys().next_back() {
            self.by_id.retain(|id, _| id + SOLID_WINDOW > last);
        }
        match missing {
            Some(id) => Err(format!("the geometry kernel sent an unknown mesh ({id})")),
            None => Ok(()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The app's side

/// How to start the kernel process.
#[derive(Debug, Clone)]
struct Launch {
    program: PathBuf,
    args: Vec<OsString>,
}

static LAUNCH: OnceLock<Launch> = OnceLock::new();

/// Runs the kernel in a process of its own from now on: `program args… --kernel-process <port>
/// <token>`, which must call [`main`]. Only before the first job (the worker starts with the
/// first one); later calls change nothing.
pub fn use_process(program: impl Into<PathBuf>, args: Vec<OsString>) {
    let _ = LAUNCH.set(Launch {
        program: program.into(),
        args,
    });
}

/// Whether the kernel runs in its own process.
pub fn enabled() -> bool {
    LAUNCH.get().is_some()
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Config {
    documents: Option<PathBuf>,
    snapshots: Option<PathBuf>,
    /// How many peers compute for this machine ([`offload_lanes`]).
    offload: u32,
    /// [`Request::Configure`]'s.
    trip_ns: u64,
    save_soon: bool,
    cleared: Option<Instant>,
    clears: u64,
}

/// The configuration, and a count of its changes (sent again to the process when it changed).
static CONFIG: Mutex<(Config, u64)> = Mutex::new((
    Config {
        documents: None,
        snapshots: None,
        offload: 0,
        trip_ns: 0,
        save_soon: false,
        cleared: None,
        clears: 0,
    },
    0,
));

/// This machine computes for other peers: its kernel writes its snapshots soon after a
/// rebuild, so a peer asking for what was just built here finds it ([`ServedStore`] reads
/// them).
pub fn set_providing(on: bool) {
    set_config(|c| c.save_soon = on);
}

/// The app cleared its cache (a full rebuild): the peers' kernel processes for it start afresh
/// too, and restore nothing written before now.
pub fn cache_cleared() {
    set_config(|c| {
        c.cleared = Some(Instant::now());
        c.clears += 1;
    });
}

/// A peer answered a feature sent out `took` after it went, `nanos` of it computing: the trip
/// (a moving average) goes to the kernel process with the next request when it moved by more
/// than a quarter ([`Request::Configure`]).
fn measured_trip(took: Duration, nanos: u64) {
    static AVG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let trip = (took.as_nanos().saturating_sub(u128::from(nanos)) as u64).max(1);
    let was = AVG.load(Ordering::Relaxed);
    let avg = if was == 0 { trip } else { (was * 3 + trip) / 4 };
    AVG.store(avg, Ordering::Relaxed);
    let told = CONFIG.lock().map(|c| c.0.trip_ns).unwrap_or(0);
    if told == 0 || avg.abs_diff(told) > told / 4 {
        set_config(|c| c.trip_ns = avg);
    }
}

fn set_config(f: impl FnOnce(&mut Config)) {
    if let Ok(mut c) = CONFIG.lock() {
        let before = c.0.clone();
        f(&mut c.0);
        if c.0 != before {
            c.1 += 1;
        }
    }
}

/// The documents folder, for a Derived feature's sources in other documents (the kernel
/// process reads them itself, as [`crate::derived::set_document_loader`] does in the app).
pub fn set_documents(root: Option<PathBuf>) {
    set_config(|c| c.documents = root);
}

/// The session snapshots' folder (as [`super::session::set_store`] in the app).
pub fn set_snapshots(dir: Option<PathBuf>) {
    set_config(|c| c.snapshots = dir);
}

/// A running kernel process and the connection to it.
struct Conn {
    /// The process, when it runs here.
    child: Option<Child>,
    /// The peer it runs on (the [`compute_elsewhere`] it was made with), when it runs elsewhere.
    elsewhere: Option<Elsewhere>,
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
    /// The blobs it has.
    blobs: HashSet<String>,
    /// The configuration change it has.
    config: u64,
    /// The meshes it sent.
    solids: ReceivedSolids,
    /// A reply's meshes couldn't be read, so it counts meshes as sent that never arrived: it
    /// is told to forget them ([`Request::Forget`]) before the next request.
    forget: bool,
    /// The features it has been sent, by id: their contents' hashes ([`Features::shrunk`]).
    features: std::collections::HashMap<crate::ids::FeatureId, u64>,
    /// The bodies it has been sent ([`Body`]).
    bodies: HashSet<u128>,
    /// How many of [`CRASHED_ON`] it has been told.
    poison_told: usize,
}

/// Starts `program args… --kernel-process <port> <token>` here and takes its connection (the
/// one that sends the token). `served`: for another peer ([`serve`]), whose folders aren't this
/// machine's (see [`main`]).
fn spawn_kernel(launch: &Launch, served: bool) -> io::Result<(Child, TcpStream)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let token = uuid::Uuid::new_v4().to_string();
    let command = |nice: bool| {
        // One for another peer runs at a lower priority (`nice`, where there is one): this
        // machine's own work comes first, and it has the rest.
        let mut command = if nice {
            let mut c = Command::new("nice");
            c.args(["-n", "10"]).arg(&launch.program);
            c
        } else {
            Command::new(&launch.program)
        };
        command
            .args(&launch.args)
            .arg(ARG)
            .arg(port.to_string())
            .arg(&token)
            .stdin(Stdio::null());
        if served {
            // Its snapshots go with this machine's ([`ServedStore`]).
            let snapshots = CONFIG
                .lock()
                .ok()
                .and_then(|c| c.0.snapshots.clone())
                .unwrap_or_default();
            command.env(SERVED_ENV, snapshots);
        }
        command
    };
    let nice = served && cfg!(unix);
    let mut child = match command(nice).spawn() {
        Err(e) if nice && e.kind() == io::ErrorKind::NotFound => command(false).spawn()?,
        r => r?,
    };
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((s, _)) => {
                s.set_nonblocking(false)?;
                // Only the process it started may connect (and something else that connects
                // can't hold it up).
                s.set_read_timeout(Some(Duration::from_secs(10)))?;
                let mut r = BufReader::new(s.try_clone()?);
                match read_msg::<Event>(&mut r) {
                    Ok(Event::Hello(t)) if t == token => {
                        s.set_read_timeout(None)?;
                        return Ok((child, s));
                    }
                    _ => continue,
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if let Some(status) = child.try_wait()? {
                    return Err(io::Error::other(format!(
                        "the kernel process exited at start ({status})"
                    )));
                }
                if start.elapsed() > CONNECT_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(io::Error::other("the kernel process didn't connect"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

impl Conn {
    /// A kernel process here.
    fn start(launch: &Launch, poisoned: &[u64]) -> io::Result<Conn> {
        let (child, stream) = spawn_kernel(launch, false)?;
        Conn::over(stream, Some(child), None, poisoned)
    }

    /// A kernel process on another peer, through `elsewhere`'s connection, once it says it has
    /// started one for this app.
    fn start_elsewhere(elsewhere: Elsewhere, poisoned: &[u64]) -> io::Result<Conn> {
        let stream = (elsewhere.connect)()?;
        greet(&stream)?;
        Conn::over(stream, None, Some(elsewhere), poisoned)
    }

    fn over(
        stream: TcpStream,
        child: Option<Child>,
        elsewhere: Option<Elsewhere>,
        poisoned: &[u64],
    ) -> io::Result<Conn> {
        stream.set_nodelay(true)?;
        let mut conn = Conn {
            child,
            elsewhere,
            reader: BufReader::new(stream.try_clone()?),
            writer: BufWriter::new(stream),
            blobs: HashSet::new(),
            config: u64::MAX,
            solids: ReceivedSolids::default(),
            forget: false,
            features: Default::default(),
            bodies: HashSet::new(),
            poison_told: 0,
        };
        if !poisoned.is_empty() {
            write_msg(&mut conn.writer, &Request::Poison(poisoned.to_vec()))?;
        }
        Ok(conn)
    }

    /// Sends what changed since the last request: the configuration and new blobs (to another
    /// peer, only those `request`'s features use).
    fn sync(&mut self, request: &Request) -> io::Result<()> {
        // Features that crashed a kernel process on any lane (same build, same crash): a peer's
        // isn't made to crash on them at every edit.
        let new: Vec<u64> = CRASHED_ON
            .lock()
            .map(|p| p.get(self.poison_told..).unwrap_or_default().to_vec())
            .unwrap_or_default();
        if !new.is_empty() {
            write_msg(&mut self.writer, &Request::Poison(new.clone()))?;
            self.poison_told += new.len();
        }
        let (config, version) = CONFIG.lock().map(|c| c.clone()).unwrap_or_default();
        if version != self.config {
            // Another peer's machine has folders of its own: it is told none of this one's.
            let here = self.elsewhere.is_none();
            write_msg(
                &mut self.writer,
                &Request::Configure {
                    documents: config.documents.filter(|_| here),
                    snapshots: config.snapshots.filter(|_| here),
                    offload: if here { config.offload } else { 0 },
                    trip_ns: config.trip_ns,
                    save_soon: config.save_soon && here,
                    cleared_ms_ago: config
                        .cleared
                        .filter(|_| !here)
                        .map(|at| at.elapsed().as_millis() as u64),
                    clears: config.clears,
                },
            )?;
            self.config = version;
        }
        let wanted = if self.elsewhere.is_some() {
            let list = request.feature_list();
            crate::blobs::used_in_features(&list)
        } else {
            crate::blobs::hashes()
        };
        let new: Vec<String> = wanted
            .into_iter()
            .filter(|h| !self.blobs.contains(h) && crate::blobs::contains(h))
            .collect();
        if !new.is_empty() {
            let blobs: Vec<(String, Vec<u8>)> = new
                .iter()
                .filter_map(|h| Some((h.clone(), crate::blobs::get(h)?.to_vec())))
                .collect();
            write_msg(&mut self.writer, &Request::Blobs(blobs))?;
            self.blobs.extend(new);
        }
        Ok(())
    }

    /// Ends the process (if it is still running) and says how it ended.
    fn stop(self) -> String {
        let Some(mut child) = self.child else {
            // On another peer: closing the connection ends its process there.
            let _ = self.writer.get_ref().shutdown(std::net::Shutdown::Both);
            return "the connection to the other peer closed".into();
        };
        // A crashed process has exited, or is about to.
        for _ in 0..50 {
            if let Ok(Some(status)) = child.try_wait() {
                return status.to_string();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = child.kill();
        child
            .wait()
            .map_or_else(|e| e.to_string(), |s| format!("stopped, {s}"))
    }
}

/// What the builds received lately had, handed out again when a new build has the same: the
/// app tells what changed by pointer (a part's [`crate::solid::Solid`]) and by contents laid out
/// in order (a `HashMap`'s order, which every map read anew changes), and the kernel thread's
/// builds keep both for what didn't change (they are its cache's).
struct Recent {
    solids: RecentSolids,
    sheet_metal: std::collections::VecDeque<crate::sheetmetal::SheetMetalContext>,
    derived: std::collections::VecDeque<crate::derived::DerivedOutput>,
    /// How many of each it keeps: [`RECENT`], or twice the largest build's meshes.
    cap: usize,
}

impl Default for Recent {
    fn default() -> Self {
        Recent {
            solids: Default::default(),
            sheet_metal: Default::default(),
            derived: Default::default(),
            cap: RECENT,
        }
    }
}

/// The meshes and models of the builds lately received, shared by the lanes ([`run_lanes`]): a
/// part built on another peer, then here, is the same `Arc` both times (else the app would draw
/// every part again each time the other lane answers first).
fn recent() -> &'static Mutex<Recent> {
    static SHARED: OnceLock<Mutex<Recent>> = OnceLock::new();
    SHARED.get_or_init(Default::default)
}

fn lock_recent() -> std::sync::MutexGuard<'static, Recent> {
    recent().lock().unwrap_or_else(|e| e.into_inner())
}

/// How many of each [`Recent`] keeps, at least.
const RECENT: usize = 512;

/// The value in `recent` equal to `x` (made the newest), else `x` (kept).
fn settle<T: PartialEq + Clone>(
    recent: &mut std::collections::VecDeque<T>,
    cap: usize,
    x: &T,
    same_size: impl Fn(&T, &T) -> bool,
) -> T {
    if let Some(i) = recent.iter().position(|r| same_size(r, x) && r == x) {
        let r = recent.remove(i).expect("found");
        recent.push_front(r.clone());
        return r;
    }
    recent.push_front(x.clone());
    recent.truncate(cap);
    x.clone()
}

/// A mesh and when it was last seen ([`RecentSolids::stamp`]).
type Stamped = (u64, Arc<crate::solid::Solid>);

/// The meshes lately received, by their sizes (only meshes of one size are compared, so a big
/// build's thousands of meshes don't each look through all the others), the least lately
/// seen let go first.
#[derive(Default)]
struct RecentSolids {
    by_size: HashMap<(usize, usize), Vec<Stamped>>,
    /// When each was last seen (its stamp), oldest first; an entry whose mesh has been seen
    /// since (another stamp) is skipped.
    order: std::collections::VecDeque<(u64, (usize, usize))>,
    stamp: u64,
    len: usize,
}

impl RecentSolids {
    fn settle(&mut self, cap: usize, s: &Arc<crate::solid::Solid>) -> Arc<crate::solid::Solid> {
        let size = (s.positions.len(), s.indices.len());
        self.stamp += 1;
        let stamp = self.stamp;
        let bucket = self.by_size.entry(size).or_default();
        let kept = match bucket
            .iter_mut()
            .find(|(_, r)| Arc::ptr_eq(r, s) || **r == **s)
        {
            Some(found) => {
                found.0 = stamp;
                found.1.clone()
            }
            None => {
                bucket.push((stamp, s.clone()));
                self.len += 1;
                s.clone()
            }
        };
        self.order.push_back((stamp, size));
        while self.len > cap {
            let Some((old, size)) = self.order.pop_front() else {
                break;
            };
            if let Some(bucket) = self.by_size.get_mut(&size)
                && let Some(i) = bucket.iter().position(|(st, _)| *st == old)
            {
                bucket.swap_remove(i);
                self.len -= 1;
                if bucket.is_empty() {
                    self.by_size.remove(&size);
                }
            }
        }
        // Entries of meshes seen again since: dropped once they outnumber the meshes.
        if self.order.len() > 2 * cap.max(self.len) + 64 {
            let live: HashSet<u64> = self
                .by_size
                .values()
                .flat_map(|b| b.iter().map(|(st, _)| *st))
                .collect();
            self.order.retain(|(st, _)| live.contains(st));
        }
        kept
    }
}

impl Recent {
    fn solid(&mut self, s: &Arc<crate::solid::Solid>) -> Arc<crate::solid::Solid> {
        self.solids.settle(self.cap, s)
    }

    /// `b` with the values of earlier builds where it has the same (its meshes are
    /// [`ReceivedSolids::restore`]'s).
    fn settle(&mut self, b: &mut Build) {
        for c in &mut b.sheet_metal {
            *c = settle(&mut self.sheet_metal, self.cap, c, |a, b| {
                a.feature == b.feature
            });
        }
        for d in b.derived.values_mut() {
            *d = settle(&mut self.derived, self.cap, d, |a, b| a.parts == b.parts);
        }
    }
}

/// How a request to the kernel process went wrong.
enum Failure {
    /// It crashed (or couldn't start); while computing the feature with this key, if any.
    Crashed { computing: Option<u64>, why: String },
    /// Another peer's kernel couldn't be reached, refused, or its connection ended (that peer
    /// went away, or its kernel crashed): nothing of it is the request's fault.
    Unavailable(String),
}

/// Where a lane's kernel runs.
enum Place {
    /// A kernel process on this machine, started as needed.
    Here(Launch),
    /// Another peer's ([`compute_elsewhere`]).
    Peer(Elsewhere),
}

/// One lane of the worker ([`run_lanes`]): the jobs it is given, sent to its kernel.
struct Remote {
    place: Place,
    conn: Option<Conn>,
    /// Features that crashed the kernel process (their cache keys), for every new one.
    poisoned: Vec<u64>,
    /// A session in this process, for closures ([`super::run_on_worker`]), which can't be sent.
    local: Option<Rebuilder>,
    /// The stop of the job being done ([`super::Pending::stop`], or another lane's answer that
    /// came first): sent on to the kernel process once set, while the reply is awaited.
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Until when another peer isn't tried again, and why (it couldn't be reached or was lost).
    retry_elsewhere: Option<(Instant, String)>,
    /// The rebuild being done: its progress and its parts as it goes are kept under it.
    ticket: u64,
    /// While features are computed ahead for this machine ([`Work::Ahead`]): what to do with
    /// each answer as it comes.
    on_ahead: Option<OnAhead>,
    /// Whether its peer was reached the last time it was tried ([`Lane::up`]).
    up: Arc<Reach>,
}

/// What a lane does with each answer for features computed ahead as they come.
type OnAhead = Box<dyn FnMut(u64, Result<AheadDone, String>) + Send>;

impl Remote {
    fn new(place: Place) -> Remote {
        Remote {
            place,
            conn: None,
            poisoned: Vec::new(),
            local: None,
            stop: None,
            retry_elsewhere: None,
            ticket: 0,
            on_ahead: None,
            up: Arc::default(),
        }
    }

    /// Notes whether its peer was reached; the peers computing features ahead are counted
    /// again ([`ahead_lanes_changed`]).
    fn set_up(&self, up: bool) {
        if self.up.set(up) {
            ahead_lanes_changed();
        }
    }

    /// A connection to the lane's kernel: a process started here, or the peer's (which fails at
    /// once while it is left alone after failing).
    fn connect(&mut self) -> Result<(), Failure> {
        if self.conn.is_some() {
            return Ok(());
        }
        match &self.place {
            Place::Here(launch) => match Conn::start(launch, &self.poisoned) {
                Ok(c) => {
                    self.conn = Some(c);
                    Ok(())
                }
                Err(e) => Err(Failure::Crashed {
                    computing: None,
                    why: format!("The geometry kernel couldn't start: {e}"),
                }),
            },
            Place::Peer(elsewhere) => {
                if let Some((at, why)) = &self.retry_elsewhere
                    && Instant::now() < *at
                {
                    return Err(Failure::Unavailable(why.clone()));
                }
                match Conn::start_elsewhere(elsewhere.clone(), &self.poisoned) {
                    Ok(c) => {
                        self.retry_elsewhere = None;
                        self.set_up(true);
                        self.conn = Some(c);
                        Ok(())
                    }
                    Err(e) => {
                        let why = e.to_string();
                        self.retry_elsewhere =
                            Some((Instant::now() + RETRY_ELSEWHERE, why.clone()));
                        self.set_up(false);
                        Err(Failure::Unavailable(why))
                    }
                }
            }
        }
    }

    /// Sends `request` and waits for its reply, handling the events before it.
    fn call(&mut self, request: &Request) -> Result<Event, Failure> {
        self.connect()?;
        let conn = self.conn.as_mut().expect("just started");
        let ticket = self.ticket;
        let mut computing = None;
        let stop = self.stop.clone();
        let mut watch = None;
        // What is written while the reply is awaited (a Stop, peers' answers for features sent
        // out): one message at a time, none once the reply is in.
        let side: Arc<Mutex<Option<BufWriter<TcpStream>>>> = Arc::default();
        // Features sent out to peers by this request stop with it.
        let offload_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let on_ahead = &mut self.on_ahead;
        let mut whole: Option<Arc<[Feature]>> = None;
        let peer = conn.elsewhere.is_some();
        let result = (|| -> io::Result<Event> {
            conn.sync(request)?;
            if std::mem::take(&mut conn.forget) {
                write_msg(&mut conn.writer, &Request::Forget)?;
            }
            match request.shrunk(&mut conn.features, &mut conn.bodies) {
                Some(shrunk) => write_msg(&mut conn.writer, &shrunk)?,
                None => write_msg(&mut conn.writer, request)?,
            }
            if let Ok(stream) = conn.writer.get_ref().try_clone()
                && let Ok(mut s) = side.lock()
            {
                *s = Some(BufWriter::new(stream));
            }
            // While the reply is awaited: a Stop once the request's stop is set (by a thread of
            // its own, joined before the next request, so a late one can't stop that).
            if let Some(stop) = stop {
                let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let finished = done.clone();
                let side = side.clone();
                let thread = std::thread::spawn(move || {
                    while !finished.load(Ordering::Relaxed) {
                        if stop.load(Ordering::Relaxed) {
                            if let Ok(mut w) = side.lock()
                                && let Some(w) = w.as_mut()
                            {
                                let _ = write_msg(w, &Request::Stop);
                            }
                            return;
                        }
                        // (Woken when the reply is in: a sleep made every reply wait up to its
                        // end.)
                        std::thread::park_timeout(std::time::Duration::from_millis(10));
                    }
                });
                watch = Some((done, thread));
            }
            loop {
                match read_msg::<Event>(&mut conn.reader)? {
                    Event::Progress(done, total) => super::lane_progress(ticket, done, total),
                    Event::Computing(k) => computing = k,
                    Event::Partial(b, solids) => {
                        let mut b = Arc::unwrap_or_clone(b);
                        match conn.solids.restore(&mut b, solids, recent()) {
                            Ok(()) => super::keep_lane_partial(ticket, b.parts),
                            Err(_) => conn.forget = true,
                        }
                    }
                    Event::Blob(hash, bytes) => {
                        // (Another peer's file must be what its name says.)
                        if !peer || crate::blobs::hash_of(&bytes) == hash {
                            crate::blobs::insert_known(&hash, bytes);
                            conn.blobs.insert(hash);
                        }
                    }
                    Event::Hello(_) => {}
                    // A peer's kernel process let go of bodies it was sent (it keeps a bounded
                    // number): all of it again.
                    Event::Forgotten => {
                        conn.features.clear();
                        conn.bodies.clear();
                        if let Ok(mut w) = side.lock()
                            && let Some(w) = w.as_mut()
                        {
                            write_msg(w, request)?;
                        }
                    }
                    // Another peer's kernel sends nothing on (it is told no peers): one that
                    // asks to is not followed.
                    Event::Offload { .. } if peer => {}
                    Event::Offload { lane, upto, jobs } => {
                        let list = whole.get_or_insert_with(|| request.feature_list().into());
                        let side = side.clone();
                        let sent = Instant::now();
                        let deliver: Deliver = Arc::new(move |id, done| {
                            // Every answer measures the trip, one that comes after this
                            // request's reply too (the kernel process no longer hears of it).
                            if let Ok(d) = &done {
                                measured_trip(sent.elapsed(), d.nanos);
                            }
                            if let Ok(mut w) = side.lock()
                                && let Some(w) = w.as_mut()
                            {
                                let _ = write_msg(w, &Request::Offloaded { id, done });
                            }
                        });
                        route_offload(
                            lane,
                            list.clone(),
                            upto,
                            jobs,
                            deliver,
                            offload_stop.clone(),
                        );
                    }
                    Event::AheadOne(id, done) => {
                        if let Some(f) = on_ahead.as_mut() {
                            f(id, done);
                        }
                    }
                    reply => return Ok(reply),
                }
            }
        })();
        if let Some((done, thread)) = watch {
            done.store(true, Ordering::Relaxed);
            thread.thread().unpark();
            let _ = thread.join();
        }
        offload_stop.store(true, Ordering::Relaxed);
        if let Ok(mut s) = side.lock() {
            *s = None;
        }
        result.map_err(|e| {
            if let Some(c) = self.conn.take_if(|c| c.elsewhere.is_some()) {
                let peer = c.elsewhere.as_ref().map(|e| e.peer.clone()).unwrap_or_default();
                c.stop();
                eprintln!("cadrs: {peer}'s kernel: {} ({e})", why::LOST);
                let why = why::LOST.to_string();
                self.retry_elsewhere = Some((Instant::now() + RETRY_ELSEWHERE, why.clone()));
                self.set_up(false);
                return Failure::Unavailable(why);
            }
            let how = self.conn.take().map_or_else(|| e.to_string(), Conn::stop);
            eprintln!("cadrs: the geometry kernel process ended ({how}); the next request starts a new one");
            Failure::Crashed { computing, why: how }
        })
    }

    /// A rebuild; `Err` when another peer's kernel couldn't do it, or did it without what only
    /// this machine has ([`Self::rebuild_here_only`]).
    fn rebuild(&mut self, features: Vec<Feature>, persist: bool) -> Result<Build, String> {
        let derived: Vec<crate::ids::FeatureId> = features
            .iter()
            .filter(|f| matches!(f.kind, crate::document::FeatureKind::Derived(_)))
            .map(|f| f.id)
            .collect();
        let b = self.rebuild_once(features, persist)?;
        if let (Place::Peer(_), Some(why)) = (&self.place, Self::rebuild_here_only(&b, &derived)) {
            return Err(why.to_string());
        }
        Ok(b)
    }

    /// Why another peer's build isn't the one this machine would make, though both build
    /// geometry alike: a Derived feature failed there (its source may be in another of this
    /// person's documents, which that peer hasn't). Other failures are the document's, and the
    /// same here. (Its kernel failing comes as no answer, [`Self::failed`].)
    fn rebuild_here_only(b: &Build, derived: &[crate::ids::FeatureId]) -> Option<&'static str> {
        b.errors
            .iter()
            .any(|(id, _)| derived.contains(id))
            .then_some(why::NOT_HERE)
    }

    fn rebuild_once(&mut self, features: Vec<Feature>, persist: bool) -> Result<Build, String> {
        let request = Request::Rebuild {
            features: Features::of(features),
            persist,
        };
        let Request::Rebuild {
            features: Features { list: features, .. },
            ..
        } = &request
        else {
            unreachable!()
        };
        // A reply whose meshes can't be read is asked for once more, the kernel process told
        // to send every mesh whole: one lost mesh must not fail every rebuild after it.
        let mut asked_again = false;
        let mut crashes = 0;
        while crashes < MAX_CRASHES {
            match self.call(&request) {
                Ok(Event::Rebuilt(b, solids)) => {
                    let mut b = Arc::unwrap_or_clone(b);
                    let restored = match self.conn.as_mut() {
                        Some(c) => {
                            let r = c.solids.restore(&mut b, solids, recent());
                            c.forget |= r.is_err();
                            r
                        }
                        None => Err("the geometry kernel stopped".into()),
                    };
                    if let Err(e) = restored {
                        if !asked_again && self.conn.is_some() {
                            asked_again = true;
                            continue;
                        }
                        return self.failed(features, &e);
                    }
                    lock_recent().settle(&mut b);
                    return Ok(b);
                }
                Ok(_) => {
                    return self.failed(features, "The geometry kernel answered something else");
                }
                // Ask again, without the feature it crashed on.
                Err(Failure::Crashed {
                    computing: Some(key),
                    ..
                }) => {
                    crashes += 1;
                    if !self.poisoned.contains(&key) {
                        self.poisoned.push(key);
                    }
                    if let Ok(mut p) = CRASHED_ON.lock()
                        && !p.contains(&key)
                    {
                        p.push(key);
                    }
                }
                Err(Failure::Crashed {
                    computing: None,
                    why,
                }) => {
                    return self.failed(features, &format!("The geometry kernel stopped: {why}"));
                }
                Err(Failure::Unavailable(why)) => return Err(why),
            }
        }
        self.failed(features, "The geometry kernel crashed too many times")
    }

    /// A rebuild the kernel couldn't do (`why`): this machine's fails its features; another
    /// peer's is no answer (the race takes this machine's).
    fn failed(&self, features: &[Feature], why: &str) -> Result<Build, String> {
        match self.place {
            Place::Peer(_) => Err(why::NO_KERNEL.to_string()),
            Place::Here(_) => Ok(Build::failed(features, why)),
        }
    }

    /// Does `work`, stopping early once `stop` is set.
    fn work(&mut self, work: Work, stop: Arc<std::sync::atomic::AtomicBool>) -> Answer {
        let stopped = stop.load(Ordering::Relaxed);
        match work {
            Work::Rebuild {
                features,
                ticket,
                persist,
            } => {
                if stopped {
                    return Answer::Built(Box::new(Build {
                        stopped: true,
                        ..Build::default()
                    }));
                }
                self.ticket = ticket;
                self.stop = Some(stop);
                // (A list of its own to send: on this thread, not the caller's.)
                let build = self.rebuild(features.to_vec(), persist);
                self.stop = None;
                match build {
                    Ok(b) => Answer::Built(Box::new(b)),
                    Err(why) => Answer::Unavailable(why),
                }
            }
            Work::Export { features, request } => {
                if stopped {
                    return Answer::Skipped;
                }
                match self.call(&Request::Export {
                    features: Features::of(features.to_vec()),
                    request,
                }) {
                    Ok(Event::Exported(r)) => Answer::Exported(r),
                    Ok(_) => {
                        Answer::Exported(Err("The geometry kernel answered something else".into()))
                    }
                    Err(Failure::Unavailable(why)) => Answer::Unavailable(why),
                    Err(_) => {
                        Answer::Exported(Err("The geometry kernel crashed while exporting".into()))
                    }
                }
            }
            Work::Project { features, request } => {
                if stopped {
                    return Answer::Skipped;
                }
                self.stop = Some(stop);
                let out = match self.call(&Request::Project {
                    features: Features::of(features.to_vec()),
                    request,
                }) {
                    Ok(Event::Projected(r)) => Answer::Projected(r),
                    Ok(_) => {
                        Answer::Projected(Err("The geometry kernel answered something else".into()))
                    }
                    Err(Failure::Unavailable(why)) => Answer::Unavailable(why),
                    Err(_) => Answer::Projected(Err(
                        "The geometry kernel crashed while projecting the view".into(),
                    )),
                };
                self.stop = None;
                out
            }
            Work::ProjectAssembly { state, request } => {
                if stopped {
                    return Answer::Skipped;
                }
                self.stop = Some(stop);
                let out = match self.call(&Request::ProjectAssembly {
                    state: (*state).clone(),
                    request,
                }) {
                    Ok(Event::Projected(r)) => Answer::Projected(r),
                    Ok(_) => {
                        Answer::Projected(Err("The geometry kernel answered something else".into()))
                    }
                    Err(Failure::Unavailable(why)) => Answer::Unavailable(why),
                    Err(_) => Answer::Projected(Err(
                        "The geometry kernel crashed while projecting the assembly".into(),
                    )),
                };
                self.stop = None;
                out
            }
            Work::Task { name, input } => match self.call(&Request::Task {
                name: name.into(),
                input,
            }) {
                Ok(Event::TaskDone(Ok(o))) => Answer::TaskDone(Some(o)),
                _ => Answer::TaskDone(None),
            },
            Work::Ahead {
                features,
                upto,
                jobs,
                deliver,
            } => {
                // None: only to see whether the peer is there again ([`probe_ahead_lanes`]).
                if jobs.is_empty() {
                    let _ = self.connect();
                    return Answer::Skipped;
                }
                let left: Arc<Mutex<HashSet<u64>>> =
                    Arc::new(Mutex::new(jobs.iter().map(|j| j.id).collect()));
                let why = if stopped || upto as usize > features.len() {
                    "not needed any more".to_string()
                } else {
                    let (d, l) = (deliver.clone(), left.clone());
                    self.on_ahead = Some(Box::new(move |id, done| {
                        if l.lock().is_ok_and(|mut l| l.remove(&id)) {
                            d(id, done);
                        }
                    }));
                    self.stop = Some(stop);
                    let r = self.call(&Request::Ahead {
                        features: Features::of(features[..upto as usize].to_vec()),
                        jobs,
                    });
                    self.stop = None;
                    self.on_ahead = None;
                    match r {
                        Ok(Event::AheadAll) => "not computed there".into(),
                        Ok(_) => "the peer's kernel answered something else".into(),
                        Err(Failure::Unavailable(why) | Failure::Crashed { why, .. }) => why,
                    }
                };
                let left: Vec<u64> = left
                    .lock()
                    .map(|mut l| l.drain().collect())
                    .unwrap_or_default();
                for id in left {
                    deliver(id, Err(why.clone()));
                }
                Answer::Skipped
            }
            Work::Run(f) => {
                let r = self.local.get_or_insert_with(Rebuilder::new);
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(r))).is_err() {
                    self.local = None;
                }
                Answer::Skipped
            }
        }
    }
}

/// A job as a lane does it ([`Job`] without its reply).
enum Work {
    Rebuild {
        features: Arc<[Feature]>,
        ticket: u64,
        persist: bool,
    },
    Export {
        features: Arc<[Feature]>,
        request: StepRequest,
    },
    Project {
        features: Arc<[Feature]>,
        request: crate::views::ViewRequest,
    },
    ProjectAssembly {
        state: Arc<crate::drawing_assembly::AssemblyState>,
        request: crate::views::ViewRequest,
    },
    /// Only here: other crates' tasks aren't covered by the geometry fingerprint.
    Task { name: &'static str, input: Vec<u8> },
    /// Only here: a closure can't be sent.
    Run(Box<dyn FnOnce(&mut Rebuilder) + Send>),
    /// Only on a peer: features this machine's kernel process sent out ([`Event::Offload`]),
    /// each answer delivered as it comes.
    Ahead {
        features: Arc<[Feature]>,
        upto: u32,
        jobs: Vec<AheadJob>,
        deliver: Deliver,
    },
}

/// Where a peer's answer for a feature sent out goes (back to the kernel process that sent it).
type Deliver = Arc<dyn Fn(u64, Result<AheadDone, String>) + Send + Sync>;

impl Work {
    /// The same work for another lane (`None`: it is this machine's only). An export or a
    /// drawing view with a Derived feature stays here (its source may be in another of this
    /// person's documents, and a peer's answer without it could look whole), and so does an
    /// assembly's drawing view (every Part Studio of the assembly would go whole each time).
    fn again(&self) -> Option<Work> {
        let derived = |f: &[Feature]| {
            f.iter()
                .any(|f| matches!(f.kind, crate::document::FeatureKind::Derived(_)))
        };
        Some(match self {
            Work::Rebuild {
                features,
                ticket,
                persist,
            } => Work::Rebuild {
                features: features.clone(),
                ticket: *ticket,
                persist: *persist,
            },
            Work::Export { features, request } if !derived(features) => Work::Export {
                features: features.clone(),
                request: request.clone(),
            },
            Work::Project { features, request } if !derived(features) => Work::Project {
                features: features.clone(),
                request: request.clone(),
            },
            Work::Export { .. }
            | Work::Project { .. }
            | Work::ProjectAssembly { .. }
            | Work::Task { .. }
            | Work::Run(_)
            | Work::Ahead { .. } => return None,
        })
    }
}

/// What a lane did.
enum Answer {
    Built(Box<Build>),
    Exported(Result<Vec<StepFile>, String>),
    Projected(Result<Arc<crate::views::ViewGeometry>, String>),
    TaskDone(Option<Vec<u8>>),
    /// Nothing to answer (stopped before it began, or a closure run).
    Skipped,
    /// Another peer's kernel couldn't do it, and why.
    Unavailable(String),
}

/// A job some lanes do at once ([`run_lanes`]): the first good answer is the job's, and the
/// other lanes are told to stop.
struct Race {
    state: Mutex<RaceState>,
    /// Set once a lane has answered: the others stop.
    stop: Arc<std::sync::atomic::AtomicBool>,
}

struct RaceState {
    deliver: Option<Box<dyn FnOnce(Answer) + Send>>,
    /// The work for this machine's lane if the peer can't do it ([`compute_here_too`] off).
    fallback: Option<(mpsc::Sender<LaneJob>, Work)>,
    /// Lanes yet to answer.
    waiting: usize,
    /// A peer that couldn't do it, and why.
    unavailable: Option<(String, String)>,
    ticket: Option<u64>,
    /// A peer had it too: where it was done is news ([`compute_status`]).
    raced: bool,
    /// When it began, and its Part Studio ([`affinity`]): how long it took is kept ([`took`]).
    started: Instant,
    key: u128,
    /// The stop of this machine's lane: set with the job's until an answer is in (a peer's
    /// answer doesn't stop it, [`forward_stop`]), then only by a newer job of its kind.
    here_stop: Arc<std::sync::atomic::AtomicBool>,
}

/// Sets each race's `here_stop` when its job is stopped before an answer is in ([`Race::stop`],
/// the job's own): one thread, looking every 10 ms while any race is undecided.
fn forward_stop(race: &Arc<Race>) {
    static FORWARD: OnceLock<Mutex<mpsc::Sender<std::sync::Weak<Race>>>> = OnceLock::new();
    let tx = FORWARD.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<std::sync::Weak<Race>>();
        let _ = std::thread::Builder::new()
            .name("cadrs-kernel-stops".into())
            .spawn(move || {
                let mut open: Vec<std::sync::Weak<Race>> = Vec::new();
                loop {
                    let got = if open.is_empty() {
                        rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    } else {
                        rx.recv_timeout(Duration::from_millis(10))
                    };
                    match got {
                        Ok(r) => open.push(r),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    open.retain(|r| {
                        let Some(r) = r.upgrade() else {
                            return false;
                        };
                        let Ok(s) = r.state.lock() else {
                            return false;
                        };
                        if s.deliver.is_none() {
                            // Decided: this machine's lane finishes (its session is then
                            // ready for the tasks only it does), unless a newer job stops it.
                            return false;
                        }
                        if r.stop.load(Ordering::Relaxed) {
                            s.here_stop.store(true, Ordering::Relaxed);
                            return false;
                        }
                        true
                    });
                }
            });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send(Arc::downgrade(race));
    }
}

/// How long the last job about each Part Studio took ([`affinity`]'s key), for the time a peer
/// has before this machine starts on it too ([`watch`]).
static TOOK: Mutex<Option<HashMap<u128, Duration>>> = Mutex::new(None);

fn took(key: u128) -> Option<Duration> {
    TOOK.lock().ok()?.as_ref()?.get(&key).copied()
}

/// How long a peer has, alone, for a job about `key` before this machine starts on it too: a
/// peer that is connected but stuck can't hold the work up for longer.
fn deadline(key: u128) -> Duration {
    Duration::from_secs(5) + took(key).unwrap_or_default() * 3
}

/// Starts each race's work here once its deadline passes without an answer
/// ([`Race::start_here`]): one thread for them all.
fn watch(race: &Arc<Race>, at: Instant) {
    type Watched = (Instant, std::sync::Weak<Race>);
    static WATCH: OnceLock<Mutex<mpsc::Sender<Watched>>> = OnceLock::new();
    let tx = WATCH.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Watched>();
        let _ = std::thread::Builder::new()
            .name("cadrs-kernel-watch".into())
            .spawn(move || {
                let mut due: Vec<Watched> = Vec::new();
                loop {
                    let next = due.iter().map(|d| d.0).min();
                    let got = match next {
                        Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
                        None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                    };
                    match got {
                        Ok(w) => due.push(w),
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    let now = Instant::now();
                    due.retain(|(at, race)| {
                        if *at > now {
                            return true;
                        }
                        if let Some(race) = race.upgrade() {
                            race.start_here();
                        }
                        false
                    });
                }
            });
        Mutex::new(tx)
    });
    if let Ok(tx) = tx.lock() {
        let _ = tx.send((at, Arc::downgrade(race)));
    }
}

impl Race {
    /// The answer of the lane on `peer` (`None`: here).
    /// The work this machine left to the peer, here after all (it couldn't, or took too long:
    /// both go on, and the first good answer is taken).
    fn start_here(self: &Arc<Self>) {
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        if s.deliver.is_none() {
            return;
        }
        let Some((here, work)) = s.fallback.take() else {
            return;
        };
        s.waiting += 1;
        let here_stop = s.here_stop.clone();
        drop(s);
        let r = self.clone();
        let job = LaneJob {
            work,
            stop: here_stop,
            answer: Box::new(move |a| r.answer(None, a)),
        };
        if let Err(e) = here.send(job) {
            (e.0.answer)(Answer::Skipped);
        }
    }

    fn answer(self: &Arc<Self>, peer: Option<&str>, answer: Answer) {
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        s.waiting = s.waiting.saturating_sub(1);
        if let (Answer::Unavailable(why), Some(peer)) = (&answer, peer) {
            s.unavailable = Some((peer.to_string(), why.clone()));
        }
        // A peer's stopped rebuild is no answer: here goes on. (Nor is one it built without
        // what only this machine has, [`Remote::rebuild_here_only`]: that comes Unavailable.)
        // A peer's export or drawing view that failed isn't one either: here's is waited for.
        let good = match &answer {
            Answer::Unavailable(_) | Answer::Skipped => false,
            Answer::Built(b) => peer.is_none() || !b.stopped,
            Answer::Exported(r) => peer.is_none() || r.is_ok(),
            Answer::Projected(r) => peer.is_none() || r.is_ok(),
            Answer::TaskDone(_) => true,
        };
        if good && let Some(deliver) = s.deliver.take() {
            self.stop.store(true, Ordering::Relaxed);
            if let Ok(mut t) = TOOK.lock() {
                let t = t.get_or_insert_with(HashMap::new);
                if t.len() > 4096 {
                    t.clear();
                }
                t.insert(s.key, s.started.elapsed());
            }
            if s.raced {
                set_status(match (peer, s.unavailable.take()) {
                    (Some(peer), _) => ComputeStatus::Elsewhere {
                        peer: peer.to_string(),
                    },
                    (None, Some((peer, why))) => ComputeStatus::Unreachable { peer, why },
                    (None, None) => ComputeStatus::Here,
                });
            }
            if let Some(t) = s.ticket {
                super::end_lanes(t);
            }
            drop(s);
            deliver(answer);
        } else if s.deliver.is_some() && s.fallback.is_some() {
            // The peer couldn't: here after all.
            drop(s);
            self.start_here();
        } else if s.waiting == 0 {
            // (Nobody had an answer: the reply is dropped, as a skipped job's was.)
            s.deliver = None;
            if let Some(t) = s.ticket {
                super::end_lanes(t);
            }
        }
    }
}

/// A job for a lane: the work, its stop, and what to do with its answer.
struct LaneJob {
    work: Work,
    stop: Arc<std::sync::atomic::AtomicBool>,
    answer: Box<dyn FnOnce(Answer) + Send>,
}

/// Whether a lane's peer was reached the last time it was tried, and if not, since when.
#[derive(Default)]
struct Reach(Mutex<Option<Instant>>);

impl Reach {
    fn is_up(&self) -> bool {
        self.0.lock().map(|d| d.is_none()).unwrap_or(true)
    }

    /// Reached last time, or not for [`RETRY_ELSEWHERE`] (a job tries it again: one not
    /// connected fails at once, and the work is done here).
    fn worth_trying(&self) -> bool {
        self.0
            .lock()
            .map(|d| d.is_none_or(|at| at.elapsed() >= RETRY_ELSEWHERE))
            .unwrap_or(true)
    }

    /// Notes it reached or not; whether it was the other before.
    fn set(&self, up: bool) -> bool {
        let Ok(mut d) = self.0.lock() else {
            return false;
        };
        let was = d.is_none();
        *d = if up { None } else { Some(Instant::now()) };
        was != up
    }
}

/// A lane's thread, and the peer it is (with the [`compute_elsewhere`] call that named it).
struct Lane {
    tx: mpsc::Sender<LaneJob>,
    peer: Option<(String, u64)>,
    /// Its peer was reached the last time it was tried (a peer that wasn't is home to no Part
    /// Studio until it is again, [`pinned`]).
    up: Arc<Reach>,
}

fn spawn_lane(place: Place) -> Lane {
    let peer = match &place {
        Place::Here(_) => None,
        Place::Peer(e) => Some((e.peer.clone(), e.generation)),
    };
    let (tx, rx) = mpsc::channel::<LaneJob>();
    let up: Arc<Reach> = Arc::default();
    let lane_up = up.clone();
    let name = if peer.is_some() {
        "cadrs-kernel-peer"
    } else {
        "cadrs-kernel-here"
    };
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut remote = Remote::new(place);
            remote.up = lane_up;
            while let Ok(job) = rx.recv() {
                let answer = remote.work(job.work, job.stop);
                (job.answer)(answer);
            }
            if let Some(c) = remote.conn.take() {
                c.stop();
            }
        })
        .expect("failed to start a kernel lane");
    Lane { tx, peer, up }
}

/// Where a job about `key` goes besides here: its home, of the peers reached ([`Lane::up`]),
/// by rendezvous hashing: the same on every machine that lists the same peers, so a Part
/// Studio is always computed by the same one, whose kernel process for this machine keeps it,
/// and whose snapshots serve every editor. `None`: no peer reached.
///
/// (This machine is never the home: two coworkers who list each other each ask the other for
/// every Part Studio and race their own, so the one each is editing comes from whichever
/// machine has it ready first.)
fn pinned(key: u128, peers: &[Lane]) -> Option<&Lane> {
    let weight = |name: &str| {
        use std::hash::{Hash, Hasher};
        // (A fixed hash, the same on every machine.)
        let mut h = Fnv64::default();
        key.hash(&mut h);
        Some(name).hash(&mut h);
        h.finish()
    };
    peers
        .iter()
        .filter(|l| l.up.worth_trying())
        .filter_map(|l| Some((weight(&l.peer.as_ref()?.0), l)))
        .max_by_key(|(w, _)| *w)
        .map(|(_, l)| l)
}

/// The peer that is home to the Part Studio of `features` (its cadrs ID) while every peer
/// listed is reached, as [`run_lanes`] chooses it; `None`: no peer listed.
pub fn home_of(features: &[Feature]) -> Option<String> {
    let listed = ELSEWHERE.lock().map(|e| e.0.clone()).ok()?;
    let lanes: Vec<Lane> = listed
        .into_iter()
        .map(|e| Lane {
            tx: mpsc::channel().0,
            peer: Some((e.peer, e.generation)),
            up: Arc::default(),
        })
        .collect();
    pinned(affinity(features), &lanes).and_then(|l| Some(l.peer.clone()?.0))
}

/// FNV-1a: a hash that is the same on every machine and every run (std's isn't promised to be).
struct Fnv64(u64);

impl Default for Fnv64 {
    fn default() -> Self {
        Fnv64(0xcbf2_9ce4_8422_2325)
    }
}

impl std::hash::Hasher for Fnv64 {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// What pins a feature list to a lane: its first feature (its Part Studio's, the same on every
/// collaborator's machine while that feature stays).
fn affinity(features: &[Feature]) -> u128 {
    features.first().map_or(0, |f| f.id.0.as_u128())
}

/// The worker with the kernel in processes of its own (see [`super::worker`]): a lane for this
/// machine's kernel process, and one for each peer [`compute_elsewhere`] lists. A rebuild, an
/// export or a drawing view goes to this machine's lane and, at the same time, to the lane of
/// the peer its Part Studio is pinned to ([`pinned`]); the first good answer is the job's and
/// the other lane stops. So a peer never makes the work slower than this machine alone (a
/// quick edit is done here while the far side is still reading it), and a heavy one, or one
/// that peer has done already, comes from there. Part Studios pinned to different peers go on
/// side by side. Tasks and closures are this machine's only.
pub(super) fn run_remote(rx: mpsc::Receiver<Job>) {
    let Some(launch) = LAUNCH.get().cloned() else {
        return super::run(rx);
    };
    run_lanes(rx, launch);
}

fn run_lanes(rx: mpsc::Receiver<Job>, launch: Launch) {
    let here = spawn_lane(Place::Here(launch));
    let mut peers: Vec<Lane> = Vec::new();
    let mut generation = 0;
    // This machine's lane's stop for the jobs it was given, and their races: any newer job but
    // a task stops those a peer already answered (finishing one only readies this machine's
    // session for tasks, and mustn't hold up other work). (A job superseded by a newer edit is
    // stopped by its own stop, [`forward_stop`]; several of one Part Studio, a drawing's
    // views, are all wanted.)
    let mut here_stops: Vec<(Arc<std::sync::atomic::AtomicBool>, Weak<Race>)> = Vec::new();
    while let Ok(job) = rx.recv() {
        let kind: u8 = match &job {
            Job::Rebuild { .. } => 0,
            Job::Export { .. } => 1,
            Job::Project { .. } => 2,
            Job::ProjectAssembly { .. } => 3,
            _ => 4,
        };
        // The peers listed now (a list changed: the lanes of the old one end with their work).
        let (listed, g) = ELSEWHERE
            .lock()
            .map(|e| (e.0.clone(), e.1))
            .unwrap_or_default();
        if g != generation {
            generation = g;
            // Each peer has a second lane (a kernel process of its own there) for the features
            // this machine's rebuilds send out, which go on while the first races a whole
            // rebuild.
            let ahead: Vec<AheadLane> = listed
                .iter()
                .map(|e| {
                    let lane = spawn_lane(Place::Peer(e.clone()));
                    AheadLane {
                        tx: lane.tx,
                        up: lane.up,
                        probed: None,
                    }
                })
                .collect();
            if let Ok(mut l) = AHEAD_LANES.lock() {
                *l = ahead;
            }
            ahead_lanes_changed();
            peers = listed
                .into_iter()
                .map(|e| spawn_lane(Place::Peer(e)))
                .collect();
            if peers.is_empty() {
                set_status(ComputeStatus::Here);
            }
        }
        let (work, stop, deliver, ticket, key): (Work, _, Box<dyn FnOnce(Answer) + Send>, _, _) =
            match job {
                Job::Rebuild {
                    features,
                    ticket,
                    reply,
                    cancelled,
                    persist,
                } => {
                    let key = affinity(&features);
                    (
                        Work::Rebuild {
                            features,
                            ticket,
                            persist,
                        },
                        cancelled,
                        Box::new(move |a| {
                            if let Answer::Built(b) = a {
                                let _ = reply.send(Arc::new(*b));
                            }
                        }),
                        Some(ticket),
                        key,
                    )
                }
                Job::Export {
                    features,
                    request,
                    reply,
                } => {
                    let key = affinity(&features);
                    (
                        Work::Export {
                            features: features.into(),
                            request,
                        },
                        Arc::default(),
                        Box::new(move |a| {
                            if let Answer::Exported(r) = a {
                                let _ = reply.send(r);
                            }
                        }),
                        None,
                        key,
                    )
                }
                Job::Project {
                    features,
                    request,
                    reply,
                    cancelled,
                } => {
                    let key = affinity(&features);
                    (
                        Work::Project {
                            features: features.into(),
                            request: *request,
                        },
                        cancelled,
                        Box::new(move |a| {
                            if let Answer::Projected(r) = a {
                                let _ = reply.send(r);
                            }
                        }),
                        None,
                        key,
                    )
                }
                Job::ProjectAssembly {
                    state,
                    request,
                    reply,
                    cancelled,
                } => (
                    Work::ProjectAssembly {
                        state: Arc::new(*state),
                        request: *request,
                    },
                    cancelled,
                    Box::new(move |a| {
                        if let Answer::Projected(r) = a {
                            let _ = reply.send(r);
                        }
                    }),
                    None,
                    0,
                ),
                Job::Task { name, input, done } => (
                    Work::Task { name, input },
                    Arc::default(),
                    Box::new(move |a| {
                        done(match a {
                            Answer::TaskDone(out) => out,
                            _ => None,
                        })
                    }),
                    None,
                    0,
                ),
                Job::Run(f) => (Work::Run(f), Arc::default(), Box::new(|_| {}), None, 0),
            };
        // (`CADRS_COMPUTE_WHOLE=0`: whole jobs stay here, only features go out, to compare.)
        let whole = std::env::var("CADRS_COMPUTE_WHOLE").map_or(true, |v| v != "0");
        probe_ahead_lanes();
        let peer = work
            .again()
            .filter(|_| whole)
            .and_then(|again| pinned(key, &peers).map(|lane| (lane, again)));
        let here_too = peer.is_none() || HERE_TOO.load(Ordering::Relaxed);
        let (work, fallback) = if here_too {
            (Some(work), None)
        } else {
            (None, Some((here.tx.clone(), work)))
        };
        let watched = fallback.is_some();
        // Raced with no peer (P2P off, or work only this machine does): the job's own stop, as
        // it was before races, at once.
        let here_stop: Arc<std::sync::atomic::AtomicBool> = match peer {
            None => stop.clone(),
            Some(_) => Arc::default(),
        };
        if kind < 4 {
            here_stops.retain(|(stop, race)| {
                let decided = race
                    .upgrade()
                    .is_none_or(|r| r.state.lock().is_ok_and(|s| s.deliver.is_none()));
                if decided {
                    stop.store(true, Ordering::Relaxed);
                }
                !decided
            });
        }
        let race = Arc::new(Race {
            state: Mutex::new(RaceState {
                deliver: Some(deliver),
                fallback,
                waiting: usize::from(here_too) + usize::from(peer.is_some()),
                unavailable: None,
                ticket,
                raced: peer.is_some(),
                started: Instant::now(),
                key,
                here_stop: here_stop.clone(),
            }),
            stop: stop.clone(),
        });
        if peer.is_some() {
            forward_stop(&race);
            if kind < 4 {
                here_stops.push((here_stop.clone(), Arc::downgrade(&race)));
            }
        }
        // Left to the peer: this machine starts too if it hasn't answered in time.
        if watched {
            watch(&race, Instant::now() + deadline(key));
        }
        if let Some((lane, again)) = peer {
            let (r, name) = (race.clone(), lane.peer.as_ref().map(|p| p.0.clone()));
            let sent = lane.tx.send(LaneJob {
                work: again,
                stop: stop.clone(),
                answer: Box::new(move |a| r.answer(name.as_deref(), a)),
            });
            if let Err(e) = sent {
                (e.0.answer)(Answer::Unavailable("its lane ended".into()));
            }
        }
        if let Some(work) = work {
            let r = race.clone();
            let _ = here.tx.send(LaneJob {
                work,
                stop: here_stop,
                answer: Box::new(move |a| r.answer(None, a)),
            });
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Features computed ahead on other peers (P2P compute, issue #146)

/// The peers' lanes for features sent out ([`run_lanes`]), in [`compute_elsewhere`]'s order.
static AHEAD_LANES: Mutex<Vec<AheadLane>> = Mutex::new(Vec::new());

struct AheadLane {
    tx: mpsc::Sender<LaneJob>,
    /// Its peer was reached the last time it was tried ([`Lane::up`]).
    up: Arc<Reach>,
    /// When it was last tried while down ([`probe_ahead_lanes`]).
    probed: Option<Instant>,
}

/// The kernel process here is told how many peers compute features ahead for it: those reached
/// ([`AheadLane::up`]).
fn ahead_lanes_changed() {
    let up = AHEAD_LANES
        .lock()
        .map(|l| l.iter().filter(|l| l.up.is_up()).count())
        .unwrap_or(0);
    set_config(|c| c.offload = up as u32);
}

/// Tries again, now and then ([`RETRY_ELSEWHERE`]), the peers not reached for features ahead:
/// none is sent to them meanwhile, so nothing else would.
fn probe_ahead_lanes() {
    let Ok(mut lanes) = AHEAD_LANES.lock() else {
        return;
    };
    let now = Instant::now();
    for lane in lanes.iter_mut() {
        if lane.up.is_up()
            || lane
                .probed
                .is_some_and(|at| now.duration_since(at) < RETRY_ELSEWHERE)
        {
            continue;
        }
        lane.probed = Some(now);
        let _ = lane.tx.send(LaneJob {
            work: Work::Ahead {
                features: Arc::from(Vec::new()),
                upto: 0,
                jobs: Vec::new(),
                deliver: Arc::new(|_, _| {}),
            },
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            answer: Box::new(|_| {}),
        });
    }
}

/// Sends features this machine's kernel process sent out to the `lane`th peer of those reached
/// (each answer to `deliver`; none: each answered at once, so they are computed here).
fn route_offload(
    lane: u32,
    features: Arc<[Feature]>,
    upto: u32,
    jobs: Vec<AheadJob>,
    deliver: Deliver,
    stop: Arc<std::sync::atomic::AtomicBool>,
) {
    let tx = AHEAD_LANES.lock().ok().and_then(|l| {
        let up: Vec<&AheadLane> = l.iter().filter(|l| l.up.is_up()).collect();
        let n = up.len();
        (n > 0).then(|| up[lane as usize % n].tx.clone())
    });
    let ids: Vec<u64> = jobs.iter().map(|j| j.id).collect();
    let refused = |deliver: &Deliver| {
        for id in &ids {
            deliver(*id, Err("no peer to compute it".into()));
        }
    };
    let Some(tx) = tx else {
        return refused(&deliver);
    };
    let job = LaneJob {
        work: Work::Ahead {
            features,
            upto,
            jobs,
            deliver: deliver.clone(),
        },
        stop,
        answer: Box::new(|_| {}),
    };
    if tx.send(job).is_err() {
        refused(&deliver);
    }
}

/// In this machine's kernel process: how many peers compute features ahead for it (as the app
/// configured it).
static OFFLOAD_LANES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What a trip to a peer costs besides the computing (a moving average, in ns; 0 before one is
/// measured, [`offload_trip`]): features that took less than twice it stay here.
static OFFLOAD_TRIP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A trip to a peer, taken until one is measured.
const TRIP_UNMEASURED: Duration = Duration::from_millis(5);

/// How long an answer is waited for to measure the trip (one later is dropped unmeasured).
const TRIP_WITHIN: Duration = Duration::from_secs(60);

/// Where the answer for each feature sent out goes (none once the rebuild is done with it,
/// [`offloads_ended`]: the answer then only measures the trip), and when it was sent.
type Answers = HashMap<u64, (Option<mpsc::Sender<Result<AheadDone, String>>>, Instant)>;

/// The features sent out that have no answer yet, by offload id.
static OFFLOADS: Mutex<Option<Answers>> = Mutex::new(None);

/// How many peers compute features ahead for this kernel process (0 outside one, or with none).
pub(super) fn offload_lanes() -> u32 {
    #[cfg(all(test, feature = "brep"))]
    if tests_offload::ON.get() {
        return 2;
    }
    OFFLOAD_LANES.load(Ordering::Relaxed)
}

/// What a trip to a peer costs ([`OFFLOAD_TRIP`]).
pub(super) fn offload_trip() -> Duration {
    match OFFLOAD_TRIP.load(Ordering::Relaxed) {
        0 => TRIP_UNMEASURED,
        ns => Duration::from_nanos(ns),
    }
}

/// Sends `jobs` to the `lane`th peer (through the app, [`Event::Offload`]): where each one's
/// answer comes, in order.
pub(super) fn offload(
    lane: u32,
    features: &[Feature],
    upto: u32,
    jobs: Vec<AheadJob>,
) -> Vec<mpsc::Receiver<Result<AheadDone, String>>> {
    #[cfg(all(test, feature = "brep"))]
    if tests_offload::ON.get() {
        return tests_offload::answer(&features[..upto as usize], jobs);
    }
    let _ = features;
    let now = Instant::now();
    let mut out = Vec::with_capacity(jobs.len());
    if let Ok(mut o) = OFFLOADS.lock() {
        let o = o.get_or_insert_with(HashMap::new);
        o.retain(|_, (_, sent)| now.duration_since(*sent) < TRIP_WITHIN);
        for j in &jobs {
            let (tx, rx) = mpsc::channel();
            o.insert(j.id, (Some(tx), now));
            out.push(rx);
        }
    }
    emit(&Event::Offload { lane, upto, jobs });
    out
}

/// The features sent out as `ids` are done with: a late answer only measures the trip.
pub(super) fn offloads_ended(ids: &[u64]) {
    if let Ok(mut o) = OFFLOADS.lock()
        && let Some(o) = o.as_mut()
    {
        for id in ids {
            if let Some(a) = o.get_mut(id) {
                a.0 = None;
            }
        }
    }
}

/// Features that crashed a kernel process on any lane (their cache keys, in order): each
/// connection tells its kernel those it hasn't yet ([`Conn::sync`]).
static CRASHED_ON: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// A peer's answer for a feature sent out ([`Request::Offloaded`]).
fn offloaded(id: u64, done: Result<AheadDone, String>) {
    let Some((tx, sent)) = OFFLOADS
        .lock()
        .ok()
        .and_then(|mut o| o.as_mut()?.remove(&id))
    else {
        return;
    };
    if let Ok(d) = &done {
        let trip = sent
            .elapsed()
            .as_nanos()
            .saturating_sub(u128::from(d.nanos)) as u64;
        let was = OFFLOAD_TRIP.load(Ordering::Relaxed);
        let avg = if was == 0 { trip } else { (was * 3 + trip) / 4 };
        OFFLOAD_TRIP.store(avg.max(1), Ordering::Relaxed);
    }
    if let Some(tx) = tx {
        let _ = tx.send(done);
    }
}

// ---------------------------------------------------------------------------------------------
// Another peer's kernel (P2P compute, issue #146)

/// Opens a stream to another peer's kernel: the far end is that peer's [`serve`]. The app's
/// (`cadrs_net::compute`) is a connection over the peer-to-peer network, relayed through a
/// socket on this machine's loopback interface. It should fail at once when the peer isn't
/// connected (the work goes on here meanwhile), not wait for it.
pub type Connect = Arc<dyn Fn() -> io::Result<TcpStream> + Send + Sync>;

/// A peer [`compute_elsewhere`] lists.
#[derive(Clone)]
struct Elsewhere {
    connect: Connect,
    /// What it is called (its cadrs ID), for [`compute_status`].
    peer: String,
    /// Which call of [`compute_elsewhere`] set it: a connection made for another one ends.
    generation: u64,
}

/// The peers listed, and which call of [`compute_elsewhere`] listed them.
static ELSEWHERE: Mutex<(Vec<Elsewhere>, u64)> = Mutex::new((Vec::new(), 0));

/// Kernel work goes to other peers from the next job on, each reached through its `connect`
/// and named by its cadrs ID, while they answer; none: all of it here again. Connections to
/// peers no longer listed end.
pub fn compute_elsewhere(to: Vec<(Connect, String)>) {
    if let Ok(mut e) = ELSEWHERE.lock() {
        e.1 += 1;
        let generation = e.1;
        e.0 = to
            .into_iter()
            .map(|(connect, peer)| Elsewhere {
                connect,
                peer,
                generation,
            })
            .collect();
    }
    if !enabled() {
        // (In-process kernels go nowhere else.)
        set_status(ComputeStatus::Here);
    }
}

/// Where kernel work went last ([`compute_elsewhere`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ComputeStatus {
    /// This machine's kernel.
    #[default]
    Here,
    /// The kernel of the peer named.
    Elsewhere { peer: String },
    /// The peer named was asked for but couldn't be reached, refused, or was lost: the work was
    /// done here, and the peer is tried again after a while.
    Unreachable { peer: String, why: String },
}

static STATUS: Mutex<ComputeStatus> = Mutex::new(ComputeStatus::Here);

/// Whether this machine races the peers for each job ([`compute_here_too`]).
static HERE_TOO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `true` (the default): each job a peer does is done here at the same time, and the first
/// answer is taken, so a peer never makes the work slower. `false`: only the peer does it
/// (this machine's kernel rests), and this machine does it only when that peer can't.
pub fn compute_here_too(on: bool) {
    HERE_TOO.store(on, Ordering::Relaxed);
}

fn set_status(s: ComputeStatus) {
    if let Ok(mut status) = STATUS.lock() {
        *status = s;
    }
}

/// Why another peer's kernel couldn't do the work ([`ComputeStatus::Unreachable`],
/// `cadrs_net::compute`'s refusals): fixed texts, which the app shows in the person's language
/// (one not among them is shown as it is).
pub mod why {
    /// Its *P2P Compute Provide* flag is off.
    pub const OFF: &str = "it doesn't compute for others now";
    /// This machine's cadrs ID isn't on its list.
    pub const NOT_ALLOWED: &str = "it doesn't compute for this cadrs ID";
    /// It runs another release of cadrs.
    pub const RELEASE: &str = "it runs another release of cadrs";
    /// Its build of cadrs makes geometry differently ([`super::Hello::geometry`]).
    pub const BUILD: &str = "its build of cadrs makes geometry differently";
    /// Its kernel runs in its app's process (`CADRS_KERNEL=thread`).
    pub const IN_APP: &str = "its kernel runs inside its app";
    /// It runs as many kernel processes for others as it can.
    pub const BUSY: &str = "it computes for as many as it can already";
    /// Its kernel process didn't start.
    pub const NO_KERNEL: &str = "its kernel didn't start";
    /// There is no connection to it now.
    pub const NOT_CONNECTED: &str = "not connected to it";
    /// It couldn't be reached, or didn't answer in time.
    pub const NO_ANSWER: &str = "it didn't answer";
    /// The connection to it was lost while it worked.
    pub const LOST: &str = "the connection was lost";
    /// What answered isn't a cadrs kernel.
    pub const NOT_CADRS: &str = "it isn't a cadrs kernel";
    /// This machine's network isn't running.
    pub const OFFLINE: &str = "the network isn't running";
    /// It can't build a feature whose source only this machine has (another document's).
    pub const NOT_HERE: &str = "it hasn't what a Derived feature reads";
}

/// Where kernel work went last: here, another peer, or here because that peer couldn't do it.
pub fn compute_status() -> ComputeStatus {
    STATUS.lock().map(|s| s.clone()).unwrap_or_default()
}

/// How long a peer that couldn't be reached, or was lost, is left before it is tried again.
pub const RETRY_ELSEWHERE: Duration = Duration::from_secs(5);

/// Set for a kernel process started for another peer ([`serve`]): it takes none of that peer's
/// folders, and keeps its snapshots in the one this names (this machine's; none when empty).
const SERVED_ENV: &str = "CADRS_KERNEL_SERVED";

/// The longest greeting read ([`Hello`], [`Welcome`]), so a stranger can't make either end
/// allocate.
const MAX_HELLO: u64 = 4096;

/// How long a peer has to greet, and to start a kernel process for the one that greeted it.
const HELLO_TIMEOUT: Duration = Duration::from_secs(20);

/// How many kernel processes a machine runs for other peers at once (a peer uses up to two:
/// one for its rebuilds, one for the features it sends out; `cadrs_net::compute` also bounds
/// them by peer).
pub const MAX_SERVED: usize = 12;

/// The most bytes of files another peer's requests may bring a kernel process.
const MAX_PEER_BLOBS: usize = 1 << 31;

/// The longest request another peer may send (a feature list with its files, a batch of
/// features with their parts).
const MAX_PEER_MESSAGE: u64 = 1 << 30;

/// What a kernel process for another peer answers a request it doesn't take.
const NOT_FOR_PEERS: &str = "not done for other peers";

/// How long a kernel process for another peer waits for its next request before it ends (the
/// peer starts another when it needs one).
const SERVED_IDLE: Duration = Duration::from_secs(15 * 60);

/// The bytes of a refusal, as [`serve`] would send it: for a peer refused before a kernel
/// process is thought of (too many of its kernel processes already).
pub fn refusal(why: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = write_msg(
        &mut out,
        &Welcome {
            refused: Some(why.to_string()),
        },
    );
    out
}

static SERVED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many peers this machine computes for now ([`serve`]).
pub fn serving() -> usize {
    SERVED.load(Ordering::Relaxed)
}

/// A peer's first message to another's [`serve`]: the cadrs release and the geometry it builds
/// (`CADRS_GEOMETRY_FINGERPRINT`, a hash of the kernel's and the features' source and the
/// compiler). The kernel's messages carry the document's types, and a result must be the one
/// this machine would have built, so both must be the same. (A struct of its own, not a
/// [`Request`]: any two releases read each other's.)
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct Hello {
    version: String,
    geometry: String,
}

impl Hello {
    fn ours() -> Hello {
        Hello {
            version: env!("CARGO_PKG_VERSION").into(),
            geometry: env!("CADRS_GEOMETRY_FINGERPRINT").into(),
        }
    }
}

/// [`serve`]'s answer to a [`Hello`]: its kernel process runs for this peer, or why not.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct Welcome {
    refused: Option<String>,
}

/// Greets the [`serve`] at the far end of `stream` and waits until its kernel process runs.
fn greet(stream: &TcpStream) -> io::Result<()> {
    write_msg(&mut BufWriter::new(stream), &Hello::ours())?;
    // Read unbuffered (nothing else comes before the first request) and capped.
    let body = read_capped(stream, MAX_HELLO, HELLO_TIMEOUT).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => io::Error::other(why::LOST),
        io::ErrorKind::InvalidData => io::Error::other(why::NOT_CADRS),
        _ => e,
    })?;
    match decode::<Welcome>(&body).map_err(|_| io::Error::other(why::NOT_CADRS))? {
        Welcome { refused: None } => Ok(()),
        Welcome { refused: Some(why) } => Err(io::Error::other(why)),
    }
}

/// One message from `s` of at most `cap` bytes, all of it within `within` (a peer that trickles
/// bytes can't hold the reader longer).
fn read_capped(s: &TcpStream, cap: u64, within: Duration) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + within;
    let read_all = |buf: &mut [u8]| -> io::Result<()> {
        let mut at = 0;
        while at < buf.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, why::NO_ANSWER));
            }
            s.set_read_timeout(Some(left))?;
            match (&*s).read(&mut buf[at..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => at += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    };
    let mut len = [0u8; 8];
    read_all(&mut len)?;
    let len = u64::from_le_bytes(len);
    if len > cap {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "too long"));
    }
    let mut body = vec![0u8; len as usize];
    read_all(&mut body)?;
    s.set_read_timeout(None)?;
    Ok(body)
}

/// Computes for another peer on `client` (P2P compute): reads its [`Hello`], starts a kernel
/// process of its own for it (the app's, [`use_process`]: it takes none of that peer's folders)
/// and relays between the two until either ends. `refused`: why this machine won't (it isn't
/// computing for that peer), said once the peer has greeted. Returns when the peer is done.
pub fn serve(client: TcpStream, refused: Option<String>) -> io::Result<()> {
    let refuse = |why: &str| {
        let _ = write_msg(
            &mut BufWriter::new(&client),
            &Welcome {
                refused: Some(why.to_string()),
            },
        );
        io::Error::other(why.to_string())
    };
    let body = read_capped(&client, MAX_HELLO, HELLO_TIMEOUT)
        .map_err(|e| io::Error::other(format!("not a cadrs peer ({e})")))?;
    let hello: Hello =
        decode(&body).map_err(|e| io::Error::other(format!("not a cadrs peer ({e})")))?;
    if let Some(why) = refused {
        return Err(refuse(&why));
    }
    let ours = Hello::ours();
    if hello.version != ours.version {
        return Err(refuse(why::RELEASE));
    }
    if hello.geometry != ours.geometry {
        return Err(refuse(why::BUILD));
    }
    let Some(launch) = LAUNCH.get() else {
        return Err(refuse(why::IN_APP));
    };
    // A place, taken before the kernel starts and given back when the relay ends.
    if SERVED
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            (n < MAX_SERVED).then_some(n + 1)
        })
        .is_err()
    {
        return Err(refuse(why::BUSY));
    }
    struct Place;
    impl Drop for Place {
        fn drop(&mut self) {
            SERVED.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let _place = Place;
    let (mut child, kernel) = spawn_kernel(launch, true).map_err(|e| {
        eprintln!("cadrs: a kernel for another peer didn't start: {e}");
        refuse(why::NO_KERNEL)
    })?;
    let streams = (|| -> io::Result<_> {
        write_msg(&mut BufWriter::new(&client), &Welcome { refused: None })?;
        client.set_nodelay(true)?;
        Ok((client.try_clone()?, kernel.try_clone()?))
    })();
    let (from_client, to_kernel) = match streams {
        Ok(s) => s,
        Err(e) => {
            // No process left behind: it ends with the peer it was for.
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
    };
    // Both ways until either ends, or nothing has crossed for [`SERVED_IDLE`].
    let last = Arc::new(Mutex::new(Instant::now()));
    let up_last = last.clone();
    let up = std::thread::spawn(move || relay(from_client, to_kernel, &up_last));
    relay(kernel, client, &last);
    let _ = up.join();
    let _ = child.kill();
    let _ = child.wait();
    Ok(())
}

/// Copies `from` to `to` until `from` ends, or nothing has crossed either way (`last`) for
/// [`SERVED_IDLE`]; then ends `to`.
fn relay(mut from: TcpStream, mut to: TcpStream, last: &Mutex<Instant>) {
    let mut buf = vec![0u8; 64 * 1024];
    let _ = from.set_read_timeout(Some(Duration::from_secs(30)));
    loop {
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
                if let Ok(mut l) = last.lock() {
                    *l = Instant::now();
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if last.lock().is_ok_and(|l| l.elapsed() > SERVED_IDLE) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Both);
    let _ = from.shutdown(std::net::Shutdown::Both);
}

// ---------------------------------------------------------------------------------------------
// The kernel process's side

/// Sends events to the app (set in the kernel process).
type Sink = Box<dyn Fn(&Event) + Send + Sync>;

static SINK: OnceLock<Sink> = OnceLock::new();

/// Features not to compute: their cache keys (in the kernel process).
static POISONED: RwLock<Option<HashSet<u64>>> = RwLock::new(None);

/// Sends the parts of the rebuild running to the app (set in the kernel process).
type PartialSink = Box<dyn Fn(&[crate::parts::Part]) + Send + Sync>;

static PARTIAL_SINK: OnceLock<PartialSink> = OnceLock::new();

/// Sends `parts`, those of the rebuild running as far as it has got, to the app: `false` outside
/// the kernel process (the caller keeps them, [`super::keep_partial`]).
pub(super) fn send_partial(parts: &[crate::parts::Part]) -> bool {
    match PARTIAL_SINK.get() {
        Some(s) => {
            s(parts);
            true
        }
        None => false,
    }
}

/// Tells the app (from the kernel process; nothing elsewhere).
pub(super) fn emit(e: &Event) {
    if let Some(s) = SINK.get() {
        s(e);
    }
}

/// What a kernel process reports computing while it computes several features side by side
/// (`Rebuilder::compute_ahead`, `plan_ahead`): one of them crashing it can't be told from the
/// others, so the next kernel process, told this key is poisoned, computes them one at a time
/// ([`ahead_allowed`]) and the one that crashes is poisoned then.
const AHEAD: u64 = u64::MAX;

/// Whether features may be computed side by side: not in a kernel process that took over from
/// one crashed while it did ([`AHEAD`]), nor with `CADRS_AHEAD=0` (one at a time, to compare).
pub(super) fn ahead_allowed() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    !is_poisoned(AHEAD)
        && !*OFF.get_or_init(|| std::env::var("CADRS_AHEAD").is_ok_and(|v| v == "0"))
}

/// [`computing`] for features computed side by side, or planned to be (their bodies made for
/// their boxes, `Rebuilder::plan_ahead`).
pub(super) fn computing_ahead() -> Computing {
    if SINK.get().is_none() {
        return Computing(false);
    }
    COMPUTING.with(|c| c.borrow_mut().push(AHEAD));
    emit(&Event::Computing(Some(AHEAD)));
    Computing(true)
}

/// Whether the feature with this cache key crashed a kernel process before (in the kernel
/// process; never elsewhere).
pub(super) fn is_poisoned(key: u64) -> bool {
    POISONED
        .read()
        .is_ok_and(|p| p.as_ref().is_some_and(|p| p.contains(&key)))
}

thread_local! {
    /// The cache keys of the features being computed, outermost first (a Derived feature's
    /// source rebuilds inside it).
    static COMPUTING: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Reports that `f`, with the cache key `key`, is being computed until the guard is dropped.
pub(super) fn computing(key: u64, f: &Feature) -> Computing {
    if SINK.get().is_none() {
        return Computing(false);
    }
    COMPUTING.with(|c| c.borrow_mut().push(key));
    emit(&Event::Computing(Some(key)));
    crash_if_asked(f);
    Computing(true)
}

/// For tests of the crash handling: a kernel process crashes computing the feature named
/// `CADRS_KERNEL_CRASH_ON` (in order, or ahead of those before it).
pub(super) fn crash_if_asked(f: &Feature) {
    static CRASH_ON: OnceLock<Option<String>> = OnceLock::new();
    if SINK.get().is_some()
        && CRASH_ON
            .get_or_init(|| std::env::var("CADRS_KERNEL_CRASH_ON").ok())
            .as_deref()
            == Some(f.name.as_str())
    {
        std::process::abort();
    }
}

/// See [`computing`].
pub(super) struct Computing(bool);

impl Drop for Computing {
    fn drop(&mut self) {
        if self.0 {
            let outer = COMPUTING.with(|c| {
                let mut c = c.borrow_mut();
                c.pop();
                c.last().copied()
            });
            emit(&Event::Computing(outer));
        }
    }
}

/// The kernel process: `args` are the ones after [`ARG`] (the port and the token). Returns the
/// exit code (when the app closes the connection).
pub fn main(args: &[String]) -> i32 {
    let (Some(port), Some(token)) = (
        args.first().and_then(|p| p.parse::<u16>().ok()),
        args.get(1),
    ) else {
        eprintln!("usage: {ARG} <port> <token>");
        return 2;
    };
    let stream = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("kernel process: cannot connect: {e}");
            return 1;
        }
    };
    let _ = stream.set_nodelay(true);
    let (Ok(read), Ok(write)) = (stream.try_clone(), stream.try_clone()) else {
        return 1;
    };
    let writer = Arc::new(Mutex::new(BufWriter::new(write)));
    if write_msg(
        &mut *writer.lock().expect("unshared"),
        &Event::Hello(token.clone()),
    )
    .is_err()
    {
        return 1;
    }
    let sink = writer.clone();
    let _ = SINK.set(Box::new(move |e: &Event| {
        if let Ok(mut w) = sink.lock() {
            let _ = write_msg(&mut *w, e);
        }
    }));
    let blob_sink = writer.clone();
    crate::blobs::set_insert_hook(Box::new(move |hash: &str, bytes: &[u8]| {
        if let Ok(mut w) = blob_sink.lock() {
            let _ = write_msg(&mut *w, &Event::Blob(hash.to_string(), bytes.to_vec()));
        }
    }));
    // The same worker loop as the app's kernel thread.
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .name("cadrs-rebuild".into())
        .spawn(move || super::run(rx))
        .expect("failed to start the rebuild thread");
    // The requests, read as they come: a Stop sets the stop of the rebuild running then (the
    // loop below waits for that rebuild), the others queue for the loop.
    let running: Arc<Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>> = Arc::default();
    let (requests, queued) = mpsc::channel::<Request>();
    let stop_of = running.clone();
    std::thread::Builder::new()
        .name("cadrs-kernel-requests".into())
        .spawn(move || {
            let mut reader = BufReader::new(read);
            // (Another peer's requests are bounded: [`MAX_PEER_MESSAGE`].)
            let cap = if std::env::var_os(SERVED_ENV).is_some() {
                MAX_PEER_MESSAGE
            } else {
                u64::MAX
            };
            while let Ok(request) = read_msg_capped::<Request>(&mut reader, cap) {
                if let Request::Offloaded { id, done } = request {
                    offloaded(id, done);
                    continue;
                }
                if let Request::Stop = request {
                    if let Ok(r) = stop_of.lock()
                        && let Some(stop) = r.as_ref()
                    {
                        stop.store(true, Ordering::Relaxed);
                    }
                    continue;
                }
                if requests.send(request).is_err() {
                    break;
                }
            }
        })
        .expect("failed to start the request reader");
    // The meshes sent, shared with the rebuild thread's parts sent as it goes.
    let sent = Arc::new(Mutex::new(SentSolids::default()));
    let partial_sent = sent.clone();
    let partial_writer = writer.clone();
    let partial_running = running.clone();
    let served = std::env::var_os(SERVED_ENV).is_some();
    let _ = PARTIAL_SINK.set(Box::new(move |parts: &[crate::parts::Part]| {
        // For another peer, a stopped rebuild's parts are no use to it (it took another's).
        if served
            && partial_running
                .lock()
                .is_ok_and(|r| r.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)))
        {
            return;
        }
        let b = Build {
            parts: parts.to_vec(),
            ..Build::default()
        };
        let Ok(mut sent) = partial_sent.lock() else {
            return;
        };
        let (b, solids) = sent.strip(&b);
        if let Ok(mut w) = partial_writer.lock() {
            let _ = write_msg(&mut *w, &Event::Partial(Arc::new(b), solids));
        }
    }));
    // Every feature it has been sent, for the requests that name them ([`Features::shrunk`]).
    let mut known: std::collections::HashMap<crate::ids::FeatureId, Feature> =
        std::collections::HashMap::new();
    // The bodies another peer sent it ([`Body`]), and the bytes of its files.
    let mut bodies = KnownBodies::default();
    let mut blob_bytes = 0usize;
    let served = std::env::var_os(SERVED_ENV).is_some();
    // A kernel process for another peer: its snapshot store, and when that peer last cleared
    // its cache.
    #[cfg(feature = "brep")]
    let mut served_store: Option<Arc<ServedStore>> = None;
    #[cfg(feature = "brep")]
    let mut clears_seen: u64 = 0;
    let send = |e: &Event| -> bool {
        writer
            .lock()
            .is_ok_and(|mut w| write_msg(&mut *w, e).is_ok())
    };
    loop {
        let Ok(request) = queued.recv() else {
            return 0;
        };
        // What another peer never asks for (this machine's named tasks read its files; an
        // assembly's drawing view is done where it is asked for): refused.
        let request = match request {
            Request::Task { .. } if served => {
                if !send(&Event::TaskDone(Err(NOT_FOR_PEERS.into()))) {
                    return 1;
                }
                continue;
            }
            Request::ProjectAssembly { .. } if served => {
                if !send(&Event::Projected(Err(NOT_FOR_PEERS.into()))) {
                    return 1;
                }
                continue;
            }
            r => r,
        };
        let reply = match request {
            Request::Configure {
                documents,
                snapshots,
                offload,
                trip_ns,
                save_soon,
                cleared_ms_ago,
                clears,
            } => {
                // For another peer ([`serve`]): its folders aren't this machine's, and it sends
                // nothing on.
                let served = std::env::var_os(SERVED_ENV);
                let (documents, snapshots, offload) = match &served {
                    Some(_) => (None, None, 0),
                    None => (documents, snapshots, offload),
                };
                OFFLOAD_LANES.store(offload, Ordering::Relaxed);
                if trip_ns > 0 {
                    OFFLOAD_TRIP.store(trip_ns, Ordering::Relaxed);
                }
                crate::derived::set_document_loader(
                    documents.map(|d| crate::derived::store_loader(crate::Store::new(d))),
                );
                #[cfg(feature = "brep")]
                match served {
                    // Snapshots written soon after a rebuild (other peers' requests read them),
                    // kept apart from this machine's own: those the peers it computes for share
                    // ([`ServedStore`]). Made once (it prunes its folder as it starts).
                    Some(dir) => {
                        if served_store.is_none() && !dir.is_empty() {
                            let store = Arc::new(ServedStore::new(PathBuf::from(dir)));
                            super::session::set_save_soon(true);
                            super::session::set_store(Some(
                                store.clone() as Arc<dyn crate::blob_store::BlobStore>
                            ));
                            served_store = Some(store);
                        }
                        // The peer cleared its cache: what was kept for it before then isn't
                        // used, and the session starts afresh.
                        if let Some(ago) = cleared_ms_ago {
                            let at = std::time::SystemTime::now()
                                .checked_sub(Duration::from_millis(ago))
                                .unwrap_or(std::time::UNIX_EPOCH);
                            if clears > clears_seen {
                                clears_seen = clears;
                                if let Some(store) = &served_store {
                                    store.written_after(at);
                                }
                                let _ = tx.send(Job::Run(Box::new(|r: &mut Rebuilder| {
                                    *r = Rebuilder::new();
                                })));
                            }
                        }
                    }
                    None => {
                        super::session::set_save_soon(save_soon);
                        super::session::set_store(snapshots.map(|d| {
                            Arc::new(crate::blob_store::DiskStore::new(d))
                                as Arc<dyn crate::blob_store::BlobStore>
                        }));
                    }
                }
                #[cfg(not(feature = "brep"))]
                let _ = (snapshots, served, save_soon, cleared_ms_ago, clears);
                continue;
            }
            Request::Blobs(blobs) => {
                // From another peer: each file must be what its name says, and their bytes are
                // bounded.
                let served = std::env::var_os(SERVED_ENV).is_some();
                for (hash, bytes) in blobs {
                    if served {
                        blob_bytes += bytes.len();
                        if blob_bytes > MAX_PEER_BLOBS || crate::blobs::hash_of(&bytes) != hash {
                            continue;
                        }
                    }
                    crate::blobs::insert_known(&hash, bytes);
                }
                continue;
            }
            Request::Poison(keys) => {
                if let Ok(mut p) = POISONED.write() {
                    p.get_or_insert_with(HashSet::new).extend(keys);
                }
                continue;
            }
            // (Read by the request reader as it comes.)
            Request::Stop | Request::Offloaded { .. } => continue,
            Request::Ahead { features, jobs } => {
                let Ok(features) = features.into_list_with(&mut known) else {
                    if !send(&Event::Forgotten) {
                        return 1;
                    }
                    continue;
                };
                let Some(ready) = bodies.take(jobs) else {
                    if !send(&Event::Forgotten) {
                        return 1;
                    }
                    continue;
                };
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                if let Ok(mut r) = running.lock() {
                    *r = Some(cancelled.clone());
                }
                let (reply, rx) = mpsc::channel();
                let _ = tx.send(Job::Run(Box::new(move |r: &mut Rebuilder| {
                    #[cfg(all(feature = "brep", not(target_arch = "wasm32")))]
                    r.compute_for_others(&features, ready, &cancelled);
                    #[cfg(not(all(feature = "brep", not(target_arch = "wasm32"))))]
                    let _ = (r, features, ready, cancelled);
                    let _ = reply.send(());
                })));
                let _ = rx.recv();
                if let Ok(mut r) = running.lock() {
                    *r = None;
                }
                Event::AheadAll
            }
            Request::Forget => {
                if let Ok(mut sent) = sent.lock() {
                    sent.forget();
                }
                continue;
            }
            Request::Rebuild { features, persist } => {
                let Ok(features) = features.into_list_with(&mut known) else {
                    if !send(&Event::Forgotten) {
                        return 1;
                    }
                    continue;
                };
                let (reply, rx) = mpsc::channel();
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                if let Ok(mut r) = running.lock() {
                    *r = Some(cancelled.clone());
                }
                let _ = tx.send(Job::Rebuild {
                    features: features.into(),
                    ticket: 0,
                    reply,
                    cancelled,
                    persist,
                });
                let got = rx.recv();
                let stop_came = running
                    .lock()
                    .ok()
                    .and_then(|mut r| r.take())
                    .is_some_and(|c| c.load(Ordering::Relaxed));
                match got {
                    Ok(mut b) => {
                        // Another peer doesn't use a stopped rebuild (nor one finished as the
                        // Stop came: it took another's): its meshes aren't sent.
                        if served && (b.stopped || stop_came) {
                            let b = Arc::make_mut(&mut b);
                            b.stopped = true;
                            b.parts.clear();
                        }
                        let Ok(mut sent) = sent.lock() else {
                            return 1;
                        };
                        let (b, solids) = sent.strip(&b);
                        Event::Rebuilt(Arc::new(b), solids)
                    }
                    Err(_) => return 1,
                }
            }
            Request::Export { features, request } => {
                let Ok(features) = features.into_list_with(&mut known) else {
                    if !send(&Event::Forgotten) {
                        return 1;
                    }
                    continue;
                };
                let (reply, rx) = mpsc::channel();
                let _ = tx.send(Job::Export {
                    features,
                    request,
                    reply,
                });
                Event::Exported(
                    rx.recv()
                        .unwrap_or_else(|_| Err("The rebuild thread stopped".into())),
                )
            }
            Request::Project { features, request } => {
                let Ok(features) = features.into_list_with(&mut known) else {
                    if !send(&Event::Forgotten) {
                        return 1;
                    }
                    continue;
                };
                let (reply, rx) = mpsc::channel();
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                // (A Stop stops it, as a rebuild's: the lane that lost a race goes on.)
                if let Ok(mut r) = running.lock() {
                    *r = Some(cancelled.clone());
                }
                let _ = tx.send(Job::Project {
                    features,
                    request: Box::new(request),
                    reply,
                    cancelled,
                });
                let got = rx
                    .recv()
                    .unwrap_or_else(|_| Err("The rebuild thread stopped".into()));
                if let Ok(mut r) = running.lock() {
                    *r = None;
                }
                Event::Projected(got)
            }
            Request::ProjectAssembly { state, request } => {
                let (reply, rx) = mpsc::channel();
                let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let _ = tx.send(Job::ProjectAssembly {
                    state: Box::new(state),
                    request: Box::new(request),
                    reply,
                    cancelled,
                });
                Event::Projected(
                    rx.recv()
                        .unwrap_or_else(|_| Err("The rebuild thread stopped".into())),
                )
            }
            Request::Task { name, input } => {
                let (reply, rx) = mpsc::channel();
                let _ = tx.send(Job::Run(Box::new(move |r: &mut Rebuilder| {
                    let _ = reply.send(super::task::run_named(&name, &input, r));
                })));
                Event::TaskDone(
                    rx.recv()
                        .unwrap_or_else(|_| Err("the task panicked".into())),
                )
            }
        };
        if !send(&reply) {
            return 1;
        }
    }
}

/// Tests: features sent out ([`offload`]) are answered at once by a session of this process
/// standing in for a peer, through the wire's encoding and [`KnownBodies`].
#[cfg(all(test, feature = "brep"))]
pub(super) mod tests_offload {
    use super::*;

    thread_local! {
        /// On for this thread's rebuilds.
        pub static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// The features sent out whose answers were taken (`Rebuilder::compute_ahead`).
        pub static TAKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(in crate::rebuild) fn answer(
        features: &[Feature],
        jobs: Vec<AheadJob>,
    ) -> Vec<mpsc::Receiver<Result<AheadDone, String>>> {
        let peer = Rebuilder::new();
        let mut sent = HashMap::new();
        let mut bodies = HashSet::new();
        let request = Request::Ahead {
            features: Features::of(features.to_vec()),
            jobs,
        }
        .shrunk(&mut sent, &mut bodies)
        .unwrap();
        let Request::Ahead { features, jobs } = decode(&encode(&request).unwrap()).unwrap() else {
            unreachable!()
        };
        let features = features.into_list_with(&mut HashMap::new()).unwrap();
        let ready = KnownBodies::default().take(jobs).unwrap();
        ready
            .into_iter()
            .map(|(_, index, blob)| {
                let done = peer
                    .fork_view()
                    .compute_for_another(&features, index, &blob);
                let done: Result<AheadDone, String> = decode(&encode(&done).unwrap()).unwrap();
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(done);
                rx
            })
            .collect()
    }
}

/// The snapshots of the kernel processes computing for other peers ([`serve`]): written to a
/// folder of their own in this machine's snapshots folder (what peers send can't fill or
/// overwrite this machine's), and read from it, then from this machine's own (so a peer's
/// request finds what this machine built for itself, as a colleague's would).
#[cfg(feature = "brep")]
struct ServedStore {
    served: crate::blob_store::DiskStore,
    own: crate::blob_store::DiskStore,
    /// Snapshots written since it was last pruned.
    written: std::sync::atomic::AtomicUsize,
    /// Only snapshots written after this are read (the peer cleared its cache then).
    not_before: Mutex<Option<std::time::SystemTime>>,
}

#[cfg(feature = "brep")]
impl ServedStore {
    /// The folder in this machine's snapshots folder that holds them.
    const DIR: &str = "served";

    fn new(own: PathBuf) -> ServedStore {
        let store = ServedStore {
            served: crate::blob_store::DiskStore::new(own.join(Self::DIR)),
            own: crate::blob_store::DiskStore::new(own),
            written: Default::default(),
            not_before: Mutex::new(None),
        };
        store.prune();
        store
    }

    /// What peers left a week ago, or past 2 GiB, goes (when it starts, and every
    /// [`Self::PRUNE_EVERY`] snapshots written).
    fn prune(&self) {
        self.served
            .prune(Duration::from_secs(7 * 24 * 3600), 2 << 30);
    }

    const PRUNE_EVERY: usize = 32;

    /// Reads only snapshots written after `at` from now on.
    fn written_after(&self, at: std::time::SystemTime) {
        if let Ok(mut n) = self.not_before.lock() {
            *n = Some(at);
        }
    }

    /// Whether `store`'s snapshot `key` may be read: written after [`Self::not_before`] (its
    /// file made then: written aside and renamed, a file keeps the time it was made).
    fn fresh(
        &self,
        store: &crate::blob_store::DiskStore,
        key: &crate::blob_store::BlobKey,
    ) -> bool {
        let Some(not_before) = self.not_before.lock().ok().and_then(|n| *n) else {
            return true;
        };
        let path = store.dir().join(format!("{}.blob", key.hex()));
        std::fs::metadata(path)
            .and_then(|m| m.created())
            .is_ok_and(|made| made > not_before)
    }
}

#[cfg(feature = "brep")]
impl crate::blob_store::BlobStore for ServedStore {
    fn get(&self, key: &crate::blob_store::BlobKey) -> Option<Vec<u8>> {
        [&self.served, &self.own]
            .into_iter()
            .filter(|s| self.fresh(s, key))
            .find_map(|s| s.get(key))
    }

    fn has(&self, key: &crate::blob_store::BlobKey) -> bool {
        [&self.served, &self.own]
            .into_iter()
            .any(|s| s.has(key) && self.fresh(s, key))
    }

    fn put(&self, key: &crate::blob_store::BlobKey, bytes: &[u8]) {
        self.served.put(key, bytes);
        let n = self.written.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(Self::PRUNE_EVERY) {
            self.prune();
        }
    }
}

/// The bodies a kernel process computing for another peer has been sent ([`Body`]), up to
/// [`KnownBodies::MAX`] bytes (then it lets go of them all, and says so when one is named,
/// [`Event::Forgotten`]).
#[derive(Default)]
struct KnownBodies {
    by_hash: HashMap<u128, Arc<serde_bytes::ByteBuf>>,
    bytes: usize,
}

impl KnownBodies {
    const MAX: usize = 1 << 30;

    /// The jobs' blobs whole (offload id, place, blob); `None`: one names a body it hasn't.
    #[allow(clippy::type_complexity)]
    fn take(&mut self, jobs: Vec<AheadJob>) -> Option<Vec<(u64, usize, Vec<u8>)>> {
        if self.bytes > Self::MAX {
            *self = KnownBodies::default();
        }
        let mut out = Vec::with_capacity(jobs.len());
        for job in jobs {
            let mut whole: Vec<Arc<serde_bytes::ByteBuf>> = Vec::with_capacity(job.bodies.len());
            for b in job.bodies {
                match b {
                    Body::Whole(bytes) => {
                        let h = body_hash(&bytes);
                        let bytes = Arc::new(bytes);
                        if self.by_hash.insert(h, bytes.clone()).is_none() {
                            self.bytes += bytes.len();
                        }
                        whole.push(bytes);
                    }
                    Body::Known(h) => whole.push(self.by_hash.get(&h)?.clone()),
                }
            }
            #[cfg(feature = "brep")]
            let blob = {
                let list: Vec<Vec<u8>> = whole.iter().map(|b| b.to_vec()).collect();
                super::persist::join_bodies(&job.head, &list)
            };
            #[cfg(not(feature = "brep"))]
            let blob = {
                let _ = whole;
                job.head.into_vec()
            };
            out.push((job.id, job.index as usize, blob));
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A peer of another release, or of a build that makes geometry differently, is refused
    /// with why, before any kernel process starts; its greeting is read only up to
    /// [`MAX_HELLO`].
    #[test]
    fn a_peer_of_another_release_or_build_is_refused() {
        let refused = |hello: &Hello| -> Result<Welcome, String> {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (theirs, _) = listener.accept().unwrap();
            let serving = std::thread::spawn(move || serve(theirs, None));
            write_msg(&mut BufWriter::new(&ours), hello).unwrap();
            let body = read_capped(&ours, MAX_HELLO, Duration::from_secs(10))
                .map_err(|e| e.to_string())?;
            let _ = serving.join();
            decode(&body).map_err(|e| e.to_string())
        };
        let release = Hello {
            version: "0.0.1".into(),
            ..Hello::ours()
        };
        assert_eq!(
            refused(&release).unwrap().refused.as_deref(),
            Some(why::RELEASE)
        );
        let build = Hello {
            geometry: "another".into(),
            ..Hello::ours()
        };
        assert_eq!(
            refused(&build).unwrap().refused.as_deref(),
            Some(why::BUILD)
        );
        assert_eq!(serving(), 0, "a kernel process was started");

        // The requester's side reads the refusal as its reason.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        let mut w = BufWriter::new(&theirs);
        w.write_all(&refusal(why::BUSY)).unwrap();
        w.flush().unwrap();
        assert_eq!(greet(&ours).unwrap_err().to_string(), why::BUSY);

        // A greeting that says it is longer than [`MAX_HELLO`] isn't read.
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let ours = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (theirs, _) = listener.accept().unwrap();
        (&ours).write_all(&u64::MAX.to_le_bytes()).unwrap();
        let e = serve(theirs, None).unwrap_err();
        assert!(e.to_string().contains("too long"), "{e}");
    }

    /// A message read from a kernel connection takes the memory its bytes do, not what its
    /// length says.
    #[test]
    fn a_message_is_read_as_its_bytes_come() {
        let mut lying = u64::MAX.to_le_bytes().to_vec();
        lying.extend_from_slice(b"short");
        let Err(e) = read_msg::<Event>(&mut &lying[..]) else {
            panic!("read a message that wasn't all there")
        };
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        let mut honest = Vec::new();
        write_msg(&mut honest, &Event::AheadAll).unwrap();
        assert!(matches!(
            read_msg::<Event>(&mut &honest[..]),
            Ok(Event::AheadAll)
        ));
    }

    /// Left to a peer (*Also compute here* off): a failed export from it isn't the answer, and a
    /// peer that hasn't answered by the deadline has this machine start too.
    #[test]
    fn a_peer_that_fails_or_is_stuck_leaves_the_work_here() {
        let race = |key: u128| {
            let (here, jobs) = mpsc::channel::<LaneJob>();
            let (got, answers) = mpsc::channel::<Answer>();
            // (What the work is doesn't matter here: it goes to the lane as it is.)
            let work = Work::Run(Box::new(|_| {}));
            let race = Arc::new(Race {
                state: Mutex::new(RaceState {
                    deliver: Some(Box::new(move |a| {
                        let _ = got.send(a);
                    })),
                    fallback: Some((here, work)),
                    waiting: 1,
                    unavailable: None,
                    ticket: None,
                    raced: false,
                    started: Instant::now(),
                    key,
                    here_stop: Arc::default(),
                }),
                stop: Arc::default(),
            });
            (race, jobs, answers)
        };
        // A failed export from the peer: done here, and here's is the answer.
        let (r, jobs, answers) = race(1);
        r.answer(Some("peer"), Answer::Exported(Err("no".into())));
        let job = jobs.try_recv().expect("the export started here");
        assert!(answers.try_recv().is_err(), "the peer's failure was taken");
        (job.answer)(Answer::Exported(Ok(Vec::new())));
        assert!(matches!(answers.try_recv(), Ok(Answer::Exported(Ok(_)))));
        // A peer that doesn't answer: started here at the deadline, and the peer's answer
        // still counts if it comes first.
        let (r, jobs, answers) = race(2);
        watch(&r, Instant::now() + Duration::from_millis(50));
        let job = jobs
            .recv_timeout(Duration::from_secs(5))
            .expect("started here at the deadline");
        r.answer(Some("peer"), Answer::Exported(Ok(Vec::new())));
        assert!(matches!(answers.try_recv(), Ok(Answer::Exported(Ok(_)))));
        // Here finishes (its session is then ready for what only it does), though the peer's
        // answer was taken.
        assert!(
            !job.stop.load(Ordering::Relaxed),
            "the peer's answer stopped here"
        );
        drop(job);
        assert_eq!(deadline(3), Duration::from_secs(5));
        // The job itself stopped (a newer edit) before an answer: here stops too.
        let (r, _jobs, _answers) = race(4);
        let here_stop = r.state.lock().unwrap().here_stop.clone();
        forward_stop(&r);
        r.stop.store(true, Ordering::Relaxed);
        let until = Instant::now() + Duration::from_secs(5);
        while !here_stop.load(Ordering::Relaxed) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(here_stop.load(Ordering::Relaxed), "here wasn't stopped");
    }

    /// A peer's full rebuild: what its provider kept for it before then isn't read (the
    /// provider's own snapshots neither), what is written after is.
    #[cfg(feature = "brep")]
    #[test]
    fn a_full_rebuild_on_the_requester_reaches_the_provider() {
        use crate::blob_store::{BlobKey, BlobStore};
        let dir = tempfile::tempdir().unwrap();
        let store = ServedStore::new(dir.path().to_path_buf());
        let (key, own) = (BlobKey::of(&[b"a"]), BlobKey::of(&[b"own"]));
        store.put(&key, b"before");
        crate::blob_store::DiskStore::new(dir.path().to_path_buf()).put(&own, b"own");
        assert_eq!(store.get(&key).as_deref(), Some(&b"before"[..]));
        std::thread::sleep(Duration::from_millis(20));
        store.written_after(std::time::SystemTime::now());
        assert!(
            store.get(&key).is_none(),
            "read what was kept before the clear"
        );
        assert!(
            store.get(&own).is_none(),
            "read the provider's own from before"
        );
        std::thread::sleep(Duration::from_millis(20));
        store.put(&key, b"after");
        assert_eq!(store.get(&key).as_deref(), Some(&b"after"[..]));
    }

    /// The meshes lately received are found by their content among those of one size, and
    /// the least lately seen are let go past the cap.
    #[test]
    fn recent_meshes_are_found_and_bounded() {
        let mesh = |n: usize, x: f64| {
            Arc::new(crate::solid::Solid {
                positions: vec![[x, 0.0, 0.0]; n],
                indices: vec![0; 3 * n],
                ..Default::default()
            })
        };
        let mut r = RecentSolids::default();
        let a = mesh(3, 1.0);
        assert!(Arc::ptr_eq(&r.settle(2, &a), &a));
        // The same content, another Arc: the kept one comes back.
        assert!(Arc::ptr_eq(&r.settle(2, &mesh(3, 1.0)), &a));
        let b = mesh(3, 2.0);
        assert!(Arc::ptr_eq(&r.settle(2, &b), &b));
        // a seen again, then c: b (least lately seen) goes.
        r.settle(2, &a);
        r.settle(2, &mesh(4, 1.0));
        assert_eq!(r.len, 2);
        assert!(Arc::ptr_eq(&r.settle(2, &mesh(3, 1.0)), &a));
        let b2 = mesh(3, 2.0);
        assert!(
            Arc::ptr_eq(&r.settle(2, &b2), &b2),
            "b was kept past the cap"
        );
        for i in 0..1000 {
            r.settle(8, &mesh(5, f64::from(i)));
        }
        assert!(r.len <= 8 && r.order.len() < 100);
    }

    /// Each Part Studio has one home among the peers reached: the same on every machine
    /// listing the same ones, whatever their order, and spread over them. A peer not reached is
    /// home to none until it is tried again.
    #[test]
    fn a_part_studio_has_one_home() {
        let lane = |name: &str| Lane {
            tx: mpsc::channel().0,
            peer: Some((name.to_string(), 0)),
            up: Arc::default(),
        };
        let name = |l: Option<&Lane>| l.map(|l| l.peer.clone().unwrap().0);
        let (a, b) = ("peer-a", "peer-b");
        let (ab, ba) = ([lane(a), lane(b)], [lane(b), lane(a)]);
        let mut at = [0, 0];
        for key in 0..64u128 {
            let home = name(pinned(key, &ab));
            assert_eq!(home, name(pinned(key, &ba)), "key {key}");
            at[usize::from(home.as_deref() == Some(b))] += 1;
        }
        assert!(at[0] > 8 && at[1] > 8, "{at:?}");
        // A peer down: not chosen (the other instead, then none).
        let key = (0..64u128)
            .find(|k| name(pinned(*k, &ab)).as_deref() == Some(a))
            .unwrap();
        ab[0].up.set(false);
        assert_eq!(name(pinned(key, &ab)).as_deref(), Some(b));
        ab[1].up.set(false);
        assert!(pinned(key, &ab).is_none());
    }

    /// A list sent again goes as references to what the kernel process has; an edit sends the
    /// edited feature only; the kernel process reads the whole list back.
    #[test]
    fn features_sent_before_go_as_references() {
        let list = crate::samples::bracket_pair::bracket();
        assert!(list.len() > 2);
        let mut sent = std::collections::HashMap::new();
        let mut known = std::collections::HashMap::new();
        let first = Features::of(list.clone()).shrunk(&mut sent);
        assert_eq!((first.list.len(), first.before.len()), (list.len(), 0));
        let back: Features = decode(&encode(&first).unwrap()).unwrap();
        assert!(back.into_list_with(&mut known).unwrap() == list);

        // The same list: every feature by reference, a fraction of the bytes.
        let again = Features::of(list.clone()).shrunk(&mut sent);
        assert_eq!((again.list.len(), again.before.len()), (0, list.len()));
        assert!(encode(&again).unwrap().len() * 4 < encode(&first).unwrap().len());
        assert!(again.clone().into_list_with(&mut known).unwrap() == list);

        // One feature renamed: it alone goes whole, in its place.
        let mut edited = list.clone();
        edited[1].name = format!("{} (edited)", edited[1].name);
        let shrunk = Features::of(edited.clone()).shrunk(&mut sent);
        assert_eq!(shrunk.list.len(), 1);
        assert!(shrunk.into_list_with(&mut known).unwrap() == edited);

        // A reference to a feature it never had says so.
        assert!(again.into_list_with(&mut Default::default()).is_err());
    }

    /// What crosses to the kernel process comes back the same: every feature list of the
    /// stored fixtures (all the feature kinds they use), and a rebuild's result.
    #[test]
    fn feature_lists_and_builds_survive_the_trip() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let dir = tempfile::tempdir().unwrap();
        let store = crate::Store::new(dir.path());
        let mut lists = 0;
        for entry in cadrs_fs::read_dir(&fixtures).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "cadrs") {
                continue;
            }
            let file = crate::native::import(&path, &store, "test", 0)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            for el in &file.document.elements {
                let list = el.features().to_vec();
                if list.is_empty() {
                    continue;
                }
                let back: Features = decode(&encode(&Features::of(list.clone())).unwrap()).unwrap();
                assert!(
                    back.into_list() == list,
                    "{}: {} changed on the way",
                    path.display(),
                    el.name
                );
                lists += 1;
            }
        }
        assert!(lists > 30, "only {lists} feature lists");

        // A Sheet metal model taking picks stays so (its saved form leaves that out).
        let mut list = crate::samples::sheetmetal_legacy::channel();
        let mut picking = 0;
        for f in &mut list {
            if let crate::document::FeatureKind::SheetMetalModel(x) = &mut f.kind {
                x.picking = true;
                picking += 1;
            }
        }
        assert!(picking > 0);
        let back: Features = decode(&encode(&Features::of(list.clone())).unwrap()).unwrap();
        assert!(back.into_list() == list);

        for list in [
            crate::samples::bracket_pair::bracket(),
            crate::samples::sheetmetal_legacy::channel(),
            crate::samples::sheetmetal_legacy::case_round(),
        ] {
            let build = Rebuilder::new().rebuild(&list);
            assert!(!build.parts.is_empty());
            let back: Build = decode(&encode(&build).unwrap()).unwrap();
            assert!(back == build, "the build changed on the way");
        }
    }

    /// A pattern's copy of a mesh crosses as its seed's id and its pose, not as a mesh, and
    /// comes back the copy: moved, renamed as the instance, and remembering nothing (a clone
    /// of a copy is a mesh of its own).
    #[test]
    fn a_pattern_copy_crosses_as_its_seed_and_pose() {
        use cadrs_sketch::FaceOrigin;
        let mut build = Rebuilder::new().rebuild(&crate::samples::bracket_pair::bracket());
        let seed = build.parts[0].clone();
        let pose = crate::assembly::Pose::translation([0.0, 0.0, 100.0]);
        let op = crate::ids::FeatureId::new().0;
        let solid = crate::solid::Solid::instance(seed.solid.as_arc(), &pose, op, 1);
        assert!(solid.instance_of.0.is_some());
        assert!(solid.clone().instance_of.0.is_none());
        assert!(solid.faces.iter().all(|f| {
            f.name.op == op && matches!(f.name.origin, FaceOrigin::Instance { instance: 1, .. })
        }));
        assert_eq!(solid.positions[0][2], seed.solid.positions[0][2] + 100.0);
        let mut copy = seed.clone();
        copy.id = crate::ids::PartId::new(seed.id.feature, 7);
        copy.solid = Arc::new(solid).into();
        build.parts.push(copy);

        let (stripped, meshes) = SentSolids::default().strip(&build);
        // (The parts' meshes first, in order; a stage's after them.)
        assert!(matches!(meshes.first(), Some((_, SentMesh::Bytes(_)))));
        assert!(matches!(
            meshes.get(build.parts.len() - 1),
            Some((_, SentMesh::Instance { .. }))
        ));
        // The build crosses without its meshes: they go beside it, each once.
        assert!(stripped.parts.iter().all(|p| p.solid.positions.is_empty()));
        let mut back: Build = decode(&encode(&stripped).unwrap()).unwrap();
        let meshes: SentMeshes = decode(&encode(&meshes).unwrap()).unwrap();
        let mut received = ReceivedSolids::default();
        received
            .restore(&mut back, meshes, &Mutex::new(Recent::default()))
            .unwrap();
        assert!(back == build, "the copy changed on the way");
        // The copy is its seed's again (one mesh for both), not a mesh of its own.
        let copy = back.parts.last().unwrap();
        let (of, _) = copy.solid.placement().expect("the copy is a placement");
        assert!(Arc::ptr_eq(of, back.parts[0].solid.as_arc()));
        // The same build again: nothing is sent twice, and the app has the meshes it had.
        let mut sent = SentSolids::default();
        sent.strip(&build);
        let (stripped, again) = sent.strip(&build);
        assert!(again.iter().all(|(_, m)| matches!(m, SentMesh::Before)));
        let mut twice = ReceivedSolids::default();
        let mut first: Build =
            decode(&encode(&SentSolids::default().strip(&build).0).unwrap()).unwrap();
        let all = SentSolids::default().strip(&build).1;
        twice
            .restore(&mut first, all, &Mutex::new(Recent::default()))
            .unwrap();
        let mut second: Build = decode(&encode(&stripped).unwrap()).unwrap();
        twice
            .restore(&mut second, again, &Mutex::new(Recent::default()))
            .unwrap();
        assert!(Arc::ptr_eq(
            first.parts[0].solid.as_arc(),
            second.parts[0].solid.as_arc()
        ));
    }

    /// An Image feature's picture (shown from both sides: no `facing`) crosses with its part.
    #[test]
    fn a_part_with_a_picture_crosses() {
        let mut build = Rebuilder::new().rebuild(&crate::samples::bracket_pair::bracket());
        let mut solid = (*build.parts[0].solid).clone();
        solid.images = vec![crate::solid::SolidImage {
            blob: "picture".into(),
            corner: [0.0; 3],
            u: [10.0, 0.0, 0.0],
            v: [0.0, 5.0, 0.0],
            facing: None,
        }];
        build.parts[0].solid = solid.into();
        let (stripped, meshes) = SentSolids::default().strip(&build);
        let mut back: Build = decode(&encode(&stripped).unwrap()).unwrap();
        let meshes: SentMeshes = decode(&encode(&meshes).unwrap()).unwrap();
        ReceivedSolids::default()
            .restore(&mut back, meshes, &Mutex::new(Recent::default()))
            .unwrap();
        assert!(back == build, "the picture changed on the way");
    }

    /// A reply whose meshes the app couldn't read: once the kernel process forgets what it
    /// sent, the next reply has every mesh whole and is read.
    #[test]
    fn a_lost_reply_is_sent_whole_after_forget() {
        let build = Rebuilder::new().rebuild(&crate::samples::bracket_pair::bracket());
        let mut sent = SentSolids::default();
        let mut received = ReceivedSolids::default();
        // The first reply never arrives.
        let _ = sent.strip(&build);
        let (stripped, meshes) = sent.strip(&build);
        assert!(meshes.iter().all(|(_, m)| matches!(m, SentMesh::Before)));
        let mut back = stripped.clone();
        let lost = received.restore(&mut back, meshes, &Mutex::new(Recent::default()));
        assert!(lost.unwrap_err().contains("unknown mesh"));
        sent.forget();
        let (stripped, meshes) = sent.strip(&build);
        assert!(meshes.iter().all(|(_, m)| !matches!(m, SentMesh::Before)));
        let mut back = stripped;
        received
            .restore(&mut back, meshes, &Mutex::new(Recent::default()))
            .unwrap();
        assert!(back == build);
    }
}
