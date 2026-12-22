//! The download scheduler (SPEC §9, §10): finds peers (DHT providers of the version, peers given with the download,
//! peers learned from `Have`), asks them what they hold, fetches each outboard whole from one peer, then pieces
//! rarest first from every peer at once (at most 4 requests in flight per peer), verifies each piece against its
//! outboard and keeps it in the download store, where other peers can fetch it at once.
//!
//! A preview ([`DownloadSpec::preview`]) fetches its pieces in order instead, so that a track can be played while it
//! arrives.
//!
//! An outboard that checks out under another size than the record's does not prove that size: its peer is asked for
//! the last piece under it (a track's decoded under the record's format, or failing that another format of SPEC §2
//! at the record's rate, since the record's format may be what is wrong), and only when that piece checks out is the
//! record blamed and the download failed; else the peer is dropped and the outboard fetched from another.
//!
//! A peer that sends data failing verification is dropped for the rest of the download. A request that times out
//! goes to another peer that holds the same data when there is one, and backs its peer off: a quarter of the audio
//! timeout, doubled after each further timeout, with fewer requests in flight to it; a peer whose requests time out
//! three rounds in a row, with no data in between, is dropped (requests in flight together count as one round), and
//! asked again [`Ctx::dropped_retry`] later. `busy`, `not_found` and lost connections are not failures: the piece
//! goes back to the pool and the peer is tried again later.
//!
//! When nothing has been in flight for a while, the scheduler says why ([`Waiting`]): no peer to ask, no peer holding
//! what is missing, the holders busy, or the holders not answering.
//!
//! Peers listed in `Have` answers are taken within limits (SPEC §9): at most 30 per answer and 200 per download (those
//! it dropped included), only addresses [`keep_from_have`] keeps, first contacts at a rate shared by all downloads,
//! and a peer that cannot be reached at the addresses given is dropped after three tries.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use futures::stream::FuturesUnordered;
use futures::{FutureExt, StreamExt};
use libp2p::{Multiaddr, PeerId};
use szn_model::{BlobHash, ContentId, PcmFormat, PcmId, PieceAudio, PieceDecoder, TrackHolding, TrackShape, VersionId};
use tokio::sync::{mpsc, watch};

use crate::dstore::{ContentKind, DownloadId, DownloadSpec, DownloadState, DownloadStore};
use crate::keys::DhtKey;
use crate::limits::{
    AUDIO_DATA_MAX, HAVE_DIAL_BURST, HAVE_DIAL_FAILS_DROP, HAVE_DIALS_PER_SEC, HAVE_PEER_ADDRS, HAVE_PEERS,
    HAVE_PEERS_KEPT, OUTBOUND_PER_PEER_PER_PROTOCOL, SMALL_BLOB_MAX, TIMEOUT_ROUNDS_DROP,
};
use crate::meter::Meter;
use crate::node::{RequestError, Requester};
use crate::origin::Origins;
use crate::outboard;
use crate::pieces::{TrackPiece, piece_count};
use crate::reach::keep_from_have;
use crate::serve::{AddressBook, Pex, Request, Response, Stores};
use crate::wire::{
    AudioRequest, AudioResponse, BlobRequest, BlobResponse, Fixed, HaveRequest, HaveResponse, WireHolding,
};

/// What the scheduler needs from the node.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub req: Requester,
    pub dstore: Arc<DownloadStore>,
    pub stores: Stores,
    pub pex: Arc<Pex>,
    pub book: Arc<Mutex<AddressBook>>,
    pub local: PeerId,
    pub have_interval: Duration,
    pub audio_timeout: Duration,
    /// How long a peer dropped for timeouts stays dropped before it is asked again.
    pub dropped_retry: Duration,
    pub origins: Arc<Origins>,
    pub dials: Arc<DialBudget>,
    /// Downloads held (a phone on mobile data, [`crate::mobile`]).
    pub switches: Arc<crate::mobile::Switches>,
}

/// First contacts with peers learned from `Have` answers, all downloads of a node together (SPEC §9): a token
/// bucket of [`HAVE_DIAL_BURST`], refilled at [`HAVE_DIALS_PER_SEC`].
pub(crate) struct DialBudget {
    state: Mutex<(f64, Instant)>,
}

impl Default for DialBudget {
    fn default() -> Self {
        Self { state: Mutex::new((HAVE_DIAL_BURST, Instant::now())) }
    }
}

impl DialBudget {
    /// Takes one contact; `false` when none is left for now.
    fn take(&self) -> bool {
        let mut s = self.state.lock().unwrap();
        let now = Instant::now();
        s.0 = (s.0 + now.duration_since(s.1).as_secs_f64() * HAVE_DIALS_PER_SEC).min(HAVE_DIAL_BURST);
        s.1 = now;
        if s.0 < 1.0 {
            return false;
        }
        s.0 -= 1.0;
        true
    }
}

/// Per-peer counters of a download.
#[derive(Clone, Debug, Default)]
pub struct PeerStats {
    /// Pieces received and verified.
    pub pieces: u64,
    /// Bytes of `S` and blobs verified.
    pub bytes: u64,
    /// Bytes received for them (FLAC streams of track pieces, blob bytes).
    pub received: u64,
    /// Outboard bytes received.
    pub outboard_bytes: u64,
    /// Requests that timed out.
    pub timeouts: u32,
    /// `busy` answers.
    pub busy: u32,
    /// `not_found` answers.
    pub not_found: u32,
    /// Lost connections and failed dials.
    pub unreachable: u32,
    /// Why the peer was dropped for the download (data failing verification, timeouts, or a peer from a `Have` answer
    /// never reached), if it was.
    pub dropped: Option<String>,
    /// When its first verified piece arrived.
    pub first_piece: Option<Instant>,
    /// When its last verified piece arrived.
    pub last_piece: Option<Instant>,
    /// Bytes received over time (as `received`), for its rate.
    pub meter: Meter,
}

/// Counters of a download.
#[derive(Clone, Debug, Default)]
pub struct DownloadStats {
    /// Per peer.
    pub peers: HashMap<PeerId, PeerStats>,
    /// Most peers with piece requests in flight at the same time.
    pub peak_peers: usize,
    /// Pieces already verified when the scheduler started (a resume).
    pub resumed_pieces: u64,
    /// `Have` requests sent.
    pub haves: u64,
    /// When the scheduler started.
    pub started: Option<Instant>,
    /// When the last piece was verified.
    pub finished: Option<Instant>,
    /// What is held, arriving and missing of each track and blob still to fetch, in the spec's order (tracks, then
    /// blobs; those the node already held when the scheduler started are not listed). Refreshed a few times a second.
    pub contents: Vec<ContentProgress>,
    /// Why nothing is being fetched, when nothing has been in flight for twice the `Have` interval.
    pub waiting: Option<Waiting>,
}

/// Why a running download fetches nothing (SPEC §10, `waiting`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// No peer has answered `Have`: none known, or none reached.
    NoPeers,
    /// The peers that answered hold none of what is missing.
    NotHeld,
    /// The peers holding what is missing answer `busy`.
    Busy,
    /// The peers holding what is missing time out or cannot be reached.
    NotAnswering,
    /// Downloads are held: the device is on a metered network and downloads there wait for the user's yes
    /// ([`crate::Node::set_switches`]).
    Metered,
}

