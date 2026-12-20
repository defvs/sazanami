//! `/szn/feed/1` (SPEC §9): the responder's sessions and the initiator's sync.
//!
//! A session is a sealed Negentropy set of the entries by its authors, built on its first message and kept for 60 s
//! after its last one, at most 8 per peer. Each message carries the session's authors, and for a typed session the
//! entry types it covers; a message with other authors or types rebuilds the session's set (the initiator reuses its
//! session IDs this way, so that it never holds more than 8 sessions at a responder), and so does a message arriving
//! when the set is over 10 s old.
//!
//! A typed session reconciles only the authors' entries of the listed types: a node syncs the control entries of an
//! author over its quota this way (SPEC §6) without learning the IDs of the author's other entries. An initiator
//! drops a responder that answers a typed session with an entry of another type.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use libp2p::PeerId;
use negentropy::{Bound, Id, Item, Negentropy, NegentropyStorageBase, NegentropyStorageVector};
use szn_model::codec::blob_hash;
use szn_model::store::{FindQuery, PendingReason};
use szn_model::validity::KEY_TYPES;
use szn_model::{
    BlobHash, BlobStore, EntryId, EntryState, EntryStore, FindKeys, InsertOutcome, PublicKey, SignedEntry, SyncItem,
    decode_entry, decode_envelope, entry_id,
};

use crate::limits::{
    AUTHORS_PER_SESSION, FEED_SESSIONS_MAX, FEED_SETS_MAX_BYTES, FIND_PAGE, FRAME_SIZE_LIMIT, KEY_ENTRIES_PER_ANSWER,
    LIST_MAX, RESPONSE_MAX, SESSION_TTL, SESSIONS_PER_PEER, SMALL_BLOB_MAX, SYNC_NEED_MAX, SYNC_ROUNDS_MAX,
    SYNC_SESSION_MAX, TYPE_NAME_MAX, TYPES_PER_SESSION,
};
use crate::wire::{
    Bytes, FeedRequest, FeedResponse, Fixed, H32, RecsResponse, Refusal, WireEntry, blob_wire_len, entry_wire_len,
};

/// Entry IDs per `Get` request.
pub const GET_BATCH: usize = 1_000;

/// What a session's set is built from: its authors and, for a typed session, its types.
fn session_digest(authors: &[H32], types: Option<&[String]>) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    for a in authors {
        h.update(&a.0);
    }
    if let Some(types) = types {
        h.update(b"types");
        for t in types {
            h.update(&(t.len() as u64).to_le_bytes());
            h.update(t.as_bytes());
        }
    }
    *h.finalize().as_bytes()
}

/// Whether a typed session's `types` are within the limits (§9).
pub fn types_ok(types: &[String]) -> bool {
    types.len() <= TYPES_PER_SESSION && types.iter().all(|t| t.len() <= TYPE_NAME_MAX)
}

/// Builds a sealed Negentropy set.
pub fn storage(items: &[SyncItem]) -> Result<NegentropyStorageVector, negentropy::Error> {
    let mut s = NegentropyStorageVector::with_capacity(items.len());
    for i in items {
        s.insert(i.ts, Id::from_byte_array(i.id.0))?;
    }
    s.seal()?;
    Ok(s)
}

/// A sealed set, shared by the sessions over the same authors and types that start within [`SET_MAX_AGE`] of it while
/// the store is unchanged.
struct Snapshot {
    set: NegentropyStorageVector,
    digest: [u8; 32],
    built: Instant,
    bytes: u64,
    /// The store's [`EntryStore::generation`] before the set was read; a new session takes the set only while the
    /// store's is the same.
    generation: Option<u64>,
}

/// A shared [`Snapshot`] as Negentropy's storage.
struct Shared(Arc<Snapshot>);

impl NegentropyStorageBase for Shared {
    fn size(&self) -> Result<usize, negentropy::Error> {
        self.0.set.size()
    }

    fn get_item(&self, i: usize) -> Result<Option<Item>, negentropy::Error> {
        self.0.set.get_item(i)
    }

    fn iterate(
        &self,
        begin: usize,
        end: usize,
        cb: &mut dyn FnMut(Item, usize) -> Result<bool, negentropy::Error>,
    ) -> Result<(), negentropy::Error> {
        self.0.set.iterate(begin, end, cb)
    }

    fn find_lower_bound(&self, first: usize, last: usize, value: &Bound) -> usize {
        self.0.set.find_lower_bound(first, last, value)
    }
}

/// Bytes a set of `n` items holds: a timestamp and an ID each.
fn set_bytes(n: usize) -> u64 {
    n as u64 * 40
}

struct Session {
    neg: Option<(Negentropy<'static, Shared>, Arc<Snapshot>)>,
    last: Instant,
}

/// The responder rebuilds a session's set when it is older than this. Negentropy's responder keeps no state between
/// messages besides the set, so a rebuild mid-reconciliation is safe; it keeps a reused session ID from answering
/// from an old set.
const SET_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(10);

/// A peer's sessions by session ID.
type PeerSessions = HashMap<u64, Arc<Mutex<Session>>>;

#[derive(Default)]
struct Table {
    peers: HashMap<PeerId, PeerSessions>,
    /// The sets in use, each counted once.
    sets: Vec<Weak<Snapshot>>,
    /// Bytes of sets being built.
    building: u64,
}

impl Table {
    /// Removes the sessions that ended before `now` (a session busy answering stays), and the sets no session uses.
    fn sweep(&mut self, now: Instant) {
        for mine in self.peers.values_mut() {
            mine.retain(|_, s| s.try_lock().map_or(true, |s| now.saturating_duration_since(s.last) < SESSION_TTL));
        }
        self.peers.retain(|_, m| !m.is_empty());
        self.sets.retain(|w| w.strong_count() > 0);
    }

    fn sessions(&self) -> usize {
        self.peers.values().map(HashMap::len).sum()
    }

    fn bytes(&self) -> u64 {
        self.sets.iter().filter_map(Weak::upgrade).map(|s| s.bytes).sum::<u64>() + self.building
    }
}

/// The responder's sessions (SPEC §9): at most 8 per peer, [`FEED_SESSIONS_MAX`] in all, and sets of at most
/// [`FEED_SETS_MAX_BYTES`] in all, one shared by the sessions over the same authors and types while the store is
/// unchanged; more is `busy`. A session ends 60 s after its last message; [`FeedSessions::sweep`] removes the ended
/// ones of every peer.
pub struct FeedSessions {
    table: Mutex<Table>,
    max_sessions: usize,
    max_bytes: u64,
}

impl Default for FeedSessions {
    fn default() -> Self {
        Self::with_limits(FEED_SESSIONS_MAX, FEED_SETS_MAX_BYTES)
    }
}

impl FeedSessions {
    /// Sessions with other limits than SPEC §9's, for tests.
    pub fn with_limits(max_sessions: usize, max_bytes: u64) -> Self {
        Self { table: Mutex::new(Table::default()), max_sessions, max_bytes }
    }

