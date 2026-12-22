//! Import with review (SPEC §12): a folder or ZIP becomes a draft (szn-rip's importer, run in the background), the
//! user reviews every file, the log and the tags snapshot with what looks personal highlighted, drops files or
//! edits record fields and tags, then signs. The audio and the log bytes are never changed; tag fixes go into the
//! record's tags snapshot and, with the setting `write_tag_fixes`, into the files' tags ([`crate::tagfix`]). An
//! import of one of the node's own records is an edit of it, signed as a record superseding it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::validity::check_release;
use szn_model::{
    AudioAnalyzer, BlobSource, BlobStore, Digital, EntryBody, EntryId, FileRef, FileRole, FindingKind, GroupId,
    ReleaseDraft, ReleaseIds, ReleaseKind, ReviewFinding, Severity, version_id,
};
use szn_store::LibraryRoot;

use crate::state::Node;
use crate::views;

/// Blobs up to this size always go into the store (they travel with feeds, SPEC §9); larger ones are served from
/// the library when the release lies in a library folder.
pub const SMALL_BLOB: u64 = 1 << 20;

/// Options of `szn import`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    /// The release folder or ZIP (with `record`: where the record's files are, when not where the library has them).
    #[serde(default)]
    pub path: PathBuf,
    /// An own record to edit: its folder or ZIP imported again, filled from it, superseding it.
    #[serde(default)]
    pub record: Option<String>,
    /// Field edits applied when the draft is ready (as [`Edit::set`]).
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    /// Files dropped when the draft is ready.
    #[serde(default)]
    pub drop: Vec<String>,
}

/// Changes to a draft before signing.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// Release paths to drop (a folder drops everything below it).
    #[serde(default)]
    pub drop: Vec<String>,
    /// Dropped paths to take back.
    #[serde(default)]
    pub undrop: Vec<String>,
    /// Record fields to set; an empty value removes an optional field. Names: `title`, `artist`, `title_latin`,
    /// `artist_latin`, `catalog`, `event`, `label`, `date`, `comment`, `ripper`, `folder`, `kind`, `store`, `url`,
    /// `as_downloaded`, `mb_release`, `mb_release_group`, `vgmdb`, `supersedes` (an entry ID).
    #[serde(default)]
    pub set: BTreeMap<String, String>,
}

enum State {
    Running,
    Ready,
    Failed(String),
    Signed(EntryId),
}

struct Job {
    path: PathBuf,
    state: State,
    draft: Option<ReleaseDraft>,
    dropped: BTreeSet<String>,
    texts: BTreeMap<String, Vec<String>>,
    pending: Option<Edit>,
    started: u64,
    fix: crate::tagfix::Fix,
}

/// The node's import jobs.
#[derive(Default)]
pub struct Imports {
    next: AtomicU64,
    jobs: Mutex<HashMap<u64, Job>>,
}

fn file_text(f: &FileRef) -> String {
    match f {
        FileRef::Path(p) => p.display().to_string(),
        FileRef::ZipMember { zip, raw_name } => {
            format!("{}:{}", zip.display(), szn_audio::source::show_raw(raw_name))
        }
    }
}

/// The bytes of a draft blob.
pub fn blob_bytes(analyzer: &dyn AudioAnalyzer, src: &BlobSource) -> Result<Vec<u8>> {
    Ok(match src {
        BlobSource::Made(v) => v.clone(),
        BlobSource::File(f) => szn_audio::source::read_with(f, |r| {
            let mut v = Vec::new();
            r.read_to_end(&mut v)?;
            Ok(v)
        })?,
        BlobSource::Embedded { file, index } => analyzer.embedded_picture(file, *index)?,
    })
}

/// The decoded lines of the release's logs, cues and playlists, as the importer scanned them.
fn texts(analyzer: &dyn AudioAnalyzer, d: &ReleaseDraft) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for f in &d.release.files {
        let (Some(path), true) = (&f.path, matches!(f.role, FileRole::Log | FileRole::Cue | FileRole::Playlist)) else {
            continue;
        };
        let Some(b) = d.blobs.iter().find(|b| b.hash == f.blob) else { continue };
        let Ok(bytes) = blob_bytes(analyzer, &b.source) else { continue };
        let text = if f.role == FileRole::Log {
            szn_rip::log::parse(&bytes).decoded.text
        } else {
            szn_rip::text::decode_prefer_sjis(&bytes).text
        };
        out.insert(path.clone(), szn_rip::text::lines(&text).into_iter().map(|(_, l)| l.to_owned()).collect());
    }
    out
}

