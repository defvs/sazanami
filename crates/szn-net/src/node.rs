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
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures::StreamExt;
use libp2p::core::Transport as _;
use libp2p::core::transport::{ListenerId, PortUse};
use libp2p::core::{Endpoint, Multiaddr as CoreAddr};
use libp2p::identity::Keypair;
use libp2p::kad::{self, GetProvidersOk, QueryResult};
use libp2p::multiaddr::Protocol;
use libp2p::request_response::{self as rr, InboundRequestId, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::behaviour::toggle::Toggle;
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{
    ConnectionDenied, ConnectionId, DialError, FromSwarm, NetworkBehaviour, SwarmEvent, THandler, THandlerInEvent,
    THandlerOutEvent, ToSwarm,
};
use libp2p::{
    Multiaddr, PeerId, StreamProtocol, Swarm, SwarmBuilder, autonat, connection_limits, dcutr, identify, mdns, noise,
    ping, relay, tcp, upnp, yamux,
};
use rand::rngs::StdRng;
use szn_model::{Announce, BlobHash, EntryBundle, FindKeys, PcmId, PublicKey, SignedEntry, TrackHolding};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::announce::{self, AnnouncePlan, Announcer};
use crate::direct::DirectOnly;
use crate::download::{self, Ctx, DialBudget, DownloadError, DownloadStats, Stop};
use crate::dstore::{DownloadId, DownloadInfo, DownloadSpec, DownloadState, DownloadStore, free_space};
use crate::feed::{self, SyncError, SyncFailed, SyncReport};
use crate::group::{Gate, GroupMode};
use crate::keys::DhtKey;
use crate::limits::{
    AUDIO_RESPONSE_MAX, AUDIO_TIMEOUT, CONNECTIONS_PER_PEER, DEFAULT_ANNOUNCE_PER_HOUR, DEFAULT_RECORD_BUDGET,
    DEFAULT_UPLOAD_SLOTS, DROPPED_RETRY, ESTABLISHED_INCOMING, FIND_PAGE, INBOUND_HELD_PER_PEER, INBOUND_PER_PEER,
    KAD_PROTOCOL, OTHER_TIMEOUT, OUTBOUND_PER_PEER_PER_PROTOCOL, PENDING_INCOMING, PROVIDER_TTL, SESSIONS_PER_PEER,
    STREAMS_PER_CONNECTION, UNSENT_BUDGET,
};
use crate::mobile::{LanGate, SwitchState, Switchable, Switches, Timers};
use crate::moved::Unmoved;
use crate::origin::{AddrKey, Origin, Origins, first_ip};
use crate::punch::HolePunch;
use crate::reach::{self, PathKind, Reachability};
use crate::records::{ProviderStore, pack_addrs, system_clock, unpack_addrs};
use crate::serve::{AddressBook, Pex, Request, Response, ServeStats, Server, Stores, Uploads, ip_of};
use crate::served::{ServeLog, Upload};
use crate::wire::{
    AudioRequest, AudioResponse, BlobRequest, BlobResponse, Bytes, Codec, FeedRequest, FeedResponse, Fixed,
    GroupRequest, GroupResponse, HaveRequest, HaveResponse, RecsRequest, RecsResponse, Refusal,
};

/// The built-in bootstrap list (multiaddrs with `/p2p/`): the public nodes, on IPv4 and IPv6. Each address is dialled,
/// so a node with IPv6 has a peer that sees its IPv6 address (hole punching and AutoNAT start from what peers see).
pub const BOOTSTRAP: &[&str] = &[
    "/ip4/82.67.155.52/tcp/41000/p2p/12D3KooWAvQqwHaD5kAj2xZKzP2NSgs6xNQVeTJ9D5BP3iH7HpLf",
    "/ip4/82.67.155.52/udp/41000/quic-v1/p2p/12D3KooWAvQqwHaD5kAj2xZKzP2NSgs6xNQVeTJ9D5BP3iH7HpLf",
    "/ip6/2a01:e0a:ea3:1aa0:289a:80ff:fe37:26b4/tcp/41000/p2p/12D3KooWAvQqwHaD5kAj2xZKzP2NSgs6xNQVeTJ9D5BP3iH7HpLf",
    "/ip6/2a01:e0a:ea3:1aa0:289a:80ff:fe37:26b4/udp/41000/quic-v1/p2p/12D3KooWAvQqwHaD5kAj2xZKzP2NSgs6xNQVeTJ9D5BP3iH7HpLf",
];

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
/// How old a made provide is when it is saved. libp2p-kad reports a provide made as soon as it hands the record to the
/// connections, before it is sent: a node stopped in between has not provided it, and provides it again after it
/// starts.
const PROVIDE_SETTLE: Duration = Duration::from_secs(10);
/// Events a connection queues for the swarm task before it stops reading the connection (libp2p's default is 7).
/// The swarm task writes to SQLite, which can wait seconds on a busy disk; a connection that stopped reading meanwhile
/// fails the remote's stream negotiations (10 s in libp2p), and a Kademlia `AddProvider` lost that way is not reported.
const CONN_EVENT_BUFFER: usize = 64;
/// Relays a node not publicly reachable listens through.
pub const RELAYS_WANTED: usize = 2;
/// How long a relay whose reservation failed or closed is left alone.
const RELAY_RETRY: Duration = Duration::from_secs(120);
/// How often reachability work runs (relay reservations).
const REACH_TICK: Duration = Duration::from_secs(10);
/// AutoNAT results and address candidates kept for the status.
const REACH_HISTORY: usize = 32;
/// How long a stopping node at most keeps running its swarm so that UPnP mappings are removed from the router.
const UPNP_CLEANUP: Duration = Duration::from_secs(10);
/// How long it waits for the router once every listener is closed.
const UPNP_GRACE: Duration = Duration::from_secs(4);
/// How long a dial (connection, encryption and multiplexing) may take.
const DIAL_TIMEOUT: Duration = Duration::from_secs(7);
/// How long after a failed dial of a peer a feed sync with it fails at once rather than dial it again (SPEC §8): a
/// sync round's lookups (up to 10 s) dial the providers they find, and the round's sessions with one that could not be
/// reached, or a round queued behind another's sync with it, would each wait out a dial of their own.
const FAILED_DIAL_HOLD: Duration = Duration::from_secs(10);
/// How long requests to a peer connected only through a relay wait for hole punching to open a direct connection
/// (DCUtR makes up to 3 attempts) before they fail as [`RequestError::RelayOnly`] (SPEC §8).
const PUNCH_WAIT: Duration = Duration::from_secs(30);
/// How often waiting requests are checked against [`PUNCH_WAIT`] and [`PUNCH_TWIN`], and requests in flight against
/// their timeout and [`STUCK_MARGIN`].
const PUNCH_TICK: Duration = Duration::from_secs(2);
/// How long past its timeout a request libp2p has neither answered nor failed is failed as timed out.
const STUCK_MARGIN: Duration = Duration::from_secs(60);
/// How long requests wait for a direct connection after the relayed connection closed while hole punching ran: the
/// end that gets the hole-punched connection first closes the relayed one, and that can reach this end before the
/// hole-punched connection does.
const PUNCH_TWIN: Duration = Duration::from_secs(reach::PUNCH_TWIN_SECS);
/// How long after a `/szn/group/1` refusal went out the peer's connections close (SPEC §13, Admission): the peer
/// reads the answer first. A close that reaches the peer with the answer can drop it unread, as on a busy machine.
const REFUSED_CLOSE: Duration = Duration::from_secs(10);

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
    /// Addresses the node is reachable at from outside that it cannot see itself (a port forwarded by a router or a
    /// container host, often to another port): announced as confirmed, and tested by AutoNAT like the others.
    pub external: Vec<Multiaddr>,
    /// Bootstrap addresses (with `/p2p/`), dialled in parallel with the peer cache.
    pub bootstrap: Vec<Multiaddr>,
    /// mDNS discovery on the local network.
    pub mdns: bool,
    /// UPnP port mapping.
    pub upnp: bool,
    /// Run a relay server with the default limits (publicly reachable nodes): it carries introductions and hole
    /// punching, not the peer protocols ([`crate::direct`]).
    pub relay_server: bool,
    /// Listen through relays (up to [`RELAYS_WANTED`] of the connected peers that offer it) while no public
    /// address of the node is confirmed.
    pub auto_relay: bool,
    /// Upgrade relayed connections to direct ones by hole punching (DCUtR).
    pub hole_punching: bool,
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
    /// Bytes of answers not yet sent, all peers together, past which requests are answered `busy` (SPEC §9;
    /// [`UNSENT_BUDGET`], lower in tests).
    pub unsent_budget: u64,
    /// Request timeout of `/szn/audio/1` ([`AUDIO_TIMEOUT`], lower in tests); a download backs a peer off a quarter
    /// of it after a timeout (SPEC §9).
    pub audio_timeout: Duration,
    /// How often a download asks again peers that hold part of what it needs.
    pub have_interval: Duration,
    /// How long a download keeps a peer dropped for timeouts before asking it again ([`DROPPED_RETRY`], lower in
    /// tests).
    pub dropped_retry: Duration,
    /// Resume running downloads at start.
    pub resume: bool,
    /// Run for a private group (SPEC §13, Group nodes): the peer protocols only with admitted peers, `/szn/group/1`,
    /// no DHT (the routing table is never fed, Kademlia stays a client), relay reservations and AutoNAT for admitted
    /// peers only. The caller also turns mDNS off and empties the bootstrap list.
    pub group: Option<GroupMode>,
    /// The libraries' timers ([`Timers::phone`] on a phone).
    pub timers: Timers,
    /// Answer AutoNAT tests of other nodes (dial their addresses back).
    pub autonat_server: bool,
    /// Accept QUIC connection migration: a peer whose address changes (NAT rebinding, a phone moving between
    /// networks) keeps its connection.
    pub quic_migration: bool,
    /// The switches at start ([`Node::set_switches`] changes them while the node runs).
    pub switches: SwitchState,
}

impl NodeConfig {
    /// Defaults: listen on every interface, IPv4 and IPv6, TCP and QUIC, on ports chosen by the system; the built-in
    /// bootstrap list; mDNS, UPnP, relays through other nodes and hole punching on; no relay server.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            download_dir: None,
            keypair: None,
            listen: ["/ip4/0.0.0.0/tcp/0", "/ip4/0.0.0.0/udp/0/quic-v1", "/ip6/::/tcp/0", "/ip6/::/udp/0/quic-v1"]
                .iter()
                .map(|a| a.parse().unwrap())
                .collect(),
            external: Vec::new(),
            bootstrap: BOOTSTRAP.iter().filter_map(|a| a.parse().ok()).collect(),
            mdns: true,
            upnp: true,
            relay_server: false,
            auto_relay: true,
            hole_punching: true,
            kad_server: None,
            assume_reachable: false,
            record_budget: DEFAULT_RECORD_BUDGET,
            announce_per_hour: DEFAULT_ANNOUNCE_PER_HOUR,
            announce_tick: Duration::from_secs(60),
            upload_slots: DEFAULT_UPLOAD_SLOTS,
            upload_rate: None,
            unsent_budget: UNSENT_BUDGET,
            audio_timeout: AUDIO_TIMEOUT,
            have_interval: Duration::from_secs(5),
            dropped_retry: DROPPED_RETRY,
            resume: true,
            group: None,
            timers: Timers::desktop(),
            autonat_server: true,
            quic_migration: true,
            switches: SwitchState::default(),
        }
    }

    /// A phone's defaults (docs/android/platform.md): [`Self::new`] with no mDNS, UPnP or relay server, a Kademlia
    /// client, no AutoNAT server, the announcer every 5 min, and [`Timers::phone`]. The app sets the switches.
    pub fn phone(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            mdns: false,
            upnp: false,
            relay_server: false,
            kad_server: Some(false),
            autonat_server: false,
            announce_tick: Duration::from_secs(300),
            timers: Timers::phone(),
            ..Self::new(data_dir)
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

/// Why a request failed without an answer. None of these mark the peer's data as bad; a download backs the peer off
/// after them, and drops it after repeated ones (SPEC §9).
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
    /// The peer is connected only through a relay and hole punching did not open a direct connection: relays carry
    /// no requests (SPEC §8).
    #[error("blocked by NAT")]
    RelayOnly,
    /// The stream failed (including an answer over the size limit or one that does not decode).
    #[error("stream: {0}")]
    Io(String),
    /// The node has stopped.
    #[error("the node has stopped")]
    Stopped,
}

impl RequestError {
    /// A timeout (SPEC §9: a download backs the peer off, and drops it after three rounds of them).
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
    /// The kind of path of each connection, in the order of `addrs`.
    pub paths: Vec<PathKind>,
    /// Every connection goes through a relay (the UI says so, SPEC §8).
    pub relayed_only: bool,
}

/// One AutoNAT test of an address of this node.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AutonatTest {
    /// The address tested.
    pub addr: String,
    /// The peer that dialled it back (or tried to).
    pub server: String,
    /// Whether the dial-back reached the node.
    pub reachable: bool,
    /// Why not.
    pub error: Option<String>,
    /// When (Unix ms).
    pub at_ms: u64,
}

/// A relay this node listens through.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RelayListen {
    /// The relay.
    pub relay: String,
    /// The circuit address (`…/p2p/<relay>/p2p-circuit`).
    pub addr: String,
    /// The relay accepted the reservation.
    pub reserved: bool,
}

