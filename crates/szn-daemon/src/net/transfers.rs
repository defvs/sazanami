//! Downloads in detail, pausing and resuming them, uploads and transfer rates (SPEC §10, Downloads and Uploads): the
//! network side of [`NetTransfers`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use libp2p::PeerId;
use serde_json::{Value, json};
use szn_audio::pcm::{PIECE_LEN, piece_count};
use szn_model::{BlobHash, BlobStore, EntryId, PcmId, Release, VersionId};
use szn_net::{ContentProgress, DownloadInfo, DownloadState, DownloadStats};

use super::jobs::{self, Job};
use super::{Net, peer_text};
use crate::api::transfers::{Arriving, NetTransfers, PreviewRequest};
use crate::config::Config;
use crate::state::now_ms;

/// A track or blob ID in hex.
fn content_id(h: &str) -> Option<[u8; 32]> {
    hex::decode(h).ok().and_then(|b| b.try_into().ok())
}

/// An upload stays listed this long after its last piece (a peer fetching again later starts a new one).
pub const UPLOAD_KEPT: Duration = szn_net::UPLOAD_GAP;

/// An upload whose last piece is more recent than this is `uploading` (else `idle`).
const UPLOADING: Duration = Duration::from_secs(5);

fn job_id(id: &str) -> Result<u64> {
    id.parse().map_err(|_| anyhow!("{id}: not a download ID"))
}

/// The ID of an upload's row: its version, or the peer when the peer named none.
fn upload_key(u: &szn_net::Upload) -> String {
    match u.version {
        Some(v) => v.to_hex(),
        None => format!("peer-{}", u.peer),
    }
}

/// Unix ms of an instant in the past.
fn instant_ms(now: Instant, t: Instant) -> u64 {
    now_ms().saturating_sub(now.saturating_duration_since(t).as_millis() as u64)
}

/// Bytes per second received for a download, all peers.
pub(super) fn down_rate(s: &DownloadStats, now: Instant) -> u64 {
    s.peers.values().map(|p| p.meter.rate(now)).sum()
}

/// Seconds left: the `S` bytes left, at the ratio of bytes received to `S` bytes verified so far, at the current
/// rate. `None` before any piece is verified or when nothing arrives.
pub(super) fn eta_secs(s: &DownloadStats, i: &DownloadInfo, now: Instant) -> Option<u64> {
    let rate = down_rate(s, now);
    let bytes: u64 = s.peers.values().map(|p| p.bytes).sum();
    let received: u64 = s.peers.values().map(|p| p.received).sum();
    if rate == 0 || bytes == 0 {
        return None;
    }
    let left = i.bytes_total.saturating_sub(i.bytes_done) as f64 * received as f64 / bytes as f64;
    Some((left / rate as f64).ceil() as u64)
}

/// Where the pieces of one track or blob of a download are: one mark per piece.
struct Marks {
    size: u64,
    marks: Vec<u8>,
}

impl Marks {
    fn done_bytes(&self) -> u64 {
        self.marks
            .iter()
            .enumerate()
            .filter(|(_, m)| **m == b'H')
            .map(|(k, _)| PIECE_LEN.min(self.size - k as u64 * PIECE_LEN))
            .sum()
    }
}

impl Net {
    /// The listing row of one job, with its progress while it runs or is paused.
    fn job_row(&self, j: &Job) -> Value {
        let live = j.download.filter(|_| matches!(j.state.as_str(), "running" | "paused")).and_then(|d| {
            let mut l = self.live_progress();
            l.remove(&(j.group_id(), d))
        });
        let mut v = jobs::job_json(j, live.as_ref());
        self.add_uploaded(j, &mut v, &self.upload_rates());
        v
    }

    /// Upload rates per version (hex).
    pub(super) fn upload_rates(&self) -> HashMap<String, u64> {
        let mut out = HashMap::new();
        for (_, p2p) in self.all_p2p() {
            for u in p2p.uploads(UPLOAD_KEPT) {
                if let Some(v) = u.version {
                    *out.entry(v.to_hex()).or_insert(0) += u.rate;
                }
            }
        }
        out
    }

