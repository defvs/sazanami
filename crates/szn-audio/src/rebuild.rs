//! The rebuild writer (SPEC §10, Rebuilding the release): a release record, its tags snapshot, the audio of its
//! tracks and its blobs become the release's folder or ZIP again, with the record's paths and the files' bytes.
//!
//! - A record with `container` gives `<container.zip>`, with the top folder `container.root` when it has one, and a
//!   folder entry for every folder; any other gives the folder `<folder>/`. Nothing appears at the destination until
//!   every file has been written and checked: the work is done in a private staging folder made fresh in the output
//!   folder (a random name, mode 0700 on Unix; files created new, never through a link), then renamed into place.
//!   Files are never placed through a link below the output folder.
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
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use szn_model::paths::{check_collisions, check_component, check_path, collision_key, map_name, release_paths};
use szn_model::{
    AudioAnalyzer, BlobHash, BlobStore, Container, ContentId, DiscLayout, EmbeddedChecksum, Error, FileRef, FileRole,
    OutboardStore, PcmFormat, PcmId, Picture, PieceDecoder, PieceSource, Release, ReleaseFile, Result, TagsFile,
    TagsSnapshot, Track, TrackHolding, TrackShape, TrackSlice,
};
use szn_sys::vfs;

use crate::naming::{self, Template};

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

/// Which extras (the release's files other than its audio: log, cue, playlist, cover, scans, booklet, other) are
/// written with the tracks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Extras {
    /// All of them when the tracks land in a folder of their own (the original layout, or a template whose album
    /// folder is named from `%album%` or `%catalog%`), none otherwise.
    #[default]
    Auto,
    /// Those of these roles.
    Roles(Vec<FileRole>),
}

/// The roles of the extras.
pub const EXTRA_ROLES: [FileRole; 7] = [
    FileRole::Log,
    FileRole::Cue,
    FileRole::Playlist,
    FileRole::Cover,
    FileRole::Scan,
    FileRole::Booklet,
    FileRole::Other,
];

impl Extras {
    /// Parses `auto` (or nothing), `none`, `all`, or kinds separated by commas: `log`, `cue`, `playlist`, `cover`,
    /// `scan` (or `scans`), `booklet`, `other`.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => return Ok(Self::Auto),
            "none" => return Ok(Self::Roles(Vec::new())),
            "all" => return Ok(Self::Roles(EXTRA_ROLES.to_vec())),
            _ => {}
        }
        let mut roles = Vec::new();
        for kind in text.split(',') {
            let kind = kind.trim().to_ascii_lowercase();
            let kind = if kind == "scans" { "scan" } else { kind.as_str() };
            let role = EXTRA_ROLES.iter().copied().find(|r| r.name() == kind).ok_or_else(|| {
                format!(
                    "no extras of the kind {kind:?}: the kinds are log, cue, playlist, cover, scan, booklet and other \
                     (or all, none, auto)"
                )
            })?;
            if !roles.contains(&role) {
                roles.push(role);
            }
        }
        Ok(Self::Roles(roles))
    }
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
    /// Overwrite files that exist with other bytes; otherwise such a file is an error. A file that exists with the
    /// same bytes is left as it is.
    pub replace: bool,
    /// Write one ZIP: the one the release came in (`container`), or `<folder>.zip` with the top folder `<folder>`.
    /// It is written whole: the options below must keep their defaults.
    pub zip: bool,
    /// The name template; `None`: the original folder and file names.
    pub name: Option<Template>,
    /// Only these tracks (disc number, track number); empty: every track.
    pub tracks: Vec<(u32, u32)>,
    /// Which extras.
    pub extras: Extras,
    /// `--skip` patterns (see [`naming::skip_matches`]), matched on the extras' release paths.
    pub skip: Vec<String>,
    /// Embed the release's cover file as a front cover in each audio file that has none.
    pub embed_cover: bool,
    /// The name of the staging folder to make in the output folder (one component, which must not exist); `None`:
    /// a random one. The caller picks it to remove the folder left by a run that did not end (the process died).
    pub staging: Option<String>,
    /// Set to cancel the rebuild: it stops at its next step (a chunk of audio or of a blob, a file checked, the
    /// placing), with an [`io::ErrorKind::Interrupted`] error, having placed nothing.
    pub cancel: Option<Arc<AtomicBool>>,
}

/// Picture bytes embedded in one audio file, the cover included (SPEC §10): pictures beyond are left out and listed
/// as missing.
pub const PICTURE_BYTES_PER_FILE: u64 = 32 << 20;

/// Picture bytes the writer threads read at once (for the audio files whose headers they are writing): a file waits
/// until its pictures fit.
pub const PICTURE_BYTES_AT_ONCE: u64 = 64 << 20;

/// The largest picture data a FLAC PICTURE block holds with `mime` and `desc` (a block is under 16 MiB).
fn picture_max(mime: usize, desc: usize) -> u64 {
    ((1u64 << 24) - 1).saturating_sub(32 + mime as u64 + desc as u64)
}

/// The error of a cancelled rebuild.
fn cancelled() -> Error {
    Error::Io(io::Error::new(io::ErrorKind::Interrupted, "the rebuild was cancelled"))
}

/// Whether the rebuild was cancelled: checked at each step.
#[derive(Clone, Copy)]
struct Stop<'a>(Option<&'a AtomicBool>);

impl Stop<'_> {
    fn check(self) -> Result<()> {
        if self.0.is_some_and(|c| c.load(Ordering::Relaxed)) { Err(cancelled()) } else { Ok(()) }
    }
}

/// The picture bytes the writer threads may read at once ([`PICTURE_BYTES_AT_ONCE`]).
struct Budget {
    left: Mutex<u64>,
    freed: Condvar,
}

impl Budget {
    /// Takes `n` bytes (at most the whole budget), waiting until they are free; given back when the result drops.
    fn take(&self, n: u64) -> Taken<'_> {
        let n = n.min(PICTURE_BYTES_AT_ONCE);
        let mut left = self.left.lock().unwrap_or_else(|e| e.into_inner());
        while *left < n {
            left = self.freed.wait(left).unwrap_or_else(|e| e.into_inner());
        }
        *left -= n;
        Taken(self, n)
    }
}

struct Taken<'a>(&'a Budget, u64);

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        *self.0.left.lock().unwrap_or_else(|e| e.into_inner()) += self.1;
        self.0.freed.notify_all();
    }
}

/// Something the rebuild could not write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// The path concerned, as in [`Rebuilt::written`] (for a picture, the audio file's).
    pub path: String,
    /// What is missing: `audio of track N`, `picture N`, `picture N (too large)`, `cover to embed`, `cover to embed
    /// (too large)`, or the file's role.
    pub what: String,
}

/// What a rebuild wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rebuilt {
    /// The ZIP written, or the album folder (the output folder itself when the files have no folder in common).
    pub path: PathBuf,
    /// The files written, below the output folder (for a ZIP: its members, below its top folder), sorted.
    pub written: Vec<String>,
    /// Files that were there with the same bytes and were left as they were, sorted.
    pub unchanged: Vec<String>,
    /// What is missing.
    pub missing: Vec<Missing>,
    /// What the user should know: files written under another name, generated cues and tags.
    pub notes: Vec<String>,
}

/// What a rebuild will write, worked out before anything is fetched or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    /// The album folder below the output folder (empty: the output folder itself), or the ZIP's name.
    pub folder: String,
    /// Whether the album folder is the album's own (where the extras go by default).
    pub own_folder: bool,
    /// The files, in the record's order.
    pub files: Vec<PlannedFile>,
}

/// One file of a [`Planned`] rebuild.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedFile {
    /// Its path, as in [`Rebuilt::written`].
    pub path: String,
    /// The tracks whose audio it holds.
    pub tracks: Vec<PcmId>,
    /// The blob it is a copy of, with its size.
    pub blob: Option<(BlobHash, u64)>,
    /// The pictures embedded in it, the cover to embed included.
    pub pictures: Vec<BlobHash>,
}

/// One audio file to write.
struct AudioFile<'r> {
    format: PcmFormat,
    tracks: Vec<&'r Track>,
    tags: TagsFile,
    /// Embed the cover (the file has no front cover).
    embed: bool,
}

/// One file to write.
enum Content<'r> {
    Audio(AudioFile<'r>),
    Blob(BlobHash, u64, FileRole),
    /// A generated cue.
    Cue(Vec<u8>),
}

/// Where a template puts a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A track file (disc, track number): where the template puts the track.
    Track(u32, u32),
    /// In the album folder at its release path.
    Release,
    /// In the album folder, by its file name (an image made by `--layout image`, and its cue).
    Flat,
}

struct Item<'r> {
    path: String,
    content: Content<'r>,
    place: Place,
}

/// What writing one item gave.
enum Outcome {
    Written(Vec<Missing>),
    Missing(Vec<Missing>),
}

