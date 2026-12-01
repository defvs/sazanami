//! The rebuild writer (SPEC §10, Rebuilding the release): a release record, its tags snapshot, the audio of its
//! tracks and its blobs become the release's folder or ZIP again, with the record's paths and the files' bytes.
//!
//! - A record with `container` gives `<container.zip>`, with the top folder `container.root` when it has one, and a
//!   folder entry for every folder; any other gives the folder `<folder>/`. Nothing appears at the destination until
//!   every file has been written and checked: the work is done in a hidden folder beside it, then renamed into place.
//! - Audio is written as FLAC: STREAMINFO, then the snapshot's VORBIS_COMMENT (vendor and comments as stored), its
//!   CUESHEET and its PICTURE blocks with every field as stored, then the frames. A track whose path does not end in
//!   `.flac` gets that extension, and the result says so.
//! - The audio read for each track must hash to its `pcm_id`; each audio file written is then decoded again and every
//!   track's `pcm_id` checked. A mismatch fails the rebuild.
//! - [`Layout::Image`] writes each `cd` disc of track layout as one image file (SPEC §3), with a cue whose positions
//!   come from the tracks' `frames`.
//! - What is missing (a track's audio, a blob, an embedded picture) is listed in [`Rebuilt::missing`]; the rest is
//!   written.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use szn_model::paths::{check_collisions, check_component, check_path, collision_key, map_name, release_paths};
use szn_model::{
    AudioAnalyzer, BlobHash, BlobStore, ContentId, DiscLayout, EmbeddedChecksum, Error, FileRef, FileRole,
    OutboardStore, PcmFormat, PieceDecoder, PieceSource, Release, Result, TagsFile, TagsSnapshot, Track, TrackHolding,
    TrackShape, TrackSlice,
};

use crate::analyzer::Analyzer;
use crate::encode::FlacWriter;
use crate::outboard::{check_piece, verify_outboard};
use crate::{enc, invalid, pcm, tags};

/// Where the `S` of the record's tracks comes from.
pub trait TrackAudio: Sync {
    /// A reader of all of the track's `S`, header first; `None` if this node does not have all of it.
    fn open(&self, track: &TrackShape) -> Result<Option<Box<dyn Read + '_>>>;
}

/// `S` read piece by piece from a piece source (the download store, or the library), each piece decoded and, when
/// the outboard store has the track's outboard, checked against it.
pub struct PieceAudioSource<'a> {
    /// The pieces.
    pub pieces: &'a dyn PieceSource,
    /// Their decoder.
    pub decoder: &'a dyn PieceDecoder,
    /// Outboards to check pieces against.
    pub outboards: Option<&'a dyn OutboardStore>,
}

struct PieceReader<'a> {
    src: &'a PieceAudioSource<'a>,
    shape: TrackShape,
    k: u32,
    n: u32,
    outboard: Option<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl PieceReader<'_> {
    fn next_piece(&mut self) -> Result<()> {
        let (k, id) = (self.k, self.shape.pcm_id);
        let piece = self
            .src
            .pieces
            .piece_audio(&id, k)?
            .ok_or_else(|| Error::Io(io::Error::new(io::ErrorKind::NotFound, format!("piece {k} went away"))))?;
        let bytes = self.src.decoder.decode_piece(&self.shape, k, &piece)?;
        if let Some(ob) = &self.outboard {
            check_piece(&id.0, self.shape.s_len(), ob, k, &bytes)?;
        }
        self.buf = bytes;
        self.pos = 0;
        self.k += 1;
        Ok(())
    }
}

impl Read for PieceReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.buf.len() {
            if self.k == self.n {
                return Ok(0);
            }
            self.next_piece().map_err(|e| match e {
                Error::Io(e) => e,
                e => io::Error::other(e),
            })?;
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl TrackAudio for PieceAudioSource<'_> {
    fn open(&self, track: &TrackShape) -> Result<Option<Box<dyn Read + '_>>> {
        let size = track.s_len();
        let n = pcm::piece_count(size);
        match self.pieces.holding(&track.pcm_id)? {
            Some(TrackHolding::Complete) => {}
            Some(TrackHolding::Partial(bits)) if (0..n).all(|k| bits.get(k)) => {}
            _ => return Ok(None),
        }
        let outboard = match self.outboards {
            Some(obs) => match obs.outboard(&ContentId(track.pcm_id.0), 0, u32::MAX)? {
                Some(slice) if slice.size == size => {
                    verify_outboard(&track.pcm_id.0, size, &slice.data)?;
                    Some(slice.data)
                }
                Some(slice) => {
                    return Err(Error::Verify(format!(
                        "the outboard is for {} bytes, the track has {size}",
                        slice.size
                    )));
                }
                None => None,
            },
            None => None,
        };
        Ok(Some(Box::new(PieceReader { src: self, shape: *track, k: 0, n, outboard, buf: Vec::new(), pos: 0 })))
    }
}

/// How the audio is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    /// As the record has it.
    #[default]
    AsRecord,
    /// `cd` discs of track layout as one image file each, with a cue (`--layout image`).
    Image,
}

/// Tag values that replace the snapshot's (followed keys' `metadata` notes, SPEC §5): Vorbis comment names (any
/// case) to values, an empty value deleting the comment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Corrections {
    /// Album fields, for every audio file.
    pub album: BTreeMap<String, String>,
    /// Track fields, by `pcm_id`; not applied to image files, which hold several tracks.
    pub tracks: HashMap<szn_model::PcmId, BTreeMap<String, String>>,
}

/// Rebuild settings.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Audio layout.
    pub layout: Layout,
    /// Tag corrections to apply.
    pub corrections: Option<Corrections>,
    /// Worker threads (0: one per core).
    pub threads: usize,
    /// Replace the destination if it exists (a rebuild run again when missing files arrive); otherwise an existing
    /// destination is an error.
    pub replace: bool,
}

/// Something the rebuild could not write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// The release path concerned (for a picture, the audio file's).
    pub path: String,
    /// What is missing: `audio of track N`, `picture N`, or the file's role.
    pub what: String,
}

/// What a rebuild wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rebuilt {
    /// The folder or ZIP file written.
    pub path: PathBuf,
    /// The release paths written (below the ZIP's top folder, if any), sorted.
    pub written: Vec<String>,
    /// What is missing.
    pub missing: Vec<Missing>,
    /// What the user should know: files written under another name, generated cues and tags.
    pub notes: Vec<String>,
}

/// One audio file to write.
struct AudioFile<'r> {
    format: PcmFormat,
    tracks: Vec<&'r Track>,
    tags: TagsFile,
}

/// One file to write.
enum Content<'r> {
    Audio(AudioFile<'r>),
    Blob(BlobHash, u64, FileRole),
    /// A generated cue.
    Cue(Vec<u8>),
}

struct Item<'r> {
    path: String,
    content: Content<'r>,
}

/// What writing one item gave.
enum Outcome {
    Written(Vec<Missing>),
    Missing(Vec<Missing>),
}

fn track_shape(t: &Track) -> TrackShape {
    TrackShape {
        pcm_id: t.pcm_id,
        format: PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels },
        frames: t.frames,
    }
}

fn split_dir(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((d, n)) => (&path[..d.len() + 1], n),
        None => ("", path),
    }
}

