//! `szn get` and `szn downloads` (SPEC §10, Downloads and Rebuilding the release): a download job fetches what the
//! node lacks of a record (tracks not in the library, files not held) through `szn-net`, then rebuilds the release
//! into the download folder, adds it to the library and frees the download store.
//!
//! Unfinished jobs (running, paused, rebuilding) are kept in `<data dir>/downloads.json`, so that a restarted daemon
//! picks up the downloads `szn-net` resumes (a paused one stays paused); finished ones (done, failed, cancelled) are
//! kept in memory only, until `POST /api/downloads/clear` or the next start. A failed job keeps its download's pieces
//! (a new `get` of the release uses them) until then, or until it is cancelled or a new `get` of the release is done;
//! the daemon deletes the downloads no job knows when it starts.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use szn_audio::naming::Template;
use szn_audio::rebuild::{Extras, Layout, Options, PieceAudioSource, TrackAudio};
use szn_model::{
    BlobHash, BlobStore, ContentId, EntryId, FileRole, OutboardSlice, OutboardStore, PcmFormat, PcmId, Release,
    ReleaseFile, TAGS_SNAPSHOT_MAX, TagsSnapshot, TrackShape, version_id,
};
use szn_net::dstore::DownloadStore;
use szn_net::{BlobSpec, DownloadError, DownloadSpec, DownloadState, TrackSpec};
use szn_store::Resolved;

use crate::api::GetRequest;
use crate::show;
use crate::state::{Node, now_ms};

/// One `szn get`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Job {
    /// The job's ID (what `szn downloads` shows).
    pub id: u64,
    /// The `szn-net` download, when something had to be fetched.
    pub download: Option<i64>,
    /// The record rebuilt from.
    pub record: String,
    /// Its version.
    pub version: String,
    /// `<artist> - <title>`.
    pub title: String,
    /// Where the release goes.
    pub out_dir: PathBuf,
    /// `--zip`.
    #[serde(deserialize_with = "null_false")]
    pub zip: bool,
    /// `--layout image`.
    pub image: bool,
    /// `--apply-corrections`.
    pub apply_corrections: bool,
    /// `--replace`.
    pub replace: bool,
    /// The name template (`--name` or the `download_name` setting); `None`: the original layout.
    #[serde(default)]
    pub name: Option<String>,
    /// The tracks chosen (disc, number); empty: all of them.
    #[serde(default)]
    pub chosen: Vec<(u32, u32)>,
    /// `--extras` / `--no-extras` or the `download_extras` setting: `auto`, `none`, `all` or kinds.
    #[serde(default = "auto")]
    pub extras: String,
    /// `--skip` patterns.
    #[serde(default)]
    pub skip: Vec<String>,
    /// `--embed-cover` or the `download_embed_cover` setting.
    #[serde(default)]
    pub embed_cover: bool,
    /// `running` (fetching), `paused`, `rebuilding`, `done`, `failed`, `cancelled`.
    pub state: String,
    /// The folder or ZIP written.
    pub output: Option<PathBuf>,
    /// Why it failed.
    pub error: Option<String>,
    /// The files written, below `out_dir` (for a ZIP: its members).
    #[serde(default)]
    pub written: Vec<String>,
    /// Files that were there with the same bytes and were left as they were.
    #[serde(default)]
    pub unchanged: Vec<String>,
    /// What the rebuild could not write.
    pub missing: Vec<String>,
    /// What the user should know about the rebuild.
    pub notes: Vec<String>,
    /// Tracks to write, and those fetched.
    pub tracks: usize,
    /// See `tracks`.
    pub tracks_fetched: usize,
    /// Extras to write, and files fetched (extras, the tags snapshot, pictures to embed).
    pub files: usize,
    /// See `files`.
    pub files_fetched: usize,
    /// Bytes to fetch.
    pub bytes_total: u64,
    /// When it started and ended, Unix ms.
    pub started_ms: u64,
    /// See `started_ms`.
    pub finished_ms: Option<u64>,
    /// When the fetch ended, Unix ms.
    pub fetched_ms: Option<u64>,
    /// Pieces found verified in the download store when the download was resumed after a restart.
    pub resumed_pieces: u64,
    /// Per peer: pieces and bytes received (kept when the download ends).
    pub sources: BTreeMap<String, (u64, u64)>,
    /// The size of the release written: estimated from the record until it is written (the tracks' `orig.size` for
    /// a file of one track, else 0.6 × its PCM bytes; the files' sizes), then the bytes written.
    #[serde(default)]
    pub size: u64,
    /// The tracks and blobs fetched (hex), for the bytes of them served to others.
    #[serde(default)]
    pub contents: Vec<String>,
    /// Their sizes (a track's `S` bytes, a blob's bytes), for the pieces map of a job whose pieces are gone.
    #[serde(default)]
    pub content_sizes: Vec<u64>,
    /// The tracks of the release.
    #[serde(default)]
    pub release_tracks: usize,
    /// The staging folder (its name in `out_dir`) of the rebuild running or last started: one left by a run that did
    /// not end (the daemon died) is removed before the next.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging: Option<String>,
    /// Rebuild runs started and not ended (an orderly stop does not count): at [`REBUILD_STARTS`], a job found
    /// `rebuilding` at start fails instead of starting again.
    #[serde(default)]
    pub rebuild_starts: u32,
    /// The private group whose record it is rebuilt from (SPEC §13): it runs on the group's node, into the group's
    /// folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<JobGroup>,
}

/// The group of a group download.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobGroup {
    /// The group's ID, hex.
    pub id: String,
    /// Its name.
    pub name: String,
}

impl Job {
    /// The group's ID of a group download.
    pub fn group_id(&self) -> Option<szn_model::GroupId> {
        self.group.as_ref().and_then(|g| g.id.parse().ok())
    }
}

