//! Tag fixes in the import review (SPEC §12), in two steps kept apart:
//!
//! - the record's part ([`Fix::set`]): the tags the user wants go into the draft's tags snapshot, with what
//!   follows from them (release and track fields taken from the tags, personal-data findings, `as_downloaded`).
//!   This is the fix: downloads rebuild files with the snapshot's tags.
//! - the files' part ([`write_files`], at signing, only with the setting `write_tag_fixes`): the edited tags are
//!   written into the files themselves, through a temporary file beside each one (beside the ZIP for a ZIP member)
//!   that is renamed over it once every rewritten track's audio is checked to be unchanged. A file that turns out
//!   to take no tags on writing (an ID3v2 tag that would lose frames) is left as it is and marked not writable.
//!   What a signing that never ended left (the node killed before the renames) is deleted at the next signing and
//!   as the node starts ([`sweep_left`]).
//!
//! Dropping the files' part is dropping its call in `imports::Imports::sign`.
//!
//! An import of an own record ([`open_record`]) is an edit of it: the record's folder or ZIP imported again, filled
//! from the record (fields, tags, files left out), superseding it.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_audio::{analyzer, comments, source, tagwrite, ziprewrite};
use szn_model::release::{FileRole, OrigFile, TagsSnapshot};
use szn_model::{
    AudioAnalyzer, BlobStore, EmbeddedChecksum, EntryBody, EntryId, FileAnalysis, FileRef, FindingKind, PcmId,
    PublicKey, Release, ReleaseDraft, ReleaseKind, ReviewFinding, Severity, TrackSlice, version_id,
};
use szn_rip::tagedit::{self, Tag};
use szn_sys::vfs;

use crate::state::Node;

/// Whether fixes go into the files too: the setting `write_tag_fixes` as it is now (`POST /api/settings` changes it
/// at once), read at signing.
pub fn write_on(node: &Node) -> bool {
    node.settings().write_tag_fixes
}

/// One audio file of an import.
pub struct AudioFile {
    file: FileRef,
    /// The format's name, when known.
    format: Option<&'static str>,
    /// Whether tags can be written into it; `Err` says why not.
    writable: std::result::Result<(), String>,
}

/// The record an import edits.
pub struct EditOf {
    /// Its entry.
    pub entry: EntryId,
    /// Its author, who signs the new record unless told otherwise.
    pub author: PublicKey,
    release: Release,
}

/// The tag fixes of one import.
#[derive(Default)]
pub struct Fix {
    /// The tags snapshot as imported.
    base: Option<TagsSnapshot>,
    /// The audio files by release path.
    files: BTreeMap<String, AudioFile>,
    /// The whole tag list wanted, for each file given one.
    wanted: BTreeMap<String, Vec<Tag>>,
    /// The files whose tags differ from `base`.
    edited: Vec<String>,
    /// The record this import edits.
    pub edit_of: Option<EditOf>,
    /// A signing is under way: no edits meanwhile.
    pub signing: bool,
}

/// One tag in requests.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameValue {
    /// The tag's name.
    pub name: String,
    /// Its value; in `all`, an empty value takes the tag out.
    pub value: String,
}

/// The tags wanted for one file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileTags {
    /// The file's path in the release.
    pub path: String,
    /// Its whole tag list.
    pub tags: Vec<NameValue>,
}

/// `POST /api/import/{id}/tags`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TagsRequest {
    /// Files and the whole tag list wanted for each.
    #[serde(default)]
    pub files: Vec<FileTags>,
    /// One tag set on every audio file (after `files`).
    #[serde(default)]
    pub all: Option<NameValue>,
}

/// A track's path in the release.
fn track_path(r: &Release, disc: u32, n: u32) -> Option<String> {
    r.discs.iter().find(|d| d.n == disc)?.tracks.iter().find(|t| t.n == n)?.path.clone()
}

/// The audio files of a draft by release path, with whether tags can be written into each (reads every file's
/// head; a deflated ZIP member of an APEv2 format is unpacked).
pub fn audio_files(node: &Node, d: &ReleaseDraft) -> BTreeMap<String, AudioFile> {
    let mut out = BTreeMap::new();
    for t in &d.tracks {
        let Some(path) = track_path(&d.release, t.disc, t.n) else { continue };
        if out.contains_key(&path) {
            continue;
        }
        let format = analyzer::detect(&t.file).ok().flatten().map(|k| k.name());
        let writable = tagwrite::writable(&node.analyzer, &t.file);
        out.insert(path, AudioFile { file: t.file.clone(), format, writable });
    }
    out
}

