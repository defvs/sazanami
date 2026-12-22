//! The library routes: folders, scans, status and import candidates, over [`crate::library`].

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use szn_model::GroupId;

use crate::library::{Candidate, CandidateKind, RootStatus, ScanError, ScanReport};
use crate::state::Node;

fn error_json(e: &ScanError) -> Value {
    json!({ "path": e.path, "member": e.member, "message": e.message })
}

fn root_json(r: &RootStatus, groups: &[GroupId]) -> Value {
    json!({
        "id": r.id, "path": r.path, "shared": r.shared, "groups": hexes(groups), "files": r.files, "zips": r.zips,
        "audio_files": r.audio_files, "tracks": r.tracks, "pcm_ids": r.pcm_ids, "bytes": r.bytes,
        "last_scan_ms": r.last_scan_ms, "last_report": r.last_report.as_ref().map(report_json),
        "scanning": r.scanning.map(|p| json!({ "done": p.done, "seen": p.seen })),
        "errors": r.errors.iter().map(error_json).collect::<Vec<_>>(), "watch_error": r.watch_error,
    })
}

/// A scan report as JSON.
pub fn report_json(r: &ScanReport) -> Value {
    json!({
        "roots": r.roots, "full": r.full, "started_ms": r.started_ms, "duration_ms": r.duration.as_millis() as u64,
        "seen": r.seen, "unchanged": r.unchanged, "indexed": r.indexed, "removed": r.removed,
        "zips_read": r.zips_read, "files_read": r.files_read, "decoded": r.decoded, "reused": r.reused,
        "hashed": r.hashed, "tracks": r.tracks, "errors": r.errors.iter().map(error_json).collect::<Vec<_>>(),
        "cancelled": r.cancelled, "folders_kept": r.folders_kept,
    })
}

fn candidate_json(c: &Candidate) -> Value {
    let kind = match c.kind {
        CandidateKind::Rip => "rip",
        CandidateKind::Store => "store",
        CandidateKind::Plain => "plain",
    };
    json!({
        "root": c.root, "path": c.path, "zip": c.zip, "kind": kind, "store": c.store,
        "audio_files": c.audio_files, "tracks": c.tracks, "logs": c.logs, "cues": c.cues,
        "pcm_ids": c.pcm_ids.iter().map(|p| p.to_hex()).collect::<Vec<_>>(), "imported": c.imported,
        "records": c.records.iter().map(|e| e.to_hex()).collect::<Vec<_>>(),
    })
}

fn hexes(groups: &[GroupId]) -> Vec<String> {
    groups.iter().map(|g| g.to_hex()).collect()
}

/// `szn library list|status`.
pub fn status(node: &Node) -> Result<Value> {
    let shared = node.store.root_groups()?;
    let of = |root: i64| -> Vec<GroupId> { shared.iter().filter(|(r, _)| *r == root).map(|(_, g)| *g).collect() };
    let roots: Vec<Value> = node.library.status()?.iter().map(|r| root_json(r, &of(r.id))).collect();
    Ok(json!({ "folders": roots }))
}

/// A folder as given, made absolute and cleaned (symlinks resolved).
fn folder(path: &Path) -> Result<PathBuf> {
    let p = szn_sys::path::canonical(path).with_context(|| format!("{}", path.display()))?;
    if !szn_sys::vfs::is_dir(&p) {
        bail!("{} is not a folder", p.display());
    }
    Ok(p)
}

/// The root holding `path` exactly, or the root a path was given for.
fn root_of(node: &Node, path: &Path) -> Result<i64> {
    let want = szn_sys::path::canonical(path).unwrap_or_else(|_| path.to_path_buf());
    node.store
        .roots()?
        .into_iter()
        .find(|r| r.path == want || r.path == path)
        .map(|r| r.id)
        .ok_or_else(|| anyhow::anyhow!("{} is not a library folder", path.display()))
}

/// [`add_to`], leaving the groups a folder is shared with as they are.
pub fn add(node: &Node, path: &Path, shared: bool, scan: bool) -> Result<Value> {
    add_to(node, path, Some(shared), None, scan)
}

