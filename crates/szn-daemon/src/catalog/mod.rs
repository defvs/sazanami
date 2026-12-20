//! The library as the app browses it (SPEC §10, Library browsing): one row per release (a version with a visible
//! record whose author is not blocked, or a library folder no one signed), their tracks, the artists their credits
//! name, and the users the node knows, each release with its class. It is built in memory from the store and the
//! library index, and built again when a stamp of them changes or tags read in the background arrive.

mod credits;
mod local;
pub mod pages;
pub mod query;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use anyhow::Result;
use szn_model::{BlobHash, EntryId, FileRef, FileRole, GroupId, PcmFormat, PcmId, Profile, PublicKey, VersionId};
use szn_store::catalog::{LibraryIndex, VisibleRelease};
use szn_store::{AuthorClass, TrackLocation, TrustSets};

pub use credits::Splitter;
use local::{FileTags, Job, TagCache, TagKey};

use crate::state::Node;

/// A release's class (its mark), relative to this node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Class {
    /// On the network, no track of it in a library folder.
    Net,
    /// In a library folder, signed by no one.
    Local,
    /// In a library folder, signed by someone else, a track of it in a shared folder.
    Shared,
    /// In a library folder, signed by someone else, in folders that are not shared.
    Unshared,
    /// Signed by one of the node's identities.
    Own,
}

impl Class {
    /// Every class.
    pub const ALL: [Class; 5] = [Class::Net, Class::Local, Class::Shared, Class::Unshared, Class::Own];

    /// Its name in the API.
    pub fn name(self) -> &'static str {
        match self {
            Class::Net => "net",
            Class::Local => "local",
            Class::Shared => "shared",
            Class::Unshared => "unshared",
            Class::Own => "own",
        }
    }

    /// The class of a name.
    pub fn from_name(s: &str) -> Option<Class> {
        Class::ALL.into_iter().find(|c| c.name() == s)
    }
}

/// A release.
pub(crate) struct Rel {
    /// The version's hex, or `local-…` for a folder no one signed.
    pub id: String,
    pub version: Option<VersionId>,
    /// The record shown (as `get` picks it).
    pub record: Option<EntryId>,
    pub signer: Option<PublicKey>,
    /// Authors of the version's visible records, not blocked.
    pub authors: Vec<PublicKey>,
    pub records: usize,
    /// The private groups of those records (SPEC §13), sorted; empty when they are all public.
    pub groups: Vec<GroupId>,
    /// One of those records is public (a local release has none).
    pub public: bool,
    pub title: String,
    pub artist: String,
    pub kind: &'static str,
    pub date: Option<String>,
    pub year: Option<i32>,
    pub label: Option<String>,
    pub catalog: Option<String>,
    pub event: Option<String>,
    /// Romanised title and artist, for search.
    pub latin: Option<String>,
    pub format: Option<PcmFormat>,
    pub discs: usize,
    /// Its tracks in [`Catalog::tracks`].
    pub tracks: Range<usize>,
    /// Tracks in a library folder.
    pub held: usize,
    pub seconds: f64,
    pub size: u64,
    pub class: Class,
    /// Brought by trust alone: no track of it here, a trusted author that is not followed and no followed one.
    pub trusted_only: bool,
    /// The thumbnail blob (a stored blob), or the cover file of a local folder (`true`).
    pub thumb: Option<(BlobHash, bool)>,
    /// The library folder (or ZIP) holding it here, whether that folder is shared, and its library folder's ID.
    pub folder: Option<(PathBuf, bool, i64)>,
    /// Whether a library folder holding a track of it here is shared publicly, and the IDs of the library folders
    /// holding its tracks here (sorted): to whom this node can serve it.
    pub reach: (bool, Vec<i64>),
    pub added_ms: u64,
    /// For a local release: its folder in [`Catalog::locals`].
    pub local: Option<usize>,
    /// The artists its main credit names, in [`Catalog::artists`].
    pub credits: Vec<usize>,
    /// Normalised (SPEC §11): title, artist, romanised title and artist, label, catalog number, event and year.
    pub hay: String,
    pub title_n: String,
    pub artist_n: String,
}

/// A track of a release.
pub(crate) struct Trk {
    pub rel: usize,
    pub disc: u32,
    pub n: u32,
    pub pcm: PcmId,
    pub title: Option<String>,
    /// The track's own artist, when it has one.
    pub artist: Option<String>,
    pub seconds: f64,
    pub size: u64,
    pub held: bool,
    pub credits: Vec<usize>,
    /// Normalised: title, artist (the release's when the track has none), release title.
    pub hay: String,
    pub title_n: String,
    pub artist_n: String,
}

/// An artist the credits name.
pub(crate) struct Artist {
    pub name: String,
    /// Releases whose main credit names it.
    pub releases: Vec<usize>,
    /// Releases where only tracks credit it.
    pub appears: Vec<usize>,
    pub tracks: Vec<usize>,
    pub seconds: f64,
    pub year: Option<i32>,
    pub norm: String,
}

/// A user the node knows.
pub(crate) struct User {
    pub key: PublicKey,
    pub class: &'static str,
    pub priority: Option<usize>,
    pub name: Option<String>,
    pub avatar: Option<BlobHash>,
    pub records: usize,
    /// The node's groups the user is a member of.
    pub groups: Vec<GroupId>,
    /// On the public side: an identity of the node, followed, trusted or blocked, or the author of a visible public
    /// record (`show=public` keeps it).
    pub public: bool,
    pub hay: String,
    pub name_n: String,
}

/// A library folder no one signed.
pub(crate) struct LocalFolder {
    /// Its files: path inside the folder (the member name in a ZIP), size, BLAKE3 when known, and whether it holds
    /// tracks.
    pub files: Vec<(String, u64, Option<[u8; 32]>, bool)>,
    pub store: Option<String>,
}

