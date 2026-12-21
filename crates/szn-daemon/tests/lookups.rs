//! Orphan lookups across daemons on 127.0.0.1 (SPEC §8): the connected peers are asked together, so that peers slow
//! to answer (paused, far away, reachable only through a relay) do not hold up the answer, and the lookup ends soon
//! after every track is found, with the records of every peer that answered, without asking the providers of a TOC.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};
use szn_fixtures::{Rip, album, write_rip};
use szn_model::mem::{MemAnnounceSource, MemBlobStore, MemEntryStore, MemOutboardStore, MemPieceSource, entry_meta};
use szn_model::{
    EntryBundle, EntryId, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome, PieceAudio, PieceDecoder,
    PublicKey, SignedEntry, SyncItem, TrackShape,
};

/// How long announcing, signing or a lookup may take on a loaded machine.
const LONG: Duration = Duration::from_secs(120);

/// An entry store whose `Find` answers take `delay`.
struct SlowFind {
    inner: MemEntryStore,
    delay: Duration,
}

impl EntryStore for SlowFind {
    fn state(&self, id: &EntryId) -> szn_model::Result<EntryState> {
        self.inner.state(id)
    }
    fn get(&self, id: &EntryId) -> szn_model::Result<Option<SignedEntry>> {
        self.inner.get(id)
    }
    fn insert(&self, entry: &SignedEntry) -> szn_model::Result<InsertOutcome> {
        self.inner.insert(entry)
    }
    fn sync_items(&self, authors: &[PublicKey]) -> szn_model::Result<Vec<SyncItem>> {
        self.inner.sync_items(authors)
    }
    fn bundle(&self, ids: &[EntryId]) -> szn_model::Result<EntryBundle> {
        self.inner.bundle(ids)
    }
    fn find(&self, query: &FindQuery) -> szn_model::Result<FindPage> {
        std::thread::sleep(self.delay);
        self.inner.find(query)
    }
}

/// Serves no audio.
struct NoDecoder;

impl PieceDecoder for NoDecoder {
    fn decode_piece(&self, _: &TrackShape, _: u32, _: &PieceAudio) -> szn_model::Result<Vec<u8>> {
        Err(szn_model::Error::Encoding("no audio here".into()))
    }
}

/// A peer that holds nothing and answers `Find` after `delay`, on 127.0.0.1 with no bootstrap peers; with its
/// address (`/p2p/` included).
struct SlowPeer {
    node: szn_net::Node,
    addr: String,
    _dir: tempfile::TempDir,
}

fn slow_peer(rt: &tokio::runtime::Runtime, delay: Duration) -> SlowPeer {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = szn_net::NodeConfig::new(dir.path().to_path_buf());
    cfg.listen = vec!["/ip4/127.0.0.1/tcp/0".parse().unwrap()];
    cfg.bootstrap = vec![];
    cfg.mdns = false;
    cfg.upnp = false;
    cfg.auto_relay = false;
    let pieces = Arc::new(MemPieceSource::new());
    let stores = szn_net::Stores {
        entries: Arc::new(SlowFind { inner: MemEntryStore::new(entry_meta), delay }),
        blobs: Arc::new(MemBlobStore::new()),
        outboards: Arc::new(MemOutboardStore::new()),
        library: pieces,
        decoder: Arc::new(NoDecoder),
        announces: Arc::new(MemAnnounceSource::default()),
    };
    let (node, addr) = rt.block_on(async {
        let node = szn_net::Node::start(cfg, stores).await.unwrap();
        let t0 = Instant::now();
        let addr = loop {
            if let Some(a) = node.listen_addrs().await.unwrap().into_iter().next() {
                break a;
            }
            assert!(t0.elapsed() < Duration::from_secs(20), "the slow peer does not listen");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        (node, addr)
    });
    let addr = format!("{addr}/p2p/{}", node.peer_id());
    SlowPeer { node, addr, _dir: dir }
}

/// The public node's address with its peer ID.
fn p2p_addr(d: &Daemon) -> String {
    d.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned()
}

/// The release's tracks, as hex.
fn track_ids(rip: &Rip) -> Vec<String> {
    rip.tracks.iter().filter_map(|t| t.pcm_id).map(|p| p.to_hex()).collect()
}

/// `b` signs a public release of a new CD rip (with its TOC); returns the rip and the record's ID.
fn sign_release(b: &Daemon, seed: u32) -> (Rip, String) {
    let rip = write_rip(&b.dir("rips").join("Album"), &album(seed, 2, 2)).unwrap();
    let (imp, v) = b.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    let s = b.post(&format!("/api/import/{imp}/sign"), json!({}));
    let entry = s["entry"].as_str().unwrap_or_else(|| panic!("signed: {s}")).to_owned();
    (rip, entry)
}

fn connect(a: &Daemon, addr: &str) {
    let v = a.post("/api/peers/connect", json!({ "addr": addr }));
    assert!(v.get("error").is_none(), "connect {addr}: {v}");
}

/// Runs a lookup; returns its answer and how long it took.
fn lookup(a: &Daemon, ids: &[String]) -> (Value, Duration) {
    let t0 = Instant::now();
    let v = a.post("/api/lookup", json!({ "pcm_ids": ids }));
    (v, t0.elapsed())
}

/// The owner's case (many-node hunt NODES-1): a node connected to peers that are slow to answer (paused machines
/// here) and to one that holds the record. The peers are asked together and the lookup ends with the record, without
/// waiting for the slow ones; before, they were asked one after another, each to its answer or its timeout.
#[test]
fn slow_peers_do_not_hold_up_a_lookup() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let delay = Duration::from_secs(8);
    let slow: Vec<SlowPeer> = (0..3).map(|_| slow_peer(&rt, delay)).collect();
    let a = Daemon::start_net("");
    let b = Daemon::start_net("");
    let (rip, entry) = sign_release(&b, 41);
    for p in &slow {
        connect(&a, &p.addr);
    }
    connect(&a, &p2p_addr(&b));
    assert!(wait_for(LONG, || a.get("/api/status")["net"]["connected"] == 4).is_some(), "A connects to the 4 peers");

    let (v, took) = lookup(&a, &track_ids(&rip));
    let records: Vec<&Value> = v["records"].as_array().unwrap().iter().collect();
    assert_eq!(records.iter().map(|r| r["entry"].as_str().unwrap()).collect::<Vec<_>>(), [entry.as_str()], "{v:#}");
    assert_eq!(v["lookup"]["unknown_after"], 0, "{v:#}");
    eprintln!("lookup with 3 slow peers: {took:?}, steps {}", v["lookup"]["steps"]);
    assert!(took < delay / 2, "the lookup waited for the slow peers: {took:?}\n{v:#}");

    for p in slow {
        rt.block_on(p.node.shutdown());
    }
}

