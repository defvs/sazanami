//! Log check results (SPEC §7, PLAN `szn log`, `whois`): a record's logs parsed and scored, bound to the CD values
//! the record claims or, when the user holds the audio, to the values of the real PCM; AccurateRip lookups; and the
//! ranking facts of records ([`szn_store::RecordFacts`]).

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};
use szn_model::{
    AccurateRip, BlobStore, CdDisc, CdTrackPosition, CdValues, EntryId, FileRole, Release, ReleaseKind, TocId,
};
use szn_rip::accuraterip::{self, Lookup};
use szn_rip::bind::{self, Binding, Value as BindValue};
use szn_rip::log::{self, RipLog};
use szn_rip::toc::Toc;
use szn_store::RecordFacts;

/// One log of a record with what checking it gives.
pub struct LogCheck {
    /// The log's path in the release.
    pub path: Option<String>,
    /// The disc it belongs to.
    pub disc: u32,
    /// The parsed log.
    pub log: RipLog,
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

/// The logs of a record (of one disc when `disc` is given), parsed, scored and bound to the record's claims.
pub fn record_logs(blobs: &dyn BlobStore, release: &Release, disc: Option<u32>) -> Vec<(LogCheck, Option<String>)> {
    let mut out = Vec::new();
    for f in release.files.iter().filter(|f| f.role == FileRole::Log) {
        let Some(d) = file_disc(release, f.disc) else { continue };
        if disc.is_some_and(|x| x != d) {
            continue;
        }
        let bytes = match blobs.get(&f.blob) {
            Ok(Some(b)) => b,
            Ok(None) => {
                out.push((empty(f.path.clone(), d), Some("the log's blob is not held".into())));
                continue;
            }
            Err(e) => {
                out.push((empty(f.path.clone(), d), Some(format!("reading the log: {e}"))));
                continue;
            }
        };
        let l = log::parse(&bytes);
        let s = log::score::score(&l);
        let values = claimed_values(release, d);
        let binding = (!values.is_empty()).then(|| bind_log(&l, &values));
        out.push((
            LogCheck { path: f.path.clone(), disc: d, score: s.score, deductions: s.details(), binding, log: l },
            None,
        ));
    }
    out
}

fn empty(path: Option<String>, disc: u32) -> LogCheck {
    LogCheck { path, disc, log: log::parse(b""), score: None, deductions: Vec::new(), binding: None }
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
/// values, and AccurateRip when `ar` says every track of every disc matches.
pub fn record_facts(blobs: &dyn BlobStore, release: &Release, ar: Option<&ArCache>) -> RecordFacts {
    let logs = record_logs(blobs, release, None);
    let bound = !logs.is_empty()
        && logs.iter().all(|(c, p)| p.is_none() && c.binding.as_ref().is_some_and(|b| b.ok() && !b.checks.is_empty()));
    let log_score = if bound { logs.iter().filter_map(|(c, _)| c.score).min().map(|s| s.max(0) as u32) } else { None };
    let accurate_rip = release.kind == ReleaseKind::Cd
        && ar.is_some_and(|ar| {
            release.discs.iter().all(|d| ar.disc(release, d.n).is_some_and(|r| r.iter().all(|t| t.accurate)))
        });
    RecordFacts { accurate_rip, log_score }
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

/// AccurateRip lookups, one per TOC, kept for the daemon's life (the database is asked at most once a second).
#[derive(Default)]
pub struct ArCache {
    seen: Mutex<HashMap<TocId, Option<Lookup>>>,
}

impl ArCache {
    /// The AccurateRip result of every track of a record's disc with claimed AR values; `None` when the disc has no
    /// TOC or the lookup failed.
    pub fn disc(&self, release: &Release, disc: u32) -> Option<Vec<ArTrack>> {
        let d = release.discs.iter().find(|d| d.n == disc)?;
        let toc = toc_of(d.cd.as_ref()?);
        let id = toc.toc_id();
        let lookup = {
            let cached = self.seen.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned();
            match cached {
                Some(l) => l,
                None => {
                    let l = accuraterip::lookup(&toc).ok();
                    self.seen.lock().unwrap_or_else(|e| e.into_inner()).insert(id, l.clone());
                    l
                }
            }
        }?;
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
