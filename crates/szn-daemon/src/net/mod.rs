//! The network layer of the daemon: `szn-net` started with the node's stores, behind [`crate::api::NetApi`].
//!
//! - Stores: entries through the feed quotas ([`quota`]), blobs from the store and shared library folders, pieces
//!   and outboards of shared library tracks (`szn-audio`), announces from the store.
//! - Feed sync: every `sync_interval_secs`, and soon after a publish, a follow or a new connection, with the
//!   connected peers and the providers of the replicated authors' feeds.
//! - Orphan lookups for `szn whois` (SPEC §8).
//! - Downloads and rebuilds ([`jobs`]); pausing, details, uploads and rates ([`transfers`]); previews ([`preview`]).
//! - The network a phone's app reports, and the switches of the nodes that follow from it ([`phone`]).

pub mod group_nodes;
pub mod jobs;
pub mod phone;
pub mod preview;
pub mod quota;
pub mod rounds;
pub mod transfers;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use libp2p::futures::stream::{FuturesUnordered, StreamExt};
use libp2p::multiaddr::Protocol;
use libp2p::{Multiaddr, PeerId};
use serde_json::{Value, json};
use szn_audio::obcache::OutboardCache;
use szn_audio::pieces::{FlacPieceDecoder, LibraryPieces};
use szn_audio::track::TrackLocator;
use szn_model::{BlobStore, EntryId, FindKeys, GroupId, PcmId, PublicKey, Release, TocId, version_id};
use szn_net::{BlobSpec, DhtKey, DownloadSpec, DownloadState, NodeConfig, Stores};
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

use crate::api::{GetRequest, NetApi};
use crate::library::StoreLocator;
use crate::run::NetStarter;
use crate::state::{Node, now_ms};
use jobs::Jobs;

/// Feed providers asked per author in a sync round, and authors looked up per round.
const FEED_PROVIDERS: usize = 3;
const FEED_LOOKUPS: usize = 16;
/// Mirrors asked in an orphan lookup (SPEC §8).
const MIRRORS: usize = 5;
/// Connected peers asked at once in an orphan lookup (SPEC §8).
const PEER_FINDS: usize = 8;
/// Once every track is found, how long an orphan lookup still waits for the peers already asked, whose answers may
/// hold other records of the same tracks (SPEC §8). A `Find` took 10 to 80 ms between 16 nodes, a whole lookup at
/// most 0.5 s; a peer still silent after this is paused or gone.
const PEER_GRACE: Duration = Duration::from_secs(1);
/// `Find` pages read from one peer.
const FIND_PAGES: usize = 10;
/// How long a provider lookup may take.
const PROVIDER_WAIT: Duration = Duration::from_secs(10);
/// How long a sync round's feed lookup waits for more providers once the first one came (SPEC §8, Lookups); the
/// lookup goes on, and what it finds later goes to the next round. Also how long the round waits for a provider it
/// found, not connected, to connect (SPEC §9). Between 16 nodes the first provider came within 50 ms of a lookup's
/// start (2,524 lookups) and half the lookups had ended within 62 ms, while one that asked a node that is gone waited
/// out the 7 s dial timeout. On the internet one more step of the query (a dial of a new peer, about 4 round trips,
/// then its answer) takes about 1.5 s at 300 ms a round trip.
const PROVIDER_GRACE: Duration = Duration::from_secs(2);
/// How long a sync round's feed lookup waits for its first provider (SPEC §8, Lookups): with none by then it takes
/// none, and the query goes on for the next round. Between 16 nodes 404 of 2,928 lookups found no provider, and a
/// tenth of those took 5 s or more, their queries waiting on nodes that did not answer; a lookup that found one had
/// it within 50 ms. On the internet a step of the query that dials a new peer takes about 1.5 s at 300 ms a round
/// trip: 3 s leaves two.
const PROVIDER_FIRST: Duration = Duration::from_secs(3);
/// How long `get` waits for a tags snapshot it does not hold.
const PREFETCH_TAGS: Duration = Duration::from_secs(120);
/// How long `get` waits for embedded pictures whose size the record does not give.
const PREFETCH_PICTURES: Duration = Duration::from_secs(60);

/// The network starter `szn daemon` uses.
pub fn starter() -> Option<NetStarter> {
    Some(Box::new(|node: &Arc<Node>| {
        let net: Arc<dyn NetApi> = Net::start(node.clone())?;
        Ok(net)
    }))
}

/// The running network.
pub struct Net {
    node: Arc<Node>,
    p2p: RwLock<Option<Arc<szn_net::Node>>>,
    rt: Handle,
    quota: Arc<quota::QuotaEntries>,
    rebuild_pieces: Arc<LibraryPieces>,
    jobs: Jobs,
    wake: Notify,
    stop: watch::Sender<bool>,
    peer_syncs: rounds::PeerSyncs,
    last_sync: Mutex<Option<Value>>,
    /// The sync rounds running (their lookups and first minute; the peers' syncs go on in [`Self::peer_syncs`]).
    in_round: AtomicUsize,
    /// The replicated authors whose feed providers answered only through a relay in the last round that reached them
    /// (SPEC §8: the peer protocols run on direct connections only).
    relay_only: Mutex<HashSet<PublicKey>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
    me: std::sync::OnceLock<std::sync::Weak<Net>>,
    previews: preview::Previews,
    /// The rebuilds running, by job: set to cancel one.
    rebuilds: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    /// The nodes of the private groups (SPEC §13).
    groups: Arc<group_nodes::GroupNets>,
    /// The network the app reports (a phone).
    network: Arc<phone::Network>,
}

/// One peer's sessions of a round; announces what they stored.
async fn sync_peer(
    p2p: Arc<szn_net::Node>,
    peer: PeerId,
    sessions: Vec<(Vec<PublicKey>, Option<Vec<String>>)>,
) -> Value {
    let out = rounds::peer_sessions(&peer, sessions, |authors, types| p2p.sync_feed_typed(peer, authors, types)).await;
    let stored = out["stored"].as_u64().unwrap_or(0);
    if stored > 0 {
        p2p.announce_now();
        tracing::debug!(%peer, "feed sync: {stored} new entries");
    }
    out
}

fn multiaddrs(list: &[String], what: &str) -> Result<Vec<Multiaddr>> {
    list.iter().map(|a| a.parse::<Multiaddr>().with_context(|| format!("{what}: {a}"))).collect()
}

