//! An assembly's instances as a list in pieces, each shared until it is changed.
//!
//! An [`InstanceList`] reads as a list of [`Instance`]s. It is kept as pieces of [`PIECE`]
//! instances, each held by every copy of the list (the open document, the document as saved,
//! every undo step, the history's states) until one of them changes it. So with a million
//! instances (issue 400):
//!
//! - a copy of the list is a thousand counts going up, not a million instances copied;
//! - moving one instance gives the list that does it a copy of that instance's piece alone,
//!   and an undo step keeps what that piece was, not the assembly;
//! - two lists are compared piece by piece, and pieces that are one are equal without being
//!   read ([`InstanceList::changed`] gives where two lists differ);
//! - an instance is found by its id through an index ([`InstanceList::place_of`]), not by
//!   going through the list.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use super::{Instance, InstanceId};

/// How many instances a piece holds (every piece but the last is full).
pub const PIECE: usize = 1024;

/// Lists shorter than this are searched without an index.
const INDEX_FROM: usize = 64;

type Index = Arc<HashMap<InstanceId, u32>>;

/// See the module docs.
pub struct InstanceList {
    pieces: Vec<Arc<Vec<Instance>>>,
    len: usize,
    /// Where each id is, made when first asked for and dropped when the order changes.
    index: RwLock<Option<Index>>,
    /// An instance was handed out to change since the index was made: its id may have been
    /// changed, so a miss makes the index again before saying the id isn't there.
    loose: AtomicBool,
}

impl Default for InstanceList {
    fn default() -> Self {
        Self {
            pieces: Vec::new(),
            len: 0,
            index: RwLock::new(None),
            loose: AtomicBool::new(false),
        }
    }
}

impl Clone for InstanceList {
    fn clone(&self) -> Self {
        Self {
            pieces: self.pieces.clone(),
            len: self.len,
            index: RwLock::new(self.read_index()),
            loose: AtomicBool::new(self.loose.load(Ordering::Relaxed)),
        }
    }
}

