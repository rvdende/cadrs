//! P2P compute (issue #146): kernel work done by other peers, and for them, on an ALPN of our
//! own ([`ALPN`]), so the connection is encrypted to each peer's key and dialled by its cadrs ID.
//!
//! - **Providing** (the *P2P Compute Provide* flag): [`handler`] takes each stream a peer opens
//!   and hands it to `cadrs_core::rebuild::process::serve`, which starts a kernel process for it
//!   and relays. A peer the [`Gate`] doesn't let in has its connection closed at once with the
//!   reason, and nothing starts; so are those of peers no longer let in ([`Compute::set_gate`]).
//!   A peer has at most [`STREAMS_PER_PEER`] kernel processes here.
//! - **Using** (the *P2P Compute Use* flag): [`Compute::set_peers`] names the peers to ask. This
//!   node keeps a connection to each ([`keep_dialing`], again after a while when one fails) and
//!   gives the kernel a way to reach each ([`cadrs_core::rebuild::process::compute_elsewhere`]):
//!   a new stream on that connection, relayed through a socket on the loopback interface (the
//!   kernel's connection is a TCP stream). A peer not connected fails at once (with why, as the
//!   peer said it when it refused), so the work goes on here meanwhile.
//! - Not in a page: a page has no kernel process to send, nor one to serve with.

use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use bevy::prelude::*;
use bevy_iroh::Iroh;
use bevy_iroh::iroh::endpoint::ConnectionError;
use bevy_iroh::iroh::endpoint::{Connection, RecvStream, SendStream};
use bevy_iroh::iroh::protocol::{AcceptError, ProtocolHandler};
use bevy_iroh::iroh::{EndpointAddr, EndpointId};
use cadrs_core::rebuild::process::{self, why};
use web_time::Instant;

/// The protocol: one stream per kernel connection, the kernel process's messages on it.
pub const ALPN: &[u8] = b"cadrs/kernel/1";

/// How long a peer has to answer a dial.
const REACH_WITHIN: Duration = Duration::from_secs(15);

/// How long after a failed dial, or a refusal, a peer is dialled again.
const DIAL_AGAIN: Duration = Duration::from_secs(10);

/// How long after a connection is lost it is dialled again.
const DIAL_LOST: Duration = Duration::from_secs(1);

/// A connection's close code when it is refused (its reason says why, [`why`]).
const REFUSED: u32 = 2;

/// How many kernel processes a peer may have here at once: one for its rebuilds and one for
/// the features it sends out, twice over while its list of peers changes (those of the old
/// list end with their work).
pub const STREAMS_PER_PEER: usize = 4;

/// Whom this node computes for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gate {
    /// The *P2P Compute Provide* flag.
    pub provide: bool,
    /// The peers let in.
    pub allowed: Vec<EndpointId>,
}

impl Gate {
    /// Why `peer` isn't served, if it isn't.
    pub fn refusal(&self, peer: &EndpointId) -> Option<&'static str> {
        if !self.provide {
            Some(why::OFF)
        } else if !self.allowed.contains(peer) {
            Some(why::NOT_ALLOWED)
        } else {
            None
        }
    }
}

/// A peer asked to compute, as this node sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerState {
    Connecting,
    Connected,
    /// The last dial failed, and why (dialled again after a while).
    Failed(String),
}

struct Peer {
    addr: EndpointAddr,
    conn: Option<Connection>,
    dialing: bool,
    retry_at: Option<Instant>,
    error: Option<String>,
}

#[derive(Default)]
struct Inner {
    gate: RwLock<Gate>,
    /// The connections of peers being computed for.
    served: Mutex<Vec<Connection>>,
    /// How many kernel processes each peer has here ([`STREAMS_PER_PEER`]).
    streams: Mutex<std::collections::HashMap<EndpointId, usize>>,
    /// This node, when it is home to Part Studios too ([`Compute::set_me`]).
    me: Mutex<Option<EndpointId>>,
    /// The peers asked to compute, in order.
    peers: Mutex<Vec<Peer>>,
    /// The network's runtime, for the streams the kernel opens from its own thread.
    runtime: Mutex<Option<tokio::runtime::Handle>>,
    /// The runtime has been asked for since the node started.
    asked: Mutex<bool>,
}