/// Rebuild runs of a job that may be cut short by the daemon dying before it fails for good (SPEC §10).
pub const REBUILD_STARTS: u32 = 2;

impl Job {
    /// Whether the job has ended (done, failed or cancelled).
    pub fn finished(&self) -> bool {
        matches!(self.state.as_str(), "done" | "failed" | "cancelled")
    }
}

/// Jobs written when `zip` could be `null`.
fn null_false<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(Option::<bool>::deserialize(d)?.unwrap_or(false))
}

fn auto() -> String {
    "auto".into()
}

/// The jobs: unfinished ones persisted, finished ones in memory.
pub struct Jobs {
    path: PathBuf,
    list: Mutex<Vec<Job>>,
    next: std::sync::atomic::AtomicU64,
    /// Saved changes, counted while `list` is held, so that a higher count saves a later list.
    changes: std::sync::atomic::AtomicU64,
    /// The count of the list on disk, held while it is written: writes go in order, outside `list`'s lock, and a
    /// change that a later write already holds is not written again.
    saved: Mutex<u64>,
}

impl Jobs {
    /// Loads `downloads.json` (finished jobs a previous version kept there are left out). A file that cannot be read
    /// as jobs (cut short by a crash of the system) is moved aside to `downloads.json.bad`, and the jobs start empty.
    #[allow(clippy::disallowed_methods, reason = "the data folder")]
    pub fn open(path: PathBuf) -> Result<Self> {
        let mut list: Vec<Job> = match std::fs::read(&path) {
            Ok(b) => match serde_json::from_slice(&b) {
                Ok(list) => list,
                Err(e) => {
                    let aside = path.with_extension("json.bad");
                    std::fs::rename(&path, &aside).with_context(|| format!("moving {} aside", path.display()))?;
                    tracing::warn!(
                        "{} could not be read ({e}): moved to {}; the downloads it listed are not shown",
                        path.display(),
                        aside.display()
                    );
                    Vec::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        list.retain(|j| !j.finished());
        let next = list.iter().map(|j| j.id).max().unwrap_or(0) + 1;
        Ok(Self { path, list: Mutex::new(list), next: next.into(), changes: 0.into(), saved: Mutex::new(0) })
    }

    /// Writes the unfinished jobs as `list` holds them: a temporary file, synced, then renamed over `downloads.json`
    /// (a power cut leaves the old list or the new one, whole). The lock of `list` is let go first, so that readers do
    /// not wait on the disk. Returns once this list, or a later one, is on disk.
    #[allow(clippy::disallowed_methods, reason = "the data folder")]
    fn save(&self, list: std::sync::MutexGuard<'_, Vec<Job>>) -> Result<()> {
        use std::io::Write;
        use std::sync::atomic::Ordering::SeqCst;
        let n = self.changes.fetch_add(1, SeqCst) + 1;
        let keep: Vec<&Job> = list.iter().filter(|j| !j.finished()).collect();
        let bytes = serde_json::to_vec_pretty(&keep)?;
        drop(list);
        let mut saved = self.saved.lock().unwrap_or_else(|e| e.into_inner());
        if *saved >= n {
            return Ok(());
        }
        let tmp = self.path.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &self.path)?;
        *saved = n;
        Ok(())
    }

    /// Adds a job, giving it the next ID.
    pub fn add(&self, mut job: Job) -> Result<Job> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        job.id = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        list.push(job.clone());
        self.save(list)?;
        Ok(job)
    }

    /// Drops the finished jobs; returns them.
    pub fn clear(&self) -> Result<Vec<Job>> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let (gone, kept): (Vec<Job>, Vec<Job>) = std::mem::take(&mut *list).into_iter().partition(Job::finished);
        *list = kept;
        self.save(list)?;
        Ok(gone)
    }

    /// Changes a job, and saves the jobs.
    pub fn update(&self, id: u64, f: impl FnOnce(&mut Job)) -> Result<Job> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let j = list.iter_mut().find(|j| j.id == id).ok_or_else(|| anyhow!("no download {id}"))?;
        f(j);
        let out = j.clone();
        self.save(list)?;
        Ok(out)
    }

    /// Changes a job in memory only, for what a crash may lose (SPEC §10): its counters, and its state `rebuilding`
    /// (on disk it stays `running` until its rebuild starts; a restart finds its pieces all there). The next
    /// [`Jobs::update`] saves the change.
    pub fn note(&self, id: u64, f: impl FnOnce(&mut Job)) -> Result<Job> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let j = list.iter_mut().find(|j| j.id == id).ok_or_else(|| anyhow!("no download {id}"))?;
        f(j);
        Ok(j.clone())
    }

    /// A job.
    pub fn get(&self, id: u64) -> Option<Job> {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|j| j.id == id).cloned()
    }

    /// Every job, oldest first.
    pub fn all(&self) -> Vec<Job> {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Fails the jobs found `rebuilding` whose rebuild was started [`REBUILD_STARTS`] times without ending (the
    /// daemon died during it, as it would again): they are not started again. Returns them.
    pub fn fail_interrupted(&self) -> Result<Vec<Job>> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let mut failed = Vec::new();
        for j in list.iter_mut().filter(|j| j.state == "rebuilding" && j.rebuild_starts >= REBUILD_STARTS) {
            j.state = "failed".into();
            j.error = Some(format!(
                "the rebuild was cut short {} times (the node stopped during it, perhaps for lack of memory); it is not \
                 started again",
                j.rebuild_starts
            ));
            j.finished_ms = Some(now_ms());
            failed.push(j.clone());
        }
        if !failed.is_empty() {
            self.save(list)?;
        }
        Ok(failed)
    }
}

