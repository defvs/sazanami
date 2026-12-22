//! Security review regressions, feed part: a hostile peer against the real `/szn/feed/1` code (`szn_net::feed`), the
//! daemon's quota store (`QuotaEntries`) and the SQLite store, in process. Each test is the review's proof of a
//! finding, turned round to check that the fix holds.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use libp2p::PeerId;
use szn_daemon::net::quota::QuotaEntries;
use szn_model::codec::blob_hash;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::keys::SecretKey;
use szn_model::store::{
    EntryBundle, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome, RejectReason, SyncItem,
};
use szn_model::{
    BlobHash, BlobStore, Device, Entry, EntryBody, EntryId, FileRole, FindKeys, PcmId, Profile, PublicKey, Revoke,
    SignedEntry, Trust,
};
use szn_net::feed::{self, Asked, FeedSessions, SyncError, SyncFailed, SyncReport};
use szn_net::limits::RESPONSE_MAX;
use szn_net::wire::{Bytes, FeedRequest, FeedResponse, Fixed, H32, RecsResponse, Refusal, WireEntry};
use szn_store::cache::PENDING_TTL_MS;
use szn_store::trust::{MAX_PENDING, MAX_PENDING_BYTES};
use szn_store::{QuotaLevel, Status, Store};

const MIB: usize = 1 << 20;
const DAY: u64 = 24 * 3600 * 1000;

