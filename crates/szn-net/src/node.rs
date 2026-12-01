//! The node: the libp2p swarm (TCP and QUIC over IPv4 and IPv6, Noise, Yamux, DNS, relay client and optional relay
//! server, identify, ping, mDNS, DCUtR, AutoNAT v2, UPnP, Kademlia on `/szn/kad/1` with the SQLite record store, and
//! the five request-response protocols of SPEC §9), bootstrap and the peer cache, the announcer, and downloads.
//!
//! The swarm runs in one task. Callers talk to it through [`Requester`] (requests to peers, provider lookups) and
//! [`Node`] (everything else). Inbound requests are answered by [`Server`] off the swarm task.

// The NetworkBehaviour derive emits unreachable code for handlers whose `FromBehaviour` is `Infallible` (ping,
// AutoNAT v2) under this compiler.
#![allow(unreachable_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use libp2p::identity::Keypair;
use libp2p::kad::{self, GetProvidersOk, QueryResult};
use libp2p::request_response::{self as rr, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{ConnectionId, NetworkBehaviour, SwarmEvent};
use libp2p::{
    Multiaddr, PeerId, StreamProtocol, Swarm, SwarmBuilder, autonat, dcutr, identify, mdns, noise, ping, relay, tcp,
    upnp, yamux,
};
use rand::rngs::StdRng;
use szn_model::{Announce, EntryBundle, FindKeys, PublicKey, SignedEntry};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::announce::{self, AnnouncePlan, Announcer};
use crate::download::{self, Ctx, DownloadError, DownloadStats};
use crate::dstore::{DownloadId, DownloadInfo, DownloadSpec, DownloadState, DownloadStore, free_space};
use crate::feed::{self, SyncError, SyncReport};
use crate::keys::DhtKey;
use crate::limits::{
    AUDIO_TIMEOUT, DEFAULT_ANNOUNCE_PER_HOUR, DEFAULT_RECORD_BUDGET, DEFAULT_UPLOAD_SLOTS, FIND_PAGE, INBOUND_PER_PEER,
    KAD_PROTOCOL, OTHER_TIMEOUT, OUTBOUND_PER_PEER_PER_PROTOCOL, PROVIDER_TTL, SESSIONS_PER_PEER,
};
use crate::records::{ProviderStore, pack_addrs, system_clock, unpack_addrs};
use crate::serve::{AddressBook, Pex, Request, Response, ServeStats, Server, Stores, Uploads, ip_of, is_relayed};
use crate::wire::{
    AudioRequest, AudioResponse, BlobRequest, BlobResponse, Bytes, Codec, FeedRequest, FeedResponse, Fixed,
    HaveRequest, HaveResponse, RecsRequest, RecsResponse, Refusal,
};

/// The built-in bootstrap list (multiaddrs with `/p2p/`). Empty until public nodes exist (Phase C).
pub const BOOTSTRAP: &[&str] = &[];

/// Agent version sent with identify (no user data).
const AGENT: &str = "sazanami/0.1";

/// Peers dialled from the peer cache at start.
const CACHE_DIAL: usize = 50;
/// Peers kept in the peer cache.
const CACHE_KEEP: usize = 200;
/// How often the peer cache is saved.
const CACHE_SAVE: Duration = Duration::from_secs(300);
/// Provide queries run at once; the rest of a step waits. Each query opens a Kademlia stream to each of the closest
/// peers, and libp2p-kad drops inbound streams past 32 per connection, so a burst of thousands loses records.
const PROVIDES_IN_FLIGHT: usize = 8;
/// Events a connection queues for the swarm task before it stops reading the connection (libp2p's default is 7).
/// The swarm task writes to SQLite, which can wait seconds on a busy disk; a connection that stopped reading meanwhile
/// fails the remote's stream negotiations (10 s in libp2p), and a Kademlia `AddProvider` lost that way is not reported.
const CONN_EVENT_BUFFER: usize = 64;

/// Runs `f`, a SQLite write that may wait on the disk (checkpoints fsync), from the swarm task. On a multi-thread
/// runtime the worker's other tasks (the connection tasks among them) move to another thread meanwhile.
fn disk_write<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// How the node runs.
#[derive(Clone, Debug)]
pub struct NodeConfig {
    /// The node's data dir (local disk): `node.key`, `net.sqlite`, `downloads.sqlite`, `downloads/`.
    pub data_dir: PathBuf,
    /// Also checked for free space before a download starts (the download dir, where files are rebuilt).
    pub download_dir: Option<PathBuf>,
    /// The libp2p identity; `None` loads `<data_dir>/node.key`, creating it on first start.
    pub keypair: Option<Keypair>,
    /// Addresses to listen on; a `/p2p-circuit` address listens through that relay.
    pub listen: Vec<Multiaddr>,
    /// Bootstrap addresses (with `/p2p/`), dialled in parallel with the peer cache.
    pub bootstrap: Vec<Multiaddr>,
    /// mDNS discovery on the local network.
    pub mdns: bool,
    /// UPnP port mapping.
    pub upnp: bool,
    /// Run a relay server with the default limits (publicly reachable nodes).
    pub relay_server: bool,
    /// Run the relay server as a data relay: circuits of up to 1 hour and 4 GiB instead of the defaults.
    pub data_relay: bool,
    /// Kademlia mode: `Some(true)` server, `Some(false)` client, `None` automatic (server once an external address
    /// is confirmed).
    pub kad_server: Option<bool>,
    /// Treat the listen addresses as external addresses (a node known to be reachable, and the local harness).
    pub assume_reachable: bool,
    /// Disk budget of the record store, in bytes.
    pub record_budget: u64,
    /// `announce_per_hour`.
    pub announce_per_hour: u32,
    /// How often the announcer runs.
    pub announce_tick: Duration,
    /// Peers served audio at once.
    pub upload_slots: usize,
    /// Upload rate in bytes per second; `None` for unlimited.
    pub upload_rate: Option<u64>,
    /// How often a download asks again peers that hold part of what it needs.
    pub have_interval: Duration,
    /// Resume running downloads at start.
    pub resume: bool,
}

impl NodeConfig {
    /// Defaults: listen on every interface, IPv4 and IPv6, TCP and QUIC, on ports chosen by the system; the built-in
    /// bootstrap list; mDNS and UPnP on; no relay server.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            download_dir: None,
            keypair: None,
            listen: ["/ip4/0.0.0.0/tcp/0", "/ip4/0.0.0.0/udp/0/quic-v1", "/ip6/::/tcp/0", "/ip6/::/udp/0/quic-v1"]
                .iter()
                .map(|a| a.parse().unwrap())
                .collect(),
            bootstrap: BOOTSTRAP.iter().filter_map(|a| a.parse().ok()).collect(),
            mdns: true,
            upnp: true,
            relay_server: false,
            data_relay: false,
            kad_server: None,
            assume_reachable: false,
            record_budget: DEFAULT_RECORD_BUDGET,
            announce_per_hour: DEFAULT_ANNOUNCE_PER_HOUR,
            announce_tick: Duration::from_secs(60),
            upload_slots: DEFAULT_UPLOAD_SLOTS,
            upload_rate: None,
            have_interval: Duration::from_secs(5),
            resume: true,
        }
    }
}

