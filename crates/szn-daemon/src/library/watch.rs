//! [`Watcher`]: keeps the index up to date while the daemon runs.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use szn_model::{Error, Result};

use super::Library;

#[derive(Default)]
struct Pending {
    paths: Vec<PathBuf>,
    first: Option<Instant>,
    last: Option<Instant>,
    /// The watcher lost events: scan everything.
    rescan: bool,
}

#[derive(Default)]
struct Shared {
    pending: Mutex<Pending>,
    cv: Condvar,
    stop: AtomicBool,
}

/// Scans every library folder when started and every `rescan_interval`, a folder as soon as it is added, and (with
/// `watch`) what changes, `debounce` after the last change (at most ten times that, and 10 s, after the first), until
/// dropped. Watching is recursive, per folder, with the system's notifications (inotify on Linux). Dropping it stops a
/// running scan at the next file and waits for it.
pub struct Watcher {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Starts watching on a thread of its own.
    pub fn start(lib: Arc<Library>) -> Result<Watcher> {
        let shared = Arc::new(Shared::default());
        let watcher = if lib.cfg.watch {
            let sh = shared.clone();
            let w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                let mut p = sh.pending.lock().unwrap();
                match res {
                    // Reads (the scans' own among them) change nothing; a file closed after writing does.
                    Ok(ev) if matches!(ev.kind, EventKind::Access(a) if a != AccessKind::Close(AccessMode::Write)) => {
                        return;
                    }
                    Ok(ev) => {
                        p.rescan |= ev.need_rescan();
                        p.paths.extend(ev.paths);
                    }
                    Err(e) => {
                        tracing::warn!("library watcher: {e}");
                        if e.paths.is_empty() {
                            p.rescan = true;
                        }
                        p.paths.extend(e.paths);
                    }
                }
                let now = Instant::now();
                p.first.get_or_insert(now);
                p.last = Some(now);
                drop(p);
                sh.cv.notify_all();
            })
            .map_err(|e| Error::Backend(Box::new(e)))?;
            Some(w)
        } else {
            None
        };
        let sh = shared.clone();
        let thread =
            std::thread::Builder::new().name("szn-library-watch".into()).spawn(move || run(&lib, &sh, watcher))?;
        Ok(Watcher { shared, thread: Some(thread) })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.cv.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(lib: &Library, sh: &Shared, mut watcher: Option<RecommendedWatcher>) {
    let interval = match lib.cfg.rescan_interval {
        // 0: never (`rescan_minutes`); only the scan at the start.
        Duration::ZERO => Duration::from_secs(100 * 365 * 24 * 3600),
        every => every.max(Duration::from_millis(100)),
    };
    let debounce = lib.cfg.debounce;
    let max_delay = (debounce * 10).max(Duration::from_secs(10));
    let stop = &sh.stop;
    // Each folder watched, with its state: a folder removed and added again between two looks (it can get the same
    // ID) has a new state, and is scanned again.
    let mut watched: HashMap<i64, (PathBuf, Arc<super::RootState>)> = HashMap::new();
    let mut epoch: Option<u64> = None;
    let mut next_full = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        // Folders added or removed.
        let e = lib.epoch();
        if epoch != Some(e) {
            let first = epoch.is_none();
            epoch = Some(e);
            match lib.store.roots() {
                Ok(roots) => {
                    let mut unwatched = false;
                    watched.retain(|id, (path, state)| {
                        let keep =
                            roots.iter().any(|r| r.id == *id && &r.path == path) && Arc::ptr_eq(state, &lib.state(*id));
                        if !keep && let Some(w) = watcher.as_mut() {
                            let _ = w.unwatch(path);
                            unwatched = true;
                        }
                        keep
                    });
                    // Unwatching a folder drops every watch below it, also those a library folder inside it, or the
                    // one it is in, needs: watch the folders left again.
                    if unwatched && let Some(w) = watcher.as_mut() {
                        for (id, (path, _)) in &watched {
                            if !szn_sys::vfs::watchable(path) {
                                continue;
                            }
                            let err = w.watch(path, RecursiveMode::Recursive).err().map(|e| e.to_string());
                            if let Some(e) = &err {
                                tracing::warn!(root = %path.display(), "cannot watch the library folder: {e}");
                            }
                            *lib.state(*id).watch_error.lock().unwrap() = err;
                        }
                    }
                    for r in &roots {
                        if watched.contains_key(&r.id) {
                            continue;
                        }
                        // A folder granted through Android's document providers cannot be watched: it is rescanned
                        // every `rescan_interval`, and when the app asks.
                        if let Some(w) = watcher.as_mut().filter(|_| szn_sys::vfs::watchable(&r.path)) {
                            let err = w.watch(&r.path, RecursiveMode::Recursive).err().map(|e| e.to_string());
                            if let Some(e) = &err {
                                tracing::warn!(root = %r.path.display(), "cannot watch the library folder: {e}");
                            }
                            *lib.state(r.id).watch_error.lock().unwrap() = err;
                        }
                        watched.insert(r.id, (r.path.clone(), lib.state(r.id)));
                        let skip = lib.state(r.id).no_first_scan.swap(false, Ordering::SeqCst);
                        if !first
                            && !skip
                            && let Err(e) = lib.scan_scopes(r, vec![super::Scope::all()], false, Some(stop))
                        {
                            tracing::warn!(root = %r.path.display(), "library scan failed: {e}");
                        }
                    }
                }
                Err(e) => tracing::warn!("library folders: {e}"),
            }
            continue;
        }

        let rescan = std::mem::take(&mut sh.pending.lock().unwrap().rescan);
        if rescan || Instant::now() >= next_full {
            if let Err(e) = lib.scan_all_until(false, Some(stop)) {
                tracing::warn!("library scan failed: {e}");
            }
            next_full = Instant::now() + interval;
            continue;
        }

        // Changes, once they settle.
        let mut p = sh.pending.lock().unwrap();
        let now = Instant::now();
        let mut wait = next_full.saturating_duration_since(now).min(Duration::from_secs(1));
        if let (Some(first), Some(last)) = (p.first, p.last) {
            let due = (last + debounce).min(first + max_delay);
            if now >= due {
                let mut paths = std::mem::take(&mut p.paths);
                (p.first, p.last) = (None, None);
                drop(p);
                paths.sort();
                paths.dedup();
                if let Err(e) = lib.scan_paths_until(&paths, Some(stop)) {
                    tracing::warn!("library scan failed: {e}");
                }
                continue;
            }
            wait = wait.min(due - now);
        }
        if stop.load(Ordering::SeqCst) || p.rescan {
            continue;
        }
        let _unused = sh.cv.wait_timeout(p, wait).unwrap();
    }
}
