//! Shared helpers: a store in a temp dir with a clock the test moves, and the test identities.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::keys::SecretKey;
use szn_model::store::{EntryStore, InsertOutcome};
use szn_model::*;
use szn_store::Store;
use szn_vectors::{array, hash, load};

/// A store in a temp dir and its clock (Unix ms), starting one hour after `T0`.
pub struct TestStore {
    pub store: Store,
    pub clock: Arc<AtomicU64>,
    _dir: tempfile::TempDir,
}

impl TestStore {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
        let c = clock.clone();
        let store =
            Store::open_with_clock(&dir.path().join("szn.sqlite"), Box::new(move || c.load(Ordering::SeqCst))).unwrap();
        Self { store, clock, _dir: dir }
    }

    pub fn now(&self) -> u64 {
        self.clock.load(Ordering::SeqCst)
    }

    pub fn set_now(&self, ms: u64) {
        self.clock.store(ms, Ordering::SeqCst);
    }

    /// Inserts and expects `Stored`.
    pub fn add(&self, e: &SignedEntry) -> EntryId {
        assert_eq!(
            self.store.insert(e).unwrap(),
            InsertOutcome::Stored,
            "{:?}",
            szn_model::decode_entry(&e.entry_bytes)
        );
        id_of(e)
    }
}

impl std::ops::Deref for TestStore {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.store
    }
}

/// The RFC 8032 test keys 1–3 of keys.json and entries.json.
pub fn rfc_keys() -> [SecretKey; 3] {
    let v = load("keys.json");
    let k = array(&v["valid"]);
    [0, 1, 2].map(|i| SecretKey::from_seed(&hash(&k[i]["seed"])))
}

/// The entries.json identity: root = test key 1, device = test key 2.
pub fn user() -> TestIdentity {
    let [root, device, _] = rfc_keys();
    TestIdentity { root, device }
}

/// Test key 3 (the trusted or blocked key of entries.json) as an identity, with device seed [3 + 100; 32].
pub fn key3() -> TestIdentity {
    let [_, _, root] = rfc_keys();
    TestIdentity { root, device: SecretKey::from_seed(&[103; 32]) }
}

/// Another identity, `n` from 10 up (seeds [n; 32] and [n + 100; 32]).
pub fn ident(n: u8) -> TestIdentity {
    TestIdentity::new(n)
}

/// A one-disc CD release with these tracks and TOC LBAs.
pub fn cd(title: &str, tracks: &[u8], lbas: &[u32]) -> Release {
    test_release(title, &pcm(tracks), Some(lbas), &[])
}

/// A digital release with these tracks.
pub fn digital(title: &str, tracks: &[u8]) -> Release {
    test_release(title, &pcm(tracks), None, &[])
}

pub fn pcm(tracks: &[u8]) -> Vec<PcmId> {
    tracks.iter().map(|&n| PcmId([n; 32])).collect()
}

pub fn release(r: Release) -> EntryBody {
    EntryBody::Release(Box::new(r))
}

/// The version of a release.
pub fn ver(r: &Release) -> VersionId {
    version_id(r)
}