/// What a `get` will do, worked out before anything starts.
pub struct Plan {
    /// The job, without an ID yet.
    pub job: Job,
    /// What to fetch; `None` when the node holds everything.
    pub spec: Option<DownloadSpec>,
    /// The estimated bytes of the files the rebuild writes from what the node holds (each file by [`file_size`]; a
    /// file with tracks fetched too, its held tracks' share by frames), which `spec` does not count (SPEC §10).
    pub held_size: u64,
    /// Pictures to embed whose size the record does not give (pictures embedded in the tracks that are not among
    /// the release's files), not held: fetched whole, as blobs of at most 1 MiB, before the download.
    pub sizeless: Vec<BlobHash>,
}

fn shape(t: &szn_model::Track) -> TrackShape {
    TrackShape {
        pcm_id: t.pcm_id,
        format: PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels },
        frames: t.frames,
    }
}

/// A track number: `N` (disc 1) or `D.N`.
fn track_number(text: &str) -> Option<(u32, u32)> {
    let t = text.trim();
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match t.split_once('.') {
        Some((d, n)) if all_digits(d) && all_digits(n) => Some((d.parse().ok()?, n.parse().ok()?)),
        None if all_digits(t) => Some((1, t.parse().ok()?)),
        _ => None,
    }
}

/// The record holding every one of `ids`: a visible one if there is one.
fn record_with_tracks(node: &Node, ids: &[PcmId]) -> Result<EntryId> {
    let mut common: Option<Vec<EntryId>> = None;
    for id in ids {
        let recs = node.store.records_with_track(id)?;
        common = Some(match common {
            None => recs,
            Some(c) => c.into_iter().filter(|r| recs.contains(r)).collect(),
        });
    }
    let recs = common.unwrap_or_default();
    let visible = recs.iter().find(|r| node.store.is_visible(r).unwrap_or(false));
    visible.or(recs.first()).copied().ok_or_else(|| match ids.len() {
        1 => anyhow!("no record holds track {}", ids[0].to_hex()),
        _ => anyhow!("no record holds all of these tracks"),
    })
}

/// Works out the record, the tracks chosen and the options of a `get`: the job, without an ID yet, and its release.
pub fn prepare(node: &Node, req: &GetRequest) -> Result<(Job, Release)> {
    let target = crate::resolve::resolve(node, &req.target)?;
    let mut ids: Vec<PcmId> = Vec::new();
    if let Resolved::Track(p) = &target {
        ids.push(*p);
    }
    let mut numbers = Vec::new();
    for t in &req.tracks {
        if let Some(n) = track_number(t) {
            numbers.push(n);
            continue;
        }
        match crate::resolve::resolve(node, t).with_context(|| format!("{t}: not a track number (N or DISC.N)"))? {
            Resolved::Track(p) => ids.push(p),
            _ => bail!("{t} is not a track: give track IDs, or track numbers (N or DISC.N)"),
        }
    }
    let record = match &req.record {
        Some(r) => show::record_for(node, r)?,
        None if matches!(target, Resolved::Track(_)) => record_with_tracks(node, &ids)?,
        None => show::record_for(node, &req.target)?,
    };
    if req.record.is_some() {
        // The record must be of the version (or hold the track) asked for.
        let want = show::record_for(node, &req.target)?;
        let (_, _, a) = show::release(node, &want)?.ok_or_else(|| anyhow!("{}: not a valid record", req.target))?;
        let (_, _, b) = show::release(node, &record)?.ok_or_else(|| anyhow!("the record is not valid"))?;
        if version_id(&a) != version_id(&b)
            && !b
                .discs
                .iter()
                .flat_map(|d| &d.tracks)
                .any(|t| a.discs.iter().flat_map(|d| &d.tracks).any(|x| x.pcm_id == t.pcm_id))
        {
            bail!("record {} is not a record of {}", record.to_hex(), req.target);
        }
    }
    let (_, _, r) = show::release(node, &record)?.ok_or_else(|| anyhow!("record {} is not valid", record.to_hex()))?;
    let mut chosen = Vec::new();
    for id in &ids {
        let at: Vec<(u32, u32)> =
            r.discs.iter().flat_map(|d| d.tracks.iter().filter(|t| t.pcm_id == *id).map(|t| (d.n, t.n))).collect();
        if at.is_empty() {
            bail!("track {} is not on record {}", id.to_hex(), record.to_hex());
        }
        chosen.extend(at);
    }
    for (d, n) in numbers {
        if !r.discs.iter().any(|x| x.n == d && x.tracks.iter().any(|t| t.n == n)) {
            bail!("record {} has no track {n} on disc {d}", record.to_hex());
        }
        chosen.push((d, n));
    }
    chosen.sort();
    chosen.dedup();
    let image = match req.layout.as_deref() {
        None | Some("tracks") => false,
        Some("image") => true,
        Some(other) => bail!("layout {other}: tracks or image"),
    };
    // A record of a private group is rebuilt into the group's folder (SPEC §13).
    let group = match crate::private_groups::entry_group(node, &record)? {
        Some(g) => {
            let pg = node
                .store
                .private_group(&g)?
                .ok_or_else(|| anyhow!("record {} is of a group the node left", record.to_hex()))?;
            if req.to.is_some() {
                bail!(
                    "record {} is of the group {}: it is written into the group's folder, not elsewhere",
                    record.to_hex(),
                    pg.name
                );
            }
            let folder = pg.folder.clone().ok_or_else(|| anyhow!("the group {} has no folder", pg.name))?;
            Some((JobGroup { id: g.to_hex(), name: pg.name }, folder))
        }
        None => None,
    };
    let out_dir = match (&req.to, &group) {
        (_, Some((_, folder))) => folder.clone(),
        (Some(p), None) => std::path::absolute(p).unwrap_or_else(|_| p.clone()),
        (None, None) => node.download_dir(),
    };
    // The settings give the defaults of a folder download; a ZIP is written whole, as published.
    let zip = req.zip.unwrap_or(false);
    let c = &node.settings();
    let name = match req.name.as_deref() {
        Some(t) => t,
        None if zip => "",
        None => &c.download_name,
    };
    let extras = match req.extras.as_deref() {
        Some(t) => t,
        None if zip => "auto",
        None => &c.download_extras,
    };
    let job = Job {
        id: 0,
        download: None,
        record: record.to_hex(),
        version: version_id(&r).to_hex(),
        title: format!("{} - {}", r.artist, r.title),
        out_dir,
        zip,
        image,
        apply_corrections: req.apply_corrections,
        replace: req.replace,
        name: (!name.is_empty()).then(|| name.to_string()),
        chosen,
        extras: extras.to_string(),
        skip: req.skip.clone(),
        embed_cover: req.embed_cover.unwrap_or(!zip && c.download_embed_cover),
        state: "running".into(),
        output: None,
        error: None,
        written: Vec::new(),
        unchanged: Vec::new(),
        missing: Vec::new(),
        notes: Vec::new(),
        tracks: 0,
        tracks_fetched: 0,
        files: 0,
        files_fetched: 0,
        bytes_total: 0,
        started_ms: now_ms(),
        finished_ms: None,
        fetched_ms: None,
        resumed_pieces: 0,
        sources: BTreeMap::new(),
        size: 0,
        contents: Vec::new(),
        content_sizes: Vec::new(),
        release_tracks: r.discs.iter().map(|d| d.tracks.len()).sum(),
        staging: None,
        rebuild_starts: 0,
        group: group.map(|(g, _)| g),
    };
    Ok((job, r))
}

