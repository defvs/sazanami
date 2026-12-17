//! The unknown-author cache (SPEC §9): 30 days after last use, least recently used first out over the size setting,
//! entries the user acted on kept, replicated authors never pruned.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::*;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::keys::SecretKey;
use szn_model::store::{EntryState, EntryStore, InsertOutcome, PendingReason};
use szn_model::*;
use szn_store::Pruned;
use szn_store::cache::{BLOB_GRACE_MS, CACHE_TTL_MS, DEFAULT_CACHE_BYTES, PENDING_TTL_MS, ROW_BYTES};
use szn_store::trust::{MAX_PENDING, MAX_PENDING_BYTES};

const DAY: u64 = 24 * 3600 * 1000;
const HOUR: u64 = 3600 * 1000;
const MIB: u64 = 1 << 20;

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
    let (n, bytes) = s.cache_usage().unwrap();
    assert_eq!(n, 1, "only the device entry is held");
    assert_eq!(bytes, u.device_entry(T0).entry_bytes.len() as u64 + ROW_BYTES, "the recorded ID counts too");
    s.set_now(s.now() + CACHE_TTL_MS + 1);
    let p = s.prune_cache().unwrap();
    assert_eq!(p.entries, 2);
    assert_eq!(s.state(&id_of(&bad)).unwrap(), szn_model::store::EntryState::Unknown);
}

/// A blob of 1 MiB, different for each `seed`.
fn mib(seed: u8) -> Vec<u8> {
    let mut b = vec![seed; MIB as usize];
    b[..4].copy_from_slice(b"blob");
    b
}

fn held(s: &TestStore, e: &SignedEntry) -> bool {
    s.state(&id_of(e)).unwrap() == EntryState::Held
}

/// Security review H4 (model part, "pending entries escape the quota"): entries that name a followed author and are
/// signed by a stranger's key are stored as pending (the daemon's pending budget bounds how many get this far). Before
/// the fix they counted in no quota and nothing pruned them: 100 entries of 250 KB, 25,018,500 bytes, quota unchanged,
/// still held a year later. Now they count in the author's quota (entries, pending entries and their bytes) and the
/// prune forgets them a week after they came.
#[test]
fn h4_forged_pending_entries_count_and_expire() {
    let s = TestStore::new();
    let me = user();
    let a = key3();
    s.add(&me.device_entry(T0));
    s.add(&a.device_entry(T0));
    s.set_identity(&me.key()).unwrap();
    s.follow(&a.key()).unwrap();
    let real = s.add(&a.sign(T0 + 1, release(digital("Real", &[1]))));
    let before = s.quota_use(&a.key()).unwrap().unwrap();
    assert_eq!((before.pending, before.pending_bytes), (0, 0));

    let attacker = SecretKey::from_seed(&[0xEE; 32]);
    let n = 100u64;
    let mut ids = Vec::new();
    let mut bytes = 0u64;
    for i in 0..n {
        let body = EntryBody::Note(Note {
            target: NoteTarget::Entry(EntryId([i as u8; 32])),
            kind: NoteKind::Comment,
            text: Some("x".repeat(250_000)),
            fields: None,
            other: None,
        });
        let e = Entry { v: 1, author: a.key(), signer: attacker.public(), ts: T0 - i * DAY, body };
        let signed = attacker.sign_entry(&e).unwrap();
        bytes += signed.entry_bytes.len() as u64;
        assert_eq!(s.insert(&signed).unwrap(), InsertOutcome::Pending(PendingReason::UnknownDevice));
        ids.push(id_of(&signed));
    }
    let after = s.quota_use(&a.key()).unwrap().unwrap();
    println!(
        "H4: {n} forged entries, {bytes} bytes: quota use {} -> {} entries, pending {}",
        before.entries, after.entries, after.pending
    );
    assert_eq!(after.entries, before.entries + n);
    assert_eq!((after.pending, after.pending_bytes), (n, bytes));
    assert!(MAX_PENDING >= n && MAX_PENDING_BYTES < bytes, "the daemon would have stopped most of them");

    // Six days on, still there; a week after they came, gone. The author's own entries stay.
    s.set_now(s.now() + 6 * DAY);
    assert_eq!(s.prune_cache().unwrap().entries, 0);
    s.set_now(s.now() - 6 * DAY + PENDING_TTL_MS + 1);
    let p = s.prune_cache().unwrap();
    println!("H4: prune a week later: {p:?}");
    assert_eq!(p.entries, n);
    assert!(p.bytes >= bytes);
    for id in &ids {
        assert_eq!(s.state(id).unwrap(), EntryState::Unknown);
    }
    assert_eq!(s.state(&real).unwrap(), EntryState::Held);
    assert_eq!(s.quota_use(&a.key()).unwrap().unwrap(), before);
}