/// Responses and payload bytes over one kind of path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Traffic {
    /// Responses received to this node's requests.
    pub responses_in: u64,
    /// Payload bytes in them (audio, blobs, entries).
    pub bytes_in: u64,
    /// Responses this node sent.
    pub responses_out: u64,
    /// Payload bytes in them.
    pub bytes_out: u64,
}

/// What the node knows about its reachability, its relays and its paths (SPEC §8, "Reachability").
#[derive(Clone, Debug, serde::Serialize)]
pub struct NetStatus {
    /// The verdict.
    pub reachability: Reachability,
    /// Confirmed external addresses (AutoNAT, UPnP, relay circuits, `external`).
    pub external_addrs: Vec<String>,
    /// Addresses peers saw this node at (identify), most recent first.
    pub candidates: Vec<String>,
    /// `server` or `client`.
    pub kad_mode: &'static str,
    /// The relay server is offered to peers.
    pub relay_server: bool,
    /// Relays this node listens through.
    pub relays: Vec<RelayListen>,
    /// AutoNAT tests of this node's addresses, most recent first.
    pub autonat: Vec<AutonatTest>,
    /// Hole punches (DCUtR) that made a direct connection.
    pub hole_punch_ok: u64,
    /// Hole punches that failed.
    pub hole_punch_failed: u64,
    /// The last hole punch errors, most recent first.
    pub hole_punch_errors: Vec<String>,
    /// `off`, `searching`, `mapped`, `no gateway` or `gateway not public`.
    pub upnp: &'static str,
    /// UPnP mappings: local listen address and the router's external address.
    pub upnp_mapped: Vec<(String, String)>,
    /// Reservations and circuits this node's relay server accepted.
    pub relay_reservations: u64,
    /// See `relay_reservations`.
    pub relay_circuits: u64,
    /// Traffic per kind of path: `direct`, `relayed`, `hole_punched`.
    pub paths: HashMap<&'static str, Traffic>,
}

/// UPnP restricted to the address the machine reaches the internet from: libp2p maps the first private IPv4
/// listen address it hears of, which on a machine with containers or a VPN can be a bridge the router cannot reach.
#[derive(Default)]
struct Upnp {
    inner: upnp::tokio::Behaviour,
}

/// The local IPv4 address of the default route (no packet is sent).
fn default_route_ip4() -> Option<std::net::Ipv4Addr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn first_ip4(a: &Multiaddr) -> Option<std::net::Ipv4Addr> {
    match a.iter().next() {
        Some(Protocol::Ip4(ip)) => Some(ip),
        _ => None,
    }
}

impl NetworkBehaviour for Upnp {
    type ConnectionHandler = <upnp::tokio::Behaviour as NetworkBehaviour>::ConnectionHandler;
    type ToSwarm = upnp::Event;

    fn handle_established_inbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        local: &CoreAddr,
        remote: &CoreAddr,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_inbound_connection(id, peer, local, remote)
    }

    fn handle_established_outbound_connection(
        &mut self,
        id: ConnectionId,
        peer: PeerId,
        addr: &CoreAddr,
        role: Endpoint,
        port_use: PortUse,
    ) -> Result<THandler<Self>, ConnectionDenied> {
        self.inner.handle_established_outbound_connection(id, peer, addr, role, port_use)
    }

    fn on_swarm_event(&mut self, e: FromSwarm) {
        // Mappings are keyed by port: an address of another interface on the same port expiring would remove the
        // mapping of the right one.
        let addr = match &e {
            FromSwarm::NewListenAddr(l) => Some(l.addr),
            FromSwarm::ExpiredListenAddr(l) => Some(l.addr),
            _ => None,
        };
        if let Some(a) = addr
            && let Some(ip) = first_ip4(a)
            && ip.is_private()
            && default_route_ip4().is_some_and(|d| d != ip)
        {
            tracing::trace!("UPnP: ignoring {a} (not the default route's address)");
            return;
        }
        self.inner.on_swarm_event(e)
    }

    fn on_connection_handler_event(&mut self, peer: PeerId, id: ConnectionId, e: THandlerOutEvent<Self>) {
        self.inner.on_connection_handler_event(peer, id, e)
    }

    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<ToSwarm<Self::ToSwarm, THandlerInEvent<Self>>> {
        self.inner.poll(cx)
    }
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
    limits: connection_limits::Behaviour,
    relay_client: relay::client::Behaviour,
    relay_server: Toggle<relay::Behaviour>,
    identify: identify::Behaviour,
    ping: ping::Behaviour,
    mdns: Switchable<crate::mobile::Mdns>,
    dcutr: Toggle<HolePunch>,
    autonat_client: DirectOnly<crate::autonat::Autonat>,
    autonat_server: Toggle<DirectOnly<autonat::v2::server::Behaviour<StdRng>>>,
    upnp: Switchable<Upnp>,
    /// The addresses of its dials leave out moved ones: a lookup's own list of a provider's addresses is not the
    /// address book (SPEC §8).
    kad: Unmoved<kad::Behaviour<ProviderStore>>,
    feed: DirectOnly<rr::Behaviour<Codec<FeedRequest, FeedResponse>>>,
    recs: DirectOnly<rr::Behaviour<Codec<RecsRequest, RecsResponse>>>,
    have: DirectOnly<rr::Behaviour<Codec<HaveRequest, HaveResponse>>>,
    audio: DirectOnly<rr::Behaviour<Codec<AudioRequest, AudioResponse>>>,
    blob: DirectOnly<rr::Behaviour<Codec<BlobRequest, BlobResponse>>>,
    /// `/szn/group/1`, on group nodes only.
    group: Toggle<DirectOnly<rr::Behaviour<Codec<GroupRequest, GroupResponse>>>>,
}