/// This node's compute, both ways (a resource; clones share it).
#[derive(Resource, Clone, Default)]
pub struct Compute(Arc<Inner>);

impl Compute {
    /// Computes for the peers `gate` lets in from now on; connections of others end.
    pub fn set_gate(&self, gate: Gate) {
        if let Ok(mut g) = self.0.gate.write() {
            if *g == gate {
                return;
            }
            *g = gate.clone();
        }
        if let Ok(mut served) = self.0.served.lock() {
            served.retain(|c| match gate.refusal(&c.remote_id()) {
                Some(why) => {
                    c.close(REFUSED.into(), why.as_bytes());
                    false
                }
                None => true,
            });
        }
    }

    /// This node is home to some Part Studios too (`Some`: its ID, when it computes for others
    /// as well), or only the peers asked are (`None`). Two coworkers who each compute for the
    /// other then split the Part Studios between them, each built where it is edited most.
    pub fn set_me(&self, me: Option<EndpointId>) {
        if let Ok(mut m) = self.0.me.lock() {
            if *m == me {
                return;
            }
            *m = me;
        }
        self.tell_kernel();
    }

    /// The peers to ask, or none: the kernel works here only. Each Part Studio goes to one of
    /// them ([`process::compute_elsewhere`]).
    pub fn set_peers(&self, peers: Vec<EndpointAddr>) {
        {
            let Ok(mut known) = self.0.peers.lock() else {
                return;
            };
            let same = known.len() == peers.len()
                && known.iter().zip(&peers).all(|(k, p)| k.addr.id == p.id);
            if same {
                return;
            }
            let mut old: Vec<Peer> = std::mem::take(&mut *known);
            for addr in peers {
                let kept = old
                    .iter()
                    .position(|p| p.addr.id == addr.id)
                    .map(|i| old.swap_remove(i));
                known.push(kept.unwrap_or(Peer {
                    addr,
                    conn: None,
                    dialing: false,
                    retry_at: None,
                    error: None,
                }));
            }
            for gone in old {
                if let Some(c) = gone.conn {
                    c.close(0u32.into(), b"done");
                }
            }
        }
        self.tell_kernel();
    }

    /// The kernel's ways to the peers asked.
    fn tell_kernel(&self) {
        let ids: Vec<EndpointId> = self
            .0
            .peers
            .lock()
            .map(|p| p.iter().map(|p| p.addr.id).collect())
            .unwrap_or_default();
        let me = self
            .0
            .me
            .lock()
            .ok()
            .and_then(|m| *m)
            .map(|m| m.to_string());
        process::compute_elsewhere(
            ids.into_iter()
                .map(|id| (connector(self.0.clone(), id), id.to_string()))
                .collect(),
            me,
        );
    }