/// `path` with the extension `.flac` (replacing the one it has).
fn flac_path(path: &str) -> String {
    let (dir, name) = split_dir(path);
    let stem = match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    };
    format!("{dir}{stem}.flac")
}

/// `<prefix><name><suffix>` as one path component, `name` mapped by the rules of SPEC §10 and shortened so that
/// the whole fits in 255 bytes.
fn component(prefix: &str, name: &str, suffix: &str) -> String {
    let mut name = map_name(name);
    let room = 255usize.saturating_sub(prefix.len() + suffix.len());
    if name.len() > room {
        let mut end = room;
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name.truncate(end);
    }
    map_name(&format!("{prefix}{name}{suffix}"))
}

fn comment_key(c: &[u8]) -> Vec<u8> {
    let end = c.iter().position(|&b| b == b'=').unwrap_or(c.len());
    c[..end].to_ascii_uppercase()
}

/// Replaces the comments named in `fields` (at the place of the first one, else at the end); an empty value
/// deletes.
fn apply_fields(comments: &mut Vec<Vec<u8>>, fields: &BTreeMap<String, String>) {
    for (key, value) in fields {
        let k = key.to_ascii_uppercase().into_bytes();
        let at = comments.iter().position(|c| comment_key(c) == k);
        comments.retain(|c| comment_key(c) != k);
        if !value.is_empty() {
            let mut c = k.clone();
            c.push(b'=');
            c.extend_from_slice(value.as_bytes());
            let at = at.unwrap_or(comments.len()).min(comments.len());
            comments.insert(at, c);
        }
    }
}

/// Comments that describe one track, left out of an image file's tags.
const TRACK_ONLY: [&str; 5] = ["TITLE", "TRACKNUMBER", "TRACKTOTAL", "TOTALTRACKS", "ISRC"];

/// Tags made from the record, for a file the snapshot has nothing for.
fn record_tags(release: &Release, disc: u32, track: Option<&Track>) -> TagsFile {
    let mut c: Vec<Vec<u8>> = Vec::new();
    let mut add = |k: &str, v: &str| c.push(format!("{k}={v}").into_bytes());
    if let Some(t) = track {
        if let Some(title) = &t.title {
            add("TITLE", title);
        }
        add("ARTIST", t.artist.as_deref().unwrap_or(&release.artist));
        add("TRACKNUMBER", &t.n.to_string());
    } else {
        add("ARTIST", &release.artist);
    }
    add("ALBUM", &release.title);
    add("ALBUMARTIST", &release.artist);
    if release.discs.len() > 1 {
        add("DISCNUMBER", &disc.to_string());
    }
    for (k, v) in [("DATE", &release.date), ("CATALOGNUMBER", &release.catalog), ("LABEL", &release.label)] {
        if let Some(v) = v {
            add(k, v);
        }
    }
    TagsFile { path: None, disc: None, n: None, vendor: Vec::new(), comments: c, pictures: Vec::new(), cuesheet: None }
}

/// A cue sheet time (MM:SS:FF, 75 sectors of 588 frames a second) of a position in frames, rounded down.
fn cue_time(frames: u64) -> String {
    let sectors = frames / 588;
    format!("{:02}:{:02}:{:02}", sectors / 75 / 60, sectors / 75 % 60, sectors % 75)
}

fn cue_text(s: &str) -> String {
    s.replace('"', "'").replace(['\r', '\n'], " ")
}

/// A cue sheet for an image file made of `tracks` (track 0 first when present).
fn image_cue(release: &Release, image_name: &str, tracks: &[&Track], notes: &mut Vec<String>) -> Vec<u8> {
    let mut s = format!(
        "PERFORMER \"{}\"\r\nTITLE \"{}\"\r\nFILE \"{}\" WAVE\r\n",
        cue_text(&release.artist),
        cue_text(&release.title),
        cue_text(image_name)
    );
    let mut at = 0u64;
    let mut htoa = None;
    for t in tracks {
        if t.n == 0 {
            htoa = Some(at);
            at += t.frames;
            continue;
        }
        s.push_str(&format!("  TRACK {:02} AUDIO\r\n", t.n));
        if let Some(title) = &t.title {
            s.push_str(&format!("    TITLE \"{}\"\r\n", cue_text(title)));
        }
        if let Some(a) = &t.artist {
            s.push_str(&format!("    PERFORMER \"{}\"\r\n", cue_text(a)));
        }
        if let Some(h) = htoa.take() {
            s.push_str(&format!("    INDEX 00 {}\r\n", cue_time(h)));
        }
        s.push_str(&format!("    INDEX 01 {}\r\n", cue_time(at)));
        if !at.is_multiple_of(588) {
            notes.push(format!(
                "{image_name}: track {} does not start on a CD sector; its cue time is rounded down",
                t.n
            ));
        }
        at += t.frames;
    }
    s.into_bytes()
}

fn fallback_folder(release: &Release) -> String {
    match &release.catalog {
        Some(c) => component("", &format!("{} - {} [{c}]", release.artist, release.title), ""),
        None => component("", &format!("{} - {}", release.artist, release.title), ""),
    }
}

