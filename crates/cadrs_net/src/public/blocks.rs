//! A revision in blocks, each checked on its own against the revision's hash.
//!
//! A listing names its revision by the BLAKE3 hash of its bytes. BLAKE3 is a tree hash: the
//! hash of the whole is made from the hashes of its halves, down to 1 kB chunks. So the
//! hashes of a revision's [`BLOCK`]s (a [`Manifest`]) can be checked against the listing's
//! hash without the bytes ([`Manifest::check`]), and then each block against the manifest
//! ([`Manifest::holds`]) as it arrives, from whoever sends it. A download keeps the blocks that
//! check, asks someone else for the ones that don't, and is resumed with the blocks it has.

use blake3::hazmat::{ChainingValue, HasherExt, Mode, left_subtree_len, merge_subtrees_non_root};
use serde::{Deserialize, Serialize};

/// A block's size: a power of two of BLAKE3's chunks, so every block but the last is a whole
/// subtree of the hash.
pub const BLOCK: usize = 256 * 1024;

/// The hashes of a revision's blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// The revision's size in bytes.
    pub size: u64,
    /// Each block's hash as a part of the whole (its chaining value); none for a revision of
    /// one block, which is checked against the revision's hash itself.
    pub blocks: Vec<[u8; 32]>,
}

impl Manifest {
    /// The manifest of `bytes`.
    pub fn of(bytes: &[u8]) -> Self {
        let blocks = if bytes.len() <= BLOCK {
            Vec::new()
        } else {
            bytes
                .chunks(BLOCK)
                .enumerate()
                .map(|(i, b)| part(b, (i * BLOCK) as u64))
                .collect()
        };
        Self {
            size: bytes.len() as u64,
            blocks,
        }
    }

    /// How many blocks the revision has (one for an empty one).
    pub fn count(&self) -> usize {
        (self.size as usize).div_ceil(BLOCK).max(1)
    }

    /// The bytes block `i` holds: where it starts and its length.
    pub fn span(&self, i: usize) -> (u64, usize) {
        let start = (i * BLOCK) as u64;
        (start, (self.size.saturating_sub(start) as usize).min(BLOCK))
    }

    /// Whether this is the manifest of the revision with `hash`: a manifest that passes says
    /// truly what each block of that revision hashes to. (Its size is checked against the
    /// listing's by whoever fetches: a wrong one with as many blocks passes here, and then no
    /// bytes pass for the last block.)
    pub fn check(&self, hash: &[u8; 32], max: u64) -> Result<(), String> {
        if self.size > max {
            return Err("The document is too big".into());
        }
        if self.size as usize <= BLOCK {
            return if self.blocks.is_empty() {
                Ok(())
            } else {
                Err("Not this document's blocks".into())
            };
        }
        if self.blocks.len() != self.count() {
            return Err("Not this document's blocks".into());
        }
        let left = left_subtree_len(self.size);
        let at = (left as usize) / BLOCK;
        let root = blake3::hazmat::merge_subtrees_root(
            &above(&self.blocks[..at], left),
            &above(&self.blocks[at..], self.size - left),
            Mode::Hash,
        );
        if root.as_bytes() == hash {
            Ok(())
        } else {
            Err("Not this document's blocks".into())
        }
    }

    /// Whether `bytes` are block `i` of the revision with `hash` (the manifest having passed
    /// [`Self::check`] for it).
    pub fn holds(&self, hash: &[u8; 32], i: usize, bytes: &[u8]) -> bool {
        let (start, len) = self.span(i);
        if i >= self.count() || bytes.len() != len {
            return false;
        }
        match self.blocks.get(i) {
            Some(want) => part(bytes, start) == *want,
            None => blake3::hash(bytes).as_bytes() == hash,
        }
    }
}

/// A block's hash as a part of the whole it starts `offset` bytes into.
fn part(block: &[u8], offset: u64) -> ChainingValue {
    let mut h = blake3::Hasher::new();
    h.set_input_offset(offset);
    h.update(block);
    h.finalize_non_root()
}

