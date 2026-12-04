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
    BlobHash, BlobStore, ContentId, EntryStore, FindKeys, FindQuery, OutboardStore, PcmId, PieceDecoder, PieceSource,
    PublicKey, TocId, TrackHolding, VersionId,
};

use crate::dstore::DownloadStore;
use crate::feed::{FeedSessions, fit};
use crate::limits::{AUDIO_DATA_MAX, AUDIO_TIMEOUT, FIND_PAGE, HAVE_PEERS, PIECE, RESPONSE_MAX, SMALL_BLOB_MAX};
use crate::pieces::piece_count;
use crate::served::ServeLog;
use crate::wire::{
    AudioRequest, AudioResponse, BlobRequest, BlobResponse, Bytes, FeedRequest, FeedResponse, HaveRequest,
    HaveResponse, RecsRequest, RecsResponse, Refusal, WireHolding, WirePeer,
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
        }
    }

    fn refused(&self, r: Refusal) -> Response {
        match self {
            Self::Feed(_) => Response::Feed(FeedResponse::Refused(r)),
            Self::Recs(_) => Response::Recs(RecsResponse::Refused(r)),
            Self::Have(_) => Response::Have(HaveResponse::Refused(r)),
            Self::Audio(_) => Response::Audio(AudioResponse::Refused(r)),
            Self::Blob(_) => Response::Blob(BlobResponse::Refused(r)),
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

/// Addresses of peers: from identify, Kademlia, `Have` responses, download specs and dials.
#[derive(Default)]
pub struct AddressBook {
    addrs: HashMap<PeerId, Vec<Multiaddr>>,
}

/// Addresses kept per peer.
const ADDRS_PER_PEER: usize = 16;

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
    /// Adds an address (without a trailing `/p2p/` of the peer).
    pub fn add(&mut self, peer: PeerId, addr: Multiaddr) {
        let addr = strip_peer(addr, &peer);
        if addr.is_empty() {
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
    active: Mutex<HashMap<PeerId, (usize, Instant)>>,
    next_free: tokio::sync::Mutex<Instant>,
}

/// A peer keeps its upload slot this long after its last audio request, so that a downloader between requests is
/// not pushed out.
const SLOT_LINGER: Duration = Duration::from_secs(3);

impl Uploads {
    /// `slots` peers at once; `rate` bytes per second (`None`: unlimited).
    pub fn new(slots: usize, rate: Option<u64>) -> Self {
        Self {
            slots: AtomicUsize::new(slots),
            rate: AtomicU64::new(rate.unwrap_or(0)),
            active: Mutex::default(),
            next_free: tokio::sync::Mutex::new(Instant::now()),
        }
    }

    /// Changes the slots and the rate. Peers holding a slot keep it; fewer slots apply as they leave.
    pub fn set(&self, slots: usize, rate: Option<u64>) {
        self.slots.store(slots, Ordering::Relaxed);
        self.rate.store(rate.unwrap_or(0), Ordering::Relaxed);
    }

    /// Takes a slot for `peer`; `false` if every slot is held by other peers.
    pub fn acquire(&self, peer: PeerId) -> bool {
        let now = Instant::now();
        let mut a = self.active.lock().unwrap();
        a.retain(|_, (n, t)| *n > 0 || now.duration_since(*t) < SLOT_LINGER);
        if let Some((n, _)) = a.get_mut(&peer) {
            *n += 1;
            return true;
        }
        if a.len() >= self.slots.load(Ordering::Relaxed) {
            return false;
        }
        a.insert(peer, (1, now));
        true
    }

    /// Releases one request of `peer`.
    pub fn release(&self, peer: PeerId) {
        if let Some((n, t)) = self.active.lock().unwrap().get_mut(&peer) {
            *n = n.saturating_sub(1);
            *t = Instant::now();
        }
    }

    /// Waits until `bytes` may be sent under the upload rate.
    pub async fn pace(&self, bytes: u64) {
        let rate = self.rate.load(Ordering::Relaxed);
        if bytes == 0 || rate == 0 {
            return;
        }
        let done = {
            let mut next = self.next_free.lock().await;
            let start = (*next).max(Instant::now());
            *next = start + Duration::from_secs_f64(bytes as f64 / rate as f64);
            *next
        };
        tokio::time::sleep_until(done.into()).await;
    }
}

/// Counters of what the responder did.
#[derive(Default)]
pub struct ServeStats {
    /// Requests answered `busy` because the peer had 8 in progress.
    pub busy_inbound: AtomicU64,
    /// Audio requests answered `busy` because every upload slot was taken.
    pub busy_slots: AtomicU64,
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
    pub(crate) local: PeerId,
    pub(crate) stats: Arc<ServeStats>,
    pub(crate) log: Arc<ServeLog>,
    pub(crate) decodes: DecodeTurns,
}

impl Server {
    /// Answers one request of `peer`.
    pub async fn handle(self: Arc<Self>, peer: PeerId, req: Request) -> Response {
        let audio = matches!(req, Request::Audio(_));
        if audio && !self.uploads.acquire(peer) {
            self.stats.busy_slots.fetch_add(1, Ordering::Relaxed);
            return req.busy();
        }
        let piece_of = match &req {
            Request::Audio(AudioRequest::PieceAudio { pcm_id, .. }) => Some(pcm_id.0),
            Request::Audio(AudioRequest::PieceBlob { hash, .. }) | Request::Blob(BlobRequest::Get { hash }) => {
                Some(hash.0)
            }
            _ => None,
        };
        let s = self.clone();
        let fallback = req.refused(Refusal::Internal);
        let resp = tokio::task::spawn_blocking(move || s.answer(peer, req)).await.unwrap_or(fallback);
        if audio {
            self.uploads.release(peer);
        }
        self.uploads.pace(resp.payload_len()).await;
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

    fn answer(&self, peer: PeerId, req: Request) -> Response {
        match req {
            Request::Feed(r) => Response::Feed(self.feed(peer, r)),
            Request::Recs(r) => Response::Recs(self.recs(r)),
            Request::Have(r) => Response::Have(self.have(peer, r)),
            Request::Audio(r) => Response::Audio(self.audio(peer, r)),
            Request::Blob(r) => Response::Blob(self.blob(r)),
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
        let cursor = cursor.map(|c| c.0);
        let mut next = None;
        let fitted = fit(
            |n| {
                let q = FindQuery {
                    keys: keys.clone(),
                    authors_first: authors_first.clone(),
                    cursor: cursor.clone(),
                    limit: n as u32,
                };
                let page = self.stores.entries.find(&q)?;
                next = page.cursor;
                Ok(page.bundle)
            },
            &*self.stores.blobs,
            FIND_PAGE as usize,
            RESPONSE_MAX,
        );
        match fitted {
            Ok((f, _)) => RecsResponse::Found {
                entries: f.entries,
                key_entries: f.key_entries,
                blobs: f.blobs,
                cursor: next.map(Bytes),
            },
            Err(szn_model::Error::Encoding(_) | szn_model::Error::Invalid(_)) => {
                RecsResponse::Refused(Refusal::BadRequest)
            }
            Err(e) => {
                tracing::warn!("recs: find: {e}");
                RecsResponse::Refused(Refusal::Internal)
            }
        }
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
        Ok(if self.dstore.has_blob(hash)? { self.dstore.blob(hash)?.map(|b| b.len() as u64) } else { None })
    }

    fn have(&self, peer: PeerId, r: HaveRequest) -> HaveResponse {
        let HaveRequest::Have { version, pcm_ids, blobs } = r;
        let mut tracks = Vec::with_capacity(pcm_ids.len());
        for id in &pcm_ids {
            tracks.push(match self.holding(&PcmId(id.0)) {
                Ok(Some(TrackHolding::Complete)) => WireHolding::Complete,
                Ok(Some(TrackHolding::Partial(b))) => WireHolding::Partial { pieces: b.pieces, bits: Bytes(b.bits) },
                Ok(None) => WireHolding::None,
                Err(e) => {
                    tracing::warn!("have: {e}");
                    return HaveResponse::Refused(Refusal::Internal);
                }
            });
        }
        let mut held = Vec::new();
        let blobs = blobs.unwrap_or_default();
        let held_ids: Vec<[u8; 32]> = blobs.iter().map(|h| h.0).collect();
        for h in blobs {
            let h = BlobHash(h.0);
            held.push(matches!(self.stores.blobs.size(&h), Ok(Some(_))) || self.dstore.has_blob(&h).unwrap_or(false));
        }
        self.log.asked(peer, version.map(|v| VersionId(v.0)), pcm_ids.iter().map(|i| i.0).collect(), held_ids);
        let mut peers = Vec::new();
        if let Some(v) = version {
            let v = VersionId(v.0);
            self.pex.note_asked(peer, v);
            let book = self.book.lock().unwrap();
            for p in self.pex.peers(&v, &[peer, self.local], HAVE_PEERS * 2) {
                let addrs = book.get(&p);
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

    #[test]
    fn upload_slots() {
        let u = Uploads::new(2, None);
        let (a, b, c) = (PeerId::random(), PeerId::random(), PeerId::random());
        assert!(u.acquire(a) && u.acquire(a) && u.acquire(b));
        assert!(!u.acquire(c), "both slots held by other peers");
        u.release(b);
        assert!(!u.acquire(c), "b keeps its slot for a moment after its last request");
        assert!(u.acquire(b));
        u.set(3, Some(1000));
        assert!(u.acquire(c), "a third slot");
        assert_eq!(u.rate.load(Ordering::Relaxed), 1000);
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
