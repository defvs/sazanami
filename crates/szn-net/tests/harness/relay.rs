//! A node reachable only through a relay on another harness node is reached.

use std::time::{Duration, Instant};

use libp2p::Multiaddr;
use libp2p::multiaddr::Protocol;
use szn_net::serve::is_relayed;
use szn_net::wire::{HaveRequest, HaveResponse};
use szn_net::{Request, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(reached_through_relay, relay_scenario);
over_all_nets!(listens_through_relay_by_itself, auto_relay_scenario);

async fn relay_scenario(net: Net) {
    let relay = TestNode::builder(net, "relay-r").relay_server().start().await;
    let circuit = relay.addr().with(Protocol::P2pCircuit);
    let hidden = TestNode::builder(net, "relay-b").listen_only(vec![circuit]).start().await;
    let addrs = hidden.node.listen_addrs().await.unwrap();
    assert!(!addrs.is_empty() && addrs.iter().all(is_relayed), "listens only through the relay: {addrs:?}");
    let a = TestNode::start(net, "relay-a").await;
    // A knows only the circuit address.
    let target = hidden.addr();
    assert!(is_relayed(&target));
    assert_eq!(a.node.connect(target).await.unwrap(), hidden.id());
    let req = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    assert!(matches!(a.node.request(hidden.id(), req).await.unwrap(), Response::Have(HaveResponse::Have { .. })));
    let conns = a.node.connected().await.unwrap();
    let info = conns.iter().find(|p| p.peer == hidden.id()).expect("connected");
    eprintln!("[{}] relay: connected to the hidden node, relayed only: {}", net.name(), info.relayed_only);
    // The hidden node reaches A back over the same connection.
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
    assert!(matches!(a.node.request(hidden.id(), req).await.unwrap(), Response::Have(HaveResponse::Have { .. })));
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
