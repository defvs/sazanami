//! `szn daemon`: opens the node, serves the local API, runs the library watcher and the background work, and stops
//! on `POST /api/shutdown`, Ctrl-C or SIGTERM.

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
}

/// What `api.json` in the data dir says about a running daemon (the CLI reads it).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ApiFile {
    /// The address the API listens on.
    pub addr: SocketAddr,
    /// The daemon's process ID.
    pub pid: u32,
}

/// The network layer factory: given the node, starts the network and returns what the API asks of it. `None` runs
/// the daemon without a network.
pub type NetStarter = Box<dyn FnOnce(&Arc<Node>) -> Result<Arc<dyn NetApi>> + Send>;

/// Runs the daemon until it is asked to stop.
pub fn run(opts: Options, net: Option<NetStarter>) -> Result<()> {
    let paths = Paths::new(&opts.data_dir);
    let config_path = opts.config.clone().unwrap_or_else(|| paths.data.join("config.toml"));
    let config = Config::load(&config_path)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.lock())
        .with_context(|| format!("{}", paths.lock().display()))?;
    lock.try_lock().map_err(|_| anyhow!("a daemon runs on {} already", paths.data.display()))?;
    let node = Node::open(paths, config)?;
    let listen = opts.listen.unwrap_or(node.config.api_listen);
    if !listen.ip().is_loopback() {
        tracing::warn!(
            "the API listens on {listen}, not only on this computer: anyone who can reach it and has the token or a \
             login link controls this node"
        );
        eprintln!("warning: the API listens on {listen}; other computers can reach it");
    }
    add_download_dir(&node)?;
    let token = keys::read_private_string(&node.paths.token())?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("szn-daemon").build()?;
    rt.block_on(serve(node, listen, token.trim().to_string(), net))
}

/// The download dir is a library folder (shared unless the settings say not), so finished downloads are found and
/// served like the rest of the library.
fn add_download_dir(node: &Node) -> Result<()> {
    let dir = node.config.download_dir(&node.paths.data);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating the download folder {}", dir.display()))?;
    let dir = std::fs::canonicalize(&dir)?;
    let shared = node.config.download_dir_shared;
    match node.store.roots()?.into_iter().find(|r| r.path == dir) {
        Some(r) if r.shared == shared => {}
        Some(r) => {
            node.library.remove(r.id)?;
            node.library.add(&dir, shared)?;
        }
        None => {
            node.library.add(&dir, shared)?;
        }
    }
    Ok(())
}

async fn serve(node: Arc<Node>, listen: SocketAddr, token: String, net: Option<NetStarter>) -> Result<()> {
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
    let app = Arc::new(App {
        auth: api::auth::Auth::new(token, node.config.api_host_names.clone()),
        node: node.clone(),
        addr: std::sync::OnceLock::new(),
        net,
        stop: tokio::sync::Notify::new(),
    });
    app.auth.set_port(addr.port());
    let _ = app.addr.set(addr);
    let api_file = node.paths.api();
    write_api_file(&api_file, &ApiFile { addr, pid: std::process::id() })?;
    let _watcher = crate::library::Watcher::start(node.library.clone())?;
    let workers = Workers::start(node.clone());
    tracing::info!("node {} API on http://{addr}", node.identity_fp());
    println!("szn daemon: node {} listening on http://{addr}", node.identity_fp());
    let stopper = app.clone();
    let result = axum::serve(listener, api::router(app.clone()))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = stopper.stop.notified() => {}
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm() => {}
            }
        })
        .await;
    workers.stop();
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

#[cfg(not(unix))]
async fn sigterm() {
    std::future::pending().await
}

fn write_api_file(path: &std::path::Path, f: &ApiFile) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut out = std::fs::File::create(&tmp)?;
    out.write_all(serde_json::to_string(f)?.as_bytes())?;
    out.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Background work: record facts, cache pruning.
struct Workers {
    stop: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl Workers {
    fn start(node: Arc<Node>) -> Self {
        let stop = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let mut threads = Vec::new();
        let s = stop.clone();
        let n = node.clone();
        threads.push(spawn("szn-facts", move || every(&s, Duration::from_secs(20), || fill_facts(&n).map(|_| ()))));
        let s = stop.clone();
        threads.push(spawn("szn-prune", move || {
            every(&s, Duration::from_secs(600), || {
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
/// logs are held. Returns how many were set.
pub fn fill_facts(node: &Node) -> Result<usize> {
    let sets = node.store.trust_sets()?;
    let mut authors = sets.followed.clone();
    authors.extend(sets.trusted.iter().filter(|k| !sets.followed.contains(k)));
    let mut n = 0;
    for id in node.store.records_missing_facts(&authors, 100_000)? {
        let Some((_, _, r)) = show::release(node, &id)? else { continue };
        if !checks::facts_ready(&*node.blobs, &r) {
            continue;
        }
        let ar = node.config.accuraterip.then_some(&node.ar);
        node.store.set_record_facts(&id, checks::record_facts(&*node.blobs, &r, ar))?;
        n += 1;
    }
    Ok(n)
}

/// The JSON of `api.json`, for tests.
pub fn api_file_json(f: &ApiFile) -> serde_json::Value {
    json!({ "addr": f.addr, "pid": f.pid })
}