    /// Number of live sessions of a peer at `now` (one busy answering is live).
    pub fn count(&self, peer: &PeerId, now: Instant) -> usize {
        let t = self.table.lock().unwrap();
        t.peers.get(peer).map_or(0, |m| {
            m.values()
                .filter(|s| s.try_lock().map_or(true, |s| now.saturating_duration_since(s.last) < SESSION_TTL))
                .count()
        })
    }

    /// The sessions held, of every peer, and the bytes of their sets.
    pub fn held(&self) -> (usize, u64) {
        let t = self.table.lock().unwrap();
        (t.sessions(), t.bytes())
    }

    /// Removes the sessions of every peer that ended before `now`, and the sets no session uses. The node runs it
    /// every minute.
    pub fn sweep(&self, now: Instant) {
        self.table.lock().unwrap().sweep(now);
    }

    /// Answers one `reconcile` message of an untyped session at `now`. Blocks (builds the set from the store).
    pub fn reconcile(
        &self,
        store: &dyn EntryStore,
        peer: PeerId,
        session: u64,
        authors: &[H32],
        msg: &[u8],
        now: Instant,
    ) -> FeedResponse {
        self.reconcile_typed(store, peer, session, authors, None, msg, now)
    }

    /// Answers one `reconcile` message at `now`; `types` makes it a typed session. Blocks (builds the set from the
    /// store, unless a set over the same authors and types built in the last 10 s is in use).
    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_typed(
        &self,
        store: &dyn EntryStore,
        peer: PeerId,
        session: u64,
        authors: &[H32],
        types: Option<&[String]>,
        msg: &[u8],
        now: Instant,
    ) -> FeedResponse {
        if authors.len() > AUTHORS_PER_SESSION {
            return FeedResponse::Refused(Refusal::AuthorsLimit);
        }
        if msg.len() as u64 > FRAME_SIZE_LIMIT {
            return FeedResponse::Refused(Refusal::FrameLimit);
        }
        if types.is_some_and(|t| !types_ok(t)) {
            return FeedResponse::Refused(Refusal::BadRequest);
        }
        let digest = session_digest(authors, types);
        // Read before the set: a change after it shows as a new generation.
        let generation = store.generation();
        let fresh = |set: &Snapshot| set.digest == digest && now.saturating_duration_since(set.built) < SET_MAX_AGE;
        // A new session takes a set only if the store has not changed since: it sees what the store holds now.
        let current = |set: &Snapshot| fresh(set) && generation.is_some() && set.generation == generation;
        let (slot, shared) = {
            let mut t = self.table.lock().unwrap();
            t.sweep(now);
            let total = t.sessions();
            let mine = t.peers.entry(peer).or_default();
            let slot = match mine.get(&session) {
                Some(s) => s.clone(),
                None => {
                    if mine.len() >= SESSIONS_PER_PEER {
                        return FeedResponse::Refused(Refusal::SessionLimit);
                    }
                    if total >= self.max_sessions {
                        return FeedResponse::Busy;
                    }
                    let s = Arc::new(Mutex::new(Session { neg: None, last: now }));
                    mine.insert(session, s.clone());
                    s
                }
            };
            (slot, t.sets.iter().filter_map(Weak::upgrade).find(|s| current(s)))
        };
        let mut s = slot.lock().unwrap();
        s.last = now;
        if !s.neg.as_ref().is_some_and(|(_, set)| fresh(set)) {
            s.neg = None;
            let set = match shared {
                Some(set) => set,
                None => match self.build(store, authors, types, digest, generation, now) {
                    Ok(set) => set,
                    Err(r) => {
                        drop(s);
                        self.forget(peer, session, &slot);
                        return r;
                    }
                },
            };
            match Negentropy::owned(Shared(set.clone()), FRAME_SIZE_LIMIT) {
                Ok(n) => s.neg = Some((n, set)),
                Err(e) => {
                    tracing::warn!("feed: building the set: {e}");
                    return FeedResponse::Refused(Refusal::Internal);
                }
            }
        }
        match s.neg.as_mut().unwrap().0.reconcile(msg) {
            Ok(reply) => FeedResponse::Reconcile { session, msg: Bytes(reply) },
            Err(_) => FeedResponse::Refused(Refusal::BadRequest),
        }
    }

    /// Removes a session left without a set, unless a later message replaced it.
    fn forget(&self, peer: PeerId, session: u64, slot: &Arc<Mutex<Session>>) {
        let mut t = self.table.lock().unwrap();
        if let Some(mine) = t.peers.get_mut(&peer)
            && mine.get(&session).is_some_and(|s| Arc::ptr_eq(s, slot))
        {
            mine.remove(&session);
        }
    }

    /// Builds the set of `authors` (of `types`) and shares it, if it fits in the bytes left.
    fn build(
        &self,
        store: &dyn EntryStore,
        authors: &[H32],
        types: Option<&[String]>,
        digest: [u8; 32],
        generation: Option<u64>,
        now: Instant,
    ) -> Result<Arc<Snapshot>, FeedResponse> {
        let authors: Vec<PublicKey> = authors.iter().map(|a| PublicKey(a.0)).collect();
        let items = match types {
            Some(t) => store.sync_items_typed(&authors, t),
            None => store.sync_items(&authors),
        };
        let items = items.map_err(|e| {
            tracing::warn!("feed: sync_items: {e}");
            FeedResponse::Refused(Refusal::Internal)
        })?;
        let bytes = set_bytes(items.len());
        {
            let mut t = self.table.lock().unwrap();
            if t.bytes() + bytes > self.max_bytes {
                return Err(FeedResponse::Busy);
            }
            t.building += bytes;
        }
        let set = storage(&items);
        drop(items);
        let mut t = self.table.lock().unwrap();
        t.building -= bytes;
        let set = set.map_err(|e| {
            tracing::warn!("feed: building the set: {e}");
            FeedResponse::Refused(Refusal::Internal)
        })?;
        let set = Arc::new(Snapshot { set, digest, built: now, bytes, generation });
        t.sets.push(Arc::downgrade(&set));
        Ok(set)
    }
}

/// IDs bundled at a time while an answer is built.
const ANSWER_CHUNK: usize = 32;
/// Room for the CBOR framing of an answer around its items.
const ANSWER_BASE: u64 = 256;

/// Entries, key entries and blobs that fit in one response of at most `max` bytes.
pub struct Fitted {
    /// Entries.
    pub entries: Vec<WireEntry>,
    /// Key entries.
    pub key_entries: Vec<WireEntry>,
    /// Blobs.
    pub blobs: Vec<Bytes>,
}

/// What one bundle adds to an answer: its entries, and the key entries and blobs (with their sizes) the answer does
/// not carry yet.
struct Part {
    entries: Vec<SignedEntry>,
    key_entries: Vec<(EntryId, SignedEntry)>,
    blobs: Vec<(BlobHash, u64)>,
}

impl Part {
    fn entries_len(&self) -> u64 {
        self.entries.iter().chain(self.key_entries.iter().map(|(_, e)| e)).map(entry_wire_len).sum()
    }
}

/// An answer to a `Get` or a `Find`, built entry by entry up to a size, and up to `items` in each list.
struct Answer {
    max: u64,
    items: usize,
    len: u64,
    entries: Vec<SignedEntry>,
    key_entries: Vec<SignedEntry>,
    key_ids: HashSet<EntryId>,
    blobs: Vec<BlobHash>,
    blob_set: HashSet<BlobHash>,
}

impl Answer {
    fn new(max: u64, items: usize) -> Self {
        Answer {
            max,
            items,
            len: ANSWER_BASE,
            entries: Vec::new(),
            key_entries: Vec::new(),
            key_ids: HashSet::new(),
            blobs: Vec::new(),
            blob_set: HashSet::new(),
        }
    }

