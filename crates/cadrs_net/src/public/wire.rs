//! The public documents' second protocol ([`ALPN2`]), beside the first, which every peer still
//! answers: old peers go on as they were, and a new peer falls back to the first protocol with
//! a peer that doesn't speak this one.
//!
//! - One connection to a peer is kept and used for everything asked of it, both ways (a
//!   [`Node`]'s links): a question is a stream on it, so asking a connected peer opens nothing.
//! - **Search** ([`search`]): a signed [`Query`] goes to up to [`FANOUT`] connected peers, each
//!   of which answers on the question's stream with what it knows, and passes the query on to
//!   peers of its own; their answers come back on the same streams, peer by peer, as they are
//!   found. Every peer on the way checks a listing's signature before passing it on, keeps it
//!   (so the listings searched for spread towards those who search), and passes on each
//!   document once.
//! - **Download** ([`download`]): a revision comes in blocks ([`Manifest`]) from every source
//!   that has it at once, each block checked as it arrives against the listing's hash; a block
//!   that fails is asked of someone else and its sender dropped. Blocks are kept as they come,
//!   so a download that stops is resumed with what it had. The bytes come straight from the
//!   sources (iroh dials any peer by its ID, through a relay when it must): only a search's
//!   answers, which are small, are passed along by the peers between.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::prelude::*;
use bevy_iroh::Iroh;
use bevy_iroh::iroh::{
    Endpoint, EndpointAddr, EndpointId,
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::sync::mpsc;

use super::blocks::{BLOCK, Manifest};
use super::search::{self, Hit, Query, Seen};
use super::{Key, Listing, MAX_REVISION, Shared, Signed, hex, unix_now};

/// The second protocol. A peer that doesn't speak it refuses the connection, and is asked the
/// first protocol's way instead.
pub const ALPN2: &[u8] = b"cadrs/public/2";

/// How many peers a query is passed on to by each peer it reaches.
pub const FANOUT: usize = 4;
/// How long a peer waits for each hop below it to answer a search.
const HOP_WAIT: Duration = Duration::from_secs(3);
/// How long connecting to a peer may take.
const LINK_WITHIN: Duration = Duration::from_secs(8);
/// How long a block (or a question's first answer) may take to arrive.
const STALL: Duration = Duration::from_secs(30);
/// The biggest question, and the biggest answer to a search.
const MAX_FRAME: usize = 64 * 1024;
/// The biggest manifest: the block hashes of the biggest revision, and room to spare.
const MAX_MANIFEST: usize = 64 + 32 * (MAX_REVISION / BLOCK + 1);
/// How many blocks are asked for at once (2 MB), and the most a peer sends for one question.
const RUN: usize = 8;
const MAX_RUN: usize = 64;
/// The most sources a revision is fetched from at once, and that are kept for a revision.
const MAX_SOURCES: usize = 6;
const KEEP_SOURCES: usize = 16;
/// Where the blocks of the revisions on their way are kept, beside the revisions.
pub(super) const PARTIAL_DIR: &str = "partial";

#[derive(Debug, Serialize, Deserialize)]
enum Ask2 {
    /// A search, and every peer it went through to get here, its asker first.
    Search {
        query: Signed<Query>,
        path: Vec<[u8; 32]>,
    },
    /// The block hashes of a revision kept here.
    Manifest([u8; 32]),
    /// `count` blocks of a revision kept here, from block `from`: their bytes, one after
    /// another.
    Blocks {
        hash: [u8; 32],
        from: u32,
        count: u32,
    },
}

/// What a search is answered with, one after another until `Done`.
#[derive(Debug, Serialize, Deserialize)]
enum Said {
    Hit(Hit),
    /// Nothing more: how many peers the query reached through this one, itself among them.
    Done {
        reached: u32,
    },
    Refused(String),
}

/// A revision being served: its hash, its manifest and its bytes.
type Served = ([u8; 32], Arc<Manifest>, Arc<Vec<u8>>);

/// This peer's part in the second protocol: its links, the queries it has handled and the
/// peers it passes queries on to.
#[derive(Resource, Clone)]
pub struct Node(Arc<Inner>);

struct Inner {
    shared: Shared,
    /// The connection kept with each peer, whoever made it.
    links: Mutex<HashMap<EndpointId, Connection>>,
    seen: Mutex<Seen>,
    /// While online: where to dial from.
    endpoint: Mutex<Option<Endpoint>>,
    /// The peers known besides those linked: asked when the links are too few.
    neighbours: Mutex<Vec<EndpointAddr>>,
    /// Who keeps a revision's bytes, as heard in searches.
    sources: Mutex<HashMap<[u8; 32], Vec<[u8; 32]>>>,
    /// The revisions served last, with their manifests (a revision is read once for all its
    /// blocks).
    served: Mutex<Vec<Served>>,
    /// How many blocks this peer has sent.
    sent: AtomicU64,
    serving: AtomicBool,
}

impl Node {
    pub(crate) fn new(shared: Shared) -> Self {
        Self(Arc::new(Inner {
            shared,
            links: default(),
            seen: default(),
            endpoint: default(),
            neighbours: default(),
            sources: default(),
            served: default(),
            sent: AtomicU64::new(0),
            serving: AtomicBool::new(true),
        }))
    }

    /// Whether this peer answers the second protocol (it does unless told not to: a peer that
    /// doesn't is one from before it, which the tests need).
    pub fn serve(&self, on: bool) {
        self.0.serving.store(on, Ordering::Relaxed);
        if !on {
            for (_, c) in lock(&self.0.links).drain() {
                c.close(1u32.into(), b"off");
            }
        }
    }

    /// How many blocks of revisions this peer has sent to others.
    pub fn blocks_sent(&self) -> u64 {
        self.0.sent.load(Ordering::Relaxed)
    }

    /// The peers this one is linked with now.
    pub fn linked(&self) -> Vec<EndpointId> {
        let mut links = lock(&self.0.links);
        links.retain(|_, c| c.close_reason().is_none());
        links.keys().copied().collect()
    }

    /// The peers heard to keep a revision's bytes.
    pub fn sources(&self, hash: &[u8; 32]) -> Vec<EndpointId> {
        lock(&self.0.sources)
            .get(hash)
            .into_iter()
            .flatten()
            .filter_map(|b| EndpointId::from_bytes(b).ok())
            .collect()
    }

    fn endpoint(&self) -> Result<Endpoint, String> {
        lock(&self.0.endpoint)
            .clone()
            .ok_or_else(|| "Not connected to the network".to_string())
    }

    fn me(&self) -> Option<[u8; 32]> {
        lock(&self.0.endpoint).as_ref().map(|e| *e.id().as_bytes())
    }

    /// The connection with a peer: the one kept, or a new one, on which it is answered too.
    async fn link(&self, peer: EndpointAddr) -> Result<Connection, String> {
        let id = peer.id;
        if let Some(c) = self.live(&id) {
            return Ok(c);
        }
        let endpoint = self.endpoint()?;
        let conn = n0_future::time::timeout(LINK_WITHIN, endpoint.connect(peer, ALPN2))
            .await
            .map_err(|_| "timed out".to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
            .map_err(|e| format!("Cannot reach {}: {e}", id.fmt_short()))?;
        self.keep(&conn);
        let node = self.clone();
        let theirs = conn.clone();
        n0_future::task::spawn(async move { node.answer_on(theirs).await });
        Ok(conn)
    }

    fn live(&self, id: &EndpointId) -> Option<Connection> {
        let mut links = lock(&self.0.links);
        match links.get(id) {
            Some(c) if c.close_reason().is_none() => Some(c.clone()),
            Some(_) => {
                links.remove(id);
                None
            }
            None => None,
        }
    }

    fn keep(&self, conn: &Connection) {
        let mut links = lock(&self.0.links);
        let id = conn.remote_id();
        if links.get(&id).is_none_or(|c| c.close_reason().is_some()) {
            links.insert(id, conn.clone());
        }
    }

    /// Answers every question asked on a connection, until it closes.
    async fn answer_on(self, conn: Connection) {
        let from = conn.remote_id();
        while let Ok((send, recv)) = conn.accept_bi().await {
            let node = self.clone();
            n0_future::task::spawn(async move {
                if let Err(why) = node.answer(from, send, recv).await {
                    debug!("public: a question from {}: {why}", from.fmt_short());
                }
            });
        }
        let mut links = lock(&self.0.links);
        if links
            .get(&from)
            .is_some_and(|c| c.stable_id() == conn.stable_id())
        {
            links.remove(&from);
        }
    }

    async fn answer(
        &self,
        from: EndpointId,
        mut send: SendStream,
        mut recv: RecvStream,
    ) -> Result<(), String> {
        let ask: Ask2 = read_frame(&mut recv, MAX_FRAME).await?;
        match ask {
            Ask2::Search { query, path } => {
                self.answer_search(from, query, path, &mut send).await?
            }
            Ask2::Manifest(hash) => {
                let m: Result<Manifest, String> = self
                    .kept(&hash)
                    .map(|(m, _)| (*m).clone())
                    .ok_or_else(|| "Not kept here".to_string());
                write_frame(&mut send, &m).await?;
            }
            Ask2::Blocks { hash, from, count } => {
                let (from, count) = (from as usize, count as usize);
                let kept = self
                    .kept(&hash)
                    .filter(|(m, _)| (1..=MAX_RUN).contains(&count) && from + count <= m.count());
                match kept {
                    None => {
                        write_frame(&mut send, &Err::<(), _>("Not kept here".to_string())).await?
                    }
                    Some((m, bytes)) => {
                        write_frame(&mut send, &Ok::<(), String>(())).await?;
                        let start = m.span(from).0 as usize;
                        let (last, len) = m.span(from + count - 1);
                        send.write_all(&bytes[start..last as usize + len])
                            .await
                            .map_err(|e| e.to_string())?;
                        self.0.sent.fetch_add(count as u64, Ordering::Relaxed);
                    }
                }
            }
        }
        let _ = send.finish();
        Ok(())
    }

    /// A revision kept here, with its manifest.
    fn kept(&self, hash: &[u8; 32]) -> Option<(Arc<Manifest>, Arc<Vec<u8>>)> {
        if let Some((_, m, b)) = lock(&self.0.served).iter().find(|(h, ..)| h == hash) {
            return Some((m.clone(), b.clone()));
        }
        let bytes = Arc::new(self.0.shared.lock().revision(hash)?);
        let manifest = Arc::new(Manifest::of(&bytes));
        let mut served = lock(&self.0.served);
        served.insert(0, (*hash, manifest.clone(), bytes.clone()));
        served.truncate(2);
        Some((manifest, bytes))
    }

    /// What this peer knows that a query asks for.
    fn own(&self, q: &Query, hops: u8) -> Vec<Hit> {
        let me = self.me();
        let state = self.0.shared.lock();
        search::find(&state.directory, &q.text, q.limit as usize)
            .into_iter()
            .filter_map(|(listing, stars)| {
                let hash = listing.open().ok()?.hash;
                let mut sources = lock(&self.0.sources)
                    .get(&hash)
                    .cloned()
                    .unwrap_or_default();
                if let Some(me) = me
                    && state.has_revision(&hash)
                    && !sources.contains(&me)
                {
                    sources.insert(0, me);
                }
                sources.truncate(KEEP_SOURCES);
                Some(Hit {
                    listing,
                    sources,
                    stars,
                    hops,
                })
            })
            .collect()
    }

    /// A hit from another peer, if it is what it says: the listing as its owner signed it,
    /// kept here from now on, and its sources noted.
    fn take(&self, mut hit: Hit) -> Option<(Hit, Listing)> {
        let listing = hit.listing.open().ok()?;
        {
            let mut state = self.0.shared.lock();
            if state.directory.add_listing(&hit.listing, unix_now()).ok()? {
                state.changed();
            }
            // (Withdrawn since, or an older revision than the one known: not passed on.)
            let held = state.directory.get(&listing.key())?;
            if held.listing != listing {
                return None;
            }
        }
        hit.sources.truncate(KEEP_SOURCES);
        hit.sources.dedup();
        if !hit.sources.is_empty() {
            let mut sources = lock(&self.0.sources);
            let known = sources.entry(listing.hash).or_default();
            for s in &hit.sources {
                if !known.contains(s) {
                    known.push(*s);
                }
            }
            known.truncate(KEEP_SOURCES);
        }
        Some((hit, listing))
    }

    async fn answer_search(
        &self,
        from: EndpointId,
        signed: Signed<Query>,
        path: Vec<[u8; 32]>,
        send: &mut SendStream,
    ) -> Result<(), String> {
        let admitted = (|| {
            let q = signed.open()?;
            let origin: EndpointId = q.origin.parse().map_err(|_| "Not a cadrs ID")?;
            let me = self.me().ok_or("Not connected to the network")?;
            search::check(&q, &path, from.as_bytes(), &me, origin.as_bytes())
                .and_then(|()| lock(&self.0.seen).admit(&q, unix_now()))
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((q, me))
        })();
        let (q, me) = match admitted {
            Ok(x) => x,
            Err(why) => return write_frame(send, &Said::Refused(why)).await,
        };
        let hops = path.len() as u8;
        let mut passed = Passed::new(q.limit as usize);
        for mut hit in self.own(&q, hops) {
            if let Ok(listing) = hit.listing.open()
                && passed.pass(&mut hit, &listing)
            {
                write_frame(send, &Said::Hit(hit)).await?;
            }
        }
        // Passed on, and what comes back passed back as it comes.
        let reached = Arc::new(AtomicU32::new(1));
        if hops < q.max_hops {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let mut onward = path;
            onward.push(me);
            self.spread(&signed, &q, onward, tx, reached.clone());
            while let Some((mut hit, listing)) = rx.recv().await {
                if passed.pass(&mut hit, &listing) {
                    write_frame(send, &Said::Hit(hit)).await?;
                }
            }
        }
        write_frame(
            send,
            &Said::Done {
                reached: reached.load(Ordering::Relaxed),
            },
        )
        .await
    }

    /// Sends a query on to the peers it hasn't been through, each in a task of its own that
    /// sends what it hears to `tx`; `tx` closes when the last of them is done. `path` ends with
    /// this peer.
    fn spread(
        &self,
        signed: &Signed<Query>,
        q: &Query,
        path: Vec<[u8; 32]>,
        tx: mpsc::UnboundedSender<(Hit, Listing)>,
        reached: Arc<AtomicU32>,
    ) {
        // (Each hop below has `HOP_WAIT` to answer.)
        let below = (q.max_hops as usize + 1).saturating_sub(path.len()).max(1);
        let wait = HOP_WAIT * below as u32;
        for peer in self.targets(&path, &q.nonce) {
            let (node, signed, path, tx, reached) = (
                self.clone(),
                signed.clone(),
                path.clone(),
                tx.clone(),
                reached.clone(),
            );
            n0_future::task::spawn(async move {
                let who = peer.id.fmt_short();
                let asked = n0_future::time::timeout(
                    wait,
                    node.ask_search(peer, signed, path, tx, reached),
                )
                .await;
                match asked {
                    Ok(Err(why)) => debug!("public search: {who}: {why}"),
                    Err(_) => debug!("public search: {who} took too long"),
                    Ok(Ok(())) => {}
                }
            });
        }
    }

    /// The peers a query goes on to: those linked first, then others known, never one it has
    /// been through; a different few for each query.
    fn targets(&self, path: &[[u8; 32]], nonce: &[u8; 16]) -> Vec<EndpointAddr> {
        let order =
            |id: &EndpointId| *blake3::hash(&[&nonce[..], id.as_bytes()].concat()).as_bytes();
        let mut linked: Vec<EndpointAddr> =
            self.linked().into_iter().map(EndpointAddr::new).collect();
        linked.sort_by_key(|a| order(&a.id));
        let mut known = lock(&self.0.neighbours).clone();
        known.sort_by_key(|a| order(&a.id));
        let mut seen = HashSet::new();
        linked
            .into_iter()
            .chain(known)
            .filter(|a| !path.contains(a.id.as_bytes()) && seen.insert(a.id))
            .take(FANOUT)
            .collect()
    }

    async fn ask_search(
        &self,
        peer: EndpointAddr,
        query: Signed<Query>,
        path: Vec<[u8; 32]>,
        tx: mpsc::UnboundedSender<(Hit, Listing)>,
        reached: Arc<AtomicU32>,
    ) -> Result<(), String> {
        let conn = self.link(peer).await?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
        write_frame(&mut send, &Ask2::Search { query, path }).await?;
        let _ = send.finish();
        loop {
            match read_frame::<Said>(&mut recv, MAX_FRAME).await? {
                Said::Hit(hit) => {
                    if let Some(taken) = self.take(hit) {
                        let _ = tx.send(taken);
                    }
                }
                Said::Done { reached: r } => {
                    reached.fetch_add(r, Ordering::Relaxed);
                    return Ok(());
                }
                Said::Refused(why) => return Err(why),
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What has been passed on for a query: each document once (again only for sources not said
/// before, or a newer revision), and no more documents than the query's limit.
struct Passed {
    limit: usize,
    docs: HashMap<Key, (u32, HashSet<[u8; 32]>)>,
}

impl Passed {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            docs: HashMap::new(),
        }
    }

    /// Whether to pass `hit` on; its sources are cut to those not passed on before.
    fn pass(&mut self, hit: &mut Hit, listing: &Listing) -> bool {
        let key = listing.key();
        let room = self.docs.len() < self.limit;
        match self.docs.get_mut(&key) {
            Some((revision, _)) if *revision > listing.revision => false,
            Some((revision, sources)) if *revision == listing.revision => {
                hit.sources.retain(|s| sources.insert(*s));
                !hit.sources.is_empty()
            }
            None if !room => false,
            // New here, or a newer revision of one passed on.
            _ => {
                let sources = hit.sources.iter().copied().collect();
                self.docs.insert(key, (listing.revision, sources));
                true
            }
        }
    }
}

async fn write_frame<T: Serialize>(send: &mut SendStream, x: &T) -> Result<(), String> {
    let bytes = postcard::to_stdvec(x).map_err(|e| e.to_string())?;
    let framed = [&(bytes.len() as u32).to_le_bytes()[..], &bytes].concat();
    send.write_all(&framed).await.map_err(|e| e.to_string())
}

async fn read_frame<T: DeserializeOwned>(recv: &mut RecvStream, max: usize) -> Result<T, String> {
    let read = async {
        let mut len = [0u8; 4];
        recv.read_exact(&mut len).await.map_err(|e| e.to_string())?;
        let len = u32::from_le_bytes(len) as usize;
        if len > max {
            return Err("too long an answer".to_string());
        }
        let mut bytes = vec![0u8; len];
        recv.read_exact(&mut bytes)
            .await
            .map_err(|e| e.to_string())?;
        postcard::from_bytes(&bytes).map_err(|_| "not an answer".to_string())
    };
    n0_future::time::timeout(STALL, read)
        .await
        .map_err(|_| "no answer".to_string())?
}

// ---------------------------------------------------------------------------------------------
// Searching

/// A document a search found.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub listing: Listing,
    /// Peers said to keep its bytes (its owner is asked too).
    pub sources: Vec<EndpointId>,
    /// How many star it, as far as the peers that found it have heard.
    pub stars: u32,
    /// How many hops away it was found (0: known here already).
    pub hops: u8,
}

/// A search under way: [`Search::poll`] it from a system until it is [`Search::finished`].
pub struct Search {
    pub query: Query,
    rx: mpsc::UnboundedReceiver<(Hit, Listing)>,
    passed: Passed,
    reached: Arc<AtomicU32>,
    finished: bool,
}

impl Search {
    /// What has been found since the last call: a document once, and again when more peers
    /// are heard to keep it (their sources then).
    pub fn poll(&mut self) -> Vec<Found> {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok((mut hit, listing)) => {
                    if self.passed.pass(&mut hit, &listing) {
                        out.push(Found {
                            listing,
                            sources: hit
                                .sources
                                .iter()
                                .filter_map(|b| EndpointId::from_bytes(b).ok())
                                .collect(),
                            stars: hit.stars,
                            hops: hit.hops,
                        });
                    }
                }
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.finished = true;
                    break;
                }
            }
        }
        out
    }

    /// Every peer asked has answered, or taken too long.
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// How many peers the query has reached so far, as they report when they are done.
    pub fn reached(&self) -> u32 {
        self.reached.load(Ordering::Relaxed)
    }
}

/// Searches the public documents for `text` (words every result has; empty for the newest):
/// what this peer knows first, then what the peers within `hops` of it know, as it arrives.
/// `limit` is the most documents each peer answers with.
pub fn search(world: &mut World, text: &str, limit: u16, hops: u8) -> Result<Search, String> {
    let iroh = world
        .get_resource::<Iroh>()
        .ok_or("Searching the public documents needs cadrs to be online")?;
    let key = super::secret_key(iroh)?;
    let node = world.resource::<Node>().clone();
    // (The systems set it each frame; a search asked for before the first of them still goes.)
    *lock(&node.0.endpoint) = super::dial_from(iroh).ok();
    let query = Query {
        origin: key.public().to_string(),
        time: unix_now(),
        nonce: *uuid::Uuid::new_v4().as_bytes(),
        text: text.chars().take(search::MAX_TEXT).collect::<String>(),
        limit: limit.clamp(1, search::MAX_LIMIT),
        max_hops: hops.clamp(1, search::MAX_HOPS),
    };
    if query.text.len() > search::MAX_TEXT {
        return Err("Too long a search".into());
    }
    let signed = Signed::new(&query, &key)?;
    let (tx, rx) = mpsc::unbounded_channel();
    for hit in node.own(&query, 0) {
        if let Ok(listing) = hit.listing.open() {
            let _ = tx.send((hit, listing));
        }
    }
    let reached = Arc::new(AtomicU32::new(0));
    let (spreading, q, counted) = (node.clone(), query.clone(), reached.clone());
    let me = *key.public().as_bytes();
    // (On the network's runtime: the tasks it starts are that runtime's.)
    drop(iroh.spawn(async move { spreading.spread(&signed, &q, vec![me], tx, counted) }));
    Ok(Search {
        passed: Passed::new(usize::MAX),
        query,
        rx,
        reached,
        finished: false,
    })
}

// ---------------------------------------------------------------------------------------------
// Downloading

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Missing,
    Asked,
    Here,
}

