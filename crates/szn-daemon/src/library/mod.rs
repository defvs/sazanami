//! The library: the user's folders of audio and release files, indexed by `pcm_id` so that the node can serve and
//! play its tracks, publish records of its rips, and tell what a file is.
//!
//! # Interface
//!
//! - [`Library::new`]`(store, analyzer, config) -> Arc<Library>`.
//! - [`Library::add`]`(path, shared) -> root id` adds a folder (or changes whether it is shared) without scanning it;
//!   [`Library::remove`]`(root)` stops a scan of it and drops it from the index.
//! - [`Library::scan`]`(root)`, [`Library::scan_all`]`()` and [`Library::scan_paths`]`(paths)` scan, blocking, and
//!   return [`ScanReport`]s. [`Library::status`]`()` gives a [`RootStatus`] per folder, with the progress of a running
//!   scan.
//! - [`Library::identify`]`(file)` gives the tracks of any audio file ([`IdentifiedTrack`]), from the index when the
//!   file is indexed and unchanged, else by decoding it (`szn whois`).
//! - [`Library::candidates`]`()` lists the folders and ZIP files that hold a release ([`Candidate`]).
//! - [`Watcher::start`]`(library)` rescans what changes (and everything every `rescan_interval`) until dropped.
//! - [`StoreLocator`] finds tracks for playback and serving (`szn_audio::track::TrackLocator`); [`LibraryBlobs`]
//!   serves release files (logs, cues, scans) as blobs (`szn_model::BlobStore`).
//!
//! # Scanning
//!
//! A scan walks the folder (not following links to folders, leaving out names that start with `.`) and reads every
//! ZIP file like a folder, from its central directory. A plain file is known by its path, size and modification
//! time; a ZIP member by its raw name, size and CRC-32 (and the ZIP file's size and modification time, which spare
//! reading the central directory again). Device and inode numbers are never used. Nothing is written to the user's
//! files.
//!
//! New or changed audio is first looked up by its raw audio key (`szn_audio::rawkey`): a tag edit, a rename or a copy
//! of indexed audio is found again without decoding. Otherwise the file is decoded once for all its tracks: one track
//! for a track file; for a disc image with a cue sheet (a `.cue` file naming it, or an embedded FLAC CUESHEET block or
//! `CUESHEET` tag), track n from its `INDEX 01` to the next track's, and track 0 from the start to track 1's when that
//! is above 0. Files v1 refuses (20-bit, float, multichannel) are indexed without tracks, with the reason in the
//! report. Other files get their BLAKE3, so that they can be served as blobs. Decoding runs on `threads` threads; the
//! index is written by the scanning thread only.
//!
//! A scan where nothing changed reads no file: only the folder listings (and the central directories of changed ZIP
//! files). A full scan removes from the index what it did not find, except below folders it could not list; a library
//! folder that is missing or empty while the index holds files is left as it is, with an error.

mod blobs;
mod candidates;
mod cue;
mod identify;
mod locate;
mod scan;
mod walk;
mod watch;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use szn_audio::Analyzer;
use szn_model::{EntryId, Error, PcmFormat, PcmId, Result};
use szn_store::{LibraryRoot, Store};

pub use blobs::LibraryBlobs;
pub use locate::{StoreLocator, held, on_disk};
pub use watch::Watcher;
pub(crate) use {
    candidates::{STORES, is_disc_folder, release_dir},
    walk::is_zip,
};

use walk::Scope;

/// How the library is scanned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryConfig {
    /// How often the [`Watcher`] scans every folder in full (changes it was not told about: network shares, a
    /// watcher that was not running, events it missed).
    pub rescan_interval: Duration,
    /// Whether the [`Watcher`] watches the folders for changes (else it only rescans every `rescan_interval`).
    pub watch: bool,
    /// Threads that read and decode files; 0 for one per core.
    pub threads: usize,
    /// How long the [`Watcher`] waits after the last change before scanning (copies come in many events).
    pub debounce: Duration,
}

impl Default for LibraryConfig {
    fn default() -> Self {
        Self { rescan_interval: Duration::from_secs(3600), watch: true, threads: 0, debounce: Duration::from_secs(2) }
    }
}