impl Waiting {
    /// The API's name of it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoPeers => "no_peers",
            Self::NotHeld => "not_held",
            Self::Busy => "busy",
            Self::NotAnswering => "not_answering",
            Self::Metered => "metered",
        }
    }
}

/// Where the pieces of one track or blob of a download are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentProgress {
    /// `pcm_id` or blob hash.
    pub id: [u8; 32],
    /// A track (else a blob).
    pub track: bool,
    /// Bytes of `S` or of the blob.
    pub size: u64,
    /// Per piece: verified.
    pub done: Vec<bool>,
    /// Pieces requested and not yet verified.
    pub in_flight: Vec<u32>,
}

/// Why a scheduler stops before its download ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// Not stopped.
    Go,
    /// Cancelled, or the node is stopping.
    Cancel,
    /// Paused: the pieces stay.
    Pause,
}

/// How often [`DownloadStats::contents`] is refreshed.
const PUBLISH_EVERY: Duration = Duration::from_millis(200);

struct Content {
    id: [u8; 32],
    kind: ContentKind,
    pieces: u32,
    done: Vec<bool>,
    n_done: u32,
    in_flight: HashSet<u32>,
    outboard: Option<Arc<Vec<u8>>>,
    ob_fetch: Option<ObFetch>,
    /// A blob of at most 1 MiB, fetched whole with `/szn/blob/1`.
    whole: bool,
    whole_in_flight: bool,
}

impl Content {
    fn complete(&self) -> bool {
        self.n_done == self.pieces
    }
}

struct ObFetch {
    peer: PeerId,
    size: Option<u64>,
    data: Vec<u8>,
    /// The outboard checked out under `size`, not the record's size: the last piece under `size` is asked of `peer`
    /// ([`Sched::prove_size`]).
    proving: bool,
}

#[derive(Default)]
struct Peer {
    holdings: Option<Holdings>,
    have_in_flight: bool,
    last_have: Option<Instant>,
    audio_in_flight: usize,
    blob_in_flight: usize,
    dropped: bool,
    /// When a peer dropped for timeouts is asked again (`None`: dropped for good, or not dropped).
    retry_at: Option<Instant>,
    backoff_until: Option<Instant>,
    /// The backoff follows a `busy` answer (else a failure).
    backoff_busy: bool,
    /// Timeout rounds in a row with no data in between, and when the last one began.
    strikes: u32,
    last_strike: Option<Instant>,
    /// Learned from a `Have` answer, not given with the download nor found in the DHT.
    hinted: bool,
    /// Has answered a request.
    reached: bool,
    /// Failed tries to reach it while it has never answered.
    fails: u32,
}

/// [`Sched::avoid`]'s piece number for an outboard.
const OUTBOARD: u32 = u32::MAX;

#[derive(Default)]
struct Holdings {
    tracks: HashMap<[u8; 32], TrackHolding>,
    blobs: HashSet<[u8; 32]>,
}

impl Holdings {
    fn has(&self, c: &Content, k: u32) -> bool {
        match c.kind {
            ContentKind::Track(_) => match self.tracks.get(&c.id) {
                Some(TrackHolding::Complete) => true,
                Some(TrackHolding::Partial(b)) => b.get(k),
                None => false,
            },
            ContentKind::Blob(_) => self.blobs.contains(&c.id),
        }
    }

    fn has_any(&self, c: &Content) -> bool {
        match c.kind {
            ContentKind::Track(_) => self.tracks.contains_key(&c.id),
            ContentKind::Blob(_) => self.blobs.contains(&c.id),
        }
    }

    fn clear(&mut self, c: &Content, k: u32) {
        match c.kind {
            ContentKind::Track(_) => {
                let n = c.pieces;
                if let Some(h) = self.tracks.get_mut(&c.id) {
                    if let TrackHolding::Complete = h {
                        let mut b = szn_model::PieceBitmap::new(n);
                        (0..n).for_each(|i| b.set(i));
                        *h = TrackHolding::Partial(b);
                    }
                    if let TrackHolding::Partial(b) = h
                        && k < b.pieces
                    {
                        b.bits[(k / 8) as usize] &= !(1 << (k % 8));
                    }
                }
            }
            ContentKind::Blob(_) => {
                self.blobs.remove(&c.id);
            }
        }
    }
}

/// Events; the `Instant` of an answer is when its request was sent.
enum Ev {
    Have(PeerId, Instant, Result<Response, RequestError>),
    Outboard(PeerId, usize, u64, u64, Instant, Result<Response, RequestError>),
    ObChecked(PeerId, usize, Result<(u64, Vec<u8>), String>),
    Piece(PeerId, usize, u32, Instant, Result<Response, RequestError>),
    Verified(PeerId, usize, u32, Result<(u64, u64), Verdict>),
    Whole(PeerId, usize, Instant, Result<Response, RequestError>),
    WholeStored(PeerId, usize, Result<u64, Verdict>),
    SizeProof(PeerId, usize, Proof),
}

/// What the last piece under the size an outboard claimed shows ([`Sched::prove_size`]).
enum Proof {
    /// It checks out: the size is right, the record wrong.
    Proven,
    /// It fails its checks: the peer lied.
    Bad(String),
    /// The peer gave no piece (`busy`, `not_found`, a refusal, a failed request).
    NotNow(String),
}

enum Verdict {
    Bad(String),
    Store(String),
}

/// Runs a download until it completes, fails or is stopped (`stop` set to something else than [`Stop::Go`]).
/// Returns `None` when stopped.
pub(crate) async fn run(
    ctx: Ctx,
    id: DownloadId,
    spec: DownloadSpec,
    stats: Arc<Mutex<DownloadStats>>,
    mut stop: watch::Receiver<Stop>,
) -> Option<DownloadState> {
    let dstore = ctx.dstore.clone();
    let mut s = match Sched::new(ctx, id, spec, stats).await {
        Ok(s) => s,
        Err(e) => {
            // The store says so too: a row left `running` would be resumed at the next start.
            let state = DownloadState::Failed(e);
            let _ = dstore.set_state(id, &state);
            return Some(state);
        }
    };
    let state = tokio::select! {
        st = s.drive() => Some(st),
        _ = stop.wait_for(|c| *c != Stop::Go) => None,
    };
    let Some(state) = state else {
        // Requests in flight are dropped with the scheduler.
        s.contents.iter_mut().for_each(|c| c.in_flight.clear());
        s.publish();
        return None;
    };
    s.publish();
    let _ = s.ctx.dstore.set_state(id, &state);
    Some(state)
}

struct Sched {
    ctx: Ctx,
    spec: DownloadSpec,
    contents: Vec<Content>,
    track_ids: Vec<[u8; 32]>,
    blob_ids: Vec<[u8; 32]>,
    peers: HashMap<PeerId, Peer>,
    stats: Arc<Mutex<DownloadStats>>,
    futs: FuturesUnordered<BoxFuture<'static, Ev>>,
    providers: Option<mpsc::UnboundedReceiver<PeerId>>,
    last_lookup: Option<Instant>,
    failed: Option<String>,
    published: Option<Instant>,
    /// (peer, content, piece or [`OUTBOARD`]) whose request timed out: not asked of that peer again while another
    /// peer holds it.
    avoid: HashSet<(PeerId, usize, u32)>,
    /// Since when nothing has been in flight.
    idle_since: Option<Instant>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())
}