    /// The peers asked, and how each is.
    pub fn peer_states(&self) -> Vec<(EndpointId, PeerState)> {
        self.0
            .peers
            .lock()
            .map(|peers| {
                peers
                    .iter()
                    .map(|p| {
                        let state = if p.conn.as_ref().is_some_and(live) {
                            PeerState::Connected
                        } else if let (false, Some(e)) = (p.dialing, &p.error) {
                            PeerState::Failed(e.clone())
                        } else {
                            PeerState::Connecting
                        };
                        (p.addr.id, state)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How many kernel processes this node runs for other peers now.
    pub fn served_streams(&self) -> usize {
        self.0.streams.lock().map(|s| s.values().sum()).unwrap_or(0)
    }

    /// How many peers have connections open to this node for compute.
    pub fn served_peers(&self) -> usize {
        self.0
            .served
            .lock()
            .map(|s| {
                let ids: std::collections::HashSet<EndpointId> = s
                    .iter()
                    .filter(|c| live(c))
                    .map(|c| c.remote_id())
                    .collect();
                ids.len()
            })
            .unwrap_or(0)
    }
}

fn live(c: &Connection) -> bool {
    c.close_reason().is_none()
}

/// Why `c` closed, as the peer said it when it refused ([`REFUSED`]); else that it was lost.
/// And whether it was refused.
fn closed_why(c: &Connection) -> (String, bool) {
    match c.close_reason() {
        Some(ConnectionError::ApplicationClosed(a))
            if a.error_code.into_inner() == u64::from(REFUSED) =>
        {
            (String::from_utf8_lossy(&a.reason).into_owned(), true)
        }
        _ => (why::LOST.to_string(), false),
    }
}

/// The kernel's way to `id`: a new stream on its connection, relayed through the loopback
/// interface. Fails at once while `id` isn't connected.
fn connector(inner: Arc<Inner>, id: EndpointId) -> process::Connect {
    Arc::new(move || {
        let conn = inner
            .peers
            .lock()
            .ok()
            .and_then(|p| {
                let p = p.iter().find(|p| p.addr.id == id)?;
                Some(match p.conn.as_ref() {
                    Some(c) if live(c) => Ok(c.clone()),
                    Some(c) => Err(closed_why(c).0),
                    None => Err(p.error.clone().unwrap_or_else(|| why::NOT_CONNECTED.into())),
                })
            })
            .unwrap_or_else(|| Err(why::NOT_CONNECTED.into()))
            .map_err(io::Error::other)?;
        let runtime = inner
            .runtime
            .lock()
            .ok()
            .and_then(|r| r.clone())
            .ok_or_else(|| io::Error::other(why::OFFLINE))?;
        let (ours, theirs) = loopback_pair()?;
        runtime.spawn(async move {
            // (Failing, `ours` is dropped: the kernel's end reads that it closed.)
            if let Ok((send, recv)) = conn.open_bi().await {
                pump(ours, send, recv).await;
            }
        });
        Ok(theirs)
    })
}

/// Two ends of a TCP connection on the loopback interface: the one this process connected, and
/// the one it accepted from itself (another program that connects first is turned away).
fn loopback_pair() -> io::Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let ours = TcpStream::connect(listener.local_addr()?)?;
    let mine = ours.local_addr()?;
    loop {
        let (theirs, from) = listener.accept()?;
        if from == mine {
            return Ok((ours, theirs));
        }
    }
}

/// Copies between a loopback end and a peer's stream, both ways, until both have ended.
async fn pump(local: TcpStream, mut send: SendStream, mut recv: RecvStream) {
    use tokio::io::AsyncWriteExt;
    if local.set_nonblocking(true).is_err() {
        return;
    }
    let Ok(local) = tokio::net::TcpStream::from_std(local) else {
        return;
    };
    let _ = local.set_nodelay(true);
    let (mut from_local, mut to_local) = local.into_split();
    let up = async {
        let _ = tokio::io::copy(&mut from_local, &mut send).await;
        let _ = send.finish();
    };
    let down = async {
        let _ = tokio::io::copy(&mut recv, &mut to_local).await;
        let _ = to_local.shutdown().await;
    };
    tokio::join!(up, down);
}

/// Serves the compute protocol for `compute`'s gate.
pub fn handler(compute: Compute) -> Handler {
    Handler(compute.0)
}

#[derive(Clone)]
pub struct Handler(Arc<Inner>);

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("compute::Handler")
    }
}

impl ProtocolHandler for Handler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let from = connection.remote_id();
        let refusal = || {
            self.0
                .gate
                .read()
                .map(|g| g.refusal(&from))
                .unwrap_or(Some(why::OFF))
        };
        // A peer not let in hears why at once; nothing starts for it.
        if let Some(why) = refusal() {
            connection.close(REFUSED.into(), why.as_bytes());
            return Ok(());
        }
        if let Ok(mut served) = self.0.served.lock() {
            served.push(connection.clone());
        }
        // A stream per kernel connection: each its own kernel process.
        while let Ok((mut send, recv)) = connection.accept_bi().await {
            // (Let out since it connected: [`Compute::set_gate`] closes it too.)
            if let Some(why) = refusal() {
                connection.close(REFUSED.into(), why.as_bytes());
                break;
            }
            let Some(place) = Place::take(&self.0, from) else {
                // As `serve` would refuse it, without starting anything.
                let _ = send.write_all(&process::refusal(why::BUSY)).await;
                let _ = send.finish();
                continue;
            };
            let Ok((ours, theirs)) = loopback_pair() else {
                break;
            };
            let serving = std::thread::Builder::new()
                .name("cadrs-compute".into())
                .spawn(move || {
                    let _place = place;
                    if let Err(e) = process::serve(theirs, None) {
                        info!("compute for {}: {e}", from.fmt_short());
                    }
                });
            if serving.is_err() {
                break;
            }
            tokio::spawn(pump(ours, send, recv));
        }
        if let Ok(mut served) = self.0.served.lock() {
            served.retain(|c| c.stable_id() != connection.stable_id());
        }
        Ok(())
    }
}

