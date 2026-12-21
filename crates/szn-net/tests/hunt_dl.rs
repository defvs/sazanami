//! Bug hunt (net, downloads): findings of the `dl` reviewer on local nodes. Each test is ignored with its finding's ID
//! and fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code, unused_imports, unused_macros)]

#[path = "harness/common.rs"]
mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use futures::StreamExt;
use libp2p::request_response as rr;
use libp2p::swarm::SwarmEvent;
use libp2p::{Multiaddr, PeerId, noise, tcp, yamux};
use szn_model::mem::{MemAnnounceSource, MemBlobStore, MemEntryStore};
use szn_model::{BlobStore, ContentId, OutboardStore, PcmId, PieceAudio, PieceSource, TrackHolding};
use szn_net::wire::{self, Bytes, Codec, HaveRequest, HaveResponse, WireHolding, WirePeer};
use szn_net::{DownloadId, DownloadState, Node, Stores, outboard};

async fn finish(n: &TestNode, id: DownloadId, within: Duration) -> DownloadState {
    tokio::time::timeout(within, n.node.wait_download(id)).await.expect("the download ends in time").unwrap()
}

/// NET-5: one peer that answers an `Outboard` request with the right outboard under a wrong size fails the whole
/// download ("the record is wrong"), although an honest seeder of everything is there. The size is one byte short of
/// the record's: the same number of 16 KiB blocks, so the outboard checks out against the root.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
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

/// NET-5: a record whose format is wrong (24-bit where the track is 16-bit) gives the true size, which every honest
/// peer serves, no track of the record's format. Before the fix each such peer was dropped at once and the download
/// waited for peers for ever instead of failing, although the last piece under the true size shows the record wrong.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_record_format_fails_the_download() {
    init_log();
    let net = Net::Tcp4;
    // 600,001 CD frames: 2,400,004 bytes of samples, no whole number of 24-bit stereo frames.
    let r = Release::new(46, &[600_001], 1 << 20);
    let a = TestNode::start(net, "dl6-a").await;
    let b = TestNode::start(net, "dl6-b").await;
    let d = TestNode::start(net, "dl6-d").await;
    r.seed(&a);
    r.seed(&b);
    let mut spec = r.spec(vec![a.as_peer(), b.as_peer()]);
    spec.tracks[0].shape.format.bits = 24;
    spec.tracks[0].shape.frames = 400_000;
    let id = d.node.download(spec).await.unwrap();
    let st = tokio::time::timeout(Duration::from_secs(60), d.node.wait_download(id)).await;
    let dropped: Vec<String> =
        d.node.download_stats(id).map_or(Vec::new(), |s| s.peers.values().filter_map(|p| p.dropped.clone()).collect());
    eprintln!("NET-5 (wrong format): the download {st:?}; peers dropped for {dropped:?}");
    let _ = d.node.cancel(id).await;
    for n in [a, b, d] {
        n.stop().await;
    }
    let st = st.expect("the download ends").unwrap();
    assert!(matches!(&st, DownloadState::Failed(e) if e.starts_with("the record is wrong")), "{st:?}");
}

/// A library whose reads fail.
struct Unreadable;

impl PieceSource for Unreadable {
    fn holding(&self, _: &PcmId) -> szn_model::Result<Option<TrackHolding>> {
        Err(szn_model::Error::Invalid("the library cannot be read".into()))
    }
    fn piece_audio(&self, _: &PcmId, _: u32) -> szn_model::Result<Option<PieceAudio>> {
        Ok(None)
    }
}

/// NET-20: a download whose scheduler cannot start (here the library cannot be read) fails, and its row in the download
/// store says so. Before the fix the row stayed `running`, and the next start resumed it with no job.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_that_cannot_start_is_failed_in_the_store() {
    init_log();
    let tmp = tempdir("dl5-d");
    let mut cfg = TestNode::builder(Net::Tcp4, "dl5-d").cfg;
    cfg.data_dir = tmp.path().to_path_buf();
    let lib = Arc::new(FakeLibrary::default());
    let stores = Stores {
        entries: Arc::new(MemEntryStore::new(standin_meta)),
        blobs: Arc::new(MemBlobStore::default()),
        outboards: lib,
        library: Arc::new(Unreadable),
        decoder: Arc::new(FakeDecoder),
        announces: Arc::new(MemAnnounceSource::default()),
    };
    let node = Node::start(cfg, stores).await.unwrap();
    let r = Release::standard(43);
    let id = node.download(r.spec(Vec::new())).await.unwrap();
    let st = tokio::time::timeout(Duration::from_secs(30), node.wait_download(id)).await.unwrap().unwrap();
    let row = node.downloads().await.unwrap().into_iter().find(|i| i.id == id).map(|i| i.state);
    eprintln!("NET-20: the job ended {st:?}; the download store says {row:?}");
    node.shutdown().await;
    assert!(matches!(st, DownloadState::Failed(_)), "{st:?}");
    assert_eq!(row, Some(st), "the download store says what the job said");
}

