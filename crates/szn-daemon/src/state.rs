//! The node: its data dir, keys, store, library and signing (SPEC §5, §10).
//!
//! Data dir layout (`--data-dir`, default [`crate::config::default_data_dir`]), on a local file system:
//!
//! | Path | What |
//! |---|---|
//! | `store.sqlite` | entries, blobs, library index, follows, caches (szn-store) |
//! | `identities/<szn1…>.key` | this node's device key for each identity it holds (private: 0600, or an owner-only access list on Windows) |
//! | `identities.new/` | `identities/` while `szn init` makes the node; one left behind (a setup cut short) is removed by the next init, with the store it made ([`init_then`]) |
//! | `api.token` | the local API token (private) |
//! | `api.json` | the running daemon's API address and PID, for the CLI |
//! | `daemon.lock` | held while a daemon runs |
//! | `config.toml` | settings, when the data dir was given with `--data-dir` |
//! | `downloads.json` | download jobs: what was asked, where it goes, how it ended |
//! | `net/` | the network layer's data: node key, peer cache, DHT records, download store |
//! | `groups/<group ID>/net/` | a private group's node: its own node key, peer cache, listen ports, download store (SPEC §13) |
//! | `cache/tracks`, `cache/outboards`, `cache/members` | materialised tracks, outboards, inflated ZIP members |
//! | `tmp/` | temporary audio (ffmpeg output) |

#![allow(clippy::disallowed_methods, reason = "the data folder")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{Context, Result, anyhow, bail};
use szn_audio::{Analyzer, AudioConfig};
use szn_model::validity::{Register, signing_ts};
use szn_model::{
    Device, Entry, EntryBody, EntryId, EntryStore, GroupId, InsertOutcome, KeyRole, PcmId, PublicKey, SecretKey,
    SignedEntry, entry_id, fingerprint, key_to_text,
};
use szn_store::{GroupScope, Store};

use crate::config::Config;
use crate::keys;
use crate::library::{Library, LibraryBlobs, LibraryConfig};

/// The share of `track_cache_bytes` that holds inflated ZIP members (`cache/members`): an eighth.
const MEMBER_CACHE_SHARE: u64 = 8;

/// The files of a data dir.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The data dir.
    pub data: PathBuf,
}

impl Paths {
    /// The data dir `data`.
    pub fn new(data: impl Into<PathBuf>) -> Self {
        Self { data: data.into() }
    }
    /// `store.sqlite`.
    pub fn store(&self) -> PathBuf {
        self.data.join("store.sqlite")
    }
    /// `identities/`.
    pub fn identities(&self) -> PathBuf {
        self.data.join("identities")
    }
    /// `identities/<szn1…>.key`: this node's device key for an identity.
    pub fn device_key(&self, identity: &PublicKey) -> PathBuf {
        self.identities().join(key_file_name(identity))
    }
    /// Whether the data dir holds a node (`szn init` ran).
    pub fn holds_node(&self) -> bool {
        self.identities().is_dir()
    }
    /// `api.token`.
    pub fn token(&self) -> PathBuf {
        self.data.join("api.token")
    }
    /// `api.json`.
    pub fn api(&self) -> PathBuf {
        self.data.join("api.json")
    }
    /// `daemon.lock`.
    pub fn lock(&self) -> PathBuf {
        self.data.join("daemon.lock")
    }
    /// `net/`.
    pub fn net(&self) -> PathBuf {
        self.data.join("net")
    }
    /// `groups/`: the private groups' nodes.
    pub fn groups(&self) -> PathBuf {
        self.data.join("groups")
    }
    /// `groups/<group ID>/`.
    pub fn group(&self, id: &GroupId) -> PathBuf {
        self.groups().join(id.to_hex())
    }
    /// `groups/<group ID>/net/`: the group node's data (SPEC §13).
    pub fn group_net(&self, id: &GroupId) -> PathBuf {
        self.group(id).join("net")
    }
    /// `cache/`.
    pub fn cache(&self) -> PathBuf {
        self.data.join("cache")
    }
    /// `tmp/`.
    pub fn tmp(&self) -> PathBuf {
        self.data.join("tmp")
    }
    /// `facts.pending`: the record whose logs the facts worker is checking ([`crate::checks::Pending`]).
    pub fn facts_pending(&self) -> PathBuf {
        self.data.join("facts.pending")
    }
}

