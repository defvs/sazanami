//! A few worker threads for API requests, so that many requests at once (a page of covers, a page and its
//! polling) neither block the GUI nor start a thread each.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send>;

/// Worker threads for requests.
const WORKERS: usize = 6;

fn sender() -> &'static Mutex<Sender<Job>> {
    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = std::sync::Arc::new(Mutex::new(rx));
        for i in 0..WORKERS {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("szn-request-{i}")).spawn(move || {
                loop {
                    let job = match rx.lock() {
                        Ok(r) => r.recv(),
                        Err(_) => return,
                    };
                    match job {
                        Ok(job) => job(),
                        Err(_) => return,
                    }
                }
            });
        }
        Mutex::new(tx)
    })
}

/// Runs `f` on a worker thread.
pub fn run(f: impl FnOnce() + Send + 'static) {
    let tx = sender().lock().unwrap_or_else(|e| e.into_inner()).clone();
    let _ = tx.send(Box::new(f));
}

/// Routes the node may hold for minutes: they wait for peers (downloads, syncs, lookups, joins) or read whole folders
/// (scans).
fn waits(path: &str) -> bool {
    let route = path.split('?').next().unwrap_or(path);
    matches!(
        route,
        "/api/get"
            | "/api/sync"
            | "/api/peers/connect"
            | "/api/lookup"
            | "/api/whois"
            | "/api/files/fetch"
            | "/api/groups/join"
            | "/api/library/add"
            | "/api/library/scan"
            | "/api/import/candidates"
    ) || (route.starts_with("/api/groups/") && route.ends_with("/sync"))
}

/// Runs the request for `path` with `f`: on a worker thread, or on a thread of its own for a route the node may hold
/// for minutes, so that those never take the workers the other requests need.
pub fn request(path: &str, f: impl FnOnce() + Send + 'static) {
    request_on(path, Box::new(f), |job| {
        std::thread::Builder::new().name("szn-request-long".into()).spawn(job).map(drop)
    });
}

/// `request`, `spawn` starting the thread of a route that waits.
fn request_on(path: &str, f: Job, spawn: impl FnOnce(Job) -> std::io::Result<()>) {
    if !waits(path) {
        return run(f);
    }
    // The job waits here for its thread: when none can be started, it runs on a worker, as before, rather than
    // leaving the request without an answer.
    let slot = Arc::new(Mutex::new(Some(f)));
    let theirs = slot.clone();
    let started = spawn(Box::new(move || {
        if let Some(f) = take(&theirs) {
            f();
        }
    }));
    if started.is_err()
        && let Some(f) = take(&slot)
    {
        run(f);
    }
}

fn take(slot: &Mutex<Option<Job>>) -> Option<Job> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{WORKERS, request, request_on, waits};

    /// Requests the node holds for minutes (downloads of releases whose peers don't deliver) leave the workers to the
    /// others: the status, pages, reconnecting.
    #[test]
    fn requests_that_wait_leave_the_workers_free() {
        let (hold, held) = channel::<()>();
        let held = Arc::new(Mutex::new(held));
        for _ in 0..WORKERS + 2 {
            let held = held.clone();
            request("/api/get", move || {
                let _ = held.lock().unwrap_or_else(|e| e.into_inner()).recv_timeout(Duration::from_secs(30));
            });
        }
        let (done, answered) = channel();
        request("/api/status", move || {
            let _ = done.send(());
        });
        let fast = answered.recv_timeout(Duration::from_secs(5)).is_ok();
        drop(hold);
        assert!(fast, "a status request waited behind {} downloads", WORKERS + 2);
    }

    /// A request whose thread cannot be started is still answered: on a worker, as before.
    #[test]
    fn a_request_without_its_thread_is_still_answered() {
        let (done, answered) = channel();
        let job = Box::new(move || {
            let _ = done.send(());
        });
        request_on("/api/get", job, |_| Err(std::io::Error::other("no thread (a test)")));
        let ran = answered.recv_timeout(Duration::from_secs(5)).is_ok();
        assert!(ran, "a request was dropped when its thread could not be started");
    }

    #[test]
    fn the_routes_that_wait() {
        for p in
            ["/api/get", "/api/sync", "/api/lookup", "/api/groups/join", "/api/groups/g1/sync", "/api/library/scan"]
        {
            assert!(waits(p), "{p}");
        }
        for p in
            ["/api/status", "/api/groups", "/api/groups/g1", "/api/browse?q=sync", "/api/getaway", "/api/downloads"]
        {
            assert!(!waits(p), "{p}");
        }
    }
}
