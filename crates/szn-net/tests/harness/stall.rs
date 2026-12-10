//! Downloads that stop moving (SPEC §10, `waiting`): a group member that holds the files but does not share the
//! tracks, a peer that stops answering and is dropped, then asked again, and a peer that goes away and comes back.
//! Progress counts what is held, blobs fetched whole included, and never goes past the total.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use libp2p::PeerId;
use szn_model::{BlobStore, OutboardStore};
use szn_net::wire::GroupRequest;
use szn_net::wire::GroupResponse;
use szn_net::{DownloadId, DownloadState, Gate, GroupHandler, GroupMode, Waiting};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(group_member_without_the_tracks, not_held_scenario);
over_all_nets!(dropped_peer_asked_again, dropped_scenario);
over_all_nets!(peer_away_and_back, away_scenario);

/// Admits whoever asks.
struct Open {
    gate: Gate,
}

impl GroupHandler for Open {
    fn handle(&self, peer: PeerId, _req: GroupRequest) -> GroupResponse {
        self.gate.admit(peer);
        GroupResponse::Admitted { fresh: false }
    }
}

fn mode(admit: PeerId) -> GroupMode {
    let gate = Gate::new();
    gate.admit(admit);
    GroupMode { gate: gate.clone(), handler: Arc::new(Open { gate }) }
}

async fn waiting(n: &TestNode, id: DownloadId) -> Option<Waiting> {
    n.node.download_stats(id).and_then(|s| s.waiting)
}

/// Bytes and pieces done of a download, checked against their totals.
async fn progress(n: &TestNode, id: DownloadId) -> (u64, u64) {
    let i = n.node.downloads().await.unwrap().into_iter().find(|i| i.id == id).expect("listed");
    assert!(i.bytes_done <= i.bytes_total, "{} of {} bytes", i.bytes_done, i.bytes_total);
    assert!(i.pieces_done <= i.pieces_total, "{} of {} pieces", i.pieces_done, i.pieces_total);
    (i.bytes_done, i.bytes_total)
}

async fn finish(n: &TestNode, id: DownloadId, within: Duration) -> DownloadState {
    tokio::time::timeout(within, n.node.wait_download(id)).await.expect("the download ends in time").unwrap()
}

