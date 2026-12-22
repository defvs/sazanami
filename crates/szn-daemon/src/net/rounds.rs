//! The peers of a feed sync round (SPEC §9): each syncs in a task of its own, at most one sync at a time with each
//! peer whatever the rounds, for a bounded time. A round reports after a bounded wait; a slow peer holds up neither
//! the round nor the other peers, and its sync goes on.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use libp2p::PeerId;
use serde_json::{Value, json};
use szn_model::PublicKey;
use szn_net::feed::{SyncError, SyncFailed, SyncReport};
use tokio::task::JoinHandle;

use super::peer_text;

/// One peer's sessions of a round (from [`super::quota::SyncPlan::sessions`]), run in order by `sync`: what they did,
/// as `POST /api/sync` gives it for the peer (SPEC §9). A session that failed counts what it stored before, and sets
/// `more` when that is something. After a failed session the peer's other full sessions are skipped, but its typed
/// sessions still run (an over-quota author's control and key entries come only through those), unless the peer was
/// dropped, is reachable only through a relay, or the local store failed.
pub async fn peer_sessions<S, Fut>(
    peer: &PeerId,
    sessions: Vec<(Vec<PublicKey>, Option<Vec<String>>)>,
    mut sync: S,
) -> Value
where
    S: FnMut(Vec<PublicKey>, Option<Vec<String>>) -> Fut,
    Fut: Future<Output = Result<SyncReport, SyncFailed>>,
{
    let mut out = json!({ "peer": peer_text(peer), "stored": 0, "invalid": 0, "need": 0, "have": 0 });
    let mut failed = false;
    for (authors, types) in sessions {
        if failed && types.is_none() {
            continue;
        }
        let (r, error) = match sync(authors, types).await {
            Ok(r) => (r, None),
            Err(SyncFailed { error, report }) => (report, Some(error)),
        };
        for (k, n) in [("stored", r.stored), ("invalid", r.invalid), ("need", r.need), ("have", r.have)] {
            out[k] = json!(out[k].as_u64().unwrap_or(0) + n as u64);
        }
        if r.cut.is_some() || (error.is_some() && r.stored > 0) {
            out["more"] = json!(true);
        }
        let Some(error) = error else { continue };
        if out.get("error").is_none() {
            out["error"] = json!(error.to_string());
        }
        failed = true;
        match error {
            SyncError::RelayOnly => {
                out["relay_only"] = json!(true);
                break;
            }
            SyncError::Dropped(_) | SyncError::Store(_) => break,
            SyncError::Request(_) | SyncError::Busy | SyncError::Refused(_) => {}
        }
    }
    out
}

/// How long a round waits, and how long one peer's sync runs.
#[derive(Clone, Copy, Debug)]
pub struct RoundTimes {
    /// How long a round waits for its peers before it reports (those still syncing as `running`), and how long a
    /// peer's sync waits for the peer's sync of an earlier round to end.
    pub wait: Duration,
    /// Longest one peer's syncs of a round run (`error: "timed out"`).
    pub peer_max: Duration,
}

/// The daemon's: a round reports within a minute; one peer's syncs of a round run at most 30 minutes (each feed
/// session also stops after 10).
pub const ROUND_TIMES: RoundTimes =
    RoundTimes { wait: Duration::from_secs(60), peer_max: Duration::from_secs(30 * 60) };

/// A task to spawn.
pub type Task = Pin<Box<dyn Future<Output = Value> + Send>>;

/// The peers being synced with, each with its lock.
#[derive(Default)]
pub struct PeerSyncs {
    locks: Mutex<HashMap<PeerId, Weak<tokio::sync::Mutex<()>>>>,
}

