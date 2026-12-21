//! What the node served to whom: per peer and version, the track and blob pieces sent, for the uploads list and the
//! bytes of a download served to others.
//!
//! A peer's `Have` names the version and the tracks and blobs it fetches; the log keeps those this node holds (at
//! most [`ASKED_IDS_MAX`], all peers together), and the pieces the peer then fetches count towards that version
//! (towards none when no `Have` kept named them). A peer's counts of a version start again from zero when it fetched
//! nothing of it for [`UPLOAD_GAP`]; peers idle for [`FORGET`] are forgotten; the bytes sent of each track and blob
//! are kept while the node runs.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use libp2p::PeerId;
use szn_model::VersionId;

use crate::meter::Meter;

/// How long a peer that neither asks nor fetches is remembered.
pub const FORGET: Duration = Duration::from_secs(600);

/// A peer that fetched nothing of a version for this long starts a new upload of it (counts from zero).
pub const UPLOAD_GAP: Duration = Duration::from_secs(30);

/// `Have` requests remembered per peer.
const ASKS_PER_PEER: usize = 8;

/// Tracks and blobs named by the `Have` requests remembered, all peers together; past it the oldest requests are
/// forgotten (the pieces of what they named then count towards no version) until a quarter of it is free.
const ASKED_IDS_MAX: usize = 100_000;

/// One peer fetching one version (or pieces no `Have` named, `version` `None`).
#[derive(Clone, Debug)]
pub struct Upload {
    /// The peer.
    pub peer: PeerId,
    /// The version its `Have` named.
    pub version: Option<VersionId>,
    /// The tracks its last `Have` of the version named that this node holds (`pcm_id`s, sorted).
    pub tracks: Vec<[u8; 32]>,
    /// The blobs its last `Have` of the version named that this node holds (sorted).
    pub blobs: Vec<[u8; 32]>,
    /// Tracks and blobs it fetched pieces of.
    pub fetched: Vec<[u8; 32]>,
    /// Pieces sent.
    pub pieces: u64,
    /// Bytes sent (piece payloads: FLAC streams of track pieces, blob bytes).
    pub bytes: u64,
    /// Bytes per second over the last seconds.
    pub rate: u64,
    /// When the first piece was sent.
    pub first: Instant,
    /// When the last piece was sent.
    pub last: Instant,
}

struct Ask {
    version: Option<VersionId>,
    /// Sorted.
    tracks: Vec<[u8; 32]>,
    /// Sorted.
    blobs: Vec<[u8; 32]>,
    at: Instant,
}

impl Ask {
    fn names(&self, id: &[u8; 32]) -> bool {
        self.tracks.binary_search(id).is_ok() || self.blobs.binary_search(id).is_ok()
    }

    fn ids(&self) -> usize {
        self.tracks.len() + self.blobs.len()
    }
}

struct Sent {
    pieces: u64,
    meter: Meter,
    first: Instant,
    fetched: HashSet<[u8; 32]>,
}

#[derive(Default)]
struct PeerLog {
    asks: Vec<Ask>,
    sent: HashMap<Option<VersionId>, Sent>,
}

impl PeerLog {
    fn last_seen(&self) -> Option<Instant> {
        let asked = self.asks.iter().map(|a| a.at).max();
        let sent = self.sent.values().filter_map(|s| s.meter.last()).max();
        asked.max(sent)
    }
}

#[derive(Default)]
struct Inner {
    peers: HashMap<PeerId, PeerLog>,
    totals: HashMap<[u8; 32], u64>,
    all: Meter,
    pruned: Option<Instant>,
    /// Tracks and blobs named by the asks of `peers`.
    asked_ids: usize,
}

/// See the module documentation.
#[derive(Default)]
pub struct ServeLog {
    inner: Mutex<Inner>,
}

impl ServeLog {
    /// `peer` asked `Have` about these tracks and blobs of `version`: those this node holds, the only ones it can
    /// fetch pieces of here. An ask that names none is not kept.
    pub fn asked(&self, peer: PeerId, version: Option<VersionId>, mut tracks: Vec<[u8; 32]>, mut blobs: Vec<[u8; 32]>) {
        for l in [&mut tracks, &mut blobs] {
            l.sort_unstable();
            l.dedup();
        }
        let now = Instant::now();
        let mut guard = self.inner.lock().unwrap();
        let i = &mut *guard;
        if let Some(log) = i.peers.get_mut(&peer) {
            i.asked_ids -= Self::forget_ask(log, version);
        }
        if !tracks.is_empty() || !blobs.is_empty() {
            let ask = Ask { version, tracks, blobs, at: now };
            i.asked_ids += ask.ids();
            let log = i.peers.entry(peer).or_default();
            log.asks.insert(0, ask);
            if log.asks.len() > ASKS_PER_PEER {
                i.asked_ids -= log.asks.drain(ASKS_PER_PEER..).map(|a| a.ids()).sum::<usize>();
            }
            if i.asked_ids > ASKED_IDS_MAX {
                Self::forget_oldest(i);
            }
        }
        Self::prune(i, now);
    }

