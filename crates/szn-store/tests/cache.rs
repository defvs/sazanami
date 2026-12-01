//! The unknown-author cache (SPEC §9): 30 days after last use, least recently used first out over the size setting,
//! entries the user acted on kept, replicated authors never pruned.

mod common;

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::*;
use szn_store::Pruned;
use szn_store::cache::{CACHE_TTL_MS, DEFAULT_CACHE_BYTES};

const DAY: u64 = 24 * 3600 * 1000;

fn rec(s: &TestStore, by: &TestIdentity, title: &str, n: u8, files: &[(FileRole, BlobHash, u64)]) -> SignedEntry {
    let e = by.sign(T0 + n as u64, release(test_release(title, &pcm(&[n]), Some(&[0]), files)));
    s.add(&e);
    e
}

#[test]
fn expiry_and_keep() {
    let s = TestStore::new();
    let me = user();
    let f = key3();
    let u = ident(80);
    let v = ident(81);
    for i in [&me, &f, &u, &v] {
        s.add(&i.device_entry(T0));
    }
    s.set_identity(&me.key()).unwrap();
    s.follow(&f.key()).unwrap();
    let log = s.put(b"u's log").unwrap();
    let shared = s.put(b"a log both cite").unwrap();
    let mine = rec(&s, &me, "Mine", 1, &[]);
    let theirs = rec(&s, &f, "Followed", 2, &[(FileRole::Log, shared, 15)]);
    let u1 = rec(&s, &u, "Found 1", 3, &[(FileRole::Log, log, 7), (FileRole::Thumb, shared, 15)]);
    let v1 = rec(&s, &v, "Found 2", 4, &[]);
    assert_eq!(s.cache_limit().unwrap(), DEFAULT_CACHE_BYTES);
    let (n, bytes) = s.cache_usage().unwrap();
    assert_eq!(n, 4, "two device entries and two records of unknown authors");
    let size = |e: &SignedEntry| e.entry_bytes.len() as u64;
    let dev = |i: &TestIdentity| size(&i.device_entry(T0));
    assert_eq!(bytes, dev(&u) + dev(&v) + size(&u1) + size(&v1) + 7 + 15);

    // Nothing is older than 30 days yet.
    assert_eq!(s.prune_cache().unwrap(), Pruned::default());
    // The user acts on v's record (download): kept. u's record was used 20 days in.
    s.keep(&id_of(&v1)).unwrap();
    s.set_now(s.now() + 20 * DAY);
    s.touch(&id_of(&u1)).unwrap();
    s.set_now(s.now() + 20 * DAY);
    assert_eq!(s.prune_cache().unwrap(), Pruned::default(), "used 20 days ago");
    s.set_now(s.now() + CACHE_TTL_MS - 20 * DAY + 1);
    let p = s.prune_cache().unwrap();
    // u's record and then its device entry; its own log blob, not the one a followed record cites.
    assert_eq!(p, Pruned { entries: 2, blobs: 1, bytes: size(&u1) + dev(&u) + 7 });
    assert_eq!(s.state(&id_of(&u1)).unwrap(), szn_model::store::EntryState::Unknown, "fetchable again");
    assert_eq!(s.size(&log).unwrap(), None);
    assert_eq!(s.size(&shared).unwrap(), Some(15));
    // Kept, own and followed entries stay; v's device entry stays with its kept record.
    for e in [&v1, &mine, &theirs, &v.device_entry(T0), &me.device_entry(T0)] {
        assert_eq!(s.state(&id_of(e)).unwrap(), szn_model::store::EntryState::Held);
    }
    assert!(s.search("found", 10).unwrap().iter().all(|h| h.entry == id_of(&v1)));
    assert_eq!(s.cache_usage().unwrap().0, 1, "v's device entry; kept entries are out of the cache");
}

#[test]
fn size_limit_least_recently_used_first() {
    let s = TestStore::new();
    let u = ident(82);
    s.add(&u.device_entry(T0));
    let recs: Vec<SignedEntry> = (1..=4).map(|n| rec(&s, &u, &format!("R{n}"), n, &[])).collect();
    // Used in the order 3, 1, 4, 2 (2 most recently).
    for (k, n) in [3usize, 1, 4, 2].iter().enumerate() {
        s.set_now(s.now() + 1000 + k as u64);
        s.touch(&id_of(&recs[n - 1])).unwrap();
    }
    let (_, total) = s.cache_usage().unwrap();
    let one = recs[0].entry_bytes.len() as u64;
    // Room for about two records: R3 then R1 go.
    s.set_cache_limit(total - 2 * one + 4).unwrap();
    let p = s.prune_cache().unwrap();
    assert_eq!(p.entries, 2);
    let held: Vec<bool> =
        recs.iter().map(|e| s.state(&id_of(e)).unwrap() == szn_model::store::EntryState::Held).collect();
    assert_eq!(held, [false, true, false, true]);
    assert!(s.cache_usage().unwrap().1 <= s.cache_limit().unwrap());
    // Following the author takes the rest out of the cache: a zero limit prunes nothing.
    s.follow(&u.key()).unwrap();
    s.set_cache_limit(0).unwrap();
    assert_eq!(s.prune_cache().unwrap(), Pruned::default());
}

#[test]
fn recorded_invalid_ids_expire() {
    let s = TestStore::new();
    let u = ident(83);
    s.add(&u.device_entry(T0));
    // An invalid retract (of a device entry) by an unknown author: its ID is recorded, bytes not kept.
    let bad = u.sign(T0 + 1, EntryBody::Retract(Retract { entry: id_of(&u.device_entry(T0)) }));
    assert!(matches!(s.insert(&bad).unwrap(), szn_model::store::InsertOutcome::Invalid(_)));
    assert_eq!(s.cache_usage().unwrap().0, 1, "only the device entry is held");
    s.set_now(s.now() + CACHE_TTL_MS + 1);
    let p = s.prune_cache().unwrap();
    assert_eq!(p.entries, 2);
    assert_eq!(s.state(&id_of(&bad)).unwrap(), szn_model::store::EntryState::Unknown);
}
