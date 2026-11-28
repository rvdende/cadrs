//! A search for public documents, as it travels from peer to peer.
//!
//! Nobody holds every listing and nobody is connected to everyone, so a search spreads: the
//! asker sends a signed [`Query`] to the peers it is connected to; each answers with the
//! listings it knows that match and passes the query on to peers of its own, until
//! [`Query::max_hops`]; what those find comes back the way the query went, over the
//! connections already open. A peer handles a query once (by its id: when it was made and a
//! nonce), so the web of peers is walked as a tree.
//!
//! This module is the part with no network in it: what a query says and which are taken
//! ([`Seen`]), and what a peer answers from its own directory ([`find`]). `wire` sends them.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::{Directory, Listing, Signed, Statement};

/// The most hops a query is passed on, whatever it asks for.
pub const MAX_HOPS: u8 = 6;
/// The hops a search asks for unless told otherwise.
pub const DEFAULT_HOPS: u8 = 4;
/// The most listings a query may ask of one peer.
pub const MAX_LIMIT: u16 = 100;
/// The longest text searched for.
pub const MAX_TEXT: usize = 200;
/// How far a query's time may be from this peer's clock, either way (seconds): past it the
/// query is stale (a replay), and its id is remembered that long, so none is handled twice.
pub const FRESH: i64 = 120;
/// The most queries taken from one asker in [`FRESH`] seconds.
pub const PER_ASKER: usize = 30;

/// What someone searches for, signed by them: nobody passing it on can change it or ask in
/// someone else's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    /// The asker's cadrs ID: the key that signs it.
    pub origin: String,
    /// When it was made (unix seconds) and a nonce: together its id.
    pub time: i64,
    pub nonce: [u8; 16],
    /// Words every result has, in its name, description or owner's name (any case). Empty:
    /// the newest documents.
    pub text: String,
    /// The most listings each peer answers with.
    pub limit: u16,
    /// How far it travels: 1 is the asker's own peers only.
    pub max_hops: u8,
}

impl Statement for Query {
    const CONTEXT: &'static [u8] = b"cadrs public search 1\0";
    fn signer(&self) -> &str {
        &self.origin
    }
}

impl Query {
    /// What tells this query from every other.
    pub fn id(&self) -> ([u8; 16], i64) {
        (self.nonce, self.time)
    }
}

/// A listing found: as its owner signed it, and what the peer that found it knows besides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub listing: Signed<Listing>,
    /// Peers that keep the revision's bytes (cadrs IDs as bytes): the finder itself when it
    /// does, and others it has heard do. The owner is always worth asking too.
    pub sources: Vec<[u8; 32]>,
    /// How many star it, as far as the finder has heard (a hint: only signed stars count in
    /// a directory).
    pub stars: u32,
    /// How many hops from the asker it was found.
    pub hops: u8,
}

/// Why a query is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// More hops than this peer passes on, or more than the query allows itself.
    TooFar,
    /// Too long a text, or a path that doesn't start at its asker, repeats a peer or doesn't
    /// end at the peer that sent it.
    Malformed,
    /// Made too long ago, or in the future.
    Stale,
    /// Handled here already (it came by another way too).
    Repeat,
    /// Its asker has sent too many.
    Busy,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Refused::TooFar => "too many hops",
            Refused::Malformed => "not a search",
            Refused::Stale => "made too long ago",
            Refused::Repeat => "seen already",
            Refused::Busy => "too many searches",
        })
    }
}

/// The checks a query and the path it came by pass, besides its signature. `path` is every
/// peer it went through, its asker first; `from` is the peer that sent it here and `me` this
/// one.
pub fn check(
    q: &Query,
    path: &[[u8; 32]],
    from: &[u8; 32],
    me: &[u8; 32],
    origin: &[u8; 32],
) -> Result<(), Refused> {
    if q.max_hops == 0 || q.max_hops > MAX_HOPS || path.len() > q.max_hops as usize {
        return Err(Refused::TooFar);
    }
    if q.text.len() > MAX_TEXT || q.limit == 0 || q.limit > MAX_LIMIT {
        return Err(Refused::Malformed);
    }
    let repeats = path.iter().enumerate().any(|(i, p)| path[..i].contains(p));
    if path.first() != Some(origin) || path.last() != Some(from) || path.contains(me) || repeats {
        return Err(Refused::Malformed);
    }
    Ok(())
}

/// The queries handled lately, so each is handled once and no asker floods.
#[derive(Debug, Default)]
pub struct Seen {
    ids: HashMap<([u8; 16], i64), i64>,
    by_asker: HashMap<String, VecDeque<i64>>,
}