    /// Sizes the blobs from the store's index, without reading them; blobs over 1 MiB or not held are left out.
    fn part(&self, blobs: &dyn BlobStore, b: szn_model::EntryBundle) -> Part {
        let mut keys = HashSet::new();
        let key_entries = b
            .key_entries
            .into_iter()
            .map(|e| (entry_id(&e.entry_bytes), e))
            .filter(|(id, _)| !self.key_ids.contains(id) && keys.insert(*id))
            .collect();
        let blobs = b
            .blobs
            .into_iter()
            .filter(|h| !self.blob_set.contains(h))
            .filter_map(|h| match blobs.size(&h) {
                Ok(Some(n)) if n <= SMALL_BLOB_MAX => Some((h, n)),
                _ => None,
            })
            .collect();
        Part { entries: b.entries, key_entries, blobs }
    }

    fn fits(&self, p: &Part) -> bool {
        let blobs: u64 = p.blobs.iter().map(|(_, n)| blob_wire_len(*n as usize)).sum();
        self.len + p.entries_len() + blobs <= self.max
            && self.entries.len() + p.entries.len() <= self.items
            && self.key_entries.len() + p.key_entries.len() <= self.items
            && self.blobs.len() + p.blobs.len() <= self.items
    }

    fn add_entries(&mut self, p: &mut Part) {
        self.len += p.entries_len();
        self.entries.append(&mut p.entries);
        for (id, e) in p.key_entries.drain(..) {
            self.key_ids.insert(id);
            self.key_entries.push(e);
        }
    }

    fn add_blob(&mut self, h: BlobHash, n: u64) {
        self.len += blob_wire_len(n as usize);
        self.blob_set.insert(h);
        self.blobs.push(h);
    }

    fn add(&mut self, mut p: Part) {
        self.add_entries(&mut p);
        for (h, n) in p.blobs {
            self.add_blob(h, n);
        }
    }

    /// The first entry of an answer when it does not fit whole: the entry, its key entries if they fit (else none:
    /// the receiver gets them through its next sync of key entries), and the blobs that fit, in order.
    fn add_cut(&mut self, mut p: Part) {
        if self.len + p.entries_len() > self.max || self.key_entries.len() + p.key_entries.len() > self.items {
            p.key_entries.clear();
        }
        self.add_entries(&mut p);
        for (h, n) in p.blobs {
            if self.blobs.len() < self.items && self.len + blob_wire_len(n as usize) <= self.max {
                self.add_blob(h, n);
            }
        }
    }

    /// Reads the blobs; one deleted meanwhile is left out.
    fn finish(self, blobs: &dyn BlobStore) -> Fitted {
        let wrap = |e: Vec<SignedEntry>| e.into_iter().map(WireEntry).collect::<Vec<_>>();
        Fitted {
            entries: wrap(self.entries),
            key_entries: wrap(self.key_entries),
            blobs: self.blobs.iter().filter_map(|h| blobs.get(h).ok().flatten()).map(Bytes).collect(),
        }
    }
}

/// Builds one answer of at most `max` bytes from the held entries among `ids`, in order (SPEC §9): each entry with
/// the key entries and small blobs it needs that the answer does not carry yet, until the next entry would pass
/// `max` or [`LIST_MAX`] key entries or blobs. Blobs are sized from the store's index and only those sent are read.
/// A first entry that does not fit with its blobs goes with those that fit. Returns the answer and how many of `ids`
/// it covers.
pub fn build(
    store: &dyn EntryStore,
    blobs: &dyn BlobStore,
    ids: &[EntryId],
    max: u64,
) -> szn_model::Result<(Fitted, usize)> {
    build_capped(store, blobs, ids, max, LIST_MAX)
}

/// [`build`] with at most `items` in each list.
fn build_capped(
    store: &dyn EntryStore,
    blobs: &dyn BlobStore,
    ids: &[EntryId],
    max: u64,
    items: usize,
) -> szn_model::Result<(Fitted, usize)> {
    let mut answer = Answer::new(max, items);
    let mut done = 0;
    for chunk in ids.chunks(ANSWER_CHUNK) {
        let part = answer.part(blobs, store.bundle(chunk)?);
        if answer.fits(&part) {
            answer.add(part);
            done += chunk.len();
            continue;
        }
        for id in chunk {
            let part = answer.part(blobs, store.bundle(std::slice::from_ref(id))?);
            if answer.fits(&part) {
                answer.add(part);
                done += 1;
            } else {
                if answer.entries.is_empty() {
                    answer.add_cut(part);
                    done += 1;
                }
                return Ok((answer.finish(blobs), done));
            }
        }
    }
    Ok((answer.finish(blobs), done))
}

/// Answers a `get` (SPEC §9): more than [`GET_BATCH`] IDs is a bad request; otherwise the held entries among `ids`
/// that fit in one response, built entry by entry.
pub fn get(store: &dyn EntryStore, blobs: &dyn BlobStore, ids: &[H32]) -> FeedResponse {
    if ids.len() > GET_BATCH {
        return FeedResponse::Refused(Refusal::BadRequest);
    }
    let mut seen = HashSet::new();
    let ids: Vec<EntryId> = ids.iter().map(|i| EntryId(i.0)).filter(|i| seen.insert(*i)).collect();
    match build(store, blobs, &ids, RESPONSE_MAX) {
        Ok((f, _)) => FeedResponse::Entries { entries: f.entries, key_entries: f.key_entries, blobs: f.blobs },
        Err(e) => {
            tracing::warn!("feed: bundle: {e}");
            FeedResponse::Refused(Refusal::Internal)
        }
    }
}

/// Answers a `Find` (SPEC §9): one page of at most [`FIND_PAGE`] entries that mention `keys`, built entry by entry
/// to the response size; the cursor follows the last entry sent.
pub fn find(
    store: &dyn EntryStore,
    blobs: &dyn BlobStore,
    keys: FindKeys,
    authors_first: Vec<PublicKey>,
    cursor: Option<Vec<u8>>,
) -> RecsResponse {
    let mut query = FindQuery { keys, authors_first, cursor, limit: FIND_PAGE };
    let answer = store.find(&query).and_then(|page| {
        let ids: Vec<EntryId> = page.bundle.entries.iter().map(|e| entry_id(&e.entry_bytes)).collect();
        let (fitted, done) = build(store, blobs, &ids, RESPONSE_MAX)?;
        let next = if done < ids.len() {
            query.limit = done as u32;
            store.find(&query)?.cursor
        } else {
            page.cursor
        };
        Ok((fitted, next))
    });
    match answer {
        Ok((f, next)) => RecsResponse::Found {
            entries: f.entries,
            key_entries: f.key_entries,
            blobs: f.blobs,
            cursor: next.map(Bytes),
        },
        Err(szn_model::Error::Encoding(_) | szn_model::Error::Invalid(_)) => RecsResponse::Refused(Refusal::BadRequest),
        Err(e) => {
            tracing::warn!("recs: find: {e}");
            RecsResponse::Refused(Refusal::Internal)
        }
    }
}

/// Why a sync stopped.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// The request failed (connection, timeout, decoding).
    #[error("request failed: {0}")]
    Request(String),
    /// The responder is busy.
    #[error("peer busy")]
    Busy,
    /// The responder refused.
    #[error("peer refused: {0:?}")]
    Refused(Refusal),
    /// The responder broke the protocol or sent entries that fail the signature or encoding checks: it is dropped
    /// for the session.
    #[error("peer dropped: {0}")]
    Dropped(String),
    /// A local store failed.
    #[error("store: {0}")]
    Store(String),
    /// The peer is connected only through a relay and hole punching did not open a direct connection: relays carry
    /// no requests (SPEC §8).
    #[error("blocked by NAT")]
    RelayOnly,
}