/// The hash of the `len` bytes these blocks hold, as a part of the whole.
fn above(blocks: &[ChainingValue], len: u64) -> ChainingValue {
    if let [one] = blocks {
        return *one;
    }
    // (The left part is a whole number of blocks: a power of two of chunks, and more than one
    // block.)
    let left = left_subtree_len(len);
    let at = (left as usize) / BLOCK;
    merge_subtrees_non_root(
        &above(&blocks[..at], left),
        &above(&blocks[at..], len - left),
        Mode::Hash,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(n: usize) -> Vec<u8> {
        (0..n as u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect()
    }

    #[test]
    fn a_manifest_checks_against_the_hash_of_the_whole_at_every_size() {
        // Around every boundary: empty, one chunk, one block, powers of two of blocks and one
        // byte either side, and an odd number of blocks.
        let mut sizes = vec![0, 1, 1024, 1025, BLOCK - 1, BLOCK, BLOCK + 1];
        for blocks in [2, 3, 4, 5, 7, 8, 9] {
            sizes.extend([blocks * BLOCK - 1, blocks * BLOCK, blocks * BLOCK + 1]);
        }
        for n in sizes {
            let data = bytes(n);
            let hash = *blake3::hash(&data).as_bytes();
            let m = Manifest::of(&data);
            m.check(&hash, u64::MAX)
                .unwrap_or_else(|e| panic!("{n} bytes: {e}"));
            assert_eq!(m.count(), n.div_ceil(BLOCK).max(1), "{n} bytes");
            for i in 0..m.count() {
                let (start, len) = m.span(i);
                let block = &data[start as usize..start as usize + len];
                assert!(m.holds(&hash, i, block), "{n} bytes, block {i}");
            }
        }
    }

    #[test]
    fn a_changed_block_a_changed_manifest_and_another_hash_are_all_refused() {
        let data = bytes(5 * BLOCK + 777);
        let hash = *blake3::hash(&data).as_bytes();
        let m = Manifest::of(&data);
        // One bit of one block.
        let (start, len) = m.span(3);
        let mut block = data[start as usize..start as usize + len].to_vec();
        block[100] ^= 1;
        assert!(!m.holds(&hash, 3, &block));
        // A block in another block's place, a short one, and one past the end.
        let (s0, l0) = m.span(0);
        assert!(!m.holds(&hash, 3, &data[s0 as usize..s0 as usize + l0]));
        assert!(!m.holds(&hash, 3, &block[..len - 1]));
        assert!(!m.holds(&hash, 6, &[]));
        // A manifest with one hash changed, one dropped, or another size.
        let mut wrong = m.clone();
        wrong.blocks[2][0] ^= 1;
        assert!(wrong.check(&hash, u64::MAX).is_err());
        let mut short = m.clone();
        short.blocks.pop();
        assert!(short.check(&hash, u64::MAX).is_err());
        // A size that isn't the revision's but has as many blocks passes the check (the hashes
        // are the revision's), and then no bytes of that length are its last block.
        let mut sized = m.clone();
        sized.size -= 1;
        let (start, len) = sized.span(5);
        assert!(!sized.holds(&hash, 5, &data[start as usize..start as usize + len]));
        // A size with another number of blocks is not the revision's.
        sized.size = 5 * BLOCK as u64;
        assert!(sized.check(&hash, u64::MAX).is_err());
        // Another document's hash, and a size over what is taken.
        assert!(
            m.check(blake3::hash(b"other").as_bytes(), u64::MAX)
                .is_err()
        );
        assert!(m.check(&hash, 1000).is_err());
        // One block: nothing to say beside the hash, and blocks given are refused.
        let small = bytes(5000);
        let small_hash = *blake3::hash(&small).as_bytes();
        let mut one = Manifest::of(&small);
        assert!(one.blocks.is_empty() && one.holds(&small_hash, 0, &small));
        assert!(!one.holds(&small_hash, 0, &small[..4999]));
        one.blocks.push([0; 32]);
        assert!(one.check(&small_hash, u64::MAX).is_err());
    }
}