impl Seen {
    /// Takes a query at `now` (unix seconds), or says why not. Taken, it is refused as a
    /// repeat from then on.
    pub fn admit(&mut self, q: &Query, now: i64) -> Result<(), Refused> {
        if (now - q.time).abs() > FRESH {
            return Err(Refused::Stale);
        }
        // (An id is kept for as long as its query could pass as fresh.)
        self.ids.retain(|(_, made), _| (now - *made).abs() <= FRESH);
        self.by_asker.retain(|_, times| {
            while times.front().is_some_and(|t| now - *t > FRESH) {
                times.pop_front();
            }
            !times.is_empty()
        });
        if self.ids.contains_key(&q.id()) {
            return Err(Refused::Repeat);
        }
        let times = self.by_asker.entry(q.origin.clone()).or_default();
        if times.len() >= PER_ASKER {
            return Err(Refused::Busy);
        }
        times.push_back(now);
        self.ids.insert(q.id(), now);
        Ok(())
    }
}

/// The words of a search: lower case, none empty.
fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_lowercase).collect()
}

/// Whether a listing has every word of a search, in its name, description or owner's name.
pub fn matches(l: &Listing, owner_name: &str, text: &str) -> bool {
    let hay = format!(
        "{}\n{}\n{}\n{}",
        l.name, l.description, l.owner_name, owner_name
    )
    .to_lowercase();
    words(text).iter().all(|w| hay.contains(w))
}

