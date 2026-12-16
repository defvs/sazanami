//! API requests to the node running in this process (SPEC §10, Local API), signed here with the token, the answer's
//! proof checked by `szn_daemon::client`.

use std::collections::HashMap;

use szn_daemon::client::Client;

use crate::SznError;

/// The largest answer body read when the app gives no limit.
pub(crate) const DEFAULT_LIMIT: u64 = 1 << 32;

/// An answer of the node: its HTTP status, its headers (names in lower case) and its body (JSON text for every route
/// but `/api/image`, `/api/blobs` and `/api/play`).
#[derive(Clone, Debug, uniffi::Record)]
pub struct ApiAnswer {
    /// The HTTP status.
    pub status: u16,
    /// The headers, names in lower case (a repeated header keeps its last value).
    pub headers: HashMap<String, String>,
    /// The body.
    pub body: Vec<u8>,
}

/// Sends a request: `GET` without a body, `POST` with JSON (`{}` when none is given). `limit` caps the body read
/// (0: [`DEFAULT_LIMIT`]).
pub(crate) fn request(
    client: &Client,
    method: &str,
    path: &str,
    body: Option<String>,
    limit: u64,
) -> Result<ApiAnswer, SznError> {
    if !path.starts_with('/') {
        return Err(SznError::BadRequest(format!("not a path: {path}")));
    }
    let body = match method.to_ascii_uppercase().as_str() {
        "GET" if body.is_some() => return Err(SznError::BadRequest("a GET request has no body".into())),
        "GET" => None,
        "POST" => Some(body.unwrap_or_else(|| "{}".into()).into_bytes()),
        other => return Err(SznError::BadRequest(format!("the API takes GET and POST, not {other}"))),
    };
    let limit = if limit == 0 { DEFAULT_LIMIT } else { limit };
    let a = client.raw(path, body, limit).map_err(|e| SznError::Unreachable(e.0))?;
    Ok(ApiAnswer { status: a.status, headers: a.headers.into_iter().collect(), body: a.body })
}