/// `szn-net`'s settings from the node's.
fn node_config(node: &Node, network: &phone::Network) -> Result<NodeConfig> {
    let c = &node.config;
    let live = node.settings();
    let mut cfg = if c.is_phone() { NodeConfig::phone(node.paths.net()) } else { NodeConfig::new(node.paths.net()) };
    if !c.p2p_listen.is_empty() {
        cfg.listen = multiaddrs(&c.p2p_listen, "p2p_listen")?;
    }
    cfg.external = multiaddrs(&c.p2p_external, "p2p_external")?;
    cfg.bootstrap = multiaddrs(&c.bootstrap, "bootstrap")?;
    cfg.mdns = c.mdns;
    cfg.upnp = c.upnp;
    cfg.relay_server = c.relay_server;
    cfg.hole_punching = c.hole_punching;
    cfg.assume_reachable = c.assume_reachable;
    cfg.record_budget = c.record_budget;
    cfg.announce_per_hour = c.announce_per_hour;
    cfg.announce_tick = Duration::from_secs(c.announce_tick_secs.max(1));
    cfg.upload_slots = live.upload_slots as usize;
    cfg.upload_rate = (live.upload_rate > 0).then_some(live.upload_rate);
    // The output folder of a download is checked before it starts (`jobs::check_space`), and the download folder can
    // change while the daemon runs: `szn-net` checks only the data folder.
    cfg.download_dir = None;
    cfg.resume = true;
    cfg.switches = network.switches(&live);
    Ok(cfg)
}

fn peer_text(p: &PeerId) -> String {
    p.to_string()
}

/// What the node serves peers of its library: pieces of the tracks of shared folders, and the outboard cache
/// (SPEC §9). Both check that a shared folder holds the track or file before they use a cached copy (the track cache
/// is shared with playback and rebuilds, which read every folder).
pub fn serving(node: &Node) -> Result<(Arc<LibraryPieces>, Arc<OutboardCache>)> {
    let shared: Arc<dyn TrackLocator> = Arc::new(StoreLocator::new(node.store.clone(), true));
    let outboards = node.outboard_cache()?;
    let pieces =
        LibraryPieces::new(node.analyzer.clone(), shared, node.track_cache()?).with_outboards(outboards.clone());
    Ok((Arc::new(pieces), outboards))
}

impl Net {
    /// Starts `szn-net`, the sync loop and the waiters of unfinished downloads. Runs on a blocking thread of the
    /// daemon's runtime.
    pub fn start(node: Arc<Node>) -> Result<Arc<Self>> {
        let rt = Handle::current();
        let network = Arc::new(phone::Network::default());
        let cfg = node_config(&node, &network)?;
        #[allow(clippy::disallowed_methods, reason = "the data folder")]
        std::fs::create_dir_all(node.paths.net())?;
        let tracks = node.track_cache()?;
        let every: Arc<dyn TrackLocator> = Arc::new(StoreLocator::new(node.store.clone(), false));
        let blobs: Arc<dyn BlobStore> = Arc::new(node.blobs.scoped(szn_store::Shares::Public));
        let (serve, outboards) = serving(&node)?;
        let groups = group_nodes::GroupNets::new(node.clone(), rt.clone(), outboards.clone(), network.clone());
        let rebuild_pieces = Arc::new(LibraryPieces::new(node.analyzer.clone(), every, tracks));
        let quota = Arc::new(quota::QuotaEntries::new(node.store.clone()));
        quota.refresh()?;
        let stores = Stores {
            entries: quota.clone(),
            blobs,
            outboards,
            library: serve,
            decoder: Arc::new(FlacPieceDecoder),
            announces: node.store.clone(),
        };
        let p2p = rt.block_on(szn_net::Node::start(cfg, stores)).map_err(|e| anyhow!("starting the network: {e}"))?;
        tracing::info!("peer ID {}", p2p.peer_id());
        let jobs = Jobs::open(node.paths.data.join("downloads.json"))?;
        let (stop, _) = watch::channel(false);
        let net = Arc::new(Self {
            node,
            p2p: RwLock::new(Some(Arc::new(p2p))),
            rt,
            quota,
            rebuild_pieces,
            jobs,
            wake: Notify::new(),
            stop,
            peer_syncs: Default::default(),
            last_sync: Mutex::new(None),
            in_round: AtomicUsize::new(0),
            relay_only: Mutex::new(HashSet::new()),
            tasks: Mutex::new(Vec::new()),
            me: std::sync::OnceLock::new(),
            previews: Default::default(),
            rebuilds: Mutex::new(HashMap::new()),
            groups,
            network,
        });
        let _ = net.me.set(Arc::downgrade(&net));
        let n = net.clone();
        let rx = net.stop.subscribe();
        net.spawn(async move { n.sync_loop(rx).await });
        let n = net.clone();
        let rx = net.stop.subscribe();
        net.spawn(async move { n.reap_previews(rx).await });
        net.groups.start_all();
        for j in net.jobs.fail_interrupted()? {
            tracing::warn!("download {}: {}", j.id, j.error.as_deref().unwrap_or_default());
            jobs::remove_staging(&j);
        }
        net.remove_unknown_downloads();
        for j in net.jobs.all() {
            match j.state.as_str() {
                "running" if j.download.is_some() => net.clone().spawn_waiter(j.id),
                "rebuilding" => net.clone().spawn_rebuild(j.id),
                _ => {}
            }
        }
        Ok(net)
    }

    fn spawn(&self, f: impl Future<Output = ()> + Send + 'static) {
        self.spawn_value(f);
    }

