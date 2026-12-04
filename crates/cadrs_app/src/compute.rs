//! P2P compute (issue #146): the two feature flags put to work.
//!
//! - **P2P Compute Use** (`p2p_compute_use`): the kernel's rebuilds, exports and drawing views go
//!   to the peers listed under it too (Preferences › Feature flags, *Compute on*), through
//!   `cadrs_net::compute`. Each Part Studio goes to the same one of them every time (of those
//!   reached); with *Also compute here* (on by default) this machine does each job at the same
//!   time and the first answer is taken. The features a rebuild computes side by side are spread
//!   over them too, never waited for.
//! - **P2P Compute Provide** (`p2p_compute_provide`): this machine does the kernel work of the
//!   peers listed under it (*Compute for*), while cadrs is online, at a lower priority than its
//!   own. What it works out is kept apart from its own snapshots and shared by everyone it
//!   computes for.
//! - Both need the network on (the top bar's network button); the dialog's status says so.
//!   Nothing of it runs in a page (no kernel process there), or where the network can't start
//!   (scenarios, headless runs, `CADRS_NET=0`).
//!
//! The kernel's side, which lanes the work goes to and how answers race, is
//! `cadrs_core::rebuild::process`.

use bevy::prelude::*;
use cadrs_core::preferences::{FeatureFlags, PeerId, PeerList};
#[cfg(not(target_arch = "wasm32"))]
use cadrs_core::rebuild::process::{self, ComputeStatus};
use cadrs_ui::i18n::tr;
#[cfg(not(target_arch = "wasm32"))]
use cadrs_ui::i18n::tr_with;

#[cfg(not(target_arch = "wasm32"))]
use crate::feature_flags::InForce;
#[cfg(not(target_arch = "wasm32"))]
use crate::preferences_ui::LocalPreferences;

pub struct ComputePlugin;

impl Plugin for ComputePlugin {
    fn build(&self, app: &mut App) {
        #[cfg(not(target_arch = "wasm32"))]
        app.add_systems(Update, (apply, follow_served));
        let _ = app;
    }
}

/// What the node and the kernel are told: whom to compute for, whom to ask, whether to race.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wanted {
    pub provide: bool,
    pub allowed: Vec<PeerId>,
    pub peers: Vec<PeerId>,
    pub here_too: bool,
}

/// What the flags and the preferences ask for.
pub fn wanted(flags: FeatureFlags, prefs: &cadrs_core::preferences::Preferences) -> Wanted {
    let ids = |l: &PeerList| l.iter().collect::<Vec<_>>();
    Wanted {
        provide: flags.p2p_compute_provide,
        allowed: if flags.p2p_compute_provide {
            ids(&prefs.compute.allowed)
        } else {
            Vec::new()
        },
        peers: if flags.p2p_compute_use {
            ids(&prefs.compute.peers)
        } else {
            Vec::new()
        },
        here_too: prefs.compute.here_too,
    }
}

/// A cadrs ID as the node's key (`None`: no key has these bytes).
fn endpoint(id: PeerId) -> Option<cadrs_net::bevy_iroh::iroh::EndpointId> {
    cadrs_net::bevy_iroh::iroh::PublicKey::from_bytes(&id.0).ok()
}

/// Whether `id` is some node's cadrs ID (64 hexadecimal digits can be bytes no key has).
pub fn is_key(id: PeerId) -> bool {
    endpoint(id).is_some()
}

/// Tells the node and the kernel what is wanted, when that changes or the node starts.
#[cfg(not(target_arch = "wasm32"))]
fn apply(
    flags: InForce,
    prefs: Option<Res<LocalPreferences>>,
    compute: Option<Res<cadrs_net::compute::Compute>>,
    iroh: Option<Res<cadrs_net::bevy_iroh::Iroh>>,
    mut told: Local<Option<(Wanted, bool)>>,
) {
    let (Some(prefs), Some(compute)) = (prefs, compute) else {
        return;
    };
    let want = wanted(flags.all(), &prefs.0);
    let online = iroh.is_some();
    if told.as_ref() == Some(&(want.clone(), online)) {
        return;
    }
    *told = Some((want.clone(), online));
    compute.set_gate(cadrs_net::compute::Gate {
        provide: want.provide,
        allowed: want.allowed.iter().copied().filter_map(endpoint).collect(),
    });
    compute.set_peers(
        want.peers
            .iter()
            .copied()
            .filter_map(endpoint)
            .map(cadrs_net::bevy_iroh::iroh::EndpointAddr::from)
            .collect(),
    );
    process::compute_here_too(want.here_too);
}

