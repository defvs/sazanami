//! Bug hunt (net, serving and private groups): confirming tests. Each is ignored with its finding's ID and asserts
//! the correct behaviour, so it fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};

/// How long joining, admitting or removal may take on a loaded machine (rounds run every 5 seconds).
const LONG: Duration = Duration::from_secs(120);

fn group(d: &Daemon, id: &str) -> Value {
    d.get(&format!("/api/groups/{id}"))
}

fn wait_group(d: &Daemon, id: &str, what: &str, cond: impl Fn(&Value) -> bool) -> Value {
    let mut v = Value::Null;
    let ok = wait_for(LONG, || {
        v = group(d, id);
        cond(&v)
    });
    assert!(ok.is_some(), "{what}: {v:#}");
    v
}

fn identity(d: &Daemon) -> String {
    d.get("/api/status")["identity"].as_str().unwrap().to_owned()
}

fn member<'a>(v: &'a Value, key: &str) -> &'a Value {
    v["members"].as_array().unwrap().iter().find(|m| m["key"] == key).unwrap_or_else(|| panic!("no {key}: {v:#}"))
}

/// NET-4: a removed member leaves, then joins again with the invite link it used before (still within its 7 days).
/// The founder's node takes the used token again for the same identity and signs a new certificate, so the removal
/// is undone without the founder. SPEC §13: a used token is refused; a removed identity comes back only through a
/// new invite.
#[test]
fn removed_member_cannot_rejoin_with_its_used_link() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let ak = identity(&a);

    let g = f.post("/api/groups", json!({ "name": "Band" }));
    let id = g["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    let link = inv["link"].as_str().unwrap().to_owned();
    a.post("/api/groups/join", json!({ "link": link }));
    wait_group(&a, &id, "A joins", |v| v["state"] == "joined");

    // The founder removes A; A's node learns it.
    f.post(&format!("/api/groups/{id}/remove"), json!({ "key": ak }));
    wait_group(&a, &id, "A removed", |v| v["state"] == "removed");

    // A leaves and pastes the same link again.
    a.post(&format!("/api/groups/{id}/leave"), json!({}));
    a.post("/api/groups/join", json!({ "link": link }));
    let ga = wait_group(&a, &id, "A's second attempt ends", |v| v["state"] != "joining");
    let gf = group(&f, &id);
    assert_eq!(member(&gf, &ak)["state"], "removed", "the founder's node re-admitted A: {gf:#}");
    assert_eq!(ga["state"], "refused", "A is back in the group with its used link: {ga:#}");
}

/// NET-17: a store error on the founder's side while it answers `Join` (here another connection holds its database's
/// write lock, so its writes fail as on a full disk) was answered `Refused {bad_entries}`, and the joiner marked the
/// group refused for good. It is the founder's own fault: the answer is `busy`, the joiner tries again later and joins
/// once the founder's store works again.
#[test]
fn founder_store_error_answers_busy() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));

    let lock = rusqlite::Connection::open(f.data.join("store.sqlite")).unwrap();
    lock.busy_timeout(Duration::from_secs(30)).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    a.post("/api/groups/join", json!({ "link": inv["link"] }));
    let ga = wait_group(&a, &id, "the founder's node answers", |v| {
        v["state"] != "joining" || v["error"].as_str().is_some_and(|e| e.contains("busy"))
    });
    assert_eq!(ga["state"], "joining", "a store error of the founder's ended the join: {ga:#}");
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    wait_group(&a, &id, "A joins once the founder's store works", |v| v["state"] == "joined");
}

/// The TCP ports a group's node listens on (relayed addresses left out).
fn group_ports(d: &Daemon, id: &str) -> Vec<u16> {
    group(d, id)["net"]["listen"]
        .as_array()
        .map(|l| {
            l.iter()
                .filter_map(|a| a.as_str())
                .filter(|a| !a.contains("p2p-circuit"))
                .filter_map(|a| a.split("/tcp/").nth(1)?.split('/').next()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// NET-8: leaving a group while one of its downloads runs. The download's waiter holds the group node, so `stop`
/// gives up after 5 s ("did not stop cleanly") and the node keeps running after `leave` answered: it still listens,
/// keeps the download going and keeps its connections, with its folder removed under it, and the download reads
/// `running` for good. SPEC §13: leaving stops the group's node.
#[test]
fn leave_stops_the_group_node_during_a_download() {
    use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    a.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(&a, &id, "A joins", |v| v["state"] == "joined");

    // F signs an album for the group from a folder it does not share with the group: A's download waits, running.
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    f.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);
    let job = a.post("/api/get", json!({ "target": entry }));
    let job_of = || {
        let list = a.get("/api/downloads")["downloads"].clone();
        list.as_array().unwrap().iter().find(|x| x["id"] == job["id"]).cloned().unwrap_or_default()
    };
    let mut d = Value::Null;
    let waits = wait_for(LONG, || {
        d = job_of();
        d["state"] == "running" && d["waiting"] == "not_held"
    });
    assert!(waits.is_some(), "{d:#}");
    let ports = group_ports(&a, &id);
    assert!(!ports.is_empty(), "A's group node listens: {:#}", group(&a, &id));

    // A leaves: its group node stops.
    a.post(&format!("/api/groups/{id}/leave"), json!({}));
    assert!(!a.data.join("groups").join(&id).exists());
    let open =
        |p: u16| std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], p).into(), Duration::from_secs(2)).is_ok();
    let closed = wait_for(Duration::from_secs(20), || !ports.iter().any(|p| open(*p)));
    let after = job_of();
    eprintln!("NET-8: after leave, the download reads {after:#}");
    assert!(closed.is_some(), "A's group node still listens on {ports:?} after leaving the group");
    // The group's download ends with its node.
    assert_eq!(after["state"], "failed", "the download of the group left: {after:#}");
}

