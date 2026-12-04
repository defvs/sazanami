//! Helpers for the library and API tests: a store in a temp dir, synthetic rips, track lookups, a daemon.
#![allow(dead_code)]

pub mod daemon;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use szn_audio::Analyzer;
use szn_daemon::library::{Library, LibraryConfig};
use szn_fixtures::{Rip, presets, write_rip};
use szn_model::conformance::T0;
use szn_model::{FileRef, PcmId};
use szn_store::{LibraryFile, Store};

/// A store in `dir` (local disk) with a clock one hour after `T0`, so that test entries signed near `T0` are current.
pub fn store_in(dir: &Path) -> Arc<Store> {
    Arc::new(Store::open_with_clock(&dir.join("szn.sqlite"), Box::new(|| T0 + 3_600_000)).unwrap())
}

pub fn library(store: Arc<Store>, cfg: LibraryConfig) -> Arc<Library> {
    Library::new(store, Analyzer::default(), cfg)
}

/// Whether a tool runs; tests that need it skip with a message when it does not.
pub fn have(tool: &str) -> bool {
    let ok = Command::new(tool).arg("--version").output().is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!("skipped: the `{tool}` tool is missing");
    }
    ok
}

/// Writes a preset rip of `szn_fixtures` into `dir`.
pub fn rip(dir: &Path, preset: &str) -> Rip {
    let spec = presets().into_iter().find(|(n, _)| *n == preset).unwrap().1;
    write_rip(dir, &spec).unwrap()
}

/// The pcm_ids of a rip's tracks, HTOA included.
pub fn rip_ids(r: &Rip) -> BTreeSet<PcmId> {
    r.tracks.iter().map(|t| t.pcm_id.unwrap()).collect()
}

/// A path relative to a folder, from its `/` form (the index keeps local paths: `\` separators on Windows).
pub fn rel(rel: &str) -> PathBuf {
    rel.split('/').collect()
}

/// The row of a plain file by its path relative to the folder (`/` separators).
pub fn row(store: &Store, root: i64, path: &str) -> (i64, LibraryFile) {
    store.file(root, &rel(path), None).unwrap().unwrap_or_else(|| panic!("{path} is not indexed"))
}

/// The pcm_ids of an indexed file, by start.
pub fn ids_of(store: &Store, id: i64) -> Vec<PcmId> {
    store.tracks(id).unwrap().into_iter().map(|t| t.pcm_id).collect()
}

/// Every pcm_id of a folder's files whose row matches `pick`.
pub fn ids_where(store: &Store, root: i64, pick: impl Fn(&LibraryFile) -> bool) -> BTreeSet<PcmId> {
    store.files(root).unwrap().into_iter().filter(|(_, f)| pick(f)).flat_map(|(id, _)| ids_of(store, id)).collect()
}

/// Where the library holds a track, as plain paths (`zip!member` for members).
pub fn places(store: &Store, pcm: &PcmId) -> Vec<String> {
    store
        .locations(pcm, false)
        .unwrap()
        .into_iter()
        .map(|(f, _)| match f {
            FileRef::Path(p) => p.display().to_string(),
            FileRef::ZipMember { zip, raw_name } => format!("{}!{}", zip.display(), String::from_utf8_lossy(&raw_name)),
        })
        .collect()
}

/// Waits up to `limit` for `cond`, polling.
pub fn wait_for(limit: Duration, mut cond: impl FnMut() -> bool) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if cond() {
            return Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Copies a folder recursively.
pub fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to: PathBuf = dst.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}
