//! `szn daemon`: opens the node, serves the local API, runs the library watcher and the background work, and stops
//! on `POST /api/shutdown`, Ctrl-C, SIGTERM (Unix), or Ctrl-Break and the console window closing (Windows). A daemon
//! run inside an app's process (Android) stops on `POST /api/shutdown` or its [`Stop`] handle.

use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::json;

use crate::api::{self, App, NetApi};
use crate::config::Config;
use crate::state::{Node, Paths};
use crate::{checks, keys, show};

/// How the daemon was started.
#[derive(Clone, Debug)]
pub struct Options {
    /// The node's data dir.
    pub data_dir: PathBuf,
    /// The settings file (default: `config.toml` in the data dir, or the user's config dir for the default data dir).
    pub config: Option<PathBuf>,
    /// The API address, overriding the settings (`--listen`).
    pub listen: Option<SocketAddr>,
    /// For a daemon run inside an app's process (Android): it stops when told through this handle, and listens for
    /// no signals (Ctrl-C, SIGTERM), whose handlers would be the whole process's. `None` for `szn daemon`.
    pub embedded: Option<Stop>,
    /// A backup file to keep current for the system's own backup (the Android app's, SPEC §10 Backups).
    pub system_backup: Option<PathBuf>,
    /// Tests: automatic backup copies this often, a change copied after a second (default: daily, a minute after a
    /// change; `SZN_TEST_BACKUP_SECS` also sets it).
    pub backup_every: Option<Duration>,
}

/// Stops a daemon run in this process ([`Options::embedded`]), as `POST /api/shutdown` does. Told before the daemon
/// listens, it stops as soon as it does.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<tokio::sync::Notify>);

impl Stop {
    /// Asks the daemon to stop.
    pub fn stop(&self) {
        self.0.notify_one();
    }
}

/// What `api.json` in the data dir says about a running daemon (the CLI reads it).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ApiFile {
    /// The address the API listens on.
    pub addr: SocketAddr,
    /// The daemon's process ID.
    pub pid: u32,
    /// A random value made at each start, in the clients' request proofs (SPEC §10, Local API): a proof made for one
    /// daemon is no use with the next. Empty from a daemon of a version without it.
    #[serde(default)]
    pub instance: String,
}

/// The network layer factory: given the node, starts the network and returns what the API asks of it. `None` runs
/// the daemon without a network.
pub type NetStarter = Box<dyn FnOnce(&Arc<Node>) -> Result<Arc<dyn NetApi>> + Send>;

/// Runs the daemon until it is asked to stop.
pub fn run(opts: Options, net: Option<NetStarter>) -> Result<()> {
    let paths = Paths::new(&opts.data_dir);
    let config_path = opts.config.clone().unwrap_or_else(|| paths.data.join("config.toml"));
    let config = Config::load(&config_path)?;
    #[allow(clippy::disallowed_methods, reason = "the data folder")]
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock())
        .with_context(|| format!("{}", paths.lock().display()))?;
    lock.try_lock().map_err(|_| anyhow!("a daemon runs on {} already", paths.data.display()))?;
    // Left by a daemon that did not stop cleanly: no client may take its address for this daemon's.
    remove_stale_api_file(&paths.api())?;
    if keys::open_drive(&paths.data) {
        tracing::warn!(
            "{} is on a FAT or exFAT drive, which keeps no permissions: the keys there are readable by anyone with \
             the drive",
            paths.data.display()
        );
    }
    let node = Node::open(paths, config, config_path)?;
    let listen = opts.listen.unwrap_or(node.config.api_listen);
    if !listen.ip().is_loopback() {
        tracing::warn!(
            "the API listens on {listen}, not only on this computer: anyone who can reach it and has the token \
             controls this node"
        );
        eprintln!("warning: the API listens on {listen}; other computers can reach it");
    }
    if let Err(e) = crate::settings::add_download_dir(&node) {
        // A download folder whose folder access is gone (Android) is offline, its index kept, and the node runs, so
        // that the app can ask for the folder again (SPEC §10).
        if !szn_sys::vfs::is_fenced(&node.download_dir()) {
            return Err(e);
        }
        tracing::warn!("{e:#}: the download folder is offline");
    }
    // Feeds left while the daemon was stopped, or before the node dropped them (SPEC §6).
    node.drop_unreplicated();
    let token = keys::read_private_string(&node.paths.token())?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("szn-daemon").build()?;
    let system = opts.system_backup.map(|path| crate::backup::auto::System { path });
    let timing = crate::backup::auto::Timing::new(opts.backup_every);
    rt.block_on(serve(node, listen, token.trim().to_string(), net, opts.embedded, system, timing))
}