/// A revision on its way: which blocks are here, asked for or missing.
#[derive(Default)]
struct Plan {
    manifest: Option<Arc<Manifest>>,
    slots: Vec<Slot>,
    blocks: Vec<Vec<u8>>,
}

impl Plan {
    /// The next blocks to ask for: up to `RUN` in a row that nobody has or is fetching.
    /// `Err(true)` when there are none now but some are being fetched (which may yet fail).
    fn claim(&mut self) -> Result<(usize, usize), bool> {
        let Some(from) = self.slots.iter().position(|s| *s == Slot::Missing) else {
            return Err(self.slots.contains(&Slot::Asked));
        };
        let count = self.slots[from..]
            .iter()
            .take(RUN)
            .take_while(|s| **s == Slot::Missing)
            .count();
        self.slots[from..from + count].fill(Slot::Asked);
        Ok((from, count))
    }

    fn complete(&self) -> bool {
        self.manifest.is_some() && self.slots.iter().all(|s| *s == Slot::Here)
    }
}

/// Where a revision's blocks are kept while it is on its way.
fn partial_dir(shared: &Shared, hash: &[u8; 32]) -> Option<PathBuf> {
    Some(shared.lock().dir.clone()?.join(PARTIAL_DIR).join(hex(hash)))
}

fn block_file(dir: &std::path::Path, i: usize) -> PathBuf {
    dir.join(format!("{i}.blk"))
}

