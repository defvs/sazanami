//! `szn get` and `szn downloads` (SPEC §10, Downloads and Rebuilding the release): a download job fetches what the
//! node lacks of a record (tracks not in the library, files not held) through `szn-net`, then rebuilds the release
//! into the download folder, adds it to the library and frees the download store.
//!
//! Jobs are kept in `<data dir>/downloads.json`, so that a restarted daemon picks up the downloads `szn-net` resumes
//! and the results of finished ones stay listed.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use szn_audio::rebuild::{Layout, Options, PieceAudioSource, TrackAudio};
use szn_model::{
    BlobHash, BlobStore, Container, ContentId, EntryId, FileRole, OutboardSlice, OutboardStore, PcmFormat, Release,
    TagsSnapshot, TrackShape, version_id,
};
use szn_net::dstore::DownloadStore;
use szn_net::{BlobSpec, DownloadError, DownloadSpec, DownloadState, TrackSpec};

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
    /// `--zip` / `--folder`.
    pub zip: Option<bool>,
    /// `--layout image`.
    pub image: bool,
    /// `--apply-corrections`.
    pub apply_corrections: bool,
    /// `--replace`.
    pub replace: bool,
    /// `running` (fetching), `rebuilding`, `done`, `failed`, `cancelled`.
    pub state: String,
    /// The folder or ZIP written.
    pub output: Option<PathBuf>,
    /// Why it failed.
    pub error: Option<String>,
    /// What the rebuild could not write.
    pub missing: Vec<String>,
    /// What the user should know about the rebuild.
    pub notes: Vec<String>,
    /// Tracks of the record, and those fetched.
    pub tracks: usize,
    /// See `tracks`.
    pub tracks_fetched: usize,
    /// Files of the record, and those fetched.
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
}

/// The jobs, persisted.
pub struct Jobs {
    path: PathBuf,
    list: Mutex<Vec<Job>>,
}

impl Jobs {
    /// Loads `downloads.json`.
    pub fn open(path: PathBuf) -> Result<Self> {
        let list = match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).with_context(|| format!("reading {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        Ok(Self { path, list: Mutex::new(list) })
    }

    fn save(&self, list: &[Job]) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(list)?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    /// Adds a job, giving it the next ID.
    pub fn add(&self, mut job: Job) -> Result<Job> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        job.id = list.iter().map(|j| j.id).max().unwrap_or(0) + 1;
        list.push(job.clone());
        self.save(&list)?;
        Ok(job)
    }

    /// Changes a job.
    pub fn update(&self, id: u64, f: impl FnOnce(&mut Job)) -> Result<Job> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let j = list.iter_mut().find(|j| j.id == id).ok_or_else(|| anyhow!("no download {id}"))?;
        f(j);
        let out = j.clone();
        self.save(&list)?;
        Ok(out)
    }

    /// A job.
    pub fn get(&self, id: u64) -> Option<Job> {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|j| j.id == id).cloned()
    }

    /// Every job, oldest first.
    pub fn all(&self) -> Vec<Job> {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// What a `get` will do, worked out before anything starts.
pub struct Plan {
    /// The job, without an ID yet.
    pub job: Job,
    /// What to fetch; `None` when the node holds everything.
    pub spec: Option<DownloadSpec>,
}

fn shape(t: &szn_model::Track) -> TrackShape {
    TrackShape {
        pcm_id: t.pcm_id,
        format: PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels },
        frames: t.frames,
    }
}

/// The release as it will be written: `--zip` and `--folder` change its container.
pub fn as_written(r: &Release, zip: Option<bool>) -> Release {
    let mut r = r.clone();
    match zip {
        Some(true) if r.container.is_none() => {
            let name = if r.folder.is_empty() {
                szn_model::paths::map_name(&format!("{} - {}", r.artist, r.title))
            } else {
                r.folder.clone()
            };
            r.container = Some(Container { zip: format!("{name}.zip"), root: Some(name) });
        }
        Some(false) => {
            if let Some(c) = r.container.take()
                && r.folder.is_empty()
            {
                r.folder = c.root.unwrap_or_else(|| c.zip.trim_end_matches(".zip").to_string());
            }
        }
        _ => {}
    }
    r
}

