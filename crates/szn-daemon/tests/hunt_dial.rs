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
/// drops packets), one `szn sync` waits for one dial of it (7 s), the lookups'. Before, the round woken by the follow
/// dialled it again once the lookups' dial failed, and the API's round, queued behind that one's sync with it, once
/// more: 21 s.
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
