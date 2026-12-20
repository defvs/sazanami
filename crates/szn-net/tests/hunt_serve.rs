//! Bug hunt (net, serving): confirming tests on local nodes. Each is ignored with its finding's ID and asserts the
//! correct behaviour, so it fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code, unused_imports, unused_macros)]

#[path = "harness/common.rs"]
mod common;

use std::time::{Duration, Instant};

use common::*;
use szn_model::{BlobStore, EntryStore, PublicKey};
use szn_net::wire::{AudioRequest, AudioResponse, BlobRequest, BlobResponse, Fixed, HaveRequest, HaveResponse};
use szn_net::{Request, Response};

/// NET-6: the upload rate holds back `/szn/feed/1` answers too (SPEC §9: it applies to `/szn/audio/1`), and without
/// the 30 s `busy` cut-off. A `Get` answer of about 1 MiB from a node limited to 20 KiB/s waits about 50 s before it
/// is sent, past the asker's 30 s timeout: the follower's sync fails at the same `Get` every round and never gets the
/// feed. Meanwhile the wait counts against the rate's backlog, so a 1 KiB blob asked a few seconds later is answered
/// `busy`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upload_rate_does_not_starve_feed_sync() {
    init_log();
    let s = TestNode::builder(Net::Tcp4, "sv2-seeder").upload_rate(20 << 10).start().await;
    let author = [7u8; 32];
    // 1,000 entries of about 1 KiB (30 mentions each): one `Get` batch.
    for i in 0..1_000u64 {
        let mentions: Vec<[u8; 32]> =
            (0..30u64).map(|k| *blake3::hash(&[i.to_le_bytes(), k.to_le_bytes()].concat()).as_bytes()).collect();
        s.entries.insert(&standin(author, 1_000 + i, false, i, &mentions)).unwrap();
    }
    let small = s.blobs.put(&noise(5, 1024)).unwrap();
    let c = TestNode::start(Net::Tcp4, "sv2-follower").await;
    c.connect(&s).await;
    let t0 = Instant::now();
    let rq = c.node.requester();
    let sync = c.node.sync_feed(s.id(), vec![PublicKey(author)]);
    let blob = async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        rq.request(s.id(), Request::Blob(BlobRequest::Get { hash: Fixed(small.0) })).await
    };
    let (r, b) = tokio::join!(sync, blob);
    eprintln!("NET-6: sync of 1,000 entries (~1 MiB) from a node at 20 KiB/s: {r:?} after {:?}", t0.elapsed());
    eprintln!("NET-6: a 1 KiB blob asked 5 s into the sync: {b:?}");
    assert!(
        matches!(b, Ok(Response::Blob(BlobResponse::Blob { .. }))),
        "the blob is answered, not refused for a feed answer's wait: {b:?}"
    );
    let r = r.expect("the follower gets the feed");
    assert_eq!(r.stored, 1_000);
    c.stop().await;
    s.stop().await;
}

/// NET-13: the serve log keeps of a `Have` only the tracks and blobs this node holds. Before the fix it kept every
/// asked ID (up to 10,000 tracks and 10,000 blobs an ask, 8 asks per peer ID, any number of peer IDs) for 10 minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn serve_log_keeps_only_held_ids() {
    init_log();
    let s = TestNode::start(Net::Tcp4, "sv5-seeder").await;
    let r = Release::new(75, &[600_000], 2 << 20);
    r.seed(&s);
    let c = TestNode::start(Net::Tcp4, "sv5-asker").await;
    c.connect(&s).await;
    let pcm = r.tracks[0].shape.pcm_id.0;
    let made_up = |i: u32| Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes());
    let mut pcm_ids = vec![Fixed(pcm)];
    pcm_ids.extend((0..9_999).map(made_up));
    let blobs = (10_000..20_000).map(made_up).collect();
    let rq = c.node.requester();
    let have = HaveRequest::Have { version: Some(Fixed(r.version.0)), pcm_ids, blobs: Some(blobs) };
    let a = rq.request(s.id(), Request::Have(have)).await;
    assert!(matches!(a, Ok(Response::Have(HaveResponse::Have { .. }))), "{a:?}");
    let a = rq.request(s.id(), Request::Audio(AudioRequest::PieceAudio { pcm_id: Fixed(pcm), k: 0 })).await;
    assert!(matches!(a, Ok(Response::Audio(AudioResponse::PieceAudio { .. }))), "{a:?}");
    let ups = s.node.uploads(Duration::from_secs(60));
    let up = ups.iter().find(|u| u.peer == c.id()).expect("an upload to the asker").clone();
    let (tracks, blobs) = (up.tracks.len(), up.blobs.len());
    eprintln!("NET-13: `Have` of 10,000 tracks and 10,000 blobs, one held; log kept {tracks} tracks, {blobs} blobs");
    c.stop().await;
    s.stop().await;
    assert_eq!(up.version, Some(r.version));
    assert_eq!((up.tracks, up.blobs.len()), (vec![pcm], 0), "only what the node holds");
}