impl InstanceList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, at: usize) -> Option<&Instance> {
        self.pieces.get(at / PIECE)?.get(at % PIECE)
    }

    /// The instance at `at`, to change: its piece becomes this list's own.
    pub fn get_mut(&mut self, at: usize) -> Option<&mut Instance> {
        if at >= self.len {
            return None;
        }
        self.loose.store(true, Ordering::Relaxed);
        Arc::make_mut(self.pieces.get_mut(at / PIECE)?).get_mut(at % PIECE)
    }

    pub fn first(&self) -> Option<&Instance> {
        self.get(0)
    }

    pub fn last(&self) -> Option<&Instance> {
        self.get(self.len.checked_sub(1)?)
    }

    pub fn iter(&self) -> Iter<'_> {
        Iter {
            list: self,
            front: 0,
            back: self.len,
        }
    }

    /// Every instance, to change: every piece becomes this list's own.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Instance> {
        self.loose.store(true, Ordering::Relaxed);
        self.pieces
            .iter_mut()
            .flat_map(|p| Arc::make_mut(p).iter_mut())
    }

    pub fn contains(&self, instance: &Instance) -> bool {
        self.iter().any(|i| i == instance)
    }

    pub fn to_vec(&self) -> Vec<Instance> {
        self.iter().cloned().collect()
    }

    fn reordered(&mut self) {
        *self.index.get_mut().unwrap_or_else(|e| e.into_inner()) = None;
        self.loose.store(false, Ordering::Relaxed);
    }

    pub fn push(&mut self, instance: Instance) {
        // (The index stays when it is this list's alone: the places before the new one are
        // as they were. One a copy shares is made again when next asked for.)
        let slot = self.index.get_mut().unwrap_or_else(|e| e.into_inner());
        match slot.as_mut().map(Arc::get_mut) {
            Some(Some(index)) => {
                index.entry(instance.id).or_insert(self.len as u32);
            }
            Some(None) => *slot = None,
            None => {}
        }
        match self.pieces.last_mut() {
            Some(last) if last.len() < PIECE => Arc::make_mut(last).push(instance),
            _ => {
                let mut piece = Vec::with_capacity(PIECE.min(16));
                piece.push(instance);
                self.pieces.push(Arc::new(piece));
            }
        }
        self.len += 1;
    }

    /// Makes the pieces from `from` on again out of `rest` (the pieces before stay shared).
    fn refill(&mut self, from: usize, rest: Vec<Instance>) {
        self.pieces.truncate(from);
        self.len = from * PIECE;
        self.reordered();
        let mut rest = rest.into_iter().peekable();
        while rest.peek().is_some() {
            let piece: Vec<Instance> = rest.by_ref().take(PIECE).collect();
            self.len += piece.len();
            self.pieces.push(Arc::new(piece));
        }
    }

    /// The instances from the piece of `at` on, taken out to be put back changed.
    fn tail(&self, at: usize) -> (usize, Vec<Instance>) {
        let from = (at / PIECE).min(self.pieces.len());
        (
            from,
            self.pieces[from..]
                .iter()
                .flat_map(|p| p.iter().cloned())
                .collect(),
        )
    }

    pub fn insert(&mut self, at: usize, instance: Instance) {
        if at >= self.len {
            return self.push(instance);
        }
        let (from, mut rest) = self.tail(at);
        rest.insert(at - from * PIECE, instance);
        self.refill(from, rest);
    }

    pub fn remove(&mut self, at: usize) -> Option<Instance> {
        if at >= self.len {
            return None;
        }
        let (from, mut rest) = self.tail(at);
        let out = rest.remove(at - from * PIECE);
        self.refill(from, rest);
        Some(out)
    }

    /// Keeps the instances `keep` says to: the pieces before the first one dropped stay
    /// shared.
    pub fn retain(&mut self, mut keep: impl FnMut(&Instance) -> bool) {
        let Some(first) = self.iter().position(|i| !keep(i)) else {
            return;
        };
        let (from, rest) = self.tail(first);
        // (`keep` was asked of the ones before `first` already, and of it: they are kept, it
        // isn't.)
        let before = first - from * PIECE;
        let mut kept: Vec<Instance> = Vec::with_capacity(rest.len());
        for (k, i) in rest.into_iter().enumerate() {
            if k < before || (k > before && keep(&i)) {
                kept.push(i);
            }
        }
        self.refill(from, kept);
    }

    pub fn truncate(&mut self, len: usize) {
        if len >= self.len {
            return;
        }
        let (from, mut rest) = self.tail(len);
        rest.truncate(len - from * PIECE);
        self.refill(from, rest);
    }

    pub fn clear(&mut self) {
        self.pieces.clear();
        self.len = 0;
        self.reordered();
    }

    /// Where the instance `id` is in the list.
    pub fn place_of(&self, id: InstanceId) -> Option<usize> {
        if self.len < INDEX_FROM {
            return self.iter().position(|i| i.id == id);
        }
        let hit = |index: &Index| {
            index
                .get(&id)
                .map(|at| *at as usize)
                .filter(|at| self.get(*at).is_some_and(|i| i.id == id))
        };
        if let Some(index) = self.read_index() {
            if let Some(at) = hit(&index) {
                return Some(at);
            }
            // (Not there, and no id can have changed since the index was made.)
            if !self.loose.load(Ordering::Relaxed) {
                return None;
            }
        }
        let mut map: HashMap<InstanceId, u32> = HashMap::with_capacity(self.len);
        for (at, i) in self.iter().enumerate() {
            map.entry(i.id).or_insert(at as u32);
        }
        let index = Arc::new(map);
        *self.index.write().unwrap_or_else(|e| e.into_inner()) = Some(index.clone());
        self.loose.store(false, Ordering::Relaxed);
        hit(&index)
    }

    fn read_index(&self) -> Option<Index> {
        self.index.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The instance `id`.
    pub fn by_id(&self, id: InstanceId) -> Option<&Instance> {
        self.get(self.place_of(id)?)
    }

    /// The instance `id`, to change.
    pub fn by_id_mut(&mut self, id: InstanceId) -> Option<&mut Instance> {
        let at = self.place_of(id)?;
        self.get_mut(at)
    }

    /// Whether the two are one list: every piece of one is the other's (not merely equal).
    pub fn same(&self, other: &Self) -> bool {
        self.len == other.len
            && self
                .pieces
                .iter()
                .zip(&other.pieces)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }

    /// Where the two lists differ, when they are as long as each other: the places whose
    /// instances aren't equal. `None` when one is longer. Pieces the two share aren't read.
    pub fn changed(&self, other: &Self) -> Option<Vec<usize>> {
        if self.len != other.len {
            return None;
        }
        let mut out = Vec::new();
        for (k, (a, b)) in self.pieces.iter().zip(&other.pieces).enumerate() {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            for (j, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                if x != y {
                    out.push(k * PIECE + j);
                }
            }
        }
        Some(out)
    }

    /// How many pieces the list is in, and how many of them `other` shares: what a copy of
    /// the list costs.
    pub fn shared_with(&self, other: &Self) -> (usize, usize) {
        let shared = self
            .pieces
            .iter()
            .filter(|p| other.pieces.iter().any(|q| Arc::ptr_eq(p, q)))
            .count();
        (self.pieces.len(), shared)
    }
}