/// The cover to embed: its PICTURE fields and bytes.
struct Cover {
    picture: Picture,
    data: Vec<u8>,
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

/// `<prefix><name><suffix>` as one path component, `name` mapped by the rules of SPEC §10 (its first `.` made full
/// width when it starts the component, see [`unhide`]) and shortened so that the whole fits in 255 bytes.
pub(crate) fn component(prefix: &str, name: &str, suffix: &str) -> String {
    let mut name = map_name(name);
    if prefix.is_empty() {
        name = unhide(&name);
    }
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

/// A mapped name with a leading `.` made full width (`．`, "...And Justice for All" to "．..And Justice for All"):
/// a name the download makes is never hidden, as the library skips hidden names (SPEC §10).
pub(crate) fn unhide(name: &str) -> String {
    match name.strip_prefix('.') {
        // Mapped again: `．` takes three bytes.
        Some(rest) => map_name(&format!("\u{ff0e}{rest}")),
        None => name.to_string(),
    }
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

/// The release as `opts.zip` writes it: with a container for a ZIP (`<folder>.zip` with the top folder `<folder>`
/// when it had none; a folder name too long for `.zip` is shortened in the ZIP's name), without one for files (in
/// the folder `<folder>`, else the ZIP's top folder, else its name).
fn as_written(r: &Release, zip: bool) -> Release {
    let mut r = r.clone();
    if zip {
        if r.container.is_none() {
            let name = if r.folder.is_empty() { fallback_folder(&r) } else { r.folder.clone() };
            r.container = Some(Container { zip: component("", &name, ".zip"), root: Some(name) });
        }
    } else if let Some(c) = r.container.take()
        && r.folder.is_empty()
    {
        r.folder = c.root.unwrap_or_else(|| c.zip.strip_suffix(".zip").unwrap_or(&c.zip).to_string());
    }
    r
}

/// What [`plan`] gives.
struct Plan<'r> {
    /// The files, at their paths below the output folder (for a ZIP: below its top folder).
    items: Vec<Item<'r>>,
    /// The album folder below the output folder, or the ZIP's name.
    folder: String,
    own: bool,
    /// For a ZIP: its top folder with a `/`, or nothing.
    prefix: String,
    /// The cover to embed.
    cover: Option<&'r ReleaseFile>,
}

fn join(dir: &str, path: &str) -> String {
    if dir.is_empty() { path.to_string() } else { format!("{dir}/{path}") }
}

/// The files to write, in the record's order.
fn plan<'r>(
    release: &'r Release,
    tags: Option<&TagsSnapshot>,
    opts: &Options,
    notes: &mut Vec<String>,
) -> Result<Plan<'r>> {
    let chosen = opts.name.is_some()
        || !opts.tracks.is_empty()
        || opts.extras != Extras::Auto
        || !opts.skip.is_empty()
        || opts.embed_cover;
    if opts.zip && chosen {
        return Err(invalid(
            "a ZIP is written whole, as published: it takes no name template, choice of tracks or extras, or cover \
             to embed",
        ));
    }
    for &(d, n) in &opts.tracks {
        if !release.discs.iter().any(|x| x.n == d && x.tracks.iter().any(|t| t.n == n)) {
            return Err(invalid(format!("the record has no track {n} on disc {d}")));
        }
    }
    if !opts.tracks.is_empty() && opts.layout == Layout::Image {
        return Err(invalid("--layout image writes whole discs, not a choice of tracks"));
    }
    let picked = |d: u32, n: u32| opts.tracks.is_empty() || opts.tracks.contains(&(d, n));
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
    let correct = |tags: &mut TagsFile, track: Option<&Track>| {
        if let Some(c) = &opts.corrections {
            if let Some(f) = track.and_then(|t| c.tracks.get(&t.pcm_id)) {
                apply_fields(&mut tags.comments, f);
            }
            apply_fields(&mut tags.comments, &c.album);
        }
    };
    let cover = if opts.embed_cover { release.files.iter().find(|f| f.role == FileRole::Cover) } else { None };
    if opts.embed_cover && cover.is_none() {
        notes.push("the release has no cover file to embed".into());
    }
    let embed = |t: &TagsFile| cover.is_some() && !t.pictures.iter().any(|p| p.picture_type == 3);
    let template = opts.name.as_ref();
    // Every track of the release as the template places it (the album folder is theirs in common).
    let mut renders: HashMap<(u32, u32), naming::Rendered> = HashMap::new();
    let mut render = |disc: u32, t: &Track, comments: &[Vec<u8>], image: bool| {
        if let Some(tpl) = template {
            renders.insert((disc, t.n), tpl.render(&naming::track_values(release, disc, t, comments, image)));
        }
    };
    // Collision keys of every path the record names, for the names made here.
    let mut taken: HashSet<String> = release_paths(release).into_iter().map(collision_key).collect();
    let multi = release.discs.len() > 1;
    let mut out = Vec::new();
    // Images written under a name of their own: (the record's path, the path written).
    let mut images: Vec<(String, String)> = Vec::new();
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
                Some(p) => flac_path(p),
                None => format!("{disc_dir}{}", image_name(&taken, &disc_dir).0),
            };
            let snap = snapshot(path, disc.n, None);
            let from_snapshot = snap.is_some();
            let mut tags = snap.unwrap_or_else(|| record_tags(release, disc.n, None));
            correct(&mut tags, None);
            for t in &tracks {
                render(disc.n, t, &tags.comments, true);
            }
            if opts.tracks.is_empty() {
                if let Some(p) = path
                    && written != p
                {
                    images.push((p.to_string(), written.clone()));
                }
                if !from_snapshot {
                    notes.push(format!("{written}: no tags in the snapshot; tags made from the record"));
                }
                let embed = embed(&tags);
                let content = Content::Audio(AudioFile { format, tracks, tags, embed });
                out.push(Item { path: written, content, place: Place::Release });
                continue;
            }
            // Tracks chosen from an image: each as a file of its own, with the image's tags and its own title and
            // number.
            let dir = split_dir(&written).0.to_string();
            for t in tracks.into_iter().filter(|t| picked(disc.n, t.n)) {
                let mut own = tags.clone();
                own.comments.retain(|c| !TRACK_ONLY.iter().any(|k| comment_key(c) == k.as_bytes()));
                own.cuesheet = None;
                let mut fields = BTreeMap::from([("TRACKNUMBER".to_string(), t.n.to_string())]);
                if let Some(title) = &t.title {
                    fields.insert("TITLE".into(), title.clone());
                }
                apply_fields(&mut own.comments, &fields);
                if let Some(f) = opts.corrections.as_ref().and_then(|c| c.tracks.get(&t.pcm_id)) {
                    apply_fields(&mut own.comments, f);
                }
                let title = t.title.clone().unwrap_or_else(|| format!("Track {:02}", t.n));
                let p = format!("{dir}{}", component(&format!("{:02}. ", t.n), &title, ".flac"));
                notes.push(format!(
                    "track {} of the image {} written as a file of its own",
                    t.n,
                    path.unwrap_or(&written)
                ));
                let embed = embed(&own);
                let content = Content::Audio(AudioFile { format, tracks: vec![t], tags: own, embed });
                out.push(Item { path: p, content, place: Place::Track(disc.n, t.n) });
            }
        } else if layout == Some(DiscLayout::Tracks) && opts.layout == Layout::Image {
            let tracks: Vec<&Track> = disc.tracks.iter().collect();
            check_format(&tracks)?;
            for t in &tracks {
                let mut tags = snapshot(t.path.as_deref(), disc.n, Some(t.n))
                    .unwrap_or_else(|| record_tags(release, disc.n, Some(t)));
                correct(&mut tags, Some(t));
                render(disc.n, t, &tags.comments, false);
            }
            let dir = first.path.as_deref().map_or(disc_dir.clone(), |p| split_dir(p).0.to_string());
            let (name, cue_name) = image_name(&taken, &dir);
            let (image, cue) = (format!("{dir}{name}"), format!("{dir}{cue_name}"));
            taken.insert(collision_key(&image));
            taken.insert(collision_key(&cue));
            let numbered = tracks.iter().find(|t| t.n > 0).unwrap_or(&first);
            let mut tags = match snapshot(numbered.path.as_deref(), disc.n, Some(numbered.n)) {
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
            correct(&mut tags, None);
            notes.push(format!(
                "disc {} written as the image {image}, with the cue {cue} made from the tracks' lengths",
                disc.n
            ));
            let cue_bytes = image_cue(release, &name, &tracks, notes);
            let embed = embed(&tags);
            out.push(Item {
                path: image,
                content: Content::Audio(AudioFile { format, tracks, tags, embed }),
                place: Place::Flat,
            });
            out.push(Item { path: cue, content: Content::Cue(cue_bytes), place: Place::Flat });
        } else {
            for t in &disc.tracks {
                let written = match &t.path {
                    Some(p) => flac_path(p),
                    None => {
                        let title = t.title.clone().unwrap_or_else(|| format!("Track {:02}", t.n));
                        let p = format!("{disc_dir}{}", component(&format!("{:02}. ", t.n), &title, ".flac"));
                        taken.insert(collision_key(&p));
                        p
                    }
                };
                let snap = snapshot(t.path.as_deref(), disc.n, Some(t.n));
                let from_snapshot = snap.is_some();
                let mut tags = snap.unwrap_or_else(|| record_tags(release, disc.n, Some(t)));
                correct(&mut tags, Some(t));
                render(disc.n, t, &tags.comments, false);
                if !picked(disc.n, t.n) {
                    continue;
                }
                if let Some(p) = &t.path
                    && written != *p
                {
                    notes.push(format!("{p} is written as FLAC, as {written}"));
                }
                if !from_snapshot {
                    notes.push(format!("{written}: no tags in the snapshot; tags made from the record"));
                }
                let format = PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels };
                let embed = embed(&tags);
                let content = Content::Audio(AudioFile { format, tracks: vec![t], tags, embed });
                out.push(Item { path: written, content, place: Place::Track(disc.n, t.n) });
            }
        }
    }

    // The album folder: the original folder, or the deepest folder the template puts every track in.
    let (folder, own) = match template {
        _ if opts.zip => (release.container.as_ref().map(|c| unhide(&c.zip)).unwrap_or_default(), true),
        Some(_) => {
            let mut common: Option<Vec<(String, bool)>> = None;
            for r in renders.values() {
                common = Some(match common {
                    None => r.folders.clone(),
                    Some(c) => c
                        .into_iter()
                        .zip(&r.folders)
                        .take_while(|(a, b)| a.0 == b.0)
                        .map(|(a, b)| (a.0, a.1 && b.1))
                        .collect(),
                });
            }
            let common = common.unwrap_or_default();
            (common.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join("/"), common.iter().any(|c| c.1))
        }
        None => {
            let folder = if release.folder.is_empty() { fallback_folder(release) } else { release.folder.clone() };
            check_component(&folder).map_err(|e| invalid(format!("folder: {e}")))?;
            (unhide(&folder), true)
        }
    };
    for f in &release.files {
        if f.role.pathless() {
            continue;
        }
        let Some(p) = &f.path else { return Err(invalid(format!("a {} file without a path", f.role.name()))) };
        let wanted = match &opts.extras {
            Extras::Auto => own,
            Extras::Roles(roles) => roles.contains(&f.role),
        };
        if wanted && !opts.skip.iter().any(|s| naming::skip_matches(s, p)) {
            out.push(Item { path: p.clone(), content: Content::Blob(f.blob, f.size, f.role), place: Place::Release });
        }
    }
    // A cue is written as published: next to an image saved under a new name, it still names the old one.
    for (p, written) in images {
        let (dir, name) = split_dir(&p);
        let cue =
            out.iter().any(|i| matches!(i.content, Content::Blob(_, _, FileRole::Cue)) && split_dir(&i.path).0 == dir);
        notes.push(if cue {
            format!("{p} was saved as {written}; its cue still names {name}.")
        } else {
            format!("{p} was saved as {written}.")
        });
    }
    let prefix = match &release.container {
        Some(c) if opts.zip => {
            check_component(&c.zip).map_err(|e| invalid(format!("container.zip: {e}")))?;
            match &c.root {
                Some(r) => {
                    check_component(r).map_err(|e| invalid(format!("container.root: {e}")))?;
                    format!("{r}/")
                }
                None => String::new(),
            }
        }
        _ => String::new(),
    };
    if !opts.zip {
        for item in &mut out {
            item.path = match (template, item.place) {
                (Some(_), Place::Track(d, n)) => {
                    let r = &renders[&(d, n)];
                    let stem = if r.stem.is_empty() { format!("Track {n:02}") } else { r.stem.clone() };
                    let mut parts: Vec<&str> = r.folders.iter().map(|f| f.0.as_str()).collect();
                    parts.push(&stem);
                    format!("{}.flac", parts.join("/"))
                }
                (Some(_), Place::Flat) => join(&folder, split_dir(&item.path).1),
                _ => join(&folder, &item.path),
            };
        }
    }
    for item in &out {
        check_path(&item.path).map_err(|e| match template {
            Some(t) => invalid(format!("the name template {:?} gives {:?}: {e}", t.as_str(), item.path)),
            None => invalid(format!("{:?}: {e}", item.path)),
        })?;
    }
    if let Err(e) = check_collisions(out.iter().map(|i| i.path.as_str())) {
        let tracks = |p: &str| out.iter().any(|i| i.path == p && matches!(i.place, Place::Track(..)));
        return Err(match (&e, template) {
            (szn_model::paths::PathCollision::Equal(a, b), Some(t)) if tracks(a) && tracks(b) => invalid(format!(
                "the name template {:?} gives two tracks the same path, {a:?}; add %disc% or %tracknum% to it",
                t.as_str()
            )),
            _ => invalid(e.to_string()),
        });
    }
    Ok(Plan { items: out, folder, own, prefix, cover })
}