/// The catalog.
pub struct Catalog {
    stamp: (String, u64),
    pub(crate) trust: TrustSets,
    pub(crate) rels: Vec<Rel>,
    pub(crate) tracks: Vec<Trk>,
    pub(crate) artists: Vec<Artist>,
    pub(crate) users: Vec<User>,
    pub(crate) locals: Vec<LocalFolder>,
    pub(crate) by_id: HashMap<String, usize>,
    pub(crate) by_version: HashMap<VersionId, usize>,
    pub(crate) artist_ids: HashMap<String, usize>,
    pub(crate) user_ids: HashMap<PublicKey, usize>,
    /// Releases holding each track.
    pub(crate) pcm_rels: HashMap<PcmId, Vec<usize>>,
    /// Tracks in a library folder.
    pub(crate) here: HashSet<PcmId>,
    pub(crate) profiles: HashMap<PublicKey, Profile>,
    /// The node's private groups and their names.
    pub(crate) group_names: HashMap<GroupId, String>,
    /// The groups each library folder is shared with.
    pub(crate) root_groups: HashMap<i64, Vec<GroupId>>,
    /// Releases, tracks, artists and users in their default order (artist, artist, name, name).
    pub(crate) rel_order: Vec<usize>,
    pub(crate) track_order: Vec<usize>,
    pub(crate) artist_order: Vec<usize>,
    pub(crate) user_order: Vec<usize>,
    pub(crate) splitter: Mutex<Splitter>,
    /// Tags of unsigned folders are still being read.
    pub(crate) reading: bool,
}

/// A node's catalog and what builds it.
struct Holder {
    node: Weak<Node>,
    current: Mutex<Option<Arc<Catalog>>>,
    /// The store's change count when the last stamp was read, and that stamp.
    stamp: Mutex<Option<(u64, String)>>,
    build: Mutex<()>,
    tags: Arc<TagCache>,
}

/// One holder per node of the process (tests run several).
static HOLDERS: Mutex<Vec<Arc<Holder>>> = Mutex::new(Vec::new());

fn holder(node: &Arc<Node>) -> Arc<Holder> {
    let mut hs = HOLDERS.lock().unwrap();
    hs.retain(|h| h.node.strong_count() > 0);
    if let Some(h) = hs.iter().find(|h| std::ptr::eq(h.node.as_ptr(), Arc::as_ptr(node))) {
        return h.clone();
    }
    let h = Arc::new(Holder {
        node: Arc::downgrade(node),
        current: Mutex::new(None),
        stamp: Mutex::new(None),
        build: Mutex::new(()),
        tags: Arc::default(),
    });
    hs.push(h.clone());
    h
}

/// What the catalog is built from: the store's catalog stamp and the generation of the tags read. The stamp is read
/// again only after the store changed.
fn stamp(node: &Node, h: &Holder) -> Result<(String, u64)> {
    let generation = h.tags.generation();
    let n = node.store.changes()?;
    if let Some((m, s)) = h.stamp.lock().unwrap().as_ref()
        && *m == n
    {
        return Ok((s.clone(), generation));
    }
    let s = node.store.catalog_stamp()?;
    *h.stamp.lock().unwrap() = Some((n, s.clone()));
    Ok((s, generation))
}

/// A text that changes whenever what the library routes answer may have changed (`catalog` in `/api/status`), without
/// building the catalog.
pub fn version(node: &Arc<Node>) -> Result<String> {
    let (s, generation) = stamp(node, &holder(node))?;
    Ok(blake3::hash(format!("{s};{generation}").as_bytes()).to_hex()[..16].to_owned())
}

/// The node's catalog, built again first when the store, the library index or the tags read changed.
pub fn get(node: &Arc<Node>) -> Result<Arc<Catalog>> {
    let h = holder(node);
    let fresh = |stamp: &(String, u64)| h.current.lock().unwrap().as_ref().filter(|c| &c.stamp == stamp).cloned();
    if let Some(c) = fresh(&stamp(node, &h)?) {
        return Ok(c);
    }
    let _one = h.build.lock().unwrap_or_else(|e| e.into_inner());
    let stamp = stamp(node, &h)?;
    if let Some(c) = fresh(&stamp) {
        return Ok(c);
    }
    let c = Arc::new(build(node, &h.tags, stamp)?);
    *h.current.lock().unwrap() = Some(c.clone());
    Ok(c)
}

/// Text in its SPEC §11 form ([`szn_model::search::normalise`]), quicker for ASCII.
pub(crate) fn norm(s: &str) -> String {
    if !s.is_ascii() {
        return szn_model::search::normalise(s);
    }
    let mut out = String::with_capacity(s.len());
    for w in s.split(char::is_whitespace).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(w.chars().map(|c| c.to_ascii_lowercase()));
    }
    out
}

/// Normalised parts joined by spaces.
fn hay(parts: &[&str]) -> String {
    let mut out = String::new();
    for p in parts.iter().filter(|p| !p.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(p);
    }
    out
}

/// The year a date starts with.
pub(crate) fn year_of(date: Option<&str>) -> Option<i32> {
    let d = date?.trim();
    let y: String = d.chars().take(4).collect();
    (y.len() == 4 && y.chars().all(|c| c.is_ascii_digit())).then(|| y.parse().ok()).flatten()
}

/// Seconds of a number of frames.
fn seconds(frames: u64, rate: u32) -> f64 {
    if rate == 0 { 0.0 } else { frames as f64 / rate as f64 }
}

/// The most common format of some tracks.
fn main_format(formats: impl IntoIterator<Item = PcmFormat>) -> Option<PcmFormat> {
    let mut counts: Vec<(PcmFormat, usize)> = Vec::new();
    for f in formats {
        match counts.iter_mut().find(|(x, _)| *x == f) {
            Some(c) => c.1 += 1,
            None => counts.push((f, 1)),
        }
    }
    let best = counts.iter().map(|c| c.1).max()?;
    counts.into_iter().find(|c| c.1 == best).map(|c| c.0)
}

