//! Log check results (SPEC §7, PLAN `szn log`, `whois`): a record's logs parsed and scored, bound to the CD values
//! the record claims or, when the user holds the audio, to the values of the real PCM; AccurateRip lookups; and the
//! ranking facts of records ([`szn_store::RecordFacts`]).
//!
//! Records come from peers, so checking their logs has limits (SPEC §7, "Log checks"): each blob is read and scored
//! once however many files name it, a log larger than a small blob is not read, a record's logs are capped in number
//! and in total size, a run of checks has a time budget, and a log the checker failed on (it panicked, or took too
//! long) is not checked again.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use szn_model::refs::SMALL_BLOB_MAX;
use szn_model::{
    AccurateRip, BlobHash, BlobStore, CdDisc, CdTrackPosition, CdValues, EntryId, FileRole, PublicKey, Release,
    ReleaseKind, TocId,
};
use szn_rip::accuraterip::{self, Lookup};
use szn_rip::bind::{self, Binding, Value as BindValue};
use szn_rip::log::{self, RipLog};
use szn_rip::toc::Toc;
use szn_store::{RecordFacts, Store};

/// One log of a record with what checking it gives.
pub struct LogCheck {
    /// The log's path in the release.
    pub path: Option<String>,
    /// The disc it belongs to.
    pub disc: u32,
    /// The parsed log, without its English and session texts (its decoded text only when the run keeps texts).
    pub log: Arc<RipLog>,
    /// Its score.
    pub score: Option<i32>,
    /// The score's deductions, as Logchecker prints them.
    pub deductions: Vec<String>,
    /// Bound to the CD values the record claims for its tracks.
    pub binding: Option<Binding>,
}

/// The TOC of a record's disc.
pub fn toc_of(cd: &CdDisc) -> Toc {
    Toc { entries: cd.toc.clone(), leadout: cd.leadout }
}

/// The CD values a record claims for the tracks of one disc (those with both CRCs), with AccurateRip values when it
/// gives them, at their TOC position.
pub fn claimed_values(release: &Release, disc: u32) -> Vec<(u32, CdValues)> {
    let Some(d) = release.discs.iter().find(|d| d.n == disc) else { return Vec::new() };
    let toc = d.cd.as_ref().map(toc_of);
    d.tracks
        .iter()
        .filter_map(|t| {
            let ar = match (t.ar1, t.ar2, toc.as_ref().and_then(|toc| toc.position(t.n))) {
                (Some(ar1), Some(ar2), Some(position)) => Some(AccurateRip { position, ar1, ar2 }),
                _ => None,
            };
            Some((t.n, CdValues { crc32: t.crc32?, crc32_skip_zero: t.crc32_skip_zero?, ar }))
        })
        .collect()
}

/// The disc a release file belongs to: its `disc`, or 1 on a release of one disc.
fn file_disc(release: &Release, disc: Option<u32>) -> Option<u32> {
    disc.or_else(|| (release.discs.len() == 1).then(|| release.discs[0].n))
}

/// Binds every session of a log to a disc's values, latest session first for a track (as the importer does).
pub fn bind_log(l: &RipLog, values: &[(u32, CdValues)]) -> Binding {
    let mut covered = std::collections::HashSet::new();
    let mut out = Binding::default();
    for s in l.sessions.iter().rev().filter(|s| s.ripper.is_some()) {
        let b = bind::bind(s, values, None);
        let here: Vec<Option<u32>> = b.checks.iter().map(|c| c.track).collect();
        out.checks.extend(b.checks.into_iter().filter(|c| !covered.contains(&c.track)));
        out.missing.extend(b.missing.into_iter().filter(|n| !covered.contains(&Some(*n))));
        covered.extend(here);
    }
    out
}

/// The `log` files of one record checked at most (SPEC §7, Log checks); the record's later logs are reported as not checked.
pub const MAX_RECORD_LOGS: usize = 1_000;

/// The total size of the distinct logs of one record that are read and checked at most (SPEC §7).
pub const MAX_RECORD_LOG_BYTES: u64 = 32 << 20;

/// The time one run of checks may take: one record's logs for the ranking facts, one request for `whois` and `log`.
/// It is checked between logs; the logs left are reported as not checked.
pub const LOG_RUN_TIME: Duration = Duration::from_secs(20);

/// A log whose check takes longer than this counts as failed.
pub const SLOW_LOG: Duration = Duration::from_secs(10);

/// How many failed logs are remembered (for the daemon's life).
const FAILED_MAX: usize = 100_000;

/// Logs the checker failed on: never checked again while the daemon runs.
static FAILED: LazyLock<Mutex<HashSet<BlobHash>>> = LazyLock::new(Mutex::default);

/// The message of a log the checker failed on.
const FAILED_MSG: &str = "not checked: the log checker failed on this log before (it stopped or took too long)";