    /// Forgets `log`'s ask of `version`; returns the IDs it named.
    fn forget_ask(log: &mut PeerLog, version: Option<VersionId>) -> usize {
        let gone = log.asks.iter().filter(|a| a.version == version).map(Ask::ids).sum();
        log.asks.retain(|a| a.version != version);
        gone
    }

    /// Forgets the oldest asks, all peers together, until they name at most three quarters of [`ASKED_IDS_MAX`].
    fn forget_oldest(i: &mut Inner) {
        let mut asks: Vec<(Instant, PeerId, Option<VersionId>)> =
            i.peers.iter().flat_map(|(p, l)| l.asks.iter().map(move |a| (a.at, *p, a.version))).collect();
        asks.sort_unstable_by_key(|a| a.0);
        for (_, peer, version) in asks {
            if i.asked_ids <= ASKED_IDS_MAX / 4 * 3 {
                break;
            }
            if let Some(log) = i.peers.get_mut(&peer) {
                i.asked_ids -= Self::forget_ask(log, version);
            }
        }
    }

    /// A piece of track or blob `id`, `bytes` long, was sent to `peer`.
    pub fn sent(&self, peer: PeerId, id: [u8; 32], bytes: u64) {
        self.sent_at(peer, id, bytes, Instant::now());
    }

    fn sent_at(&self, peer: PeerId, id: [u8; 32], bytes: u64, now: Instant) {
        let mut i = self.inner.lock().unwrap();
        *i.totals.entry(id).or_default() += bytes;
        i.all.add(now, bytes);
        let log = i.peers.entry(peer).or_default();
        let version = log.asks.iter().find(|a| a.names(&id)).and_then(|a| a.version);
        let new = || Sent { pieces: 0, meter: Meter::default(), first: now, fetched: HashSet::new() };
        let s = log.sent.entry(version).or_insert_with(new);
        if s.meter.last().is_some_and(|t| now.saturating_duration_since(t) >= UPLOAD_GAP) {
            *s = new();
        }
        s.pieces += 1;
        s.meter.add(now, bytes);
        s.fetched.insert(id);
        Self::prune(&mut i, now);
    }