/// A sync that stopped on an error, with what it did before: the entries it stored stay stored.
#[derive(Debug, thiserror::Error)]
#[error("{error}")]
pub struct SyncFailed {
    /// Why it stopped.
    pub error: SyncError,
    /// What it did before.
    pub report: SyncReport,
}

impl From<SyncError> for SyncFailed {
    fn from(error: SyncError) -> Self {
        SyncFailed { error, report: SyncReport::default() }
    }
}

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Negentropy round trips.
    pub rounds: u32,
    /// Largest message sent.
    pub max_sent: usize,
    /// Largest message received.
    pub max_received: usize,
    /// IDs the responder has that this node lacks.
    pub need: usize,
    /// IDs this node has that the responder lacks.
    pub have: usize,
    /// Of `need`, those the node neither held nor had recorded as invalid when asked.
    pub wanted: usize,
    /// Entries inserted as new (stored or pending).
    pub stored: usize,
    /// Entries recorded as invalid.
    pub invalid: usize,
    /// Wanted entries the responder did not send.
    pub missing: usize,
    /// `get` requests sent.
    pub gets: u32,
    /// Blobs received.
    pub blobs: usize,
    /// Set when the session stopped at one of its limits: the next sync goes on from what was stored.
    pub cut: Option<Cut>,
}

impl SyncReport {
    /// Counts in an earlier attempt of the same sync, which failed: its round trips, requests and what it stored add
    /// up; what is left to fetch (`need`, `have`, `wanted`, `missing`, `cut`) is this attempt's.
    pub(crate) fn after(&mut self, earlier: &SyncReport) {
        self.rounds += earlier.rounds;
        self.max_sent = self.max_sent.max(earlier.max_sent);
        self.max_received = self.max_received.max(earlier.max_received);
        self.stored += earlier.stored;
        self.invalid += earlier.invalid;
        self.gets += earlier.gets;
        self.blobs += earlier.blobs;
    }
}

/// The limit an initiator's feed session stopped at (SPEC §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// [`SyncLimits::rounds`] reconcile rounds: the session fetched what it had learned.
    Rounds,
    /// [`SyncLimits::need`] entry IDs to fetch learned: the session stopped reconciling and fetched them.
    Need,
    /// [`SyncLimits::time`] passed.
    Time,
}

/// The limits of an initiator's feed session (SPEC §9).
#[derive(Clone, Copy, Debug)]
pub struct SyncLimits {
    /// Reconcile rounds.
    pub rounds: u32,
    /// Entry IDs to fetch learned before the session stops reconciling.
    pub need: usize,
    /// How long the session runs.
    pub time: Duration,
}

impl Default for SyncLimits {
    fn default() -> Self {
        SyncLimits { rounds: SYNC_ROUNDS_MAX, need: SYNC_NEED_MAX, time: SYNC_SESSION_MAX }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, SyncError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| SyncError::Store(e.to_string()))
}

/// Reconciles the entries of `authors` with a peer through `request` (one `/szn/feed/1` request each call) and
/// fetches the entries this node lacks.
pub async fn sync<F, Fut>(
    entries: Arc<dyn EntryStore>,
    blobs: Arc<dyn BlobStore>,
    authors: Vec<PublicKey>,
    session: u64,
    request: F,
) -> Result<SyncReport, SyncFailed>
where
    F: FnMut(FeedRequest) -> Fut,
    Fut: Future<Output = Result<FeedResponse, String>>,
{
    sync_typed(entries, blobs, authors, None, session, request).await
}

/// [`sync`], as a typed session when `types` is given: only the authors' entries of those types are reconciled and
/// fetched, and a responder that sends an entry of another type is dropped.
pub async fn sync_typed<F, Fut>(
    entries: Arc<dyn EntryStore>,
    blobs: Arc<dyn BlobStore>,
    authors: Vec<PublicKey>,
    types: Option<Vec<String>>,
    session: u64,
    request: F,
) -> Result<SyncReport, SyncFailed>
where
    F: FnMut(FeedRequest) -> Fut,
    Fut: Future<Output = Result<FeedResponse, String>>,
{
    sync_limited(entries, blobs, authors, types, session, SyncLimits::default(), request).await
}

/// [`sync_typed`] within `limits` (SPEC §9). The session stops reconciling after `limits.rounds` rounds or once it
/// has learned `limits.need` IDs to fetch, and fetches what it has learned; it stops with what it has stored once
/// `limits.time` has passed, and when a `Get` answer holds none of the entries asked for. [`SyncReport::cut`] says
/// which limit it stopped at. A session that stops on an error returns what it did before with the error.
pub async fn sync_limited<F, Fut>(
    entries: Arc<dyn EntryStore>,
    blobs: Arc<dyn BlobStore>,
    authors: Vec<PublicKey>,
    types: Option<Vec<String>>,
    session: u64,
    limits: SyncLimits,
    request: F,
) -> Result<SyncReport, SyncFailed>
where
    F: FnMut(FeedRequest) -> Fut,
    Fut: Future<Output = Result<FeedResponse, String>>,
{
    let mut report = SyncReport::default();
    match run_session(entries, blobs, authors, types, session, limits, request, &mut report).await {
        Ok(()) => Ok(report),
        Err(error) => Err(SyncFailed { error, report }),
    }
}

