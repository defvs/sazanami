//! A few worker threads for API requests, so that many requests at once (a page of covers, a page and its
//! polling) neither block the GUI nor start a thread each.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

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