/// The rebuild options of a job.
pub fn options(node: &Node, job: &Job, record: &EntryId, release: &Release) -> Result<Options> {
    let corrections = if job.apply_corrections {
        let t = node.store.trust_sets()?;
        Some(show::corrections(node, record, release, &t)?.0)
    } else {
        None
    };
    let name = match &job.name {
        Some(t) => Some(Template::parse(t).map_err(|e| anyhow!("the name template {t:?}: {e}"))?),
        None => None,
    };
    Ok(Options {
        layout: if job.image { Layout::Image } else { Layout::AsRecord },
        corrections,
        threads: 0,
        replace: job.replace,
        zip: job.zip,
        name,
        tracks: job.chosen.clone(),
        extras: Extras::parse(&job.extras).map_err(|e| anyhow!("{e}"))?,
        skip: job.skip.clone(),
        embed_cover: job.embed_cover,
        staging: job.staging.clone(),
        cancel: None,
    })
}

/// The release's tags snapshot file.
pub fn tags_file(release: &Release) -> Option<&ReleaseFile> {
    release.files.iter().find(|f| f.role == FileRole::Tags)
}

/// The release's tags snapshot file, unless it is over [`TAGS_SNAPSHOT_MAX`] (it is then neither fetched nor read).
pub fn tags_to_read(release: &Release) -> Option<&ReleaseFile> {
    tags_file(release).filter(|f| f.size <= TAGS_SNAPSHOT_MAX)
}

/// The release's tags snapshot, if `blobs` holds it and it is not over [`TAGS_SNAPSHOT_MAX`].
pub fn load_tags(blobs: &dyn BlobStore, release: &Release) -> Result<Option<TagsSnapshot>> {
    let Some(f) = tags_to_read(release) else { return Ok(None) };
    if !blobs.size(&f.blob)?.is_some_and(|n| n <= TAGS_SNAPSHOT_MAX) {
        return Ok(None);
    }
    match blobs.get(&f.blob)? {
        Some(b) => Ok(Some(TagsSnapshot::from_cbor(&b).map_err(|e| anyhow!("the tags snapshot: {e}"))?)),
        None => Ok(None),
    }
}

/// Whether the file at `path` is the blob `hash`.
fn same_file(path: &Path, hash: &BlobHash) -> bool {
    let Ok(mut f) = szn_sys::vfs::open(path) else { return false };
    let mut h = blake3::Hasher::new();
    std::io::copy(&mut f, &mut h).is_ok() && *h.finalize().as_bytes() == hash.0
}

