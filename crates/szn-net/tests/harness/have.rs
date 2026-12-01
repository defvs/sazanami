//! `/szn/have/1`: holdings with bitmaps and blob flags, and peer exchange (at most 30 other peers, with addresses).

use std::collections::HashSet;
use std::time::Duration;

use libp2p::{Multiaddr, PeerId};
use szn_model::{BlobHash, BlobStore, PieceBitmap};
use szn_net::pieces::piece_count;
use szn_net::wire::{AudioRequest, AudioResponse, Bytes, Fixed, HaveRequest, HaveResponse, WireHolding};
use szn_net::{Request, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(holdings, holdings_scenario);
over_all_nets!(peer_exchange, pex_scenario);

fn blob_id(b: &[u8]) -> Fixed<32> {
    Fixed(*blake3::hash(b).as_bytes())
}

/// A node holding one track whole, one in part (pieces 0 and 2 of 3) and not the third, and the small blob only.
async fn holdings_scenario(net: Net) {
    let s = TestNode::start(net, "have-s").await;
    let c = TestNode::start(net, "have-c").await;
    let r = Release::new(3, &[600_000, 600_000, 600_000], 2 << 20);
    s.lib.add_track(&r.tracks[0], None);
    let mut bm = PieceBitmap::new(piece_count(r.tracks[1].s.len() as u64));
    assert_eq!(bm.pieces, 3);
    bm.set(0);
    bm.set(2);
    s.lib.add_track(&r.tracks[1], Some(bm.clone()));
    s.blobs.put(&r.small).unwrap();
    c.connect(&s).await;
    let pcm_ids: Vec<Fixed<32>> = r.tracks.iter().map(|t| Fixed(t.shape.pcm_id.0)).collect();
    let req = Request::Have(HaveRequest::Have {
        version: Some(Fixed(r.version.0)),
        pcm_ids: pcm_ids.clone(),
        blobs: Some(vec![blob_id(&r.small), blob_id(&r.large)]),
    });
    match c.node.request(s.id(), req).await.unwrap() {
        Response::Have(HaveResponse::Have { tracks, blobs, peers }) => {
            assert_eq!(
                tracks,
                vec![
                    WireHolding::Complete,
                    WireHolding::Partial { pieces: 3, bits: Bytes(bm.bits.clone()) },
                    WireHolding::None
                ]
            );
            assert_eq!(bm.bits, vec![0b101]);
            assert_eq!(blobs, vec![true, false]);
            assert!(peers.is_empty());
        }
        other => panic!("{other:?}"),
    }
    // Without `blobs` and `version`.
    let req = Request::Have(HaveRequest::Have { version: None, pcm_ids, blobs: None });
    match c.node.request(s.id(), req).await.unwrap() {
        Response::Have(HaveResponse::Have { tracks, blobs, peers }) => {
            assert_eq!(tracks.len(), 3);
            assert!(blobs.is_empty() && peers.is_empty());
        }
        other => panic!("{other:?}"),
    }
    // The bitmap of a partial download comes from the download store too: covered by the download scenarios.
    assert_eq!(s.blobs.size(&BlobHash(blob_id(&r.small).0)).unwrap(), Some(r.small.len() as u64));
    s.stop().await;
    c.stop().await;
}

/// 32 peers ask the seeder `Have {version}` and fetch a piece, so the seeder knows them as serving the version. A
/// 33rd peer asking gets exactly 30 of them, each with addresses, never itself or the seeder.
async fn pex_scenario(net: Net) {
    let mut sb = TestNode::builder(net, "pex-s");
    sb.cfg.upload_slots = 64;
    let s = sb.start().await;
    let r = Release::new(4, &[300_000], 1 << 20);
    r.seed(&s);
    let v = Fixed(r.version.0);
    let pcm = Fixed(r.tracks[0].shape.pcm_id.0);
    let names: Vec<String> = (0..32).map(|i| format!("pex-l{i}")).collect();
    let lights = futures::future::join_all(names.iter().map(|n| TestNode::start(net, n))).await;
    futures::future::join_all(lights.iter().map(|l| async {
        l.connect(&s).await;
        let have = Request::Have(HaveRequest::Have { version: Some(v), pcm_ids: vec![pcm], blobs: None });
        assert!(matches!(l.node.request(s.id(), have).await.unwrap(), Response::Have(HaveResponse::Have { .. })));
        loop {
            match l.node.request(s.id(), Request::Audio(AudioRequest::PieceAudio { pcm_id: pcm, k: 0 })).await.unwrap()
            {
                Response::Audio(AudioResponse::PieceAudio { .. }) => break,
                Response::Audio(AudioResponse::Busy) => tokio::time::sleep(Duration::from_millis(100)).await,
                other => panic!("{other:?}"),
            }
        }
    }))
    .await;
    let light_ids: HashSet<PeerId> = lights.iter().map(|l| l.id()).collect();
    let q = TestNode::start(net, "pex-q").await;
    q.connect(&s).await;
    let have = Request::Have(HaveRequest::Have { version: Some(v), pcm_ids: vec![pcm], blobs: None });
    let peers = match q.node.request(s.id(), have).await.unwrap() {
        Response::Have(HaveResponse::Have { tracks, peers, .. }) => {
            assert_eq!(tracks, vec![WireHolding::Complete]);
            peers
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(peers.len(), 30);
    let mut seen = HashSet::new();
    for p in &peers {
        let id = PeerId::from_bytes(&p.id.0).unwrap();
        assert!(light_ids.contains(&id), "only peers known to serve the version");
        assert!(id != q.id() && id != s.id());
        assert!(seen.insert(id));
        assert!(!p.addrs.is_empty());
        for a in &p.addrs {
            let a = Multiaddr::try_from(a.0.clone()).unwrap();
            assert!(
                a.iter()
                    .any(|x| matches!(x, libp2p::multiaddr::Protocol::Ip4(_) | libp2p::multiaddr::Protocol::Ip6(_)))
            );
        }
    }
    // A downloader learns them the same way: the scheduler adds PEX peers (see the partial seeding scenario).
    for l in lights {
        l.stop().await;
    }
    q.stop().await;
    s.stop().await;
}
