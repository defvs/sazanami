//! The scan: compare a part of a library folder with the index, read what changed on worker threads, write the
//! index from the scanning thread.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use szn_audio::analyzer::detect;
use szn_audio::rawkey::raw_audio_key;
use szn_audio::source::hash_file;
use szn_model::{AudioAnalyzer, EmbeddedChecksum, Error, FileAnalysis, FileRef, OrigFile, Result};
use szn_store::{LibraryFile, LibraryRoot, TrackLocation};

use super::cue::{self, Folder, Slice, is_cue, request};
use super::walk::{self, Found, Scope, Walk};
use super::{Library, RootState, ScanError, ScanReport, now_ms};

/// A folder for cue sheet matching: on disk, or inside a ZIP file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum FolderKey {
    Dir(PathBuf),
    Zip(PathBuf, String),
}

fn parent(rel: &Path) -> PathBuf {
    rel.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn file_name(rel: &Path) -> String {
    rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The folder part of a decoded member name.
fn member_dir(name: &str) -> String {
    name.rsplit_once('/').map(|(d, _)| d.to_owned()).unwrap_or_default()
}

fn is_audio(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    szn_rip::classify::AUDIO.contains(&ext.as_str())
}

/// One file to read.
struct Unit {
    file: FileRef,
    /// The row to write; `blake3` and `audio_hash` are filled in.
    row: LibraryFile,
    name: String,
    folder: FolderKey,
    /// The file's BLAKE3 when it is known to be unchanged (a file read again because its cue sheet changed).
    known_blake3: Option<[u8; 32]>,
    old_id: Option<i64>,
    zip: Option<usize>,
    shown: (PathBuf, Option<String>),
    slices: Vec<Slice>,
    key: Option<[u8; 32]>,
    tracks: Option<Vec<TrackLocation>>,
    /// Decoding for the other units with the same raw audio key and slices.
    rep: bool,
    read: bool,
}

enum Task {
    Prep,
    Hash,
    Analyze(Vec<Slice>),
}

struct Job {
    unit: usize,
    file: FileRef,
    /// The file's size, as walked.
    size: u64,
    name: String,
    folder: Arc<Folder>,
    task: Task,
}

enum Outcome {
    NonAudio(OrigFile),
    Prepared { slices: Vec<Slice>, key: Option<[u8; 32]>, notes: Vec<String> },
    Hashed(OrigFile),
    Analyzed { fa: FileAnalysis, slices: Vec<Slice>, note: Option<String> },
}

/// The file's size and hash when a download wrote it besides the release's tracks ([`Store::add_download_extras`]):
/// it is then indexed as a non-audio file, never read as audio. Only files of an extra's size are hashed.
///
/// [`Store::add_download_extras`]: szn_store::Store::add_download_extras
fn download_extra(lib: &Library, file: &FileRef, size: u64) -> Result<Option<OrigFile>> {
    if !lib.store.download_extra_size(size)? {
        return Ok(None);
    }
    let orig = hash_file(file)?;
    Ok(lib.store.is_download_extra(&orig.blake3, orig.size)?.then_some(orig))
}

/// Runs one job on a worker thread.
fn run(lib: &Library, job: &Job) -> Result<Outcome> {
    match &job.task {
        Task::Prep => match download_extra(lib, &job.file, job.size)? {
            Some(orig) => Ok(Outcome::NonAudio(orig)),
            None => prep(lib, job),
        },
        Task::Hash => Ok(Outcome::Hashed(hash_file(&job.file)?)),
        Task::Analyze(slices) => {
            lib.decodes.fetch_add(1, Ordering::Relaxed);
            match lib.analyzer.analyze(&job.file, &request(slices)) {
                Err(Error::Invalid(m)) if slices.len() > 1 => {
                    lib.decodes.fetch_add(1, Ordering::Relaxed);
                    let fa = lib.analyzer.analyze(&job.file, &request(&[Slice::WHOLE]))?;
                    let note = format!("the cue sheet does not fit the file ({m}); the file is indexed as one track");
                    Ok(Outcome::Analyzed { fa, slices: vec![Slice::WHOLE], note: Some(note) })
                }
                r => Ok(Outcome::Analyzed { fa: r?, slices: slices.clone(), note: None }),
            }
        }
    }
}

/// Reads what a file is: non-audio (hashed), or audio with its tracks' slices and raw-audio key.
fn prep(lib: &Library, job: &Job) -> Result<Outcome> {
    match detect(&job.file)? {
        None => Ok(Outcome::NonAudio(hash_file(&job.file)?)),
        Some(kind) => {
            let extra = |hash: &[u8; 32], size: u64| lib.store.is_download_extra(hash, size);
            let (slices, notes) = cue::slices_for(&lib.analyzer, &job.file, kind, &job.name, &job.folder, &extra)?;
            let key = raw_audio_key(&job.file)?;
            Ok(Outcome::Prepared { slices, key, notes })
        }
    }
}

/// What a failed read means for the index.
enum Fail {
    /// The file is gone: drop it from the index.
    Gone,
    /// The file's bytes are refused or broken: index it without tracks, with the reason.
    Content(String),
    /// Something else (permissions, a missing tool): leave the index as it was, read it again next time.
    Transient(String),
}

fn classify(e: &Error, file: &FileRef) -> Fail {
    let container = match file {
        FileRef::Path(p) => p,
        FileRef::ZipMember { zip, .. } => zip,
    };
    if szn_sys::vfs::symlink_metadata(container).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        return Fail::Gone;
    }
    match e {
        Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof) => {
            Fail::Content(e.to_string())
        }
        Error::Io(_) | Error::Backend(_) => Fail::Transient(e.to_string()),
        _ => Fail::Content(e.to_string()),
    }
}