/// The owner's case: a group's only other member holds the release's files but its tracks are in no folder shared
/// with the group (`Have` answers `none` for them). The files arrive, all counted, and the download says why it waits;
/// once the member serves the tracks, it finishes by itself.
async fn not_held_scenario(net: Net) {
    let (ka, kb) = (libp2p::identity::Keypair::generate_ed25519(), libp2p::identity::Keypair::generate_ed25519());
    let (ia, ib) = (ka.public().to_peer_id(), kb.public().to_peer_id());
    let mut b = TestNode::builder(net, "nh-a").group(mode(ib));
    b.cfg.keypair = Some(ka);
    let a = b.start().await;
    let mut b = TestNode::builder(net, "nh-b").group(mode(ia));
    b.cfg.keypair = Some(kb);
    let m = b.start().await;
    let r = Release::standard(41);
    // The files only.
    m.blobs.put(&r.small).unwrap();
    m.blobs.put(&r.large).unwrap();
    let (root, ob) = szn_net::outboard::create(&r.large);
    m.lib.put_outboard(&szn_model::ContentId(root), r.large.len() as u64, &ob).unwrap();
    a.connect(&m).await;
    let id = a.node.download(r.spec(vec![m.as_peer()])).await.unwrap();

    until("the download says no member holds the rest", Duration::from_secs(30), || async {
        progress(&a, id).await;
        waiting(&a, id).await == Some(Waiting::NotHeld)
    })
    .await;
    let (done, total) = progress(&a, id).await;
    let files = (r.small.len() + r.large.len()) as u64;
    assert_eq!(done, files, "both files counted, the one fetched whole too ({total} in all)");
    assert!(matches!(a.node.downloads().await.unwrap()[0].state, DownloadState::Running));

    // The member shares the tracks: the download goes on by itself (`Have` is asked again every interval).
    for t in &r.tracks {
        m.lib.add_track(t, None);
    }
    let watch = Arc::new(AtomicBool::new(true));
    let (w, a2) = (watch.clone(), &a);
    let check = async move {
        while w.load(Ordering::Relaxed) {
            progress(a2, id).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let (state, ()) = tokio::join!(
        async {
            let s = finish(&a, id, Duration::from_secs(60)).await;
            watch.store(false, Ordering::Relaxed);
            s
        },
        check
    );
    assert_eq!(state, DownloadState::Complete);
    r.check_complete(&a);
    let (done, total) = progress(&a, id).await;
    assert_eq!(done, total, "a finished download is all done");
    assert_eq!(waiting(&a, id).await, None);
    a.stop().await;
    m.stop().await;
}

/// A peer whose piece requests time out three rounds in a row is dropped; the download says its peers do not answer,
/// asks the peer again after [`NodeConfig::dropped_retry`], and finishes from it.
async fn dropped_scenario(net: Net) {
    let r = Release::new(43, &[900_000, 700_000], 2 << 20);
    let s = TestNode::start(net, "drop-s").await;
    let mut b = TestNode::builder(net, "drop-d");
    b.cfg.audio_timeout = Duration::from_secs(2);
    b.cfg.dropped_retry = Duration::from_secs(3);
    let d = b.start().await;
    r.seed(&s);
    // The files are here already: only track pieces are asked for (data from the peer would start its count over).
    d.blobs.put(&r.small).unwrap();
    d.blobs.put(&r.large).unwrap();
    s.lib.hang.store(true, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    let (done, total) = progress(&d, id).await;
    assert_eq!(done, (r.small.len() + r.large.len()) as u64, "files held before the download are done ({total})");

    until("the seeder dropped", Duration::from_secs(40), || async {
        d.node.download_stats(id).is_some_and(|st| st.peers.get(&s.id()).is_some_and(|p| p.dropped.is_some()))
    })
    .await;
    until("the download says its peers do not answer", Duration::from_secs(5), || async {
        waiting(&d, id).await == Some(Waiting::NotAnswering)
    })
    .await;
    s.lib.hang.store(false, Ordering::Relaxed);
    assert_eq!(finish(&d, id, Duration::from_secs(60)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    let p = &st.peers[&s.id()];
    assert!(p.timeouts >= 3, "{} timeouts", p.timeouts);
    assert!(p.dropped.is_none(), "asked again: {:?}", p.dropped);
    let (done, total) = progress(&d, id).await;
    assert_eq!(done, total);
    d.stop().await;
    s.stop().await;
}

/// The only seeder goes away mid-download: the download says its peers do not answer; the seeder comes back (same
/// key, new address, and it connects) and the download finishes.
async fn away_scenario(net: Net) {
    let r = Release::standard(47);
    let key = libp2p::identity::Keypair::generate_ed25519();
    let mut b = TestNode::builder(net, "away-s");
    b.cfg.keypair = Some(key.clone());
    let s = b.start().await;
    let d = TestNode::start(net, "away-d").await;
    r.seed(&s);
    s.lib.piece_delay_ms.store(150, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    until("a few pieces", Duration::from_secs(30), || async {
        d.node.downloads().await.unwrap().iter().any(|i| i.id == id && i.pieces_done >= 4)
    })
    .await;
    s.stop().await;
    until("the download says its peers do not answer", Duration::from_secs(30), || async {
        progress(&d, id).await;
        waiting(&d, id).await == Some(Waiting::NotAnswering)
    })
    .await;

    let mut b = TestNode::builder(net, "away-s2");
    b.cfg.keypair = Some(key);
    let s = b.start().await;
    r.seed(&s);
    s.connect(&d).await;
    assert_eq!(finish(&d, id, Duration::from_secs(60)).await, DownloadState::Complete);
    r.check_complete(&d);
    let (done, total) = progress(&d, id).await;
    assert_eq!(done, total);
    d.stop().await;
    s.stop().await;
}