/// A problem met while scanning, or a note on a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanError {
    /// The file or folder (the ZIP file, for a member).
    pub path: PathBuf,
    /// The member's name, for a ZIP member.
    pub member: Option<String>,
    /// What happened.
    pub message: String,
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.member {
            Some(m) => write!(f, "{} ({m}): {}", self.path.display(), self.message),
            None => write!(f, "{}: {}", self.path.display(), self.message),
        }
    }
}

/// What a scan did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// The library folders scanned.
    pub roots: Vec<i64>,
    /// Whether whole folders were scanned (else only the parts that changed).
    pub full: bool,
    /// When the scan started, Unix ms.
    pub started_ms: u64,
    /// How long it took.
    pub duration: Duration,
    /// Files found (plain files and ZIP members).
    pub seen: u64,
    /// Files found unchanged (not read).
    pub unchanged: u64,
    /// Files added to the index or updated.
    pub indexed: u64,
    /// Files removed from the index.
    pub removed: u64,
    /// ZIP central directories read.
    pub zips_read: u64,
    /// Files whose bytes were read (beyond the folder listings and ZIP central directories).
    pub files_read: u64,
    /// Audio files decoded.
    pub decoded: u64,
    /// Audio files whose tracks were known from their raw audio key (no decode).
    pub reused: u64,
    /// Other files hashed.
    pub hashed: u64,
    /// Tracks written to the index.
    pub tracks: u64,
    /// Problems and notes.
    pub errors: Vec<ScanError>,
    /// The scan was stopped before its end ([`Library::remove`], a [`Watcher`] dropped).
    pub cancelled: bool,
    /// Folders a quick scan did not list again (unchanged).
    pub folders_kept: u64,
}

impl ScanReport {
    fn absorb(&mut self, o: ScanReport) {
        self.roots.extend(o.roots);
        self.full |= o.full;
        if self.started_ms == 0 || (o.started_ms != 0 && o.started_ms < self.started_ms) {
            self.started_ms = o.started_ms;
        }
        self.duration += o.duration;
        self.seen += o.seen;
        self.unchanged += o.unchanged;
        self.indexed += o.indexed;
        self.removed += o.removed;
        self.zips_read += o.zips_read;
        self.files_read += o.files_read;
        self.decoded += o.decoded;
        self.reused += o.reused;
        self.hashed += o.hashed;
        self.tracks += o.tracks;
        self.errors.extend(o.errors);
        self.cancelled |= o.cancelled;
        self.folders_kept += o.folders_kept;
    }
}

/// How far a running scan is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Files done (found unchanged, or read).
    pub done: u64,
    /// Files found so far.
    pub seen: u64,
}

/// The state of one library folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootStatus {
    /// Its ID.
    pub id: i64,
    /// The folder.
    pub path: PathBuf,
    /// Whether its files are served to peers.
    pub shared: bool,
    /// Files indexed: plain files and ZIP members.
    pub files: u64,
    /// ZIP files indexed.
    pub zips: u64,
    /// Files with tracks.
    pub audio_files: u64,
    /// Tracks.
    pub tracks: u64,
    /// Distinct tracks (`pcm_id`s).
    pub pcm_ids: u64,
    /// Bytes on disk: plain files and ZIP files.
    pub bytes: u64,
    /// When the last scan of the folder (or of a part of it) ended, Unix ms, since the daemon started.
    pub last_scan_ms: Option<u64>,
    /// What the last scan did.
    pub last_report: Option<ScanReport>,
    /// The scan running now.
    pub scanning: Option<ScanProgress>,
    /// The problems known now: those of the last scan of each part of the folder.
    pub errors: Vec<ScanError>,
    /// Why the folder is not watched for changes, when the watcher could not watch it.
    pub watch_error: Option<String>,
}

/// How a track of [`Library::identify`] was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Via {
    /// The file is indexed and unchanged.
    Index,
    /// Its raw audio bytes are those of an indexed file.
    AudioKey,
    /// It was decoded.
    Decoded,
}

/// One track of a file, from [`Library::identify`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IdentifiedTrack {
    /// The cue's track number for a disc image (0 for the hidden track before track 1); `None` for a track file.
    pub n: Option<u32>,
    /// Its first frame in the file.
    pub start: u64,
    /// The frame after its last; `None` for the end of the file.
    pub stop: Option<u64>,
    /// Its frames.
    pub frames: u64,
    /// `BLAKE3(S)`.
    pub pcm_id: PcmId,
    /// The format of `S`.
    pub format: PcmFormat,
    /// How it was found.
    pub via: Via,
}