/// A peer protocol, on direct connections only (SPEC §8), and on a group node only with admitted peers.
fn rr_behaviour<Req: crate::wire::Message, Resp: crate::wire::Message>(
    protocol: StreamProtocol,
    timeout: Duration,
    refused: &Arc<AtomicU64>,
    gate: Option<&Gate>,
) -> DirectOnly<rr::Behaviour<Codec<Req, Resp>>> {
    DirectOnly::new(rr::Behaviour::with_codec(
        Codec::for_protocol(&protocol).counting_refused(refused.clone()),
        [(protocol, ProtocolSupport::Full)],
        rr::Config::default().with_request_timeout(timeout).with_max_concurrent_streams(STREAMS_PER_CONNECTION),
    ))
    .gated(gate.cloned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Proto {
    Feed,
    Recs,
    Have,
    Audio,
    Blob,
    Group,
}

impl Proto {
    const ALL: [Proto; 6] = [Proto::Feed, Proto::Recs, Proto::Have, Proto::Audio, Proto::Blob, Proto::Group];

    /// The SPEC §9 timeout.
    fn timeout(self) -> Duration {
        match self {
            Self::Audio => AUDIO_TIMEOUT,
            _ => OTHER_TIMEOUT,
        }
    }

    /// The protocol's `busy` answer.
    fn busy(self) -> Response {
        match self {
            Self::Feed => Response::Feed(FeedResponse::Busy),
            Self::Recs => Response::Recs(RecsResponse::Busy),
            Self::Have => Response::Have(HaveResponse::Busy),
            Self::Audio => Response::Audio(AudioResponse::Busy),
            Self::Blob => Response::Blob(BlobResponse::Busy),
            Self::Group => Response::Group(GroupResponse::Busy),
        }
    }

    fn of(r: &Request) -> Self {
        match r {
            Request::Feed(_) => Self::Feed,
            Request::Recs(_) => Self::Recs,
            Request::Have(_) => Self::Have,
            Request::Audio(_) => Self::Audio,
            Request::Blob(_) => Self::Blob,
            Request::Group(_) => Self::Group,
        }
    }
}

enum Channel {
    Feed(ResponseChannel<FeedResponse>),
    Recs(ResponseChannel<RecsResponse>),
    Have(ResponseChannel<HaveResponse>),
    Audio(ResponseChannel<AudioResponse>),
    Blob(ResponseChannel<BlobResponse>),
    Group(ResponseChannel<GroupResponse>),
}

type Reply = oneshot::Sender<Result<Response, RequestError>>;
type StoreFn = Box<dyn FnOnce(&mut ProviderStore) + Send>;

enum Command {
    Request {
        peer: PeerId,
        req: Request,
        reply: Reply,
    },
    Dial {
        addr: Multiaddr,
        reply: oneshot::Sender<Result<PeerId, String>>,
    },
    AddAddress {
        peer: PeerId,
        addr: Multiaddr,
    },
    Disconnect(PeerId),
    /// Closes the connections of a peer refused over `/szn/group/1`, unless the gate admits it by now.
    CloseRefused(PeerId),
    ListenAddrs(oneshot::Sender<Vec<Multiaddr>>),
    Connected(oneshot::Sender<Vec<PeerInfo>>),
    RoutingPeers(oneshot::Sender<usize>),
    Status(oneshot::Sender<NetStatus>),
    GetProviders {
        key: DhtKey,
        reply: mpsc::UnboundedSender<PeerId>,
    },
    AnnounceNow,
    AnnouncePlan(Option<AnnouncePlan>),
    WithStore(StoreFn),
    InboundDone {
        peer: PeerId,
        conn: ConnectionId,
        id: (Proto, InboundRequestId),
        chan: Channel,
        resp: Response,
    },
    /// The switches changed (already stored in [`Switches`]): from what they were.
    Switched(SwitchState),
    NetworkChanged,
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
    pending: HashMap<(Proto, OutboundRequestId), Pending>,
    inbound: HashMap<PeerId, usize>,
    /// Inbound requests from their arrival until libp2p reports the answer sent or failed: per peer, and each with
    /// its peer and the bytes of its answer once handed to libp2p (SPEC §9).
    held: HashMap<PeerId, usize>,
    unsent: HashMap<(Proto, InboundRequestId), (PeerId, u64)>,
    unsent_bytes: u64,
    unsent_budget: u64,
    /// The `/szn/group/1` refusals whose answer is on its way: the peer's connections close once it went out.
    refusing: HashMap<(Proto, InboundRequestId), PeerId>,
    audio_timeout: Duration,
    conns: HashMap<PeerId, HashMap<ConnectionId, Conn>>,
    /// Where each connected peer is, for the per-address limits (shared with the responder and the downloads).
    origins: Arc<Origins>,
    dials: HashMap<ConnectionId, oneshot::Sender<Result<PeerId, String>>>,
    /// Peers whose last dial failed, with no connection since, and when ([`FAILED_DIAL_HOLD`]).
    failed_dials: HashMap<PeerId, Instant>,
    /// Provider lookups in flight: where the providers go, when the lookup started, how many it found.
    queries: HashMap<kad::QueryId, (mpsc::UnboundedSender<PeerId>, Instant, usize)>,
    providing: HashSet<kad::QueryId>,
    provide_queue: VecDeque<DhtKey>,
    /// Provides made, oldest first, saved once [`PROVIDE_SETTLE`] old ([`Task::save_made`]).
    made: VecDeque<(Instant, DhtKey)>,
    announcer: Announcer,
    announcing: bool,
    status: Arc<Mutex<Option<AnnounceStatus>>>,
    stores: Stores,
    dstore: Arc<DownloadStore>,
    per_hour: u32,
    assume_reachable: bool,
    bootstrapped: bool,
    announce_tick: Duration,
    reach: ReachState,
    hole_punching: bool,
    /// Peers connected only through a relay, or whose relayed connection closed while hole punching ran (SPEC §8).
    punch: HashMap<PeerId, Punch>,
    /// A group node's admitted peers (SPEC §13): no DHT, relays only at admitted peers.
    gate: Option<Gate>,
    switches: Arc<Switches>,
    /// The bootstrap list, dialled again after a network change.
    bootstrap: Vec<Multiaddr>,
}

/// How requests can reach a peer now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    Direct,
    /// Connected only through a relay, which carries no requests.
    Relayed,
    NotConnected,
}

/// A peer connected only through a relay: since when, and whether hole punching failed.
struct Punch {
    since: Instant,
    failed: bool,
    /// When the relayed connection closed with no other left, hole punching still running: requests wait
    /// [`PUNCH_TWIN`] for the hole-punched connection.
    relay_closed: Option<Instant>,
}

impl Punch {
    fn start() -> Self {
        Self { since: Instant::now(), failed: false, relay_closed: None }
    }
}

/// A request in flight.
struct Pending {
    peer: PeerId,
    reply: Reply,
    sent: Instant,
    /// When it was last handed to libp2p (sent, or sent again).
    handed: Instant,
    /// The request, to send again once if its connection closes while the peer has another (a relayed connection
    /// closed for a direct one). Only requests that can be repeated: not `/szn/feed/1`, whose rounds have state.
    again: Option<Request>,
}

/// An open connection.
struct Conn {
    addr: Multiaddr,
    kind: PathKind,
    dialer: bool,
    /// For a relayed connection, the circuit address (`…/p2p/<relay>/p2p-circuit…`): the one dialled, or on the
    /// listening end the one this node listens on.
    circuit: Option<Multiaddr>,
}

/// A relay this node listens through (or asked to).
struct RelayListener {
    relay: PeerId,
    addr: Multiaddr,
    reserved: bool,
    /// This node closed it ([`Task::drop_relay_listeners`]): it leaves no cooldown, and its place to another.
    dropped: bool,
}

/// Reachability state of the swarm task.
struct ReachState {
    /// Kademlia mode follows reachability (no `kad_server` setting).
    kad_auto: bool,
    relay_server: bool,
    auto_relay: bool,
    /// Public addresses AutoNAT found unreachable.
    public_failed: HashSet<Multiaddr>,
    /// External addresses from the `p2p_external` setting: kept even when AutoNAT finds them unreachable.
    configured: HashSet<Multiaddr>,
    autonat: VecDeque<AutonatTest>,
    candidates: VecDeque<Multiaddr>,
    /// Connected peers offering a relay, with an address to reach them directly.
    relay_peers: HashMap<PeerId, Multiaddr>,
    relay_listeners: HashMap<ListenerId, RelayListener>,
    relay_cooldown: HashMap<PeerId, Instant>,
    hole_punched: HashSet<ConnectionId>,
    /// When a hole punch with each peer last succeeded, or a relayed connection to it last closed (the last
    /// [`reach::PUNCH_TWIN_SECS`]).
    hole_at: HashMap<PeerId, Instant>,
    hp_ok: u64,
    hp_failed: u64,
    hp_errors: VecDeque<String>,
    upnp_state: &'static str,
    upnp_mapped: Vec<(Multiaddr, Multiaddr)>,
    relay_reservations: u64,
    relay_circuits: u64,
    traffic: HashMap<PathKind, Traffic>,
    /// Every listener, so that a stopping node can close them (and remove its UPnP mappings).
    listeners: Vec<ListenerId>,
    /// The settings name a loopback listen address ([`reach::listens_on_loopback`]).
    on_loopback: bool,
}

impl ReachState {
    fn new(cfg: &NodeConfig) -> Self {
        Self {
            kad_auto: cfg.kad_server.is_none(),
            relay_server: cfg.relay_server,
            auto_relay: cfg.auto_relay,
            public_failed: HashSet::new(),
            configured: cfg.external.iter().cloned().collect(),
            autonat: VecDeque::new(),
            candidates: VecDeque::new(),
            relay_peers: HashMap::new(),
            relay_listeners: HashMap::new(),
            relay_cooldown: HashMap::new(),
            hole_punched: HashSet::new(),
            hole_at: HashMap::new(),
            hp_ok: 0,
            hp_failed: 0,
            hp_errors: VecDeque::new(),
            upnp_state: if cfg.upnp && cfg.switches.lan { "searching" } else { "off" },
            upnp_mapped: Vec::new(),
            relay_reservations: 0,
            relay_circuits: 0,
            traffic: HashMap::new(),
            listeners: Vec::new(),
            on_loopback: reach::listens_on_loopback(&cfg.listen),
        }
    }

    /// A hole punch with `peer` succeeded, or a relayed connection to it closed.
    fn hole_seen(&mut self, peer: PeerId) {
        let window = Duration::from_secs(reach::PUNCH_TWIN_SECS);
        self.hole_at.retain(|_, t| t.elapsed() < window);
        self.hole_at.insert(peer, Instant::now());
    }
}

fn push_recent<T: PartialEq>(q: &mut VecDeque<T>, v: T) {
    if let Some(i) = q.iter().position(|x| *x == v) {
        q.remove(i);
    }
    q.push_front(v);
    q.truncate(REACH_HISTORY);
}

macro_rules! on_rr {
    ($self:ident, $ev:expr, $proto:expr, $req:path, $resp:path, $chan:path) => {
        match $ev {
            rr::Event::Message { peer, connection_id, message } => match message {
                rr::Message::Request { request_id, request, channel } => {
                    $self.on_inbound(peer, connection_id, ($proto, request_id), $req(request), $chan(channel))
                }
                rr::Message::Response { request_id, response } => {
                    let response = $resp(response);
                    $self.count(connection_id, &response, true);
                    $self.complete($proto, request_id, Ok(response))
                }
            },
            rr::Event::OutboundFailure { request_id, error, .. } => {
                $self.complete($proto, request_id, Err(RequestError::from(error)))
            }
            rr::Event::InboundFailure { peer, request_id, error, .. } => {
                tracing::debug!(%peer, "inbound {:?} request failed: {error}", $proto);
                $self.server.stats.inbound_failures.fetch_add(1, Ordering::Relaxed);
                $self.answered(($proto, request_id));
            }
            rr::Event::ResponseSent { request_id, .. } => $self.answered(($proto, request_id)),
        }
    };
}

impl Task {
    async fn run(mut self) {
        let mut announce = tokio::time::interval(self.announce_tick);
        announce.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cache = tokio::time::interval(CACHE_SAVE);
        cache.tick().await;
        let mut reach = tokio::time::interval(REACH_TICK);
        reach.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Ended feed sessions of every peer are removed, with their sets (SPEC §9).
        let mut sessions = tokio::time::interval(crate::limits::SESSION_TTL);
        sessions.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut punch = tokio::time::interval(PUNCH_TICK);
        punch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        self.update_reach();
        loop {
            tokio::select! {
                ev = self.swarm.select_next_some() => self.on_swarm(ev),
                cmd = self.rx.recv() => match cmd {
                    None => break,
                    Some(Command::Shutdown(reply)) => {
                        self.save_peer_cache();
                        self.close_listeners().await;
                        self.save_made();
                        let _ = reply.send(());
                        break;
                    }
                    Some(c) => self.on_command(c),
                },
                _ = announce.tick() => self.start_announce(),
                _ = cache.tick() => self.save_peer_cache(),
                _ = reach.tick() => self.reserve_relays(),
                _ = sessions.tick() => self.server.sessions.sweep(std::time::Instant::now()),
                _ = punch.tick() => {
                    self.expire_punch_waits();
                    self.expire_stuck();
                    self.save_made();
                }
            }
        }
    }

    /// Closes every listener and keeps the swarm running until they are closed and a moment more, so that UPnP
    /// mappings are removed from the router (they would otherwise stay until their lease ends). Listeners close one
    /// by one (a QUIC endpoint takes a few seconds), and each closing removes its mapping.
    async fn close_listeners(&mut self) {
        // No new relay reservation while stopping (a relay listener dropped before closes here and would ask for one).
        self.reach.auto_relay = false;
        if self.reach.upnp_mapped.is_empty() {
            return;
        }
        let t0 = tokio::time::Instant::now();
        for id in self.reach.listeners.clone() {
            self.swarm.remove_listener(id);
        }
        let mut end = t0 + UPNP_CLEANUP;
        let mut closed = false;
        loop {
            tokio::select! {
                ev = self.swarm.select_next_some() => self.on_swarm(ev),
                _ = tokio::time::sleep_until(end) => break,
            }
            if !closed && self.reach.listeners.is_empty() {
                closed = true;
                end = end.min(tokio::time::Instant::now() + UPNP_GRACE);
            }
        }
        tracing::debug!("listeners closed in {:?} (all: {closed})", t0.elapsed());
    }

    /// Kademlia mode and relay server from what is known of the node's reachability: a node reachable directly
    /// (on the internet or a LAN) serves the DHT; only a publicly reachable one offers its relay.
    fn update_reach(&mut self) {
        let confirmed: Vec<Multiaddr> = self.swarm.external_addresses().cloned().collect();
        let direct = self.assume_reachable || reach::directly_reachable(&confirmed);
        let public = self.assume_reachable || self.reachability() == Reachability::Public;
        let public_v4 = self.assume_reachable || reach::public_on_ipv4(&confirmed);
        if self.reach.kad_auto {
            let want = if direct { kad::Mode::Server } else { kad::Mode::Client };
            if self.kad().mode() != want {
                tracing::info!("DHT mode: {want}");
                self.kad().set_mode(Some(want));
            }
        }
        if self.reach.relay_server
            && let Some(r) = self.swarm.behaviour_mut().relay_server.as_mut()
        {
            r.set_status(Some(if public { relay::Status::Enable } else { relay::Status::Disable }));
        }
        if public_v4 && !self.assume_reachable && self.reach.relay_listeners.values().any(|l| !l.dropped) {
            tracing::info!("publicly reachable on IPv4: no longer listening through relays");
            self.drop_relay_listeners();
        }
    }

    /// The switches changed from `before` (docs/android/platform.md, "Phone networking").
    fn switched(&mut self, before: SwitchState) {
        let now = self.switches.get();
        tracing::info!(
            "switches: serving {}, downloads held {}, local network {}",
            now.serving,
            now.hold_downloads,
            now.lan
        );
        if now.lan != before.lan {
            let b = self.swarm.behaviour_mut();
            b.mdns.set(now.lan);
            let upnp = b.upnp.set(now.lan);
            self.reach.upnp_state = if upnp { "searching" } else { "off" };
            if !upnp {
                self.reach.upnp_mapped.clear();
            }
            if !now.lan {
                self.close_where(|c| crate::mobile::is_lan_addr(&c.addr));
            }
        }
        if now.serving != before.serving {
            if now.serving {
                self.reserve_relays();
                self.start_announce();
            } else {
                // Relay reservations keep a connection (and its keep-alives) open: only for a node that serves.
                self.drop_relay_listeners();
            }
        }
    }

    /// Closes the relay listeners. A relay is not left alone for this (no cooldown): the node takes a new
    /// reservation as soon as it wants one, through the same relay once the old listener has closed.
    fn drop_relay_listeners(&mut self) {
        for (id, l) in &mut self.reach.relay_listeners {
            if !l.dropped && self.swarm.remove_listener(*id) {
                l.dropped = true;
            }
        }
    }

    /// Closes the connections `f` picks.
    fn close_where(&mut self, f: impl Fn(&Conn) -> bool) {
        let ids: Vec<ConnectionId> =
            self.conns.values().flat_map(|c| c.iter()).filter(|(_, c)| f(c)).map(|(id, _)| *id).collect();
        for id in ids {
            self.swarm.close_connection(id);
        }
    }

    /// The device moved to another network (Wi-Fi to mobile data, another Wi-Fi): what the node learnt of the old
    /// one is dropped and learnt again at once rather than when timers notice (docs/android/platform.md). QUIC
    /// connections stay (peers that accept connection migration keep them); TCP connections, bound to an address
    /// that may be gone, and relayed ones close.
    fn network_changed(&mut self) {
        tracing::info!("network changed");
        let stale: Vec<Multiaddr> =
            self.swarm.external_addresses().filter(|a| !self.reach.configured.contains(*a)).cloned().collect();
        for a in stale {
            self.swarm.remove_external_address(&a);
        }
        self.reach.public_failed.clear();
        self.reach.candidates.clear();
        // Before the bootstrap peers are dialled again: their new connections serve the new AutoNAT clients.
        let kept: Vec<Multiaddr> = self.swarm.external_addresses().cloned().collect();
        self.swarm.behaviour_mut().autonat_client.reset(&kept);
        self.drop_relay_listeners();
        self.reach.relay_cooldown.clear();
        self.close_where(|c| c.kind == PathKind::Relayed || c.addr.iter().any(|p| matches!(p, Protocol::Tcp(_))));
        let b = self.swarm.behaviour_mut();
        b.mdns.restart();
        b.upnp.restart();
        self.reach.upnp_mapped.clear();
        self.reach.upnp_state = if self.swarm.behaviour().upnp.is_on() { "searching" } else { "off" };
        for a in self.bootstrap.clone() {
            if let Err(e) = self.swarm.dial(a.clone()) {
                tracing::debug!("bootstrap {a}: {e}");
            }
        }
        if self.gate.is_none() && self.routing_peers() > 0 {
            let _ = self.kad().bootstrap();
        }
        self.update_reach();
        self.reserve_relays();
    }

    fn reachability(&self) -> Reachability {
        reach::reachability(self.swarm.external_addresses(), self.reach.public_failed.len())
    }

    /// Listens through relays while no public IPv4 address is confirmed ([`reach::public_on_ipv4`]): up to
    /// [`RELAYS_WANTED`] connected peers that offer a relay, one at a time, leaving alone for a while those whose
    /// reservation failed.
    fn reserve_relays(&mut self) {
        if !self.reach.auto_relay
            || !self.switches.serving()
            || self.assume_reachable
            || reach::public_on_ipv4(self.swarm.external_addresses())
        {
            return;
        }
        let now = Instant::now();
        self.reach.relay_cooldown.retain(|_, t| *t > now);
        let live = || self.reach.relay_listeners.values().filter(|l| !l.dropped);
        if live().count() >= RELAYS_WANTED || live().any(|l| !l.reserved) {
            return;
        }
        // A relay whose old listener is still closing waits for it.
        let used: HashSet<PeerId> = self.reach.relay_listeners.values().map(|l| l.relay).collect();
        let mut pick: Vec<(PeerId, Multiaddr)> = self
            .reach
            .relay_peers
            .iter()
            .filter(|(p, _)| !used.contains(p) && !self.reach.relay_cooldown.contains_key(p))
            .map(|(p, a)| (*p, a.clone()))
            .collect();
        pick.sort_by_key(|(p, _)| p.to_bytes());
        let Some((relay, addr)) = pick.into_iter().next() else { return };
        let circuit = addr.with(Protocol::P2pCircuit);
        match self.swarm.listen_on(circuit.clone()) {
            Ok(id) => {
                tracing::info!("listening through relay {relay}");
                self.reach.listeners.push(id);
                self.reach
                    .relay_listeners
                    .insert(id, RelayListener { relay, addr: circuit, reserved: false, dropped: false });
            }
            Err(e) => {
                tracing::debug!("relay {relay}: {e}");
                self.reach.relay_cooldown.insert(relay, now + RELAY_RETRY);
            }
        }
    }

    /// Counts a response received (`incoming`) or sent over a connection by its kind of path.
    fn count(&mut self, conn: ConnectionId, r: &Response, incoming: bool) {
        let Some(kind) = self.conns.values().find_map(|c| c.get(&conn)).map(|c| c.kind) else { return };
        let t = self.reach.traffic.entry(kind).or_default();
        let n = r.payload_len();
        if incoming {
            t.responses_in += 1;
            t.bytes_in += n;
        } else {
            t.responses_out += 1;
            t.bytes_out += n;
        }
    }

    fn net_status(&self) -> NetStatus {
        let s = &self.reach;
        let mut paths = HashMap::new();
        for k in PathKind::ALL {
            paths.insert(k.name(), s.traffic.get(&k).copied().unwrap_or_default());
        }
        NetStatus {
            reachability: if self.assume_reachable && self.reachability() != Reachability::Public {
                Reachability::Unknown
            } else {
                self.reachability()
            },
            external_addrs: self.swarm.external_addresses().map(|a| a.to_string()).collect(),
            candidates: s.candidates.iter().map(|a| a.to_string()).collect(),
            kad_mode: match self.swarm.behaviour().kad.mode() {
                kad::Mode::Server => "server",
                kad::Mode::Client => "client",
            },
            relay_server: s.relay_server && (self.assume_reachable || self.reachability() == Reachability::Public),
            relays: s
                .relay_listeners
                .values()
                .map(|l| RelayListen { relay: l.relay.to_string(), addr: l.addr.to_string(), reserved: l.reserved })
                .collect(),
            autonat: s.autonat.iter().cloned().collect(),
            hole_punch_ok: s.hp_ok,
            hole_punch_failed: s.hp_failed,
            hole_punch_errors: s.hp_errors.iter().cloned().collect(),
            upnp: s.upnp_state,
            upnp_mapped: s.upnp_mapped.iter().map(|(l, e)| (l.to_string(), e.to_string())).collect(),
            relay_reservations: s.relay_reservations,
            relay_circuits: s.relay_circuits,
            paths,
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
                if proto == Proto::Group && self.gate.is_none() {
                    let _ = reply.send(Err(RequestError::Unsupported));
                    return;
                }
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
                if self.gate.is_none() {
                    self.kad().add_address(&peer, addr);
                }
            }
            Command::Disconnect(peer) => {
                let _ = self.swarm.disconnect_peer_id(peer);
            }
            Command::CloseRefused(peer) => {
                if self.gate.as_ref().is_some_and(|g| !g.admits(&peer)) {
                    let _ = self.swarm.disconnect_peer_id(peer);
                }
            }
            Command::ListenAddrs(reply) => {
                let _ = reply.send(self.swarm.listeners().cloned().collect());
            }
            Command::Connected(reply) => {
                let list = self
                    .conns
                    .iter()
                    .map(|(p, c)| {
                        let addrs: Vec<Multiaddr> = c.values().map(|c| c.addr.clone()).collect();
                        let paths: Vec<PathKind> = c.values().map(|c| c.kind).collect();
                        let relayed_only = paths.iter().all(|k| *k == PathKind::Relayed);
                        PeerInfo { peer: *p, addrs, paths, relayed_only }
                    })
                    .collect();
                let _ = reply.send(list);
            }
            Command::RoutingPeers(reply) => {
                let n = self.routing_peers();
                let _ = reply.send(n);
            }
            Command::Status(reply) => {
                let _ = reply.send(self.net_status());
            }
            // A group node never looks anything up in the DHT (SPEC §13): the providers are the admitted peers
            // connected now, which a download then asks (`Have`).
            Command::GetProviders { reply, .. } if self.gate.is_some() => {
                let gate = self.gate.clone();
                for p in self.swarm.connected_peers() {
                    if gate.as_ref().is_some_and(|g| g.admits(p)) {
                        let _ = reply.send(*p);
                    }
                }
            }
            Command::GetProviders { key, reply } => {
                let id = self.kad().get_providers(key.record_key());
                let short: String = key.0[..6].iter().map(|b| format!("{b:02x}")).collect();
                tracing::debug!("lookup {id:?}: providers of {short}");
                self.queries.insert(id, (reply, Instant::now(), 0));
            }
            Command::AnnounceNow => self.start_announce(),
            Command::AnnouncePlan(plan) => self.on_plan(plan),
            Command::WithStore(f) => {
                let store = self.kad().store_mut();
                disk_write(|| f(store))
            }
            Command::InboundDone { peer, conn, id, chan, mut resp } => {
                if let Some(n) = self.inbound.get_mut(&peer) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        self.inbound.remove(&peer);
                    }
                }
                // The answer counts until libp2p reports it sent or failed (unless that already happened: the
                // request timed out or its connection closed). One that would go over the budget is not sent.
                let bytes = resp.payload_len() + 1024;
                if self.unsent.contains_key(&id) && self.unsent_bytes + bytes > self.unsent_budget && !resp.is_busy() {
                    self.server.stats.busy_unsent.fetch_add(1, Ordering::Relaxed);
                    resp = id.0.busy();
                }
                if let Some(e) = self.unsent.get_mut(&id) {
                    let bytes = resp.payload_len() + 1024;
                    e.1 = bytes;
                    self.unsent_bytes += bytes;
                    self.server.stats.unsent_peak.fetch_max(self.unsent_bytes, Ordering::Relaxed);
                }
                self.count(conn, &resp, false);
                if matches!(resp, Response::Group(GroupResponse::Refused { .. })) {
                    self.refusing.insert(id, peer);
                }
                if !self.respond(chan, resp) {
                    self.answered(id);
                }
            }
            Command::Switched(before) => self.switched(before),
            Command::NetworkChanged => self.network_changed(),
            Command::Shutdown(_) => unreachable!("handled in run"),
        }
    }

    /// Sends waiting requests to `peer` while fewer than 4 of the protocol are in flight, over a direct connection
    /// only (SPEC §8): a peer not connected is dialled first (feed requests fail at once within
    /// [`FAILED_DIAL_HOLD`] of a failed dial), and requests to one connected only through a relay wait for hole
    /// punching, then fail as [`RequestError::RelayOnly`].
    fn pump(&mut self, peer: PeerId, proto: Proto) {
        let Some(q) = self.out.get(&(peer, proto)) else { return };
        if q.waiting.is_empty() {
            if q.in_flight == 0 {
                self.out.remove(&(peer, proto));
            }
            return;
        }
        match self.way(&peer) {
            Way::Direct => {}
            Way::Relayed => {
                if self.punch_over(&peer) {
                    self.fail_waiting(peer, RequestError::RelayOnly);
                }
                return;
            }
            Way::NotConnected => {
                if self.awaiting_twin(&peer) {
                    return;
                }
                if proto == Proto::Feed && self.failed_dials.get(&peer).is_some_and(|t| t.elapsed() < FAILED_DIAL_HOLD)
                {
                    let Some(q) = self.out.get_mut(&(peer, proto)) else { return };
                    tracing::debug!(%peer, "{} feed requests failed: its last dial failed", q.waiting.len());
                    for (_, reply) in q.waiting.drain(..) {
                        let _ = reply.send(Err(RequestError::Dial));
                    }
                    if q.in_flight == 0 {
                        self.out.remove(&(peer, proto));
                    }
                    return;
                }
                self.dial_for(peer);
                return;
            }
        }
        // On a group node, the peer protocols run only over connections opened while the peer was admitted (SPEC §13,
        // Admission): with none, a request would wait for ever (the protocol's behaviour does not see the others).
        if !self.carries(&peer, proto) {
            let Some(q) = self.out.get_mut(&(peer, proto)) else { return };
            for (_, reply) in q.waiting.drain(..) {
                let _ = reply.send(Err(RequestError::Unsupported));
            }
            if q.in_flight == 0 {
                self.out.remove(&(peer, proto));
            }
            return;
        }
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
            let again = (proto != Proto::Feed).then(|| req.clone());
            let id = self.send(peer, req, addrs.clone());
            let now = Instant::now();
            self.pending.insert((proto, id), Pending { peer, reply, sent: now, handed: now, again });
        }
    }

    /// Sends the waiting requests of every protocol to `peer` (a connection opened or changed).
    fn pump_peer(&mut self, peer: PeerId) {
        for proto in Proto::ALL {
            self.pump(peer, proto);
        }
    }

    /// Whether a connection to `peer` carries `proto` now: a direct one, and on a group node (but for `/szn/group/1`)
    /// one opened while the peer was admitted.
    fn carries(&self, peer: &PeerId, proto: Proto) -> bool {
        self.conns.get(peer).is_some_and(|c| {
            c.iter().any(|(id, c)| {
                c.kind != PathKind::Relayed
                    && (proto == Proto::Group || self.gate.as_ref().is_none_or(|g| !g.is_shut(id)))
            })
        })
    }

    /// Fails the requests libp2p holds for longer than their timeout and [`STUCK_MARGIN`]: one sent to a peer over a
    /// connection the protocol does not run on waits in libp2p for a connection, with no timeout.
    fn expire_stuck(&mut self) {
        let now = Instant::now();
        let stuck: Vec<(Proto, OutboundRequestId)> = self
            .pending
            .iter()
            .filter(|((proto, _), p)| {
                let timeout = if *proto == Proto::Audio { self.audio_timeout } else { proto.timeout() };
                now.duration_since(p.handed) > timeout + STUCK_MARGIN
            })
            .map(|(k, _)| *k)
            .collect();
        for (proto, id) in stuck {
            tracing::debug!("{proto:?} request {id}: no answer nor failure from libp2p; failed as timed out");
            self.complete(proto, id, Err(RequestError::Timeout));
        }
    }

    fn way(&self, peer: &PeerId) -> Way {
        match self.conns.get(peer) {
            None => Way::NotConnected,
            Some(c) if c.values().any(|c| c.kind != PathKind::Relayed) => Way::Direct,
            Some(_) => Way::Relayed,
        }
    }

    /// Hole punching will not open a direct connection to `peer` (any more): off, failed, out of time, or a relayed
    /// connection left after a direct one closed (DCUtR runs when a relayed connection opens).
    fn punch_over(&self, peer: &PeerId) -> bool {
        !self.hole_punching || self.punch.get(peer).is_none_or(|p| p.failed || p.since.elapsed() >= PUNCH_WAIT)
    }

    /// The relayed connection to `peer` closed while hole punching ran, lately: the hole-punched connection may be on
    /// its way.
    fn awaiting_twin(&self, peer: &PeerId) -> bool {
        self.punch.get(peer).and_then(|p| p.relay_closed).is_some_and(|t| t.elapsed() < PUNCH_TWIN)
    }

    /// Answers every request waiting for `peer` with `err`.
    fn fail_waiting(&mut self, peer: PeerId, err: RequestError) {
        let mut failed = 0;
        for proto in Proto::ALL {
            let Some(q) = self.out.get_mut(&(peer, proto)) else { continue };
            for (_, reply) in q.waiting.drain(..) {
                failed += 1;
                let _ = reply.send(Err(err.clone()));
            }
            if q.in_flight == 0 {
                self.out.remove(&(peer, proto));
            }
        }
        if failed > 0 {
            tracing::debug!(%peer, "{failed} waiting requests failed: {err}");
        }
    }

    fn has_waiting(&self, peer: &PeerId) -> bool {
        Proto::ALL.iter().any(|p| self.out.get(&(*peer, *p)).is_some_and(|q| !q.waiting.is_empty()))
    }

    /// Fails the requests that waited [`PUNCH_WAIT`] for a direct connection, or [`PUNCH_TWIN`] for the hole-punched
    /// connection after the relayed one closed.
    fn expire_punch_waits(&mut self) {
        let mut relay_only = Vec::new();
        let mut closed = Vec::new();
        for p in self.punch.keys() {
            match self.way(p) {
                Way::Relayed if self.has_waiting(p) && self.punch_over(p) => relay_only.push(*p),
                Way::NotConnected if !self.awaiting_twin(p) => closed.push(*p),
                _ => {}
            }
        }
        for p in relay_only {
            self.fail_waiting(p, RequestError::RelayOnly);
        }
        for p in closed {
            self.punch.remove(&p);
            self.fail_waiting(p, RequestError::ConnectionClosed);
        }
    }

    /// Dials `peer` for its waiting requests; they go once a connection opens, or fail with the dial.
    fn dial_for(&mut self, peer: PeerId) {
        let (addrs, moved) = {
            let book = self.book.lock().unwrap();
            (book.get(&peer), book.has_moved(&peer))
        };
        // Not the addresses the behaviours hold for a peer a dial found elsewhere: moved ones among them (SPEC §8).
        let mut opts = DialOpts::peer_id(peer).addresses(addrs);
        if !moved {
            opts = opts.extend_addresses_through_behaviour();
        }
        match self.swarm.dial(opts.build()) {
            // Already dialling (or connecting): the requests go with that connection.
            Ok(()) | Err(DialError::DialPeerConditionFalse(_)) => {}
            Err(e) => {
                tracing::debug!(%peer, "dial for requests: {e}");
                self.fail_waiting(peer, RequestError::Dial);
            }
        }
    }

    fn send(&mut self, peer: PeerId, req: Request, a: Vec<Multiaddr>) -> OutboundRequestId {
        let b = self.swarm.behaviour_mut();
        match req {
            Request::Feed(r) => b.feed.send_request_with_addresses(&peer, r, a),
            Request::Recs(r) => b.recs.send_request_with_addresses(&peer, r, a),
            Request::Have(r) => b.have.send_request_with_addresses(&peer, r, a),
            Request::Audio(r) => b.audio.send_request_with_addresses(&peer, r, a),
            Request::Blob(r) => b.blob.send_request_with_addresses(&peer, r, a),
            Request::Group(r) => match b.group.as_mut() {
                Some(g) => g.send_request_with_addresses(&peer, r, a),
                // Not a group node: the request goes nowhere; `request` refuses it before.
                None => unreachable!("a /szn/group/1 request on a node not in group mode"),
            },
        }
    }

    fn complete(&mut self, proto: Proto, id: OutboundRequestId, mut r: Result<Response, RequestError>) {
        let Some(Pending { peer, reply, sent, again, .. }) = self.pending.remove(&(proto, id)) else { return };
        if matches!(r, Err(RequestError::ConnectionClosed))
            && let Some(req) = again
            && self.carries(&peer, proto)
            && !reply.is_closed()
        {
            tracing::debug!(%peer, "{proto:?} request: connection closed, sending it again over another");
            let addrs = self.book.lock().unwrap().get(&peer);
            let id = self.send(peer, req, addrs);
            self.pending.insert((proto, id), Pending { peer, reply, sent, handed: Instant::now(), again: None });
            return;
        }
        // The responder's own timer for the request starts after we sent it, and it resets the stream when it runs
        // out, which can reach us before our timer does. A stream failing once the timeout has passed is a timeout.
        let timeout = if proto == Proto::Audio { self.audio_timeout } else { proto.timeout() };
        if matches!(r, Err(RequestError::Io(_))) && sent.elapsed() >= timeout {
            r = Err(RequestError::Timeout);
        }
        let _ = reply.send(r);
        if let Some(q) = self.out.get_mut(&(peer, proto)) {
            q.in_flight = q.in_flight.saturating_sub(1);
        }
        self.pump(peer, proto);
    }

    /// An inbound request: answered off the swarm task, or `busy` when the peer already has 8 in progress or 32
    /// whose answers are not sent yet, or when the answers not yet sent to all peers reached their budget.
    fn on_inbound(
        &mut self,
        peer: PeerId,
        conn: ConnectionId,
        id: (Proto, InboundRequestId),
        req: Request,
        chan: Channel,
    ) {
        // Not serving (a phone on mobile data): what peers fetch is answered `busy`, so that they ask again later.
        if !self.switches.serving() && matches!(id.0, Proto::Have | Proto::Audio | Proto::Blob) {
            let busy = req.busy();
            self.respond(chan, busy);
            return;
        }
        let making = self.inbound.get(&peer).copied().unwrap_or(0);
        let held = self.held.get(&peer).copied().unwrap_or(0);
        if making >= INBOUND_PER_PEER {
            self.server.stats.busy_inbound.fetch_add(1, Ordering::Relaxed);
            let busy = req.busy();
            self.respond(chan, busy);
            return;
        }
        // Refused while less than the largest audio answer is left of the budget, so that requests are not answered
        // only to have the answer replaced by `busy` below.
        if held >= INBOUND_HELD_PER_PEER || self.unsent_bytes + AUDIO_RESPONSE_MAX > self.unsent_budget {
            self.server.stats.busy_unsent.fetch_add(1, Ordering::Relaxed);
            let busy = req.busy();
            self.respond(chan, busy);
            return;
        }
        *self.inbound.entry(peer).or_default() += 1;
        *self.held.entry(peer).or_default() += 1;
        self.unsent.insert(id, (peer, 0));
        let (server, tx) = (self.server.clone(), self.tx.clone());
        tokio::spawn(async move {
            let resp = server.handle(peer, req).await;
            if let Some(tx) = tx.upgrade() {
                let _ = tx.send(Command::InboundDone { peer, conn, id, chan, resp });
            }
        });
    }

    /// libp2p reported the answer to an inbound request sent, or the request failed.
    fn answered(&mut self, id: (Proto, InboundRequestId)) {
        if let Some(peer) = self.refusing.remove(&id) {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(REFUSED_CLOSE).await;
                if let Some(tx) = tx.upgrade() {
                    let _ = tx.send(Command::CloseRefused(peer));
                }
            });
        }
        let Some((peer, bytes)) = self.unsent.remove(&id) else { return };
        self.unsent_bytes = self.unsent_bytes.saturating_sub(bytes);
        if let Some(n) = self.held.get_mut(&peer) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.held.remove(&peer);
            }
        }
    }

    /// Hands an answer to libp2p; `false` if its stream is gone.
    fn respond(&mut self, chan: Channel, resp: Response) -> bool {
        let b = self.swarm.behaviour_mut();
        let sent = match (chan, resp) {
            (Channel::Feed(c), Response::Feed(r)) => b.feed.send_response(c, r).is_ok(),
            (Channel::Recs(c), Response::Recs(r)) => b.recs.send_response(c, r).is_ok(),
            (Channel::Have(c), Response::Have(r)) => b.have.send_response(c, r).is_ok(),
            (Channel::Audio(c), Response::Audio(r)) => b.audio.send_response(c, r).is_ok(),
            (Channel::Blob(c), Response::Blob(r)) => b.blob.send_response(c, r).is_ok(),
            (Channel::Group(c), Response::Group(r)) => b.group.as_mut().is_some_and(|g| g.send_response(c, r).is_ok()),
            _ => false,
        };
        if !sent {
            tracing::debug!("a response could not be sent (stream gone)");
        }
        sent
    }

    fn on_swarm(&mut self, ev: SwarmEvent<BehaviourEvent>) {
        match ev {
            SwarmEvent::Behaviour(e) => self.on_behaviour(e),
            SwarmEvent::ConnectionEstablished { peer_id, connection_id, endpoint, .. } => {
                self.failed_dials.remove(&peer_id);
                let addr = endpoint.get_remote_address().clone();
                let dialer = endpoint.is_dialer();
                {
                    let mut book = self.book.lock().unwrap();
                    book.connected(&peer_id);
                    if dialer {
                        book.add(peer_id, addr.clone());
                    }
                }
                // On the listening end of a circuit the remote address is only `/p2p/<peer>`: the circuit shows in
                // the local address.
                let through_hole = self
                    .conns
                    .get(&peer_id)
                    .is_some_and(|c| c.values().any(|c| matches!(c.kind, PathKind::Relayed | PathKind::HolePunched)));
                let hole_lately = self
                    .reach
                    .hole_at
                    .get(&peer_id)
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(reach::PUNCH_TWIN_SECS));
                let kind = reach::path_kind(
                    endpoint.is_relayed(),
                    &addr,
                    self.reach.hole_punched.contains(&connection_id),
                    through_hole,
                    hole_lately,
                );
                let circuit = endpoint.is_relayed().then(|| match &endpoint {
                    libp2p::core::ConnectedPoint::Dialer { address, .. } => address.clone(),
                    libp2p::core::ConnectedPoint::Listener { local_addr, .. } => local_addr.clone(),
                });
                tracing::debug!(%peer_id, "connected ({}) {addr}", kind.name());
                self.conns.entry(peer_id).or_default().insert(connection_id, Conn { addr, kind, dialer, circuit });
                self.update_origin(peer_id);
                // A relayed connection that comes while a direct one is open stays: the peer could not use the direct
                // one (a path that broke, which this end has not noticed yet).
                if kind != PathKind::Relayed {
                    self.punch.remove(&peer_id);
                    self.drop_relayed(peer_id);
                } else if self.way(&peer_id) == Way::Relayed {
                    // DCUtR starts on this connection; requests wait for it (`pump`).
                    let p = self.punch.entry(peer_id).or_insert_with(Punch::start);
                    if p.relay_closed.is_some() {
                        *p = Punch::start();
                    }
                }
                if let Some(w) = self.dials.remove(&connection_id) {
                    let _ = w.send(Ok(peer_id));
                }
                self.pump_peer(peer_id);
                if !self.bootstrapped && self.gate.is_none() && self.routing_peers() > 0 {
                    self.bootstrapped = self.kad().bootstrap().is_ok();
                }
            }
            SwarmEvent::ConnectionClosed { peer_id, connection_id, .. } => {
                self.reach.hole_punched.remove(&connection_id);
                let mut relayed = false;
                if let Some(c) = self.conns.get_mut(&peer_id) {
                    // The other end may close a relayed connection for a hole-punched one before that reaches here.
                    relayed = c.remove(&connection_id).is_some_and(|c| c.kind == PathKind::Relayed);
                    if relayed {
                        self.reach.hole_seen(peer_id);
                    }
                    if c.is_empty() {
                        self.conns.remove(&peer_id);
                        self.reach.relay_peers.remove(&peer_id);
                    }
                }
                self.update_origin(peer_id);
                match self.way(&peer_id) {
                    // Requests wait a little for the hole-punched connection (`PUNCH_TWIN`).
                    Way::NotConnected if relayed && !self.punch_over(&peer_id) => {
                        if let Some(p) = self.punch.get_mut(&peer_id) {
                            p.relay_closed = Some(Instant::now());
                        }
                    }
                    Way::NotConnected => {
                        self.punch.remove(&peer_id);
                        self.fail_waiting(peer_id, RequestError::ConnectionClosed);
                    }
                    // Only relayed connections left: no hole punching runs on them now.
                    Way::Relayed => self.fail_waiting(peer_id, RequestError::RelayOnly),
                    Way::Direct => {}
                }
            }
            SwarmEvent::OutgoingConnectionError { connection_id, peer_id, error } => {
                if let Some(w) = self.dials.remove(&connection_id) {
                    let _ = w.send(Err(error.to_string()));
                }
                // The dial reached another peer, or this node: the peer is not at that address (a restored node's old
                // peer IDs in provider records, an address now another machine's). It is not dialled there again,
                // whatever gives it (SPEC §8).
                if let Some(p) = peer_id
                    && let DialError::WrongPeerId { address, .. } | DialError::LocalPeerId { address } = &error
                {
                    tracing::debug!(peer = %p, "not at {address}: {error}");
                    self.book.lock().unwrap().moved(p, address.clone());
                    self.kad().remove_address(&p, address);
                }
                // The dial for waiting requests (or the one under way when they came) failed. A failed hole punch
                // dial leaves the relayed connection: that is DCUtR's event; or, the relayed connection closed, the
                // other end's hole-punched connection may still come (`PUNCH_TWIN`).
                if let Some(p) = peer_id
                    && self.way(&p) == Way::NotConnected
                    && !self.awaiting_twin(&p)
                {
                    self.failed_dials.retain(|_, t| t.elapsed() < FAILED_DIAL_HOLD);
                    self.failed_dials.insert(p, Instant::now());
                    self.fail_waiting(p, RequestError::Dial);
                }
            }
            SwarmEvent::NewListenAddr { listener_id, address } => {
                tracing::debug!("listening on {address}");
                if let Some(l) = self.reach.relay_listeners.get_mut(&listener_id) {
                    l.addr = address;
                    l.reserved = true;
                } else if self.assume_reachable && reach::claims_listen(&address, self.reach.on_loopback) {
                    self.swarm.add_external_address(address);
                }
            }
            SwarmEvent::ExpiredListenAddr { address, .. } if self.assume_reachable => {
                self.swarm.remove_external_address(&address);
            }
            SwarmEvent::ListenerClosed { listener_id, reason, .. } => {
                tracing::debug!("listener closed: {reason:?}");
                self.reach.listeners.retain(|l| *l != listener_id);
                if let Some(l) = self.reach.relay_listeners.remove(&listener_id) {
                    match reason {
                        Ok(()) => tracing::info!("relay {} closed", l.relay),
                        Err(e) => tracing::info!("relay {}: {e}", l.relay),
                    }
                    if l.dropped {
                        self.reserve_relays();
                    } else {
                        self.reach.relay_cooldown.insert(l.relay, Instant::now() + RELAY_RETRY);
                    }
                }
            }
            SwarmEvent::ExternalAddrConfirmed { address } => {
                tracing::info!("external address confirmed: {address}");
                self.update_reach();
            }
            SwarmEvent::ExternalAddrExpired { address } => {
                tracing::info!("external address expired: {address}");
                self.update_reach();
            }
            SwarmEvent::NewExternalAddrCandidate { address } => {
                push_recent(&mut self.reach.candidates, address);
            }
            _ => {}
        }
    }

    /// Closes the relayed connections to `peer` when a direct one opens: requests go round-robin over a peer's
    /// connections, and a relay is slow and limited.
    fn drop_relayed(&mut self, peer: PeerId) {
        let Some(c) = self.conns.get(&peer) else { return };
        if !c.values().any(|c| c.kind != PathKind::Relayed) {
            return;
        }
        let relayed: Vec<ConnectionId> =
            c.iter().filter(|(_, c)| c.kind == PathKind::Relayed).map(|(id, _)| *id).collect();
        for id in relayed {
            tracing::debug!(%peer, "direct connection open: closing a relayed one");
            self.swarm.close_connection(id);
        }
    }

    /// The remote address of a connection.
    fn conn_addr(&self, peer: &PeerId, conn: ConnectionId) -> Option<Multiaddr> {
        self.conns.get(peer)?.get(&conn).map(|c| c.addr.clone())
    }

    fn on_identify(&mut self, conn: ConnectionId, peer: PeerId, info: identify::Info) {
        let via = self.conn_addr(&peer, conn);
        let kad = info.protocols.iter().any(|p| p.as_ref() == KAD_PROTOCOL);
        let mut kept = Vec::new();
        for a in info.listen_addrs {
            if !reach::keep_reported(&a, via.as_ref()) {
                tracing::trace!(%peer, "ignoring reported address {a}");
                continue;
            }
            self.book.lock().unwrap().add(peer, a.clone());
            if kad && self.gate.is_none() && reach::kad_worthy(&a, via.as_ref()) {
                self.kad().add_address(&peer, a.clone());
            }
            kept.push(a);
        }
        // A peer offering a relay, connected directly: the address this node's circuit addresses through it are
        // made of (`reach::relay_address`: a public one when known).
        // A group node listens only through admitted peers' relays (SPEC §13).
        let hop =
            info.protocols.contains(&relay::HOP_PROTOCOL_NAME) && self.gate.as_ref().is_none_or(|g| g.admits(&peer));
        let direct = self.conns.get(&peer).and_then(|c| c.get(&conn)).filter(|c| c.kind != PathKind::Relayed);
        match direct {
            Some(c) if hop => {
                if let Some(a) = reach::relay_address(&c.addr, c.dialer, &kept) {
                    let a =
                        if a.iter().any(|p| matches!(p, Protocol::P2p(_))) { a } else { a.with(Protocol::P2p(peer)) };
                    if self.reach.relay_peers.insert(peer, a).is_none() {
                        tracing::debug!(%peer, "peer offers a relay");
                        self.reserve_relays();
                    }
                }
            }
            Some(_) => {
                self.reach.relay_peers.remove(&peer);
            }
            None => {}
        }
    }

    fn on_autonat(&mut self, e: autonat::v2::client::Event) {
        let reachable = e.result.is_ok();
        let error = e.result.err().map(|e| e.to_string());
        tracing::info!(
            "AutoNAT: {} {} (via {})",
            e.tested_addr,
            if reachable { "reachable" } else { "not reachable" },
            e.server
        );
        if reach::scope(&e.tested_addr) == reach::Scope::Global {
            if reachable {
                self.reach.public_failed.remove(&e.tested_addr);
            } else {
                self.reach.public_failed.insert(e.tested_addr.clone());
            }
        }
        // An address confirmed without a test (a UPnP mapping) that peers cannot reach, for example because a
        // firewall on this machine drops what the router forwards, is withdrawn: the node is not reachable there.
        if !reachable
            && !self.reach.configured.contains(&e.tested_addr)
            && self.swarm.external_addresses().any(|a| *a == e.tested_addr)
        {
            tracing::info!("AutoNAT: withdrawing {}, which peers cannot reach", e.tested_addr);
            self.swarm.remove_external_address(&e.tested_addr);
        }
        push_recent(
            &mut self.reach.autonat,
            AutonatTest {
                addr: e.tested_addr.to_string(),
                server: e.server.to_string(),
                reachable,
                error,
                at_ms: now_ms(),
            },
        );
        self.update_reach();
    }

    fn on_dcutr(&mut self, e: dcutr::Event) {
        let peer = e.remote_peer_id;
        match e.result {
            Ok(id) => {
                tracing::info!(%peer, "hole punch: direct connection");
                self.reach.hp_ok += 1;
                self.reach.hole_punched.insert(id);
                self.reach.hole_seen(peer);
                if let Some(c) = self.conns.get_mut(&peer).and_then(|c| c.get_mut(&id)) {
                    c.kind = PathKind::HolePunched;
                }
                self.punch.remove(&peer);
                self.drop_relayed(peer);
                self.pump_peer(peer);
            }
            Err(err) => {
                tracing::info!(%peer, "hole punch failed: {err}");
                if let Some(p) = self.punch.get_mut(&peer) {
                    p.failed = true;
                }
                if self.way(&peer) == Way::Relayed {
                    self.fail_waiting(peer, RequestError::RelayOnly);
                }
                self.reach.hp_failed += 1;
                let msg = format!("{peer}: {err}");
                self.reach.hp_errors.push_front(msg);
                self.reach.hp_errors.truncate(REACH_HISTORY);
            }
        }
    }

    fn on_upnp(&mut self, e: upnp::Event) {
        match e {
            upnp::Event::NewExternalAddr { local_addr, external_addr } => {
                tracing::info!("UPnP: {local_addr} mapped to {external_addr}");
                self.reach.upnp_state = "mapped";
                self.reach.upnp_mapped.retain(|(l, _)| *l != local_addr);
                self.reach.upnp_mapped.push((local_addr, external_addr.clone()));
                // The mapping confirms the address; AutoNAT checks that peers really reach it (`crate::autonat`).
            }
            upnp::Event::ExpiredExternalAddr { local_addr, external_addr } => {
                tracing::info!("UPnP: mapping of {local_addr} to {external_addr} expired");
                self.reach.upnp_mapped.retain(|(l, _)| *l != local_addr);
            }
            upnp::Event::GatewayNotFound => {
                tracing::info!("UPnP: no gateway found");
                self.reach.upnp_state = "no gateway";
            }
            upnp::Event::NonRoutableGateway => {
                tracing::info!("UPnP: the gateway is not on the internet");
                self.reach.upnp_state = "gateway not public";
            }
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
            BehaviourEvent::Group(e) => {
                on_rr!(self, e, Proto::Group, Request::Group, Response::Group, Channel::Group)
            }
            BehaviourEvent::Kad(e) => self.on_kad(e),
            BehaviourEvent::Identify(identify::Event::Received { connection_id, peer_id, info }) => {
                self.on_identify(connection_id, peer_id, info)
            }
            BehaviourEvent::Mdns(mdns::Event::Discovered(list)) => {
                for (p, a) in list {
                    tracing::debug!("mDNS: {p} at {a}");
                    self.book.lock().unwrap().add(p, a.clone());
                    self.kad().add_address(&p, a);
                }
            }
            BehaviourEvent::AutonatClient(e) => self.on_autonat(e),
            BehaviourEvent::Dcutr(e) => self.on_dcutr(e),
            BehaviourEvent::Upnp(e) => self.on_upnp(e),
            BehaviourEvent::RelayClient(e) => match e {
                relay::client::Event::ReservationReqAccepted { relay_peer_id, renewal, .. } => {
                    if !renewal {
                        tracing::info!("relay {relay_peer_id} accepted a reservation");
                    }
                    // The address as announced, `<relay>/p2p-circuit/p2p/<self>`, before the listener reports it.
                    let me = *self.swarm.local_peer_id();
                    for l in self.reach.relay_listeners.values_mut().filter(|l| l.relay == relay_peer_id) {
                        l.reserved = true;
                        if !matches!(l.addr.iter().last(), Some(Protocol::P2p(_))) {
                            l.addr.push(Protocol::P2p(me));
                        }
                    }
                }
                e => tracing::debug!("relay client: {e:?}"),
            },
            BehaviourEvent::RelayServer(e) => match e {
                relay::Event::ReservationReqAccepted { src_peer_id, renewed } => {
                    if !renewed {
                        tracing::debug!("relay: reservation for {src_peer_id}");
                        self.reach.relay_reservations += 1;
                    }
                }
                relay::Event::CircuitReqAccepted { src_peer_id, dst_peer_id } => {
                    tracing::debug!("relay: circuit {src_peer_id} -> {dst_peer_id}");
                    self.reach.relay_circuits += 1;
                }
                e => tracing::debug!("relay: {e:?}"),
            },
            _ => {}
        }
    }

    fn on_kad(&mut self, e: kad::Event) {
        match e {
            // A group node keeps no routing table (SPEC §13): a Kademlia server it dialled is not kept.
            kad::Event::RoutingUpdated { peer, .. } if self.gate.is_some() => {
                self.kad().remove_peer(&peer);
            }
            kad::Event::InboundRequest { request: kad::InboundRequest::AddProvider { record: Some(mut record) } } => {
                // Kademlia accepts a provider record only from the provider itself.
                let origin = self.origin_of(&record.provider);
                let via = origin.as_ref().map(|o| o.via.clone());
                record.addresses.retain(|a| reach::keep_reported(a, via.as_ref()));
                let store = self.kad().store_mut();
                match disk_write(|| store.add_remote(&record, origin.map(|o| o.key))) {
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
                        let (addrs, moved) = {
                            let mut book = self.book.lock().unwrap();
                            if let Some((_, addrs)) = stored.iter().find(|(q, _)| *q == p) {
                                addrs.iter().for_each(|a| book.add(p, a.clone()));
                            }
                            (book.get(&p), book.has_moved(&p))
                        };
                        // A provider a dial found another peer at the address of, with no other address left: it is
                        // not there (a restored node's old peer ID), so it is neither dialled nor returned (SPEC §8).
                        if moved && addrs.is_empty() {
                            continue;
                        }
                        // Dial now: the addresses a lookup found live only as long as the query (not those the query
                        // holds for a provider with moved ones).
                        let mut opts =
                            DialOpts::peer_id(p).condition(PeerCondition::DisconnectedAndNotDialing).addresses(addrs);
                        if !moved {
                            opts = opts.extend_addresses_through_behaviour();
                        }
                        let _ = self.swarm.dial(opts.build());
                        if let Some((tx, t0, n)) = self.queries.get_mut(&id) {
                            if *n == 0 {
                                tracing::debug!("lookup {id:?}: first provider after {:?}", t0.elapsed());
                            }
                            *n += 1;
                            let _ = tx.send(p);
                        }
                    }
                }
                if step.last
                    && let Some((_, t0, n)) = self.queries.remove(&id)
                {
                    tracing::debug!("lookup {id:?}: {n} providers in {:?}", t0.elapsed());
                }
            }
            kad::Event::OutboundQueryProgressed { id, result: QueryResult::StartProviding(r), stats, .. } => {
                // Kademlia reports a provide whose lookup reached no peer as a success: it sent the record to
                // the peers that answered, none.
                let (key, missed) = match r {
                    Err(e) => {
                        tracing::debug!("providing: {e:?}");
                        (e.into_key(), true)
                    }
                    Ok(ok) => {
                        tracing::debug!(
                            "provided {}: {} requests, {} succeeded, {} failed",
                            crate::feed::hex(ok.key.as_ref()),
                            stats.num_requests(),
                            stats.num_successes(),
                            stats.num_failures()
                        );
                        (ok.key, stats.num_successes() == 0)
                    }
                };
                if self.providing.remove(&id) {
                    if missed {
                        self.provide_missed(&key);
                    } else {
                        self.provide_made(&key);
                    }
                    self.pump_provides();
                }
            }
            _ => {}
        }
    }

    /// The IP of a direct connection to `peer` (`None` when it is reached only through relays).
    fn direct_ip(&self, peer: &PeerId) -> Option<std::net::IpAddr> {
        self.conns.get(peer)?.values().find_map(|c| ip_of(&c.addr))
    }

    /// Where a connected peer is (SPEC §8 "Record store", §9 "Upload slots"): the remote address of a connection to it
    /// (a direct one first; else the circuit address of a relayed one), and the address it counts against: its IPv4
    /// address or IPv6 /64, or for a peer reached only through a relay, the relay's (the IP of this node's connection
    /// to the relay; else the IP in the circuit address; else the relay's peer ID). A peer behind a relay cannot be
    /// told apart from the others behind it, so they share the relay's limits.
    fn origin_of(&self, peer: &PeerId) -> Option<Origin> {
        let c = self.conns.get(peer)?;
        if let Some(d) = c.values().find(|c| c.kind != PathKind::Relayed) {
            let key = ip_of(&d.addr).map_or(AddrKey::Peer(*peer), AddrKey::of_ip);
            return Some(Origin { via: d.addr.clone(), key });
        }
        let r = c.values().next()?;
        let via = r.circuit.clone().unwrap_or_else(|| r.addr.clone());
        let relay = reach::relay_of(&via);
        let ip = relay.and_then(|relay| self.direct_ip(&relay)).or_else(|| first_ip(&via));
        let key = ip.map_or(AddrKey::Peer(relay.unwrap_or(*peer)), AddrKey::of_ip);
        Some(Origin { via, key })
    }

    /// Updates the shared origin of `peer` after its connections changed.
    fn update_origin(&mut self, peer: PeerId) {
        let o = self.origin_of(&peer);
        self.origins.set(peer, o);
    }

    /// Computes the announce plan off the swarm task (the announce source reads the stores).
    fn start_announce(&mut self) {
        // A group node announces nothing (SPEC §13), its download store's versions included; a node not serving
        // announces nothing until it serves again.
        if self.announcing || self.routing_peers() == 0 || self.gate.is_some() || !self.switches.serving() {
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
            Announcer::save(kad.store_mut().conn(), &step)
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
                Err(e) => {
                    tracing::warn!("providing: {e}");
                    self.unprovided(&k);
                }
            }
        }
        if let Some(st) = self.status.lock().unwrap().as_mut() {
            st.in_flight = self.providing.len() + self.provide_queue.len();
        }
    }

    /// A provide reached peers: its time is saved once it has settled ([`PROVIDE_SETTLE`]), so that after a restart
    /// the key is not provided again before it is due. Until then it is only in memory (for the budget): a key still
    /// queued, running or just made when the node stops is provided again after it starts.
    fn provide_made(&mut self, key: &kad::RecordKey) {
        let Ok(k) = <[u8; 32]>::try_from(key.as_ref()).map(DhtKey) else { return };
        self.made.push_back((Instant::now(), k));
    }

    /// Saves the provides made [`PROVIDE_SETTLE`] ago or more.
    fn save_made(&mut self) {
        let n = self.made.iter().take_while(|(t, _)| t.elapsed() >= PROVIDE_SETTLE).count();
        if n == 0 {
            return;
        }
        let keys: Vec<DhtKey> = self.made.drain(..n).map(|(_, k)| k).collect();
        let conn = self.swarm.behaviour_mut().kad.store_mut().conn();
        let announcer = &self.announcer;
        if let Err(e) = disk_write(|| announcer.made(conn, &keys)) {
            tracing::warn!("saving announces: {e}");
        }
    }

    /// A provide reached no peer (the peers timed out or could not be reached): the announcer provides the key
    /// again at its next run, within the budget.
    fn provide_missed(&mut self, key: &kad::RecordKey) {
        let Ok(k) = <[u8; 32]>::try_from(key.as_ref()).map(DhtKey) else { return };
        tracing::debug!("provide of {} reached no peer", crate::feed::hex(&k.0));
        self.unprovided(&k);
    }

    /// The provide of `k` was not made: it is due again at the announcer's next run.
    fn unprovided(&mut self, k: &DhtKey) {
        let conn = self.swarm.behaviour_mut().kad.store_mut().conn();
        let announcer = &mut self.announcer;
        if let Err(e) = disk_write(|| announcer.forget(conn, k)) {
            tracing::warn!("saving announces: {e}");
        }
        if let Some(st) = self.status.lock().unwrap().as_mut() {
            st.provided.remove(k);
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

/// Loads `<data_dir>/node.key`, or creates it (private: mode 0600, or an owner-only access list on Windows).
#[allow(clippy::disallowed_methods, reason = "the data folder")]
pub fn load_keypair(data_dir: &Path) -> Result<Keypair, NodeError> {
    let path = data_dir.join("node.key");
    match fs::read(&path) {
        Ok(b) => Keypair::from_protobuf_encoding(&b).map_err(|e| NodeError::Libp2p(format!("node.key: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let k = Keypair::generate_ed25519();
            let bytes = k.to_protobuf_encoding().map_err(|e| NodeError::Libp2p(e.to_string()))?;
            let tmp = data_dir.join("node.key.tmp");
            let mut f = szn_sys::private::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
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
    switches: &Switches,
    book: &Arc<Mutex<AddressBook>>,
) -> Result<Swarm<Behaviour>, NodeError> {
    let err = |e: &dyn std::fmt::Display| NodeError::Libp2p(e.to_string());
    let (mdns_on, upnp_on, relay_on, kad_mode, dcutr_on) =
        (cfg.mdns, cfg.upnp, cfg.relay_server, cfg.kad_server, cfg.hole_punching);
    let (timers, autonat_server_on, migration, lan) =
        (cfg.timers, cfg.autonat_server, cfg.quic_migration, cfg.switches.lan);
    let audio_timeout = cfg.audio_timeout;
    let gate = cfg.group.as_ref().map(|g| g.gate.clone());
    let lan_flag = switches.lan_flag();
    let builder = SwarmBuilder::with_existing_identity(key)
        .with_tokio()
        .with_other_transport(|key| {
            let mut c = libp2p::quic::Config::new(key);
            c.keep_alive_interval = timers.quic_keep_alive;
            c.max_idle_timeout = u32::try_from(timers.quic_idle.as_millis()).unwrap_or(u32::MAX);
            c.server_migration = migration;
            LanGate::new(libp2p::quic::tokio::Transport::new(c), lan_flag.clone())
        })
        .map_err(|e| err(&e))?
        .with_other_transport(|key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
            Ok(LanGate::new(crate::tcp::Tcp::new(tcp::Config::default().nodelay(true)), lan_flag.clone())
                .upgrade(libp2p::core::upgrade::Version::V1Lazy)
                .authenticate(noise::Config::new(key)?)
                .multiplex(yamux::Config::default()))
        })
        .map_err(|e| err(&e))?;
    #[cfg(not(target_os = "android"))]
    let builder = builder.with_dns().map_err(|e| err(&e))?;
    #[cfg(target_os = "android")]
    let builder = {
        let (dns, opts) = crate::android::dns_config();
        builder.with_dns_config(dns, opts)
    };
    let swarm = builder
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
                .set_substreams_timeout(OTHER_TIMEOUT)
                .set_periodic_bootstrap_interval(Some(timers.kad_bootstrap));
            let mut kad = kad::Behaviour::with_config(id, store, kc);
            // The mode is set from what the node knows of its reachability (`Task::update_reach`), not libp2p's
            // automatic mode: that one counts relay circuit addresses as reachable.
            kad.set_mode(Some(if kad_mode == Some(true) { kad::Mode::Server } else { kad::Mode::Client }));
            let relay_server = relay_on.then(|| {
                let mut rc = relay::Config::default();
                // A group node takes reservations from admitted peers only (SPEC §13): circuits then reach only them.
                if let Some(g) = gate.clone() {
                    rc.reservation_rate_limiters.push(Box::new(move |peer: PeerId, _: &Multiaddr, _| g.admits(&peer)));
                }
                let mut r = relay::Behaviour::new(id, rc);
                // Offered once the node is known to be public (`Task::update_reach`).
                r.set_status(Some(relay::Status::Disable));
                r
            });
            // mDNS and UPnP run while the local network is on (`Node::set_switches`), when their setting is.
            let mdns = Switchable::new(mdns_on.then(|| crate::mobile::mdns(id)), lan, false);
            let upnp = Switchable::new(
                upnp_on.then(|| -> Box<dyn Fn() -> std::io::Result<_> + Send> { Box::new(|| Ok(Upnp::default())) }),
                lan,
                true,
            );
            let limits = connection_limits::ConnectionLimits::default()
                .with_max_established_per_peer(Some(CONNECTIONS_PER_PEER))
                .with_max_pending_incoming(Some(PENDING_INCOMING))
                .with_max_established_incoming(Some(ESTABLISHED_INCOMING));
            Ok(Behaviour {
                limits: connection_limits::Behaviour::new(limits),
                relay_client,
                relay_server: relay_server.into(),
                // No address cache: identify would hand every address a peer reports to every dial of that peer,
                // the ones `reach::keep_reported` leaves out included (`on_identify` keeps the others).
                identify: identify::Behaviour::new(
                    identify::Config::new("/szn/id/1".into(), key.public())
                        .with_agent_version(AGENT.into())
                        .with_interval(timers.identify)
                        .with_push_listen_addr_updates(timers.identify_push)
                        .with_cache_size(0),
                ),
                ping: ping::Behaviour::new(ping::Config::new().with_interval(timers.ping)),
                mdns,
                dcutr: dcutr_on.then(|| HolePunch::new(id)).into(),
                autonat_client: DirectOnly::new(crate::autonat::Autonat::new(timers.autonat_probe))
                    .any_path()
                    .gated(gate.clone()),
                autonat_server: autonat_server_on
                    .then(|| {
                        DirectOnly::new(autonat::v2::server::Behaviour::new(rand::make_rng::<StdRng>()))
                            .any_path()
                            .gated(gate.clone())
                    })
                    .into(),
                upnp,
                kad: Unmoved::new(kad, book.clone()),
                feed: rr_behaviour(crate::wire::FEED, OTHER_TIMEOUT, &refused, gate.as_ref()),
                recs: rr_behaviour(crate::wire::RECS, OTHER_TIMEOUT, &refused, gate.as_ref()),
                have: rr_behaviour(crate::wire::HAVE, OTHER_TIMEOUT, &refused, gate.as_ref()),
                audio: rr_behaviour(crate::wire::AUDIO, audio_timeout, &refused, gate.as_ref()),
                blob: rr_behaviour(crate::wire::BLOB, OTHER_TIMEOUT, &refused, gate.as_ref()),
                // Not gated: a peer not admitted yet presents its credentials over it.
                group: gate.is_some().then(|| rr_behaviour(crate::wire::GROUP, OTHER_TIMEOUT, &refused, None)).into(),
            })
        })
        .map_err(|e| err(&e))?
        .with_swarm_config(|c| {
            c.with_idle_connection_timeout(Duration::from_secs(60))
                .with_per_connection_event_buffer_size(CONN_EVENT_BUFFER)
        })
        // Under the 10 s an AutoNAT server gives a request: a dial back to a port a firewall drops then fails in
        // time to be reported as "not reachable", rather than timing out the request, which the client retries.
        .with_connection_timeout(DIAL_TIMEOUT)
        .build();
    Ok(swarm)
}

struct Running {
    cancel: watch::Sender<Stop>,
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
    uploads: Arc<Uploads>,
    served: Arc<ServeLog>,
    have_interval: Duration,
    audio_timeout: Duration,
    dropped_retry: Duration,
    origins: Arc<Origins>,
    dials: Arc<DialBudget>,
    downloads: Mutex<HashMap<DownloadId, Running>>,
    sessions: SessionIds,
    status: Arc<Mutex<Option<AnnounceStatus>>>,
    task: Mutex<Option<JoinHandle<()>>>,
    switches: Arc<Switches>,
    /// The providers sync rounds' lookups found after their grace ([`Node::find_providers_soon`]).
    late: LateProviders,
}

/// How long the providers a lookup found after its grace are kept for the next lookup of the key.
pub const LATE_FOR: Duration = Duration::from_secs(3600);
/// Keys whose late providers are kept: those found most recently.
const LATE_KEYS: usize = 1024;

/// Per key, the providers a lookup found after its grace, with when the last came.
#[derive(Default)]
struct LateProviders(Mutex<HashMap<DhtKey, (Instant, Vec<PeerId>)>>);

impl LateProviders {
    fn add(&self, key: DhtKey, p: PeerId) {
        let mut map = self.0.lock().unwrap();
        map.retain(|_, (t, _)| t.elapsed() < LATE_FOR);
        let (t, list) = map.entry(key).or_insert_with(|| (Instant::now(), Vec::new()));
        *t = Instant::now();
        if !list.contains(&p) && list.len() < crate::limits::PROVIDERS_PER_KEY {
            list.push(p);
        }
        if map.len() > LATE_KEYS
            && let Some(oldest) = map.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| *k)
        {
            map.remove(&oldest);
        }
    }

    /// The late providers of `key`, which go: the lookup that takes them returns them.
    fn take(&self, key: &DhtKey) -> Vec<PeerId> {
        let mut map = self.0.lock().unwrap();
        map.remove(key).filter(|(t, _)| t.elapsed() < LATE_FOR).map(|(_, l)| l).unwrap_or_default()
    }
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

/// A download store call off the async threads.
async fn store_call<T: Send + 'static>(
    f: impl FnOnce() -> szn_model::Result<T> + Send + 'static,
) -> Result<T, DownloadError> {
    Ok(tokio::task::spawn_blocking(f).await.map_err(|e| szn_model::Error::Invalid(e.to_string()))??)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Node {
    /// Starts a node: opens its stores, listens, dials the peer cache and the bootstrap list, and resumes running
    /// downloads. Must be called within a Tokio runtime.
    pub async fn start(mut cfg: NodeConfig, stores: Stores) -> Result<Self, NodeError> {
        if cfg.group.is_some() {
            // No DHT, no discovery on the local network, no public bootstrap (SPEC §13, Group nodes).
            cfg.kad_server = Some(false);
            cfg.mdns = false;
            cfg.bootstrap.clear();
        }
        #[allow(clippy::disallowed_methods, reason = "the data folder")]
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
        let switches = Arc::new(Switches::new(cfg.switches));
        tracing::debug!("timers {:?}; QUIC migration {}; switches {:?}", cfg.timers, cfg.quic_migration, cfg.switches);
        let book = Arc::new(Mutex::new(AddressBook::default()));
        let mut swarm = build_swarm(&cfg, key, store, serve_stats.refused_requests.clone(), &switches, &book)?;
        let mut reach = ReachState::new(&cfg);
        for a in &cfg.listen {
            let id = swarm.listen_on(a.clone()).map_err(|e| NodeError::Libp2p(format!("listen on {a}: {e}")))?;
            reach.listeners.push(id);
            if let Some(relay) = reach::relay_of(a) {
                reach
                    .relay_listeners
                    .insert(id, RelayListener { relay, addr: a.clone(), reserved: false, dropped: false });
            }
        }
        // Configured external addresses (a port forwarded by hand, or mapped by a host): confirmed, and tested by
        // AutoNAT (`crate::autonat`) so that the status shows whether peers can really reach them.
        for a in &cfg.external {
            swarm.add_external_address(a.clone());
        }
        for (p, addrs) in &cached {
            let mut b = book.lock().unwrap();
            addrs.iter().for_each(|a| b.add(*p, a.clone()));
        }
        for (p, addrs) in cached {
            let _ = swarm.dial(DialOpts::peer_id(p).addresses(addrs).build());
        }
        // A public node has itself in the built-in list.
        let bootstrap: Vec<Multiaddr> =
            cfg.bootstrap.iter().filter(|a| !a.iter().any(|p| p == Protocol::P2p(peer_id))).cloned().collect();
        for a in &bootstrap {
            if let Err(e) = swarm.dial(a.clone()) {
                tracing::warn!("bootstrap {a}: {e}");
            }
        }
        let pex = Arc::new(Pex::default());
        let origins = Arc::new(Origins::default());
        let uploads = Arc::new(Uploads::new(cfg.upload_slots, cfg.upload_rate));
        let served = Arc::new(ServeLog::default());
        let server = Arc::new(Server {
            stores: stores.clone(),
            dstore: dstore.clone(),
            sessions: Default::default(),
            pex: pex.clone(),
            book: book.clone(),
            uploads: uploads.clone(),
            origins: origins.clone(),
            local: peer_id,
            stats: serve_stats.clone(),
            log: served.clone(),
            decodes: Default::default(),
            group: cfg.group.clone(),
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
            held: HashMap::new(),
            unsent: HashMap::new(),
            unsent_bytes: 0,
            unsent_budget: cfg.unsent_budget,
            refusing: HashMap::new(),
            audio_timeout: cfg.audio_timeout,
            conns: HashMap::new(),
            origins: origins.clone(),
            dials: HashMap::new(),
            failed_dials: HashMap::new(),
            queries: HashMap::new(),
            providing: HashSet::new(),
            provide_queue: VecDeque::new(),
            made: VecDeque::new(),
            announcer,
            announcing: false,
            status: status.clone(),
            stores: stores.clone(),
            dstore: dstore.clone(),
            per_hour: cfg.announce_per_hour,
            assume_reachable: cfg.assume_reachable,
            bootstrapped: false,
            announce_tick: cfg.announce_tick,
            reach,
            hole_punching: cfg.hole_punching,
            punch: HashMap::new(),
            gate: cfg.group.as_ref().map(|g| g.gate.clone()),
            switches: switches.clone(),
            bootstrap,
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
                uploads,
                served,
                have_interval: cfg.have_interval,
                audio_timeout: cfg.audio_timeout,
                dropped_retry: cfg.dropped_retry,
                origins,
                dials: Arc::default(),
                downloads: Mutex::default(),
                sessions: SessionIds::default(),
                status,
                task: Mutex::new(Some(handle)),
                switches,
                late: LateProviders::default(),
            }),
        };
        // Previews are not kept across restarts.
        let ds = node.inner.dstore.clone();
        blocking(move || -> szn_model::Result<()> {
            for i in ds.list()?.into_iter().filter(|i| i.preview) {
                ds.remove(i.id)?;
            }
            Ok(())
        })
        .await??;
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

    /// What the node knows about its reachability, relays and paths.
    pub async fn net_status(&self) -> Result<NetStatus, NodeError> {
        self.ask(Command::Status).await
    }

    /// Sets the switches while the node runs (a phone's network changed type, the local network permission changed;
    /// see [`crate::mobile`]). Running downloads see the change within a second.
    pub fn set_switches(&self, s: SwitchState) {
        let before = self.inner.switches.set(s);
        if before != s {
            let _ = self.req.tx.send(Command::Switched(before));
        }
    }

    /// What the switches are set to.
    pub fn switches(&self) -> SwitchState {
        self.inner.switches.get()
    }

    /// The device moved to another network: external addresses, reachability, relay reservations, mDNS and UPnP
    /// start over, TCP and relayed connections close, and the bootstrap peers are dialled again.
    pub fn network_changed(&self) {
        let _ = self.req.tx.send(Command::NetworkChanged);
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
    /// `/szn/feed/1`). At most 8 syncs with one peer run at once; session IDs are reused. A sync that fails returns
    /// what it did before with the error.
    pub async fn sync_feed(&self, peer: PeerId, authors: Vec<PublicKey>) -> Result<SyncReport, SyncFailed> {
        self.sync_feed_typed(peer, authors, None).await
    }

    /// [`Node::sync_feed`], as a typed session when `types` is given: only the authors' entries of those types
    /// (SPEC §9).
    pub async fn sync_feed_typed(
        &self,
        peer: PeerId,
        authors: Vec<PublicKey>,
        types: Option<Vec<String>>,
    ) -> Result<SyncReport, SyncFailed> {
        // A round whose connection closed is not sent again (rounds have state), but the whole sync starts again
        // once, over the peer's other connection: hole punching closes the relayed one a sync often began on.
        let mut again = true;
        let mut earlier = SyncReport::default();
        loop {
            let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let relay_only = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let guard = self.inner.sessions.take(peer).await;
            let req = self.req.clone();
            let r = feed::sync_typed(
                self.inner.stores.entries.clone(),
                self.inner.stores.blobs.clone(),
                authors.clone(),
                types.clone(),
                guard.id,
                |m| {
                    let req = req.clone();
                    let closed = closed.clone();
                    let relay_only = relay_only.clone();
                    async move {
                        match req.request(peer, Request::Feed(m)).await {
                            Ok(Response::Feed(r)) => Ok(r),
                            Ok(_) => Err("answer of another protocol".into()),
                            Err(e) => {
                                if e == RequestError::ConnectionClosed {
                                    closed.store(true, Ordering::Relaxed);
                                }
                                if e == RequestError::RelayOnly {
                                    relay_only.store(true, Ordering::Relaxed);
                                }
                                Err(e.to_string())
                            }
                        }
                    }
                },
            )
            .await;
            drop(guard);
            // What an earlier attempt stored counts with this one.
            let (mut report, error) = match r {
                Ok(report) => (report, None),
                Err(SyncFailed { error, report }) => (report, Some(error)),
            };
            report.after(&earlier);
            let request_failed = matches!(error, Some(SyncError::Request(_)));
            if request_failed && relay_only.load(Ordering::Relaxed) {
                return Err(SyncFailed { error: SyncError::RelayOnly, report });
            }
            if again && request_failed && closed.load(Ordering::Relaxed) {
                tracing::debug!(%peer, "feed sync: connection closed, starting again");
                again = false;
                earlier = report;
                continue;
            }
            return match error {
                None => Ok(report),
                Some(error) => Err(SyncFailed { error, report }),
            };
        }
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

    /// Providers of a DHT key for a sync round (SPEC §8, Lookups), each with when it was found (the node dials it
    /// then): those found until `grace` after the first one came, or until the lookup ends, or none when none came
    /// within `first`; then those an earlier lookup of the key found after its grace (found now: they were not
    /// dialled for this lookup). The lookup goes on meanwhile, up to `wait`, and what it finds from then on is kept
    /// for the next lookup of the key (for up to [`LATE_FOR`]).
    pub async fn find_providers_soon(
        &self,
        key: DhtKey,
        wait: Duration,
        first: Duration,
        grace: Duration,
    ) -> Vec<(PeerId, tokio::time::Instant)> {
        let mut rx = self.req.providers(key);
        let start = tokio::time::Instant::now();
        let end = start + wait;
        let mut until = end.min(start + first);
        let mut out: Vec<(PeerId, tokio::time::Instant)> = Vec::new();
        let ended = loop {
            match tokio::time::timeout_at(until, rx.recv()).await {
                Ok(Some(p)) => {
                    let now = tokio::time::Instant::now();
                    if out.is_empty() {
                        until = end.min(now + grace);
                    }
                    if !out.iter().any(|(q, _)| *q == p) {
                        out.push((p, now));
                    }
                }
                Ok(None) => break true,
                Err(_) => break false,
            }
        };
        let earlier = self.inner.late.take(&key);
        if !ended && tokio::time::Instant::now() < end {
            let (inner, found): (_, Vec<PeerId>) = (self.inner.clone(), out.iter().map(|(p, _)| *p).collect());
            tokio::spawn(async move {
                let _ = tokio::time::timeout_at(end, async {
                    while let Some(p) = rx.recv().await {
                        if !found.contains(&p) {
                            inner.late.add(key, p);
                        }
                    }
                })
                .await;
            });
        }
        let now = tokio::time::Instant::now();
        for p in earlier {
            if !out.iter().any(|(q, _)| *q == p) {
                out.push((p, now));
            }
        }
        out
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
            audio_timeout: self.inner.audio_timeout,
            dropped_retry: self.inner.dropped_retry,
            origins: self.inner.origins.clone(),
            dials: self.inner.dials.clone(),
            switches: self.inner.switches.clone(),
        }
    }

    fn spawn_download(&self, id: DownloadId, spec: DownloadSpec) {
        let stats = Arc::new(Mutex::new(DownloadStats::default()));
        let (cancel, cancel_rx) = watch::channel(Stop::Go);
        let (done_tx, done) = watch::channel(None);
        let ctx = self.ctx();
        let st = stats.clone();
        let handle = tokio::spawn(async move {
            let stop = cancel_rx.clone();
            let r = download::run(ctx, id, spec, st, cancel_rx).await;
            let r = r.unwrap_or_else(|| match *stop.borrow() {
                Stop::Pause => DownloadState::Paused,
                _ => DownloadState::Failed("cancelled".into()),
            });
            let _ = done_tx.send(Some(r));
        });
        self.inner.downloads.lock().unwrap().insert(id, Running { cancel, stats, done, handle: Some(handle) });
    }

    /// Downloads with progress.
    pub async fn downloads(&self) -> Result<Vec<DownloadInfo>, NodeError> {
        let ds = self.inner.dstore.clone();
        let stores = self.inner.stores.clone();
        Ok(blocking(move || {
            // Blobs fetched whole are in the blob store, and what the node held when the download started is done too.
            ds.list_with(&|id, track| {
                if track {
                    matches!(stores.library.holding(&PcmId(*id)), Ok(Some(TrackHolding::Complete)))
                } else {
                    matches!(stores.blobs.size(&BlobHash(*id)), Ok(Some(_)))
                }
            })
        })
        .await??)
    }

    /// Pauses a running download: the scheduler stops, its verified pieces stay, and its state is
    /// [`DownloadState::Paused`] (not resumed when the node starts). Waiters of the download get `Paused`. Pausing a
    /// paused download does nothing; one that already ended is refused.
    pub async fn pause(&self, id: DownloadId) -> Result<(), DownloadError> {
        let running = self
            .inner
            .downloads
            .lock()
            .unwrap()
            .get_mut(&id)
            .map(|r| (r.cancel.clone(), r.handle.take(), r.done.clone()));
        let Some((cancel, handle, done)) = running else {
            return match self.state_of(id).await? {
                DownloadState::Paused => Ok(()),
                s => Err(DownloadError::NotRunning(id, format!("{s:?}"))),
            };
        };
        let _ = cancel.send(Stop::Pause);
        if let Some(h) = handle {
            let _ = h.await;
        }
        let ended = done.borrow().clone();
        match ended {
            Some(DownloadState::Paused) | None => {
                let ds = self.inner.dstore.clone();
                store_call(move || ds.set_state(id, &DownloadState::Paused)).await?;
                Ok(())
            }
            Some(s) => Err(DownloadError::NotRunning(id, format!("{s:?}"))),
        }
    }

    /// Resumes a paused download (or a running one this node does not run, e.g. after a start without resume): its
    /// scheduler starts again from the pieces kept, as after a restart.
    pub async fn resume(&self, id: DownloadId) -> Result<(), DownloadError> {
        let running = self.inner.downloads.lock().unwrap().get(&id).is_some_and(|r| r.done.borrow().is_none());
        if running {
            return Ok(());
        }
        match self.state_of(id).await? {
            DownloadState::Paused | DownloadState::Running => {}
            s => return Err(DownloadError::NotRunning(id, format!("{s:?}"))),
        }
        let ds = self.inner.dstore.clone();
        let spec = store_call(move || {
            ds.set_state(id, &DownloadState::Running)?;
            ds.spec(id)
        })
        .await?
        .ok_or(DownloadError::Unknown(id))?;
        self.spawn_download(id, spec);
        Ok(())
    }

    async fn state_of(&self, id: DownloadId) -> Result<DownloadState, DownloadError> {
        let ds = self.inner.dstore.clone();
        let info = store_call(move || ds.info(id)).await?;
        info.map(|i| i.state).ok_or(DownloadError::Unknown(id))
    }

    /// Changes the upload slots and rate (`None`: unlimited) while the node runs.
    pub fn set_upload_limits(&self, slots: usize, rate: Option<u64>) {
        self.inner.uploads.set(slots, rate);
    }

    /// Peers sent pieces within `within`, per peer and version.
    pub fn uploads(&self, within: Duration) -> Vec<Upload> {
        self.inner.served.uploads(within)
    }

    /// Bytes of these tracks and blobs sent to peers since the node started.
    pub fn sent_of(&self, ids: &[[u8; 32]]) -> u64 {
        self.inner.served.sent_of(ids)
    }

    /// Bytes per second sent to peers (all uploads).
    pub fn upload_rate(&self) -> u64 {
        self.inner.served.rate()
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
            let _ = r.cancel.send(Stop::Cancel);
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
    /// Others holding the node may still call it: waiting on a download it stopped ends, and calls that need its
    /// connections fail; its stores close when the last of them lets it go.
    pub async fn shutdown(&self) {
        let running: Vec<Running> = self.inner.downloads.lock().unwrap().drain().map(|(_, r)| r).collect();
        for mut r in running {
            let _ = r.cancel.send(Stop::Cancel);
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
