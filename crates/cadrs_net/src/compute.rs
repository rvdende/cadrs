//! P2P compute (issue #146): kernel work done by other peers, and for them, on an ALPN of our
//! own ([`ALPN`]), so the connection is encrypted to each peer's key and dialled by its cadrs ID.
//!
//! - **Providing** (the *P2P Compute Provide* flag): [`handler`] takes each stream a peer opens
//!   and hands it to `cadrs_core::rebuild::process::serve`, which starts a kernel process for it
//!   and relays. A peer the [`Gate`] doesn't let in hears why, and nothing starts. Connections
//!   of peers no longer let in are closed ([`Compute::set_gate`]).
//! - **Using** (the *P2P Compute Use* flag): [`Compute::set_peers`] names the peers to ask. This
//!   node keeps a connection to each ([`keep_dialing`], again after a while when one fails) and
//!   gives the kernel a way to reach each ([`cadrs_core::rebuild::process::compute_elsewhere`]):
//!   a new stream on that connection, relayed through a socket on the loopback interface (the
//!   kernel's connection is a TCP stream). A peer not connected fails at once, so the work goes
//!   on here meanwhile.
//! - Not in a page: a page has no kernel process to send, nor one to serve with.

use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use bevy::prelude::*;
use bevy_iroh::Iroh;
use bevy_iroh::iroh::endpoint::{Connection, RecvStream, SendStream};
use bevy_iroh::iroh::protocol::{AcceptError, ProtocolHandler};
use bevy_iroh::iroh::{EndpointAddr, EndpointId};
use cadrs_core::rebuild::process;
use web_time::Instant;

/// The protocol: one stream per kernel connection, the kernel process's messages on it.
pub const ALPN: &[u8] = b"cadrs/kernel/1";

/// How long a peer has to answer a dial.
const REACH_WITHIN: Duration = Duration::from_secs(15);

/// How long after a failed dial a peer is dialled again.
const DIAL_AGAIN: Duration = Duration::from_secs(10);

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
    pub fn refusal(&self, peer: &EndpointId) -> Option<String> {
        if !self.provide {
            Some("it doesn't compute for others now".into())
        } else if !self.allowed.contains(peer) {
            Some("it doesn't compute for this cadrs ID".into())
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
            served.retain(|c| {
                let keep = gate.refusal(&c.remote_id()).is_none();
                if !keep {
                    c.close(1u32.into(), b"no longer computed for");
                }
                keep
            });
        }
    }

    /// The peers to ask (in order: the first connected does the work), or none: the kernel
    /// works here only.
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
        process::compute_elsewhere(
            ids.into_iter()
                .map(|id| (connector(self.0.clone(), id), id.to_string()))
                .collect(),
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

    /// How many peers' connections are open to this node for compute.
    pub fn served_peers(&self) -> usize {
        self.0.served.lock().map(|s| s.len()).unwrap_or(0)
    }
}

fn live(c: &Connection) -> bool {
    c.close_reason().is_none()
}

/// The kernel's way to `id`: a new stream on its connection, relayed through the loopback
/// interface. Fails at once while `id` isn't connected.
fn connector(inner: Arc<Inner>, id: EndpointId) -> process::Connect {
    Arc::new(move || {
        let conn = inner
            .peers
            .lock()
            .ok()
            .and_then(|p| p.iter().find(|p| p.addr.id == id)?.conn.clone())
            .filter(live)
            .ok_or_else(|| io::Error::other("not connected to it"))?;
        let runtime = inner
            .runtime
            .lock()
            .ok()
            .and_then(|r| r.clone())
            .ok_or_else(|| io::Error::other("the network isn't running"))?;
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
        let gate = || self.0.gate.read().map(|g| g.refusal(&from)).ok().flatten();
        if gate().is_none()
            && let Ok(mut served) = self.0.served.lock()
        {
            served.push(connection.clone());
        }
        // A stream per kernel connection: each its own kernel process.
        while let Ok((send, recv)) = connection.accept_bi().await {
            let refused = gate();
            let Ok((ours, theirs)) = loopback_pair() else {
                break;
            };
            let serving = std::thread::Builder::new()
                .name("cadrs-compute".into())
                .spawn(move || {
                    if let Err(e) = process::serve(theirs, refused) {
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
        if p.conn.as_ref().is_some_and(|c| !live(c)) {
            p.conn = None;
            p.retry_at = Some(now);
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
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("it didn't answer".to_string()),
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
