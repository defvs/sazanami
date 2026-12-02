//! Local API access (SPEC §10, Local API): the token from the data dir in an `Authorization: Bearer` header, or a
//! session cookie set by a one-time login link (`szn ui`); a Host header naming the API; a JSON content type on
//! every request that changes state. No CORS headers are ever sent.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::App;

/// Session cookie name.
pub const COOKIE: &str = "szn_session";
/// How long a login code stays usable.
pub const CODE_LIFETIME: Duration = Duration::from_secs(300);

/// Tokens, login codes and sessions.
pub struct Auth {
    token: String,
    port: AtomicU16,
    names: Vec<String>,
    codes: Mutex<HashMap<String, Instant>>,
    sessions: Mutex<HashSet<String>>,
}

/// Compares in time independent of where the first difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Auth {
    /// Access with `token`; `names` are extra Host names.
    pub fn new(token: String, names: Vec<String>) -> Self {
        Self { token, port: AtomicU16::new(0), names, codes: Default::default(), sessions: Default::default() }
    }

    /// Sets the port the API listens on (for the Host check).
    pub fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    /// Whether a Host header value names this API.
    pub fn host_ok(&self, host: &str) -> bool {
        let port = self.port.load(Ordering::Relaxed);
        let host = host.to_ascii_lowercase();
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|h| host == format!("{h}:{port}"))
            || self.names.iter().any(|n| {
                let n = n.to_ascii_lowercase();
                host == n || host == format!("{n}:{port}")
            })
    }

    /// Whether the request carries the token or a live session cookie.
    pub fn authorised(&self, headers: &HeaderMap) -> bool {
        if let Some(v) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok())
            && let Some(t) = v.strip_prefix("Bearer ")
            && same(t.trim().as_bytes(), self.token.as_bytes())
        {
            return true;
        }
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|c| c.trim().strip_prefix(&format!("{COOKIE}=")).map(str::to_owned))
            .any(|s| sessions.iter().any(|x| same(x.as_bytes(), s.as_bytes())))
    }

    /// A new single-use login code.
    pub fn new_code(&self) -> anyhow::Result<String> {
        let code = crate::state::random_hex(16)?;
        let mut codes = self.codes.lock().unwrap_or_else(|e| e.into_inner());
        codes.retain(|_, t| t.elapsed() < CODE_LIFETIME);
        codes.insert(code.clone(), Instant::now());
        Ok(code)
    }

    /// Uses up a login code; returns a new session ID when it was valid.
    pub fn login(&self, code: &str) -> Option<String> {
        let t = self.codes.lock().unwrap_or_else(|e| e.into_inner()).remove(code)?;
        if t.elapsed() >= CODE_LIFETIME {
            return None;
        }
        let s = crate::state::random_hex(32).ok()?;
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(s.clone());
        Some(s)
    }
}

fn refuse(status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": msg }))).into_response()
}

/// The access checks, before every route.
pub async fn check(State(app): State<std::sync::Arc<App>>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    if !app.auth.host_ok(host) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "the Host header does not name this node's API");
    }
    let path = req.uri().path();
    let read = matches!(*req.method(), Method::GET | Method::HEAD);
    // The login link, and the page's script, style sheet and icon (the same for everyone).
    if path == "/login" || (read && path.starts_with("/ui/")) {
        return next.run(req).await;
    }
    if !app.auth.authorised(req.headers()) {
        if path == "/" && read {
            return super::ui::login_needed();
        }
        return refuse(StatusCode::UNAUTHORIZED, "a token or session is needed");
    }
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        let json =
            req.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| {
                v.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
            });
        if !json {
            return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "requests that change state must be JSON");
        }
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_tokens_codes() {
        let a = Auth::new("t0k".into(), vec!["nas.lan".into()]);
        a.set_port(7740);
        assert!(a.host_ok("127.0.0.1:7740"));
        assert!(a.host_ok("localhost:7740"));
        assert!(a.host_ok("[::1]:7740"));
        assert!(a.host_ok("NAS.lan:7740"));
        assert!(a.host_ok("nas.lan"));
        assert!(!a.host_ok("127.0.0.1:7741"));
        assert!(!a.host_ok("evil.example:7740"));
        assert!(!a.host_ok(""));
        let mut h = HeaderMap::new();
        assert!(!a.authorised(&h));
        h.insert(header::AUTHORIZATION, "Bearer t0k".parse().unwrap());
        assert!(a.authorised(&h));
        h.insert(header::AUTHORIZATION, "Bearer t0x".parse().unwrap());
        assert!(!a.authorised(&h));
        let code = a.new_code().unwrap();
        let s = a.login(&code).unwrap();
        assert!(a.login(&code).is_none(), "single use");
        let mut c = HeaderMap::new();
        c.insert(header::COOKIE, format!("x=1; {COOKIE}={s}").parse().unwrap());
        assert!(a.authorised(&c));
        c.insert(header::COOKIE, format!("{COOKIE}=nope").parse().unwrap());
        assert!(!a.authorised(&c));
    }
}
