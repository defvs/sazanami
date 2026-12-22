//! Automatic backup copies (SPEC §10, Backups): the daemon writes one into the `backup_dir` setting's folder while
//! `backup_auto` is on, once a day and soon after a change that matters (a follow, a group joined or left, an invite,
//! a library folder), keeping the last `backup_keep` of the copies it made there and deleting no other file. In the
//! Android app it also keeps one copy current in the app's files for Android's own backup ([`System`]).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use szn_sys::vfs;

use super::{SYSTEM_BACKUP_MAX, file_name, make, write_private};
use crate::state::{Node, now_ms};

/// How long after a change the copy waits for more (ms).
const DEBOUNCE_MS: u64 = 60_000;
/// A copy at least this often while something is set up (ms): daily.
const PERIOD_MS: u64 = 24 * 3600 * 1000;
/// How often the worker looks.
const TICK: Duration = Duration::from_secs(15);

/// The `meta` key of what the automatic copies did.
const STATE_META: &str = "backup_auto";

/// Test knob: copies every this many seconds, changes taken at once (the multi-node checks).
const TEST_ENV: &str = "SZN_TEST_BACKUP_SECS";

/// Why no copy can be made with `backup_auto` on and no `backup_dir`; also `POST /api/settings`'s refusal.
pub const NO_DIR: &str = "backup_auto: choose the folder first (backup_dir)";

/// The timing in use.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// How often the worker looks.
    pub tick: Duration,
    /// How long a change waits for more (ms).
    pub debounce_ms: u64,
    /// The longest time between two copies (ms).
    pub period_ms: u64,
}

impl Timing {
    /// The daemon's timing: copies at least every `every` and a second after a change when given (tests), or
    /// every [`TEST_ENV`] seconds when that is set, else daily and a minute after a change.
    pub fn new(every: Option<Duration>) -> Self {
        let env = || std::env::var(TEST_ENV).ok().and_then(|v| v.parse::<u64>().ok()).map(Duration::from_secs);
        match every.or_else(env).filter(|d| !d.is_zero()) {
            Some(d) => Timing {
                tick: Duration::from_millis(500),
                debounce_ms: 1000,
                period_ms: u64::try_from(d.as_millis()).unwrap_or(u64::MAX),
            },
            None => Timing { tick: TICK, debounce_ms: DEBOUNCE_MS, period_ms: PERIOD_MS },
        }
    }
}

/// One copy made.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Made {
    /// When (Unix ms).
    pub time: u64,
    /// The file.
    pub path: PathBuf,
    /// Its size.
    pub size: u64,
    /// The small blobs other than keep lists were left out.
    #[serde(default)]
    pub blobs_left_out: bool,
}

/// What the automatic copies did, kept in the store's `meta`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    /// The copies made in the folder, oldest first, that are still there (the only files the daemon deletes).
    #[serde(default)]
    pub made: Vec<Made>,
    /// The last copy in the folder.
    #[serde(default)]
    pub last: Option<Made>,
    /// The digest of what the last copy held of what matters ([`digest`]).
    #[serde(default)]
    pub digest: Option<String>,
    /// Why the last attempt failed.
    #[serde(default)]
    pub error: Option<String>,
    /// When the last attempt failed (Unix ms): the next one waits from then. `last` stays the last copy made.
    #[serde(default)]
    pub tried: Option<u64>,
    /// The copy kept for the system's backup.
    #[serde(default)]
    pub system: Option<Made>,
    /// Its digest.
    #[serde(default)]
    pub system_digest: Option<String>,
    /// Why it failed last.
    #[serde(default)]
    pub system_error: Option<String>,
    /// When it failed last (Unix ms), as `tried`: `system` stays the last copy made.
    #[serde(default)]
    pub system_tried: Option<u64>,
}