/// Security review H4 (model part, "unreferenced blobs are never deleted"): blobs that no entry references (what a
/// peer could attach to an answer before the fix) stayed for good: 20 blobs of 1 MiB, still stored a year later. Now
/// the prune deletes them once a day, a day after they were last stored; the blobs that records, their tags snapshots,
/// avatars and keep lists reference stay, those of a cached record while it is held.
#[test]
fn h4_unreferenced_blobs_are_swept() {
    let s = TestStore::new();
    let me = user();
    let u = ident(84);
    s.add(&me.device_entry(T0));
    s.add(&u.device_entry(T0));
    s.set_identity(&me.key()).unwrap();
    let t0 = s.now();
    let orphans: Vec<BlobHash> = (0..20).map(|i| s.put(&mib(i)).unwrap()).collect();

    // My record: a log, and a tags snapshot whose picture (1 MiB) only the snapshot names.
    let log = s.put(b"my log").unwrap();
    let picture = s.put(&mib(100)).unwrap();
    let snapshot = TagsSnapshot {
        v: 1,
        files: vec![TagsFile {
            path: Some("01.flac".into()),
            disc: None,
            n: None,
            vendor: Vec::new(),
            comments: vec![b"TITLE=One".to_vec()],
            pictures: vec![Picture {
                picture_type: 3,
                mime: "image/jpeg".into(),
                desc: Vec::new(),
                width: 0,
                height: 0,
                depth: 0,
                colors: 0,
                blob: picture,
            }],
            cuesheet: None,
        }],
    }
    .to_cbor();
    let tags = s.put(&snapshot).unwrap();
    let files = [(FileRole::Log, log, 6), (FileRole::Tags, tags, snapshot.len() as u64)];
    s.add(&me.sign(T0 + 1, release(test_release("Mine", &pcm(&[1]), None, &files))));
    // My avatar, and the keep list of a revoke of my second device.
    let avatar = s.put(&mib(101)).unwrap();
    s.add(&me.sign(T0 + 2, EntryBody::Profile(Profile { name: "me".into(), about: None, avatar: Some(avatar) })));
    let second = SecretKey::from_seed(&[55; 32]).public();
    s.add(&me.sign(T0 + 3, EntryBody::Device(Device { key: second, label: None })));
    let keep = s.put(b"a keep list").unwrap();
    s.add(&me.sign(T0 + 4, EntryBody::Revoke(Revoke { key: second, keep: None, keep_blob: Some(keep) })));
    // A record of an unknown author, in the cache, with its log.
    let cached_log = s.put(b"u's log").unwrap();
    let theirs = u.sign(T0 + 5, release(test_release("Found", &pcm(&[2]), None, &[(FileRole::Log, cached_log, 7)])));
    s.add(&theirs);
    let referenced = [log, picture, tags, avatar, keep, cached_log];
    let stored = |h: &BlobHash| s.size(h).unwrap().is_some();
    let all = s.stored_blobs().unwrap();

    // Nothing is a day old yet.
    assert_eq!(s.prune_cache().unwrap(), Pruned::default());
    // Half a day on, an orphan is stored again (a new import of the same file): its day starts again.
    s.set_now(t0 + 12 * HOUR);
    s.put(&mib(0)).unwrap();
    assert_eq!(s.prune_cache().unwrap(), Pruned::default(), "the sweep runs once a day");
    s.set_now(t0 + BLOB_GRACE_MS + HOUR);
    let p = s.prune_cache().unwrap();
    println!("H4: sweep a day later: {p:?}");
    assert_eq!(p, Pruned { entries: 0, blobs: 19, bytes: 19 * MIB });
    assert_eq!(s.stored_blobs().unwrap(), (all.0 - 19, all.1 - 19 * MIB));
    assert!(stored(&orphans[0]) && orphans[1..].iter().all(|h| !stored(h)));
    assert!(referenced.iter().all(stored));
    // A day later the last orphan goes.
    s.set_now(t0 + 2 * BLOB_GRACE_MS + 2 * HOUR);
    assert_eq!(s.prune_cache().unwrap(), Pruned { entries: 0, blobs: 1, bytes: MIB });
    assert!(referenced.iter().all(stored));
    // The cached record goes after 30 days unused, and its log with it; a year later the rest is still there.
    s.set_now(t0 + CACHE_TTL_MS + 1);
    s.prune_cache().unwrap();
    assert!(!held(&s, &theirs) && !stored(&cached_log));
    assert!(referenced[..5].iter().all(stored));
    s.set_now(t0 + 365 * DAY);
    s.prune_cache().unwrap();
    assert!(referenced[..5].iter().all(stored));
}
