//! `szn whois` (PLAN): the records holding the tracks of a file, in a library folder or not, a plain file or a ZIP
//! member, with their logs checked; and `szn log`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use szn_model::{AudioAnalyzer, CdTrackPosition, CdValues, EntryId, FileRef, PcmFormat, Release, TrackSlice};

use crate::checks::{self, binding_json, log_json};
use crate::library::IdentifiedTrack;
use crate::show::{author, release};
use crate::state::Node;

/// The file a path (and ZIP member name) names. A member is matched by its decoded path, with or without the ZIP's
/// top folder.
pub fn file_ref(path: &Path, member: Option<&str>) -> Result<FileRef> {
    let path = szn_sys::path::canonical(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    let Some(m) = member else { return Ok(FileRef::Path(path)) };
    let (_, listing) = szn_rip::source::Source::open(&path)?;
    let top = listing.zip.as_ref().and_then(|(_, root)| root.clone());
    let m = m.trim_start_matches('/');
    let found = listing.entries.into_iter().find(|e| {
        e.path == m
            || top.as_ref().is_some_and(|t| format!("{t}/{}", e.path) == m)
            || e.path.ends_with(&format!("/{m}"))
    });
    match found {
        Some(e) => Ok(e.file),
        None => bail!("no member {m} in {}", path.display()),
    }
}

/// CD values of a track of `file`, computed at a TOC position (cached per position).
fn real_values(
    node: &Node,
    file: &FileRef,
    t: &IdentifiedTrack,
    position: Option<CdTrackPosition>,
    cache: &mut HashMap<Option<CdTrackPosition>, Option<CdValues>>,
) -> Option<CdValues> {
    if t.format != PcmFormat::CD {
        return None;
    }
    *cache.entry(position).or_insert_with(|| {
        let slice = TrackSlice { start: t.start, end: Some(t.start + t.frames), cd: true, ar_position: position };
        node.analyzer.analyze(file, &[slice]).ok().and_then(|a| a.tracks.first().and_then(|x| x.cd))
    })
}

/// Where a track sits in a record.
fn place(r: &Release, pcm: &szn_model::PcmId) -> Option<(u32, u32, Option<String>)> {
    r.discs.iter().find_map(|d| d.tracks.iter().find(|t| t.pcm_id == *pcm).map(|t| (d.n, t.n, t.title.clone())))
}

/// The records of every track of a file, with log checks against the record's claims and against this file's audio.
pub fn whois(node: &Node, file: &FileRef, lookup: &dyn Fn(&[szn_model::PcmId]) -> Value) -> Result<Value> {
    let tracks = node.library.identify(file)?;
    let pcms: Vec<_> = tracks.iter().map(|t| t.pcm_id).collect();
    let lookups = lookup(&pcms);
    let trust = node.store.trust_sets()?;
    // One run for the request: a log named by several tracks or records is checked once, within one time budget.
    let mut run = checks::LogRun::new(false);
    let mut out = Vec::new();
    for t in &tracks {
        let mut cache = HashMap::new();
        let mut recs = Vec::new();
        for id in node.store.records_with_track(&t.pcm_id)? {
            let Some((a, ts, r)) = release(node, &id)? else { continue };
            let Some((disc, n, title)) = place(&r, &t.pcm_id) else { continue };
            let claimed =
                r.discs.iter().find(|d| d.n == disc).and_then(|d| d.tracks.iter().find(|x| x.n == n)).cloned();
            let pos = checks::position(&r, disc, n);
            let real = real_values(node, file, t, pos, &mut cache);
            let mut logs = Vec::new();
            for (c, problem) in run.logs(&*node.blobs, &r, Some(disc)) {
                let mut v = log_json(&c, problem.as_deref(), false);
                if let Some(real) = real {
                    let b = checks::bind_log(&c.log, &[(n, real)]);
                    let mut b2 = b.clone();
                    b2.checks.retain(|x| x.track == Some(n));
                    b2.missing.clear();
                    v["this_file"] = binding_json(&b2);
                }
                logs.push(v);
            }
            let record_crc_ok = match (real, claimed.as_ref().and_then(|c| c.crc32)) {
                (Some(rv), Some(c)) => Some(rv.crc32 == c),
                _ => None,
            };
            recs.push(json!({
                "entry": id.to_hex(), "ts": ts, "author": author(node, &a, &trust),
                "title": r.title, "artist": r.artist, "kind": r.kind.name(), "folder": r.folder,
                "catalog": r.catalog, "date": r.date,
                "version": szn_model::version_id(&r).to_hex(),
                "disc": disc, "n": n, "track_title": title,
                "visible": node.store.is_visible(&id)?,
                "logs": logs,
                "crc32_matches_record": record_crc_ok,
            }));
        }
        out.push(json!({
            "pcm_id": t.pcm_id.to_hex(), "n": t.n, "start": t.start, "frames": t.frames,
            "via": format!("{:?}", t.via).to_lowercase(),
            "rate": t.format.rate, "bits": t.format.bits, "channels": t.format.channels,
            "in_library": node.store.in_library(&t.pcm_id)?,
            "records": recs,
        }));
    }
    Ok(json!({ "tracks": out, "lookups": lookups }))
}

/// `szn log`: the logs of a record (one disc's, or all), with text, score, deductions and binding to the record's
/// claimed values; AccurateRip results when lookups are on.
pub fn log(node: &Node, record: &EntryId, disc: Option<u32>) -> Result<Value> {
    let (_, _, r) = release(node, record)?.ok_or_else(|| anyhow!("{} is not a release", record.to_hex()))?;
    let logs: Vec<Value> = checks::LogRun::new(true)
        .logs(&*node.blobs, &r, disc)
        .iter()
        .map(|(c, p)| {
            let mut v = log_json(c, p.as_deref(), true);
            if node.config.accuraterip
                && let Some(ar) = node.ar.disc(&r, c.disc)
            {
                v["accuraterip"] = json!(
                    ar.iter()
                        .map(|t| json!({
                            "track": t.n, "v1": t.v1, "v2": t.v2, "total": t.total, "accurate": t.accurate
                        }))
                        .collect::<Vec<_>>()
                );
            }
            v
        })
        .collect();
    if logs.is_empty() {
        bail!("the record has no log{}", disc.map(|d| format!(" for disc {d}")).unwrap_or_default());
    }
    Ok(json!({ "record": record.to_hex(), "title": r.title, "artist": r.artist, "logs": logs }))
}
