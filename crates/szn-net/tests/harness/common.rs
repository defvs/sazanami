//! The local multi-node harness: nodes on 127.0.0.1 or ::1 over QUIC or TCP, in-memory stores, a fake piece source
//! and decoder (a "FLAC" stream here is `FAKE` followed by the raw frames of `S`), and helpers.
//!
//! Node data dirs live under `/home/dev/.cache/sazanami/a4/` and are deleted when the test ends.

use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use szn_model::mem::{EntryMeta, MemAnnounceSource, MemBlobStore, MemEntryStore};
use szn_model::{
    BlobHash, BlobStore, ContentId, EntryBundle, EntryId, EntryState, EntryStore, FindPage, FindQuery, InsertOutcome,
    OutboardSlice, OutboardStore, PcmFormat, PcmId, PieceAudio, PieceBitmap, PieceDecoder, PieceSource, PublicKey,
    Signature, SignedEntry, SyncItem, TrackHolding, TrackShape, VersionId,
};
use szn_net::{BlobSpec, DownloadSpec, Node, NodeConfig, Stores, TrackSpec, outboard, pieces};

/// Where node data dirs go on the dev machine (local disk).
const DEV_BASE: &str = "/home/dev/.cache/sazanami/a4";

/// Where node data dirs go: `SZN_TEST_DIR`, else `DEV_BASE` where its parent exists, else the system's temp folder
/// (CI runners; macOS has no `/home/dev`).
fn base() -> PathBuf {
    if let Some(d) = std::env::var_os("SZN_TEST_DIR").filter(|d| !d.is_empty()) {
        return d.into();
    }
    let dev = Path::new(DEV_BASE);
    if dev.parent().is_some_and(|p| p.is_dir()) {
        return dev.to_path_buf();
    }
    std::env::temp_dir().join("szn-harness")
}

/// A transport and IP version: every scenario runs over all four.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    Quic4,
    Tcp4,
    Quic6,
    Tcp6,
}

impl Net {
    pub fn listen(self) -> Multiaddr {
        match self {
            Net::Quic4 => "/ip4/127.0.0.1/udp/0/quic-v1",
            Net::Tcp4 => "/ip4/127.0.0.1/tcp/0",
            Net::Quic6 => "/ip6/::1/udp/0/quic-v1",
            Net::Tcp6 => "/ip6/::1/tcp/0",
        }
        .parse()
        .unwrap()
    }

    pub fn ip(self) -> IpAddr {
        match self {
            Net::Quic4 | Net::Tcp4 => "127.0.0.1".parse().unwrap(),
            Net::Quic6 | Net::Tcp6 => "::1".parse().unwrap(),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Net::Quic4 => "quic4",
            Net::Tcp4 => "tcp4",
            Net::Quic6 => "quic6",
            Net::Tcp6 => "tcp6",
        }
    }

    pub fn from_name(s: &str) -> Self {
        match s {
            "quic4" => Net::Quic4,
            "tcp4" => Net::Tcp4,
            "quic6" => Net::Quic6,
            _ => Net::Tcp6,
        }
    }
}

/// Runs a scenario over QUIC and TCP, IPv4 and IPv6: one test each.
#[macro_export]
macro_rules! over_all_nets {
    ($name:ident, $scenario:ident) => {
        mod $name {
            use $crate::common::Net;
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn quic_ip4() {
                super::$scenario(Net::Quic4).await
            }
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn tcp_ip4() {
                super::$scenario(Net::Tcp4).await
            }
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn quic_ip6() {
                super::$scenario(Net::Quic6).await
            }
            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn tcp_ip6() {
                super::$scenario(Net::Tcp6).await
            }
        }
    };
}

/// Logs to stderr when `SZN_LOG` is set (an `EnvFilter`, e.g. `szn_net=debug`).
pub fn init_log() {
    if let Ok(f) = std::env::var("SZN_LOG") {
        let _ = tracing_subscriber::fmt().with_env_filter(f).with_writer(std::io::stderr).try_init();
    }
}

pub fn tempdir(name: &str) -> tempfile::TempDir {
    let base = base();
    std::fs::create_dir_all(&base).unwrap();
    tempfile::Builder::new().prefix(&format!("{name}-")).tempdir_in(base).unwrap()
}

