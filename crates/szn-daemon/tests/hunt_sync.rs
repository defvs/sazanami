//! Bug hunt, sync part (`SY-*`): feed quotas at sync time, in process with the real quota store and feed code.
//! Each test asserts the correct behaviour and is ignored while the bug is open.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::sync::Arc;
use std::time::Instant;

use libp2p::PeerId;
use szn_daemon::net::quota::QuotaEntries;
use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
use szn_model::store::{EntryState, EntryStore};
use szn_model::{BlobStore, EntryBody, FileRole, PcmId, SignedEntry};
use szn_net::feed::{self, FeedSessions, SyncReport};
use szn_net::wire::FeedRequest;
use szn_store::Store;

const DAY: u64 = 86_400_000;

fn store_in(dir: &std::path::Path, name: &str) -> Arc<Store> {
    Arc::new(Store::open_with_clock(&dir.join(name), Box::new(|| T0 + 3_600_000)).unwrap())
}

/// A release with a log of `log_bytes` bytes, whose blob `peer` holds.
fn release(by: &TestIdentity, ts: u64, n: u8, peer: &Store, log_bytes: usize) -> SignedEntry {
    let log = vec![n; log_bytes];
    let hash = peer.put(&log).unwrap();
    let r = test_release(&format!("Release {n}"), &[PcmId([n; 32])], None, &[(FileRole::Log, hash, log_bytes as u64)]);
    by.sign(ts, EntryBody::Release(Box::new(r)))
}

fn add(store: &Store, e: &SignedEntry) {
    store.insert(e).unwrap();
    assert_eq!(store.state(&id_of(e)).unwrap(), EntryState::Held);
}

/// One sync round of the follower with `peer`, as the daemon runs it: the plan from the quotas, then a session per
/// part of it.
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
        sum.blobs += r.blobs;
        sum.gets += r.gets;
    }
    quota.refresh().unwrap();
    sum
}

/// A follower of `x` with its own identity.
fn follower(dir: &std::path::Path, n: u8, x: &TestIdentity) -> (Arc<Store>, Arc<QuotaEntries>) {
    let mine = store_in(dir, "follower.sqlite");
    let me = TestIdentity::new(n);
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    mine.follow(&x.key()).unwrap();
    let quota = Arc::new(QuotaEntries::new(mine.clone()));
    (mine, quota)
}

/// NET-2: the small-blob limit is looked at only between rounds; inside a round only entries are counted. With a
/// limit of 150,000 bytes (30 entries, 3 a day), one round stores ten releases with 70 KB logs: 700 KB, 4.7 times
/// the limit, and the node keeps it (over a quota it keeps what it holds).
#[test]
#[ignore = "hunt: NET-2"]
fn sy2_small_blob_limit_in_one_round() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let x = TestIdentity::new(31);
    let (mine, quota) = follower(dir.path(), 30, &x);
    let peer = store_in(dir.path(), "peer.sqlite");
    add(&peer, &x.device_entry(T0 - 40 * DAY));
    for n in 1..=10u8 {
        add(&peer, &release(&x, T0 - n as u64 * DAY, n, &peer, 70_000));
    }
    mine.set_limit(&x.key(), Some(150_000)).unwrap();
    let r = round(&rt, &quota, &mine, &peer);
    let u = mine.quota_use(&x.key()).unwrap().unwrap();
    eprintln!("NET-2: {r:?}; use {} entries, {} blob bytes, level {:?}", u.entries, u.blob_bytes, u.level());
    assert!(
        u.blob_bytes <= 150_000 + 70_000,
        "one round stays within the small-blob limit (plus the entry that crosses it): {} bytes held",
        u.blob_bytes
    );
}

/// NET-16: the per-day room of a round starts from zero, whatever the author already holds on that day. With 6 a
/// day (a limit of 250,001 bytes) and 5 held on day D, one round takes 6 more of day D: 11.
#[test]
#[ignore = "hunt: NET-16"]
fn sy4_per_day_room_ignores_held() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let x = TestIdentity::new(41);
    let (mine, quota) = follower(dir.path(), 40, &x);
    let peer = store_in(dir.path(), "peer.sqlite");
    let device = x.device_entry(T0 - 40 * DAY);
    add(&peer, &device);
    add(&mine, &device);
    // Day D is T0's UTC day; the stores' clock is T0 + 1 h.
    for n in 1..=5u8 {
        let e = release(&x, T0 - 3_600_000 + n as u64, n, &peer, 1_000);
        add(&peer, &e);
        add(&mine, &e);
    }
    for n in 6..=11u8 {
        add(&peer, &release(&x, T0 - 3_000_000 + n as u64, n, &peer, 1_000));
    }
    mine.set_limit(&x.key(), Some(250_001)).unwrap();
    let u = mine.quota_use(&x.key()).unwrap().unwrap();
    assert_eq!((u.busiest_day, u.quota.unwrap().per_day), (5, 6), "{u:?}");
    let r = round(&rt, &quota, &mine, &peer);
    let u = mine.quota_use(&x.key()).unwrap().unwrap();
    eprintln!("NET-16: {r:?}; busiest day {} of {}", u.busiest_day, u.quota.unwrap().per_day);
    assert!(u.busiest_day <= 6, "one round keeps the day within 6 entries: {} held on day D", u.busiest_day);
}