/// Where the root key of `szn init` comes from.
pub enum RootSource {
    /// A new identity: the root key is written to `out`, encrypted when a passphrase is given.
    New {
        /// The root key file to write.
        out: PathBuf,
        /// Its passphrase.
        passphrase: Option<String>,
    },
    /// An existing identity: this computer becomes one more device of it.
    Existing(SecretKey),
}

/// What `szn init` did.
pub struct InitReport {
    /// The identity (root key).
    pub identity: PublicKey,
    /// This computer's device key.
    pub device: PublicKey,
    /// The root key file written, for a new identity.
    pub root_file: Option<PathBuf>,
    /// The recovery words of a new identity's root key (SPEC §5), shown once.
    pub words: Option<String>,
}

/// Unix time in ms.
pub fn now_ms() -> u64 {
    szn_store::system_clock()
}

/// A random hex string of `n` bytes.
pub fn random_hex(n: usize) -> Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| anyhow!("random: {e}"))?;
    Ok(hex::encode(b))
}

fn make_dir_private(p: &Path) -> Result<()> {
    if !p.exists() {
        szn_sys::private::create_dir_all(p).with_context(|| format!("creating {}", p.display()))?;
    }
    Ok(())
}

/// Signs a root-signed entry (`device`, `revoke`) with the root key.
pub fn sign_root(root: &SecretKey, body: EntryBody) -> Result<SignedEntry> {
    let e = Entry { v: 1, author: root.public(), signer: root.public(), ts: now_ms(), body };
    root.sign_entry(&e).ok_or_else(|| anyhow!("the entry cannot be encoded"))
}

/// `szn init`: creates the data dir, this computer's device key, the API token and the store, and authorises the
/// device with the root key (a new one, written to its own file, or an existing identity's). All or nothing, as
/// [`init_then`].
pub fn init(paths: &Paths, root: RootSource, label: Option<String>) -> Result<InitReport> {
    init_then(paths, root, label, |_| Ok(())).map(|(r, ())| r)
}

/// [`init`], then `then` on the new node (`szn init --backup` restores the backup into it), all or nothing: when a
/// step of either fails, what they made is removed again (the data dir's new files and folders, the data dir itself
/// when it made it, a new identity's root key file), so that the data dir is as it was and can be set up again. The
/// node is in place only at the end of init, when `identities.new/` becomes `identities/` (the folder that says the
/// data dir holds a node): a setup cut short before that (the process killed) leaves no node, and the next init
/// removes what it made.
pub fn init_then<T>(
    paths: &Paths,
    root: RootSource,
    label: Option<String>,
    then: impl FnOnce(&InitReport) -> Result<T>,
) -> Result<(InitReport, T)> {
    let mut undo = Undo { data: paths.data.clone(), made_dir: !paths.data.exists(), before: None, root_file: None };
    make_dir_private(&paths.data)?;
    let r = init_steps(paths, root, label, then, &mut undo);
    if r.is_ok() {
        undo.made_dir = false;
        undo.before = None;
        undo.root_file = None;
    }
    r
}

fn init_steps<T>(
    paths: &Paths,
    root: RootSource,
    label: Option<String>,
    then: impl FnOnce(&InitReport) -> Result<T>,
    undo: &mut Undo,
) -> Result<(InitReport, T)> {
    crate::fsck::check_local(&paths.data)?;
    if paths.holds_node() {
        bail!("{} already holds a node", paths.data.display());
    }
    clear_cut_short(paths)?;
    undo.before = Some(names(&paths.data)?);
    let (root_key, root_file) = match root {
        RootSource::New { out, passphrase } => {
            let k = SecretKey::generate()?;
            if std::fs::symlink_metadata(&out).is_err() {
                undo.root_file = Some(out.clone());
            }
            keys::save_root(&out, &k, passphrase.as_deref())?;
            (k, Some(out))
        }
        RootSource::Existing(k) => (k, None),
    };
    let words = root_file.as_ref().map(|_| szn_model::phrase::to_words(&root_key.seed()));
    let device = SecretKey::generate()?;
    let staging = staging(paths);
    make_dir_private(&staging)?;
    if std::fs::symlink_metadata(paths.store()).is_err() {
        keys::write_private(&staging.join(STORE_MADE), b"")?;
    }
    keys::save_device(&staging.join(key_file_name(&root_key.public())), &device)?;
    if !paths.token().exists() {
        keys::write_private(&paths.token(), random_hex(32)?.as_bytes())?;
    }
    {
        let store = Store::open(&paths.store())?;
        store.set_identity(&root_key.public())?;
        let entry = sign_root(&root_key, EntryBody::Device(Device { key: device.public(), label }))?;
        match store.insert(&entry)? {
            InsertOutcome::Stored | InsertOutcome::Known => {}
            other => bail!("the device entry was not stored: {other:?}"),
        }
        store.keep(&entry_id(&entry.entry_bytes))?;
    }
    std::fs::rename(&staging, paths.identities())
        .with_context(|| format!("renaming {} to {}", staging.display(), paths.identities().display()))?;
    // Left behind (the process killed just now), it is a stray file that nothing reads.
    let _ = std::fs::remove_file(paths.identities().join(STORE_MADE));
    let report = InitReport { identity: root_key.public(), device: device.public(), root_file, words };
    let t = then(&report)?;
    Ok((report, t))
}