/// The files to write, in the record's order.
fn plan<'r>(
    release: &'r Release,
    tags: Option<&TagsSnapshot>,
    opts: &Options,
    notes: &mut Vec<String>,
) -> Result<Vec<Item<'r>>> {
    let by_path: HashMap<&str, &TagsFile> =
        tags.map(|t| t.files.iter().filter_map(|f| Some((f.path.as_deref()?, f))).collect()).unwrap_or_default();
    let by_number: HashMap<(u32, u32), &TagsFile> =
        tags.map(|t| t.files.iter().filter_map(|f| Some(((f.disc?, f.n?), f))).collect()).unwrap_or_default();
    let snapshot = |path: Option<&str>, disc: u32, n: Option<u32>| -> Option<TagsFile> {
        path.and_then(|p| by_path.get(p)).or_else(|| n.and_then(|n| by_number.get(&(disc, n)))).map(|f| TagsFile {
            path: None,
            disc: None,
            n: None,
            ..(*f).clone()
        })
    };
    // Collision keys of every path the record names, for the names made here.
    let mut taken: HashSet<String> = release_paths(release).into_iter().map(collision_key).collect();
    let multi = release.discs.len() > 1;
    let mut out = Vec::new();
    for disc in &release.discs {
        if disc.tracks.is_empty() {
            continue;
        }
        let first = &disc.tracks[0];
        let format = PcmFormat { rate: first.rate, bits: first.bits, channels: first.channels };
        let layout = disc.cd.as_ref().map(|c| c.layout);
        let disc_dir = if multi { format!("Disc {}/", disc.n) } else { String::new() };
        let image_name = |taken: &HashSet<String>, dir: &str| {
            let mut stem = format!("{} - {}", release.artist, release.title);
            if multi {
                stem.push_str(&format!(" (Disc {})", disc.n));
            }
            let mut suffix = String::new();
            for i in 1.. {
                let name = component("", &format!("{stem}{suffix}"), ".flac");
                let cue = format!("{}.cue", &name[..name.len() - 5]);
                if !taken.contains(&collision_key(&format!("{dir}{name}")))
                    && !taken.contains(&collision_key(&format!("{dir}{cue}")))
                {
                    return (name, cue);
                }
                suffix = format!(" (image {i})");
            }
            unreachable!()
        };
        let check_format = |tracks: &[&Track]| {
            if tracks.iter().any(|t| (t.rate, t.bits, t.channels) != (format.rate, format.bits, format.channels)) {
                return Err(invalid(format!("the tracks of disc {} differ in format", disc.n)));
            }
            Ok(())
        };
        if layout == Some(DiscLayout::Image) {
            let tracks: Vec<&Track> = disc.tracks.iter().collect();
            check_format(&tracks)?;
            let path = first.path.as_deref();
            if tracks.iter().any(|t| t.path.as_deref() != path) {
                return Err(invalid(format!("the tracks of image disc {} have different paths", disc.n)));
            }
            let written = match path {
                Some(p) => p.to_string(),
                None => format!("{disc_dir}{}", image_name(&taken, &disc_dir).0),
            };
            let tags = snapshot(path, disc.n, None).unwrap_or_else(|| {
                notes.push(format!("{written}: no tags in the snapshot; tags made from the record"));
                record_tags(release, disc.n, None)
            });
            out.push(Item { path: written, content: Content::Audio(AudioFile { format, tracks, tags }) });
        } else if layout == Some(DiscLayout::Tracks) && opts.layout == Layout::Image {
            let tracks: Vec<&Track> = disc.tracks.iter().collect();
            check_format(&tracks)?;
            let dir = first.path.as_deref().map_or(disc_dir.clone(), |p| split_dir(p).0.to_string());
            let (name, cue_name) = image_name(&taken, &dir);
            let (image, cue) = (format!("{dir}{name}"), format!("{dir}{cue_name}"));
            taken.insert(collision_key(&image));
            taken.insert(collision_key(&cue));
            let numbered = tracks.iter().find(|t| t.n > 0).unwrap_or(&first);
            let tags = match snapshot(numbered.path.as_deref(), disc.n, Some(numbered.n)) {
                Some(mut t) => {
                    t.comments.retain(|c| !TRACK_ONLY.iter().any(|k| comment_key(c) == k.as_bytes()));
                    apply_fields(&mut t.comments, &BTreeMap::from([("ARTIST".to_string(), release.artist.clone())]));
                    t.cuesheet = None;
                    notes.push(format!(
                        "{image}: tags of track {} without its track fields, ARTIST set to the album artist",
                        numbered.n
                    ));
                    t
                }
                None => {
                    notes.push(format!("{image}: no tags in the snapshot; tags made from the record"));
                    record_tags(release, disc.n, None)
                }
            };
            notes.push(format!(
                "disc {} written as the image {image}, with the cue {cue} made from the tracks' lengths",
                disc.n
            ));
            let cue_bytes = image_cue(release, &name, &tracks, notes);
            out.push(Item { path: image, content: Content::Audio(AudioFile { format, tracks, tags }) });
            out.push(Item { path: cue, content: Content::Cue(cue_bytes) });
        } else {
            for t in &disc.tracks {
                let written = match &t.path {
                    Some(p) => {
                        let fp = flac_path(p);
                        if fp != *p {
                            notes.push(format!("{p} is written as FLAC, as {fp}"));
                        }
                        fp
                    }
                    None => {
                        let title = t.title.clone().unwrap_or_else(|| format!("Track {:02}", t.n));
                        let p = format!("{disc_dir}{}", component(&format!("{:02}. ", t.n), &title, ".flac"));
                        taken.insert(collision_key(&p));
                        p
                    }
                };
                let mut tags = snapshot(t.path.as_deref(), disc.n, Some(t.n)).unwrap_or_else(|| {
                    notes.push(format!("{written}: no tags in the snapshot; tags made from the record"));
                    record_tags(release, disc.n, Some(t))
                });
                if let Some(f) = opts.corrections.as_ref().and_then(|c| c.tracks.get(&t.pcm_id)) {
                    apply_fields(&mut tags.comments, f);
                }
                let format = PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels };
                out.push(Item { path: written, content: Content::Audio(AudioFile { format, tracks: vec![t], tags }) });
            }
        }
    }
    if let Some(c) = &opts.corrections {
        for item in &mut out {
            if let Content::Audio(a) = &mut item.content {
                apply_fields(&mut a.tags.comments, &c.album);
            }
        }
    }
    for f in &release.files {
        if f.role.pathless() {
            continue;
        }
        let Some(p) = &f.path else { return Err(invalid(format!("a {} file without a path", f.role.name()))) };
        out.push(Item { path: p.clone(), content: Content::Blob(f.blob, f.size, f.role) });
    }
    for item in &out {
        check_path(&item.path).map_err(|e| invalid(format!("{:?}: {e}", item.path)))?;
    }
    check_collisions(out.iter().map(|i| i.path.as_str())).map_err(|e| invalid(e.to_string()))?;
    Ok(out)
}

/// Rebuilds `release` into `out_dir` (see the module documentation). `tags` is the release's tags snapshot, if
/// found.
pub fn rebuild(
    analyzer: &Analyzer,
    release: &Release,
    tags: Option<&TagsSnapshot>,
    audio: &dyn TrackAudio,
    blobs: &dyn BlobStore,
    out_dir: &Path,
    opts: &Options,
) -> Result<Rebuilt> {
    let mut notes = Vec::new();
    let items = plan(release, tags, opts, &mut notes)?;
    let (dest, prefix) = match &release.container {
        Some(c) => {
            check_component(&c.zip).map_err(|e| invalid(format!("container.zip: {e}")))?;
            if let Some(r) = &c.root {
                check_component(r).map_err(|e| invalid(format!("container.root: {e}")))?;
            }
            (out_dir.join(&c.zip), c.root.as_ref().map(|r| format!("{r}/")).unwrap_or_default())
        }
        None => {
            let folder = if release.folder.is_empty() { fallback_folder(release) } else { release.folder.clone() };
            check_component(&folder).map_err(|e| invalid(format!("folder: {e}")))?;
            (out_dir.join(folder), String::new())
        }
    };
    if !opts.replace && dest.symlink_metadata().is_ok() {
        return Err(invalid(format!("{} already exists", dest.display())));
    }
    fs::create_dir_all(out_dir)?;
    let work = tempfile::Builder::new().prefix(".szn-rebuild-").tempdir_in(out_dir)?;
    let zip = release.container.is_some();
    let tree = work.path().join("tree");
    fs::create_dir(&tree)?;
    let staged: Vec<PathBuf> = (0..items.len())
        .map(|i| if zip { work.path().join(format!("file-{i}")) } else { tree.join(&items[i].path) })
        .collect();

    // Write every file, longest audio first.
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| match &items[i].content {
        Content::Audio(a) => std::cmp::Reverse(a.tracks.iter().map(|t| t.frames).sum::<u64>() + 1),
        _ => std::cmp::Reverse(0),
    });
    let threads = match opts.threads {
        0 => std::thread::available_parallelism().map_or(4, |n| n.get()),
        n => n,
    };
    let results: Vec<Mutex<Option<Result<Outcome>>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..threads.min(items.len()) {
            s.spawn(|| {
                while !failed.load(Ordering::Relaxed) {
                    let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let r = write_item(&items[i], audio, blobs, &staged[i]);
                    if r.is_err() {
                        failed.store(true, Ordering::Relaxed);
                    }
                    *results[i].lock().unwrap() = Some(r);
                }
            });
        }
    });
    let mut missing = Vec::new();
    let mut written = Vec::new();
    for (i, r) in results.into_iter().enumerate() {
        match r.into_inner().unwrap() {
            Some(Ok(Outcome::Written(m))) => {
                written.push(i);
                missing.extend(m);
            }
            Some(Ok(Outcome::Missing(m))) => missing.extend(m),
            Some(Err(e)) => return Err(e),
            None => return Err(enc("a file was not written")),
        }
    }

    // Check the audio as written, then put everything in place.
    let out_zip = work.path().join("out.zip");
    let audio_written: Vec<(FileRef, &Item)> = written
        .iter()
        .filter(|&&i| matches!(items[i].content, Content::Audio(_)))
        .map(|&i| {
            let file = if zip {
                let raw_name = format!("{prefix}{}", items[i].path).into_bytes();
                FileRef::ZipMember { zip: out_zip.clone(), raw_name }
            } else {
                FileRef::Path(staged[i].clone())
            };
            (file, &items[i])
        })
        .collect();
    let built = if zip {
        let entries: Vec<(String, &Path, bool)> = written
            .iter()
            .map(|&i| {
                let deflate = match &items[i].content {
                    Content::Audio(_) => false,
                    Content::Cue(_) => true,
                    Content::Blob(_, _, role) => {
                        matches!(role, FileRole::Log | FileRole::Cue | FileRole::Playlist | FileRole::Other)
                    }
                };
                (items[i].path.clone(), staged[i].as_path(), deflate)
            })
            .collect();
        write_zip(&out_zip, &prefix, &entries)?;
        out_zip.clone()
    } else {
        tree.clone()
    };
    verify(analyzer, &audio_written, threads)?;
    if dest.symlink_metadata().is_ok() {
        // opts.replace: the old one goes into the work folder, which is deleted on return.
        let old = work.path().join("old");
        fs::rename(&dest, &old)?;
        if let Err(e) = fs::rename(&built, &dest) {
            let _ = fs::rename(&old, &dest);
            return Err(e.into());
        }
    } else {
        fs::rename(&built, &dest)?;
    }
    let mut written: Vec<String> = written.into_iter().map(|i| items[i].path.clone()).collect();
    written.sort();
    Ok(Rebuilt { path: dest, written, missing, notes })
}

