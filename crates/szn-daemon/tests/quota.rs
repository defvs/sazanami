//! Feed quotas at sync time (SPEC §6, §9): a follower syncs an author from a peer through the daemon's quota store
//! ([`QuotaEntries`]) and the real `/szn/feed/1` code, in process. Near the limit it warns; over it, only control
//! entries (a retract, a revoke and the stolen device's `device` entry) arrive, the author's releases do not, and
//! later rounds fetch nothing; past twice the limit only key entries arrive; after a raise the release comes, and the
//! one the stolen device signed never does.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::sync::Arc;
use std::time::Instant;

use libp2p::PeerId;
use szn_daemon::net::quota::{QuotaEntries, SyncPlan};
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::keys::SecretKey;
use szn_model::store::{EntryState, EntryStore};
use szn_model::{
    BlobStore, Device, EntryBody, EntryId, FileRole, PcmId, Profile, PublicKey, Retract, Revoke, SignedEntry,
};
use szn_net::feed::{self, FeedSessions, SyncReport};
use szn_net::wire::FeedRequest;
use szn_store::{QuotaLevel, QuotaMeasure, Store, SyncScope};

fn store_in(dir: &std::path::Path, name: &str) -> Arc<Store> {
    Arc::new(Store::open_with_clock(&dir.join(name), Box::new(|| T0 + 3_600_000)).unwrap())
}

/// A release with a log of `log_bytes` bytes of `fill`, whose blob `peer` holds.
fn release(by: &TestIdentity, ts: u64, n: u8, peer: &Store, log_bytes: usize) -> SignedEntry {
    let log = vec![n; log_bytes];
    let hash = peer.put(&log).unwrap();
    let r = test_release(&format!("Release {n}"), &[PcmId([n; 32])], None, &[(FileRole::Log, hash, log_bytes as u64)]);
    by.sign(ts, EntryBody::Release(Box::new(r)))
}

fn add(peer: &Store, e: &SignedEntry) -> EntryId {
    peer.insert(e).unwrap();
    assert_eq!(peer.state(&id_of(e)).unwrap(), EntryState::Held);
    id_of(e)
}

/// One sync round of the follower with `peer`, as the daemon runs it: the plan from the quotas, then a session per
/// part of it. Returns the reports of the sessions, summed.
fn round(
    rt: &tokio::runtime::Runtime,
    quota: &Arc<QuotaEntries>,
    mine: &Arc<Store>,
    peer: &Arc<Store>,
) -> (SyncPlan, SyncReport) {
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
        sum.gets += r.gets;
    }
    (plan, sum)
}

