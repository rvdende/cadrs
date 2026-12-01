//! The public documents' second protocol between peers in one process, over real iroh with no
//! relay and no public room (so nobody hears of a listing but by searching): a search that
//! goes from peer to peer and comes back the way it went, and revisions fetched in checked
//! blocks from several peers, resumed, and from a peer that speaks only the first protocol.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy_iroh::{Iroh, Relays};
use cadrs_core::DocumentId;
use cadrs_net::NetPlugin;
use cadrs_net::public::blocks::{BLOCK, Manifest};
use cadrs_net::public::wire::partial_block;
use cadrs_net::public::{
    self, Draft, Found, Key, Listing, Node, PublicEnabled, PublicPeers, Rendezvous, RevisionFetch,
    Search, Shared,
};

const PATIENCE: Duration = Duration::from_secs(60);

/// A peer that knows `knows` and nobody else, keeping its public documents in `dir` (in
/// memory without one).
fn peer(name: &str, knows: &[&App], dir: Option<&Path>) -> App {
    let mut app = App::new();
    if let Some(dir) = dir {
        let shared = Shared::default();
        shared.open(dir.to_path_buf(), public::unix_now());
        app.insert_resource(shared);
    }
    app.add_plugins((
        MinimalPlugins,
        NetPlugin {
            identity: None,
            display_name: name.into(),
            relays: Relays::Disabled,
            autostart: true,
        },
    ));
    app.insert_resource(PublicPeers(knows.iter().map(|a| addr(a)).collect()));
    // No room and no rendezvous: only what a peer is asked reaches it.
    app.insert_resource(PublicEnabled(false));
    app.insert_resource(Rendezvous(None));
    app
}

fn addr(app: &App) -> bevy_iroh::iroh::EndpointAddr {
    app.world().resource::<Iroh>().addr().unwrap()
}

fn id(app: &App) -> bevy_iroh::iroh::EndpointId {
    app.world().resource::<Iroh>().id()
}

fn shared(app: &App) -> Shared {
    app.world().resource::<Shared>().clone()
}

fn node(app: &App) -> Node {
    app.world().resource::<Node>().clone()
}

/// Runs every app until `done` says so.
fn until(apps: &mut [&mut App], what: &str, mut done: impl FnMut(&mut [&mut App]) -> bool) {
    let start = Instant::now();
    loop {
        for a in apps.iter_mut() {
            a.update();
        }
        if done(apps) {
            eprintln!("{what} in {:?}", start.elapsed());
            return;
        }
        assert!(start.elapsed() < PATIENCE, "gave up waiting: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn settle(apps: &mut [&mut App]) {
    let mut frames = 0;
    until(apps, "settled", |_| {
        frames += 1;
        frames > 5
    });
}

fn publish(owner: &mut App, name: &str, description: &str, revision: Vec<u8>) -> Listing {
    public::publish(
        owner.world_mut(),
        Draft {
            document: DocumentId::new(),
            name: name.into(),
            description: description.into(),
            owner_name: String::new(),
            picture: Vec::new(),
            forked_from: None,
            previous: 0,
        },
        revision,
    )
    .unwrap()
}

/// A search from `apps[who]`, run until every peer asked has answered.
fn searched(apps: &mut [&mut App], who: usize, text: &str, hops: u8) -> (Vec<Found>, Search) {
    let mut search = public::search(apps[who].world_mut(), text, 20, hops).unwrap();
    let mut found = Vec::new();
    until(apps, "the search", |_| {
        found.extend(search.poll());
        search.finished()
    });
    (found, search)
}

fn fetched(apps: &mut [&mut App], who: usize, key: &Key) -> Result<Vec<u8>, String> {
    let mut f: RevisionFetch = public::fetch(apps[who].world_mut(), key)?;
    let s = shared(apps[who]);
    let mut out = None;
    until(apps, "the revision", |_| {
        out = f.poll(&s);
        out.is_some()
    });
    out.unwrap()
}

fn bytes(n: usize, seed: u32) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ((i ^ seed).wrapping_mul(2654435761) >> 11) as u8)
        .collect()
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cadrs-search-test-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_search_goes_from_peer_to_peer_as_far_as_its_hops_and_its_answers_come_back() {
    // A line: each peer knows only the next. Only the last knows the gearbox.
    let mut d = peer("D", &[], None);
    let mut c = peer("C", &[&d], None);
    let mut b = peer("B", &[&c], None);
    let mut a = peer("A", &[&b], None);
    let gearbox = publish(
        &mut d,
        "Planetary gearbox",
        "three stages",
        b"gearbox".to_vec(),
    );
    let bracket = publish(&mut b, "Bracket", "for the gear motor", b"bracket".to_vec());
    let apps = &mut [&mut a, &mut b, &mut c, &mut d];
    settle(apps);

    // Two hops reach B and C: the bracket is found, the gearbox is one peer too far.
    let (found, search) = searched(apps, 0, "gear", 2);
    assert_eq!(search.reached(), 2);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].listing, bracket);
    assert_eq!((found[0].hops, &found[0].sources), (1, &vec![id(apps[1])]));
    assert!(
        shared(apps[2])
            .lock()
            .directory
            .get(&gearbox.key())
            .is_none()
    );

    // Three hops reach D, and its answer comes back through C and B, each of which keeps
    // the listing from then on, as the asker does.
    let (found, search) = searched(apps, 0, "gearbox", 3);
    assert_eq!(search.reached(), 3);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].listing, gearbox);
    assert_eq!((found[0].hops, &found[0].sources), (3, &vec![id(apps[3])]));
    for (who, app) in apps.iter().take(3).enumerate() {
        let held = shared(app).lock().directory.get(&gearbox.key()).cloned();
        assert_eq!(held.map(|h| h.listing), Some(gearbox.clone()), "peer {who}");
    }
    // The connections made on the way are kept, both ways.
    assert_eq!(node(apps[1]).linked().len(), 2);

    // Asked again, the asker knows it already (no hops), and B now answers for it too,
    // naming D as its source.
    let (found, _) = searched(apps, 0, "planetary", 1);
    assert!(found.iter().any(|f| f.hops == 0 && f.listing == gearbox));
    assert!(found.iter().all(|f| f.listing == gearbox));
    assert_eq!(node(apps[0]).sources(&gearbox.hash), vec![id(apps[3])]);

    // A search from the far end goes back along the connections that are open: D knows
    // nobody, but C is linked with it.
    let (found, search) = searched(apps, 3, "bracket", 3);
    assert_eq!(search.reached(), 3);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].listing, bracket);
}