fn store_in(dir: &std::path::Path, name: &str) -> Arc<Store> {
    Arc::new(Store::open_with_clock(&dir.join(name), Box::new(|| T0 + 3_600_000)).unwrap())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

fn profile(name: &str) -> EntryBody {
    EntryBody::Profile(Profile { name: name.into(), about: None, avatar: None })
}

fn add(peer: &Store, e: &SignedEntry) {
    peer.insert(e).unwrap();
    assert_eq!(peer.state(&id_of(e)).unwrap(), EntryState::Held);
}

/// Bytes that do not compress.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// One sync round of the follower with an honest peer, as the daemon runs it.
fn round(rt: &tokio::runtime::Runtime, quota: &Arc<QuotaEntries>, mine: &Arc<Store>, peer: &Arc<Store>) -> SyncReport {
    let plan = quota.refresh().unwrap();
    let sessions = Arc::new(FeedSessions::default());
    let me = PeerId::random();
    let mut sum = SyncReport::default();
    for (n, (authors, types)) in plan.sessions().into_iter().enumerate() {
        let (sessions, server) = (sessions.clone(), peer.clone());
        let entries: Arc<dyn EntryStore> = quota.clone();
        let blobs: Arc<dyn BlobStore> = mine.clone();
        let r = rt
            .block_on(feed::sync_typed(entries, blobs, authors, types, n as u64, move |req| {
                let (sessions, server) = (sessions.clone(), server.clone());
                async move {
                    Ok(match req {
                        FeedRequest::Reconcile { session, authors, msg, types } => sessions.reconcile_typed(
                            &*server,
                            me,
                            session,
                            &authors,
                            types.as_deref(),
                            &msg.0,
                            Instant::now(),
                        ),
                        FeedRequest::Get { ids } => feed::get(&*server, &*server, &ids),
                    })
                }
            }))
            .unwrap();
        sum.need += r.need;
        sum.wanted += r.wanted;
        sum.stored += r.stored;
        sum.invalid += r.invalid;
        sum.gets += r.gets;
        sum.blobs += r.blobs;
    }
    sum
}

/// A hostile responder: it speaks the protocol and serves whatever it likes, whatever the authors asked for.
#[derive(Default)]
struct Hostile {
    /// Entries in its set (no check of any kind).
    set: Mutex<HashMap<EntryId, (u64, SignedEntry)>>,
    /// IDs in its set with no entry behind them.
    fake: Mutex<Vec<SyncItem>>,
    /// Sent as `key_entries` with every `Get` answer.
    key_entries: Mutex<Vec<SignedEntry>>,
    /// Sent as blobs with every `Get` answer.
    blobs: Mutex<Vec<Vec<u8>>>,
    /// New 1 MiB blobs of noise sent with every `Get` answer.
    blobs_per_get: AtomicUsize,
    gets: AtomicU64,
}

impl Hostile {
    fn put(&self, e: SignedEntry, ts: u64) {
        self.set.lock().unwrap().insert(id_of(&e), (ts, e));
    }

    /// The `Get` answer: the asked entries it has (9 MiB at most), its extra key entries and blobs.
    fn answer(&self, ids: &[H32]) -> FeedResponse {
        let n = self.gets.fetch_add(1, Ordering::SeqCst);
        let set = self.set.lock().unwrap();
        let mut entries = Vec::new();
        let mut size = 0;
        for id in ids {
            if let Some((_, e)) = set.get(&EntryId(id.0)) {
                if size + e.entry_bytes.len() > 9 * MIB {
                    break;
                }
                size += e.entry_bytes.len();
                entries.push(WireEntry(e.clone()));
            }
        }
        let mut blobs: Vec<Bytes> = self.blobs.lock().unwrap().iter().cloned().map(Bytes).collect();
        blobs
            .extend((0..self.blobs_per_get.load(Ordering::SeqCst)).map(|k| Bytes(noise(n * 1000 + k as u64 + 1, MIB))));
        let key_entries = self.key_entries.lock().unwrap().iter().cloned().map(WireEntry).collect();
        FeedResponse::Entries { entries, key_entries, blobs }
    }
}

impl EntryStore for Hostile {
    fn state(&self, _: &EntryId) -> szn_model::Result<EntryState> {
        Ok(EntryState::Unknown)
    }
    fn get(&self, id: &EntryId) -> szn_model::Result<Option<SignedEntry>> {
        Ok(self.set.lock().unwrap().get(id).map(|(_, e)| e.clone()))
    }
    fn insert(&self, _: &SignedEntry) -> szn_model::Result<InsertOutcome> {
        Ok(InsertOutcome::Known)
    }
    fn sync_items(&self, _: &[PublicKey]) -> szn_model::Result<Vec<SyncItem>> {
        let mut items: Vec<SyncItem> =
            self.set.lock().unwrap().iter().map(|(id, (ts, _))| SyncItem { ts: *ts, id: *id }).collect();
        items.extend(self.fake.lock().unwrap().iter().copied());
        Ok(items)
    }
    fn bundle(&self, _: &[EntryId]) -> szn_model::Result<EntryBundle> {
        Ok(EntryBundle::default())
    }
    fn find(&self, _: &FindQuery) -> szn_model::Result<FindPage> {
        Ok(FindPage::default())
    }
}

/// One sync round of the follower with the hostile peer: the same initiator code, the responder is [`Hostile`].
fn hostile_round(
    rt: &tokio::runtime::Runtime,
    quota: &Arc<QuotaEntries>,
    mine: &Arc<Store>,
    h: &Arc<Hostile>,
) -> Vec<Result<SyncReport, SyncFailed>> {
    let plan = quota.refresh().unwrap();
    let sessions = Arc::new(FeedSessions::default());
    let me = PeerId::random();
    let mut out = Vec::new();
    for (n, (authors, types)) in plan.sessions().into_iter().enumerate() {
        let (sessions, h) = (sessions.clone(), h.clone());
        let entries: Arc<dyn EntryStore> = quota.clone();
        let blobs: Arc<dyn BlobStore> = mine.clone();
        out.push(rt.block_on(feed::sync_typed(entries, blobs, authors, types, n as u64, move |req| {
            let (sessions, h) = (sessions.clone(), h.clone());
            async move {
                Ok(match req {
                    FeedRequest::Reconcile { session, authors, msg, types } => {
                        sessions.reconcile_typed(&*h, me, session, &authors, types.as_deref(), &msg.0, Instant::now())
                    }
                    FeedRequest::Get { ids } => h.answer(&ids),
                })
            }
        })));
    }
    out
}

fn status(store: &Store, e: &SignedEntry) -> Option<Status> {
    store.entry_info(&id_of(e)).unwrap().map(|i| i.status)
}

/// A follower of `a` with its own identity.
fn follower(dir: &std::path::Path, name: &str, n: u8, a: &TestIdentity) -> (Arc<Store>, Arc<QuotaEntries>) {
    follower_of(store_in(dir, name), n, a)
}

/// A store whose clock the test moves, from one hour after `T0`.
fn clocked(dir: &std::path::Path, name: &str) -> (Arc<Store>, Arc<AtomicU64>) {
    let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
    let c = clock.clone();
    (Arc::new(Store::open_with_clock(&dir.join(name), Box::new(move || c.load(Ordering::SeqCst))).unwrap()), clock)
}

fn follower_of(mine: Arc<Store>, n: u8, a: &TestIdentity) -> (Arc<Store>, Arc<QuotaEntries>) {
    let me = TestIdentity::new(n);
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    mine.follow(&a.key()).unwrap();
    let quota = Arc::new(QuotaEntries::new(mine.clone()));
    (mine, quota)
}

/// A `device` entry that names `author` and is signed by `signer` (not the author's root key).
fn forged_device(author: &PublicKey, signer: &SecretKey, n: u64) -> SignedEntry {
    let mut seed = [7u8; 32];
    seed[..8].copy_from_slice(&n.to_le_bytes());
    let e = Entry {
        v: 1,
        author: *author,
        signer: signer.public(),
        ts: T0 + 100 + n,
        body: EntryBody::Device(Device { key: SecretKey::from_seed(&seed).public(), label: None }),
    };
    signer.sign_entry(&e).unwrap()
}

/// Security review H1 (FEED-1): a sync partner sends 1,000 `device` entries that name a followed author and are
/// signed by its own key. They are rejected as bad signatures: nothing is recorded or counted, the partner is dropped,
/// and the author's real `revoke` still gets in and stops the stolen device.
#[test]
fn h1_forged_key_entries_are_not_counted() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let a = TestIdentity::new(31);
    let (mine, quota) = follower(dir.path(), "victim.sqlite", 30, &a);
    let peer = store_in(dir.path(), "honest.sqlite");

    // The author's feed on an honest peer: its device, a second device, and an entry the second device signed.
    let second = TestIdentity { root: SecretKey::from_seed(&[31; 32]), device: SecretKey::from_seed(&[97; 32]) };
    let device2 = a.sign(T0 + 1, EntryBody::Device(Device { key: second.device.public(), label: None }));
    let by_second = second.sign(T0 + 2, profile("signed by the second device"));
    for e in [&a.device_entry(T0), &device2, &by_second] {
        add(&peer, e);
    }
    assert_eq!(round(&rt, &quota, &mine, &peer).stored, 3);
    assert_eq!(mine.quota_use(&a.key()).unwrap().unwrap().key_entries, 2);

    let evil = SecretKey::from_seed(&[66; 32]);
    let h = Arc::new(Hostile::default());
    for i in 0..1000u64 {
        h.put(forged_device(&a.key(), &evil, i), T0 + 100 + i);
    }
    let reports = hostile_round(&rt, &quota, &mine, &h);
    let u = mine.quota_use(&a.key()).unwrap().unwrap();
    println!("H1: hostile round {reports:?}; key_entries of the author = {}", u.key_entries);
    assert!(
        matches!(&reports[0], Err(SyncFailed { error: SyncError::Dropped(why), .. }) if why.contains("Signature")),
        "the partner is dropped at the first forged entry: {reports:?}"
    );
    assert_eq!(u.key_entries, 2, "nothing counted");
    for i in 0..1000u64 {
        assert_eq!(mine.state(&id_of(&forged_device(&a.key(), &evil, i))).unwrap(), EntryState::Unknown);
    }

    // The second device is stolen: the author revokes it. The revoke gets in, and the device's entries stop counting.
    let revoke =
        a.sign(T0 + 2000, EntryBody::Revoke(Revoke { key: second.device.public(), keep: None, keep_blob: None }));
    add(&peer, &revoke);
    round(&rt, &quota, &mine, &peer);
    assert_eq!(mine.state(&id_of(&revoke)).unwrap(), EntryState::Held);
    assert_eq!(status(&mine, &by_second), Some(Status::Revoked));
    let thief = second.sign(T0 + 3000, profile("the thief"));
    assert!(matches!(quota.insert(&thief).unwrap(), InsertOutcome::Invalid(_)));
    assert_ne!(status(&mine, &thief), Some(Status::Valid));
}