/// The instances of an [`InstanceList`], in order.
#[derive(Clone)]
pub struct Iter<'a> {
    list: &'a InstanceList,
    front: usize,
    back: usize,
}

impl<'a> Iterator for Iter<'a> {
    type Item = &'a Instance;

    fn next(&mut self) -> Option<&'a Instance> {
        if self.front >= self.back {
            return None;
        }
        let out = self.list.get(self.front);
        self.front += 1;
        out
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }

    fn nth(&mut self, n: usize) -> Option<&'a Instance> {
        self.front = self.front.saturating_add(n).min(self.back);
        self.next()
    }
}

impl DoubleEndedIterator for Iter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        self.list.get(self.back)
    }
}

impl ExactSizeIterator for Iter<'_> {}

impl<'a> IntoIterator for &'a InstanceList {
    type Item = &'a Instance;
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut InstanceList {
    type Item = &'a mut Instance;
    type IntoIter = Box<dyn Iterator<Item = &'a mut Instance> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter_mut())
    }
}

impl IntoIterator for InstanceList {
    type Item = Instance;
    type IntoIter = std::vec::IntoIter<Instance>;
    fn into_iter(self) -> Self::IntoIter {
        self.to_vec().into_iter()
    }
}

impl std::ops::Index<usize> for InstanceList {
    type Output = Instance;
    fn index(&self, at: usize) -> &Instance {
        self.get(at).expect("an instance at this place")
    }
}

impl std::ops::IndexMut<usize> for InstanceList {
    fn index_mut(&mut self, at: usize) -> &mut Instance {
        self.get_mut(at).expect("an instance at this place")
    }
}

impl FromIterator<Instance> for InstanceList {
    fn from_iter<I: IntoIterator<Item = Instance>>(iter: I) -> Self {
        let mut out = Self::default();
        out.refill(0, iter.into_iter().collect());
        out
    }
}

impl From<Vec<Instance>> for InstanceList {
    fn from(instances: Vec<Instance>) -> Self {
        let mut out = Self::default();
        out.refill(0, instances);
        out
    }
}

impl Extend<Instance> for InstanceList {
    fn extend<I: IntoIterator<Item = Instance>>(&mut self, iter: I) {
        for i in iter {
            self.push(i);
        }
    }
}

impl PartialEq for InstanceList {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && self
                .pieces
                .iter()
                .zip(&other.pieces)
                .all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }
}

impl PartialEq<Vec<Instance>> for InstanceList {
    fn eq(&self, other: &Vec<Instance>) -> bool {
        self.len == other.len() && self.iter().zip(other).all(|(a, b)| a == b)
    }
}

