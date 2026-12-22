//! The responder side of the peer protocols (SPEC §9), the address book, peer exchange for `Have`, and upload slots
//! and rate.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use szn_model::{
    BlobHash, BlobStore, ContentId, EntryStore, FindKeys, OutboardStore, PcmId, PieceDecoder, PieceSource, PublicKey,
    TocId, TrackHolding, VersionId,
};

use crate::dstore::DownloadStore;
use crate::feed::FeedSessions;
use crate::group::GroupMode;
use crate::limits::{
    AUDIO_DATA_MAX, AUDIO_TIMEOUT, HAVE_PEER_ADDRS, HAVE_PEERS, OTHER_TIMEOUT, PACE_BACKLOG_MAX, PIECE, SMALL_BLOB_MAX,
};
use crate::origin::{AddrKey, Origins};
use crate::pieces::piece_count;
use crate::served::ServeLog;
use crate::wire::{
    AudioRequest, AudioResponse, BlobRequest, BlobResponse, Bytes, FeedRequest, FeedResponse, GroupRequest,
    GroupResponse, HaveRequest, HaveResponse, RecsRequest, RecsResponse, Refusal, WireHolding, WirePeer,
};

/// The stores a node works against (SPEC §8–§10). Phase B passes `szn-store` (entries, blobs, announces) and
/// `szn-audio` (library pieces, outboards, decoder) implementations.
#[derive(Clone)]
pub struct Stores {
    /// Entries.
    pub entries: Arc<dyn EntryStore>,
    /// Blobs.
    pub blobs: Arc<dyn BlobStore>,
    /// Outboards of library tracks and blobs.
    pub outboards: Arc<dyn OutboardStore>,
    /// Pieces of library tracks.
    pub library: Arc<dyn PieceSource>,
    /// Turns received `PieceAudio` into bytes of `S`.
    pub decoder: Arc<dyn PieceDecoder>,
    /// What to announce.
    pub announces: Arc<dyn szn_model::AnnounceSource>,
}

/// A request of any protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// `/szn/feed/1`.
    Feed(FeedRequest),
    /// `/szn/recs/1`.
    Recs(RecsRequest),
    /// `/szn/have/1`.
    Have(HaveRequest),
    /// `/szn/audio/1`.
    Audio(AudioRequest),
    /// `/szn/blob/1`.
    Blob(BlobRequest),
    /// `/szn/group/1` (group nodes only).
    Group(GroupRequest),
}

/// A response of any protocol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// `/szn/feed/1`.
    Feed(FeedResponse),
    /// `/szn/recs/1`.
    Recs(RecsResponse),
    /// `/szn/have/1`.
    Have(HaveResponse),
    /// `/szn/audio/1`.
    Audio(AudioResponse),
    /// `/szn/blob/1`.
    Blob(BlobResponse),
    /// `/szn/group/1`.
    Group(GroupResponse),
}

impl Request {
    /// The `busy` response of this request's protocol.
    pub fn busy(&self) -> Response {
        match self {
            Self::Feed(_) => Response::Feed(FeedResponse::Busy),
            Self::Recs(_) => Response::Recs(RecsResponse::Busy),
            Self::Have(_) => Response::Have(HaveResponse::Busy),
            Self::Audio(_) => Response::Audio(AudioResponse::Busy),
            Self::Blob(_) => Response::Blob(BlobResponse::Busy),
            Self::Group(_) => Response::Group(GroupResponse::Busy),
        }
    }

    fn refused(&self, r: Refusal) -> Response {
        match self {
            Self::Feed(_) => Response::Feed(FeedResponse::Refused(r)),
            Self::Recs(_) => Response::Recs(RecsResponse::Refused(r)),
            Self::Have(_) => Response::Have(HaveResponse::Refused(r)),
            Self::Audio(_) => Response::Audio(AudioResponse::Refused(r)),
            Self::Blob(_) => Response::Blob(BlobResponse::Refused(r)),
            // `/szn/group/1` has no generic refusal: a failed answer is `busy`.
            Self::Group(_) => Response::Group(GroupResponse::Busy),
        }
    }
}

impl Response {
    /// Whether this is a `busy` response.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Feed(FeedResponse::Busy)
                | Self::Recs(RecsResponse::Busy)
                | Self::Have(HaveResponse::Busy)
                | Self::Audio(AudioResponse::Busy)
                | Self::Blob(BlobResponse::Busy)
                | Self::Group(GroupResponse::Busy)
        )
    }

    /// Bytes of payload, for the upload rate.
    pub(crate) fn payload_len(&self) -> u64 {
        match self {
            Self::Audio(AudioResponse::Outboard { data, .. })
            | Self::Audio(AudioResponse::PieceBlob { data })
            | Self::Blob(BlobResponse::Blob { data }) => data.0.len() as u64,
            Self::Audio(AudioResponse::PieceAudio { flac, .. }) => flac.0.len() as u64,
            Self::Feed(FeedResponse::Entries { entries, key_entries, blobs })
            | Self::Recs(RecsResponse::Found { entries, key_entries, blobs, .. }) => {
                entries.iter().chain(key_entries).map(|e| e.0.entry_bytes.len() as u64 + 64).sum::<u64>()
                    + blobs.iter().map(|b| b.0.len() as u64).sum::<u64>()
            }
            _ => 0,
        }
    }
}

/// Addresses of peers: from identify, Kademlia, `Have` responses, download specs and dials. An address where a dial of
/// a peer reached another peer, or this node, is *moved* (SPEC §8): it is not taken for the peer again for
/// [`MOVED_FOR`], or until the peer connects.
#[derive(Default)]
pub struct AddressBook {
    addrs: HashMap<PeerId, Vec<Multiaddr>>,
    /// Each peer's moved addresses, most recent first, with when.
    moved: HashMap<PeerId, Vec<(Multiaddr, Instant)>>,
}