/// Works out what `get` fetches for a prepared job (see [`prepare`]): the chosen tracks the library does not hold in a
/// file still on disk, and the files the node does not hold (extras not already at the destination with the same
/// bytes, the tags snapshot, pictures to embed). The paths are checked here, before anything starts.
pub fn plan(node: &Node, mut job: Job, release: &Release, tags: Option<&TagsSnapshot>) -> Result<Plan> {
    let record: EntryId = job.record.parse().map_err(|_| anyhow!("bad record ID"))?;
    let opts = options(node, &job, &record, release)?;
    let planned = szn_audio::rebuild::plan_files(release, tags, &opts)?;
    let tracks_by_id: BTreeMap<PcmId, &szn_model::Track> =
        release.discs.iter().flat_map(|d| &d.tracks).map(|t| (t.pcm_id, t)).collect();
    let sizes: BTreeMap<BlobHash, u64> = release.files.iter().map(|f| (f.blob, f.size)).collect();
    // Whether the library holds each track (in a file still on disk).
    let mut held: BTreeMap<PcmId, bool> = BTreeMap::new();
    let mut tracks = Vec::new();
    let mut seen_blobs = HashSet::new();
    let mut blobs = Vec::new();
    let mut sizeless = Vec::new();
    let (mut n_tracks, mut n_files) = (0, 0);
    let mut held_size = 0u64;
    job.size = planned.files.iter().map(|f| file_size(f, &tracks_by_id)).sum();
    let mut need = |hash: BlobHash, size: Option<u64>| -> Result<()> {
        if seen_blobs.insert(hash) && node.store.size(&hash)?.is_none() {
            match size {
                Some(size) => blobs.push(BlobSpec { hash, size }),
                None => sizeless.push(hash),
            }
        }
        Ok(())
    };
    for f in &planned.files {
        // The file's frames, and those of its tracks the library holds.
        let (mut frames, mut held_frames) = (0u64, 0u64);
        for id in &f.tracks {
            let here = match held.get(id) {
                Some(&h) => h,
                None => {
                    n_tracks += 1;
                    let h = crate::library::held(&node.store, id)?;
                    if !h {
                        let t = tracks_by_id[id];
                        tracks.push(TrackSpec { shape: shape(t), orig_size: t.orig.as_ref().map(|o| o.size) });
                    }
                    held.insert(*id, h);
                    h
                }
            };
            let n = tracks_by_id.get(id).map_or(0, |t| t.frames);
            frames = frames.saturating_add(n);
            if here {
                held_frames = held_frames.saturating_add(n);
            }
        }
        if frames > 0 {
            let share = u128::from(file_size(f, &tracks_by_id)) * u128::from(held_frames) / u128::from(frames);
            held_size = held_size.saturating_add(share as u64);
        }
        if let Some((hash, size)) = f.blob {
            n_files += 1;
            if job.zip || !same_file(&szn_sys::path::join_rel(&job.out_dir, &f.path), &hash) {
                // Written by the rebuild: from the node's store when it holds the blob, else fetched.
                if node.store.size(&hash)?.is_some() {
                    held_size = held_size.saturating_add(size);
                }
                need(hash, Some(size))?;
            }
        }
        for p in &f.pictures {
            need(*p, sizes.get(p).copied())?;
        }
    }
    if let Some(t) = tags_to_read(release) {
        need(t.blob, Some(t.size))?;
    }
    job.tracks = n_tracks;
    job.tracks_fetched = tracks.len();
    job.files = n_files;
    job.files_fetched = blobs.len();
    job.contents = tracks
        .iter()
        .map(|t| hex::encode(t.shape.pcm_id.0))
        .chain(blobs.iter().map(|b| hex::encode(b.hash.0)))
        .collect();
    job.content_sizes = tracks.iter().map(|t| t.shape.s_len()).chain(blobs.iter().map(|b| b.size)).collect();
    let spec = (!tracks.is_empty() || !blobs.is_empty()).then(|| DownloadSpec {
        label: job.title.clone(),
        version: Some(version_id(release)),
        tracks,
        blobs,
        peers: Vec::new(),
        preview: false,
    });
    Ok(Plan { job, spec, held_size, sizeless })
}

/// The estimated size of a planned file: the blob's, or the track's `orig.size` for a file of one track, else 0.6 ×
/// the PCM bytes of its tracks.
pub fn file_size(f: &szn_audio::rebuild::PlannedFile, tracks: &BTreeMap<PcmId, &szn_model::Track>) -> u64 {
    if let Some((_, size)) = f.blob {
        return size;
    }
    let ts: Vec<&szn_model::Track> = f.tracks.iter().filter_map(|id| tracks.get(id).copied()).collect();
    match ts.as_slice() {
        [t] if t.orig.is_some() => t.orig.map_or(0, |o| o.size),
        ts => ts
            .iter()
            .map(|t| t.frames.saturating_mul(u64::from(t.channels) * u64::from(t.bits.div_ceil(8))) * 6 / 10)
            .sum(),
    }
}

/// Free bytes where `dir` is, or would be created.
fn free_space_at(dir: &Path) -> Result<u64> {
    let mut d = dir;
    loop {
        if szn_sys::vfs::exists(d) {
            return Ok(szn_net::dstore::free_space(d)?);
        }
        d = d.parent().ok_or_else(|| anyhow!("{}: no such folder", dir.display()))?;
    }
}

/// Refuses a download that does not fit (SPEC §10: 2 × the estimate + what the rebuild writes from what the node
/// holds + 1 GiB, and the `download_keep_free` setting; a ZIP once more the estimate and what is written from the
/// library, as its files are written before they are copied into it). `spec` is what is fetched: `None` when the
/// node holds everything (an estimate of 0); `held_size` is [`Plan::held_size`].
pub fn check_space(node: &Node, out_dir: &Path, spec: Option<&DownloadSpec>, held_size: u64, zip: bool) -> Result<()> {
    let free = free_space_at(out_dir)?;
    let keep_free = node.settings().download_keep_free;
    let estimate = spec.map_or(0, DownloadSpec::estimate);
    let zip_size = if zip { estimate.saturating_add(held_size) } else { 0 };
    let needed = spec
        .map_or(szn_net::limits::FREE_SPACE_MARGIN, DownloadSpec::space_needed)
        .saturating_add(held_size)
        .saturating_add(zip_size)
        .saturating_add(keep_free);
    if free < needed {
        let mut parts = Vec::new();
        if estimate > 0 || held_size == 0 {
            parts.push(format!("2 × the estimate of {}", gib(estimate)));
        }
        if held_size > 0 {
            parts.push(format!("{} written from the library", gib(held_size)));
        }
        if zip {
            parts.push(format!("{} for the ZIP", gib(zip_size)));
        }
        parts.push("1 GiB".to_string());
        if keep_free > 0 {
            parts.push(format!("{} kept free by the settings", gib(keep_free)));
        }
        bail!(
            "not enough free space in {}: the download needs {} ({}), {} are free",
            out_dir.display(),
            gib(needed),
            parts.join(" + "),
            gib(free)
        );
    }
    Ok(())
}