/// `identities.new/`: `identities/` while init makes the node.
fn staging(paths: &Paths) -> PathBuf {
    paths.data.join("identities.new")
}

/// A file in `identities.new/`: the init made `store.sqlite` (there was none).
const STORE_MADE: &str = "store.made";

/// The name of the device key file of `identity` in `identities/`.
fn key_file_name(identity: &PublicKey) -> String {
    format!("{}.key", key_to_text(identity, KeyRole::Identity))
}

/// The names in a folder.
fn names(dir: &Path) -> Result<std::collections::HashSet<std::ffi::OsString>> {
    let list = std::fs::read_dir(dir).and_then(|l| l.map(|e| e.map(|e| e.file_name())).collect());
    list.with_context(|| format!("listing {}", dir.display()))
}

/// A setup cut short (`identities.new/` without `identities/`): removes the store it made, then its
/// `identities.new/`. The API token stays (the new node takes it).
fn clear_cut_short(paths: &Paths) -> Result<()> {
    let staging = staging(paths);
    if std::fs::symlink_metadata(&staging).is_err() {
        return Ok(());
    }
    tracing::warn!("{}: a setup was cut short there; removing what it made", paths.data.display());
    if std::fs::symlink_metadata(staging.join(STORE_MADE)).is_ok() {
        let store = paths.store().into_os_string();
        for end in ["", "-wal", "-shm", "-journal"] {
            let mut f = store.clone();
            f.push(end);
            match std::fs::remove_file(&f) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("removing {}", Path::new(&f).display()));
                }
                _ => {}
            }
        }
    }
    std::fs::remove_dir_all(&staging).with_context(|| format!("removing {}", staging.display()))
}

/// What a failed init removes when dropped: the data dir's files and folders that were not in it before (`before`,
/// once known), the root key file it wrote, and the data dir when it made it (empty by then).
struct Undo {
    data: PathBuf,
    made_dir: bool,
    before: Option<std::collections::HashSet<std::ffi::OsString>>,
    root_file: Option<PathBuf>,
}

impl Drop for Undo {
    fn drop(&mut self) {
        let failed = |what: &Path, e: std::io::Error| {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!("removing {} after a failed setup: {e}", what.display());
            }
        };
        if let Some(before) = &self.before {
            match std::fs::read_dir(&self.data) {
                Ok(list) => {
                    for e in list.flatten().filter(|e| !before.contains(&e.file_name())) {
                        let p = e.path();
                        let r = match e.file_type() {
                            Ok(t) if t.is_dir() => std::fs::remove_dir_all(&p),
                            _ => std::fs::remove_file(&p),
                        };
                        if let Err(e) = r {
                            failed(&p, e);
                        }
                    }
                }
                Err(e) => failed(&self.data, e),
            }
        }
        if let Some(f) = &self.root_file
            && let Err(e) = std::fs::remove_file(f)
        {
            failed(f, e);
        }
        if self.made_dir {
            let _ = std::fs::remove_dir(&self.data);
        }
    }
}

/// One identity the node holds, with this node's device key for it.
pub struct Local {
    /// The identity (root key).
    pub identity: PublicKey,
    /// This node's device key for it.
    pub device: SecretKey,
}

/// What a node can do as one of its identities, from its device key's `device` and `revoke` entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// The device key is authorised: the node signs as the identity.
    Active,
    /// No `device` entry for the device key is held yet (a joined identity whose root key holder has not added it).
    Waiting,
    /// The device key was revoked.
    Revoked,
}