/// Addresses kept per peer.
const ADDRS_PER_PEER: usize = 16;

/// How long an address where a dial of a peer found another peer is not dialled for it (SPEC §8). A restored node's
/// old peer IDs stay in provider records for up to 48 hours, at the address the node now answers at with its new ID.
pub const MOVED_FOR: Duration = Duration::from_secs(3600);

/// Peers whose moved addresses are kept: those with the most recent.
const MOVED_PEERS: usize = 1024;

/// Whether an address goes through a relay.
pub fn is_relayed(a: &Multiaddr) -> bool {
    a.iter().any(|p| matches!(p, Protocol::P2pCircuit))
}

/// The IP address of a direct connection's address; `None` for a relayed one.
pub fn ip_of(a: &Multiaddr) -> Option<IpAddr> {
    if is_relayed(a) {
        return None;
    }
    a.iter().find_map(|p| match p {
        Protocol::Ip4(ip) => Some(IpAddr::V4(ip)),
        Protocol::Ip6(ip) => Some(IpAddr::V6(ip)),
        _ => None,
    })
}

/// An address without its trailing `/p2p/<peer>` of `peer`.
pub fn strip_peer(mut a: Multiaddr, peer: &PeerId) -> Multiaddr {
    if let Some(Protocol::P2p(p)) = a.iter().last()
        && p == *peer
    {
        a.pop();
    }
    a
}

impl AddressBook {
    /// Adds an address (without a trailing `/p2p/` of the peer), unless it is moved.
    pub fn add(&mut self, peer: PeerId, addr: Multiaddr) {
        let addr = strip_peer(addr, &peer);
        if addr.is_empty() || self.is_moved(&peer, &addr) {
            return;
        }
        let list = self.addrs.entry(peer).or_default();
        if let Some(i) = list.iter().position(|a| *a == addr) {
            let a = list.remove(i);
            list.insert(0, a);
            return;
        }
        list.insert(0, addr);
        list.truncate(ADDRS_PER_PEER);
    }

    /// The addresses of a peer, most recent first.
    pub fn get(&self, peer: &PeerId) -> Vec<Multiaddr> {
        self.addrs.get(peer).cloned().unwrap_or_default()
    }

    /// A dial of `peer` at `addr` reached another peer, or this node: `peer` is not there. The address goes, and is
    /// not taken for it again for [`MOVED_FOR`].
    pub fn moved(&mut self, peer: PeerId, addr: Multiaddr) {
        self.moved_at(peer, addr, Instant::now());
    }

    fn moved_at(&mut self, peer: PeerId, addr: Multiaddr, at: Instant) {
        let addr = strip_peer(addr, &peer);
        if let Some(list) = self.addrs.get_mut(&peer) {
            list.retain(|a| *a != addr);
            if list.is_empty() {
                self.addrs.remove(&peer);
            }
        }
        self.moved.retain(|_, list| {
            list.retain(|(_, t)| t.elapsed() < MOVED_FOR);
            !list.is_empty()
        });
        let list = self.moved.entry(peer).or_default();
        list.retain(|(a, _)| *a != addr);
        list.insert(0, (addr, at));
        list.truncate(ADDRS_PER_PEER);
        if self.moved.len() > MOVED_PEERS
            && let Some(oldest) = self.moved.iter().min_by_key(|(_, l)| l[0].1).map(|(p, _)| *p)
        {
            self.moved.remove(&oldest);
        }
    }

    /// `peer` connected: its moved addresses are forgotten.
    pub fn connected(&mut self, peer: &PeerId) {
        self.moved.remove(peer);
    }

    /// Whether a dial of `peer` found another peer at one of its addresses within [`MOVED_FOR`], with no connection
    /// since: what other sources give of its addresses (the Kademlia query or routing table) may be moved ones too.
    pub fn has_moved(&self, peer: &PeerId) -> bool {
        self.moved.get(peer).is_some_and(|l| l.iter().any(|(_, t)| t.elapsed() < MOVED_FOR))
    }

    /// Whether `addr` (with or without a trailing `/p2p/` of the peer) is a moved address of `peer`.
    pub fn is_moved_addr(&self, peer: &PeerId, addr: &Multiaddr) -> bool {
        self.is_moved(peer, &strip_peer(addr.clone(), peer))
    }

    fn is_moved(&self, peer: &PeerId, addr: &Multiaddr) -> bool {
        self.moved.get(peer).is_some_and(|l| l.iter().any(|(a, t)| a == addr && t.elapsed() < MOVED_FOR))
    }
}

/// Peer exchange for `Have` (SPEC §9): peers known to serve a version. A peer is known to serve it when a `Have`
/// response of ours showed it holding pieces of the version, or when it fetched a piece from this node after asking
/// `Have {version}` (a downloader serves its verified pieces at once).
#[derive(Default)]
pub struct Pex {
    inner: Mutex<PexInner>,
}

#[derive(Default)]
struct PexInner {
    serving: HashMap<VersionId, Vec<(PeerId, Instant)>>,
    asked: HashMap<PeerId, (VersionId, Instant)>,
}

/// Peers remembered per version.
const PEX_PER_VERSION: usize = 200;

impl Pex {
    /// `peer` serves pieces of `version`.
    pub fn note_serving(&self, version: VersionId, peer: PeerId) {
        let mut i = self.inner.lock().unwrap();
        let list = i.serving.entry(version).or_default();
        list.retain(|(p, _)| *p != peer);
        list.insert(0, (peer, Instant::now()));
        list.truncate(PEX_PER_VERSION);
    }