async fn serve(
    node: Arc<Node>,
    listen: SocketAddr,
    token: String,
    net: Option<NetStarter>,
    embedded: Option<Stop>,
    system: Option<crate::backup::auto::System>,
    timing: crate::backup::auto::Timing,
) -> Result<()> {
    let listener =
        tokio::net::TcpListener::bind(listen).await.with_context(|| format!("listening for the API on {listen}"))?;
    let addr = listener.local_addr()?;
    let net = match net {
        Some(start) => {
            let node = node.clone();
            Some(tokio::task::spawn_blocking(move || start(&node)).await??)
        }
        None => None,
    };
    let instance = crate::state::random_hex(16)?;
    let app = Arc::new(App {
        auth: api::auth::Auth::new(token, instance.clone(), node.config.api_host_names.clone()),
        node: node.clone(),
        addr: std::sync::OnceLock::new(),
        net,
        stop: tokio::sync::Notify::new(),
        system_backup: system.clone(),
    });
    app.auth.set_port(addr.port());
    let _ = app.addr.set(addr);
    let api_file = node.paths.api();
    write_api_file(&api_file, &ApiFile { addr, pid: std::process::id(), instance })?;
    let _watcher = crate::library::Watcher::start(node.library.clone())?;
    let workers = Workers::start(node.clone(), system, timing);
    tracing::info!("node {} API on http://{addr}", node.identity_fp());
    println!("szn daemon: node {} listening on http://{addr}", node.identity_fp());
    let stopper = app.clone();
    let result = axum::serve(listener, api::router(app.clone()))
        .with_graceful_shutdown(async move {
            match embedded {
                Some(told) => tokio::select! {
                    _ = stopper.stop.notified() => {}
                    _ = told.0.notified() => {}
                },
                None => tokio::select! {
                    _ = stopper.stop.notified() => {}
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm() => {}
                },
            }
        })
        .await;
    workers.stop();
    #[allow(clippy::disallowed_methods, reason = "the data folder")]
    let _ = std::fs::remove_file(&api_file);
    if let Some(n) = app.net.clone() {
        let _ = tokio::task::spawn_blocking(move || n.shutdown()).await;
    }
    result.map_err(Into::into)
}

#[cfg(unix)]
async fn sigterm() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut s) => {
            s.recv().await;
        }
        Err(_) => std::future::pending().await,
    }
}

/// Ctrl-Break, the console window closing, and the system shutting down (for a daemon run as a service).
#[cfg(windows)]
async fn sigterm() {
    use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
    let (Ok(mut brk), Ok(mut close), Ok(mut shutdown)) = (ctrl_break(), ctrl_close(), ctrl_shutdown()) else {
        return std::future::pending().await;
    };
    tokio::select! {
        _ = brk.recv() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
    }
}

/// Removes the `api.json` of a daemon that died without removing it (the caller holds the data dir's lock).
#[allow(clippy::disallowed_methods, reason = "the data folder")]
fn remove_stale_api_file(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {
            tracing::info!("removed {} left by a daemon that did not stop cleanly", path.display());
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(anyhow!("removing {} left by an earlier daemon: {e}", path.display())),
    }
}

