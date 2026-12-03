//! Where tracks come from: `/api/play` on the node, through the app's connection (a local node or one reached through
//! a login link alike).

use std::sync::Arc;

use serde_json::Value;

/// A track's state on the node (`GET /api/play/{pcm_id}/state`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrackState {
    /// Held in a library folder here: every byte can be read.
    pub held: bool,
    /// The WAV file's size in bytes (0 when unknown).
    pub size: u64,
    /// Bytes from the start that can be read.
    pub ready: u64,
    pub seconds: f64,
    /// `held`, `arriving`, `waiting`, `failed` or `none`.
    pub state: String,
    pub error: String,
}

impl TrackState {
    /// From the node's answer.
    pub fn from_json(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        Self {
            held: v.get("held").and_then(Value::as_bool).unwrap_or(false),
            size: v.get("size").and_then(Value::as_u64).unwrap_or(0),
            ready: v.get("ready").and_then(Value::as_u64).unwrap_or(0),
            seconds: v.get("seconds").and_then(Value::as_f64).unwrap_or(0.0),
            state: s("state"),
            error: s("error"),
        }
    }

    /// Whether every byte can be read now and later.
    pub fn complete(&self) -> bool {
        self.held || self.state == "held" || (self.size > 0 && self.ready >= self.size && self.state != "failed")
    }

    /// The part of the track that can be read, 0 to 1.
    pub fn fraction(&self) -> f64 {
        if self.held || self.state == "held" {
            1.0
        } else if self.size > 0 {
            (self.ready as f64 / self.size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// An answer to a byte range request.
#[derive(Debug, PartialEq, Eq)]
pub enum Range {
    /// Bytes from the offset asked (perhaps fewer than asked).
    Bytes(Vec<u8>),
    /// None have arrived yet (204).
    NotYet,
    /// The offset is at or past the end (416).
    End,
}

/// Why a request failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The node could not be reached.
    Unreachable(String),
    /// The node answered with an error: its status and message.
    Refused(u16, String),
}

impl Fail {
    pub fn message(&self) -> &str {
        match self {
            Fail::Unreachable(m) | Fail::Refused(_, m) => m,
        }
    }
}

/// Tracks' bytes and states, as `/api/play` gives them.
pub trait Source: Send + Sync {
    fn state(&self, pcm_id: &str) -> Result<TrackState, Fail>;
    fn range(&self, pcm_id: &str, offset: u64, len: u64) -> Result<Range, Fail>;
}

/// A track id: a full BLAKE3 hash in lower-case hex.
pub fn valid_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The node behind a connection.
pub struct Node(pub &'static crate::conn::Conn);

impl Source for Node {
    fn state(&self, pcm_id: &str) -> Result<TrackState, Fail> {
        let a = self.0.request(&format!("/api/play/{pcm_id}/state"), None);
        match a.status {
            200 => Ok(TrackState::from_json(&a.body)),
            0 => Err(Fail::Unreachable(crate::conn::error_text(0, &a.body))),
            s => Err(Fail::Refused(s, crate::conn::error_text(s, &a.body))),
        }
    }

    fn range(&self, pcm_id: &str, offset: u64, len: u64) -> Result<Range, Fail> {
        match self.0.play_range(pcm_id, offset, len) {
            Ok((200 | 206, b)) if !b.is_empty() => Ok(Range::Bytes(b)),
            Ok((200 | 204 | 206, _)) => Ok(Range::NotYet),
            Ok((416, _)) => Ok(Range::End),
            Ok((s, b)) => {
                let v = serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null);
                Err(Fail::Refused(s, crate::conn::error_text(s, &v)))
            }
            Err(e) => Err(Fail::Unreachable(format!("{e:#}"))),
        }
    }
}

/// The node the app is connected to.
pub fn source() -> Arc<dyn Source> {
    Arc::new(Node(crate::conn()))
}