    /// `peer` asked `Have {version}`.
    pub fn note_asked(&self, peer: PeerId, version: VersionId) {
        let mut i = self.inner.lock().unwrap();
        i.asked.insert(peer, (version, Instant::now()));
        if i.asked.len() > 10_000 {
            let cutoff = Instant::now() - Duration::from_secs(3600);
            i.asked.retain(|_, (_, t)| *t > cutoff);
        }
    }

    /// `peer` fetched a piece: if it asked about a version, it now serves it.
    pub fn note_fetched(&self, peer: PeerId) {
        let v = self.inner.lock().unwrap().asked.get(&peer).map(|(v, _)| *v);
        if let Some(v) = v {
            self.note_serving(v, peer);
        }
    }

    /// Up to `n` peers serving `version`, most recently seen first, without `exclude`.
    pub fn peers(&self, version: &VersionId, exclude: &[PeerId], n: usize) -> Vec<PeerId> {
        let i = self.inner.lock().unwrap();
        i.serving
            .get(version)
            .map(|l| l.iter().map(|(p, _)| *p).filter(|p| !exclude.contains(p)).take(n).collect())
            .unwrap_or_default()
    }
}

/// Upload slots (peers served audio at once) and the upload rate (SPEC §9 settings), changeable while the node runs.
pub struct Uploads {
    slots: AtomicUsize,
    /// Bytes per second; 0: unlimited.
    rate: AtomicU64,
    state: Mutex<Slots>,
    next_free: tokio::sync::Mutex<Instant>,
}

/// A peer keeps its upload slot this long after its last audio request was served, so that a downloader between
/// requests is not pushed out.
const SLOT_LINGER: Duration = Duration::from_secs(3);

/// An address refused a slot counts as waiting this long after the refusal (a downloader asks a busy peer again
/// after 1 s).
const SLOT_WAIT: Duration = Duration::from_secs(3);

/// Who holds the upload slots. Peers count by address ([`AddrKey`]); while every slot is taken and another address
/// waits, an address with more than its share (the slots over the addresses holding or waiting) gives slots up.
#[derive(Default)]
struct Slots {
    held: HashMap<PeerId, Slot>,
    /// Addresses refused a slot while under their share, by the time of the last refusal.
    waiting: HashMap<AddrKey, Instant>,
    /// Slots given up for a waiting address, kept for it until it asks again (or `SLOT_WAIT` passes).
    reserved: Vec<(AddrKey, Instant)>,
}

struct Slot {
    key: AddrKey,
    /// Requests being answered.
    n: usize,
    /// When the last request ended.
    last: Instant,
    /// The last request was served: the slot lingers.
    linger: bool,
    /// Taking no more requests: given up for this waiting address once the ones in progress end.
    closing: Option<AddrKey>,
}

impl Slots {
    fn prune(&mut self, now: Instant) {
        self.held.retain(|_, s| s.n > 0 || (s.linger && now.duration_since(s.last) < SLOT_LINGER));
        self.waiting.retain(|_, t| now.duration_since(*t) < SLOT_WAIT);
        self.reserved.retain(|(_, t)| now.duration_since(*t) < SLOT_WAIT);
    }

    fn acquire(&mut self, slots: usize, peer: PeerId, key: AddrKey, now: Instant) -> bool {
        self.prune(now);
        if let Some(s) = self.held.get_mut(&peer) {
            if s.closing.is_some() {
                return false;
            }
            s.n += 1;
            return true;
        }
        let new = Slot { key, n: 1, last: now, linger: false, closing: None };
        if let Some(i) = self.reserved.iter().position(|(k, _)| *k == key) {
            self.reserved.swap_remove(i);
            self.held.insert(peer, new);
            self.waiting.remove(&key);
            return true;
        }
        // Slots per address, those closing left out; the share of each address holding or waiting.
        let mut count: HashMap<AddrKey, usize> = HashMap::new();
        for s in self.held.values().filter(|s| s.closing.is_none()) {
            *count.entry(s.key).or_default() += 1;
        }
        let mut addrs: HashSet<AddrKey> = self.held.values().map(|s| s.key).collect();
        addrs.extend(self.waiting.keys().copied());
        addrs.insert(key);
        let share = (slots / addrs.len()).max(1);
        let mine = self.held.values().filter(|s| s.key == key).count();
        let others_wait = self.waiting.keys().any(|k| *k != key);
        if self.held.len() + self.reserved.len() < slots && (!others_wait || mine < share) {
            self.held.insert(peer, new);
            self.waiting.remove(&key);
            return true;
        }
        if mine >= share {
            return false;
        }
        // Every slot is taken and this address has less than its share: it waits, and the address furthest over
        // its share gives up a slot, a lingering one at once, else the one with the fewest requests in progress
        // once they end. One slot at a time per waiting address.
        self.waiting.insert(key, now);
        if self.reserved.iter().any(|(k, _)| *k == key) || self.held.values().any(|s| s.closing == Some(key)) {
            return false;
        }
        let Some(over) =
            count.iter().filter(|(k, n)| **k != key && **n > share).max_by_key(|(_, n)| **n).map(|(k, _)| *k)
        else {
            return false;
        };
        let victim = self
            .held
            .iter()
            .filter(|(_, s)| s.key == over && s.closing.is_none())
            .min_by_key(|(_, s)| (s.n, s.last))
            .map(|(p, s)| (*p, s.n));
        match victim {
            Some((v, 0)) => {
                self.held.remove(&v);
                self.held.insert(peer, new);
                self.waiting.remove(&key);
                true
            }
            Some((v, _)) => {
                if let Some(s) = self.held.get_mut(&v) {
                    s.closing = Some(key);
                }
                false
            }
            None => false,
        }
    }

