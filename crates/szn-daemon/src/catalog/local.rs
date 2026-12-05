//! Library folders no one signed: their tags, read once per file (in the background when there are many) and kept
//! by file, size and time; and what their folder names say until then. Also the artist lists of records' tags
//! snapshots, read once per snapshot.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use szn_audio::Analyzer;
use szn_model::{AudioAnalyzer, BlobHash, BlobStore, FileRef, TAGS_SNAPSHOT_MAX, TagsFile, TagsSnapshot};
use szn_rip::cue::{self, CueSheet};
use szn_rip::import::{tag, tag_values};

use super::credits::{self, Listed};

/// At most this many files have their tags read while the catalog is built; more are read in the background.
pub(crate) const READ_NOW: usize = 64;

/// What a file's tags (and, for a disc image, its cue sheet) say.
#[derive(Clone, Debug, Default)]
pub(crate) struct FileTags {
    pub album: Option<String>,
    pub albumartist: Option<String>,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub date: Option<String>,
    pub label: Option<String>,
    pub catalog: Option<String>,
    pub disc: Option<u32>,
    pub n: Option<u32>,
    /// The store a comment names (Bandcamp, Qobuz…).
    pub store: Option<String>,
    /// For a disc image: title and performer of each track of its cue sheet, in order.
    pub cue: Vec<(Option<String>, Option<String>)>,
    /// Credits with the names the file lists for them ([`lists`]).
    pub lists: Vec<Listed>,
}

/// A file's credits with the names it lists for them, where the list matches ([`credits::listed`]): MusicBrainz
/// Picard's `ARTISTS` for `ARTIST`, and `ALBUMARTISTS` for `ALBUMARTIST`.
pub(crate) fn lists(t: &TagsFile) -> Vec<Listed> {
    [(&["ARTIST"][..], "ARTISTS"), (&["ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST"][..], "ALBUMARTISTS")]
        .into_iter()
        .filter_map(|(credit, list)| {
            let values = tag_values(t, list);
            if values.is_empty() {
                return None;
            }
            let credit = first(t, credit)?;
            Some((credit.clone(), credits::listed(&credit, &values)?))
        })
        .collect()
}

/// A file as last seen: where, size and time.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TagKey {
    pub file: FileRef,
    pub size: u64,
    pub mtime: u64,
}

/// A file whose tags are wanted.
#[derive(Clone, Debug)]
pub(crate) struct Job {
    pub key: TagKey,
    /// Its name in its folder, for matching cue sheets.
    pub name: String,
    /// It holds several tracks: look for its cue sheet.
    pub image: bool,
    /// The cue sheets of its folder.
    pub cues: Vec<(String, FileRef)>,
}

/// Tags read so far.
#[derive(Default)]
pub(crate) struct TagCache {
    map: Mutex<HashMap<TagKey, Arc<FileTags>>>,
    /// The [`lists`] of the files of records' tags snapshots, by snapshot.
    snapshots: Mutex<HashMap<BlobHash, Arc<[Listed]>>>,
    /// Bumped when tags read in the background arrive.
    generation: AtomicU64,
    busy: AtomicBool,
}

impl TagCache {
    pub fn get(&self, k: &TagKey) -> Option<Arc<FileTags>> {
        self.map.lock().unwrap().get(k).cloned()
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Whether files are being read in the background.
    pub fn busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    /// Forgets the files not in `keep`.
    pub fn retain(&self, keep: &HashSet<&TagKey>) {
        self.map.lock().unwrap().retain(|k, _| keep.contains(k));
    }

    /// The [`lists`] of the files of these tags snapshots, each read once from `blobs` when held (at most
    /// [`TAGS_SNAPSHOT_MAX`] bytes; one that cannot be read lists nothing); the others are forgotten.
    pub fn snapshot_lists(&self, blobs: &dyn BlobStore, hashes: &[BlobHash]) -> Vec<Listed> {
        let mut map = self.snapshots.lock().unwrap();
        let mut out = Vec::new();
        for h in hashes {
            if let Some(l) = map.get(h) {
                out.extend(l.iter().cloned());
                continue;
            }
            let held = blobs.size(h).ok().flatten();
            if held.is_none_or(|n| n > TAGS_SNAPSHOT_MAX) {
                continue;
            }
            let Ok(Some(b)) = blobs.get(h) else { continue };
            let mut seen = HashSet::new();
            let l: Arc<[Listed]> = TagsSnapshot::from_cbor(&b)
                .map(|s| s.files.iter().flat_map(lists).filter(|l| seen.insert(l.clone())).collect::<Vec<_>>())
                .unwrap_or_default()
                .into();
            out.extend(l.iter().cloned());
            map.insert(*h, l);
        }
        let keep: HashSet<&BlobHash> = hashes.iter().collect();
        map.retain(|h, _| keep.contains(h));
        out
    }

    /// Reads the tags of `jobs`: now when they are few (the answer is true), else in the background unless a reading
    /// is already running (the next build asks again for what it left).
    pub fn read(self: &Arc<Self>, analyzer: &Analyzer, jobs: Vec<Job>) -> bool {
        if jobs.is_empty() {
            return true;
        }
        if jobs.len() <= READ_NOW {
            for j in &jobs {
                let t = read_one(analyzer, j);
                self.map.lock().unwrap().insert(j.key.clone(), Arc::new(t));
            }
            return true;
        }
        if self.busy.swap(true, Ordering::SeqCst) {
            return false;
        }
        let (cache, analyzer) = (self.clone(), analyzer.clone());
        let spawned = std::thread::Builder::new().name("catalog-tags".into()).spawn(move || {
            let next = AtomicUsize::new(0);
            let done = AtomicUsize::new(0);
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, Ordering::SeqCst);
                            let Some(j) = jobs.get(i) else { break };
                            let t = read_one(&analyzer, j);
                            cache.map.lock().unwrap().insert(j.key.clone(), Arc::new(t));
                            // Let what was read show every few hundred files.
                            if done.fetch_add(1, Ordering::SeqCst) % 500 == 499 {
                                cache.generation.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                    });
                }
            });
            cache.busy.store(false, Ordering::SeqCst);
            cache.generation.fetch_add(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            self.busy.store(false, Ordering::SeqCst);
        }
        false
    }
}