impl Sched {
    async fn new(
        ctx: Ctx,
        _id: DownloadId,
        spec: DownloadSpec,
        stats: Arc<Mutex<DownloadStats>>,
    ) -> Result<Self, String> {
        let c2 = ctx.clone();
        let sp = spec.clone();
        let contents = blocking(move || -> szn_model::Result<Vec<Content>> {
            let mut out = Vec::new();
            for t in &sp.tracks {
                let pcm = t.shape.pcm_id;
                if matches!(c2.stores.library.holding(&pcm)?, Some(TrackHolding::Complete)) {
                    continue;
                }
                out.push(Content::load(&c2.dstore, pcm.0, ContentKind::Track(t.shape))?);
            }
            for b in &sp.blobs {
                if c2.stores.blobs.size(&b.hash)?.is_some() {
                    continue;
                }
                out.push(Content::load(&c2.dstore, b.hash.0, ContentKind::Blob(b.size))?);
            }
            Ok(out)
        })
        .await?
        .map_err(|e| e.to_string())?;
        let mut contents = contents;
        let mut seen = HashSet::new();
        contents.retain(|c| seen.insert(c.id));
        let resumed: u64 = contents.iter().filter(|c| !c.whole).map(|c| c.n_done as u64).sum();
        {
            let mut st = stats.lock().unwrap();
            st.resumed_pieces = resumed;
            st.started = Some(Instant::now());
        }
        let track_ids = contents.iter().filter(|c| matches!(c.kind, ContentKind::Track(_))).map(|c| c.id).collect();
        let blob_ids = contents.iter().filter(|c| matches!(c.kind, ContentKind::Blob(_))).map(|c| c.id).collect();
        let mut s = Self {
            ctx,
            spec,
            contents,
            track_ids,
            blob_ids,
            peers: HashMap::new(),
            stats,
            futs: FuturesUnordered::new(),
            providers: None,
            last_lookup: None,
            failed: None,
            published: None,
            avoid: HashSet::new(),
            idle_since: None,
        };
        s.publish();
        let given = s.spec.peers.clone();
        for (p, addrs) in given {
            s.add_peer(p, &addrs);
        }
        Ok(s)
    }

    /// A peer given with the download or found in the DHT.
    fn add_peer(&mut self, p: PeerId, addrs: &[Multiaddr]) {
        if p == self.ctx.local {
            return;
        }
        {
            let mut book = self.ctx.book.lock().unwrap();
            for a in addrs {
                book.add(p, a.clone());
            }
        }
        self.peers.entry(p).or_default().hinted = false;
    }

    fn version(&self) -> Option<VersionId> {
        self.spec.version
    }

    async fn drive(&mut self) -> DownloadState {
        let mut tick = tokio::time::interval(self.ctx.have_interval.min(Duration::from_secs(1)));
        loop {
            if let Some(e) = &self.failed {
                return DownloadState::Failed(e.clone());
            }
            if self.contents.iter().all(Content::complete) {
                return self.finish().await;
            }
            // Held: requests in flight finish, nothing new is asked (lookups included) until downloads go on.
            if !self.ctx.switches.downloads_held() {
                self.lookup();
                self.schedule();
            }
            let moving =
                self.contents.iter().any(|c| !c.in_flight.is_empty() || c.whole_in_flight || c.ob_fetch.is_some());
            if moving {
                self.idle_since = None;
            } else {
                self.idle_since.get_or_insert_with(Instant::now);
            }
            if self.published.is_none_or(|t| t.elapsed() >= PUBLISH_EVERY) {
                self.publish();
            }
            tokio::select! {
                Some(ev) = self.futs.next(), if !self.futs.is_empty() => self.on_event(ev),
                p = recv_opt(&mut self.providers) => match p {
                    Some(p) => self.add_peer(p, &[]),
                    None => self.providers = None,
                },
                _ = tick.tick() => {}
            }
        }
    }

    /// Copies where the pieces are into the stats.
    fn publish(&mut self) {
        self.published = Some(Instant::now());
        let contents = self
            .contents
            .iter()
            .map(|c| {
                let mut in_flight: Vec<u32> = c.in_flight.iter().copied().collect();
                if c.whole_in_flight {
                    in_flight.push(0);
                }
                in_flight.sort_unstable();
                ContentProgress {
                    id: c.id,
                    track: matches!(c.kind, ContentKind::Track(_)),
                    size: c.kind.size(),
                    done: c.done.clone(),
                    in_flight,
                }
            })
            .collect();
        let waiting = self.waiting(Instant::now());
        let mut st = self.stats.lock().unwrap();
        st.contents = contents;
        st.waiting = waiting;
    }

    /// Why nothing is fetched, once nothing has been in flight for twice the `Have` interval (see [`Waiting`]).
    fn waiting(&self, now: Instant) -> Option<Waiting> {
        if self.ctx.switches.downloads_held() && !self.contents.iter().all(Content::complete) {
            return Some(Waiting::Metered);
        }
        if self.contents.iter().all(Content::complete)
            || self.idle_since.is_none_or(|t| now.duration_since(t) < self.ctx.have_interval * 2)
        {
            return None;
        }
        // Whether a peer's holdings have something still missing.
        let useful = |h: &Holdings| {
            self.contents.iter().any(|c| {
                !c.complete()
                    && if c.whole {
                        h.blobs.contains(&c.id)
                    } else {
                        (0..c.pieces).any(|k| !c.done[k as usize] && h.has(c, k))
                    }
            })
        };
        let (mut holders, mut ready, mut all_busy, mut lost, mut answered) = (false, false, true, false, false);
        for peer in self.peers.values() {
            let Some(h) = &peer.holdings else { continue };
            if peer.dropped {
                // Dropped for timeouts: asked again later, so not answering for now. For bad data: as if it held
                // nothing.
                lost |= peer.retry_at.is_some() && useful(h);
                continue;
            }
            answered = true;
            if !useful(h) {
                continue;
            }
            holders = true;
            if peer.backoff_until.is_some_and(|t| t > now) {
                all_busy &= peer.backoff_busy;
            } else {
                ready = true;
            }
        }
        match (holders, ready) {
            (true, true) => None,
            (true, false) if all_busy => Some(Waiting::Busy),
            (true, false) => Some(Waiting::NotAnswering),
            (false, _) if lost => Some(Waiting::NotAnswering),
            (false, _) if answered => Some(Waiting::NotHeld),
            (false, _) => Some(Waiting::NoPeers),
        }
    }

