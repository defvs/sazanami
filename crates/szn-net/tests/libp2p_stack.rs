//! Proves the pinned rust-libp2p has every piece SPEC §8–§9 needs, wired the way szn-net will use them: a swarm over
//! TCP and QUIC (plus DNS) with Noise and Yamux, the relay client transport, and a behaviour with identify, ping,
//! mDNS, relay client and server, DCUtR, AutoNAT v2 client and server, UPnP, Kademlia on `/szn/kad/1` with a custom
//! `RecordStore`, and request-response with the CBOR codec. Two local nodes connect over QUIC, exchange a CBOR
//! request, and one announces a provider record that lands in the other's custom store.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
// The NetworkBehaviour derive emits unreachable code for handlers whose `FromBehaviour` is `Infallible` (ping,
// AutoNAT v2) under this compiler.
#![allow(unreachable_code)]

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::StreamExt;
use libp2p::kad::store::{MemoryStore, RecordStore};
use libp2p::kad::{ProviderRecord, Record, RecordKey};
use libp2p::request_response::{self, ProtocolSupport};
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{
    Multiaddr, PeerId, StreamProtocol, Swarm, SwarmBuilder, autonat, dcutr, identify, kad, mdns, noise, ping, relay,
    tcp, upnp, yamux,
};
use rand::rngs::StdRng;
use serde::{Deserialize, Serialize};

/// A stand-in for szn-net's SQLite record store: delegates to the in-memory store and counts provider records.
struct CountingStore {
    inner: MemoryStore,
    providers_added: Arc<AtomicUsize>,
}

impl RecordStore for CountingStore {
    type RecordsIter<'a> = <MemoryStore as RecordStore>::RecordsIter<'a>;
    type ProvidedIter<'a> = <MemoryStore as RecordStore>::ProvidedIter<'a>;

    fn get(&self, k: &RecordKey) -> Option<Cow<'_, Record>> {
        self.inner.get(k)
    }
    fn put(&mut self, r: Record) -> kad::store::Result<()> {
        self.inner.put(r)
    }
    fn remove(&mut self, k: &RecordKey) {
        self.inner.remove(k)
    }
    fn records(&self) -> Self::RecordsIter<'_> {
        self.inner.records()
    }
    fn add_provider(&mut self, record: ProviderRecord) -> kad::store::Result<()> {
        self.providers_added.fetch_add(1, Ordering::SeqCst);
        self.inner.add_provider(record)
    }
    fn providers(&self, key: &RecordKey) -> Vec<ProviderRecord> {
        self.inner.providers(key)
    }
    fn provided(&self) -> Self::ProvidedIter<'_> {
        self.inner.provided()
    }
    fn remove_provider(&mut self, k: &RecordKey, p: &PeerId) {
        self.inner.remove_provider(k, p)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Ping {
    session: u64,
    #[serde(with = "serde_bytes_vec")]
    payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Pong {
    session: u64,
    len: u32,
}

mod serde_bytes_vec {
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(v)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Vec<u8>;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E>(self, v: &[u8]) -> Result<Vec<u8>, E> {
                Ok(v.to_vec())
            }
        }
        d.deserialize_bytes(V)
    }
}

#[derive(NetworkBehaviour)]
struct Behaviour {
    relay_client: relay::client::Behaviour,
    relay_server: relay::Behaviour,
    identify: identify::Behaviour,
    ping: ping::Behaviour,
    mdns: mdns::tokio::Behaviour,
    dcutr: dcutr::Behaviour,
    autonat_client: autonat::v2::client::Behaviour<StdRng>,
    autonat_server: autonat::v2::server::Behaviour<StdRng>,
    upnp: upnp::tokio::Behaviour,
    kad: kad::Behaviour<CountingStore>,
    feed: request_response::cbor::Behaviour<Ping, Pong>,
}