#[allow(clippy::disallowed_methods, reason = "the data folder")]
fn write_api_file(path: &std::path::Path, f: &ApiFile) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut out = std::fs::File::create(&tmp)?;
    out.write_all(serde_json::to_string(f)?.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Background work: record facts, cache pruning, backup copies.
struct Workers {
    stop: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Workers {
    fn start(
        node: Arc<Node>,
        system: Option<crate::backup::auto::System>,
        timing: crate::backup::auto::Timing,
    ) -> Self {
        let stop = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let mut threads = Vec::new();
        let s = stop.clone();
        let n = node.clone();
        threads.push(spawn("szn-facts", move || every(&s, Duration::from_secs(20), || fill_facts(&n).map(|_| ()))));
        let s = stop.clone();
        let n = node.clone();
        threads.push(spawn("szn-backup", move || {
            let mut watch = crate::backup::auto::Watch::default();
            every(&s, timing.tick, || watch.tick(&n, system.as_ref(), &timing))
        }));
        let s = stop.clone();
        threads.push(spawn("szn-prune", move || {
            every(&s, Duration::from_secs(600), || {
                node.drop_unreplicated();
                let p = node.store.prune_cache()?;
                tracing::debug!("cache pruned: {p:?}");
                Ok(())
            })
        }));
        Self { stop, threads }
    }

    fn stop(self) {
        *self.stop.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.stop.1.notify_all();
        for t in self.threads {
            let _ = t.join();
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new().name(name.into()).spawn(f).expect("spawning a worker thread")
}

/// Runs `f` now and then every `period` until stopped.
fn every(stop: &(std::sync::Mutex<bool>, std::sync::Condvar), period: Duration, mut f: impl FnMut() -> Result<()>) {
    loop {
        if let Err(e) = f() {
            tracing::warn!("background work: {e:#}");
        }
        let g = stop.0.lock().unwrap_or_else(|e| e.into_inner());
        let (g, _) = stop.1.wait_timeout_while(g, period, |s| !*s).unwrap_or_else(|e| e.into_inner());
        if *g {
            return;
        }
    }
}

/// Computes the ranking facts (log score, AccurateRip) of the records of the user, followed and trusted keys whose
/// logs are held, and asks AccurateRip again for those whose result was not known yet. Returns how many were set.
pub fn fill_facts(node: &Node) -> Result<usize> {
    let sets = node.store.trust_sets()?;
    let mut authors = sets.followed.clone();
    authors.extend(sets.trusted.iter().filter(|k| !sets.followed.contains(k)));
    let mut n = 0;
    // The record the daemon died on, if any, first (Security review H9: one it died on twice is not tried again).
    let mut pending = checks::Pending::open(&node.paths.facts_pending());
    let mut ids = node.store.records_missing_facts(&authors, 100_000)?;
    if let Some(i) = pending.record().and_then(|p| ids.iter().position(|id| *id == p)) {
        let id = ids.remove(i);
        ids.insert(0, id);
    }
    for id in ids {
        let Some((_, _, r)) = show::release(node, &id)? else { continue };
        if !checks::facts_ready(&*node.blobs, &r) {
            continue;
        }
        let ar = node.config.accuraterip.then_some(&node.ar);
        let facts = if !checks::has_logs(&r) || pending.start(&id) {
            checks::record_facts(&*node.blobs, &r, ar)
        } else {
            tracing::warn!("the daemon stopped twice while checking the logs of record {}: not checked", id.to_hex());
            szn_store::RecordFacts::default()
        };
        node.store.set_record_facts(&id, facts)?;
        pending.done();
        n += 1;
    }
    if node.config.accuraterip && !node.ar.failing() {
        n += checks::recheck_ar(&node.store, &node.ar, &authors, |id| Ok(show::release(node, id)?.map(|(_, _, r)| r)))?;
    }
    Ok(n)
}

/// The JSON of `api.json`, for tests.
pub fn api_file_json(f: &ApiFile) -> serde_json::Value {
    json!({ "addr": f.addr, "pid": f.pid, "instance": f.instance })
}