/// Where block `i` of the revision with `hash` is kept while it is on its way, in the folder
/// the public documents are kept in ([`Shared::open`]).
pub fn partial_block(dir: &std::path::Path, hash: &[u8; 32], i: usize) -> PathBuf {
    block_file(&dir.join(PARTIAL_DIR).join(hex(hash)), i)
}

/// Fetches the revision with `hash` (`size` bytes, as its listing says) from `sources`: in
/// blocks from all that speak this protocol at once, each block checked; from a peer that
/// speaks only the first protocol, whole, when the blocks didn't all come. `progress` counts
/// the bytes here so far, the blocks kept from an earlier try among them.
pub(crate) async fn download(
    node: Node,
    hash: [u8; 32],
    size: u64,
    sources: Vec<EndpointAddr>,
    progress: Arc<AtomicU64>,
) -> Result<Vec<u8>, String> {
    let shared = node.0.shared.clone();
    let kept = shared.lock().revision(&hash);
    if let Some(bytes) = kept {
        progress.store(bytes.len() as u64, Ordering::Relaxed);
        return Ok(bytes);
    }
    let plan = Arc::new(Mutex::new(Plan::default()));
    let dir = partial_dir(&shared, &hash);
    let (tx, mut rx) = mpsc::unbounded_channel();
    for source in sources.iter().take(MAX_SOURCES).cloned() {
        let (node, plan, dir, progress, tx) = (
            node.clone(),
            plan.clone(),
            dir.clone(),
            progress.clone(),
            tx.clone(),
        );
        n0_future::task::spawn(async move {
            let who = source.id.fmt_short();
            let r = fetch_from(&node, source, hash, size, &plan, dir.as_deref(), &progress).await;
            let _ = tx.send(r.map_err(|e| format!("{who}: {e}")));
        });
    }
    drop(tx);
    // Until every block is here, or every source is done: a source still being reached (one
    // that is offline takes `LINK_WITHIN`) is not waited for once the others have sent it all.
    let mut errors = Vec::new();
    while !lock(&plan).complete() {
        match n0_future::time::timeout(Duration::from_millis(50), rx.recv()).await {
            Ok(Some(Err(why))) => {
                debug!("public download: {why}");
                errors.push(why);
            }
            Ok(Some(Ok(()))) | Err(_) => {}
            Ok(None) => break,
        }
    }
    let whole = {
        let plan = lock(&plan);
        plan.complete().then(|| plan.blocks.concat())
    };
    if let Some(bytes) = whole {
        // (Every block checked against the hash already: this is the whole checked once more.)
        if *blake3::hash(&bytes).as_bytes() != hash {
            return Err("The document did not match its listing".into());
        }
        if let Some(dir) = dir {
            let _ = cadrs_fs::remove_dir_all(dir);
        }
        return Ok(bytes);
    }
    // The first protocol, from every source at once as before: the first whole one wins.
    let endpoint = node.endpoint();
    let (tx, mut rx) = mpsc::unbounded_channel();
    for source in sources {
        let (endpoint, tx, count) = (endpoint.clone(), tx.clone(), progress.clone());
        n0_future::task::spawn(async move {
            let asked = super::Ask::Revision(hash);
            let r = super::ask(endpoint, source, asked, MAX_REVISION, Some(count))
                .await
                .and_then(|bytes| {
                    if *blake3::hash(&bytes).as_bytes() == hash {
                        Ok(bytes)
                    } else {
                        Err("The document did not match its listing".to_string())
                    }
                });
            let _ = tx.send(r);
        });
    }
    drop(tx);
    while let Some(r) = rx.recv().await {
        match r {
            Ok(bytes) => {
                progress.store(bytes.len() as u64, Ordering::Relaxed);
                return Ok(bytes);
            }
            Err(why) => errors.push(why),
        }
    }
    Err(match errors.first() {
        Some(why) => format!("Nobody who has it is online ({why})"),
        None => "Nobody who has it is online".to_string(),
    })
}

