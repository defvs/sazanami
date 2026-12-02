//! A client of a running daemon's local API, for the `szn` command, the app and tests: finds the daemon through
//! `api.json` and `api.token` in the data dir, or logs in with a `szn ui` link (a session cookie).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::run::ApiFile;
use crate::state::Paths;

/// The User-Agent sent to the daemon.
const AGENT: &str = "szn-cli";

/// How requests prove access: the API token, or a session from a login link.
enum Access {
    Token(String),
    Session(String),
}

/// A connection to a daemon.
pub struct Client {
    base: String,
    host: String,
    access: Access,
    agent: ureq::Agent,
}

/// A transport failure: the daemon could not be reached, or its answer could not be read.
#[derive(Debug)]
pub struct Unreachable(pub String);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unreachable {}

impl Client {
    /// Connects to the daemon running on a data dir.
    pub fn for_data_dir(data: &Path) -> Result<Self> {
        let paths = Paths::new(data);
        if !paths.holds_node() {
            bail!("{} holds no node; run `szn init` first", data.display());
        }
        let api = std::fs::read(paths.api()).map_err(|_| {
            anyhow!(
                "no daemon runs on {}; start one with `szn daemon` (or `szn --data-dir {} daemon`)",
                data.display(),
                data.display()
            )
        })?;
        let api: ApiFile = serde_json::from_slice(&api).context("reading api.json")?;
        let token = crate::keys::read_private_string(&paths.token())?;
        Ok(Self::new(api.addr, token.trim()))
    }

    /// A client of an API address with a token.
    pub fn new(addr: std::net::SocketAddr, token: &str) -> Self {
        let ip = if addr.ip().is_unspecified() {
            if addr.is_ipv4() { "127.0.0.1".to_string() } else { "[::1]".to_string() }
        } else if addr.is_ipv6() {
            format!("[{}]", addr.ip())
        } else {
            addr.ip().to_string()
        };
        let host = format!("{ip}:{}", addr.port());
        Self { base: format!("http://{host}"), host, access: Access::Token(token.to_owned()), agent: agent(AGENT) }
    }

    /// Logs in with a one-time login link (`szn ui`, `POST /api/ui/login`): `http://<host>/login?t=<code>`. The
    /// session lasts until that daemon stops. `agent` is the User-Agent.
    pub fn login(link: &str, user_agent: &str) -> Result<Self> {
        let link = link.trim();
        let uri: ureq::http::Uri = link.parse().map_err(|_| anyhow!("not a login link"))?;
        let scheme = uri.scheme_str().unwrap_or("");
        if !matches!(scheme, "http" | "https") || uri.path() != "/login" {
            bail!("not a login link");
        }
        let host = uri.authority().map(|a| a.as_str().to_owned()).filter(|a| !a.is_empty() && !a.contains('@'));
        let host = host.ok_or_else(|| anyhow!("not a login link"))?;
        let code = uri
            .query()
            .unwrap_or("")
            .split('&')
            .find_map(|kv| kv.strip_prefix("t="))
            .filter(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphanumeric()))
            .ok_or_else(|| anyhow!("not a login link"))?;
        let agent = agent(user_agent);
        let mut r = agent
            .get(format!("{scheme}://{host}/login?t={code}"))
            .call()
            .map_err(|e| Unreachable(format!("cannot reach {host}: {e}")))?;
        let status = r.status().as_u16();
        let cookie = r
            .headers()
            .get_all(ureq::http::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find_map(|v| v.split(';').next()?.trim().strip_prefix("szn_session=").map(str::to_owned))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()));
        let _ = r.body_mut().with_config().limit(64 * 1024).read_to_vec();
        match cookie {
            Some(s) => Ok(Self { base: format!("{scheme}://{host}"), host, access: Access::Session(s), agent }),
            None if status == 403 => bail!("this login link was used already or has expired"),
            None if status == 421 => bail!("{host} is not a name that node accepts (its `api_host_names` setting)"),
            None => bail!("{host} answered {status}: not a Sazanami node's login link"),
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

    fn with_access<B>(&self, req: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match &self.access {
            Access::Token(t) => req.header("Authorization", format!("Bearer {t}")),
            Access::Session(s) => req.header("Cookie", format!("szn_session={s}")),
        }
    }

    /// A request with the HTTP status of the answer: `GET` without a body, `POST` with JSON. Transport failures are
    /// [`Unreachable`] errors.
    pub fn call(&self, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        let url = format!("{}{path}", self.base);
        let r = match body {
            None => self.with_access(self.agent.get(url)).call(),
            Some(b) => self.with_access(self.agent.post(url)).content_type("application/json").send(b.to_string()),
        };
        let mut r = r.map_err(|e| Unreachable(format!("cannot reach the daemon at {}: {e}", self.host)))?;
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

    /// `GET` raw bytes, at most `limit`, with the HTTP status. Transport failures are [`Unreachable`] errors.
    pub fn call_bytes(&self, path: &str, limit: u64) -> Result<(u16, Vec<u8>)> {
        let mut r = self
            .with_access(self.agent.get(format!("{}{path}", self.base)))
            .call()
            .map_err(|e| Unreachable(format!("cannot reach the daemon at {}: {e}", self.host)))?;
        let status = r.status().as_u16();
        let bytes =
            r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| anyhow!("reading the answer: {e}"))?;
        Ok((status, bytes))
    }

    fn finish(&self, r: Result<ureq::http::Response<ureq::Body>, ureq::Error>, what: &str) -> Result<Value> {
        let mut r = r.map_err(|e| anyhow!("{what}: cannot reach the daemon at {}: {e}", self.host))?;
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
        let r = self.with_access(self.agent.get(format!("{}{path}", self.base))).call();
        self.finish(r, path)
    }

    /// `GET` raw bytes.
    pub fn get_bytes(&self, path: &str) -> Result<Vec<u8>> {
        let mut r = self
            .with_access(self.agent.get(format!("{}{path}", self.base)))
            .call()
            .map_err(|e| anyhow!("cannot reach the daemon at {}: {e}", self.host))?;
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
        let r = self
            .with_access(self.agent.post(format!("{}{path}", self.base)))
            .content_type("application/json")
            .send(body.to_string());
        self.finish(r, path)
    }
}

/// An agent that reports statuses as answers, follows no redirect and waits as long as a route takes.
fn agent(user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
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