fn failed(blob: &BlobHash) -> bool {
    FAILED.lock().unwrap_or_else(|e| e.into_inner()).contains(blob)
}

fn remember_failed(blob: BlobHash) {
    let mut f = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if f.len() < FAILED_MAX {
        f.insert(blob);
    }
}

/// What checking one log blob gives; shared by every file and track naming it.
struct Checked {
    log: Arc<RipLog>,
    score: Option<i32>,
    deductions: Vec<String>,
}

/// A run of log checks: its time and read budgets, and the logs it has checked (by blob), so that a blob named by many
/// files, tracks or records is read and scored once.
pub struct LogRun {
    deadline: Instant,
    with_text: bool,
    done: HashMap<BlobHash, Result<Arc<Checked>, String>>,
    /// The bytes of the logs read in this run.
    read: u64,
}

impl LogRun {
    /// A run that may take [`LOG_RUN_TIME`]; `with_text` keeps each log's decoded text (for [`log_json`]).
    pub fn new(with_text: bool) -> Self {
        Self::until(Instant::now() + LOG_RUN_TIME, with_text)
    }

    /// A run that ends at `deadline`.
    pub fn until(deadline: Instant, with_text: bool) -> Self {
        Self { deadline, with_text, done: HashMap::new(), read: 0 }
    }

    /// The logs of a record (of one disc when `disc` is given), parsed, scored and bound to the record's claims,
    /// each with the reason it was not checked, if it was not. Which logs the record's own limits leave out does
    /// not depend on `disc`.
    pub fn logs(
        &mut self,
        blobs: &dyn BlobStore,
        release: &Release,
        disc: Option<u32>,
    ) -> Vec<(LogCheck, Option<String>)> {
        let mut out = Vec::new();
        // The record's distinct blobs: whether its limits let each be checked, and the bytes they count.
        let mut admitted: HashMap<BlobHash, Result<u64, String>> = HashMap::new();
        let mut bytes = 0u64;
        let mut full = false;
        for (k, f) in release.files.iter().filter(|f| f.role == FileRole::Log).enumerate() {
            let Some(d) = file_disc(release, f.disc) else { continue };
            let wanted = disc.is_none_or(|x| x == d);
            if k >= MAX_RECORD_LOGS {
                if wanted {
                    let why = format!("not checked: the record has more than {MAX_RECORD_LOGS} logs");
                    out.push((empty(f.path.clone(), d), Some(why)));
                }
                continue;
            }
            // Counted over every disc, so that a disc's logs check the same alone.
            let admit = admitted.entry(f.blob).or_insert_with(|| admit(blobs, &f.blob, &mut bytes, &mut full)).clone();
            if !wanted {
                continue;
            }
            match admit.and_then(|size| self.check(blobs, &f.blob, size)) {
                Ok(c) => {
                    let values = claimed_values(release, d);
                    let binding = (!values.is_empty()).then(|| bind_log(&c.log, &values));
                    let check = LogCheck {
                        path: f.path.clone(),
                        disc: d,
                        log: c.log.clone(),
                        score: c.score,
                        deductions: c.deductions.clone(),
                        binding,
                    };
                    out.push((check, None));
                }
                Err(why) => out.push((empty(f.path.clone(), d), Some(why))),
            }
        }
        out
    }

    /// Reads, parses and scores one blob of `size` bytes, once per run, within the run's budgets.
    fn check(&mut self, blobs: &dyn BlobStore, blob: &BlobHash, size: u64) -> Result<Arc<Checked>, String> {
        if let Some(r) = self.done.get(blob) {
            return r.clone();
        }
        if Instant::now() >= self.deadline {
            return Err(format!(
                "not checked: checking logs took more than {} s; try again later",
                LOG_RUN_TIME.as_secs()
            ));
        }
        if self.read + size > MAX_RECORD_LOG_BYTES {
            return Err(format!(
                "not checked: {} MiB of logs were read for this already; ask for this record alone",
                MAX_RECORD_LOG_BYTES >> 20
            ));
        }
        self.read += size;
        let r = check_now(blobs, blob, self.with_text);
        self.done.insert(*blob, r.clone());
        r
    }
}

/// Whether a record's limits let a blob be checked, given the bytes its logs so far count: held, not larger than a
/// small blob (whatever size the record claims), within the record's total, not failed before. Its held size if so.
fn admit(blobs: &dyn BlobStore, blob: &BlobHash, bytes: &mut u64, full: &mut bool) -> Result<u64, String> {
    let size = match blobs.size(blob) {
        Ok(Some(n)) => n,
        Ok(None) => return Err("the log's blob is not held".into()),
        Err(e) => return Err(format!("reading the log: {e}")),
    };
    if size > SMALL_BLOB_MAX {
        return Err(too_big(size));
    }
    if *full || *bytes + size > MAX_RECORD_LOG_BYTES {
        *full = true;
        return Err(format!(
            "not checked: the record's logs are larger than {} MiB together",
            MAX_RECORD_LOG_BYTES >> 20
        ));
    }
    *bytes += size;
    if failed(blob) {
        return Err(FAILED_MSG.into());
    }
    Ok(size)
}