/// Works out what [`rebuild`] will write, before anything is fetched or written.
pub fn plan_files(release: &Release, tags: Option<&TagsSnapshot>, opts: &Options) -> Result<Planned> {
    let release = as_written(release, opts.zip);
    let p = plan(&release, tags, opts, &mut Vec::new())?;
    let files = p
        .items
        .iter()
        .map(|i| match &i.content {
            Content::Audio(a) => PlannedFile {
                path: i.path.clone(),
                tracks: a.tracks.iter().map(|t| t.pcm_id).collect(),
                blob: None,
                pictures: a
                    .tags
                    .pictures
                    .iter()
                    .map(|p| p.blob)
                    .chain(p.cover.filter(|_| a.embed).map(|c| c.blob))
                    .collect(),
            },
            Content::Blob(hash, size, _) => PlannedFile {
                path: i.path.clone(),
                tracks: Vec::new(),
                blob: Some((*hash, *size)),
                pictures: Vec::new(),
            },
            Content::Cue(_) => {
                PlannedFile { path: i.path.clone(), tracks: Vec::new(), blob: None, pictures: Vec::new() }
            }
        })
        .collect();
    Ok(Planned { folder: p.folder, own_folder: p.own, files })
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
    let release = as_written(release, opts.zip);
    let mut notes = Vec::new();
    let plan = plan(&release, tags, opts, &mut notes)?;
    let threads = match opts.threads {
        0 => std::thread::available_parallelism().map_or(4, |n| n.get()),
        n => n,
    };
    let mut missing = Vec::new();
    let mut cover = None;
    let embedded = plan.items.iter().filter(|i| matches!(&i.content, Content::Audio(a) if a.embed)).count();
    let stop = Stop(opts.cancel.as_deref());
    if let Some(f) = plan.cover.filter(|_| embedded > 0) {
        let mut data = Vec::new();
        if f.size > picture_max(10, 0) {
            let path = f.path.clone().unwrap_or_default();
            missing.push(Missing { path, what: "cover to embed (too large)".into() });
        } else if blobs.size(&f.blob)?.is_some() && copy_blob(blobs, &f.blob, f.size, &mut data, stop)? {
            let (width, height) = image::ImageReader::new(io::Cursor::new(&data))
                .with_guessed_format()
                .ok()
                .and_then(|r| r.into_dimensions().ok())
                .unwrap_or((0, 0));
            let mime = tags::sniff_mime(&data).to_string();
            let picture =
                Picture { picture_type: 3, mime, desc: Vec::new(), width, height, depth: 0, colors: 0, blob: f.blob };
            cover = Some(Cover { picture, data });
            notes.push(format!(
                "the cover {} embedded in {embedded} audio files that had none",
                f.path.as_deref().unwrap_or("")
            ));
        } else {
            missing.push(Missing { path: f.path.clone().unwrap_or_default(), what: "cover to embed".into() });
        }
    }
    let ctx = Writer {
        analyzer,
        audio,
        blobs,
        cover: cover.as_ref(),
        threads,
        replace: opts.replace,
        staging: opts.staging.as_deref(),
        stop,
        pictures: &Budget { left: Mutex::new(PICTURE_BYTES_AT_ONCE), freed: Condvar::new() },
    };
    let mut r = if opts.zip { ctx.zip(&plan, out_dir)? } else { ctx.tree(&plan, out_dir)? };
    r.missing.splice(0..0, missing);
    r.notes.splice(0..0, notes);
    Ok(r)
}

struct Writer<'a> {
    analyzer: &'a Analyzer,
    audio: &'a dyn TrackAudio,
    blobs: &'a dyn BlobStore,
    cover: Option<&'a Cover>,
    threads: usize,
    replace: bool,
    staging: Option<&'a str>,
    stop: Stop<'a>,
    pictures: &'a Budget,
}

/// The private folder files are written in before they are placed (SPEC §10): made fresh in the output folder (it
/// must not exist), removed with what it holds when dropped, after an error too.
struct Staging(PathBuf);

impl Staging {
    fn new(out_dir: &Path, name: Option<&str>) -> Result<Self> {
        let path = match name {
            Some(n) => {
                check_component(n).map_err(|e| invalid(format!("staging folder: {e}")))?;
                let p = out_dir.join(n);
                szn_sys::staging::create_dir(&p)?;
                p
            }
            None => szn_sys::staging::new_dir(out_dir)?,
        };
        Ok(Self(path))
    }

    /// Where item `i` is written.
    fn file(&self, i: usize) -> PathBuf {
        self.0.join(format!("{i}.part"))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = vfs::remove_dir_all(&self.0);
    }
}

/// What is at a destination path, looked at without following a link.
enum Existing {
    Nothing,
    Dir,
    /// A regular file.
    File,
    /// A link, or anything else that is not a regular file or a folder: never opened; other bytes than the release's.
    Other,
}

fn existing(path: &Path) -> Result<Existing> {
    match vfs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(Existing::Dir),
        Ok(m) if m.is_file() => Ok(Existing::File),
        Ok(_) => Ok(Existing::Other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Existing::Nothing),
        Err(e) => Err(e.into()),
    }
}