fn dropped_by(dropped: &BTreeSet<String>, path: &str) -> bool {
    dropped.iter().any(|d| path == d || path.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('/')))
}

fn opt(v: &str) -> Option<String> {
    (!v.is_empty()).then(|| v.to_owned())
}

/// Applies field edits to a draft's release.
fn apply_set(node: &Node, d: &mut ReleaseDraft, set: &BTreeMap<String, String>) -> Result<()> {
    let r = &mut d.release;
    for (k, v) in set {
        match k.as_str() {
            "title" | "artist" if v.is_empty() => bail!("{k} cannot be empty"),
            "title" => r.title = v.clone(),
            "artist" => r.artist = v.clone(),
            "title_latin" => r.title_latin = opt(v),
            "artist_latin" => r.artist_latin = opt(v),
            "catalog" => r.catalog = opt(v),
            "event" => r.event = opt(v),
            "label" => r.label = opt(v),
            "date" => r.date = opt(v),
            "comment" => r.comment = opt(v),
            "ripper" => r.claimed_ripper = opt(v),
            "folder" => {
                szn_model::check_component(v).map_err(|e| anyhow!("folder: {e:?}"))?;
                r.folder = v.clone();
            }
            "kind" => {
                let kind = match v.as_str() {
                    "digital" => ReleaseKind::Digital,
                    "vinyl" => ReleaseKind::Vinyl,
                    "cassette" => ReleaseKind::Cassette,
                    "other" => ReleaseKind::Other,
                    "cd" => ReleaseKind::Cd,
                    _ => bail!("unknown kind {v}"),
                };
                if (kind == ReleaseKind::Cd) != r.discs.iter().all(|d| d.cd.is_some()) {
                    bail!("kind cd needs a TOC on every disc, and only a cd release has one");
                }
                r.kind = kind;
                if kind != ReleaseKind::Digital {
                    r.digital = None;
                } else if r.digital.is_none() {
                    r.digital = Some(Digital { store: String::new(), url: None, as_downloaded: false });
                }
            }
            "store" | "url" | "as_downloaded" => {
                if r.discs.iter().any(|d| d.cd.is_some()) {
                    bail!("a release with a CD TOC cannot be digital");
                }
                r.kind = ReleaseKind::Digital;
                let dg = r.digital.get_or_insert(Digital { store: String::new(), url: None, as_downloaded: false });
                match k.as_str() {
                    "store" => dg.store = v.clone(),
                    "url" => dg.url = opt(v),
                    _ => {
                        dg.as_downloaded = match v.as_str() {
                            "true" | "yes" | "1" => true,
                            "false" | "no" | "0" | "" => false,
                            _ => bail!("as_downloaded is true or false"),
                        }
                    }
                }
            }
            "mb_release" | "mb_release_group" | "vgmdb" => {
                let ids = r.ids.get_or_insert_with(ReleaseIds::default);
                let slot = match k.as_str() {
                    "mb_release" => &mut ids.mb_release,
                    "mb_release_group" => &mut ids.mb_release_group,
                    _ => &mut ids.vgmdb,
                };
                *slot = opt(v);
                if ids.mb_release.is_none() && ids.mb_release_group.is_none() && ids.vgmdb.is_none() {
                    r.ids = None;
                }
            }
            "supersedes" => {
                r.supersedes = if v.is_empty() {
                    None
                } else {
                    let id = crate::resolve::own_release(node, v)?;
                    Some(id)
                }
            }
            _ => bail!("unknown field {k}"),
        }
    }
    Ok(())
}

