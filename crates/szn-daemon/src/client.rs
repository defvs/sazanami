//! A client of a running daemon's local API, for the `szn` command, the app and tests: finds the daemon through
//! `api.json` and `api.token` in the data dir. The token never leaves this process: each request carries a proof
//! made with it, and an answer without the daemon's proof is refused ([`crate::apiproof`], SPEC §10).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::apiproof::{self, Claim, Keys};
use crate::run::ApiFile;
use crate::state::Paths;

/// The User-Agent sent to the daemon.
const AGENT: &str = "szn-cli";

/// A connection to a daemon.
pub struct Client {
    base: String,
    host: String,
    instance: String,
    keys: Keys,
    agent: ureq::Agent,
}

/// A transport failure: the daemon could not be reached, its answer could not be read, or the answer did not come
/// from the daemon (no proof made with the token).
#[derive(Debug)]
pub struct Unreachable(pub String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreachable {}

/// An answer as it came: its status, headers (names in lower case) and body, for clients that hand answers on as they
/// are (the Android app).
#[derive(Debug)]
pub struct RawAnswer {
    /// The HTTP status.
    pub status: u16,
    /// The headers, names in lower case, in the order sent.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Client {
    /// Connects to the daemon running on a data dir.
    pub fn for_data_dir(data: &Path) -> Result<Self> {
        let paths = Paths::new(data);
        if !paths.holds_node() {
            bail!("{} holds no node; run `szn init` first", data.display());
        }
        #[allow(clippy::disallowed_methods, reason = "the data folder")]
        let api = std::fs::read(paths.api()).map_err(|_| {
            anyhow!(
                "no daemon runs on {}; start one with `szn daemon` (or `szn --data-dir {} daemon`)",
                data.display(),
                data.display()
            )
        })?;
        let api: ApiFile = serde_json::from_slice(&api).context("reading api.json")?;
        if api.instance.is_empty() {
            bail!(
                "the daemon on {} is from an older version of szn: stop it (`szn stop`, or end process {}) and start \
                 it again",
                data.display(),
                api.pid
            );
        }
        let token = crate::keys::read_private_string(&paths.token())?;
        Ok(Self::new(api.addr, &api.instance, &token))
    }

    /// A client of the daemon instance `instance` at an API address, with the token.
    pub fn new(addr: std::net::SocketAddr, instance: &str, token: &str) -> Self {
        let ip = if addr.ip().is_unspecified() {
            if addr.is_ipv4() { "127.0.0.1".to_string() } else { "[::1]".to_string() }
        } else if addr.is_ipv6() {
            format!("[{}]", addr.ip())
        } else {
            addr.ip().to_string()
        };
        let host = format!("{ip}:{}", addr.port());
        Self {
            base: format!("http://{host}"),
            host,
            instance: instance.to_owned(),
            keys: Keys::new(token),
            agent: agent(AGENT),
        }
    }

    /// The API's base URL.
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The API's host and port.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Sends a request with a fresh proof (`body`: JSON for a `POST`) and checks the daemon's proof on the answer.
    fn send(
        &self,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> std::result::Result<ureq::http::Response<ureq::Body>, Unreachable> {
        let url = format!("{}{path}", self.base);
        let uri: ureq::http::Uri =
            url.parse().map_err(|e| Unreachable(format!("cannot ask the daemon for {path}: {e}")))?;
        let target = uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
        let method = if body.is_some() { "POST" } else { "GET" };
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|e| Unreachable(format!("random: {e}")))?;
        let t = apiproof::now_ms();
        let proof = self.keys.request(&self.instance, t, &nonce, method, &self.host, &target);
        let access = apiproof::header(&Claim { t, nonce, proof });
        let r = match body {
            None => self.agent.get(uri).header("Host", &self.host).header("Authorization", access).call(),
            Some(b) => self
                .agent
                .post(uri)
                .header("Host", &self.host)
                .header("Authorization", access)
                .content_type("application/json")
                .send(b),
        };
        let r = r.map_err(|e| Unreachable(format!("cannot reach the daemon at {}: {e}", self.host)))?;
        let answer = r.headers().get(apiproof::ANSWER_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !self.keys.answer_ok(&proof, r.status().as_u16(), answer) {
            return Err(Unreachable(format!(
                "the program answering at {} is not this node's daemon (it did not prove it holds the API token); \
                 the daemon may have stopped: start it again",
                self.host
            )));
        }
        Ok(r)
    }

    /// A request with the HTTP status of the answer: `GET` without a body, `POST` with JSON. Transport failures are
    /// [`Unreachable`] errors.
    pub fn call(&self, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        let mut r = self.send(path, body.map(|b| b.to_string().into_bytes()))?;
        let status = r.status().as_u16();
        let text = r
            .body_mut()
            .with_config()
            .limit(1 << 32)
            .read_to_string()
            .map_err(|e| Unreachable(format!("reading the answer: {e}")))?;
        let v = if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
        Ok((status, v))
    }

    /// A request as given (`GET` without a body, `POST` with JSON bytes), with the answer as it came: status,
    /// headers and at most `limit` bytes of body. The daemon's proof is checked as for every request.
    pub fn raw(&self, path: &str, body: Option<Vec<u8>>, limit: u64) -> std::result::Result<RawAnswer, Unreachable> {
        let mut r = self.send(path, body)?;
        let status = r.status().as_u16();
        let headers = r
            .headers()
            .iter()
            .map(|(k, v)| (k.as_str().to_ascii_lowercase(), String::from_utf8_lossy(v.as_bytes()).into_owned()))
            .collect();
        let body = r
            .body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| Unreachable(format!("reading the answer: {e}")))?;
        Ok(RawAnswer { status, headers, body })
    }

    /// `GET` raw bytes, at most `limit`, with the HTTP status. Transport failures are [`Unreachable`] errors.
    pub fn call_bytes(&self, path: &str, limit: u64) -> Result<(u16, Vec<u8>)> {
        let mut r = self.send(path, None)?;
        let status = r.status().as_u16();
        let bytes =
            r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| anyhow!("reading the answer: {e}"))?;
        Ok((status, bytes))
    }

    fn finish(
        &self,
        r: std::result::Result<ureq::http::Response<ureq::Body>, Unreachable>,
        what: &str,
    ) -> Result<Value> {
        let mut r = r.map_err(|e| anyhow!("{what}: {e}"))?;
        let status = r.status();
        let text = r
            .body_mut()
            .with_config()
            .limit(1 << 32)
            .read_to_string()
            .map_err(|e| anyhow!("{what}: reading the answer: {e}"))?;
        let v: Value =
            if text.is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) };
        if !status.is_success() {
            let msg = v.get("error").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| v.to_string());
            bail!("{msg}");
        }
        Ok(v)
    }

    /// `GET` a route (path and query).
    pub fn get(&self, path: &str) -> Result<Value> {
        self.finish(self.send(path, None), path)
    }

    /// `GET` raw bytes.
    pub fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut r = self.send(path, None)?;
        if !r.status().is_success() {
            let t = r.body_mut().read_to_string().unwrap_or_default();
            bail!(
                "{}",
                serde_json::from_str::<Value>(&t)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(str::to_owned))
                    .unwrap_or(t)
            );
        }
        r.body_mut().with_config().limit(1 << 32).read_to_vec().map_err(|e| anyhow!("reading the answer: {e}"))
    }

    /// `POST` JSON to a route.
    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.finish(self.send(path, Some(body.to_string().into_bytes())), path)
    }
}

/// An agent that reports statuses as answers, follows no redirect, waits as long as a route takes, and goes through
/// no proxy (the proxy settings of the environment are for the internet, not for this computer's daemon).
fn agent(user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .user_agent(user_agent)
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(5)))
        .build()
        .into()
}

/// Percent-encodes a query value.
pub fn query(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