/// While another peer is connected to compute here, what this machine builds is written soon
/// (a moment after each rebuild, not after a few idle seconds), for that peer's requests to
/// find; not otherwise, so providing costs nothing while no one uses it. Looked at once a
/// second.
#[cfg(not(target_arch = "wasm32"))]
fn follow_served(
    compute: Option<Res<cadrs_net::compute::Compute>>,
    mut last: Local<Option<(web_time::Instant, bool)>>,
) {
    let Some(compute) = compute else {
        return;
    };
    if last.is_some_and(|(at, _)| at.elapsed() < std::time::Duration::from_secs(1)) {
        return;
    }
    let on = compute.served_peers() > 0;
    if last.is_none_or(|(_, was)| was != on) {
        process::set_providing(on);
    }
    *last = Some((web_time::Instant::now(), on));
}

/// `why` (a [`process::why`], or another text, shown as it is) in the person's language.
#[cfg(not(target_arch = "wasm32"))]
fn why_text(why: &str) -> String {
    use process::why::*;
    let key = match why {
        OFF => "preferences-compute-why-off",
        NOT_ALLOWED => "preferences-compute-why-not-allowed",
        RELEASE => "preferences-compute-why-release",
        BUILD => "preferences-compute-why-build",
        IN_APP => "preferences-compute-why-in-app",
        BUSY => "preferences-compute-why-busy",
        NO_KERNEL => "preferences-compute-why-no-kernel",
        NOT_CONNECTED => "preferences-compute-why-not-connected",
        NO_ANSWER => "preferences-compute-why-no-answer",
        LOST => "preferences-compute-why-lost",
        NOT_CADRS => "preferences-compute-why-not-cadrs",
        OFFLINE => "preferences-compute-why-offline",
        NOT_HERE => "preferences-compute-why-not-here",
        other => return other.to_string(),
    };
    tr(key)
}

/// The dialog's status of P2P compute with `flags` (as the dialog has them): the network, the
/// peers asked, where the last job went, and how many peers this machine computes for.
pub fn status(world: &World, flags: FeatureFlags) -> String {
    if !flags.p2p_compute_use && !flags.p2p_compute_provide {
        return String::new();
    }
    let online = world.contains_resource::<cadrs_net::bevy_iroh::Iroh>();
    if !online {
        return tr("preferences-compute-offline");
    }
    #[allow(unused_mut)]
    let mut lines: Vec<String> = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(compute) = world.get_resource::<cadrs_net::compute::Compute>() {
        use cadrs_net::compute::PeerState;
        if flags.p2p_compute_use {
            for (id, state) in compute.peer_states() {
                let peer = id.fmt_short().to_string();
                lines.push(match state {
                    PeerState::Connected => {
                        tr_with("preferences-compute-peer-connected", &[("peer", &peer)])
                    }
                    PeerState::Connecting => {
                        tr_with("preferences-compute-peer-connecting", &[("peer", &peer)])
                    }
                    PeerState::Failed(why) => tr_with(
                        "preferences-compute-peer-failed",
                        &[("peer", &peer), ("why", &why_text(&why))],
                    ),
                });
            }
            let short = |p: &str| p.chars().take(10).collect::<String>();
            lines.push(match process::compute_status() {
                ComputeStatus::Here => tr("preferences-compute-last-here"),
                ComputeStatus::Elsewhere { peer } => {
                    tr_with("preferences-compute-last-there", &[("peer", &short(&peer))])
                }
                ComputeStatus::Unreachable { peer, why } => tr_with(
                    "preferences-compute-last-unreachable",
                    &[("peer", &short(&peer)), ("why", &why_text(&why))],
                ),
            });
        }
        if flags.p2p_compute_provide {
            let count = compute.served_peers().to_string();
            lines.push(tr_with("preferences-compute-serving", &[("count", &count)]));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadrs_core::preferences::Preferences;

    #[test]
    fn the_flags_decide_what_is_asked_for() {
        let mut p = Preferences::default();
        p.compute.peers = PeerList::parse(&"ab".repeat(32)).unwrap();
        p.compute.allowed = PeerList::parse(&"cd".repeat(32)).unwrap();
        // Off: nothing, though peers are listed.
        let off = wanted(FeatureFlags::default(), &p);
        assert!(!off.provide && off.peers.is_empty() && off.allowed.is_empty() && off.here_too);
        // Each flag by itself.
        let using = wanted(
            FeatureFlags {
                p2p_compute_use: true,
                ..Default::default()
            },
            &p,
        );
        assert_eq!(using.peers, p.compute.peers.iter().collect::<Vec<_>>());
        assert!(!using.provide && using.allowed.is_empty());
        let providing = wanted(
            FeatureFlags {
                p2p_compute_provide: true,
                ..Default::default()
            },
            &p,
        );
        assert!(providing.provide && providing.peers.is_empty());
        assert_eq!(
            providing.allowed,
            p.compute.allowed.iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_cadrs_id_is_the_nodes_key() {
        let key = cadrs_net::bevy_iroh::iroh::SecretKey::generate().public();
        let id = PeerId::parse(&key.to_string()).unwrap();
        assert_eq!(endpoint(id), Some(key));
    }
}
