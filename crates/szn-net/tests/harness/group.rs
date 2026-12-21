//! Group nodes (SPEC §13): the peer protocols run only with admitted peers; a peer not admitted gets `/szn/group/1`,
//! and once admitted over a connection opened before, it is told to open a new one. No DHT, and the relay takes
//! reservations from admitted peers only.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use libp2p::PeerId;
use libp2p::multiaddr::Protocol;
use szn_net::serve::is_relayed;
use szn_net::wire::{Fixed, GroupRefusal, GroupRequest, GroupResponse, HaveRequest, HaveResponse};
use szn_net::{Gate, GroupHandler, GroupMode, Request, RequestError, Response};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(group_nodes_admit_members_only, gate_scenario);
over_all_nets!(group_relay_for_members_only, relay_scenario);

/// Admits whoever asks while `accept` is set.
struct Admitter {
    gate: Gate,
    accept: AtomicBool,
}

impl GroupHandler for Admitter {
    fn handle(&self, peer: PeerId, req: GroupRequest) -> GroupResponse {
        match req {
            GroupRequest::Admit { .. } if self.accept.load(Ordering::Relaxed) => {
                self.gate.admit(peer);
                GroupResponse::Admitted { fresh: false }
            }
            GroupRequest::Admit { .. } => GroupResponse::Refused { reason: GroupRefusal::NotMember, entries: vec![] },
            GroupRequest::Join { .. } => GroupResponse::Refused { reason: GroupRefusal::Used, entries: vec![] },
        }
    }
}

fn mode(admit: &[PeerId], accept: bool) -> (GroupMode, Arc<Admitter>) {
    let gate = Gate::new();
    for p in admit {
        gate.admit(*p);
    }
    let h = Arc::new(Admitter { gate: gate.clone(), accept: AtomicBool::new(accept) });
    (GroupMode { gate, handler: h.clone() }, h)
}

fn have() -> Request {
    Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None })
}

fn admit() -> Request {
    Request::Group(GroupRequest::Admit { group: Fixed([1; 32]), entries: vec![] })
}

/// Until `a` has no connection to `b` (a refused peer's close 10 s after the answer).
async fn disconnected(a: &TestNode, b: PeerId) {
    until("disconnected", Duration::from_secs(30), || async {
        !a.node.connected().await.unwrap().iter().any(|p| p.peer == b)
    })
    .await;
}

