//! Many-node hunt, dials: sync rounds with a followed author whose node is gone (NODES-7), across daemons on
//! 127.0.0.1.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::daemon::Daemon;
use common::wait_for;
use serde_json::json;

/// How long announcing or connecting may take on a loaded machine.
const LONG: Duration = Duration::from_secs(120);

/// A free TCP port on 127.0.0.1.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Takes every TCP connection to `port` and never answers, as a machine that went away mid-handshake does: a dial
/// there waits for its timeout. Returns how many connections came.
fn blackhole(port: u16) -> Arc<Mutex<Vec<TcpStream>>> {
    let l = TcpListener::bind(("127.0.0.1", port)).unwrap();
    let held = Arc::new(Mutex::new(Vec::new()));
    let h = held.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            h.lock().unwrap().push(s);
        }
    });
    held
}

fn identity(d: &Daemon) -> String {
    d.get("/api/status")["identity"].as_str().unwrap().to_owned()
}

/// NODES-7: with a followed author's node gone (its address takes connections and never answers, as a machine that
/// drops packets), one `szn sync` dials it once, the lookups' dial (7 s). Before, the round woken by the follow dialled
/// it again once the lookups' dial failed, and the API's round, queued behind that one's sync with it, once more:
/// 21 s.
#[test]
fn a_gone_author_is_dialled_once_per_sync() {
    let extra = "assume_reachable = true\nannounce_tick_secs = 1\n";
    let port = free_port();
    let a = Daemon::start_net_on(&format!("/ip4/127.0.0.1/tcp/{port}"), extra);
    let f = Daemon::start_net(extra);
    let addr = a.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned();
    let v = f.post("/api/peers/connect", json!({ "addr": addr }));
    assert!(v.get("error").is_none(), "connect: {v}");
    let announced = wait_for(LONG, || {
        let s = &a.get("/api/status")["net"]["announce"];
        s["provided"].as_u64().unwrap_or(0) >= 1 && s["in_flight"] == 0
    });
    assert!(announced.is_some(), "A announces its feed: {}", a.get("/api/status")["net"]["announce"]);
    let key = identity(&a);
    a.stop();
    let held = blackhole(port);
    assert!(wait_for(LONG, || f.get("/api/status")["net"]["connected"] == 0).is_some(), "F sees A gone");

    f.post("/api/follow", json!({ "key": key }));
    let t0 = Instant::now();
    let v = f.post("/api/sync", json!({}));
    let took = t0.elapsed();
    let dials = held.lock().unwrap().len();
    eprintln!("sync with A gone: {took:?}, {dials} connections to A's address\n{v:#}");
    assert!(took < Duration::from_secs(14), "one dial of A takes 7 s, three took 21 s: {took:?}\n{v:#}");
}

/// NODES-7, option (a): a feed no other node provides (here F's own) holds up a sync for its lookup's first 3 s, not
/// for the whole query, which waits for a node of the DHT that is gone (G, its address takes connections and never
/// answers) until the 7 s dial timeout. K, which F asks, lists G among the peers closer to the key.
#[test]
fn a_feed_without_providers_does_not_hold_up_a_sync() {
    let extra = "assume_reachable = true\nannounce_tick_secs = 1\n";
    let port = free_port();
    let g = Daemon::start_net_on(&format!("/ip4/127.0.0.1/tcp/{port}"), extra);
    let k = Daemon::start_net(extra);
    let f = Daemon::start_net(extra);
    let listen = |d: &Daemon| d.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned();
    for (from, to) in [(&k, &g), (&f, &k), (&f, &g)] {
        let v = from.post("/api/peers/connect", json!({ "addr": listen(to) }));
        assert!(v.get("error").is_none(), "connect: {v}");
    }
    let routing = wait_for(LONG, || k.get("/api/status")["net"]["routing_peers"].as_u64().unwrap_or(0) >= 2);
    assert!(routing.is_some(), "G and F in K's routing table: {}", k.get("/api/status")["net"]);
    g.stop();
    let held = blackhole(port);
    assert!(wait_for(LONG, || f.get("/api/status")["net"]["connected"] == 1).is_some(), "F sees G gone");

    let t0 = Instant::now();
    let v = f.post("/api/sync", json!({}));
    let took = t0.elapsed();
    let dials = held.lock().unwrap().len();
    eprintln!("sync with G gone, no provider of F's feed: {took:?}, {dials} connections to G's address\n{v:#}");
    assert!(dials >= 1, "the lookup's query dials G");
    assert!(took < Duration::from_secs(5), "3 s for the lookup; the query's dial of G takes 7 s: {took:?}\n{v:#}");
}