/// What [`apply_set`] can refuse without the draft, checked before an import starts so that a bad `set` is refused
/// at once and does not fail the import later.
fn check_set(node: &Node, set: &BTreeMap<String, String>) -> Result<()> {
    for (k, v) in set {
        match k.as_str() {
            "title" | "artist" if v.is_empty() => bail!("{k} cannot be empty"),
            "title" | "artist" | "title_latin" | "artist_latin" | "catalog" | "event" | "label" | "date"
            | "comment" | "ripper" | "store" | "url" | "mb_release" | "mb_release_group" | "vgmdb" => {}
            "folder" => szn_model::check_component(v).map_err(|e| anyhow!("folder: {e:?}"))?,
            "kind" if !["digital", "vinyl", "cassette", "other", "cd"].contains(&v.as_str()) => {
                bail!("unknown kind {v}")
            }
            "kind" => {}
            "as_downloaded" if !["true", "yes", "1", "false", "no", "0", ""].contains(&v.as_str()) => {
                bail!("as_downloaded is true or false")
            }
            "as_downloaded" => {}
            "supersedes" if !v.is_empty() => crate::resolve::own_release(node, v).map(drop)?,
            "supersedes" => {}
            _ => bail!("unknown field {k}"),
        }
    }
    Ok(())
}

