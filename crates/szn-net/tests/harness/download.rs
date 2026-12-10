//! Downloads: from two peers at once, bad pieces and outboards, partial seeding, resume after a kill, cancel, pause
//! and resume, previews, what the seeder logs as served, the free-space check and timeouts.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use libp2p::{Multiaddr, PeerId};
use szn_model::{BlobHash, BlobStore, ContentId};
use szn_net::dstore::DownloadStore;
use szn_net::{DownloadError, DownloadId, DownloadState};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(two_peers, two_peers_scenario);
over_all_nets!(bad_piece, bad_piece_scenario);
over_all_nets!(bad_outboard, bad_outboard_scenario);
over_all_nets!(partial_seeding, partial_seeding_scenario);
over_all_nets!(resume_after_kill, resume_scenario);
over_all_nets!(cancel, cancel_scenario);
over_all_nets!(pause_resume, pause_scenario);
over_all_nets!(preview_in_order, preview_scenario);
over_all_nets!(no_space, no_space_scenario);
over_all_nets!(one_timeout_keeps_peer, timeout_scenario);

async fn finish(n: &TestNode, id: DownloadId, within: Duration) -> DownloadState {
    tokio::time::timeout(within, n.node.wait_download(id)).await.expect("the download ends in time").unwrap()
}

fn report(net: Net, what: &str, n: &TestNode, id: DownloadId, names: &[(&TestNode, &str)]) {
    let st = n.node.download_stats(id).unwrap();
    let took = st.finished.zip(st.started).map(|(f, s)| f - s);
    let mut line = format!("[{}] {what}: {:?}, peak peers {}", net.name(), took, st.peak_peers);
    for (node, name) in names {
        if let Some(p) = st.peers.get(&node.id()) {
            line += &format!(
                "; {name}: {} pieces, {} B, outboard {} B, timeouts {}, busy {}, dropped {:?}",
                p.pieces, p.bytes, p.outboard_bytes, p.timeouts, p.busy, p.dropped
            );
        }
    }
    eprintln!("{line}");
}

/// Two seeders: both send pieces, at the same time.
async fn two_peers_scenario(net: Net) {
    let r = Release::standard(10);
    let s1 = TestNode::start(net, "two-s1").await;
    let s2 = TestNode::start(net, "two-s2").await;
    let d = TestNode::start(net, "two-d").await;
    for s in [&s1, &s2] {
        r.seed(s);
        s.lib.piece_delay_ms.store(20, Ordering::Relaxed);
    }
    let id = d.node.download(r.spec(vec![s1.as_peer(), s2.as_peer()])).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    let (p1, p2) = (&st.peers[&s1.id()], &st.peers[&s2.id()]);
    assert!(p1.pieces >= 3 && p2.pieces >= 3, "{p1:?} {p2:?}");
    assert!(st.peak_peers >= 2);
    assert!(p1.first_piece < p2.last_piece && p2.first_piece < p1.last_piece, "the peers overlap in time");
    assert!(p1.dropped.is_none() && p2.dropped.is_none());
    report(net, "two peers", &d, id, &[(&s1, "s1"), (&s2, "s2")]);
    for n in [s1, s2, d] {
        n.stop().await;
    }
}

/// A peer sending pieces that fail verification is dropped; the download finishes from the other.
async fn bad_piece_scenario(net: Net) {
    let r = Release::standard(11);
    let bad = TestNode::start(net, "badp-bad").await;
    let good = TestNode::start(net, "badp-good").await;
    let d = TestNode::start(net, "badp-d").await;
    r.seed(&bad);
    r.seed(&good);
    bad.lib.bad_piece.store(true, Ordering::Relaxed);
    good.lib.piece_delay_ms.store(30, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![bad.as_peer(), good.as_peer()])).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    let why = st.peers[&bad.id()].dropped.clone().expect("the bad peer is dropped");
    assert!(why.starts_with("piece "), "{why}");
    assert!(st.peers[&good.id()].dropped.is_none());
    // Once dropped, the bad peer is asked nothing more of this download.
    let served_after = bad.lib.served_count();
    assert!(served_after <= 12, "at most the requests in flight when it was dropped: {served_after}");
    report(net, "bad piece", &d, id, &[(&bad, "bad"), (&good, "good")]);
    for n in [bad, good, d] {
        n.stop().await;
    }
}