impl PeerSyncs {
    fn lock(&self, peer: PeerId) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, l| l.strong_count() > 0);
        if let Some(l) = map.get(&peer).and_then(Weak::upgrade) {
            return l;
        }
        let l = Arc::new(tokio::sync::Mutex::new(()));
        map.insert(peer, Arc::downgrade(&l));
        l
    }

    /// A peer's sync is running or waiting for its turn.
    pub fn busy(&self) -> bool {
        self.locks.lock().unwrap_or_else(|e| e.into_inner()).values().any(|l| l.strong_count() > 0)
    }

    /// Runs `sync` with each of `peers`, each in a task given to `spawn`. A peer still syncing from an earlier round
    /// is waited for up to `times.wait`, then reported `running`; a peer's sync that passes `times.peer_max` is
    /// stopped (`error: "timed out"`, `more: true`). Returns within `times.wait` of the tasks' start: the results of
    /// the peers done by then, `{peer, stored: 0, running: true}` for the others, whose tasks go on. A peer in
    /// `dial_by` (a provider the round's lookups found, not connected) that `connected` says is still not connected at
    /// its time there is reported `running` then: its dial and sync go on.
    pub async fn round<S, Fut, C, CFut>(
        &self,
        peers: &[PeerId],
        dial_by: &HashMap<PeerId, tokio::time::Instant>,
        times: RoundTimes,
        sync: S,
        spawn: impl Fn(Task) -> JoinHandle<Value>,
        connected: C,
    ) -> Vec<Value>
    where
        S: Fn(PeerId) -> Fut,
        Fut: Future<Output = Value> + Send + 'static,
        C: Fn(PeerId) -> CFut,
        CFut: Future<Output = bool>,
    {
        let running = |peer: &PeerId| json!({ "peer": peer_text(peer), "stored": 0, "running": true });
        let mut tasks = Vec::new();
        for peer in peers.iter().copied() {
            let lock = self.lock(peer);
            let work = sync(peer);
            let task: Task = Box::pin(async move {
                let Ok(_one) = tokio::time::timeout(times.wait, lock.lock_owned()).await else {
                    return running(&peer);
                };
                match tokio::time::timeout(times.peer_max, work).await {
                    Ok(v) => v,
                    Err(_) => json!({ "peer": peer_text(&peer), "stored": 0, "error": "timed out", "more": true }),
                }
            });
            tasks.push((peer, spawn(task)));
        }
        let deadline = tokio::time::Instant::now() + times.wait;
        let mut out = Vec::new();
        for (peer, mut task) in tasks {
            let mut until = deadline;
            if let Some(by) = dial_by.get(&peer) {
                until = (*by).min(deadline);
            }
            let mut r = tokio::time::timeout_at(until, &mut task).await;
            if r.is_err() && until < deadline && connected(peer).await {
                r = tokio::time::timeout_at(deadline, &mut task).await;
            }
            match r {
                Ok(Ok(v)) => out.push(v),
                Ok(Err(e)) => tracing::warn!(%peer, "feed sync task: {e}"),
                Err(_) => out.push(running(&peer)),
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(n: usize) -> SyncReport {
        SyncReport { stored: n, ..Default::default() }
    }

    fn typed(t: &str) -> Option<Vec<String>> {
        Some(vec![t.to_string()])
    }

    /// Runs `sessions` with a peer whose `n`-th session (from 1) gives `answer(n)`; returns the result and the types
    /// of the sessions run.
    async fn run(
        sessions: Vec<Option<Vec<String>>>,
        answer: impl Fn(usize) -> Result<SyncReport, SyncFailed>,
    ) -> (Value, Vec<Option<Vec<String>>>) {
        let authors = vec![PublicKey([1; 32])];
        let sessions = sessions.into_iter().map(|t| (authors.clone(), t)).collect();
        let ran = Mutex::new(Vec::new());
        let out = peer_sessions(&PeerId::random(), sessions, |_, types| {
            let n = {
                let mut ran = ran.lock().unwrap();
                ran.push(types);
                ran.len()
            };
            std::future::ready(answer(n))
        })
        .await;
        (out, ran.into_inner().unwrap())
    }

    /// NET-1: a full session that fails after storing entries counts them and asks for the next round at once; the
    /// peer's other full sessions are skipped, its typed sessions still run.
    #[tokio::test]
    async fn failed_session_counts_and_typed_sessions_run() {
        let sessions = vec![None, None, typed("retract"), typed("revoke")];
        let (out, ran) = run(sessions, |n| match n {
            1 => Err(SyncFailed { error: SyncError::Request("connection reset".into()), report: stored(1_000) }),
            _ => Ok(stored(2)),
        })
        .await;
        assert_eq!(ran, vec![None, typed("retract"), typed("revoke")]);
        assert_eq!(out["stored"], 1_004, "{out}");
        assert_eq!(out["more"], true, "{out}");
        assert!(out["error"].as_str().is_some_and(|e| e.contains("connection reset")), "{out}");

        // A busy peer: the same.
        let (out, ran) = run(vec![None, typed("revoke")], |n| match n {
            1 => Err(SyncError::Busy.into()),
            _ => Ok(stored(1)),
        })
        .await;
        assert_eq!(ran, vec![None, typed("revoke")]);
        assert_eq!((out["stored"].as_u64(), out.get("more")), (Some(1), None), "{out}");
    }

    /// A peer dropped for a session, or reachable only through a relay, runs no more sessions.
    #[tokio::test]
    async fn dropped_peer_stops() {
        let sessions = vec![None, typed("revoke")];
        let (out, ran) = run(sessions.clone(), |_| {
            Err(SyncFailed { error: SyncError::Dropped("bad entry".into()), report: stored(3) })
        })
        .await;
        assert_eq!(ran, vec![None]);
        assert_eq!(out["stored"], 3, "{out}");
        let (out, ran) = run(sessions, |_| Err(SyncError::RelayOnly.into())).await;
        assert_eq!(ran, vec![None]);
        assert_eq!(out["relay_only"], true, "{out}");
    }
}
