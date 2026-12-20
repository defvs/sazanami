//! The node in the app's process: `szn daemon` run on a thread of this library (SPEC §10), its state, and the client
//! of its API.
//!
//! The API listens on an ephemeral loopback port (the client finds it in `api.json`), so two builds of the app (a
//! release and a nightly) or a `szn` in Termux never fight over the default port 7740.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use szn_daemon::client::Client;
use szn_daemon::run::{self, Options, Stop};
use szn_daemon::state::Paths;

use crate::backup::{self, BackupContents, BackupFile, Held};
use crate::identity::{self, Identity, NewIdentity};
use crate::{ApiAnswer, SznError, api, fd, log, roots};

/// How often a starting node is asked whether its API answers.
const POLL: Duration = Duration::from_millis(100);

/// What the node is doing.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum NodeState {
    /// The data folder holds no node: the app shows its setup.
    NoNode,
    /// Set up, not running.
    Stopped,
    /// Started; its API does not answer yet.
    Starting,
    /// Its API answers, at `api` (`http://127.0.0.1:<port>`).
    Running {
        /// The API's base URL.
        api: String,
    },
    /// Asked to stop.
    Stopping,
    /// It stopped on an error, or never came up.
    Failed {
        /// What went wrong.
        message: String,
    },
}

/// Told of every change of the node's state, on a thread of this library, in order; each call gives the state as
/// it is then. Implemented in Kotlin.
#[uniffi::export(with_foreign)]
pub trait NodeListener: Send + Sync {
    /// The node's state changed.
    fn on_state(&self, state: NodeState);
}

struct Shared {
    state: NodeState,
    /// Bumped at each start: a run that ended or came up after another start began is ignored.
    run: u64,
    stop: Option<Stop>,
    stop_asked: bool,
    /// Started while the last run still stopped: the next run starts as that one ends ([`Inner::ended`]).
    restart: bool,
    thread: Option<JoinHandle<()>>,
    client: Option<Arc<Client>>,
    listener: Option<Arc<dyn NodeListener>>,
}

struct Inner {
    data: PathBuf,
    shared: Mutex<Shared>,
    /// The file the node keeps for Android's backup (`Options::system_backup`), from the next start.
    system_backup: Mutex<Option<PathBuf>>,
    /// A restore in progress (backup.rs).
    held: Mutex<Held>,
    /// Wakes the thread that tells the listener.
    notify: Mutex<Sender<()>>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Sets the state (with the lock held) and wakes the listener's thread.
    fn set(&self, s: &mut Shared, state: NodeState) {
        if s.state != state {
            tracing::info!("node: {state:?}");
            s.state = state;
            let _ = self.notify.lock().unwrap_or_else(|e| e.into_inner()).send(());
        }
    }

    /// The node's run `run` ended; the next one starts when a start came while it stopped.
    fn ended(self: &Arc<Self>, run: u64, r: std::thread::Result<anyhow::Result<()>>) {
        let mut s = self.lock();
        if s.run != run {
            return;
        }
        s.client = None;
        s.stop = None;
        let state = match r {
            Ok(Ok(())) => NodeState::Stopped,
            Ok(Err(e)) if s.stop_asked => {
                tracing::warn!("the node stopped with an error: {e:#}");
                NodeState::Stopped
            }
            Ok(Err(e)) => NodeState::Failed { message: format!("{e:#}") },
            Err(p) => {
                let what = p
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| p.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                NodeState::Failed { message: format!("The node stopped on an internal error. {what}").trim().into() }
            }
        };
        if s.restart {
            if let NodeState::Failed { message } = &state {
                tracing::warn!("the last run ended: {message}");
            }
            // Told to the caller's listener as it goes; a failure to start is the state.
            let _ = self.launch(&mut s);
            return;
        }
        self.set(&mut s, state);
    }