/// Security review H1 (model M1): the same forged entries straight into the quota store, as a `Find` answer or a sync
/// session would bring them, are rejected without a trace. A valid `revoke` of an authorised device gets in even when
/// the author's real key entries are at the 1,000 cap, and it stays the only one that does.
#[test]
fn h1_revoke_gets_in_at_the_key_cap() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
    let c = clock.clone();
    let mine = Arc::new(
        Store::open_with_clock(&dir.path().join("me.sqlite"), Box::new(move || c.load(Ordering::SeqCst))).unwrap(),
    );
    let me = TestIdentity::new(20);
    let a = TestIdentity::new(21);
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    mine.follow(&a.key()).unwrap();
    let quota = QuotaEntries::new(mine.clone());
    let record = |ts: u64, n: u8| {
        a.sign(ts, EntryBody::Release(Box::new(test_release(&format!("R{n}"), &[PcmId([n; 32])], None, &[]))))
    };
    quota.refresh().unwrap();
    assert_eq!(quota.insert(&a.device_entry(T0)).unwrap(), InsertOutcome::Stored);
    assert_eq!(quota.insert(&record(T0 + 1, 1)).unwrap(), InsertOutcome::Stored);

    let attacker = SecretKey::from_seed(&[0xEE; 32]);
    for i in 0..1000u64 {
        let e = forged_device(&a.key(), &attacker, i);
        assert_eq!(quota.insert(&e).unwrap(), InsertOutcome::Rejected(RejectReason::Signature));
        assert_eq!(mine.state(&id_of(&e)).unwrap(), EntryState::Unknown);
    }
    quota.refresh().unwrap();
    assert_eq!(mine.quota_use(&a.key()).unwrap().unwrap().key_entries, 1);

    // The author itself fills its key-entry cap: 999 more devices (valid, root-signed).
    for i in 0..999u64 {
        let mut seed = [9u8; 32];
        seed[..8].copy_from_slice(&i.to_le_bytes());
        let d =
            a.sign(T0 + 10 + i, EntryBody::Device(Device { key: SecretKey::from_seed(&seed).public(), label: None }));
        assert_eq!(quota.insert(&d).unwrap(), InsertOutcome::Stored);
    }
    quota.refresh().unwrap();
    assert_eq!(mine.quota_use(&a.key()).unwrap().unwrap().key_entries, 1000);
    let late =
        a.sign(T0 + 5000, EntryBody::Device(Device { key: SecretKey::from_seed(&[0x44; 32]).public(), label: None }));
    assert_eq!(quota.insert(&late).unwrap(), InsertOutcome::Known, "a new device is over the cap");
    let pointless =
        a.sign(T0 + 5001, EntryBody::Revoke(Revoke { key: PublicKey([3; 32]), keep: None, keep_blob: None }));
    assert_eq!(quota.insert(&pointless).unwrap(), InsertOutcome::Known, "a revoke of no known device is capped too");

    // A's device key is stolen; A revokes it. The revoke is taken whatever the cap.
    let revoke =
        a.sign(T0 + 6000, EntryBody::Revoke(Revoke { key: a.device.public(), keep: Some(vec![]), keep_blob: None }));
    assert_eq!(quota.insert(&revoke).unwrap(), InsertOutcome::Stored);
    let stolen = record(T0 + 7000, 2);
    assert!(matches!(quota.insert(&stolen).unwrap(), InsertOutcome::Invalid(_)));
    assert_eq!(mine.entry_info(&id_of(&stolen)).unwrap().unwrap().status, Status::Revoked);

    // A year later, after the prunes, the same holds.
    clock.store(T0 + 365 * DAY, Ordering::SeqCst);
    mine.prune_cache().unwrap();
    quota.refresh().unwrap();
    assert_eq!(mine.state(&id_of(&revoke)).unwrap(), EntryState::Held);
}

/// An entry that names `author`, signed by `signer` (a key the author never authorised), with `about` of `len` bytes.
fn forged_profile(author: &PublicKey, signer: &SecretKey, n: u64, len: usize) -> SignedEntry {
    let e = Entry {
        v: 1,
        author: *author,
        signer: signer.public(),
        ts: T0 + 1000 + n,
        body: EntryBody::Profile(Profile { name: format!("{n}"), about: Some("x".repeat(len)), avatar: None }),
    };
    signer.sign_entry(&e).unwrap()
}

/// Security review H4 (FEED-2): a sync partner sends entries that name a followed author and are signed by a key the
/// node does not know, 250 KB each. Before the fix every one was stored and counted nowhere, the room was new at each
/// round, and nothing pruned them (2 rounds: 120 entries, +32 MiB, prune removed 0). Now they count in the author's
/// quota, the author's pending budget (1,000 entries, 4 MiB) stops them across rounds, and the prune forgets them a
/// week after they came; the author's own entries still get in.
#[test]
fn h4_pending_entries_are_bounded_and_expire() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let a = TestIdentity::new(41);
    let (mine, clock) = clocked(dir.path(), "victim.sqlite");
    let (mine, quota) = follower_of(mine, 40, &a);
    let peer = store_in(dir.path(), "honest.sqlite");
    for e in [&a.device_entry(T0), &a.sign(T0 + 1, profile("the author"))] {
        add(&peer, e);
    }
    assert_eq!(round(&rt, &quota, &mine, &peer).stored, 2);
    let before = mine.quota_use(&a.key()).unwrap().unwrap();

    let unknown = SecretKey::from_seed(&[67; 32]);
    let mut total = 0usize;
    for r in 0..2u64 {
        let h = Arc::new(Hostile::default());
        for i in 0..60u64 {
            let e = forged_profile(&a.key(), &unknown, r * 100 + i, 250_000);
            h.put(e, T0 + 1000 + r * 100 + i);
        }
        let reports = hostile_round(&rt, &quota, &mine, &h);
        total += reports.iter().map(|r| r.as_ref().unwrap().stored).sum::<usize>();
    }
    let u = mine.quota_use(&a.key()).unwrap().unwrap();
    println!(
        "H4: 120 forged entries of 250 KB offered in 2 rounds: {total} stored, {} pending bytes; quota use {} -> {}",
        u.pending_bytes, before.entries, u.entries
    );
    assert_eq!(total, 16, "4 MiB of them");
    assert_eq!((u.pending, u.entries), (16, before.entries + 16));
    assert!(u.pending_bytes <= MAX_PENDING_BYTES);

    // Small ones in the name of another followed author: the count stops them.
    let b = TestIdentity::new(42);
    mine.follow(&b.key()).unwrap();
    let h = Arc::new(Hostile::default());
    for i in 0..1200u64 {
        h.put(forged_profile(&b.key(), &unknown, 1000 + i, 10), T0 + 2000 + i);
    }
    let stored: usize = hostile_round(&rt, &quota, &mine, &h).iter().map(|r| r.as_ref().unwrap().stored).sum();
    let ub = mine.quota_use(&b.key()).unwrap().unwrap();
    println!("H4: 1,200 small forged entries offered: {stored} stored, {} pending bytes", ub.pending_bytes);
    assert_eq!((stored as u64, ub.pending), (MAX_PENDING, MAX_PENDING));

    // The author's own entries still get in.
    let real = a.sign(T0 + 5000, EntryBody::Release(Box::new(test_release("Later", &[PcmId([9; 32])], None, &[]))));
    add(&peer, &real);
    assert_eq!(round(&rt, &quota, &mine, &peer).stored, 1);

    // A week after they came, the prune forgets them; the room is back.
    clock.fetch_add(PENDING_TTL_MS + 1, Ordering::SeqCst);
    let p = mine.prune_cache().unwrap();
    println!("H4: prune a week later: {p:?}");
    assert_eq!(p.entries, 16 + MAX_PENDING);
    let u = mine.quota_use(&a.key()).unwrap().unwrap();
    assert_eq!((u.pending, u.pending_bytes, u.entries), (0, 0, before.entries + 1));
    assert_eq!(mine.quota_use(&b.key()).unwrap().unwrap().pending, 0);
    assert_eq!(mine.state(&id_of(&real)).unwrap(), EntryState::Held);
}