/// `bits/kHz`: `16/44.1`, `24/96`.
pub(crate) fn format_name(f: &PcmFormat) -> String {
    let khz = f.rate as f64 / 1000.0;
    format!("{}/{}", f.bits, if khz.fract() == 0.0 { format!("{khz:.0}") } else { format!("{khz}") })
}

/// How `get` ranks a version's records by author.
fn author_rank(t: &TrustSets, k: &PublicKey) -> usize {
    crate::browse::author_rank(t, k)
}

/// A folder of the library as `szn import` groups it: a release folder (its disc folders included) or a ZIP file.
struct Folder {
    root: usize,
    rel: PathBuf,
    zip: bool,
    /// Its files in [`LibraryIndex::files`].
    files: Vec<usize>,
}

/// The library index grouped.
struct Lib<'a> {
    index: &'a LibraryIndex,
    folders: Vec<Folder>,
    /// Folder of each file ID.
    folder_of: HashMap<i64, usize>,
    /// Tracks of each file ID, by start.
    tracks_of: HashMap<i64, Vec<&'a TrackLocation>>,
    /// Files holding each track.
    here: HashMap<PcmId, Vec<i64>>,
}

impl<'a> Lib<'a> {
    fn new(index: &'a LibraryIndex) -> Self {
        let root_at: HashMap<i64, usize> = index.roots.iter().enumerate().map(|(i, r)| (r.id, i)).collect();
        let mut keys: HashMap<(usize, PathBuf, bool), usize> = HashMap::new();
        let mut folders: Vec<Folder> = Vec::new();
        let mut folder_of = HashMap::new();
        for (i, (id, f)) in index.files.iter().enumerate() {
            let Some(&root) = root_at.get(&f.root) else { continue };
            let key = if f.member.is_some() {
                (root, f.path.clone(), true)
            } else if crate::library::is_zip(&f.path) {
                continue;
            } else {
                (root, crate::library::release_dir(&f.path), false)
            };
            let at = *keys.entry(key.clone()).or_insert_with(|| {
                folders.push(Folder { root: key.0, rel: key.1, zip: key.2, files: Vec::new() });
                folders.len() - 1
            });
            folders[at].files.push(i);
            folder_of.insert(*id, at);
        }
        let mut tracks_of: HashMap<i64, Vec<&TrackLocation>> = HashMap::new();
        let mut here: HashMap<PcmId, Vec<i64>> = HashMap::new();
        for (file, t) in &index.tracks {
            tracks_of.entry(*file).or_default().push(t);
            here.entry(t.pcm_id).or_default().push(*file);
        }
        for v in tracks_of.values_mut() {
            v.sort_by_key(|t| t.start);
        }
        Self { index, folders, folder_of, tracks_of, here }
    }

    fn path(&self, f: &Folder) -> PathBuf {
        self.index.roots[f.root].path.join(&f.rel)
    }

    fn shared(&self, f: &Folder) -> bool {
        self.index.roots[f.root].shared
    }

    fn root_id(&self, f: &Folder) -> i64 {
        self.index.roots[f.root].id
    }

    /// A file as the analyzer reads it.
    fn file_ref(&self, i: usize) -> FileRef {
        let (_, f) = &self.index.files[i];
        let root = self.index.roots.iter().find(|r| r.id == f.root).map(|r| r.path.as_path()).unwrap_or(Path::new(""));
        match &f.member {
            Some(raw) => FileRef::ZipMember { zip: root.join(&f.path), raw_name: raw.clone() },
            None => FileRef::Path(root.join(&f.path)),
        }
    }

    /// A file's name in its folder: the member name in a ZIP, else its path below the folder, with `/`.
    fn name_in(&self, folder: &Folder, i: usize) -> String {
        let (_, f) = &self.index.files[i];
        if f.member.is_some() {
            return f
                .name
                .clone()
                .unwrap_or_else(|| String::from_utf8_lossy(f.member.as_deref().unwrap_or_default()).into());
        }
        let rel = f.path.strip_prefix(&folder.rel).unwrap_or(&f.path);
        rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
    }
}

/// The catalog's parts while it is built.
#[derive(Default)]
struct Parts {
    rels: Vec<Rel>,
    tracks: Vec<Trk>,
    locals: Vec<LocalFolder>,
    pcm_rels: HashMap<PcmId, Vec<usize>>,
    /// Local ids of the library folders a shown version covers, each with that version's release.
    covered: Vec<(String, usize)>,
    /// Normalised strings so far.
    norms: HashMap<String, String>,
    /// The tags snapshots of the records shown.
    snapshots: Vec<BlobHash>,
    /// Credits with the names files of local releases list for them.
    lists: Vec<(String, Vec<String>)>,
}

impl Parts {
    fn norm(&mut self, s: &str) -> String {
        if let Some(n) = self.norms.get(s) {
            return n.clone();
        }
        let n = norm(s);
        self.norms.insert(s.to_owned(), n.clone());
        n
    }

    /// Adds a release (its `tracks` range set here) with its tracks.
    fn push(&mut self, mut r: Rel, tracks: Vec<Trk>) {
        let at = self.rels.len();
        let start = self.tracks.len();
        let year = r.year.map(|y| y.to_string()).unwrap_or_default();
        r.title_n = self.norm(&r.title);
        r.artist_n = self.norm(&r.artist);
        let label = r.label.as_deref().map(|s| self.norm(s)).unwrap_or_default();
        let catalog = r.catalog.as_deref().map(|s| self.norm(s)).unwrap_or_default();
        let event = r.event.as_deref().map(|s| self.norm(s)).unwrap_or_default();
        let latin = r.latin.as_deref().map(|s| self.norm(s)).unwrap_or_default();
        r.hay = hay(&[&r.title_n, &r.artist_n, &latin, &label, &catalog, &event, &year]);
        for mut t in tracks {
            t.rel = at;
            t.title_n = t.title.as_deref().map(norm).unwrap_or_default();
            t.artist_n = match &t.artist {
                Some(a) => self.norm(a),
                None => r.artist_n.clone(),
            };
            t.hay = hay(&[&t.title_n, &t.artist_n, &r.title_n]);
            let list = self.pcm_rels.entry(t.pcm).or_default();
            if list.last() != Some(&at) {
                list.push(at);
            }
            self.tracks.push(t);
        }
        r.tracks = start..self.tracks.len();
        self.rels.push(r);
    }
}

