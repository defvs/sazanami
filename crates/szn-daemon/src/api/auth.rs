//! Local API access (SPEC §10, Local API): a proof made with the token from the data dir (the `szn` command and the
//! app, [`crate::apiproof`]: the token itself never travels) or the token in an `Authorization: Bearer` header (other
//! clients); a Host header naming the API; a JSON content type on every request that changes state. An answer to a
//! request with a proof carries the daemon's proof. No CORS headers are ever sent.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, Ordering};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::App;
use crate::apiproof::{self, Keys, WINDOW_MS};

/// At most this many request proofs are remembered (those of the last `2 × WINDOW_MS`); past it, requests with a
/// proof are refused until older ones expire. About 1,700 requests a second for ten minutes.
const SEEN_MAX: usize = 1 << 20;

/// The token, the daemon's instance, and the names the API answers to.
pub struct Auth {
    token: String,
    keys: Keys,
    instance: String,
    port: AtomicU16,
    names: Vec<String>,
    seen: Mutex<Seen>,
}

/// The nonces of accepted request proofs, until a proof with them would be refused for its time anyway.
#[derive(Default)]
struct Seen {
    set: HashSet<[u8; 16]>,
    /// (forget after, in ms since the Unix epoch, nonce), oldest first.
    order: VecDeque<(u64, [u8; 16])>,
}

/// How a request was let in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The token itself, in an `Authorization: Bearer` header.
    Bearer,
    /// A request proof; its answers carry the daemon's proof over it.
    Proof([u8; 32]),
}

/// Why a request was refused, and the request proof when it was made with the token (its answer then carries the
/// daemon's proof, so the client can trust the refusal).
#[derive(Debug, PartialEq, Eq)]
pub struct Refused {
    pub status: StatusCode,
    pub message: &'static str,
    pub proof: Option<[u8; 32]>,
}

/// Compares in time independent of where the first difference is.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Auth {
    /// Access with `token` to the daemon instance `instance` (the value written to `api.json`); `names` are extra Host
    /// names.
    pub fn new(token: String, instance: String, names: Vec<String>) -> Self {
        let keys = Keys::new(&token);
        Self { token, keys, instance, port: AtomicU16::new(0), names, seen: Mutex::default() }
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

    /// Whether the request carries the token in an `Authorization: Bearer` header.
    pub fn authorised(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .is_some_and(|t| same(t.trim().as_bytes(), self.token.as_bytes()))
    }

    /// Checks a request's access at `now` (ms since the Unix epoch): its Host header, then a request proof or the
    /// token. A proof is taken once.
    pub fn access(&self, method: &Method, target: &str, headers: &HeaderMap, now: u64) -> Result<Access, Refused> {
        let refused = |status, message, proof| Refused { status, message, proof };
        let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
        let value = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
        let claim = value.starts_with(apiproof::SCHEME).then(|| apiproof::parse(value));
        let proof = match &claim {
            Some(Some(c)) if self.keys.verify(c, &self.instance, method.as_str(), host, target) => Some(c.proof),
            _ => None,
        };
        if !self.host_ok(host) {
            return Err(refused(
                StatusCode::MISDIRECTED_REQUEST,
                "the Host header does not name this node's API",
                proof,
            ));
        }
        let c = match claim {
            None if self.authorised(headers) => return Ok(Access::Bearer),
            None => return Err(refused(StatusCode::UNAUTHORIZED, "the API token is needed", None)),
            Some(None) => return Err(refused(StatusCode::UNAUTHORIZED, "the request's proof is malformed", None)),
            Some(Some(c)) => c,
        };
        let Some(proof) = proof else {
            return Err(refused(
                StatusCode::UNAUTHORIZED,
                "the request's proof does not match this daemon (another token, or a daemon that has restarted)",
                None,
            ));
        };
        if c.t.abs_diff(now) > WINDOW_MS {
            return Err(refused(
                StatusCode::UNAUTHORIZED,
                "the request's time is more than 5 minutes away from the daemon's clock",
                Some(proof),
            ));
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        while seen.order.front().is_some_and(|(until, _)| *until < now) {
            let (_, n) = seen.order.pop_front().unwrap();
            seen.set.remove(&n);
        }
        if seen.set.contains(&c.nonce) {
            return Err(refused(StatusCode::UNAUTHORIZED, "this request proof was used before", Some(proof)));
        }
        if seen.set.len() >= SEEN_MAX {
            return Err(refused(StatusCode::TOO_MANY_REQUESTS, "too many requests; try again later", Some(proof)));
        }
        // A proof is refused for its time once the clock is past `t + WINDOW_MS`, which is at most `now + 2 ×
        // WINDOW_MS`: forgetting it then keeps the queue in time order.
        seen.set.insert(c.nonce);
        seen.order.push_back((now + 2 * WINDOW_MS, c.nonce));
        Ok(Access::Proof(proof))
    }

    /// Adds the daemon's proof to an answer to a request with proof `request`.
    pub fn prove(&self, request: &[u8; 32], res: &mut Response) {
        let v = hex::encode(self.keys.answer(request, res.status().as_u16()));
        res.headers_mut().insert(apiproof::ANSWER_HEADER, HeaderValue::from_str(&v).expect("hex"));
    }
}

/// Whether a request's content type is JSON.
fn json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json")))
}