impl Standing {
    /// `active`, `waiting` or `revoked`.
    pub fn name(self) -> &'static str {
        match self {
            Standing::Active => "active",
            Standing::Waiting => "waiting",
            Standing::Revoked => "revoked",
        }
    }
}

/// The running node's state shared by the API and background tasks.
pub struct Node {
    /// Data dir files.
    pub paths: Paths,
    /// Settings, as read at start (the download folder can change since: [`Node::download_dir`]).
    pub config: Config,
    /// The settings file, which `POST /api/settings` writes.
    pub config_file: PathBuf,
    /// The download folder.
    download_dir: RwLock<PathBuf>,
    /// Serialises changes of the settings.
    pub(crate) settings: Mutex<()>,
    /// The store.
    pub store: Arc<Store>,
    /// Audio decoding.
    pub analyzer: Analyzer,
    /// The main identity: its follows drive browsing, search, ranking and downloads, and commands act as it unless
    /// told otherwise (`as`).
    pub identity: PublicKey,
    /// Every identity the node holds, the main one first.
    locals: RwLock<Vec<Arc<Local>>>,
    /// The library.
    pub library: Arc<Library>,
    /// Blobs: the store, then library files.
    pub blobs: Arc<LibraryBlobs>,
    /// AccurateRip lookups.
    pub ar: crate::checks::ArCache,
    /// Imports under review.
    pub imports: crate::imports::Imports,
    /// Serialises signing (register timestamps).
    sign: Mutex<()>,
    /// The settings in use: `config` with the changes made since the start ([`crate::settings`]).
    live: RwLock<Config>,
    /// Materialised tracks, shared by serving, rebuilding and playing; opened on first use.
    track_cache: Mutex<Option<Arc<szn_audio::trackcache::TrackCache>>>,
    /// Outboards served to peers; opened on first use.
    outboard_cache: Mutex<Option<Arc<szn_audio::obcache::OutboardCache>>>,
    /// Playing tracks (`/api/play`).
    pub player: crate::play::Player,
}

impl Node {
    /// Opens a node's data dir (after `szn init`), with the settings read from `config_file`.
    pub fn open(paths: Paths, config: Config, config_file: PathBuf) -> Result<Arc<Self>> {
        crate::fsck::check_local(&paths.data)?;
        if !paths.holds_node() {
            if paths.data.join("device.key").exists() {
                bail!("{} was made by an older szn; make a new node with `szn init`", paths.data.display());
            }
            bail!("{} holds no node; run `szn init` first", paths.data.display());
        }
        let store = Arc::new(Store::open(&paths.store())?);
        let identity = store.identity()?.ok_or_else(|| anyhow!("the store has no identity; run `szn init`"))?;
        let mut locals = Vec::new();
        for id in store.identities()? {
            let device = keys::load_device(&paths.device_key(&id))?;
            locals.push(Arc::new(Local { identity: id, device }));
        }
        store.set_cache_limit(config.entry_cache_bytes)?;
        for d in [paths.tmp(), paths.cache(), paths.net()] {
            make_dir_private(&d)?;
        }
        let analyzer = Analyzer::new(AudioConfig {
            ffmpeg: config.ffmpeg.clone(),
            ffprobe: config.ffprobe.clone(),
            temp_dir: paths.tmp(),
        });
        let library = Library::new(
            store.clone(),
            analyzer.clone(),
            LibraryConfig {
                rescan_interval: std::time::Duration::from_secs(config.rescan_minutes * 60),
                watch: config.watch,
                threads: 0,
                debounce: std::time::Duration::from_secs(2),
            },
        );
        let members = szn_audio::dircache::DirCache::open(
            &paths.cache().join("members"),
            "bin",
            config.track_cache_bytes / MEMBER_CACHE_SHARE,
        )?;
        let blobs = Arc::new(LibraryBlobs::new(store.clone()).with_members(members));
        let download_dir = RwLock::new(config.download_dir(&paths.data));
        Ok(Arc::new(Self {
            paths,
            live: RwLock::new(config.clone()),
            track_cache: Default::default(),
            outboard_cache: Default::default(),
            player: Default::default(),
            config,
            config_file,
            download_dir,
            settings: Mutex::new(()),
            store,
            analyzer,
            identity,
            locals: RwLock::new(locals),
            library,
            blobs,
            ar: Default::default(),
            imports: Default::default(),
            sign: Mutex::new(()),
        }))
    }