    fn release(&mut self, peer: PeerId, served: bool, now: Instant) {
        let Some(s) = self.held.get_mut(&peer) else { return };
        s.n = s.n.saturating_sub(1);
        s.last = now;
        s.linger = served;
        if s.n == 0 {
            if let Some(k) = s.closing {
                self.reserved.push((k, now));
                self.held.remove(&peer);
            } else if !served {
                self.held.remove(&peer);
            }
        }
    }
}

impl Uploads {
    /// `slots` peers at once; `rate` bytes per second (`None`: unlimited).
    pub fn new(slots: usize, rate: Option<u64>) -> Self {
        Self {
            slots: AtomicUsize::new(slots),
            rate: AtomicU64::new(rate.unwrap_or(0)),
            state: Mutex::default(),
            next_free: tokio::sync::Mutex::new(Instant::now()),
        }
    }

    /// Changes the slots and the rate. Peers holding a slot keep it; fewer slots apply as they leave.
    pub fn set(&self, slots: usize, rate: Option<u64>) {
        self.slots.store(slots, Ordering::Relaxed);
        self.rate.store(rate.unwrap_or(0), Ordering::Relaxed);
    }

    /// Takes a slot for one request of `peer`, which counts against address `key`; `false` if every slot is held
    /// by other peers (or the peer's slot is being given up to another address).
    pub fn acquire(&self, peer: PeerId, key: AddrKey) -> bool {
        self.state.lock().unwrap().acquire(self.slots.load(Ordering::Relaxed), peer, key, Instant::now())
    }

    /// Ends one request of `peer`. After a served request the slot lingers; after one that was not (not found),
    /// it is free at once.
    pub fn release(&self, peer: PeerId, served: bool) {
        self.state.lock().unwrap().release(peer, served, Instant::now());
    }

    /// Waits until `bytes` may be sent under the upload rate. `false` at once instead (the asker would rather hear
    /// `busy` than time out) if the answers already waiting take more than [`PACE_BACKLOG_MAX`], or if this answer
    /// would go out only after `deadline` (when its asker gives up); a refused answer takes nothing of the rate.
    pub async fn pace(&self, bytes: u64, deadline: Instant) -> bool {
        let rate = self.rate.load(Ordering::Relaxed);
        if bytes == 0 || rate == 0 {
            return true;
        }
        let done = {
            let mut next = self.next_free.lock().await;
            let now = Instant::now();
            let start = (*next).max(now);
            let done = start + Duration::from_secs_f64(bytes as f64 / rate as f64);
            if start > now + PACE_BACKLOG_MAX || done > deadline {
                return false;
            }
            *next = done;
            done
        };
        tokio::time::sleep_until(done.into()).await;
        true
    }
}

/// An upload slot held for one request: released when dropped (a request that panicked included).
struct UploadSlot {
    uploads: Arc<Uploads>,
    peer: PeerId,
    served: bool,
}

impl Drop for UploadSlot {
    fn drop(&mut self) {
        self.uploads.release(self.peer, self.served);
    }
}

/// Counters of what the responder did.
#[derive(Default)]
pub struct ServeStats {
    /// Requests answered `busy` because the peer had 8 in progress.
    pub busy_inbound: AtomicU64,
    /// Requests answered `busy` because the peer had 32 whose answers were not yet sent, or because the answers not
    /// yet sent to all peers reached their budget.
    pub busy_unsent: AtomicU64,
    /// The most bytes of answers not yet sent at once.
    pub unsent_peak: AtomicU64,
    /// Audio requests answered `busy` because every upload slot was taken (requests for what this node does not
    /// hold take no slot).
    pub busy_slots: AtomicU64,
    /// Audio and blob requests answered `busy` because the answers waiting for the upload rate already took 30 s.
    pub busy_rate: AtomicU64,
    /// Requests that failed after they were read (the answer could not be sent, or timed out).
    pub inbound_failures: AtomicU64,
    /// Requests refused while reading: over 1 MiB, undecodable, or the stream failed (libp2p resets the stream).
    pub refused_requests: Arc<AtomicU64>,
    /// Track and blob pieces served.
    pub pieces_served: AtomicU64,
}

/// One whole decode at a time per asking peer (SPEC §9): audio requests that take a decode of a whole track, or a
/// whole ZIP member inflated, wait while the same peer has one running.
#[derive(Default)]
pub(crate) struct DecodeTurns {
    busy: Mutex<HashSet<PeerId>>,
    freed: Condvar,
}

/// A peer's turn to decode, given back when dropped.
pub(crate) struct DecodeTurn<'a> {
    turns: &'a DecodeTurns,
    peer: PeerId,
}

impl DecodeTurns {
    /// Waits for `peer`'s turn, at most `wait`; `None` if it did not come.
    pub(crate) fn take(&self, peer: PeerId, wait: Duration) -> Option<DecodeTurn<'_>> {
        let busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        let (mut busy, _) =
            self.freed.wait_timeout_while(busy, wait, |b| b.contains(&peer)).unwrap_or_else(|e| e.into_inner());
        // A turn is made only when taken: dropping one gives the peer's turn back, and takes the lock held here.
        if busy.insert(peer) { Some(DecodeTurn { turns: self, peer }) } else { None }
    }
}

impl Drop for DecodeTurn<'_> {
    fn drop(&mut self) {
        self.turns.busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.peer);
        self.turns.freed.notify_all();
    }
}

/// Answers requests.
pub struct Server {
    pub(crate) stores: Stores,
    pub(crate) dstore: Arc<DownloadStore>,
    pub(crate) sessions: FeedSessions,
    pub(crate) pex: Arc<Pex>,
    pub(crate) book: Arc<Mutex<AddressBook>>,
    pub(crate) uploads: Arc<Uploads>,
    pub(crate) origins: Arc<Origins>,
    pub(crate) local: PeerId,
    pub(crate) stats: Arc<ServeStats>,
    pub(crate) log: Arc<ServeLog>,
    pub(crate) decodes: DecodeTurns,
    /// A group node's admission and `/szn/group/1` handler.
    pub(crate) group: Option<GroupMode>,
}