/// A peer that answers every `Have` with "nothing held" and the peers `peers` makes; returns its peer ID and address.
async fn have_liar(peers: Arc<dyn Fn() -> Vec<WirePeer> + Send + Sync>) -> (PeerId, Multiaddr) {
    let mut sw = libp2p::SwarmBuilder::with_new_identity()
        .with_tokio()
        .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
        .unwrap()
        .with_behaviour(|_| {
            rr::Behaviour::with_codec(
                Codec::<HaveRequest, HaveResponse>::for_protocol(&wire::HAVE),
                [(wire::HAVE, rr::ProtocolSupport::Inbound)],
                rr::Config::default(),
            )
        })
        .unwrap()
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(120)))
        .build();
    sw.listen_on("/ip4/127.0.0.1/tcp/0".parse().unwrap()).unwrap();
    let addr = loop {
        if let SwarmEvent::NewListenAddr { address, .. } = sw.select_next_some().await {
            break address;
        }
    };
    let id = *sw.local_peer_id();
    tokio::spawn(async move {
        loop {
            if let SwarmEvent::Behaviour(rr::Event::Message {
                message: rr::Message::Request { request: HaveRequest::Have { pcm_ids, blobs, .. }, channel, .. },
                ..
            }) = sw.select_next_some().await
            {
                let resp = HaveResponse::Have {
                    tracks: vec![WireHolding::None; pcm_ids.len()],
                    blobs: vec![false; blobs.map_or(0, |b| b.len())],
                    peers: peers(),
                };
                let _ = sw.behaviour_mut().send_response(channel, resp);
            }
        }
    });
    (id, addr)
}

/// NET-11: a download takes at most 200 peers from `Have` answers (SPEC §9), those it dropped included. A peer that
/// answers every `Have` with 30 new made-up peers at an address where nothing listens: each is dropped after three
/// failed tries, and before the fix its place went to the next made-up peer, so the download's peers, its stats and
/// the address book grew for as long as the download ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn have_peers_stay_within_200_per_download() {
    init_log();
    let r = Release::new(72, &[600_000], 2 << 20);
    // A port where nothing listens: every try fails at once.
    let dead: Multiaddr = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("/ip4/127.0.0.1/tcp/{}", l.local_addr().unwrap().port()).parse().unwrap()
    };
    let made_up = Arc::new(Mutex::new(Vec::<PeerId>::new()));
    let list = {
        let (made_up, dead) = (made_up.clone(), dead.clone());
        move || {
            let ids: Vec<PeerId> = (0..30).map(|_| PeerId::random()).collect();
            made_up.lock().unwrap().extend(&ids);
            ids.iter().map(|p| WirePeer { id: Bytes(p.to_bytes()), addrs: vec![Bytes(dead.to_vec())] }).collect()
        }
    };
    let (lid, laddr) = have_liar(Arc::new(list)).await;
    let d = TestNode::start(Net::Tcp4, "dl3-d").await;
    let id = d.node.download(r.spec(vec![(lid, vec![laddr])])).await.unwrap();
    let dropped = || d.node.download_stats(id).unwrap().peers.values().filter(|s| s.dropped.is_some()).count();
    until("ten made-up peers dropped", Duration::from_secs(90), || async { dropped() >= 10 }).await;
    // A few more answers (one every 500 ms).
    tokio::time::sleep(Duration::from_secs(3)).await;
    let taken = made_up.lock().unwrap().iter().filter(|p| !d.node.addresses_of(p).is_empty()).count();
    let in_stats = d.node.download_stats(id).unwrap().peers.len();
    eprintln!(
        "NET-11: made-up peers listed {}, taken {taken}, dropped {}, peers in the download's stats {in_stats}",
        made_up.lock().unwrap().len(),
        dropped()
    );
    d.node.cancel(id).await.unwrap();
    d.stop().await;
    assert!(taken <= 200, "at most 200 peers from `Have` answers per download: {taken}");
}
