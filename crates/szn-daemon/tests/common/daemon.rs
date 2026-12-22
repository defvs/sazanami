//! A daemon run in this process on a new node in a temp dir (no network), its API client, and a raw HTTP client for
//! the access checks, where every header sent must be the test's choice.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use szn_daemon::client::Client;
use szn_daemon::run::{ApiFile, Options};
use szn_daemon::state::{Paths, RootSource};

use super::wait_for;

/// How long a daemon may take to start, or an import to finish, on a loaded machine.
pub const SLOW: Duration = Duration::from_secs(180);

/// A running daemon. Stopped (`POST /api/shutdown`) and its temp dir deleted when dropped.
pub struct Daemon {
    /// The temp dir: `data/` (the data dir), `downloads/`, `root.key` (a new identity's); tests may add folders beside
    /// them.
    pub tmp: tempfile::TempDir,
    /// The data dir.
    pub data: PathBuf,
    /// The API address.
    pub addr: SocketAddr,
    /// The API token.
    pub token: String,
    /// A client of the API (what the `szn` command uses).
    pub client: Client,
    net: bool,
    thread: Option<JoinHandle<anyhow::Result<()>>>,
}

/// Automatic backup copies this often in every daemon this test binary starts from now ([`set_backup_every`]).
static BACKUP_EVERY: std::sync::OnceLock<std::time::Duration> = std::sync::OnceLock::new();

/// Makes the daemons this test binary starts copy their backups every `every`, a change a second after it.
pub fn set_backup_every(every: std::time::Duration) {
    let _ = BACKUP_EVERY.set(every);
}

/// Starts a daemon on an initialised data dir; returns once its API answers.
fn launch(data: &Path, net: bool) -> (JoinHandle<anyhow::Result<()>>, SocketAddr, String, Client) {
    let opts = Options {
        data_dir: data.to_owned(),
        config: None,
        listen: Some("127.0.0.1:0".parse().unwrap()),
        embedded: None,
        system_backup: None,
        backup_every: BACKUP_EVERY.get().copied(),
    };
    let thread = std::thread::Builder::new()
        .name("daemon".into())
        .spawn(move || szn_daemon::run::run(opts, if net { szn_daemon::net::starter() } else { None }))
        .unwrap();
    let api = Paths::new(data).api();
    let up = wait_for(SLOW, || api.exists() || thread.is_finished());
    if thread.is_finished() {
        panic!("the daemon stopped at start: {:?}", thread.join().unwrap().err());
    }
    assert!(up.is_some(), "no api.json after {SLOW:?}");
    let file: ApiFile = serde_json::from_slice(&std::fs::read(&api).unwrap()).unwrap();
    assert!(file.addr.ip().is_loopback() && file.addr.port() != 0, "{file:?}");
    let token = std::fs::read_to_string(Paths::new(data).token()).unwrap().trim().to_owned();
    let client = Client::for_data_dir(data).unwrap();
    (thread, file.addr, token, client)
}

impl Daemon {
    /// Creates a node in a new temp dir and starts a daemon on it; `extra` is added to its `config.toml`.
    pub fn start(extra: &str) -> Self {
        Self::start_full(extra, false, |_| {})
    }

    /// As [`Daemon::start`], with `prepare` run on the new node's data dir before the daemon starts.
    pub fn start_with(extra: &str, prepare: impl FnOnce(&Path)) -> Self {
        Self::start_full(extra, false, prepare)
    }

    /// [`Daemon::start`] with the network: the public node listens on 127.0.0.1 (TCP, a free port), with no
    /// bootstrap peers, and syncs every 5 seconds.
    pub fn start_net(extra: &str) -> Self {
        Self::start_net_on("/ip4/127.0.0.1/tcp/0", extra)
    }

    /// [`Daemon::start_net`] with the public node listening on `listen`.
    pub fn start_net_on(listen: &str, extra: &str) -> Self {
        Self::start_net_every(listen, 5, extra)
    }