    /// The download folder (the `download_dir` setting, or its default).
    pub fn download_dir(&self) -> PathBuf {
        self.download_dir.read().unwrap().clone()
    }

    pub(crate) fn set_download_dir(&self, dir: PathBuf) {
        *self.download_dir.write().unwrap() = dir;
    }

    /// The settings in use: as read at the start, with the changes made since that apply at once (those that wait
    /// for a restart too, as written).
    pub fn settings(&self) -> Config {
        self.live.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn set_settings(&self, c: Config) {
        *self.live.write().unwrap_or_else(|e| e.into_inner()) = c;
    }

    /// The materialised track cache (`cache/tracks`): `track_cache_bytes` but the share of the member cache.
    pub fn track_cache(&self) -> Result<Arc<szn_audio::trackcache::TrackCache>> {
        let mut c = self.track_cache.lock().unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            let dir = self.paths.cache().join("tracks");
            let cap = self.config.track_cache_bytes - self.config.track_cache_bytes / MEMBER_CACHE_SHARE;
            *c = Some(Arc::new(szn_audio::trackcache::TrackCache::open(&dir, cap)?));
        }
        Ok(c.clone().expect("opened"))
    }

    /// The outboard cache (`cache/outboards`) the node serves from: outboards of the tracks of shared folders
    /// (computed from their files or materialised copies), of the blobs the node serves, and those received from
    /// peers.
    pub fn outboard_cache(&self) -> Result<Arc<szn_audio::obcache::OutboardCache>> {
        let tracks = self.track_cache()?;
        let mut c = self.outboard_cache.lock().unwrap_or_else(|e| e.into_inner());
        if c.is_none() {
            let dir = self.paths.cache().join("outboards");
            let shared: Arc<dyn szn_audio::track::TrackLocator> =
                Arc::new(crate::library::StoreLocator::new(self.store.clone(), true));
            // A blob only groups' entries name is not vouched for publicly; groups' nodes use scoped views.
            let blobs: Arc<dyn szn_model::BlobStore> = Arc::new(self.blobs.scoped(szn_store::Shares::Public));
            let cache =
                szn_audio::obcache::OutboardCache::open(&dir, self.config.outboard_cache_bytes, self.analyzer.clone())?
                    .with_tracks(shared, Some(tracks))
                    .with_blobs(blobs);
            *c = Some(Arc::new(cache));
        }
        Ok(c.clone().expect("opened"))
    }

    /// Drops from the caches what no library folder shared publicly or with a group holds any more, after a folder
    /// was un-shared or removed (SPEC §10, Library; §13): materialised tracks, and outboards (but those of tracks a
    /// download holds). Serving checks the shared folders anyway; this keeps no copy of them either.
    pub fn sweep_caches(&self) -> Result<()> {
        use szn_store::Shares;
        let tracks = self.track_cache()?;
        let mut dropped = (0, 0);
        for pcm in tracks.keys() {
            if !self.store.holds_track_in(&pcm, Shares::Any)? {
                tracks.remove(&pcm);
                dropped.0 += 1;
            }
        }
        let shared: Arc<dyn szn_audio::track::TrackLocator> =
            Arc::new(crate::library::StoreLocator::in_folders(self.store.clone(), Shares::Any));
        let outboards = self.outboard_cache()?.scoped(shared, Arc::new(self.blobs.scoped(Shares::Any)));
        for id in outboards.keys() {
            if !outboards.vouches(&id)? && !self.store.download_track_held(&PcmId(id.0))? {
                outboards.remove(&id);
                dropped.1 += 1;
            }
        }
        let members = self.blobs.sweep_members()?;
        if dropped != (0, 0) || members > 0 {
            tracing::info!(
                "caches: dropped {} materialised tracks, {} outboards and {members} inflated ZIP members no shared \
                 folder holds",
                dropped.0,
                dropped.1
            );
        }
        Ok(())
    }

    /// An identity's profile name and fingerprint, or its fingerprint, for messages.
    pub fn label(&self, identity: &PublicKey) -> String {
        let fp = fingerprint(identity, KeyRole::Identity);
        match crate::show::name_of(self, identity) {
            Some(n) => format!("{n} ({fp})"),
            None => fp,
        }
    }