/// [`sync_limited`], counting what it does in `report` as it goes.
#[allow(clippy::too_many_arguments)]
async fn run_session<F, Fut>(
    entries: Arc<dyn EntryStore>,
    blobs: Arc<dyn BlobStore>,
    authors: Vec<PublicKey>,
    types: Option<Vec<String>>,
    session: u64,
    limits: SyncLimits,
    mut request: F,
    report: &mut SyncReport,
) -> Result<(), SyncError>
where
    F: FnMut(FeedRequest) -> Fut,
    Fut: Future<Output = Result<FeedResponse, String>>,
{
    let deadline = tokio::time::Instant::now() + limits.time;
    if authors.len() > AUTHORS_PER_SESSION {
        return Err(SyncError::Refused(Refusal::AuthorsLimit));
    }
    if types.as_deref().is_some_and(|t| !types_ok(t)) {
        return Err(SyncError::Refused(Refusal::BadRequest));
    }
    let store = entries.clone();
    let list = authors.clone();
    let typed = types.clone();
    let items = blocking(move || match typed {
        Some(t) => store.sync_items_typed(&list, &t),
        None => store.sync_items(&list),
    })
    .await?
    .map_err(|e| SyncError::Store(e.to_string()))?;
    let set = storage(&items).map_err(|e| SyncError::Store(e.to_string()))?;
    let mut neg = Negentropy::owned(set, FRAME_SIZE_LIMIT).map_err(|e| SyncError::Store(e.to_string()))?;
    let wire_authors: Vec<H32> = authors.iter().map(|a| Fixed(a.0)).collect();
    let mut msg = neg.initiate().map_err(|e| SyncError::Store(e.to_string()))?;
    let (mut have, mut need) = (Vec::new(), Vec::new());
    loop {
        if report.rounds >= limits.rounds {
            report.cut = Some(Cut::Rounds);
            break;
        }
        report.max_sent = report.max_sent.max(msg.len());
        let req = request(FeedRequest::Reconcile {
            session,
            authors: wire_authors.clone(),
            msg: Bytes(msg),
            types: types.clone(),
        });
        let Ok(resp) = tokio::time::timeout_at(deadline, req).await else {
            report.cut = Some(Cut::Time);
            return Ok(());
        };
        let resp = resp.map_err(SyncError::Request)?;
        report.rounds += 1;
        let reply = match resp {
            FeedResponse::Reconcile { session: s, msg } if s == session => msg.0,
            FeedResponse::Busy => return Err(SyncError::Busy),
            FeedResponse::Refused(r) => return Err(SyncError::Refused(r)),
            other => return Err(SyncError::Dropped(format!("unexpected response {other:?}"))),
        };
        report.max_received = report.max_received.max(reply.len());
        if reply.len() as u64 > FRAME_SIZE_LIMIT {
            return Err(SyncError::Dropped(format!("message of {} bytes over frame_size_limit", reply.len())));
        }
        let next = match neg.reconcile_with_ids(&reply, &mut have, &mut need) {
            Ok(next) => next,
            Err(e) => return Err(SyncError::Dropped(format!("bad Negentropy message: {e}"))),
        };
        // Only counted: a responder can make the initiator list its own set again at every round.
        report.have += have.len();
        have.clear();
        if need.len() >= limits.need {
            report.cut = Some(Cut::Need);
            break;
        }
        match next {
            Some(next) => msg = next,
            None => break,
        }
    }
    let mut seen = HashSet::with_capacity(need.len());
    let need: Vec<EntryId> = need.iter().map(|i| EntryId(**i)).filter(|i| seen.insert(*i)).collect();
    drop(seen);
    report.need = need.len();
    let store = entries.clone();
    let wanted: Vec<EntryId> = blocking(move || {
        need.into_iter().filter(|id| matches!(store.state(id), Ok(EntryState::Unknown))).collect::<Vec<_>>()
    })
    .await?;
    report.wanted = wanted.len();
    let mut pending: Vec<EntryId> = wanted;
    while !pending.is_empty() {
        let batch: Vec<EntryId> = pending.iter().take(GET_BATCH).copied().collect();
        let req = request(FeedRequest::Get { ids: batch.iter().map(|i| Fixed(i.0)).collect() });
        let Ok(resp) = tokio::time::timeout_at(deadline, req).await else {
            report.cut = Some(Cut::Time);
            break;
        };
        let resp = resp.map_err(SyncError::Request)?;
        report.gets += 1;
        let (got, key_entries, got_blobs) = match resp {
            FeedResponse::Entries { entries, key_entries, blobs } => (entries, key_entries, blobs),
            FeedResponse::Busy => return Err(SyncError::Busy),
            FeedResponse::Refused(r) => return Err(SyncError::Refused(r)),
            other => return Err(SyncError::Dropped(format!("unexpected response {other:?}"))),
        };
        let asked: HashSet<EntryId> = batch.iter().copied().collect();
        if let Some(t) = &types
            && let Some(why) = other_type(&got, &asked, t)
        {
            return Err(SyncError::Dropped(why));
        }
        let store = entries.clone();
        let blob_store = blobs.clone();
        let (outcome, received) = blocking(move || {
            let unwrap = |v: Vec<WireEntry>| v.into_iter().map(|e| e.0).collect();
            let got_blobs = got_blobs.into_iter().map(|b| b.0).collect();
            insert_answer(&*store, &*blob_store, &Asked::Ids(&asked), unwrap(got), unwrap(key_entries), got_blobs)
        })
        .await?
        .map_err(|e| SyncError::Store(e.to_string()))?;
        if outcome.unasked + outcome.unasked_blobs > 0 {
            tracing::debug!(
                "feed: {} entries and {} blobs not asked for left out of a Get answer",
                outcome.unasked,
                outcome.unasked_blobs
            );
        }
        report.blobs += outcome.blobs;
        report.stored += outcome.stored;
        report.invalid += outcome.invalid;
        if let Some(why) = outcome.rejected {
            return Err(SyncError::Dropped(why));
        }
        if received.is_empty() {
            // The responder sent none of what it said it holds: the next sync starts again from its set.
            report.missing += pending.len();
            break;
        }
        pending.retain(|id| !received.contains(id));
    }
    Ok(())
}

/// In a typed session: the first asked-for entry whose `type` is not one of `types` (or that does not decode), as a
/// reason to drop the responder.
fn other_type(got: &[WireEntry], asked: &HashSet<EntryId>, types: &[String]) -> Option<String> {
    got.iter().find_map(|e| {
        let id = EntryId(*blake3::hash(&e.0.entry_bytes).as_bytes());
        if !asked.contains(&id) {
            return None;
        }
        match szn_model::codec::decode_envelope(&e.0.entry_bytes) {
            Ok(env) if types.contains(&env.type_name) => None,
            Ok(env) => {
                Some(format!("entry {} of type {:?} in a session for other types", hex(&id.0[..8]), env.type_name))
            }
            Err(err) => Some(format!("entry {} rejected: {err}", hex(&id.0[..8]))),
        }
    })
}

/// What inserting one answer did.
#[derive(Debug, Default)]
pub struct Inserted {
    /// Entries inserted as new (stored or pending).
    pub stored: usize,
    /// Entries recorded as invalid.
    pub invalid: usize,
    /// Blobs stored.
    pub blobs: usize,
    /// Entries and key entries left out: not asked for, or not needed by those asked for.
    pub unasked: usize,
    /// Blobs left out: referenced by no entry stored, or over 1 MiB.
    pub unasked_blobs: usize,
    /// Why the answer was refused: an entry failed the signature or encoding checks (the peer is dropped).
    pub rejected: Option<String>,
}