impl Imports {
    /// Starts importing a folder or ZIP; the draft is ready when [`Imports::view`] says so.
    pub fn start(node: &Arc<Node>, req: ImportRequest) -> Result<u64> {
        check_set(node, &req.set)?;
        let given = (!req.path.as_os_str().is_empty()).then_some(req.path.as_path());
        let mut fix = crate::tagfix::Fix::default();
        let (path, set, from_record) = match &req.record {
            // An edit: the record's fields, then the ones asked for.
            Some(text) => {
                let (of, path, mut set) = crate::tagfix::open_record(node, text, given)?;
                let from_record = set.keys().filter(|k| !req.set.contains_key(*k)).cloned().collect();
                set.extend(req.set);
                fix.edit_of = Some(of);
                (path, set, from_record)
            }
            None => {
                let p = given.ok_or_else(|| anyhow!("give the folder or ZIP to import (path), or a record to edit"))?;
                (szn_sys::path::canonical(p).with_context(|| format!("{}", p.display()))?, req.set, BTreeSet::new())
            }
        };
        let id = node.imports.next.fetch_add(1, Ordering::Relaxed) + 1;
        let pending = Edit { drop: req.drop, undrop: Vec::new(), set };
        node.imports.lock().insert(
            id,
            Job {
                path: path.clone(),
                state: State::Running,
                draft: None,
                dropped: BTreeSet::new(),
                texts: BTreeMap::new(),
                pending: Some(pending),
                started: crate::state::now_ms(),
                fix,
            },
        );
        let node = node.clone();
        std::thread::Builder::new().name(format!("import-{id}")).spawn(move || {
            // A panic (a bug) fails the job instead of leaving it running for good.
            if catch_unwind(AssertUnwindSafe(|| run_import(&node, id, &path, &from_record))).is_err()
                && let Some(job) = node.imports.lock().get_mut(&id)
            {
                job.state = State::Failed(PANICKED.into());
            }
        })?;
        Ok(id)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every import job, newest first, without drafts.
    pub fn list(&self) -> Value {
        let jobs = self.lock();
        let mut ids: Vec<&u64> = jobs.keys().collect();
        ids.sort_by(|a, b| b.cmp(a));
        json!(
            ids.into_iter()
                .map(|id| {
                    let j = &jobs[id];
                    json!({ "id": id, "path": j.path, "state": state_name(&j.state), "started": j.started })
                })
                .collect::<Vec<_>>()
        )
    }

    /// A job with its draft for review.
    pub fn view(&self, node: &Node, id: u64) -> Result<Value> {
        let roots = node.store.roots()?;
        let groups = node.store.root_groups()?;
        let jobs = self.lock();
        let j = jobs.get(&id).ok_or_else(|| anyhow!("no import {id}"))?;
        Ok(view(id, j, &roots, &groups))
    }

    /// Edits a draft and returns the new view.
    pub fn edit(&self, node: &Node, id: u64, e: &Edit) -> Result<Value> {
        let roots = node.store.roots()?;
        let groups = node.store.root_groups()?;
        let mut jobs = self.lock();
        let j = jobs.get_mut(&id).ok_or_else(|| anyhow!("no import {id}"))?;
        editable(j)?;
        edit_job(node, j, e)?;
        Ok(view(id, j, &roots, &groups))
    }

    /// The tags of every audio file of a ready draft (SPEC §12).
    pub fn tags(&self, node: &Node, id: u64) -> Result<Value> {
        let jobs = self.lock();
        let j = jobs.get(&id).ok_or_else(|| anyhow!("no import {id}"))?;
        let d = j.draft.as_ref().ok_or_else(|| anyhow!("the draft is not ready"))?;
        Ok(j.fix.view(d, crate::tagfix::write_on(node)))
    }

    /// Sets the tags wanted for audio files, held until signing; answers as [`Imports::tags`].
    pub fn set_tags(&self, node: &Node, id: u64, req: &crate::tagfix::TagsRequest) -> Result<Value> {
        let mut jobs = self.lock();
        let j = jobs.get_mut(&id).ok_or_else(|| anyhow!("no import {id}"))?;
        editable(j)?;
        let d = j.draft.as_mut().ok_or_else(|| anyhow!("the draft is not ready"))?;
        j.fix.set(d, req)?;
        Ok(j.fix.view(d, crate::tagfix::write_on(node)))
    }

    /// Forgets a job; not while it is being signed (it would be signed all the same).
    pub fn discard(&self, id: u64) -> Result<()> {
        let mut jobs = self.lock();
        let j = jobs.get(&id).ok_or_else(|| anyhow!("no import {id}"))?;
        if j.fix.signing {
            bail!("the import is being signed");
        }
        jobs.remove(&id);
        Ok(())
    }

    /// Signs a ready draft: writes its tag fixes into the files (with the setting `write_tag_fixes`), stores its
    /// blobs, signs the release with the device key, sets its ranking facts. An edit of a record is signed as its
    /// author unless `as_` says otherwise, and in the record's group unless `group` names one. With a group (SPEC
    /// §13), the record is signed for it as the node's identity in it.
    pub fn sign(node: &Arc<Node>, id: u64, as_: Option<&str>, group: Option<&str>) -> Result<Value> {
        {
            let mut jobs = node.imports.lock();
            let j = jobs.get_mut(&id).ok_or_else(|| anyhow!("no import {id}"))?;
            if j.fix.signing {
                bail!("the import is being signed");
            }
            j.fix.signing = true;
        }
        // Cleared however signing ends, a panic included: a job left "being signed" could never be discarded.
        struct Signing<'a>(&'a Node, u64);
        impl Drop for Signing<'_> {
            fn drop(&mut self) {
                if let Some(j) = self.0.imports.lock().get_mut(&self.1) {
                    j.fix.signing = false;
                }
            }
        }
        let _signing = Signing(node, id);
        Self::sign_ready(node, id, as_, group)
    }

    fn sign_ready(node: &Arc<Node>, id: u64, as_: Option<&str>, group: Option<&str>) -> Result<Value> {
        let (path, draft, dropped, author, edited, plan) = {
            let jobs = node.imports.lock();
            let j = jobs.get(&id).ok_or_else(|| anyhow!("no import {id}"))?;
            match &j.state {
                State::Ready => {}
                State::Running => bail!("the import is still running"),
                State::Failed(e) => bail!("the import failed: {e}"),
                State::Signed(e) => bail!("already signed as {}", e.to_hex()),
            }
            let draft = j.draft.clone().expect("ready");
            let plan = j.fix.plan(&draft);
            let author = j.fix.edit_of.as_ref().map(|e| e.author);
            (j.path.clone(), draft, j.dropped.clone(), author, !j.fix.edited().is_empty(), plan)
        };
        // An edit stays in its record's group unless another is named.
        let group = match group.map(str::trim).filter(|g| !g.is_empty()) {
            Some(g) => Some(crate::private_groups::signing_in(node, g, as_)?),
            None => match draft.release.supersedes.map(|old| crate::private_groups::entry_group(node, &old)) {
                Some(g) => match g? {
                    Some(g) => Some(crate::private_groups::signing_in(node, &g.to_hex(), as_)?),
                    None => None,
                },
                None => None,
            },
        };
        let identity = match (&group, as_, author) {
            (Some(g), _, _) => g.identity,
            (None, None, Some(a)) => {
                node.can_sign(&a)?;
                a
            }
            _ => node.signer(as_)?,
        };
        if draft.blocked() {
            let why: Vec<&str> = draft
                .findings
                .iter()
                .filter(|f| f.severity == Severity::Blocking)
                .map(|f| f.message.as_str())
                .collect();
            bail!("the release cannot be signed: {}", why.join("; "));
        }
        let mut release = draft.release.clone();
        release.files.retain(|f| f.path.as_deref().is_none_or(|p| !dropped_by(&dropped, p)));
        check_release(&release).map_err(|e| anyhow!("the record is not valid: {e}"))?;
        if let Some(old) = release.supersedes
            && let Some(e) = crate::show::valid_entry(node, &old)?
        {
            if e.author != identity {
                bail!("it supersedes {}, a release by {}: sign it with --as", old.to_hex(), node.label(&e.author));
            }
            // A record supersedes only one of its own group (SPEC §13, validity 7).
            let old_group = crate::private_groups::entry_group(node, &old)?;
            if old_group != group.as_ref().map(|g| g.id) {
                let mine =
                    group.as_ref().map_or_else(|| "a public record".to_owned(), |g| format!("a record of {}", g.name));
                let theirs = match old_group {
                    Some(o) => format!("one of the group {}", crate::private_groups::group_ref(node, Some(&o))["name"]),
                    None => "a public one".to_owned(),
                };
                bail!("it supersedes {}, {theirs}: {mine} supersedes only records of its own kind", old.to_hex());
            }
        }
        // Tag fixes (SPEC §12): in the record's snapshot already; a store download whose tags were edited is no
        // longer as downloaded; with the setting on, the fixes go into the files too.
        if edited && let Some(dg) = &mut release.digital {
            dg.as_downloaded = false;
        }
        let mut rewritten = Vec::new();
        if crate::tagfix::write_on(node) && !plan.is_empty() {
            // A file found on writing to take no tags stays as it is; the record takes its fix all the same.
            let done = crate::tagfix::write_files(node, &plan)?;
            crate::tagfix::set_orig(&mut release, &done.origs);
            if let Some(j) = node.imports.lock().get_mut(&id) {
                if let Some(d) = j.draft.as_mut() {
                    crate::tagfix::set_orig(&mut d.release, &done.origs);
                }
                j.fix.not_writable(&done.not_writable);
            }
            rewritten = done.origs.into_iter().map(|(p, _)| p).collect();
        }
        let in_library = node.store.roots()?.iter().any(|r| path.starts_with(&r.path));
        let mut wanted: Vec<_> = release.files.iter().map(|f| f.blob).collect();
        if let Some(t) = &draft.tags {
            wanted.extend(t.files.iter().flat_map(|f| f.pictures.iter().map(|p| p.blob)));
        }
        wanted.sort();
        wanted.dedup();
        for hash in wanted {
            let b = draft.blobs.iter().find(|b| b.hash == hash).ok_or_else(|| anyhow!("blob {hash} has no source"))?;
            let library_serves = in_library && b.size > SMALL_BLOB && matches!(b.source, BlobSource::File(_));
            if library_serves || node.store.size(&hash)?.is_some() {
                continue;
            }
            let bytes = blob_bytes(&node.analyzer, &b.source)?;
            let got = node.store.put(&bytes)?;
            if got != hash {
                bail!("a file changed since the import (blob {hash}); import it again");
            }
        }
        let version = version_id(&release);
        let gid = group.as_ref().map(|g| g.id);
        let entry = node.publish_in(&identity, EntryBody::Release(Box::new(release.clone())), gid.as_ref())?;
        let facts = crate::checks::record_facts(&*node.blobs, &release, node.config.accuraterip.then_some(&node.ar));
        node.store.set_record_facts(&entry, facts)?;
        if in_library {
            node.library.scan_paths(std::slice::from_ref(&path))?;
        }
        if let Some(j) = node.imports.lock().get_mut(&id) {
            j.state = State::Signed(entry);
        }
        Ok(json!({ "entry": entry.to_hex(), "version": version.to_hex(), "log_score": facts.log_score,
                   "accurate_rip": facts.accurate_rip, "rewritten": rewritten,
                   "group": crate::private_groups::group_ref(node, gid.as_ref()) }))
    }
}