fn too_big(size: u64) -> String {
    format!("not checked: the log is larger than {} MiB ({size} bytes)", SMALL_BLOB_MAX >> 20)
}

/// Reads, parses and scores one blob; a log the checker fails on is remembered.
fn check_now(blobs: &dyn BlobStore, blob: &BlobHash, with_text: bool) -> Result<Arc<Checked>, String> {
    let bytes = match blobs.get(blob) {
        Ok(Some(b)) if b.len() as u64 <= SMALL_BLOB_MAX => b,
        Ok(Some(b)) => return Err(too_big(b.len() as u64)),
        Ok(None) => return Err("the log's blob is not held".into()),
        Err(e) => return Err(format!("reading the log: {e}")),
    };
    let at = Instant::now();
    // A panic in the checker (a log it cannot handle) fails that log only.
    let r = std::panic::catch_unwind(move || {
        let mut l = log::parse(&bytes);
        drop(bytes);
        let s = log::score::score(&l);
        // Keep what binding and the JSON need, not the texts.
        l.english = String::new();
        for s in &mut l.sessions {
            s.text = String::new();
            for t in &mut s.tracks {
                t.filename = None;
                t.errors = Vec::new();
            }
        }
        if !with_text {
            l.decoded.text = String::new();
        }
        Checked { log: Arc::new(l), score: s.score, deductions: s.details() }
    });
    let took = at.elapsed();
    match r {
        Ok(c) if took <= SLOW_LOG => Ok(Arc::new(c)),
        Ok(_) => {
            tracing::warn!("log {} took {:.1} s to check: not checked again", blob.to_hex(), took.as_secs_f64());
            remember_failed(*blob);
            Err(FAILED_MSG.into())
        }
        Err(_) => {
            tracing::warn!("the log checker failed on log {}: not checked again", blob.to_hex());
            remember_failed(*blob);
            Err(FAILED_MSG.into())
        }
    }
}

/// The logs of a record (of one disc when `disc` is given), parsed, scored and bound to the record's claims, in a
/// run of their own ([`LogRun`], texts kept).
pub fn record_logs(blobs: &dyn BlobStore, release: &Release, disc: Option<u32>) -> Vec<(LogCheck, Option<String>)> {
    LogRun::new(true).logs(blobs, release, disc)
}

/// Whether a record names any log.
pub fn has_logs(release: &Release) -> bool {
    release.files.iter().any(|f| f.role == FileRole::Log)
}

fn empty(path: Option<String>, disc: u32) -> LogCheck {
    LogCheck { path, disc, log: Arc::new(log::parse(b"")), score: None, deductions: Vec::new(), binding: None }
}

/// The name of a bound value, as logs print it.
pub fn value_name(v: BindValue) -> &'static str {
    match v {
        BindValue::EacCopyCrc => "Copy CRC",
        BindValue::XldCrc => "CRC32 hash",
        BindValue::XldCrcSkipZero => "CRC32 hash (skip zero)",
        BindValue::Ar1 => "AccurateRip v1 CRC",
        BindValue::Ar2 => "AccurateRip v2 CRC",
        BindValue::Ar => "AccurateRip CRC",
    }
}

/// A binding as JSON: `ok`, every check, and the logged tracks missing from the release.
pub fn binding_json(b: &Binding) -> Value {
    json!({
        "ok": b.ok(),
        "checks": b.checks.iter().map(|c| json!({
            "track": c.track,
            "value": value_name(c.value),
            "log": format!("{:08X}", c.log),
            "audio": format!("{:08X}", c.audio),
            "ok": c.ok,
        })).collect::<Vec<_>>(),
        "missing": b.missing,
    })
}

/// A checked log as JSON; `with_text` adds the log's text (decoded, English).
pub fn log_json(c: &LogCheck, problem: Option<&str>, with_text: bool) -> Value {
    let mut v = json!({
        "path": c.path,
        "disc": c.disc,
        "ripper": c.log.ripper.map(|r| format!("{r:?}")),
        "version": c.log.version,
        "language": c.log.language,
        "score": c.score,
        "deductions": c.deductions,
        "checksum": c.log.has_checksum(),
        "binding": c.binding.as_ref().map(binding_json),
        "problem": problem,
    });
    if with_text {
        v["text"] = json!(c.log.decoded.text);
    }
    v
}