/// The first non-empty value of these tags.
fn first(t: &TagsFile, keys: &[&str]) -> Option<String> {
    keys.iter().filter_map(|k| tag(t, k)).map(|v| v.trim().to_owned()).find(|v| !v.is_empty())
}

/// The number in a `TRACKNUMBER` or `DISCNUMBER` value (`3`, `03`, `3/12`).
fn number(v: Option<String>) -> Option<u32> {
    v?.split('/').next()?.trim().parse().ok()
}

fn read_one(analyzer: &Analyzer, job: &Job) -> FileTags {
    let Ok(p) = analyzer.probe(&job.key.file) else { return FileTags::default() };
    let t = &p.tags;
    let store = t.comments.iter().find_map(|c| {
        let c = String::from_utf8_lossy(c).to_lowercase();
        crate::library::STORES.iter().find(|(k, _)| c.contains(k)).map(|(_, s)| s.to_string())
    });
    let mut out = FileTags {
        album: first(t, &["ALBUM"]),
        albumartist: first(t, &["ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST"]),
        artist: first(t, &["ARTIST"]),
        title: first(t, &["TITLE"]),
        date: first(t, &["DATE", "YEAR", "ORIGINALDATE"]),
        label: first(t, &["LABEL", "ORGANIZATION", "PUBLISHER"]),
        catalog: first(t, &["CATALOGNUMBER", "CATALOG", "LABELNO"]),
        disc: number(first(t, &["DISCNUMBER"])),
        n: number(first(t, &["TRACKNUMBER"])),
        store,
        cue: Vec::new(),
        lists: lists(t),
    };
    if job.image {
        let embedded = t.cuesheet.as_deref().and_then(CueSheet::from_flac_block);
        let sheets = job
            .cues
            .iter()
            .filter_map(|(_, f)| {
                szn_audio::source::read_with(f, |r| {
                    let mut b = Vec::new();
                    r.take(16 << 20).read_to_end(&mut b)?;
                    Ok(b)
                })
                .ok()
            })
            .map(|b| CueSheet::parse(&b))
            .filter(|s| {
                s.tracks
                    .iter()
                    .find(|t| t.audio())
                    .and_then(|t| t.start())
                    .and_then(|i| s.files.get(i.file))
                    .is_some_and(|f| cue::match_file(&f.name, &[job.name.as_str()]).is_some())
            });
        if let Some(sheet) = sheets.chain(embedded).next() {
            out.cue =
                sheet.tracks.iter().filter(|t| t.audio()).map(|t| (t.title.clone(), t.performer.clone())).collect();
            out.album = out.album.or(sheet.title.clone());
            out.albumartist = out.albumartist.or(sheet.performer.clone());
            out.catalog = out.catalog.or(sheet.catalog.clone());
        }
    }
    out
}

/// What a folder's path says when its files have no tags: "Artist - Title", else the folder's name as the title
/// and the folder above as the artist.
pub(crate) fn guess(rel: &Path) -> (String, String) {
    let name = |p: &Path| {
        let s = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match s.rsplit_once('.') {
            Some((stem, ext)) if ext.eq_ignore_ascii_case("zip") => stem.to_owned(),
            _ => s,
        }
    };
    let own = name(rel);
    if let Some((a, t)) = own.split_once(" - ")
        && !a.trim().is_empty()
        && !t.trim().is_empty()
    {
        return (t.trim().to_owned(), a.trim().to_owned());
    }
    let parent = rel.parent().map(name).unwrap_or_default();
    (own, parent)
}

/// The disc number a disc folder's name gives ("Disc 2", "CD3").
pub(crate) fn disc_of(rel_file: &Path) -> Option<u32> {
    let dir = rel_file.parent()?.file_name()?.to_string_lossy();
    if !crate::library::is_disc_folder(&dir) {
        return None;
    }
    let digits: String = dir.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// The most common of some values, the first seen on a tie.
pub(crate) fn most_common<'a>(values: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for v in values {
        match counts.iter_mut().find(|(x, _)| *x == v) {
            Some(c) => c.1 += 1,
            None => counts.push((v, 1)),
        }
    }
    let best = counts.iter().map(|c| c.1).max()?;
    counts.into_iter().find(|c| c.1 == best).map(|c| c.0.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names() {
        assert_eq!(guess(Path::new("Music/Artist - Album")), ("Album".into(), "Artist".into()));
        assert_eq!(guess(Path::new("Artist/Album")), ("Album".into(), "Artist".into()));
        assert_eq!(guess(Path::new("Artist - Album.zip")), ("Album".into(), "Artist".into()));
        assert_eq!(guess(Path::new("Album")), ("Album".into(), String::new()));
        assert_eq!(disc_of(Path::new("A/Disc 2/01.flac")), Some(2));
        assert_eq!(disc_of(Path::new("A/CD03/01.flac")), Some(3));
        assert_eq!(disc_of(Path::new("A/01.flac")), None);
        assert_eq!(most_common(["a", "b", "b", "a", "c"]), Some("a".into()));
        assert_eq!(most_common([]), None);
    }
}