/// Security review H4 (FEED-3): a `Get` answer may carry the entries asked for, their authors' key entries and the
/// small blobs those reference, nothing else. Before the fix it stored any blobs it carried before looking at them,
/// and any key entries whatever their author (2,500 fake IDs: 3 `Get` answers, 27 blobs / 27 MiB stored, a stranger's
/// entry held). Now only the asked record's log is stored. The IDs to fetch come in no set order and a session stops
/// at a `Get` answer that holds none of the asked entries (H5), so the record may come in a later round; the author's
/// device entry is held from the start, so the record is valid (and its log kept) whichever round it comes in.
#[test]
fn h4_answers_store_only_what_was_asked() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let a = TestIdentity::new(51);
    let (mine, quota) = follower(dir.path(), "victim.sqlite", 50, &a);
    mine.insert(&a.device_entry(T0)).unwrap();

    let z = TestIdentity::new(52); // an author the victim neither follows nor trusts
    let z_profile = z.sign(T0 + 1, profile("nobody the victim knows"));
    let log = b"Exact Audio Copy log".to_vec();
    let record = a.sign(
        T0 + 2,
        EntryBody::Release(Box::new(test_release(
            "Real",
            &[PcmId([1; 32])],
            None,
            &[(FileRole::Log, blob_hash(&log), log.len() as u64)],
        ))),
    );
    let h = Arc::new(Hostile::default());
    h.put(a.device_entry(T0), T0);
    h.put(record.clone(), T0 + 2);
    *h.fake.lock().unwrap() =
        (0..2500u64).map(|i| SyncItem { ts: T0 + 10 + i, id: EntryId(noise(i + 1, 32).try_into().unwrap()) }).collect();
    *h.key_entries.lock().unwrap() = vec![z.device_entry(T0), z_profile.clone()];
    *h.blobs.lock().unwrap() = vec![log.clone()];
    h.blobs_per_get.store(9, Ordering::SeqCst);

    let (mut rounds, mut stored) = (0, 0);
    while mine.state(&id_of(&record)).unwrap() != EntryState::Held && rounds < 50 {
        let reports = hostile_round(&rt, &quota, &mine, &h);
        stored += reports.iter().filter_map(|r| r.as_ref().ok()).map(|r| r.stored).sum::<usize>();
        rounds += 1;
    }
    let (count, bytes) = mine.stored_blobs().unwrap();
    println!(
        "H4: {} Get answers in {rounds} rounds with 9 MiB of blobs and a stranger's entries each: {stored} entries, \
         {count} blobs / {bytes} bytes stored; the stranger's entry is {:?}",
        h.gets.load(Ordering::SeqCst),
        mine.state(&id_of(&z_profile)).unwrap()
    );
    assert_eq!(mine.state(&id_of(&record)).unwrap(), EntryState::Held);
    assert_eq!((count, bytes), (1, log.len() as u64), "only the record's log");
    assert_eq!(mine.state(&id_of(&z_profile)).unwrap(), EntryState::Unknown);
    assert_eq!(mine.state(&id_of(&z.device_entry(T0))).unwrap(), EntryState::Unknown);
}

/// Security review H4 (FEED-3, `Find`): a `Find` answer keeps only the entries that mention the asked tracks, their
/// authors' key entries and the small blobs those reference. Before the fix any entry and blob in it was stored.
#[test]
fn h4_find_answers_keep_only_entries_that_mention_the_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let a = TestIdentity::new(61);
    let (mine, quota) = follower(dir.path(), "me.sqlite", 60, &a);
    quota.refresh().unwrap();
    let b = TestIdentity::new(62); // the found record's author, unknown to the node
    let c = TestIdentity::new(63); // the author of entries the lookup did not ask for
    let log = b"b's log".to_vec();
    let found = b.sign(
        T0 + 1,
        EntryBody::Release(Box::new(test_release(
            "Found",
            &[PcmId([5; 32])],
            None,
            &[(FileRole::Log, blob_hash(&log), log.len() as u64)],
        ))),
    );
    let other = c.sign(T0 + 2, profile("c"));
    let other_record =
        c.sign(T0 + 3, EntryBody::Release(Box::new(test_release("Other", &[PcmId([6; 32])], None, &[]))));
    let junk = noise(1, MIB);
    let (out, _) = feed::insert_answer(
        &quota.lookups(),
        &*mine,
        &Asked::find(&FindKeys::Tracks(vec![PcmId([5; 32])])),
        vec![found.clone(), other.clone(), other_record.clone()],
        vec![b.device_entry(T0), c.device_entry(T0)],
        vec![log.clone(), junk.clone()],
    )
    .unwrap();
    println!("H4: Find answer: {out:?}");
    assert_eq!((out.stored, out.blobs, out.unasked, out.unasked_blobs), (2, 1, 3, 1));
    for e in [&found, &b.device_entry(T0)] {
        assert_eq!(mine.state(&id_of(e)).unwrap(), EntryState::Held);
    }
    for e in [&other, &other_record, &c.device_entry(T0)] {
        assert_eq!(mine.state(&id_of(e)).unwrap(), EntryState::Unknown);
    }
    assert_eq!(mine.size(&blob_hash(&log)).unwrap(), Some(log.len() as u64));
    assert_eq!(mine.size(&blob_hash(&junk)).unwrap(), None);
}