/// Which entries of an answer were asked for.
pub enum Asked<'a> {
    /// A `Get`: these IDs.
    Ids(&'a HashSet<EntryId>),
    /// A `Find`: entries that mention one of these `pcm_id`s or `toc_id`s.
    Mentions(HashSet<[u8; 32]>),
}

impl Asked<'_> {
    /// The entries a `Find` for `keys` may return.
    pub fn find(keys: &FindKeys) -> Asked<'static> {
        Asked::Mentions(match keys {
            FindKeys::Tracks(p) => p.iter().map(|x| x.0).collect(),
            FindKeys::Tocs(t) => t.iter().map(|x| x.0).collect(),
        })
    }

    fn wants(&self, id: &EntryId, e: &SignedEntry) -> bool {
        match self {
            Asked::Ids(ids) => ids.contains(id),
            Asked::Mentions(keys) => decode_entry(&e.entry_bytes)
                .is_ok_and(|entry| szn_model::refs::mentions(&entry).iter().any(|m| keys.contains(m))),
        }
    }
}

/// Inserts what one answer (`Get` or `Find`) may carry, and nothing else (SPEC §9): the entries asked for; the
/// `device` and `revoke` entries of their authors, at most [`KEY_ENTRIES_PER_ANSWER`] per author, inserted first; and
/// the small blobs those reference, each stored once the entry that references it is (a keep list once its `revoke`
/// is held), never for an entry whose signer is unknown. Each entry goes in with the bytes of the small blobs the node
/// lacks that come with it ([`EntryStore::insert_with_blobs`]). Returns the IDs of the asked-for entries received.
/// Stops at the first entry that fails the signature or encoding checks.
pub fn insert_answer(
    store: &dyn EntryStore,
    blobs: &dyn BlobStore,
    asked: &Asked<'_>,
    got: Vec<SignedEntry>,
    key_entries: Vec<SignedEntry>,
    got_blobs: Vec<Vec<u8>>,
) -> szn_model::Result<(Inserted, HashSet<EntryId>)> {
    let mut out = Inserted::default();
    let mut received = HashSet::new();
    // The asked `device` and `revoke` entries go in before the rest, so that the entries they authorise are valid
    // when they arrive (and their blobs are stored), in whatever order the answer has them.
    let (mut asked_keys, mut entries) = (Vec::new(), Vec::new());
    let mut authors = HashSet::new();
    for e in got {
        let id = entry_id(&e.entry_bytes);
        if !asked.wants(&id, &e) {
            out.unasked += 1;
            continue;
        }
        if !received.insert(id) {
            continue;
        }
        let key = decode_envelope(&e.entry_bytes).is_ok_and(|env| {
            authors.insert(env.author);
            KEY_TYPES.contains(&env.type_name.as_str())
        });
        if key { asked_keys.push((id, e)) } else { entries.push((id, e)) }
    }
    let mut per_author: HashMap<PublicKey, usize> = HashMap::new();
    let mut keys = Vec::new();
    for e in key_entries {
        let needed = decode_envelope(&e.entry_bytes).ok().filter(|env| {
            KEY_TYPES.contains(&env.type_name.as_str())
                && authors.contains(&env.author)
                && *per_author.entry(env.author).or_default() < KEY_ENTRIES_PER_ANSWER
        });
        match needed {
            Some(env) => {
                *per_author.entry(env.author).or_default() += 1;
                keys.push((entry_id(&e.entry_bytes), e));
            }
            None => out.unasked += 1,
        }
    }
    let mut bytes: HashMap<BlobHash, Vec<u8>> = HashMap::new();
    for b in got_blobs {
        if b.len() as u64 <= SMALL_BLOB_MAX {
            bytes.insert(blob_hash(&b), b);
        } else {
            out.unasked_blobs += 1;
        }
    }
    keys.extend(asked_keys);
    for (list, key) in [(keys, true), (entries, false)] {
        for (id, e) in list {
            // The small blobs of the answer the entry references, and the bytes of those the node lacks: a store with
            // quotas counts them with the entry (SPEC §6).
            let carried: Vec<BlobHash> = if bytes.is_empty() {
                Vec::new()
            } else {
                let named = decode_entry(&e.entry_bytes).map(|entry| szn_model::refs::small_blobs(&entry));
                named.unwrap_or_default().into_iter().filter(|h| bytes.contains_key(h)).collect()
            };
            let mut new_bytes = 0u64;
            for h in &carried {
                if blobs.size(h)?.is_none() {
                    new_bytes += bytes[h].len() as u64;
                }
            }
            let outcome = store.insert_with_blobs(&e, new_bytes)?;
            let with_blobs = match &outcome {
                InsertOutcome::Stored => true,
                InsertOutcome::Pending(r) => *r != PendingReason::UnknownDevice,
                // A keep list the node lacks may come with a `revoke` it holds.
                InsertOutcome::Known => key && store.state(&id)? == EntryState::Held,
                _ => false,
            };
            match outcome {
                InsertOutcome::Stored | InsertOutcome::Pending(_) => out.stored += 1,
                InsertOutcome::Invalid(_) => out.invalid += 1,
                InsertOutcome::Rejected(r) => {
                    out.rejected = Some(format!("entry {} rejected: {r:?}", hex(&id.0[..8])));
                    return Ok((out, received));
                }
                _ => {}
            }
            if with_blobs {
                for h in carried {
                    if let Some(b) = bytes.remove(&h) {
                        blobs.put(&b)?;
                        out.blobs += 1;
                    }
                }
            }
        }
    }
    out.unasked_blobs += bytes.len();
    Ok((out, received))
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_model::mem::{EntryMeta, MemBlobStore, MemEntryStore};
    use szn_model::{Signature, SignedEntry};

    /// Stand-in entries: author (32) || ts (8, LE) || salt (4). A signature of all 0xFF fails the checks.
    pub(crate) fn meta(e: &SignedEntry) -> szn_model::Result<EntryMeta> {
        if e.entry_bytes.len() != 44 || e.sig.0 == [0xFF; 64] {
            return Err(szn_model::Error::Encoding("bad".into()));
        }
        Ok(EntryMeta {
            author: PublicKey(e.entry_bytes[..32].try_into().unwrap()),
            ts: u64::from_le_bytes(e.entry_bytes[32..40].try_into().unwrap()),
            key_entry: false,
            device_signed: false,
            mentions: vec![],
            small_blobs: vec![],
        })
    }

    pub(crate) fn entry(author: u8, n: u32) -> SignedEntry {
        let mut b = vec![author; 32];
        b.extend((1_796_126_400_000u64 + n as u64).to_le_bytes());
        b.extend(n.to_le_bytes());
        SignedEntry { entry_bytes: b, sig: Signature([1; 64]) }
    }

    fn store_with(entries: impl IntoIterator<Item = SignedEntry>) -> Arc<MemEntryStore> {
        let s = Arc::new(MemEntryStore::new(meta));
        for e in entries {
            s.insert(&e).unwrap();
        }
        s
    }

    /// Security review H7: a new session takes another's set only while the store is unchanged, so it answers from
    /// what the store holds now (a node that has just stored entries from a peer offers them at once).
    #[test]
    fn sets_are_shared_while_the_store_is_unchanged() {
        let store = store_with((0..10).map(|n| entry(1, n)));
        let sessions = FeedSessions::default();
        let peer = PeerId::random();
        let t0 = Instant::now();
        let authors = vec![Fixed([1; 32])];
        let mut c = Negentropy::owned(storage(&[]).unwrap(), FRAME_SIZE_LIMIT).unwrap();
        let init = c.initiate().unwrap();
        let ask = |s| {
            assert!(matches!(sessions.reconcile(&*store, peer, s, &authors, &init, t0), FeedResponse::Reconcile { .. }))
        };
        ask(0);
        ask(1);
        assert_eq!(sessions.held(), (2, set_bytes(10)), "one set for both");
        store.insert(&entry(1, 10)).unwrap();
        ask(2);
        assert_eq!(sessions.held(), (3, set_bytes(10) + set_bytes(11)), "a set of its own, with the new entry");
        ask(0);
        assert_eq!(sessions.held(), (3, set_bytes(10) + set_bytes(11)), "a session goes on with its set");
    }

    #[test]
    fn session_limits() {
        let store = store_with((0..10).map(|n| entry(1, n)));
        let sessions = FeedSessions::default();
        let peer = PeerId::random();
        let t0 = Instant::now();
        let authors = vec![Fixed([1; 32])];
        let mut c = Negentropy::owned(storage(&[]).unwrap(), FRAME_SIZE_LIMIT).unwrap();
        let init = c.initiate().unwrap();
        for s in 0..8 {
            assert!(matches!(
                sessions.reconcile(&*store, peer, s, &authors, &init, t0),
                FeedResponse::Reconcile { .. }
            ));
        }
        // A ninth session is refused; another peer is not affected; an existing session still answers.
        assert_eq!(
            sessions.reconcile(&*store, peer, 8, &authors, &init, t0),
            FeedResponse::Refused(Refusal::SessionLimit)
        );
        assert!(matches!(
            sessions.reconcile(&*store, PeerId::random(), 8, &authors, &init, t0),
            FeedResponse::Reconcile { .. }
        ));
        assert!(matches!(sessions.reconcile(&*store, peer, 3, &authors, &init, t0), FeedResponse::Reconcile { .. }));
        // Sessions end 60 s after their last message.
        let later = t0 + SESSION_TTL;
        assert_eq!(sessions.count(&peer, later), 0);
        assert!(matches!(sessions.reconcile(&*store, peer, 9, &authors, &init, later), FeedResponse::Reconcile { .. }));
        assert_eq!(sessions.count(&peer, later), 1);
        // Authors and frame limits.
        let many: Vec<H32> = (0..1001u32).map(|i| Fixed(*blake3::hash(&i.to_le_bytes()).as_bytes())).collect();
        assert_eq!(
            sessions.reconcile(&*store, peer, 9, &many, &init, later),
            FeedResponse::Refused(Refusal::AuthorsLimit)
        );
        assert!(matches!(
            sessions.reconcile(&*store, peer, 9, &many[..1000], &init, later),
            FeedResponse::Reconcile { .. }
        ));
        let big = vec![0x61; FRAME_SIZE_LIMIT as usize + 1];
        assert_eq!(
            sessions.reconcile(&*store, peer, 9, &authors, &big, later),
            FeedResponse::Refused(Refusal::FrameLimit)
        );
        // Garbage is refused, not a crash.
        assert_eq!(
            sessions.reconcile(&*store, peer, 9, &authors, &[0x01, 0x02], later),
            FeedResponse::Refused(Refusal::BadRequest)
        );
    }

    fn run_sync(
        a: &Arc<MemEntryStore>,
        b: &Arc<MemEntryStore>,
        authors: Vec<PublicKey>,
    ) -> Result<SyncReport, SyncFailed> {
        run_sync_typed(a, b, authors, None, false)
    }

    /// Syncs `a` from `b`, in a typed session when `types` is given; a responder that `ignores_types` answers with
    /// the full set (as one that does not know the field).
    fn run_sync_typed(
        a: &Arc<MemEntryStore>,
        b: &Arc<MemEntryStore>,
        authors: Vec<PublicKey>,
        types: Option<Vec<String>>,
        ignores_types: bool,
    ) -> Result<SyncReport, SyncFailed> {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let sessions = Arc::new(FeedSessions::default());
        let server: Arc<MemEntryStore> = b.clone();
        let blobs = Arc::new(MemBlobStore::new());
        let peer = PeerId::random();
        rt.block_on(sync_typed(a.clone(), blobs.clone(), authors, types, 42, move |req| {
            let sessions = sessions.clone();
            let server = server.clone();
            let blobs = Arc::new(MemBlobStore::new());
            async move {
                Ok(match req {
                    FeedRequest::Reconcile { session, authors, msg, types } => sessions.reconcile_typed(
                        &*server,
                        peer,
                        session,
                        &authors,
                        if ignores_types { None } else { types.as_deref() },
                        &msg.0,
                        Instant::now(),
                    ),
                    FeedRequest::Get { ids } => get(&*server, &*blobs, &ids),
                })
            }
        }))
    }

    /// Typed sessions (SPEC §9): only the entries of the types asked for are reconciled and fetched, a second
    /// session has nothing to do, a full session then brings the rest, and a responder that answers with other
    /// types is dropped before anything of it is stored.
    #[test]
    fn typed_sessions() {
        use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
        use szn_model::mem::entry_meta;
        use szn_model::validity::CONTROL_TYPES;
        use szn_model::{EntryBody, Profile, Retract, Trust};

        let author = TestIdentity::new(10);
        let other = TestIdentity::new(11);
        let rel = author
            .sign(T0 + 1, EntryBody::Release(Box::new(test_release("Typed", &[szn_model::PcmId([1; 32])], None, &[]))));
        let control = [
            author.device_entry(T0),
            author.sign(T0 + 2, EntryBody::Profile(Profile { name: "a".into(), about: None, avatar: None })),
            author.sign(T0 + 3, EntryBody::Trust(Trust { key: other.key(), note: None })),
            author.sign(T0 + 4, EntryBody::Retract(Retract { entry: id_of(&rel) })),
        ];
        let b = Arc::new(MemEntryStore::new(entry_meta));
        for e in control.iter().chain([&rel]) {
            b.insert(e).unwrap();
        }
        let types: Vec<String> = CONTROL_TYPES.iter().map(|t| t.to_string()).collect();
        let authors = vec![author.key()];

        let a = Arc::new(MemEntryStore::new(entry_meta));
        let r = run_sync_typed(&a, &b, authors.clone(), Some(types.clone()), false).unwrap();
        assert_eq!((r.wanted, r.stored), (4, 4), "{r:?}");
        for e in &control {
            assert_eq!(a.state(&id_of(e)).unwrap(), EntryState::Held);
        }
        assert_eq!(a.state(&id_of(&rel)).unwrap(), EntryState::Unknown, "the release ID is not even learned");
        let again = run_sync_typed(&a, &b, authors.clone(), Some(types.clone()), false).unwrap();
        assert_eq!((again.need, again.wanted, again.gets), (0, 0, 0), "{again:?}");
        // A full session brings the release.
        let full = run_sync(&a, &b, authors.clone()).unwrap();
        assert_eq!((full.wanted, full.stored), (1, 1));
        assert_eq!(a.state(&id_of(&rel)).unwrap(), EntryState::Held);

        // A responder that ignores the types: the release comes in the answer, the responder is dropped and the
        // release is not stored.
        let a = Arc::new(MemEntryStore::new(entry_meta));
        let err = run_sync_typed(&a, &b, authors.clone(), Some(types.clone()), true).unwrap_err();
        assert!(matches!(err.error, SyncError::Dropped(_)), "{err}");
        assert_eq!(a.state(&id_of(&rel)).unwrap(), EntryState::Unknown);

        // Limits: 16 types of at most 64 bytes.
        assert!(types_ok(&types) && types_ok(&vec!["x".repeat(64); 16]));
        assert!(!types_ok(&vec!["x".into(); 17]) && !types_ok(&["x".repeat(65)]));
        let err = run_sync_typed(&a, &b, authors.clone(), Some(vec!["x".into(); 17]), false).unwrap_err();
        assert!(matches!(err.error, SyncError::Refused(Refusal::BadRequest)), "{err}");
        let sessions = FeedSessions::default();
        let mut c = Negentropy::owned(storage(&[]).unwrap(), FRAME_SIZE_LIMIT).unwrap();
        let init = c.initiate().unwrap();
        let keys = vec![Fixed(author.key().0)];
        assert_eq!(
            sessions.reconcile_typed(
                &*b,
                PeerId::random(),
                1,
                &keys,
                Some(&["x".repeat(65)][..]),
                &init,
                Instant::now()
            ),
            FeedResponse::Refused(Refusal::BadRequest)
        );
        // The types are part of what a session is.
        assert_ne!(session_digest(&keys, None), session_digest(&keys, Some(types.as_slice())));
        assert_ne!(session_digest(&keys, Some(&types[..1])), session_digest(&keys, Some(&types[..2])));
        let (ab, a_b) = (["ab".to_string()], ["a".to_string(), "b".to_string()]);
        assert_ne!(session_digest(&keys, Some(&ab[..])), session_digest(&keys, Some(&a_b[..])));
    }

    #[test]
    fn sync_both_ways() {
        // 12,000 entries over three authors; each side lacks a different part.
        let all: Vec<SignedEntry> = (0..12_000).map(|n| entry((n % 3) as u8 + 1, n)).collect();
        let a = store_with(
            all.iter().filter(|e| u32::from_le_bytes(e.entry_bytes[40..44].try_into().unwrap()) % 5 != 0).cloned(),
        );
        let b = store_with(
            all.iter().filter(|e| u32::from_le_bytes(e.entry_bytes[40..44].try_into().unwrap()) % 7 != 0).cloned(),
        );
        let authors: Vec<PublicKey> = (1..=3).map(|i| PublicKey([i; 32])).collect();
        let r1 = run_sync(&a, &b, authors.clone()).unwrap();
        let r2 = run_sync(&b, &a, authors.clone()).unwrap();
        // Both end with everything but the multiples of 35, which neither had.
        assert_eq!((a.len(), b.len()), (11_657, 11_657));
        assert!(r1.rounds > 1 && r1.max_sent as u64 <= FRAME_SIZE_LIMIT && r1.max_received as u64 <= FRAME_SIZE_LIMIT);
        assert_eq!((r1.wanted, r1.stored, r2.stored), (2_057, 2_057, 1_372));
        // A third sync has nothing to do.
        let r3 = run_sync(&a, &b, authors).unwrap();
        assert_eq!((r3.need, r3.have, r3.stored), (0, 0, 0));
    }

    #[test]
    fn invalid_and_rejected() {
        let a = store_with([]);
        let mut bad = entry(1, 5);
        bad.sig = Signature([0xFF; 64]);
        // The responder holds a bad entry (its own store would never accept it, so insert around the check).
        let b = Arc::new(MemEntryStore::new(|e| {
            let mut e = e.clone();
            e.sig = Signature([1; 64]);
            meta(&e)
        }));
        for n in 0..5 {
            b.insert(&entry(1, n)).unwrap();
        }
        b.insert(&bad).unwrap();
        // An ID recorded as invalid is not fetched.
        let invalid_id = EntryId(*blake3::hash(&entry(1, 0).entry_bytes).as_bytes());
        a.mark_invalid(invalid_id);
        let err = run_sync(&a, &b, vec![PublicKey([1; 32])]).unwrap_err();
        assert!(matches!(err.error, SyncError::Dropped(_)), "{err}");
        assert_eq!(a.state(&invalid_id).unwrap(), EntryState::Invalid);
        assert!(a.len() <= 4);
    }

    /// Security review M9: an answer stops before a list would pass its cap, as it stops at its size, so that it
    /// always decodes; the entries left out are asked for again.
    #[test]
    fn answers_stop_at_the_list_cap() {
        use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
        use szn_model::mem::entry_meta;
        use szn_model::{EntryBody, FileRole, PcmId};

        // Three releases of three authors, each with its device entry and two logs.
        let store = MemEntryStore::new(entry_meta);
        let blobs = MemBlobStore::new();
        let mut ids = Vec::new();
        for i in 0..3u8 {
            let x = TestIdentity::new(40 + i);
            store.insert(&x.device_entry(T0)).unwrap();
            let logs: Vec<_> = (0..2u8)
                .map(|k| {
                    let log = vec![i * 2 + k; 100];
                    (FileRole::Log, blobs.put(&log).unwrap(), log.len() as u64)
                })
                .collect();
            let rel = test_release("Capped", &[PcmId([i; 32])], None, &logs);
            let e = x.sign(T0 + 1, EntryBody::Release(Box::new(rel)));
            store.insert(&e).unwrap();
            ids.push(id_of(&e));
        }
        let counts = |items: usize| {
            let (f, done) = build_capped(&store, &blobs, &ids, RESPONSE_MAX, items).unwrap();
            (done, f.entries.len(), f.key_entries.len(), f.blobs.len())
        };
        assert_eq!(counts(LIST_MAX), (3, 3, 3, 6));
        assert_eq!(counts(5), (2, 2, 2, 4), "a third release would make 6 blobs");
        assert_eq!(counts(3), (1, 1, 1, 2));
        // A first entry over the cap goes with what fits.
        assert_eq!(counts(1), (1, 1, 1, 1));
        let (f, _) = build(&store, &blobs, &ids, RESPONSE_MAX).unwrap();
        assert_eq!((f.entries.len(), f.key_entries.len(), f.blobs.len()), (3, 3, 6));
    }
}
