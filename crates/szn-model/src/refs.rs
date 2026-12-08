//! What an entry points at: the tracks and TOCs a `Find` matches it by, and the small blobs that travel with it
//! (SPEC §5, §9).

use crate::entry::{Entry, EntryBody, NoteTarget};
use crate::id::BlobHash;
use crate::release::FileRole;

/// Largest blob that travels with entries (SPEC §9 `Get`): 1 MiB.
pub const SMALL_BLOB_MAX: u64 = 1 << 20;

/// The `pcm_id`s and `toc_id`s an entry mentions, as raw bytes, for `Find`: a release's tracks (track 0 included) and
/// TOCs, and a note's `track` or `toc` targets.
pub fn mentions(entry: &Entry) -> Vec<[u8; 32]> {
    let mut out = Vec::new();
    match &entry.body {
        EntryBody::Release(r) => {
            for d in &r.discs {
                out.extend(d.tracks.iter().map(|t| t.pcm_id.0));
                out.extend(d.cd.as_ref().and_then(|cd| cd.toc_id()).map(|t| t.0));
            }
        }
        EntryBody::Note(n) => {
            for t in [Some(n.target), n.other].into_iter().flatten() {
                match t {
                    NoteTarget::Track(p) => out.push(p.0),
                    NoteTarget::Toc(t) => out.push(t.0),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out.sort();
    out.dedup();
    out
}

/// The small blobs that travel with an entry: a release's `log`, `cue`, `playlist`, `tags` and `thumb` files of at
/// most 1 MiB, a revoke's keep list, a profile's avatar.
pub fn small_blobs(entry: &Entry) -> Vec<BlobHash> {
    let mut out = Vec::new();
    match &entry.body {
        EntryBody::Release(r) => out.extend(
            r.files
                .iter()
                .filter(|f| {
                    matches!(
                        f.role,
                        FileRole::Log | FileRole::Cue | FileRole::Playlist | FileRole::Tags | FileRole::Thumb
                    ) && f.size <= SMALL_BLOB_MAX
                })
                .map(|f| f.blob),
        ),
        EntryBody::Revoke(r) => out.extend(r.keep_blob),
        EntryBody::Profile(p) => out.extend(p.avatar),
        _ => {}
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|b| seen.insert(*b));
    out
}

/// Every blob an entry names, whatever its size: a release's files, a revoke's keep list, a profile's avatar. A node
/// serves a stored blob on a group's node, or on the public node, by the entries naming it (SPEC §13).
pub fn blobs(entry: &Entry) -> Vec<BlobHash> {
    let mut out = Vec::new();
    match &entry.body {
        EntryBody::Release(r) => out.extend(r.files.iter().map(|f| f.blob)),
        EntryBody::Revoke(r) => out.extend(r.keep_blob),
        EntryBody::Profile(p) => out.extend(p.avatar),
        _ => {}
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|b| seen.insert(*b));
    out
}