/// How a failed import says that the importer panicked.
const PANICKED: &str = "reading the files failed (internal error)";

/// The import thread's work: the importer, then the draft made ready and the edits asked for applied.
fn run_import(node: &Arc<Node>, id: u64, path: &Path, from_record: &BTreeSet<String>) {
    let res = szn_rip::import::import(path, &node.analyzer);
    let texts = res.as_ref().map(|d| texts(&node.analyzer, d)).unwrap_or_default();
    let audio = res.as_ref().map(|d| crate::tagfix::audio_files(node, d)).unwrap_or_default();
    let mut jobs = node.imports.lock();
    let Some(job) = jobs.get_mut(&id) else { return };
    match res {
        Ok(mut d) => {
            let ready = job.fix.ready(node, &mut d, &mut job.dropped, audio);
            let mut pending = job.pending.take().unwrap_or_default();
            if ready.is_ok() {
                fit_record_kind(&mut d, &mut pending.set, from_record, &mut job.dropped);
            }
            refresh_collisions(&mut d, &job.dropped);
            job.draft = Some(d);
            job.texts = texts;
            job.state = State::Ready;
            if let Err(err) = ready.and_then(|()| edit_job(node, job, &pending)) {
                job.state = State::Failed(format!("{err:#}"));
            }
        }
        Err(e) => job.state = State::Failed(e.to_string()),
    }
}

