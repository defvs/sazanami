//! The library routes: folders, scans, status and import candidates, over [`crate::library`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::library::{Candidate, CandidateKind, RootStatus, ScanError, ScanReport};
use crate::state::Node;

fn error_json(e: &ScanError) -> Value {
    json!({ "path": e.path, "member": e.member, "message": e.message })
}

fn root_json(r: &RootStatus) -> Value {
    json!({
        "id": r.id, "path": r.path, "shared": r.shared, "files": r.files, "zips": r.zips,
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
        "cancelled": r.cancelled,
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

/// `szn library list|status`.
pub fn status(node: &Node) -> Result<Value> {
    let roots: Vec<Value> = node.library.status()?.iter().map(root_json).collect();
    Ok(json!({ "folders": roots }))
}

/// A folder as given, made absolute and cleaned (symlinks resolved).
fn folder(path: &Path) -> Result<PathBuf> {
    let p = std::fs::canonicalize(path).with_context(|| format!("{}", path.display()))?;
    if !p.is_dir() {
        bail!("{} is not a folder", p.display());
    }
    Ok(p)
}

/// The root holding `path` exactly, or the root a path was given for.
fn root_of(node: &Node, path: &Path) -> Result<i64> {
    let want = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    node.store
        .roots()?
        .into_iter()
        .find(|r| r.path == want || r.path == path)
        .map(|r| r.id)
        .ok_or_else(|| anyhow::anyhow!("{} is not a library folder", path.display()))
}

/// `szn library add`: adds a folder; scans it in the background unless `scan` is false.
pub fn add(node: &Arc<Node>, path: &Path, shared: bool, scan: bool) -> Result<Value> {
    let p = folder(path)?;
    if p.starts_with(&node.paths.data) || node.paths.data.starts_with(&p) {
        bail!("a library folder cannot hold the node's data folder or be inside it");
    }
    for r in node.store.roots()? {
        if r.path == p {
            bail!("{} is a library folder already", p.display());
        }
    }
    let id = node.library.add(&p, shared)?;
    if scan {
        let lib = node.library.clone();
        std::thread::Builder::new().name("szn-scan".into()).spawn(move || {
            if let Err(e) = lib.scan(id) {
                tracing::warn!("scan of library folder {id}: {e}");
            }
        })?;
    }
    Ok(json!({ "id": id, "path": p, "shared": shared, "scanning": scan }))
}

/// `szn library remove`.
pub fn remove(node: &Node, path: &Path) -> Result<Value> {
    let id = root_of(node, path)?;
    node.library.remove(id)?;
    Ok(json!({ "removed": id }))
}

/// `szn library scan [dir]`: scans one folder or all, and waits.
pub fn scan(node: &Node, path: Option<&Path>) -> Result<Value> {
    let reports = match path {
        Some(p) => match root_of(node, p) {
            Ok(id) => vec![node.library.scan(id)?],
            Err(_) => vec![node.library.scan_paths(&[p.to_path_buf()])?],
        },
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
