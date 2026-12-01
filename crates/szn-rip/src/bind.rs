//! The binding of a log to the audio (SPEC §3): the CRCs and AccurateRip values a log states must be those of the
//! files. A rip whose files were changed after ripping, or whose log belongs to another rip, fails here.

use szn_model::audio::CdValues;

use crate::log::{ArStatus, Ripper, Session};

/// Which value of the log a check compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    /// EAC `Copy CRC` (or the range's), compared with `crc32` or `crc32_skip_zero` by the null-samples setting.
    EacCopyCrc,
    /// XLD `CRC32 hash`, compared with `crc32`.
    XldCrc,
    /// XLD `CRC32 hash (skip zero)`, compared with `crc32_skip_zero`.
    XldCrcSkipZero,
    /// An AccurateRip v1 CRC the ripper computed, compared with `ar1`.
    Ar1,
    /// An AccurateRip v2 CRC, compared with `ar2`.
    Ar2,
    /// An AccurateRip CRC whose version the log does not give, compared with `ar1` and `ar2`.
    Ar,
}

/// One comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Check {
    /// The track; `None` for a range (image) CRC.
    pub track: Option<u32>,
    /// The value compared.
    pub value: Value,
    /// What the log says.
    pub log: u32,
    /// What the audio gives (the first candidate when there are two).
    pub audio: u32,
    /// Whether they are equal (or, for [`Value::Ar`] and an unknown null-samples setting, either candidate is).
    pub ok: bool,
}

/// What binding a log session to the audio gives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Binding {
    /// Every comparison made.
    pub checks: Vec<Check>,
    /// Log tracks with CRCs whose audio was not given (a track missing from the release), by number.
    pub missing: Vec<u32>,
}

impl Binding {
    /// Whether every comparison holds and no logged track is missing.
    pub fn ok(&self) -> bool {
        self.missing.is_empty() && self.checks.iter().all(|c| c.ok)
    }

    /// The comparisons that fail.
    pub fn failures(&self) -> impl Iterator<Item = &Check> {
        self.checks.iter().filter(|c| !c.ok)
    }
}

/// Compares a log session with the audio: `tracks` are the CD values of the release's tracks by number (with their
/// AccurateRip values computed for the TOC's positions), `image` those of the whole image for a range rip.
///
/// EAC CRCs are compared with `crc32` when the log says null samples are used in CRCs, with `crc32_skip_zero` when it
/// says they are not, and with both (either may match) when the log does not say (EAC before 0.99). XLD's `CRC32
/// hash` is `crc32` and its `(skip zero)` hash `crc32_skip_zero`. AccurateRip CRCs are compared whatever the
/// database said, since they are what the ripper computed from its rip; an unversioned one (EAC before AccurateRip
/// v2, old XLD) may match either version.
pub fn bind(session: &Session, tracks: &[(u32, CdValues)], image: Option<&CdValues>) -> Binding {
    let mut b = Binding::default();
    let xld = session.ripper == Some(Ripper::Xld);
    let crc_checks = |b: &mut Binding, n: Option<u32>, copy: Option<u32>, skip: Option<u32>, v: &CdValues| {
        if let Some(c) = copy {
            if xld {
                b.checks.push(Check { track: n, value: Value::XldCrc, log: c, audio: v.crc32, ok: c == v.crc32 });
            } else {
                let (audio, ok) = match session.settings.null_samples {
                    Some(true) => (v.crc32, c == v.crc32),
                    Some(false) => (v.crc32_skip_zero, c == v.crc32_skip_zero),
                    None => (v.crc32, c == v.crc32 || c == v.crc32_skip_zero),
                };
                b.checks.push(Check { track: n, value: Value::EacCopyCrc, log: c, audio, ok });
            }
        }
        if let Some(c) = skip {
            let a = v.crc32_skip_zero;
            b.checks.push(Check { track: n, value: Value::XldCrcSkipZero, log: c, audio: a, ok: c == a });
        }
    };
    let ar_check = |b: &mut Binding, n: u32, version: Option<u8>, crc: u32, v: &CdValues| {
        let Some(ar) = v.ar else { return };
        let (value, audio, ok) = match version {
            Some(1) => (Value::Ar1, ar.ar1, crc == ar.ar1),
            Some(2) => (Value::Ar2, ar.ar2, crc == ar.ar2),
            _ => (Value::Ar, ar.ar1, crc == ar.ar1 || crc == ar.ar2),
        };
        b.checks.push(Check { track: Some(n), value, log: crc, audio, ok });
    };
    let values = |n: u32| tracks.iter().find(|(m, _)| *m == n).map(|(_, v)| v);
    for t in &session.tracks {
        match t.n {
            Some(n) => {
                let Some(v) = values(n) else {
                    if t.copy_crc.is_some() || t.crc_skip_zero.is_some() {
                        b.missing.push(n);
                    }
                    continue;
                };
                crc_checks(&mut b, Some(n), t.copy_crc, t.crc_skip_zero, v);
                for r in &t.ar {
                    if let Some(crc) = r.crc.filter(|_| r.status != ArStatus::NotPresent) {
                        ar_check(&mut b, n, r.version, crc, v);
                    }
                }
            }
            None => {
                if let Some(v) = image {
                    crc_checks(&mut b, None, t.copy_crc, t.crc_skip_zero, v);
                }
            }
        }
    }
    for &(n, r) in &session.ar_summary {
        if let (Some(crc), Some(v)) = (r.crc.filter(|_| r.status != ArStatus::NotPresent), values(n)) {
            ar_check(&mut b, n, r.version, crc, v);
        }
    }
    b
}
