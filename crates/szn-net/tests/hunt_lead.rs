//! Bug hunt (net): reachability after the device moves to another network.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code, unused_imports, unused_macros)]

#[path = "harness/common.rs"]
mod common;

use std::time::{Duration, Instant};

use common::{Net, TestNode};

/// Waits for a relay reservation of `n`; returns how long it took.
async fn reserved(n: &TestNode, within: Duration) -> Result<Duration, String> {
    let t0 = Instant::now();
    loop {
        let st = n.node.net_status().await.unwrap();
        if st.relays.iter().any(|r| r.reserved && r.addr.contains("p2p-circuit")) {
            return Ok(t0.elapsed());
        }
        if t0.elapsed() > within {
            return Err(format!("{:?}", st.relays));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `network_changed` says relay reservations start over, and clears the relays left alone for a while; but the
/// listeners it drops close afterwards, and each close puts its relay back on the 2-minute cooldown: a node behind
/// NAT (a phone on mobile data) has no relay address for 2 minutes after every network change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_reserved_again_after_a_network_change() {
    let net = Net::Quic4;
    let relay = TestNode::builder(net, "hunt-relay-r").relay_server().start().await;
    let mut b = TestNode::builder(net, "hunt-relay-b");
    b.cfg.assume_reachable = false;
    // The relay is the bootstrap peer, dialled again on a network change.
    b.cfg.bootstrap = vec![relay.addr()];
    let hidden = b.start().await;
    assert_eq!(hidden.node.connect(relay.addr()).await.unwrap(), relay.id());
    let first = reserved(&hidden, Duration::from_secs(30)).await.expect("a first reservation");

    hidden.node.network_changed();
    // The relay address goes with the old network. Commands are answered in order, so this one after the change, and
    // before a new reservation could be accepted (a round trip to the relay away). The old reservation is not watched
    // going: its listener closes, and a new one through the same relay is accepted, within a few milliseconds, which a
    // poll of `relays` misses.
    let circuit = |st: &szn_net::NetStatus| st.external_addrs.iter().any(|a| a.contains("p2p-circuit"));
    let st = hidden.node.net_status().await.unwrap();
    assert!(!circuit(&st), "the old relay address stays: {:?}", st.external_addrs);
    // The relay client confirms a circuit address again only for a new reservation (not for a renewal of the old
    // one), and the node asks for one through that relay only once the old listener has closed. REACH_TICK is 10 s:
    // a reservation is back within a few ticks.
    let t0 = Instant::now();
    let again = loop {
        let st = hidden.node.net_status().await.unwrap();
        if circuit(&st) && st.relays.iter().any(|r| r.reserved) {
            break Ok(t0.elapsed());
        }
        if t0.elapsed() > Duration::from_secs(45) {
            break Err(format!("{:?}, external {:?}", st.relays, st.external_addrs));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    hidden.stop().await;
    relay.stop().await;
    let again = again.unwrap_or_else(|relays| panic!("no reservation 45 s after a network change: {relays}"));
    eprintln!("first reservation after {first:?}, again {again:?} after the network change");
}

/// Serving switched off drops the relay reservations; switched on again soon after (a phone back on Wi-Fi a minute
/// after leaving it), the node reserves again at once: a relay it dropped itself is not left alone for 2 minutes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relay_reserved_again_after_serving_off_and_on() {
    let net = Net::Quic4;
    let relay = TestNode::builder(net, "hunt-relay-r2").relay_server().start().await;
    let mut b = TestNode::builder(net, "hunt-relay-b2");
    b.cfg.assume_reachable = false;
    b.cfg.bootstrap = vec![relay.addr()];
    let hidden = b.start().await;
    assert_eq!(hidden.node.connect(relay.addr()).await.unwrap(), relay.id());
    reserved(&hidden, Duration::from_secs(30)).await.expect("a first reservation");

    hidden.node.set_switches(szn_net::SwitchState { serving: false, ..Default::default() });
    let t0 = Instant::now();
    while !hidden.node.net_status().await.unwrap().relays.is_empty() {
        assert!(t0.elapsed() < Duration::from_secs(10), "the reservation stays with serving off");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    hidden.node.set_switches(szn_net::SwitchState::default());
    let again = reserved(&hidden, Duration::from_secs(45)).await;
    hidden.stop().await;
    relay.stop().await;
    let again = again.unwrap_or_else(|relays| panic!("no reservation 45 s after serving again: {relays}"));
    eprintln!("reserved again {again:?} after serving again");
}

/// Waits until `n` has (or has not) a confirmed external address other than a relay circuit; returns how long it
/// took.
async fn confirmed(n: &TestNode, want: bool, within: Duration) -> Result<Duration, String> {
    let t0 = Instant::now();
    loop {
        let st = n.node.net_status().await.unwrap();
        if st.external_addrs.iter().any(|a| !a.contains("p2p-circuit")) == want {
            return Ok(t0.elapsed());
        }
        if t0.elapsed() > within {
            return Err(format!(
                "external {:?}, candidates {:?}, tests {:?}",
                st.external_addrs, st.candidates, st.autonat
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `network_changed` forgets the confirmed addresses and says AutoNAT starts over, but libp2p's AutoNAT clients keep
/// every candidate's verdict: a candidate tested once is never tested again. Back on a network it was on before (home
/// Wi-Fi after mobile data, with the same IPv6 address or forwarded port), the node never confirms its address again
/// until it restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn address_confirmed_again_after_returning_to_a_network() {
    let net = Net::Quic4;
    let server = TestNode::start(net, "hunt-nat-s").await;
    let mut b = TestNode::builder(net, "hunt-nat-b");
    b.cfg.assume_reachable = false;
    b.cfg.bootstrap = vec![server.addr()];
    let n = b.start().await;
    let first = confirmed(&n, true, Duration::from_secs(60)).await.expect("AutoNAT confirms the address");

    n.node.network_changed();
    confirmed(&n, false, Duration::from_secs(10)).await.expect("the address is forgotten");
    let again = confirmed(&n, true, Duration::from_secs(60)).await;
    n.stop().await;
    server.stop().await;
    let again = again.unwrap_or_else(|s| panic!("not confirmed again 60 s after the network change: {s}"));
    eprintln!("confirmed after {first:?}, again {again:?} after the network change");
}