    /// Spawns a task that [`NetApi::shutdown`] aborts.
    fn spawn_value<T: Send + 'static>(&self, f: impl Future<Output = T> + Send + 'static) -> JoinHandle<T> {
        let h = self.rt.spawn(f);
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        tasks.retain(|t| !t.is_finished());
        tasks.push(h.abort_handle());
        h
    }

    fn p2p(&self) -> Result<Arc<szn_net::Node>> {
        self.p2p.read().unwrap_or_else(|e| e.into_inner()).clone().ok_or_else(|| anyhow!("the network has stopped"))
    }

    /// The node a download job runs on: its group's node for a group download (SPEC §13), else the public one.
    fn job_p2p(&self, j: &jobs::Job) -> Result<Arc<szn_net::Node>> {
        match (&j.group, j.group_id()) {
            (None, _) => self.p2p(),
            (Some(_), Some(id)) => self.node_of(Some(&id)),
            (Some(g), None) => bail!("the group {} of download {} is not a group ID", g.id, j.id),
        }
    }

    /// A group's node, or the public one for `None`.
    fn node_of(&self, group: Option<&GroupId>) -> Result<Arc<szn_net::Node>> {
        let Some(id) = group else { return self.p2p() };
        let name = || crate::private_groups::group_ref(&self.node, Some(id))["name"].as_str().unwrap_or("?").to_owned();
        self.groups.get(id).ok_or_else(|| anyhow!("the node of the group {} is not running", name()))?.p2p()
    }

    /// Every running `szn-net` node with the group it runs for: the public one first.
    fn all_p2p(&self) -> Vec<(Option<GroupId>, Arc<szn_net::Node>)> {
        let mut out: Vec<(Option<GroupId>, Arc<szn_net::Node>)> =
            self.p2p().ok().map(|p| (None, p)).into_iter().collect();
        for (id, g) in self.groups.running() {
            if let Ok(p) = g.p2p() {
                out.push((Some(id), p));
            }
        }
        out
    }

    // ---- Feed sync ----

    async fn sync_loop(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        let mut wait = Duration::from_secs(2);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => {
                    // Let a burst of changes settle.
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                _ = stop.changed() => return,
            }
            // Read each round: the setting and the network change while the daemon runs.
            wait = Duration::from_secs(self.network.sync_interval_secs(&self.node.settings()).max(5));
            if let Err(e) = self.sync_round().await {
                tracing::warn!("feed sync: {e:#}");
            }
        }
    }

    /// One sync round: the replicated authors (all their entries under their quotas, only their control or key
    /// entries over them), with every connected peer and the providers of their feeds. Each peer syncs in a task of
    /// its own ([`rounds`]); the round reports within a minute, with the peers still syncing as `running`, and wakes
    /// the next round at once when a session stopped at a limit after storing entries (a big feed goes on).
    async fn sync_round(&self) -> Result<Value> {
        self.in_round.fetch_add(1, Ordering::Relaxed);
        let r = self.sync_round_inner().await;
        self.in_round.fetch_sub(1, Ordering::Relaxed);
        r
    }

    async fn sync_round_inner(&self) -> Result<Value> {
        let p2p = self.p2p()?;
        let quota = self.quota.clone();
        let plan = tokio::task::spawn_blocking(move || quota.refresh()).await??;
        let me = p2p.peer_id();
        let mut peers: Vec<PeerId> = p2p.connected().await?.into_iter().map(|p| p.peer).collect();
        let mut lookups = tokio::task::JoinSet::new();
        for a in plan.all.iter().chain(&plan.control).chain(&plan.keys).take(FEED_LOOKUPS) {
            let p2p = p2p.clone();
            let (a, key) = (*a, DhtKey::feed(a));
            lookups.spawn(async move {
                (a, p2p.find_providers_soon(key, PROVIDER_WAIT, PROVIDER_FIRST, PROVIDER_GRACE).await)
            });
        }
        let mut providers: Vec<(PublicKey, Vec<PeerId>)> = Vec::new();
        // The providers not connected, with how long the round waits for them to connect (SPEC §9).
        let mut dial_by: HashMap<PeerId, tokio::time::Instant> = HashMap::new();
        let connected_now = peers.clone();
        while let Some(r) = lookups.join_next().await {
            let Ok((a, found)) = r else { continue };
            let found: Vec<(PeerId, tokio::time::Instant)> =
                found.into_iter().filter(|(p, _)| *p != me).take(FEED_PROVIDERS).collect();
            for (p, at) in &found {
                if !peers.contains(p) {
                    peers.push(*p);
                }
                if !connected_now.contains(p) {
                    let by = *at + PROVIDER_GRACE;
                    dial_by.entry(*p).and_modify(|t| *t = (*t).min(by)).or_insert(by);
                }
            }
            providers.push((a, found.into_iter().map(|(p, _)| p).collect()));
        }
        let sessions = plan.sessions();
        let mut results = Vec::new();
        if !sessions.is_empty() {
            let sync = |peer| sync_peer(p2p.clone(), peer, sessions.clone());
            let connected = |peer: PeerId| {
                let p2p = p2p.clone();
                async move { p2p.connected().await.is_ok_and(|c| c.iter().any(|i| i.peer == peer)) }
            };
            results = self
                .peer_syncs
                .round(&peers, &dial_by, rounds::ROUND_TIMES, sync, |t| self.spawn_value(t), connected)
                .await;
        }
        results.sort_by(|a, b| a["peer"].as_str().cmp(&b["peer"].as_str()));
        self.note_reach(&providers, &results);
        let stored: u64 = results.iter().filter_map(|r| r["stored"].as_u64()).sum();
        if stored > 0 {
            tracing::info!("feed sync: {stored} new entries from {} peers", results.len());
        }
        if results.iter().any(|r| r["more"] == true && r["stored"].as_u64().unwrap_or(0) > 0) {
            self.wake.notify_one();
        }
        // What the authors use after the round; then the feeds of the authors it made the node stop replicating (a
        // followed key's `untrust` or `block`) go, after the refresh so that no peer still syncing stores them again.
        let (quota, node) = (self.quota.clone(), self.node.clone());
        let warnings = tokio::task::spawn_blocking(move || -> Result<Vec<Value>> {
            quota.refresh()?;
            node.drop_unreplicated();
            crate::actions::quota_warnings(&node, &quota.warnings())
        })
        .await??;
        let v = json!({
            "at_ms": now_ms(), "authors": plan.len(), "peers": results, "stored": stored, "quota_warnings": warnings,
        });
        *self.last_sync.lock().unwrap_or_else(|e| e.into_inner()) = Some(v.clone());
        Ok(v)
    }

    /// Marks the authors whose feed providers all answered "blocked by NAT" (connected only through a relay), and
    /// clears those with a provider reached directly; an author whose providers were not found, or are still syncing,
    /// keeps its mark.
    fn note_reach(&self, providers: &[(PublicKey, Vec<PeerId>)], results: &[Value]) {
        let result = |p: &PeerId| results.iter().find(|r| r["peer"].as_str() == Some(peer_text(p).as_str()));
        let mut relay_only = self.relay_only.lock().unwrap_or_else(|e| e.into_inner());
        for (a, found) in providers {
            let got: Vec<&Value> = found.iter().filter_map(result).collect();
            if !found.is_empty() && got.len() == found.len() && got.iter().all(|r| r["relay_only"] == true) {
                relay_only.insert(*a);
            } else if got.iter().any(|r| r.get("error").is_none() && r["running"] != true) {
                relay_only.remove(a);
            }
        }
    }

    // ---- Lookups ----

    /// Reads up to [`FIND_PAGES`] pages of `Find` from a peer and stores what comes (unknown authors' records go to
    /// the store's cache, which is pruned to its size after each peer). Runs on a blocking thread (inside
    /// `Handle::block_on`).
    async fn find_from(&self, p2p: &szn_net::Node, peer: PeerId, keys: FindKeys, first: &[PublicKey]) -> Value {
        let mut entries = 0usize;
        let mut stored = 0usize;
        let mut cursor = None;
        let mut error = None;
        for _ in 0..FIND_PAGES {
            let found = match p2p.find(peer, keys.clone(), first.to_vec(), cursor.take()).await {
                Ok(f) => f,
                Err(e) => {
                    error = Some(e.to_string());
                    break;
                }
            };
            entries += found.bundle.entries.len();
            let next = found.cursor.clone();
            match self.store_found(&keys, found) {
                Ok(n) => stored += n,
                Err(e) => {
                    tracing::warn!("storing records found: {e:#}");
                    error = Some(format!("{e:#}"));
                    break;
                }
            }
            match next {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        if stored > 0
            && let Err(e) = self.node.store.prune_cache()
        {
            tracing::warn!("pruning the cache: {e:#}");
        }
        let mut v = json!({ "peer": peer_text(&peer), "entries": entries, "stored": stored });
        if let Some(e) = error {
            v["error"] = json!(e);
        }
        v
    }

    /// Stores what a `Find` page may carry (the entries that mention what was asked, with the key entries and small
    /// blobs they need) through the feed quotas; returns the entries new to the store. An entry failing the signature
    /// or encoding checks ends the lookup with that peer.
    fn store_found(&self, keys: &FindKeys, found: szn_net::Found) -> Result<usize> {
        let asked = szn_net::feed::Asked::find(keys);
        let (out, _) = szn_net::feed::insert_answer(
            &self.quota.lookups(),
            &*self.node.blobs,
            &asked,
            found.bundle.entries,
            found.bundle.key_entries,
            found.blobs,
        )?;
        if out.unasked + out.unasked_blobs > 0 {
            tracing::debug!("lookup: {} entries and {} blobs not asked for left out", out.unasked, out.unasked_blobs);
        }
        if let Some(why) = out.rejected {
            bail!("{why}");
        }
        Ok(out.stored)
    }

    fn unknown_tracks(&self, pcm_ids: &[PcmId]) -> usize {
        pcm_ids.iter().filter(|p| self.node.store.records_with_track(p).map(|r| r.is_empty()).unwrap_or(true)).count()
    }

    fn known_tocs(&self, pcm_ids: &[PcmId]) -> Vec<TocId> {
        let mut out = Vec::new();
        for p in pcm_ids {
            for id in self.node.store.records_with_track(p).unwrap_or_default() {
                if let Ok(Some((_, _, r))) = crate::show::release(&self.node, &id) {
                    for d in &r.discs {
                        if let Some(t) = d.cd.as_ref().and_then(|c| c.toc_id())
                            && !out.contains(&t)
                        {
                            out.push(t);
                        }
                    }
                }
            }
        }
        out
    }

    /// SPEC §8 orphan lookups: local database, then connected peers, then up to 5 mirrors, then the providers of
    /// the TOCs known.
    async fn lookup_async(&self, pcm_ids: Vec<PcmId>) -> Result<Value> {
        let p2p = self.p2p()?;
        // Runs on the caller's blocking thread (NetApi::lookup), so the store can be read here.
        let before = self.unknown_tracks(&pcm_ids);
        // Followed authors in order; a `Find` names at most 10,000 (SPEC §9).
        let mut first = self.node.store.trust_sets()?.followed;
        first.truncate(szn_net::limits::LIST_MAX);
        let mut steps = Vec::new();
        if before == 0 {
            return Ok(json!({ "tracks": pcm_ids.len(), "unknown_before": 0, "unknown_after": 0, "steps": steps }));
        }
        let me = p2p.peer_id();
        let mut asked: HashSet<PeerId> = HashSet::new();
        // Directly connected peers first: one connected only through a relay answers once hole punching opened a
        // direct connection, if ever.
        let mut peers = p2p.connected().await?;
        peers.sort_by_key(|p| p.relayed_only);
        for chunk in pcm_ids.chunks(1000) {
            if self.unknown_tracks(chunk) == 0 {
                continue;
            }
            // A few peers at a time, until every track is found: a peer slow to answer (paused, far away, behind a
            // relay) holds up neither the others nor the answer. The peers already asked then get a short grace, as
            // their answers may hold other records of the same tracks.
            let ask = |p: PeerId| {
                let (p2p, first) = (&p2p, &first);
                async move { (p, self.find_from(p2p, p, FindKeys::Tracks(chunk.to_vec()), first).await) }
            };
            let mut rest = peers.iter().map(|p| p.peer);
            let mut finds: FuturesUnordered<_> = rest.by_ref().take(PEER_FINDS).map(&ask).collect();
            let mut grace = None;
            loop {
                let answer = match grace {
                    None => finds.next().await,
                    Some(end) => tokio::time::timeout_at(end, finds.next()).await.unwrap_or(None),
                };
                let Some((p, mut v)) = answer else { break };
                asked.insert(p);
                let stored = v["stored"].as_u64().is_some_and(|n| n > 0);
                v["via"] = json!("peer");
                steps.push(v);
                if grace.is_some() {
                    continue;
                }
                if stored && self.unknown_tracks(chunk) == 0 {
                    grace = Some(tokio::time::Instant::now() + PEER_GRACE);
                } else if let Some(p) = rest.next() {
                    finds.push(ask(p));
                }
            }
        }
        if self.unknown_tracks(&pcm_ids) > 0 {
            let mirrors = p2p.find_providers(DhtKey::mirror(), PROVIDER_WAIT).await;
            let mirrors: Vec<PeerId> =
                mirrors.into_iter().filter(|p| *p != me && !asked.contains(p)).take(MIRRORS).collect();
            for p in mirrors {
                asked.insert(p);
                for chunk in pcm_ids.chunks(1000) {
                    let mut v = self.find_from(&p2p, p, FindKeys::Tracks(chunk.to_vec()), &first).await;
                    v["via"] = json!("mirror");
                    steps.push(v);
                }
            }
        }
        if self.unknown_tracks(&pcm_ids) > 0 {
            for toc in self.known_tocs(&pcm_ids).into_iter().take(4) {
                let provs = p2p.find_providers(DhtKey::toc(&toc), PROVIDER_WAIT).await;
                for p in provs.into_iter().filter(|p| *p != me).take(MIRRORS) {
                    let mut v = self.find_from(&p2p, p, FindKeys::Tocs(vec![toc]), &first).await;
                    v["via"] = json!("toc");
                    steps.push(v);
                }
            }
        }
        let after = self.unknown_tracks(&pcm_ids);
        Ok(json!({ "tracks": pcm_ids.len(), "unknown_before": before, "unknown_after": after, "steps": steps }))
    }

    // ---- Downloads ----

    fn spawn_waiter(self: Arc<Self>, id: u64) {
        let me = self.clone();
        self.spawn(async move {
            let Some(job) = me.jobs.get(id) else { return };
            let Some(did) = job.download else { return };
            let p2p = match me.job_p2p(&job) {
                Ok(p) => p,
                Err(e) if job.group.is_some() => {
                    let _ = me.jobs.update(id, |j| {
                        if j.state == "running" {
                            j.state = "failed".into();
                            j.error = Some(format!("{e:#}"));
                            j.finished_ms = Some(now_ms());
                        }
                    });
                    return;
                }
                Err(_) => return,
            };
            if let Some(s) = p2p.download_stats(did) {
                let resumed = s.resumed_pieces;
                let _ = me.jobs.note(id, |j| j.resumed_pieces = j.resumed_pieces.max(resumed));
            }
            let st = p2p.wait_download(did).await;
            me.keep_stats(&p2p, id, did);
            // A group's node stopped under the download: this node left the group.
            let st = match me.left_group(&job, &p2p) {
                Some(why) => Err(anyhow!(why)),
                None => st.map_err(|e| anyhow!("{e}")),
            };
            match st {
                Ok(DownloadState::Complete) => {
                    // Saved as the rebuild starts.
                    let _ = me.jobs.note(id, |j| {
                        j.state = "rebuilding".into();
                        j.fetched_ms = Some(now_ms());
                    });
                    me.clone().spawn_rebuild(id);
                }
                Ok(DownloadState::Paused) => {
                    // `pause` marks the job itself; this is a job left running whose download was paused (a stop
                    // between the two), unless it was resumed since.
                    if transfers::still_paused(&p2p, did) {
                        let _ = me.jobs.update(id, |j| {
                            if j.state == "running" {
                                j.state = "paused".into();
                            }
                        });
                    }
                }
                Ok(other) => {
                    let why = match other {
                        DownloadState::Failed(e) => e,
                        s => jobs::state_text(&s).to_string(),
                    };
                    let _ = me.jobs.update(id, |j| {
                        if j.state == "running" {
                            j.state = "failed".into();
                            j.error = Some(why);
                            j.finished_ms = Some(now_ms());
                        }
                    });
                }
                Err(e) => {
                    let _ = me.jobs.update(id, |j| {
                        if j.state == "running" {
                            j.state = "failed".into();
                            j.error = Some(e.to_string());
                            j.finished_ms = Some(now_ms());
                        }
                    });
                }
            }
        });
    }

    /// Why the node of a group's job is not `p2p` any more: this node left the group (or was removed from it), which
    /// stopped the group's node.
    fn left_group(&self, job: &jobs::Job, p2p: &Arc<szn_net::Node>) -> Option<String> {
        let g = job.group.as_ref()?;
        let same = self.job_p2p(job).is_ok_and(|n| Arc::ptr_eq(&n, p2p));
        (!same).then(|| format!("this node left the group {}", g.name))
    }

    /// Keeps a download's counters in its job (they go when the download store forgets it), saved with the job's next
    /// change.
    fn keep_stats(&self, p2p: &szn_net::Node, id: u64, did: i64) {
        if let Some(s) = p2p.download_stats(did) {
            let _ = self.jobs.note(id, |j| {
                j.resumed_pieces = j.resumed_pieces.max(s.resumed_pieces);
                for (peer, ps) in &s.peers {
                    let e = j.sources.entry(peer_text(peer)).or_insert((0, 0));
                    e.0 = e.0.max(ps.pieces);
                    e.1 = e.1.max(ps.bytes);
                }
            });
        }
    }

    fn spawn_rebuild(self: Arc<Self>, id: u64) {
        let me = self.clone();
        self.spawn(async move {
            let m = me.clone();
            let cancel = Arc::new(AtomicBool::new(false));
            me.rebuilds.lock().unwrap_or_else(|e| e.into_inner()).insert(id, cancel.clone());
            let r = tokio::task::spawn_blocking(move || m.rebuild_now(id, cancel)).await;
            me.rebuilds.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            let err = match r {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(format!("{e:#}")),
                Err(e) => Some(e.to_string()),
            };
            if let Some(e) = err {
                let Ok(job) = me.jobs.update(id, |j| {
                    if j.state == "rebuilding" {
                        j.state = "failed".into();
                        j.error = Some(e.clone());
                        j.finished_ms = Some(now_ms());
                    }
                }) else {
                    return;
                };
                if job.state == "cancelled" {
                    // Cancelled while rebuilding: its pieces go, as for a download cancelled while fetching.
                    if let (Some(did), Ok(p2p)) = (job.download, me.job_p2p(&job)) {
                        me.keep_stats(&p2p, id, did);
                        if let Err(e) = p2p.cancel(did).await {
                            tracing::warn!("freeing download {did}: {e}");
                        }
                    }
                } else {
                    tracing::warn!("download {id}: {e}");
                }
            }
        });
    }

    /// Rebuilds a fetched release, indexes it, and frees the download store. Setting `cancel` stops the rebuild at
    /// its next step, having placed nothing.
    fn rebuild_now(&self, id: u64, cancel: Arc<AtomicBool>) -> Result<()> {
        let job = self.jobs.get(id).ok_or_else(|| anyhow!("no download {id}"))?;
        if job.state != "rebuilding" {
            bail!("download {id} was cancelled");
        }
        jobs::remove_staging(&job);
        let staging = szn_sys::staging::random_name(".szn-", "")?;
        let job = self.jobs.update(id, |j| {
            j.staging = Some(staging);
            j.rebuild_starts += 1;
        })?;
        let p2p = self.job_p2p(&job)?;
        // Tracks held when the download was planned and gone since are fetched first; that download goes once the
        // rebuild is over.
        let refetch = jobs::fetch_gone(&self.node, &self.rt, &p2p, &job, &cancel)?;
        let rebuilt = jobs::rebuild(&self.node, &job, &*self.rebuild_pieces, p2p.download_store(), cancel);
        if let Some(did) = refetch
            && let Err(e) = self.rt.block_on(p2p.cancel(did))
        {
            tracing::warn!("freeing download {did}: {e}");
        }
        let rebuilt = rebuilt?;
        // The library indexes the folders written to (one file of each: its folder, not below it), or the ZIP.
        let scan: Vec<PathBuf> = if job.zip {
            vec![rebuilt.path.clone()]
        } else {
            let mut dirs = HashSet::new();
            rebuilt
                .written
                .iter()
                .chain(&rebuilt.unchanged)
                .map(|p| job.out_dir.join(p))
                .filter(|p| dirs.insert(p.parent().map(Path::to_path_buf)))
                .collect()
        };
        if let Err(e) = self.node.library.scan_paths(&scan) {
            tracing::warn!("indexing {}: {e:#}", rebuilt.path.display());
        }
        if let Some(did) = job.download {
            self.keep_stats(&p2p, id, did);
            if let Err(e) = self.rt.block_on(p2p.cancel(did)) {
                tracing::warn!("freeing download {did}: {e}");
            }
        }
        // The pieces failed jobs of the release kept are not needed any more (this one used them).
        let same = |o: &jobs::Job| o.version == job.version && o.group_id() == job.group_id();
        self.free_failed(&self.jobs.all().into_iter().filter(same).collect::<Vec<_>>());
        self.jobs.update(id, |j| {
            j.state = "done".into();
            j.output = Some(rebuilt.path.clone());
            j.written = rebuilt.written.clone();
            j.unchanged = rebuilt.unchanged.clone();
            j.missing = rebuilt.missing.iter().map(|m| format!("{}: {}", m.path, m.what)).collect();
            j.notes = rebuilt.notes.clone();
            j.finished_ms = Some(now_ms());
        })?;
        if job.group.is_none() {
            p2p.announce_now();
        }
        tracing::info!("download {id} written to {}", rebuilt.path.display());
        Ok(())
    }

    /// Fetches a few blobs before a download is planned, waiting at most `wait`; the download is then freed (the
    /// blobs stay in the node's store).
    fn prefetch(&self, release: &Release, blobs: Vec<BlobSpec>, wait: Duration) {
        let Ok(p2p) = self.p2p() else { return };
        self.prefetch_on(&p2p, release, blobs, wait);
    }

    /// [`Net::prefetch`] on a given node (a group's for a group download).
    fn prefetch_on(&self, p2p: &szn_net::Node, release: &Release, blobs: Vec<BlobSpec>, wait: Duration) {
        let r = self.rt.block_on(async {
            let peers = p2p.connected().await.unwrap_or_default();
            let spec = DownloadSpec {
                label: format!("{} - {} (tags and pictures)", release.artist, release.title),
                version: Some(version_id(release)),
                tracks: Vec::new(),
                blobs,
                peers: peers.into_iter().map(|p| (p.peer, p.addrs)).collect(),
                preview: false,
            };
            let did = p2p.download(spec).await.map_err(|e| e.to_string())?;
            let st = tokio::time::timeout(wait, p2p.wait_download(did)).await;
            if let Err(e) = p2p.cancel(did).await {
                tracing::warn!("freeing download {did}: {e}");
            }
            match st {
                Ok(Ok(DownloadState::Complete)) => Ok(()),
                Ok(Ok(s)) => Err(format!("{s:?}")),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("timed out".to_string()),
            }
        });
        if let Err(e) = r {
            tracing::info!("fetching the tags or pictures of {} - {}: {e}", release.artist, release.title);
        }
    }

    /// The progress of the downloads of every node, by node (`None`: the public one) and download.
    fn live_progress(&self) -> HashMap<(Option<GroupId>, i64), Value> {
        let mut out = HashMap::new();
        for (group, p2p) in self.all_p2p() {
            for (id, v) in self.live_progress_of(&p2p) {
                out.insert((group, id), v);
            }
        }
        out
    }

    fn live_progress_of(&self, p2p: &szn_net::Node) -> HashMap<i64, Value> {
        let mut out = HashMap::new();
        let infos = self.rt.block_on(p2p.downloads()).unwrap_or_default();
        let now = std::time::Instant::now();
        for i in infos.into_iter().filter(|i| !i.preview) {
            let mut v = json!({
                "bytes_done": i.bytes_done, "bytes_total": i.bytes_total,
                "pieces_done": i.pieces_done, "pieces_total": i.pieces_total,
            });
            if let Some(s) = p2p.download_stats(i.id) {
                v["down_rate"] = json!(transfers::down_rate(&s, now));
                if matches!(i.state, DownloadState::Running) {
                    v["eta_secs"] = json!(transfers::eta_secs(&s, &i, now));
                    v["waiting"] = json!(s.waiting.map(|w| w.as_str()));
                }
                v["peers"] = json!(s.peers.values().filter(|p| p.pieces > 0).count());
                v["peak_peers"] = json!(s.peak_peers);
                v["resumed_pieces"] = json!(s.resumed_pieces);
                v["sources"] = s
                    .peers
                    .iter()
                    .map(|(p, ps)| json!({ "peer": peer_text(p), "pieces": ps.pieces, "bytes": ps.bytes }))
                    .collect();
            }
            out.insert(i.id, v);
        }
        out
    }
}

impl NetApi for Net {
    fn status(&self) -> Value {
        let Ok(p2p) = self.p2p() else { return json!({ "running": false }) };
        let me = p2p.peer_id();
        let (listen, connected, routing, reach) = self.rt.block_on(async {
            (
                p2p.listen_addrs().await.unwrap_or_default(),
                p2p.connected().await.unwrap_or_default(),
                p2p.routing_peers().await.unwrap_or(0),
                p2p.net_status().await.ok(),
            )
        });
        // A relay circuit listen address already ends with this node's ID.
        let listen: Vec<String> = listen
            .iter()
            .map(|a| if a.iter().last() == Some(Protocol::P2p(me)) { a.to_string() } else { format!("{a}/p2p/{me}") })
            .collect();
        let ann = p2p.announce_status().map(|a| {
            json!({
                "kept": a.plan.kept.len(), "dropped": a.plan.dropped.len(), "provided": a.provided.len(),
                "in_flight": a.in_flight,
            })
        });
        let s = p2p.serve_stats();
        let load = |x: &std::sync::atomic::AtomicU64| x.load(std::sync::atomic::Ordering::Relaxed);
        let running = self.jobs.all().iter().filter(|j| j.state == "running" || j.state == "rebuilding").count();
        json!({
            "running": true,
            "peer_id": me.to_string(),
            "listen": listen,
            "connected": connected.len(),
            "relayed_only": connected.iter().filter(|p| p.relayed_only).count(),
            "routing_peers": routing,
            "reach": reach,
            "announce": ann,
            "serving": {
                "pieces_served": load(&s.pieces_served), "busy_slots": load(&s.busy_slots),
                "busy_inbound": load(&s.busy_inbound), "inbound_failures": load(&s.inbound_failures),
                "refused_requests": s.refused_requests.load(std::sync::atomic::Ordering::Relaxed),
            },
            "last_sync": self.last_sync.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            "syncing": self.in_round.load(Ordering::Relaxed) > 0 || self.peer_syncs.busy(),
            "downloads_running": running,
            "network": self.network.view(&self.node.settings()),
        })
    }

    fn relay_only(&self) -> HashSet<PublicKey> {
        self.relay_only.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn peers(&self) -> Value {
        let Ok(p2p) = self.p2p() else { return json!({ "peers": [] }) };
        let peers = self.rt.block_on(p2p.connected()).unwrap_or_default();
        let list: Vec<Value> = peers
            .iter()
            .map(|p| {
                json!({
                    "peer": p.peer.to_string(),
                    "addrs": p.addrs.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                    "paths": p.paths,
                    "relayed_only": p.relayed_only,
                })
            })
            .collect();
        json!({ "peers": list })
    }

    fn connect(&self, addr: &str) -> Result<Value> {
        let a: Multiaddr = addr.parse().with_context(|| format!("not a multiaddr: {addr}"))?;
        let p2p = self.p2p()?;
        let peer = self.rt.block_on(p2p.connect(a)).map_err(|e| anyhow!("{addr}: {e}"))?;
        self.wake.notify_one();
        Ok(json!({ "peer": peer.to_string() }))
    }

    fn sync(&self) -> Result<Value> {
        let mut v = self.rt.block_on(self.sync_round())?;
        let mut groups = Vec::new();
        for (id, _) in self.groups.running() {
            let mut g = match self.groups.sync(&id) {
                Ok(r) => json!({ "peers": r["peers"], "stored": r["stored"] }),
                Err(e) => json!({ "peers": [], "stored": 0, "error": format!("{e:#}") }),
            };
            g["id"] = json!(id.to_hex());
            groups.push(g);
        }
        v["groups"] = json!(groups);
        Ok(v)
    }

    fn lookup(&self, pcm_ids: &[PcmId]) -> Value {
        match self.rt.block_on(self.lookup_async(pcm_ids.to_vec())) {
            Ok(v) => v,
            Err(e) => json!({ "error": format!("{e:#}") }),
        }
    }

    fn fetch(&self, release: &Release, blobs: Vec<(szn_model::BlobHash, u64)>, wait: Duration) {
        self.prefetch(release, blobs.into_iter().map(|(hash, size)| BlobSpec { hash, size }).collect(), wait);
    }

    fn get(&self, req: GetRequest) -> Result<Value> {
        let (job, release) = jobs::prepare(&self.node, &req)?;
        // A group download runs on the group's node, from its members only (SPEC §13).
        let p2p = self.job_p2p(&job)?;
        // The tags snapshot usually comes with the record (feed sync); without it the names come from the record's
        // fields, and the download fetches it.
        let mut tags = jobs::load_tags(&*self.node.store, &release)?;
        if tags.is_none()
            && let Some(f) = jobs::tags_to_read(&release)
        {
            self.prefetch_on(&p2p, &release, vec![BlobSpec { hash: f.blob, size: f.size }], PREFETCH_TAGS);
            tags = jobs::load_tags(&*self.node.store, &release)?;
        }
        let mut plan = jobs::plan(&self.node, job.clone(), &release, tags.as_ref())?;
        // Refused for space before anything is fetched or written, counting what the rebuild writes from what the
        // node holds (the whole release when it holds every track).
        if plan.spec.is_some() {
            szn_sys::vfs::create_dir_all(&job.out_dir)
                .with_context(|| format!("creating {}", job.out_dir.display()))?;
        }
        jobs::check_space(&self.node, &job.out_dir, plan.spec.as_ref(), plan.held_size, job.zip)?;
        if !plan.sizeless.is_empty() {
            // Embedded pictures whose size the record does not give: each fetched whole (at most 1 MiB); those not
            // found in time are listed as missing by the rebuild.
            let size = szn_net::limits::SMALL_BLOB_MAX;
            let specs = plan.sizeless.iter().map(|&hash| BlobSpec { hash, size }).collect();
            self.prefetch_on(&p2p, &release, specs, PREFETCH_PICTURES);
            plan = jobs::plan(&self.node, job, &release, tags.as_ref())?;
        }
        let mut job = plan.job;
        let held_size = plan.held_size;
        let me = self.self_arc()?;
        match plan.spec {
            None => {
                job.state = "rebuilding".into();
                let job = self.jobs.add(job)?;
                self.keep_record(&job);
                me.spawn_rebuild(job.id);
                Ok(jobs::job_json(&job, None))
            }
            Some(mut spec) => {
                szn_sys::vfs::create_dir_all(&job.out_dir)
                    .with_context(|| format!("creating {}", job.out_dir.display()))?;
                jobs::check_space(&self.node, &job.out_dir, Some(&spec), held_size, job.zip)?;
                let peers = self.rt.block_on(p2p.connected()).unwrap_or_default();
                spec.peers = peers.into_iter().map(|p| (p.peer, p.addrs)).collect();
                job.bytes_total = spec.estimate();
                let did = self.rt.block_on(p2p.download(spec)).map_err(jobs::download_error)?;
                job.download = Some(did);
                // This node left the group while the job was prepared: the download it started on the group's
                // stopped node goes, and the job fails as the group's other downloads did.
                if let Some(why) = self.left_group(&job, &p2p) {
                    self.free(&p2p, did);
                    job.download = None;
                    job.state = "failed".into();
                    job.error = Some(why);
                    job.finished_ms = Some(now_ms());
                }
                let job = self.jobs.add(job)?;
                self.keep_record(&job);
                me.spawn_waiter(job.id);
                Ok(jobs::job_json(&job, None))
            }
        }
    }

    fn downloads(&self) -> Value {
        let live = self.live_progress();
        let rates = self.upload_rates();
        let mut list: Vec<Value> = self
            .jobs
            .all()
            .iter()
            .rev()
            .map(|j| {
                let l = j
                    .download
                    .filter(|_| matches!(j.state.as_str(), "running" | "paused"))
                    .and_then(|d| live.get(&(j.group_id(), d)));
                let mut v = jobs::job_json(j, l);
                self.add_uploaded(j, &mut v, &rates);
                v
            })
            .collect();
        // Downloads `szn-net` has that no job knows (a `get` fetching tags or pictures before it starts; those left
        // from before the start are removed then).
        let known = self.known_downloads();
        for (key, v) in live {
            if !known.contains(&key) {
                let mut v = v.clone();
                v["download"] = json!(key.1);
                v["state"] = json!("orphaned");
                v["group"] = crate::private_groups::group_ref(&self.node, key.0.as_ref());
                list.push(v);
            }
        }
        json!({ "downloads": list })
    }

    fn cancel(&self, id: &str) -> Result<Value> {
        let id: u64 = id.parse().map_err(|_| anyhow!("{id}: not a download ID"))?;
        let job = self.jobs.get(id).ok_or_else(|| anyhow!("no download {id}"))?;
        match job.state.as_str() {
            "running" | "paused" | "rebuilding" => {}
            // The pieces it kept go.
            "failed" => {
                self.free_failed(std::slice::from_ref(&job));
                self.jobs.update(id, |j| j.state = "cancelled".into())?;
                return Ok(json!({ "cancelled": id }));
            }
            s => bail!("download {id} is {s}"),
        }
        let job = self.jobs.update(id, |j| {
            if matches!(j.state.as_str(), "running" | "paused" | "rebuilding") {
                j.state = "cancelled".into();
                j.finished_ms = Some(now_ms());
            }
        })?;
        if job.state != "cancelled" {
            bail!("download {id} is {}", job.state);
        }
        if let Some(cancel) = self.rebuilds.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            // The rebuild stops at its next step, removes its staging folder and places nothing; its pieces go then.
            cancel.store(true, Ordering::Relaxed);
            return Ok(json!({ "cancelled": id }));
        }
        if let Some(did) = job.download {
            let p2p = self.job_p2p(&job)?;
            self.keep_stats(&p2p, id, did);
            self.rt.block_on(p2p.cancel(did)).map_err(|e| anyhow!("{e}"))?;
        }
        Ok(json!({ "cancelled": id }))
    }

    fn mirror_changed(&self, _on: bool) {
        if let Ok(p) = self.p2p() {
            p.announce_now();
        }
    }

    fn changed(&self) {
        if let Ok(p) = self.p2p() {
            p.announce_now();
        }
        self.wake.notify_one();
    }

    fn group_start(&self, id: &GroupId) -> Result<()> {
        self.groups.start(id)
    }

    fn group_stop(&self, id: &GroupId) {
        // The node leaves the group: its downloads end, their pieces going with the group's folder.
        for j in self.jobs.all().into_iter().filter(|j| j.group_id() == Some(*id) && !j.finished()) {
            let _ = self.jobs.update(j.id, |j| {
                if !j.finished() {
                    let name = j.group.as_ref().map(|g| g.name.as_str()).unwrap_or_default();
                    j.error = Some(format!("this node left the group {name}"));
                    j.state = "failed".into();
                    j.finished_ms = Some(now_ms());
                }
            });
            if let Some(cancel) = self.rebuilds.lock().unwrap_or_else(|e| e.into_inner()).get(&j.id) {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        self.groups.stop(id);
    }

    fn group_changed(&self, id: &GroupId) {
        self.groups.wake(id);
    }

    fn group_view(&self, id: &GroupId) -> Option<crate::private_groups::GroupNetView> {
        self.groups.view(id)
    }

    fn group_sync(&self, id: &GroupId) -> Result<Value> {
        self.groups.sync(id)
    }

    fn shutdown(&self) {
        // The tasks waiting on downloads go before the nodes stop: a download stopped by a stop is not a failure, and
        // its job is picked up at the next start.
        let _ = self.stop.send(true);
        for t in self.tasks.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            t.abort();
        }
        // Rebuilds stop at their next step (removing their staging folders); an orderly stop does not count as one
        // of the runs cut short, so they start again at the next start.
        for (&id, cancel) in self.rebuilds.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            cancel.store(true, Ordering::Relaxed);
            let _ = self.jobs.update(id, |j| {
                if j.state == "rebuilding" {
                    j.rebuild_starts = j.rebuild_starts.saturating_sub(1);
                }
            });
        }
        self.groups.stop_all();
        let Some(mut p2p) = self.p2p.write().unwrap_or_else(|e| e.into_inner()).take() else { return };
        // Tasks just aborted may still hold the node for a moment.
        for _ in 0..50 {
            match Arc::try_unwrap(p2p) {
                Ok(n) => {
                    self.rt.block_on(n.shutdown());
                    return;
                }
                Err(back) => {
                    p2p = back;
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        tracing::warn!("the network did not stop cleanly");
    }
}

impl Net {
    fn self_arc(&self) -> Result<Arc<Self>> {
        self.me.get().and_then(|w| w.upgrade()).ok_or_else(|| anyhow!("the network has stopped"))
    }

    /// The downloads the jobs know, by node (`None`: the public one).
    fn known_downloads(&self) -> HashSet<(Option<GroupId>, i64)> {
        self.jobs.all().iter().filter_map(|j| Some((j.group_id(), j.download?))).collect()
    }

    /// Deletes a download and its pieces (those another download shares stay).
    fn free(&self, p2p: &szn_net::Node, did: i64) {
        if let Err(e) = self.rt.block_on(p2p.cancel(did)) {
            tracing::warn!("freeing download {did}: {e}");
        }
    }

    /// At start: deletes the downloads of every node that no job knows (SPEC §10), those of jobs that ended before
    /// the stop (finished jobs are not kept) or whose job was lost; `szn-net` removes previews itself.
    fn remove_unknown_downloads(&self) {
        let known = self.known_downloads();
        for (group, p2p) in self.all_p2p() {
            let store = p2p.download_store().clone();
            let ids = match store.ids(None) {
                Ok(ids) => ids,
                Err(e) => {
                    tracing::warn!("listing the downloads: {e}");
                    continue;
                }
            };
            for did in ids.into_iter().filter(|d| !known.contains(&(group, *d))) {
                if store.spec(did).ok().flatten().is_some_and(|s| s.preview) {
                    continue;
                }
                tracing::info!("download {did}: no job has it; its pieces are deleted");
                self.free(&p2p, did);
            }
        }
    }

    /// Deletes the downloads the `failed` jobs kept: a failed job keeps its pieces while it is listed (SPEC §10: a new
    /// `get` of the release uses them), until it is cleared or cancelled, or a new `get` of the release is done. A
    /// download another job has stays. Runs on a blocking thread.
    fn free_failed(&self, failed: &[jobs::Job]) {
        let all = self.jobs.all();
        for j in failed.iter().filter(|j| j.state == "failed") {
            let Some(did) = j.download else { continue };
            if all.iter().any(|o| o.id != j.id && o.group_id() == j.group_id() && o.download == Some(did)) {
                continue;
            }
            // A group left took its downloads with its folder.
            let Ok(p2p) = self.job_p2p(j) else { continue };
            // The job's own download: the node of a group joined again numbers its downloads anew.
            let spec = p2p.download_store().spec(did).ok().flatten();
            if spec.is_some_and(|s| !s.preview && s.version.is_some_and(|v| v.to_hex() == j.version)) {
                self.free(&p2p, did);
            }
        }
    }

    /// Marks the record a download starts from as acted on by the user: it stays when its author leaves the
    /// replicated feeds, or the unknown-author cache (SPEC §6, §9).
    fn keep_record(&self, job: &jobs::Job) {
        let kept = job.record.parse::<EntryId>().map_err(|_| anyhow!("bad record ID")).and_then(|id| {
            self.node.store.keep(&id)?;
            Ok(())
        });
        if let Err(e) = kept {
            tracing::warn!("download {}: keeping its record: {e:#}", job.id);
        }
    }
}
