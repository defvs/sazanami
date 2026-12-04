//! Regression tests for the transfer findings of the security review (H8, H11, M12, M13, M15): uploads, downloads,
//! `Have` peers and the provider record store, on local nodes. Some need more loopback addresses than 127.0.0.1
//! (Linux has all of 127.0.0.0/8); they are skipped where the system has only that one.

#![allow(dead_code, unused_imports, unused_macros)]

#[path = "harness/common.rs"]
mod common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::*;
use libp2p::kad::{ProviderRecord, RecordKey};
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use szn_model::{Announce, TocId};
use szn_net::origin::AddrKey;
use szn_net::records::{AddOutcome, Clock, ProviderStore};
use szn_net::wire::{AudioRequest, Fixed};
use szn_net::{Request, Response};

/// Whether this system can bind `ip` (127.0.0.2 and up are loopback on Linux, not on macOS).
fn can_bind(ip: IpAddr) -> bool {
    std::net::TcpListener::bind((ip, 0)).is_ok()
}

/// A TCP node listening on `ip` (its outgoing connections come from it too).
fn node_on(ip: Ipv4Addr, name: &str) -> Builder {
    let mut b = TestNode::builder(Net::Tcp4, name);
    b.cfg.listen = vec![format!("/ip4/{ip}/tcp/0").parse().unwrap()];
    b
}

fn store(name: &str) -> (tempfile::TempDir, ProviderStore) {
    let dir = tempdir(name);
    let clock: Clock = Arc::new(|| 1_796_126_400_000);
    let s = ProviderStore::open(&dir.path().join("net.sqlite"), PeerId::random(), 1_000_000_000, clock).unwrap();
    (dir, s)
}

fn v4(a: u8, b: u8, c: u8, d: u8) -> Option<AddrKey> {
    Some(AddrKey::of_ip(IpAddr::V4(Ipv4Addr::new(a, b, c, d))))
}

// ---------------------------------------------------------------------------------------------------------------
// M15: the provider record store

/// Security review M15: records from one address under new peer IDs cannot push out a key's providers. Before the
/// fix, a median of 66 such records (30 to 111 over 20 runs) replaced all 20 honest providers.
#[test]
fn m15_new_peer_ids_do_not_replace_providers() {
    let (_d, mut s) = store("m15-replace");
    let key = RecordKey::new(blake3::hash(b"a version key").as_bytes());
    let addr: Multiaddr = "/ip4/198.51.100.1/tcp/4001".parse().unwrap();
    let rec = |p: PeerId| ProviderRecord::new(key.clone(), p, vec![addr.clone()]);
    let honest: Vec<PeerId> = (0..20).map(|_| PeerId::random()).collect();
    for (i, p) in honest.iter().enumerate() {
        assert_eq!(s.add_remote(&rec(*p), v4(198, 51, 100, i as u8 + 1)).unwrap(), AddOutcome::Added);
    }
    let mut outcomes = std::collections::HashMap::new();
    for _ in 0..1_000 {
        *outcomes.entry(s.add_remote(&rec(PeerId::random()), v4(203, 0, 113, 7)).unwrap()).or_insert(0) += 1;
    }
    let left = s.remote_providers(key.as_ref()).iter().filter(|(p, _)| honest.contains(p)).count();
    eprintln!("M15: 1,000 records from one address under new peer IDs: {outcomes:?}; honest providers left {left}/20");
    assert_eq!(left, 20);
    assert_eq!(outcomes.get(&AddOutcome::KeyFull), Some(&1_000));

    // A key with room: one address gets 2 places, then is refused.
    let other = RecordKey::new(blake3::hash(b"another key").as_bytes());
    let mut got = Vec::new();
    for _ in 0..10 {
        let r = ProviderRecord::new(other.clone(), PeerId::random(), vec![addr.clone()]);
        got.push(s.add_remote(&r, v4(203, 0, 113, 7)).unwrap());
    }
    assert_eq!(got.iter().filter(|o| **o == AddOutcome::Added).count(), 2, "{got:?}");
    assert!(got[2..].iter().all(|o| *o == AddOutcome::KeyAddrCap));
}

