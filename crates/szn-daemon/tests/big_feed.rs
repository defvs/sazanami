//! A big feed syncs from nothing through the daemon's quota store and the real `/szn/feed/1` code, in process: 25,000
//! releases of one followed author over 17 days (one in ten with a log), with the session limits of SPEC §9 (rounds,
//! time, `Get` batches, response size) in force. A second round has nothing to do. It takes minutes, so it runs only
//! when asked (`--ignored`).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::sync::Arc;
use std::time::Instant;

use libp2p::PeerId;
use szn_daemon::net::quota::QuotaEntries;
use szn_model::conformance::{T0, TestIdentity, test_release};
use szn_model::store::EntryStore;
use szn_model::{BlobStore, EntryBody, FileRole, PcmId, SignedEntry};
use szn_net::feed::{self, FeedSessions, SyncReport};
use szn_net::wire::FeedRequest;
use szn_store::Store;

const N: u64 = 25_000;

fn store_in(dir: &std::path::Path, name: &str) -> Arc<Store> {
    Arc::new(Store::open_with_clock(&dir.join(name), Box::new(|| T0 + 3_600_000)).unwrap())
}

/// One sync round of the follower with `peer`, as the daemon runs it; the reports of its sessions, summed.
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
        sum.rounds += r.rounds;
        sum.need += r.need;
        sum.wanted += r.wanted;
        sum.stored += r.stored;
        sum.gets += r.gets;
        sum.blobs += r.blobs;
        sum.missing += r.missing;
        sum.cut = sum.cut.or(r.cut);
    }
    sum
}

#[test]
#[ignore = "about 5 minutes in a debug build: cargo test -p szn-daemon --test big_feed -- --ignored --nocapture"]
fn big_feed_from_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let a = TestIdentity::new(90);
    let peer = store_in(dir.path(), "peer.sqlite");
    let started = Instant::now();
    let mut list: Vec<SignedEntry> = vec![a.device_entry(T0 - N * 60_000 - 1)];
    let mut logs = 0;
    for i in 0..N {
        let mut pcm = [0u8; 32];
        pcm[..8].copy_from_slice(&(i + 1).to_le_bytes());
        let files = if i % 10 == 0 {
            let mut log = format!("Exact Audio Copy log {i}\n").into_bytes();
            log.resize(4_000, b'.');
            logs += 1;
            vec![(FileRole::Log, peer.put(&log).unwrap(), log.len() as u64)]
        } else {
            Vec::new()
        };
        let r = test_release(&format!("Release {i}"), &[PcmId(pcm)], None, &files);
        // One a minute up to now, so that no day is over the per-day limit (20,000).
        list.push(a.sign(T0 - (N - i) * 60_000, EntryBody::Release(Box::new(r))));
    }
    for chunk in list.chunks(5_000) {
        peer.insert_all(chunk).unwrap();
    }
    assert_eq!(peer.sync_items(&[a.key()]).unwrap().len() as u64, N + 1);
    println!("big feed: {} entries and {logs} logs made in {:?}", N + 1, started.elapsed());

    let me = TestIdentity::new(91);
    let mine = store_in(dir.path(), "follower.sqlite");
    mine.insert(&me.device_entry(T0)).unwrap();
    mine.set_identity(&me.key()).unwrap();
    mine.follow(&a.key()).unwrap();
    let quota = Arc::new(QuotaEntries::new(mine.clone()));
    let started = Instant::now();
    let r = round(&rt, &quota, &mine, &peer);
    let took = started.elapsed();
    println!(
        "big feed: synced from nothing in {took:?}: {} reconcile rounds, {} Get requests, {} entries stored, {} blobs",
        r.rounds, r.gets, r.stored, r.blobs
    );
    assert_eq!((r.wanted as u64, r.stored as u64, r.missing, r.cut), (N + 1, N + 1, 0, None), "{r:?}");
    assert_eq!(r.blobs, logs);
    assert_eq!(mine.sync_items(&[a.key()]).unwrap().len() as u64, N + 1);
    let again = round(&rt, &quota, &mine, &peer);
    assert_eq!((again.need, again.wanted, again.gets), (0, 0, 0), "{again:?}");
}