fn create(dest: &Path) -> Result<BufWriter<File>> {
    if let Some(d) = dest.parent() {
        fs::create_dir_all(d)?;
    }
    Ok(BufWriter::with_capacity(1 << 20, File::create(dest)?))
}

fn finish(w: BufWriter<File>) -> Result<()> {
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}

fn write_item(item: &Item, audio: &dyn TrackAudio, blobs: &dyn BlobStore, dest: &Path) -> Result<Outcome> {
    match &item.content {
        Content::Audio(a) => write_audio(&item.path, a, audio, blobs, dest),
        Content::Blob(hash, size, role) => {
            let what = || vec![Missing { path: item.path.clone(), what: role.name().to_string() }];
            if blobs.size(hash)?.is_none() {
                return Ok(Outcome::Missing(what()));
            }
            let mut w = create(dest)?;
            if !copy_blob(blobs, hash, *size, &mut w)? {
                drop(w);
                fs::remove_file(dest)?;
                return Ok(Outcome::Missing(what()));
            }
            finish(w)?;
            Ok(Outcome::Written(Vec::new()))
        }
        Content::Cue(bytes) => {
            let mut w = create(dest)?;
            w.write_all(bytes)?;
            finish(w)?;
            Ok(Outcome::Written(Vec::new()))
        }
    }
}

/// Copies a blob to `w` 1 MiB at a time, checking its size and hash; false if it went away.
fn copy_blob(blobs: &dyn BlobStore, hash: &BlobHash, size: u64, w: &mut dyn Write) -> Result<bool> {
    let wrong_size = || Error::Verify(format!("a blob is not of the record's size, {size} bytes"));
    let mut h = blake3::Hasher::new();
    let mut at = 0;
    while at < size {
        let Some(chunk) = blobs.read(hash, at, pcm::PIECE_LEN as u32)? else { return Ok(false) };
        if chunk.is_empty() || at + chunk.len() as u64 > size {
            return Err(wrong_size());
        }
        h.update(&chunk);
        w.write_all(&chunk)?;
        at += chunk.len() as u64;
    }
    if blobs.size(hash)? != Some(size) {
        return Err(wrong_size());
    }
    if *h.finalize().as_bytes() != hash.0 {
        return Err(Error::Verify("a blob does not hash to its id".into()));
    }
    Ok(true)
}

/// The error a [`TrackAudio`] reader carried in an `io::Error`, or the `io::Error`.
fn from_io(e: io::Error) -> Error {
    if !e.get_ref().is_some_and(|i| i.is::<Error>()) {
        return e.into();
    }
    match e.into_inner().map(|i| i.downcast::<Error>()) {
        Some(Ok(e)) => *e,
        _ => Error::Io(io::Error::other("an error was lost")),
    }
}

/// Writes one audio file.
fn write_audio(
    path: &str,
    a: &AudioFile,
    audio: &dyn TrackAudio,
    blobs: &dyn BlobStore,
    dest: &Path,
) -> Result<Outcome> {
    let mut readers = Vec::with_capacity(a.tracks.len());
    let mut missing = Vec::new();
    for t in &a.tracks {
        match audio.open(&track_shape(t))? {
            Some(r) => readers.push(r),
            None => missing.push(Missing { path: path.to_string(), what: format!("audio of track {}", t.n) }),
        }
    }
    if !missing.is_empty() {
        return Ok(Outcome::Missing(missing));
    }
    let mut file_tags = a.tags.clone();
    let mut kept = Vec::with_capacity(file_tags.pictures.len());
    let mut data = Vec::with_capacity(file_tags.pictures.len());
    for (i, p) in file_tags.pictures.iter().enumerate() {
        let mut d = Vec::new();
        match blobs.size(&p.blob)? {
            Some(size) if copy_blob(blobs, &p.blob, size, &mut d)? => {
                kept.push(p.clone());
                data.push(d);
            }
            _ => missing.push(Missing { path: path.to_string(), what: format!("picture {i}") }),
        }
    }
    file_tags.pictures = kept;
    let blocks = tags::to_flac_blocks(&file_tags, &data)?;
    let mut w = FlacWriter::new(create(dest)?, a.format, &blocks)?;
    let fs = a.format.frame_size() as usize;
    let mut chunk = vec![0u8; fs * 16384];
    let mut samples = Vec::with_capacity(chunk.len());
    for (t, mut r) in a.tracks.iter().zip(readers) {
        let short = |e: io::Error| match e.kind() {
            io::ErrorKind::UnexpectedEof => Error::Verify(format!("the audio of track {} is short", t.n)),
            _ => from_io(e),
        };
        let mut h = blake3::Hasher::new();
        let mut head = [0u8; 16];
        r.read_exact(&mut head).map_err(short)?;
        if head != pcm::header(&a.format) {
            return Err(Error::Verify(format!("the audio of track {} is not in the record's format", t.n)));
        }
        h.update(&head);
        let mut left = t.frames as usize * fs;
        while left > 0 {
            let n = left.min(chunk.len());
            r.read_exact(&mut chunk[..n]).map_err(short)?;
            h.update(&chunk[..n]);
            samples.clear();
            pcm::unpack(&chunk[..n], a.format.bits, &mut samples);
            w.push(&samples)?;
            left -= n;
        }
        if r.read(&mut head[..1]).map_err(from_io)? != 0 {
            return Err(Error::Verify(format!("the audio of track {} is longer than the record says", t.n)));
        }
        if *h.finalize().as_bytes() != t.pcm_id.0 {
            return Err(Error::Verify(format!("the audio of track {} does not hash to its pcm_id", t.n)));
        }
    }
    let (w, _) = w.finish()?;
    finish(w)?;
    Ok(Outcome::Written(missing))
}

