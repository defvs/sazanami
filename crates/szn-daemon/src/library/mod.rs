//! Placeholder of the library module (replaced by the b-library branch): the interface the rest of the daemon uses.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use szn_audio::Analyzer;
use szn_model::{AudioAnalyzer, BlobHash, BlobStore, FileRef, Result, TrackSlice};
use szn_store::Store;

/// Library settings.
#[derive(Clone, Debug)]
pub struct LibraryConfig {
    /// Periodic rescan.
    pub rescan_interval: Duration,
    /// Watch folders.
    pub watch: bool,
    /// Decode threads (0: cores).
    pub threads: usize,
    /// Watcher debounce.
    pub debounce: Duration,
}

/// The library.
pub struct Library {
    store: Arc<Store>,
    analyzer: Analyzer,
}

/// One scan's result.
#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    /// Errors.
    pub errors: Vec<String>,
}

/// A library folder's state.
#[derive(Clone, Debug, Default)]
pub struct RootStatus {
    /// Root ID.
    pub id: i64,
    /// Folder.
    pub path: PathBuf,
    /// Shared.
    pub shared: bool,
    /// Files.
    pub files: u64,
    /// Audio files.
    pub audio_files: u64,
    /// Tracks.
    pub tracks: u64,
    /// Distinct pcm_ids.
    pub pcm_ids: u64,
    /// Bytes.
    pub bytes: u64,
    /// Last scan, Unix ms.
    pub last_scan_ms: Option<u64>,
    /// Scanning now: files done, seen.
    pub scanning: Option<(u64, u64)>,
    /// Errors of the last scan.
    pub errors: Vec<String>,
}

/// A release candidate.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// Folder or ZIP.
    pub path: PathBuf,
    /// Kind guessed.
    pub kind: String,
    /// Tracks.
    pub tracks: usize,
    /// Already published by the user.
    pub imported: bool,
}

/// Watches the library folders.
pub struct Watcher;

impl Watcher {
    /// Starts watching.
    pub fn start(_lib: Arc<Library>) -> Result<Watcher> {
        Ok(Watcher)
    }
}

/// A track found in a file.
#[derive(Clone, Debug)]
pub struct IdentifiedTrack {
    /// The track.
    pub pcm_id: szn_model::PcmId,
    /// First frame.
    pub start: u64,
    /// Frames.
    pub frames: u64,
    /// Format.
    pub format: szn_model::PcmFormat,
}

impl Library {
    /// New library.
    pub fn new(store: Arc<Store>, analyzer: Analyzer, _cfg: LibraryConfig) -> Arc<Self> {
        Arc::new(Self { store, analyzer })
    }
    /// Adds a folder.
    pub fn add(&self, path: &Path, shared: bool) -> Result<i64> {
        self.store.add_root(path, shared)
    }
    /// Removes a folder.
    pub fn remove(&self, root: i64) -> Result<()> {
        self.store.remove_root(root)
    }
    /// Scans one root.
    pub fn scan(&self, _root: i64) -> Result<ScanReport> {
        Ok(ScanReport::default())
    }
    /// Scans paths.
    pub fn scan_paths(&self, _paths: &[PathBuf]) -> Result<ScanReport> {
        Ok(ScanReport::default())
    }
    /// Scans every root.
    pub fn scan_all(&self) -> Result<Vec<ScanReport>> {
        Ok(Vec::new())
    }
    /// Per-root status.
    pub fn status(&self) -> Result<Vec<RootStatus>> {
        Ok(self
            .store
            .roots()?
            .into_iter()
            .map(|r| RootStatus { id: r.id, path: r.path, shared: r.shared, ..RootStatus::default() })
            .collect())
    }
    /// Release candidates.
    pub fn candidates(&self) -> Result<Vec<Candidate>> {
        Ok(Vec::new())
    }
    /// The tracks of a file.
    pub fn identify(&self, file: &FileRef) -> Result<Vec<IdentifiedTrack>> {
        let a = self.analyzer.analyze(file, &[TrackSlice { start: 0, end: None, cd: true, ar_position: None }])?;
        Ok(a.tracks
            .iter()
            .map(|t| IdentifiedTrack { pcm_id: t.pcm_id, start: 0, frames: t.frames, format: t.format })
            .collect())
    }
}

/// The node's blob store over the store and the library.
pub struct LibraryBlobs {
    /// The store.
    pub store: Arc<Store>,
}

impl BlobStore for LibraryBlobs {
    fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        self.store.size(hash)
    }
    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        BlobStore::get(&*self.store, hash)
    }
    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        self.store.read(hash, offset, len)
    }
    fn put(&self, data: &[u8]) -> Result<BlobHash> {
        self.store.put(data)
    }
}
