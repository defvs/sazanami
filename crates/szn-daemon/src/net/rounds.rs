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
use tokio::task::JoinHandle;

use super::peer_text;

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
    /// the peers done by then, `{peer, stored: 0, running: true}` for the others, whose tasks go on.
    pub async fn round<S, Fut>(
        &self,
        peers: &[PeerId],
        times: RoundTimes,
        sync: S,
        spawn: impl Fn(Task) -> JoinHandle<Value>,
    ) -> Vec<Value>
    where
        S: Fn(PeerId) -> Fut,
        Fut: Future<Output = Value> + Send + 'static,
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
            match tokio::time::timeout_at(deadline, &mut task).await {
                Ok(Ok(v)) => out.push(v),
                Ok(Err(e)) => tracing::warn!(%peer, "feed sync task: {e}"),
                Err(_) => out.push(running(&peer)),
            }
        }
        out
    }
}
