//! What the web UI lists (SPEC §10, Local API): releases one per version with the record `get` would rebuild from,
//! thumbnails of search hits, and which release files the node holds.

use std::collections::HashMap;

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{BlobHash, FileRole, PublicKey, Release, VersionId};
use szn_store::{AuthorClass, RecordRow, TrustSets};

use crate::show::{self, author};
use crate::state::Node;

/// `GET /api/releases`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasesQuery {
    /// Only releases with a track in a library folder.
    #[serde(default)]
    pub held: bool,
    /// Only records by this identity (a `szn1…` key or follow link).
    pub by: Option<String>,
    /// `name` (artist, then title; the default) or `new` (newest record first).
    pub sort: Option<String>,
    /// How many to skip.
    #[serde(default)]
    pub offset: usize,
    /// At most this many (default 60, at most 500).
    pub limit: Option<usize>,
}

/// How `get` ranks a version's records by author (own, followed in priority order, trusted, the rest).
pub(crate) fn author_rank(t: &TrustSets, k: &PublicKey) -> usize {
    match t.class(k) {
        AuthorClass::Own => 0,
        AuthorClass::Followed => 1 + t.priority(k).unwrap_or(0),
        AuthorClass::Trusted => 100_000,
        AuthorClass::Unknown => 200_000,
        AuthorClass::Blocked => 300_000,
    }
}

/// The thumbnail blob of a release, when the node holds it.
pub fn thumb(node: &Node, r: &Release) -> Option<String> {
    let f = r.files.iter().find(|f| f.role == FileRole::Thumb)?;
    node.store.stored_blob_size(&f.blob).ok().flatten().map(|_| f.blob.to_hex())
}

/// Whether the node holds a blob: stored, or a file of a library folder (shared or not) as indexed.
pub fn held(node: &Node, hash: &BlobHash) -> bool {
    node.blobs.local_size(hash).ok().flatten().is_some()
}

/// Releases, one per version with a visible record whose author is not blocked: the record `get` would rebuild from,
/// with its title and artist as corrected, how many records the version has, its tracks and those in a library
/// folder, and its thumbnail when held.
pub fn releases(node: &Node, q: &ReleasesQuery) -> Result<Value> {
    let t = node.store.trust_sets()?;
    let by = q.by.as_deref().map(crate::resolve::identity_key).transpose()?;
    let mut versions: HashMap<VersionId, Vec<RecordRow>> = HashMap::new();
    for r in node.store.visible_records(q.held)? {
        if t.class(&r.author) == AuthorClass::Blocked || by.is_some_and(|b| b != r.author) {
            continue;
        }
        versions.entry(r.version).or_default().push(r);
    }
    let mut list: Vec<(RecordRow, usize, u64)> = versions
        .into_values()
        .filter_map(|mut rows| {
            rows.sort_by_key(|r| (author_rank(&t, &r.author), std::cmp::Reverse(r.ts), r.entry));
            let newest = rows.iter().map(|r| r.ts).max().unwrap_or(0);
            let n = rows.len();
            rows.into_iter().next().map(|best| (best, n, newest))
        })
        .collect();
    if q.sort.as_deref() == Some("new") {
        list.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.entry.cmp(&b.0.entry)));
    } else {
        let key = |r: &RecordRow| (r.artist.to_lowercase(), r.title.to_lowercase(), r.version);
        list.sort_by_cached_key(|(r, _, _)| key(r));
    }
    let total = list.len();
    let limit = q.limit.unwrap_or(60).clamp(1, 500);
    let mut out = Vec::new();
    for (row, n, _) in list.into_iter().skip(q.offset).take(limit) {
        let Some((a, ts, r)) = show::release(node, &row.entry)? else { continue };
        let (c, _) = show::corrections(node, &row.entry, &r, &t)?;
        let tracks: Vec<_> = r.discs.iter().flat_map(|d| &d.tracks).collect();
        let held = tracks.iter().filter(|t| node.store.in_library(&t.pcm_id).unwrap_or(false)).count();
        out.push(json!({
            "version": row.version.to_hex(),
            "record": row.entry.to_hex(),
            "title": c.album.get("ALBUM").cloned().unwrap_or_else(|| r.title.clone()),
            "artist": c.album.get("ALBUMARTIST").cloned().unwrap_or_else(|| r.artist.clone()),
            "kind": r.kind.name(),
            "date": c.album.get("DATE").cloned().or(r.date.clone()),
            "ts": ts,
            "author": author(node, &a, &t),
            "records": n,
            "tracks": tracks.len(),
            "held_tracks": held,
            "thumb": thumb(node, &r),
        }));
    }
    let next = (q.offset + limit < total).then_some(q.offset + limit);
    Ok(json!({ "releases": out, "total": total, "next": next }))
}