/// Counts what an answer reads from the blob store.
struct Counting {
    inner: Arc<Store>,
    gets: AtomicU64,
    bytes: AtomicU64,
}

impl BlobStore for Counting {
    fn size(&self, hash: &BlobHash) -> szn_model::Result<Option<u64>> {
        BlobStore::size(&*self.inner, hash)
    }
    fn get(&self, hash: &BlobHash) -> szn_model::Result<Option<Vec<u8>>> {
        let b = BlobStore::get(&*self.inner, hash)?;
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.bytes.fetch_add(b.as_ref().map_or(0, |b| b.len() as u64), Ordering::SeqCst);
        Ok(b)
    }
    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> szn_model::Result<Option<Vec<u8>>> {
        BlobStore::read(&*self.inner, hash, offset, len)
    }
    fn put(&self, data: &[u8]) -> szn_model::Result<BlobHash> {
        BlobStore::put(&*self.inner, data)
    }
}

/// A responder holding `n` releases of `x` on one track, each with a log of 1,000,000 bytes; their IDs.
fn releases_with_logs(srv: &Store, x: &TestIdentity, n: usize) -> Vec<H32> {
    srv.insert(&x.device_entry(T0)).unwrap();
    let mut ids = Vec::new();
    for i in 0..n {
        // The log compresses well, so the database stays small.
        let mut log = vec![b'.'; 1_000_000];
        log[..8].copy_from_slice(&(i as u64).to_le_bytes());
        let hash = srv.put(&log).unwrap();
        let r = test_release(&format!("Release {i}"), &[PcmId([7; 32])], None, &[(FileRole::Log, hash, 1_000_000)]);
        let e = x.sign(T0 + 1 + i as u64, EntryBody::Release(Box::new(r)));
        add(srv, &e);
        ids.push(Fixed(id_of(&e).0));
    }
    ids
}

/// Security review H6: a `Get` of more than 1,000 IDs is refused, and the answer is built entry by entry: the
/// responder reads only the blobs it sends, never the whole list's (the review's 300 IDs made it read 589 blobs, 561
/// MiB, to send 9 entries).
#[test]
fn h6_get_reads_only_what_it_sends() {
    let dir = tempfile::tempdir().unwrap();
    let x = TestIdentity::new(70);
    let srv = store_in(dir.path(), "responder.sqlite");
    let ids = releases_with_logs(&srv, &x, 300);
    let counting = Counting { inner: srv.clone(), gets: AtomicU64::new(0), bytes: AtomicU64::new(0) };
    let started = Instant::now();
    let resp = feed::get(&*srv, &counting, &ids);
    let took = started.elapsed();
    let size = szn_net::wire::encode(&resp).len();
    let FeedResponse::Entries { entries, key_entries, blobs } = resp else { panic!("{resp:?}") };
    let (gets, read) = (counting.gets.load(Ordering::SeqCst), counting.bytes.load(Ordering::SeqCst));
    println!(
        "H6: a Get of 300 IDs read {gets} blobs / {read} bytes in {took:?} to send {} entries, {} key entries and {} \
         blobs ({size} bytes)",
        entries.len(),
        key_entries.len(),
        blobs.len()
    );
    assert_eq!(gets as usize, blobs.len(), "only the blobs sent are read");
    assert!(read <= RESPONSE_MAX);
    assert!(size as u64 <= RESPONSE_MAX);
    assert_eq!((entries.len(), blobs.len(), key_entries.len()), (10, 10, 1));
    for (e, id) in entries.iter().zip(&ids) {
        assert_eq!(id_of(&e.0).0, id.0, "in the order asked");
    }

    // The initiator's own batch is 1,000 IDs: one more is a bad request.
    let many: Vec<H32> = (0..1001u32).map(|i| Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes())).collect();
    assert_eq!(feed::get(&*srv, &counting, &many), FeedResponse::Refused(Refusal::BadRequest));
    let resp = feed::get(&*srv, &*srv, &many[..1000]);
    assert!(matches!(resp, FeedResponse::Entries { ref entries, .. } if entries.is_empty()), "{resp:?}");

    // An ID asked twice is sent once.
    let twice = [ids[0], ids[0], ids[1]];
    let FeedResponse::Entries { entries, blobs, .. } = feed::get(&*srv, &*srv, &twice) else { panic!() };
    assert_eq!((entries.len(), blobs.len()), (2, 2));
}

/// Security review H6: `Find` answers are built the same way; the cursor follows the last entry sent, so the pages
/// together hold every match once.
#[test]
fn h6_find_pages_follow_the_answer_size() {
    let dir = tempfile::tempdir().unwrap();
    let x = TestIdentity::new(71);
    let srv = store_in(dir.path(), "responder.sqlite");
    let ids = releases_with_logs(&srv, &x, 25);
    let counting = Counting { inner: srv.clone(), gets: AtomicU64::new(0), bytes: AtomicU64::new(0) };
    let keys = FindKeys::Tracks(vec![PcmId([7; 32])]);
    let mut cursor = None;
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let resp = feed::find(&*srv, &counting, keys.clone(), Vec::new(), cursor.take());
        assert!(szn_net::wire::encode(&resp).len() as u64 <= RESPONSE_MAX);
        let RecsResponse::Found { entries, blobs, cursor: next, .. } = resp else { panic!("{resp:?}") };
        assert_eq!(entries.len(), blobs.len(), "each with its log");
        seen.extend(entries.iter().map(|e| id_of(&e.0)));
        pages += 1;
        match next {
            Some(c) => cursor = Some(c.0),
            None => break,
        }
    }
    println!(
        "H6: 25 records with 1 MB logs found in {pages} pages; {} blobs read",
        counting.gets.load(Ordering::SeqCst)
    );
    let mut want: Vec<EntryId> = ids.iter().map(|i| EntryId(i.0)).collect();
    let n = seen.len();
    seen.sort();
    seen.dedup();
    want.sort();
    assert_eq!(n, 25, "no record twice");
    assert_eq!(seen, want);
    assert_eq!(pages, 3);
    assert_eq!(counting.gets.load(Ordering::SeqCst), 25);
}

fn var_int(mut n: u64) -> Vec<u8> {
    let mut o = vec![(n & 0x7F) as u8];
    n >>= 7;
    while n > 0 {
        o.push((n & 0x7F) as u8 | 0x80);
        n >>= 7;
    }
    o.reverse();
    o
}