    /// Looks the version's providers up in the DHT, again every minute.
    fn lookup(&mut self) {
        let Some(v) = self.version() else { return };
        if self.providers.is_some() || self.last_lookup.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return;
        }
        self.last_lookup = Some(Instant::now());
        self.providers = Some(self.ctx.req.providers(DhtKey::version(&v)));
    }

    async fn finish(&mut self) -> DownloadState {
        // Large blobs go to the blob store once verified, a piece at a time.
        let large: Vec<BlobHash> = self
            .contents
            .iter()
            .filter(|c| matches!(c.kind, ContentKind::Blob(_)) && !c.whole)
            .map(|c| BlobHash(c.id))
            .collect();
        let ctx = self.ctx.clone();
        let r = blocking(move || -> szn_model::Result<()> {
            for h in large {
                if ctx.stores.blobs.size(&h)?.is_none() {
                    ctx.dstore.store_blob(&h, &*ctx.stores.blobs)?;
                }
            }
            Ok(())
        })
        .await;
        self.stats.lock().unwrap().finished = Some(Instant::now());
        match r {
            Ok(Ok(())) => DownloadState::Complete,
            Ok(Err(e)) => DownloadState::Failed(format!("storing blobs: {e}")),
            Err(e) => DownloadState::Failed(e),
        }
    }

    fn push(&mut self, f: impl std::future::Future<Output = Ev> + Send + 'static) {
        self.futs.push(f.boxed());
    }

    fn send_have(&mut self, p: PeerId) {
        let req = Request::Have(HaveRequest::Have {
            version: self.version().map(|v| Fixed(v.0)),
            pcm_ids: self.track_ids.iter().map(|i| Fixed(*i)).collect(),
            blobs: Some(self.blob_ids.iter().map(|i| Fixed(*i)).collect()),
        });
        let peer = self.peers.get_mut(&p).unwrap();
        let sent = Instant::now();
        peer.have_in_flight = true;
        peer.last_have = Some(sent);
        self.stats.lock().unwrap().haves += 1;
        let r = self.ctx.req.clone();
        self.push(async move { Ev::Have(p, sent, r.request(p, req).await) });
    }

    fn schedule(&mut self) {
        let now = Instant::now();
        self.retry_dropped(now);
        // Availability of each needed piece among usable peers, for rarest first.
        let mut avail: HashMap<(usize, u32), u32> = HashMap::new();
        for peer in self.peers.values().filter(|p| !p.dropped) {
            let Some(h) = &peer.holdings else { continue };
            for (ci, c) in self.contents.iter().enumerate() {
                if c.complete() || c.whole || !h.has_any(c) {
                    continue;
                }
                for k in 0..c.pieces {
                    if !c.done[k as usize] && h.has(c, k) {
                        *avail.entry((ci, k)).or_default() += 1;
                    }
                }
            }
        }
        let mut ids: Vec<PeerId> = self.peers.keys().copied().collect();
        ids.sort();
        for p in ids {
            let peer = &self.peers[&p];
            if peer.dropped || peer.backoff_until.is_some_and(|t| t > now) {
                continue;
            }
            let needs_have = match (&peer.holdings, peer.last_have) {
                (None, _) => true,
                (Some(h), Some(t)) => {
                    now.duration_since(t) >= self.ctx.have_interval
                        && self.contents.iter().any(|c| {
                            !c.complete()
                                && match c.kind {
                                    ContentKind::Track(_) => {
                                        !matches!(h.tracks.get(&c.id), Some(TrackHolding::Complete))
                                    }
                                    ContentKind::Blob(_) => !h.blobs.contains(&c.id),
                                }
                        })
                }
                (Some(_), None) => true,
            };
            if needs_have && !peer.have_in_flight {
                // A peer from a `Have` answer that has not answered yet is dialled within the node's dial budget.
                if peer.hinted && !peer.reached && !self.ctx.dials.take() {
                    continue;
                }
                self.send_have(p);
            }
            // Fewer requests in flight to a peer whose requests timed out: 4, then 2, then 1.
            let window = (OUTBOUND_PER_PEER_PER_PROTOCOL >> self.peers[&p].strikes.min(2)).max(1);
            if self.peers[&p].holdings.is_none() {
                continue;
            }
            // Outboards: whole, from one peer.
            for ci in 0..self.contents.len() {
                let c = &self.contents[ci];
                let peer = &self.peers[&p];
                if c.complete() || c.whole || c.outboard.is_some() || c.ob_fetch.is_some() {
                    continue;
                }
                if peer.audio_in_flight >= window || !peer.holdings.as_ref().unwrap().has_any(c) {
                    continue;
                }
                if self.avoid.contains(&(p, ci, OUTBOARD)) && self.other_holder(p, ci) {
                    continue;
                }
                self.contents[ci].ob_fetch = Some(ObFetch { peer: p, size: None, data: Vec::new(), proving: false });
                self.request_outboard(p, ci, 0);
            }
            // Small blobs, whole.
            for ci in 0..self.contents.len() {
                let c = &self.contents[ci];
                let peer = &self.peers[&p];
                if !c.whole || c.complete() || c.whole_in_flight || peer.blob_in_flight >= window {
                    continue;
                }
                if !peer.holdings.as_ref().unwrap().blobs.contains(&c.id) {
                    continue;
                }
                if self.avoid.contains(&(p, ci, 0)) && self.other_holder(p, ci) {
                    continue;
                }
                let req = Request::Blob(BlobRequest::Get { hash: Fixed(c.id) });
                self.contents[ci].whole_in_flight = true;
                self.peers.get_mut(&p).unwrap().blob_in_flight += 1;
                let (r, sent) = (self.ctx.req.clone(), Instant::now());
                self.push(async move { Ev::Whole(p, ci, sent, r.request(p, req).await) });
            }
            // Pieces, rarest first; a preview's in order.
            let in_order = self.spec.preview;
            while self.peers[&p].audio_in_flight < window {
                let h = self.peers[&p].holdings.as_ref().unwrap();
                let mut best: Option<(u32, usize, u32)> = None;
                'contents: for (ci, c) in self.contents.iter().enumerate() {
                    if c.complete() || c.whole || !h.has_any(c) {
                        continue;
                    }
                    if c.outboard.is_none() {
                        // A preview waits for the outboard of the next track rather than fetch a later one.
                        if in_order {
                            break 'contents;
                        }
                        continue;
                    }
                    for k in 0..c.pieces {
                        if c.done[k as usize] || c.in_flight.contains(&k) || !h.has(c, k) {
                            continue;
                        }
                        let a = avail.get(&(ci, k)).copied().unwrap_or(0);
                        // A piece that timed out from this peer goes to another that holds it, if any.
                        if a >= 2 && self.avoid.contains(&(p, ci, k)) {
                            continue;
                        }
                        if best.is_none_or(|(b, _, _)| a < b) {
                            best = Some((a, ci, k));
                        }
                        if in_order {
                            break 'contents;
                        }
                    }
                }
                let Some((_, ci, k)) = best else { break };
                self.request_piece(p, ci, k);
            }
        }
        let busy_peers = self.peers.values().filter(|p| p.audio_in_flight > 0).count();
        let mut st = self.stats.lock().unwrap();
        st.peak_peers = st.peak_peers.max(busy_peers);
    }

    fn request_outboard(&mut self, p: PeerId, ci: usize, offset: u64) {
        let c = &self.contents[ci];
        let expected = outboard::outboard_len(c.kind.size());
        let total = c.ob_fetch.as_ref().and_then(|f| f.size).map_or(expected, outboard::outboard_len);
        let len = total.saturating_sub(offset).min(AUDIO_DATA_MAX) as u32;
        let req = Request::Audio(AudioRequest::Outboard { id: Fixed(c.id), offset, len });
        self.peers.get_mut(&p).unwrap().audio_in_flight += 1;
        let (r, sent) = (self.ctx.req.clone(), Instant::now());
        self.push(async move { Ev::Outboard(p, ci, offset, len as u64, sent, r.request(p, req).await) });
    }

    fn request_piece(&mut self, p: PeerId, ci: usize, k: u32) {
        let c = &mut self.contents[ci];
        c.in_flight.insert(k);
        let req = match c.kind {
            ContentKind::Track(_) => Request::Audio(AudioRequest::PieceAudio { pcm_id: Fixed(c.id), k }),
            ContentKind::Blob(_) => Request::Audio(AudioRequest::PieceBlob { hash: Fixed(c.id), k }),
        };
        self.peers.get_mut(&p).unwrap().audio_in_flight += 1;
        let (r, sent) = (self.ctx.req.clone(), Instant::now());
        self.push(async move { Ev::Piece(p, ci, k, sent, r.request(p, req).await) });
    }

    /// Drops `p` for the rest of the download.
    fn drop_peer(&mut self, p: PeerId, why: String) {
        self.drop_until(p, why, None);
    }

    /// Drops `p` until `retry_at` (for good with `None`).
    fn drop_until(&mut self, p: PeerId, why: String, retry_at: Option<Instant>) {
        tracing::info!(peer = %p, "dropped for the download: {why}");
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.dropped = true;
            peer.retry_at = retry_at;
        }
        self.stats.lock().unwrap().peers.entry(p).or_default().dropped = Some(why);
        for c in &mut self.contents {
            if c.ob_fetch.as_ref().is_some_and(|f| f.peer == p) {
                c.ob_fetch = None;
            }
        }
    }

    /// Peers dropped for timeouts whose time has come are asked again (`Have` first), one request at a time: one more
    /// timeout round drops them again.
    fn retry_dropped(&mut self, now: Instant) {
        let due: Vec<PeerId> = self
            .peers
            .iter()
            .filter(|(_, x)| x.dropped && x.retry_at.is_some_and(|t| t <= now))
            .map(|(p, _)| *p)
            .collect();
        for p in due {
            tracing::info!(peer = %p, "asking a dropped peer again");
            let peer = self.peers.get_mut(&p).unwrap();
            peer.dropped = false;
            peer.retry_at = None;
            peer.holdings = None;
            peer.backoff_until = None;
            peer.strikes = TIMEOUT_ROUNDS_DROP - 1;
            self.stats.lock().unwrap().peers.entry(p).or_default().dropped = None;
        }
    }

    /// Whether a peer other than `p`, not dropped, holds some of content `ci`.
    fn other_holder(&self, p: PeerId, ci: usize) -> bool {
        let c = &self.contents[ci];
        self.peers.iter().any(|(q, x)| *q != p && !x.dropped && x.holdings.as_ref().is_some_and(|h| h.has_any(c)))
    }

    /// A request sent at `sent` failed without bad data: count it and back off.
    ///
    /// A timeout starts a round unless the request was already in flight when the last round began (requests in
    /// flight together time out together: one stall). Each round backs the peer off a quarter of the audio timeout,
    /// doubled after each further round; the third round in a row with no data in between drops it. Other failures
    /// back off 5 s; a peer from a `Have` answer that has never answered is dropped after three.
    fn soft_failure(&mut self, p: PeerId, sent: Instant, e: &RequestError) {
        let mut st = self.stats.lock().unwrap();
        let ps = st.peers.entry(p).or_default();
        if e.is_timeout() {
            ps.timeouts += 1;
        } else {
            ps.unreachable += 1;
        }
        drop(st);
        let now = Instant::now();
        let base = self.ctx.audio_timeout / 4;
        let Some(peer) = self.peers.get_mut(&p) else { return };
        if peer.dropped {
            return;
        }
        let why = if e.is_timeout() {
            if peer.last_strike.is_some_and(|t| sent < t) {
                return;
            }
            peer.strikes += 1;
            peer.last_strike = Some(now);
            if peer.strikes >= TIMEOUT_ROUNDS_DROP {
                let why = format!("{} timeouts in a row", peer.strikes);
                return self.drop_until(p, why, Some(now + self.ctx.dropped_retry));
            } else {
                peer.backoff_until = Some(now + base * (1 << (peer.strikes - 1)));
                peer.backoff_busy = false;
                return;
            }
        } else if peer.hinted && !peer.reached {
            peer.fails += 1;
            if peer.fails >= HAVE_DIAL_FAILS_DROP {
                format!("not reached at the addresses a `Have` answer gave ({e})")
            } else {
                peer.backoff_until = Some(now + Duration::from_secs(5) * (1 << (peer.fails - 1)));
                peer.backoff_busy = false;
                return;
            }
        } else {
            peer.backoff_until = Some(now + Duration::from_secs(5));
            peer.backoff_busy = false;
            return;
        };
        self.drop_peer(p, why);
    }

    /// Data from `p` passed its checks: its timeouts start over.
    fn got_data(&mut self, p: PeerId) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.strikes = 0;
        }
    }

    fn busy(&mut self, p: PeerId) {
        self.stats.lock().unwrap().peers.entry(p).or_default().busy += 1;
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.backoff_until = Some(Instant::now() + Duration::from_secs(1));
            peer.backoff_busy = true;
        }
    }

    fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Have(p, sent, r) => self.on_have(p, sent, r),
            Ev::Outboard(p, ci, offset, len, sent, r) => self.on_outboard(p, ci, offset, len, sent, r),
            Ev::ObChecked(p, ci, r) => self.on_ob_checked(p, ci, r),
            Ev::Piece(p, ci, k, sent, r) => self.on_piece(p, ci, k, sent, r),
            Ev::Verified(p, ci, k, r) => self.on_verified(p, ci, k, r),
            Ev::Whole(p, ci, sent, r) => self.on_whole(p, ci, sent, r),
            Ev::WholeStored(p, ci, r) => self.on_whole_stored(p, ci, r),
            Ev::SizeProof(p, ci, proof) => self.on_size_proof(p, ci, proof),
        }
    }

    fn on_have(&mut self, p: PeerId, sent: Instant, r: Result<Response, RequestError>) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.have_in_flight = false;
            if r.is_ok() {
                peer.reached = true;
                peer.fails = 0;
            }
        }
        let (tracks, blobs, others) = match r {
            Ok(Response::Have(HaveResponse::Have { tracks, blobs, peers })) => (tracks, blobs, peers),
            Ok(Response::Have(HaveResponse::Busy)) => return self.busy(p),
            Ok(_) => {
                // Refused or malformed: try again later.
                if let Some(peer) = self.peers.get_mut(&p) {
                    peer.backoff_until = Some(Instant::now() + Duration::from_secs(10));
                    peer.backoff_busy = false;
                }
                return;
            }
            Err(e) => return self.soft_failure(p, sent, &e),
        };
        if tracks.len() != self.track_ids.len() || blobs.len() != self.blob_ids.len() {
            if let Some(peer) = self.peers.get_mut(&p) {
                peer.backoff_until = Some(Instant::now() + Duration::from_secs(10));
                peer.backoff_busy = false;
            }
            return;
        }
        let mut h = Holdings::default();
        for (id, t) in self.track_ids.iter().zip(tracks) {
            let Some(c) = self.contents.iter().find(|c| c.id == *id) else { continue };
            match t {
                WireHolding::None => {}
                WireHolding::Complete => {
                    h.tracks.insert(*id, TrackHolding::Complete);
                }
                WireHolding::Partial { pieces, bits } => {
                    // A bitmap that does not fit the track's piece count is ignored.
                    if pieces == c.pieces && bits.0.len() == pieces.div_ceil(8) as usize {
                        let bm = szn_model::PieceBitmap { pieces, bits: bits.0 };
                        if bm.count() > 0 {
                            h.tracks.insert(*id, TrackHolding::Partial(bm));
                        }
                    }
                }
            }
        }
        for (id, held) in self.blob_ids.iter().zip(blobs) {
            if held {
                h.blobs.insert(*id);
            }
        }
        if let Some(v) = self.version()
            && (!h.tracks.is_empty() || !h.blobs.is_empty())
        {
            self.ctx.pex.note_serving(v, p);
        }
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.holdings = Some(h);
        }
        self.take_hinted(p, others);
    }

    /// Takes the peers a `Have` answer of `p` lists (SPEC §9): at most 30, while the download has taken fewer than 200
    /// from `Have` answers (those it dropped included: else peers listing made-up peers would have it take new ones as
    /// fast as it drops them), each with at most 16 addresses, those [`keep_from_have`] keeps.
    /// The addresses go to the address book only for a peer it has none of, so that an answer cannot replace a known
    /// peer's addresses.
    fn take_hinted(&mut self, p: PeerId, others: Vec<crate::wire::WirePeer>) {
        let via = self.ctx.origins.get(&p).map(|o| o.via);
        let mut kept = self.peers.values().filter(|x| x.hinted).count();
        for o in others.into_iter().take(HAVE_PEERS) {
            if kept >= HAVE_PEERS_KEPT {
                break;
            }
            let Ok(id) = PeerId::from_bytes(&o.id.0) else { continue };
            if id == self.ctx.local || self.peers.contains_key(&id) {
                continue;
            }
            let addrs: Vec<Multiaddr> = o
                .addrs
                .into_iter()
                .take(HAVE_PEER_ADDRS)
                .filter_map(|a| Multiaddr::try_from(a.0).ok())
                .filter(|a| keep_from_have(a, via.as_ref()))
                .collect();
            {
                let mut book = self.ctx.book.lock().unwrap();
                if book.get(&id).is_empty() {
                    if addrs.is_empty() {
                        continue;
                    }
                    addrs.into_iter().for_each(|a| book.add(id, a));
                }
            }
            self.peers.insert(id, Peer { hinted: true, ..Peer::default() });
            kept += 1;
        }
    }

    fn on_outboard(
        &mut self,
        p: PeerId,
        ci: usize,
        offset: u64,
        len: u64,
        sent: Instant,
        r: Result<Response, RequestError>,
    ) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.audio_in_flight -= 1;
        }
        let fetching_from_p = self.contents[ci].ob_fetch.as_ref().is_some_and(|f| f.peer == p && !f.proving);
        if !fetching_from_p {
            return;
        }
        let (size, data) = match r {
            Ok(Response::Audio(AudioResponse::Outboard { size, data })) => (size, data.0),
            Ok(Response::Audio(AudioResponse::Busy)) => {
                self.contents[ci].ob_fetch = None;
                return self.busy(p);
            }
            Ok(Response::Audio(AudioResponse::NotFound)) => {
                self.contents[ci].ob_fetch = None;
                self.stats.lock().unwrap().peers.entry(p).or_default().not_found += 1;
                if let Some(h) = self.peers.get_mut(&p).and_then(|x| x.holdings.as_mut()) {
                    h.tracks.remove(&self.contents[ci].id);
                    h.blobs.remove(&self.contents[ci].id);
                }
                return;
            }
            Ok(other) => {
                self.contents[ci].ob_fetch = None;
                return self.drop_peer(p, format!("unexpected answer to Outboard: {other:?}"));
            }
            Err(e) => {
                self.contents[ci].ob_fetch = None;
                if e.is_timeout() {
                    self.avoid.insert((p, ci, OUTBOARD));
                }
                return self.soft_failure(p, sent, &e);
            }
        };
        let record_size = self.contents[ci].kind.size();
        let f = self.contents[ci].ob_fetch.as_mut().unwrap();
        if *f.size.get_or_insert(size) != size {
            self.contents[ci].ob_fetch = None;
            return self.drop_peer(p, "outboard size changed between slices".into());
        }
        // An outboard of one block is empty and proves nothing about the size; one far bigger than the record's would
        // cost much to fetch. Neither can be checked cheaply, so the peer is dropped rather than the record blamed.
        // A wrong format in the record can make `S` three times the record's size (24-bit stereo against 16-bit mono).
        if outboard::blocks(size) == 1 {
            self.contents[ci].ob_fetch = None;
            return self.drop_peer(p, format!("claims {size} bytes where the record has {record_size}"));
        }
        let total = outboard::outboard_len(size);
        if total > 3 * outboard::outboard_len(record_size) + AUDIO_DATA_MAX {
            self.contents[ci].ob_fetch = None;
            return self.drop_peer(p, format!("outboard size {size} far from the record's {record_size}"));
        }
        // The peer answers bytes [offset, offset + len) of its outboard, shorter only at its end.
        let want = total.saturating_sub(offset).min(len);
        if data.len() as u64 != want || f.data.len() as u64 != offset {
            self.contents[ci].ob_fetch = None;
            return self.drop_peer(p, format!("outboard slice of {} bytes, expected {want}", data.len()));
        }
        f.data.extend_from_slice(&data);
        let have = f.data.len() as u64;
        self.stats.lock().unwrap().peers.entry(p).or_default().outboard_bytes += data.len() as u64;
        self.got_data(p);
        if have < total {
            return self.request_outboard(p, ci, have);
        }
        // Whole: check it off the event loop.
        let ob = self.contents[ci].ob_fetch.as_mut().map(|f| std::mem::take(&mut f.data)).unwrap_or_default();
        let root = self.contents[ci].id;
        self.push(async move {
            let r = blocking(move || outboard::verify(&root, size, &ob).map(|_| (size, ob)).map_err(|e| e.to_string()))
                .await
                .and_then(|r| r);
            Ev::ObChecked(p, ci, r)
        });
    }

    fn on_ob_checked(&mut self, p: PeerId, ci: usize, r: Result<(u64, Vec<u8>), String>) {
        self.contents[ci].ob_fetch = None;
        let (size, ob) = match r {
            Ok(x) => x,
            Err(e) => return self.drop_peer(p, format!("bad outboard: {e}")),
        };
        if size != self.contents[ci].kind.size() {
            return self.prove_size(p, ci, size, ob);
        }
        let c = &mut self.contents[ci];
        let ob = Arc::new(ob);
        c.outboard = Some(ob.clone());
        let (id, ctx) = (c.id, self.ctx.clone());
        tokio::task::spawn_blocking(move || {
            if let Err(e) = ctx.dstore.put_outboard(&id, &ob) {
                tracing::warn!("keeping an outboard: {e}");
            }
            if let Err(e) = ctx.stores.outboards.put_outboard(&ContentId(id), size, &ob) {
                tracing::warn!("outboard store: {e}");
            }
        });
    }

    /// `p` sent outboard `ob` of content `ci`, which checks out under `size`, not the record's size. The outboard's
    /// nodes do not prove `size` (SPEC §9): the last piece under it does, so `p` is asked for that piece, and nobody
    /// is asked for the outboard meanwhile.
    fn prove_size(&mut self, p: PeerId, ci: usize, size: u64, ob: Vec<u8>) {
        if self.peers.get(&p).is_none_or(|x| x.dropped) {
            return;
        }
        let c = &self.contents[ci];
        let (id, kind, record, k) = (c.id, c.kind, c.kind.size(), piece_count(size) - 1);
        let (req, alts) = match kind {
            ContentKind::Track(shape) => {
                let alts = shapes_of(shape, size);
                if alts.is_empty() {
                    let why = format!("claims {size} bytes where the record has {record}: no track of that size");
                    return self.drop_peer(p, why);
                }
                (Request::Audio(AudioRequest::PieceAudio { pcm_id: Fixed(id), k }), alts)
            }
            ContentKind::Blob(_) => (Request::Audio(AudioRequest::PieceBlob { hash: Fixed(id), k }), Vec::new()),
        };
        self.contents[ci].ob_fetch = Some(ObFetch { peer: p, size: Some(size), data: Vec::new(), proving: true });
        self.peers.get_mut(&p).unwrap().audio_in_flight += 1;
        let (r, decoder) = (self.ctx.req.clone(), self.ctx.stores.decoder.clone());
        self.push(async move {
            let proof = match r.request(p, req).await {
                Ok(Response::Audio(a)) => blocking(move || check_last_piece(&*decoder, &id, &alts, size, &ob, k, a))
                    .await
                    .unwrap_or_else(Proof::NotNow),
                Ok(other) => Proof::Bad(format!("answer of another protocol: {other:?}")),
                Err(e) => Proof::NotNow(e.to_string()),
            };
            Ev::SizeProof(p, ci, proof)
        });
    }

    fn on_size_proof(&mut self, p: PeerId, ci: usize, proof: Proof) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.audio_in_flight -= 1;
        }
        let c = &self.contents[ci];
        let Some(size) = c.ob_fetch.as_ref().filter(|f| f.peer == p && f.proving).and_then(|f| f.size) else {
            return;
        };
        let (id, record) = (hex8(&c.id), c.kind.size());
        self.contents[ci].ob_fetch = None;
        match proof {
            Proof::Proven => {
                self.failed = Some(format!("the record is wrong: {id} has {size} bytes, the record says {record}"));
            }
            Proof::Bad(e) => {
                self.drop_peer(p, format!("claims {size} bytes where the record has {record}; the last piece: {e}"));
            }
            Proof::NotNow(e) => {
                let why = format!("claims {size} bytes where the record has {record}, gave no piece to show it: {e}");
                self.drop_until(p, why, Some(Instant::now() + self.ctx.dropped_retry));
            }
        }
    }

    fn on_piece(&mut self, p: PeerId, ci: usize, k: u32, sent: Instant, r: Result<Response, RequestError>) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.audio_in_flight -= 1;
        }
        let c = &self.contents[ci];
        let release = |s: &mut Self| {
            s.contents[ci].in_flight.remove(&k);
        };
        let resp = match r {
            Ok(Response::Audio(a)) => a,
            Ok(other) => {
                release(self);
                return self.drop_peer(p, format!("answer of another protocol: {other:?}"));
            }
            Err(e) => {
                release(self);
                if e.is_timeout() {
                    self.avoid.insert((p, ci, k));
                }
                return self.soft_failure(p, sent, &e);
            }
        };
        let ob = c.outboard.clone().expect("pieces are requested once the outboard is verified");
        let id = c.id;
        let kind = c.kind;
        match (kind, resp) {
            (ContentKind::Track(shape), AudioResponse::PieceAudio { first_frame, flac }) => {
                if flac.0.len() as u64 > AUDIO_DATA_MAX {
                    release(self);
                    return self.drop_peer(p, "PieceAudio over 4 MiB".into());
                }
                let ctx = self.ctx.clone();
                self.push(async move {
                    let r = blocking(move || {
                        let received = flac.0.len() as u64;
                        let audio = PieceAudio { first_frame, flac: flac.0 };
                        let bytes = ctx
                            .stores
                            .decoder
                            .decode_piece(&shape, k, &audio)
                            .map_err(|e| Verdict::Bad(e.to_string()))?;
                        outboard::verify_piece(&shape.pcm_id.0, shape.s_len(), &ob, k, &bytes)
                            .map_err(|e| Verdict::Bad(e.to_string()))?;
                        let len = TrackPiece::new(&shape, k).map_or(0, |t| t.len());
                        ctx.dstore
                            .put_track_piece(&PcmId(id), k, &audio, len)
                            .map_err(|e| Verdict::Store(e.to_string()))?;
                        Ok((len, received))
                    })
                    .await
                    .unwrap_or_else(|e| Err(Verdict::Store(e)));
                    Ev::Verified(p, ci, k, r)
                });
            }
            (ContentKind::Blob(size), AudioResponse::PieceBlob { data }) => {
                let ctx = self.ctx.clone();
                self.push(async move {
                    let r = blocking(move || {
                        outboard::verify_piece(&id, size, &ob, k, &data.0).map_err(|e| Verdict::Bad(e.to_string()))?;
                        ctx.dstore
                            .put_blob_piece(&BlobHash(id), k, &data.0)
                            .map_err(|e| Verdict::Store(e.to_string()))?;
                        Ok((data.0.len() as u64, data.0.len() as u64))
                    })
                    .await
                    .unwrap_or_else(|e| Err(Verdict::Store(e)));
                    Ev::Verified(p, ci, k, r)
                });
            }
            (_, AudioResponse::Busy) => {
                release(self);
                self.busy(p);
            }
            (_, AudioResponse::NotFound) => {
                release(self);
                self.stats.lock().unwrap().peers.entry(p).or_default().not_found += 1;
                let c = &self.contents[ci];
                if let Some(h) = self.peers.get_mut(&p).and_then(|x| x.holdings.as_mut()) {
                    h.clear(c, k);
                }
            }
            (_, AudioResponse::Refused(r)) => {
                release(self);
                tracing::debug!(peer = %p, "piece refused: {r:?}");
                if let Some(peer) = self.peers.get_mut(&p) {
                    peer.backoff_until = Some(Instant::now() + Duration::from_secs(10));
                    peer.backoff_busy = false;
                }
            }
            (_, other) => {
                release(self);
                self.drop_peer(p, format!("unexpected answer to a piece request: {other:?}"));
            }
        }
    }

    fn on_verified(&mut self, p: PeerId, ci: usize, k: u32, r: Result<(u64, u64), Verdict>) {
        let c = &mut self.contents[ci];
        c.in_flight.remove(&k);
        match r {
            Ok((len, received)) => {
                // A piece already held (it came twice) counts as received only.
                let new = !c.done[k as usize];
                if new {
                    c.done[k as usize] = true;
                    c.n_done += 1;
                }
                let now = Instant::now();
                let mut st = self.stats.lock().unwrap();
                let ps = st.peers.entry(p).or_default();
                if new {
                    ps.pieces += 1;
                    ps.bytes += len;
                }
                ps.received += received;
                ps.first_piece.get_or_insert(now);
                ps.last_piece = Some(now);
                ps.meter.add(now, received);
                drop(st);
                self.got_data(p);
                if let Some(v) = self.version() {
                    // Peers that fetch from us learn of this peer through Have.
                    self.ctx.pex.note_serving(v, p);
                }
            }
            Err(Verdict::Bad(e)) => {
                let why = format!("piece {k} of {}: {e}", hex8(&c.id));
                self.drop_peer(p, why)
            }
            Err(Verdict::Store(e)) => {
                self.failed = Some(format!("download store: {e}"));
            }
        }
    }

    fn on_whole(&mut self, p: PeerId, ci: usize, sent: Instant, r: Result<Response, RequestError>) {
        if let Some(peer) = self.peers.get_mut(&p) {
            peer.blob_in_flight -= 1;
        }
        let c = &self.contents[ci];
        let (id, size) = (c.id, c.kind.size());
        match r {
            Ok(Response::Blob(BlobResponse::Blob { data })) => {
                if data.0.len() as u64 > SMALL_BLOB_MAX {
                    self.contents[ci].whole_in_flight = false;
                    return self.drop_peer(p, "blob over 1 MiB".into());
                }
                let ctx = self.ctx.clone();
                self.push(async move {
                    let r = blocking(move || {
                        if *blake3::hash(&data.0).as_bytes() != id {
                            return Err(Verdict::Bad("blob does not match its hash".into()));
                        }
                        if data.0.len() as u64 != size && size != SMALL_BLOB_MAX {
                            tracing::warn!("blob {} has {} bytes, the record says {size}", hex8(&id), data.0.len());
                        }
                        ctx.stores.blobs.put(&data.0).map_err(|e| Verdict::Store(e.to_string()))?;
                        Ok(data.0.len() as u64)
                    })
                    .await
                    .unwrap_or_else(|e| Err(Verdict::Store(e)));
                    Ev::WholeStored(p, ci, r)
                });
            }
            Ok(Response::Blob(BlobResponse::Busy)) => {
                self.contents[ci].whole_in_flight = false;
                self.busy(p);
            }
            Ok(Response::Blob(BlobResponse::NotFound)) => {
                self.contents[ci].whole_in_flight = false;
                if let Some(h) = self.peers.get_mut(&p).and_then(|x| x.holdings.as_mut()) {
                    h.blobs.remove(&id);
                }
            }
            Ok(other) => {
                self.contents[ci].whole_in_flight = false;
                self.drop_peer(p, format!("unexpected answer to Get: {other:?}"));
            }
            Err(e) => {
                self.contents[ci].whole_in_flight = false;
                if e.is_timeout() {
                    self.avoid.insert((p, ci, 0));
                }
                self.soft_failure(p, sent, &e);
            }
        }
    }

    fn on_whole_stored(&mut self, p: PeerId, ci: usize, r: Result<u64, Verdict>) {
        let c = &mut self.contents[ci];
        c.whole_in_flight = false;
        match r {
            Ok(len) => {
                let new = !c.complete();
                c.done.iter_mut().for_each(|d| *d = true);
                c.n_done = c.pieces;
                let now = Instant::now();
                let mut st = self.stats.lock().unwrap();
                let ps = st.peers.entry(p).or_default();
                if new {
                    ps.pieces += 1;
                    ps.bytes += len;
                }
                ps.received += len;
                ps.first_piece.get_or_insert(now);
                ps.last_piece = Some(now);
                ps.meter.add(now, len);
                drop(st);
                self.got_data(p);
            }
            Err(Verdict::Bad(e)) => self.drop_peer(p, e),
            Err(Verdict::Store(e)) => self.failed = Some(format!("blob store: {e}")),
        }
    }
}