/// The kind words the apps show.
fn kind_word(k: &str) -> &str {
    match k {
        "cd" => "CD",
        "digital" => "Digital",
        "vinyl" => "Vinyl",
        "cassette" => "Cassette",
        "other" => "Other",
        k => k,
    }
}

/// An edit of a record whose kind no longer fits its folder: a log added since makes a record of another kind a CD,
/// and a CD record whose log is gone (or no longer usable) is of another kind. The record's kind and store fields
/// (`from_record`: not asked for again in the edit) are then not carried over, and a finding says so. With a log
/// added, the release's logs are no longer left out (a file the record lacks counts as left out): a CD record needs
/// its log.
fn fit_record_kind(
    d: &mut ReleaseDraft,
    set: &mut BTreeMap<String, String>,
    from_record: &BTreeSet<String>,
    dropped: &mut BTreeSet<String>,
) {
    let Some(was) = set.get("kind").filter(|_| from_record.contains("kind")).cloned() else { return };
    let toc = d.release.discs.iter().all(|x| x.cd.is_some());
    if (was == "cd") == toc {
        return;
    }
    for k in ["kind", "store", "url", "as_downloaded"] {
        if from_record.contains(k) {
            set.remove(k);
        }
    }
    let message = if toc {
        for f in d.release.files.iter().filter(|f| f.role == FileRole::Log) {
            if let Some(p) = &f.path {
                dropped.remove(p);
            }
        }
        format!("The record said {}; with the log added, it is signed as a CD.", kind_word(&was))
    } else {
        let now = if d.release.kind == ReleaseKind::Digital { "Digital" } else { "Other" };
        format!("The record said CD; with no usable log, it is signed as {now}.")
    };
    d.findings.push(ReviewFinding {
        severity: Severity::Info,
        kind: FindingKind::Other,
        file: None,
        span: None,
        message,
    });
}

/// Makes the draft's finding of colliding paths again for the files kept: dropping one of two colliding files
/// unblocks signing.
fn refresh_collisions(d: &mut ReleaseDraft, dropped: &BTreeSet<String>) {
    d.findings.retain(|f| !szn_rip::import::is_collision(f));
    let paths = szn_model::paths::release_paths(&d.release).into_iter().filter(|p| !dropped_by(dropped, p));
    d.findings.extend(szn_rip::import::collision(paths));
}