/// `szn library add`: adds a folder, shared publicly or not, and with exactly `groups` when given (SPEC §13); the
/// library watcher scans it in the background unless `scan` is false (then the next full scan does). On a library
/// folder already, only its sharing changes (it is not scanned). Without `shared`, a library folder stays as it is
/// and a new one is shared publicly unless `groups` is given. The answer says whether the folder was `added`, and
/// whether anything `changed` (a new folder, or its sharing).
pub fn add_to(node: &Node, path: &Path, shared: Option<bool>, groups: Option<&[GroupId]>, scan: bool) -> Result<Value> {
    let p = folder(path)?;
    let roots = node.store.roots()?;
    if let Some(r) = roots.iter().find(|r| r.path == p).cloned() {
        let before = crate::private_groups::groups_of_root(node, r.id)?;
        let shared = shared.unwrap_or(r.shared);
        let mut changed = r.shared != shared;
        if changed {
            node.store.add_root(&p, shared)?;
        }
        let after = match groups {
            Some(g) => {
                changed |= node.store.set_root_groups(r.id, g)?;
                g.to_vec()
            }
            None => before.clone(),
        };
        if (r.shared && !shared) || before.iter().any(|g| !after.contains(g)) {
            sweep(node);
        }
        return Ok(json!({ "id": r.id, "path": p, "shared": shared, "groups": hexes(&after), "scanning": false,
                          "added": false, "changed": changed }));
    }
    // `p` is canonical: so are the folders it is compared with. The download folder may lie in the data folder (its
    // `downloads`, with a data folder given and in the Android app until the user picks one): the group folders made
    // in it are allowed.
    let data = szn_sys::path::canonical(&node.paths.data).unwrap_or_else(|_| node.paths.data.clone());
    let dl = node.download_dir();
    let downloads = szn_sys::path::canonical(&dl).unwrap_or(dl);
    let in_downloads = downloads != data && downloads.starts_with(&data) && p.starts_with(&downloads);
    if (p.starts_with(&data) && !in_downloads) || data.starts_with(&p) {
        bail!("a library folder cannot hold the node's data folder or be inside it");
    }
    let shared = shared.unwrap_or(groups.is_none());
    let id = node.library.add_with(&p, shared, scan)?;
    let groups = groups.unwrap_or_default();
    node.store.set_root_groups(id, groups)?;
    // Inside another library folder: what that one shared below it is now this one's (SPEC §10).
    if roots.iter().any(|r| p.starts_with(&r.path)) {
        sweep(node);
    }
    Ok(json!({ "id": id, "path": p, "shared": shared, "groups": hexes(groups), "scanning": scan, "added": true,
               "changed": true }))
}

/// `szn library remove`.
pub fn remove(node: &Node, path: &Path) -> Result<Value> {
    let id = root_of(node, path)?;
    node.library.remove(id)?;
    sweep(node);
    Ok(json!({ "removed": id }))
}

/// Drops the cached copies of what a folder un-shared or removed held ([`Node::sweep_caches`]); a failure is only
/// logged (serving checks the shared folders anyway).
pub fn sweep(node: &Node) {
    if let Err(e) = node.sweep_caches() {
        tracing::warn!("clearing the caches: {e:#}");
    }
}

/// `szn library scan [dir]`: scans one folder or all, and waits.
pub fn scan(node: &Node, path: Option<&Path>, quick: bool) -> Result<Value> {
    let reports = match path {
        Some(p) => match root_of(node, p) {
            Ok(id) if quick => vec![node.library.scan_quick(id)?],
            Ok(id) => vec![node.library.scan(id)?],
            Err(_) => vec![node.library.scan_paths(&[p.to_path_buf()])?],
        },
        None if quick => node.library.scan_all_quick()?,
        None => node.library.scan_all()?,
    };
    let errors: usize = reports.iter().map(|r| r.errors.len()).sum();
    Ok(json!({ "reports": reports.iter().map(report_json).collect::<Vec<_>>(), "errors": errors,
               "folders": status(node)?["folders"] }))
}

/// `szn import --candidates`.
pub fn candidates(node: &Node) -> Result<Value> {
    let c: Vec<Value> = node.library.candidates()?.iter().map(candidate_json).collect();
    Ok(json!({ "candidates": c }))
}