/// One of a peer's kernel processes here ([`STREAMS_PER_PEER`]), given back when dropped.
struct Place(Arc<Inner>, EndpointId);

impl Place {
    fn take(inner: &Arc<Inner>, peer: EndpointId) -> Option<Place> {
        let mut streams = inner.streams.lock().ok()?;
        let n = streams.entry(peer).or_default();
        if *n >= STREAMS_PER_PEER {
            return None;
        }
        *n += 1;
        Some(Place(inner.clone(), peer))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        if let Ok(mut streams) = self.0.streams.lock()
            && let Some(n) = streams.get_mut(&self.1)
        {
            *n -= 1;
            if *n == 0 {
                streams.remove(&self.1);
            }
        }
    }
}

/// Keeps a connection to each peer asked to compute while the node runs: dialled again a while
/// after one fails or ends.
pub fn keep_dialing(iroh: Option<Res<Iroh>>, compute: Res<Compute>) {
    let inner = &compute.0;
    let Some(iroh) = iroh else {
        // Offline: no connections, no runtime (a new one comes with the next start).
        if let Ok(mut peers) = inner.peers.lock() {
            for p in peers.iter_mut() {
                p.conn = None;
                p.dialing = false;
            }
        }
        if let Ok(mut r) = inner.runtime.lock() {
            *r = None;
        }
        if let Ok(mut a) = inner.asked.lock() {
            *a = false;
        }
        return;
    };
    if let Ok(mut asked) = inner.asked.lock()
        && (!*asked || iroh.is_added())
    {
        *asked = true;
        let to = inner.clone();
        let _ = iroh.spawn(async move {
            if let Ok(mut r) = to.runtime.lock() {
                *r = Some(tokio::runtime::Handle::current());
            }
        });
    }
    let Ok(mut peers) = inner.peers.lock() else {
        return;
    };
    let now = Instant::now();
    for p in peers.iter_mut() {
        if let Some(c) = p.conn.take_if(|c| !live(c)) {
            // Refused: as the dial would be again for a while.
            let (why, refused) = closed_why(&c);
            p.error = Some(why);
            p.retry_at = Some(now + if refused { DIAL_AGAIN } else { DIAL_LOST });
        }
        if p.conn.is_some() || p.dialing || p.retry_at.is_some_and(|at| now < at) {
            continue;
        }
        p.dialing = true;
        let (endpoint, addr, to) = (iroh.endpoint(), p.addr.clone(), inner.clone());
        let _ = iroh.spawn(async move {
            let id = addr.id;
            let dialled = tokio::time::timeout(REACH_WITHIN, endpoint.connect(addr, ALPN)).await;
            let result = match dialled {
                Ok(Ok(c)) => Ok(c),
                Ok(Err(e)) => {
                    info!("compute: dialling {} failed: {e}", id.fmt_short());
                    Err(why::NO_ANSWER.to_string())
                }
                Err(_) => Err(why::NO_ANSWER.to_string()),
            };
            if let Ok(mut peers) = to.peers.lock()
                && let Some(p) = peers.iter_mut().find(|p| p.addr.id == id)
            {
                p.dialing = false;
                match result {
                    Ok(c) => {
                        p.conn = Some(c);
                        p.error = None;
                        p.retry_at = None;
                    }
                    Err(e) => {
                        p.error = Some(e);
                        p.retry_at = Some(Instant::now() + DIAL_AGAIN);
                    }
                }
            }
        });
    }
}
