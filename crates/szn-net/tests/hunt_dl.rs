//! Bug hunt (net, downloads): findings of the `dl` reviewer on local nodes. Each test is ignored with its finding's ID
//! and fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code, unused_imports, unused_macros)]

#[path = "harness/common.rs"]
mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use szn_model::{BlobStore, ContentId, OutboardStore};
use szn_net::{DownloadId, DownloadState, outboard};

async fn finish(n: &TestNode, id: DownloadId, within: Duration) -> DownloadState {
    tokio::time::timeout(within, n.node.wait_download(id)).await.expect("the download ends in time").unwrap()
}

/// NET-5: one peer that answers an `Outboard` request with the right outboard under a wrong size fails the whole
/// download ("the record is wrong"), although an honest seeder of everything is there. The size is one byte short of
/// the record's: the same number of 16 KiB blocks, so the outboard checks out against the root.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "hunt: NET-5"]
async fn forged_outboard_size_does_not_fail_the_download() {
    init_log();
    let net = Net::Tcp4;
    let r = Release::standard(41);
    let liar = TestNode::start(net, "dl1-liar").await;
    let good = TestNode::start(net, "dl1-good").await;
    let d = TestNode::start(net, "dl1-d").await;
    r.seed(&good);
    // The honest seeder answers `Have` late, so the liar is asked for the large blob's outboard.
    good.lib.holding_delay_ms.store(400, Ordering::Relaxed);
    liar.blobs.put(&r.large).unwrap();
    let (root, ob) = outboard::create(&r.large);
    liar.lib.put_outboard(&ContentId(root), r.large.len() as u64 - 1, &ob).unwrap();
    let id = d.node.download(r.spec(vec![liar.as_peer(), good.as_peer()])).await.unwrap();
    let st = finish(&d, id, Duration::from_secs(120)).await;
    let liar_dropped = d.node.download_stats(id).and_then(|s| s.peers.get(&liar.id()).and_then(|p| p.dropped.clone()));
    for n in [liar, good, d] {
        n.stop().await;
    }
    assert_eq!(st, DownloadState::Complete, "the liar was dropped for: {liar_dropped:?}");
}