    /// Starts the next run on its own thread (with the lock held); the state goes to `Starting`.
    fn launch(self: &Arc<Self>, s: &mut Shared) -> Result<(), SznError> {
        s.run += 1;
        let run = s.run;
        let stop = Stop::default();
        s.stop = Some(stop.clone());
        s.stop_asked = false;
        s.restart = false;
        s.client = None;
        self.set(s, NodeState::Starting);
        log::to_data_dir(&self.data);
        let opts = Options {
            data_dir: self.data.clone(),
            config: None,
            listen: Some(std::net::SocketAddr::from(([127, 0, 0, 1], 0))),
            embedded: Some(stop),
            system_backup: self.system_backup.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            backup_every: None,
        };
        let inner = self.clone();
        let thread = std::thread::Builder::new().name("szn-node".into()).spawn(move || {
            let r = std::panic::catch_unwind(AssertUnwindSafe(|| run::run(opts, szn_daemon::net::starter())));
            if let Ok(Err(e)) = &r {
                tracing::error!("the node stopped: {e:#}");
            }
            inner.ended(run, r);
        });
        let thread = match thread {
            Ok(t) => t,
            Err(e) => {
                let message = format!("cannot start the node's thread: {e}");
                self.set(s, NodeState::Failed { message: message.clone() });
                return Err(SznError::Failed(message));
            }
        };
        // The thread of the last run (when it is the one calling) ends right after.
        s.thread = Some(thread);
        let inner = self.clone();
        let _ = std::thread::Builder::new().name("szn-node-up".into()).spawn(move || inner.wait_up(run));
        Ok(())
    }