    /// `up_rate` and `uploaded` of a job: what peers fetch of its version, and the bytes of its tracks and blobs
    /// served since the node started.
    pub(super) fn add_uploaded(&self, j: &Job, v: &mut Value, rates: &HashMap<String, u64>) {
        let Ok(p2p) = self.job_p2p(j) else { return };
        let ids: Vec<[u8; 32]> = j.contents.iter().filter_map(|h| content_id(h)).collect();
        v["uploaded"] = json!(p2p.sent_of(&ids));
        v["up_rate"] = json!(rates.get(&j.version).copied().unwrap_or(0));
    }

    /// The upload rows of one node (`group`: the group it runs for), into `rows`.
    fn uploads_of(
        &self,
        p2p: &szn_net::Node,
        group: Option<szn_model::GroupId>,
        now: Instant,
        rows: &mut Vec<(Instant, Value)>,
    ) {
        let connected: HashMap<PeerId, String> = self
            .rt
            .block_on(p2p.connected())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| p.addrs.first().map(|a| (p.peer, a.to_string())))
            .collect();
        let mut groups: BTreeMap<String, Vec<szn_net::Upload>> = BTreeMap::new();
        for u in p2p.uploads(UPLOAD_KEPT) {
            groups.entry(upload_key(&u)).or_default().push(u);
        }
        for (key, list) in groups {
            let version = list[0].version;
            let release = version.and_then(|v| self.upload_release(&v));
            let mut tracks: HashSet<[u8; 32]> = list.iter().flat_map(|u| u.tracks.iter().copied()).collect();
            let blobs: HashSet<[u8; 32]> = list.iter().flat_map(|u| u.blobs.iter().copied()).collect();
            if tracks.is_empty() && blobs.is_empty() {
                // The peer named nothing: what it fetched.
                let release_tracks: HashSet<[u8; 32]> = release
                    .iter()
                    .flat_map(|(_, r)| r.discs.iter().flat_map(|d| &d.tracks).map(|t| t.pcm_id.0))
                    .collect();
                tracks =
                    list.iter().flat_map(|u| &u.fetched).filter(|id| release_tracks.contains(*id)).copied().collect();
            }
            let (what, size, rel) = match &release {
                Some((record, r)) => {
                    let all: Vec<&szn_model::Track> = r.discs.iter().flat_map(|d| &d.tracks).collect();
                    let size: u64 = all
                        .iter()
                        .filter(|t| tracks.contains(&t.pcm_id.0))
                        .map(|t| {
                            t.orig.map_or_else(
                                || t.frames * u64::from(t.channels) * u64::from(t.bits.div_ceil(8)) * 6 / 10,
                                |o| o.size,
                            )
                        })
                        .sum::<u64>()
                        + r.files.iter().filter(|f| blobs.contains(&f.blob.0)).map(|f| f.size).sum::<u64>();
                    let what = if all.iter().all(|t| tracks.contains(&t.pcm_id.0)) { "release" } else { "tracks" };
                    (what, Some(size), json!({ "id": record.to_hex(), "title": r.title, "artist": r.artist }))
                }
                None => ("tracks", None, Value::Null),
            };
            let last = list.iter().map(|u| u.last).max().unwrap_or(now);
            let peers: Vec<Value> = list
                .iter()
                .map(|u| {
                    let address = connected
                        .get(&u.peer)
                        .cloned()
                        .or_else(|| p2p.addresses_of(&u.peer).first().map(|a| a.to_string()));
                    json!({
                        "peer": peer_text(&u.peer), "address": address, "key": null, "name": null,
                        "pieces": u.pieces, "sent": u.bytes, "up_rate": u.rate,
                        "last_ms": instant_ms(now, u.last),
                    })
                })
                .collect();
            rows.push((
                last,
                json!({
                    "id": match group { Some(g) => format!("{}-{key}", g.to_hex()), None => key },
                    "group": crate::private_groups::group_ref(&self.node, group.as_ref()), "version": version.map(|v| v.to_hex()), "release": rel, "what": what,
                    "tracks": tracks.len(), "files": blobs.len(), "size": size,
                    "sent": list.iter().map(|u| u.bytes).sum::<u64>(),
                    "up_rate": list.iter().map(|u| u.rate).sum::<u64>(),
                    "state": if now.saturating_duration_since(last) < UPLOADING { "uploading" } else { "idle" },
                    "peers": peers,
                    "started_ms": instant_ms(now, list.iter().map(|u| u.first).min().unwrap_or(now)),
                    "last_ms": instant_ms(now, last),
                }),
            ));
        }
    }

    /// Where each piece of a job's download is, per track and blob, in the order they are fetched.
    fn marks(&self, j: &Job) -> Result<Vec<([u8; 32], bool, Marks)>> {
        let Some(did) = j.download else { return Ok(Vec::new()) };
        let p2p = self.job_p2p(j)?;
        let ds = p2p.download_store();
        let fetched = matches!(j.state.as_str(), "rebuilding" | "done");
        let contents: Vec<([u8; 32], bool, u64)> = match ds.spec(did)? {
            Some(spec) => spec
                .tracks
                .iter()
                .map(|t| (t.shape.pcm_id.0, true, t.shape.s_len()))
                .chain(spec.blobs.iter().map(|b| (b.hash.0, false, b.size)))
                .collect(),
            // The pieces of a finished download are deleted with its spec.
            None if fetched && j.content_sizes.len() == j.contents.len() => j
                .contents
                .iter()
                .zip(&j.content_sizes)
                .enumerate()
                .filter_map(|(i, (h, &size))| Some((content_id(h)?, i < j.tracks_fetched, size)))
                .collect(),
            None => return Ok(Vec::new()),
        };
        // A paused download asks for nothing: pieces it was asking for when paused are missing.
        let asking = j.state == "running";
        let stats = p2p.download_stats(did);
        let live: HashMap<[u8; 32], &ContentProgress> =
            stats.iter().flat_map(|s| &s.contents).map(|c| (c.id, c)).collect();
        let mut out = Vec::new();
        for (id, track, size) in contents {
            let n = piece_count(size) as usize;
            let marks = if fetched {
                vec![b'H'; n]
            } else if let Some(c) = live.get(&id) {
                let whole = c.done.len() == 1 && n == 1;
                (0..n)
                    .map(|k| {
                        let done = c.done.get(k).copied().unwrap_or(whole && c.done[0]);
                        if done {
                            b'H'
                        } else if asking && c.in_flight.contains(&(k as u32)) {
                            b'A'
                        } else {
                            b'M'
                        }
                    })
                    .collect()
            } else if !track && self.node.store.size(&BlobHash(id))?.is_some() {
                vec![b'H'; n]
            } else {
                let v = ds.verified(&id)?;
                (0..n).map(|k| if v.contains(&(k as u32)) { b'H' } else { b'M' }).collect()
            };
            out.push((id, track, Marks { size, marks }));
        }
        Ok(out)
    }

    /// The files of a job: what each is, its estimated size, the bytes of it there, and its state.
    fn job_files(&self, j: &Job, marks: &[([u8; 32], bool, Marks)]) -> Result<Vec<Value>> {
        let record: EntryId = j.record.parse().map_err(|_| anyhow!("bad record ID"))?;
        let Some((_, _, release)) = crate::show::release(&self.node, &record)? else { return Ok(Vec::new()) };
        let tags = jobs::load_tags(&*self.node.store, &release)?;
        let opts = jobs::options(&self.node, j, &record, &release)?;
        let planned = szn_audio::rebuild::plan_files(&release, tags.as_ref(), &opts)?;
        let tracks: BTreeMap<PcmId, &szn_model::Track> =
            release.discs.iter().flat_map(|d| &d.tracks).map(|t| (t.pcm_id, t)).collect();
        let by_id: HashMap<[u8; 32], &Marks> = marks.iter().map(|(id, _, m)| (*id, m)).collect();
        let written: HashSet<&str> = j.written.iter().chain(&j.unchanged).map(String::as_str).collect();
        let mut out = Vec::new();
        for f in &planned.files {
            let size = jobs::file_size(f, &tracks);
            let ids: Vec<[u8; 32]> = f.tracks.iter().map(|p| p.0).chain(f.blob.map(|(h, _)| h.0)).collect();
            let (state, done) = match j.state.as_str() {
                "done" if written.contains(f.path.as_str()) => ("written", size),
                "done" | "failed" | "cancelled" => ("missing", 0),
                "rebuilding" => ("held", size),
                _ => {
                    // Contents not fetched are held.
                    let (mut have, mut all, mut moving) = (0u64, 0u64, false);
                    for id in &ids {
                        if let Some(m) = by_id.get(id) {
                            have += m.done_bytes();
                            all += m.size;
                            moving |= m.marks.contains(&b'A');
                        }
                    }
                    let done = if all == 0 { size } else { (size as f64 * have as f64 / all as f64) as u64 };
                    let state = if have == all {
                        "held"
                    } else if have > 0 || moving {
                        "arriving"
                    } else {
                        "waiting"
                    };
                    (state, done)
                }
            };
            out.push(json!({ "path": f.path, "size": size, "done": done, "state": state }));
        }
        Ok(out)
    }

    /// The peers of a job: those it receives from, and those that fetch its version from this node.
    fn job_peers(&self, j: &Job) -> Result<Vec<Value>> {
        let p2p = self.job_p2p(j)?;
        let now = Instant::now();
        let connected: HashMap<PeerId, String> = self
            .rt
            .block_on(p2p.connected())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| p.addrs.first().map(|a| (p.peer, a.to_string())))
            .collect();
        let address =
            |p: &PeerId| connected.get(p).cloned().or_else(|| p2p.addresses_of(p).first().map(|a| a.to_string()));
        let mut peers: BTreeMap<String, Value> = BTreeMap::new();
        let row = |p: &PeerId, pieces: u64, down: u64| {
            json!({
                "peer": peer_text(p), "address": address(p), "key": null, "name": null, "pieces": pieces,
                "down_rate": down, "up_rate": 0,
            })
        };
        match j.download.and_then(|d| p2p.download_stats(d)) {
            Some(s) => {
                for (p, ps) in &s.peers {
                    if ps.pieces > 0 || ps.received > 0 {
                        let mut r = row(p, ps.pieces, ps.meter.rate(now));
                        r["dropped"] = json!(ps.dropped);
                        peers.insert(peer_text(p), r);
                    }
                }
            }
            None => {
                for (p, (pieces, _)) in &j.sources {
                    if let Ok(peer) = p.parse::<PeerId>()
                        && *pieces > 0
                    {
                        peers.insert(p.clone(), row(&peer, *pieces, 0));
                    }
                }
            }
        }
        for u in p2p.uploads(UPLOAD_KEPT) {
            if u.version.map(|v| v.to_hex()).as_deref() != Some(j.version.as_str()) {
                continue;
            }
            let r = peers.entry(peer_text(&u.peer)).or_insert_with(|| row(&u.peer, 0, 0));
            r["up_rate"] = json!(r["up_rate"].as_u64().unwrap_or(0) + u.rate);
        }
        Ok(peers.into_values().collect())
    }

    /// A release row for an upload: its record, title and artist.
    fn upload_release(&self, v: &VersionId) -> Option<(EntryId, Release)> {
        let record = crate::show::best_record(&self.node, v).ok().flatten()?;
        let (_, _, r) = crate::show::release(&self.node, &record).ok().flatten()?;
        Some((record, r))
    }
}