fn gib(b: u64) -> String {
    format!("{:.2} GiB", b as f64 / (1u64 << 30) as f64)
}

/// The message for a download `szn-net` refused.
pub fn download_error(e: DownloadError) -> anyhow::Error {
    match e {
        DownloadError::NoSpace { needed, free } => {
            anyhow!("not enough free space: the download needs {}, {} are free", gib(needed), gib(free))
        }
        e => anyhow!("{e}"),
    }
}

/// The outboards of the download store.
pub struct StoreOutboards<'a>(pub &'a DownloadStore);

impl OutboardStore for StoreOutboards<'_> {
    fn outboard(&self, id: &ContentId, offset: u64, len: u32) -> szn_model::Result<Option<OutboardSlice>> {
        self.0.outboard_slice(&id.0, offset, len)
    }

    fn put_outboard(&self, id: &ContentId, _size: u64, outboard: &[u8]) -> szn_model::Result<()> {
        self.0.put_outboard(&id.0, outboard)
    }
}

/// Blobs from the node's store (with its library files), then from the download store.
pub struct RebuildBlobs<'a> {
    /// The node's store.
    pub store: &'a dyn BlobStore,
    /// The download store.
    pub downloads: &'a DownloadStore,
}

impl BlobStore for RebuildBlobs<'_> {
    fn size(&self, hash: &BlobHash) -> szn_model::Result<Option<u64>> {
        match self.store.size(hash)? {
            Some(s) => Ok(Some(s)),
            None => self.downloads.blob_size(hash),
        }
    }

    fn get(&self, hash: &BlobHash) -> szn_model::Result<Option<Vec<u8>>> {
        match self.store.get(hash)? {
            Some(b) => Ok(Some(b)),
            None => self.downloads.blob(hash),
        }
    }

    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> szn_model::Result<Option<Vec<u8>>> {
        match self.store.read(hash, offset, len)? {
            Some(b) => Ok(Some(b)),
            None => self.downloads.read_blob(hash, offset, len),
        }
    }

    fn put(&self, data: &[u8]) -> szn_model::Result<BlobHash> {
        self.store.put(data)
    }
}

/// Track audio from the first source that has all of it.
pub struct ChainAudio<'a>(pub Vec<&'a dyn TrackAudio>);

impl TrackAudio for ChainAudio<'_> {
    fn open(&self, track: &TrackShape) -> szn_model::Result<Option<Box<dyn Read + '_>>> {
        for s in &self.0 {
            if let Some(r) = s.open(track)? {
                return Ok(Some(r));
            }
        }
        Ok(None)
    }
}

/// Removes the staging folder a rebuild of the job left in its output folder when it did not end (the daemon died).
pub fn remove_staging(job: &Job) {
    let Some(name) = job.staging.as_deref() else { return };
    if !name.starts_with(".szn-") || szn_model::paths::check_component(name).is_err() {
        return;
    }
    let path = job.out_dir.join(name);
    if szn_sys::vfs::symlink_metadata(&path).is_ok_and(|m| m.is_dir())
        && let Err(e) = szn_sys::vfs::remove_dir_all(&path)
    {
        tracing::warn!("removing {}: {e}", path.display());
    }
}

/// Records the files a rebuild writes besides the release's tracks (extras), before they are written, so that the
/// library scan never reads them as audio (SPEC §10).
pub fn record_extras(node: &Node, release: &Release, tags: Option<&TagsSnapshot>, opts: &Options) -> Result<()> {
    let planned = szn_audio::rebuild::plan_files(release, tags, opts)?;
    let extras: Vec<([u8; 32], u64)> = planned.files.iter().filter_map(|f| f.blob).map(|(h, s)| (h.0, s)).collect();
    Ok(node.store.add_download_extras(&extras)?)
}

/// The tracks a job's rebuild reads from the library that the library no longer holds (a file moved or deleted since
/// the job was planned, when it held them): a download of them, or `None`.
pub fn gone_tracks(node: &Node, job: &Job, downloads: &DownloadStore) -> Result<Option<DownloadSpec>> {
    let record: EntryId = job.record.parse().map_err(|_| anyhow!("bad record ID"))?;
    let (_, _, release) = show::release(node, &record)?.ok_or_else(|| anyhow!("the record is no longer valid"))?;
    let tags = load_tags(&RebuildBlobs { store: &*node.store, downloads }, &release)?;
    let opts = options(node, job, &record, &release)?;
    let planned = szn_audio::rebuild::plan_files(&release, tags.as_ref(), &opts)?;
    let tracks_by_id: BTreeMap<PcmId, &szn_model::Track> =
        release.discs.iter().flat_map(|d| &d.tracks).map(|t| (t.pcm_id, t)).collect();
    // The tracks the job fetched; the others were held.
    let fetched: HashSet<&str> = job.contents.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    for id in planned.files.iter().flat_map(|f| &f.tracks) {
        if seen.insert(*id) && !fetched.contains(hex::encode(id.0).as_str()) && !crate::library::held(&node.store, id)?
        {
            let t = tracks_by_id[id];
            tracks.push(TrackSpec { shape: shape(t), orig_size: t.orig.as_ref().map(|o| o.size) });
        }
    }
    Ok((!tracks.is_empty()).then(|| DownloadSpec {
        label: job.title.clone(),
        version: Some(version_id(&release)),
        tracks,
        blobs: Vec::new(),
        peers: Vec::new(),
        // Marked a preview: no row of its own beside the job's, and `szn-net` drops it at a restart (the rebuild,
        // started again, fetches the tracks again).
        preview: true,
    }))
}