impl Writer<'_> {
    /// Writes each item that has a staging path, longest audio first: the items written, and what is missing.
    fn write_all(&self, items: &[Item], staged: &[Option<PathBuf>]) -> Result<(Vec<usize>, Vec<Missing>)> {
        let mut order: Vec<usize> = (0..items.len()).filter(|&i| staged[i].is_some()).collect();
        order.sort_by_key(|&i| match &items[i].content {
            Content::Audio(a) => std::cmp::Reverse(a.tracks.iter().map(|t| t.frames).sum::<u64>() + 1),
            _ => std::cmp::Reverse(0),
        });
        let results: Vec<Mutex<Option<Result<Outcome>>>> = items.iter().map(|_| Mutex::new(None)).collect();
        let next = AtomicUsize::new(0);
        let failed = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..self.threads.min(order.len()) {
                s.spawn(|| {
                    while !failed.load(Ordering::Relaxed) {
                        let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                        let dest = staged[i].as_deref().expect("staged");
                        let r = self.stop.check().and_then(|()| write_item(&items[i], self, dest));
                        if r.is_err() {
                            failed.store(true, Ordering::Relaxed);
                        }
                        *results[i].lock().unwrap() = Some(r);
                    }
                });
            }
        });
        self.stop.check()?;
        let mut missing = Vec::new();
        let mut written = Vec::new();
        for i in order {
            match results[i].lock().unwrap().take() {
                Some(Ok(Outcome::Written(m))) => {
                    written.push(i);
                    missing.extend(m);
                }
                Some(Ok(Outcome::Missing(m))) => missing.extend(m),
                Some(Err(e)) => return Err(e),
                None => return Err(enc("a file was not written")),
            }
        }
        written.sort();
        missing.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((written, missing))
    }

    /// Writes the release as one ZIP, built in a hidden folder beside it and then moved into place.
    fn zip(&self, plan: &Plan, out_dir: &Path) -> Result<Rebuilt> {
        let dest = out_dir.join(&plan.folder);
        if vfs::is_dir(&dest) {
            return Err(invalid(format!("{} is a folder", dest.display())));
        }
        vfs::create_dir_all(out_dir)?;
        let work = Staging::new(out_dir, self.staging)?;
        let staged: Vec<Option<PathBuf>> = (0..plan.items.len()).map(|i| Some(work.file(i))).collect();
        let (written, missing) = self.write_all(&plan.items, &staged)?;
        let out_zip = work.0.join("out.zip");
        let entries: Vec<(String, &Path, bool)> = written
            .iter()
            .map(|&i| {
                let deflate = match &plan.items[i].content {
                    Content::Audio(_) => false,
                    Content::Cue(_) => true,
                    Content::Blob(_, _, role) => {
                        matches!(role, FileRole::Log | FileRole::Cue | FileRole::Playlist | FileRole::Other)
                    }
                };
                (plan.items[i].path.clone(), staged[i].as_deref().expect("staged"), deflate)
            })
            .collect();
        write_zip(&out_zip, &plan.prefix, &entries)?;
        let audio: Vec<(FileRef, &Item)> = written
            .iter()
            .filter(|&&i| matches!(plan.items[i].content, Content::Audio(_)))
            .map(|&i| {
                let raw_name = format!("{}{}", plan.prefix, plan.items[i].path).into_bytes();
                (FileRef::ZipMember { zip: out_zip.clone(), raw_name }, &plan.items[i])
            })
            .collect();
        verify(self.analyzer, &audio, self.threads, self.stop)?;
        let mut written: Vec<String> = written.into_iter().map(|i| plan.items[i].path.clone()).collect();
        written.sort();
        let mut unchanged = Vec::new();
        self.stop.check()?;
        let other_bytes = || invalid(format!("{} exists with other bytes; --replace replaces it", dest.display()));
        match existing(&dest)? {
            Existing::File if same_bytes(&out_zip, &dest)? => unchanged = std::mem::take(&mut written),
            Existing::Nothing => {
                if !place(&out_zip, &dest, self.replace)? {
                    // Written since by another download of the same name.
                    if !(matches!(existing(&dest)?, Existing::File) && same_bytes(&out_zip, &dest)?) {
                        return Err(other_bytes());
                    }
                    unchanged = std::mem::take(&mut written);
                }
            }
            Existing::Dir => return Err(invalid(format!("{} is a folder", dest.display()))),
            _ if !self.replace => return Err(other_bytes()),
            _ => {
                place(&out_zip, &dest, true)?;
            }
        }
        Ok(Rebuilt { path: dest, written, unchanged, missing, notes: Vec::new() })
    }

    /// Writes the files in a staging folder in `out_dir`, then (once every file is written and the audio checked)
    /// renames each into place below `out_dir`. A file there with the same bytes is left as it is; one with other
    /// bytes is an error unless replacing.
    fn tree(&self, plan: &Plan, out_dir: &Path) -> Result<Rebuilt> {
        let items = &plan.items;
        let mut made = Vec::new();
        let mut staged: Vec<Option<PathBuf>> = Vec::with_capacity(items.len());
        let mut unchanged = Vec::new();
        let result = (|| -> Result<Rebuilt> {
            make_dirs(out_dir, &mut made)?;
            let work = Staging::new(out_dir, self.staging)?;
            let mut differ = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let dest = szn_sys::path::join_rel(out_dir, &item.path);
                let folders: Vec<&str> = item.path.split('/').filter(|c| !c.is_empty()).collect();
                make_dirs_below(out_dir, &folders[..folders.len() - 1], &mut made)?;
                match existing(&dest)? {
                    Existing::Dir => return Err(invalid(format!("{} is a folder", dest.display()))),
                    Existing::File => {
                        if let Content::Blob(hash, ..) = &item.content {
                            if file_hash(&dest)? == hash.0 {
                                unchanged.push(item.path.clone());
                                staged.push(None);
                                continue;
                            } else if !self.replace {
                                differ.push(item.path.clone());
                            }
                        }
                    }
                    Existing::Other if !self.replace && matches!(item.content, Content::Blob(..)) => {
                        differ.push(item.path.clone());
                    }
                    Existing::Other | Existing::Nothing => {}
                }
                staged.push(Some(work.file(i)));
            }
            if !differ.is_empty() {
                return Err(differ_error(&differ));
            }
            let (written, missing) = self.write_all(items, &staged)?;
            let audio: Vec<(FileRef, &Item)> = written
                .iter()
                .filter(|&&i| matches!(items[i].content, Content::Audio(_)))
                .map(|&i| (FileRef::Path(staged[i].clone().expect("staged")), &items[i]))
                .collect();
            verify(self.analyzer, &audio, self.threads, self.stop)?;
            let mut placed = Vec::new();
            for &i in &written {
                let (tmp, dest) =
                    (staged[i].as_deref().expect("staged"), szn_sys::path::join_rel(out_dir, &items[i].path));
                match existing(&dest)? {
                    Existing::Nothing => {}
                    Existing::File if same_bytes(tmp, &dest)? => {
                        vfs::remove_file(tmp)?;
                        unchanged.push(items[i].path.clone());
                        continue;
                    }
                    Existing::Dir => return Err(invalid(format!("{} is a folder", dest.display()))),
                    _ if !self.replace => differ.push(items[i].path.clone()),
                    _ => {}
                }
                placed.push(i);
            }
            if !differ.is_empty() {
                return Err(differ_error(&differ));
            }
            self.stop.check()?;
            let mut written = Vec::new();
            for &i in &placed {
                let (tmp, dest) =
                    (staged[i].as_deref().expect("staged"), szn_sys::path::join_rel(out_dir, &items[i].path));
                if place(tmp, &dest, self.replace)? {
                    written.push(items[i].path.clone());
                } else if matches!(existing(&dest)?, Existing::File) && same_bytes(tmp, &dest)? {
                    // Placed since by another download of the same files.
                    vfs::remove_file(tmp)?;
                    unchanged.push(items[i].path.clone());
                } else {
                    // Another file placed since (another download to the same path): it stays, and the rest of the
                    // release is not placed.
                    return Err(differ_error(&[items[i].path.clone()]));
                }
            }
            drop(work);
            written.sort();
            unchanged.sort();
            let path = if plan.folder.is_empty() { out_dir.to_path_buf() } else { out_dir.join(&plan.folder) };
            Ok(Rebuilt { path, written, unchanged: std::mem::take(&mut unchanged), missing, notes: Vec::new() })
        })();
        // The staging folder is gone (with the files not placed); folders made here and left empty go too.
        for d in made.iter().rev() {
            let _ = vfs::remove_dir(d);
        }
        result
    }
}

fn differ_error(paths: &[String]) -> Error {
    let shown: Vec<&str> = paths.iter().take(5).map(String::as_str).collect();
    let more = if paths.len() > 5 { format!(" and {} more", paths.len() - 5) } else { String::new() };
    invalid(format!("these files exist with other bytes: {}{more}; --replace replaces them", shown.join(", ")))
}

