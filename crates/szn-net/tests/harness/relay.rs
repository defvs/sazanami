//! A node known only by its relay circuit address on another harness node is reached by hole punching, and nothing is
//! asked over the relay itself.

use std::time::{Duration, Instant};

use libp2p::Multiaddr;
use libp2p::multiaddr::Protocol;
use szn_net::feed::SyncError;
use szn_net::serve::is_relayed;
use szn_net::wire::{HaveRequest, HaveResponse};
use szn_net::{Request, RequestError, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(reached_through_relay, relay_scenario);
over_all_nets!(listens_through_relay_by_itself, auto_relay_scenario);
over_all_nets!(nothing_asked_over_a_relay, relay_only_scenario);
over_all_nets!(addresses_not_kept_are_not_dialled, not_kept_scenario);

/// A node peers know only by its relay circuit address (it listens on a port of its own too, as every node does) is
/// introduced by the relay and reached directly by hole punching: the requests wait for the punch.
async fn relay_scenario(net: Net) {
    let relay = TestNode::builder(net, "relay-r").relay_server().start().await;
    let circuit = relay.addr().with(Protocol::P2pCircuit);
    let hidden = TestNode::builder(net, "relay-b").listen_only(vec![net.listen(), circuit.clone()]).start().await;
    let t0 = Instant::now();
    while !hidden.node.listen_addrs().await.unwrap().iter().any(is_relayed) {
        assert!(t0.elapsed() < Duration::from_secs(10), "does not listen through the relay");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // A Kademlia client: the relay does not hand A's address to the hidden node in a lookup, so the hidden node cannot
    // dial A directly, and the hole punch is the only way to a direct connection.
    let a = TestNode::builder(net, "relay-a").kad_client().start().await;
    // A knows only the circuit address: the relay introduces them, the request waits for the hole punch.
    let target = circuit.with(Protocol::P2p(hidden.id()));
    assert_eq!(a.node.connect(target).await.unwrap(), hidden.id());
    let req = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    let r = a.node.request(hidden.id(), req).await;
    assert!(matches!(r, Ok(Response::Have(HaveResponse::Have { .. }))), "{r:?}\n{}", states(&[&a, &hidden]).await);
    let conns = a.node.connected().await.unwrap();
    let info = conns.iter().find(|p| p.peer == hidden.id()).expect("connected");
    eprintln!("[{}] relay: paths to the hidden node: {:?}", net.name(), info.paths);
    assert!(!info.relayed_only, "{info:?}");
    assert!(
        a.node.net_status().await.unwrap().hole_punch_ok + hidden.node.net_status().await.unwrap().hole_punch_ok >= 1
    );
    // The hidden node reaches A back.
    let req = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    assert!(matches!(hidden.node.request(a.id(), req).await.unwrap(), Response::Have(HaveResponse::Have { .. })));
    a.stop().await;
    hidden.stop().await;
    relay.stop().await;
}

/// A node not known to be reachable listens through a relay it meets, without being told to; a peer reaches it
/// through the circuit, and the paths are reported.
async fn auto_relay_scenario(net: Net) {
    let relay = TestNode::builder(net, "auto-r").relay_server().start().await;
    let mut b = TestNode::builder(net, "auto-b");
    b.cfg.assume_reachable = false;
    let hidden = b.start().await;
    assert_eq!(hidden.node.connect(relay.addr()).await.unwrap(), relay.id());
    let t0 = Instant::now();
    let circuit: Multiaddr = loop {
        let st = hidden.node.net_status().await.unwrap();
        if let Some(r) = st.relays.iter().find(|r| r.reserved && r.addr.contains("p2p-circuit")) {
            assert_ne!(st.reachability, szn_net::Reachability::Public);
            break r.addr.parse().unwrap();
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "no relay reservation: {st:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(szn_net::reach::relay_of(&circuit), Some(relay.id()));
    let rs = relay.node.net_status().await.unwrap();
    assert!(rs.relay_server && rs.relay_reservations >= 1, "relay status: {rs:?}");
    let a = TestNode::start(net, "auto-a").await;
    // The circuit address as the hidden node announces it: `<relay>/p2p-circuit/p2p/<hidden>`.
    assert_eq!(circuit.iter().last(), Some(Protocol::P2p(hidden.id())));
    assert_eq!(a.node.connect(circuit).await.unwrap(), hidden.id());
    let req = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    let r = a.node.request(hidden.id(), req).await;
    assert!(matches!(r, Ok(Response::Have(HaveResponse::Have { .. }))), "{r:?}\n{}", states(&[&a, &hidden]).await);
    let conns = a.node.connected().await.unwrap();
    let info = conns.iter().find(|p| p.peer == hidden.id()).expect("connected");
    assert_eq!(info.paths.len(), info.addrs.len());
    eprintln!("[{}] auto relay: paths to the hidden node: {:?}", net.name(), info.paths);
    let st = a.node.net_status().await.unwrap();
    let answered: u64 = st.paths.values().map(|t| t.responses_in).sum();
    assert!(answered >= 1, "paths: {:?}", st.paths);
    a.stop().await;
    hidden.stop().await;
    relay.stop().await;
}

/// With hole punching off, nothing is asked over a relayed connection (SPEC §8): a request to a peer connected only
/// through a relay fails at once as "blocked by NAT", both ways, and so does a feed sync.
async fn relay_only_scenario(net: Net) {
    let relay = TestNode::builder(net, "ronly-r").relay_server().start().await;
    let circuit = relay.addr().with(Protocol::P2pCircuit);
    let mut hb = TestNode::builder(net, "ronly-b").listen_only(vec![circuit]);
    hb.cfg.hole_punching = false;
    let hidden = hb.start().await;
    // A listens nowhere, so that the hidden node cannot dial it: they have only the relayed connection.
    let mut ab = TestNode::builder(net, "ronly-a").listen_only(vec![]);
    ab.cfg.hole_punching = false;
    let a = ab.start().await;
    assert_eq!(a.node.connect(hidden.addr()).await.unwrap(), hidden.id());
    let t0 = Instant::now();
    while !hidden.node.connected().await.unwrap().iter().any(|p| p.peer == a.id()) {
        assert!(t0.elapsed() < Duration::from_secs(5), "the hidden node does not see A");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let have = || Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    let e = a.node.request(hidden.id(), have()).await.unwrap_err();
    assert!(matches!(e, RequestError::RelayOnly), "A to the hidden node: {e:?}");
    let e = hidden.node.request(a.id(), have()).await.unwrap_err();
    assert!(matches!(e, RequestError::RelayOnly), "the hidden node to A: {e:?}");
    let e = a.node.sync_feed(hidden.id(), vec![szn_model::PublicKey([7; 32])]).await.unwrap_err();
    assert!(matches!(e.error, SyncError::RelayOnly), "feed sync: {e:?}");
    assert!(t0.elapsed() < Duration::from_secs(5), "took {:?}", t0.elapsed());
    // The relayed connection stays for introductions.
    let conns = a.node.connected().await.unwrap();
    let info = conns.iter().find(|p| p.peer == hidden.id()).expect("still connected");
    assert!(info.relayed_only, "{info:?}");
    a.stop().await;
    hidden.stop().await;
    relay.stop().await;
}

/// Many-node hunt NODES-3: an address a peer reports that this node does not keep (`reach::keep_reported`) is never
/// dialled, whatever else remembers it (libp2p's identify keeps the addresses peers report, and hands them to every
/// dial). Here the hidden node reports its own address on this machine over a relayed connection, which says nothing
/// of where the hidden node is: A keeps only the circuit, so once the relay is gone A cannot reach the hidden node.
async fn not_kept_scenario(net: Net) {
    let relay = TestNode::builder(net, "notkept-r").relay_server().start().await;
    let circuit = relay.addr().with(Protocol::P2pCircuit);
    // Kademlia clients: the relay hands no address of one to the other in a lookup.
    let mut hb = TestNode::builder(net, "notkept-b").listen_only(vec![net.listen(), circuit.clone()]).kad_client();
    hb.cfg.hole_punching = false;
    let hidden = hb.start().await;
    until("the hidden node listens through the relay", Duration::from_secs(10), || async {
        hidden.node.listen_addrs().await.unwrap().iter().any(is_relayed)
    })
    .await;
    let mut ab = TestNode::builder(net, "notkept-a").listen_only(vec![]).kad_client();
    ab.cfg.hole_punching = false;
    let a = ab.start().await;
    assert_eq!(a.node.connect(circuit.with(Protocol::P2p(hidden.id()))).await.unwrap(), hidden.id());
    // Identify runs on the relayed connection: the hidden node reports its addresses.
    tokio::time::sleep(Duration::from_secs(2)).await;
    relay.stop().await;
    until("A loses the hidden node", Duration::from_secs(30), || async {
        !a.node.connected().await.unwrap().iter().any(|p| p.peer == hidden.id())
    })
    .await;
    let have = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    let r = a.node.request(hidden.id(), have).await;
    let paths = a.node.connected().await.unwrap().into_iter().find(|p| p.peer == hidden.id()).map(|p| p.addrs);
    assert!(r.is_err(), "A reached the hidden node at an address it does not keep: {r:?}, over {paths:?}");
    a.stop().await;
    hidden.stop().await;
}

/// The nodes' reachability, hole punches and connections, for a failure message.
async fn states(nodes: &[&TestNode]) -> String {
    let mut out = String::new();
    for n in nodes {
        out += &format!(
            "{}: {:?}\nconnected: {:?}\n",
            n.id(),
            n.node.net_status().await.unwrap(),
            n.node.connected().await.unwrap()
        );
    }
    out
}