/// Fetches the tracks of [`gone_tracks`] before a rebuild, waiting until they are fetched or `cancel` is set. The
/// download, to free once the rebuild is over.
pub fn fetch_gone(
    node: &Node,
    rt: &tokio::runtime::Handle,
    p2p: &szn_net::Node,
    job: &Job,
    cancel: &AtomicBool,
) -> Result<Option<i64>> {
    let Some(mut spec) = gone_tracks(node, job, p2p.download_store())? else { return Ok(None) };
    let n = spec.tracks.len();
    tracing::info!("download {}: fetching {n} tracks no longer in the library", job.id);
    let peers = rt.block_on(p2p.connected()).unwrap_or_default();
    spec.peers = peers.into_iter().map(|p| (p.peer, p.addrs)).collect();
    let did = rt.block_on(p2p.download(spec)).map_err(download_error)?;
    let st = rt.block_on(async {
        let mut wait = std::pin::pin!(p2p.wait_download(did));
        loop {
            match tokio::time::timeout(Duration::from_secs(1), &mut wait).await {
                Ok(st) => break Some(st),
                Err(_) if cancel.load(Ordering::SeqCst) => break None,
                Err(_) => {}
            }
        }
    });
    if let Some(Ok(DownloadState::Complete)) = st {
        return Ok(Some(did));
    }
    if let Err(e) = rt.block_on(p2p.cancel(did)) {
        tracing::warn!("freeing download {did}: {e}");
    }
    let why = match st {
        None => bail!("download {} was cancelled", job.id),
        Some(Ok(DownloadState::Failed(e))) => e,
        Some(Ok(s)) => state_text(&s).to_string(),
        Some(Err(e)) => e.to_string(),
    };
    bail!("fetching {n} tracks no longer in the library: {why}")
}

/// Rebuilds a job's release into its folder; setting `cancel` stops it at its next step, having placed nothing.
pub fn rebuild(
    node: &Node,
    job: &Job,
    library: &dyn szn_model::PieceSource,
    downloads: &DownloadStore,
    cancel: Arc<AtomicBool>,
) -> Result<szn_audio::rebuild::Rebuilt> {
    let record: EntryId = job.record.parse().map_err(|_| anyhow!("bad record ID"))?;
    let (_, _, release) = show::release(node, &record)?.ok_or_else(|| anyhow!("the record is no longer valid"))?;
    let blobs = RebuildBlobs { store: &*node.store, downloads };
    let tags = load_tags(&blobs, &release)?;
    let mut opts = options(node, job, &record, &release)?;
    opts.cancel = Some(cancel);
    record_extras(node, &release, tags.as_ref(), &opts)?;
    let decoder = szn_audio::pieces::FlacPieceDecoder;
    let from_library = PieceAudioSource { pieces: library, decoder: &decoder, outboards: None };
    let obs = StoreOutboards(downloads);
    let from_downloads = PieceAudioSource { pieces: downloads, decoder: &decoder, outboards: Some(&obs) };
    let audio = ChainAudio(vec![&from_library, &from_downloads]);
    let mut r =
        szn_audio::rebuild::rebuild(&node.analyzer, &release, tags.as_ref(), &audio, &blobs, &job.out_dir, &opts)?;
    if let Some(f) = tags_file(&release).filter(|f| f.size > TAGS_SNAPSHOT_MAX) {
        r.notes.insert(
            0,
            format!("the tags snapshot is {} bytes, over the limit of {TAGS_SNAPSHOT_MAX}: not used", f.size),
        );
    }
    Ok(r)
}

/// A job as the API shows it. `live` adds the progress of a running download.
pub fn job_json(j: &Job, live: Option<&Value>) -> Value {
    // Every piece came (a failed job too, when its rebuild failed).
    let fetched = matches!(j.state.as_str(), "rebuilding" | "done") || j.fetched_ms.is_some();
    let mut v = json!({
        "id": j.id, "title": j.title, "record": j.record, "version": j.version, "state": j.state,
        "output": j.output, "out_dir": j.out_dir, "error": j.error, "missing": j.missing, "notes": j.notes,
        "written": j.written, "unchanged": j.unchanged, "zip": j.zip, "name": j.name,
        "chosen": j.chosen.iter().map(|(d, n)| format!("{d}.{n}")).collect::<Vec<_>>(), "extras": j.extras,
        "skip": j.skip, "embed_cover": j.embed_cover,
        "tracks": j.tracks, "tracks_fetched": j.tracks_fetched, "files": j.files, "files_fetched": j.files_fetched,
        "bytes_total": j.bytes_total, "bytes_done": if fetched { j.bytes_total } else { 0 },
        "started_ms": j.started_ms, "fetched_ms": j.fetched_ms, "finished_ms": j.finished_ms,
        "resumed_pieces": j.resumed_pieces, "download": j.download,
        "sources": j.sources.iter().map(|(p, (pieces, bytes))| json!({ "peer": p, "pieces": pieces, "bytes": bytes }))
            .collect::<Vec<_>>(),
        "peers": j.sources.values().filter(|(p, _)| *p > 0).count(),
        "size": j.size, "added_ms": j.started_ms,
        "what": if j.chosen.is_empty() || j.chosen.len() == j.release_tracks { "release" } else { "tracks" },
        "down_rate": 0, "up_rate": 0, "uploaded": 0, "eta_secs": null, "waiting": null, "group": j.group,
    });
    if let Some(l) = live
        && let Some(o) = l.as_object()
    {
        for (k, x) in o {
            v[k] = x.clone();
        }
    }
    v
}

