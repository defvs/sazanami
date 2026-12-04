//! SPEC §9 limits on the wire: requests over 1 MiB, and the 8 inbound requests per peer.

use std::sync::atomic::Ordering;
use std::time::Duration;

use szn_net::wire::{AudioRequest, BlobRequest, Fixed, H32, HaveRequest, HaveResponse, RecsRequest};
use szn_net::{Request, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(request_over_1_mib, big_request_scenario);
over_all_nets!(ninth_inbound_busy, inbound_busy_scenario);

fn ids(n: u32) -> Vec<H32> {
    (0..n).map(|i| Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes())).collect()
}

/// A request over 1 MiB is refused (the stream is reset when the limit is passed); one just under is answered.
async fn big_request_scenario(net: Net) {
    let s = TestNode::start(net, "big-s").await;
    let c = TestNode::start(net, "big-c").await;
    c.connect(&s).await;
    // 40,000 IDs: about 1.36 MB.
    let big = Request::Have(HaveRequest::Have { version: None, pcm_ids: ids(40_000), blobs: None });
    assert!(szn_net::wire::encode(&big_inner(&big)).len() > (1 << 20));
    let err = c.node.request(s.id(), big).await;
    assert!(err.is_err(), "{err:?}");
    until("the responder counts the refused request", Duration::from_secs(10), || async {
        s.node.serve_stats().refused_requests.load(Ordering::Relaxed) == 1
    })
    .await;
    // 10,000 tracks and 10,000 blobs, each list at its cap (SPEC §9): about 0.68 MB, under the limit.
    let ok = Request::Have(HaveRequest::Have { version: None, pcm_ids: ids(10_000), blobs: Some(ids(10_000)) });
    assert!(szn_net::wire::encode(&big_inner(&ok)).len() < (1 << 20));
    match c.node.request(s.id(), ok).await.unwrap() {
        Response::Have(HaveResponse::Have { tracks, blobs, .. }) => {
            assert_eq!((tracks.len(), blobs.len()), (10_000, 10_000))
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(s.node.serve_stats().refused_requests.load(Ordering::Relaxed), 1);
    s.stop().await;
    c.stop().await;
}

fn big_inner(r: &Request) -> HaveRequest {
    match r {
        Request::Have(h) => h.clone(),
        _ => unreachable!(),
    }
}

/// Nine requests at once from one peer, all slow to answer (4 audio, 4 blob, 1 recs: the sender's queue allows 4
/// per protocol): eight are served, the ninth gets `busy`.
async fn inbound_busy_scenario(net: Net) {
    let s = TestNode::start(net, "busy-s").await;
    let c = TestNode::start(net, "busy-c").await;
    let r = Release::new(18, &[600_000], 2 << 20);
    r.seed(&s);
    s.lib.piece_delay_ms.store(1_500, Ordering::Relaxed);
    s.blobs.delay_ms.store(1_500, Ordering::Relaxed);
    s.entries.delay_ms.store(1_500, Ordering::Relaxed);
    c.connect(&s).await;
    let pcm = Fixed(r.tracks[0].shape.pcm_id.0);
    let small = Fixed(*blake3::hash(&r.small).as_bytes());
    let mut reqs = Vec::new();
    for k in 0..4 {
        reqs.push(Request::Audio(AudioRequest::PieceAudio { pcm_id: pcm, k: k % 3 }));
        reqs.push(Request::Blob(BlobRequest::Get { hash: small }));
    }
    reqs.push(Request::Recs(RecsRequest::Find {
        pcm_ids: Some(vec![pcm]),
        toc_ids: None,
        authors_first: None,
        cursor: None,
    }));
    let answers = futures::future::join_all(reqs.into_iter().map(|q| c.node.request(s.id(), q))).await;
    let busy = answers.iter().filter(|a| a.as_ref().unwrap().is_busy()).count();
    assert_eq!(busy, 1, "{answers:?}");
    assert_eq!(s.node.serve_stats().busy_inbound.load(Ordering::Relaxed), 1);
    // Afterwards a request is served again.
    s.lib.piece_delay_ms.store(0, Ordering::Relaxed);
    let again = c.node.request(s.id(), Request::Audio(AudioRequest::PieceAudio { pcm_id: pcm, k: 0 })).await.unwrap();
    assert!(!again.is_busy());
    s.stop().await;
    c.stop().await;
}