/// Decodes each written audio file and checks each track's `pcm_id`.
fn verify(analyzer: &Analyzer, files: &[(FileRef, &Item)], threads: usize) -> Result<()> {
    let next = AtomicUsize::new(0);
    let errors = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads.min(files.len()) {
            s.spawn(|| {
                while let Some((file, item)) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Content::Audio(a) = &item.content
                        && let Err(e) = verify_one(analyzer, file, a)
                    {
                        errors.lock().unwrap().push(format!("{}: {e}", item.path));
                    }
                }
            });
        }
    });
    let errors = errors.into_inner().unwrap();
    if errors.is_empty() { Ok(()) } else { Err(Error::Verify(errors.join("; "))) }
}

fn verify_one(analyzer: &Analyzer, file: &FileRef, a: &AudioFile) -> Result<()> {
    let mut start = 0;
    let slices: Vec<TrackSlice> = a
        .tracks
        .iter()
        .map(|t| {
            let s = TrackSlice { start, end: Some(start + t.frames), cd: false, ar_position: None };
            start += t.frames;
            s
        })
        .collect();
    let got = analyzer.analyze(file, &slices)?;
    if got.frames != start || got.format != a.format || got.checksum == EmbeddedChecksum::Mismatch {
        return Err(Error::Verify(format!("decodes to {} frames of {:?}", got.frames, got.format)));
    }
    for (t, f) in a.tracks.iter().zip(&got.tracks) {
        if f.pcm_id != t.pcm_id {
            return Err(Error::Verify(format!("track {} decodes to another pcm_id", t.n)));
        }
    }
    Ok(())
}

