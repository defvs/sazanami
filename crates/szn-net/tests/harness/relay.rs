//! A node reachable only through a relay on another harness node is reached.

use libp2p::multiaddr::Protocol;
use szn_net::serve::is_relayed;
use szn_net::wire::{HaveRequest, HaveResponse};
use szn_net::{Request, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(reached_through_relay, relay_scenario);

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
