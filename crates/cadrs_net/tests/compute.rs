//! P2P compute between two peers in one process, over real iroh with no relay: a rebuild goes to
//! the peer that computes for this one and comes back the same as here; a peer that refuses, or
//! stops computing in the middle, leaves the work to this machine's kernel.
//!
//! A `main` of its own (`harness = false`): the kernel is the process's (it starts with the
//! first job), and this executable is the kernel process both peers start (`--kernel-process`).

use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_iroh::{Iroh, Relays};
use cadrs_core::rebuild::{self, process};
use cadrs_net::NetPlugin;
use cadrs_net::compute::{Compute, Gate, PeerState};

const PATIENCE: Duration = Duration::from_secs(60);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(at) = args.iter().position(|a| a == process::ARG) {
        std::process::exit(process::main(&args[at + 1..]));
    }
    a_peer_computes_for_another_and_the_work_comes_home_when_it_stops();
    println!("test a_peer_computes_for_another_and_the_work_comes_home_when_it_stops ... ok");
}

fn peer(name: &str) -> App {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        NetPlugin {
            identity: None,
            display_name: name.into(),
            relays: Relays::Disabled,
            autostart: true,
        },
    ));
    app
}

fn volume(b: &rebuild::Build) -> f64 {
    b.parts.iter().map(|p| p.mass.unwrap().volume).sum()
}

/// Updates both until `done`.
fn until(a: &mut App, b: &mut App, what: &str, mut done: impl FnMut(&mut App, &mut App) -> bool) {
    let start = Instant::now();
    while !done(a, b) {
        a.update();
        b.update();
        assert!(start.elapsed() < PATIENCE, "gave up waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn a_peer_computes_for_another_and_the_work_comes_home_when_it_stops() {
    process::use_process(std::env::current_exe().unwrap(), Vec::new());
    let features = cadrs_core::samples::bracket_pair::bracket();

    // Here first: what the bracket is.
    let here = rebuild::build(&features);
    assert!(here.errors.is_empty(), "{:?}", here.errors);
    let expected = volume(&here);
    assert!(expected > 0.0);
    assert_eq!(process::compute_status(), process::ComputeStatus::Here);

    let mut workstation = peer("Workstation");
    let mut laptop = peer("Laptop");
    for _ in 0..3 {
        workstation.update();
        laptop.update();
    }
    let laptop_id = laptop.world().resource::<Iroh>().id();
    let workstation_addr = workstation
        .world()
        .resource::<Iroh>()
        .addr()
        .expect("online");
    let workstation_id = workstation_addr.id;
    workstation.world().resource::<Compute>().set_gate(Gate {
        provide: true,
        allowed: vec![laptop_id],
    });
    laptop
        .world()
        .resource::<Compute>()
        .set_peers(vec![workstation_addr]);
    until(&mut workstation, &mut laptop, "the connection", |_, l| {
        l.world().resource::<Compute>().peer_states() == [(workstation_id, PeerState::Connected)]
    });

    // Asked again, the rebuild goes there (nothing of it cached on the workstation) and comes
    // back as here.
    let there = rebuild::build(&features);
    assert_eq!(
        process::compute_status(),
        process::ComputeStatus::Elsewhere {
            peer: workstation_id.to_string()
        }
    );
    assert!(there.errors.is_empty(), "{:?}", there.errors);
    assert!((volume(&there) - expected).abs() < 1e-6);
    assert_eq!(there.parts.len(), here.parts.len());
    assert_eq!(process::serving(), 1);
    assert_eq!(workstation.world().resource::<Compute>().served_peers(), 1);

    // The workstation stops computing for the laptop: its connection is closed, the next
    // rebuild is done here, and the laptop says why.
    workstation.world().resource::<Compute>().set_gate(Gate {
        provide: true,
        allowed: Vec::new(),
    });
    let after = rebuild::build(&features);
    assert!(after.errors.is_empty(), "{:?}", after.errors);
    assert!((volume(&after) - expected).abs() < 1e-6);
    match process::compute_status() {
        process::ComputeStatus::Unreachable { peer, .. } => {
            assert_eq!(peer, workstation_id.to_string())
        }
        s => panic!("expected the work here, the workstation unreachable: {s:?}"),
    }

    // Dialled again, it refuses with its reason; the work stays here.
    std::thread::sleep(process::RETRY_ELSEWHERE);
    until(&mut workstation, &mut laptop, "the dial again", |_, l| {
        l.world().resource::<Compute>().peer_states() == [(workstation_id, PeerState::Connected)]
    });
    let refused = rebuild::build(&features);
    assert!((volume(&refused) - expected).abs() < 1e-6);
    match process::compute_status() {
        process::ComputeStatus::Unreachable { why, .. } => {
            assert!(why.contains("doesn't compute for this cadrs ID"), "{why}")
        }
        s => panic!("expected a refusal: {s:?}"),
    }

    // Turned off on the laptop: here, no peer named.
    laptop.world().resource::<Compute>().set_peers(Vec::new());
    let _ = rebuild::build(&features);
    assert_eq!(process::compute_status(), process::ComputeStatus::Here);
}