/// A Negentropy reply that keeps an exchange open for ever: a range up to ts 0 with a fingerprint that cannot match,
/// and the rest as a list of `ids` IDs.
fn endless_reply(ids: u64) -> Vec<u8> {
    let mut reply = vec![0x61, 0x01, 0x00, 0x01];
    reply.extend([0xFF; 16]);
    reply.extend([0x00, 0x00, 0x02]);
    reply.extend(var_int(ids));
    reply.extend(noise(99, ids as usize * 32));
    assert!(reply.len() < 60_000);
    reply
}

/// A node whose set holds `n` profiles of its own.
fn victim(dir: &std::path::Path, n: u64) -> (Arc<Store>, TestIdentity) {
    let me = TestIdentity::new(60);
    let mine = store_in(dir, "victim.sqlite");
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    let own: Vec<SignedEntry> = (0..n).map(|i| me.sign(T0 + 1 + i, profile(&format!("{i}")))).collect();
    mine.insert_all(&own).unwrap();
    (mine, me)
}

/// Syncs `mine` with a responder that answers every `Reconcile` with `reply` (after `delay`) and every `Get` with
/// nothing; counts the reconcile rounds it answered.
fn endless_sync(
    rt: &tokio::runtime::Runtime,
    mine: &Arc<Store>,
    author: PublicKey,
    reply: Vec<u8>,
    delay: std::time::Duration,
    limits: feed::SyncLimits,
) -> (Result<SyncReport, SyncFailed>, usize, std::time::Duration) {
    let rounds = Arc::new(AtomicUsize::new(0));
    let seen = rounds.clone();
    let entries: Arc<dyn EntryStore> = mine.clone();
    let blobs: Arc<dyn BlobStore> = mine.clone();
    let started = Instant::now();
    let r = rt.block_on(feed::sync_limited(entries, blobs, vec![author], None, 1, limits, move |req| {
        let (reply, seen) = (reply.clone(), seen.clone());
        async move {
            match req {
                FeedRequest::Reconcile { session, .. } => {
                    tokio::time::sleep(delay).await;
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok(FeedResponse::Reconcile { session, msg: Bytes(reply) })
                }
                FeedRequest::Get { .. } => {
                    Ok(FeedResponse::Entries { entries: Vec::new(), key_entries: Vec::new(), blobs: Vec::new() })
                }
            }
        }
    }));
    (r, rounds.load(Ordering::SeqCst), started.elapsed())
}

/// Security review H5: the review's endless responder (the same 1,850 IDs at every round; before: 3,000 rounds and
/// 354 MiB with no end) now ends the session once 400,000 IDs to fetch are listed; the IDs are fetched once, the
/// empty answer ends the session, and the node's own set is only counted at each round, not listed again.
#[test]
fn h5_reconcile_ends_at_the_need_cap() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let (mine, me) = victim(dir.path(), 2000);
    let (r, rounds, took) =
        endless_sync(&rt, &mine, me.key(), endless_reply(1850), Default::default(), Default::default());
    let r = r.unwrap();
    println!("H5: endless responder: {rounds} rounds in {took:?}: {r:?}");
    assert_eq!(r.cut, Some(feed::Cut::Need));
    assert_eq!(r.rounds as usize, rounds);
    assert_eq!(rounds, 400_000usize.div_ceil(1850));
    assert_eq!((r.need, r.wanted, r.gets, r.missing), (1850, 1850, 1, 1850), "each ID once, one empty answer");
}

/// Security review H5: a responder that lists no IDs but never lets the fingerprints match stops at 10,000 rounds.
#[test]
fn h5_reconcile_rounds_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let (mine, me) = victim(dir.path(), 10);
    let (r, rounds, took) =
        endless_sync(&rt, &mine, me.key(), endless_reply(0), Default::default(), Default::default());
    let r = r.unwrap();
    println!("H5: endless responder listing no IDs: {rounds} rounds in {took:?}: {r:?}");
    assert_eq!(r.cut, Some(feed::Cut::Rounds));
    assert_eq!((rounds, r.rounds), (10_000, 10_000));
    assert_eq!((r.need, r.gets), (0, 0));
}

/// Security review H5: a responder that answers slowly (each answer within the request timeout) is left when the
/// session's time is up, with what was stored.
#[test]
fn h5_session_time_is_capped() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let (mine, me) = victim(dir.path(), 10);
    let limits = feed::SyncLimits { time: std::time::Duration::from_millis(1500), ..Default::default() };
    let delay = std::time::Duration::from_millis(400);
    let (r, rounds, took) = endless_sync(&rt, &mine, me.key(), endless_reply(10), delay, limits);
    let r = r.unwrap();
    println!("H5: slow responder: {rounds} rounds in {took:?}: {r:?}");
    assert_eq!(r.cut, Some(feed::Cut::Time));
    assert_eq!(r.rounds, 3);
    assert!(took < std::time::Duration::from_millis(1900), "{took:?}");
}

/// Security review H5: a sync round's peers each sync in a task of their own. A peer that never answers holds up
/// neither the round (it reports within its wait, with the peer `running`), nor the next round, nor the other peers;
/// its sync is stopped at the peer limit, and the round after that syncs with it again. Before, one lock and a join
/// with no timeout made every later round, and `/api/sync`, wait for it.
#[test]
fn h5_a_slow_peer_holds_up_nothing() {
    use serde_json::{Value, json};
    use std::time::Duration;
    use szn_daemon::net::rounds::{PeerSyncs, RoundTimes};
    let rt = runtime();
    let times = RoundTimes { wait: Duration::from_millis(800), peer_max: Duration::from_millis(2500) };
    let (slow, fast) = (PeerId::random(), PeerId::random());
    let calls = Arc::new(Mutex::new(HashMap::<PeerId, u64>::new()));
    let syncs = PeerSyncs::default();
    let round = |n: u64| {
        let calls = calls.clone();
        let sync = move |peer: PeerId| {
            let calls = calls.clone();
            async move {
                let call = {
                    let mut c = calls.lock().unwrap();
                    *c.entry(peer).or_default() += 1;
                    c[&peer]
                };
                if peer == slow && call == 1 {
                    std::future::pending::<()>().await;
                }
                json!({ "peer": peer.to_string(), "stored": call })
            }
        };
        let started = Instant::now();
        let out: Vec<Value> = rt.block_on(syncs.round(
            &[slow, fast],
            &HashMap::new(),
            times,
            sync,
            |t| tokio::spawn(t),
            |_| async { false },
        ));
        let took = started.elapsed();
        println!("H5: round {n} in {took:?}: {out:?}");
        (out, took)
    };
    let started = Instant::now();
    let (first, took) = round(1);
    assert!(took < Duration::from_millis(1200), "{took:?}");
    assert_eq!(first[0], json!({ "peer": slow.to_string(), "stored": 0, "running": true }));
    assert_eq!(first[1], json!({ "peer": fast.to_string(), "stored": 1 }));
    let (second, took) = round(2);
    assert!(took < Duration::from_millis(1200), "{took:?}");
    assert_eq!(second[0]["running"], true, "the slow peer's first sync still holds its lock");
    assert_eq!(second[1], json!({ "peer": fast.to_string(), "stored": 2 }));
    // The first sync with the slow peer is stopped 2.5 s after it began.
    std::thread::sleep(Duration::from_millis(2700).saturating_sub(started.elapsed()));
    let (third, _) = round(3);
    assert_eq!(third[0], json!({ "peer": slow.to_string(), "stored": 2 }));
    assert_eq!(third[1], json!({ "peer": fast.to_string(), "stored": 3 }));
}