/// The record `text` names (one of the node's releases), the folder or ZIP holding its files (`path`, or where the
/// library finds its tracks), and its fields as `set` edits, with `supersedes` naming it.
pub fn open_record(
    node: &Node,
    text: &str,
    path: Option<&Path>,
) -> Result<(EditOf, PathBuf, BTreeMap<String, String>)> {
    let entry = crate::resolve::own_release(node, text)?;
    let e = crate::show::valid_entry(node, &entry)?.ok_or_else(|| anyhow!("{text} is not a valid entry"))?;
    let EntryBody::Release(release) = e.body else { bail!("{text} is not a release") };
    let path = match path {
        Some(p) => szn_sys::path::canonical(p).with_context(|| format!("{}", p.display()))?,
        None => record_path(node, &release)?,
    };
    let set = record_fields(&release, &entry);
    Ok((EditOf { entry, author: e.author, release: *release }, path, set))
}

/// The folder or ZIP where the library holds most of a record's tracks.
fn record_path(node: &Node, r: &Release) -> Result<PathBuf> {
    let mut votes: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for t in r.discs.iter().flat_map(|d| &d.tracks) {
        let Some(rel) = &t.path else { continue };
        let mut seen = BTreeSet::new();
        for (f, _) in node.store.locations(&t.pcm_id, false)? {
            let root = match f {
                FileRef::ZipMember { zip, .. } => zip,
                FileRef::Path(p) if p.ends_with(rel) => {
                    let mut root = p;
                    for _ in Path::new(rel).components() {
                        root.pop();
                    }
                    root
                }
                FileRef::Path(_) => continue,
            };
            if seen.insert(root.clone()) {
                *votes.entry(root).or_default() += 1;
            }
        }
    }
    let best = votes.into_iter().filter(|(p, _)| vfs::exists(p)).max_by_key(|(_, n)| *n);
    best.map(|(p, _)| p).ok_or_else(|| {
        anyhow!("the files of this record are not in a library folder: give the folder or ZIP holding them (path)")
    })
}

