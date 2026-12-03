//! Session snapshots of the app's rebuilds, kept in a [`BlobStore`] ([`persist`] has the
//! format): reopening a document restores its Part Studio's per-feature outputs instead of
//! rebuilding them, and an edit then recomputes only from the edited feature on.
//!
//! - **What**: after a rebuild the app asked for ([`super::request_persisted`]) that computed
//!   anything, the outputs it used (its Derived sources' too) are written once the rebuild
//!   thread has been idle for [`SAVE_AFTER`], so a run of edits writes one snapshot, not one per
//!   edit.
//! - **Key**: [`snapshot_key`]: the final feature chain key (every feature's parameters, in
//!   order), the geometry fingerprint and the format. The same features built by the same code
//!   always have the same key, on any machine, so peers may share snapshots; a fix to the
//!   rebuild's code changes the fingerprint and so every key.
//! - **When it's read**: before such a rebuild, if the session doesn't hold the outputs for its
//!   features already. A snapshot that can't be read is ignored (the features are rebuilt).
//! - **The latest of a Part Studio**: besides its own key, each snapshot is named the latest of
//!   its Part Studio (by its first feature, [`studio_key`]). A list no snapshot has exactly
//!   (another collaborator's edit, a feature added since) restores that one instead: its
//!   outputs are kept by each feature's chain key, so what the two lists share up to where they
//!   differ isn't computed again. That is how a peer computing for several collaborators of a
//!   document (P2P compute) answers each from what it did for the others.
//! - **Soon** ([`set_save_soon`]): while this machine computes for others, a snapshot is written
//!   [`SAVE_SOON`] after a rebuild, so another peer's request finds it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{GEOMETRY_FINGERPRINT, Rebuilder, final_key, persist};
use crate::blob_store::{BlobKey, BlobStore};
use crate::document::Feature;

/// How long the rebuild thread waits, idle, before writing the last rebuild's snapshot.
pub const SAVE_AFTER: Duration = Duration::from_secs(3);

/// The same while this machine computes for other peers ([`set_save_soon`]).
pub const SAVE_SOON: Duration = Duration::from_millis(200);