/// Whether a job's draft can be edited (fields, files or tags): ready, and not being signed.
fn editable(j: &Job) -> Result<()> {
    match &j.state {
        State::Ready if !j.fix.signing => Ok(()),
        State::Ready => bail!("the import is being signed"),
        State::Running => bail!("the import is still running"),
        State::Failed(e) => bail!("the import failed: {e}"),
        State::Signed(e) => bail!("already signed as {}", e.to_hex()),
    }
}

/// Applies an edit to a job, all of it or (on an error) none of it.
fn edit_job(node: &Node, j: &mut Job, e: &Edit) -> Result<()> {
    let d = j.draft.as_mut().ok_or_else(|| anyhow!("the draft is not ready"))?;
    let mut dropped = j.dropped.clone();
    for p in &e.drop {
        let p = p.trim_end_matches('/').to_owned();
        if d.release.discs.iter().flat_map(|x| &x.tracks).any(|t| t.path.as_deref().is_some_and(|tp| tp == p)) {
            bail!("{p} is audio of the release; audio cannot be dropped");
        }
        if !d
            .release
            .files
            .iter()
            .any(|f| f.path.as_deref().is_some_and(|fp| dropped_by(&BTreeSet::from([p.clone()]), fp)))
        {
            bail!("no file {p} in the release");
        }
        dropped.insert(p);
    }
    for p in &e.undrop {
        dropped.remove(p.trim_end_matches('/'));
    }
    let mut copy = d.clone();
    apply_set(node, &mut copy, &e.set)?;
    refresh_collisions(&mut copy, &dropped);
    *d = copy;
    j.dropped = dropped;
    Ok(())
}

fn state_name(s: &State) -> &'static str {
    match s {
        State::Running => "running",
        State::Ready => "ready",
        State::Failed(_) => "failed",
        State::Signed(_) => "signed",
    }
}

/// Whether other people can download a release at `path` (canonical): `null` when the deepest library folder holding
/// it is shared. Otherwise the folder to share: that library folder (`library: true`), or, outside every library
/// folder, the release folder itself or the folder holding the ZIP (`library: false`, with `others`, the files and
/// folders directly in it besides the release, names starting with `.` left out as scans leave them out).
pub fn sharing(roots: &[LibraryRoot], path: &Path) -> Value {
    match crate::library::owner(roots, path) {
        Some((r, _)) if r.shared => Value::Null,
        Some((r, _)) => json!({ "folder": r.path, "library": true }),
        None if szn_sys::vfs::is_dir(path) => json!({ "folder": path, "library": false, "others": 0 }),
        None => {
            let folder = path.parent().unwrap_or(path);
            let others = szn_sys::vfs::list(folder).map_or(0, |list| {
                list.into_iter()
                    .filter(|e| Some(e.name.as_os_str()) != path.file_name())
                    .filter(|e| !e.name.as_encoded_bytes().starts_with(b"."))
                    .count()
            });
            json!({ "folder": folder, "library": false, "others": others })
        }
    }
}

/// Who the library folder holding `path` (as [`sharing`] picks it) is shared with: `{folder, public, groups}` (SPEC
/// §13), or null when no library folder holds it.
pub fn shared_with(roots: &[LibraryRoot], groups: &[(i64, GroupId)], path: &Path) -> Value {
    match crate::library::owner(roots, path) {
        Some((r, _)) => json!({
            "folder": r.path,
            "public": r.shared,
            "groups": groups.iter().filter(|(root, _)| *root == r.id).map(|(_, g)| g.to_hex()).collect::<Vec<_>>(),
        }),
        None => Value::Null,
    }
}