fn refuse(status: StatusCode, msg: &str) -> Response {
    (status, axum::Json(serde_json::json!({ "error": msg }))).into_response()
}

/// The access checks, before every route.
pub async fn check(State(app): State<std::sync::Arc<App>>, req: Request, next: Next) -> Response {
    checked(&app.auth, req, next).await
}

/// The access checks of an [`Auth`] alone, for servers that answer as the daemon does (the app's tests).
pub async fn guard(State(auth): State<std::sync::Arc<Auth>>, req: Request, next: Next) -> Response {
    checked(&auth, req, next).await
}

async fn checked(auth: &Auth, req: Request, next: Next) -> Response {
    let target = req.uri().path_and_query().map_or("/", |p| p.as_str()).to_owned();
    let access = auth.access(req.method(), &target, req.headers(), apiproof::now_ms());
    let proof = match access {
        Ok(Access::Proof(p)) => Some(p),
        Ok(Access::Bearer) => None,
        Err(r) => {
            let mut res = refuse(r.status, r.message);
            if let Some(p) = r.proof {
                auth.prove(&p, &mut res);
            }
            return res;
        }
    };
    let mut res = if !matches!(*req.method(), Method::GET | Method::HEAD) && !json(req.headers()) {
        refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE, "requests that change state must be JSON")
    } else {
        next.run(req).await
    };
    if let Some(p) = proof {
        auth.prove(&p, &mut res);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_tokens() {
        let a = Auth::new("t0k".into(), "i1".into(), vec!["nas.lan".into()]);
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

    /// Security review M1: a request proof is taken once, only by the daemon instance it was made for, within the
    /// time window, for the Host, method and path it names; the token itself is still taken in a Bearer header.
    #[test]
    fn request_proofs() {
        let a = Auth::new("t0k".into(), "i1".into(), vec![]);
        a.set_port(7740);
        let now = 1_800_000_000_000;
        let headers = |instance: &str, t: u64, nonce: u8, host: &str, target: &str| {
            let k = Keys::new("t0k");
            let c = apiproof::Claim {
                t,
                nonce: [nonce; 16],
                proof: k.request(instance, t, &[nonce; 16], "GET", host, target),
            };
            let mut h = HeaderMap::new();
            h.insert(header::HOST, host.parse().unwrap());
            h.insert(header::AUTHORIZATION, apiproof::header(&c).parse().unwrap());
            (h, c.proof)
        };
        let (h, p) = headers("i1", now, 1, "127.0.0.1:7740", "/api/status");
        assert_eq!(a.access(&Method::GET, "/api/status", &h, now), Ok(Access::Proof(p)));
        let again = a.access(&Method::GET, "/api/status", &h, now + 1).unwrap_err();
        assert_eq!((again.status, again.proof), (StatusCode::UNAUTHORIZED, Some(p)), "a replay");
        let (h, _) = headers("i1", now, 2, "127.0.0.1:7740", "/api/status");
        assert!(a.access(&Method::POST, "/api/status", &h, now).is_err(), "another method");
        assert!(a.access(&Method::GET, "/api/status?x", &h, now).is_err(), "another path");
        let (h, p) = headers("i1", now - WINDOW_MS - 1, 3, "127.0.0.1:7740", "/api/status");
        let old = a.access(&Method::GET, "/api/status", &h, now).unwrap_err();
        assert_eq!((old.status, old.proof), (StatusCode::UNAUTHORIZED, Some(p)), "too old");
        let (h, _) = headers("i0", now, 4, "127.0.0.1:7740", "/api/status");
        let other = a.access(&Method::GET, "/api/status", &h, now).unwrap_err();
        assert_eq!((other.status, other.proof), (StatusCode::UNAUTHORIZED, None), "another daemon instance");
        let (h, _) = headers("i1", now, 5, "127.0.0.1:7741", "/api/status");
        assert_eq!(a.access(&Method::GET, "/api/status", &h, now).unwrap_err().status, StatusCode::MISDIRECTED_REQUEST);
        // Remembered nonces are forgotten once a proof with them is refused for its time anyway.
        let (h, p) = headers("i1", now, 6, "127.0.0.1:7740", "/api/status");
        assert_eq!(a.access(&Method::GET, "/api/status", &h, now), Ok(Access::Proof(p)));
        let later = now + 2 * WINDOW_MS + 1;
        let (h2, p2) = headers("i1", later, 7, "127.0.0.1:7740", "/api/status");
        assert_eq!(a.access(&Method::GET, "/api/status", &h2, later), Ok(Access::Proof(p2)));
        assert!(!a.seen.lock().unwrap().set.contains(&[6; 16]));
        assert!(a.access(&Method::GET, "/api/status", &h, later).is_err());
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:7740".parse().unwrap());
        h.insert(header::AUTHORIZATION, "Bearer t0k".parse().unwrap());
        assert_eq!(a.access(&Method::GET, "/api/status", &h, now), Ok(Access::Bearer));
    }
}