    /// [`Daemon::start_net_on`] with sync rounds every `secs` seconds.
    pub fn start_net_every(listen: &str, secs: u64, extra: &str) -> Self {
        let net =
            format!("p2p_listen = [\"{listen}\"]\nbootstrap = []\nsync_interval_secs = {secs}\nrelay_server = false\n");
        Self::start_full(&format!("{net}{extra}"), true, |_| {})
    }

    /// A new node of the identity of `root` (one more device of it), with the network when `net`, as
    /// [`Daemon::start`] and [`Daemon::start_net`].
    pub fn start_as(root: &szn_model::SecretKey, extra: &str, net: bool) -> Self {
        let root = szn_model::SecretKey::from_seed(&root.seed());
        let extra = if net {
            format!(
                "p2p_listen = [\"/ip4/127.0.0.1/tcp/0\"]\nbootstrap = []\nsync_interval_secs = 5\nrelay_server = false\n{extra}"
            )
        } else {
            extra.to_owned()
        };
        Self::start_from(&extra, net, |_| RootSource::Existing(root), |_| {})
    }

    fn start_full(extra: &str, net: bool, prepare: impl FnOnce(&Path)) -> Self {
        Self::start_from(extra, net, |out| RootSource::New { out, passphrase: None }, prepare)
    }

    fn start_from(
        extra: &str,
        net: bool,
        source: impl FnOnce(PathBuf) -> RootSource,
        prepare: impl FnOnce(&Path),
    ) -> Self {
        // `SZN_LOG` (an `EnvFilter`) logs every daemon of the test, with the test's output.
        if let Ok(f) = std::env::var("SZN_LOG") {
            let filter = tracing_subscriber::EnvFilter::new(f);
            let _ = tracing_subscriber::fmt().with_env_filter(filter).with_test_writer().try_init();
        }
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let out = tmp.path().join("root.key");
        szn_daemon::state::init(&Paths::new(&data), source(out), None).unwrap();
        prepare(&data);
        let downloads = toml::Value::String(tmp.path().join("downloads").display().to_string());
        let config = format!(
            "accuraterip = false\napi_listen = \"127.0.0.1:0\"\ndownload_dir = {downloads}\nmdns = false\nupnp = false\n\
             {extra}"
        );
        std::fs::write(data.join("config.toml"), config).unwrap();
        let (thread, addr, token, client) = launch(&data, net);
        Self { tmp, data, addr, token, client, net, thread: Some(thread) }
    }

    /// Stops the daemon and starts it again on the same data dir.
    pub fn restart(&mut self) {
        self.shutdown().unwrap();
        let (thread, addr, token, client) = launch(&self.data, self.net);
        (self.addr, self.token, self.client, self.thread) = (addr, token, client, Some(thread));
    }

    /// A folder in the temp dir (created).
    pub fn dir(&self, name: &str) -> PathBuf {
        let p = self.tmp.path().join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// `GET` with the token; panics on an error answer.
    pub fn get(&self, path: &str) -> Value {
        self.client.get(path).unwrap_or_else(|e| panic!("GET {path}: {e:#}"))
    }

    /// `POST` JSON with the token; panics on an error answer.
    pub fn post(&self, path: &str, body: Value) -> Value {
        self.client.post(path, &body).unwrap_or_else(|e| panic!("POST {path} {body}: {e:#}"))
    }

    /// `POST` JSON with the token, expecting a refusal with `status`; returns the error message.
    pub fn post_refused(&self, path: &str, body: Value, status: u16) -> String {
        let (auth, text) = (self.bearer(), body.to_string());
        let r = self.raw("POST", path, &[("Authorization", &auth), ("Content-Type", "application/json")], Some(&text));
        assert_eq!(r.status, status, "POST {path} {body}: {}", r.body);
        r.json()["error"].as_str().unwrap_or_else(|| panic!("no error message: {}", r.body)).to_owned()
    }

    /// `GET` with the token, expecting a refusal with `status`; returns the error message.
    pub fn get_refused(&self, path: &str, status: u16) -> String {
        let r = self.raw("GET", path, &[("Authorization", &self.bearer())], None);
        assert_eq!(r.status, status, "GET {path}: {}", r.body);
        r.json()["error"].as_str().unwrap_or_else(|| panic!("no error message: {}", r.body)).to_owned()
    }

    /// The `Authorization` header value.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.token)
    }