fn rss() -> u64 {
    let s = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    s.split_whitespace().nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 4096
}

/// A Negentropy opening message: one range over everything, with a fingerprint that matches nothing.
fn opening() -> Vec<u8> {
    let mut open = vec![0x61, 0x00, 0x00, 0x01];
    open.extend([0x55; 16]);
    open
}

/// Security review H7: the review's 800 sessions of 100 peer IDs over one author's 20,001 entries (before: 606 MiB
/// held, 29.8 s to build, still held an hour later) now share one set of 800 KB; past 1,024 sessions in all a
/// peer is answered `busy`; and once the sessions have ended, the sweep frees them and the set.
#[test]
fn h7_sessions_share_one_set_and_are_swept() {
    use szn_net::limits::{FEED_SESSIONS_MAX, SESSION_TTL};
    const ENTRIES: u64 = 20_000;
    let dir = tempfile::tempdir().unwrap();
    let (srv, x) = victim(dir.path(), ENTRIES);
    assert_eq!(srv.sync_items(&[x.key()]).unwrap().len() as u64, ENTRIES + 1);
    let (open, authors) = (opening(), [Fixed(x.key().0)]);
    let sessions = FeedSessions::default();
    let t0 = Instant::now();
    let peers: Vec<PeerId> = (0..130).map(|_| PeerId::random()).collect();
    let before = rss();
    let started = Instant::now();
    let (mut answered, mut busy) = (0, 0);
    for p in &peers {
        for s in 0..8u64 {
            match sessions.reconcile_typed(&*srv, *p, s, &authors, None, &open, t0) {
                FeedResponse::Reconcile { .. } => answered += 1,
                FeedResponse::Busy => busy += 1,
                r => panic!("{r:?}"),
            }
        }
    }
    let built = started.elapsed();
    let grew = rss().saturating_sub(before);
    let (held, bytes) = sessions.held();
    println!(
        "H7: {} sessions asked of {} peer IDs over a set of {} entries: {answered} answered, {busy} busy, {held} \
         held with {bytes} bytes of sets, +{} MiB resident, in {built:?}",
        peers.len() * 8,
        peers.len(),
        ENTRIES + 1,
        grew / MIB as u64
    );
    assert_eq!((answered, busy), (FEED_SESSIONS_MAX, peers.len() * 8 - FEED_SESSIONS_MAX));
    assert_eq!((held, bytes), (FEED_SESSIONS_MAX, (ENTRIES + 1) * 40), "one set for all");

    // A minute after their last message the sessions have ended: the sweep frees them and the set, and another peer
    // is answered.
    sessions.sweep(t0 + SESSION_TTL);
    assert_eq!(sessions.held(), (0, 0));
    let r = sessions.reconcile_typed(&*srv, PeerId::random(), 0, &authors, None, &open, t0 + SESSION_TTL);
    assert!(matches!(r, FeedResponse::Reconcile { .. }), "{r:?}");
    assert_eq!(sessions.held(), (1, (ENTRIES + 1) * 40));
}

/// Security review H7: the sets of all sessions together stay under a size. A session whose set would pass it is
/// answered `busy` and not kept; once the others have ended, it is answered. Sessions over the same authors share a
/// set built in the last 10 s, and a session over other types has a set of its own.
#[test]
fn h7_sets_are_capped_in_bytes() {
    use szn_net::limits::SESSION_TTL;
    const ENTRIES: u64 = 2_000;
    let dir = tempfile::tempdir().unwrap();
    let srv = store_in(dir.path(), "responder.sqlite");
    let ids: Vec<TestIdentity> = (0..3).map(|i| TestIdentity::new(90 + i)).collect();
    for x in &ids {
        srv.insert(&x.device_entry(T0)).unwrap();
        let list: Vec<SignedEntry> = (0..ENTRIES).map(|i| x.sign(T0 + 1 + i, profile(&format!("{i}")))).collect();
        srv.insert_all(&list).unwrap();
    }
    let set = (ENTRIES + 1) * 40;
    let sessions = FeedSessions::with_limits(1_024, 2 * set + set / 2);
    let open = opening();
    let of = |x: &TestIdentity| [Fixed(x.key().0)];
    let t0 = Instant::now();
    let (p, q) = (PeerId::random(), PeerId::random());
    let ask = |peer, s, x: &TestIdentity, types: Option<&[String]>, at| {
        sessions.reconcile_typed(&*srv, peer, s, &of(x), types, &open, at)
    };
    assert!(matches!(ask(p, 0, &ids[0], None, t0), FeedResponse::Reconcile { .. }));
    assert!(matches!(ask(q, 0, &ids[0], None, t0), FeedResponse::Reconcile { .. }), "shares the set");
    assert_eq!(sessions.held(), (2, set));
    let later = t0 + std::time::Duration::from_secs(30);
    assert!(matches!(ask(q, 1, &ids[1], None, later), FeedResponse::Reconcile { .. }));
    assert_eq!(sessions.held(), (3, 2 * set));
    assert_eq!(ask(q, 2, &ids[2], None, later), FeedResponse::Busy);
    assert_eq!(sessions.held(), (3, 2 * set), "a busy session is not kept");
    let keys = ["device".to_string(), "revoke".to_string()];
    assert!(matches!(ask(q, 3, &ids[0], Some(&keys), later), FeedResponse::Reconcile { .. }));
    assert_eq!(sessions.held(), (4, 2 * set + 40), "a typed session has a set of its own (one `device` entry)");
    // The sessions over the first author end a minute after their last message; the third author's set then fits.
    let end = t0 + SESSION_TTL;
    assert!(matches!(ask(q, 2, &ids[2], None, end), FeedResponse::Reconcile { .. }));
    assert_eq!(sessions.held(), (3, 2 * set + 40));
}