/// The ranking facts of a record: the lowest score of its logs when every log binds to the record's claimed
/// values, and [`accurate_rip`] (not known yet is stored as such, and asked again by [`recheck_ar`]).
pub fn record_facts(blobs: &dyn BlobStore, release: &Release, ar: Option<&ArCache>) -> RecordFacts {
    let logs = LogRun::new(false).logs(blobs, release, None);
    let bound = !logs.is_empty()
        && logs.iter().all(|(c, p)| p.is_none() && c.binding.as_ref().is_some_and(|b| b.ok() && !b.checks.is_empty()));
    let log_score = if bound { logs.iter().filter_map(|(c, _)| c.score).min().map(|s| s.max(0) as u32) } else { None };
    let accurate = accurate_rip(release, ar);
    RecordFacts { accurate_rip: accurate == Some(true), ar_unknown: accurate.is_none(), log_score }
}

/// Whether AccurateRip matches every track of every disc of a CD record; `None` when not known yet: a lookup failed
/// or was not made (none is for a while after one failed), or `ar` is `None` (lookups off) while one could be made.
/// A disc known not to match decides, whatever the other discs give; a track without AccurateRip values does not
/// match.
pub fn accurate_rip(release: &Release, ar: Option<&ArCache>) -> Option<bool> {
    if release.kind != ReleaseKind::Cd || release.discs.iter().any(|d| d.cd.is_none()) {
        return Some(false);
    }
    let ar = ar?;
    let mut known = true;
    for d in &release.discs {
        match ar.disc(release, d.n) {
            // `disc` gives only the tracks with values.
            Some(r) if r.len() != d.tracks.iter().filter(|t| t.n >= 1).count() || !r.iter().all(|t| t.accurate) => {
                return Some(false);
            }
            Some(_) => {}
            None => known = false,
        }
    }
    known.then_some(true)
}

/// Asks AccurateRip again for the records of these authors whose result was not known yet
/// ([`RecordFacts::ar_unknown`]) and stores the results now known, reading no log again; nothing is asked while
/// lookups fail ([`ArCache::failing`]). `load` gives a record's release. Returns how many were set.
pub fn recheck_ar(
    store: &Store,
    ar: &ArCache,
    authors: &[PublicKey],
    load: impl Fn(&EntryId) -> anyhow::Result<Option<Release>>,
) -> anyhow::Result<usize> {
    let mut n = 0;
    for id in store.records_ar_unknown(authors, 100_000)? {
        if ar.failing() {
            break;
        }
        let Some(r) = load(&id)? else { continue };
        if let Some(accurate) = accurate_rip(&r, Some(ar)) {
            store.set_record_ar(&id, accurate)?;
            n += 1;
        }
    }
    Ok(n)
}

/// The record whose logs the facts worker is checking (`facts.pending` in the data dir, SPEC §7): written before a
/// record with logs is checked and removed once its facts are stored. A record the daemon died on twice (killed for
/// its memory, say) gets empty facts at the next start instead of a third try.
pub struct Pending {
    path: std::path::PathBuf,
    last: Option<(EntryId, u32)>,
}

/// How many times a record may be started on and not finished before it fails for good.
const PENDING_TRIES: u32 = 2;

#[allow(clippy::disallowed_methods, reason = "the data folder")]
impl Pending {
    /// Reads the marker at `path` (none, or unreadable, is no record).
    pub fn open(path: &Path) -> Self {
        let last = std::fs::read_to_string(path).ok().and_then(|t| {
            let (id, n) = t.trim().split_once(' ')?;
            let mut b = [0u8; 32];
            hex::decode_to_slice(id, &mut b).ok()?;
            Some((EntryId(b), n.parse().ok()?))
        });
        Self { path: path.to_owned(), last }
    }

    /// The record the daemon was checking when it stopped, if any: the facts worker takes it first.
    pub fn record(&self) -> Option<EntryId> {
        self.last.map(|(id, _)| id)
    }

    /// Marks the start of a check of `id`'s logs; `false` when it was started [`PENDING_TRIES`] times already and
    /// never finished (it is not checked again).
    pub fn start(&mut self, id: &EntryId) -> bool {
        let n = self.last.filter(|(x, _)| x == id).map_or(0, |(_, n)| n);
        if n >= PENDING_TRIES {
            return false;
        }
        self.last = Some((*id, n + 1));
        if let Err(e) = std::fs::write(&self.path, format!("{} {}\n", id.to_hex(), n + 1)) {
            tracing::warn!("writing {}: {e}", self.path.display());
        }
        true
    }

    /// Clears the marker once the record's facts are stored.
    pub fn done(&mut self) {
        if self.last.take().is_some()
            && let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("removing {}: {e}", self.path.display());
        }
    }
}