    /// The identity as text (`szn1…`).
    pub fn identity_text(&self) -> String {
        key_to_text(&self.identity, KeyRole::Identity)
    }

    /// The identity's fingerprint.
    pub fn identity_fp(&self) -> String {
        fingerprint(&self.identity, KeyRole::Identity)
    }

    /// The identities the node holds, the main one first.
    pub fn locals(&self) -> Vec<Arc<Local>> {
        self.locals.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// One of the node's identities.
    pub fn local(&self, identity: &PublicKey) -> Result<Arc<Local>> {
        self.locals().into_iter().find(|l| l.identity == *identity).ok_or_else(|| {
            anyhow!("{} is not an identity of this node (szn identity list)", key_to_text(identity, KeyRole::Identity))
        })
    }

    /// This node's device key for one of its identities.
    pub fn device_of(&self, identity: &PublicKey) -> Option<PublicKey> {
        self.locals().iter().find(|l| l.identity == *identity).map(|l| l.device.public())
    }

    /// Whether the node can sign as one of its identities.
    pub fn standing(&self, local: &Local) -> Result<Standing> {
        Ok(match self.store.device_status(&local.identity, &local.device.public())? {
            szn_store::DeviceState::Authorised => Standing::Active,
            szn_store::DeviceState::Unknown => Standing::Waiting,
            szn_store::DeviceState::Revoked => Standing::Revoked,
        })
    }

    /// Adds an identity to the node with a new device key for it, or returns the one it holds. The device key still
    /// needs a `device` entry signed with the identity's root key before the node can sign as it.
    pub fn add_identity(&self, identity: &PublicKey) -> Result<(Arc<Local>, bool)> {
        let _g = self.sign.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(l) = self.local(identity) {
            return Ok((l, false));
        }
        let device = SecretKey::generate()?;
        make_dir_private(&self.paths.identities())?;
        keys::save_device(&self.paths.device_key(identity), &device)?;
        self.store.add_identity(identity)?;
        let l = Arc::new(Local { identity: *identity, device });
        self.locals.write().unwrap_or_else(|e| e.into_inner()).push(l.clone());
        Ok((l, true))
    }

    /// The identity named by `name` (`--as`): its `szn1…` key or follow link, the start of its fingerprint (4
    /// characters or more, `szn1` optional), or its profile name (any case); the main identity when `None` or
    /// empty. It must be one of the node's identities and the name must pick exactly one.
    pub fn resolve_as(&self, name: Option<&str>) -> Result<PublicKey> {
        let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) else { return Ok(self.identity) };
        let locals = self.locals();
        let list = || {
            locals
                .iter()
                .map(|l| {
                    let fp = fingerprint(&l.identity, KeyRole::Identity);
                    match crate::show::name_of(self, &l.identity) {
                        Some(n) => format!("{fp} ({n})"),
                        None => fp,
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        if let Ok(k) = crate::resolve::identity_key(name) {
            return match locals.iter().find(|l| l.identity == k) {
                Some(l) => Ok(l.identity),
                None => bail!("{name} is not an identity of this node; it holds {}", list()),
            };
        }
        let lower = name.to_lowercase();
        let prefix = lower.strip_prefix("szn1").unwrap_or(&lower);
        let found: Vec<PublicKey> = locals
            .iter()
            .filter(|l| {
                (prefix.len() >= 4 && fingerprint(&l.identity, KeyRole::Identity).starts_with(prefix))
                    || crate::show::name_of(self, &l.identity).is_some_and(|n| n.to_lowercase() == lower)
            })
            .map(|l| l.identity)
            .collect();
        match found.as_slice() {
            [k] => Ok(*k),
            [] => bail!("no identity of this node is called {name}; it holds {}", list()),
            _ => bail!("{name} names more than one identity of this node; use a longer fingerprint: {}", list()),
        }
    }

    /// The identity a signing request acts as ([`Node::resolve_as`]), refused before anything else when the node
    /// cannot sign as it (see [`Node::can_sign`]).
    pub fn signer(&self, as_: Option<&str>) -> Result<PublicKey> {
        let identity = self.resolve_as(as_)?;
        self.can_sign(&identity)?;
        Ok(identity)
    }

    /// The node's keys for an identity it can sign as: refused while the device key has no `device` entry (a joined
    /// identity waiting for its root key holder) and once it is revoked.
    pub fn can_sign(&self, identity: &PublicKey) -> Result<Arc<Local>> {
        let local = self.local(identity)?;
        let device = local.device.public();
        match self.standing(&local)? {
            Standing::Active => Ok(local),
            Standing::Waiting => bail!(
                "cannot sign as {} yet: waiting for the founder to add this node's device key {} \
                 (szn device add, with the root key)",
                self.label(identity),
                crate::views::device_text(&device)
            ),
            Standing::Revoked => bail!(
                "cannot sign as {}: this node's device key {} was revoked",
                self.label(identity),
                crate::views::device_text(&device)
            ),
        }
    }

    /// Signs an entry as the main identity; see [`Node::publish_as`].
    pub fn publish(&self, body: EntryBody) -> Result<EntryId> {
        self.publish_as(&self.identity, body)
    }

    /// Signs an entry as one of the node's identities with the node's device key for it (`ts` by the register rule
    /// of SPEC §5 Clocks), stores it and keeps it. Refused while the device key has no `device` entry (a joined
    /// identity waiting for its root key holder) and once it is revoked.
    pub fn publish_as(&self, identity: &PublicKey, body: EntryBody) -> Result<EntryId> {
        self.publish_in(identity, body, None)
    }

    /// [`Node::publish_as`] for a private group (SPEC §13): the entry carries the group's ID and is stored through
    /// the group's scope. A charter (`group`) carries no group field and is the group: pass `None`. `member`,
    /// `unmember` and `peer` get their `ts` by the register rule.
    pub fn publish_in(&self, identity: &PublicKey, body: EntryBody, group: Option<&GroupId>) -> Result<EntryId> {
        let local = self.can_sign(identity)?;
        let device = local.device.public();
        let _g = self.sign.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let ts = match (&body, group) {
            (EntryBody::Member(m), Some(g)) => signing_ts(now, self.store.group_cert_ts(g, &m.key)?),
            (EntryBody::Unmember(m), Some(g)) => signing_ts(now, self.store.group_cert_ts(g, &m.key)?),
            (EntryBody::Peer(_), Some(g)) => signing_ts(now, self.store.group_peer_ts(g, &device)?),
            _ => match Register::of(&body) {
                Some(r) => signing_ts(now, self.store.register_ts(identity, &r)?),
                None => now,
            },
        };
        let charter = matches!(body, EntryBody::Group(_));
        let e = Entry { v: 1, author: *identity, signer: device, ts, body };
        let field = if charter { None } else { group };
        let signed = local.device.sign_entry_in(&e, field).ok_or_else(|| anyhow!("the entry cannot be encoded"))?;
        let id = entry_id(&signed.entry_bytes);
        let scope = match (charter, group) {
            (true, _) => Some(GroupId(id.0)),
            (false, g) => g.copied(),
        };
        let outcome = match scope {
            Some(g) => GroupScope::new(self.store.clone(), g).insert(&signed)?,
            None => self.store.insert(&signed)?,
        };
        match outcome {
            InsertOutcome::Stored | InsertOutcome::Known => {}
            InsertOutcome::Invalid(why) => bail!("the new entry is invalid: {why}"),
            other => bail!("the new entry was not stored: {other:?}"),
        }
        self.store.keep(&id)?;
        Ok(id)
    }

    /// Drops the feeds of the authors the node no longer replicates, but for what the user downloaded or holds
    /// tracks of (SPEC §6 "Leaving the replicated feeds"). Called after anything that can change the trust sets, after
    /// each sync round, and at start. A failure is logged: the next call does the work.
    pub fn drop_unreplicated(&self) {
        match self.store.drop_unreplicated() {
            Ok(l) if l.authors > 0 => tracing::info!(
                "dropped the feeds of {} authors no longer replicated: {} entries, {} kept",
                l.authors,
                l.entries,
                l.kept
            ),
            Ok(_) => {}
            Err(e) => tracing::warn!("dropping the feeds of authors no longer replicated: {e:#}"),
        }
    }

    /// Stores an entry signed elsewhere (a `device` or `revoke` signed with the root key by the CLI).
    pub fn submit(&self, signed: &SignedEntry) -> Result<(EntryId, InsertOutcome)> {
        let id = entry_id(&signed.entry_bytes);
        let out = self.store.insert(signed)?;
        if matches!(out, InsertOutcome::Stored | InsertOutcome::Known | InsertOutcome::Pending(_)) {
            self.store.keep(&id)?;
        }
        Ok((id, out))
    }
}
