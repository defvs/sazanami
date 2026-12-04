//! Folders and ZIP files that hold a release, for `szn import`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use szn_model::{AudioAnalyzer, FileRef, PcmFormat, PcmId, Result};
use szn_store::LibraryFile;

use super::walk;
use super::{Candidate, CandidateKind, Library};

/// Comment text that names a store, and the store's name.
pub(crate) const STORES: &[(&str, &str)] = &[("bandcamp.com", "Bandcamp"), ("qobuz", "Qobuz"), ("ototoy", "OTOTOY")];

/// A disc folder of a multi-disc release: `Disc 1`, `CD2`, `disk_3`...
pub(crate) fn is_disc_folder(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    ["disc", "disk", "cd"]
        .iter()
        .find_map(|p| l.strip_prefix(p))
        .is_some_and(|rest| rest.trim_start_matches([' ', '_', '-', '.']).starts_with(|c: char| c.is_ascii_digit()))
}

/// The release folder of a plain file: its folder, or the folder above a disc folder.
pub(crate) fn release_dir(rel: &Path) -> PathBuf {
    let dir = rel.parent().unwrap_or(Path::new(""));
    match dir.file_name() {
        Some(n) if is_disc_folder(&n.to_string_lossy()) => dir.parent().unwrap_or(Path::new("")).to_path_buf(),
        _ => dir.to_path_buf(),
    }
}

impl Library {
    /// The folders (with their disc folders) and ZIP files of the library that hold audio with tracks, with what they
    /// look like (a CD rip when they have a log or a cue sheet, a store download when tags name a store or the audio
    /// is not CD audio) and whether the user already published a record whose tracks are all among theirs.
    pub fn candidates(&self) -> Result<Vec<Candidate>> {
        let records = match self.store.identity()? {
            Some(me) => self.store.records_by(&me)?,
            None => Vec::new(),
        };
        let mut out = Vec::new();
        for root in self.store.roots()? {
            let mut groups: BTreeMap<(PathBuf, bool), Vec<(i64, LibraryFile)>> = BTreeMap::new();
            for (id, f) in self.store.files(root.id)? {
                if f.member.is_some() {
                    groups.entry((f.path.clone(), true)).or_default().push((id, f));
                } else if !walk::is_zip(&f.path) {
                    groups.entry((release_dir(&f.path), false)).or_default().push((id, f));
                }
            }
            for ((rel, zip), files) in groups {
                let path = root.path.join(&rel);
                let (mut audio_files, mut tracks, mut logs, mut cues) = (0, 0, 0, 0);
                let mut pcm_ids = BTreeSet::new();
                let mut not_cd = false;
                let mut first: Option<(String, FileRef)> = None;
                for (id, f) in &files {
                    let name = f.name.clone().unwrap_or_else(|| f.path.to_string_lossy().into_owned());
                    let lower = name.to_lowercase();
                    if lower.ends_with(".log") {
                        logs += 1;
                    } else if lower.ends_with(".cue") {
                        cues += 1;
                    }
                    let t = self.store.tracks(*id)?;
                    if t.is_empty() {
                        continue;
                    }
                    audio_files += 1;
                    tracks += t.len() as u64;
                    for x in t {
                        pcm_ids.insert(x.pcm_id);
                        not_cd |= x.format != PcmFormat::CD;
                    }
                    if first.as_ref().is_none_or(|(n, _)| szn_rip::classify::natural_cmp(&name, n).is_lt()) {
                        let file = match &f.member {
                            Some(raw) => FileRef::ZipMember { zip: root.path.join(&f.path), raw_name: raw.clone() },
                            None => FileRef::Path(root.path.join(&f.path)),
                        };
                        first = Some((name, file));
                    }
                }
                if audio_files == 0 {
                    continue;
                }
                let store = first.and_then(|(_, f)| self.analyzer.probe(&f).ok()).and_then(|p| {
                    p.tags.comments.iter().find_map(|c| {
                        let c = String::from_utf8_lossy(c).to_lowercase();
                        STORES.iter().find(|(k, _)| c.contains(k)).map(|(_, s)| s.to_string())
                    })
                });
                let kind = if logs > 0 || cues > 0 {
                    CandidateKind::Rip
                } else if store.is_some() || not_cd {
                    CandidateKind::Store
                } else {
                    CandidateKind::Plain
                };
                let found: Vec<_> = records
                    .iter()
                    .filter(|(_, ids)| !ids.is_empty() && ids.iter().all(|p| pcm_ids.contains(p)))
                    .map(|(e, _)| *e)
                    .collect();
                out.push(Candidate {
                    root: root.id,
                    path,
                    zip,
                    kind,
                    store,
                    audio_files,
                    tracks,
                    logs,
                    cues,
                    pcm_ids: pcm_ids.into_iter().collect::<Vec<PcmId>>(),
                    imported: !found.is_empty(),
                    records: found,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disc_folders() {
        for n in ["Disc 1", "CD2", "disk_3", "DISC-04", "cd.1"] {
            assert!(is_disc_folder(n), "{n}");
        }
        for n in ["Discography", "CDs", "Disc", "cdx1"] {
            assert!(!is_disc_folder(n), "{n}");
        }
        assert_eq!(release_dir(Path::new("a/b/Disc 2/01.flac")), Path::new("a/b"));
        assert_eq!(release_dir(Path::new("a/b/01.flac")), Path::new("a/b"));
        assert_eq!(release_dir(Path::new("CD1/01.flac")), Path::new(""));
    }
}
