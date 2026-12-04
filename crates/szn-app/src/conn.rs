//! The connection to the local node: the daemon of the data folder `szn` uses (with its token), or one this app
//! starts there.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use szn_daemon::client::{Client, Unreachable};
use szn_daemon::state::Paths;

/// Where the local node is.
#[derive(Clone, Debug)]
pub struct Local {
    /// The data folder.
    pub data_dir: PathBuf,
    /// Whether it was given (`--data-dir`, `SZN_DATA_DIR`): `szn daemon` then gets it too, as the CLI passes it.
    pub given: bool,
    /// `--config`, passed on to `szn daemon`.
    pub config: Option<PathBuf>,
}

/// What the app knows about its connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not tried yet, or trying.
    Unknown,
    /// No node in the data folder (`szn init` not run).
    NoNode,
    /// A node, but no daemon answers.
    NotRunning,
    /// Starting a daemon.
    Starting,
    /// Connected.
    Connected,
    /// Something else went wrong (the message says what).
    Failed(String),
}

impl State {
    /// The name QML sees.
    pub fn name(&self) -> &'static str {
        match self {
            State::Unknown => "unknown",
            State::NoNode => "no-node",
            State::NotRunning => "not-running",
            State::Starting => "starting",
            State::Connected => "connected",
            State::Failed(_) => "failed",
        }
    }
}

/// The shared connection.
pub struct Conn {
    /// The local node's place.
    pub local: Local,
    client: RwLock<Option<Arc<Client>>>,
    /// The daemon this app started, if any.
    child: Mutex<Option<Child>>,
    /// The client of the daemon this app started, to stop it.
    started: Mutex<Option<Arc<Client>>>,
    /// What happens to the local node when the app ends.
    on_exit: Mutex<OnExit>,
}

/// What happens to the local node when the app ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnExit {
    /// The daemon this app started stops; one found running keeps running.
    StopStarted,
    /// The daemon keeps running, whoever started it ("Keep sharing when the window is closed").
    Leave,
    /// The local daemon stops, whoever started it (File → Quit).
    StopAny,
}

/// An answer: the HTTP status (0 when the daemon could not be reached) and the JSON body.
pub struct Answer {
    pub status: u16,
    pub body: Value,
}

impl Conn {
    pub fn new(local: Local) -> Self {
        Self {
            local,
            client: RwLock::new(None),
            child: Mutex::new(None),
            started: Mutex::new(None),
            on_exit: Mutex::new(OnExit::StopStarted),
        }
    }

    /// Sets what happens to the local node when the app ends.
    pub fn set_on_exit(&self, e: OnExit) {
        *self.on_exit.lock().unwrap_or_else(|e| e.into_inner()) = e;
    }

