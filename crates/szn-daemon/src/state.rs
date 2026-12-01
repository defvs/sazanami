//! The node: its data dir, keys, store, library and signing (SPEC §5, §10).
//!
//! Data dir layout (`--data-dir`, default `$XDG_DATA_HOME/sazanami`), on a local file system:
//!
//! | Path | What |
//! |---|---|
//! | `store.sqlite` | entries, blobs, library index, follows, caches (szn-store) |
//! | `device.key` | this computer's device key (0600) |
//! | `api.token` | the local API token (0600) |
//! | `api.json` | the running daemon's API address and PID, for the CLI |
//! | `daemon.lock` | held while a daemon runs |
//! | `config.toml` | settings, when the data dir was given with `--data-dir` |
//! | `downloads.json` | download jobs: what was asked, where it goes, how it ended |
//! | `net/` | the network layer's data: node key, peer cache, DHT records, download store |
//! | `cache/tracks`, `cache/outboards` | materialised tracks and outboards |
//! | `tmp/` | temporary audio (ffmpeg output) |

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow, bail};
use szn_audio::{Analyzer, AudioConfig};
use szn_model::validity::{Register, signing_ts};
use szn_model::{
    Device, Entry, EntryBody, EntryId, EntryStore, InsertOutcome, KeyRole, PublicKey, SecretKey, SignedEntry, entry_id,
    fingerprint, key_to_text,
};
use szn_store::Store;

use crate::config::Config;
use crate::keys;
use crate::library::{Library, LibraryBlobs, LibraryConfig};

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
    /// `device.key`.
    pub fn device_key(&self) -> PathBuf {
        self.data.join("device.key")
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
    /// `cache/`.
    pub fn cache(&self) -> PathBuf {
        self.data.join("cache")
    }
    /// `tmp/`.
    pub fn tmp(&self) -> PathBuf {
        self.data.join("tmp")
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
    use std::os::unix::fs::DirBuilderExt;
    if !p.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)
            .with_context(|| format!("creating {}", p.display()))?;
    }
    Ok(())
}

/// Signs a root-signed entry (`device`, `revoke`) with the root key.
pub fn sign_root(root: &SecretKey, body: EntryBody) -> Result<SignedEntry> {
    let e = Entry { v: 1, author: root.public(), signer: root.public(), ts: now_ms(), body };
    root.sign_entry(&e).ok_or_else(|| anyhow!("the entry cannot be encoded"))
}

/// `szn init`: creates the data dir, this computer's device key, the API token and the store, and authorises the
/// device with the root key (a new one, written to its own file, or an existing identity's).
pub fn init(paths: &Paths, root: RootSource, label: Option<String>) -> Result<InitReport> {
    make_dir_private(&paths.data)?;
    crate::fsck::check_local(&paths.data)?;
    if paths.device_key().exists() {
        bail!("{} already holds a node (device.key exists)", paths.data.display());
    }
    let (root_key, root_file) = match root {
        RootSource::New { out, passphrase } => {
            let k = SecretKey::generate()?;
            keys::save_root(&out, &k, passphrase.as_deref())?;
            (k, Some(out))
        }
        RootSource::Existing(k) => (k, None),
    };
    let device = SecretKey::generate()?;
    keys::save_device(&paths.device_key(), &device)?;
    if !paths.token().exists() {
        keys::write_private(&paths.token(), random_hex(32)?.as_bytes())?;
    }
    let store = Store::open(&paths.store())?;
    store.set_identity(&root_key.public())?;
    let entry = sign_root(&root_key, EntryBody::Device(Device { key: device.public(), label }))?;
    match store.insert(&entry)? {
        InsertOutcome::Stored | InsertOutcome::Known => {}
        other => bail!("the device entry was not stored: {other:?}"),
    }
    store.keep(&entry_id(&entry.entry_bytes))?;
    Ok(InitReport { identity: root_key.public(), device: device.public(), root_file })
}

/// The running node's state shared by the API and background tasks.
pub struct Node {
    /// Data dir files.
    pub paths: Paths,
    /// Settings.
    pub config: Config,
    /// The store.
    pub store: Arc<Store>,
    /// Audio decoding.
    pub analyzer: Analyzer,
    /// This computer's device key.
    pub device: SecretKey,
    /// The identity.
    pub identity: PublicKey,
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
}

impl Node {
    /// Opens a node's data dir (after `szn init`).
    pub fn open(paths: Paths, config: Config) -> Result<Arc<Self>> {
        crate::fsck::check_local(&paths.data)?;
        if !paths.device_key().exists() {
            bail!("{} holds no node; run `szn init` first", paths.data.display());
        }
        let device = keys::load_device(&paths.device_key())?;
        let store = Arc::new(Store::open(&paths.store())?);
        let identity = store.identity()?.ok_or_else(|| anyhow!("the store has no identity; run `szn init`"))?;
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
        let blobs = Arc::new(LibraryBlobs::new(store.clone()));
        Ok(Arc::new(Self {
            paths,
            config,
            store,
            analyzer,
            device,
            identity,
            library,
            blobs,
            ar: Default::default(),
            imports: Default::default(),
            sign: Mutex::new(()),
        }))
    }

    /// The identity as text (`szn1…`).
    pub fn identity_text(&self) -> String {
        key_to_text(&self.identity, KeyRole::Identity)
    }

    /// The identity's fingerprint.
    pub fn identity_fp(&self) -> String {
        fingerprint(&self.identity, KeyRole::Identity)
    }

    /// Signs an entry with the device key (`ts` by the register rule of SPEC §5 Clocks), stores it and keeps it.
    pub fn publish(&self, body: EntryBody) -> Result<EntryId> {
        let _g = self.sign.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let ts = match Register::of(&body) {
            Some(r) => signing_ts(now, self.store.register_ts(&self.identity, &r)?),
            None => now,
        };
        let e = Entry { v: 1, author: self.identity, signer: self.device.public(), ts, body };
        let signed = self.device.sign_entry(&e).ok_or_else(|| anyhow!("the entry cannot be encoded"))?;
        let id = entry_id(&signed.entry_bytes);
        match self.store.insert(&signed)? {
            InsertOutcome::Stored | InsertOutcome::Known => {}
            InsertOutcome::Invalid(why) => bail!("the new entry is invalid: {why}"),
            other => bail!("the new entry was not stored: {other:?}"),
        }
        self.store.keep(&id)?;
        Ok(id)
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