    /// `127.0.0.1:<port>`.
    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.addr.port())
    }

    /// A request with exactly these headers (and `Host: 127.0.0.1:<port>` unless a Host header is given).
    pub fn raw(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Raw {
        let host = self.host();
        let mut all: Vec<(&str, &str)> = headers.to_vec();
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            all.insert(0, ("Host", &host));
        }
        raw(self.addr, method, path, &all, body)
    }

    /// Starts an import and waits for the importer; returns the import ID and the review.
    pub fn import(&self, path: &Path) -> (u64, Value) {
        let id = self.post("/api/import", json!({ "path": path }))["id"].as_u64().unwrap();
        (id, self.wait_import(id))
    }

    /// Waits until an import is no longer running; returns the review.
    pub fn wait_import(&self, id: u64) -> Value {
        let mut v = Value::Null;
        let done = wait_for(SLOW, || {
            v = self.get(&format!("/api/import/{id}"));
            v["state"] != "running"
        });
        assert!(done.is_some(), "import {id} still running after {SLOW:?}");
        v
    }

    /// Asks the daemon to stop and waits for it.
    pub fn stop(mut self) {
        self.shutdown().unwrap();
    }

    fn shutdown(&mut self) -> anyhow::Result<()> {
        let Some(t) = self.thread.take() else { return Ok(()) };
        if !t.is_finished() {
            let v = self.client.post("/api/shutdown", &json!({}))?;
            assert_eq!(v, json!({ "stopping": true }));
        }
        let res = t.join().map_err(|_| anyhow::anyhow!("the daemon thread panicked"))?;
        assert!(!self.data.join("api.json").exists(), "api.json is removed when the daemon stops");
        res
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Err(e) = self.shutdown()
            && !std::thread::panicking()
        {
            panic!("stopping the daemon: {e:#}");
        }
    }
}

/// An answer read off the wire.
#[derive(Debug)]
pub struct Raw {
    /// Status code.
    pub status: u16,
    /// Headers in order, names lower-cased.
    pub headers: Vec<(String, String)>,
    /// The body as text (lossy).
    pub body: String,
    /// The body.
    pub bytes: Vec<u8>,
}

impl Raw {
    /// The first value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The body as JSON.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.body))
    }
}

/// One HTTP/1.1 request on a new connection with exactly the headers given (plus `Content-Length` for a body and
/// `Connection: close`), read to the end.
pub fn raw(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Raw {
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).unwrap();
    s.set_read_timeout(Some(SLOW)).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("Connection: close\r\n\r\n");
    req.push_str(body.unwrap_or(""));
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or_else(|| panic!("no header end: {buf:?}"));
    let head = std::str::from_utf8(&buf[..end]).unwrap();
    let body = &buf[end + 4..];
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap();
    let status = status_line.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("{status_line}"));
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let chunked = headers.iter().any(|(k, v)| k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked"));
    let bytes = if chunked { unchunk(body) } else { body.to_vec() };
    Raw { status, headers, body: String::from_utf8_lossy(&bytes).into_owned(), bytes }
}

fn unchunk(mut s: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let eol = s.windows(2).position(|w| w == b"\r\n").expect("chunk size line");
        let size = std::str::from_utf8(&s[..eol]).unwrap();
        let n = usize::from_str_radix(size.split(';').next().unwrap().trim(), 16).expect("chunk size");
        if n == 0 {
            return out;
        }
        let rest = &s[eol + 2..];
        out.extend_from_slice(&rest[..n]);
        s = &rest[n + 2..];
    }
}