/// AccurateRip results of one track of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArTrack {
    /// Track number.
    pub n: u32,
    /// Confidence of the database records matching the claimed v1 CRC.
    pub v1: u32,
    /// Confidence of those matching v2.
    pub v2: u32,
    /// Total confidence of the records holding the track.
    pub total: u32,
    /// Whether one matches.
    pub accurate: bool,
}

/// How long a failed AccurateRip lookup is remembered (the network down, accuraterip.com unreachable or slow): no
/// lookup is made meanwhile, so that a network dropping the requests costs one timeout, not one per TOC.
const AR_RETRY: Duration = Duration::from_secs(600);

/// AccurateRip lookups, one per TOC, kept for the daemon's life (the database is asked at most once a second); a
/// failed one is not kept, and none is made for [`AR_RETRY`] after it.
pub struct ArCache {
    seen: Mutex<HashMap<TocId, Lookup>>,
    /// When the last lookup failed.
    failed: Mutex<Option<Instant>>,
    lookup: fn(&Toc) -> Result<Lookup, accuraterip::ArError>,
    retry: Duration,
}

impl Default for ArCache {
    fn default() -> Self {
        Self::with_lookup(accuraterip::lookup, AR_RETRY)
    }
}

impl ArCache {
    /// A cache asking `lookup`, which makes no lookup for `retry` after one failed.
    fn with_lookup(lookup: fn(&Toc) -> Result<Lookup, accuraterip::ArError>, retry: Duration) -> Self {
        Self { seen: Mutex::default(), failed: Mutex::default(), lookup, retry }
    }

    /// The database's answer for a TOC: kept, or asked now unless a lookup failed less than `retry` ago.
    fn lookup(&self, toc: &Toc) -> Option<Lookup> {
        let id = toc.toc_id();
        if let Some(l) = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            return Some(l.clone());
        }
        if self.failing() {
            return None;
        }
        match (self.lookup)(toc) {
            Ok(l) => {
                self.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(id, l.clone());
                Some(l)
            }
            Err(e) => {
                tracing::info!("AccurateRip lookup: {e} (none for {} s)", self.retry.as_secs());
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                None
            }
        }
    }

    /// Whether a lookup failed a short while ago ([`AR_RETRY`]): none is made meanwhile.
    pub fn failing(&self) -> bool {
        self.failed.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < self.retry)
    }

    /// The AccurateRip result of every track of a record's disc with claimed AR values; `None` when the disc has no
    /// TOC or the lookup failed.
    pub fn disc(&self, release: &Release, disc: u32) -> Option<Vec<ArTrack>> {
        let d = release.discs.iter().find(|d| d.n == disc)?;
        let toc = toc_of(d.cd.as_ref()?);
        let lookup = self.lookup(&toc)?;
        let tracks: Vec<(u32, u32, u32)> =
            d.tracks.iter().filter(|t| t.n >= 1).filter_map(|t| Some((t.n, t.ar1?, t.ar2?))).collect();
        let records = match lookup {
            Lookup::Found(r) => r,
            Lookup::NotFound => Vec::new(),
        };
        Some(
            accuraterip::check(&records, &tracks)
                .into_iter()
                .map(|r| ArTrack { n: r.n, v1: r.v1, v2: r.v2, total: r.total, accurate: r.accurate() })
                .collect(),
        )
    }
}

/// The AR position of track `n` of a record's disc.
pub fn position(release: &Release, disc: u32, n: u32) -> Option<CdTrackPosition> {
    let d = release.discs.iter().find(|d| d.n == disc)?;
    toc_of(d.cd.as_ref()?).position(n)
}

/// Whether `id` is the record's own ID (for messages).
pub fn short(id: &EntryId) -> String {
    id.to_hex()[..12].to_owned()
}

