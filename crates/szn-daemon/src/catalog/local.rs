//! Library folders no one signed: their tags, read once per file (in the background when there are many) and kept
//! by file, size and time; and what their folder names say until then. Also the artist lists of records' tags
//! snapshots, read once per snapshot.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use szn_audio::Analyzer;
use szn_model::{AudioAnalyzer, BlobHash, BlobStore, Error, FileRef, TAGS_SNAPSHOT_MAX, TagsFile, TagsSnapshot};
use szn_rip::cue::{self, CueSheet};
use szn_rip::import::{tag, tag_values};

use super::credits::{self, Listed};

/// At most this many files have their tags read while the catalog is built; more are read in the background.
pub(crate) const READ_NOW: usize = 64;

/// A file whose tags could not be read for a reason that may pass is read again this long after, at a build.
const RETRY: Duration = Duration::from_secs(60);

/// One track of a disc image's cue sheet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CueEntry {
    /// The cue's track number; 0 for the audio before track 1 (hidden track one audio).
    pub n: u32,
    /// Its first frame in the image, as the library's track locations have it.
    pub start: u64,
    pub title: Option<String>,
    pub performer: Option<String>,
}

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
    /// For a disc image: the tracks of its cue sheet, in order.
    pub cue: Vec<CueEntry>,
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

/// A file as last seen: where, size and time; for a disc image, also the size, time and CRC-32 (of a ZIP member) of
/// its folder's cue sheets, whose titles it shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TagKey {
    pub file: FileRef,
    pub size: u64,
    pub mtime: u64,
    pub cues: Vec<(u64, u64, Option<u32>)>,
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
    /// Files whose tags could not be read for a reason that may pass, and when.
    failed: Mutex<HashMap<TagKey, Instant>>,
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

    /// Whether a file's tags are to be read: not read yet, and not failed in the last [`RETRY`].
    pub fn wanted(&self, k: &TagKey) -> bool {
        !self.map.lock().unwrap().contains_key(k)
            && self.failed.lock().unwrap().get(k).is_none_or(|t| t.elapsed() >= RETRY)
    }

    fn put(&self, k: &TagKey, t: Option<FileTags>) {
        match t {
            Some(t) => {
                self.failed.lock().unwrap().remove(k);
                self.map.lock().unwrap().insert(k.clone(), Arc::new(t));
            }
            None => {
                self.failed.lock().unwrap().insert(k.clone(), Instant::now());
            }
        }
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
        self.failed.lock().unwrap().retain(|k, _| keep.contains(k));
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
                self.put(&j.key, read_one(analyzer, j));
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
                            cache.put(&j.key, read_one(&analyzer, j));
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

/// Whether a read failed for a reason that may pass (permissions, a missing tool, a network share), as the library
/// scan tells them from refused or broken bytes.
fn passing(e: &Error) -> bool {
    match e {
        Error::Io(io) => !matches!(io.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::UnexpectedEof),
        Error::Backend(_) => true,
        _ => false,
    }
}

/// A file's tags; none when they could not be read for a reason that may pass ([`passing`]), so that they are read
/// again later. A file whose bytes are refused or broken has no tags.
fn read_one(analyzer: &Analyzer, job: &Job) -> Option<FileTags> {
    let p = match analyzer.probe(&job.key.file) {
        Ok(p) => p,
        Err(e) if passing(&e) => return None,
        Err(_) => return Some(FileTags::default()),
    };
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
            // By the slices the library cut, so that a track is found by where it starts (SPEC §10).
            out.cue = sheet
                .image_slices()
                .unwrap_or_default()
                .into_iter()
                .map(|s| {
                    let t = sheet.tracks.iter().find(|t| s.n != 0 && t.n == s.n && t.audio());
                    CueEntry {
                        n: s.n,
                        start: s.start,
                        title: t.and_then(|t| t.title.clone()),
                        performer: t.and_then(|t| t.performer.clone()),
                    }
                })
                .collect();
            out.album = out.album.or(sheet.title.clone());
            out.albumartist = out.albumartist.or(sheet.performer.clone());
            out.catalog = out.catalog.or(sheet.catalog.clone());
        }
    }
    Some(out)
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

    /// A short CD-format WAV file whose RIFF INFO names its title.
    fn wav_titled(title: &str) -> Vec<u8> {
        let data = vec![0u8; 4 * 588];
        let mut name = title.as_bytes().to_vec();
        name.push(0);
        if name.len() % 2 == 1 {
            name.push(0);
        }
        let mut info = b"INFO".to_vec();
        info.extend(b"INAM");
        info.extend((name.len() as u32).to_le_bytes());
        info.extend(&name);
        let mut body = b"WAVE".to_vec();
        body.extend(b"fmt ");
        body.extend(16u32.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(2u16.to_le_bytes());
        body.extend(44100u32.to_le_bytes());
        body.extend((44100u32 * 4).to_le_bytes());
        body.extend(4u16.to_le_bytes());
        body.extend(16u16.to_le_bytes());
        body.extend(b"data");
        body.extend((data.len() as u32).to_le_bytes());
        body.extend(&data);
        body.extend(b"LIST");
        body.extend((info.len() as u32).to_le_bytes());
        body.extend(&info);
        let mut out = b"RIFF".to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    /// DATA-47: a read that fails for a passing reason (here, the file cannot be opened yet) was kept as a file with
    /// no tags until the daemon restarted.
    #[test]
    fn failed_read_is_not_kept_as_empty_tags() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("01.wav");
        let key = TagKey { file: FileRef::Path(path.clone()), size: 0, mtime: 0, cues: Vec::new() };
        let job = Job { key: key.clone(), name: "01.wav".into(), image: false, cues: Vec::new() };
        let cache = Arc::new(TagCache::default());
        let analyzer = Analyzer::default();
        assert!(cache.read(&analyzer, vec![job.clone()]));
        assert!(cache.get(&key).is_none(), "a failed read leaves no tags: {:?}", cache.get(&key));
        assert!(!cache.wanted(&key), "not read again at once");

        std::fs::write(&path, wav_titled("Tone")).unwrap();
        assert!(cache.read(&analyzer, vec![job]));
        assert_eq!(cache.get(&key).and_then(|t| t.title.clone()).as_deref(), Some("Tone"));
    }
}