/// The state text of a finished `szn-net` download.
pub fn state_text(s: &DownloadState) -> &'static str {
    match s {
        DownloadState::Running => "running",
        DownloadState::Paused => "paused",
        DownloadState::Complete => "complete",
        DownloadState::Failed(_) => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn track_numbers() {
        assert_eq!(track_number("3"), Some((1, 3)));
        assert_eq!(track_number(" 2.14 "), Some((2, 14)));
        for bad in ["", "a", "1.", ".2", "1.2.3", "-1", "track:00ff"] {
            assert_eq!(track_number(bad), None, "{bad}");
        }
    }

    #[test]
    fn old_jobs_load() {
        let old = r#"[{"id":1,"download":null,"record":"r","version":"v","title":"t","out_dir":"/x","zip":null,
            "image":false,"apply_corrections":false,"replace":false,"state":"done","output":null,"error":null,
            "missing":[],"notes":[],"tracks":1,"tracks_fetched":0,"files":0,"files_fetched":0,"bytes_total":0,
            "started_ms":0,"finished_ms":null,"fetched_ms":null,"resumed_pieces":0,"sources":{}}]"#;
        let jobs: Vec<Job> = serde_json::from_str(old).unwrap();
        assert!(!jobs[0].zip && jobs[0].name.is_none() && jobs[0].chosen.is_empty());
        assert_eq!(jobs[0].extras, "auto");
    }

    /// NODES-9: a write of the jobs that waits on the disk does not hold them: they are read meanwhile (the list of
    /// downloads, a rebuild's next step), with the change being written. Here the temporary file is a named pipe,
    /// whose opening for writing waits until it is read.
    #[cfg(unix)]
    #[test]
    fn jobs_are_read_while_a_write_waits_on_the_disk() {
        let t = tempfile::tempdir().unwrap();
        let job = r#"{"id":0,"download":7,"record":"r","version":"v","title":"t","out_dir":"/x","zip":null,
            "image":false,"apply_corrections":false,"replace":false,"state":"running","output":null,"error":null,
            "missing":[],"notes":[],"tracks":1,"tracks_fetched":0,"files":0,"files_fetched":0,"bytes_total":0,
            "started_ms":0,"finished_ms":null,"fetched_ms":null,"resumed_pieces":0,"sources":{}}"#;
        let jobs = Arc::new(Jobs::open(t.path().join("downloads.json")).unwrap());
        let id = jobs.add(serde_json::from_str(job).unwrap()).unwrap().id;
        let tmp = t.path().join("downloads.json.tmp");
        assert!(std::process::Command::new("mkfifo").arg(&tmp).status().unwrap().success());

        let j = jobs.clone();
        let writing = std::thread::spawn(move || j.update(id, |j| j.state = "paused".into()));
        std::thread::sleep(Duration::from_millis(500));
        let (tx, rx) = std::sync::mpsc::channel();
        let j = jobs.clone();
        let reading = std::thread::spawn(move || {
            let _ = tx.send(j.all());
        });
        let read = rx.recv_timeout(Duration::from_secs(10));
        // The write goes on (and fails: a pipe cannot be synced).
        let written = std::fs::read(&tmp).unwrap();
        let _ = writing.join().unwrap();
        reading.join().unwrap();

        let read = read.expect("reading the jobs waited for the write");
        assert_eq!(read[0].state, "paused");
        assert!(String::from_utf8_lossy(&written).contains("\"paused\""), "the change is the one written");
    }

    /// Security review M6: a job found `rebuilding` at start after two runs of its rebuild were cut short (the node
    /// died during them) becomes `failed`, with an error that says so, and its staging folder can go; a job cut short
    /// once, or saved before runs were counted, is started again.
    #[test]
    fn rebuilds_cut_short_twice_fail() {
        let t = tempfile::tempdir().unwrap();
        let job = r#"{"id":1,"download":7,"record":"r","version":"v","title":"t","out_dir":"/x","zip":null,
            "image":false,"apply_corrections":false,"replace":false,"state":"rebuilding","output":null,"error":null,
            "missing":[],"notes":[],"tracks":1,"tracks_fetched":1,"files":0,"files_fetched":0,"bytes_total":0,
            "started_ms":0,"finished_ms":null,"fetched_ms":null,"resumed_pieces":0,"sources":{}}"#;
        let old: Job = serde_json::from_str(job).unwrap();
        assert_eq!(old.rebuild_starts, 0);
        let staging = ".szn-0123456789abcdef0123456789abcdef";
        std::fs::create_dir(t.path().join(staging)).unwrap();
        std::fs::write(t.path().join(staging).join("0.part"), b"partial").unwrap();
        let list: Vec<Job> = (0..3u32)
            .map(|starts| Job {
                id: u64::from(starts) + 1,
                rebuild_starts: starts,
                out_dir: t.path().to_path_buf(),
                staging: (starts == REBUILD_STARTS).then(|| staging.to_string()),
                ..old.clone()
            })
            .collect();
        let path = t.path().join("downloads.json");
        std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();

        let jobs = Jobs::open(path.clone()).unwrap();
        let failed = jobs.fail_interrupted().unwrap();
        assert_eq!(failed.iter().map(|j| j.id).collect::<Vec<_>>(), [3]);
        let j = jobs.get(3).unwrap();
        assert_eq!(j.state, "failed");
        assert!(j.error.as_deref().unwrap().contains("cut short 2 times"), "{:?}", j.error);
        assert!(j.finished_ms.is_some());
        for id in [1, 2] {
            assert_eq!(jobs.get(id).unwrap().state, "rebuilding");
        }
        remove_staging(&failed[0]);
        assert!(!t.path().join(staging).exists());
        assert!(jobs.fail_interrupted().unwrap().is_empty());

        let again = Jobs::open(path).unwrap().all();
        let left: Vec<(u64, &str)> = again.iter().map(|j| (j.id, j.state.as_str())).collect();
        assert_eq!(left, [(1, "rebuilding"), (2, "rebuilding")]);
    }
}