/// Why the node failed.
#[derive(Debug, thiserror::Error)]
pub enum NodeError {
    /// File system.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// A store.
    #[error("{0}")]
    Store(#[from] szn_model::Error),
    /// The libp2p stack.
    #[error("libp2p: {0}")]
    Libp2p(String),
    /// The node has stopped.
    #[error("the node has stopped")]
    Stopped,
}

/// Why a request failed without an answer. None of these count against the peer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RequestError {
    /// No answer within the protocol's timeout.
    #[error("timed out")]
    Timeout,
    /// The peer could not be reached.
    #[error("dial failed")]
    Dial,
    /// The connection closed before the answer.
    #[error("connection closed")]
    ConnectionClosed,
    /// The peer does not speak the protocol.
    #[error("protocol not supported")]
    Unsupported,
    /// The stream failed (including an answer over the size limit or one that does not decode).
    #[error("stream: {0}")]
    Io(String),
    /// The node has stopped.
    #[error("the node has stopped")]
    Stopped,
}

impl RequestError {
    /// A timeout (SPEC §9: never counted as a failure).
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout)
    }
}

impl From<rr::OutboundFailure> for RequestError {
    fn from(e: rr::OutboundFailure) -> Self {
        match e {
            rr::OutboundFailure::DialFailure => Self::Dial,
            rr::OutboundFailure::Timeout => Self::Timeout,
            rr::OutboundFailure::ConnectionClosed => Self::ConnectionClosed,
            rr::OutboundFailure::UnsupportedProtocols => Self::Unsupported,
            rr::OutboundFailure::Io(e) => Self::Io(e.to_string()),
        }
    }
}

/// A connected peer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerInfo {
    /// The peer.
    pub peer: PeerId,
    /// Remote addresses of its connections.
    pub addrs: Vec<Multiaddr>,
    /// Every connection goes through a relay (the UI says so, SPEC §8).
    pub relayed_only: bool,
}

/// What the announcer keeps and drops, and when it last provided each key.
#[derive(Clone, Debug, Default)]
pub struct AnnounceStatus {
    /// The last plan.
    pub plan: AnnouncePlan,
    /// Last provide time of each key (Unix ms). A key whose provide reached no peer is left out until it is
    /// provided again.
    pub provided: HashMap<DhtKey, u64>,
    /// Provides started by the last run, in order.
    pub last_step: Vec<DhtKey>,
    /// Provides queued or running (each looks up the closest peers, then sends them the record).
    pub in_flight: usize,
}

/// One page of `Find` results.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Entries, with the key entries they need (as received; the caller inserts them).
    pub bundle: EntryBundle,
    /// The small blobs that came with them.
    pub blobs: Vec<Vec<u8>>,
    /// Present when more results follow.
    pub cursor: Option<Vec<u8>>,
}