fn build(node: &Node, tags: &Arc<TagCache>, stamp: (String, u64)) -> Result<Catalog> {
    let t = node.store.trust_sets()?;
    let profiles = node.store.profiles()?;
    let visible = node.store.visible_releases()?;
    let index = node.store.library_index()?;
    let lib = Lib::new(&index);
    let mut parts = Parts::default();
    let mut record_counts: HashMap<PublicKey, usize> = HashMap::new();
    let mut public_authors: HashSet<PublicKey> = HashSet::new();
    for v in &visible {
        *record_counts.entry(v.author).or_default() += 1;
        if v.group.is_none() {
            public_authors.insert(v.author);
        }
    }
    let groups = node_groups(node)?;
    let mut root_groups: HashMap<i64, Vec<GroupId>> = HashMap::new();
    for (root, g) in node.store.root_groups()? {
        root_groups.entry(root).or_default().push(g);
    }
    signed(&mut parts, visible, &t, &lib);
    let reading = !unsigned(&mut parts, &lib, node, tags);
    let here: HashSet<PcmId> = lib.here.keys().copied().collect();
    let mut by_id: HashMap<String, usize> = parts.rels.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
    for (id, i) in parts.covered.drain(..) {
        by_id.entry(id).or_insert(i);
    }
    let mut c = Catalog {
        stamp,
        rel_order: Vec::new(),
        track_order: Vec::new(),
        artist_order: Vec::new(),
        user_order: Vec::new(),
        by_id,
        by_version: parts.rels.iter().enumerate().filter_map(|(i, r)| r.version.map(|v| (v, i))).collect(),
        artist_ids: HashMap::new(),
        user_ids: HashMap::new(),
        users: users(&t, &profiles, &record_counts, &public_authors, &groups.members),
        trust: t,
        rels: parts.rels,
        tracks: parts.tracks,
        locals: parts.locals,
        artists: Vec::new(),
        pcm_rels: parts.pcm_rels,
        here,
        profiles,
        group_names: groups.names,
        root_groups,
        splitter: Mutex::new(Splitter::default()),
        reading,
    };
    let mut lists = tags.snapshot_lists(&*node.blobs, &parts.snapshots);
    lists.append(&mut parts.lists);
    artists(&mut c, &lists);
    c.user_ids = c.users.iter().enumerate().map(|(i, u)| (u.key, i)).collect();
    let mut order: Vec<usize> = (0..c.rels.len()).collect();
    order.sort_by(|&a, &b| query::rel_cmp(&c, a, b, query::Sort::Artist, false));
    c.rel_order = order;
    let mut order: Vec<usize> = (0..c.tracks.len()).collect();
    order.sort_by(|&a, &b| query::track_cmp(&c, a, b, query::Sort::Artist, false));
    c.track_order = order;
    let mut order: Vec<usize> = (0..c.artists.len()).collect();
    order.sort_by(|&a, &b| query::artist_cmp(&c, a, b, query::Sort::Artist, false));
    c.artist_order = order;
    let mut order: Vec<usize> = (0..c.users.len()).collect();
    order.sort_by(|&a, &b| c.users[a].name_n.cmp(&c.users[b].name_n).then(a.cmp(&b)));
    c.user_order = order;
    Ok(c)
}