/// (As a list: text made of it, and stamps of that text, are as a plain list's.)
impl std::fmt::Debug for InstanceList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl Serialize for InstanceList {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for InstanceList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<Instance>::deserialize(d).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::{InstanceSource, Pose};
    use crate::ids::{ElementId, FeatureId, PartId};

    fn id(n: usize) -> InstanceId {
        InstanceId::from_u128(0x1000 + n as u128)
    }

    fn instance(n: usize) -> Instance {
        Instance::new(
            id(n),
            InstanceSource::Part {
                element: ElementId::from_u128(7),
                part: PartId::new(FeatureId::from_u128(9), 0),
            },
            Pose::translation([n as f64, 0.0, 0.0]),
        )
    }

    fn list(n: usize) -> InstanceList {
        (0..n).map(instance).collect()
    }

    fn ids(l: &InstanceList) -> Vec<InstanceId> {
        l.iter().map(|i| i.id).collect()
    }

    #[test]
    fn it_reads_as_a_list() {
        let l = list(3000);
        assert_eq!(l.len(), 3000);
        assert!(!l.is_empty());
        assert_eq!(l[0].id, id(0));
        assert_eq!(l[2999].id, id(2999));
        assert_eq!(l.first().map(|i| i.id), Some(id(0)));
        assert_eq!(l.last().map(|i| i.id), Some(id(2999)));
        assert!(l.get(3000).is_none());
        assert_eq!(ids(&l), (0..3000).map(id).collect::<Vec<_>>());
        // From either end, and of a known length.
        let it = l.iter();
        assert_eq!(it.len(), 3000);
        assert_eq!(l.iter().next_back().map(|i| i.id), Some(id(2999)));
        assert_eq!(l.iter().rev().nth(1).map(|i| i.id), Some(id(2998)));
        assert_eq!(l.iter().nth(1500).map(|i| i.id), Some(id(1500)));
        let mut both = l.iter();
        both.next();
        both.next_back();
        assert_eq!(both.len(), 2998);
        assert_eq!((&l).into_iter().count(), 3000);
        assert!(l.contains(&instance(1234)));
        assert!(!l.contains(&instance(3000)));
        assert_eq!(l.to_vec().len(), 3000);
        assert!(InstanceList::new().is_empty());
        assert!(InstanceList::new().first().is_none());
        // As a plain list: its text, and what it is saved as.
        let small = list(2);
        assert_eq!(format!("{small:?}"), format!("{:?}", small.to_vec()));
        let text = ron::to_string(&small).unwrap();
        assert_eq!(text, ron::to_string(&small.to_vec()).unwrap());
        let back: InstanceList = ron::from_str(&ron::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert_eq!(l, l.to_vec());
    }

    #[test]
    fn a_copy_shares_every_piece_until_one_is_changed() {
        let a = list(5000);
        let mut b = a.clone();
        assert!(a.same(&b));
        assert_eq!(a.shared_with(&b), (5, 5));
        assert_eq!(a.changed(&b), Some(vec![]));
        // One instance moved: its piece is b's own, the others are still shared.
        b.get_mut(2500).unwrap().pose = Pose::translation([1.0, 2.0, 3.0]);
        assert!(!a.same(&b));
        assert_eq!(a.shared_with(&b), (5, 4));
        assert_eq!(a.changed(&b), Some(vec![2500]));
        assert_ne!(a, b);
        // a is as it was.
        assert_eq!(a[2500].pose, Pose::translation([2500.0, 0.0, 0.0]));
        // Put back: equal again, though the piece is another.
        b[2500].pose = a[2500].pose;
        assert_eq!(a, b);
        assert!(!a.same(&b));
        assert_eq!(a.changed(&b), Some(vec![]));
        // Lists of different lengths have no places to compare.
        assert_eq!(a.changed(&list(4999)), None);
        assert_ne!(a, list(4999));
    }

    #[test]
    fn instances_are_found_by_id() {
        let mut l = list(3000);
        for n in [0, 1, 1023, 1024, 2999] {
            assert_eq!(l.place_of(id(n)), Some(n));
            assert_eq!(l.by_id(id(n)).map(|i| i.id), Some(id(n)));
        }
        assert_eq!(l.place_of(id(3000)), None);
        // After the list changes: an instance added, one taken out, one put in the middle.
        l.push(instance(3000));
        assert_eq!(l.place_of(id(3000)), Some(3000));
        l.remove(10);
        assert_eq!(l.place_of(id(10)), None);
        assert_eq!(l.place_of(id(11)), Some(10));
        assert_eq!(l.place_of(id(3000)), Some(2999));
        l.insert(5, instance(9000));
        assert_eq!(l.place_of(id(9000)), Some(5));
        assert_eq!(l.place_of(id(11)), Some(11));
        // An instance changed in place keeps its place; one given another id is found by
        // it, and no longer by the old one.
        l.by_id_mut(id(2000)).unwrap().pose = Pose::IDENTITY;
        assert_eq!(l.place_of(id(2000)), Some(2000));
        let at = l.place_of(id(2500)).unwrap();
        l[at].id = id(7777);
        assert_eq!(l.place_of(id(7777)), Some(at));
        assert_eq!(l.place_of(id(2500)), None);
        // A short list is searched as it is.
        let small = list(5);
        assert_eq!(small.place_of(id(3)), Some(3));
        assert_eq!(small.place_of(id(9)), None);
        // A copy finds them too, and changing the copy leaves the first's finds alone.
        let mut copy = l.clone();
        copy.retain(|i| i.id != id(11));
        assert_eq!(copy.place_of(id(11)), None);
        assert_eq!(l.place_of(id(11)), Some(11));
    }

    #[test]
    fn changing_the_list_keeps_the_pieces_before_the_change() {
        let a = list(4096);
        // Taking one out of the third piece: the two before it stay shared.
        let mut b = a.clone();
        b.retain(|i| i.id != id(2100));
        assert_eq!(b.len(), 4095);
        assert_eq!(b.shared_with(&a), (4, 2));
        assert!(!ids(&b).contains(&id(2100)));
        assert_eq!(b[2100].id, id(2101));
        // Nothing dropped: nothing copied.
        let mut c = a.clone();
        c.retain(|_| true);
        assert!(c.same(&a));
        // Several dropped, in order.
        let mut d = a.clone();
        d.retain(|i| i.pose.translation[0] as usize % 2 == 0);
        assert_eq!(d.len(), 2048);
        assert_eq!(ids(&d), (0..4096).step_by(2).map(id).collect::<Vec<_>>());
        // Cut short, emptied, added to.
        let mut e = a.clone();
        e.truncate(1500);
        assert_eq!(e.len(), 1500);
        assert_eq!(e.shared_with(&a), (2, 1));
        assert_eq!(e.last().map(|i| i.id), Some(id(1499)));
        e.truncate(9999);
        assert_eq!(e.len(), 1500);
        e.extend((0..600).map(|n| instance(5000 + n)));
        assert_eq!(e.len(), 2100);
        assert_eq!(e[2099].id, id(5599));
        e.clear();
        assert!(e.is_empty());
        e.push(instance(1));
        assert_eq!(ids(&e), vec![id(1)]);
        // Every one changed: every piece its own.
        let mut f = a.clone();
        for i in f.iter_mut() {
            i.hidden = true;
        }
        assert_eq!(f.shared_with(&a), (4, 0));
        assert!(f.iter().all(|i| i.hidden));
        assert!(a.iter().all(|i| !i.hidden));
        for i in &mut f {
            i.hidden = false;
        }
        assert_eq!(f, a);
        // Every piece but the last is full, whatever was done.
        for l in [&b, &d, &f] {
            let n = l.pieces.len();
            assert!(l.pieces[..n - 1].iter().all(|p| p.len() == PIECE));
            assert_eq!(l.pieces.iter().map(|p| p.len()).sum::<usize>(), l.len());
        }
    }
}
