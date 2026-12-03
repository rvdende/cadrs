//! P2P compute between two peers in one process, over real iroh with no relay: a rebuild goes to
//! the peer that computes for this one and comes back the same as here; a peer that refuses, or
//! stops computing in the middle, leaves the work to this machine's kernel.
//!
//! Two editors asking one provider: the second's request (a kernel process of its own there) is
//! answered from what the first one's left in the provider's snapshots.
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

fn status() -> process::ComputeStatus {
    process::compute_status()
}

#[track_caller]
fn same(b: &rebuild::Build, expected: f64) {
    assert!(b.errors.is_empty(), "{:?}", b.errors);
    assert!(
        (volume(b) - expected).abs() < 1e-6,
        "{} ≠ {expected}",
        volume(b)
    );
}

fn connected(app: &World, ids: &[bevy_iroh::iroh::EndpointId]) -> bool {
    let states = app.resource::<Compute>().peer_states();
    states.len() == ids.len()
        && states
            .iter()
            .zip(ids)
            .all(|((id, s), want)| id == want && *s == PeerState::Connected)
}

fn a_peer_computes_for_another_and_the_work_comes_home_when_it_stops() {
    // The features sent out below take milliseconds: their answers are waited for (each
    // kernel process reads it as it starts).
    // SAFETY: no other thread yet.
    unsafe { std::env::set_var("CADRS_OFFLOAD_WAIT_MS", "20000") };
    process::use_process(std::env::current_exe().unwrap(), Vec::new());
    // The machine's snapshots (the workstation's, in this one process).
    let snapshots = std::env::temp_dir().join(format!("cadrs-compute-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&snapshots);
    process::set_snapshots(Some(snapshots.clone()));
    process::set_providing(true);
    let bracket = cadrs_core::samples::bracket_pair::bracket();
    let shaft = cadrs_core::samples::bracket_pair::shaft();
    // The bracket short of its last part feature: what another editor has.
    let last = bracket
        .iter()
        .rposition(|f| f.is_part_feature())
        .expect("a part feature");
    let shorter = bracket[..last].to_vec();
    assert!(shorter.iter().any(|f| f.is_part_feature()));

    // Here first (not kept in the snapshots): what they are.
    // Six parts side by side, each edit making all six again (deeper each time).
    let parts: Vec<(Vec<cadrs_core::document::Feature>, f64)> = (0..8)
        .map(|k| {
            let mut list = cadrs_core::samples::bench::part_features(6);
            for f in &mut list {
                if let cadrs_core::document::FeatureKind::Extrude(e) = &mut f.kind {
                    e.depth += 1.0 + k as f64;
                    e.depth_expr = format!("{} mm", e.depth);
                }
            }
            // (In this process: the kernel process must not have them cached.)
            let v = volume(&rebuild::Rebuilder::new().rebuild(&list));
            (list, v)
        })
        .collect();
    let bracket_volume = volume(&rebuild::build(&bracket));
    let shaft_volume = volume(&rebuild::build(&shaft));
    let shorter_volume = volume(&rebuild::build(&shorter));
    assert!(bracket_volume > 0.0 && shaft_volume > 0.0);
    assert_eq!(status(), process::ComputeStatus::Here);

    let mut first = peer("Workstation 1");
    let mut second = peer("Workstation 2");
    let mut laptop = peer("Laptop");
    for _ in 0..3 {
        first.update();
        second.update();
        laptop.update();
    }
    let laptop_id = laptop.world().resource::<Iroh>().id();
    let first_addr = first.world().resource::<Iroh>().addr().expect("online");
    let second_addr = second.world().resource::<Iroh>().addr().expect("online");
    let (first_id, second_id) = (first_addr.id, second_addr.id);
    let lets_in = |app: &App, allowed: Vec<bevy_iroh::iroh::EndpointId>| {
        app.world().resource::<Compute>().set_gate(Gate {
            provide: true,
            allowed,
        })
    };
    lets_in(&first, vec![laptop_id]);
    lets_in(&second, vec![laptop_id]);
    laptop
        .world()
        .resource::<Compute>()
        .set_peers(vec![first_addr.clone()]);
    until(&mut first, &mut laptop, "the connection", |_, l| {
        connected(l.world(), &[first_id])
    });

    // Left to the workstation (this machine resting): done there, the same as here.
    process::compute_here_too(false);
    same(&rebuild::build(&bracket), bracket_volume);
    assert_eq!(
        status(),
        process::ComputeStatus::Elsewhere {
            peer: first_id.to_string()
        }
    );
    assert!(process::serving() >= 1);
    assert_eq!(first.world().resource::<Compute>().served_peers(), 1);

    // An editor's rebuild of the Part Studio, kept by the workstation; then another editor's
    // of the list short of its last feature: all of it from the first one's snapshot. (Each a
    // new connection: a kernel process of its own there, which has computed nothing.)
    let reconnect = |first: &mut App, laptop: &mut App| {
        let compute = laptop.world().resource::<Compute>().clone();
        compute.set_peers(Vec::new());
        compute.set_peers(vec![first_addr.clone()]);
        until(first, laptop, "the connection again", |_, l| {
            connected(l.world(), &[first_id])
        });
    };
    reconnect(&mut first, &mut laptop);
    let built = rebuild::request_persisted(bracket.clone())
        .wait(None)
        .unwrap();
    same(&built, bracket_volume);
    assert!(built.computed > 0);
    std::thread::sleep(Duration::from_secs(1));
    reconnect(&mut first, &mut laptop);
    let other = rebuild::request_persisted(shorter.clone())
        .wait(None)
        .unwrap();
    same(&other, shorter_volume);
    assert_eq!(
        status(),
        process::ComputeStatus::Elsewhere {
            peer: first_id.to_string()
        }
    );
    assert_eq!(other.computed, 0, "computed again on the workstation");

    // Raced (the default): whichever is first, the same answer.
    process::compute_here_too(true);
    same(&rebuild::build(&shaft), shaft_volume);
    same(&rebuild::build(&bracket), bracket_volume);

    // The workstation stops computing for the laptop: its connection is closed, and the work
    // comes home.
    process::compute_here_too(false);
    lets_in(&first, Vec::new());
    same(&rebuild::build(&bracket), bracket_volume);
    match status() {
        process::ComputeStatus::Unreachable { peer, .. } => assert_eq!(peer, first_id.to_string()),
        s => panic!("expected the work here, the workstation unreachable: {s:?}"),
    }

    // Dialled again, it refuses with its reason; the work stays here.
    std::thread::sleep(process::RETRY_ELSEWHERE);
    until(&mut first, &mut laptop, "the dial again", |_, l| {
        connected(l.world(), &[first_id])
    });
    same(&rebuild::build(&shaft), shaft_volume);
    match status() {
        process::ComputeStatus::Unreachable { why, .. } => {
            assert!(why.contains("doesn't compute for this cadrs ID"), "{why}")
        }
        s => panic!("expected a refusal: {s:?}"),
    }

    // Two workstations: each Part Studio pinned to one, both asked at once, both done there.
    lets_in(&first, vec![laptop_id]);
    laptop
        .world()
        .resource::<Compute>()
        .set_peers(vec![first_addr, second_addr]);
    let start = Instant::now();
    while !connected(laptop.world(), &[first_id, second_id]) {
        first.update();
        second.update();
        laptop.update();
        assert!(start.elapsed() < PATIENCE, "gave up waiting for both");
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(process::RETRY_ELSEWHERE);
    let mut a = rebuild::request(bracket.clone());
    let mut b = rebuild::request(shaft.clone());
    same(&a.wait(None).expect("the bracket"), bracket_volume);
    same(&b.wait(None).expect("the shaft"), shaft_volume);
    match status() {
        process::ComputeStatus::Elsewhere { peer } => {
            assert!(peer == first_id.to_string() || peer == second_id.to_string())
        }
        s => panic!("expected a workstation: {s:?}"),
    }

    // Features sent out: a Part Studio of six parts, none depending on another, each edit
    // computed side by side here and on both workstations (whole rebuilds kept here, so this
    // machine's kernel process is the one sending them out). Every build is the same as here
    // alone.
    // SAFETY: only this thread reads the environment meanwhile.
    unsafe { std::env::set_var("CADRS_COMPUTE_WHOLE", "0") };
    let mut from_peers = 0;
    for (k, (list, volume)) in parts.iter().enumerate() {
        let b = rebuild::build(list);
        same(&b, *volume);
        assert!(b.computed > 0, "edit {k} computed nothing");
        from_peers += b.from_peers;
        if from_peers > 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    assert!(from_peers > 0, "no feature was computed by a workstation");
    unsafe { std::env::remove_var("CADRS_COMPUTE_WHOLE") };

    // Turned off on the laptop: here, no peer named.
    laptop.world().resource::<Compute>().set_peers(Vec::new());
    same(&rebuild::build(&bracket), bracket_volume);
    process::compute_here_too(true);
    same(&rebuild::build(&shaft), shaft_volume);
    assert_eq!(status(), process::ComputeStatus::Here);
    let _ = std::fs::remove_dir_all(&snapshots);
}