fn view(id: u64, j: &Job, roots: &[LibraryRoot], groups: &[(i64, GroupId)]) -> Value {
    let mut v = json!({ "id": id, "path": j.path, "state": state_name(&j.state), "started": j.started,
                        "sharing": sharing(roots, &j.path), "shared_with": shared_with(roots, groups, &j.path),
                        "edit": j.fix.edit_of.is_some(),
                        "supersedes": j.fix.edit_of.as_ref().map(|e| e.entry.to_hex()) });
    match &j.state {
        State::Failed(e) => v["error"] = json!(e),
        State::Signed(e) => v["entry"] = json!(e.to_hex()),
        _ => {}
    }
    let Some(d) = &j.draft else { return v };
    let mut release = views::release_json(&d.release);
    if let Some(files) = release["files"].as_array_mut() {
        for f in files {
            let dropped = f["path"].as_str().is_some_and(|p| dropped_by(&j.dropped, p));
            f["dropped"] = json!(dropped);
        }
    }
    // Every file of the release, audio included, in path order (the tags snapshot, which has no path, last).
    let mut files: Vec<Value> = Vec::new();
    let mut seen = BTreeSet::new();
    for disc in &d.release.discs {
        for t in &disc.tracks {
            if let Some(p) = &t.path
                && seen.insert(p.clone())
            {
                files
                    .push(json!({ "path": p, "role": "audio", "disc": disc.n, "size": t.orig.as_ref().map(|o| o.size),
                                   "dropped": false }));
            }
        }
    }
    files.extend(release["files"].as_array().cloned().unwrap_or_default());
    files.sort_by(|a, b| match (a["path"].as_str(), b["path"].as_str()) {
        (Some(x), Some(y)) => x.cmp(y),
        (x, y) => x.is_none().cmp(&y.is_none()),
    });
    v["files"] = json!(files);
    v["release"] = release;
    v["tracks"] = json!(
        d.tracks
            .iter()
            .map(|t| json!({
                "disc": t.disc, "n": t.n,
                "file": track_path(&d.release, t.disc, t.n).unwrap_or_else(|| file_text(&t.file)),
                "source": file_text(&t.file),
                "slice": t.frames.map(|(a, b)| json!([a, b])),
                "pcm_id": t.facts.pcm_id.to_hex(),
                "rate": t.facts.format.rate, "bits": t.facts.format.bits, "channels": t.facts.format.channels,
                "frames": t.facts.frames, "md5": hex::encode(t.facts.md5),
                "crc32": t.facts.cd.map(|c| format!("{:08X}", c.crc32)),
            }))
            .collect::<Vec<_>>()
    );
    v["findings"] = json!(
        d.findings
            .iter()
            .map(|f| json!({
                "severity": match f.severity { Severity::Info => "info", Severity::Highlight => "highlight",
                                               Severity::Warning => "warning", Severity::Blocking => "blocking" },
                "kind": format!("{:?}", f.kind),
                "file": f.file,
                "span": f.span.map(|s| json!({"line": s.line, "start": s.start, "end": s.end})),
                "message": f.message,
            }))
            .collect::<Vec<_>>()
    );
    v["texts"] = json!(j.texts);
    v["tags"] = d.tags.as_ref().map(views::tags_json).unwrap_or(Value::Null);
    v["blocked"] = json!(d.blocked());
    v["dropped"] = json!(j.dropped);
    v["supersedes"] = json!(d.release.supersedes.map(|e| e.to_hex()));
    v["edited_tags"] = json!(j.fix.edited());
    v
}

/// A track's path in the release.
fn track_path(r: &szn_model::Release, disc: u32, n: u32) -> Option<String> {
    r.discs.iter().find(|d| d.n == disc)?.tracks.iter().find(|t| t.n == n)?.path.clone()
}

/// Whether `path` lies in one of the node's library folders.
pub fn in_library(node: &Node, path: &Path) -> Result<bool> {
    Ok(node.store.roots()?.iter().any(|r| path.starts_with(&r.path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // DATA-19.
    /// A job being signed is not discarded: signing would go on and publish the record the page says was discarded.
    #[test]
    fn no_discard_while_signing() {
        let imports = Imports::default();
        let mut fix = crate::tagfix::Fix::default();
        fix.signing = true;
        let job = Job {
            path: PathBuf::from("/music/Album"),
            state: State::Ready,
            draft: None,
            dropped: BTreeSet::new(),
            texts: BTreeMap::new(),
            pending: None,
            started: 0,
            fix,
        };
        imports.lock().insert(1, job);
        let e = imports.discard(1).unwrap_err();
        assert_eq!(e.to_string(), "the import is being signed");
        assert!(imports.lock().contains_key(&1));
        imports.lock().get_mut(&1).unwrap().fix.signing = false;
        imports.discard(1).unwrap();
        assert!(imports.lock().is_empty());
    }
}