/// Releases of visible records whose authors are not blocked, one per version, from the record `get` would rebuild
/// from.
fn signed(parts: &mut Parts, visible: Vec<VisibleRelease>, t: &TrustSets, lib: &Lib<'_>) {
    let mut versions: HashMap<VersionId, Vec<VisibleRelease>> = HashMap::new();
    for v in visible {
        if t.class(&v.author) != AuthorClass::Blocked {
            versions.entry(v.version).or_default().push(v);
        }
    }
    let mut versions: Vec<(VersionId, Vec<VisibleRelease>)> = versions.into_iter().collect();
    versions.sort_by_key(|(v, _)| *v);
    for (version, mut recs) in versions {
        recs.sort_by_key(|r| (author_rank(t, &r.author), std::cmp::Reverse(r.ts), r.entry));
        let mut authors: Vec<PublicKey> = Vec::new();
        for r in &recs {
            if !authors.contains(&r.author) {
                authors.push(r.author);
            }
        }
        let added_ms = recs.iter().map(|r| r.ts).max().unwrap_or(0);
        let records = recs.len();
        let mut groups: Vec<GroupId> = recs.iter().filter_map(|r| r.group).collect();
        groups.sort();
        groups.dedup();
        let public = recs.iter().any(|r| r.group.is_none());
        let best = recs.swap_remove(0);
        let r = &best.release;
        parts.snapshots.extend(crate::net::jobs::tags_to_read(r).map(|f| f.blob));
        let own = authors.iter().any(|a| t.is_local(a));
        // Where its tracks are here: the folder holding most of them.
        let mut held = 0;
        let mut shared = false;
        let mut folders: HashMap<usize, usize> = HashMap::new();
        let mut tracks = Vec::new();
        // Image files hold several tracks: each gets a share of the file's size by its length.
        let mut per_path: HashMap<&str, (usize, u64)> = HashMap::new();
        for tr in r.discs.iter().flat_map(|d| &d.tracks) {
            if let Some(p) = &tr.path {
                let e = per_path.entry(p.as_str()).or_default();
                e.0 += 1;
                e.1 += tr.frames;
            }
        }
        let pcm_size = |tr: &szn_model::Track| tr.frames * u64::from(tr.channels) * u64::from(tr.bits / 8);
        let mut size: u64 = r.files.iter().filter(|f| !f.role.pathless()).map(|f| f.size).sum();
        let mut sized: HashSet<&str> = HashSet::new();
        for d in &r.discs {
            for tr in &d.tracks {
                let files = lib.here.get(&tr.pcm_id);
                let is_here = files.is_some();
                if let Some(files) = files {
                    held += 1;
                    for f in files {
                        if let Some(&fo) = lib.folder_of.get(f) {
                            *folders.entry(fo).or_default() += 1;
                            shared |= lib.shared(&lib.folders[fo]);
                        }
                    }
                }
                let share = tr.path.as_deref().and_then(|p| per_path.get(p)).copied().unwrap_or((1, tr.frames));
                let track_size = match tr.orig {
                    Some(o) if share.0 > 1 && share.1 > 0 => {
                        (o.size as f64 * tr.frames as f64 / share.1 as f64).round() as u64
                    }
                    Some(o) => o.size,
                    None => pcm_size(tr),
                };
                match (&tr.path, tr.orig) {
                    (Some(p), Some(o)) => {
                        if sized.insert(p.as_str()) {
                            size += o.size;
                        }
                    }
                    _ => size += track_size,
                }
                tracks.push(Trk {
                    rel: 0,
                    disc: d.n,
                    n: tr.n,
                    pcm: tr.pcm_id,
                    title: tr.title.clone(),
                    artist: tr.artist.clone(),
                    seconds: seconds(tr.frames, tr.rate),
                    size: track_size,
                    held: is_here,
                    credits: Vec::new(),
                    hay: String::new(),
                    title_n: String::new(),
                    artist_n: String::new(),
                });
            }
        }
        // Brought by trust alone (SPEC §10): no track here and no followed author (the node's identities included),
        // a trusted one. Unknown authors count for nothing either way.
        let trusted_only = held == 0
            && authors.iter().any(|a| t.class(a) == AuthorClass::Trusted)
            && !authors.iter().any(|a| matches!(t.class(a), AuthorClass::Own | AuthorClass::Followed));
        let class = if own {
            Class::Own
        } else if held == 0 {
            Class::Net
        } else if shared {
            Class::Shared
        } else {
            Class::Unshared
        };
        let mut roots: Vec<i64> = folders.keys().map(|&f| lib.root_id(&lib.folders[f])).collect();
        roots.sort_unstable();
        roots.dedup();
        let folder = folders
            .into_iter()
            .max_by_key(|&(f, n)| (n, std::cmp::Reverse(f)))
            .map(|(f, _)| (lib.path(&lib.folders[f]), lib.shared(&lib.folders[f]), lib.root_id(&lib.folders[f])));
        let all: Vec<&szn_model::Track> = r.discs.iter().flat_map(|d| &d.tracks).collect();
        let rel = Rel {
            id: version.to_hex(),
            version: Some(version),
            record: Some(best.entry),
            signer: Some(best.author),
            authors,
            records,
            groups,
            public,
            title: r.title.clone(),
            artist: r.artist.clone(),
            kind: r.kind.name(),
            date: r.date.clone(),
            year: year_of(r.date.as_deref()),
            label: r.label.clone(),
            catalog: r.catalog.clone(),
            event: r.event.clone(),
            latin: {
                let l: Vec<&str> =
                    [&r.title_latin, &r.artist_latin].into_iter().flatten().map(String::as_str).collect();
                (!l.is_empty()).then(|| l.join(" "))
            },
            format: main_format(all.iter().map(|t| PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels })),
            discs: r.discs.len(),
            tracks: 0..0,
            held,
            seconds: all.iter().map(|t| seconds(t.frames, t.rate)).sum(),
            size,
            class,
            trusted_only,
            thumb: r.files.iter().find(|f| f.role == FileRole::Thumb).map(|f| (f.blob, false)),
            folder,
            reach: (shared, roots),
            added_ms,
            local: None,
            credits: Vec::new(),
            hay: String::new(),
            title_n: String::new(),
            artist_n: String::new(),
        };
        parts.push(rel, tracks);
    }
}