#[test]
fn peers_that_all_know_each_other_each_answer_a_search_once() {
    // Everyone knows everyone: the query reaches each peer by several ways.
    let mut a = peer("A", &[], None);
    let mut b = peer("B", &[&a], None);
    let mut c = peer("C", &[&a, &b], None);
    let mut d = peer("D", &[&a, &b, &c], None);
    let (ab, ac, ad) = (addr(&b), addr(&c), addr(&d));
    a.insert_resource(PublicPeers(vec![ab.clone(), ac.clone(), ad.clone()]));
    b.insert_resource(PublicPeers(vec![addr(&a), ac, ad]));
    c.world_mut().resource_mut::<PublicPeers>().0.push(addr(&d));
    // The same revision published by nobody twice: three listings, one each.
    let hinge = publish(&mut b, "Hinge", "", b"hinge".to_vec());
    let hinge_pin = publish(&mut c, "Hinge pin", "", b"pin".to_vec());
    let door = publish(&mut d, "Door", "with a hinge", b"door".to_vec());
    let apps = &mut [&mut a, &mut b, &mut c, &mut d];
    settle(apps);

    let (found, search) = searched(apps, 0, "hinge", 4);
    // Three peers besides the asker, each counted once however the query got to it.
    assert_eq!(search.reached(), 3);
    let mut names: Vec<&str> = found.iter().map(|f| f.listing.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Door", "Hinge", "Hinge pin"], "{found:?}");
    for l in [&hinge, &hinge_pin, &door] {
        assert_eq!(found.iter().filter(|f| &f.listing == l).count(), 1);
    }
}

#[test]
fn a_revision_comes_in_blocks_from_every_peer_that_keeps_it() {
    let revision = bytes(40 * BLOCK + 12_345, 1);
    let mut owner = peer("Owner", &[], None);
    let listing = publish(&mut owner, "Engine block", "", revision.clone());
    let key = listing.key();
    // Two more peers fetch it, and keep it.
    let mut second = peer("Second", &[&owner], None);
    let mut third = peer("Third", &[&owner], None);
    {
        let apps = &mut [&mut owner, &mut second, &mut third];
        settle(apps);
        for who in [1, 2] {
            let (found, _) = searched(apps, who, "engine", 1);
            assert_eq!(found[0].listing, listing);
            assert_eq!(fetched(apps, who, &key).unwrap(), revision);
        }
    }
    let from_owner = node(&owner).blocks_sent();
    assert_eq!(from_owner, 2 * 41);

    // A fourth knows all three: a search says who keeps it, and the blocks come from them all.
    let mut fourth = peer("Fourth", &[&owner, &second, &third], None);
    let apps = &mut [&mut owner, &mut second, &mut third, &mut fourth];
    settle(apps);
    let (found, _) = searched(apps, 3, "engine", 1);
    let mut sources: Vec<_> = found.iter().flat_map(|f| f.sources.clone()).collect();
    sources.sort();
    let mut keepers = vec![id(apps[0]), id(apps[1]), id(apps[2])];
    keepers.sort();
    assert_eq!(sources, keepers);
    assert_eq!(fetched(apps, 3, &key).unwrap(), revision);
    let sent = [
        node(apps[0]).blocks_sent() - from_owner,
        node(apps[1]).blocks_sent(),
        node(apps[2]).blocks_sent(),
    ];
    assert_eq!(sent.iter().sum::<u64>(), 41, "{sent:?}");
    assert!(sent.iter().filter(|n| **n > 0).count() >= 2, "{sent:?}");
    // And the fourth keeps it now, a source like the others.
    assert!(shared(apps[3]).lock().has_revision(&listing.hash));
}

#[test]
fn a_download_is_resumed_with_the_blocks_it_had_and_a_changed_copy_is_passed_over() {
    let revision = bytes(12 * BLOCK + 99, 2);
    let (owner_dir, bad_dir, viewer_dir) = (temp("owner"), temp("bad"), temp("viewer"));
    let mut owner = peer("Owner", &[], Some(&owner_dir));
    let listing = publish(&mut owner, "Chassis", "", revision.clone());
    let key = listing.key();
    let manifest = Manifest::of(&revision);

    // A peer whose copy has gone wrong: it kept the revision, and a byte of it changed.
    let mut bad = peer("Bad", &[&owner], Some(&bad_dir));
    {
        let apps = &mut [&mut owner, &mut bad];
        settle(apps);
        searched(apps, 1, "chassis", 1);
        assert_eq!(fetched(apps, 1, &key).unwrap(), revision);
    }
    let kept = std::fs::read_dir(bad_dir.join("revisions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut wrong = std::fs::read(&kept).unwrap();
    wrong[5 * BLOCK + 17] ^= 0x40;
    std::fs::write(&kept, wrong).unwrap();
    let owner_sent = node(&owner).blocks_sent();

    let mut viewer = peer("Viewer", &[&bad, &owner], Some(&viewer_dir));
    let apps = &mut [&mut owner, &mut bad, &mut viewer];
    settle(apps);
    let (found, _) = searched(apps, 2, "chassis", 1);
    assert_eq!(found[0].listing, listing);
    // The viewer had fetched blocks 0 to 4 and 9 when it stopped; block 7 on its disk is
    // damaged.
    for i in [0, 1, 2, 3, 4, 9] {
        let (start, len) = manifest.span(i);
        let file = partial_block(&viewer_dir, &listing.hash, i);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, &revision[start as usize..start as usize + len]).unwrap();
    }
    std::fs::write(partial_block(&viewer_dir, &listing.hash, 7), b"not block 7").unwrap();
    assert_eq!(fetched(apps, 2, &key).unwrap(), revision);
    // Only the seven blocks it lacked were sent, all by the owner: the changed copy's blocks
    // are not the listing's, and none were taken from it.
    assert_eq!(node(apps[0]).blocks_sent() - owner_sent, 7);
    assert_eq!(node(apps[1]).blocks_sent(), 0);
    // The blocks kept on the way are gone, and the revision is kept whole.
    assert!(
        !partial_block(&viewer_dir, &listing.hash, 0)
            .parent()
            .unwrap()
            .exists()
    );
    assert!(shared(apps[2]).lock().has_revision(&listing.hash));
    for dir in [owner_dir, bad_dir, viewer_dir] {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_peer_that_speaks_only_the_first_protocol_is_still_fetched_from() {
    let revision = bytes(3 * BLOCK + 5, 3);
    // An owner from before the second protocol: it answers the first only.
    let mut old = peer("Old", &[], None);
    node(&old).serve(false);
    let listing = publish(&mut old, "Old part", "", revision.clone());
    let mut new = peer("New", &[&old], None);
    let apps = &mut [&mut old, &mut new];
    settle(apps);
    // It can't be searched; its catalog is asked for the first protocol's way.
    let (found, search) = searched(apps, 1, "part", 2);
    assert!(found.is_empty() && search.reached() == 0);
    let mut catalog = public::start_catalog(apps[1].world().resource::<Iroh>(), addr(apps[0]));
    let mut got = None;
    until(apps, "the catalog", |_| {
        got = catalog.try_take();
        got.is_some()
    });
    let s = shared(apps[1]);
    s.lock()
        .directory
        .merge(&got.unwrap().unwrap(), public::unix_now());
    // The revision comes whole, checked against the listing's hash.
    assert_eq!(fetched(apps, 1, &listing.key()).unwrap(), revision);
    assert_eq!(node(apps[0]).blocks_sent(), 0);
}

#[test]
fn a_download_does_not_wait_for_a_source_that_is_gone() {
    let revision = bytes(6 * BLOCK, 4);
    let mut owner = peer("Owner", &[], None);
    let listing = publish(&mut owner, "Wing", "", revision.clone());
    // A peer the viewer knows of that has gone offline: reaching it takes as long as a
    // connection is waited for.
    let mut gone = peer("Gone", &[], None);
    let gone_addr = addr(&gone);
    cadrs_net::stop(gone.world_mut());
    let mut viewer = peer("Viewer", &[&owner], None);
    viewer
        .world_mut()
        .resource_mut::<PublicPeers>()
        .0
        .insert(0, gone_addr);
    let apps = &mut [&mut owner, &mut viewer];
    settle(apps);
    let (found, _) = searched(apps, 1, "wing", 1);
    assert_eq!(found[0].listing, listing);
    let start = Instant::now();
    assert_eq!(fetched(apps, 1, &listing.key()).unwrap(), revision);
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "waited {:?} for a source that is gone",
        start.elapsed()
    );
}
