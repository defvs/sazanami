//! The DHT (SPEC §8): provider records through the SQLite record store, 20 per key (older providers kept), the caps
//! per peer and per address, budget eviction, the announce budget's order, and provides that reached no peer made again.
//!
//! One node runs Kademlia in server mode; the providers run in client mode, so their `AddProvider` goes to it.

use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use szn_model::{Announce, FeedClass, PublicKey, TocId, VersionId};
use szn_net::limits::{KEYS_PER_IP, KEYS_PER_PEER, PROVIDERS_PER_KEY};
use szn_net::records::StoreStats;
use szn_net::wire::HaveRequest;
use szn_net::{DhtKey, Request};

use crate::common::*;
use crate::over_all_nets;

over_all_nets!(twenty_per_key, replacement_scenario);
over_all_nets!(caps_per_peer_and_ip, caps_scenario);
over_all_nets!(budget_eviction, budget_scenario);
over_all_nets!(announce_order, announce_order_scenario);
over_all_nets!(missed_provides_again, missed_scenario);

async fn provider(net: Net, name: &str, k: &TestNode, per_hour: u32, announces: Vec<Announce>) -> TestNode {
    let p = TestNode::builder(net, name).kad_client().per_hour(per_hour).start().await;
    *p.announces.announces.lock().unwrap() = announces;
    p.connect(k).await;
    p
}

async fn peer_keys(k: &TestNode, p: PeerId) -> u64 {
    k.node.with_record_store(move |s| s.keys_of_peer(&p)).await.unwrap()
}

async fn stats(k: &TestNode) -> StoreStats {
    k.node.with_record_store(|s| s.stats()).await.unwrap()
}

