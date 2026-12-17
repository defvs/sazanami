//! Logs: the node's `tracing` events go to logcat (tag `szn`) and to `daemon.log` in the data folder, as for a
//! daemon the desktop app starts (SPEC §10). Panics are logged before UniFFI or the node's thread catches them.
//! `SZN_LOG` sets the filter (default `info`).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, Once};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// `daemon.log` is moved to `daemon.log.1` at a start past this size, so a phone keeps at most twice this.
const LOG_ROTATE: u64 = 8 << 20;

/// The open `daemon.log`, for the node running now.
static FILE: Mutex<Option<File>> = Mutex::new(None);

/// Writes to the open `daemon.log`, when there is one.
struct DaemonLog;

impl Write for DaemonLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(f) => f.write(buf),
            None => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match FILE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

impl<'a> MakeWriter<'a> for DaemonLog {
    type Writer = DaemonLog;

    fn make_writer(&'a self) -> Self::Writer {
        DaemonLog
    }
}

/// Sets the logs up once per process.
pub(crate) fn init() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let filter = EnvFilter::try_from_env("SZN_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
        let file = tracing_subscriber::fmt::layer().with_ansi(false).with_writer(DaemonLog);
        let registry = tracing_subscriber::registry().with(filter).with(file);
        #[cfg(target_os = "android")]
        let done = registry.with(paranoid_android::layer("szn").with_ansi(false)).try_init();
        #[cfg(not(target_os = "android"))]
        let done = registry.with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr)).try_init();
        if done.is_err() {
            // Another subscriber is set (a test's): the events go there.
            return;
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            tracing::error!("panic: {info}");
            previous(info);
        }));
    });
}

/// Sends the logs to `daemon.log` in a data folder from now on (moving a large one aside first).
#[allow(clippy::disallowed_methods, reason = "the data folder")]
pub(crate) fn to_data_dir(data: &Path) {
    let path = data.join("daemon.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_ROTATE) {
        let _ = std::fs::rename(&path, data.join("daemon.log.1"));
    }
    let file = OpenOptions::new().create(true).append(true).open(&path);
    if let Err(e) = &file {
        tracing::warn!("cannot open {}: {e}", path.display());
    }
    *FILE.lock().unwrap_or_else(|e| e.into_inner()) = file.ok();
}