    /// Waits for the API of run `run` to answer, then marks it running.
    fn wait_up(&self, run: u64) {
        loop {
            {
                let s = self.lock();
                if s.run != run || s.state != NodeState::Starting || s.restart {
                    return;
                }
            }
            if let Ok(c) = Client::for_data_dir(&self.data)
                && c.raw("/api/status", None, 1 << 20).is_ok_and(|a| a.status == 200)
            {
                let mut s = self.lock();
                if s.run == run && s.state == NodeState::Starting && !s.restart {
                    let api = c.base().to_owned();
                    s.client = Some(Arc::new(c));
                    self.set(&mut s, NodeState::Running { api });
                }
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}

/// The node of one data folder. Make one per folder and keep it for the process's life: its node runs in this
/// process, and the folder takes one daemon at a time.
#[derive(uniffi::Object)]
pub struct SznNode {
    inner: Arc<Inner>,
}

#[uniffi::export]
impl SznNode {
    /// The node of a data folder (the app's `noBackupFilesDir/node`). It does not start it.
    #[uniffi::constructor]
    pub fn new(data_dir: String) -> Arc<Self> {
        log::init();
        let data = PathBuf::from(data_dir);
        let state = if Paths::new(&data).holds_node() { NodeState::Stopped } else { NodeState::NoNode };
        let (tx, rx) = channel::<()>();
        let inner = Arc::new(Inner {
            data,
            shared: Mutex::new(Shared {
                state,
                run: 0,
                stop: None,
                stop_asked: false,
                restart: false,
                thread: None,
                client: None,
                listener: None,
            }),
            system_backup: Mutex::new(None),
            held: Mutex::new(Held::default()),
            notify: Mutex::new(tx),
        });
        let weak = Arc::downgrade(&inner);
        let _ = std::thread::Builder::new().name("szn-state".into()).spawn(move || {
            while rx.recv().is_ok() {
                // Changes made meanwhile are told once, as the state is now.
                while rx.try_recv().is_ok() {}
                let Some(inner) = weak.upgrade() else { return };
                let (state, listener) = {
                    let s = inner.lock();
                    (s.state.clone(), s.listener.clone())
                };
                if let Some(l) = listener
                    && std::panic::catch_unwind(AssertUnwindSafe(|| l.on_state(state))).is_err()
                {
                    tracing::warn!("the node's state listener failed");
                }
            }
        });
        Arc::new(Self { inner })
    }

    /// The data folder.
    pub fn data_dir(&self) -> String {
        self.inner.data.display().to_string()
    }

    /// The node's state now.
    pub fn state(&self) -> NodeState {
        self.inner.lock().state.clone()
    }

    /// Sets the listener told of state changes (`None`: none); it is told the state at once.
    pub fn set_listener(&self, listener: Option<Arc<dyn NodeListener>>) {
        let mut s = self.inner.lock();
        s.listener = listener;
        let _ = self.inner.notify.lock().unwrap_or_else(|e| e.into_inner()).send(());
    }

    /// Sets the node up with a new identity: its root key file goes to `root_key_fd` (a document the user picked
    /// to save it, opened for writing and detached; this call closes it), encrypted when `passphrase` is given.
    /// `label` names this phone in the identity's device list. Returns the recovery words, to show once.
    pub fn create_identity(
        &self,
        root_key_fd: i32,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<NewIdentity, SznError> {
        let f = fd::adopt(root_key_fd)?;
        let made = identity::create(&self.inner.data, f, passphrase, label)?;
        self.set_up();
        Ok(made)
    }

    /// Sets the node up as one more device of an existing identity, from its 24 recovery words. With
    /// `root_key_fd`, the root key file is written back there first (encrypted when `passphrase` is given). The
    /// root key stays in this library for the restore step that follows (`backup_open_held`), until
    /// `backup_forget` or a restore.
    pub fn restore_from_words(
        &self,
        words: String,
        root_key_fd: Option<i32>,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<Identity, SznError> {
        let words = zeroize::Zeroizing::new(words);
        let f = root_key_fd.map(fd::adopt).transpose()?;
        let (id, root) = identity::restore_words(&self.inner.data, &words, f, passphrase, label)?;
        self.set_up();
        self.inner.held().hold_root(root);
        Ok(id)
    }

    /// Sets the node up as one more device of an existing identity, from its root key file (a document the user
    /// picked, opened for reading and detached; this call closes it). An encrypted file needs `passphrase`:
    /// without it the call fails with `PassphraseNeeded`, with a wrong one with `WrongPassphrase`. The root key
    /// stays in this library for the restore step, as with `restore_from_words`.
    pub fn restore_from_key_file(
        &self,
        root_key_fd: i32,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<Identity, SznError> {
        let f = fd::adopt(root_key_fd)?;
        let (id, root) = identity::restore_file(&self.inner.data, f, passphrase, label)?;
        self.set_up();
        self.inner.held().hold_root(root);
        Ok(id)
    }

    /// The file the node keeps current for Android's own backup (in the app's files, which that backup takes), or
    /// `None`; from the next start.
    pub fn set_system_backup(&self, path: Option<String>) {
        *self.inner.system_backup.lock().unwrap_or_else(|e| e.into_inner()) = path.map(PathBuf::from);
    }

    /// Starts the node on its own thread; returns at once (the state goes to `Starting`, then `Running` once its
    /// API answers, or `Failed`). Does nothing when it runs or is starting. While the last run still stops, this
    /// one starts once it has ended.
    pub fn start(&self) -> Result<(), SznError> {
        loop {
            let mut s = self.inner.lock();
            match s.state {
                NodeState::Starting | NodeState::Running { .. } => return Ok(()),
                NodeState::NoNode => {
                    return Err(SznError::NoNode(format!("{} holds no node yet", self.inner.data.display())));
                }
                // The last run holds the folder's lock until it ends: the caller (the app's main thread) does not
                // wait for it.
                NodeState::Stopping => {
                    s.restart = true;
                    self.inner.set(&mut s, NodeState::Starting);
                    return Ok(());
                }
                NodeState::Stopped | NodeState::Failed { .. } => {}
            }
            match s.thread.take() {
                // The last run's thread has ended it (`Inner::ended`, its last step): joined at once.
                Some(t) => {
                    drop(s);
                    let _ = t.join();
                }
                None => return self.inner.launch(&mut s),
            }
        }
    }

    /// Waits up to `timeout_ms` for the node to be running (or to fail, or to stop); returns its state then.
    pub fn wait_running(&self, timeout_ms: u64) -> NodeState {
        self.wait(timeout_ms, |s| !matches!(s, NodeState::Starting))
    }

    /// Stops the node and waits up to `timeout_ms` for it to end; returns its state then (`Stopping` when it took
    /// longer: it goes on stopping and the listener is told when it has).
    pub fn stop(&self, timeout_ms: u64) -> NodeState {
        let run = {
            let mut s = self.inner.lock();
            if !matches!(s.state, NodeState::Starting | NodeState::Running { .. } | NodeState::Stopping) {
                return s.state.clone();
            }
            s.stop_asked = true;
            s.restart = false;
            if let Some(stop) = &s.stop {
                stop.stop();
            }
            s.client = None;
            self.inner.set(&mut s, NodeState::Stopping);
            s.run
        };
        let end = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let finished = {
                let mut s = self.inner.lock();
                // Started again meanwhile: that run is not this call's to wait for.
                if s.run != run {
                    return s.state.clone();
                }
                match &s.thread {
                    Some(t) if t.is_finished() => s.thread.take(),
                    Some(_) => None,
                    None => return s.state.clone(),
                }
            };
            if let Some(t) = finished {
                let _ = t.join();
                return self.state();
            }
            if Instant::now() >= end {
                return self.state();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stops the node (waiting up to `timeout_ms`), then starts it again; returns at once after the start, as
    /// [`SznNode::start`] does.
    pub fn restart(&self, timeout_ms: u64) -> Result<NodeState, SznError> {
        let stopped = self.stop(timeout_ms);
        if stopped == NodeState::Stopping {
            return Err(SznError::Failed("The node takes long to stop; try again.".into()));
        }
        self.start()?;
        Ok(self.state())
    }

    /// An API request to the node (SPEC §10): `method` `GET` (no body) or `POST` (JSON text; `{}` when `None`),
    /// `path` the path with its query. `limit` caps the body read (0: 4 GiB). Fails with `NotRunning` when the node
    /// is not running, `Unreachable` when it does not answer or what answers is not it.
    pub fn request(
        &self,
        method: String,
        path: String,
        body: Option<String>,
        limit: u64,
    ) -> Result<ApiAnswer, SznError> {
        api::request(&*self.client()?, &method, &path, body, limit)
    }

    /// Adds a new identity to the running node (Settings, "Add an identity"): its root key file goes to
    /// `root_key_fd` (as in `create_identity`), encrypted when `passphrase` is given, and this node's device key
    /// for it is authorised at once; `label` names this phone in its device list. Returns the recovery words, to
    /// show once.
    pub fn add_new_identity(
        &self,
        root_key_fd: i32,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<NewIdentity, SznError> {
        let f = fd::adopt(root_key_fd)?;
        roots::add_new(&*self.client()?, &self.inner.data, f, passphrase, label)
    }

    /// Adds an existing identity to the running node from its 24 recovery words; with `root_key_fd`, its root key
    /// file is written back there first. Fails with `AlreadySetUp` for an identity the node has.
    pub fn add_identity_from_words(
        &self,
        words: String,
        root_key_fd: Option<i32>,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<Identity, SznError> {
        let f = root_key_fd.map(fd::adopt).transpose()?;
        roots::add_words(&*self.client()?, &self.inner.data, &words, f, passphrase, label)
    }

    /// Adds an existing identity to the running node from its root key file (as in `restore_from_key_file`).
    pub fn add_identity_from_key_file(
        &self,
        root_key_fd: i32,
        passphrase: Option<String>,
        label: Option<String>,
    ) -> Result<Identity, SznError> {
        let f = fd::adopt(root_key_fd)?;
        roots::add_file(&*self.client()?, &self.inner.data, f, passphrase, label)
    }

    /// Revokes `device` (`szd1…`) of `identity` (`szn1…`) with the identity's root key file (a document the user
    /// picked; this call closes it), keeping every entry the device signed. Fails with `BadKeyFile` when the file
    /// is another identity's. Returns how many entries were kept.
    pub fn revoke_device(
        &self,
        identity: String,
        device: String,
        root_key_fd: i32,
        passphrase: Option<String>,
    ) -> Result<u64, SznError> {
        let f = fd::adopt(root_key_fd)?;
        roots::revoke(&*self.client()?, &identity, &device, f, passphrase)
    }

    // ---- Backups (backup.rs): save, and a restore in steps ----------------------------------------------------

    /// Writes the running node's backup to a document the user made (opened for writing and detached; this call
    /// closes it), with the small files (`blobs`) or not. Returns its size in bytes.
    pub fn backup_save(&self, fd: i32, blobs: bool) -> Result<u64, SznError> {
        let f = fd::adopt(fd)?;
        backup::save(&*self.client()?, f, blobs)
    }

    /// A restore's first step: the backup file the user picked (opened for reading and detached; this call closes
    /// it), read into this library. Fails with `BadBackup` when it is not a backup this version opens, or is for
    /// another identity than the root key held or the running node's (the message names whose it is).
    pub fn backup_load(&self, fd: i32) -> Result<BackupFile, SznError> {
        let bytes = backup::read_fd(fd)?;
        self.load(bytes)
    }

    /// As `backup_load`, for a file in the app's own folders (the one Android's backup brought back).
    pub fn backup_load_path(&self, path: String) -> Result<BackupFile, SznError> {
        let bytes = backup::read_path(std::path::Path::new(&path))?;
        self.load(bytes)
    }

    /// Whether a root key is held: the first start's (`restore_from_words`, `restore_from_key_file`), or the one
    /// that opened the file.
    pub fn backup_holds_root(&self) -> bool {
        self.inner.held().holds_root()
    }

    /// Opens the file loaded with the root key held. Fails with `BadBackup` when it is damaged or not made by a
    /// device of the identity.
    pub fn backup_open_held(&self) -> Result<BackupContents, SznError> {
        self.inner.held().open_held()
    }

    /// Opens the file loaded with the root key of 24 recovery words (`BadWords` when they are not).
    pub fn backup_open_words(&self, words: String) -> Result<BackupContents, SznError> {
        let root = backup::key_of_words_wiped(words)?;
        self.inner.held().open(root)
    }

    /// Opens the file loaded with a root key file (a document the user picked; this call closes it), as
    /// `restore_from_key_file` reads it.
    pub fn backup_open_key_file(
        &self,
        root_key_fd: i32,
        passphrase: Option<String>,
    ) -> Result<BackupContents, SznError> {
        let root = backup::key_of_key_file(root_key_fd, passphrase)?;
        self.inner.held().open(root)
    }

    /// Restores the opened backup into the running node: what it always puts back, and the settings, the library
    /// folders and the revocation of the install that made it when asked. Returns what it did (`POST
    /// /api/backup/restore`'s answer as JSON text, with `revoked` when asked), then wipes the root key and the file.
    /// On a failure they stay, so that it can be tried again.
    pub fn backup_restore(&self, settings: bool, folders: bool, revoke_old: bool) -> Result<String, SznError> {
        let c = self.client()?;
        self.inner.held().restore(&c, backup::options(settings, folders, revoke_old))
    }

    /// Drops the restore in progress: the root key and the file are wiped.
    pub fn backup_forget(&self) {
        self.inner.held().wipe();
    }
}

impl SznNode {
    /// The running node's API client.
    fn client(&self) -> Result<Arc<Client>, SznError> {
        self.inner.lock().client.clone().ok_or_else(|| SznError::NotRunning("The node is not running.".into()))
    }

    fn load(&self, bytes: Vec<u8>) -> Result<BackupFile, SznError> {
        // The running node's identity, when no root key is held to say whose files fit.
        let node =
            if self.backup_holds_root() { None } else { self.client().ok().and_then(|c| backup::node_identity(&c)) };
        self.inner.held().load(bytes, node)
    }

    /// After a setup: the folder holds a node now.
    fn set_up(&self) {
        let mut s = self.inner.lock();
        if s.state == NodeState::NoNode {
            self.inner.set(&mut s, NodeState::Stopped);
        }
    }

    fn wait(&self, timeout_ms: u64, done: impl Fn(&NodeState) -> bool) -> NodeState {
        let end = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let s = self.state();
            if done(&s) || Instant::now() >= end {
                return s;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The data folder, for tests.
    #[cfg(test)]
    fn data(&self) -> &std::path::Path {
        &self.inner.data
    }
}

impl Drop for SznNode {
    fn drop(&mut self) {
        // A node dropped while running (tests; the app keeps its node for the process's life) is told to stop.
        let mut s = self.inner.lock();
        s.restart = false;
        if let Some(stop) = &s.stop {
            stop.stop();
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;

    use crate::fd::tests::for_writing;

    /// A node set up in a temp dir, with a config that keeps it off the internet and the LAN.
    pub(crate) fn node(tmp: &Path) -> Arc<SznNode> {
        let data = tmp.join("node");
        let n = SznNode::new(data.display().to_string());
        assert_eq!(n.state(), NodeState::NoNode);
        assert!(matches!(n.start(), Err(SznError::NoNode(_))));
        n.create_identity(for_writing(&tmp.join("root.key")), None, Some("test".into())).unwrap();
        assert_eq!(n.state(), NodeState::Stopped);
        std::fs::write(
            data.join("config.toml"),
            format!(
                "accuraterip = false\nmdns = false\nupnp = false\nrelay_server = false\nbootstrap = []\n\
                 p2p_listen = [\"/ip4/127.0.0.1/tcp/0\"]\ndownload_dir = \"{}\"\n",
                tmp.join("downloads").display()
            ),
        )
        .unwrap();
        n
    }

    struct Seen(Mutex<Vec<NodeState>>);

    impl NodeListener for Seen {
        fn on_state(&self, state: NodeState) {
            self.0.lock().unwrap().push(state);
        }
    }

    /// A GET that must answer 200, as JSON.
    pub(crate) fn running(n: &SznNode, path: &str) -> serde_json::Value {
        let a = n.request("GET".into(), path.into(), None, 0).unwrap();
        assert_eq!(a.status, 200, "{path}: {}", String::from_utf8_lossy(&a.body));
        serde_json::from_slice(&a.body).unwrap()
    }

    fn status(n: &SznNode) -> serde_json::Value {
        let a = n.request("GET".into(), "/api/status".into(), None, 0).unwrap();
        assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
        assert!(a.headers.get("content-type").is_some_and(|t| t.contains("json")), "{:?}", a.headers);
        serde_json::from_slice(&a.body).unwrap()
    }

    #[test]
    fn start_request_stop_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        let seen = Arc::new(Seen(Mutex::new(Vec::new())));
        n.set_listener(Some(seen.clone()));
        assert!(matches!(n.request("GET".into(), "/api/status".into(), None, 0), Err(SznError::NotRunning(_))));

        n.start().unwrap();
        let s = n.wait_running(60_000);
        assert!(matches!(&s, NodeState::Running { api } if api.starts_with("http://127.0.0.1:")), "{s:?}");
        let st = status(&n);
        let id = std::fs::read_dir(n.data().join("identities")).unwrap().count();
        assert_eq!(id, 1);
        assert!(st.is_object(), "{st}");
        // Requests are checked before they go.
        assert!(matches!(n.request("PUT".into(), "/api/status".into(), None, 0), Err(SznError::BadRequest(_))));
        assert!(matches!(
            n.request("GET".into(), "/api/status".into(), Some("{}".into()), 0),
            Err(SznError::BadRequest(_))
        ));
        // A refusal is an answer, with the daemon's proof.
        let a = n.request("GET".into(), "/api/nothing-here".into(), None, 0).unwrap();
        assert_eq!(a.status, 404);
        // A POST: the sync answers (no peers), or refuses while the network starts; either way it is the daemon.
        let a = n.request("POST".into(), "/api/sync".into(), None, 0).unwrap();
        assert!([200, 503].contains(&a.status), "{} {}", a.status, String::from_utf8_lossy(&a.body));

        assert_eq!(n.stop(60_000), NodeState::Stopped);
        assert!(!n.data().join("api.json").exists());
        assert!(matches!(n.request("GET".into(), "/api/status".into(), None, 0), Err(SznError::NotRunning(_))));

        // Again in the same process: the folder's lock and the API are free again.
        assert!(matches!(n.restart(60_000).unwrap(), NodeState::Starting | NodeState::Running { .. }));
        assert!(matches!(n.wait_running(60_000), NodeState::Running { .. }));
        status(&n);
        // Stopped through the API (the desktop app's Quit does this): the state follows.
        let a = n.request("POST".into(), "/api/shutdown".into(), None, 0).unwrap();
        assert_eq!(a.status, 200);
        let end = Instant::now() + Duration::from_secs(60);
        while n.state() != NodeState::Stopped && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(n.state(), NodeState::Stopped);
        assert!(n.data().join("daemon.log").metadata().unwrap().len() > 0);

        // The listener saw every step, in order, ending stopped.
        std::thread::sleep(Duration::from_millis(200));
        let seen = seen.0.lock().unwrap().clone();
        assert_eq!(seen.last(), Some(&NodeState::Stopped), "{seen:?}");
        assert!(seen.iter().any(|s| matches!(s, NodeState::Running { .. })), "{seen:?}");
    }

    #[test]
    fn a_node_that_cannot_start_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        std::fs::write(n.data().join("config.toml"), "not_a_setting = 1\n").unwrap();
        n.start().unwrap();
        let s = n.wait_running(60_000);
        assert!(matches!(&s, NodeState::Failed { message } if message.contains("not_a_setting")), "{s:?}");
        // Fixed, it starts.
        std::fs::write(n.data().join("config.toml"), "mdns = false\nupnp = false\nbootstrap = []\n").unwrap();
        n.start().unwrap();
        assert!(matches!(n.wait_running(60_000), NodeState::Running { .. }));
        assert_eq!(n.stop(60_000), NodeState::Stopped);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod hunt_plat {
    use super::tests::node;
    use super::*;
    use crate::fd::tests::{for_reading, for_writing};

    /// APPS-20: `start()` says it returns at once, but while the last run is still stopping it joins that run's
    /// thread on the caller's thread. The app calls it on the main thread (SznApplication's ON_START, NodeKeeper),
    /// so coming back to the app while the node stops (a picker, a quick app switch) freezes the UI for the rest of
    /// the shutdown.
    #[test]
    fn start_while_stopping_returns_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        n.start().unwrap();
        assert!(matches!(n.wait_running(60_000), NodeState::Running { .. }));
        // The keeper's stop is under way (as after its 5 s grace) when the app comes back.
        assert_eq!(n.stop(0), NodeState::Stopping);
        let t = Instant::now();
        n.start().unwrap();
        let took = t.elapsed();
        let after = n.wait_running(60_000);
        assert_eq!(n.stop(60_000), NodeState::Stopped);
        assert!(matches!(after, NodeState::Running { .. }), "{after:?}");
        assert!(took < Duration::from_millis(50), "start() held its caller {took:?} while the last run stopped");
    }

    /// The descriptor `/proc/self/fd/{fd}` names, while it is open.
    fn open_as(fd: i32) -> Option<std::path::PathBuf> {
        std::fs::read_link(format!("/proc/self/fd/{fd}")).ok()
    }

    /// APPS-23: the calls that take a detached descriptor (they "close it") leave it open when they fail before using
    /// it: the node not running (Settings' Add an identity, Revoke, Save a backup… right after their pickers), or a
    /// folder set up already.
    #[test]
    fn descriptors_handed_over_are_closed_on_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        let mut left_open = Vec::new();
        let mut check = |what: &str, path: &std::path::Path, fd: i32| {
            if open_as(fd).as_deref() == Some(path) {
                left_open.push(what.to_owned());
            }
        };
        // The node is set up and stopped.
        let p = tmp.path().join("new.key");
        let fd = for_writing(&p);
        assert!(matches!(n.add_new_identity(fd, None, None), Err(SznError::NotRunning(_))));
        check("add_new_identity", &p, fd);
        let p = tmp.path().join("root.key");
        let fd = for_reading(&p);
        assert!(matches!(n.add_identity_from_key_file(fd, None, None), Err(SznError::NotRunning(_))));
        check("add_identity_from_key_file", &p, fd);
        let fd = for_reading(&p);
        assert!(matches!(n.revoke_device("x".into(), "y".into(), fd, None), Err(SznError::NotRunning(_))));
        check("revoke_device", &p, fd);
        let b = tmp.path().join("b.szbackup");
        let fd = for_writing(&b);
        assert!(matches!(n.backup_save(fd, true), Err(SznError::NotRunning(_))));
        check("backup_save", &b, fd);
        let again = tmp.path().join("again.key");
        let fd = for_writing(&again);
        assert!(matches!(n.create_identity(fd, None, None), Err(SznError::AlreadySetUp(_))));
        check("create_identity (set up already)", &again, fd);
        let fd = for_reading(&p);
        assert!(matches!(n.restore_from_key_file(fd, None, None), Err(SznError::AlreadySetUp(_))));
        check("restore_from_key_file (set up already)", &p, fd);
        assert!(left_open.is_empty(), "descriptors left open by: {left_open:?}");
    }
}