impl NetTransfers for Net {
    fn job(&self, id: &str) -> Result<Value> {
        let id = job_id(id)?;
        let j = self.jobs.get(id).ok_or_else(|| anyhow!("no download {id}"))?;
        let mut v = self.job_row(&j);
        let marks = self.marks(&j)?;
        v["files"] = json!(self.job_files(&j, &marks)?);
        v["peers"] = json!(self.job_peers(&j)?);
        let map: Vec<u8> = marks.iter().flat_map(|(_, _, m)| m.marks.iter().copied()).collect();
        v["pieces"] = json!({
            "size": PIECE_LEN, "total": map.len(), "held": map.iter().filter(|m| **m == b'H').count(),
            "map": String::from_utf8(map).unwrap_or_default(),
        });
        Ok(v)
    }

    fn pause(&self, id: &str) -> Result<Value> {
        let id = job_id(id)?;
        let j = self.jobs.get(id).ok_or_else(|| anyhow!("no download {id}"))?;
        match j.state.as_str() {
            "running" => {}
            "paused" => return Ok(self.job_row(&j)),
            "rebuilding" => bail!("download {id} is being written to its folder; it can no longer be paused"),
            s => bail!("download {id} is {s}"),
        }
        let did = j.download.ok_or_else(|| anyhow!("download {id} has nothing to fetch"))?;
        let p2p = self.job_p2p(&j)?;
        self.rt.block_on(p2p.pause(did)).map_err(|e| anyhow!("{e}"))?;
        self.keep_stats(&p2p, id, did);
        let j = self.jobs.update(id, |j| {
            if j.state == "running" {
                j.state = "paused".into();
            }
        })?;
        Ok(self.job_row(&j))
    }