/// Writes a ZIP of `entries` (release path, file, deflate) under `prefix`, with a folder entry for each folder, in
/// name order.
fn write_zip(out: &Path, prefix: &str, entries: &[(String, &Path, bool)]) -> Result<()> {
    let zerr = |e: zip::result::ZipError| Error::Io(io::Error::other(format!("ZIP: {e}")));
    let mut names: BTreeSet<String> = BTreeSet::new();
    if !prefix.is_empty() {
        names.insert(prefix.to_string());
    }
    for (p, _, _) in entries {
        for (at, _) in p.match_indices('/') {
            names.insert(format!("{prefix}{}", &p[..=at]));
        }
    }
    let files: HashMap<String, (&Path, bool)> =
        entries.iter().map(|(p, f, d)| (format!("{prefix}{p}"), (*f, *d))).collect();
    names.extend(files.keys().cloned());
    let mut z = zip::ZipWriter::new(create(out)?);
    for name in &names {
        let Some(&(file, deflate)) = files.get(name) else {
            z.add_directory(name.as_str(), zip::write::SimpleFileOptions::default()).map_err(zerr)?;
            continue;
        };
        let size = fs::metadata(file)?.len();
        let method = if deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        let options = zip::write::SimpleFileOptions::default().compression_method(method).large_file(size >= 1 << 32);
        z.start_file(name.as_str(), options).map_err(zerr)?;
        io::copy(&mut File::open(file)?, &mut z)?;
    }
    finish(z.finish().map_err(zerr)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use szn_model::mem::{MemBlobStore, MemOutboardStore, MemPieceSource};
    use szn_model::{
        CdDisc, Container, Disc, PcmId, Picture, PieceAudio, PieceBitmap, ReleaseFile, ReleaseKind, TocEntry,
    };
    use szn_vectors::{array, hash, lcg_samples, load, uint};

    use crate::AudioConfig;
    use crate::analyzer::read_tags;
    use crate::encode::encode_stream;
    use crate::outboard::outboard;
    use crate::pieces::{FlacPieceDecoder, LibraryPieces};
    use crate::track::{MemLocator, TrackLocation};
    use crate::trackcache::TrackCache;

    const CD: PcmFormat = PcmFormat::CD;

    /// Tracks served as pieces from FLAC files, as the library serves them; outboards and blobs in memory.
    struct Node {
        dir: tempfile::TempDir,
        analyzer: Analyzer,
        locator: Arc<MemLocator>,
        pieces: LibraryPieces,
        outboards: MemOutboardStore,
        blobs: MemBlobStore,
    }

    impl Node {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let analyzer = Analyzer::new(AudioConfig::default());
            let locator = Arc::new(MemLocator::new());
            let cache = Arc::new(TrackCache::open(&dir.path().join("cache"), 1 << 30).unwrap());
            let pieces = LibraryPieces::new(analyzer.clone(), locator.clone(), cache);
            Self { dir, analyzer, locator, pieces, outboards: MemOutboardStore::new(), blobs: MemBlobStore::new() }
        }

        /// A track of these sample bytes (`S` without its header), served by this node when `served`.
        fn track(&self, n: u32, format: PcmFormat, body: &[u8], path: Option<&str>, served: bool) -> Track {
            let mut s = pcm::header(&format).to_vec();
            s.extend_from_slice(body);
            let (root, ob) = outboard(&s);
            let frames = body.len() as u64 / format.frame_size();
            if served {
                let mut samples = Vec::new();
                pcm::unpack(body, format.bits, &mut samples);
                let f = self.dir.path().join(format!("{}.flac", blake3::Hash::from(root).to_hex()));
                fs::write(&f, encode_stream(format, &samples).unwrap()).unwrap();
                self.locator.insert(PcmId(root), TrackLocation { file: FileRef::Path(f), start: 0, frames, format });
                self.outboards.put_outboard(&ContentId(root), s.len() as u64, &ob).unwrap();
            }
            Track {
                n,
                pcm_id: PcmId(root),
                rate: format.rate,
                bits: format.bits,
                channels: format.channels,
                frames,
                title: Some(format!("Track {n}")),
                artist: None,
                path: path.map(Into::into),
                orig: None,
                crc32: None,
                crc32_skip_zero: None,
                ar1: None,
                ar2: None,
            }
        }

        fn file(&self, path: &str, role: FileRole, data: &[u8]) -> ReleaseFile {
            let blob = self.blobs.put(data).unwrap();
            ReleaseFile { path: Some(path.into()), role, disc: None, blob, size: data.len() as u64 }
        }

        fn rebuild(
            &self,
            release: &Release,
            tags: Option<&TagsSnapshot>,
            out: &Path,
            opts: &Options,
        ) -> Result<Rebuilt> {
            let src =
                PieceAudioSource { pieces: &self.pieces, decoder: &FlacPieceDecoder, outboards: Some(&self.outboards) };
            rebuild(&self.analyzer, release, tags, &src, &self.blobs, out, opts)
        }

        fn pcm_ids(&self, file: &FileRef, frames: &[u64]) -> Vec<PcmId> {
            let mut at = 0;
            let slices: Vec<TrackSlice> = frames
                .iter()
                .map(|&f| {
                    at += f;
                    TrackSlice { start: at - f, end: Some(at), cd: false, ar_position: None }
                })
                .collect();
            let got = self.analyzer.analyze(file, &slices).unwrap();
            assert_eq!(got.frames, at);
            assert_eq!(got.checksum, EmbeddedChecksum::Match);
            got.tracks.iter().map(|t| t.pcm_id).collect()
        }
    }

    fn noise(frames: usize, format: PcmFormat, seed: u32) -> Vec<u8> {
        let mut b = Vec::new();
        pcm::pack(
            &lcg_samples(seed, frames * usize::from(format.channels), u32::from(format.bits)),
            format.bits,
            &mut b,
        );
        b
    }

    fn cd_disc(n: u32, tracks: Vec<Track>, layout: DiscLayout) -> Disc {
        let mut at = 0;
        let mut toc = Vec::new();
        for t in &tracks {
            if t.n > 0 {
                toc.push(TocEntry { n: t.n as u8, lba: (at / 588) as u32, audio: true });
            }
            at += t.frames;
        }
        let cd = CdDisc {
            toc,
            leadout: (at / 588) as u32,
            layout,
            software: None,
            drive: None,
            read_offset: None,
            gap_mode: None,
        };
        Disc { n, cd: Some(cd), tracks }
    }

    fn release(discs: Vec<Disc>, files: Vec<ReleaseFile>, container: Option<Container>) -> Release {
        Release {
            kind: ReleaseKind::Cd,
            folder: "Artist - Album".into(),
            container,
            title: "Album".into(),
            artist: "Artist".into(),
            title_latin: None,
            artist_latin: None,
            catalog: Some("CAT-1".into()),
            event: None,
            label: None,
            date: Some("2026".into()),
            ids: None,
            claimed_ripper: None,
            comment: None,
            digital: None,
            discs,
            files,
            supersedes: None,
        }
    }

    /// A CUESHEET block for one CD track of `frames` frames.
    fn cuesheet(frames: u64) -> Vec<u8> {
        let mut c = vec![0u8; 128];
        c.extend_from_slice(&88200u64.to_be_bytes());
        c.push(0x80);
        c.extend_from_slice(&[0; 258]);
        c.push(2);
        for (offset, number, indices) in [(0u64, 1u8, 1u8), (frames, 170, 0)] {
            c.extend_from_slice(&offset.to_be_bytes());
            c.push(number);
            c.extend_from_slice(&[0; 12]);
            c.push(0);
            c.extend_from_slice(&[0; 13]);
            c.push(indices);
            if indices == 1 {
                c.extend_from_slice(&0u64.to_be_bytes());
                c.push(1);
                c.extend_from_slice(&[0; 3]);
            }
        }
        c
    }

    fn tags_of(t: &Track, picture: Option<&Picture>, cue: bool) -> TagsFile {
        TagsFile {
            path: t.path.clone(),
            disc: None,
            n: None,
            vendor: b"reference libFLAC 1.3.2 20170101".to_vec(),
            comments: vec![
                format!("TITLE=Track {}", t.n).into_bytes(),
                b"ARTIST=Someone".to_vec(),
                format!("TRACKNUMBER={}", t.n).into_bytes(),
                b"ALBUM=Album".to_vec(),
                b"COMMENT=\xff\xfe raw".to_vec(),
                b"NOEQUALS".to_vec(),
                b"GENRE=Electronic".to_vec(),
            ],
            pictures: picture.into_iter().cloned().collect(),
            cuesheet: cue.then(|| cuesheet(t.frames)),
        }
    }

    fn read_zip(path: &Path) -> Vec<(String, bool, Vec<u8>)> {
        let mut z = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        (0..z.len())
            .map(|i| {
                let mut f = z.by_index(i).unwrap();
                let mut data = Vec::new();
                f.read_to_end(&mut data).unwrap();
                (f.name().unwrap().to_string(), f.compression() == zip::CompressionMethod::Deflated, data)
            })
            .collect()
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    /// The 3-track disc of `cd.json`, rebuilt as folder, ZIP with and without a top folder, and image.
    #[test]
    fn cd_vector_disc() {
        let v = load("cd.json");
        let disc = &array(&v["discs"])[0];
        let node = Node::new();
        let tracks: Vec<Track> = array(&disc["tracks"])
            .iter()
            .map(|t| {
                let n = uint(&t["n"]) as u32;
                let body = crate::cd::tests::vector_body(t);
                let tr = node.track(n, CD, &body, Some(&format!("{n:02} - Track {n}.flac")), true);
                assert_eq!(tr.pcm_id.0, hash(&t["pcm_id"]));
                tr
            })
            .collect();
        let pic_data: Vec<u8> = (0..3000u32).map(|i| (i * 31 % 251) as u8).collect();
        let picture = Picture {
            picture_type: 3,
            mime: "image/jpeg".into(),
            desc: b"\xe3\x81\x82".to_vec(),
            width: 0,
            height: 0,
            depth: 0,
            colors: 0,
            blob: node.blobs.put(&pic_data).unwrap(),
        };
        let snapshot = TagsSnapshot {
            v: 1,
            files: tracks.iter().map(|t| tags_of(t, (t.n == 1).then_some(&picture), t.n == 1)).collect(),
        };
        let tags_blob = node.blobs.put(b"tags").unwrap();
        let files = vec![
            node.file("Album.log", FileRole::Log, b"Exact Audio Copy V1.0 beta 3\r\n\r\nlog\r\n"),
            node.file("Album.cue", FileRole::Cue, b"FILE \"01 - Track 1.flac\" WAVE\r\n"),
            node.file("Album.m3u", FileRole::Playlist, b"01 - Track 1.flac\r\n"),
            node.file("Scans/Front.jpg", FileRole::Cover, &pic_data),
            node.file("Scans/Back.jpg", FileRole::Scan, &pic_data[..1000]),
            ReleaseFile { path: None, role: FileRole::Tags, disc: None, blob: tags_blob, size: 4 },
        ];
        let blob_bytes: HashMap<String, Vec<u8>> =
            files.iter().filter_map(|f| Some((f.path.clone()?, node.blobs.get(&f.blob).unwrap().unwrap()))).collect();
        let frames: Vec<u64> = tracks.iter().map(|t| t.frames).collect();
        let mut rel = release(vec![cd_disc(1, tracks.clone(), DiscLayout::Tracks)], files, None);
        let out = tempfile::tempdir().unwrap();
        let mut all: Vec<String> = blob_bytes.keys().cloned().collect();
        all.extend(tracks.iter().map(|t| t.path.clone().unwrap()));
        all.sort();

        // A folder.
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("folder"), &Options::default()).unwrap();
        assert_eq!(r.path, out.path().join("folder/Artist - Album"));
        assert_eq!((&r.written, &r.missing, &r.notes), (&all, &vec![], &vec![]));
        assert_eq!(entries(&out.path().join("folder")), ["Artist - Album"]);
        for (p, b) in &blob_bytes {
            assert_eq!(&fs::read(r.path.join(p)).unwrap(), b, "{p}");
        }
        for (t, s) in tracks.iter().zip(&snapshot.files) {
            let f = FileRef::Path(r.path.join(t.path.as_ref().unwrap()));
            assert_eq!(node.pcm_ids(&f, &[t.frames]), [t.pcm_id]);
            let got = read_tags(&node.analyzer, &f).unwrap();
            assert_eq!(got.file, TagsFile { path: None, ..s.clone() });
            assert_eq!(got.pictures, if t.n == 1 { vec![pic_data.clone()] } else { vec![] });
        }

        // A ZIP with a top folder, and one without.
        for root in [Some("Top"), None] {
            rel.container = Some(Container { zip: "Album.zip".into(), root: root.map(Into::into) });
            let dir = out.path().join(format!("zip-{}", root.is_some()));
            let r = node.rebuild(&rel, Some(&snapshot), &dir, &Options::default()).unwrap();
            assert_eq!(r.path, dir.join("Album.zip"));
            assert_eq!(entries(&dir), ["Album.zip"]);
            assert_eq!(r.written, all);
            let prefix = root.map(|r| format!("{r}/")).unwrap_or_default();
            let members = read_zip(&r.path);
            let mut names: Vec<String> = all.iter().map(|p| format!("{prefix}{p}")).collect();
            names.push(format!("{prefix}Scans/"));
            if root.is_some() {
                names.push(prefix.clone());
            }
            names.sort();
            assert_eq!(members.iter().map(|m| m.0.clone()).collect::<Vec<_>>(), names);
            for (name, deflated, data) in &members {
                let Some(p) = name.strip_prefix(&prefix).filter(|p| !p.is_empty() && !p.ends_with('/')) else {
                    continue;
                };
                assert_eq!(*deflated, [".log", ".cue", ".m3u"].iter().any(|e| p.ends_with(e)), "{name}");
                if let Some(b) = blob_bytes.get(p) {
                    assert_eq!(data, b, "{name}");
                } else {
                    let t = tracks.iter().find(|t| t.path.as_deref() == Some(p)).unwrap();
                    let f = FileRef::ZipMember { zip: r.path.clone(), raw_name: name.as_bytes().to_vec() };
                    assert_eq!(node.pcm_ids(&f, &[t.frames]), [t.pcm_id]);
                }
            }
        }

        // The image layout.
        rel.container = None;
        let opts = Options { layout: Layout::Image, ..Options::default() };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("image"), &opts).unwrap();
        let mut expect: Vec<String> = blob_bytes.keys().cloned().collect();
        expect.extend(["Artist - Album.flac".to_string(), "Artist - Album.cue".to_string()]);
        expect.sort();
        assert_eq!(r.written, expect);
        let image = FileRef::Path(r.path.join("Artist - Album.flac"));
        let whole = TrackSlice { start: 0, end: None, cd: true, ar_position: None };
        let facts = node.analyzer.analyze(&image, &[whole]).unwrap();
        assert_eq!(u64::from(facts.tracks[0].cd.unwrap().crc32), uint(&disc["image_crc32"]));
        assert_eq!(facts.tracks[0].cd.unwrap().crc32, 778_621_727);
        assert_eq!(node.pcm_ids(&image, &frames), tracks.iter().map(|t| t.pcm_id).collect::<Vec<_>>());
        let cue = fs::read_to_string(r.path.join("Artist - Album.cue")).unwrap();
        assert_eq!(
            cue,
            "PERFORMER \"Artist\"\r\nTITLE \"Album\"\r\nFILE \"Artist - Album.flac\" WAVE\r\n\
             \x20 TRACK 01 AUDIO\r\n    TITLE \"Track 1\"\r\n    INDEX 01 00:00:00\r\n\
             \x20 TRACK 02 AUDIO\r\n    TITLE \"Track 2\"\r\n    INDEX 01 00:00:13\r\n\
             \x20 TRACK 03 AUDIO\r\n    TITLE \"Track 3\"\r\n    INDEX 01 00:00:22\r\n"
        );
        let got = read_tags(&node.analyzer, &image).unwrap();
        let comments: Vec<&[u8]> = got.file.comments.iter().map(|c| &c[..]).collect();
        assert_eq!(
            comments,
            [&b"ARTIST=Artist"[..], b"ALBUM=Album", b"COMMENT=\xff\xfe raw", b"NOEQUALS", b"GENRE=Electronic"]
        );
        assert_eq!((got.file.pictures, got.file.cuesheet), (vec![picture], None));
        assert_eq!(r.notes.len(), 2, "{:?}", r.notes);
    }

    /// Track 0 (HTOA) in an image's cue, a generated name that avoids the record's, and a track off a CD sector.
    #[test]
    fn htoa_image() {
        let node = Node::new();
        let tracks = vec![
            node.track(0, CD, &noise(2 * 588, CD, 7), Some("00 - HTOA.flac"), true),
            node.track(1, CD, &noise(5 * 588 + 100, CD, 8), Some("01 - One.flac"), true),
            node.track(2, CD, &noise(3 * 588, CD, 9), Some("02 - Two.flac"), true),
        ];
        let files = vec![node.file("Artist - Album.cue", FileRole::Cue, b"the rip's cue")];
        let rel = release(vec![cd_disc(1, tracks.clone(), DiscLayout::Tracks)], files, None);
        let out = tempfile::tempdir().unwrap();
        let r = node.rebuild(&rel, None, &out.path().join("tracks"), &Options::default()).unwrap();
        assert_eq!(r.written, ["00 - HTOA.flac", "01 - One.flac", "02 - Two.flac", "Artist - Album.cue"]);
        assert_eq!(r.notes.len(), 3, "{:?}", r.notes);
        let opts = Options { layout: Layout::Image, threads: 1, ..Options::default() };
        let r = node.rebuild(&rel, None, &out.path().join("image"), &opts).unwrap();
        assert_eq!(r.written, ["Artist - Album (image 1).cue", "Artist - Album (image 1).flac", "Artist - Album.cue"]);
        let cue = fs::read_to_string(r.path.join("Artist - Album (image 1).cue")).unwrap();
        assert!(cue.contains("FILE \"Artist - Album (image 1).flac\" WAVE\r\n"), "{cue}");
        assert!(
            cue.contains(
                "  TRACK 01 AUDIO\r\n    TITLE \"Track 1\"\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:00:02\r\n"
            ),
            "{cue}"
        );
        assert!(cue.contains("  TRACK 02 AUDIO\r\n    TITLE \"Track 2\"\r\n    INDEX 01 00:00:07\r\n"), "{cue}");
        assert!(!cue.contains("TRACK 00"));
        assert!(r.notes.iter().any(|n| n.contains("track 2 does not start on a CD sector")), "{:?}", r.notes);
        let image = FileRef::Path(r.path.join("Artist - Album (image 1).flac"));
        let frames: Vec<u64> = tracks.iter().map(|t| t.frames).collect();
        assert_eq!(node.pcm_ids(&image, &frames), tracks.iter().map(|t| t.pcm_id).collect::<Vec<_>>());
        let got = read_tags(&node.analyzer, &image).unwrap().file.comments;
        assert_eq!(
            got,
            [&b"ARTIST=Artist"[..], b"ALBUM=Album", b"ALBUMARTIST=Artist", b"DATE=2026", b"CATALOGNUMBER=CAT-1"]
        );
    }

    /// Missing audio, blobs and pictures; corrections; names made for tracks without paths or not in FLAC.
    #[test]
    fn missing_corrections_and_names() {
        let node = Node::new();
        let hi = PcmFormat { rate: 48000, bits: 24, channels: 2 };
        let mono = PcmFormat { rate: 44100, bits: 16, channels: 1 };
        let mut t1 = node.track(1, hi, &noise(20000, hi, 1), None, true);
        t1.title = Some("A/B: c?".into());
        let t2 = node.track(2, CD, &noise(9000, CD, 2), Some("02 - two.wav"), true);
        let t3 = node.track(3, mono, &noise(5000, mono, 3), Some("03 - three.flac"), false);
        let lost = Picture {
            picture_type: 3,
            mime: "image/png".into(),
            desc: Vec::new(),
            width: 1,
            height: 1,
            depth: 24,
            colors: 0,
            blob: BlobHash([7; 32]),
        };
        let snapshot = TagsSnapshot { v: 1, files: vec![tags_of(&t2, Some(&lost), false)] };
        let cover = ReleaseFile {
            path: Some("cover.jpg".into()),
            role: FileRole::Cover,
            disc: None,
            blob: BlobHash([9; 32]),
            size: 10,
        };
        let mut rel =
            release(vec![Disc { n: 1, cd: None, tracks: vec![t1.clone(), t2.clone(), t3] }], vec![cover], None);
        rel.kind = ReleaseKind::Digital;
        rel.folder = String::new();
        let corrections = Corrections {
            album: BTreeMap::from([("album".into(), "Fixed".into()), ("GENRE".into(), String::new())]),
            tracks: HashMap::from([(t2.pcm_id, BTreeMap::from([("Title".into(), "New".into())]))]),
        };
        let opts = Options { corrections: Some(corrections), ..Options::default() };
        let out = tempfile::tempdir().unwrap();
        let r = node.rebuild(&rel, Some(&snapshot), out.path(), &opts).unwrap();
        assert_eq!(r.path, out.path().join("Artist - Album [CAT-1]"));
        assert_eq!(r.written, ["01. A／B： c？.flac", "02 - two.flac"]);
        let missing = |path: &str, what: &str| Missing { path: path.into(), what: what.into() };
        assert_eq!(
            r.missing,
            [
                missing("02 - two.flac", "picture 0"),
                missing("03 - three.flac", "audio of track 3"),
                missing("cover.jpg", "cover")
            ]
        );
        assert!(r.notes.contains(&"02 - two.wav is written as FLAC, as 02 - two.flac".to_string()), "{:?}", r.notes);
        let f1 = FileRef::Path(r.path.join("01. A／B： c？.flac"));
        assert_eq!(node.pcm_ids(&f1, &[t1.frames]), [t1.pcm_id]);
        let got = read_tags(&node.analyzer, &f1).unwrap().file;
        let text: Vec<String> = got.comments.iter().map(|c| String::from_utf8(c.clone()).unwrap()).collect();
        assert_eq!(
            text,
            [
                "TITLE=A/B: c?",
                "ARTIST=Artist",
                "TRACKNUMBER=1",
                "ALBUM=Fixed",
                "ALBUMARTIST=Artist",
                "DATE=2026",
                "CATALOGNUMBER=CAT-1"
            ]
        );
        let f2 = FileRef::Path(r.path.join("02 - two.flac"));
        let got = read_tags(&node.analyzer, &f2).unwrap().file;
        let comments: Vec<&[u8]> = got.comments.iter().map(|c| &c[..]).collect();
        assert_eq!(
            comments,
            [
                &b"TITLE=New"[..],
                b"ARTIST=Someone",
                b"TRACKNUMBER=2",
                b"ALBUM=Fixed",
                b"COMMENT=\xff\xfe raw",
                b"NOEQUALS"
            ]
        );
        assert!(got.pictures.is_empty());
    }

    /// Refused records and destinations, a replaced destination, and bad audio: nothing is left behind.
    #[test]
    fn refusals() {
        let node = Node::new();
        let t = node.track(1, CD, &noise(10000, CD, 4), Some("01.flac"), true);
        let rel = release(vec![cd_disc(1, vec![t.clone()], DiscLayout::Tracks)], Vec::new(), None);
        let out = tempfile::tempdir().unwrap();
        let invalid = |r: Result<Rebuilt>| matches!(r, Err(Error::Invalid(_)));

        // An existing destination, refused, then replaced.
        fs::create_dir(out.path().join("Artist - Album")).unwrap();
        fs::write(out.path().join("Artist - Album/old"), b"x").unwrap();
        assert!(invalid(node.rebuild(&rel, None, out.path(), &Options::default())));
        let r = node.rebuild(&rel, None, out.path(), &Options { replace: true, ..Options::default() }).unwrap();
        assert_eq!(entries(&r.path), ["01.flac"]);
        assert_eq!(entries(out.path()), ["Artist - Album"]);

        // Paths the rules refuse.
        for (a, b) in [("../01.flac", "x"), ("a.flac", "A.FLAC"), ("a.flac", "a.flac/b"), ("a:b.flac", "x")] {
            let mut bad = rel.clone();
            bad.files = vec![node.file(b, FileRole::Other, b"y")];
            bad.discs[0].tracks[0].path = Some(a.into());
            assert!(invalid(node.rebuild(&bad, None, &out.path().join("bad"), &Options::default())), "{a} {b}");
        }
        assert!(!out.path().join("bad").exists() || entries(&out.path().join("bad")).is_empty());

        // A piece that decodes to other samples, with and without the outboard.
        let lib = PieceAudioSource { pieces: &node.pieces, decoder: &FlacPieceDecoder, outboards: None };
        let mut s = Vec::new();
        lib.open(&track_shape(&t)).unwrap().unwrap().read_to_end(&mut s).unwrap();
        assert_eq!(pcm::pcm_id(&s), t.pcm_id);
        let mut samples = Vec::new();
        pcm::unpack(&s[16..], 16, &mut samples);
        samples[777] ^= 1;
        let bad = MemPieceSource::new();
        let piece = PieceAudio { first_frame: 0, flac: encode_stream(CD, &samples).unwrap() };
        bad.insert(t.pcm_id, TrackHolding::Complete, HashMap::from([(0, piece)]));
        for outboards in [Some(&node.outboards as &dyn OutboardStore), None] {
            let src = PieceAudioSource { pieces: &bad, decoder: &FlacPieceDecoder, outboards };
            let dir = out.path().join("bad audio");
            let r = rebuild(&node.analyzer, &rel, None, &src, &node.blobs, &dir, &Options::default());
            assert!(matches!(r, Err(Error::Verify(_))), "{r:?}");
            assert!(entries(&dir).is_empty());
        }

        // A source missing a piece: the audio is missing, the rest written.
        let partial = MemPieceSource::new();
        partial.insert(t.pcm_id, TrackHolding::Partial(PieceBitmap::new(1)), HashMap::new());
        let src = PieceAudioSource { pieces: &partial, decoder: &FlacPieceDecoder, outboards: None };
        let r =
            rebuild(&node.analyzer, &rel, None, &src, &node.blobs, &out.path().join("partial"), &Options::default())
                .unwrap();
        assert!(r.written.is_empty());
        assert_eq!(r.missing, [Missing { path: "01.flac".into(), what: "audio of track 1".into() }]);
    }
}