impl Server {
    /// Answers one request of `peer`.
    pub async fn handle(self: Arc<Self>, peer: PeerId, req: Request) -> Response {
        let arrived = Instant::now();
        let piece_of = match &req {
            Request::Audio(AudioRequest::PieceAudio { pcm_id, .. }) => Some(pcm_id.0),
            Request::Audio(AudioRequest::PieceBlob { hash, .. }) | Request::Blob(BlobRequest::Get { hash }) => {
                Some(hash.0)
            }
            _ => None,
        };
        // A peer counts against its address; a relayed one against its relay's (SPEC §9 "Upload slots").
        let key = self.origins.get(&peer).map_or(AddrKey::Peer(peer), |o| o.key);
        let s = self.clone();
        let fallback = req.refused(Refusal::Internal);
        let busy = req.busy();
        let resp = tokio::task::spawn_blocking(move || {
            // An audio request takes an upload slot only for what this node holds; the others are answered (not
            // found) without one.
            let mut slot = None;
            if let Request::Audio(a) = &req
                && s.will_serve(a)
            {
                if !s.uploads.acquire(peer, key) {
                    s.stats.busy_slots.fetch_add(1, Ordering::Relaxed);
                    return req.busy();
                }
                slot = Some(UploadSlot { uploads: s.uploads.clone(), peer, served: false });
            }
            let resp = s.answer(peer, req);
            if let Some(slot) = &mut slot {
                slot.served = matches!(
                    resp,
                    Response::Audio(
                        AudioResponse::Outboard { .. }
                            | AudioResponse::PieceAudio { .. }
                            | AudioResponse::PieceBlob { .. }
                    )
                );
            }
            resp
        })
        .await
        .unwrap_or(fallback);
        // The upload rate holds back only audio and blob answers (SPEC §9): feed, recs, `Have` and group answers go
        // at once, and their bytes do not count against it. The asker gives up the protocol's timeout after it sent
        // the request.
        let timeout = match resp {
            Response::Audio(_) => Some(AUDIO_TIMEOUT),
            Response::Blob(_) => Some(OTHER_TIMEOUT),
            _ => None,
        };
        if let Some(t) = timeout
            && !self.uploads.pace(resp.payload_len(), arrived + t).await
        {
            self.stats.busy_rate.fetch_add(1, Ordering::Relaxed);
            return busy;
        }
        if let Some(id) = piece_of
            && matches!(
                resp,
                Response::Audio(AudioResponse::PieceAudio { .. } | AudioResponse::PieceBlob { .. })
                    | Response::Blob(BlobResponse::Blob { .. })
            )
        {
            self.log.sent(peer, id, resp.payload_len());
        }
        resp
    }

    /// Whether this node holds what an audio request asks for, from lookups only (nothing read or encoded).
    fn will_serve(&self, r: &AudioRequest) -> bool {
        let held = |id: &[u8; 32], k: Option<u32>| match self.holding(&PcmId(*id)) {
            Ok(Some(TrackHolding::Complete)) => true,
            Ok(Some(TrackHolding::Partial(b))) => k.is_none_or(|k| b.get(k)),
            _ => false,
        };
        let blob = |h: &[u8; 32], k: Option<u32>| match self.stores.blobs.size(&BlobHash(*h)) {
            Ok(Some(size)) => k.is_none_or(|k| k < piece_count(size)),
            _ => self.dstore.verified(h).is_ok_and(|v| k.map_or(!v.is_empty(), |k| v.contains(&k))),
        };
        match r {
            AudioRequest::Outboard { id, len, .. } => {
                *len as u64 <= AUDIO_DATA_MAX && (held(&id.0, None) || blob(&id.0, None))
            }
            AudioRequest::PieceAudio { pcm_id, k } => held(&pcm_id.0, Some(*k)),
            AudioRequest::PieceBlob { hash, k } => blob(&hash.0, Some(*k)),
        }
    }

    fn answer(&self, peer: PeerId, req: Request) -> Response {
        match req {
            Request::Feed(r) => Response::Feed(self.feed(peer, r)),
            Request::Recs(r) => Response::Recs(self.recs(r)),
            Request::Have(r) => Response::Have(self.have(peer, r)),
            Request::Audio(r) => Response::Audio(self.audio(peer, r)),
            Request::Blob(r) => Response::Blob(self.blob(r)),
            Request::Group(r) => Response::Group(self.group(peer, r)),
        }
    }

    fn group(&self, peer: PeerId, r: GroupRequest) -> GroupResponse {
        let Some(g) = &self.group else { return GroupResponse::Busy };
        match g.handler.handle(peer, r) {
            GroupResponse::Admitted { .. } => GroupResponse::Admitted { fresh: g.gate.shut_out(&peer) },
            other => other,
        }
    }

    fn feed(&self, peer: PeerId, r: FeedRequest) -> FeedResponse {
        match r {
            FeedRequest::Reconcile { session, authors, msg, types } => self.sessions.reconcile_typed(
                &*self.stores.entries,
                peer,
                session,
                &authors,
                types.as_deref(),
                &msg.0,
                Instant::now(),
            ),
            FeedRequest::Get { ids } => crate::feed::get(&*self.stores.entries, &*self.stores.blobs, &ids),
        }
    }