/// Reads the state.
pub fn state(node: &Node) -> Result<State> {
    Ok(node.store.backup_meta(STATE_META)?.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
}

fn save(node: &Node, s: &State) -> Result<()> {
    node.store.set_backup_meta(STATE_META, &serde_json::to_vec(s)?)?;
    Ok(())
}

/// A digest of what a change of makes a copy due: the store's ([`szn_store::Store::backup_digest`]), the settings
/// file and the app preferences.
pub fn digest(node: &Node) -> Result<String> {
    let mut h = blake3::Hasher::new();
    h.update(&node.store.backup_digest()?);
    #[allow(clippy::disallowed_methods, reason = "the settings file")]
    let settings = std::fs::read(&node.config_file).unwrap_or_default();
    h.update(&(settings.len() as u64).to_le_bytes());
    h.update(&settings);
    h.update(&node.store.backup_meta("backup_prefs")?.unwrap_or_default());
    Ok(h.finalize().to_hex().to_string())
}

/// The copy kept for the system's own backup (Android): one file, rewritten when due, without the small blobs past
/// [`SYSTEM_BACKUP_MAX`].
#[derive(Clone, Debug)]
pub struct System {
    /// The file.
    pub path: PathBuf,
}

/// The worker's memory between ticks: the digest seen last and since when.
#[derive(Default)]
pub struct Watch {
    seen: Option<(String, u64)>,
}

impl Watch {
    /// One look: makes the copies that are due. Errors are kept in the state for the status, and logged.
    pub fn tick(&mut self, node: &Node, system: Option<&System>, t: &Timing) -> Result<()> {
        let now = now_ms();
        let d = digest(node)?;
        let since = match &self.seen {
            Some((seen, at)) if *seen == d => *at,
            _ => {
                self.seen = Some((d.clone(), now));
                now
            }
        };
        let settled = now.saturating_sub(since) >= t.debounce_ms;
        let mut s = state(node)?;
        // A copy is due when none was made, a period after `at` (the last one), or once a change since it settled.
        let due = |digest: &Option<String>, at: Option<u64>| {
            is_due(now, at, t.period_ms, settled && digest.as_deref() != Some(d.as_str()))
        };
        let cfg = node.settings();
        let folder = cfg.backup_dir.clone().filter(|_| cfg.backup_auto);
        let mut changed = false;
        if let Some(dir) = &folder
            && match s.error {
                // A copy that failed is tried again a minute later (the folder may come back).
                Some(_) => self.retry(now, s.tried, t),
                None => due(&s.digest, s.last.as_ref().map(|m| m.time)),
            }
        {
            match copy(node, dir, cfg.backup_keep, &mut s) {
                Ok(m) => {
                    tracing::info!("backup copy: {} ({} bytes)", m.path.display(), m.size);
                    s.last = Some(m);
                    s.digest = Some(d.clone());
                    s.error = None;
                    s.tried = None;
                }
                Err(e) => {
                    tracing::warn!("backup copy into {}: {e:#}", dir.display());
                    s.error = Some(format!("{e:#}"));
                    s.tried = Some(now);
                }
            }
            changed = true;
        }
        if let Some(sys) = system
            && match s.system_error {
                Some(_) => self.retry(now, s.system_tried, t),
                None => due(&s.system_digest, s.system.as_ref().map(|m| m.time)),
            }
        {
            match system_copy(node, &sys.path) {
                Ok(m) => {
                    s.system = Some(m);
                    s.system_digest = Some(d.clone());
                    s.system_error = None;
                    s.system_tried = None;
                }
                Err(e) => {
                    tracing::warn!("backup copy for the system's backup: {e:#}");
                    s.system_error = Some(format!("{e:#}"));
                    s.system_tried = Some(now);
                }
            }
            changed = true;
        }
        if changed {
            save(node, &s)?;
        }
        Ok(())
    }

    /// After a failure, the next attempt waits a debounce period (a minute at least; the test timing's period at most).
    fn retry(&self, now: u64, tried: Option<u64>, t: &Timing) -> bool {
        tried.is_none_or(|at| now.saturating_sub(at) >= t.debounce_ms.max(60_000).min(t.period_ms))
    }
}

/// Writes a copy into `dir` and deletes the oldest of the copies made there past `keep`.
fn copy(node: &Node, dir: &Path, keep: u32, s: &mut State) -> Result<Made> {
    if !vfs::is_dir(dir) {
        anyhow::bail!("{} is not there", dir.display());
    }
    let (bytes, b) = make(node, true)?;
    let base = file_name(b.made);
    let stem = base.trim_end_matches(&format!(".{}", super::format::EXTENSION)).to_owned();
    let mut path = dir.join(&base);
    for n in 2.. {
        if !vfs::exists(&path) {
            break;
        }
        path = dir.join(format!("{stem}-{n}.{}", super::format::EXTENSION));
    }
    write_private(&path, &bytes)?;
    let m = Made { time: b.made, path: path.clone(), size: bytes.len() as u64, blobs_left_out: false };
    // Only files this daemon made, and only those still there.
    s.made.retain(|x| vfs::is_file(&x.path));
    s.made.push(m.clone());
    for old in past_keep(&s.made, dir, keep) {
        match vfs::remove_file(&old.path) {
            Ok(()) => s.made.retain(|x| x.path != old.path),
            Err(e) => tracing::warn!("removing the old backup copy {}: {e}", old.path.display()),
        }
    }
    Ok(m)
}

/// Whether a copy last made at `at` (`None`: none yet) is due at `now`: a period after it, or once a change since it
/// settled (`changed`). A copy dated after `now` (the clock was set back since) makes one due, rather than holding
/// the next one back until the clock catches up.
fn is_due(now: u64, at: Option<u64>, period_ms: u64, changed: bool) -> bool {
    match at {
        None => true,
        Some(at) => at > now || now - at >= period_ms || changed,
    }
}

/// The copies made in `dir` past the `keep` made last, oldest first: those to delete. They go in the order they were
/// made (`made` is kept in that order), not by their time, which a clock set back makes wrong.
fn past_keep(made: &[Made], dir: &Path, keep: u32) -> Vec<Made> {
    let keep = keep.max(1) as usize;
    let mut in_dir: Vec<Made> = made.iter().filter(|x| x.path.parent() == Some(dir)).cloned().collect();
    let n = in_dir.len().saturating_sub(keep);
    in_dir.truncate(n);
    in_dir
}

/// Writes the copy for the system's backup: with the small blobs when it fits [`SYSTEM_BACKUP_MAX`], else without.
#[allow(clippy::disallowed_methods, reason = "the app's own files")]
fn system_copy(node: &Node, path: &Path) -> Result<Made> {
    let (mut bytes, mut b) = make(node, true)?;
    let mut left_out = false;
    if bytes.len() as u64 > SYSTEM_BACKUP_MAX {
        (bytes, b) = make(node, false)?;
        left_out = b.blobs_left_out;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    write_private(path, &bytes)?;
    Ok(Made { time: b.made, path: path.to_path_buf(), size: bytes.len() as u64, blobs_left_out: left_out })
}

/// `GET /api/backup`: the automatic copies' settings and what they did.
pub fn status(node: &Node, system: Option<&System>) -> Result<Json> {
    let s = state(node)?;
    let cfg = node.settings();
    let made = |m: &Option<Made>| {
        m.as_ref()
            .filter(|m| m.size > 0)
            .map(|m| json!({ "time": m.time, "path": m.path, "size": m.size, "blobs_left_out": m.blobs_left_out }))
    };
    Ok(json!({
        "auto": cfg.backup_auto,
        "dir": cfg.backup_dir,
        "keep": cfg.backup_keep,
        "last": made(&s.last),
        // Copies on without a folder (a settings file edited by hand; the API refuses it): none can be made.
        "error": s.error.clone().or_else(|| (cfg.backup_auto && cfg.backup_dir.is_none()).then(|| NO_DIR.to_owned())),
        "copies": s.made.iter().filter(|m| vfs::is_file(&m.path)).map(|m| &m.path).collect::<Vec<_>>(),
        "system": system.map(|sys| json!({
            "path": sys.path,
            "last": made(&s.system),
            "error": s.system_error,
            "max": SYSTEM_BACKUP_MAX,
        })),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After a failure, the folder's copy and the system's wait a minute (the test timing's period at most).
    #[test]
    fn a_failed_copy_is_tried_again_a_minute_later() {
        let w = Watch::default();
        let daily = Timing { tick: TICK, debounce_ms: DEBOUNCE_MS, period_ms: PERIOD_MS };
        let failed = 1_000_000;
        assert!(w.retry(failed, None, &daily));
        assert!(!w.retry(failed + 59_999, Some(failed), &daily));
        assert!(w.retry(failed + 60_000, Some(failed), &daily));
        let fast = Timing { tick: Duration::from_millis(500), debounce_ms: 1000, period_ms: 2000 };
        assert!(!w.retry(failed + 1_999, Some(failed), &fast));
        assert!(w.retry(failed + 2_000, Some(failed), &fast));
    }

    /// DATA-37: after the clock is set back, the copies dated in the future were kept and each new copy, sorting
    /// first by its time, was the one deleted. The copies made first go first, whatever their time says.
    #[test]
    fn after_the_clock_is_set_back_the_oldest_copies_go() {
        let dir = Path::new("/backups");
        let made = |time: u64, name: &str| Made { time, path: dir.join(name), size: 1, blobs_left_out: false };
        // Three copies made while the clock was days ahead, then one after it was set right.
        let list = [made(9_000, "a"), made(9_100, "b"), made(9_200, "c"), made(1_000, "d")];
        let gone: Vec<PathBuf> = past_keep(&list, dir, 3).into_iter().map(|m| m.path).collect();
        assert_eq!(gone, [dir.join("a")], "the copy just made was deleted");
    }

    /// DATA-37: a last copy dated in the future (the clock was set back since) does not hold the next one back until
    /// the clock catches up.
    #[test]
    fn a_copy_dated_in_the_future_does_not_hold_the_next_one_back() {
        assert!(is_due(1_000, None, PERIOD_MS, false));
        assert!(!is_due(1_000 + PERIOD_MS - 1, Some(1_000), PERIOD_MS, false));
        assert!(is_due(1_000 + PERIOD_MS, Some(1_000), PERIOD_MS, false));
        assert!(is_due(1_000, Some(1_000 + 3 * PERIOD_MS), PERIOD_MS, false), "a copy three days ahead");
    }
}
