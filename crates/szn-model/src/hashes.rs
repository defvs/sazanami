//! `version_id` (SPEC §4) and `toc_id` (SPEC §3).

use crate::id::{PcmId, TocId, VersionId};
use crate::release::{CdDisc, Release, TocEntry};

/// `BLAKE3("SZV1" || u32 LE count || pcm_id…)` over `pcm_ids` as given (track 0 already left out).
pub fn version_id_of(pcm_ids: &[PcmId]) -> VersionId {
    let mut h = blake3::Hasher::new();
    h.update(b"SZV1");
    h.update(&(pcm_ids.len() as u32).to_le_bytes());
    for p in pcm_ids {
        h.update(&p.0);
    }
    VersionId(*h.finalize().as_bytes())
}

/// The `pcm_id`s a version is made of: the tracks of all discs in record order, track 0 left out.
pub fn version_tracks(release: &Release) -> Vec<PcmId> {
    release.discs.iter().flat_map(|d| d.tracks.iter()).filter(|t| t.n != 0).map(|t| t.pcm_id).collect()
}

/// The `version_id` of a release record (SPEC §4).
pub fn version_id(release: &Release) -> VersionId {
    version_id_of(&version_tracks(release))
}

/// The bytes hashed for a `toc_id`; `None` when the TOC has more than 255 entries (a valid record has at most 99).
pub fn toc_bytes(toc: &[TocEntry], leadout: u32) -> Option<Vec<u8>> {
    let count = u8::try_from(toc.len()).ok()?;
    let mut b = Vec::with_capacity(9 + 6 * toc.len());
    b.extend_from_slice(b"SZT1");
    b.push(count);
    for t in toc {
        b.push(t.n);
        b.extend_from_slice(&t.lba.to_le_bytes());
        b.push(t.audio as u8);
    }
    b.extend_from_slice(&leadout.to_le_bytes());
    Some(b)
}

/// `BLAKE3("SZT1" || u8 count || (u8 n, u32 LE lba, u8 audio)… || u32 LE leadout)` (SPEC §3); `None` for a TOC of
/// more than 255 entries.
pub fn toc_id(toc: &[TocEntry], leadout: u32) -> Option<TocId> {
    toc_bytes(toc, leadout).map(|b| TocId(*blake3::hash(&b).as_bytes()))
}

impl CdDisc {
    /// This disc's `toc_id`; `None` for a TOC of more than 255 entries (never in a valid record).
    pub fn toc_id(&self) -> Option<TocId> {
        toc_id(&self.toc, self.leadout)
    }
}

/// The first and last audio track numbers of a TOC (SPEC §3), or `None` when it has no audio track.
pub fn audio_range(toc: &[TocEntry]) -> Option<(u8, u8)> {
    let mut audio = toc.iter().filter(|t| t.audio).map(|t| t.n);
    let first = audio.next()?;
    Some(audio.fold((first, first), |(lo, hi), n| (lo.min(n), hi.max(n))))
}
