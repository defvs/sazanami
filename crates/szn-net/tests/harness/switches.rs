//! The switches a phone flips while its node runs (`Node::set_switches`): a node not serving answers `busy` and sends
//! nothing until it serves again; a download held asks nothing of its peers, says why, and goes on when let go.

use std::sync::atomic::Ordering;
use std::time::Duration;

use szn_net::{DownloadId, DownloadState, SwitchState, Waiting};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(serving_off, serving_scenario);
over_all_nets!(downloads_held, held_scenario);

async fn finish(n: &TestNode, id: DownloadId) -> DownloadState {
    tokio::time::timeout(Duration::from_secs(120), n.node.wait_download(id)).await.expect("ends in time").unwrap()
}

/// The seeder stops serving: the downloader is told `busy`; it serves again: the download finishes.
async fn serving_scenario(net: Net) {
    let r = Release::standard(40);
    let s = TestNode::start(net, "sw-s").await;
    let d = TestNode::start(net, "sw-d").await;
    r.seed(&s);
    let off = SwitchState { serving: false, ..Default::default() };
    s.node.set_switches(off);
    assert_eq!(s.node.switches(), off);
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    until("busy answers", Duration::from_secs(30), || async {
        d.node.download_stats(id).unwrap().peers.get(&s.id()).is_some_and(|p| p.busy >= 2)
    })
    .await;
    assert_eq!(s.node.serve_stats().pieces_served.load(Ordering::Relaxed), 0);
    assert!(s.lib.asked.lock().unwrap().is_empty(), "the seeder read nothing");
    s.node.set_switches(SwitchState::default());
    assert_eq!(finish(&d, id).await, DownloadState::Complete);
    r.check_complete(&d);
    s.stop().await;
    d.stop().await;
}

/// The downloader's downloads are held: it asks nothing and waits `metered`; let go, it finishes.
async fn held_scenario(net: Net) {
    let r = Release::standard(41);
    let s = TestNode::start(net, "held-s").await;
    let d = TestNode::start(net, "held-d").await;
    r.seed(&s);
    d.node.set_switches(SwitchState { hold_downloads: true, ..Default::default() });
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    until("waiting metered", Duration::from_secs(10), || async {
        d.node.download_stats(id).unwrap().waiting == Some(Waiting::Metered)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(s.lib.asked.lock().unwrap().is_empty(), "nothing asked while held");
    assert_eq!(d.node.downloads().await.unwrap().iter().find(|i| i.id == id).unwrap().pieces_done, 0);
    d.node.set_switches(SwitchState::default());
    assert_eq!(finish(&d, id).await, DownloadState::Complete);
    r.check_complete(&d);
    assert_eq!(d.node.download_stats(id).unwrap().waiting, None);
    s.stop().await;
    d.stop().await;
}