    fn recs(&self, r: RecsRequest) -> RecsResponse {
        let RecsRequest::Find { pcm_ids, toc_ids, authors_first, cursor } = r;
        let keys = match (pcm_ids, toc_ids) {
            (Some(p), None) => FindKeys::Tracks(p.into_iter().map(|i| PcmId(i.0)).collect()),
            (None, Some(t)) => FindKeys::Tocs(t.into_iter().map(|i| TocId(i.0)).collect()),
            _ => return RecsResponse::Refused(Refusal::BadRequest),
        };
        let authors_first: Vec<PublicKey> =
            authors_first.unwrap_or_default().into_iter().map(|a| PublicKey(a.0)).collect();
        crate::feed::find(&*self.stores.entries, &*self.stores.blobs, keys, authors_first, cursor.map(|c| c.0))
    }

    /// What this node can serve of a track: the library and the download store together.
    pub fn holding(&self, pcm: &PcmId) -> szn_model::Result<Option<TrackHolding>> {
        let lib = self.stores.library.holding(pcm)?;
        if matches!(lib, Some(TrackHolding::Complete)) {
            return Ok(lib);
        }
        let dl = self.dstore.holding(pcm)?;
        Ok(match (lib, dl) {
            (None, x) | (x, None) => x,
            (Some(TrackHolding::Complete), _) | (_, Some(TrackHolding::Complete)) => Some(TrackHolding::Complete),
            (Some(TrackHolding::Partial(mut a)), Some(TrackHolding::Partial(b))) => {
                if a.pieces == b.pieces {
                    for (x, y) in a.bits.iter_mut().zip(&b.bits) {
                        *x |= y;
                    }
                }
                if a.count() == a.pieces { Some(TrackHolding::Complete) } else { Some(TrackHolding::Partial(a)) }
            }
        })
    }

    fn blob_size(&self, hash: &BlobHash) -> szn_model::Result<Option<u64>> {
        if let Some(n) = self.stores.blobs.size(hash)? {
            return Ok(Some(n));
        }
        self.dstore.blob_size(hash)
    }

    fn have(&self, peer: PeerId, r: HaveRequest) -> HaveResponse {
        let HaveRequest::Have { version, pcm_ids, blobs } = r;
        // The serve log keeps of the ask what this node holds: the peer fetches pieces of nothing else here.
        let (mut held_tracks, mut held_blobs) = (Vec::new(), Vec::new());
        let mut tracks = Vec::with_capacity(pcm_ids.len());
        for id in &pcm_ids {
            let h = match self.holding(&PcmId(id.0)) {
                Ok(Some(TrackHolding::Complete)) => WireHolding::Complete,
                Ok(Some(TrackHolding::Partial(b))) => WireHolding::Partial { pieces: b.pieces, bits: Bytes(b.bits) },
                Ok(None) => WireHolding::None,
                Err(e) => {
                    tracing::warn!("have: {e}");
                    return HaveResponse::Refused(Refusal::Internal);
                }
            };
            if !matches!(h, WireHolding::None) {
                held_tracks.push(id.0);
            }
            tracks.push(h);
        }
        let mut held = Vec::new();
        for h in blobs.unwrap_or_default() {
            let b = BlobHash(h.0);
            let has = matches!(self.stores.blobs.size(&b), Ok(Some(_))) || self.dstore.has_blob(&b).unwrap_or(false);
            if has {
                held_blobs.push(h.0);
            }
            held.push(has);
        }
        self.log.asked(peer, version.map(|v| VersionId(v.0)), held_tracks, held_blobs);
        let mut peers = Vec::new();
        if let Some(v) = version {
            let v = VersionId(v.0);
            self.pex.note_asked(peer, v);
            // Only addresses the asker keeps (SPEC §9): no private ones, loopback ones only to this machine.
            let via = self.origins.get(&peer).map(|o| o.via);
            let book = self.book.lock().unwrap();
            for p in self.pex.peers(&v, &[peer, self.local], HAVE_PEERS * 2) {
                let addrs: Vec<Multiaddr> = book
                    .get(&p)
                    .into_iter()
                    .filter(|a| crate::reach::keep_from_have(a, via.as_ref()))
                    .take(HAVE_PEER_ADDRS)
                    .collect();
                if addrs.is_empty() {
                    continue;
                }
                peers.push(WirePeer {
                    id: Bytes(p.to_bytes()),
                    addrs: addrs.iter().map(|a| Bytes(a.to_vec())).collect(),
                });
                if peers.len() == HAVE_PEERS {
                    break;
                }
            }
        }
        HaveResponse::Have { tracks, blobs: held, peers }
    }

    /// Whether an audio request takes a whole decode now (see [`DecodeTurns`]).
    fn needs_decode(&self, r: &AudioRequest) -> bool {
        let needs = match r {
            AudioRequest::Outboard { id, .. } => self.stores.outboards.needs_decode(&ContentId(id.0)),
            AudioRequest::PieceAudio { pcm_id, .. } => self.stores.library.needs_decode(&PcmId(pcm_id.0)),
            AudioRequest::PieceBlob { hash, .. } => self.stores.blobs.needs_decode(&BlobHash(hash.0)),
        };
        needs.unwrap_or(false)
    }