/// Why a `Find` failed.
#[derive(Debug, thiserror::Error)]
pub enum FindError {
    /// No answer.
    #[error("{0}")]
    Request(#[from] RequestError),
    /// The peer is busy.
    #[error("peer busy")]
    Busy,
    /// The peer refused.
    #[error("refused: {0:?}")]
    Refused(Refusal),
    /// The peer broke the protocol.
    #[error("bad answer: {0}")]
    Bad(String),
}

#[derive(NetworkBehaviour)]
struct Behaviour {
    relay_client: relay::client::Behaviour,
    relay_server: Toggle<relay::Behaviour>,
    identify: identify::Behaviour,
    ping: ping::Behaviour,
    mdns: Toggle<mdns::tokio::Behaviour>,
    dcutr: dcutr::Behaviour,
    autonat_client: autonat::v2::client::Behaviour<StdRng>,
    autonat_server: autonat::v2::server::Behaviour<StdRng>,
    upnp: Toggle<upnp::tokio::Behaviour>,
    kad: kad::Behaviour<ProviderStore>,
    feed: rr::Behaviour<Codec<FeedRequest, FeedResponse>>,
    recs: rr::Behaviour<Codec<RecsRequest, RecsResponse>>,
    have: rr::Behaviour<Codec<HaveRequest, HaveResponse>>,
    audio: rr::Behaviour<Codec<AudioRequest, AudioResponse>>,
    blob: rr::Behaviour<Codec<BlobRequest, BlobResponse>>,
}

fn rr_behaviour<Req: crate::wire::Message, Resp: crate::wire::Message>(
    protocol: StreamProtocol,
    timeout: Duration,
    refused: &Arc<AtomicU64>,
) -> rr::Behaviour<Codec<Req, Resp>> {
    rr::Behaviour::with_codec(
        Codec::for_protocol(&protocol).counting_refused(refused.clone()),
        [(protocol, ProtocolSupport::Full)],
        rr::Config::default().with_request_timeout(timeout),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Proto {
    Feed,
    Recs,
    Have,
    Audio,
    Blob,
}

impl Proto {
    /// The SPEC §9 timeout.
    fn timeout(self) -> Duration {
        match self {
            Self::Audio => AUDIO_TIMEOUT,
            _ => OTHER_TIMEOUT,
        }
    }

    fn of(r: &Request) -> Self {
        match r {
            Request::Feed(_) => Self::Feed,
            Request::Recs(_) => Self::Recs,
            Request::Have(_) => Self::Have,
            Request::Audio(_) => Self::Audio,
            Request::Blob(_) => Self::Blob,
        }
    }
}

enum Channel {
    Feed(ResponseChannel<FeedResponse>),
    Recs(ResponseChannel<RecsResponse>),
    Have(ResponseChannel<HaveResponse>),
    Audio(ResponseChannel<AudioResponse>),
    Blob(ResponseChannel<BlobResponse>),
}

type Reply = oneshot::Sender<Result<Response, RequestError>>;
type StoreFn = Box<dyn FnOnce(&mut ProviderStore) + Send>;

enum Command {
    Request { peer: PeerId, req: Request, reply: Reply },
    Dial { addr: Multiaddr, reply: oneshot::Sender<Result<PeerId, String>> },
    AddAddress { peer: PeerId, addr: Multiaddr },
    Disconnect(PeerId),
    ListenAddrs(oneshot::Sender<Vec<Multiaddr>>),
    Connected(oneshot::Sender<Vec<PeerInfo>>),
    RoutingPeers(oneshot::Sender<usize>),
    GetProviders { key: DhtKey, reply: mpsc::UnboundedSender<PeerId> },
    AnnounceNow,
    AnnouncePlan(Option<AnnouncePlan>),
    WithStore(StoreFn),
    InboundDone { peer: PeerId, chan: Channel, resp: Response },
    Shutdown(oneshot::Sender<()>),
}

/// Sends requests through the node (cheap to clone).
#[derive(Clone)]
pub struct Requester {
    tx: mpsc::UnboundedSender<Command>,
}

impl Requester {
    /// Sends a request to `peer` (dialling it with the addresses the node knows) and waits for the answer. At most 4
    /// requests per protocol are in flight to a peer; more wait their turn.
    pub async fn request(&self, peer: PeerId, req: Request) -> Result<Response, RequestError> {
        let (reply, rx) = oneshot::channel();
        self.tx.send(Command::Request { peer, req, reply }).map_err(|_| RequestError::Stopped)?;
        rx.await.map_err(|_| RequestError::Stopped)?
    }

    /// Looks up the providers of a DHT key: peers arrive on the channel as they are found (the node dials each at
    /// once); it closes when the lookup ends.
    pub fn providers(&self, key: DhtKey) -> mpsc::UnboundedReceiver<PeerId> {
        let (reply, rx) = mpsc::unbounded_channel();
        let _ = self.tx.send(Command::GetProviders { key, reply });
        rx
    }
}

#[derive(Default)]
struct OutQueue {
    waiting: VecDeque<(Request, Reply)>,
    in_flight: usize,
}

struct Task {
    swarm: Swarm<Behaviour>,
    rx: mpsc::UnboundedReceiver<Command>,
    tx: mpsc::WeakUnboundedSender<Command>,
    server: Arc<Server>,
    book: Arc<Mutex<AddressBook>>,
    out: HashMap<(PeerId, Proto), OutQueue>,
    pending: HashMap<(Proto, OutboundRequestId), (PeerId, Reply, std::time::Instant)>,
    inbound: HashMap<PeerId, usize>,
    conns: HashMap<PeerId, HashMap<ConnectionId, Multiaddr>>,
    dials: HashMap<ConnectionId, oneshot::Sender<Result<PeerId, String>>>,
    queries: HashMap<kad::QueryId, mpsc::UnboundedSender<PeerId>>,
    providing: HashSet<kad::QueryId>,
    provide_queue: VecDeque<DhtKey>,
    announcer: Announcer,
    announcing: bool,
    status: Arc<Mutex<Option<AnnounceStatus>>>,
    stores: Stores,
    dstore: Arc<DownloadStore>,
    per_hour: u32,
    assume_reachable: bool,
    bootstrapped: bool,
    announce_tick: Duration,
}

macro_rules! on_rr {
    ($self:ident, $ev:expr, $proto:expr, $req:path, $resp:path, $chan:path) => {
        match $ev {
            rr::Event::Message { peer, message, .. } => match message {
                rr::Message::Request { request, channel, .. } => $self.on_inbound(peer, $req(request), $chan(channel)),
                rr::Message::Response { request_id, response } => {
                    $self.complete($proto, request_id, Ok($resp(response)))
                }
            },
            rr::Event::OutboundFailure { request_id, error, .. } => {
                $self.complete($proto, request_id, Err(RequestError::from(error)))
            }
            rr::Event::InboundFailure { peer, error, .. } => {
                tracing::debug!(%peer, "inbound {:?} request failed: {error}", $proto);
                $self.server.stats.inbound_failures.fetch_add(1, Ordering::Relaxed);
            }
            rr::Event::ResponseSent { .. } => {}
        }
    };
}

impl Task {
    async fn run(mut self) {
        let mut announce = tokio::time::interval(self.announce_tick);
        announce.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cache = tokio::time::interval(CACHE_SAVE);
        cache.tick().await;
        loop {
            tokio::select! {
                ev = self.swarm.select_next_some() => self.on_swarm(ev),
                cmd = self.rx.recv() => match cmd {
                    None => break,
                    Some(Command::Shutdown(reply)) => {
                        self.save_peer_cache();
                        let _ = reply.send(());
                        break;
                    }
                    Some(c) => self.on_command(c),
                },
                _ = announce.tick() => self.start_announce(),
                _ = cache.tick() => self.save_peer_cache(),
            }
        }
    }

    fn kad(&mut self) -> &mut kad::Behaviour<ProviderStore> {
        &mut self.swarm.behaviour_mut().kad
    }

    fn routing_peers(&mut self) -> usize {
        self.kad().kbuckets().map(|b| b.num_entries()).sum()
    }

    fn on_command(&mut self, c: Command) {
        match c {
            Command::Request { peer, req, reply } => {
                if peer == *self.swarm.local_peer_id() {
                    let _ = reply.send(Err(RequestError::Dial));
                    return;
                }
                let proto = Proto::of(&req);
                self.out.entry((peer, proto)).or_default().waiting.push_back((req, reply));
                self.pump(peer, proto);
            }
            Command::Dial { addr, reply } => {
                let opts = DialOpts::unknown_peer_id().address(addr).build();
                let id = opts.connection_id();
                match self.swarm.dial(opts) {
                    Ok(()) => {
                        self.dials.insert(id, reply);
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e.to_string()));
                    }
                }
            }
            Command::AddAddress { peer, addr } => {
                self.book.lock().unwrap().add(peer, addr.clone());
                self.kad().add_address(&peer, addr);
            }
            Command::Disconnect(peer) => {
                let _ = self.swarm.disconnect_peer_id(peer);
            }
            Command::ListenAddrs(reply) => {
                let _ = reply.send(self.swarm.listeners().cloned().collect());
            }
            Command::Connected(reply) => {
                let list = self
                    .conns
                    .iter()
                    .map(|(p, c)| {
                        let addrs: Vec<Multiaddr> = c.values().cloned().collect();
                        let relayed_only = addrs.iter().all(is_relayed);
                        PeerInfo { peer: *p, addrs, relayed_only }
                    })
                    .collect();
                let _ = reply.send(list);
            }
            Command::RoutingPeers(reply) => {
                let n = self.routing_peers();
                let _ = reply.send(n);
            }
            Command::GetProviders { key, reply } => {
                let id = self.kad().get_providers(key.record_key());
                self.queries.insert(id, reply);
            }
            Command::AnnounceNow => self.start_announce(),
            Command::AnnouncePlan(plan) => self.on_plan(plan),
            Command::WithStore(f) => {
                let store = self.kad().store_mut();
                disk_write(|| f(store))
            }
            Command::InboundDone { peer, chan, resp } => {
                if let Some(n) = self.inbound.get_mut(&peer) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.inbound.remove(&peer);
                    }
                }
                self.respond(chan, resp);
            }
            Command::Shutdown(_) => unreachable!("handled in run"),
        }
    }

    /// Sends waiting requests to `peer` while fewer than 4 of the protocol are in flight.
    fn pump(&mut self, peer: PeerId, proto: Proto) {
        let addrs = self.book.lock().unwrap().get(&peer);
        loop {
            let Some(q) = self.out.get_mut(&(peer, proto)) else { return };
            if q.in_flight >= OUTBOUND_PER_PEER_PER_PROTOCOL {
                return;
            }
            let Some((req, reply)) = q.waiting.pop_front() else {
                if q.in_flight == 0 {
                    self.out.remove(&(peer, proto));
                }
                return;
            };
            if reply.is_closed() {
                continue;
            }
            q.in_flight += 1;
            let b = self.swarm.behaviour_mut();
            let a = addrs.clone();
            let id = match req {
                Request::Feed(r) => b.feed.send_request_with_addresses(&peer, r, a),
                Request::Recs(r) => b.recs.send_request_with_addresses(&peer, r, a),
                Request::Have(r) => b.have.send_request_with_addresses(&peer, r, a),
                Request::Audio(r) => b.audio.send_request_with_addresses(&peer, r, a),
                Request::Blob(r) => b.blob.send_request_with_addresses(&peer, r, a),
            };
            self.pending.insert((proto, id), (peer, reply, std::time::Instant::now()));
        }
    }

    fn complete(&mut self, proto: Proto, id: OutboundRequestId, mut r: Result<Response, RequestError>) {
        let Some((peer, reply, sent)) = self.pending.remove(&(proto, id)) else { return };
        // The responder's own timer for the request starts after we sent it, and it resets the stream when it runs
        // out, which can reach us before our timer does. A stream failing once the timeout has passed is a timeout.
        if matches!(r, Err(RequestError::Io(_))) && sent.elapsed() >= proto.timeout() {
            r = Err(RequestError::Timeout);
        }
        let _ = reply.send(r);
        if let Some(q) = self.out.get_mut(&(peer, proto)) {
            q.in_flight = q.in_flight.saturating_sub(1);
        }
        self.pump(peer, proto);
    }

    /// An inbound request: answered off the swarm task, or `busy` when the peer already has 8 in progress.
    fn on_inbound(&mut self, peer: PeerId, req: Request, chan: Channel) {
        let n = self.inbound.entry(peer).or_default();
        if *n >= INBOUND_PER_PEER {
            self.server.stats.busy_inbound.fetch_add(1, Ordering::Relaxed);
            let busy = req.busy();
            self.respond(chan, busy);
            return;
        }
        *n += 1;
        let (server, tx) = (self.server.clone(), self.tx.clone());
        tokio::spawn(async move {
            let resp = server.handle(peer, req).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Command::InboundDone { peer, chan, resp });
            }
        });
    }

    fn respond(&mut self, chan: Channel, resp: Response) {
        let b = self.swarm.behaviour_mut();
        let sent = match (chan, resp) {
            (Channel::Feed(c), Response::Feed(r)) => b.feed.send_response(c, r).is_ok(),
            (Channel::Recs(c), Response::Recs(r)) => b.recs.send_response(c, r).is_ok(),
            (Channel::Have(c), Response::Have(r)) => b.have.send_response(c, r).is_ok(),
            (Channel::Audio(c), Response::Audio(r)) => b.audio.send_response(c, r).is_ok(),
            (Channel::Blob(c), Response::Blob(r)) => b.blob.send_response(c, r).is_ok(),
            _ => false,
        };
        if !sent {
            tracing::debug!("a response could not be sent (stream gone)");
        }
    }

    fn on_swarm(&mut self, ev: SwarmEvent<BehaviourEvent>) {
        match ev {
            SwarmEvent::Behaviour(e) => self.on_behaviour(e),
            SwarmEvent::ConnectionEstablished { peer_id, connection_id, endpoint, .. } => {
                let addr = endpoint.get_remote_address().clone();
                if endpoint.is_dialer() {
                    self.book.lock().unwrap().add(peer_id, addr.clone());
                }
                self.conns.entry(peer_id).or_default().insert(connection_id, addr);
                if let Some(w) = self.dials.remove(&connection_id) {
                    let _ = w.send(Ok(peer_id));
                }
                if !self.bootstrapped && self.routing_peers() > 0 {
                    self.bootstrapped = self.kad().bootstrap().is_ok();
                }
            }
            SwarmEvent::ConnectionClosed { peer_id, connection_id, .. } => {
                if let Some(c) = self.conns.get_mut(&peer_id) {
                    c.remove(&connection_id);
                    if c.is_empty() {
                        self.conns.remove(&peer_id);
                    }
                }
            }
            SwarmEvent::OutgoingConnectionError { connection_id, error, .. } => {
                if let Some(w) = self.dials.remove(&connection_id) {
                    let _ = w.send(Err(error.to_string()));
                }
            }
            SwarmEvent::NewListenAddr { address, .. } => {
                tracing::debug!("listening on {address}");
                if self.assume_reachable && !is_relayed(&address) {
                    self.swarm.add_external_address(address);
                }
            }
            SwarmEvent::ExpiredListenAddr { address, .. } if self.assume_reachable => {
                self.swarm.remove_external_address(&address);
            }
            _ => {}
        }
    }

    fn on_behaviour(&mut self, e: BehaviourEvent) {
        match e {
            BehaviourEvent::Feed(e) => on_rr!(self, e, Proto::Feed, Request::Feed, Response::Feed, Channel::Feed),
            BehaviourEvent::Recs(e) => on_rr!(self, e, Proto::Recs, Request::Recs, Response::Recs, Channel::Recs),
            BehaviourEvent::Have(e) => on_rr!(self, e, Proto::Have, Request::Have, Response::Have, Channel::Have),
            BehaviourEvent::Audio(e) => {
                on_rr!(self, e, Proto::Audio, Request::Audio, Response::Audio, Channel::Audio)
            }
            BehaviourEvent::Blob(e) => on_rr!(self, e, Proto::Blob, Request::Blob, Response::Blob, Channel::Blob),
            BehaviourEvent::Kad(e) => self.on_kad(e),
            BehaviourEvent::Identify(identify::Event::Received { peer_id, info, .. }) => {
                let kad = info.protocols.iter().any(|p| p.as_ref() == KAD_PROTOCOL);
                for a in info.listen_addrs {
                    self.book.lock().unwrap().add(peer_id, a.clone());
                    if kad {
                        self.kad().add_address(&peer_id, a);
                    }
                }
            }
            BehaviourEvent::Mdns(mdns::Event::Discovered(list)) => {
                for (p, a) in list {
                    self.book.lock().unwrap().add(p, a.clone());
                    self.kad().add_address(&p, a);
                }
            }
            BehaviourEvent::AutonatClient(e) => {
                tracing::debug!("autonat: {} {:?}", e.tested_addr, e.result.map_err(|e| e.to_string()));
            }
            BehaviourEvent::Dcutr(e) => tracing::debug!("dcutr: {e:?}"),
            _ => {}
        }
    }

    fn on_kad(&mut self, e: kad::Event) {
        match e {
            kad::Event::InboundRequest { request: kad::InboundRequest::AddProvider { record: Some(record) } } => {
                let ip = self.direct_ip(&record.provider);
                let store = self.kad().store_mut();
                match disk_write(|| store.add_remote(&record, ip)) {
                    Ok(outcome) => tracing::trace!("provider record from {}: {outcome:?}", record.provider),
                    Err(e) => tracing::warn!("record store: {e}"),
                }
            }
            kad::Event::OutboundQueryProgressed { id, result: QueryResult::GetProviders(r), step, .. } => {
                if let Ok(GetProvidersOk::FoundProviders { key, providers }) = r {
                    let local = *self.swarm.local_peer_id();
                    let stored = self.kad().store_mut().remote_providers(key.as_ref());
                    for p in providers {
                        if p == local {
                            continue;
                        }
                        if let Some((_, addrs)) = stored.iter().find(|(q, _)| *q == p) {
                            let mut book = self.book.lock().unwrap();
                            addrs.iter().for_each(|a| book.add(p, a.clone()));
                        }
                        // Dial now: the addresses a lookup found live only as long as the query.
                        let addrs = self.book.lock().unwrap().get(&p);
                        let opts = DialOpts::peer_id(p)
                            .condition(PeerCondition::DisconnectedAndNotDialing)
                            .addresses(addrs)
                            .extend_addresses_through_behaviour()
                            .build();
                        let _ = self.swarm.dial(opts);
                        if let Some(tx) = self.queries.get(&id) {
                            let _ = tx.send(p);
                        }
                    }
                }
                if step.last {
                    self.queries.remove(&id);
                }
            }
            kad::Event::OutboundQueryProgressed { id, result: QueryResult::StartProviding(r), stats, .. } => {
                // Kademlia reports a provide whose lookup reached no peer as a success: it sent the record to
                // the peers that answered, none.
                let missed = match r {
                    Err(e) => {
                        tracing::debug!("providing: {e:?}");
                        Some(e.into_key())
                    }
                    Ok(ok) => {
                        tracing::debug!(
                            "provided {}: {} requests, {} succeeded, {} failed",
                            crate::feed::hex(ok.key.as_ref()),
                            stats.num_requests(),
                            stats.num_successes(),
                            stats.num_failures()
                        );
                        (stats.num_successes() == 0).then_some(ok.key)
                    }
                };
                if self.providing.remove(&id) {
                    if let Some(key) = missed {
                        self.provide_missed(&key);
                    }
                    self.pump_provides();
                }
            }
            _ => {}
        }
    }

    /// The IP of a direct connection to `peer` (`None` when it is reached only through relays).
    fn direct_ip(&self, peer: &PeerId) -> Option<std::net::IpAddr> {
        self.conns.get(peer)?.values().find_map(ip_of)
    }

    /// Computes the announce plan off the swarm task (the announce source reads the stores).
    fn start_announce(&mut self) {
        if self.announcing || self.routing_peers() == 0 {
            return;
        }
        self.announcing = true;
        let (src, dstore, per_hour) = (self.stores.announces.clone(), self.dstore.clone(), self.per_hour);
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            let plan = (|| -> szn_model::Result<AnnouncePlan> {
                let mut all = src.announces()?;
                for (id, last_used_ms) in dstore.versions_with_pieces()? {
                    all.push(Announce::Version { id, last_used_ms });
                }
                Ok(announce::plan(all, per_hour))
            })();
            let plan = plan.map_err(|e| tracing::warn!("announces: {e}")).ok();
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Command::AnnouncePlan(plan));
            }
        });
    }

    fn on_plan(&mut self, plan: Option<AnnouncePlan>) {
        self.announcing = false;
        // A failed read of the stores skips the round rather than stopping every key.
        let Some(plan) = plan else { return };
        let now = (self.kad().store_mut().clock())();
        let step = self.announcer.step(&plan, now);
        if !step.stop.is_empty() {
            let stop: HashSet<&DhtKey> = step.stop.iter().collect();
            self.provide_queue.retain(|k| !stop.contains(k));
        }
        self.provide_queue.extend(step.provide.iter().copied());
        let kad = self.kad();
        let saved = disk_write(|| {
            for k in &step.stop {
                kad.stop_providing(&k.record_key());
            }
            Announcer::save(kad.store_mut().conn(), &step, now)
        });
        if let Err(e) = saved {
            tracing::warn!("saving announces: {e}");
        }
        // Started before the status is written, so that it never shows the step's keys provided with nothing in
        // flight.
        self.pump_provides();
        *self.status.lock().unwrap() = Some(AnnounceStatus {
            plan,
            provided: self.announcer.last().clone(),
            last_step: step.provide,
            in_flight: self.providing.len() + self.provide_queue.len(),
        });
    }

    /// Starts queued provides, at most [`PROVIDES_IN_FLIGHT`] at once.
    fn pump_provides(&mut self) {
        while self.providing.len() < PROVIDES_IN_FLIGHT
            && let Some(k) = self.provide_queue.pop_front()
        {
            let kad = self.kad();
            match disk_write(|| kad.start_providing(k.record_key())) {
                Ok(id) => {
                    self.providing.insert(id);
                }
                Err(e) => tracing::warn!("providing: {e}"),
            }
        }
        if let Some(st) = self.status.lock().unwrap().as_mut() {
            st.in_flight = self.providing.len() + self.provide_queue.len();
        }
    }

    /// A provide reached no peer (the peers timed out or could not be reached): the announcer provides the key
    /// again at its next run, within the budget.
    fn provide_missed(&mut self, key: &kad::RecordKey) {
        let Ok(k) = <[u8; 32]>::try_from(key.as_ref()).map(DhtKey) else { return };
        tracing::debug!("provide of {} reached no peer", crate::feed::hex(&k.0));
        let conn = self.swarm.behaviour_mut().kad.store_mut().conn();
        let announcer = &mut self.announcer;
        if let Err(e) = disk_write(|| announcer.forget(conn, &k)) {
            tracing::warn!("saving announces: {e}");
        }
        if let Some(st) = self.status.lock().unwrap().as_mut() {
            st.provided.remove(&k);
        }
    }

    fn save_peer_cache(&mut self) {
        let now = (self.kad().store_mut().clock())() as i64;
        let rows: Vec<(Vec<u8>, Vec<u8>)> = {
            let book = self.book.lock().unwrap();
            self.conns
                .keys()
                .map(|p| (p.to_bytes(), pack_addrs(book.get(p).iter())))
                .filter(|(_, a)| !a.is_empty())
                .collect()
        };
        let conn = self.kad().store_mut().conn();
        let r = disk_write(|| -> rusqlite::Result<()> {
            for (p, a) in &rows {
                conn.execute(
                    "INSERT INTO peer_cache (peer, addrs, seen_ms) VALUES (?1, ?2, ?3)
                     ON CONFLICT (peer) DO UPDATE SET addrs = excluded.addrs, seen_ms = excluded.seen_ms",
                    rusqlite::params![p, a, now],
                )?;
            }
            conn.execute(
                "DELETE FROM peer_cache WHERE peer NOT IN (SELECT peer FROM peer_cache ORDER BY seen_ms DESC LIMIT ?1)",
                [CACHE_KEEP as i64],
            )?;
            Ok(())
        });
        if let Err(e) = r {
            tracing::warn!("peer cache: {e}");
        }
    }
}