/// Waits until `p` has provided `n` keys and `k` has handled each (stored, refused or evicted since `before`, the
/// stats taken before `p` started); returns the count stored. The limits only stop a hang: thousands of provides
/// take about 5 s, but several times longer when the disk is busy (SQLite's checkpoints wait on fsync), and a
/// provide that reached no peer is made again at the announcer's next run.
async fn settle(k: &TestNode, p: &TestNode, n: u64, before: StoreStats) -> u64 {
    let t0 = Instant::now();
    until("all keys provided", Duration::from_secs(300), || async {
        p.node.announce_status().is_some_and(|s| s.provided.len() as u64 >= n && s.in_flight == 0)
    })
    .await;
    let provided_in = t0.elapsed();
    let id = p.id();
    let t1 = Instant::now();
    loop {
        let st = stats(k).await;
        let mine = peer_keys(k, id).await;
        let handled = mine + (st.refused - before.refused) + (st.evicted - before.evicted);
        if handled >= n {
            return mine;
        }
        assert!(
            t1.elapsed() < Duration::from_secs(120),
            "{handled} of {n} records handled 120 s after the provides ({mine} stored, {st:?}; provides took \
             {provided_in:?})"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn tocs(seed: u32, n: u32) -> Vec<Announce> {
    (0..n)
        .map(|i| Announce::Toc(TocId(*blake3::hash(&[seed.to_le_bytes(), i.to_le_bytes()].concat()).as_bytes())))
        .collect()
}

/// 22 providers of the mirror key, one after the other: the first 20 records stay, and the last two are refused (a
/// full key keeps its older providers, SPEC §8). All are on this machine, which may hold every place of a key.
async fn replacement_scenario(net: Net) {
    let k = TestNode::builder(net, "repl-k").kad_server().start().await;
    let key = DhtKey::mirror();
    let mut ps = Vec::new();
    for i in 0..22 {
        let before = stats(&k).await;
        let p = provider(net, &format!("repl-p{i}"), &k, 300, vec![Announce::Mirror]).await;
        let id = p.id();
        if i < PROVIDERS_PER_KEY {
            until("the record is stored", Duration::from_secs(30), || async {
                k.node
                    .with_record_store(move |s| s.remote_providers(&key.0).iter().any(|(q, _)| *q == id))
                    .await
                    .unwrap()
            })
            .await;
        } else {
            until("the record is refused", Duration::from_secs(30), || async {
                stats(&k).await.refused > before.refused
            })
            .await;
        }
        ps.push(p);
    }
    let stored = k.node.with_record_store(move |s| s.remote_providers(&key.0)).await.unwrap();
    assert_eq!(stored.len(), PROVIDERS_PER_KEY);
    for (i, p) in ps.iter().enumerate() {
        assert_eq!(stored.iter().any(|(q, _)| *q == p.id()), i < PROVIDERS_PER_KEY, "provider {i}");
    }
    assert!(stored.iter().all(|(_, addrs)| !addrs.is_empty()));
    // Another node finds providers of the key through the DHT, with addresses to dial.
    let f = TestNode::builder(net, "repl-f").kad_client().start().await;
    f.connect(&k).await;
    until("routing", Duration::from_secs(10), || async { f.node.routing_peers().await.unwrap() > 0 }).await;
    let found = f.node.find_providers(key, Duration::from_secs(10)).await;
    assert!(found.len() >= PROVIDERS_PER_KEY, "{} providers found", found.len());
    assert!(found.iter().all(|p| !f.node.addresses_of(p).is_empty()));
    for p in ps {
        p.stop().await;
    }
    f.stop().await;
    k.stop().await;
}

/// A peer announcing 2,001 keys gets 2,000 stored; peers on the same IP stop at 10,000 keys together.
async fn caps_scenario(net: Net) {
    let k = TestNode::builder(net, "caps-k").kad_server().start().await;
    let before = stats(&k).await;
    let p0 = provider(net, "caps-p0", &k, 100_000, tocs(0, 2_001)).await;
    assert_eq!(settle(&k, &p0, 2_001, before).await, KEYS_PER_PEER);
    assert_eq!(stats(&k).await.refused, 1);
    let mut ps = vec![p0];
    for i in 1..=4 {
        let before = stats(&k).await;
        let p = provider(net, &format!("caps-p{i}"), &k, 100_000, tocs(i, 2_000)).await;
        assert_eq!(settle(&k, &p, 2_000, before).await, 2_000);
        ps.push(p);
    }
    let ip = net.ip();
    assert_eq!(k.node.with_record_store(move |s| s.keys_of_ip(ip)).await.unwrap(), KEYS_PER_IP);
    let before = stats(&k).await;
    let p5 = provider(net, "caps-p5", &k, 100_000, tocs(5, 2_000)).await;
    assert_eq!(settle(&k, &p5, 2_000, before).await, 0, "the IP has 10,000 keys already");
    assert_eq!(k.node.with_record_store(move |s| s.keys_of_ip(ip)).await.unwrap(), KEYS_PER_IP);
    let st = stats(&k).await;
    assert_eq!((st.records, st.refused), (KEYS_PER_IP, 2_001));
    eprintln!("[{}] caps: {st:?}", net.name());
    ps.push(p5);
    for p in ps {
        p.stop().await;
    }
    k.stop().await;
}

/// Over its byte budget the store evicts the records stored last.
async fn budget_scenario(net: Net) {
    let budget = 20_000;
    let k = TestNode::builder(net, "budget-k").kad_server().budget(budget).start().await;
    let before = stats(&k).await;
    let p = provider(net, "budget-p", &k, 100_000, tocs(9, 300)).await;
    settle(&k, &p, 300, before).await;
    let st = stats(&k).await;
    assert!(st.bytes <= budget, "{st:?}");
    assert!(st.evicted > 0 && st.records < 300, "{st:?}");
    assert_eq!(st.records + st.evicted, 300);
    eprintln!("[{}] budget {budget}: {st:?}", net.name());
    p.stop().await;
    k.stop().await;
}

/// At 2 announces an hour the budget keeps 44 keys, dropping in §8 order, and the first step provides only the
/// mirror key.
async fn announce_order_scenario(net: Net) {
    let k = TestNode::builder(net, "order-k").kad_server().start().await;
    let mut announces = vec![Announce::Feed { author: PublicKey([1; 32]), class: FeedClass::Own }, Announce::Mirror];
    let other: Vec<Announce> =
        (0..10u8).map(|i| Announce::Feed { author: PublicKey([100 + i; 32]), class: FeedClass::Other }).collect();
    let followed: Vec<Announce> =
        (0..10u8).map(|i| Announce::Feed { author: PublicKey([50 + i; 32]), class: FeedClass::Followed }).collect();
    let versions: Vec<Announce> =
        (0..30u64).map(|i| Announce::Version { id: VersionId([i as u8; 32]), last_used_ms: 1_000 + i }).collect();
    announces.extend(other.iter().copied());
    announces.extend(versions.iter().copied());
    announces.extend(tocs(1, 10));
    announces.extend(followed.iter().copied());
    let p = provider(net, "order-p", &k, 2, announces).await;
    until("a plan", Duration::from_secs(30), || async {
        p.node.announce_status().is_some_and(|s| !s.provided.is_empty())
    })
    .await;
    let st = p.node.announce_status().unwrap();
    assert_eq!(st.plan.kept.len(), 44);
    assert_eq!(st.plan.dropped.len(), 62 - 44);
    let kept: Vec<Announce> = st.plan.kept.iter().map(|(_, a)| *a).collect();
    assert_eq!(kept[0], Announce::Mirror);
    assert_eq!(kept[1], Announce::Feed { author: PublicKey([1; 32]), class: FeedClass::Own });
    assert!(kept[2..12].iter().all(|a| matches!(a, Announce::Toc(_))));
    let v: Vec<u64> = kept[12..42]
        .iter()
        .map(|a| match a {
            Announce::Version { last_used_ms, .. } => *last_used_ms,
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(v.windows(2).all(|w| w[0] > w[1]), "versions most recently used first");
    assert!(kept[42..].iter().all(|a| followed.contains(a)));
    let dropped: Vec<Announce> = st.plan.dropped.iter().map(|(_, a)| *a).collect();
    assert_eq!(dropped.iter().filter(|a| followed.contains(a)).count(), 8);
    assert!(other.iter().all(|a| dropped.contains(a)), "other feeds go first");
    tokio::time::sleep(Duration::from_secs(1)).await;
    let st = p.node.announce_status().unwrap();
    let provided: Vec<DhtKey> = st.provided.keys().copied().collect();
    assert_eq!(provided, vec![DhtKey::mirror()], "a bucket of 1 at 2 an hour, the mirror key first");
    let key = DhtKey::mirror();
    let id = p.id();
    until("the mirror record", Duration::from_secs(30), || async {
        k.node.with_record_store(move |s| s.remote_providers(&key.0).iter().any(|(q, _)| *q == id)).await.unwrap()
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(peer_keys(&k, p.id()).await, 1, "one provide this hour so far");
    p.stop().await;
    k.stop().await;
}

/// Provides that reached no peer (the only one stopped) are not counted as done: the keys are provided again once a
/// peer answers.
async fn missed_scenario(net: Net) {
    let k1 = TestNode::builder(net, "missed-k1").kad_server().start().await;
    let p = provider(net, "missed-p", &k1, 100_000, Vec::new()).await;
    until("routing", Duration::from_secs(10), || async { p.node.routing_peers().await.unwrap() > 0 }).await;
    k1.stop().await;
    *p.announces.announces.lock().unwrap() = tocs(7, 20);
    // A run provides all 20 keys at once (the bucket holds 8,333); a key missing afterwards was forgotten.
    until("a provide that reached no peer", Duration::from_secs(60), || async {
        p.node.announce_status().is_some_and(|s| s.plan.kept.len() == 20 && s.provided.len() < 20)
    })
    .await;
    let k2 = TestNode::builder(net, "missed-k2").kad_server().start().await;
    let before = stats(&k2).await;
    p.connect(&k2).await;
    assert_eq!(settle(&k2, &p, 20, before).await, 20);
    p.stop().await;
    k2.stop().await;
}

/// Forwards every TCP connection to `port` on 127.0.0.1 to `to`; returns how many came.
fn proxy(port: u16, to: u16) -> Arc<AtomicUsize> {
    let l = TcpListener::bind(("127.0.0.1", port)).expect("the old node's port is free");
    let n = Arc::new(AtomicUsize::new(0));
    let count = n.clone();
    std::thread::spawn(move || {
        for a in l.incoming().flatten() {
            count.fetch_add(1, Ordering::Relaxed);
            let Ok(b) = TcpStream::connect(("127.0.0.1", to)) else { continue };
            for (mut from, mut into) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut into);
                    let _ = into.flush();
                    let _ = into.shutdown(std::net::Shutdown::Write);
                });
            }
        }
    });
    n
}

fn tcp_port(a: &Multiaddr) -> u16 {
    a.iter().find_map(|p| if let Protocol::Tcp(port) = p { Some(port) } else { None }).unwrap()
}

/// Many-node hunt NODES-6: a node restored from a backup answers at its old address with a new peer ID (the peer key
/// is not in the backup), while provider records give its old ID there for up to 48 h. Once a dial of the old ID gets
/// the new one, lookups no longer return the old ID nor dial it, and a feed sync with it fails without a dial. Before,
/// every lookup (each feed of each sync round) returned the old ID and dialled it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restored_providers_old_id_is_not_dialled_again() {
    let net = Net::Tcp4;
    let k = TestNode::builder(net, "moved-k").kad_server().start().await;
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut ob = TestNode::builder(net, "moved-old").kad_client();
    ob.cfg.listen = vec![format!("/ip4/127.0.0.1/tcp/{port}").parse().unwrap()];
    let old = ob.start().await;
    let author = PublicKey([7; 32]);
    *old.announces.announces.lock().unwrap() = vec![Announce::Feed { author, class: FeedClass::Own }];
    old.connect(&k).await;
    let key = DhtKey::feed(&author);
    let old_id = old.id();
    until("the old ID's record", Duration::from_secs(60), || async {
        k.node.with_record_store(move |s| s.remote_providers(&key.0).iter().any(|(q, _)| *q == old_id)).await.unwrap()
    })
    .await;
    old.stop().await;
    let new = TestNode::start(net, "moved-new").await;
    let dials = proxy(port, tcp_port(&new.addr()));

    // The lookups of a few sync rounds, each with the time its dials take.
    let mut returned = Vec::new();
    for _ in 0..5 {
        returned.push(k.node.find_providers(key, Duration::from_secs(5)).await.contains(&old_id));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let before_sync = dials.load(Ordering::Relaxed);
    let have = Request::Have(HaveRequest::Have { version: None, pcm_ids: vec![], blobs: None });
    let r = k.node.request(old_id, have).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = dials.load(Ordering::Relaxed);
    eprintln!("lookups returned the old ID: {returned:?}; {before_sync} dials of it, {after} after a request");
    assert!(r.is_err(), "{r:?}");
    assert!(returned.iter().skip(1).all(|r| !r), "only the first lookup returns the old ID: {returned:?}");
    assert!(before_sync <= 2, "{before_sync} dials of the old ID in 5 lookups");
    assert_eq!(after, before_sync, "a request to the old ID dials it again");
    new.stop().await;
    k.stop().await;
}

/// Many-node hunt NODES-10: the same restore, seen from a node that does not hold the old ID's record itself but looks
/// the key up (a feed it replicates, every sync round). The record comes in another node's answer, with the address
/// the restored node now answers at, and Kademlia's query asks the providers it lists as peers of the query, at those
/// addresses, which live in the query only. Once a dial there found the new ID, the later lookups no longer dial it.
/// Before, every lookup dialled the old ID once: the moved mark was in the address book and the routing table only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn old_id_in_others_answers_is_not_dialled_again() {
    let net = Net::Tcp4;
    let k = TestNode::builder(net, "moved2-k").kad_server().start().await;
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut ob = TestNode::builder(net, "moved2-old").kad_client();
    ob.cfg.listen = vec![format!("/ip4/127.0.0.1/tcp/{port}").parse().unwrap()];
    let old = ob.start().await;
    let author = PublicKey([8; 32]);
    *old.announces.announces.lock().unwrap() = vec![Announce::Feed { author, class: FeedClass::Own }];
    old.connect(&k).await;
    let key = DhtKey::feed(&author);
    let old_id = old.id();
    until("the old ID's record", Duration::from_secs(60), || async {
        k.node.with_record_store(move |s| s.remote_providers(&key.0).iter().any(|(q, _)| *q == old_id)).await.unwrap()
    })
    .await;
    old.stop().await;
    let new = TestNode::start(net, "moved2-new").await;
    let dials = proxy(port, tcp_port(&new.addr()));
    let f = TestNode::builder(net, "moved2-f").kad_client().start().await;
    f.connect(&k).await;
    until("F's routing table", Duration::from_secs(10), || async { f.node.routing_peers().await.unwrap() > 0 }).await;

    let mut each = Vec::new();
    for _ in 0..5 {
        let before = dials.load(Ordering::Relaxed);
        let found = f.node.find_providers(key, Duration::from_secs(5)).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        each.push((dials.load(Ordering::Relaxed) - before, found.contains(&old_id)));
    }
    let n = dials.load(Ordering::Relaxed);
    eprintln!("per lookup (dials of the old ID, returned it): {each:?}; {n} dials in all");
    assert!(each.iter().skip(1).all(|(_, r)| !r), "only the first lookup returns the old ID: {each:?}");
    assert!(n <= 2, "{n} dials of the old ID in 5 lookups: {each:?}");
    f.stop().await;
    new.stop().await;
    k.stop().await;
}

/// Forwards every TCP connection to `to` on 127.0.0.1, each chunk `delay` late (a slow path); returns the port.
fn slow_proxy(to: u16, delay: Duration) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for a in l.incoming().flatten() {
            let Ok(b) = TcpStream::connect(("127.0.0.1", to)) else { continue };
            for (mut from, mut into) in [(a.try_clone().unwrap(), b.try_clone().unwrap()), (b, a)] {
                std::thread::spawn(move || {
                    let mut buf = [0u8; 65536];
                    loop {
                        let n = match std::io::Read::read(&mut from, &mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        std::thread::sleep(delay);
                        if into.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = into.shutdown(std::net::Shutdown::Write);
                });
            }
        }
    });
    port
}

/// Many-node hunt NODES-7, the owner's option (a): a sync round's lookup takes the providers found until a grace after
/// the first, without waiting for the rest of the query, which goes on; the providers it finds later come with the
/// next lookup of the key. F holds P1's record; P2's is at K, which answers F 300 ms late (each chunk, a slow path).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lookup_takes_what_came_within_its_grace_and_keeps_the_rest() {
    let net = Net::Tcp4;
    let f = TestNode::builder(net, "grace-f").kad_server().start().await;
    let k = TestNode::builder(net, "grace-k").kad_server().start().await;
    let author = PublicKey([9; 32]);
    let key = DhtKey::feed(&author);
    let feed = vec![Announce::Feed { author, class: FeedClass::Own }];
    let p1 = provider(net, "grace-p1", &f, 100, feed.clone()).await;
    let p2 = provider(net, "grace-p2", &k, 100, feed).await;
    for (n, p) in [(&f, p1.id()), (&k, p2.id())] {
        until("the record", Duration::from_secs(60), || async {
            n.node.with_record_store(move |s| s.remote_providers(&key.0).iter().any(|(q, _)| *q == p)).await.unwrap()
        })
        .await;
    }
    let slow = slow_proxy(tcp_port(&k.addr()), Duration::from_millis(300));
    let via: Multiaddr = format!("/ip4/127.0.0.1/tcp/{slow}/p2p/{}", k.id()).parse().unwrap();
    assert_eq!(f.node.connect(via).await.expect("connects through the slow path"), k.id());
    until("K in F's routing table", Duration::from_secs(30), || async { f.node.routing_peers().await.unwrap() > 0 })
        .await;

    let (wait, grace) = (Duration::from_secs(10), Duration::from_millis(100));
    let t0 = Instant::now();
    let ids = |found: Vec<(PeerId, _)>| found.into_iter().map(|(p, _)| p).collect::<Vec<_>>();
    let first = ids(f.node.find_providers_soon(key, wait, wait, grace).await);
    let took = t0.elapsed();
    // K's answer comes meanwhile.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let t1 = Instant::now();
    let second = ids(f.node.find_providers_soon(key, wait, wait, grace).await);
    let took2 = t1.elapsed();
    eprintln!("first lookup {took:?}: {first:?}; second {took2:?}: {second:?}; P1 {} P2 {}", p1.id(), p2.id());
    assert_eq!(first, vec![p1.id()], "within the grace, only F's own record");
    assert!(took < Duration::from_secs(1), "the first lookup waited for K: {took:?}");
    assert!(second.contains(&p1.id()) && second.contains(&p2.id()), "the late provider comes next: {second:?}");
    assert!(took2 < Duration::from_secs(1), "the second lookup waited for K: {took2:?}");
    for n in [p1, p2, k, f] {
        n.stop().await;
    }
}