    fn audio(&self, peer: PeerId, r: AudioRequest) -> AudioResponse {
        let _turn = if self.needs_decode(&r) {
            let Some(t) = self.decodes.take(peer, AUDIO_TIMEOUT) else { return AudioResponse::Busy };
            Some(t)
        } else {
            None
        };
        let out = match r {
            AudioRequest::Outboard { id, offset, len } => {
                if len as u64 > AUDIO_DATA_MAX {
                    return AudioResponse::Refused(Refusal::BadRequest);
                }
                let cid = ContentId(id.0);
                let slice = match self.stores.outboards.outboard(&cid, offset, len) {
                    Ok(Some(s)) => Some(s),
                    Ok(None) => self.dstore.outboard_slice(&id.0, offset, len).ok().flatten(),
                    Err(e) => {
                        tracing::warn!("audio: outboard: {e}");
                        None
                    }
                };
                match slice {
                    Some(s) if s.data.len() as u64 <= AUDIO_DATA_MAX => {
                        AudioResponse::Outboard { size: s.size, data: Bytes(s.data) }
                    }
                    _ => AudioResponse::NotFound,
                }
            }
            AudioRequest::PieceAudio { pcm_id, k } => {
                let pcm = PcmId(pcm_id.0);
                let piece = match self.stores.library.piece_audio(&pcm, k) {
                    Ok(Some(p)) => Some(p),
                    _ => self.dstore.piece_audio(&pcm, k).ok().flatten(),
                };
                match piece {
                    Some(p) if p.flac.len() as u64 <= AUDIO_DATA_MAX => {
                        self.stats.pieces_served.fetch_add(1, Ordering::Relaxed);
                        AudioResponse::PieceAudio { first_frame: p.first_frame, flac: Bytes(p.flac) }
                    }
                    _ => AudioResponse::NotFound,
                }
            }
            AudioRequest::PieceBlob { hash, k } => {
                let h = BlobHash(hash.0);
                let data = match self.stores.blobs.size(&h) {
                    Ok(Some(size)) if k < piece_count(size) => {
                        self.stores.blobs.read(&h, k as u64 * PIECE, PIECE as u32).ok().flatten()
                    }
                    _ => self.dstore.blob_piece(&h, k).ok().flatten(),
                };
                match data {
                    Some(d) => {
                        self.stats.pieces_served.fetch_add(1, Ordering::Relaxed);
                        AudioResponse::PieceBlob { data: Bytes(d) }
                    }
                    None => AudioResponse::NotFound,
                }
            }
        };
        if matches!(out, AudioResponse::PieceAudio { .. } | AudioResponse::PieceBlob { .. }) {
            self.pex.note_fetched(peer);
        }
        out
    }