/// Security review M15: an IPv6 /64 counts as one address for the 10,000 keys per address. Before the fix, six
/// addresses of one /64 stored 12,000 keys.
#[test]
fn m15_one_ipv6_64_is_one_address() {
    let (_d, mut s) = store("m15-v6");
    let addr: Multiaddr = "/ip6/2001:db8:1:2::1/tcp/4001".parse().unwrap();
    let mut added = 0u32;
    for host in 0..6u16 {
        let ip = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, host + 1));
        let peer = PeerId::random();
        for k in 0..2_000u32 {
            let key = RecordKey::new(blake3::hash(&(u32::from(host) * 10_000 + k).to_le_bytes()).as_bytes());
            let o =
                s.add_remote(&ProviderRecord::new(key, peer, vec![addr.clone()]), Some(AddrKey::of_ip(ip))).unwrap();
            added += (o == AddOutcome::Added) as u32;
        }
    }
    eprintln!("M15: keys stored from six addresses of one IPv6 /64: {added}; {:?}", s.stats());
    assert_eq!(added, 10_000);
    assert_eq!(s.keys_of_ip("2001:db8:1:2::ffff".parse().unwrap()), 10_000);
}

/// Security review M15: provider records that come through a relay count against the relay's address (before the
/// fix they counted against no address at all). The relay listens on 127.0.0.2, the store's node on 127.0.0.1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m15_relayed_records_count_against_the_relay() {
    let relay_ip = Ipv4Addr::new(127, 0, 0, 2);
    if !can_bind(relay_ip.into()) {
        eprintln!("skipped: 127.0.0.2 is not a local address here");
        return;
    }
    let relay = node_on(relay_ip, "m15-relay").relay_server().start().await;
    let mut kb = node_on(Ipv4Addr::LOCALHOST, "m15-k").kad_server();
    kb.cfg.hole_punching = false;
    let k = kb.start().await;
    let mut hb = TestNode::builder(Net::Tcp4, "m15-hidden").kad_client().per_hour(100_000);
    hb.cfg.hole_punching = false;
    let hidden = hb.listen_only(vec![relay.addr().with(Protocol::P2pCircuit)]).start().await;
    let tocs: Vec<Announce> =
        (0..5u32).map(|i| Announce::Toc(TocId(*blake3::hash(&i.to_le_bytes()).as_bytes()))).collect();
    // K reaches the hidden node through the relay only; the hidden node then provides its keys to K over it.
    assert_eq!(k.node.connect(hidden.addr()).await.unwrap(), hidden.id());
    // Until the hidden node has the connection too, its Kademlia would dial K's direct address for the announce.
    let kid = k.id();
    until("the hidden node sees the relayed connection", Duration::from_secs(10), || async {
        hidden.node.connected().await.unwrap().iter().any(|p| p.peer == kid)
    })
    .await;
    hidden.node.add_address(k.id(), k.bare_addr());
    *hidden.announces.announces.lock().unwrap() = tocs;
    hidden.node.announce_now();
    let id = hidden.id();
    until("the hidden node's records are stored", Duration::from_secs(60), || async {
        k.node.with_record_store(move |s| s.keys_of_peer(&id)).await.unwrap() == 5
    })
    .await;
    let conns = k.node.connected().await.unwrap();
    let info = conns.iter().find(|p| p.peer == hidden.id()).expect("connected");
    assert!(info.relayed_only, "the hidden node is reached through the relay only: {info:?}");
    let on_relay = k.node.with_record_store(move |s| s.keys_of_ip(relay_ip.into())).await.unwrap();
    let on_local = k.node.with_record_store(|s| s.keys_of_ip(Ipv4Addr::LOCALHOST.into())).await.unwrap();
    eprintln!(
        "M15: relayed provider records: {on_relay} counted against the relay's address, {on_local} against 127.0.0.1"
    );
    assert_eq!((on_relay, on_local), (5, 0));
    for n in [hidden, k, relay] {
        n.stop().await;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// M12: upload slots

fn piece(pcm: [u8; 32], k: u32) -> Request {
    Request::Audio(AudioRequest::PieceAudio { pcm_id: Fixed(pcm), k })
}

/// Asks `to` for `req()` every `every` until `stop`; returns (served, busy).
fn ask_until(
    from: &TestNode,
    to: PeerId,
    req: impl Fn(u32) -> Request + Send + 'static,
    every: Duration,
    stop: Instant,
) -> tokio::task::JoinHandle<(u32, u32)> {
    let rq = from.node.requester();
    tokio::spawn(async move {
        let (mut served, mut busy, mut i) = (0, 0, 0);
        while Instant::now() < stop {
            match rq.request(to, req(i)).await {
                Ok(x) if x.is_busy() => busy += 1,
                Ok(_) => served += 1,
                Err(e) => panic!("request failed: {e}"),
            }
            i += 1;
            tokio::time::sleep(every).await;
        }
        (served, busy)
    })
}

/// Security review M12: one address alone may use every upload slot, but eight peers on one address cannot keep a
/// peer on another address from getting one, and requests for audio the node does not hold take no slot. Before the
/// fix, eight peer IDs asking about once a second for audio that does not exist held all 8 slots, and an honest peer
/// got `busy` 56 times out of 56 in 20 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m12_upload_slots_are_shared_between_addresses() {
    let (a_ip, h_ip) = (Ipv4Addr::new(127, 0, 0, 2), Ipv4Addr::new(127, 0, 0, 3));
    if !can_bind(a_ip.into()) || !can_bind(h_ip.into()) {
        eprintln!("skipped: 127.0.0.2 and 127.0.0.3 are not local addresses here");
        return;
    }
    let s = TestNode::start(Net::Tcp4, "m12-seeder").await;
    let r = Release::new(41, &[600_000], 2 << 20);
    r.seed(&s);
    let pcm = r.tracks[0].shape.pcm_id.0;
    // The seeder dials the others, so that it sees them at their own addresses: eight on 127.0.0.2, one on
    // 127.0.0.3.
    let mut many = Vec::new();
    for i in 0..8 {
        let a = node_on(a_ip, &format!("m12-a{i}")).start().await;
        s.connect(&a).await;
        many.push(a);
    }
    let h = node_on(h_ip, "m12-honest").start().await;
    s.connect(&h).await;

    // One address alone takes every slot.
    let all = futures::future::join_all(many.iter().map(|a| a.node.request(s.id(), piece(pcm, 0)))).await;
    let served = all.iter().filter(|x| x.as_ref().is_ok_and(|x| !x.is_busy())).count();
    assert_eq!(served, 8, "one address alone may use every slot: {all:?}");

    // The eight keep asking for pieces (and their slots linger between requests); the honest peer asks too.
    let stop = Instant::now() + Duration::from_secs(10);
    let attack: Vec<_> =
        many.iter().map(|a| ask_until(a, s.id(), move |_| piece(pcm, 0), Duration::from_millis(300), stop)).collect();
    let honest = ask_until(&h, s.id(), move |_| piece(pcm, 0), Duration::from_millis(350), stop).await.unwrap();
    let mut theirs = (0, 0);
    for t in attack {
        let (ok, busy) = t.await.unwrap();
        theirs = (theirs.0 + ok, theirs.1 + busy);
    }
    eprintln!(
        "M12: 10 s with eight peers on one address asking for pieces: the honest peer served {} times, busy {}; the \
         eight served {} times, busy {}",
        honest.0, honest.1, theirs.0, theirs.1
    );
    assert!(honest.0 >= 12 && honest.1 <= 2, "the honest peer gets a slot and keeps it: {honest:?}");
    assert!(theirs.0 >= 80, "the eight keep the other slots: {theirs:?}");

    // Requests for audio the seeder does not hold take no slot: the honest peer is never busy. (The slots of the
    // eight linger out first.)
    tokio::time::sleep(Duration::from_millis(3_500)).await;
    let busy_before = s.node.serve_stats().busy_slots.load(Ordering::Relaxed);
    let stop = Instant::now() + Duration::from_secs(5);
    let junk = |i: u32| {
        Request::Audio(AudioRequest::Outboard {
            id: Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes()),
            offset: 0,
            len: 1,
        })
    };
    let attack: Vec<_> = many.iter().map(|a| ask_until(a, s.id(), junk, Duration::from_millis(50), stop)).collect();
    let honest = ask_until(&h, s.id(), move |_| piece(pcm, 0), Duration::from_millis(350), stop).await.unwrap();
    let mut asked = 0;
    for t in attack {
        let (n, busy) = t.await.unwrap();
        assert_eq!(busy, 0);
        asked += n;
    }
    let busy_slots = s.node.serve_stats().busy_slots.load(Ordering::Relaxed) - busy_before;
    eprintln!(
        "M12: 5 s of {asked} requests for audio that does not exist: the honest peer served {} times, busy {}; \
         busy_slots {busy_slots}",
        honest.0, honest.1
    );
    assert!(honest.0 >= 6 && honest.1 == 0 && busy_slots == 0, "{honest:?}");
    for n in many.into_iter().chain([h, s]) {
        n.stop().await;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// H8: answers that are never read

mod unread {
    use std::time::{Duration, Instant};

    use futures::{AsyncRead, AsyncWrite, AsyncWriteExt, StreamExt};
    use libp2p::request_response as rr;
    use libp2p::swarm::SwarmEvent;
    use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
    use libp2p::{StreamProtocol, Swarm, noise, tcp, yamux};
    use szn_net::wire::{AudioRequest, Fixed};

    use super::common::*;

    /// A client side of `/szn/audio/1` that sends requests and never reads an answer.
    #[derive(Clone)]
    struct NeverReads;

    impl rr::Codec for NeverReads {
        type Protocol = StreamProtocol;
        type Request = AudioRequest;
        type Response = ();

        async fn read_request<T: AsyncRead + Unpin + Send>(
            &mut self,
            _: &StreamProtocol,
            _: &mut T,
        ) -> std::io::Result<AudioRequest> {
            Err(std::io::Error::other("this client serves nothing"))
        }

        async fn read_response<T: AsyncRead + Unpin + Send>(
            &mut self,
            _: &StreamProtocol,
            _: &mut T,
        ) -> std::io::Result<()> {
            futures::future::pending::<()>().await;
            Ok(())
        }

        async fn write_request<T: AsyncWrite + Unpin + Send>(
            &mut self,
            _: &StreamProtocol,
            io: &mut T,
            req: AudioRequest,
        ) -> std::io::Result<()> {
            io.write_all(&szn_net::wire::encode(&req)).await?;
            io.close().await
        }

        async fn write_response<T: AsyncWrite + Unpin + Send>(
            &mut self,
            _: &StreamProtocol,
            _: &mut T,
            _: (),
        ) -> std::io::Result<()> {
            Ok(())
        }
    }

    type Client = Swarm<rr::Behaviour<NeverReads>>;

    fn client() -> Client {
        libp2p::SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
            .unwrap()
            .with_behaviour(|_| {
                rr::Behaviour::with_codec(
                    NeverReads,
                    [(StreamProtocol::new("/szn/audio/1"), rr::ProtocolSupport::Outbound)],
                    rr::Config::default()
                        .with_request_timeout(Duration::from_secs(900))
                        .with_max_concurrent_streams(4096),
                )
            })
            .unwrap()
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(900)))
            .build()
    }

    /// Opens `conns` connections from each client to `to`, then sends `n` piece requests from each, eight at a time
    /// every 60 ms; drives the clients for `after` more. Returns the connections that opened.
    async fn flood(
        clients: &mut [Client],
        to: &TestNode,
        conns: usize,
        n: usize,
        pcm: [u8; 32],
        pieces: u32,
        after: Duration,
    ) -> usize {
        for c in clients.iter_mut() {
            for _ in 0..conns {
                c.dial(
                    DialOpts::peer_id(to.id()).addresses(vec![to.bare_addr()]).condition(PeerCondition::Always).build(),
                )
                .unwrap();
            }
        }
        let t0 = Instant::now();
        let mut open = vec![0usize; clients.len()];
        let mut sent = vec![0usize; clients.len()];
        let mut done_at: Option<Instant> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(60));
        loop {
            tokio::select! {
                (ev, i, _) = futures::future::select_all(clients.iter_mut().map(|c| c.select_next_some())) => match ev {
                    SwarmEvent::ConnectionEstablished { .. } => open[i] += 1,
                    SwarmEvent::ConnectionClosed { .. } => open[i] -= 1,
                    _ => {}
                },
                _ = tick.tick() => {
                    for (i, c) in clients.iter_mut().enumerate() {
                        if open[i] >= 1 && sent[i] < n && t0.elapsed() > Duration::from_millis(500) {
                            for _ in 0..8 {
                                let q = AudioRequest::PieceAudio { pcm_id: Fixed(pcm), k: sent[i] as u32 % pieces };
                                c.behaviour_mut().send_request(&to.id(), q);
                                sent[i] += 1;
                            }
                        }
                    }
                    if done_at.is_none() && sent.iter().all(|s| *s >= n) {
                        done_at = Some(Instant::now());
                    }
                    if done_at.is_some_and(|t| t.elapsed() > after) {
                        break;
                    }
                    assert!(t0.elapsed() < Duration::from_secs(90), "{open:?} connections, {sent:?} sent");
                }
            }
        }
        open.iter().sum()
    }

    fn stat(n: &TestNode, f: impl Fn(&szn_net::serve::ServeStats) -> &std::sync::atomic::AtomicU64) -> u64 {
        f(n.node.serve_stats()).load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Security review H8: a peer that reads no answers gets at most 32 made, over any number of connections and
    /// streams, and every peer together stay within the budget of answers not yet sent (64 MiB here), with few
    /// answers made only to be dropped. Before the fix, one peer ID with 4 connections had 384 piece answers (about
    /// 1 MiB each) made and kept: the process grew from 51 to 917 MiB.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn h8_unread_answers_are_bounded() {
        const BUDGET: u64 = 64 << 20;
        let mut b = TestNode::builder(Net::Tcp4, "h8-seeder");
        b.cfg.unsent_budget = BUDGET;
        let s = b.start().await;
        let r = Release::new(52, &[6_000_000], 2 << 20);
        r.seed(&s);
        let pcm = r.tracks[0].shape.pcm_id.0;
        let pieces = r.pieces() as u32 - 2;

        // One peer ID, 4 connections, 384 requests.
        let mut one = vec![client()];
        let conns = flood(&mut one, &s, 4, 384, pcm, pieces, Duration::from_secs(5)).await;
        let made = s.lib.served_count();
        eprintln!(
            "H8: one peer ID, {conns} connections, 384 piece requests, none read: {made} answers made; busy (unsent) \
             {}, unsent peak {} MiB",
            stat(&s, |x| &x.busy_unsent),
            stat(&s, |x| &x.unsent_peak) >> 20
        );
        assert!(made <= 32, "{made} answers made for a peer that reads none");

        // Eight more peer IDs, each under the per-peer count: together they stop at the budget.
        let made0 = s.lib.served_count();
        let mut more: Vec<Client> = (0..8).map(|_| client()).collect();
        flood(&mut more, &s, 1, 30, pcm, pieces, Duration::from_secs(5)).await;
        let peak = stat(&s, |x| &x.unsent_peak);
        let made2 = s.lib.served_count() - made0;
        eprintln!(
            "H8: eight more peer IDs, 30 requests each, none read: {made2} more answers made; unsent peak {:.1} MiB of \
             a 64 MiB budget; busy (unsent) {}",
            peak as f64 / (1 << 20) as f64,
            stat(&s, |x| &x.busy_unsent)
        );
        // A `busy` put in place of an answer that would go over still counts its own size (about 1 KiB each, at most
        // 32 per peer).
        assert!(peak <= BUDGET + (1 << 20), "unsent peak {peak}");
        // What fits in the budget next to the first peer's 32 (about 30), plus at most the 8 requests per peer being
        // answered when it filled (64); not the 240 asked.
        assert!(made2 <= 100, "{made2} answers made");

        // Once they leave, an honest peer is served.
        drop(one);
        drop(more);
        let h = TestNode::start(Net::Tcp4, "h8-honest").await;
        h.connect(&s).await;
        let req = szn_net::Request::Audio(AudioRequest::PieceAudio { pcm_id: Fixed(pcm), k: 0 });
        until("the honest peer is served", Duration::from_secs(30), || async {
            !h.node.request(s.id(), req.clone()).await.unwrap().is_busy()
        })
        .await;
        h.stop().await;
        s.stop().await;
    }
}