/// NET-12: anyone who can reach a group's node gets its entries stored before anything is checked. `Join` (and
/// `Admit`) store every entry of the request first: here a peer with no invite sends a made-up token and 200 group
/// entries of its own; the founder's node answers `Refused` and keeps all of them, outside every quota and never
/// pruned (group entries are stored as feed entries). Repeated, this fills the founder's disk at link speed. SPEC §13:
/// the node stores the credentials "if they check out".
#[test]
fn join_with_a_bad_token_stores_nothing() {
    use libp2p::futures::StreamExt;
    use libp2p::request_response as rr;
    use libp2p::swarm::SwarmEvent;
    use libp2p::swarm::dial_opts::DialOpts;
    use libp2p::{Multiaddr, PeerId, noise, tcp, yamux};
    use szn_model::conformance::{TestIdentity, id_of};
    use szn_model::{EntryBody, EntryState, EntryStore, GroupId, PeerNode};
    use szn_net::wire::{self, Codec, Fixed, GroupRequest, GroupResponse, WireEntry};

    let f = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let v = wait_group(&f, &id, "F's group node listens", |v| {
        v["net"]["listen"].as_array().is_some_and(|l| l.iter().any(|a| a.as_str().is_some_and(|a| a.contains("/tcp/"))))
    });
    let peer: PeerId = v["net"]["peer"].as_str().unwrap().parse().unwrap();
    let addr: Multiaddr = v["net"]["listen"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a.as_str())
        .find(|a| a.contains("/tcp/") && !a.contains("p2p-circuit"))
        .unwrap()
        .parse()
        .unwrap();
    let gid = GroupId(hex::decode(&id).unwrap().try_into().unwrap());

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (answer, sent) = rt.block_on(async {
        let mut sw = libp2p::SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
            .unwrap()
            .with_behaviour(|_| {
                rr::Behaviour::with_codec(
                    Codec::<GroupRequest, GroupResponse>::for_protocol(&wire::GROUP),
                    [(wire::GROUP, rr::ProtocolSupport::Outbound)],
                    rr::Config::default(),
                )
            })
            .unwrap()
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
            .build();
        // An outsider: its device entry, 199 group entries, and last its `peer` entry naming this peer.
        let x = TestIdentity::new(77);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let mut sent = vec![x.device_entry(now - 60_000)];
        for i in 0..200u64 {
            let me = if i == 199 { sw.local_peer_id().to_bytes() } else { PeerId::random().to_bytes() };
            let body = EntryBody::Peer(PeerNode { peer: me, addrs: Vec::new(), name: Some(format!("outsider {i}")) });
            sent.push(x.sign_in(now - 30_000 + i, body, Some(&gid)));
        }
        sw.dial(DialOpts::peer_id(peer).addresses(vec![addr]).build()).unwrap();
        let entries: Vec<WireEntry> = sent.iter().cloned().map(WireEntry).collect();
        let mut req = Some(GroupRequest::Join { group: Fixed(gid.0), token: Fixed([9; 16]), entries });
        let answer = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                match sw.select_next_some().await {
                    SwarmEvent::ConnectionEstablished { .. } => {
                        if let Some(r) = req.take() {
                            sw.behaviour_mut().send_request(&peer, r);
                        }
                    }
                    SwarmEvent::Behaviour(rr::Event::Message {
                        message: rr::Message::Response { response, .. },
                        ..
                    }) => return Ok(response),
                    SwarmEvent::Behaviour(rr::Event::OutboundFailure { error, .. }) => return Err(error.to_string()),
                    _ => {}
                }
            }
        })
        .await;
        (answer, sent)
    });
    eprintln!("NET-12: the founder's node answered {answer:?}");
    assert!(matches!(answer, Ok(Ok(GroupResponse::Refused { .. }))), "the made-up token is refused: {answer:?}");
    let store = szn_store::Store::open(&f.data.join("store.sqlite")).unwrap();
    let kept = sent.iter().filter(|e| matches!(store.state(&id_of(e)), Ok(EntryState::Held))).count();
    assert_eq!(kept, 0, "the founder's node kept {kept} of the {} entries of a peer with no invite", sent.len());
}