/// Library folders no one signed: those whose tracks no shown version covers (all of the version's tracks are in
/// the folder, or all of the folder's are in the version). The local id of a covered folder names the version that
/// covers it, so that a page opened on the folder before it was signed shows the signed release. Returns false while
/// their tags are still being read.
fn unsigned(parts: &mut Parts, lib: &Lib<'_>, node: &Node, tags: &Arc<TagCache>) -> bool {
    // Tracks of each shown version, and the versions holding each track.
    let signed = parts.rels.len();
    let version_pcms: Vec<HashSet<PcmId>> =
        parts.rels.iter().map(|r| parts.tracks[r.tracks.clone()].iter().map(|t| t.pcm).collect()).collect();
    let numbered: Vec<HashSet<PcmId>> = parts
        .rels
        .iter()
        .map(|r| parts.tracks[r.tracks.clone()].iter().filter(|t| t.n >= 1).map(|t| t.pcm).collect())
        .collect();
    let mut found: Vec<(usize, Vec<usize>)> = Vec::new();
    for (fi, folder) in lib.folders.iter().enumerate() {
        let mut pcms: HashSet<PcmId> = HashSet::new();
        let mut audio = Vec::new();
        for &i in &folder.files {
            if let Some(ts) = lib.tracks_of.get(&lib.index.files[i].0) {
                audio.push(i);
                pcms.extend(ts.iter().map(|t| t.pcm_id));
            }
        }
        if audio.is_empty() {
            continue;
        }
        let near: HashSet<usize> =
            pcms.iter().filter_map(|p| parts.pcm_rels.get(p)).flatten().copied().filter(|&r| r < signed).collect();
        // Several versions can cover a folder (a record of it and someone else's of the same audio): the id names
        // one signed by one of the node's identities first, then the one with the most of the folder's tracks, then
        // the first in version order.
        let covering = near
            .iter()
            .copied()
            .filter(|&r| (!numbered[r].is_empty() && numbered[r].is_subset(&pcms)) || pcms.is_subset(&version_pcms[r]))
            .max_by_key(|&r| {
                (parts.rels[r].class == Class::Own, version_pcms[r].intersection(&pcms).count(), std::cmp::Reverse(r))
            });
        match covering {
            Some(r) => parts.covered.push((local_id(lib, folder), r)),
            None => found.push((fi, audio)),
        }
    }
    // Tags: read what is missing (now when few).
    let mut jobs = Vec::new();
    let mut keys: HashMap<usize, TagKey> = HashMap::new();
    for (fi, audio) in &found {
        let folder = &lib.folders[*fi];
        let cue_files: Vec<(String, usize)> = folder
            .files
            .iter()
            .map(|&i| (lib.name_in(folder, i), i))
            .filter(|(n, _)| n.rsplit_once('.').is_some_and(|(_, e)| e.eq_ignore_ascii_case("cue")))
            .collect();
        let cues: Vec<(String, FileRef)> = cue_files.iter().map(|(n, i)| (n.clone(), lib.file_ref(*i))).collect();
        // A disc image shows its cue sheet's titles: read again when a cue sheet of its folder changes.
        let stamps: Vec<(u64, u64, Option<u32>)> = cue_files
            .iter()
            .map(|(_, i)| {
                let (_, f) = &lib.index.files[*i];
                (f.size, f.mtime_ms, f.crc32)
            })
            .collect();
        for &i in audio {
            let (_, f) = &lib.index.files[i];
            let image = lib.tracks_of.get(&lib.index.files[i].0).map_or(0, Vec::len) > 1;
            let cues_seen = if image { stamps.clone() } else { Vec::new() };
            let key = TagKey { file: lib.file_ref(i), size: f.size, mtime: f.mtime_ms, cues: cues_seen };
            if tags.wanted(&key) {
                let name = lib.name_in(folder, i);
                let name = name.rsplit('/').next().unwrap_or(&name).to_owned();
                jobs.push(Job { key: key.clone(), name, image, cues: cues.clone() });
            }
            keys.insert(i, key);
        }
    }
    let done = tags.read(&node.analyzer, jobs);
    tags.retain(&keys.values().collect());
    for (fi, audio) in found {
        local(parts, lib, &lib.folders[fi], &audio, tags, &keys);
    }
    done && !tags.busy()
}