async fn gate_scenario(net: Net) {
    // Keys first: each node's gate names the others.
    let (ka, kb, kc) = (
        libp2p::identity::Keypair::generate_ed25519(),
        libp2p::identity::Keypair::generate_ed25519(),
        libp2p::identity::Keypair::generate_ed25519(),
    );
    let (ia, ib, ic) = (ka.public().to_peer_id(), kb.public().to_peer_id(), kc.public().to_peer_id());
    let (ma, ha) = mode(&[ib], false);
    let mut b = TestNode::builder(net, "grp-a").group(ma);
    b.cfg.keypair = Some(ka);
    let a = b.start().await;
    let (mb, _) = mode(&[ia], false);
    let mut b = TestNode::builder(net, "grp-b").group(mb);
    b.cfg.keypair = Some(kb);
    let nb = b.start().await;
    let (mc, _) = mode(&[ia], false);
    let mut b = TestNode::builder(net, "grp-c").group(mc);
    b.cfg.keypair = Some(kc);
    let c = b.start().await;

    // An admitted peer: the peer protocols run.
    nb.connect(&a).await;
    let r = nb.node.request(ia, have()).await;
    assert!(matches!(r, Ok(Response::Have(HaveResponse::Have { .. }))), "{r:?}");

    // A peer A does not admit: no peer protocol, only `/szn/group/1`; once refused, A closes its connection.
    c.connect(&a).await;
    let r = c.node.request(ia, have()).await;
    assert!(matches!(r, Err(RequestError::Unsupported)), "{r:?}");
    let r = c.node.request(ia, admit()).await;
    assert!(matches!(r, Ok(Response::Group(GroupResponse::Refused { reason: GroupRefusal::NotMember, .. }))), "{r:?}");
    disconnected(&c, ia).await;
    c.connect(&a).await;
    let r = c
        .node
        .request(
            ia,
            Request::Group(GroupRequest::Join { group: Fixed([1; 32]), token: Fixed([2; 16]), entries: vec![] }),
        )
        .await;
    assert!(matches!(r, Ok(Response::Group(GroupResponse::Refused { reason: GroupRefusal::Used, .. }))), "{r:?}");
    disconnected(&c, ia).await;

    // Admitted over a connection opened before: a new one is needed, and then the protocols run.
    c.connect(&a).await;
    ha.accept.store(true, Ordering::Relaxed);
    let r = c.node.request(ia, admit()).await;
    assert!(matches!(r, Ok(Response::Group(GroupResponse::Admitted { fresh: true }))), "{r:?}");
    c.node.disconnect(ia);
    disconnected(&c, ia).await;
    c.connect(&a).await;
    let r = c.node.request(ia, have()).await;
    assert!(matches!(r, Ok(Response::Have(HaveResponse::Have { .. }))), "{r:?}");
    let r = c.node.request(ia, admit()).await;
    assert!(matches!(r, Ok(Response::Group(GroupResponse::Admitted { fresh: false }))), "{r:?}");

    // A peer no longer admitted, on a new connection: no peer protocol again.
    assert_eq!(ha.gate.set([ib].into_iter().collect()), vec![ic]);
    ha.accept.store(false, Ordering::Relaxed);
    a.node.disconnect(ic);
    disconnected(&a, ic).await;
    c.connect(&a).await;
    let r = c.node.request(ia, have()).await;
    assert!(matches!(r, Err(RequestError::Unsupported)), "{r:?}");

    // A public node does not speak `/szn/group/1`, and a group node keeps no DHT routing table, even after meeting
    // a Kademlia server.
    let p = TestNode::builder(net, "grp-pub").kad_server().start().await;
    let r = p.node.request(ia, admit()).await;
    assert!(matches!(r, Err(RequestError::Unsupported)), "{r:?}");
    a.connect(&p).await;
    p.connect(&a).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(a.node.routing_peers().await.unwrap(), 0);
    assert_eq!(p.node.routing_peers().await.unwrap(), 0, "a group node is no Kademlia server");
    let r = a.node.request(p.id(), have()).await;
    // A's own protocols do not run with P either (the request finds no connection that runs them).
    assert!(matches!(r, Err(RequestError::Dial | RequestError::Unsupported)), "A admits only B: {r:?}");

    for n in [a, nb, c, p] {
        n.stop().await;
    }
}

/// A publicly reachable group node offers its relay to admitted peers only.
async fn relay_scenario(net: Net) {
    let kc = libp2p::identity::Keypair::generate_ed25519();
    let (mr, hr) = mode(&[kc.public().to_peer_id()], false);
    let relay = TestNode::builder(net, "grp-relay").relay_server().group(mr).start().await;
    let circuit = relay.addr().with(Protocol::P2pCircuit);
    // Not admitted: no reservation.
    let (mo, _) = mode(&[relay.id()], false);
    let other =
        TestNode::builder(net, "grp-out").listen_only(vec![net.listen(), circuit.clone()]).group(mo).start().await;
    // Admitted.
    let (mm, _) = mode(&[relay.id()], false);
    let mut b = TestNode::builder(net, "grp-in").listen_only(vec![net.listen(), circuit.clone()]).group(mm);
    b.cfg.keypair = Some(kc);
    let member = b.start().await;
    let t0 = Instant::now();
    while !member.node.listen_addrs().await.unwrap().iter().any(is_relayed) {
        assert!(t0.elapsed() < Duration::from_secs(10), "the member does not listen through the relay");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!other.node.listen_addrs().await.unwrap().iter().any(is_relayed), "a peer not admitted got a reservation");
    let st = relay.node.net_status().await.unwrap();
    assert_eq!(st.relay_reservations, 1, "{st:?}");
    drop(hr);
    for n in [relay, other, member] {
        n.stop().await;
    }
}