static SOON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Writes snapshots [`SAVE_SOON`] after a rebuild instead of [`SAVE_AFTER`] (P2P compute: other
/// peers' requests read them).
pub fn set_save_soon(on: bool) {
    SOON.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// How long the rebuild thread waits, idle, before writing a snapshot.
pub fn save_after() -> Duration {
    if SOON.load(std::sync::atomic::Ordering::Relaxed) {
        SAVE_SOON
    } else {
        SAVE_AFTER
    }
}

/// Where the key of the latest snapshot of the Part Studio whose first feature is `first` is
/// kept.
pub fn studio_key(first: crate::ids::FeatureId) -> BlobKey {
    BlobKey::of(&[
        b"cadrs latest snapshot of a Part Studio",
        GEOMETRY_FINGERPRINT.as_bytes(),
        &persist::FORMAT.to_le_bytes(),
        first.0.as_bytes(),
    ])
}

static STORE: Mutex<Option<Arc<dyn BlobStore>>> = Mutex::new(None);

/// After a full rebuild ([`super::clear_cache`]): the snapshots written since, the only ones
/// restored for the rest of the session (`None`: every snapshot is).
static WRITTEN_SINCE_CLEAR: Mutex<Option<Vec<BlobKey>>> = Mutex::new(None);

/// Stops restoring the snapshots written so far: each Part Studio is rebuilt from scratch once,
/// and its new snapshot is used from then on.
pub(super) fn forget_written() {
    if let Ok(mut v) = WRITTEN_SINCE_CLEAR.lock() {
        *v = Some(Vec::new());
    }
    // (What is built after it is written again, not taken as written already.)
    if let Ok(mut w) = LATELY_WRITTEN.lock() {
        w.clear();
    }
}

fn restorable(key: &BlobKey) -> bool {
    WRITTEN_SINCE_CLEAR
        .lock()
        .is_ok_and(|v| v.as_ref().is_none_or(|v| v.contains(key)))
}

/// Keeps snapshots in `store` (`None`: none are read or written; tests and benchmarks build
/// every time). The app gives it a [`crate::blob_store::DiskStore`] next to the documents.
pub fn set_store(store: Option<Arc<dyn BlobStore>>) {
    if let Ok(mut s) = STORE.lock() {
        *s = store;
    }
}

fn store() -> Option<Arc<dyn BlobStore>> {
    STORE.lock().ok()?.clone()
}

/// The key a snapshot of `features`' rebuild is kept under.
pub fn snapshot_key(features: &[Feature]) -> BlobKey {
    snapshot_key_of(final_key(features))
}

/// [`snapshot_key`] from the features' [`final_key`].
fn snapshot_key_of(final_key: u64) -> BlobKey {
    BlobKey::of(&[
        b"cadrs session snapshot",
        GEOMETRY_FINGERPRINT.as_bytes(),
        &persist::FORMAT.to_le_bytes(),
        &final_key.to_le_bytes(),
    ])
}

/// The snapshots this process wrote lately (the last [`LATELY`]).
static LATELY_WRITTEN: Mutex<std::collections::VecDeque<BlobKey>> =
    Mutex::new(std::collections::VecDeque::new());

const LATELY: usize = 64;

fn written_lately(key: &BlobKey) -> bool {
    LATELY_WRITTEN.lock().is_ok_and(|w| w.contains(key))
}

fn remember_written(key: BlobKey) {
    if let Ok(mut w) = LATELY_WRITTEN.lock() {
        w.push_front(key);
        w.truncate(LATELY);
    }
}

/// A snapshot waiting for the rebuild thread to go idle.
pub(super) struct PendingSave {
    key: BlobKey,
    outputs: Vec<u64>,
    /// The Part Studio's first feature ([`studio_key`]).
    studio: Option<crate::ids::FeatureId>,
}

impl Rebuilder {
    /// Before rebuilding `features` for the app: their outputs from the store, unless this
    /// session has them. Returns how many outputs were restored.
    pub fn restore_snapshot(&mut self, features: &[Feature]) -> usize {
        if !features.iter().any(Feature::is_part_feature) {
            return 0;
        }
        let key = final_key(features);
        if self.entries.contains_key(&key) {
            return 0;
        }
        self.restore_snapshot_key(key, features.first().map(|f| f.id))
    }

    /// [`Self::restore_snapshot`] of features whose [`final_key`] is `final_key` (not cached in
    /// this session): their own snapshot, or else (`studio` given, their first feature: the
    /// session has nothing of that Part Studio) the latest of their Part Studio.
    pub(super) fn restore_snapshot_key(
        &mut self,
        final_key: u64,
        studio: Option<crate::ids::FeatureId>,
    ) -> usize {
        let Some(store) = store() else { return 0 };
        let key = snapshot_key_of(final_key);
        if restorable(&key)
            && let Some(blob) = store.get(&key)
        {
            return self.restore(&blob).unwrap_or(0);
        }
        let Some(latest) = studio
            .and_then(|s| store.get(&studio_key(s)))
            .and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok())
            .map(BlobKey)
            .filter(restorable)
        else {
            return 0;
        };
        store
            .get(&latest)
            .and_then(|blob| self.restore(&blob).ok())
            .unwrap_or(0)
    }

    /// After rebuilding `features` for the app: what to write once the thread is idle (nothing
    /// without a store).
    pub(super) fn plan_save(&self, features: &[Feature]) -> Option<PendingSave> {
        store()?;
        features
            .iter()
            .any(Feature::is_part_feature)
            .then(|| PendingSave {
                // (The final key the rebuild just found, not another pass over the features.)
                key: self
                    .last_final
                    .map_or_else(|| snapshot_key(features), snapshot_key_of),
                outputs: self.snapshot_keys(features),
                studio: features.first().map(|f| f.id),
            })
    }

    /// Writes a planned snapshot (the outputs that are still cached).
    pub(super) fn save_snapshot(&self, save: PendingSave) {
        let Some(store) = store() else { return };
        // The same features rebuilt again (an undo, a redo, a pause after nothing changed): its
        // snapshot is there already, only the Part Studio's latest is named again.
        if written_lately(&save.key) && store.has(&save.key) {
            if let Some(studio) = save.studio {
                store.put(&studio_key(studio), &save.key.0);
            }
            return;
        }
        if let Ok(blob) = self.snapshot(&save.outputs) {
            store.put(&save.key, &blob);
            remember_written(save.key);
            if let Some(studio) = save.studio {
                store.put(&studio_key(studio), &save.key.0);
            }
            if let Ok(mut v) = WRITTEN_SINCE_CLEAR.lock()
                && let Some(v) = v.as_mut()
            {
                v.push(save.key);
            }
        }
    }
}