/// A ZIP file whose members are being read: its row is written once they all are.
struct ZipPending {
    row: LibraryFile,
    left: usize,
    failed: bool,
}

#[derive(Default)]
struct ZipRows {
    container: Option<(i64, LibraryFile)>,
    members: HashMap<Vec<u8>, (i64, LibraryFile)>,
}

/// An unchanged file that may have to be read again (its folder's cue sheets changed), or whose row needs a new
/// ZIP modification time.
struct Kept {
    id: i64,
    old: LibraryFile,
    row: LibraryFile,
    file: FileRef,
    folder: FolderKey,
    zip: Option<usize>,
    shown: (PathBuf, Option<String>),
}

struct Jobs<'a> {
    tx: mpsc::Sender<Job>,
    folders: &'a HashMap<FolderKey, Arc<Folder>>,
}

impl Jobs<'_> {
    fn send(&self, i: usize, u: &Unit, task: Task) {
        let folder = self.folders.get(&u.folder).cloned().unwrap_or_default();
        let job = Job { unit: i, file: u.file.clone(), size: u.row.size, name: u.name.clone(), folder, task };
        let _ = self.tx.send(job);
    }
}

type InflightKey = ([u8; 32], Vec<(u64, Option<u64>)>);

fn spans(slices: &[Slice]) -> Vec<(u64, Option<u64>)> {
    slices.iter().map(|s| (s.start, s.end)).collect()
}

struct Scan<'a> {
    lib: &'a Library,
    root: &'a LibraryRoot,
    st: &'a RootState,
    stop: Option<&'a AtomicBool>,
    rep: ScanReport,
    /// The library folders inside this one ([`inner`]), as of [`Library::epoch`] `epoch`.
    inner: Vec<(i64, PathBuf)>,
    epoch: u64,
}

/// The library folders inside `root`, with their path relative to it, the deepest first.
fn inner(roots: &[LibraryRoot], root: &LibraryRoot) -> Vec<(i64, PathBuf)> {
    let mut out: Vec<(i64, PathBuf)> = roots
        .iter()
        .filter(|r| r.id != root.id && r.path != root.path)
        .filter_map(|r| Some((r.id, r.path.strip_prefix(&root.path).ok()?.to_path_buf())))
        .collect();
    out.sort_by_key(|(_, p)| std::cmp::Reverse(p.components().count()));
    out
}

impl Library {
    /// Scans parts of a folder (all of it for [`Scope::all`]); a `quick` scan does not list again the folders that
    /// held no folder and kept their modification time since the last scan ([`walk::WalkOpts::quick`]).
    pub(crate) fn scan_scopes(
        &self,
        root: &LibraryRoot,
        scopes: Vec<Scope>,
        quick: bool,
        stop: Option<&AtomicBool>,
    ) -> Result<ScanReport> {
        let st = self.state(root.id);
        let _scan = st.scan.lock().unwrap_or_else(|e| e.into_inner());
        let full = scopes.contains(&Scope::all());
        let mut rep = ScanReport { roots: vec![root.id], full, started_ms: now_ms(), ..Default::default() };
        if st.removed.load(Ordering::SeqCst) {
            rep.cancelled = true;
            return Ok(rep);
        }
        st.cancel.store(false, Ordering::SeqCst);
        st.seen.store(0, Ordering::SeqCst);
        st.done.store(0, Ordering::SeqCst);
        st.scanning.store(true, Ordering::SeqCst);
        let started = Instant::now();
        let epoch = self.epoch();
        let mut scan = Scan { lib: self, root, st: &st, stop, rep, inner: Vec::new(), epoch };
        let res = scan.run(&scopes, quick).and_then(|()| scan.hand_over(epoch));
        st.scanning.store(false, Ordering::SeqCst);
        let mut rep = scan.rep;
        rep.duration = started.elapsed();
        // A scan that failed has its report too, with the error: what waits for the folder's report ends.
        if let Err(e) = &res {
            rep.errors.push(ScanError { path: root.path.clone(), member: None, message: e.to_string() });
        }
        {
            let mut errors = st.errors.lock().unwrap();
            errors.retain(|e| {
                let rel = e.path.strip_prefix(&root.path).unwrap_or(&e.path);
                !scopes.iter().any(|s| s.covers(rel))
            });
            errors.extend(rep.errors.iter().cloned());
        }
        *st.last.lock().unwrap() = Some((now_ms(), rep.clone()));
        if !rep.errors.is_empty() {
            tracing::debug!(root = %root.path.display(), errors = rep.errors.len(), "library scan problems");
        }
        res.map(|()| rep)
    }
}

