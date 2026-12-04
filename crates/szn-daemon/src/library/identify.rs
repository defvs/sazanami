//! What an audio file is (`szn whois`): its tracks, from the index when it can.

use std::path::Path;
use std::sync::atomic::Ordering;

use szn_audio::analyzer::detect;
use szn_audio::rawkey::raw_audio_key;
use szn_model::{AudioAnalyzer, Error, FileRef, Result};
use szn_store::{LibraryFile, TrackLocation};

use super::cue::{self, Folder, Slice, request};
use super::walk;
use super::{IdentifiedTrack, Library, Via, absolute, owner};

fn tracks_of(slices: &[Slice], tracks: &[TrackLocation], via: Via) -> Vec<IdentifiedTrack> {
    slices
        .iter()
        .zip(tracks)
        .map(|(s, t)| IdentifiedTrack {
            n: s.n,
            start: t.start,
            stop: t.stop,
            frames: t.frames,
            pcm_id: t.pcm_id,
            format: t.format,
            via,
        })
        .collect()
}

/// Whether an indexed file is as it was when indexed: a plain file by size and modification time, a ZIP member by
/// the ZIP's modification time and the member's size and CRC-32.
pub(crate) fn unchanged(container: &Path, row: &LibraryFile, member: Option<(u64, u32)>) -> bool {
    let Ok(m) = std::fs::metadata(container) else { return false };
    match member {
        None => (m.len(), walk::mtime_ms(&m)) == (row.size, row.mtime_ms),
        Some((size, crc)) => walk::mtime_ms(&m) == row.mtime_ms && (size, Some(crc)) == (row.size, row.crc32),
    }
}

impl Library {
    /// The tracks of an audio file, anywhere: one for a track file; for a disc image with a cue sheet (a `.cue` file
    /// beside it naming it, or one embedded in it), one per cue track, with track 0 when track 1 does not start the
    /// file. They come from the index when the file is indexed and unchanged, else from an indexed file with the same
    /// raw audio bytes, else from decoding the file. Nothing is written.
    pub fn identify(&self, file: &FileRef) -> Result<Vec<IdentifiedTrack>> {
        // Seen as the scan sees it: a link to a file in a library folder is that folder's file.
        let file = match file {
            FileRef::Path(p) => {
                std::fs::metadata(p)?;
                FileRef::Path(absolute(p))
            }
            FileRef::ZipMember { zip, raw_name } => {
                std::fs::metadata(zip)?;
                FileRef::ZipMember { zip: absolute(zip), raw_name: raw_name.clone() }
            }
        };
        let kind = detect(&file)?.ok_or_else(|| Error::Unsupported("not an audio file v1 reads".into()))?;
        let mut folder = Folder::default();
        let (container, name, member) = match &file {
            FileRef::Path(p) => {
                if let Some(dir) = p.parent()
                    && let Ok(rd) = std::fs::read_dir(dir)
                {
                    for e in rd.flatten() {
                        let n = e.file_name();
                        if walk::hidden(&n) || e.file_type().is_ok_and(|t| t.is_dir()) {
                            continue;
                        }
                        folder.add(&n.to_string_lossy(), || FileRef::Path(e.path()));
                    }
                }
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (p.clone(), name, None)
            }
            FileRef::ZipMember { zip, raw_name } => {
                let (members, _) = walk::list_zip(zip)?;
                match members.iter().find(|m| &m.raw == raw_name) {
                    Some(m) => {
                        for o in members.iter().filter(|o| o.dir == m.dir) {
                            let f = FileRef::ZipMember { zip: zip.clone(), raw_name: o.raw.clone() };
                            folder.add(&o.file_name, || f);
                        }
                        (zip.clone(), m.file_name.clone(), Some((m.size, m.crc32)))
                    }
                    None => {
                        let shown = String::from_utf8_lossy(raw_name).into_owned();
                        let name = shown.rsplit('/').next().unwrap_or_default().to_owned();
                        (zip.clone(), name, None)
                    }
                }
            }
        };
        folder.sort();
        let extra = |hash: &[u8; 32], size: u64| self.store.is_download_extra(hash, size);
        let (slices, _) = cue::slices_for(&self.analyzer, &file, kind, &name, &folder, &extra)?;

        let roots = self.store.roots()?;
        let raw = match &file {
            FileRef::ZipMember { raw_name, .. } => Some(raw_name.as_slice()),
            FileRef::Path(_) => None,
        };
        if let Some((root, rel)) = owner(&roots, &container)
            && let Some((id, row)) = self.store.file(root.id, &rel, raw)?
            && (raw.is_none() || member.is_some())
            && unchanged(&container, &row, member)
        {
            let t = self.store.tracks(id)?;
            if !t.is_empty() && cue::spans_match(&t, &slices) {
                return Ok(tracks_of(&slices, &t, Via::Index));
            }
        }
        if let Some(k) = raw_audio_key(&file)?
            && let Some(t) = self.store.tracks_by_audio_hash(&k)?
            && cue::spans_match(&t, &slices)
        {
            return Ok(tracks_of(&slices, &t, Via::AudioKey));
        }
        self.decodes.fetch_add(1, Ordering::Relaxed);
        let (slices, fa) = match self.analyzer.analyze(&file, &request(&slices)) {
            Err(Error::Invalid(_)) if slices.len() > 1 => {
                self.decodes.fetch_add(1, Ordering::Relaxed);
                (vec![Slice::WHOLE], self.analyzer.analyze(&file, &request(&[Slice::WHOLE]))?)
            }
            r => (slices, r?),
        };
        Ok(slices
            .iter()
            .zip(fa.tracks)
            .map(|(s, t)| IdentifiedTrack {
                n: s.n,
                start: s.start,
                stop: s.end,
                frames: t.frames,
                pcm_id: t.pcm_id,
                format: t.format,
                via: Via::Decoded,
            })
            .collect())
    }
}