/// A message of `prefix` (a message whose last byte is an empty list) followed by a list of `fill` items claimed
/// `size` bytes long in all: with a definite length, or of unknown length (`0x9f` … `0xff`).
fn of_empty_items(prefix: Vec<u8>, size: usize, item: u8, definite: bool) -> Vec<u8> {
    let mut wire = prefix;
    assert_eq!(wire.pop(), Some(0x80), "the empty list is the last byte");
    if definite {
        let count = (size - wire.len() - 5) as u32;
        wire.push(0x9a);
        wire.extend_from_slice(&count.to_be_bytes());
    } else {
        wire.push(0x9f);
    }
    wire.resize(size - usize::from(!definite), item);
    if !definite {
        wire.push(0xff);
    }
    assert_eq!(wire.len(), size);
    wire
}

/// Security review M9: the review's messages of empty items (before: a 1 MiB request decoded to 1,048,530 type
/// names, +26 MiB resident, in 1.03 s; a 10 MiB response to 10,485,717 blobs, +274 MiB, in 6.5 s) are refused while
/// they are read: a list claimed longer than its cap at once, one of unknown length once past its cap.
#[test]
fn m9_lists_are_capped_while_decoding() {
    use szn_net::limits::{LIST_MAX, SHORT_LIST_MAX};
    use szn_net::wire::{decode, encode};
    let request =
        encode(&FeedRequest::Reconcile { session: 1, authors: vec![], msg: Bytes(vec![]), types: Some(vec![]) });
    let response = encode(&FeedResponse::Entries { entries: vec![], key_entries: vec![], blobs: vec![] });
    for definite in [true, false] {
        let wire = of_empty_items(request.clone(), MIB, 0x60, definite);
        let (before, t) = (rss(), Instant::now());
        let err = decode::<FeedRequest>(&wire).unwrap_err();
        let (took, grew) = (t.elapsed(), rss().saturating_sub(before));
        println!(
            "M9: a {} B request of empty type names ({} length): refused in {took:?}, +{} KiB resident: {err}",
            wire.len(),
            if definite { "definite" } else { "unknown" },
            grew >> 10
        );
        assert!(err.to_string().contains(&format!("at most {SHORT_LIST_MAX} items")), "{err}");
        let wire = of_empty_items(response.clone(), 10 * MIB, 0x40, definite);
        let (before, t) = (rss(), Instant::now());
        let err = decode::<FeedResponse>(&wire).unwrap_err();
        let (took, grew) = (t.elapsed(), rss().saturating_sub(before));
        println!(
            "M9: a {} B response of empty blobs ({} length): refused in {took:?}, +{} KiB resident: {err}",
            wire.len(),
            if definite { "definite" } else { "unknown" },
            grew >> 10
        );
        assert!(err.to_string().contains(&format!("at most {LIST_MAX} items")), "{err}");
    }
    // At the cap, the same messages decode, to a few times their size at most.
    let wire = of_empty_items(response.clone(), LIST_MAX + response.len() + 4, 0x40, true);
    let FeedResponse::Entries { blobs, .. } = decode::<FeedResponse>(&wire).unwrap() else { panic!() };
    assert_eq!(blobs.len(), LIST_MAX);
}

/// Security review M11: the keys a followed author trusts share one budget, the author's quota in force (SPEC §6).
/// Before, each had the trusted quota of its own (20,000 entries, 100 MB), so a followed author could trust any number
/// of keys of its own and take any amount of disk: here the 10 keys' 1,000 releases would all have gone in. The
/// author's limit is 1 MB (200 entries) to keep the test small.
#[test]
fn m11_trusted_keys_share_the_trusters_quota() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let curator = TestIdentity::new(120);
    let (mine, quota) = follower(dir.path(), "mine.sqlite", 121, &curator);
    mine.set_limit(&curator.key(), Some(1_000_000)).unwrap();
    add(&mine, &curator.device_entry(T0));
    let keys: Vec<TestIdentity> = (0..10).map(|i| TestIdentity::new(130 + i)).collect();
    for (i, k) in keys.iter().enumerate() {
        add(&mine, &curator.sign(T0 + 1 + i as u64, EntryBody::Trust(Trust { key: k.key(), note: None })));
        add(&mine, &k.device_entry(T0));
    }
    assert_eq!(quota.refresh().unwrap().all.len(), 12, "the user, the curator and its 10 keys");
    let mut stored = 0;
    // Round after round, one release of each key.
    for n in 0..100u64 {
        for (i, k) in keys.iter().enumerate() {
            let r = test_release(&format!("{i} {n}"), &[PcmId([i as u8; 32])], None, &[]);
            if quota.insert(&k.sign(T0 + 100 + n, EntryBody::Release(Box::new(r)))).unwrap() == InsertOutcome::Stored {
                stored += 1;
            }
        }
    }
    let plan = quota.refresh().unwrap();
    println!(
        "M11: 10 keys trusted by a followed author (limit 1 MB, 200 entries) offered 1,000 releases: {stored} stored"
    );
    assert_eq!(stored, 190, "200 entries together, 10 of them their device entries");
    assert!(keys.iter().all(|k| plan.control.contains(&k.key())), "{plan:?}");
    assert!(plan.all.contains(&curator.key()));
    let u = mine.quota_use(&keys[0].key()).unwrap().unwrap();
    let pool = u.pool.clone().unwrap();
    assert_eq!((pool.by, pool.keys, pool.entries, u.entries), (curator.key(), 10, 200, 20));
    assert_eq!((u.level(), u.shared()), (QuotaLevel::Over, true));
    let json = szn_daemon::actions::quota_json(&u);
    assert_eq!(
        (&json["level"], &json["used"], &json["of"], &json["shared"]),
        (&json!("over"), &json!(200), &json!(200), &json!(true))
    );
    assert_eq!((&json["pool"]["keys"], &json["limit"]), (&json!(10), &json!(100_000_000)), "{json}");
    let warned: Vec<PublicKey> = quota.warnings().iter().map(|w| w.author).collect();
    assert_eq!(warned.len(), 10);
}
