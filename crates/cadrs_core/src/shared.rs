//! A value held in many places at once and copied only by the one that changes it.
//!
//! [`Shared<T>`] reads as its `T` and is cheap to copy (a count goes up); taking it to change
//! (`&mut`) gives the holder a copy of its own first, if another still holds it. An assembly's
//! mates are one: the open document, every undo step, the history's states and whatever keeps
//! the document to compare with the next each had a copy of the whole list, made and compared
//! on every change of anything (issue 400: a tenth of a second and tens of megabytes a copy
//! with ninety thousand mates, for moving one instance). Two that are one value compare equal
//! without being read. (An assembly's instances are shared piece by piece:
//! [`crate::assembly::InstanceList`].)

use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Default)]
pub struct Shared<T>(Arc<T>);

/// (As what it holds: text made of it, and stamps of that text, are as before it was shared.)
impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (*self.0).fmt(f)
    }
}

impl<A> Shared<Vec<A>> {
    /// (By name, for `skip_serializing_if`.)
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }

    /// Whether the two are one value (not merely equal).
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// What tells this value from every other while it is held: the same for its copies.
    pub fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as *const () as usize
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        self.same(other) || *self.0 == *other.0
    }
}

impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<A> FromIterator<A> for Shared<Vec<A>> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self {
        Self::new(iter.into_iter().collect())
    }
}

/// (Its own, taken out: a copy when another still holds the list.)
impl<A: Clone> IntoIterator for Shared<Vec<A>> {
    type Item = A;
    type IntoIter = std::vec::IntoIter<A>;
    fn into_iter(self) -> Self::IntoIter {
        Arc::try_unwrap(self.0)
            .unwrap_or_else(|held| (*held).clone())
            .into_iter()
    }
}

impl<'a, A> IntoIterator for &'a Shared<Vec<A>> {
    type Item = &'a A;
    type IntoIter = std::slice::Iter<'a, A>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a, A: Clone> IntoIterator for &'a mut Shared<Vec<A>> {
    type Item = &'a mut A;
    type IntoIter = std::slice::IterMut<'a, A>;
    fn into_iter(self) -> Self::IntoIter {
        Arc::make_mut(&mut self.0).iter_mut()
    }
}

impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (*self.0).serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_the_same_value_until_one_is_changed() {
        let a: Shared<Vec<u32>> = vec![1, 2, 3].into();
        let mut b = a.clone();
        assert!(a.same(&b) && a == b && a.key() == b.key());
        // Reading through a `&mut` doesn't part them.
        assert_eq!(b.len(), 3);
        assert!(a.same(&b));
        b.push(4);
        assert!(!a.same(&b) && a != b);
        assert_eq!((*a).clone(), [1, 2, 3]);
        assert_eq!((*b).clone(), [1, 2, 3, 4]);
        // Equal again by what they hold, though two values.
        b.pop();
        assert!(a == b && !a.same(&b));
        // A sole holder changes in place.
        let key = b.key();
        b[0] = 9;
        assert_eq!(b.key(), key);
        // It is written and read as what it holds.
        let text = ron::to_string(&a).unwrap();
        assert_eq!(text, "[1,2,3]");
        let back: Shared<Vec<u32>> = ron::from_str(&text).unwrap();
        assert_eq!(back, a);
        assert_eq!(a.iter().sum::<u32>(), (&a).into_iter().sum::<u32>());
        assert_eq!(format!("{a:?}"), "[1, 2, 3]");
    }
}
