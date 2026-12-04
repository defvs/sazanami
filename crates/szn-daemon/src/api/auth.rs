//! Local API access (SPEC §10, Local API): the token from the data dir in an `Authorization: Bearer` header; a Host
//! header naming the API; a JSON content type on every request that changes state. No CORS headers are ever sent.

use std::sync::atomic::{AtomicU16, Ordering};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::App;

/// The token, and the names the API answers to.
pub struct Auth {
    token: String,
    port: AtomicU16,
    names: Vec<String>,
}

/// Compares in time independent of where the first difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Auth {
    /// Access with `token`; `names` are extra Host names.
    pub fn new(token: String, names: Vec<String>) -> Self {
        Self { token, port: AtomicU16::new(0), names }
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

    /// Whether the request carries the token.
    pub fn authorised(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| same(t.trim().as_bytes(), self.token.as_bytes()))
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
    if !app.auth.authorised(req.headers()) {
        return refuse(StatusCode::UNAUTHORIZED, "the API token is needed");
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
    fn hosts_and_tokens() {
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
        h.insert(header::AUTHORIZATION, "t0k".parse().unwrap());
        assert!(!a.authorised(&h), "Bearer only");
        h.remove(header::AUTHORIZATION);
        h.insert(header::COOKIE, "szn_session=t0k".parse().unwrap());
        assert!(!a.authorised(&h), "no cookies");
    }
}