/// What this peer answers a search with: the listings it knows that match, the most starred
/// first and then the newest, at most `limit`, each as its owner signed it with its stars.
pub fn find(directory: &Directory, text: &str, limit: usize) -> Vec<(Signed<Listing>, u32)> {
    let mut found: Vec<(&super::Held, u32)> = directory
        .listings
        .iter()
        .filter(|(_, h)| {
            let name = directory
                .profile(&h.listing.owner)
                .map_or("", |p| p.name.as_str());
            matches(&h.listing, name, text)
        })
        .map(|(key, h)| (h, directory.stars(key) as u32))
        .collect();
    found.sort_by_key(|(h, stars)| {
        (
            std::cmp::Reverse(*stars),
            std::cmp::Reverse(h.listing.published),
        )
    });
    found
        .into_iter()
        .take(limit)
        .map(|(h, stars)| (h.signed.clone(), stars))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_iroh::iroh::SecretKey;
    use cadrs_core::DocumentId;

    fn key(n: u8) -> SecretKey {
        SecretKey::from_bytes(&[n; 32])
    }

    fn id(k: &SecretKey) -> [u8; 32] {
        *k.public().as_bytes()
    }

    fn query(k: &SecretKey, time: i64, nonce: u8, hops: u8) -> Query {
        Query {
            origin: k.public().to_string(),
            time,
            nonce: [nonce; 16],
            text: "gear".into(),
            limit: 20,
            max_hops: hops,
        }
    }

    fn listing(k: &SecretKey, name: &str, description: &str, published: i64) -> Signed<Listing> {
        Signed::new(
            &Listing {
                document: DocumentId::new(),
                owner: k.public().to_string(),
                owner_name: "Ada".into(),
                name: name.into(),
                description: description.into(),
                revision: 1,
                published,
                hash: [7; 32],
                size: 10,
                picture: None,
                forked_from: None,
            },
            k,
        )
        .unwrap()
    }

    #[test]
    fn a_query_is_signed_by_its_asker_and_nobody_else() {
        let (a, b) = (key(1), key(2));
        let q = query(&a, 1000, 1, 3);
        assert_eq!(Signed::new(&q, &a).unwrap().open().unwrap(), q);
        // Another key can't sign in the asker's name.
        assert!(Signed::new(&q, &b).is_err());
        // Nor does a listing's signature pass for a query's.
        let forged: Signed<Query> =
            postcard::from_bytes(&postcard::to_stdvec(&listing(&a, "x", "", 1)).unwrap()).unwrap();
        assert!(forged.open().is_err());
    }

    #[test]
    fn a_path_starts_at_the_asker_ends_at_the_sender_and_is_no_longer_than_the_hops() {
        let (a, b, c, d) = (key(1), key(2), key(3), key(4));
        let q = query(&a, 1000, 1, 2);
        let o = id(&a);
        // Straight from the asker, and through one peer.
        assert_eq!(check(&q, &[o], &o, &id(&b), &o), Ok(()));
        assert_eq!(check(&q, &[o, id(&b)], &id(&b), &id(&c), &o), Ok(()));
        // A third hop is one too many for a query of two.
        assert_eq!(
            check(&q, &[o, id(&b), id(&c)], &id(&c), &id(&d), &o),
            Err(Refused::TooFar)
        );
        // More hops than any peer passes on, and none at all.
        assert_eq!(
            check(&query(&a, 1000, 1, MAX_HOPS + 1), &[o], &o, &id(&b), &o),
            Err(Refused::TooFar)
        );
        assert_eq!(
            check(&query(&a, 1000, 1, 0), &[o], &o, &id(&b), &o),
            Err(Refused::TooFar)
        );
        // A path that doesn't start at the asker, doesn't end at who sent it, comes back to
        // this peer, or names a peer twice.
        let q = query(&a, 1000, 1, 4);
        assert_eq!(
            check(&q, &[id(&b)], &id(&b), &id(&c), &o),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check(&q, &[o, id(&b)], &id(&d), &id(&c), &o),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check(&q, &[o, id(&c), id(&b)], &id(&b), &id(&c), &o),
            Err(Refused::Malformed)
        );
        assert_eq!(
            check(&q, &[o, id(&b), id(&d), id(&b)], &id(&b), &id(&c), &o),
            Err(Refused::Malformed)
        );
        // Too long a text, and no results asked for.
        let mut long = q.clone();
        long.text = "x".repeat(MAX_TEXT + 1);
        assert_eq!(check(&long, &[o], &o, &id(&b), &o), Err(Refused::Malformed));
        let mut none = q.clone();
        none.limit = 0;
        assert_eq!(check(&none, &[o], &o, &id(&b), &o), Err(Refused::Malformed));
    }

    #[test]
    fn a_query_is_taken_once_while_fresh_and_an_asker_only_so_often() {
        let a = key(1);
        let mut seen = Seen::default();
        let q = query(&a, 1000, 1, 3);
        assert_eq!(seen.admit(&q, 1000), Ok(()));
        // The same one again, by another way.
        assert_eq!(seen.admit(&q, 1001), Err(Refused::Repeat));
        // Another nonce is another query; the same nonce at another time too.
        assert_eq!(seen.admit(&query(&a, 1000, 2, 3), 1001), Ok(()));
        assert_eq!(seen.admit(&query(&a, 1001, 1, 3), 1001), Ok(()));
        // Made too long ago, or ahead of this clock: a replay, whatever its id.
        assert_eq!(
            seen.admit(&query(&a, 1000, 9, 3), 1000 + FRESH + 1),
            Err(Refused::Stale)
        );
        assert_eq!(
            seen.admit(&query(&a, 2000, 9, 3), 2000 - FRESH - 1),
            Err(Refused::Stale)
        );
        // The first is still a repeat for as long as it is fresh.
        assert_eq!(seen.admit(&q, 1000 + FRESH), Err(Refused::Repeat));

        // One asker's queries are counted; another's are not held against it.
        let mut seen = Seen::default();
        for n in 0..PER_ASKER as u8 {
            assert_eq!(seen.admit(&query(&a, 5000, n, 3), 5000), Ok(()));
        }
        assert_eq!(
            seen.admit(&query(&a, 5000, 200, 3), 5000),
            Err(Refused::Busy)
        );
        assert_eq!(seen.admit(&query(&key(2), 5000, 200, 3), 5000), Ok(()));
        // Later, the asker may ask again.
        assert_eq!(
            seen.admit(&query(&a, 5000 + FRESH + 1, 201, 3), 5000 + FRESH + 1),
            Ok(())
        );
    }

    #[test]
    fn a_peer_answers_with_what_it_knows_that_has_every_word() {
        let (a, b) = (key(1), key(2));
        let mut d = Directory::default();
        let gearbox = listing(&a, "Planetary Gearbox", "three stages", 100);
        let gear = listing(&a, "Spur gear", "module 2", 300);
        let bracket = listing(&b, "Bracket", "holds the GEAR motor", 200);
        let plate = listing(&b, "Plate", "", 400);
        for l in [&gearbox, &gear, &bracket, &plate] {
            assert!(d.add_listing(l, 1000).unwrap());
        }
        let names = |text: &str, limit: usize| -> Vec<String> {
            find(&d, text, limit)
                .iter()
                .map(|(l, _)| l.open().unwrap().name)
                .collect()
        };
        // Any case, in the name or the description; the newest first.
        assert_eq!(
            names("gear", 10),
            ["Spur gear", "Bracket", "Planetary Gearbox"]
        );
        assert_eq!(names("GEAR motor", 10), ["Bracket"]);
        // Every word, in any order.
        assert_eq!(names("stages gearbox", 10), ["Planetary Gearbox"]);
        assert_eq!(names("gear nothing", 10), [] as [&str; 0]);
        // The owner's name counts.
        assert_eq!(names("ada plate", 10), ["Plate"]);
        // No words: the newest, up to the limit.
        assert_eq!(names("", 2), ["Plate", "Spur gear"]);
        assert_eq!(names("gear", 1), ["Spur gear"]);
    }
}