/// Polls `f` every 20 ms until it returns true; panics after `timeout`.
pub async fn until<F, Fut>(what: &str, timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let t0 = Instant::now();
    while !f().await {
        assert!(t0.elapsed() < timeout, "timed out after {timeout:?} waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Entries

/// Stand-in entries: author (32) || ts (8, LE) || flags (1: 1 for a key entry) || salt (8) || mentioned IDs (32
/// each). A signature starting with 0xFF fails the checks.
pub fn standin(author: [u8; 32], ts: u64, key: bool, salt: u64, mentions: &[[u8; 32]]) -> SignedEntry {
    let mut b = author.to_vec();
    b.extend(ts.to_le_bytes());
    b.push(key as u8);
    b.extend(salt.to_le_bytes());
    mentions.iter().for_each(|m| b.extend(m));
    SignedEntry { entry_bytes: b, sig: Signature([1; 64]) }
}

pub fn standin_meta(e: &SignedEntry) -> szn_model::Result<EntryMeta> {
    let b = &e.entry_bytes;
    if b.len() < 49 || !(b.len() - 49).is_multiple_of(32) || e.sig.0[0] == 0xFF {
        return Err(szn_model::Error::Encoding("not a stand-in entry".into()));
    }
    Ok(EntryMeta {
        author: PublicKey(b[..32].try_into().unwrap()),
        ts: u64::from_le_bytes(b[32..40].try_into().unwrap()),
        key_entry: b[40] == 1,
        device_signed: b[40] == 0,
        mentions: b[49..].chunks(32).map(|c| c.try_into().unwrap()).collect(),
        small_blobs: vec![],
    })
}

/// What the store needs of a real entry (the `entries.json` vectors): author, ts, type, signer, every 32-byte byte
/// string of the body as a mention, and the small files (`log`, `cue`, `playlist`, `tags`, `thumb`) as blobs.
pub fn vector_meta(e: &SignedEntry) -> szn_model::Result<EntryMeta> {
    use ciborium::Value;
    let v: Value =
        ciborium::de::from_reader(e.entry_bytes.as_slice()).map_err(|e| szn_model::Error::Encoding(e.to_string()))?;
    let map = v.as_map().ok_or_else(|| szn_model::Error::Encoding("not a map".into()))?;
    let get = |k: &str| map.iter().find(|(key, _)| key.as_text() == Some(k)).map(|(_, v)| v);
    let author: [u8; 32] = get("author")
        .and_then(|v| v.as_bytes())
        .and_then(|b| b.as_slice().try_into().ok())
        .ok_or_else(|| szn_model::Error::Encoding("author".into()))?;
    let ts = get("ts").and_then(|v| v.as_integer()).and_then(|i| u64::try_from(i).ok()).unwrap_or(0);
    let ty = get("type").and_then(|v| v.as_text()).unwrap_or("");
    let signer = get("signer").and_then(|v| v.as_bytes()).cloned();
    let mut mentions = Vec::new();
    let mut small_blobs = Vec::new();
    fn walk(v: &Value, mentions: &mut Vec<[u8; 32]>, blobs: &mut Vec<BlobHash>) {
        match v {
            Value::Bytes(b) if b.len() == 32 => mentions.push(b.as_slice().try_into().unwrap()),
            Value::Array(a) => a.iter().for_each(|x| walk(x, mentions, blobs)),
            Value::Map(m) => {
                let role = m.iter().find(|(k, _)| k.as_text() == Some("role")).and_then(|(_, v)| v.as_text());
                let blob = m.iter().find(|(k, _)| k.as_text() == Some("blob")).and_then(|(_, v)| v.as_bytes());
                if let (Some(r), Some(b)) = (role, blob)
                    && ["log", "cue", "playlist", "tags", "thumb"].contains(&r)
                    && b.len() == 32
                {
                    blobs.push(BlobHash(b.as_slice().try_into().unwrap()));
                }
                m.iter().for_each(|(_, x)| walk(x, mentions, blobs));
            }
            _ => {}
        }
    }
    if let Some(body) = get("body") {
        walk(body, &mut mentions, &mut small_blobs);
    }
    Ok(EntryMeta {
        author: PublicKey(author),
        ts,
        key_entry: ty == "device" || ty == "revoke",
        device_signed: signer.is_some_and(|s| s.as_slice() != author.as_slice()),
        mentions,
        small_blobs,
    })
}

pub fn entry_id(e: &SignedEntry) -> EntryId {
    EntryId(*blake3::hash(&e.entry_bytes).as_bytes())
}

/// An entry store whose `find` can be slowed down.
pub struct SlowEntries {
    pub inner: MemEntryStore,
    pub delay_ms: AtomicU64,
}

impl SlowEntries {
    fn pause(&self) {
        let d = self.delay_ms.load(Ordering::Relaxed);
        if d > 0 {
            std::thread::sleep(Duration::from_millis(d));
        }
    }
}

impl EntryStore for SlowEntries {
    fn state(&self, id: &EntryId) -> szn_model::Result<EntryState> {
        self.inner.state(id)
    }
    fn get(&self, id: &EntryId) -> szn_model::Result<Option<SignedEntry>> {
        self.inner.get(id)
    }
    fn insert(&self, entry: &SignedEntry) -> szn_model::Result<InsertOutcome> {
        self.inner.insert(entry)
    }
    fn sync_items(&self, authors: &[PublicKey]) -> szn_model::Result<Vec<SyncItem>> {
        self.inner.sync_items(authors)
    }
    fn bundle(&self, ids: &[EntryId]) -> szn_model::Result<EntryBundle> {
        self.inner.bundle(ids)
    }
    fn find(&self, query: &FindQuery) -> szn_model::Result<FindPage> {
        self.pause();
        self.inner.find(query)
    }
    fn generation(&self) -> Option<u64> {
        self.inner.generation()
    }
}

/// A blob store whose `get` can be slowed down.
#[derive(Default)]
pub struct SlowBlobs {
    pub inner: MemBlobStore,
    pub delay_ms: AtomicU64,
}

impl BlobStore for SlowBlobs {
    fn size(&self, hash: &BlobHash) -> szn_model::Result<Option<u64>> {
        self.inner.size(hash)
    }
    fn get(&self, hash: &BlobHash) -> szn_model::Result<Option<Vec<u8>>> {
        let d = self.delay_ms.load(Ordering::Relaxed);
        if d > 0 {
            std::thread::sleep(Duration::from_millis(d));
        }
        self.inner.get(hash)
    }
    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> szn_model::Result<Option<Vec<u8>>> {
        self.inner.read(hash, offset, len)
    }
    fn put(&self, data: &[u8]) -> szn_model::Result<BlobHash> {
        self.inner.put(data)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Audio

/// A track: `S`, its outboard and shape.
#[derive(Clone)]
pub struct Track {
    pub shape: TrackShape,
    pub s: Arc<Vec<u8>>,
    pub ob: Arc<Vec<u8>>,
}

pub fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

pub fn make_track(seed: u64, frames: u64) -> Track {
    let format = PcmFormat::CD;
    let mut s = pieces::s_header(&format).to_vec();
    s.extend(noise(seed, (frames * format.frame_size()) as usize));
    let (root, ob) = outboard::create(&s);
    Track { shape: TrackShape { pcm_id: PcmId(root), format, frames }, s: Arc::new(s), ob: Arc::new(ob) }
}

/// A release to download: tracks, a small blob (fetched whole) and a large one (fetched in pieces).
#[derive(Clone)]
pub struct Release {
    pub version: VersionId,
    pub tracks: Vec<Track>,
    pub small: Vec<u8>,
    pub large: Vec<u8>,
}

impl Release {
    pub fn new(seed: u64, track_frames: &[u64], large_len: usize) -> Self {
        Self {
            version: VersionId(*blake3::hash(&seed.to_le_bytes()).as_bytes()),
            tracks: track_frames.iter().enumerate().map(|(i, f)| make_track(seed * 100 + i as u64, *f)).collect(),
            small: noise(seed * 100 + 98, 300_000),
            large: noise(seed * 100 + 99, large_len),
        }
    }

    /// About 20 MiB: three tracks of 6.4, 4.8 and 5.6 MiB and a 3 MiB blob.
    pub fn standard(seed: u64) -> Self {
        Self::new(seed, &[1_680_000, 1_260_000, 1_470_000], 3 << 20)
    }

    pub fn pieces(&self) -> u64 {
        self.tracks.iter().map(|t| pieces::piece_count(t.s.len() as u64) as u64).sum::<u64>()
            + pieces::piece_count(self.large.len() as u64) as u64
    }

    pub fn spec(&self, peers: Vec<(PeerId, Vec<Multiaddr>)>) -> DownloadSpec {
        DownloadSpec {
            label: "test release".into(),
            version: Some(self.version),
            tracks: self
                .tracks
                .iter()
                .map(|t| TrackSpec { shape: t.shape, orig_size: Some(t.s.len() as u64 * 6 / 10) })
                .collect(),
            blobs: [&self.small, &self.large]
                .iter()
                .map(|b| BlobSpec { hash: BlobHash(*blake3::hash(b).as_bytes()), size: b.len() as u64 })
                .collect(),
            peers,
            preview: false,
        }
    }

    /// Makes `n` a complete seeder of the release.
    pub fn seed(&self, n: &TestNode) {
        for t in &self.tracks {
            n.lib.add_track(t, None);
        }
        n.blobs.put(&self.small).unwrap();
        n.blobs.put(&self.large).unwrap();
        let (root, ob) = outboard::create(&self.large);
        n.lib.put_outboard(&ContentId(root), self.large.len() as u64, &ob).unwrap();
    }

    /// Checks that `n` holds everything, verified.
    pub fn check_complete(&self, n: &TestNode) {
        let ds = n.node.download_store();
        for t in &self.tracks {
            assert_eq!(ds.holding(&t.shape.pcm_id).unwrap(), Some(TrackHolding::Complete));
            for k in 0..pieces::piece_count(t.s.len() as u64) {
                let p = ds.piece_audio(&t.shape.pcm_id, k).unwrap().unwrap();
                let got = FakeDecoder.decode_piece(&t.shape, k, &p).unwrap();
                let r = pieces::byte_range(t.s.len() as u64, k).unwrap();
                assert_eq!(got, t.s[r.start as usize..r.end as usize]);
            }
        }
        for b in [&self.small, &self.large] {
            assert_eq!(n.blobs.get(&BlobHash(*blake3::hash(b).as_bytes())).unwrap().as_deref(), Some(b.as_slice()));
        }
    }
}

/// Stands in for the FLAC decoder: the stream is `FAKE` and the raw frames.
pub struct FakeDecoder;

impl PieceDecoder for FakeDecoder {
    fn decode_piece(&self, track: &TrackShape, k: u32, piece: &PieceAudio) -> szn_model::Result<Vec<u8>> {
        let Some(samples) = piece.flac.strip_prefix(b"FAKE") else {
            return Err(szn_model::Error::Encoding("not a fake stream".into()));
        };
        pieces::cut(track, k, piece.first_frame, samples)
    }
}

/// A content's size and outboard.
type SizedOutboard = (u64, Arc<Vec<u8>>);

struct LibTrack {
    track: Track,
    held: Option<PieceBitmap>,
}

/// Stands in for the library: serves pieces of `S` as fake streams starting a little before `f0` and ending a little
/// after `f1` (as a FLAC pass-through would), and outboards. Can serve bad data, stall and record what it served.
#[derive(Default)]
pub struct FakeLibrary {
    tracks: Mutex<HashMap<PcmId, LibTrack>>,
    outboards: Mutex<HashMap<ContentId, SizedOutboard>>,
    pub bad_piece: AtomicBool,
    pub bad_outboard: AtomicBool,
    pub piece_delay_ms: AtomicU64,
    pub holding_delay_ms: AtomicU64,
    /// Pieces whose first request stalls for 125 s (past the 120 s timeout).
    pub stall_once: Mutex<HashSet<(PcmId, u32)>>,
    /// Piece requests wait while set (at most a minute): a peer that stops answering.
    pub hang: AtomicBool,
    /// Pieces served, in order.
    pub served: Mutex<Vec<(PcmId, u32)>>,
    /// Pieces asked for, in the order the requests arrived (before any delay).
    pub asked: Mutex<Vec<(PcmId, u32)>>,
}

impl FakeLibrary {
    pub fn add_track(&self, t: &Track, held: Option<PieceBitmap>) {
        self.tracks.lock().unwrap().insert(t.shape.pcm_id, LibTrack { track: t.clone(), held });
    }

    pub fn served_count(&self) -> usize {
        self.served.lock().unwrap().len()
    }
}

impl PieceSource for FakeLibrary {
    fn holding(&self, pcm_id: &PcmId) -> szn_model::Result<Option<TrackHolding>> {
        let d = self.holding_delay_ms.load(Ordering::Relaxed);
        if d > 0 {
            std::thread::sleep(Duration::from_millis(d));
        }
        Ok(self.tracks.lock().unwrap().get(pcm_id).map(|t| match &t.held {
            None => TrackHolding::Complete,
            Some(b) => TrackHolding::Partial(b.clone()),
        }))
    }

    fn piece_audio(&self, pcm_id: &PcmId, k: u32) -> szn_model::Result<Option<PieceAudio>> {
        let (track, held) = match self.tracks.lock().unwrap().get(pcm_id) {
            Some(t) => (t.track.clone(), t.held.clone()),
            None => return Ok(None),
        };
        if held.is_some_and(|b| !b.get(k)) {
            return Ok(None);
        }
        let Some(p) = pieces::TrackPiece::new(&track.shape, k) else { return Ok(None) };
        self.asked.lock().unwrap().push((*pcm_id, k));
        if self.stall_once.lock().unwrap().remove(&(*pcm_id, k)) {
            std::thread::sleep(Duration::from_secs(125));
        }
        let t0 = Instant::now();
        while self.hang.load(Ordering::Relaxed) && t0.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let d = self.piece_delay_ms.load(Ordering::Relaxed);
        if d > 0 {
            std::thread::sleep(Duration::from_millis(d));
        }
        self.served.lock().unwrap().push((*pcm_id, k));
        let fs = track.shape.format.frame_size();
        let first = p.f0.saturating_sub(100);
        let end = (p.f1 + 100).min(track.shape.frames);
        let mut flac = b"FAKE".to_vec();
        flac.extend_from_slice(&track.s[(16 + first * fs) as usize..(16 + end * fs) as usize]);
        if self.bad_piece.load(Ordering::Relaxed) {
            let i = flac.len() / 2;
            flac[i] ^= 0x55;
        }
        Ok(Some(PieceAudio { first_frame: first, flac }))
    }
}

impl OutboardStore for FakeLibrary {
    fn outboard(&self, id: &ContentId, offset: u64, len: u32) -> szn_model::Result<Option<OutboardSlice>> {
        let found = {
            let t = self.tracks.lock().unwrap();
            match t.get(&PcmId(id.0)) {
                Some(t) => Some((t.track.s.len() as u64, t.track.ob.clone())),
                None => self.outboards.lock().unwrap().get(id).cloned(),
            }
        };
        let Some((size, ob)) = found else { return Ok(None) };
        let start = (offset as usize).min(ob.len());
        let end = start.saturating_add(len as usize).min(ob.len());
        let mut data = ob[start..end].to_vec();
        if self.bad_outboard.load(Ordering::Relaxed) && !data.is_empty() {
            data[0] ^= 1;
        }
        Ok(Some(OutboardSlice { size, data }))
    }

    fn put_outboard(&self, id: &ContentId, size: u64, outboard: &[u8]) -> szn_model::Result<()> {
        self.outboards.lock().unwrap().insert(*id, (size, Arc::new(outboard.to_vec())));
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Nodes

pub type MetaFn = fn(&SignedEntry) -> szn_model::Result<EntryMeta>;

/// Options of a test node.
pub struct Builder {
    net: Net,
    name: String,
    pub cfg: NodeConfig,
    meta: MetaFn,
    dir: Option<PathBuf>,
}

impl Builder {
    pub fn relay_server(mut self) -> Self {
        self.cfg.relay_server = true;
        self
    }
    pub fn kad_client(mut self) -> Self {
        self.cfg.kad_server = Some(false);
        self
    }
    pub fn kad_server(mut self) -> Self {
        self.cfg.kad_server = Some(true);
        self
    }
    pub fn per_hour(mut self, n: u32) -> Self {
        self.cfg.announce_per_hour = n;
        self
    }
    pub fn budget(mut self, n: u64) -> Self {
        self.cfg.record_budget = n;
        self
    }
    pub fn upload_rate(mut self, bytes_per_s: u64) -> Self {
        self.cfg.upload_rate = Some(bytes_per_s);
        self
    }
    pub fn meta(mut self, f: MetaFn) -> Self {
        self.meta = f;
        self
    }
    /// Listen only on these addresses (e.g. a relay circuit), and do not claim them as external.
    pub fn listen_only(mut self, addrs: Vec<Multiaddr>) -> Self {
        self.cfg.listen = addrs;
        self.cfg.assume_reachable = false;
        self
    }
    /// A group node with this gate and handler.
    pub fn group(mut self, mode: szn_net::GroupMode) -> Self {
        self.cfg.group = Some(mode);
        self
    }
    /// Use (and keep) this data dir.
    pub fn dir(mut self, d: &Path) -> Self {
        self.dir = Some(d.to_path_buf());
        self
    }

    pub async fn start(self) -> TestNode {
        init_log();
        let (tmp, dir) = match self.dir {
            Some(d) => (None, d),
            None => {
                let t = tempdir(&format!("{}-{}", self.name, self.net.name()));
                let d = t.path().to_path_buf();
                (Some(t), d)
            }
        };
        let mut cfg = self.cfg;
        cfg.data_dir = dir.clone();
        let entries = Arc::new(SlowEntries { inner: MemEntryStore::new(self.meta), delay_ms: AtomicU64::new(0) });
        let blobs = Arc::new(SlowBlobs::default());
        let lib = Arc::new(FakeLibrary::default());
        let announces = Arc::new(MemAnnounceSource::default());
        let stores = Stores {
            entries: entries.clone(),
            blobs: blobs.clone(),
            outboards: lib.clone(),
            library: lib.clone(),
            decoder: Arc::new(FakeDecoder),
            announces: announces.clone(),
        };
        let expect_listen = !cfg.listen.is_empty();
        let node = Node::start(cfg, stores).await.expect("node starts");
        let mut n = TestNode { node, entries, blobs, lib, announces, dir, addr: None, _tmp: tmp };
        if expect_listen {
            let t0 = Instant::now();
            loop {
                let addrs = n.node.listen_addrs().await.unwrap();
                if let Some(a) = addrs.into_iter().next() {
                    let a = if matches!(a.iter().last(), Some(Protocol::P2p(_))) {
                        a
                    } else {
                        a.with(Protocol::P2p(n.node.peer_id()))
                    };
                    n.addr = Some(a);
                    break;
                }
                assert!(t0.elapsed() < Duration::from_secs(20), "{} does not listen", n.dir.display());
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        n
    }
}

/// A node with its stores.
pub struct TestNode {
    pub node: Node,
    pub entries: Arc<SlowEntries>,
    pub blobs: Arc<SlowBlobs>,
    pub lib: Arc<FakeLibrary>,
    pub announces: Arc<MemAnnounceSource>,
    pub dir: PathBuf,
    addr: Option<Multiaddr>,
    _tmp: Option<tempfile::TempDir>,
}

impl TestNode {
    pub fn builder(net: Net, name: &str) -> Builder {
        let mut cfg = NodeConfig::new(PathBuf::new());
        cfg.listen = vec![net.listen()];
        cfg.bootstrap = vec![];
        cfg.mdns = false;
        cfg.upnp = false;
        cfg.assume_reachable = true;
        cfg.announce_tick = Duration::from_millis(200);
        cfg.have_interval = Duration::from_millis(500);
        Builder { net, name: name.into(), cfg, meta: standin_meta, dir: None }
    }

    pub async fn start(net: Net, name: &str) -> Self {
        Self::builder(net, name).start().await
    }

    pub fn id(&self) -> PeerId {
        self.node.peer_id()
    }

    /// The listen address, with `/p2p/`.
    pub fn addr(&self) -> Multiaddr {
        self.addr.clone().expect("listening")
    }

    /// The listen address without `/p2p/`.
    pub fn bare_addr(&self) -> Multiaddr {
        let mut a = self.addr();
        a.pop();
        a
    }

    /// For download specs.
    pub fn as_peer(&self) -> (PeerId, Vec<Multiaddr>) {
        (self.id(), vec![self.bare_addr()])
    }

    pub async fn connect(&self, other: &TestNode) {
        let p = self.node.connect(other.addr()).await.expect("connects");
        assert_eq!(p, other.id());
    }

    pub async fn stop(self) {
        self.node.shutdown().await;
    }
}
