//! Security review regressions, feed part: a hostile peer against the real `/szn/feed/1` code (`szn_net::feed`), the
//! daemon's quota store (`QuotaEntries`) and the SQLite store, in process. Each test is the review's proof of a
//! finding, turned round to check that the fix holds.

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
    BlobStore, Device, Entry, EntryBody, EntryId, FileRole, FindKeys, PcmId, Profile, PublicKey, Revoke, SignedEntry,
};
use szn_net::feed::{self, Asked, FeedSessions, SyncError, SyncReport};
use szn_net::wire::{Bytes, FeedRequest, FeedResponse, H32, WireEntry};
use szn_store::cache::PENDING_TTL_MS;
use szn_store::trust::{MAX_PENDING, MAX_PENDING_BYTES};
use szn_store::{Status, Store};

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
) -> Vec<Result<SyncReport, SyncError>> {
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
        matches!(&reports[0], Err(SyncError::Dropped(why)) if why.contains("Signature")),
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
/// entry held). Now only the asked record's log is stored.
#[test]
fn h4_answers_store_only_what_was_asked() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime();
    let a = TestIdentity::new(51);
    let (mine, quota) = follower(dir.path(), "victim.sqlite", 50, &a);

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

    let reports = hostile_round(&rt, &quota, &mine, &h);
    let stored: usize = reports.iter().filter_map(|r| r.as_ref().ok()).map(|r| r.stored).sum();
    let (count, bytes) = mine.stored_blobs().unwrap();
    println!(
        "H4: {} Get answers with 9 MiB of blobs and a stranger's entries each: {stored} entries, {count} blobs / {bytes} \
         bytes stored; the stranger's entry is {:?}",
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
        &*quota,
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