/// What kind of release a [`Candidate`] looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CandidateKind {
    /// A CD rip: it has a log or a cue sheet.
    Rip,
    /// A store download: tags naming a store, or audio that is not CD audio.
    Store,
    /// Audio files only.
    Plain,
}

/// A folder or ZIP file holding a release's audio, for `szn import`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// The library folder.
    pub root: i64,
    /// The folder (with its disc folders) or the ZIP file.
    pub path: PathBuf,
    /// Whether `path` is a ZIP file.
    pub zip: bool,
    /// What it looks like.
    pub kind: CandidateKind,
    /// The store, when its tags name one.
    pub store: Option<String>,
    /// Audio files with tracks.
    pub audio_files: u64,
    /// Their tracks.
    pub tracks: u64,
    /// Rip logs (`.log`).
    pub logs: u64,
    /// Cue sheets (`.cue`).
    pub cues: u64,
    /// The distinct tracks, sorted.
    pub pcm_ids: Vec<PcmId>,
    /// Whether the user already published a record whose tracks are all here.
    pub imported: bool,
    /// Those records.
    pub records: Vec<EntryId>,
}

/// Per library folder: its scan lock, progress, last report and known problems.
#[derive(Default)]
struct RootState {
    scan: Mutex<()>,
    cancel: AtomicBool,
    removed: AtomicBool,
    scanning: AtomicBool,
    seen: AtomicU64,
    done: AtomicU64,
    last: Mutex<Option<(u64, ScanReport)>>,
    errors: Mutex<Vec<ScanError>>,
    watch_error: Mutex<Option<String>>,
    /// Added without a scan: the watcher does not scan it as a new folder.
    no_first_scan: AtomicBool,
    /// The folders the last scans listed, for quick scans.
    dirs: Mutex<walk::Dirs>,
}