impl Content {
    fn load(dstore: &DownloadStore, id: [u8; 32], kind: ContentKind) -> szn_model::Result<Self> {
        let size = kind.size();
        let whole = matches!(kind, ContentKind::Blob(n) if n <= SMALL_BLOB_MAX);
        let pieces = if whole { 1 } else { piece_count(size) };
        let mut done = vec![false; pieces as usize];
        let mut n_done = 0;
        let mut outboard = None;
        if !whole {
            for k in dstore.verified(&id)? {
                if (k as usize) < done.len() && !done[k as usize] {
                    done[k as usize] = true;
                    n_done += 1;
                }
            }
            outboard = if outboard::blocks(size) == 1 {
                // Data of 16 KiB or less has no outboard: pieces are checked against the hash.
                Some(Arc::new(Vec::new()))
            } else {
                dstore.outboard(&id)?.filter(|ob| ob.len() as u64 == outboard::outboard_len(size)).map(Arc::new)
            };
        }
        Ok(Self {
            id,
            kind,
            pieces,
            done,
            n_done,
            in_flight: HashSet::new(),
            outboard,
            ob_fetch: None,
            whole,
            whole_in_flight: false,
        })
    }
}

/// The shapes a track of `S` of `size` bytes can have under the record's `shape`: its format first, then the other
/// formats of SPEC §2 at its rate, since the record's format may be what is wrong.
fn shapes_of(shape: TrackShape, size: u64) -> Vec<TrackShape> {
    let f = shape.format;
    let mut alts = Vec::new();
    for (bits, channels) in [(f.bits, f.channels), (16, 2), (24, 2), (16, 1), (24, 1)] {
        let format = PcmFormat { bits, channels, ..f };
        let alt = TrackShape { format, frames: size.saturating_sub(16) / format.frame_size(), ..shape };
        if alt.s_len() == size && crate::pieces::check_shape(&alt).is_ok() && !alts.contains(&alt) {
            alts.push(alt);
        }
    }
    alts
}