/// A release from a folder no one signed.
fn local(
    parts: &mut Parts,
    lib: &Lib<'_>,
    folder: &Folder,
    audio: &[usize],
    tags: &TagCache,
    keys: &HashMap<usize, TagKey>,
) {
    let path = lib.path(folder);
    let mut files: Vec<(String, usize)> = folder.files.iter().map(|&i| (lib.name_in(folder, i), i)).collect();
    files.sort_by(|a, b| szn_rip::classify::natural_cmp(&a.0, &b.0));
    let audio: HashSet<usize> = audio.iter().copied().collect();
    let mut read: Vec<Arc<FileTags>> = Vec::new();
    let mut tracks: Vec<(u32, u32, usize, Trk)> = Vec::new();
    let mut formats = Vec::new();
    let mut position = 0u32;
    for (order, (name, i)) in files.iter().enumerate() {
        if !audio.contains(i) {
            continue;
        }
        let (id, f) = &lib.index.files[*i];
        let ft = keys.get(i).and_then(|k| tags.get(k)).unwrap_or_default();
        let locs = &lib.tracks_of[id];
        let total: u64 = locs.iter().map(|t| t.frames).sum();
        let stem = {
            let base = name.rsplit('/').next().unwrap_or(name);
            base.rsplit_once('.').map_or(base, |(s, _)| s).to_owned()
        };
        let disc = ft.disc.or_else(|| local::disc_of(Path::new(name))).unwrap_or(1);
        for (k, t) in locs.iter().enumerate() {
            position += 1;
            formats.push(t.format);
            let (title, artist, n) = if locs.len() > 1 {
                // The cue's track that starts there: its number (0 for audio before track 1) and its title.
                let (n, title, artist) = match ft.cue.iter().find(|c| c.start == t.start) {
                    Some(c) => (c.n, c.title.clone(), c.performer.clone()),
                    None => (k as u32 + 1, None, None),
                };
                (title.or_else(|| Some(format!("{stem} {n}"))), artist, n)
            } else {
                (ft.title.clone().or_else(|| Some(stem.clone())), ft.artist.clone(), ft.n.unwrap_or(position))
            };
            let size = if total > 0 { (f.size as f64 * t.frames as f64 / total as f64).round() as u64 } else { 0 };
            let trk = Trk {
                rel: 0,
                disc,
                n,
                pcm: t.pcm_id,
                title,
                artist,
                seconds: seconds(t.frames, t.format.rate),
                size,
                held: true,
                credits: Vec::new(),
                hay: String::new(),
                title_n: String::new(),
                artist_n: String::new(),
            };
            tracks.push((disc, n, order, trk));
        }
        read.push(ft);
    }
    tracks.sort_by_key(|(d, n, o, _)| (*d, *n, *o));
    parts.lists.extend(read.iter().flat_map(|t| t.lists.iter().cloned()));
    let (guess_title, guess_artist) = local::guess(&folder.rel);
    let pick = |f: fn(&FileTags) -> Option<&String>| {
        local::most_common(read.iter().filter_map(|t| f(t.as_ref()).map(String::as_str)))
    };
    let title = pick(|t| t.album.as_ref()).unwrap_or(guess_title);
    let track_artists: HashSet<&str> = tracks.iter().filter_map(|t| t.3.artist.as_deref()).collect();
    let artist = pick(|t| t.albumartist.as_ref())
        .or_else(|| match track_artists.len() {
            0 => None,
            1 => track_artists.iter().next().map(|s| s.to_string()),
            _ => Some("Various Artists".to_owned()),
        })
        .unwrap_or(guess_artist);
    // A track's artist is kept only where it differs from the release's.
    let tracks: Vec<Trk> = tracks
        .into_iter()
        .map(|(_, _, _, mut t)| {
            if t.artist.as_deref() == Some(artist.as_str()) {
                t.artist = None;
            }
            t
        })
        .collect();
    let date = pick(|t| t.date.as_ref());
    let store = pick(|t| t.store.as_ref());
    let rel_files: Vec<(String, u64, Option<[u8; 32]>, bool)> = files
        .iter()
        .map(|(name, i)| {
            let f = &lib.index.files[*i].1;
            (name.clone(), f.size, f.blake3, audio.contains(i))
        })
        .collect();
    let (logs_or_cues, cd_audio) = (
        rel_files.iter().any(|(n, ..)| {
            let l = n.to_ascii_lowercase();
            l.ends_with(".log") || l.ends_with(".cue")
        }),
        formats.iter().all(|f| *f == PcmFormat::CD),
    );
    let kind = if logs_or_cues || (store.is_none() && cd_audio) { "cd" } else { "digital" };
    let thumb = cover(&rel_files).map(|b| (BlobHash(b), true));
    let id = local_id(lib, folder);
    let discs: HashSet<u32> = tracks.iter().map(|t| t.disc).collect();
    let rel = Rel {
        id,
        version: None,
        record: None,
        signer: None,
        authors: Vec::new(),
        records: 0,
        groups: Vec::new(),
        public: false,
        title,
        artist,
        kind,
        year: year_of(date.as_deref()),
        date,
        label: pick(|t| t.label.as_ref()),
        catalog: pick(|t| t.catalog.as_ref()),
        event: None,
        latin: None,
        format: main_format(formats),
        discs: discs.len(),
        tracks: 0..0,
        held: tracks.len(),
        seconds: tracks.iter().map(|t| t.seconds).sum(),
        size: rel_files.iter().map(|f| f.1).sum(),
        class: Class::Local,
        trusted_only: false,
        thumb,
        folder: Some((path, lib.shared(folder), lib.root_id(folder))),
        reach: (lib.shared(folder), vec![lib.root_id(folder)]),
        added_ms: folder.files.iter().map(|&i| lib.index.files[i].1.mtime_ms).max().unwrap_or(0),
        local: Some(parts.locals.len()),
        credits: Vec::new(),
        hay: String::new(),
        title_n: String::new(),
        artist_n: String::new(),
    };
    parts.locals.push(LocalFolder { files: rel_files, store });
    parts.push(rel, tracks);
}

/// The `id` of a folder's local release: `local-` and 32 hex characters, from the library folder and the path.
fn local_id(lib: &Lib<'_>, folder: &Folder) -> String {
    let mut h = blake3::Hasher::new();
    h.update(lib.index.roots[folder.root].path.to_string_lossy().as_bytes());
    h.update(b"\0");
    h.update(folder.rel.to_string_lossy().as_bytes());
    h.update(if folder.zip { b"\0zip" } else { b"\0dir" });
    format!("local-{}", &h.finalize().to_hex()[..32])
}

/// The cover image of a folder: the file `szn import` takes as the cover, else an image named like one.
fn cover(files: &[(String, u64, Option<[u8; 32]>, bool)]) -> Option<[u8; 32]> {
    use szn_rip::classify::{Kind, classify};
    let image = |n: &str| {
        let l = n.to_ascii_lowercase();
        [".jpg", ".jpeg", ".png"].iter().any(|e| l.ends_with(e))
    };
    let named = |n: &str| {
        let l = n.rsplit('/').next().unwrap_or(n).to_ascii_lowercase();
        ["front", "cover", "folder"].iter().any(|w| l.contains(w))
    };
    files
        .iter()
        .find(|f| image(&f.0) && matches!(classify(&f.0), Kind::File(FileRole::Cover)))
        .or_else(|| files.iter().find(|f| image(&f.0) && named(&f.0)))
        .and_then(|f| f.2)
}

/// The artists the releases' and tracks' credits name; `lists` are credits with the names their files list.
fn artists(c: &mut Catalog, lists: &[(String, Vec<String>)]) {
    let mut sp = Splitter::with_lists(
        c.rels.iter().map(|r| r.artist.as_str()).chain(c.tracks.iter().filter_map(|t| t.artist.as_deref())),
        lists,
    );
    let mut spellings: Vec<HashMap<String, usize>> = Vec::new();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut artists: Vec<Artist> = Vec::new();
    let mut id_of = |name: &str, artists: &mut Vec<Artist>, spellings: &mut Vec<HashMap<String, usize>>| {
        let n = norm(name);
        let at = *ids.entry(n.clone()).or_insert_with(|| {
            artists.push(Artist {
                name: String::new(),
                releases: Vec::new(),
                appears: Vec::new(),
                tracks: Vec::new(),
                seconds: 0.0,
                year: None,
                norm: n,
            });
            spellings.push(HashMap::new());
            artists.len() - 1
        });
        *spellings[at].entry(name.to_owned()).or_default() += 1;
        at
    };
    for ri in 0..c.rels.len() {
        let main: Vec<usize> =
            sp.split(&c.rels[ri].artist).iter().map(|n| id_of(n, &mut artists, &mut spellings)).collect();
        for &a in &main {
            artists[a].releases.push(ri);
        }
        for ti in c.rels[ri].tracks.clone() {
            let credit = c.tracks[ti].artist.as_deref().unwrap_or(&c.rels[ri].artist).to_owned();
            let ids: Vec<usize> = sp.split(&credit).iter().map(|n| id_of(n, &mut artists, &mut spellings)).collect();
            for &a in &ids {
                let x = &mut artists[a];
                x.tracks.push(ti);
                x.seconds += c.tracks[ti].seconds;
                if !main.contains(&a) && x.appears.last() != Some(&ri) {
                    x.appears.push(ri);
                }
            }
            c.tracks[ti].credits = ids;
        }
        c.rels[ri].credits = main;
    }
    for (a, sp) in artists.iter_mut().zip(spellings) {
        let best = sp.values().copied().max().unwrap_or(0);
        let mut names: Vec<String> = sp.into_iter().filter(|(_, n)| *n == best).map(|(s, _)| s).collect();
        names.sort();
        a.name = names.into_iter().next().unwrap_or_default();
        a.year = a.releases.iter().chain(&a.appears).filter_map(|&r| c.rels[r].year).max();
    }
    c.artist_ids = ids;
    c.artists = artists;
    c.splitter = Mutex::new(sp);
}