fn node(providers_added: Arc<AtomicUsize>) -> Swarm<Behaviour> {
    SwarmBuilder::with_new_identity()
        .with_tokio()
        .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
        .unwrap()
        .with_quic()
        .with_dns()
        .unwrap()
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .unwrap()
        .with_behaviour(|key, relay_client| {
            let id = key.public().to_peer_id();
            let store = CountingStore { inner: MemoryStore::new(id), providers_added };
            let kad_config = kad::Config::new(StreamProtocol::new("/szn/kad/1"));
            let mut kad = kad::Behaviour::with_config(id, store, kad_config);
            kad.set_mode(Some(kad::Mode::Server));
            Behaviour {
                relay_client,
                relay_server: relay::Behaviour::new(id, relay::Config::default()),
                identify: identify::Behaviour::new(identify::Config::new("/szn/id/1".into(), key.public())),
                ping: ping::Behaviour::default(),
                mdns: mdns::tokio::Behaviour::new(mdns::Config::default(), id).unwrap(),
                dcutr: dcutr::Behaviour::new(id),
                autonat_client: autonat::v2::client::Behaviour::new(
                    rand::make_rng::<StdRng>(),
                    autonat::v2::client::Config::default(),
                ),
                autonat_server: autonat::v2::server::Behaviour::new(rand::make_rng::<StdRng>()),
                upnp: upnp::tokio::Behaviour::default(),
                kad,
                feed: request_response::cbor::Behaviour::new(
                    [(StreamProtocol::new("/szn/test/1"), ProtocolSupport::Full)],
                    request_response::Config::default(),
                ),
            }
        })
        .unwrap()
        .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(30)))
        .build()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_nodes_over_quic() {
    let a_providers = Arc::new(AtomicUsize::new(0));
    let mut a = node(a_providers.clone());
    let mut b = node(Arc::new(AtomicUsize::new(0)));
    a.listen_on("/ip4/127.0.0.1/udp/0/quic-v1".parse().unwrap()).unwrap();
    a.listen_on("/ip4/127.0.0.1/tcp/0".parse().unwrap()).unwrap();

    let a_addr: Multiaddr = loop {
        if let SwarmEvent::NewListenAddr { address, .. } = a.select_next_some().await
            && address.to_string().contains("quic-v1")
        {
            break address;
        }
    };
    let a_id = *a.local_peer_id();
    b.behaviour_mut().kad.add_address(&a_id, a_addr.clone());
    b.dial(a_addr).unwrap();

    let key = RecordKey::new(&b"szn/v1/mirror");
    let mut sent = false;
    let mut providing = false;
    let mut got_pong = false;
    let deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(deadline);
    while !(got_pong && a_providers.load(Ordering::SeqCst) > 0) {
        tokio::select! {
            _ = &mut deadline => panic!("timed out: pong {got_pong}, providers {}", a_providers.load(Ordering::SeqCst)),
            ev = a.select_next_some() => {
                if let SwarmEvent::Behaviour(BehaviourEvent::Feed(request_response::Event::Message {
                    message: request_response::Message::Request { request, channel, .. }, ..
                })) = ev {
                    let pong = Pong { session: request.session, len: request.payload.len() as u32 };
                    a.behaviour_mut().feed.send_response(channel, pong).unwrap();
                }
            }
            ev = b.select_next_some() => match ev {
                SwarmEvent::ConnectionEstablished { peer_id, .. } if peer_id == a_id && !sent => {
                    b.behaviour_mut().feed.send_request(&a_id, Ping { session: 7, payload: vec![1, 2, 3] });
                    sent = true;
                    if !providing {
                        b.behaviour_mut().kad.start_providing(key.clone()).unwrap();
                        providing = true;
                    }
                }
                SwarmEvent::Behaviour(BehaviourEvent::Feed(request_response::Event::Message {
                    message: request_response::Message::Response { response, .. }, ..
                })) => {
                    assert_eq!(response, Pong { session: 7, len: 3 });
                    got_pong = true;
                }
                _ => {}
            },
        }
    }
}