/// Many-node hunt NODES-2: once the connected peers found every track, the lookup does not look up the providers of
/// the release's TOC (a DHT lookup of up to 10 s, then a `Find` to each provider, which may be gone).
#[test]
fn no_toc_step_once_every_track_is_found() {
    // Both are DHT servers, so that B announces the TOC of its record and A finds B as its provider.
    let extra = "assume_reachable = true\nannounce_tick_secs = 1\n";
    let a = Daemon::start_net(extra);
    let b = Daemon::start_net(extra);
    connect(&a, &p2p_addr(&b));
    let (rip, entry) = sign_release(&b, 42);
    // B's feed and the TOC provided, nothing left in flight.
    let announced = wait_for(LONG, || {
        let s = &b.get("/api/status")["net"]["announce"];
        s["provided"].as_u64().unwrap_or(0) >= 2 && s["in_flight"] == 0
    });
    assert!(announced.is_some(), "B announces: {}", b.get("/api/status")["net"]["announce"]);

    let (v, took) = lookup(&a, &track_ids(&rip));
    assert_eq!(v["records"][0]["entry"], json!(entry), "{v:#}");
    assert_eq!(v["lookup"]["unknown_after"], 0, "{v:#}");
    let steps = v["lookup"]["steps"].as_array().unwrap();
    eprintln!("lookup: {took:?}, steps {steps:?}");
    assert!(steps.iter().all(|s| s["via"] == "peer"), "only connected peers are asked: {steps:#?}");
}

/// Many-node hunt NODES-1, follow-up: two peers hold different records of one release (each signed its own copy of
/// the same CD). They are asked together, and the lookup returns both records, not only the first answer that
/// covered every track.
#[test]
fn every_holders_record_is_returned() {
    let a = Daemon::start_net("");
    let b = Daemon::start_net("");
    let c = Daemon::start_net("");
    let (rip, from_b) = sign_release(&b, 43);
    let (rip_c, from_c) = sign_release(&c, 43);
    assert_eq!(track_ids(&rip_c), track_ids(&rip), "one release");
    assert_ne!(from_b, from_c, "two records");
    connect(&a, &p2p_addr(&b));
    connect(&a, &p2p_addr(&c));
    assert!(wait_for(LONG, || a.get("/api/status")["net"]["connected"] == 2).is_some(), "A connects to B and C");

    let (v, took) = lookup(&a, &track_ids(&rip));
    eprintln!("lookup with two holders: {took:?}, steps {}", v["lookup"]["steps"]);
    let mut got: Vec<&str> = v["records"].as_array().unwrap().iter().map(|r| r["entry"].as_str().unwrap()).collect();
    got.sort_unstable();
    let mut want = [from_b.as_str(), from_c.as_str()];
    want.sort_unstable();
    assert_eq!(got, want, "both records: {v:#}");
    assert_eq!(v["lookup"]["unknown_after"], 0, "{v:#}");
}