impl Scan<'_> {
    fn cancelled(&self) -> bool {
        self.st.cancel.load(Ordering::SeqCst) || self.stop.is_some_and(|s| s.load(Ordering::SeqCst))
    }

    fn err(&mut self, shown: &(PathBuf, Option<String>), message: impl Into<String>) {
        self.rep.errors.push(ScanError { path: shown.0.clone(), member: shown.1.clone(), message: message.into() });
    }

    fn done(&self, n: u64) {
        self.st.done.fetch_add(n, Ordering::Relaxed);
    }

    /// Whether a file (relative) is in a library folder inside this one, maybe added while the scan runs: that
    /// folder indexes it (SPEC §10), and this scan does not write it.
    fn in_inner(&mut self, rel: &Path) -> Result<bool> {
        let e = self.lib.epoch();
        if e != self.epoch {
            self.epoch = e;
            self.inner = inner(&self.lib.store.roots()?, self.root);
        }
        Ok(self.inner.iter().any(|(_, d)| rel.starts_with(d)))
    }

    /// When library folders were added while the scan ran: what it wrote below one inside this folder before it saw
    /// the folder is that folder's ([`Store::move_files`](szn_store::Store::move_files)).
    fn hand_over(&mut self, epoch: u64) -> Result<()> {
        if self.lib.epoch() == epoch {
            return Ok(());
        }
        for (id, rel) in inner(&self.lib.store.roots()?, self.root) {
            self.lib.store.move_files(self.root.id, &rel, id)?;
        }
        Ok(())
    }

    fn run(&mut self, scopes: &[Scope], quick: bool) -> Result<()> {
        let store = self.lib.store.clone();
        let root_path = self.root.path.clone();
        let root_id = self.root.id;
        // The library folders inside this one, relative to it: their files are theirs, not this folder's. Read now
        // (the list a scan of every folder started with may be old), and again when folders are added or removed.
        self.epoch = self.lib.epoch();
        self.inner = inner(&store.roots()?, self.root);
        let inner: Vec<PathBuf> = self.inner.iter().map(|(_, d)| d.clone()).collect();
        let skip: Vec<PathBuf> = inner.iter().map(|d| root_path.join(d)).collect();

        // What the index holds in the scopes.
        let mut plain: HashMap<PathBuf, (i64, LibraryFile)> = HashMap::new();
        let mut zips: HashMap<PathBuf, ZipRows> = HashMap::new();
        // Rows below a library folder added inside this one after it was scanned: that folder indexes them now, so
        // they leave this folder's index (whatever else the scan finds; they do not make the folder look emptied).
        let mut moved_inside: Vec<i64> = Vec::new();
        for (id, f) in store.files(root_id)? {
            if !scopes.iter().any(|s| s.covers(&f.path)) {
                continue;
            }
            if inner.iter().any(|d| f.path.starts_with(d)) {
                moved_inside.push(id);
                continue;
            }
            let path = f.path.clone();
            match f.member.clone() {
                Some(m) => {
                    zips.entry(path).or_default().members.insert(m, (id, f));
                }
                None if walk::is_zip(&path) => zips.entry(path).or_default().container = Some((id, f)),
                None => {
                    plain.insert(path, (id, f));
                }
            }
        }
        let indexed_before = !plain.is_empty() || !zips.is_empty();

        // What is on disk.
        let mut w = Walk::default();
        let st = self.st;
        let count = |rel: &Path| {
            if !walk::is_zip(rel) {
                st.seen.fetch_add(1, Ordering::Relaxed);
            }
        };
        let last = quick.then(|| self.st.dirs.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let stop = self.stop;
        let stopped = || st.cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst));
        let opts = walk::WalkOpts { skip: &skip, quick: last.as_ref(), seen: &count, stop: &stopped };
        for s in scopes {
            let mut one = Walk::default();
            walk::walk(&root_path, s, &opts, &mut one);
            if one.stopped {
                // What was not listed is not gone: nothing leaves the index.
                self.rep.cancelled = true;
                return Ok(());
            }
            if one.missing && s.dir.as_os_str().is_empty() {
                self.err(&(root_path.clone(), None), "the library folder is missing; its index is kept");
                return Ok(());
            }
            w.files.extend(one.files);
            w.unreadable.extend(one.unreadable);
            w.kept.extend(one.kept);
            w.dirs.extend(one.dirs);
            w.errors.extend(one.errors);
            w.empty.extend(one.empty);
        }
        for (rel, msg) in std::mem::take(&mut w.errors) {
            self.err(&(root_path.join(rel), None), msg);
        }
        if self.rep.full && w.files.is_empty() && w.kept.is_empty() && indexed_before {
            self.err(&(root_path.clone(), None), "the library folder is empty; its index is kept");
            for id in moved_inside {
                store.remove_file(id)?;
                self.rep.removed += 1;
            }
            return Ok(());
        }
        // A folder found empty (or gone, below one found empty) that has not changed since its files were indexed: a
        // mount point not mounted, say. Its index is kept. One emptied by the user changed, and loses its index.
        for (rel, mtime) in std::mem::take(&mut w.empty) {
            let ids: Vec<i64> = plain
                .iter()
                .filter(|(p, _)| p.starts_with(&rel))
                .map(|(_, (id, _))| *id)
                .chain(zips.iter().filter(|(p, _)| p.starts_with(&rel)).flat_map(|(_, z)| {
                    z.container.iter().map(|(id, _)| *id).chain(z.members.values().map(|(id, _)| *id))
                }))
                .collect();
            if mtime != 0 && !ids.is_empty() && mtime < store.last_seen(&ids)? {
                self.err(&(root_path.join(&rel), None), "the folder is empty; its index is kept");
                w.unreadable.push(rel);
            }
        }
        // Below a folder that could not be listed, or that a quick scan did not list again, the index is kept.
        let mut unreadable = std::mem::take(&mut w.unreadable);
        self.rep.folders_kept = w.kept.len() as u64;
        unreadable.append(&mut w.kept);
        let kept_below = |rel: &Path| unreadable.iter().any(|u| rel.starts_with(u));
        let dirs = std::mem::take(&mut w.dirs);

        let mut folders: HashMap<FolderKey, Folder> = HashMap::new();
        let mut units: Vec<Unit> = Vec::new();
        let mut kept: Vec<Kept> = Vec::new();
        let mut cue_changed: HashSet<FolderKey> = HashSet::new();
        let mut remove: Vec<i64> = moved_inside;
        let mut pending: Vec<ZipPending> = Vec::new();
        let mut zip_files: Vec<Found> = Vec::new();

        // Plain files.
        for f in w.files {
            if walk::is_zip(&f.rel) {
                zip_files.push(f);
                continue;
            }
            self.rep.seen += 1;
            let abs = root_path.join(&f.rel);
            let name = file_name(&f.rel);
            let key = FolderKey::Dir(parent(&f.rel));
            folders.entry(key.clone()).or_default().add(&name, || FileRef::Path(abs.clone()));
            let row = LibraryFile {
                root: root_id,
                path: f.rel.clone(),
                member: None,
                name: None,
                size: f.size,
                mtime_ms: f.mtime_ms,
                crc32: None,
                blake3: None,
                audio_hash: None,
            };
            match plain.remove(&f.rel) {
                Some((id, old)) if old.size == f.size && old.mtime_ms == f.mtime_ms => {
                    self.rep.unchanged += 1;
                    self.done(1);
                    if is_audio(&name) {
                        let shown = (abs.clone(), None);
                        kept.push(Kept { id, old, row, file: FileRef::Path(abs), folder: key, zip: None, shown });
                    }
                }
                old => {
                    if is_cue(&name) {
                        cue_changed.insert(key.clone());
                    }
                    units.push(Unit {
                        file: FileRef::Path(abs.clone()),
                        row,
                        name,
                        folder: key,
                        known_blake3: None,
                        old_id: old.map(|(id, _)| id),
                        zip: None,
                        shown: (abs, None),
                        slices: Vec::new(),
                        key: None,
                        tracks: None,
                        rep: false,
                        read: false,
                    });
                }
            }
        }
        for (rel, (id, _)) in plain {
            if kept_below(&rel) {
                continue;
            }
            if is_cue(&file_name(&rel)) {
                cue_changed.insert(FolderKey::Dir(parent(&rel)));
            }
            remove.push(id);
        }

        // ZIP files.
        for f in zip_files {
            if self.cancelled() {
                self.rep.cancelled = true;
                break;
            }
            let rows = zips.remove(&f.rel).unwrap_or_default();
            if let Some((_, c)) = &rows.container
                && (c.size, c.mtime_ms) == (f.size, f.mtime_ms)
            {
                let n = rows.members.len() as u64;
                self.rep.seen += n;
                self.rep.unchanged += n;
                self.st.seen.fetch_add(n, Ordering::Relaxed);
                self.done(n);
                continue;
            }
            let abs = root_path.join(&f.rel);
            self.rep.zips_read += 1;
            let (members, left_out) = match walk::list_zip(&abs) {
                Ok(l) => l,
                Err(e) => {
                    // Being written, or broken: what the index has of it stays until it can be read.
                    self.err(&(abs, None), format!("cannot read the ZIP file: {e}"));
                    continue;
                }
            };
            for (name, why) in left_out {
                self.err(&(abs.clone(), Some(name)), format!("left out: {why}"));
            }
            let n = members.len() as u64;
            self.rep.seen += n;
            self.st.seen.fetch_add(n, Ordering::Relaxed);
            let zi = pending.len();
            pending.push(ZipPending {
                row: LibraryFile {
                    root: root_id,
                    path: f.rel.clone(),
                    member: None,
                    name: None,
                    size: f.size,
                    mtime_ms: f.mtime_ms,
                    crc32: None,
                    blake3: None,
                    audio_hash: None,
                },
                left: 0,
                failed: false,
            });
            for m in &members {
                let file = FileRef::ZipMember { zip: abs.clone(), raw_name: m.raw.clone() };
                folders.entry(FolderKey::Zip(f.rel.clone(), m.dir.clone())).or_default().add(&m.file_name, || file);
            }
            let mut old_members = rows.members;
            for m in members {
                let key = FolderKey::Zip(f.rel.clone(), m.dir.clone());
                let file = FileRef::ZipMember { zip: abs.clone(), raw_name: m.raw.clone() };
                let shown = (abs.clone(), Some(m.name.clone()));
                let row = LibraryFile {
                    root: root_id,
                    path: f.rel.clone(),
                    member: Some(m.raw.clone()),
                    name: Some(m.name.clone()),
                    size: m.size,
                    mtime_ms: f.mtime_ms,
                    crc32: Some(m.crc32),
                    blake3: None,
                    audio_hash: None,
                };
                match old_members.remove(&m.raw) {
                    Some((id, old)) if (old.size, old.crc32) == (m.size, Some(m.crc32)) => {
                        self.rep.unchanged += 1;
                        self.done(1);
                        kept.push(Kept { id, old, row, file, folder: key, zip: Some(zi), shown });
                    }
                    old => {
                        if is_cue(&m.file_name) {
                            cue_changed.insert(key.clone());
                        }
                        pending[zi].left += 1;
                        units.push(Unit {
                            file,
                            row,
                            name: m.file_name.clone(),
                            folder: key,
                            known_blake3: None,
                            old_id: old.map(|(id, _)| id),
                            zip: Some(zi),
                            shown,
                            slices: Vec::new(),
                            key: None,
                            tracks: None,
                            rep: false,
                            read: false,
                        });
                    }
                }
            }
            for (_, (id, old)) in old_members {
                if let Some(name) = &old.name
                    && is_cue(name)
                {
                    cue_changed.insert(FolderKey::Zip(f.rel.clone(), member_dir(name)));
                }
                remove.push(id);
            }
        }
        for (rel, rows) in zips {
            if kept_below(&rel) {
                continue;
            }
            remove.extend(rows.container.map(|(id, _)| id));
            remove.extend(rows.members.into_values().map(|(id, _)| id));
        }

        // Unchanged files: read again when their folder's cue sheets changed; else give ZIP members the ZIP's new
        // modification time (and name, when the archive's legacy encoding is now read differently).
        for k in kept {
            let name = k.row.name.clone().unwrap_or_else(|| file_name(&k.row.path));
            let base = name.rsplit_once('/').map_or(name.as_str(), |(_, b)| b).to_owned();
            if cue_changed.contains(&k.folder) && is_audio(&base) {
                if let Some(z) = k.zip {
                    pending[z].left += 1;
                }
                // Counted done when found unchanged; done again once read.
                self.st.done.fetch_sub(1, Ordering::Relaxed);
                units.push(Unit {
                    file: k.file,
                    row: k.row,
                    name: base,
                    folder: k.folder,
                    known_blake3: k.old.blake3,
                    old_id: Some(k.id),
                    zip: k.zip,
                    shown: k.shown,
                    slices: Vec::new(),
                    key: None,
                    tracks: None,
                    rep: false,
                    read: false,
                });
            } else if (k.old.mtime_ms, &k.old.name) != (k.row.mtime_ms, &k.row.name) && !self.in_inner(&k.row.path)? {
                let tracks = store.tracks(k.id)?;
                let row = LibraryFile { blake3: k.old.blake3, audio_hash: k.old.audio_hash, ..k.row };
                let id = store.put_file(&row, now_ms())?;
                store.set_tracks(id, &tracks)?;
            }
        }

        let folders: HashMap<FolderKey, Arc<Folder>> = folders
            .into_iter()
            .map(|(k, mut f)| {
                f.sort();
                (k, Arc::new(f))
            })
            .collect();
        if !units.is_empty() {
            self.process(&mut units, &folders, &mut pending)?;
        }
        for z in pending {
            if !z.failed && z.left == 0 && !self.in_inner(&z.row.path)? {
                store.put_file(&z.row, now_ms())?;
            }
        }
        if self.rep.cancelled {
            // What is gone leaves the index on the next scan; files moved meanwhile can still be found by raw key.
            return Ok(());
        }
        for id in remove {
            store.remove_file(id)?;
            self.rep.removed += 1;
        }
        self.remember(scopes, dirs);
        Ok(())
    }

    /// Keeps the folders this scan listed, for the next quick scan: all of them after a scan of the whole folder,
    /// else on top of what was kept. A folder where a file had a problem is left out, so that it is listed again.
    fn remember(&self, scopes: &[Scope], mut dirs: walk::Dirs) {
        let root = &self.root.path;
        for e in &self.rep.errors {
            let Ok(rel) = e.path.strip_prefix(root) else { continue };
            dirs.remove(rel);
            if let Some(parent) = rel.parent() {
                dirs.remove(parent);
            }
        }
        let mut kept = self.st.dirs.lock().unwrap_or_else(|e| e.into_inner());
        if scopes.contains(&Scope::all()) {
            *kept = dirs;
        } else {
            kept.extend(dirs);
        }
    }

    /// Reads and decodes the units on worker threads, writing the index as results come in.
    fn process(
        &mut self,
        units: &mut [Unit],
        folders: &HashMap<FolderKey, Arc<Folder>>,
        pending: &mut [ZipPending],
    ) -> Result<()> {
        let lib = self.lib;
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let job_rx = Mutex::new(job_rx);
        let (res_tx, res_rx) = mpsc::channel::<(usize, Result<Outcome>)>();
        let abort = AtomicBool::new(false);
        let threads = lib.threads.min(units.len()).max(1);
        std::thread::scope(|s| {
            for _ in 0..threads {
                let res_tx = res_tx.clone();
                let (job_rx, abort) = (&job_rx, &abort);
                s.spawn(move || {
                    loop {
                        let job = match job_rx.lock().unwrap_or_else(|e| e.into_inner()).recv() {
                            Ok(j) => j,
                            Err(_) => break,
                        };
                        if abort.load(Ordering::SeqCst) {
                            continue;
                        }
                        let out = catch_unwind(AssertUnwindSafe(|| run(lib, &job)))
                            .unwrap_or_else(|_| Err(Error::Invalid("reading the file failed (panic)".into())));
                        if res_tx.send((job.unit, out)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(res_tx);
            let jobs = Jobs { tx: job_tx, folders };
            for (i, u) in units.iter().enumerate() {
                jobs.send(i, u, Task::Prep);
            }
            let mut left = units.len();
            let mut inflight: HashMap<InflightKey, Vec<usize>> = HashMap::new();
            while left > 0 {
                if self.cancelled() {
                    self.rep.cancelled = true;
                    break;
                }
                let (i, out) = match res_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(r) => r,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                if !units[i].read {
                    units[i].read = true;
                    self.rep.files_read += 1;
                }
                match self.handle(i, out, units, &mut inflight, pending, &jobs) {
                    Ok(n) => left -= n,
                    Err(e) => {
                        abort.store(true, Ordering::SeqCst);
                        return Err(e);
                    }
                }
            }
            abort.store(true, Ordering::SeqCst);
            Ok(())
        })
    }

    /// Takes one result; returns how many units are now done.
    fn handle(
        &mut self,
        i: usize,
        out: Result<Outcome>,
        units: &mut [Unit],
        inflight: &mut HashMap<InflightKey, Vec<usize>>,
        pending: &mut [ZipPending],
        jobs: &Jobs<'_>,
    ) -> Result<usize> {
        let out = match out {
            Ok(o) => o,
            Err(e) => return self.failed(i, &e, units, inflight, pending, jobs),
        };
        match out {
            Outcome::NonAudio(orig) => {
                units[i].row.blake3 = Some(orig.blake3);
                units[i].tracks = Some(Vec::new());
                self.rep.hashed += 1;
                self.write(&units[i], pending)?;
                Ok(1)
            }
            Outcome::Prepared { slices, key, notes } => {
                for n in notes {
                    let shown = units[i].shown.clone();
                    self.err(&shown, n);
                }
                let u = &mut units[i];
                u.slices = slices;
                u.key = key;
                u.row.audio_hash = key;
                if let Some(k) = key {
                    if let Some(t) = self.lib.store.tracks_by_audio_hash(&k)?
                        && cue::spans_match(&t, &u.slices)
                    {
                        u.tracks = Some(t);
                        self.rep.reused += 1;
                        return self.with_tracks(i, units, pending, jobs);
                    }
                    let ik = (k, spans(&u.slices));
                    if let Some(waiting) = inflight.get_mut(&ik) {
                        waiting.push(i);
                        return Ok(0);
                    }
                    inflight.insert(ik, Vec::new());
                    u.rep = true;
                }
                let slices = u.slices.clone();
                jobs.send(i, &units[i], Task::Analyze(slices));
                Ok(0)
            }
            Outcome::Hashed(orig) => {
                units[i].row.blake3 = Some(orig.blake3);
                self.write(&units[i], pending)?;
                Ok(1)
            }
            Outcome::Analyzed { fa, slices, note } => {
                self.rep.decoded += 1;
                let shown = units[i].shown.clone();
                if let Some(n) = note {
                    self.err(&shown, n);
                }
                if fa.checksum == EmbeddedChecksum::Mismatch {
                    self.err(&shown, "the file's own checksum does not match its decoded audio");
                }
                let tracks: Vec<TrackLocation> = slices
                    .iter()
                    .zip(&fa.tracks)
                    .map(|(s, t)| TrackLocation {
                        start: s.start,
                        stop: s.end,
                        pcm_id: t.pcm_id,
                        format: t.format,
                        frames: t.frames,
                    })
                    .collect();
                let waiting = match units[i].key {
                    Some(k) if units[i].rep => inflight.remove(&(k, spans(&units[i].slices))).unwrap_or_default(),
                    _ => Vec::new(),
                };
                let u = &mut units[i];
                u.slices = slices.clone();
                u.row.blake3 = Some(fa.orig.blake3);
                u.tracks = Some(tracks.clone());
                self.write(&units[i], pending)?;
                let mut n = 1;
                for w in waiting {
                    units[w].slices = slices.clone();
                    units[w].tracks = Some(tracks.clone());
                    self.rep.reused += 1;
                    n += self.with_tracks(w, units, pending, jobs)?;
                }
                Ok(n)
            }
        }
    }

    /// A unit whose tracks are known: written now when its BLAKE3 is known, else hashed first.
    fn with_tracks(
        &mut self,
        i: usize,
        units: &mut [Unit],
        pending: &mut [ZipPending],
        jobs: &Jobs<'_>,
    ) -> Result<usize> {
        if let Some(b) = units[i].known_blake3 {
            units[i].row.blake3 = Some(b);
            self.write(&units[i], pending)?;
            return Ok(1);
        }
        jobs.send(i, &units[i], Task::Hash);
        Ok(0)
    }

    fn failed(
        &mut self,
        i: usize,
        e: &Error,
        units: &mut [Unit],
        inflight: &mut HashMap<InflightKey, Vec<usize>>,
        pending: &mut [ZipPending],
        jobs: &Jobs<'_>,
    ) -> Result<usize> {
        let waiting = match units[i].key {
            Some(k) if units[i].rep => inflight.remove(&(k, spans(&units[i].slices))).unwrap_or_default(),
            _ => Vec::new(),
        };
        units[i].rep = false;
        let fail = classify(e, &units[i].file);
        let n = 1 + if matches!(fail, Fail::Content(_)) { waiting.len() } else { 0 };
        match fail {
            Fail::Gone => {
                if let Some(id) = units[i].old_id {
                    self.lib.store.remove_file(id)?;
                    self.rep.removed += 1;
                }
                if let Some(z) = units[i].zip {
                    pending[z].left -= 1;
                    pending[z].failed = true;
                }
                self.done(1);
                for w in waiting {
                    let slices = units[w].slices.clone();
                    jobs.send(w, &units[w], Task::Analyze(slices));
                }
            }
            Fail::Content(msg) => {
                for u in std::iter::once(i).chain(waiting) {
                    let shown = units[u].shown.clone();
                    self.err(&shown, msg.clone());
                    units[u].row.blake3 = None;
                    units[u].tracks = Some(Vec::new());
                    self.write(&units[u], pending)?;
                }
            }
            Fail::Transient(msg) => {
                let shown = units[i].shown.clone();
                self.err(&shown, msg);
                if let Some(z) = units[i].zip {
                    pending[z].left -= 1;
                    pending[z].failed = true;
                }
                self.done(1);
                for w in waiting {
                    let slices = units[w].slices.clone();
                    jobs.send(w, &units[w], Task::Analyze(slices));
                }
            }
        }
        Ok(n)
    }

    /// Writes a unit's row and tracks (not below a library folder added inside this one meanwhile).
    fn write(&mut self, u: &Unit, pending: &mut [ZipPending]) -> Result<()> {
        if let Some(z) = u.zip {
            pending[z].left -= 1;
        }
        self.done(1);
        if self.in_inner(&u.row.path)? {
            return Ok(());
        }
        let store = &self.lib.store;
        let id = store.put_file(&u.row, now_ms())?;
        let tracks = u.tracks.as_deref().unwrap_or(&[]);
        store.set_tracks(id, tracks)?;
        self.rep.indexed += 1;
        self.rep.tracks += tracks.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibraryConfig;
    use szn_audio::Analyzer;
    use szn_store::Store;

    /// DATA-27: a scan stopped while it lists the folder stops there (the listing looked at no stop flag, so
    /// `library remove`, a shutdown or the watcher's drop waited for the whole listing).
    #[test]
    fn stopped_scan_stops_listing() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("lib");
        for d in ["a", "b", "c"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
            std::fs::write(dir.join(d).join("notes.txt"), d).unwrap();
        }
        let store = Arc::new(Store::open(&t.path().join("szn.sqlite")).unwrap());
        let lib = Library::new(store.clone(), Analyzer::default(), LibraryConfig::default());
        let id = lib.add(&dir, true).unwrap();
        let roots = store.roots().unwrap();
        let root = roots.iter().find(|r| r.id == id).unwrap();
        let stop = AtomicBool::new(true);
        let rep = lib.scan_scopes(root, vec![Scope::all()], false, Some(&stop)).unwrap();
        assert!(rep.cancelled);
        assert_eq!(rep.seen, 0, "nothing is listed once stopped");
        assert!(store.files(id).unwrap().is_empty());
    }

    /// DATA-50: a scan that failed stored no report, so what waits for the folder's report (the Android first-start
    /// rips step) waited for good, and a scan of every folder stopped there. It now stores one, with the error, and
    /// the next folders are scanned.
    #[test]
    fn failed_scan_stores_its_report() {
        let t = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&t.path().join("szn.sqlite")).unwrap());
        let lib = Library::new(store.clone(), Analyzer::default(), LibraryConfig::default());
        let ids: Vec<i64> = ["a", "b"]
            .iter()
            .map(|d| {
                let dir = t.path().join(d);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("notes.txt"), d).unwrap();
                lib.add(&dir, true).unwrap()
            })
            .collect();
        let all = store.roots().unwrap();
        let roots: Vec<LibraryRoot> = ids.iter().map(|id| all.iter().find(|r| r.id == *id).unwrap().clone()).collect();
        // The first folder's row is gone from under the scan, so writing its files fails.
        store.remove_root(ids[0]).unwrap();
        let res = lib.scan_each(&roots, false, None);
        assert!(res.is_err(), "{res:?}");
        let last = lib.state(ids[0]).last.lock().unwrap().clone();
        let (_, rep) = last.expect("a failed scan stores its report");
        assert!(!rep.errors.is_empty());
        assert!(lib.state(ids[1]).last.lock().unwrap().is_some(), "the next folder is scanned");
        assert_eq!(store.files(ids[1]).unwrap().len(), 1);
    }

    /// A scan of changed paths stopped at the first folder whose scan failed, and the watcher had taken the paths:
    /// the changes in the next folders waited for their next full scan. They are scanned all the same now.
    #[test]
    fn failed_scan_of_paths_scans_the_next_folders() {
        let t = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&t.path().join("szn.sqlite")).unwrap());
        let lib = Library::new(store.clone(), Analyzer::default(), LibraryConfig::default());
        let mut paths = Vec::new();
        let ids: Vec<i64> = ["a", "b"]
            .iter()
            .map(|d| {
                let dir = t.path().join(d);
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join("notes.txt"), d).unwrap();
                paths.push(dir.join("notes.txt"));
                lib.add(&dir, true).unwrap()
            })
            .collect();
        let roots = store.roots().unwrap();
        // The first folder's row is gone from under the scan, so writing its files fails.
        store.remove_root(ids[0]).unwrap();
        let res = lib.scan_paths_in(&roots, &paths, None);
        assert!(res.is_err(), "{res:?}");
        assert_eq!(store.files(ids[1]).unwrap().len(), 1, "the next folder is scanned");
    }
}