/// Creates the folders `folders` (record path components) below `out_dir` that do not exist, noting each one made
/// (outermost first). A folder there that is a link (or a junction) is refused: files are never placed through one.
fn make_dirs_below(out_dir: &Path, folders: &[&str], made: &mut Vec<PathBuf>) -> Result<()> {
    let mut at = out_dir.to_path_buf();
    for c in folders {
        at.push(c);
        let mut tries = 0;
        loop {
            match vfs::symlink_metadata(&at) {
                Ok(m) if m.is_dir() => break,
                Ok(m) if m.is_symlink() => {
                    return Err(invalid(format!("{} is a link; files are not placed through links", at.display())));
                }
                Ok(_) => return Err(invalid(format!("{} is not a folder", at.display()))),
                Err(e) if e.kind() == io::ErrorKind::NotFound && tries == 0 => match vfs::create_dir(&at) {
                    Ok(()) => {
                        made.push(at.clone());
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => tries += 1,
                    Err(e) => return Err(e.into()),
                },
                Err(e) => return Err(e.into()),
            }
        }
    }
    Ok(())
}

/// Moves a staged file to `dest`: a rename, or (`dest` on another file system than the output folder: a mount
/// point below it) a copy created new beside `dest` under a random name, then renamed. A file at `dest` is replaced
/// when `replace`; else it stays, also one placed there since `dest` was looked at, and the answer is `false`.
fn place(staged: &Path, dest: &Path, replace: bool) -> Result<bool> {
    let rename = |from: &Path, to: &Path| -> io::Result<bool> {
        let r = if replace { vfs::rename(from, to) } else { vfs::rename_new(from, to) };
        match r {
            Ok(()) => Ok(true),
            Err(e) if !replace && e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    };
    match rename(staged, dest) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            let dir = dest.parent().expect("below the output folder");
            let tmp = dir.join(szn_sys::staging::random_name(".szn-", ".part")?);
            let r = (|| -> Result<bool> {
                let mut w = BufWriter::with_capacity(1 << 20, szn_sys::staging::create_new(&tmp)?);
                io::copy(&mut vfs::open(staged)?, &mut w)?;
                finish(w)?;
                Ok(rename(&tmp, dest)?)
            })();
            if !matches!(r, Ok(true)) {
                let _ = vfs::remove_file(&tmp);
            }
            r
        }
        r => Ok(r?),
    }
}