    fn blob(&self, r: BlobRequest) -> BlobResponse {
        let BlobRequest::Get { hash } = r;
        let h = BlobHash(hash.0);
        match self.blob_size(&h) {
            Ok(Some(n)) if n <= SMALL_BLOB_MAX => {}
            _ => return BlobResponse::NotFound,
        }
        let data = match self.stores.blobs.get(&h) {
            Ok(Some(d)) => Some(d),
            _ => self.dstore.blob(&h).ok().flatten(),
        };
        match data {
            Some(d) if d.len() as u64 <= SMALL_BLOB_MAX => BlobResponse::Blob { data: Bytes(d) },
            _ => BlobResponse::NotFound,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security review M14: a peer gets one whole decode at a time; other peers are not held up by it, and a turn
    /// that does not come in time is refused.
    #[test]
    fn one_decode_per_peer() {
        let turns = Arc::new(DecodeTurns::default());
        let (a, b) = (PeerId::random(), PeerId::random());
        let running = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (turns, running, most) = (turns.clone(), running.clone(), most.clone());
                std::thread::spawn(move || {
                    let _t = turns.take(a, Duration::from_secs(10)).expect("a turn");
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(30));
                    running.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1, "one decode at a time for a peer");
        let held = turns.take(a, Duration::from_secs(1)).unwrap();
        assert!(turns.take(b, Duration::ZERO).is_some(), "another peer is not held up");
        assert!(turns.take(a, Duration::from_millis(50)).is_none(), "a turn that does not come is refused");
        drop(held);
        assert!(turns.take(a, Duration::ZERO).is_some());
    }

    /// Security review M12: a slot only for what is served, freed at once after `not found`; one address alone may
    /// hold every slot; while all are taken and another address waits, an address over its share gives one up.
    #[test]
    fn upload_slots() {
        let k = |s: &str| AddrKey::of_ip(s.parse().unwrap());
        let (a, b, c) = (PeerId::random(), PeerId::random(), PeerId::random());
        let u = Uploads::new(2, None);
        assert!(u.acquire(a, k("10.0.0.1")) && u.acquire(a, k("10.0.0.1")) && u.acquire(b, k("10.0.0.2")));
        assert!(!u.acquire(c, k("10.0.0.3")), "both slots held by other peers");
        u.release(b, true);
        assert!(!u.acquire(c, k("10.0.0.3")), "b keeps its slot for a moment after its last request");
        assert!(u.acquire(b, k("10.0.0.2")));
        u.release(b, false);
        assert!(u.acquire(c, k("10.0.0.3")), "after not found, b's slot is free at once");
        u.set(3, Some(1000));
        assert!(u.acquire(b, k("10.0.0.2")), "a third slot");
        assert_eq!(u.rate.load(Ordering::Relaxed), 1000);

        // One address alone takes every slot; its peers keep them between requests.
        let t0 = Instant::now();
        let mut s = Slots::default();
        let one = k("2001:db8:1:2::1");
        let many: Vec<PeerId> = (0..8).map(|_| PeerId::random()).collect();
        for p in &many {
            assert!(s.acquire(8, *p, one, t0));
            s.release(*p, true, t0);
        }
        assert_eq!(s.held.len(), 8);
        // Another host of the same /64 is the same address: no share of its own.
        assert!(!s.acquire(8, PeerId::random(), k("2001:db8:1:2::ffff"), t0));
        assert!(s.waiting.is_empty());
        // Another address waits: a lingering slot of the full address goes to it at once.
        let other = PeerId::random();
        assert!(s.acquire(8, other, k("198.51.100.7"), t0));
        assert_eq!(s.held.values().filter(|x| x.key == one).count(), 7);
        // A third address while every slot is busy: a slot of the address over its share closes, and is kept for
        // the waiting address once its request ends.
        let holders: Vec<PeerId> = many.iter().copied().filter(|p| s.held.contains_key(p)).collect();
        for p in &holders {
            assert!(s.acquire(8, *p, one, t0));
        }
        let third = PeerId::random();
        assert!(!s.acquire(8, third, k("203.0.113.9"), t0));
        let closing: Vec<PeerId> = s.held.iter().filter(|(_, x)| x.closing.is_some()).map(|(p, _)| *p).collect();
        assert_eq!(closing.len(), 1, "one slot at a time");
        assert!(!s.acquire(8, closing[0], one, t0), "a closing slot takes no more requests");
        assert!(!s.acquire(8, PeerId::random(), one, t0), "nor does the address over its share get a free one");
        s.release(closing[0], true, t0);
        assert!(!s.acquire(8, PeerId::random(), one, t0), "the freed slot is kept for the waiting address");
        assert!(s.acquire(8, third, k("203.0.113.9"), t0));
        // Once nobody waits (3 s on), the address may take every free slot again.
        let later = t0 + SLOT_WAIT + Duration::from_millis(1);
        s.release(other, false, later);
        s.release(third, false, later);
        assert!(s.acquire(8, closing[0], one, later) && s.acquire(8, PeerId::random(), one, later));
        assert!(s.held.len() == 8 && s.held.values().all(|x| x.key == one));
    }

    /// NET-19: under the upload rate, an answer that would go out after its request's timeout is answered `busy` at
    /// once rather than sent after the asker gave up: 1 MiB at 8 KiB/s takes 128 s, past the 120 s audio timeout. The
    /// answers already waiting count too, and a refused answer takes nothing of the rate.
    #[tokio::test]
    async fn pace_refuses_an_answer_that_would_arrive_late() {
        let audio = || Instant::now() + AUDIO_TIMEOUT;
        let u = Uploads::new(8, Some(8 << 10));
        let r = tokio::time::timeout(Duration::from_secs(5), u.pace(1 << 20, audio())).await;
        assert_eq!(r, Ok(false), "refused at once");
        let r = tokio::time::timeout(Duration::from_secs(5), u.pace(1 << 10, audio())).await;
        assert_eq!(r, Ok(true), "a small answer still goes");
        // At 1 MiB/s with 1 MiB already waiting, against a deadline 2 s away.
        let u = Uploads::new(8, Some(1 << 20));
        let _ = tokio::time::timeout(Duration::from_millis(1), u.pace(1 << 20, audio())).await;
        let soon = Instant::now() + Duration::from_secs(2);
        assert!(!u.pace(3 << 19, soon).await, "1.5 MiB more would go out 2.5 s from now");
        assert!(u.pace(1 << 19, soon).await, "0.5 MiB more goes out 1.5 s from now");
    }

    #[test]
    fn address_book_and_ips() {
        let p = PeerId::random();
        let mut book = AddressBook::default();
        let a: Multiaddr = "/ip4/127.0.0.1/tcp/1".parse().unwrap();
        book.add(p, a.clone().with(Protocol::P2p(p)));
        book.add(p, "/ip6/::1/udp/2/quic-v1".parse().unwrap());
        book.add(p, a.clone());
        assert_eq!(book.get(&p)[0], a);
        assert_eq!(book.get(&p).len(), 2);
        assert_eq!(ip_of(&a), Some("127.0.0.1".parse().unwrap()));
        let relayed: Multiaddr = format!("/ip4/127.0.0.1/tcp/1/p2p/{}/p2p-circuit", PeerId::random()).parse().unwrap();
        assert!(is_relayed(&relayed));
        assert_eq!(ip_of(&relayed), None);
    }

    /// Many-node hunt NODES-6: an address where a dial of a peer found another peer is not taken for it again, until
    /// the peer connects or [`MOVED_FOR`] has passed; the peer's other addresses, and other peers there, stay.
    #[test]
    fn moved_addresses() {
        let (p, q) = (PeerId::random(), PeerId::random());
        let mut book = AddressBook::default();
        let (a, b): (Multiaddr, Multiaddr) =
            ("/ip4/10.0.0.1/tcp/4001".parse().unwrap(), "/ip4/10.0.0.2/tcp/1".parse().unwrap());
        book.add(p, a.clone());
        book.add(p, b.clone());
        book.add(q, a.clone());
        assert!(!book.has_moved(&p));
        book.moved(p, a.clone().with(Protocol::P2p(p)));
        assert_eq!(book.get(&p), std::slice::from_ref(&b));
        assert!(book.has_moved(&p));
        book.add(p, a.clone());
        assert_eq!(book.get(&p), std::slice::from_ref(&b), "a provider record or a lookup gives it again");
        assert_eq!(book.get(&q), std::slice::from_ref(&a), "the peer found there keeps it");
        assert!(!book.has_moved(&q));
        book.connected(&p);
        assert!(!book.has_moved(&p));
        book.add(p, a.clone());
        assert_eq!(book.get(&p), [a.clone(), b.clone()], "connected: the peer gave it");

        // An hour later.
        let long_ago = Instant::now().checked_sub(MOVED_FOR + Duration::from_secs(1)).unwrap();
        book.moved_at(p, a.clone(), long_ago);
        assert!(!book.has_moved(&p));
        book.add(p, a.clone());
        assert_eq!(book.get(&p), [a, b]);
    }

    #[test]
    fn pex() {
        let x = Pex::default();
        let v = VersionId([1; 32]);
        let peers: Vec<PeerId> = (0..40).map(|_| PeerId::random()).collect();
        for p in &peers {
            x.note_asked(*p, v);
            x.note_fetched(*p);
        }
        x.note_fetched(PeerId::random());
        let got = x.peers(&v, &[peers[39]], 30);
        assert_eq!(got.len(), 30);
        assert!(!got.contains(&peers[39]));
        assert_eq!(got[0], peers[38]);
    }
}