/// The library index and its scans. See the module documentation.
pub struct Library {
    store: Arc<Store>,
    analyzer: Analyzer,
    cfg: LibraryConfig,
    threads: usize,
    states: Mutex<HashMap<i64, Arc<RootState>>>,
    epoch: AtomicU64,
    decodes: AtomicU64,
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Library {
    /// A library over the index in `store`.
    pub fn new(store: Arc<Store>, analyzer: Analyzer, cfg: LibraryConfig) -> Arc<Self> {
        let threads = match cfg.threads {
            0 => std::thread::available_parallelism().map_or(4, |n| n.get()),
            n => n,
        };
        Arc::new(Self {
            store,
            analyzer,
            cfg,
            threads,
            states: Mutex::new(HashMap::new()),
            epoch: AtomicU64::new(0),
            decodes: AtomicU64::new(0),
        })
    }

    /// The index.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// The settings.
    pub fn config(&self) -> &LibraryConfig {
        &self.cfg
    }

    /// Audio files decoded since the library was made (scans and [`Library::identify`]).
    pub fn decodes(&self) -> u64 {
        self.decodes.load(Ordering::Relaxed)
    }

    /// Adds a folder (or changes whether it is shared) and returns its ID. It is not scanned: call
    /// [`Library::scan`], or let the [`Watcher`] find it. What a library folder it is in indexed below it is its own
    /// at once (SPEC §10: the deepest folder decides).
    pub fn add(&self, path: &Path, shared: bool) -> Result<i64> {
        self.add_with(path, shared, true)
    }

    /// [`Library::add`]; with `scan` false, the [`Watcher`] leaves the new folder for the next full scan.
    pub fn add_with(&self, path: &Path, shared: bool, scan: bool) -> Result<i64> {
        let path = szn_sys::path::canonical(path)?;
        if !szn_sys::vfs::is_dir(&path) {
            return Err(Error::Invalid(format!("{} is not a folder", path.display())));
        }
        let id = self.store.add_root(&path, shared)?;
        {
            let mut states = self.states.lock().unwrap();
            if states.get(&id).is_some_and(|s| s.removed.load(Ordering::SeqCst)) {
                states.insert(id, Arc::default());
            }
            states.entry(id).or_default().no_first_scan.store(!scan, Ordering::SeqCst);
        }
        self.epoch.fetch_add(1, Ordering::SeqCst);
        Ok(id)
    }

    /// Removes a folder from the library (its files and tracks leave the index, or go to the library folder it is
    /// in), stopping a scan of it first.
    pub fn remove(&self, root: i64) -> Result<()> {
        let st = self.state(root);
        st.removed.store(true, Ordering::SeqCst);
        st.cancel.store(true, Ordering::SeqCst);
        let _scan = st.scan.lock().unwrap_or_else(|e| e.into_inner());
        // In another library folder, and not in a hidden folder of it: that folder indexes its files now, as they are.
        let res = self.store.roots().and_then(|roots| {
            let into = roots.iter().find(|r| r.id == root).and_then(|this| {
                let others: Vec<LibraryRoot> = roots.iter().filter(|r| r.path != this.path).cloned().collect();
                let (outer, rel) = owner(&others, &this.path)?;
                (!walk::hidden_path(&rel)).then_some((outer.id, rel))
            });
            match into {
                Some((outer, rel)) => self.store.remove_root_into(root, outer, &rel),
                None => self.store.remove_root(root),
            }
        });
        if let Err(e) = res {
            st.removed.store(false, Ordering::SeqCst);
            return Err(e);
        }
        // The state stays, marked removed, so that a scan started from an older list of folders does nothing.
        self.epoch.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Changes when folders are added or removed (the [`Watcher`] follows it).
    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    fn state(&self, root: i64) -> Arc<RootState> {
        self.states.lock().unwrap().entry(root).or_default().clone()
    }

    /// Scans a folder in full, blocking.
    pub fn scan(&self, root: i64) -> Result<ScanReport> {
        let roots = self.store.roots()?;
        let r =
            roots.iter().find(|r| r.id == root).ok_or_else(|| Error::Invalid(format!("no library folder {root}")))?;
        self.scan_scopes(r, vec![Scope::all()], false, None)
    }

    /// Scans a folder quickly: the folders that held no folder at the last scan and kept their modification time
    /// are not listed again (SPEC §10, User folders). The first scan of a folder is a full one.
    pub fn scan_quick(&self, root: i64) -> Result<ScanReport> {
        let roots = self.store.roots()?;
        let r =
            roots.iter().find(|r| r.id == root).ok_or_else(|| Error::Invalid(format!("no library folder {root}")))?;
        self.scan_scopes(r, vec![Scope::all()], true, None)
    }

    /// Scans every folder in full, one after the other.
    pub fn scan_all(&self) -> Result<Vec<ScanReport>> {
        self.scan_all_until(false, None)
    }

    /// Scans every folder quickly ([`Library::scan_quick`]), one after the other.
    pub fn scan_all_quick(&self) -> Result<Vec<ScanReport>> {
        self.scan_all_until(true, None)
    }

    pub(crate) fn scan_all_until(&self, quick: bool, stop: Option<&AtomicBool>) -> Result<Vec<ScanReport>> {
        self.scan_each(&self.store.roots()?, quick, stop)
    }

    /// Scans these folders, one after the other. When one fails, the next are scanned all the same (each
    /// has its report, a failed one with its error), and the first error is returned.
    fn scan_each(&self, roots: &[LibraryRoot], quick: bool, stop: Option<&AtomicBool>) -> Result<Vec<ScanReport>> {
        let mut out = Vec::new();
        let mut failed = None;
        for r in roots {
            if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
                break;
            }
            match self.scan_scopes(r, vec![Scope::all()], quick, stop) {
                Ok(rep) => out.push(rep),
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        failed.map_or(Ok(out), Err)
    }

    /// Scans what may have changed at these paths (files or folders, existing or deleted, in any library folder):
    /// a file's folder (not its subfolders), a folder with everything below it. Paths outside every library folder,
    /// or in hidden folders, are left out.
    pub fn scan_paths(&self, paths: &[PathBuf]) -> Result<ScanReport> {
        self.scan_paths_until(paths, None)
    }

    pub(crate) fn scan_paths_until(&self, paths: &[PathBuf], stop: Option<&AtomicBool>) -> Result<ScanReport> {
        self.scan_paths_in(&self.store.roots()?, paths, stop)
    }

    /// [`Library::scan_paths_until`] over these folders. When one folder's scan fails, the others are scanned all
    /// the same (the watcher does not keep the paths), and the first error is returned.
    fn scan_paths_in(&self, roots: &[LibraryRoot], paths: &[PathBuf], stop: Option<&AtomicBool>) -> Result<ScanReport> {
        let mut by_root: HashMap<i64, Vec<Scope>> = HashMap::new();
        for p in paths {
            let p = absolute(p);
            let Some((root, rel)) = owner(roots, &p) else { continue };
            if walk::hidden_path(&rel) {
                continue;
            }
            let scopes = by_root.entry(root.id).or_default();
            let parent = rel.parent().map(Path::to_path_buf).unwrap_or_default();
            match szn_sys::vfs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => scopes.push(Scope { dir: rel, recursive: true }),
                Ok(_) => scopes.push(Scope { dir: parent, recursive: false }),
                Err(_) => {
                    scopes.push(Scope { dir: parent, recursive: false });
                    if !rel.as_os_str().is_empty() {
                        scopes.push(Scope { dir: rel, recursive: true });
                    }
                }
            }
        }
        let mut report = ScanReport::default();
        let mut failed = None;
        let mut ids: Vec<i64> = by_root.keys().copied().collect();
        ids.sort();
        for id in ids {
            if stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
                break;
            }
            let Some(r) = roots.iter().find(|r| r.id == id) else { continue };
            let scopes = walk::merge(by_root.remove(&id).unwrap_or_default());
            match self.scan_scopes(r, scopes, false, stop) {
                Ok(rep) => report.absorb(rep),
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
        failed.map_or(Ok(report), Err)
    }

    /// The state of every folder.
    pub fn status(&self) -> Result<Vec<RootStatus>> {
        let mut out = Vec::new();
        for r in self.store.roots()? {
            let files = self.store.files(r.id)?;
            let (mut n, mut zips, mut bytes) = (0, 0, 0);
            for (_, f) in &files {
                if f.member.is_some() {
                    n += 1;
                } else if walk::is_zip(&f.path) {
                    zips += 1;
                    bytes += f.size;
                } else {
                    n += 1;
                    bytes += f.size;
                }
            }
            let stats = self.store.track_stats(r.id)?;
            let st = self.state(r.id);
            let last = st.last.lock().unwrap().clone();
            let scanning = st
                .scanning
                .load(Ordering::SeqCst)
                .then(|| ScanProgress { done: st.done.load(Ordering::Relaxed), seen: st.seen.load(Ordering::Relaxed) });
            out.push(RootStatus {
                id: r.id,
                path: r.path,
                shared: r.shared,
                files: n,
                zips,
                audio_files: stats.files,
                tracks: stats.tracks,
                pcm_ids: stats.pcm_ids,
                bytes,
                last_scan_ms: last.as_ref().map(|(t, _)| *t),
                last_report: last.map(|(_, r)| r),
                scanning,
                errors: st.errors.lock().unwrap().clone(),
                watch_error: st.watch_error.lock().unwrap().clone(),
            });
        }
        Ok(out)
    }
}

/// An absolute path without `.` and `..`, with links resolved in its folders but not in its last component (a
/// link to a file in a library folder stays there; a deleted file's folder may be gone too).
fn absolute(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|d| d.join(p)).unwrap_or_else(|_| p.to_path_buf())
    };
    let (Some(parent), Some(name)) = (abs.parent(), abs.file_name()) else {
        return szn_sys::path::canonical(&abs).unwrap_or(abs);
    };
    // Resolve the deepest folder that exists and add the rest.
    let mut rest = vec![name.to_os_string()];
    let mut cur = parent;
    loop {
        if let Ok(mut out) = szn_sys::path::canonical(cur) {
            for r in rest.iter().rev() {
                out.push(r);
            }
            return out;
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                cur = parent;
            }
            _ => return abs,
        }
    }
}

/// The library folder holding `path` (the deepest one, when folders are nested) and the path relative to it.
pub(crate) fn owner<'a>(roots: &'a [LibraryRoot], path: &Path) -> Option<(&'a LibraryRoot, PathBuf)> {
    roots
        .iter()
        .filter_map(|r| path.strip_prefix(&r.path).ok().map(|rel| (r, rel.to_path_buf())))
        .max_by_key(|(r, _)| r.path.components().count())
}