    /// Ends the app's hold on the local node as `set_on_exit` said.
    pub fn exit(&self) {
        let e = *self.on_exit.lock().unwrap_or_else(|e| e.into_inner());
        match e {
            OnExit::StopStarted => self.stop_started(),
            OnExit::Leave => {
                // The child goes on alone: its handle is dropped without stopping it.
                self.child.lock().unwrap_or_else(|e| e.into_inner()).take();
                self.started.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
            OnExit::StopAny => {
                if self.started_here() {
                    self.stop_started();
                } else if let Some(c) = self.client() {
                    let _ = c.call("/api/shutdown", Some(&json!({})));
                }
            }
        }
    }

    fn client(&self) -> Option<Arc<Client>> {
        self.client.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_client(&self, c: Option<Arc<Client>>) {
        *self.client.write().unwrap_or_else(|e| e.into_inner()) = c;
    }

    /// Whether this app started the daemon it talks to.
    pub fn started_here(&self) -> bool {
        self.child.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    /// Connects to the local node's daemon, if one runs.
    pub fn connect_local(&self) -> State {
        let paths = Paths::new(&self.local.data_dir);
        if !paths.holds_node() {
            self.set_client(None);
            return State::NoNode;
        }
        let client = match Client::for_data_dir(&self.local.data_dir) {
            Ok(c) => c,
            Err(_) => {
                self.set_client(None);
                return State::NotRunning;
            }
        };
        match client.call("/api/status", None) {
            Ok((200, _)) => {
                self.set_client(Some(Arc::new(client)));
                State::Connected
            }
            Ok((s, v)) => {
                self.set_client(None);
                State::Failed(error_text(s, &v))
            }
            Err(_) => {
                self.set_client(None);
                State::NotRunning
            }
        }
    }

    /// Starts `szn daemon` on the local data folder and waits until its API answers.
    pub fn start_daemon(&self) -> Result<()> {
        if self.connect_local() == State::Connected {
            return Ok(());
        }
        let szn = szn_binary().ok_or_else(|| anyhow!("no `szn` beside this app or on PATH"))?;
        let paths = Paths::new(&self.local.data_dir);
        let log_path = paths.data.join("daemon.log");
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("opening {}", log_path.display()))?;
        let mut cmd = Command::new(&szn);
        if self.local.given {
            cmd.arg("--data-dir").arg(&self.local.data_dir);
        }
        if let Some(c) = &self.local.config {
            cmd.arg("--config").arg(c);
        }
        let out = log.try_clone().with_context(|| format!("opening {}", log_path.display()))?;
        cmd.arg("daemon").stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(log));
        let mut child = cmd.spawn().with_context(|| format!("starting {}", szn.display()))?;
        let end = Instant::now() + Duration::from_secs(90);
        loop {
            if let Some(status) = child.try_wait()? {
                bail!("the daemon stopped ({status}): {}", tail(&log_path));
            }
            if let Ok(c) = Client::for_data_dir(&self.local.data_dir)
                && let Ok((200, _)) = c.call("/api/status", None)
            {
                let c = Arc::new(c);
                *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(c.clone());
                *self.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                self.set_client(Some(c));
                return Ok(());
            }
            if Instant::now() > end {
                let _ = child.kill();
                let _ = child.wait();
                bail!("the daemon did not answer within 90 s: {}", tail(&log_path));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Stops the daemon this app started (and nothing else), waiting for it to exit.
    pub fn stop_started(&self) {
        let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        if let Some(c) = self.started.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = c.call("/api/shutdown", Some(&json!({})));
        }
        let end = Instant::now() + Duration::from_secs(20);
        while Instant::now() < end {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    /// A request: `GET` without a body, `POST` with one (JSON text).
    pub fn request(&self, path: &str, body: Option<&str>) -> Answer {
        let Some(client) = self.client() else {
            return Answer { status: 0, body: json!({"error": "not connected"}) };
        };
        let body = match body.map(serde_json::from_str::<Value>).transpose() {
            Ok(b) => b,
            Err(e) => return Answer { status: 400, body: json!({"error": format!("bad request body: {e}")}) },
        };
        match client.call(path, body.as_ref()) {
            Ok((status, body)) => Answer { status, body },
            Err(e) if e.downcast_ref::<Unreachable>().is_some() => {
                Answer { status: 0, body: json!({"error": "The node does not answer."}) }
            }
            Err(e) => Answer { status: 400, body: json!({"error": format!("{e:#}")}) },
        }
    }

    /// Bytes of a route (pictures), with the status.
    pub fn bytes(&self, path: &str, limit: u64) -> Result<(u16, Vec<u8>)> {
        let client = self.client().ok_or_else(|| anyhow!("not connected"))?;
        client.call_bytes(path, limit)
    }

    /// A byte range of a track's WAV file (`/api/play/{pcm_id}?offset=&len=`), with the status: 200 or 206 with the
    /// bytes, 204 when none have arrived yet, 416 past the end, else an error answer.
    pub fn play_range(&self, pcm_id: &str, offset: u64, len: u64) -> Result<(u16, Vec<u8>)> {
        self.bytes(&format!("/api/play/{pcm_id}?offset={offset}&len={len}"), len.max(64 << 10))
    }

    /// A connection to a daemon at an address, for tests.
    #[cfg(test)]
    pub fn for_test(addr: std::net::SocketAddr, token: &str) -> Self {
        let c = Self::new(Local { data_dir: PathBuf::new(), given: false, config: None });
        c.set_client(Some(Arc::new(Client::new(addr, token))));
        c
    }
}

/// The message of an error answer.
pub fn error_text(status: u16, v: &Value) -> String {
    v.get("error").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| format!("the node answered {status}"))
}

/// `szn` beside this binary, else on `PATH`.
pub fn szn_binary() -> Option<PathBuf> {
    let name = format!("szn{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let p = dir.join(&name);
        if is_executable(&p) {
            return Some(p);
        }
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&name)).find(|p| is_executable(p))
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(p: &Path) -> bool {
    p.is_file()
}

/// The last lines of a log file, for an error message.
fn tail(path: &Path) -> String {
    let text = std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let from = lines.len().saturating_sub(3);
    let t = lines[from..].join(" / ");
    if t.is_empty() { format!("see {}", path.display()) } else { t }
}
