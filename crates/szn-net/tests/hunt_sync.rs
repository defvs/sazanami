//! Bug hunt, sync part (`SY-*`): feed sync and announces. Each test asserts the correct behaviour and is ignored
//! while the bug is open.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

#[path = "harness/common.rs"]
#[allow(dead_code)]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use libp2p::PeerId;
use szn_model::mem::{MemBlobStore, MemEntryStore};
use szn_model::{Announce, BlobStore, EntryStore, FeedClass, PublicKey};
use szn_net::feed::{self, FeedSessions, SyncError};
use szn_net::wire::FeedRequest;

use common::*;

/// NET-1: a session that fails on its second `Get` has stored the first answer's 1,000 entries, but the caller gets
/// only the error: what was stored is lost from the report (and from `/api/sync`, the daemon's `stored` count and
/// its `announce_now`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sy1_report_lost_on_get_error() {
    let author = [5u8; 32];
    let server = Arc::new(MemEntryStore::new(standin_meta));
    let server_blobs = Arc::new(MemBlobStore::default());
    for i in 0..2_500u64 {
        server.insert(&standin(author, 1_000 + i, false, i, &[])).unwrap();
    }
    let mine = Arc::new(MemEntryStore::new(standin_meta));
    let entries: Arc<dyn EntryStore> = mine.clone();
    let blobs: Arc<dyn BlobStore> = Arc::new(MemBlobStore::default());
    let sessions = Arc::new(FeedSessions::default());
    let gets = Arc::new(AtomicU64::new(0));
    let peer = PeerId::random();
    let r = feed::sync(entries, blobs, vec![PublicKey(author)], 1, |req| {
        let (sessions, server, server_blobs, gets) =
            (sessions.clone(), server.clone(), server_blobs.clone(), gets.clone());
        async move {
            match req {
                FeedRequest::Reconcile { session, authors, msg, .. } => {
                    Ok(sessions.reconcile(&*server, peer, session, &authors, &msg.0, Instant::now()))
                }
                FeedRequest::Get { ids } => {
                    if gets.fetch_add(1, Ordering::SeqCst) == 1 {
                        return Err("connection reset".to_string());
                    }
                    Ok(feed::get(&*server, &*server_blobs, &ids))
                }
            }
        }
    })
    .await;
    let held = mine.len();
    eprintln!("NET-1: {r:?}; the initiator holds {held}");
    assert_eq!(held, 1_000, "the first answer was stored");
    assert!(matches!(&r, Err(f) if matches!(f.error, SyncError::Request(_))), "the error reaches the caller: {r:?}");
    let reported = r.as_ref().map_or_else(|f| f.report.stored, |r| r.stored);
    assert_eq!(reported, held, "what the session stored before the error reaches the caller: {r:?}");
}

/// NET-9: the announcer saves a key as provided when it queues the provide, not when the provide is made. A node
/// stopped while provides are queued (a shutdown, a phone killing the app) does not provide those keys after it
/// starts again: they wait 22 hours, and the status shows them provided meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "hunt: NET-9"]
async fn sy3_queued_provides_lost_on_restart() {
    const N: usize = 1_500;
    let k = TestNode::builder(Net::Tcp4, "sy3-k").kad_server().start().await;
    let announces: Vec<Announce> = (0..N)
        .map(|i| {
            let mut a = [0u8; 32];
            a[..8].copy_from_slice(&(i as u64 + 1).to_le_bytes());
            Announce::Feed { author: PublicKey(a), class: FeedClass::Other }
        })
        .collect();
    let dir = tempdir("sy3-p");
    // 24,000 an hour: a burst of 2,000, so one step queues every key.
    let start = || async {
        let p = TestNode::builder(Net::Tcp4, "sy3-p").kad_client().per_hour(24_000).dir(dir.path()).start().await;
        *p.announces.announces.lock().unwrap() = announces.clone();
        p.connect(&k).await;
        p
    };
    let held = |id: PeerId| {
        let k = &k;
        async move { k.node.with_record_store(move |s| s.keys_of_peer(&id)).await.unwrap() as usize }
    };

    let p = start().await;
    let id = p.id();
    until("the first announce step", Duration::from_secs(60), || async {
        p.node.announce_status().is_some_and(|s| !s.last_step.is_empty())
    })
    .await;
    let st = p.node.announce_status().unwrap();
    eprintln!("NET-9: step of {} keys, {} in flight; stopping", st.last_step.len(), st.in_flight);
    p.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = held(id).await;
    eprintln!("NET-9: K holds {before} of {N} records of P after the stop");
    assert!(before < N, "every provide was made before the stop: the test needs more keys");

    let p = start().await;
    assert_eq!(p.id(), id);
    let t0 = Instant::now();
    let mut now = held(id).await;
    while now < N && t0.elapsed() < Duration::from_secs(60) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        now = held(id).await;
    }
    let st = p.node.announce_status();
    eprintln!(
        "NET-9: after the restart K holds {now} of {N}; status: {} shown provided, {} in flight",
        st.as_ref().map_or(0, |s| s.provided.len()),
        st.as_ref().map_or(0, |s| s.in_flight)
    );
    assert_eq!(now, N, "the keys queued at the stop are provided after the restart");
    p.stop().await;
    k.stop().await;
}