/// A record's fields as [`crate::imports::Edit::set`] edits (empty for an absent optional field).
fn record_fields(r: &Release, entry: &EntryId) -> BTreeMap<String, String> {
    let o = |v: &Option<String>| v.clone().unwrap_or_default();
    let mut s: BTreeMap<String, String> = [
        ("title", r.title.clone()),
        ("artist", r.artist.clone()),
        ("title_latin", o(&r.title_latin)),
        ("artist_latin", o(&r.artist_latin)),
        ("catalog", o(&r.catalog)),
        ("event", o(&r.event)),
        ("label", o(&r.label)),
        ("date", o(&r.date)),
        ("comment", o(&r.comment)),
        ("ripper", o(&r.claimed_ripper)),
        ("folder", r.folder.clone()),
        ("mb_release", o(&r.ids.as_ref().and_then(|i| i.mb_release.clone()))),
        ("mb_release_group", o(&r.ids.as_ref().and_then(|i| i.mb_release_group.clone()))),
        ("vgmdb", o(&r.ids.as_ref().and_then(|i| i.vgmdb.clone()))),
        ("supersedes", entry.to_hex()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    let kind = match r.kind {
        ReleaseKind::Cd => "cd",
        ReleaseKind::Digital => "digital",
        ReleaseKind::Vinyl => "vinyl",
        ReleaseKind::Cassette => "cassette",
        ReleaseKind::Other => "other",
    };
    s.insert("kind".into(), kind.into());
    if let Some(d) = &r.digital {
        s.insert("store".into(), d.store.clone());
        s.insert("url".into(), o(&d.url));
        s.insert("as_downloaded".into(), d.as_downloaded.to_string());
    }
    s
}

/// A record's tags snapshot, if the node holds it.
fn record_tags(node: &Node, r: &Release) -> Result<Option<TagsSnapshot>> {
    let Some(f) = r.files.iter().find(|f| f.role == FileRole::Tags) else { return Ok(None) };
    match node.blobs.get(&f.blob)? {
        Some(b) => Ok(Some(TagsSnapshot::from_cbor(&b).map_err(|e| anyhow!("the record's tags snapshot: {e}"))?)),
        None => Ok(None),
    }
}

impl Fix {
    /// The draft is ready: keeps its snapshot as imported and its audio files. For an edit of a record, gives the
    /// draft the record's tags and leaves out the files the record left out.
    pub fn ready(
        &mut self,
        node: &Node,
        d: &mut ReleaseDraft,
        dropped: &mut BTreeSet<String>,
        files: BTreeMap<String, AudioFile>,
    ) -> Result<()> {
        self.base = d.tags.clone();
        self.files = files;
        let Some(rec) = &self.edit_of else { return Ok(()) };
        let kept: BTreeSet<&str> = rec.release.files.iter().filter_map(|f| f.path.as_deref()).collect();
        for f in &d.release.files {
            if let Some(p) = &f.path
                && !kept.contains(p.as_str())
            {
                dropped.insert(p.clone());
            }
        }
        if version_id(&d.release) != version_id(&rec.release) {
            d.findings.push(ReviewFinding {
                severity: Severity::Warning,
                kind: FindingKind::Other,
                file: None,
                span: None,
                message: "The audio here is not the audio of the record being edited: the new record is of another \
                          version"
                    .into(),
            });
        }
        let (Some(base), Some(tags)) = (&self.base, record_tags(node, &rec.release)?) else { return Ok(()) };
        let wanted: BTreeMap<String, Vec<Tag>> = tags
            .files
            .iter()
            .filter_map(|f| {
                let p = f.path.clone()?;
                base.files.iter().any(|b| b.path.as_ref() == Some(&p)).then(|| (p, tagedit::shown(f)))
            })
            .collect();
        self.edited = tagedit::apply(d, base, &wanted).map_err(|e| anyhow!("the record's tags: {e}"))?;
        self.wanted = wanted;
        Ok(())
    }

    /// The tags of every audio file for the review.
    pub fn view(&self, d: &ReleaseDraft, write_on: bool) -> Value {
        let Some(tags) = &d.tags else { return json!({ "files": [], "write_tag_fixes": write_on }) };
        let files: Vec<Value> = tags
            .files
            .iter()
            .map(|f| {
                let path = f.path.clone().unwrap_or_default();
                let audio = self.files.get(&path);
                let tracks: Vec<(u32, u32)> = d
                    .tracks
                    .iter()
                    .filter(|t| track_path(&d.release, t.disc, t.n).as_deref() == Some(path.as_str()))
                    .map(|t| (t.disc, t.n))
                    .collect();
                // A track file is its track; an image holds several.
                let (disc, n) = match tracks[..] {
                    [(disc, n)] => (Some(disc), Some(n)),
                    _ => (f.disc, f.n),
                };
                let why = match audio.map(|a| &a.writable) {
                    Some(Ok(())) => None,
                    Some(Err(e)) => Some(e.clone()),
                    None => Some("This file is not known to the import.".to_owned()),
                };
                json!({
                    "path": f.path, "disc": disc, "n": n,
                    "format": audio.and_then(|a| a.format),
                    "tags": tagedit::shown(f).into_iter().map(|t| json!({ "name": t.name, "value": t.value }))
                        .collect::<Vec<_>>(),
                    "pictures": f.pictures.iter().map(|p| json!({
                        "type": p.picture_type, "mime": p.mime, "width": p.width, "height": p.height,
                        "blob": p.blob.to_hex(),
                    })).collect::<Vec<_>>(),
                    "writable": why.is_none(),
                    "why": why,
                    "edited": self.edited.contains(&path),
                    "image": tracks.len() > 1,
                    "tracks": tracks.iter().map(|(disc, n)| json!({ "disc": disc, "n": n })).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({ "files": files, "write_tag_fixes": write_on })
    }

    /// The paths whose tags differ from the files' as imported.
    pub fn edited(&self) -> &[String] {
        &self.edited
    }

    /// Marks files found on writing to take no tags, each with why.
    pub fn not_writable(&mut self, files: &[(String, String)]) {
        for (path, why) in files {
            if let Some(a) = self.files.get_mut(path) {
                a.writable = Err(why.clone());
            }
        }
    }

    /// Sets the tags wanted (all of `req` or, on an error, none of it) and makes the draft's snapshot carry them.
    pub fn set(&mut self, d: &mut ReleaseDraft, req: &TagsRequest) -> Result<()> {
        let base = self.base.as_ref().ok_or_else(|| anyhow!("this release has no tags to edit"))?;
        let mut wanted = self.wanted.clone();
        let current = |wanted: &BTreeMap<String, Vec<Tag>>, path: &str| -> Option<Vec<Tag>> {
            wanted
                .get(path)
                .cloned()
                .or_else(|| base.files.iter().find(|f| f.path.as_deref() == Some(path)).map(tagedit::shown))
        };
        for f in &req.files {
            wanted.insert(f.path.clone(), f.tags.iter().map(|t| Tag::new(&t.name, &t.value)).collect());
        }
        if let Some(all) = &req.all {
            if all.name.trim().is_empty() {
                bail!("a tag needs a name");
            }
            for path in base.files.iter().filter_map(|f| f.path.clone()) {
                let list = current(&wanted, &path).unwrap_or_default();
                wanted.insert(path, tagedit::set_one(&list, &all.name, &all.value));
            }
        }
        let mut copy = d.clone();
        let edited = tagedit::apply(&mut copy, base, &wanted).map_err(|e| anyhow!(e))?;
        *d = copy;
        self.wanted = wanted;
        self.edited = edited;
        Ok(())
    }

    /// What signing writes into the files: every edited file whose format takes tags, with the comments it has as
    /// imported, the comments wanted and the tracks cut from it.
    pub fn plan(&self, d: &ReleaseDraft) -> Vec<Planned> {
        let (Some(base), Some(now)) = (&self.base, &d.tags) else { return Vec::new() };
        let comments = |s: &TagsSnapshot, p: &str| {
            s.files.iter().find(|f| f.path.as_deref() == Some(p)).map(|f| f.comments.clone()).unwrap_or_default()
        };
        self.edited
            .iter()
            .filter_map(|path| {
                let a = self.files.get(path)?;
                a.writable.as_ref().ok()?;
                let tracks = d
                    .tracks
                    .iter()
                    .filter(|t| track_path(&d.release, t.disc, t.n).as_deref() == Some(path.as_str()))
                    .map(|t| {
                        let (start, end) = t.frames.map_or((0, None), |(a, b)| (a, Some(b)));
                        (TrackSlice { start, end, cd: false, ar_position: None }, t.facts.pcm_id)
                    })
                    .collect();
                Some(Planned {
                    path: path.clone(),
                    file: a.file.clone(),
                    base: comments(base, path),
                    want: comments(now, path),
                    tracks,
                })
            })
            .collect()
    }
}

/// A file to write at signing.
pub struct Planned {
    /// Its path in the release.
    pub path: String,
    file: FileRef,
    /// Its comments as imported.
    base: Vec<Vec<u8>>,
    /// The comments wanted.
    want: Vec<Vec<u8>>,
    /// The tracks cut from it and their PCM hashes.
    tracks: Vec<(TrackSlice, PcmId)>,
}

/// A rewritten copy waiting to be renamed over its original.
struct Staged {
    temp: PathBuf,
    target: PathBuf,
}

/// A name for a temporary file beside `p`, hidden from library scans: `.<name>.<8 hex digits>.szn-tmp`, the file's
/// name cut short at a character so that the whole stays within the 255 bytes most file systems take.
fn temp_beside(p: &Path) -> Result<PathBuf> {
    let name = p.file_name().ok_or_else(|| anyhow!("{} is not a file", p.display()))?.to_string_lossy();
    // 18 bytes go round it: `.`, then `.` and 8 hex digits, then `.szn-tmp`.
    let mut cut = name.len().min(255 - 18);
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    Ok(p.with_file_name(format!(".{}.{}.szn-tmp", &name[..cut], crate::state::random_hex(4)?)))
}

/// Checks a rewritten copy's audio against the tracks of the import.
fn check_audio(p: &Planned, a: &FileAnalysis) -> Result<()> {
    if a.checksum == EmbeddedChecksum::Mismatch {
        bail!("{}: after writing its tags, the file's own checksum no longer matches its audio", p.path);
    }
    if a.tracks.len() != p.tracks.len() {
        bail!("{}: after writing its tags, the file no longer holds its tracks", p.path);
    }
    for ((_, want), got) in p.tracks.iter().zip(&a.tracks) {
        if *want != got.pcm_id {
            bail!(
                "{}: writing its tags would change its audio (PCM hash {} became {})",
                p.path,
                want.to_hex(),
                got.pcm_id.to_hex()
            );
        }
    }
    Ok(())
}

/// Whether the file still has the tags it was imported with (`Ok(true)`), already has the ones wanted
/// (`Ok(false)`: an earlier signing wrote them), or neither (an error).
fn needs_write(node: &Node, p: &Planned) -> Result<bool> {
    tags_state(p, &analyzer::read_tags(&node.analyzer, &p.file)?.file.comments)
}

/// [`needs_write`] for a file whose comments are now `now`. The values of each name count, not the order of the
/// names: a file written reads back with the names written anew where its format puts them (lofty puts a new ID3v2
/// frame or MP4 atom last).
fn tags_state(p: &Planned, now: &[Vec<u8>]) -> Result<bool> {
    if comments::same_values(now, &p.want) {
        Ok(false)
    } else if comments::same_values(now, &p.base) {
        Ok(true)
    } else {
        bail!("{}: its tags changed since the import; import it again", p.path)
    }
}

/// What [`write_files`] did.
#[derive(Default)]
pub struct Written {
    /// The new `orig` of each file written (or found written by an earlier signing), by release path.
    pub origs: Vec<(String, OrigFile)>,
    /// The files found on writing to take no tags, left as they are, and why.
    pub not_writable: Vec<(String, String)>,
}

/// Writes the planned fixes into the files: each one into a copy beside it (beside the ZIP, which is rewritten with
/// the fixed members), whose audio is checked against the import; once every copy is checked, the copies are renamed
/// over the originals. Nothing is renamed when anything fails.
pub fn write_files(node: &Node, plans: &[Planned]) -> Result<Written> {
    let tmp = node.paths.tmp();
    sweep(&tmp);
    // Dropped on every way out: the copies not renamed and the work folder go with it.
    let mut journal = Journal::new(&tmp)?;
    let mut staged = Vec::new();
    let done = stage(node, plans, &mut journal, &mut staged)?;
    for s in &staged {
        vfs::rename(&s.temp, &s.target).map_err(|e| anyhow!("{}: {e}", s.target.display()))?;
    }
    Ok(done)
}

/// The signings under way in this process, by their journal's id: [`sweep`] leaves their files alone.
static LIVE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// What one signing leaves should it never end (the daemon killed, the power cut): its work folder
/// `tmp/tagfix-<id>` and its hidden copies beside the files, each listed in `tmp/tagfix-<id>.pending` before it is
/// made. When the signing ends, the copies not renamed over their files are deleted, then the list and the work
/// folder; [`sweep_left`] deletes those of a signing that did not end.
struct Journal {
    id: String,
    tmp: PathBuf,
    list: Option<fs::File>,
    temps: Vec<PathBuf>,
}

impl Journal {
    fn new(tmp: &Path) -> Result<Journal> {
        let id = crate::state::random_hex(8)?;
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).insert(id.clone());
        let mut j = Journal { id, tmp: tmp.to_path_buf(), list: None, temps: Vec::new() };
        #[allow(clippy::disallowed_methods, reason = "in the data folder")]
        let list = fs::File::create_new(j.list_path())?;
        j.list = Some(list);
        Ok(j)
    }

    /// The work folder, made when needed.
    fn work(&self) -> PathBuf {
        self.tmp.join(format!("tagfix-{}", self.id))
    }

    fn list_path(&self) -> PathBuf {
        self.tmp.join(format!("tagfix-{}.pending", self.id))
    }

    /// Lists a hidden copy before it is made.
    fn add(&mut self, temp: &Path) -> Result<()> {
        let list = self.list.as_mut().ok_or_else(|| anyhow!("the list of hidden copies is not open"))?;
        list.write_all(format!("{}\n", hex::encode(szn_sys::path::to_bytes(temp.as_os_str()))).as_bytes())?;
        list.sync_data()?;
        self.temps.push(temp.to_path_buf());
        Ok(())
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        #[allow(clippy::disallowed_methods, reason = "the work folder, in the data folder")]
        let _ = fs::remove_dir_all(self.work());
        // The copies renamed over their files are not there any more. Every copy is tried.
        let mut all = true;
        for t in &self.temps {
            all &= remove_temp(t);
        }
        if all {
            self.list = None;
            #[allow(clippy::disallowed_methods, reason = "in the data folder")]
            let _ = fs::remove_file(self.list_path());
        }
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.id);
    }
}

/// Deletes a hidden copy if it is there; `false` when it is there and could not be deleted.
fn remove_temp(t: &Path) -> bool {
    match vfs::remove_file(t) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}

/// Whether a path has the form of a hidden copy: `.<name>.<8 hex digits>.szn-tmp`.
fn is_temp(p: &Path) -> bool {
    let Some(name) = p.file_name() else { return false };
    let b = szn_sys::path::to_bytes(name);
    let Some(rest) = b.strip_suffix(b".szn-tmp") else { return false };
    b.first() == Some(&b'.')
        && rest.len() > 10
        && rest[rest.len() - 9] == b'.'
        && rest[rest.len() - 8..].iter().all(u8::is_ascii_hexdigit)
}

/// Deletes what the signings of an earlier run of the node left (see [`Journal`]); called as the node starts.
pub fn sweep_left(node: &Node) {
    sweep(&node.paths.tmp());
}

/// Deletes what signings that never ended left in the node's `tmp` folder: their work folders, the hidden copies
/// their lists name (only paths of that form, each on a whole line), then the lists. Signings under way in this
/// process are left alone.
fn sweep(tmp: &Path) {
    // Held throughout: a signing that starts meanwhile waits to be listed.
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    #[allow(clippy::disallowed_methods, reason = "the node's tmp folder")]
    let Ok(entries) = fs::read_dir(tmp) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("tagfix-")) else { continue };
        let (id, is_list) = rest.strip_suffix(".pending").map_or((rest, false), |id| (id, true));
        if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) || live.contains(id) {
            continue;
        }
        let path = e.path();
        if !is_list {
            #[allow(clippy::disallowed_methods, reason = "a work folder, in the node's tmp folder")]
            let _ = fs::remove_dir_all(&path);
            continue;
        }
        #[allow(clippy::disallowed_methods, reason = "the node's tmp folder")]
        let Ok(text) = fs::read(&path) else { continue };
        let mut all = true;
        // A line cut short by the end of the run has no newline.
        for line in text.split_inclusive(|&b| b == b'\n').filter_map(|l| l.strip_suffix(b"\n")) {
            let Ok(bytes) = hex::decode(line) else { continue };
            let t = szn_sys::path::from_bytes(&bytes);
            if is_temp(&t) {
                all &= remove_temp(&t);
            }
        }
        if all {
            #[allow(clippy::disallowed_methods, reason = "the node's tmp folder")]
            let _ = fs::remove_file(&path);
        }
    }
}

fn stage(node: &Node, plans: &[Planned], journal: &mut Journal, staged: &mut Vec<Staged>) -> Result<Written> {
    let work = &journal.work();
    let mut done = Written::default();
    let mut zips: BTreeMap<PathBuf, Vec<(&Planned, Vec<u8>)>> = BTreeMap::new();
    for p in plans {
        let write = needs_write(node, p)?;
        match &p.file {
            FileRef::Path(src) if write => {
                let temp = temp_beside(src)?;
                journal.add(&temp)?;
                if let tagwrite::Written::NotWritable(why) =
                    tagwrite::write(&node.analyzer, src, &temp, &p.want).with_context(|| p.path.clone())?
                {
                    done.not_writable.push((p.path.clone(), why));
                    continue;
                }
                staged.push(Staged { temp: temp.clone(), target: src.clone() });
                vfs::copy_permissions(src, &temp)?;
                done.origs.push((p.path.clone(), analyze(node, p, &FileRef::Path(temp))?));
            }
            FileRef::ZipMember { zip, raw_name } if write => {
                zips.entry(zip.clone()).or_default().push((p, raw_name.clone()));
            }
            file => done.origs.push((p.path.clone(), analyze(node, p, file)?)),
        }
    }
    for (zip, members) in zips {
        #[allow(clippy::disallowed_methods, reason = "the work folder, in the data folder")]
        fs::create_dir_all(work)?;
        let mut replace = Vec::new();
        for (i, (p, raw)) in members.into_iter().enumerate() {
            let ext = Path::new(&source::show_raw(&raw)).extension().map(|e| e.to_string_lossy().into_owned());
            let name = |what: &str| work.join(format!("{i}-{what}.{}", ext.as_deref().unwrap_or("bin")));
            let (local, fixed) = (name("member"), name("fixed"));
            source::read_with(&p.file, |r| {
                #[allow(clippy::disallowed_methods, reason = "the work folder, in the data folder")]
                std::io::copy(r, &mut fs::File::create(&local)?)?;
                Ok(())
            })?;
            if let tagwrite::Written::NotWritable(why) =
                tagwrite::write(&node.analyzer, &local, &fixed, &p.want).with_context(|| p.path.clone())?
            {
                done.not_writable.push((p.path.clone(), why));
                continue;
            }
            done.origs.push((p.path.clone(), analyze(node, p, &FileRef::Path(fixed.clone()))?));
            replace.push((raw, fixed));
        }
        if replace.is_empty() {
            continue;
        }
        let temp = temp_beside(&zip)?;
        journal.add(&temp)?;
        staged.push(Staged { temp: temp.clone(), target: zip.clone() });
        ziprewrite::rewrite(&zip, &temp, &replace).with_context(|| zip.display().to_string())?;
        vfs::copy_permissions(&zip, &temp)?;
        ziprewrite::check(&temp, &replace).with_context(|| zip.display().to_string())?;
    }
    Ok(done)
}

/// Decodes a file (a rewritten copy) and checks its audio; answers its `orig`.
fn analyze(node: &Node, p: &Planned, file: &FileRef) -> Result<OrigFile> {
    let slices: Vec<TrackSlice> = p.tracks.iter().map(|(s, _)| *s).collect();
    let a = node.analyzer.analyze(file, &slices).with_context(|| p.path.clone())?;
    check_audio(p, &a)?;
    Ok(a.orig)
}

/// Gives the tracks of each rewritten file its new `orig`.
pub fn set_orig(release: &mut Release, origs: &[(String, OrigFile)]) {
    for t in release.discs.iter_mut().flat_map(|d| &mut d.tracks) {
        if let Some((_, o)) = origs.iter().find(|(p, _)| t.path.as_ref() == Some(p)) {
            t.orig = Some(*o);
        }
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "a test's own temporary folder")]
mod tests {
    use super::*;

    // DATA-17: a fixed file reads back with the names written anew last (lofty puts a new ID3v2 frame or MP4 atom
    // at the end), not in the order the record's comments have them; it is still the file an earlier signing wrote.
    #[test]
    fn a_file_written_earlier_reads_as_written_in_any_order_of_names() {
        let c = |s: &str| s.as_bytes().to_vec();
        let p = Planned {
            path: "t.wav".into(),
            file: FileRef::Path("t.wav".into()),
            base: vec![c("TITLE=Song"), c("ARTIST=Old"), c("ALBUM=Album")],
            want: vec![c("TITLE=Song"), c("ARTIST=New"), c("ALBUM=Album")],
            tracks: Vec::new(),
        };
        assert!(!tags_state(&p, &[c("TITLE=Song"), c("ALBUM=Album"), c("ARTIST=New")]).unwrap());
        assert!(tags_state(&p, &[c("ALBUM=Album"), c("TITLE=Song"), c("ARTIST=Old")]).unwrap());
        assert!(tags_state(&p, &[c("TITLE=Song"), c("ARTIST=Other"), c("ALBUM=Album")]).is_err());
        // The values of one name keep their order.
        let two = Planned { want: vec![c("ARTIST=A"), c("ARTIST=B")], ..p };
        assert!(tags_state(&two, &[c("ARTIST=B"), c("ARTIST=A")]).is_err());
    }

    /// A new node in `dir`, as the integration tests make one.
    fn node_in(dir: &Path) -> std::sync::Arc<Node> {
        use crate::state::{self, Paths, RootSource};
        let data = dir.join("data");
        state::init(&Paths::new(&data), RootSource::New { out: dir.join("root.key"), passphrase: None }, None).unwrap();
        let config = data.join("config.toml");
        fs::write(&config, "accuraterip = false\nmdns = false\nupnp = false\nwatch = false\n").unwrap();
        Node::open(Paths::new(&data), crate::config::Config::load(&config).unwrap(), config).unwrap()
    }

    /// A WAV file (2 channels, 44100 Hz, 16 bits) of a tenth of a second, its title in RIFF INFO.
    fn wav(title: &str) -> Vec<u8> {
        let chunk = |id: &[u8], d: &[u8]| {
            let mut c = [id, &(d.len() as u32).to_le_bytes(), d].concat();
            if d.len() % 2 == 1 {
                c.push(0);
            }
            c
        };
        let fmt = [1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0];
        let pcm: Vec<u8> = (0..8820u32).flat_map(|i| (((i * 7919) % 20000) as i16 - 10000).to_le_bytes()).collect();
        let info = chunk(b"LIST", &[&b"INFO"[..], &chunk(b"INAM", &[title.as_bytes(), b"\0"].concat())].concat());
        let body = [&b"WAVE"[..], &chunk(b"fmt ", &fmt), &info, &chunk(b"data", &pcm)].concat();
        [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()
    }

    // A copy whose audio would not be the import's is not renamed over the file: the file keeps its bytes, and no
    // copy or work folder is left.
    #[test]
    fn a_copy_whose_audio_differs_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let node = node_in(dir.path());
        let music = dir.path().join("music");
        fs::create_dir_all(&music).unwrap();
        let src = music.join("t.wav");
        let bytes = wav("Old");
        fs::write(&src, &bytes).unwrap();
        let file = FileRef::Path(src.clone());
        let slice = TrackSlice { start: 0, end: None, cd: false, ar_position: None };
        let pcm = node.analyzer.analyze(&file, &[slice]).unwrap().tracks[0].pcm_id;
        let base = analyzer::read_tags(&node.analyzer, &file).unwrap().file.comments;
        let want = comments::replace(&base, &[("TITLE".into(), vec![b"New".to_vec()])]);
        let plan = |pcm: PcmId| Planned {
            path: "t.wav".into(),
            file: file.clone(),
            base: base.clone(),
            want: want.clone(),
            tracks: vec![(slice, pcm)],
        };
        let left = || {
            let names = |d: PathBuf| -> Vec<String> {
                let entries = fs::read_dir(d).into_iter().flatten().flatten();
                entries.map(|e| e.file_name().to_string_lossy().into_owned()).collect()
            };
            let mut all = names(music.clone());
            all.extend(names(node.paths.tmp()).into_iter().filter(|n| n.starts_with("tagfix-")));
            all
        };
        let mut wrong = pcm.0;
        wrong[0] ^= 1;
        let e = write_files(&node, &[plan(PcmId(wrong))]).err().expect("a copy of other audio is refused").to_string();
        assert!(e.contains("would change its audio"), "{e}");
        assert_eq!(fs::read(&src).unwrap(), bytes);
        assert_eq!(left(), ["t.wav"]);
        // With the import's hash, the copy is renamed over the file.
        let done = write_files(&node, &[plan(pcm)]).unwrap();
        assert_eq!((done.origs.len(), done.not_writable.len()), (1, 0));
        let now = analyzer::read_tags(&node.analyzer, &file).unwrap().file.comments;
        assert!(comments::same_values(&now, &want), "{now:?}");
        assert_eq!(left(), ["t.wav"]);
    }

    // DATA-40: the hidden copy's name adds 18 bytes to the file's; a file name near the 255-byte limit of most file
    // systems would make a copy that cannot be created.
    #[test]
    fn temp_name_fits_in_255_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(format!("{}.flac", "\u{3042}".repeat(80)));
        vfs::create_new(&p).unwrap();
        let t = temp_beside(&p).unwrap();
        let n = t.file_name().unwrap().to_str().unwrap();
        assert!(n.len() <= 255 && n.starts_with(".\u{3042}") && n.ends_with(".szn-tmp"), "{} bytes: {n}", n.len());
        vfs::create_new(&t).unwrap();
        let short = temp_beside(&dir.path().join("a.flac")).unwrap();
        let n = short.file_name().unwrap().to_str().unwrap();
        assert!(n.starts_with(".a.flac.") && n.len() == ".a.flac.".len() + 8 + ".szn-tmp".len(), "{n}");
    }

    // DATA-29: a signing that never ended (the daemon killed between making the hidden copies and renaming them)
    // left its copies beside the files and its work folder in `tmp`, and nothing deleted them.
    #[test]
    fn sweep_deletes_what_an_ended_run_left() {
        let dir = tempfile::tempdir().unwrap();
        let (tmp, music) = (dir.path().join("tmp"), dir.path().join("music"));
        fs::create_dir_all(&tmp).unwrap();
        fs::create_dir_all(&music).unwrap();
        let put = |p: &Path| fs::write(p, b"x").unwrap();
        let line = |p: &Path| format!("{}\n", hex::encode(szn_sys::path::to_bytes(p.as_os_str())));
        let left = music.join(".a.flac.0123abcd.szn-tmp");
        let unlisted = music.join(".b.flac.89abcdef.szn-tmp");
        let not_temp = music.join("a.flac");
        let cut = music.join(".c.flac.00112233.szn-tmp");
        for p in [&left, &unlisted, &not_temp, &cut] {
            put(p);
        }
        let id = "00112233aabbccdd";
        let list = tmp.join(format!("tagfix-{id}.pending"));
        // The last line was cut short by the crash.
        let cut_line = line(&cut);
        fs::write(&list, [line(&left), line(&not_temp), cut_line[..cut_line.len() - 1].to_owned()].concat()).unwrap();
        let work = tmp.join(format!("tagfix-{id}"));
        fs::create_dir_all(&work).unwrap();
        put(&work.join("0-member.flac"));
        let other = tmp.join("ffmpeg-123.wav");
        put(&other);
        // A signing under way.
        let mut j = Journal::new(&tmp).unwrap();
        let live = music.join(".d.flac.44556677.szn-tmp");
        j.add(&live).unwrap();
        put(&live);
        fs::create_dir_all(j.work()).unwrap();

        sweep(&tmp);
        assert!(!left.exists() && !list.exists() && !work.exists());
        assert!(unlisted.exists() && not_temp.exists() && cut.exists() && other.exists());
        assert!(live.exists() && j.work().exists() && j.list_path().exists());
        // A signing that ends deletes its copies not renamed, its list and its work folder.
        let (work, list) = (j.work(), j.list_path());
        drop(j);
        assert!(!live.exists() && !work.exists() && !list.exists());
    }
}