/// Whether every log of a record is held, so that [`record_facts`] can be final.
pub fn facts_ready(blobs: &dyn BlobStore, release: &Release) -> bool {
    release.files.iter().filter(|f| f.role == FileRole::Log).all(|f| matches!(blobs.size(&f.blob), Ok(Some(_))))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
    use szn_model::{EntryBody, EntryStore, InsertOutcome, PcmId, Result};

    use super::*;

    /// Blobs in memory, counting reads.
    #[derive(Default)]
    struct Blobs {
        held: HashMap<BlobHash, Vec<u8>>,
        gets: AtomicUsize,
    }

    impl Blobs {
        fn add(&mut self, b: Vec<u8>) -> (BlobHash, u64) {
            let h = BlobHash(*blake3::hash(&b).as_bytes());
            let n = b.len() as u64;
            self.held.insert(h, b);
            (h, n)
        }
        fn gets(&self) -> usize {
            self.gets.load(Ordering::Relaxed)
        }
    }

    impl BlobStore for Blobs {
        fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
            Ok(self.held.get(hash).map(|b| b.len() as u64))
        }
        fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
            self.gets.fetch_add(1, Ordering::Relaxed);
            Ok(self.held.get(hash).cloned())
        }
        fn read(&self, _: &BlobHash, _: u64, _: u32) -> Result<Option<Vec<u8>>> {
            unreachable!("logs are read whole")
        }
        fn put(&self, _: &[u8]) -> Result<BlobHash> {
            unreachable!("nothing is stored")
        }
    }

    /// An English EAC log of `size` bytes, its last line made unique by `tag`.
    fn log_text(size: usize, tag: usize) -> Vec<u8> {
        let head =
            "Exact Audio Copy V1.0 beta 3 from 29. August 2011\n\nEAC extraction logfile from 1. January 2020\n\n";
        filled(head, "Used drive  : x y z\n", size, tag)
    }

    /// `size` bytes of text that is no log (quick to check even in a debug build), made unique by `tag`.
    fn plain(size: usize, tag: usize) -> Vec<u8> {
        filled("", "0123456789 abcdefghijklmnopqrstuvwxyz\n", size, tag)
    }

    fn filled(head: &str, line: &str, size: usize, tag: usize) -> Vec<u8> {
        let mut t = String::from(head);
        let end = format!("End {tag}\n");
        while t.len() + line.len() + end.len() <= size {
            t.push_str(line);
        }
        while t.len() + end.len() < size {
            t.push('\n');
        }
        t.push_str(&end);
        t.into_bytes()
    }

    fn release(files: &[(FileRole, BlobHash, u64)]) -> Release {
        test_release("logs", &[PcmId([7; 32])], Some(&[0]), files)
    }

    fn problems(logs: &[(LogCheck, Option<String>)]) -> Vec<&str> {
        logs.iter().filter_map(|(_, p)| p.as_deref()).collect()
    }

    /// Security review H9: one record whose `log` files all name one blob made the node read, parse and keep that
    /// blob once per file (gigabytes for one record); the blob is now read once, at most [`MAX_RECORD_LOGS`] files
    /// are checked, and a record's distinct logs are read up to [`MAX_RECORD_LOG_BYTES`] in all.
    #[test]
    fn a_record_reads_each_log_once_within_its_limits() {
        let mut blobs = Blobs::default();
        let (h, n) = blobs.add(log_text(64 << 10, 0));
        let files: Vec<_> = (0..MAX_RECORD_LOGS + 500).map(|_| (FileRole::Log, h, n)).collect();
        let r = release(&files);
        let logs = LogRun::new(false).logs(&blobs, &r, None);
        assert_eq!(logs.len(), MAX_RECORD_LOGS + 500);
        assert_eq!(blobs.gets(), 1, "one blob, read once");
        assert!(logs[..MAX_RECORD_LOGS].iter().all(|(c, p)| p.is_none() && c.score.is_some()));
        assert_eq!(problems(&logs).len(), 500);
        assert!(problems(&logs).iter().all(|p| p.contains("more than 1000 logs")), "{:?}", problems(&logs)[0]);
        // The texts are not kept on this path.
        assert!(logs[0].0.log.decoded.text.is_empty() && logs[0].0.log.english.is_empty());

        // Distinct logs of 1 MiB: those past the record's total are not read.
        let mut blobs = Blobs::default();
        let big = (SMALL_BLOB_MAX - 64) as usize;
        let files: Vec<_> = (0..40).map(|i| blobs.add(plain(big, i))).map(|(h, n)| (FileRole::Log, h, n)).collect();
        let r = release(&files);
        let logs = LogRun::new(false).logs(&blobs, &r, None);
        let fit = (MAX_RECORD_LOG_BYTES / (big as u64)) as usize;
        assert_eq!(blobs.gets(), fit);
        assert!(logs[..fit].iter().all(|(_, p)| p.is_none()));
        assert!(logs[fit..].iter().all(|(_, p)| p.as_deref().is_some_and(|p| p.contains("larger than 32 MiB"))));
        // A disc's logs are left out the same way when checked alone (here every log is the one disc's).
        assert_eq!(problems(&LogRun::new(false).logs(&blobs, &r, Some(1))).len(), 40 - fit);
        // The facts of such a record are computed (and stored by the worker), with no log score.
        assert_eq!(record_facts(&blobs, &r, None).log_score, None);
    }

    /// Security review M8: a record's `log` could name any held blob (a disc image the user shares, say) and the
    /// node read it whole; a log whose held size is above the small-blob limit is now not read, whatever size the
    /// record claims.
    #[test]
    fn a_log_larger_than_a_small_blob_is_not_read() {
        let mut blobs = Blobs::default();
        let (h, _) = blobs.add(vec![b'a'; SMALL_BLOB_MAX as usize + 1]);
        let r = release(&[(FileRole::Log, h, 10)]);
        let logs = LogRun::new(true).logs(&blobs, &r, None);
        assert_eq!(blobs.gets(), 0);
        assert_eq!(
            problems(&logs),
            [format!("not checked: the log is larger than 1 MiB ({} bytes)", SMALL_BLOB_MAX + 1)]
        );
        let (h, n) = blobs.add(plain(SMALL_BLOB_MAX as usize, 1));
        assert_eq!(n, SMALL_BLOB_MAX);
        let logs = LogRun::new(true).logs(&blobs, &release(&[(FileRole::Log, h, n)]), None);
        assert_eq!(problems(&logs), Vec::<&str>::new(), "a log of exactly 1 MiB is checked");
        assert!(!logs[0].0.log.decoded.text.is_empty(), "the text is kept for `szn log`");
    }

    /// Security review M7: a run of log checks has a time budget, and a log the checker failed on is not checked
    /// again (the scorer itself is linear: `szn-rip/tests/log_cost.rs`).
    #[test]
    fn log_checks_stop_at_their_budget_and_skip_failed_logs() {
        let mut blobs = Blobs::default();
        let (h, n) = blobs.add(log_text(4 << 10, 2));
        let r = release(&[(FileRole::Log, h, n)]);
        let logs = LogRun::until(Instant::now(), false).logs(&blobs, &r, None);
        assert_eq!(blobs.gets(), 0);
        assert!(problems(&logs)[0].starts_with("not checked: checking logs took more than 20 s"));

        let (h2, n2) = blobs.add(log_text(4 << 10, 3));
        remember_failed(h2);
        let logs = LogRun::new(false).logs(&blobs, &release(&[(FileRole::Log, h, n), (FileRole::Log, h2, n2)]), None);
        assert_eq!(blobs.gets(), 1, "only the log that did not fail is read");
        assert_eq!(problems(&logs), [FAILED_MSG]);
    }

    // DATA-9.
    /// A failed AccurateRip lookup (the network down, the site unreachable) was kept for the daemon's life, as if
    /// the disc were not in the database. It is now forgotten after a while, during which no lookup is made at all
    /// (a network dropping the requests costs one timeout, not one per TOC); answers of the database are kept.
    #[test]
    fn a_failed_accuraterip_lookup_is_tried_again() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static UP: AtomicBool = AtomicBool::new(false);
        fn lookup(_: &Toc) -> std::result::Result<Lookup, accuraterip::ArError> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            match UP.load(Ordering::SeqCst) {
                true => Ok(Lookup::NotFound),
                false => Err(accuraterip::ArError::Http("connection refused".into())),
            }
        }
        let calls = || CALLS.load(Ordering::SeqCst);
        let one = test_release("one", &[PcmId([7; 32])], Some(&[0]), &[]);
        let two = test_release("two", &[PcmId([8; 32]), PcmId([9; 32])], Some(&[0, 500]), &[]);

        let ar = ArCache::with_lookup(lookup, Duration::ZERO);
        assert_eq!(ar.disc(&one, 1), None, "the lookup failed");
        UP.store(true, Ordering::SeqCst);
        assert_eq!(ar.disc(&one, 1), Some(Vec::new()), "asked again once the failure is old enough");
        assert_eq!(calls(), 2);
        UP.store(false, Ordering::SeqCst);
        assert_eq!(ar.disc(&one, 1), Some(Vec::new()), "the database's answer is kept");
        assert_eq!(calls(), 2);

        let ar = ArCache::with_lookup(lookup, AR_RETRY);
        assert_eq!(ar.disc(&one, 1), None);
        assert_eq!(ar.disc(&two, 1), None);
        assert_eq!(calls(), 3, "no lookup, of any TOC, for a while after one failed");
    }

    // DATA-9.
    /// A record whose AccurateRip lookup failed was stored as not accurate for good. It is now stored as not known
    /// yet, and the background check asks again once lookups work, with no lookup while they fail.
    #[test]
    fn a_record_whose_lookup_failed_is_checked_again() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static UP: AtomicBool = AtomicBool::new(false);
        const CRC: u32 = 0x1234_5678;
        fn lookup(_: &Toc) -> std::result::Result<Lookup, accuraterip::ArError> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            let entry = accuraterip::ArEntry { confidence: 5, crc: CRC, frame450: 0 };
            match UP.load(Ordering::SeqCst) {
                true => Ok(Lookup::Found(vec![accuraterip::ArRecord { id1: 0, id2: 0, cddb: 0, tracks: vec![entry] }])),
                false => Err(accuraterip::ArError::Http("connection refused".into())),
            }
        }
        let calls = || CALLS.load(Ordering::SeqCst);
        let mut r = test_release("ar", &[PcmId([7; 32])], Some(&[0]), &[]);
        (r.discs[0].tracks[0].ar1, r.discs[0].tracks[0].ar2) = (Some(CRC), Some(CRC ^ 1));
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("s.sqlite")).unwrap();
        let me = TestIdentity::new(10);
        assert_eq!(store.insert(&me.device_entry(T0)).unwrap(), InsertOutcome::Stored);
        store.set_identity(&me.key()).unwrap();
        let signed = me.sign(T0 + 1, EntryBody::Release(Box::new(r.clone())));
        assert_eq!(store.insert(&signed).unwrap(), InsertOutcome::Stored);
        let id = id_of(&signed);
        let load = |x: &EntryId| -> anyhow::Result<Option<Release>> { Ok((*x == id).then(|| r.clone())) };
        let authors = [me.key()];

        let ar = ArCache::with_lookup(lookup, AR_RETRY);
        let facts = record_facts(&Blobs::default(), &r, Some(&ar));
        assert_eq!((facts.accurate_rip, facts.ar_unknown), (false, true), "the lookup failed");
        store.set_record_facts(&id, facts).unwrap();
        UP.store(true, Ordering::SeqCst);
        assert_eq!(recheck_ar(&store, &ar, &authors, load).unwrap(), 0, "not asked while lookups fail");
        assert_eq!(calls(), 1);
        *ar.failed.lock().unwrap() = None; // A while later.
        assert_eq!(recheck_ar(&store, &ar, &authors, load).unwrap(), 1);
        assert_eq!(calls(), 2);
        let stored = store.facts_of(&id, &szn_model::version_id(&r)).unwrap().unwrap();
        assert_eq!((stored.accurate_rip, stored.ar_unknown), (true, false));
        assert_eq!(recheck_ar(&store, &ar, &authors, load).unwrap(), 0, "nothing left to ask");
        assert_eq!(calls(), 2);

        // Lookups off: not known yet either (asked once they are on). No CD, or no TOC: known not to match.
        assert_eq!(accurate_rip(&r, None), None);
        assert_eq!(accurate_rip(&test_release("d", &[PcmId([8; 32])], None, &[]), Some(&ar)), Some(false));
        r.discs[0].cd = None;
        assert_eq!(accurate_rip(&r, None), Some(false));
    }

    // DATA-49.
    /// A CD record with no AccurateRip values, or values on some tracks only, counted as a match on every track
    /// whenever a lookup worked, even for a disc not in the database.
    #[test]
    fn a_track_without_accuraterip_values_does_not_match() {
        fn found(_: &Toc) -> std::result::Result<Lookup, accuraterip::ArError> {
            let entry = accuraterip::ArEntry { confidence: 5, crc: 1, frame450: 0 };
            Ok(Lookup::Found(vec![accuraterip::ArRecord { id1: 0, id2: 0, cddb: 0, tracks: vec![entry; 2] }]))
        }
        fn not_found(_: &Toc) -> std::result::Result<Lookup, accuraterip::ArError> {
            Ok(Lookup::NotFound)
        }
        let mut r = test_release("two", &[PcmId([7; 32]), PcmId([8; 32])], Some(&[0, 500]), &[]);
        let not_in_db = ArCache::with_lookup(not_found, AR_RETRY);
        assert_eq!(accurate_rip(&r, Some(&not_in_db)), Some(false), "not in the database, no values");
        let ar = ArCache::with_lookup(found, AR_RETRY);
        assert_eq!(accurate_rip(&r, Some(&ar)), Some(false), "no values");
        (r.discs[0].tracks[0].ar1, r.discs[0].tracks[0].ar2) = (Some(1), Some(1));
        assert_eq!(accurate_rip(&r, Some(&ar)), Some(false), "values on track 1 only");
        (r.discs[0].tracks[1].ar1, r.discs[0].tracks[1].ar2) = (Some(1), Some(1));
        assert_eq!(accurate_rip(&r, Some(&ar)), Some(true));
    }

    /// Security review H9: a record during which the daemon died (twice) is not checked a third time.
    #[test]
    fn a_record_the_daemon_died_on_twice_is_not_tried_again() {
        let dir = std::env::temp_dir().join(format!("szn-facts-pending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("facts.pending");
        let (a, b) = (EntryId([1; 32]), EntryId([2; 32]));
        let mut p = Pending::open(&path);
        assert_eq!(p.record(), None);
        assert!(p.start(&a));
        p.done();
        assert!(!path.exists());
        // Started, then the daemon dies: twice.
        for _ in 0..2 {
            let mut p = Pending::open(&path);
            assert!(p.start(&a));
        }
        let mut p = Pending::open(&path);
        assert_eq!(p.record(), Some(a));
        assert!(!p.start(&a), "a third start is refused");
        assert!(p.start(&b), "another record is checked");
        p.done();
        assert!(!path.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