/// Creates `dir` and the folders above it that do not exist, noting each one made (outermost first).
fn make_dirs(dir: &Path, made: &mut Vec<PathBuf>) -> Result<()> {
    if vfs::symlink_metadata(dir).is_ok() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        make_dirs(parent, made)?;
    }
    match vfs::create_dir(dir) {
        Ok(()) => made.push(dir.to_path_buf()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// The BLAKE3 hash of a file.
fn file_hash(path: &Path) -> Result<[u8; 32]> {
    let mut h = blake3::Hasher::new();
    io::copy(&mut vfs::open(path)?, &mut h)?;
    Ok(*h.finalize().as_bytes())
}

/// Whether two files hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> Result<bool> {
    if vfs::metadata(a)?.len() != vfs::metadata(b)?.len() {
        return Ok(false);
    }
    Ok(file_hash(a)? == file_hash(b)?)
}

/// Creates a staged file: new, never through a link.
fn create(dest: &Path) -> Result<BufWriter<File>> {
    Ok(BufWriter::with_capacity(1 << 20, szn_sys::staging::create_new(dest)?))
}

fn finish(w: BufWriter<File>) -> Result<()> {
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(())
}

fn write_item(item: &Item, wr: &Writer<'_>, dest: &Path) -> Result<Outcome> {
    match &item.content {
        Content::Audio(a) => write_audio(&item.path, a, wr, wr.cover.filter(|_| a.embed), dest),
        Content::Blob(hash, size, role) => {
            let what = || vec![Missing { path: item.path.clone(), what: role.name().to_string() }];
            if wr.blobs.size(hash)?.is_none() {
                return Ok(Outcome::Missing(what()));
            }
            let mut w = create(dest)?;
            if !copy_blob(wr.blobs, hash, *size, &mut w, wr.stop)? {
                drop(w);
                vfs::remove_file(dest)?;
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
fn copy_blob(blobs: &dyn BlobStore, hash: &BlobHash, size: u64, w: &mut dyn Write, stop: Stop<'_>) -> Result<bool> {
    let wrong_size = || Error::Verify(format!("a blob is not of the record's size, {size} bytes"));
    let mut h = blake3::Hasher::new();
    let mut at = 0;
    while at < size {
        stop.check()?;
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

/// Writes one audio file, with `cover` as its first picture when given. Its pictures are read once the writer's
/// picture budget allows, as far as [`PICTURE_BYTES_PER_FILE`] allows, and held until its header is written.
fn write_audio(path: &str, a: &AudioFile, wr: &Writer<'_>, cover: Option<&Cover>, dest: &Path) -> Result<Outcome> {
    let (blobs, stop) = (wr.blobs, wr.stop);
    let mut readers = Vec::with_capacity(a.tracks.len());
    let mut missing = Vec::new();
    for t in &a.tracks {
        match wr.audio.open(&track_shape(t))? {
            Some(r) => readers.push(r),
            None => missing.push(Missing { path: path.to_string(), what: format!("audio of track {}", t.n) }),
        }
    }
    if !missing.is_empty() {
        return Ok(Outcome::Missing(missing));
    }
    let mut file_tags = a.tags.clone();
    let mut total = cover.map_or(0, |c| c.data.len() as u64);
    let mut sized = Vec::with_capacity(file_tags.pictures.len());
    for (i, p) in file_tags.pictures.iter().enumerate() {
        match blobs.size(&p.blob)? {
            Some(size)
                if size > picture_max(p.mime.len(), p.desc.len())
                    || total.saturating_add(size) > PICTURE_BYTES_PER_FILE =>
            {
                missing.push(Missing { path: path.to_string(), what: format!("picture {i} (too large)") });
            }
            Some(size) => {
                total += size;
                sized.push((i, p, size));
            }
            None => missing.push(Missing { path: path.to_string(), what: format!("picture {i}") }),
        }
    }
    let taken = wr.pictures.take(total);
    let mut kept = Vec::with_capacity(sized.len() + 1);
    let mut data = Vec::with_capacity(sized.len() + 1);
    if let Some(c) = cover {
        kept.push(c.picture.clone());
        data.push(c.data.clone());
    }
    for (i, p, size) in sized {
        let mut d = Vec::with_capacity(size as usize);
        if copy_blob(blobs, &p.blob, size, &mut d, stop)? {
            kept.push(p.clone());
            data.push(d);
        } else {
            missing.push(Missing { path: path.to_string(), what: format!("picture {i}") });
        }
    }
    file_tags.pictures = kept;
    let blocks = tags::to_flac_blocks(&file_tags, &data)?;
    drop(data);
    let mut w = FlacWriter::new(create(dest)?, a.format, &blocks)?;
    drop(blocks);
    drop(taken);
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
            stop.check()?;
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
fn verify(analyzer: &Analyzer, files: &[(FileRef, &Item)], threads: usize, stop: Stop<'_>) -> Result<()> {
    let next = AtomicUsize::new(0);
    let errors = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..threads.min(files.len()) {
            s.spawn(|| {
                while stop.check().is_ok()
                    && let Some((file, item)) = files.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    if let Content::Audio(a) = &item.content
                        && let Err(e) = verify_one(analyzer, file, a)
                    {
                        errors.lock().unwrap().push(format!("{}: {e}", item.path));
                    }
                }
            });
        }
    });
    stop.check()?;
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
        let size = vfs::metadata(file)?.len();
        let method = if deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        let options = zip::write::SimpleFileOptions::default().compression_method(method).large_file(size >= 1 << 32);
        z.start_file(name.as_str(), options).map_err(zerr)?;
        io::copy(&mut vfs::open(file)?, &mut z)?;
    }
    finish(z.finish().map_err(zerr)?)
}

#[cfg(test)]
mod tests {
    use std::fs;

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

        let in_folder = |v: &[String]| v.iter().map(|p| format!("Artist - Album/{p}")).collect::<Vec<_>>();

        // A folder.
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("folder"), &Options::default()).unwrap();
        assert_eq!(r.path, out.path().join("folder/Artist - Album"));
        assert_eq!((&r.written, &r.missing, &r.notes), (&in_folder(&all), &vec![], &vec![]));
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

        // A ZIP with a top folder, and one without; written again, it is unchanged.
        let zip = Options { zip: true, ..Options::default() };
        for root in [Some("Top"), None] {
            rel.container = Some(Container { zip: "Album.zip".into(), root: root.map(Into::into) });
            let dir = out.path().join(format!("zip-{}", root.is_some()));
            let r = node.rebuild(&rel, Some(&snapshot), &dir, &zip).unwrap();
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
            let again = node.rebuild(&rel, Some(&snapshot), &dir, &zip).unwrap();
            assert_eq!((again.written.len(), &again.unchanged), (0, &all));
            assert_eq!(entries(&dir), ["Album.zip"]);
        }

        // A release from a ZIP, as a folder (by default): the record's folder, without the ZIP's top folder.
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("unzipped"), &Options::default()).unwrap();
        assert_eq!(r.written, in_folder(&all));
        // A folder release as a ZIP: `<folder>.zip`, with the top folder `<folder>`.
        rel.container = None;
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("zipped"), &zip).unwrap();
        assert_eq!(r.path, out.path().join("zipped/Artist - Album.zip"));
        assert!(read_zip(&r.path).iter().any(|m| m.0 == "Artist - Album/Album.log"));

        // The image layout.
        let opts = Options { layout: Layout::Image, ..Options::default() };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("image"), &opts).unwrap();
        let mut expect: Vec<String> = blob_bytes.keys().cloned().collect();
        expect.extend(["Artist - Album.flac".to_string(), "Artist - Album.cue".to_string()]);
        expect.sort();
        assert_eq!(r.written, in_folder(&expect));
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
        assert_eq!(
            r.written,
            [
                "Artist - Album/00 - HTOA.flac",
                "Artist - Album/01 - One.flac",
                "Artist - Album/02 - Two.flac",
                "Artist - Album/Artist - Album.cue"
            ]
        );
        assert_eq!(r.notes.len(), 3, "{:?}", r.notes);
        let opts = Options { layout: Layout::Image, threads: 1, ..Options::default() };
        let r = node.rebuild(&rel, None, &out.path().join("image"), &opts).unwrap();
        assert_eq!(
            r.written,
            [
                "Artist - Album/Artist - Album (image 1).cue",
                "Artist - Album/Artist - Album (image 1).flac",
                "Artist - Album/Artist - Album.cue"
            ]
        );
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
        assert_eq!(r.written, ["Artist - Album [CAT-1]/01. A／B： c？.flac", "Artist - Album [CAT-1]/02 - two.flac"]);
        let missing =
            |path: &str, what: &str| Missing { path: format!("Artist - Album [CAT-1]/{path}"), what: what.into() };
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

    /// A two-disc release with extras, for the name templates and choices of files.
    fn two_discs(node: &Node) -> (Release, TagsSnapshot, Vec<u8>) {
        let tracks: Vec<(u32, Track)> =
            [(1, 1, "CD1/01 - One.flac"), (1, 2, "CD1/02 - Two.flac"), (2, 1, "CD2/01.flac")]
                .iter()
                .map(|&(d, n, p)| {
                    (d, node.track(n, CD, &noise(3000 + 100 * n as usize, CD, d * 10 + n), Some(p), true))
                })
                .collect();
        let disc =
            |d: u32| cd_disc(d, tracks.iter().filter(|t| t.0 == d).map(|t| t.1.clone()).collect(), DiscLayout::Tracks);
        let mut png = Vec::new();
        image::RgbImage::new(3, 2).write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let own_picture = Picture {
            picture_type: 3,
            mime: "image/jpeg".into(),
            desc: Vec::new(),
            width: 0,
            height: 0,
            depth: 0,
            colors: 0,
            blob: node.blobs.put(b"the track's own picture").unwrap(),
        };
        let files = vec![
            node.file("CD1/Album.log", FileRole::Log, b"log"),
            node.file("Album.m3u", FileRole::Playlist, b"m3u"),
            node.file("Scans/Front.png", FileRole::Cover, &png),
            node.file("Scans/Back.jpg", FileRole::Scan, b"back"),
        ];
        let rel = release(vec![disc(1), disc(2)], files, None);
        let snapshot = TagsSnapshot {
            v: 1,
            files: tracks
                .iter()
                .map(|(d, t)| tags_of(t, ((*d, t.n) == (1, 1)).then_some(&own_picture), false))
                .collect(),
        };
        (rel, snapshot, png)
    }

    /// Name templates: `[...]`, the album folder and the extras that go in it, chosen tracks, and collisions.
    #[test]
    fn templates_and_choices() {
        let node = Node::new();
        let (rel, snapshot, _) = two_discs(&node);
        let out = tempfile::tempdir().unwrap();
        let tpl = |t: &str| Some(Template::parse(t).unwrap());
        let album = "[%label%/]%albumartist% - %album%/[%disc%-]%tracknum%. %track%";

        // A whole release: no label, so no folder for it; the extras in the album folder.
        let opts = Options { name: tpl(album), ..Options::default() };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("a"), &opts).unwrap();
        assert_eq!(r.path, out.path().join("a/Artist - Album"));
        let mut expect = vec![
            "Artist - Album/1-01. Track 1.flac",
            "Artist - Album/1-02. Track 2.flac",
            "Artist - Album/2-01. Track 1.flac",
            "Artist - Album/CD1/Album.log",
            "Artist - Album/Album.m3u",
            "Artist - Album/Scans/Front.png",
            "Artist - Album/Scans/Back.jpg",
        ];
        expect.sort();
        assert_eq!(r.written, expect);
        let f = FileRef::Path(r.path.join("2-01. Track 1.flac"));
        assert_eq!(node.pcm_ids(&f, &[rel.discs[1].tracks[0].frames]), [rel.discs[1].tracks[0].pcm_id]);
        let planned = plan_files(&rel, Some(&snapshot), &opts).unwrap();
        assert_eq!((planned.folder.as_str(), planned.own_folder, planned.files.len()), ("Artist - Album", true, 7));

        // One track, then another into the same folder: the extras come with the first and are left as they are.
        let one = Options { name: tpl(album), tracks: vec![(1, 2)], ..Options::default() };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("b"), &one).unwrap();
        assert_eq!(r.path, out.path().join("b/Artist - Album"));
        assert_eq!(r.written.len(), 5);
        assert!(r.written.contains(&"Artist - Album/1-02. Track 2.flac".to_string()));
        let two = Options { tracks: vec![(2, 1)], ..one };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("b"), &two).unwrap();
        assert_eq!(r.written, ["Artist - Album/2-01. Track 1.flac"]);
        assert_eq!(r.unchanged.len(), 4);
        assert_eq!(
            entries(&out.path().join("b/Artist - Album")),
            [
                "1-02. Track 1.flac".replace("Track 1", "Track 2"),
                "2-01. Track 1.flac".into(),
                "Album.m3u".into(),
                "CD1".into(),
                "Scans".into()
            ]
        );

        // A fixed folder is not the album's own: no extras unless asked for.
        let fixed = Options { name: tpl("some folder/%artist% - %track%"), tracks: vec![(1, 2)], ..Options::default() };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("c"), &fixed).unwrap();
        assert_eq!(
            (r.path.clone(), r.written.clone()),
            (out.path().join("c/some folder"), vec!["some folder/Someone - Track 2.flac".to_string()])
        );
        assert!(!plan_files(&rel, Some(&snapshot), &fixed).unwrap().own_folder);
        let asked = Options { extras: Extras::Roles(vec![FileRole::Log]), ..fixed };
        let r = node.rebuild(&rel, Some(&snapshot), &out.path().join("d"), &asked).unwrap();
        assert_eq!(r.written, ["some folder/CD1/Album.log", "some folder/Someone - Track 2.flac"]);

        // Extras by kind, none, and --skip, in the original layout.
        let pick = |extras: Extras, skip: &[&str]| {
            let opts = Options { extras, skip: skip.iter().map(|s| s.to_string()).collect(), ..Options::default() };
            let p = plan_files(&rel, Some(&snapshot), &opts).unwrap();
            p.files.into_iter().filter(|f| f.blob.is_some()).map(|f| f.path).collect::<Vec<_>>()
        };
        assert_eq!(pick(Extras::Auto, &[]).len(), 4);
        assert!(pick(Extras::Roles(Vec::new()), &[]).is_empty());
        assert_eq!(
            pick(Extras::Roles(vec![FileRole::Log, FileRole::Cover]), &["Scans/*"]),
            ["Artist - Album/CD1/Album.log"]
        );
        assert_eq!(pick(Extras::Auto, &["scans", "*.M3U"]), ["Artist - Album/CD1/Album.log"]);

        // Two tracks at one path, and a path the rules refuse: nothing is written.
        let long = format!("{0}/{0}/{0}/{0}/{0}/%disc%%tracknum%", "x".repeat(250));
        for (t, says) in [("%album%/%track%", "add %disc% or %tracknum%"), (long.as_str(), "the name template")] {
            let opts = Options { name: tpl(t), ..Options::default() };
            match node.rebuild(&rel, Some(&snapshot), &out.path().join("e"), &opts) {
                Err(Error::Invalid(e)) => assert!(e.contains(says), "{e}"),
                r => panic!("{t}: {r:?}"),
            }
        }
        assert!(!out.path().join("e").exists());
    }

    #[test]
    fn extras_kinds() {
        assert_eq!(Extras::parse("auto"), Ok(Extras::Auto));
        assert_eq!(Extras::parse(""), Ok(Extras::Auto));
        assert_eq!(Extras::parse("None"), Ok(Extras::Roles(Vec::new())));
        assert_eq!(Extras::parse("all"), Ok(Extras::Roles(EXTRA_ROLES.to_vec())));
        assert_eq!(Extras::parse("log, Scans,log"), Ok(Extras::Roles(vec![FileRole::Log, FileRole::Scan])));
        assert!(Extras::parse("log,tags").unwrap_err().contains("\"tags\""));
        assert!(Extras::parse("log,").is_err());
    }

    /// The cover embedded in the tracks without a front cover of their own.
    #[test]
    fn embed_cover() {
        let node = Node::new();
        let (rel, snapshot, png) = two_discs(&node);
        let out = tempfile::tempdir().unwrap();
        let opts = Options { embed_cover: true, extras: Extras::Roles(Vec::new()), ..Options::default() };
        let cover = rel.files[2].blob;
        let planned = plan_files(&rel, Some(&snapshot), &opts).unwrap();
        let pictures: Vec<usize> = planned.files.iter().map(|f| f.pictures.len()).collect();
        assert_eq!(pictures, [1, 1, 1]);
        assert_eq!(planned.files[1].pictures, [cover]);
        assert_ne!(planned.files[0].pictures, [cover]);
        let r = node.rebuild(&rel, Some(&snapshot), out.path(), &opts).unwrap();
        assert_eq!(r.written.len(), 3);
        assert!(r.notes.iter().any(|n| n.contains("embedded in 2 audio files")), "{:?}", r.notes);
        let got = read_tags(&node.analyzer, &FileRef::Path(r.path.join("CD1/02 - Two.flac"))).unwrap();
        assert_eq!(got.pictures, [png]);
        let p = &got.file.pictures[0];
        assert_eq!((p.picture_type, p.mime.as_str(), p.width, p.height), (3, "image/png", 3, 2));
        let got = read_tags(&node.analyzer, &FileRef::Path(r.path.join("CD1/01 - One.flac"))).unwrap();
        assert_eq!(got.pictures, [b"the track's own picture".to_vec()]);

        // The cover's blob missing.
        let mut lost = rel.clone();
        lost.files[2].blob = BlobHash([5; 32]);
        let r = node.rebuild(&lost, Some(&snapshot), &out.path().join("lost"), &opts).unwrap();
        assert_eq!(r.missing, [Missing { path: "Scans/Front.png".into(), what: "cover to embed".into() }]);
        let got = read_tags(&node.analyzer, &FileRef::Path(r.path.join("CD1/02 - Two.flac"))).unwrap();
        assert!(got.pictures.is_empty());
    }

    /// An image disc: whole in the album folder with a template, or chosen tracks as files of their own.
    #[test]
    fn image_disc_tracks() {
        let node = Node::new();
        let tracks: Vec<Track> = (1..=3)
            .map(|n| node.track(n, CD, &noise(588 * (4 + n as usize), CD, n), Some("Image.flac"), true))
            .collect();
        let rel = release(vec![cd_disc(1, tracks.clone(), DiscLayout::Image)], Vec::new(), None);
        let out = tempfile::tempdir().unwrap();
        let opts = Options { name: Some(Template::parse("%album%/%tracknum% %track%").unwrap()), ..Options::default() };
        let r = node.rebuild(&rel, None, &out.path().join("a"), &opts).unwrap();
        assert_eq!(r.written, ["Album/Image.flac"]);
        let frames: Vec<u64> = tracks.iter().map(|t| t.frames).collect();
        let ids: Vec<PcmId> = tracks.iter().map(|t| t.pcm_id).collect();
        assert_eq!(node.pcm_ids(&FileRef::Path(r.path.join("Image.flac")), &frames), ids);

        let opts = Options { tracks: vec![(1, 2)], ..Options::default() };
        let r = node.rebuild(&rel, None, &out.path().join("b"), &opts).unwrap();
        assert_eq!(r.written, ["Artist - Album/02. Track 2.flac"]);
        let f = FileRef::Path(r.path.join("02. Track 2.flac"));
        assert_eq!(node.pcm_ids(&f, &[tracks[1].frames]), [tracks[1].pcm_id]);
        let got = read_tags(&node.analyzer, &f).unwrap().file.comments;
        assert!(got.contains(&b"TITLE=Track 2".to_vec()) && got.contains(&b"TRACKNUMBER=2".to_vec()), "{got:?}");
        assert!(r.notes.iter().any(|n| n.contains("track 2 of the image")), "{:?}", r.notes);
        let image = Options { layout: Layout::Image, ..opts };
        assert!(matches!(node.rebuild(&rel, None, &out.path().join("c"), &image), Err(Error::Invalid(_))));
    }

    /// Track audio from `inner`; each time a track is opened, notes the hidden folders of `out` and their modes.
    #[cfg(unix)]
    struct Peek<'a> {
        inner: &'a dyn TrackAudio,
        out: PathBuf,
        seen: Mutex<Vec<(String, u32)>>,
    }

    #[cfg(unix)]
    impl TrackAudio for Peek<'_> {
        fn open(&self, track: &TrackShape) -> Result<Option<Box<dyn Read + '_>>> {
            use std::os::unix::fs::PermissionsExt;
            for e in fs::read_dir(&self.out).unwrap() {
                let e = e.unwrap();
                let name = e.file_name().into_string().unwrap();
                if name.starts_with('.') {
                    let mode = fs::symlink_metadata(e.path()).unwrap().permissions().mode() & 0o7777;
                    self.seen.lock().unwrap().push((name, mode));
                }
            }
            self.inner.open(track)
        }
    }

    /// Security review M5: a rebuild writes its files in one staging folder made fresh in the output folder, with a
    /// random 128-bit name and mode 0700 (a folder of the given name that exists is refused, and left as it is), and
    /// removes it after success and failure; it never writes or places through a link: a link below the output folder
    /// is refused, a link at a destination is "other bytes" (refused, or replaced itself with `--replace`), and the
    /// file the links point to is never touched. The same holds for a ZIP.
    #[cfg(unix)]
    #[test]
    fn staging_is_private_and_never_follows_links() {
        use std::os::unix::fs::symlink;
        let node = Node::new();
        let t = node.track(1, CD, &noise(10000, CD, 5), Some("01.flac"), true);
        let notes = node.file("notes.txt", FileRole::Other, b"the release's notes\n");
        let rel = release(vec![cd_disc(1, vec![t], DiscLayout::Tracks)], vec![notes], None);
        let work = tempfile::tempdir().unwrap();
        let victim = work.path().join("victim");
        fs::write(&victim, b"precious\n").unwrap();
        let victim_dir = work.path().join("victim-dir");
        fs::create_dir(&victim_dir).unwrap();
        let out = work.path().join("out");
        let album = out.join("Artist - Album");
        let src =
            PieceAudioSource { pieces: &node.pieces, decoder: &FlacPieceDecoder, outboards: Some(&node.outboards) };
        let run = |opts: &Options| {
            let peek = Peek { inner: &src, out: out.clone(), seen: Mutex::new(Vec::new()) };
            let r = rebuild(&node.analyzer, &rel, None, &peek, &node.blobs, &out, opts);
            (r, peek.seen.into_inner().unwrap())
        };
        let hidden = || entries(&out).into_iter().filter(|n| n.starts_with('.')).collect::<Vec<_>>();
        let untouched = || {
            assert_eq!(fs::read(&victim).unwrap(), b"precious\n");
            assert!(entries(&victim_dir).is_empty());
        };

        // Two runs: each stages in a folder of its own, private, with a random name, gone afterwards.
        let mut names = Vec::new();
        for opts in [Options::default(), Options { zip: true, ..Options::default() }] {
            let (r, seen) = run(&opts);
            r.unwrap();
            let [(name, mode)] = seen.as_slice() else { panic!("{seen:?}") };
            assert_eq!(*mode, 0o700, "{name}");
            let hex = name.strip_prefix(".szn-").unwrap();
            assert!(hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
            names.push(name.clone());
            assert!(hidden().is_empty());
        }
        assert_ne!(names[0], names[1]);

        // A staging name that exists (a folder, or a link to one) is refused and left as it is.
        fs::create_dir(out.join(".szn-taken")).unwrap();
        symlink(&victim_dir, out.join(".szn-linked")).unwrap();
        for name in [".szn-taken", ".szn-linked"] {
            let (r, _) = run(&Options { staging: Some(name.into()), replace: true, ..Options::default() });
            assert!(r.is_err());
        }
        assert_eq!(hidden(), [".szn-linked", ".szn-taken"]);
        fs::remove_dir(out.join(".szn-taken")).unwrap();
        fs::remove_file(out.join(".szn-linked")).unwrap();
        untouched();

        // A link at a destination: other bytes, refused; replaced itself with --replace.
        fs::remove_file(album.join("notes.txt")).unwrap();
        symlink(&victim, album.join("notes.txt")).unwrap();
        let e = run(&Options::default()).0.unwrap_err();
        assert!(e.to_string().contains("notes.txt"), "{e}");
        untouched();
        run(&Options { replace: true, ..Options::default() }).0.unwrap();
        let m = fs::symlink_metadata(album.join("notes.txt")).unwrap();
        assert!(m.is_file(), "the link was replaced by the file");
        assert_eq!(fs::read(album.join("notes.txt")).unwrap(), b"the release's notes\n");
        untouched();

        // A link in place of a folder below the output folder: refused, nothing written through it.
        fs::remove_dir_all(&album).unwrap();
        symlink(&victim_dir, &album).unwrap();
        for replace in [false, true] {
            let e = run(&Options { replace, ..Options::default() }).0.unwrap_err();
            assert!(e.to_string().contains("is a link"), "{e}");
        }
        untouched();
        assert!(hidden().is_empty());
    }

    /// Blobs from `inner`, but `claims` says some are this large: those must never be read.
    struct Claims<'a> {
        inner: &'a MemBlobStore,
        claims: Vec<(BlobHash, u64)>,
    }

    impl Claims<'_> {
        fn claimed(&self, hash: &BlobHash) -> Option<u64> {
            self.claims.iter().find(|(h, _)| h == hash).map(|&(_, n)| n)
        }
    }

    impl BlobStore for Claims<'_> {
        fn size(&self, hash: &BlobHash) -> szn_model::Result<Option<u64>> {
            match self.claimed(hash) {
                Some(n) => Ok(Some(n)),
                None => self.inner.size(hash),
            }
        }

        fn get(&self, hash: &BlobHash) -> szn_model::Result<Option<Vec<u8>>> {
            assert!(self.claimed(hash).is_none(), "a blob too large to hold was read");
            self.inner.get(hash)
        }

        fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> szn_model::Result<Option<Vec<u8>>> {
            assert!(self.claimed(hash).is_none(), "a blob too large to hold was read");
            self.inner.read(hash, offset, len)
        }

        fn put(&self, data: &[u8]) -> szn_model::Result<BlobHash> {
            self.inner.put(data)
        }
    }

    /// Security review M6: the pictures embedded in a FLAC file are held whole while it is written, so they are
    /// capped: a picture whose PICTURE block would pass FLAC's block limit, and the pictures past 32 MiB in one file
    /// (the cover embedded counting), are listed as missing and never read, as is a cover too large to embed; the files
    /// are written with the pictures that fit.
    #[test]
    fn pictures_are_capped() {
        let node = Node::new();
        let one = node.track(1, CD, &noise(3000, CD, 21), Some("01.flac"), true);
        let two = node.track(2, CD, &noise(3100, CD, 22), Some("02.flac"), true);
        let data: Vec<Vec<u8>> = (0..3u8).map(|i| vec![i; 12 << 20]).collect();
        let big: Vec<BlobHash> = data.iter().map(|d| node.blobs.put(d).unwrap()).collect();
        let huge = BlobHash([7; 32]);
        let picture = |blob| Picture {
            picture_type: 4,
            mime: "image/jpeg".into(),
            desc: b"back".to_vec(),
            width: 0,
            height: 0,
            depth: 0,
            colors: 0,
            blob,
        };
        let mut tags_one = tags_of(&one, None, false);
        tags_one.pictures = [huge, big[0], big[1], big[2]].map(picture).to_vec();
        let mut tags_two = tags_of(&two, None, false);
        tags_two.pictures = [big[0], big[1]].map(picture).to_vec();
        let snapshot = TagsSnapshot { v: 1, files: vec![tags_one, tags_two] };
        let front = vec![9u8; 12 << 20];
        let cover = node.file("Front.jpg", FileRole::Cover, &front);
        let rel = release(vec![cd_disc(1, vec![one, two], DiscLayout::Tracks)], vec![cover.clone()], None);
        let blobs = Claims { inner: &node.blobs, claims: vec![(huge, 1 << 24)] };
        let src =
            PieceAudioSource { pieces: &node.pieces, decoder: &FlacPieceDecoder, outboards: Some(&node.outboards) };
        let out = tempfile::tempdir().unwrap();
        let pictures =
            |r: &Rebuilt, name: &str| read_tags(&node.analyzer, &FileRef::Path(r.path.join(name))).unwrap().pictures;
        // What is missing: the file names and what.
        let missing = |r: &Rebuilt| {
            let mut v: Vec<(String, String)> =
                r.missing.iter().map(|m| (m.path.rsplit('/').next().unwrap().to_string(), m.what.clone())).collect();
            v.sort();
            v
        };
        let want = |w: &[(&str, &str)]| -> Vec<(String, String)> {
            w.iter().map(|&(path, what)| (path.to_string(), what.to_string())).collect()
        };

        // The block limit, then the 32 MiB per file: pictures 0 and 3 of the first file are left out.
        let opts = Options { extras: Extras::Roles(Vec::new()), ..Options::default() };
        let r = rebuild(&node.analyzer, &rel, Some(&snapshot), &src, &blobs, &out.path().join("a"), &opts).unwrap();
        assert_eq!(r.written.len(), 2);
        assert_eq!(missing(&r), want(&[("01.flac", "picture 0 (too large)"), ("01.flac", "picture 3 (too large)")]));
        assert_eq!(pictures(&r, "01.flac"), data[..2]);
        assert_eq!(pictures(&r, "02.flac"), data[..2]);

        // The cover embedded counts: the second picture of each file is left out.
        let opts = Options { embed_cover: true, ..opts };
        let r = rebuild(&node.analyzer, &rel, Some(&snapshot), &src, &blobs, &out.path().join("b"), &opts).unwrap();
        let expected = [
            ("01.flac", "picture 0 (too large)"),
            ("01.flac", "picture 2 (too large)"),
            ("01.flac", "picture 3 (too large)"),
            ("02.flac", "picture 1 (too large)"),
        ];
        assert_eq!(missing(&r), want(&expected));
        assert_eq!(pictures(&r, "01.flac"), [front.clone(), data[0].clone()]);
        assert_eq!(pictures(&r, "02.flac"), [front.clone(), data[0].clone()]);

        // A cover over the block limit is not embedded, and never read.
        let mut large = rel.clone();
        large.files[0].size = 1 << 24;
        let blobs = Claims { inner: &node.blobs, claims: vec![(huge, 1 << 24), (cover.blob, 1 << 24)] };
        let r = rebuild(&node.analyzer, &large, Some(&snapshot), &src, &blobs, &out.path().join("c"), &opts).unwrap();
        assert!(missing(&r).contains(&want(&[("Front.jpg", "cover to embed (too large)")])[0]), "{:?}", r.missing);
        assert_eq!(pictures(&r, "02.flac"), data[..2]);
    }

    /// Opens tracks from `inner`, and cancels the rebuild at the first track opened.
    struct CancelOnOpen<'a> {
        inner: &'a dyn TrackAudio,
        cancel: Arc<AtomicBool>,
    }

    impl TrackAudio for CancelOnOpen<'_> {
        fn open(&self, track: &TrackShape) -> Result<Option<Box<dyn Read + '_>>> {
            self.cancel.store(true, Ordering::Relaxed);
            self.inner.open(track)
        }
    }

    /// Security review M6: a cancelled rebuild (before it starts, or while it writes) stops with an `Interrupted`
    /// error, places nothing (folder or ZIP), and removes its staging folder.
    #[test]
    fn cancel_places_nothing() {
        let node = Node::new();
        let tracks: Vec<Track> =
            (1..=3).map(|n| node.track(n, CD, &noise(60000, CD, 30 + n), Some(&format!("0{n}.flac")), true)).collect();
        let notes = node.file("notes.txt", FileRole::Other, b"notes\n");
        let rel = release(vec![cd_disc(1, tracks, DiscLayout::Tracks)], vec![notes], None);
        let src =
            PieceAudioSource { pieces: &node.pieces, decoder: &FlacPieceDecoder, outboards: Some(&node.outboards) };
        let out = tempfile::tempdir().unwrap();
        for zip in [false, true] {
            let cancel = Arc::new(AtomicBool::new(false));
            let opts = Options { zip, cancel: Some(cancel.clone()), ..Options::default() };
            let during = CancelOnOpen { inner: &src, cancel: cancel.clone() };
            for before in [true, false] {
                cancel.store(before, Ordering::Relaxed);
                let audio: &dyn TrackAudio = if before { &src } else { &during };
                let e = rebuild(&node.analyzer, &rel, None, audio, &node.blobs, out.path(), &opts).unwrap_err();
                assert!(matches!(&e, Error::Io(e) if e.kind() == io::ErrorKind::Interrupted), "{e}");
                assert!(cancel.load(Ordering::Relaxed));
                assert!(entries(out.path()).is_empty(), "{:?}", entries(out.path()));
            }
        }
        let r = rebuild(&node.analyzer, &rel, None, &src, &node.blobs, out.path(), &Options::default()).unwrap();
        assert_eq!(r.written.len(), 4);
    }

    /// Refused records and destinations, a replaced destination, and bad audio: nothing is left behind.
    #[test]
    fn refusals() {
        let node = Node::new();
        let t = node.track(1, CD, &noise(10000, CD, 4), Some("01.flac"), true);
        let rel = release(vec![cd_disc(1, vec![t.clone()], DiscLayout::Tracks)], Vec::new(), None);
        let out = tempfile::tempdir().unwrap();
        let invalid = |r: Result<Rebuilt>| matches!(r, Err(Error::Invalid(_)));

        // An existing folder is written into; an existing file with other bytes is refused, then replaced; one with
        // the same bytes is left as it is.
        fs::create_dir(out.path().join("Artist - Album")).unwrap();
        fs::write(out.path().join("Artist - Album/old"), b"x").unwrap();
        fs::write(out.path().join("Artist - Album/01.flac"), b"other").unwrap();
        let e = node.rebuild(&rel, None, out.path(), &Options::default()).unwrap_err();
        assert!(e.to_string().contains("Artist - Album/01.flac"), "{e}");
        assert_eq!(entries(&out.path().join("Artist - Album")), ["01.flac", "old"]);
        assert_eq!(fs::read(out.path().join("Artist - Album/01.flac")).unwrap(), b"other");
        let r = node.rebuild(&rel, None, out.path(), &Options { replace: true, ..Options::default() }).unwrap();
        assert_eq!((&r.written, r.unchanged.len()), (&vec!["Artist - Album/01.flac".to_string()], 0));
        assert_eq!(entries(&r.path), ["01.flac", "old"]);
        let r = node.rebuild(&rel, None, out.path(), &Options::default()).unwrap();
        assert_eq!((r.written.len(), &r.unchanged), (0, &vec!["Artist - Album/01.flac".to_string()]));
        assert_eq!(entries(out.path()), ["Artist - Album"]);
        assert_eq!(entries(&r.path), ["01.flac", "old"]);
        // A ZIP takes no choice of files or names.
        for opts in [
            Options { zip: true, tracks: vec![(1, 1)], ..Options::default() },
            Options { zip: true, name: Some(Template::parse("%track%").unwrap()), ..Options::default() },
            Options { zip: true, extras: Extras::Roles(Vec::new()), ..Options::default() },
        ] {
            assert!(invalid(node.rebuild(&rel, None, &out.path().join("z"), &opts)));
        }
        // Tracks the record does not have.
        let opts = Options { tracks: vec![(1, 2)], ..Options::default() };
        assert!(invalid(node.rebuild(&rel, None, &out.path().join("z"), &opts)));
        assert!(!out.path().join("z").exists());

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
            assert!(!dir.exists());
        }

        // A source missing a piece: the audio is missing, the rest written.
        let partial = MemPieceSource::new();
        partial.insert(t.pcm_id, TrackHolding::Partial(PieceBitmap::new(1)), HashMap::new());
        let src = PieceAudioSource { pieces: &partial, decoder: &FlacPieceDecoder, outboards: None };
        let r =
            rebuild(&node.analyzer, &rel, None, &src, &node.blobs, &out.path().join("partial"), &Options::default())
                .unwrap();
        assert!(r.written.is_empty());
        assert_eq!(r.missing, [Missing { path: "Artist - Album/01.flac".into(), what: "audio of track 1".into() }]);
    }
}