#[test]
fn over_quota_control_entries_only() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let me = TestIdentity::new(20);
    let x = TestIdentity::new(21);
    let mine = store_in(dir.path(), "follower.sqlite");
    let peer = store_in(dir.path(), "peer.sqlite");
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    mine.follow(&x.key()).unwrap();
    let quota = Arc::new(QuotaEntries::new(mine.clone()));
    let held = |e: &SignedEntry| mine.state(&id_of(e)).unwrap() == EntryState::Held;
    let use_of = |k: PublicKey| mine.quota_use(&k).unwrap().unwrap();

    // The author's feed on the peer: 5 entries, 210 KB of logs.
    let mut first = vec![x.device_entry(T0)];
    first.extend((1..=3).map(|n| release(&x, T0 + n as u64, n, &peer, 70_000)));
    first.push(x.sign(T0 + 4, EntryBody::Profile(Profile { name: "Night Choir".into(), about: None, avatar: None })));
    for e in &first {
        add(&peer, e);
    }

    // A limit of 250,001 bytes (51 entries, 6 a day): all 5 entries come, 84 % of the limit: near.
    mine.set_limit(&x.key(), Some(250_001)).unwrap();
    let (plan, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!((plan.all.clone(), plan.control.len(), plan.keys.len()), (vec![me.key(), x.key()], 0, 0));
    assert_eq!(r.stored, 5, "{r:?}");
    assert!(first.iter().all(held));
    quota.refresh().unwrap();
    let w = quota.warnings();
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].author, w[0].level()), (x.key(), QuotaLevel::Near));
    assert_eq!(w[0].measure(), Some((QuotaMeasure::BlobBytes, 210_000, 250_001)));

    // Lowered to 150,000 bytes: over (210 KB), under twice the limit: control entries only.
    mine.set_limit(&x.key(), Some(150_000)).unwrap();
    let u = use_of(x.key());
    assert_eq!((u.level(), u.scope()), (QuotaLevel::Over, SyncScope::Control));
    assert_eq!(u.measure(), Some((QuotaMeasure::BlobBytes, 210_000, 150_000)));
    // Meanwhile the author publishes a release and retracts one, and its stolen second device is added, used and
    // revoked.
    let stolen = SecretKey::from_seed(&[99; 32]);
    let thief = TestIdentity { root: SecretKey::from_seed(&[21; 32]), device: SecretKey::from_seed(&[99; 32]) };
    let r4 = release(&x, T0 + 10, 4, &peer, 70_000);
    let retract = x.sign(T0 + 11, EntryBody::Retract(Retract { entry: id_of(&first[1]) }));
    let device2 = x.sign(T0 + 12, EntryBody::Device(Device { key: stolen.public(), label: None }));
    let thief_rel = release(&thief, T0 + 13, 5, &peer, 1_000);
    let revoke = x.sign(T0 + 14, EntryBody::Revoke(Revoke { key: stolen.public(), keep: None, keep_blob: None }));
    for e in [&r4, &retract, &device2, &thief_rel, &revoke] {
        add(&peer, e);
    }
    let (plan, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!((plan.control.clone(), plan.all.clone()), (vec![x.key()], vec![me.key()]));
    assert_eq!((r.wanted, r.stored), (3, 3), "the retract, the device entry and the revoke: {r:?}");
    assert!(held(&retract) && held(&device2) && held(&revoke));
    assert!(!held(&r4) && !held(&thief_rel));
    assert_eq!(mine.state(&id_of(&r4)).unwrap(), EntryState::Unknown, "not recorded: fetched once it fits");

    // The next round fetches nothing.
    let (_, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!((r.wanted, r.stored, r.gets), (0, 0, 0), "{r:?}");

    // Past twice the limit (210 KB of 100 KB): only device and revoke entries.
    mine.set_limit(&x.key(), Some(100_000)).unwrap();
    assert_eq!(use_of(x.key()).scope(), SyncScope::Keys);
    let device3 =
        x.sign(T0 + 20, EntryBody::Device(Device { key: SecretKey::from_seed(&[98; 32]).public(), label: None }));
    let retract2 = x.sign(T0 + 21, EntryBody::Retract(Retract { entry: id_of(&first[2]) }));
    add(&peer, &device3);
    add(&peer, &retract2);
    let (plan, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!(plan.keys, vec![x.key()]);
    assert_eq!((r.wanted, r.stored), (1, 1), "{r:?}");
    assert!(held(&device3) && !held(&retract2));

    // Raised (doubled from 150 KB, twice): under the quota again, the full sync resumes without a restart.
    mine.set_limit(&x.key(), Some(600_000)).unwrap();
    let u = use_of(x.key());
    assert_eq!((u.level(), u.scope()), (QuotaLevel::Ok, SyncScope::All), "{u:?}");
    let (plan, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!(plan.all, vec![me.key(), x.key()]);
    assert_eq!((r.wanted, r.stored), (2, 2), "the release and the retract: {r:?}");
    assert!(held(&r4) && held(&retract2));
    // The release signed by the stolen device is revoked on the peer, so it never reaches the follower.
    assert_eq!(mine.state(&id_of(&thief_rel)).unwrap(), EntryState::Unknown);
    let (_, r) = round(&rt, &quota, &mine, &peer);
    assert_eq!((r.wanted, r.gets), (0, 0));
}