/// Checks `a`, the answer to a request for piece `k`, the last, of content `id` under `size` and the outboard `ob`
/// that claims it (`alts`: the track's shapes under `size`, tried in turn; empty for a blob).
fn check_last_piece(
    decoder: &dyn PieceDecoder,
    id: &[u8; 32],
    alts: &[TrackShape],
    size: u64,
    ob: &[u8],
    k: u32,
    a: AudioResponse,
) -> Proof {
    let check = |bytes: &[u8]| outboard::verify_piece(id, size, ob, k, bytes).map_err(|e| e.to_string());
    let tried = match a {
        AudioResponse::PieceAudio { first_frame, flac } if !alts.is_empty() => {
            if flac.0.len() as u64 > AUDIO_DATA_MAX {
                return Proof::Bad("PieceAudio over 4 MiB".into());
            }
            let piece = PieceAudio { first_frame, flac: flac.0 };
            let mut first_err = None;
            for alt in alts {
                match decoder.decode_piece(alt, k, &piece).map_err(|e| e.to_string()).and_then(|b| check(&b)) {
                    Ok(()) => return Proof::Proven,
                    Err(e) => {
                        first_err.get_or_insert(e);
                    }
                }
            }
            Err(first_err.unwrap_or_default())
        }
        AudioResponse::PieceBlob { data } if alts.is_empty() => check(&data.0),
        AudioResponse::Busy => return Proof::NotNow("busy".into()),
        AudioResponse::NotFound => return Proof::NotNow("not found".into()),
        AudioResponse::Refused(r) => return Proof::NotNow(format!("refused: {r:?}")),
        other => return Proof::Bad(format!("unexpected answer to a piece request: {other:?}")),
    };
    match tried {
        Ok(()) => Proof::Proven,
        Err(e) => Proof::Bad(e),
    }
}

fn hex8(id: &[u8; 32]) -> String {
    crate::feed::hex(&id[..8])
}

async fn recv_opt(rx: &mut Option<mpsc::UnboundedReceiver<PeerId>>) -> Option<PeerId> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

/// Why a download did not start.
#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    /// Not enough free space (SPEC §10: 2 × the estimate + 1 GiB).
    #[error("not enough free space: {needed} bytes needed, {free} free")]
    NoSpace {
        /// Bytes needed.
        needed: u64,
        /// Bytes free.
        free: u64,
    },
    /// A store failed.
    #[error("{0}")]
    Store(#[from] szn_model::Error),
    /// No such download.
    #[error("no download {0}")]
    Unknown(DownloadId),
    /// The spec is refused: a track shape outside SPEC §5, or more pieces than the wire can number.
    #[error("invalid download: {0}")]
    Invalid(String),
    /// The download is not running or paused (it ended: complete or failed).
    #[error("download {0} is not running ({1})")]
    NotRunning(DownloadId, String),
}