    fn resume(&self, id: &str) -> Result<Value> {
        let id = job_id(id)?;
        let j = self.jobs.get(id).ok_or_else(|| anyhow!("no download {id}"))?;
        match j.state.as_str() {
            "paused" => {}
            "running" => return Ok(self.job_row(&j)),
            s => bail!("download {id} is {s}"),
        }
        let did = j.download.ok_or_else(|| anyhow!("download {id} has nothing to fetch"))?;
        let p2p = self.job_p2p(&j)?;
        self.rt.block_on(p2p.resume(did)).map_err(|e| anyhow!("{e}"))?;
        let j = self.jobs.update(id, |j| j.state = "running".into())?;
        self.self_arc()?.spawn_waiter(id);
        Ok(self.job_row(&j))
    }

    fn clear(&self) -> Result<Value> {
        let gone = self.jobs.clear()?;
        self.free_failed(&gone);
        Ok(json!({ "cleared": gone.len() }))
    }

    fn uploads(&self) -> Value {
        let now = Instant::now();
        let mut rows: Vec<(Instant, Value)> = Vec::new();
        for (group, p2p) in self.all_p2p() {
            self.uploads_of(&p2p, group, now, &mut rows);
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        json!({ "uploads": rows.into_iter().map(|r| r.1).collect::<Vec<_>>() })
    }

    fn rates(&self) -> Value {
        let all = self.jobs.all();
        let count = |states: &[&str]| all.iter().filter(|j| states.contains(&j.state.as_str())).count();
        // Every node: the public one and the groups'.
        let (mut down, mut up, mut uploading) = (0u64, 0u64, 0usize);
        let now = Instant::now();
        for (_, p2p) in self.all_p2p() {
            let infos = self.rt.block_on(p2p.downloads()).unwrap_or_default();
            down += infos.iter().filter_map(|i| p2p.download_stats(i.id)).map(|s| down_rate(&s, now)).sum::<u64>();
            uploading += p2p.uploads(UPLOADING).iter().map(upload_key).collect::<HashSet<String>>().len();
            up += p2p.upload_rate();
        }
        json!({
            "down_rate": down, "up_rate": up,
            "jobs": {
                "running": count(&["running", "rebuilding"]), "paused": count(&["paused"]), "done": count(&["done"]),
                "failed": count(&["failed"]), "cancelled": count(&["cancelled"]), "uploading": uploading,
            },
        })
    }

    fn settings_changed(&self, old: &Config, new: &Config) {
        if (old.upload_slots, old.upload_rate) != (new.upload_slots, new.upload_rate) {
            for (_, p2p) in self.all_p2p() {
                p2p.set_upload_limits(new.upload_slots as usize, (new.upload_rate > 0).then_some(new.upload_rate));
            }
        }
        if (old.sync_interval_secs, old.metered_sync_interval_secs)
            != (new.sync_interval_secs, new.metered_sync_interval_secs)
        {
            self.wake.notify_one();
        }
        super::phone::settings_changed(self, old, new);
    }

    fn preview(&self, req: PreviewRequest) -> Result<Value> {
        self.preview_start(req)
    }

    fn preview_stop(&self) -> Value {
        json!({ "stopped": self.preview_stop_all() })
    }

    fn arriving(&self, pcm: &PcmId) -> Option<Arriving> {
        self.preview_arriving(pcm)
    }
}

/// Whether a download `szn-net` reports paused is still paused in its store (not resumed since).
pub(super) fn still_paused(p2p: &szn_net::Node, did: i64) -> bool {
    p2p.download_store().info(did).ok().flatten().is_some_and(|i| matches!(i.state, DownloadState::Paused))
}