/// The node's private groups: their names, and the members of each with the name the group knows them by.
#[derive(Default)]
struct NodeGroups {
    names: HashMap<GroupId, String>,
    /// Each member (the founder included, removed ones not) with their groups and, first found, their name in one.
    members: HashMap<PublicKey, (Vec<GroupId>, Option<String>)>,
}

fn node_groups(node: &Node) -> Result<NodeGroups> {
    let mut out = NodeGroups::default();
    let mut list = node.store.private_groups()?;
    list.sort_by_key(|g| g.id);
    for g in list {
        for m in node.store.group_members(&g.id)?.into_iter().filter(|m| m.member) {
            let e = out.members.entry(m.key).or_default();
            e.0.push(g.id);
            if e.1.is_none() {
                e.1 = m.name().map(str::to_owned);
            }
        }
        out.names.insert(g.id, g.name);
    }
    Ok(out)
}

/// The node's identities, followed, trusted and blocked keys, the authors of visible records, and the members of the
/// node's groups. A member with no profile is named as the group knows them.
fn users(
    t: &TrustSets,
    profiles: &HashMap<PublicKey, Profile>,
    records: &HashMap<PublicKey, usize>,
    public_authors: &HashSet<PublicKey>,
    members: &HashMap<PublicKey, (Vec<GroupId>, Option<String>)>,
) -> Vec<User> {
    let mut keys: Vec<PublicKey> = Vec::new();
    let mut seen = HashSet::new();
    let blocked: Vec<PublicKey> = {
        let mut b: Vec<PublicKey> = t.blocked.iter().copied().collect();
        b.sort();
        b
    };
    let trusted: Vec<PublicKey> = {
        let mut b: Vec<PublicKey> = t.trusted.iter().copied().collect();
        b.sort();
        b
    };
    let mut authors: Vec<PublicKey> = records.keys().copied().collect();
    authors.sort();
    let mut in_groups: Vec<PublicKey> = members.keys().copied().collect();
    in_groups.sort();
    for k in t.local.iter().chain(&t.followed).chain(&trusted).chain(&blocked).chain(&authors).chain(&in_groups) {
        if seen.insert(*k) {
            keys.push(*k);
        }
    }
    keys.into_iter()
        .map(|k| {
            let p = profiles.get(&k);
            let m = members.get(&k);
            let name = p.map(|p| p.name.clone()).filter(|n| !n.is_empty()).or_else(|| m.and_then(|m| m.1.clone()));
            let fp = szn_model::fingerprint(&k, szn_model::KeyRole::Identity);
            let key = crate::views::root_text(&k);
            let name_n = norm(name.as_deref().unwrap_or(&fp));
            let class = user_class(t, &k);
            User {
                key: k,
                class,
                public: class != "other" || public_authors.contains(&k),
                priority: t.priority(&k),
                avatar: p.and_then(|p| p.avatar),
                records: records.get(&k).copied().unwrap_or(0),
                groups: m.map(|m| m.0.clone()).unwrap_or_default(),
                hay: hay(&[&name.as_deref().map(norm).unwrap_or_default(), &norm(&fp), &norm(&key)]),
                name,
                name_n,
            }
        })
        .collect()
}

/// A user's class: `own` for every identity of the node, `other` for the keys in no set.
pub(crate) fn user_class(t: &TrustSets, k: &PublicKey) -> &'static str {
    if t.is_local(k) {
        return "own";
    }
    match t.class(k) {
        AuthorClass::Own => "own",
        AuthorClass::Followed => "followed",
        AuthorClass::Trusted => "trusted",
        AuthorClass::Blocked => "blocked",
        AuthorClass::Unknown => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_norm_matches_normalise() {
        for s in ["  Hello   World ", "ABC-def", "a\tb\nc", "", "MiXeD 123 !?", "東方〜幻想郷", "Ｔｅｓｔ"] {
            assert_eq!(norm(s), szn_model::search::normalise(s), "{s:?}");
        }
    }

    #[test]
    fn formats_and_years() {
        assert_eq!(format_name(&PcmFormat { rate: 44100, bits: 16, channels: 2 }), "16/44.1");
        assert_eq!(format_name(&PcmFormat { rate: 96000, bits: 24, channels: 2 }), "24/96");
        assert_eq!(format_name(&PcmFormat { rate: 88200, bits: 24, channels: 2 }), "24/88.2");
        assert_eq!(year_of(Some("2001-03-04")), Some(2001));
        assert_eq!(year_of(Some("1999")), Some(1999));
        assert_eq!(year_of(Some("99")), None);
        assert_eq!(year_of(None), None);
    }
}