fn load_peer_cache(store: &ProviderStore) -> Vec<(PeerId, Vec<Multiaddr>)> {
    let r = (|| -> rusqlite::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut st = store.conn().prepare("SELECT peer, addrs FROM peer_cache ORDER BY seen_ms DESC LIMIT ?1")?;
        let rows = st.query_map([CACHE_DIAL as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    })();
    r.unwrap_or_default()
        .into_iter()
        .filter_map(|(p, a)| Some((PeerId::from_bytes(&p).ok()?, unpack_addrs(&a))))
        .filter(|(_, a)| !a.is_empty())
        .collect()
}

/// Loads `<data_dir>/node.key`, or creates it (mode 0600).
fn load_keypair(data_dir: &Path) -> Result<Keypair, NodeError> {
    let path = data_dir.join("node.key");
    match fs::read(&path) {
        Ok(b) => Keypair::from_protobuf_encoding(&b).map_err(|e| NodeError::Libp2p(format!("node.key: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let k = Keypair::generate_ed25519();
            let bytes = k.to_protobuf_encoding().map_err(|e| NodeError::Libp2p(e.to_string()))?;
            let tmp = data_dir.join("node.key.tmp");
            let mut f = {
                use std::os::unix::fs::OpenOptionsExt;
                fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?
            };
            f.write_all(&bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, &path)?;
            Ok(k)
        }
        Err(e) => Err(e.into()),
    }
}

fn build_swarm(
    cfg: &NodeConfig,
    key: Keypair,
    store: ProviderStore,
    refused: Arc<AtomicU64>,
) -> Result<Swarm<Behaviour>, NodeError> {
    let err = |e: &dyn std::fmt::Display| NodeError::Libp2p(e.to_string());
    let (mdns_on, upnp_on, relay_on, data_relay, kad_mode) =
        (cfg.mdns, cfg.upnp, cfg.relay_server, cfg.data_relay, cfg.kad_server);
    let swarm = SwarmBuilder::with_existing_identity(key)
        .with_tokio()
        .with_tcp(tcp::Config::default().nodelay(true), noise::Config::new, yamux::Config::default)
        .map_err(|e| err(&e))?
        .with_quic()
        .with_dns()
        .map_err(|e| err(&e))?
        .with_relay_client(noise::Config::new, yamux::Config::default)
        .map_err(|e| err(&e))?
        .with_behaviour(|key, relay_client| {
            let id = key.public().to_peer_id();
            let mut kc = kad::Config::new(StreamProtocol::new(KAD_PROTOCOL));
            kc.set_record_filtering(kad::StoreInserts::FilterBoth)
                .set_provider_record_ttl(Some(PROVIDER_TTL))
                .set_provider_publication_interval(None)
                .set_publication_interval(None)
                .set_replication_interval(None)
                .set_record_ttl(None)
                .disjoint_query_paths(true)
                // Kademlia sends a provider record without waiting for an answer, and a stream that times out
                // loses it silently. Streams get the 30 s of the other request protocols (§9) rather than libp2p's
                // 10 s, so that a peer stalled for some seconds (a slow disk) does not lose records.
                .set_substreams_timeout(OTHER_TIMEOUT);
            let mut kad = kad::Behaviour::with_config(id, store, kc);
            kad.set_mode(kad_mode.map(|s| if s { kad::Mode::Server } else { kad::Mode::Client }));
            let relay_server = relay_on.then(|| {
                let mut rc = relay::Config::default();
                if data_relay {
                    rc.max_circuit_duration = Duration::from_secs(3600);
                    rc.max_circuit_bytes = 4 << 30;
                }
                relay::Behaviour::new(id, rc)
            });
            let mdns = if mdns_on { Some(mdns::tokio::Behaviour::new(mdns::Config::default(), id)?) } else { None };
            Ok(Behaviour {
                relay_client,
                relay_server: relay_server.into(),
                identify: identify::Behaviour::new(
                    identify::Config::new("/szn/id/1".into(), key.public()).with_agent_version(AGENT.into()),
                ),
                ping: ping::Behaviour::default(),
                mdns: mdns.into(),
                dcutr: dcutr::Behaviour::new(id),
                autonat_client: autonat::v2::client::Behaviour::new(
                    rand::make_rng::<StdRng>(),
                    autonat::v2::client::Config::default(),
                ),
                autonat_server: autonat::v2::server::Behaviour::new(rand::make_rng::<StdRng>()),
                upnp: upnp_on.then(upnp::tokio::Behaviour::default).into(),
                kad,
                feed: rr_behaviour(crate::wire::FEED, OTHER_TIMEOUT, &refused),
                recs: rr_behaviour(crate::wire::RECS, OTHER_TIMEOUT, &refused),
                have: rr_behaviour(crate::wire::HAVE, OTHER_TIMEOUT, &refused),
                audio: rr_behaviour(crate::wire::AUDIO, AUDIO_TIMEOUT, &refused),
                blob: rr_behaviour(crate::wire::BLOB, OTHER_TIMEOUT, &refused),
            })
        })
        .map_err(|e| err(&e))?
        .with_swarm_config(|c| {
            c.with_idle_connection_timeout(Duration::from_secs(60))
                .with_per_connection_event_buffer_size(CONN_EVENT_BUFFER)
        })
        .build();
    Ok(swarm)
}

struct Running {
    cancel: watch::Sender<bool>,
    stats: Arc<Mutex<DownloadStats>>,
    done: watch::Receiver<Option<DownloadState>>,
    handle: Option<JoinHandle<()>>,
}

/// Session IDs of `/szn/feed/1` syncs per peer: at most 8 at once, reused least recently used first (a responder may
/// answer a reused ID from a set up to 10 s old, so back-to-back syncs use different IDs).
#[derive(Default)]
struct SessionIds {
    peers: Mutex<HashMap<PeerId, Arc<PeerSessions>>>,
}

struct PeerSessions {
    sem: Arc<Semaphore>,
    free: Mutex<VecDeque<u64>>,
}

struct SessionGuard {
    id: u64,
    of: Arc<PeerSessions>,
    _permit: OwnedSemaphorePermit,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.of.free.lock().unwrap().push_back(self.id);
    }
}

impl SessionIds {
    async fn take(&self, peer: PeerId) -> SessionGuard {
        let of = self
            .peers
            .lock()
            .unwrap()
            .entry(peer)
            .or_insert_with(|| {
                Arc::new(PeerSessions {
                    sem: Arc::new(Semaphore::new(SESSIONS_PER_PEER)),
                    free: Mutex::new((0..SESSIONS_PER_PEER as u64).collect()),
                })
            })
            .clone();
        let permit = of.sem.clone().acquire_owned().await.expect("never closed");
        let id = of.free.lock().unwrap().pop_front().expect("a permit means a free ID");
        SessionGuard { id, of, _permit: permit }
    }
}

struct Inner {
    data_dir: PathBuf,
    download_dir: Option<PathBuf>,
    stores: Stores,
    dstore: Arc<DownloadStore>,
    pex: Arc<Pex>,
    book: Arc<Mutex<AddressBook>>,
    serve_stats: Arc<ServeStats>,
    have_interval: Duration,
    downloads: Mutex<HashMap<DownloadId, Running>>,
    sessions: SessionIds,
    status: Arc<Mutex<Option<AnnounceStatus>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

/// A running node.
pub struct Node {
    peer_id: PeerId,
    req: Requester,
    inner: Arc<Inner>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, NodeError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| NodeError::Io(std::io::Error::other(e)))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Node {
    /// Starts a node: opens its stores, listens, dials the peer cache and the bootstrap list, and resumes running
    /// downloads. Must be called within a Tokio runtime.
    pub async fn start(cfg: NodeConfig, stores: Stores) -> Result<Self, NodeError> {
        fs::create_dir_all(&cfg.data_dir)?;
        let key = match &cfg.keypair {
            Some(k) => k.clone(),
            None => load_keypair(&cfg.data_dir)?,
        };
        let peer_id = key.public().to_peer_id();
        let (store, dstore) = {
            let dir = cfg.data_dir.clone();
            let budget = cfg.record_budget;
            blocking(move || -> Result<_, NodeError> {
                Ok((
                    ProviderStore::open(&dir.join("net.sqlite"), peer_id, budget, system_clock())?,
                    DownloadStore::open(&dir)?,
                ))
            })
            .await??
        };
        let announcer = Announcer::load(store.conn(), cfg.announce_per_hour)?;
        let cached = load_peer_cache(&store);
        let dstore = Arc::new(dstore);
        let serve_stats = Arc::new(ServeStats::default());
        let mut swarm = build_swarm(&cfg, key, store, serve_stats.refused_requests.clone())?;
        for a in &cfg.listen {
            swarm.listen_on(a.clone()).map_err(|e| NodeError::Libp2p(format!("listen on {a}: {e}")))?;
        }
        let book = Arc::new(Mutex::new(AddressBook::default()));
        for (p, addrs) in &cached {
            let mut b = book.lock().unwrap();
            addrs.iter().for_each(|a| b.add(*p, a.clone()));
        }
        for (p, addrs) in cached {
            let _ = swarm.dial(DialOpts::peer_id(p).addresses(addrs).build());
        }
        for a in &cfg.bootstrap {
            if let Err(e) = swarm.dial(a.clone()) {
                tracing::warn!("bootstrap {a}: {e}");
            }
        }
        let pex = Arc::new(Pex::default());
        let server = Arc::new(Server {
            stores: stores.clone(),
            dstore: dstore.clone(),
            sessions: Default::default(),
            pex: pex.clone(),
            book: book.clone(),
            uploads: Uploads::new(cfg.upload_slots, cfg.upload_rate),
            local: peer_id,
            stats: serve_stats.clone(),
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let status = Arc::new(Mutex::new(None));
        let task = Task {
            swarm,
            rx,
            tx: tx.downgrade(),
            server,
            book: book.clone(),
            out: HashMap::new(),
            pending: HashMap::new(),
            inbound: HashMap::new(),
            conns: HashMap::new(),
            dials: HashMap::new(),
            queries: HashMap::new(),
            providing: HashSet::new(),
            provide_queue: VecDeque::new(),
            announcer,
            announcing: false,
            status: status.clone(),
            stores: stores.clone(),
            dstore: dstore.clone(),
            per_hour: cfg.announce_per_hour,
            assume_reachable: cfg.assume_reachable,
            bootstrapped: false,
            announce_tick: cfg.announce_tick,
        };
        let handle = tokio::spawn(task.run());
        let node = Self {
            peer_id,
            req: Requester { tx },
            inner: Arc::new(Inner {
                data_dir: cfg.data_dir.clone(),
                download_dir: cfg.download_dir.clone(),
                stores,
                dstore,
                pex,
                book,
                serve_stats,
                have_interval: cfg.have_interval,
                downloads: Mutex::default(),
                sessions: SessionIds::default(),
                status,
                task: Mutex::new(Some(handle)),
            }),
        };
        if cfg.resume {
            let ds = node.inner.dstore.clone();
            let running = blocking(move || ds.ids(Some(&DownloadState::Running))).await??;
            for id in running {
                let ds = node.inner.dstore.clone();
                if let Some(spec) = blocking(move || ds.spec(id)).await?? {
                    node.spawn_download(id, spec);
                }
            }
        }
        Ok(node)
    }

    /// This node's peer ID.
    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    /// A handle for requests.
    pub fn requester(&self) -> Requester {
        self.req.clone()
    }

    async fn ask<T>(&self, f: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T, NodeError> {
        let (tx, rx) = oneshot::channel();
        self.req.tx.send(f(tx)).map_err(|_| NodeError::Stopped)?;
        rx.await.map_err(|_| NodeError::Stopped)
    }

    /// The addresses the node listens on (relay circuits included once their reservation is accepted).
    pub async fn listen_addrs(&self) -> Result<Vec<Multiaddr>, NodeError> {
        self.ask(Command::ListenAddrs).await
    }

    /// Dials an address (with or without `/p2p/`) and waits for the connection.
    pub async fn connect(&self, addr: Multiaddr) -> Result<PeerId, NodeError> {
        self.ask(|reply| Command::Dial { addr, reply }).await?.map_err(NodeError::Libp2p)
    }

    /// Adds an address of a peer (for requests and the DHT).
    pub fn add_address(&self, peer: PeerId, addr: Multiaddr) {
        let _ = self.req.tx.send(Command::AddAddress { peer, addr });
    }

    /// Closes the connections to a peer.
    pub fn disconnect(&self, peer: PeerId) {
        let _ = self.req.tx.send(Command::Disconnect(peer));
    }

    /// Connected peers.
    pub async fn connected(&self) -> Result<Vec<PeerInfo>, NodeError> {
        self.ask(Command::Connected).await
    }

    /// Peers in the Kademlia routing table.
    pub async fn routing_peers(&self) -> Result<usize, NodeError> {
        self.ask(Command::RoutingPeers).await
    }

    /// Sends a request and waits for the answer.
    pub async fn request(&self, peer: PeerId, req: Request) -> Result<Response, RequestError> {
        self.req.request(peer, req).await
    }

    /// Reconciles the feeds of `authors` with a peer and fetches the entries this node lacks (SPEC §9
    /// `/szn/feed/1`). At most 8 syncs with one peer run at once; session IDs are reused.
    pub async fn sync_feed(&self, peer: PeerId, authors: Vec<PublicKey>) -> Result<SyncReport, SyncError> {
        let guard = self.inner.sessions.take(peer).await;
        let req = self.req.clone();
        let r =
            feed::sync(self.inner.stores.entries.clone(), self.inner.stores.blobs.clone(), authors, guard.id, |m| {
                let req = req.clone();
                async move {
                    match req.request(peer, Request::Feed(m)).await {
                        Ok(Response::Feed(r)) => Ok(r),
                        Ok(_) => Err("answer of another protocol".into()),
                        Err(e) => Err(e.to_string()),
                    }
                }
            })
            .await;
        drop(guard);
        r
    }

    /// One `Find` page from a peer (SPEC §9 `/szn/recs/1`).
    pub async fn find(
        &self,
        peer: PeerId,
        keys: FindKeys,
        authors_first: Vec<PublicKey>,
        cursor: Option<Vec<u8>>,
    ) -> Result<Found, FindError> {
        let (pcm_ids, toc_ids) = match keys {
            FindKeys::Tracks(p) => (Some(p.into_iter().map(|i| Fixed(i.0)).collect()), None),
            FindKeys::Tocs(t) => (None, Some(t.into_iter().map(|i| Fixed(i.0)).collect())),
        };
        let req = RecsRequest::Find {
            pcm_ids,
            toc_ids,
            authors_first: (!authors_first.is_empty()).then(|| authors_first.into_iter().map(|a| Fixed(a.0)).collect()),
            cursor: cursor.map(Bytes),
        };
        match self.req.request(peer, Request::Recs(req)).await? {
            Response::Recs(RecsResponse::Found { entries, key_entries, blobs, cursor }) => {
                if entries.len() > FIND_PAGE as usize {
                    return Err(FindError::Bad(format!("{} entries in one page", entries.len())));
                }
                let unwrap =
                    |v: Vec<crate::wire::WireEntry>| -> Vec<SignedEntry> { v.into_iter().map(|e| e.0).collect() };
                Ok(Found {
                    bundle: EntryBundle {
                        entries: unwrap(entries),
                        key_entries: unwrap(key_entries),
                        blobs: blobs.iter().map(|b| szn_model::BlobHash(*blake3::hash(&b.0).as_bytes())).collect(),
                    },
                    blobs: blobs.into_iter().map(|b| b.0).collect(),
                    cursor: cursor.map(|c| c.0),
                })
            }
            Response::Recs(RecsResponse::Busy) => Err(FindError::Busy),
            Response::Recs(RecsResponse::Refused(r)) => Err(FindError::Refused(r)),
            other => Err(FindError::Bad(format!("{other:?}"))),
        }
    }

    /// Providers of a DHT key, collected until the lookup ends or `timeout`.
    pub async fn find_providers(&self, key: DhtKey, timeout: Duration) -> Vec<PeerId> {
        let mut rx = self.req.providers(key);
        let mut out = Vec::new();
        let _ = tokio::time::timeout(timeout, async {
            while let Some(p) = rx.recv().await {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        })
        .await;
        out
    }

    /// Runs the announcer now (it also runs every `announce_tick`).
    pub fn announce_now(&self) {
        let _ = self.req.tx.send(Command::AnnounceNow);
    }

    /// The announcer's last plan and provide times.
    pub fn announce_status(&self) -> Option<AnnounceStatus> {
        self.inner.status.lock().unwrap().clone()
    }

    /// Runs `f` on the record store, on the swarm task.
    pub async fn with_record_store<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut ProviderStore) -> T + Send + 'static,
    ) -> Result<T, NodeError> {
        let (tx, rx) = oneshot::channel();
        let f: StoreFn = Box::new(move |s| {
            let _ = tx.send(f(s));
        });
        self.req.tx.send(Command::WithStore(f)).map_err(|_| NodeError::Stopped)?;
        rx.await.map_err(|_| NodeError::Stopped)
    }

    /// What the responder did.
    pub fn serve_stats(&self) -> &ServeStats {
        &self.inner.serve_stats
    }

    /// The download store.
    pub fn download_store(&self) -> &Arc<DownloadStore> {
        &self.inner.dstore
    }

    /// Peer exchange state (peers known to serve versions).
    pub fn pex(&self) -> &Arc<Pex> {
        &self.inner.pex
    }

    /// Known addresses of a peer.
    pub fn addresses_of(&self, peer: &PeerId) -> Vec<Multiaddr> {
        self.inner.book.lock().unwrap().get(peer)
    }

    /// Starts a download after checking the spec ([`DownloadSpec::validate`]) and free space (SPEC §10: 2 × the
    /// estimate + 1 GiB on the data dir's file system, and on the download dir's when set).
    pub async fn download(&self, spec: DownloadSpec) -> Result<DownloadId, DownloadError> {
        spec.validate().map_err(|e| DownloadError::Invalid(e.to_string()))?;
        let needed = spec.space_needed();
        let mut dirs = vec![self.inner.data_dir.clone()];
        dirs.extend(self.inner.download_dir.clone());
        for d in dirs {
            let free = free_space(&d)?;
            if free < needed {
                return Err(DownloadError::NoSpace { needed, free });
            }
        }
        let ds = self.inner.dstore.clone();
        let s = spec.clone();
        let id = tokio::task::spawn_blocking(move || ds.create(&s, now_ms()))
            .await
            .map_err(|e| szn_model::Error::Invalid(e.to_string()))??;
        self.spawn_download(id, spec);
        Ok(id)
    }

    fn ctx(&self) -> Ctx {
        Ctx {
            req: self.req.clone(),
            dstore: self.inner.dstore.clone(),
            stores: self.inner.stores.clone(),
            pex: self.inner.pex.clone(),
            book: self.inner.book.clone(),
            local: self.peer_id,
            have_interval: self.inner.have_interval,
        }
    }

    fn spawn_download(&self, id: DownloadId, spec: DownloadSpec) {
        let stats = Arc::new(Mutex::new(DownloadStats::default()));
        let (cancel, cancel_rx) = watch::channel(false);
        let (done_tx, done) = watch::channel(None);
        let ctx = self.ctx();
        let st = stats.clone();
        let handle = tokio::spawn(async move {
            let r = download::run(ctx, id, spec, st, cancel_rx).await;
            let _ = done_tx.send(Some(r.unwrap_or_else(|| DownloadState::Failed("cancelled".into()))));
        });
        self.inner.downloads.lock().unwrap().insert(id, Running { cancel, stats, done, handle: Some(handle) });
    }

    /// Downloads with progress.
    pub async fn downloads(&self) -> Result<Vec<DownloadInfo>, NodeError> {
        let ds = self.inner.dstore.clone();
        Ok(blocking(move || ds.list()).await??)
    }

    /// Waits until a download completes or fails.
    pub async fn wait_download(&self, id: DownloadId) -> Result<DownloadState, DownloadError> {
        let rx = self.inner.downloads.lock().unwrap().get(&id).map(|r| r.done.clone());
        match rx {
            Some(mut rx) => {
                let st = rx.wait_for(|s| s.is_some()).await.map_err(|_| DownloadError::Unknown(id))?;
                Ok(st.clone().unwrap())
            }
            None => {
                let ds = self.inner.dstore.clone();
                let info = tokio::task::spawn_blocking(move || ds.info(id))
                    .await
                    .map_err(|e| szn_model::Error::Invalid(e.to_string()))??;
                info.map(|i| i.state).ok_or(DownloadError::Unknown(id))
            }
        }
    }

    /// Counters of a download started or resumed by this node.
    pub fn download_stats(&self, id: DownloadId) -> Option<DownloadStats> {
        self.inner.downloads.lock().unwrap().get(&id).map(|r| r.stats.lock().unwrap().clone())
    }

    /// Stops a download and deletes its pieces and partial files.
    pub async fn cancel(&self, id: DownloadId) -> Result<(), DownloadError> {
        let running = self.inner.downloads.lock().unwrap().remove(&id);
        if let Some(mut r) = running {
            let _ = r.cancel.send(true);
            if let Some(h) = r.handle.take() {
                let _ = h.await;
            }
        }
        let ds = self.inner.dstore.clone();
        tokio::task::spawn_blocking(move || ds.remove(id))
            .await
            .map_err(|e| szn_model::Error::Invalid(e.to_string()))??;
        Ok(())
    }

    /// Stops the node: downloads stop (their state stays for a resume), the peer cache is saved, connections close.
    pub async fn shutdown(self) {
        let running: Vec<Running> = self.inner.downloads.lock().unwrap().drain().map(|(_, r)| r).collect();
        for mut r in running {
            let _ = r.cancel.send(true);
            if let Some(h) = r.handle.take() {
                let _ = h.await;
            }
        }
        let (tx, rx) = oneshot::channel();
        if self.req.tx.send(Command::Shutdown(tx)).is_ok() {
            let _ = rx.await;
        }
        let task = self.inner.task.lock().unwrap().take();
        if let Some(t) = task {
            let _ = t.await;
        }
    }
}