/// NODES-7, option (a): a node of the DHT that is gone (its address takes connections and never answers) holds up
/// the feed lookups of a sync round only for their grace (2 s after the first provider), not for the whole query,
/// which waited out the dial of it (7 s). G is in F's routing table; A, online, follows F, so both of F's lookups (A's
/// feed and its own) find A at once.
#[test]
fn a_gone_dht_node_does_not_hold_up_a_sync() {
    let extra = "assume_reachable = true\nannounce_tick_secs = 1\n";
    let port = free_port();
    let g = Daemon::start_net_on(&format!("/ip4/127.0.0.1/tcp/{port}"), extra);
    let a = Daemon::start_net(extra);
    let f = Daemon::start_net(extra);
    let listen = |d: &Daemon| d.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned();
    for (from, to) in [(&f, &g), (&f, &a), (&a, &g)] {
        let v = from.post("/api/peers/connect", json!({ "addr": listen(to) }));
        assert!(v.get("error").is_none(), "connect: {v}");
    }
    a.post("/api/follow", json!({ "key": identity(&f) }));
    let announced = wait_for(LONG, || {
        let s = &a.get("/api/status")["net"]["announce"];
        s["provided"].as_u64().unwrap_or(0) >= 2 && s["in_flight"] == 0
    });
    assert!(announced.is_some(), "A announces its feed and F's: {}", a.get("/api/status")["net"]["announce"]);
    let routing = wait_for(LONG, || f.get("/api/status")["net"]["routing_peers"].as_u64().unwrap_or(0) >= 2);
    assert!(routing.is_some(), "G and A in F's routing table: {}", f.get("/api/status")["net"]);
    let key = identity(&a);
    let a_peer = a.get("/api/status")["net"]["peer_id"].as_str().unwrap().to_owned();
    g.stop();
    let held = blackhole(port);
    assert!(wait_for(LONG, || f.get("/api/status")["net"]["connected"] == 1).is_some(), "F sees G gone");

    f.post("/api/follow", json!({ "key": key }));
    let t0 = Instant::now();
    let v = f.post("/api/sync", json!({}));
    let took = t0.elapsed();
    let dials = held.lock().unwrap().len();
    eprintln!("sync with G gone: {took:?}, {dials} connections to G's address\n{v:#}");
    let with_a = v["peers"].as_array().unwrap().iter().find(|p| p["peer"].as_str() == Some(a_peer.as_str()));
    assert!(with_a.is_some_and(|p| p.get("error").is_none()), "synced with A: {v:#}");
    assert!(took < Duration::from_secs(5), "the lookups wait 2 s for more providers, the dial of G took 7 s: {took:?}");
}

/// NODES-7, option 2: a followed author's node that is gone holds up one `szn sync` for the lookups' grace (2 s), not
/// for its dial (7 s): the round waits for a provider it found, not connected, until 2 s after it was found (the node
/// dials it then), then reports it still syncing, and the dial goes on. A follows F, so both of F's lookups find A at
/// once, in F's own records. F syncs only when asked and announces at the default tick, and the sync comes after
/// the 10 s for which a failed dial of A (at its stop) fails sessions with it at once: the session joins the lookups'
/// dial of A, as for an author gone a while. Before, the round waited for that dial: 7 s.
#[test]
fn a_gone_author_does_not_hold_up_a_sync() {
    let port = free_port();
    let a = Daemon::start_net_on(
        &format!("/ip4/127.0.0.1/tcp/{port}"),
        "assume_reachable = true\nannounce_tick_secs = 1\n",
    );
    let f = Daemon::start_net_every("/ip4/127.0.0.1/tcp/0", 3600, "assume_reachable = true\n");
    let addr = a.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned();
    let v = f.post("/api/peers/connect", json!({ "addr": addr }));
    assert!(v.get("error").is_none(), "connect: {v}");
    a.post("/api/follow", json!({ "key": identity(&f) }));
    let announced = wait_for(LONG, || {
        let s = &a.get("/api/status")["net"]["announce"];
        s["provided"].as_u64().unwrap_or(0) >= 2 && s["in_flight"] == 0
    });
    assert!(announced.is_some(), "A announces its feed and F's: {}", a.get("/api/status")["net"]["announce"]);
    let key = identity(&a);
    let a_peer = a.get("/api/status")["net"]["peer_id"].as_str().unwrap().to_owned();
    a.stop();
    let held = blackhole(port);
    assert!(wait_for(LONG, || f.get("/api/status")["net"]["connected"] == 0).is_some(), "F sees A gone");
    std::thread::sleep(Duration::from_secs(11));

    f.post("/api/follow", json!({ "key": key }));
    let t0 = Instant::now();
    let v = f.post("/api/sync", json!({}));
    let took = t0.elapsed();
    let dials = held.lock().unwrap().len();
    eprintln!("sync with A gone: {took:?}, {dials} connections to A's address\n{v:#}");
    let with_a = v["peers"].as_array().unwrap().iter().find(|p| p["peer"].as_str() == Some(a_peer.as_str()));
    assert!(with_a.is_some_and(|p| p["running"] == true), "A is still being dialled: {v:#}");
    assert!(took < Duration::from_secs(5), "2 s for the lookups and for A to connect; the dial takes 7 s: {took:?}");
}