/// One source's part of a download: its manifest (which starts the plan, with the blocks kept
/// from an earlier try, if it is the first), then runs of blocks until none are missing.
async fn fetch_from(
    node: &Node,
    source: EndpointAddr,
    hash: [u8; 32],
    size: u64,
    plan: &Mutex<Plan>,
    dir: Option<&std::path::Path>,
    progress: &AtomicU64,
) -> Result<(), String> {
    let conn = node.link(source).await?;
    let manifest: Result<Manifest, String> = {
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
        write_frame(&mut send, &Ask2::Manifest(hash)).await?;
        let _ = send.finish();
        read_frame(&mut recv, MAX_MANIFEST).await?
    };
    let manifest = manifest?;
    manifest.check(&hash, MAX_REVISION as u64)?;
    if manifest.size != size {
        return Err("The document is not the size its listing says".into());
    }
    let manifest = {
        let mut plan = lock(plan);
        if plan.manifest.is_none() {
            let m = Arc::new(manifest);
            plan.slots = vec![Slot::Missing; m.count()];
            plan.blocks = vec![Vec::new(); m.count()];
            // What an earlier try kept, each block checked again.
            for i in 0..m.count() {
                let kept = dir.and_then(|d| cadrs_fs::read(block_file(d, i)).ok());
                if let Some(bytes) = kept.filter(|b| m.holds(&hash, i, b)) {
                    progress.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                    plan.slots[i] = Slot::Here;
                    plan.blocks[i] = bytes;
                }
            }
            plan.manifest = Some(m);
        }
        plan.manifest.clone().expect("set above")
    };
    loop {
        let claimed = lock(plan).claim();
        let (from, count) = match claimed {
            Ok(run) => run,
            Err(false) => return Ok(()),
            // Others are fetching the rest: theirs to finish, or this one's if they fail.
            Err(true) => {
                n0_future::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        let fetched = fetch_run(&conn, hash, &manifest, from, count, plan, dir, progress).await;
        if let Err(why) = fetched {
            // What didn't come is someone else's to fetch.
            for s in &mut lock(plan).slots[from..from + count] {
                if *s == Slot::Asked {
                    *s = Slot::Missing;
                }
            }
            return Err(why);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_run(
    conn: &Connection,
    hash: [u8; 32],
    manifest: &Manifest,
    from: usize,
    count: usize,
    plan: &Mutex<Plan>,
    dir: Option<&std::path::Path>,
    progress: &AtomicU64,
) -> Result<(), String> {
    let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
    let ask = Ask2::Blocks {
        hash,
        from: from as u32,
        count: count as u32,
    };
    write_frame(&mut send, &ask).await?;
    let _ = send.finish();
    read_frame::<Result<(), String>>(&mut recv, MAX_FRAME).await??;
    for i in from..from + count {
        let mut block = vec![0u8; manifest.span(i).1];
        n0_future::time::timeout(STALL, recv.read_exact(&mut block))
            .await
            .map_err(|_| "stopped sending".to_string())?
            .map_err(|e| e.to_string())?;
        if !manifest.holds(&hash, i, &block) {
            return Err("sent something else than the document".into());
        }
        if let Some(dir) = dir {
            let file = block_file(dir, i);
            let tmp = file.with_extension("tmp");
            let written = cadrs_fs::create_dir_all(dir)
                .and_then(|()| cadrs_fs::write(&tmp, &block))
                .and_then(|()| cadrs_fs::rename(&tmp, &file));
            if let Err(e) = written {
                debug!("cannot keep a block of a public revision: {e}");
            }
        }
        progress.fetch_add(block.len() as u64, Ordering::Relaxed);
        let mut plan = lock(plan);
        plan.blocks[i] = block;
        plan.slots[i] = Slot::Here;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// In the app

#[derive(Debug, Clone)]
pub(crate) struct Handler2(Node);

pub(crate) fn handler(node: Node) -> Handler2 {
    Handler2(node)
}

impl std::fmt::Debug for Node {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("public::Node")
    }
}

impl ProtocolHandler for Handler2 {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        if !self.0.0.serving.load(Ordering::Relaxed) {
            connection.close(1u32.into(), b"off");
            return Ok(());
        }
        self.0.keep(&connection);
        self.0.clone().answer_on(connection).await;
        Ok(())
    }
}

/// Keeps the node's endpoint and the peers it knows as they are: the peers the app starts
/// from and those in the public room.
pub(super) fn keep_node(
    node: Res<Node>,
    iroh: Option<Res<Iroh>>,
    peers: Res<super::PublicPeers>,
    room: Res<super::PublicRoom>,
    members: bevy::ecs::system::Query<&bevy_iroh::prelude::Members>,
    peer: bevy::ecs::system::Query<&bevy_iroh::prelude::Peer>,
) {
    let Some(iroh) = iroh else {
        if lock(&node.0.endpoint).take().is_some() {
            lock(&node.0.links).clear();
        }
        return;
    };
    let me = iroh.id();
    {
        let mut endpoint = lock(&node.0.endpoint);
        if endpoint.is_none() {
            *endpoint = super::dial_from(&iroh).ok();
        }
    }
    let mut known: Vec<EndpointAddr> = Vec::new();
    let mut add = |a: EndpointAddr| {
        if a.id != me && !known.iter().any(|k| k.id == a.id) {
            known.push(a);
        }
    };
    for a in &peers.0 {
        add(a.clone());
    }
    if let Some(m) = room.room.and_then(|r| members.get(r).ok()) {
        for p in m.iter().take(32) {
            if let Ok(p) = peer.get(p) {
                add(EndpointAddr::new(p.id));
            }
        }
    }
    let mut neighbours = lock(&node.0.neighbours);
    if neighbours.len() != known.len() || neighbours.iter().zip(&known).any(|(a, b)| a != b) {
        *neighbours = known;
    }
}