/// Works out what `get` fetches: the tracks the library does not hold and the files the node does not hold.
pub fn plan(node: &Node, req: &GetRequest) -> Result<Plan> {
    let record = match &req.record {
        Some(r) => show::record_for(node, r)?,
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
    let image = match req.layout.as_deref() {
        None | Some("tracks") => false,
        Some("image") => true,
        Some(other) => bail!("layout {other}: tracks or image"),
    };
    let out_dir = match &req.to {
        Some(p) => std::path::absolute(p).unwrap_or_else(|_| p.clone()),
        None => node.config.download_dir(&node.paths.data),
    };
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let all_tracks: Vec<_> = r.discs.iter().flat_map(|d| &d.tracks).collect();
    for t in &all_tracks {
        if seen.insert(t.pcm_id) && !node.store.in_library(&t.pcm_id)? {
            tracks.push(TrackSpec { shape: shape(t), orig_size: t.orig.as_ref().map(|o| o.size) });
        }
    }
    let mut seen = HashSet::new();
    let mut blobs = Vec::new();
    for f in &r.files {
        if seen.insert(f.blob) && node.store.size(&f.blob)?.is_none() {
            blobs.push(BlobSpec { hash: f.blob, size: f.size });
        }
    }
    let title = format!("{} - {}", r.artist, r.title);
    let job = Job {
        id: 0,
        download: None,
        record: record.to_hex(),
        version: version_id(&r).to_hex(),
        title: title.clone(),
        out_dir,
        zip: req.zip,
        image,
        apply_corrections: req.apply_corrections,
        replace: req.replace,
        state: "running".into(),
        output: None,
        error: None,
        missing: Vec::new(),
        notes: Vec::new(),
        tracks: all_tracks.len(),
        tracks_fetched: tracks.len(),
        files: r.files.len(),
        files_fetched: blobs.len(),
        bytes_total: 0,
        started_ms: now_ms(),
        finished_ms: None,
        fetched_ms: None,
        resumed_pieces: 0,
        sources: BTreeMap::new(),
    };
    let spec = (!tracks.is_empty() || !blobs.is_empty()).then(|| DownloadSpec {
        label: title,
        version: Some(version_id(&r)),
        tracks,
        blobs,
        peers: Vec::new(),
    });
    Ok(Plan { job, spec })
}

/// Free bytes where `dir` is, or would be created.
fn free_space_at(dir: &Path) -> Result<u64> {
    let mut d = dir;
    loop {
        if d.exists() {
            return Ok(szn_net::dstore::free_space(d)?);
        }
        d = d.parent().ok_or_else(|| anyhow!("{}: no such folder", dir.display()))?;
    }
}

/// Refuses a download that does not fit (SPEC §10: 2 × the estimate + 1 GiB, and the `download_keep_free` setting).
pub fn check_space(node: &Node, out_dir: &Path, spec: &DownloadSpec) -> Result<()> {
    let free = free_space_at(out_dir)?;
    let needed = spec.space_needed().saturating_add(node.config.download_keep_free);
    if free < needed {
        bail!(
            "not enough free space in {}: the download needs {} (2 × the estimate of {} + 1 GiB{}), {} are free",
            out_dir.display(),
            gib(needed),
            gib(spec.estimate()),
            if node.config.download_keep_free > 0 {
                format!(" + {} kept free by the settings", gib(node.config.download_keep_free))
            } else {
                String::new()
            },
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
            None => Ok(self.downloads.blob(hash)?.map(|b| b.len() as u64)),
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
            None => Ok(self.downloads.blob(hash)?.map(|b| {
                let start = (offset as usize).min(b.len());
                let end = start.saturating_add(len as usize).min(b.len());
                b[start..end].to_vec()
            })),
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

/// Rebuilds a job's release into its folder.
pub fn rebuild(
    node: &Node,
    job: &Job,
    library: &dyn szn_model::PieceSource,
    downloads: &DownloadStore,
) -> Result<szn_audio::rebuild::Rebuilt> {
    let record: EntryId = job.record.parse().map_err(|_| anyhow!("bad record ID"))?;
    let (_, _, release) = show::release(node, &record)?.ok_or_else(|| anyhow!("the record is no longer valid"))?;
    let written = as_written(&release, job.zip);
    let blobs = RebuildBlobs { store: &*node.store, downloads };
    let tags = match release.files.iter().find(|f| f.role == FileRole::Tags) {
        Some(f) => match blobs.get(&f.blob)? {
            Some(b) => Some(TagsSnapshot::from_cbor(&b).map_err(|e| anyhow!("the tags snapshot: {e}"))?),
            None => None,
        },
        None => None,
    };
    let corrections = if job.apply_corrections {
        let t = node.store.trust_sets()?;
        Some(show::corrections(node, &record, &release, &t)?.0)
    } else {
        None
    };
    let decoder = szn_audio::pieces::FlacPieceDecoder;
    let from_library = PieceAudioSource { pieces: library, decoder: &decoder, outboards: None };
    let obs = StoreOutboards(downloads);
    let from_downloads = PieceAudioSource { pieces: downloads, decoder: &decoder, outboards: Some(&obs) };
    let audio = ChainAudio(vec![&from_library, &from_downloads]);
    let opts = Options {
        layout: if job.image { Layout::Image } else { Layout::AsRecord },
        corrections,
        threads: 0,
        replace: job.replace,
    };
    Ok(szn_audio::rebuild::rebuild(&node.analyzer, &written, tags.as_ref(), &audio, &blobs, &job.out_dir, &opts)?)
}

/// A job as the API shows it. `live` adds the progress of a running download.
pub fn job_json(j: &Job, live: Option<&Value>) -> Value {
    let mut v = json!({
        "id": j.id, "title": j.title, "record": j.record, "version": j.version, "state": j.state,
        "output": j.output, "out_dir": j.out_dir, "error": j.error, "missing": j.missing, "notes": j.notes,
        "tracks": j.tracks, "tracks_fetched": j.tracks_fetched, "files": j.files, "files_fetched": j.files_fetched,
        "bytes_total": j.bytes_total, "bytes_done": if j.state == "done" { j.bytes_total } else { 0 },
        "started_ms": j.started_ms, "fetched_ms": j.fetched_ms, "finished_ms": j.finished_ms,
        "resumed_pieces": j.resumed_pieces, "download": j.download,
        "sources": j.sources.iter().map(|(p, (pieces, bytes))| json!({ "peer": p, "pieces": pieces, "bytes": bytes }))
            .collect::<Vec<_>>(),
        "peers": j.sources.values().filter(|(p, _)| *p > 0).count(),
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
        DownloadState::Complete => "complete",
        DownloadState::Failed(_) => "failed",
    }
}