    fn prune(i: &mut Inner, now: Instant) {
        if i.pruned.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(60)) {
            return;
        }
        i.pruned = Some(now);
        i.peers.retain(|_, l| l.last_seen().is_some_and(|t| now.saturating_duration_since(t) < FORGET));
        i.asked_ids = i.peers.values().flat_map(|l| &l.asks).map(Ask::ids).sum();
    }

    /// Peers sent a piece within `within`, per version.
    pub fn uploads(&self, within: Duration) -> Vec<Upload> {
        let now = Instant::now();
        let i = self.inner.lock().unwrap();
        let mut out = Vec::new();
        for (peer, log) in &i.peers {
            for (version, s) in &log.sent {
                let Some(last) = s.meter.last() else { continue };
                if now.saturating_duration_since(last) > within {
                    continue;
                }
                let ask = log.asks.iter().find(|a| a.version == *version && version.is_some());
                let mut fetched: Vec<[u8; 32]> = s.fetched.iter().copied().collect();
                fetched.sort_unstable();
                out.push(Upload {
                    peer: *peer,
                    version: *version,
                    tracks: ask.map(|a| a.tracks.clone()).unwrap_or_default(),
                    blobs: ask.map(|a| a.blobs.clone()).unwrap_or_default(),
                    fetched,
                    pieces: s.pieces,
                    bytes: s.meter.total(),
                    rate: s.meter.rate(now),
                    first: s.first,
                    last,
                });
            }
        }
        out
    }

    /// Bytes sent of these tracks and blobs since the node started.
    pub fn sent_of(&self, ids: &[[u8; 32]]) -> u64 {
        let i = self.inner.lock().unwrap();
        ids.iter().filter_map(|id| i.totals.get(id)).sum()
    }

    /// Bytes per second sent, all peers.
    pub fn rate(&self) -> u64 {
        self.inner.lock().unwrap().all.rate(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_count_towards_the_version_asked() {
        let log = ServeLog::default();
        let (a, b) = (PeerId::random(), PeerId::random());
        let v = VersionId([7; 32]);
        log.asked(a, Some(v), vec![[1; 32], [2; 32]], vec![[3; 32]]);
        log.sent(a, [1; 32], 100);
        log.sent(a, [3; 32], 50);
        log.sent(a, [9; 32], 10);
        log.sent(b, [1; 32], 5);
        let mut ups = log.uploads(Duration::from_secs(30));
        ups.sort_by_key(|u| (u.peer != a, u.version.is_none()));
        assert_eq!(ups.len(), 3);
        assert_eq!((ups[0].version, ups[0].pieces, ups[0].bytes), (Some(v), 2, 150));
        assert_eq!(ups[0].tracks.len(), 2);
        assert_eq!(ups[0].fetched, vec![[1; 32], [3; 32]]);
        assert_eq!((ups[1].version, ups[1].bytes), (None, 10));
        assert_eq!((ups[2].peer, ups[2].bytes), (b, 5));
        assert_eq!(log.sent_of(&[[1; 32]]), 105);
        assert!(log.rate() > 0);
    }

    /// NET-13: the asked IDs the log keeps are bounded, all peers together; past the bound the oldest asks go first,
    /// and the pieces of what they named then count towards no version.
    #[test]
    fn asked_ids_are_bounded() {
        let log = ServeLog::default();
        let v = VersionId([7; 32]);
        let id = |n: usize, kind: u8, i: u32| {
            let mut id = [kind; 32];
            id[..4].copy_from_slice(&i.to_le_bytes());
            id[4] = n as u8;
            id
        };
        // 30 peers, each asking about 5,000 tracks and 5,000 blobs.
        let peers: Vec<PeerId> = (0..30).map(|_| PeerId::random()).collect();
        for (n, p) in peers.iter().enumerate() {
            let tracks = (0..5_000).map(|i| id(n, 1, i)).collect();
            log.asked(*p, Some(v), tracks, (0..5_000).map(|i| id(n, 2, i)).collect());
        }
        let (kept, counted) = {
            let i = log.inner.lock().unwrap();
            (i.peers.values().flat_map(|l| &l.asks).map(Ask::ids).sum::<usize>(), i.asked_ids)
        };
        assert!(kept <= ASKED_IDS_MAX, "asked IDs kept: {kept}");
        assert_eq!(kept, counted);
        log.sent(peers[0], id(0, 1, 7), 10);
        log.sent(peers[29], id(29, 2, 4_999), 10);
        let ups = log.uploads(Duration::from_secs(60));
        let of = |p: PeerId| ups.iter().find(|u| u.peer == p).map(|u| u.version);
        assert_eq!((of(peers[0]), of(peers[29])), (Some(None), Some(Some(v))), "oldest ask gone, newest kept");
        // An ask that names nothing held is not kept, and replaces the peer's earlier ask of the version.
        log.asked(peers[29], Some(v), Vec::new(), Vec::new());
        let i = log.inner.lock().unwrap();
        assert!(i.peers[&peers[29]].asks.is_empty());
        assert_eq!(i.asked_ids, kept - 10_000);
    }

    #[test]
    fn an_upload_starts_again_after_a_gap() {
        let log = ServeLog::default();
        let a = PeerId::random();
        let v = VersionId([7; 32]);
        log.asked(a, Some(v), vec![[1; 32]], Vec::new());
        let t = Instant::now();
        log.sent_at(a, [1; 32], 100, t);
        log.sent_at(a, [1; 32], 100, t + UPLOAD_GAP / 2);
        let ups = log.uploads(Duration::from_secs(3600));
        assert_eq!((ups[0].pieces, ups[0].bytes, ups[0].first), (2, 200, t));
        let later = t + UPLOAD_GAP / 2 + UPLOAD_GAP;
        log.sent_at(a, [1; 32], 7, later);
        let ups = log.uploads(Duration::from_secs(3600));
        assert_eq!((ups[0].pieces, ups[0].bytes, ups[0].first), (1, 7, later));
        assert_eq!(log.sent_of(&[[1; 32]]), 207, "the node's totals stay");
    }
}