/// A peer sending outboards that fail verification is dropped; the outboards come from the other peer.
async fn bad_outboard_scenario(net: Net) {
    let r = Release::standard(12);
    let bad = TestNode::start(net, "bado-bad").await;
    let good = TestNode::start(net, "bado-good").await;
    let d = TestNode::start(net, "bado-d").await;
    r.seed(&bad);
    r.seed(&good);
    bad.lib.bad_outboard.store(true, Ordering::Relaxed);
    // The good peer answers Have late, so the bad one is asked for the outboards first.
    good.lib.holding_delay_ms.store(400, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![bad.as_peer(), good.as_peer()])).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    let why = st.peers[&bad.id()].dropped.clone().expect("the bad peer is dropped");
    assert!(why.starts_with("bad outboard"), "{why}");
    report(net, "bad outboard", &d, id, &[(&bad, "bad"), (&good, "good")]);
    for n in [bad, good, d] {
        n.stop().await;
    }
}

/// A seeds slowly to B; C, told only of B, fetches pieces from B while B is still downloading.
async fn partial_seeding_scenario(net: Net) {
    let r = Release::standard(13);
    let a = TestNode::builder(net, "part-a").upload_rate(3 << 20).start().await;
    let b = TestNode::start(net, "part-b").await;
    let c = TestNode::start(net, "part-c").await;
    r.seed(&a);
    let idb = b.node.download(r.spec(vec![a.as_peer()])).await.unwrap();
    until("B holds 3 pieces", Duration::from_secs(60), || async {
        b.node.downloads().await.unwrap().iter().any(|i| i.id == idb && i.pieces_done >= 3)
    })
    .await;
    let idc = c.node.download(r.spec(vec![b.as_peer()])).await.unwrap();
    assert_eq!(finish(&b, idb, Duration::from_secs(120)).await, DownloadState::Complete);
    assert_eq!(finish(&c, idc, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&b);
    r.check_complete(&c);
    let sb = b.node.download_stats(idb).unwrap();
    let sc = c.node.download_stats(idc).unwrap();
    let from_b = &sc.peers[&b.id()];
    assert!(from_b.pieces > 0);
    let b_done = sb.finished.unwrap();
    assert!(from_b.first_piece.unwrap() < b_done, "C got a piece from B before B finished");
    let before = from_b.first_piece.unwrap();
    eprintln!(
        "[{}] partial seeding: C's first piece from B {:?} before B finished; C got {} pieces from B, {} from A",
        net.name(),
        b_done - before,
        from_b.pieces,
        sc.peers.get(&a.id()).map_or(0, |p| p.pieces)
    );
    for n in [a, b, c] {
        n.stop().await;
    }
}

/// The child process of the resume scenario: downloads until killed, printing progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "run by the resume scenario"]
async fn child_downloader() {
    let Ok(cfg) = std::env::var("SZN_A4_CHILD") else { return };
    let parts: Vec<&str> = cfg.split('|').collect();
    let net = Net::from_name(parts[1]);
    let peer: PeerId = parts[2].parse().unwrap();
    let addr: Multiaddr = parts[3].parse().unwrap();
    let r = Release::standard(parts[4].parse().unwrap());
    let n = TestNode::builder(net, "child").dir(std::path::Path::new(parts[0])).start().await;
    let id = n.node.download(r.spec(vec![(peer, vec![addr])])).await.unwrap();
    println!("STARTED {id}");
    loop {
        let done = n.node.downloads().await.unwrap().iter().find(|i| i.id == id).map_or(0, |i| i.pieces_done);
        println!("DONE {done}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A node killed (SIGKILL) mid-download resumes when restarted on the same data dir, and does not fetch the pieces
/// it had verified again.
async fn resume_scenario(net: Net) {
    let seed = 14;
    let r = Release::standard(seed);
    let s = TestNode::start(net, "resume-s").await;
    r.seed(&s);
    s.lib.piece_delay_ms.store(150, Ordering::Relaxed);
    let dir = tempdir(&format!("resume-d-{}", net.name()));
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "download::child_downloader", "--ignored", "--nocapture", "--test-threads", "1"])
        .env("SZN_A4_CHILD", format!("{}|{}|{}|{}|{seed}", dir.path().display(), net.name(), s.id(), s.bare_addr()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let out = child.stdout.take().unwrap();
    let (seen, _out) = tokio::task::spawn_blocking(move || {
        let mut lines = BufReader::new(out).lines();
        for line in lines.by_ref() {
            if let Some(n) = line.unwrap().strip_prefix("DONE ") {
                let n: u64 = n.parse().unwrap();
                // Four verified pieces at least (the count includes the small file once it is held).
                if n >= 5 {
                    return (n, lines);
                }
            }
        }
        panic!("the child ended before verifying 4 pieces");
    })
    .await
    .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();

    // What the killed node had verified.
    let (id, v0) = {
        let ds = DownloadStore::open(dir.path()).unwrap();
        let ids = ds.ids(None).unwrap();
        assert_eq!(ids.len(), 1);
        let info = ds.info(ids[0]).unwrap().unwrap();
        assert_eq!(info.state, DownloadState::Running);
        let mut v0: HashMap<[u8; 32], HashSet<u32>> = HashMap::new();
        for t in &r.tracks {
            v0.insert(t.shape.pcm_id.0, ds.verified(&t.shape.pcm_id.0).unwrap());
        }
        let large = *blake3::hash(&r.large).as_bytes();
        v0.insert(large, ds.verified(&large).unwrap());
        (ids[0], v0)
    };
    let n0: u64 = v0.values().map(|s| s.len() as u64).sum();
    assert!(n0 >= 4 && n0 < r.pieces(), "killed mid-download: {n0} of {} verified", r.pieces());
    tokio::time::sleep(Duration::from_secs(1)).await;
    s.lib.served.lock().unwrap().clear();
    let served0 = s.node.serve_stats().pieces_served.load(Ordering::Relaxed);

    let d = TestNode::builder(net, "resume-d").dir(dir.path()).start().await;
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    assert_eq!(st.resumed_pieces, n0);
    let served = s.lib.served.lock().unwrap().clone();
    for (pcm, k) in &served {
        assert!(!v0[&pcm.0].contains(k), "piece {k} of a track was verified before the kill and fetched again");
    }
    let fetched = s.node.serve_stats().pieces_served.load(Ordering::Relaxed) - served0;
    assert_eq!(fetched, r.pieces() - n0, "every other piece fetched exactly once");
    eprintln!(
        "[{}] resume: child saw {seen} done; {n0} of {} pieces verified before the kill; {fetched} fetched after",
        net.name(),
        r.pieces()
    );
    d.stop().await;
    s.stop().await;
    drop(dir);
}

/// Cancel stops the download and deletes its pieces and partial files.
async fn cancel_scenario(net: Net) {
    let r = Release::standard(15);
    let s = TestNode::start(net, "cancel-s").await;
    let d = TestNode::start(net, "cancel-d").await;
    r.seed(&s);
    s.lib.piece_delay_ms.store(100, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    until("3 pieces", Duration::from_secs(60), || async {
        d.node.downloads().await.unwrap().iter().any(|i| i.id == id && i.pieces_done >= 3)
    })
    .await;
    d.node.cancel(id).await.unwrap();
    assert!(d.node.downloads().await.unwrap().is_empty());
    let ds = d.node.download_store();
    assert_eq!(ds.content_count().unwrap(), 0);
    let mut ids: Vec<[u8; 32]> = r.tracks.iter().map(|t| t.shape.pcm_id.0).collect();
    ids.push(*blake3::hash(&r.large).as_bytes());
    for c in &ids {
        assert!(!ds.content_path(&ContentId(*c)).exists());
        assert!(ds.verified(c).unwrap().is_empty());
    }
    let left: Vec<_> = std::fs::read_dir(d.dir.join("downloads")).unwrap().collect();
    assert!(left.is_empty(), "no partial files: {left:?}");
    // Nothing is fetched afterwards (the requests in flight at the cancel end within the 100 ms piece delay).
    tokio::time::sleep(Duration::from_millis(500)).await;
    let n = s.node.serve_stats().pieces_served.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.node.serve_stats().pieces_served.load(Ordering::Relaxed), n);
    assert_eq!(d.node.wait_download(id).await.unwrap_err().to_string(), DownloadError::Unknown(id).to_string());
    s.stop().await;
    d.stop().await;
}

/// A paused download stops fetching and keeps its pieces; resumed, it fetches only what it lacks; the seeder logs what
/// it served to whom.
async fn pause_scenario(net: Net) {
    let r = Release::standard(21);
    let s = TestNode::start(net, "pause-s").await;
    let d = TestNode::start(net, "pause-d").await;
    r.seed(&s);
    s.lib.piece_delay_ms.store(100, Ordering::Relaxed);
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    until("3 pieces", Duration::from_secs(60), || async {
        d.node.downloads().await.unwrap().iter().any(|i| i.id == id && i.pieces_done >= 3)
    })
    .await;
    let st = d.node.download_stats(id).unwrap();
    assert!(st.peers[&s.id()].meter.total() > 0);
    assert_eq!(st.contents.len(), 5, "three tracks and two blobs");
    d.node.pause(id).await.unwrap();
    d.node.pause(id).await.unwrap();
    assert_eq!(d.node.wait_download(id).await.unwrap(), DownloadState::Paused);
    let info = d.node.downloads().await.unwrap().into_iter().find(|i| i.id == id).unwrap();
    assert_eq!(info.state, DownloadState::Paused);
    assert!(d.node.download_stats(id).unwrap().contents.iter().all(|c| c.in_flight.is_empty()));
    // Nothing is fetched while paused (requests in flight end within the piece delay).
    tokio::time::sleep(Duration::from_millis(500)).await;
    let n = s.node.serve_stats().pieces_served.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(s.node.serve_stats().pieces_served.load(Ordering::Relaxed), n);
    let held = d.node.downloads().await.unwrap().into_iter().find(|i| i.id == id).unwrap().pieces_done;
    assert!(held >= 3, "pieces kept: {held}");
    // The small file is fetched whole: counted done once held, but not a piece the download resumes from.
    let whole = u64::from(d.blobs.size(&BlobHash(*blake3::hash(&r.small).as_bytes())).unwrap().is_some());
    // The seeder logs the pieces against the version the downloader asked about.
    let ups = s.node.uploads(Duration::from_secs(60));
    let up = ups.iter().find(|u| u.peer == d.id()).expect("an upload to the downloader");
    assert_eq!(up.version, Some(r.version));
    assert_eq!(up.tracks.len(), 3);
    assert!(up.pieces >= 3 && up.bytes > 0);
    let ids: Vec<[u8; 32]> = r.tracks.iter().map(|t| t.shape.pcm_id.0).collect();
    assert!(s.node.sent_of(&ids) > 0);
    assert!(s.node.uploads(Duration::ZERO).is_empty() || ups.len() == 1);
    s.lib.served.lock().unwrap().clear();
    s.lib.piece_delay_ms.store(10, Ordering::Relaxed);
    d.node.resume(id).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    assert_eq!(st.resumed_pieces + whole, held);
    assert!(d.node.resume(id).await.is_err(), "a complete download does not resume");
    assert!(d.node.pause(id).await.is_err(), "nor pause");
    s.stop().await;
    d.stop().await;
}

/// A preview fetches its pieces in order, is not announced, and is removed when the node starts again.
async fn preview_scenario(net: Net) {
    let r = Release::standard(22);
    let s = TestNode::start(net, "prev-s").await;
    let dir = tempdir(&format!("prev-d-{}", net.name()));
    let d = TestNode::builder(net, "prev-d").dir(dir.path()).start().await;
    r.seed(&s);
    s.lib.piece_delay_ms.store(30, Ordering::Relaxed);
    let mut spec = r.spec(vec![s.as_peer()]);
    spec.blobs.clear();
    spec.tracks.reverse();
    spec.preview = true;
    let order: Vec<_> = spec.tracks.iter().map(|t| t.shape.pcm_id).collect();
    let id = d.node.download(spec).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(120)).await, DownloadState::Complete);
    let arrived = s.lib.asked.lock().unwrap().clone();
    // With at most 4 requests in flight, a piece is asked before every piece 4 places after it in order. Requests on
    // separate streams may overtake each other on the way, so the seeder may see one up to 2 places later still.
    let place: HashMap<(szn_model::PcmId, u32), usize> = order
        .iter()
        .flat_map(|p| {
            let n = r.tracks.iter().find(|t| t.shape.pcm_id == *p).unwrap().s.len() as u64;
            (0..szn_net::pieces::piece_count(n)).map(move |k| (*p, k))
        })
        .enumerate()
        .map(|(i, x)| (x, i))
        .collect();
    let asked: Vec<usize> = arrived.iter().map(|x| place[x]).collect();
    for (i, a) in asked.iter().enumerate() {
        assert!(asked[i..].iter().all(|b| *b + 6 > *a), "in order: {asked:?}");
    }
    assert!(d.node.download_store().versions_with_pieces().unwrap().is_empty(), "previews are not announced");
    assert!(d.node.downloads().await.unwrap()[0].preview);
    d.stop().await;
    let d = TestNode::builder(net, "prev-d").dir(dir.path()).start().await;
    assert!(d.node.downloads().await.unwrap().is_empty(), "removed at start");
    assert_eq!(d.node.download_store().content_count().unwrap(), 0);
    s.stop().await;
    d.stop().await;
}

/// A download that needs more than the free space is refused before it starts, and so is one with an invalid track.
async fn no_space_scenario(net: Net) {
    let r = Release::standard(16);
    let d = TestNode::start(net, "nospace-d").await;
    let mut spec = r.spec(vec![]);
    let free = szn_net::dstore::free_space(&d.dir).unwrap();
    spec.tracks[0].orig_size = Some(free);
    match d.node.download(spec).await {
        Err(DownloadError::NoSpace { needed, free: f }) => assert!(needed > f),
        other => panic!("{other:?}"),
    }
    assert!(d.node.downloads().await.unwrap().is_empty());
    // A track shape outside SPEC §5 is refused before anything is stored.
    let mut bad = r.spec(vec![]);
    bad.tracks[1].shape.format.bits = 0;
    assert!(matches!(d.node.download(bad).await, Err(DownloadError::Invalid(_))));
    assert!(d.node.downloads().await.unwrap().is_empty());
    // One that fits starts.
    assert!(d.node.download(r.spec(vec![])).await.is_ok());
    d.stop().await;
}

/// A piece request that times out (120 s) backs the peer off but does not drop it: the download completes from it
/// (SPEC §9: a peer is dropped after three timeout rounds with no data in between).
async fn timeout_scenario(net: Net) {
    let r = Release::new(17, &[600_000], 2 << 20);
    let s = TestNode::start(net, "timeout-s").await;
    let d = TestNode::start(net, "timeout-d").await;
    r.seed(&s);
    s.lib.stall_once.lock().unwrap().insert((r.tracks[0].shape.pcm_id, 1));
    let t0 = Instant::now();
    let id = d.node.download(r.spec(vec![s.as_peer()])).await.unwrap();
    assert_eq!(finish(&d, id, Duration::from_secs(200)).await, DownloadState::Complete);
    assert!(t0.elapsed() >= Duration::from_secs(120));
    r.check_complete(&d);
    let st = d.node.download_stats(id).unwrap();
    let p = &st.peers[&s.id()];
    assert_eq!(p.timeouts, 1);
    assert!(p.dropped.is_none());
    assert_eq!(p.pieces, r.pieces() + 1, "every piece and the small blob from the one peer");
    report(net, "timeout", &d, id, &[(&s, "seeder")]);
    d.stop().await;
    s.stop().await;
}
