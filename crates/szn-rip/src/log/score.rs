//! Log scoring after OPS Logchecker (commit ca565479, the commit of `tests/fixtures/logs/ops`): the same checks, in
//! the same order, with the same messages, so a reviewer used to Logchecker reads the same list.
//!
//! Differences from Logchecker (each covered in `tests/logs_ops.rs`):
//! - The read offset is not checked against AccurateRip's drive offset table (Logchecker's `drives.json`, 175 KB,
//!   which also decides its "drive not found and offset 0" rule). Sazanami checks the rip itself instead: the log's
//!   CRCs and AccurateRip values must match the audio (SPEC §3 binding), which a wrong offset breaks.
//! - Log checksums are not validated (that needs EAC's and XLD's signing tools); only their presence is reported.
//! - whipper logs are recognised but not scored.
//! - A checksum line standing alone after "End of status report" (seen in a hand-translated log whose checksum line
//!   lost its words) stays with its session; Logchecker makes it a second log and calls the file combined.
//! - Logchecker's HTML rewriting is not reproduced; where it changes what later checks see, the effect is noted at
//!   the check.

use std::collections::{HashMap, HashSet};

use super::lang::find_ci;
use super::parse::{field_in, starts_ci, track_header, track_listing};
use super::{RipLog, Ripper};

/// One line of the score's details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Deduction {
    /// The message, without the points suffix.
    pub message: String,
    /// Points taken off (0 for a remark).
    pub points: u32,
    /// A notice (`[Notice] ...`), not a fault.
    pub notice: bool,
}

impl Deduction {
    /// The line as Logchecker prints it.
    pub fn detail(&self) -> String {
        let pre = if self.notice { "[Notice] " } else { "" };
        match self.points {
            0 => format!("{pre}{}", self.message),
            1 => format!("{pre}{} (-1 point)", self.message),
            n => format!("{pre}{} (-{n} points)", self.message),
        }
    }
}

/// A log's score and details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogScore {
    /// From 100 down; may go below 0, as in Logchecker. `None` for a log that is not scored (whipper).
    pub score: Option<i32>,
    /// Every message, in Logchecker's order.
    pub deductions: Vec<Deduction>,
}

impl LogScore {
    /// The details as Logchecker prints them.
    pub fn details(&self) -> Vec<String> {
        self.deductions.iter().map(Deduction::detail).collect()
    }
}

struct TrackOut {
    key: String,
    decrease: u32,
    bad: Vec<Deduction>,
}

struct Scorer {
    score: i32,
    details: Vec<Deduction>,
    /// The lines of `details` (what Logchecker compares), so that a check for a line already there takes constant
    /// time whatever the number of lines (a log of many sessions has many).
    seen: HashSet<String>,
    combined: Option<usize>,
    curr: usize,
}

impl Scorer {
    /// Logchecker's `account`: adds the message unless the same line is already there, and only then deducts.
    fn account(&mut self, msg: &str, points: u32, incl_combined: bool, notice: bool) {
        let mut message = msg.to_owned();
        if incl_combined && let Some(_) = self.combined {
            message.push_str(&format!(" ({})", self.curr));
        }
        if self.push(Deduction { message, points, notice }) {
            self.score -= points as i32;
        }
    }

    fn set_zero(&mut self, msg: &str) {
        if self.push(Deduction { message: msg.to_owned(), points: 100, notice: false }) {
            self.score = 0;
        }
    }

    /// Adds a line unless the same line is already there; whether it was added.
    fn push(&mut self, d: Deduction) -> bool {
        if !self.seen.insert(d.detail()) {
            return false;
        }
        self.details.push(d);
        true
    }

    /// Replaces every line.
    fn reset(&mut self, details: Vec<Deduction>) {
        self.seen = details.iter().map(Deduction::detail).collect();
        self.details = details;
    }

    fn track_msg(&self, num: &str, msg: &str, points: u32) -> Deduction {
        let n: u32 = num.trim().parse().unwrap_or(0);
        let tn = if n < 10 { format!("0{n}") } else { num.to_owned() };
        let comb = self.combined.map(|_| format!(" ({})", self.curr)).unwrap_or_default();
        Deduction { message: format!("Track {tn}{comb}: {msg}"), points, notice: false }
    }
}

/// PHP `version_compare` on the leading dotted numbers (enough for EAC's "0.99", "1.0").
fn version_lt(a: &str, b: &str) -> bool {
    let p = |s: &str| s.split('.').map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    p(a) < p(b)
}

/// PHP 8 `$version <= 0.95`: numeric compare for a numeric string, else string compare with "0.95".
fn php_le_095(v: &str) -> bool {
    match v.trim().parse::<f64>() {
        Ok(f) => f <= 0.95,
        Err(_) => v <= "0.95",
    }
}

fn first_line_value<'a>(lines: &[&'a str], label: &str) -> Option<&'a str> {
    lines.iter().find_map(|l| field_in(l, label))
}

/// The value after `label`, spaces and `: ` where Logchecker requires `( +)` (at least one space) before the colon.
fn spaced_value<'a>(lines: &[&'a str], label: &str) -> Option<&'a str> {
    lines.iter().find_map(|l| {
        let mut from = 0;
        while let Some((i, n)) = find_ci(l, label, from) {
            let rest = &l[i + n..];
            let t = rest.trim_start_matches(' ');
            if t.len() < rest.len() && t.starts_with(": ") {
                return Some(&t[2..]);
            }
            from = i + n;
        }
        None
    })
}

fn word_after(v: Option<&str>) -> Option<&str> {
    let v = v?;
    let end = v.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(v.len());
    (end > 0).then(|| &v[..end])
}

/// Scores a parsed log.
pub fn score(log: &RipLog) -> LogScore {
    let mut s = Scorer { score: 100, details: Vec::new(), seen: HashSet::new(), combined: None, curr: 0 };
    let Some(ripper) = log.ripper else {
        s.score = 0;
        s.account("Unknown log file, could not determine ripper.", 0, false, false);
        return LogScore { score: Some(0), deductions: s.details };
    };
    if ripper == Ripper::Whipper {
        return LogScore {
            score: None,
            deductions: vec![Deduction { message: "whipper logs are not scored".into(), points: 0, notice: true }],
        };
    }
    if let Some((name, english)) = log.translated_from {
        s.account(&format!("Translated log from {name} ({english}) to English."), 0, false, true);
    } else if log.language_unknown {
        s.account("Could not determine language. Assuming English.", 0, false, true);
    }
    if log.sessions.len() > 1 {
        s.combined = Some(log.sessions.len());
    }
    // Logchecker's ripperVersion: set by an EAC or XLD version line and kept across sessions.
    let mut version: Option<String> = None;
    let mut range = false;
    let mut xld_secure_ripper = false;
    let mut tracks: Vec<TrackOut> = Vec::new();
    // Where each track key sits in `tracks`.
    let mut track_at: HashMap<String, usize> = HashMap::new();
    for (k, session) in log.sessions.iter().enumerate() {
        s.curr = k + 1;
        let lines: Vec<&str> = session.text.split('\n').collect();
        let text = session.text.as_str();
        let mut secure = true;
        let mut non_secure: Option<String> = None;

        // Version.
        if let Some(v) = &session.version
            && lines.iter().any(|l| find_ci(l, "Exact Audio Copy ", 0).is_some())
        {
            version = Some(v.clone());
            let check = v.split(' ').next().unwrap_or("");
            if version_lt(check, "1.0") && php_le_095(v) {
                s.account("EAC version older than 0.99", 30, false, false);
            }
        } else if find_ci(text, "EAC extraction logfile from", 0).is_some() {
            s.account("EAC version older than 0.99", 30, false, false);
        }
        if let Some(v) = &session.version
            && v.chars().all(|c| c.is_ascii_digit())
        {
            version = Some(v.clone());
        }
        let eac = has_header(&lines, "EAC extraction logfile from ");
        let xld = has_header(&lines, "XLD extraction logfile from ");
        if !eac && !xld {
            if let Some(n) = s.combined {
                s.reset(vec![
                    Deduction { message: format!("Combined Log ({n})"), points: 0, notice: false },
                    Deduction {
                        message: format!("Unrecognized log file ({})! Feel free to report for manual review.", s.curr),
                        points: 0,
                        notice: false,
                    },
                ]);
            } else {
                s.details.push(Deduction {
                    message: "Unrecognized log file! Feel free to report for manual review.".into(),
                    points: 0,
                    notice: false,
                });
            }
            return LogScore { score: Some(0), deductions: s.details };
        }

        if eac && session.mp3 {
            if s.combined.is_some() {
                s.details.push(Deduction {
                    message: format!("Skipping Log ({}), MP3 Rip", s.curr),
                    points: 0,
                    notice: false,
                });
                s.seen.insert(s.details[s.details.len() - 1].detail());
            } else {
                s.account("Invalid Log (MP3)", 100, false, false);
            }
            continue;
        }

        // Drive.
        match first_line_value(&lines, "Used drive")
            .filter(|_| lines.iter().any(|l| find_ci(l, "Used drive", 0).is_some()))
        {
            None => s.account("Could not verify used drive", 1, false, false),
            Some(d) => {
                let d = d.trim();
                if d == "(null) (null) (revision (null))" {
                    s.account("Null drive used", 20, false, false);
                } else if d == "Generic DVD-ROM" || d == "Generic DVD-ROM SCSI CdRom Device" {
                    s.account(&format!("Virtual drive used: {d}"), 20, false, false);
                }
            }
        }
        match first_line_value(&lines, "Media type") {
            Some(m) => {
                if m.trim() != "Pressed CD" {
                    s.account("Not a pressed cd", 0, true, true);
                }
            }
            None => {
                if xld && version.as_deref().and_then(|v| v.parse::<u64>().ok()).is_some_and(|v| v >= 20130127) {
                    s.account("Could not verify media type", 1, false, false);
                }
            }
        }
        // Read mode.
        match word_after(lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Read mode", 0)?;
            let r = l[i + n..].trim_start_matches(' ');
            r.strip_prefix(": ")
        })) {
            Some(m) => {
                if m != "Secure" {
                    secure = false;
                    non_secure = Some(m.to_owned());
                }
            }
            None => {
                if eac {
                    s.account("Could not verify read mode", 1, false, false);
                }
            }
        }
        let ripper_mode = lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Ripper mode", 0)?;
            l[i + n..].trim_start_matches(' ').strip_prefix(": ")
        });
        if let Some(m) = ripper_mode {
            if m.starts_with("CDParanoia") {
            } else if m == "XLD Secure Ripper" {
                xld_secure_ripper = true;
            } else {
                secure = false;
            }
        }
        let paranoia = lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Use cdparanoia mode", 0)?;
            l[i + n..].trim_start_matches(' ').strip_prefix(": ")
        });
        if let Some(m) = paranoia
            && !m.starts_with("YES")
        {
            secure = false;
        }
        if ripper_mode.is_none() && paranoia.is_none() && xld {
            s.account("Could not verify read mode", 1, false, false);
        }
        match lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Max retry count", 0)?;
            let v = l[i + n..].trim_start_matches(' ').strip_prefix(": ")?;
            let d: String = v.chars().take_while(char::is_ascii_digit).collect();
            d.parse::<u64>().ok()
        }) {
            Some(n) => {
                if n < 10 {
                    s.account("Low \"max retry count\" (potentially bad setting)", 0, false, false);
                }
            }
            None => {
                if xld {
                    s.account("Could not verify max retry count", 0, false, false);
                }
            }
        }
        let yes_no = |label: &str, spaced: bool| -> Option<&str> {
            let v = if spaced {
                spaced_value(&lines, label)
            } else {
                lines.iter().find_map(|l| {
                    let mut from = 0;
                    while let Some((i, n)) = find_ci(l, label, from) {
                        if let Some(v) = l[i + n..].trim_start_matches(' ').strip_prefix(": ") {
                            return Some(v);
                        }
                        from = i + n;
                    }
                    None
                })
            }?;
            let w = word_after(Some(v))?;
            let lw = w.to_ascii_lowercase();
            if lw.starts_with("yes") {
                Some(&v[..3])
            } else if lw.starts_with("no") {
                Some(&v[..2])
            } else {
                None
            }
        };
        let stream = yes_no("Utilize accurate stream", false);
        if let Some(v) = stream
            && v != "Yes"
        {
            s.account("\"Utilize accurate stream\" should be yes", 20, false, false);
        }
        let stream_pre = pre99(&lines, ", ", "accurate stream");
        if stream_pre == Some(false) {
            s.account("\"accurate stream\" should be yes", 20, false, false);
        }
        if stream.is_none() && stream_pre.is_none() && non_secure.is_none() && eac {
            s.account("Could not verify accurate stream", 20, false, false);
        }
        let cache = yes_no("Defeat audio cache", false);
        if let Some(v) = cache
            && v != "Yes"
        {
            s.account("\"Defeat audio cache\" should be yes", 10, false, false);
        }
        let cache_pre = pre99(&lines, " ", "disable cache");
        if cache_pre == Some(false) {
            s.account("Audio cache not disabled", 10, false, false);
        }
        if cache.is_none() && cache_pre.is_none() && non_secure.is_none() && eac {
            s.account("Could not verify defeat audio cache", 1, false, false);
        }
        match lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Disable audio cache", 0)?;
            l[i + n..].trim_start_matches(' ').strip_prefix(": ")
        }) {
            Some(v) => {
                if !(v.starts_with("OK") || v.starts_with("YES")) {
                    s.account("\"Disable audio cache\" should be yes/ok", 10, false, false);
                }
            }
            None => {
                if xld {
                    s.account("Could not verify defeat audio cache", 1, false, false);
                }
            }
        }
        let c2 = yes_no("Make use of C2 pointers", false);
        if c2.is_some_and(|v| v.eq_ignore_ascii_case("yes")) {
            s.account("C2 pointers were used", 10, false, false);
        }
        let c2_pre = lines.iter().find_map(|l| {
            let mut from = 0;
            while let Some((i, n)) = find_ci(l, "with ", from) {
                let r = &l[i + n..];
                if starts_ci(r, "C2") {
                    return Some(true);
                }
                if starts_ci(r, "NO C2") {
                    return Some(false);
                }
                from = i + n;
            }
            None
        });
        if c2_pre == Some(true) {
            s.account("C2 pointers were used", 10, false, false);
        }
        if c2.is_none() && c2_pre.is_none() && non_secure.is_none() {
            s.account("Could not verify C2 pointers", 1, false, false);
        }
        let offset = lines.iter().any(|l| {
            find_ci(l, "Read offset correction", 0).is_some_and(|(i, n)| {
                let r = l[i + n..].trim_start_matches(' ');
                r.strip_prefix(": ").is_some_and(|v| {
                    let v = v.strip_prefix(['+', '-']).unwrap_or(v);
                    v.starts_with(|c: char| c.is_ascii_digit())
                })
            })
        });
        if !offset {
            s.account("Could not verify read offset", 1, false, false);
        }
        if lines.iter().any(|l| {
            find_ci(l, "Combined read/write offset correction", 0).is_some_and(|(i, n)| {
                let r = l[i + n..].trim_start();
                r.strip_prefix(':').is_some_and(|v| {
                    v.len() > v.trim_start().len() && v.trim_start().starts_with(|c: char| c.is_ascii_digit())
                })
            })
        }) {
            s.account("Combined read/write offset cannot be verified", 4, false, false);
        }
        match yes_no("Fill up missing offset samples with silence", true) {
            Some(v) => {
                if v != "Yes" {
                    s.account("Does not fill up missing offset samples with silence", 5, false, false);
                }
            }
            None => {
                if eac {
                    s.account("Could not verify missing offset samples", 1, false, false);
                }
            }
        }
        let silent = lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Delete leading and trailing silent blocks", 0)?;
            let r = &l[i + n..];
            let colon = r.find(':')?;
            let (before, after) = (&r[..colon], &r[colon + 1..]);
            if !before.ends_with(' ') || !before.chars().all(|c| c == ' ' || c.is_alphanumeric() || c == '_') {
                return None;
            }
            let v = after.strip_prefix(' ')?;
            if starts_ci(v, "yes") {
                Some(&v[..3])
            } else if starts_ci(v, "no") {
                Some(&v[..2])
            } else {
                None
            }
        });
        match silent {
            Some(v) => {
                if v == "Yes" {
                    s.account("Deletes leading and trailing silent blocks", 5, false, false);
                }
            }
            None => {
                if eac {
                    s.account("Could not verify silent blocks", 1, false, false);
                }
            }
        }
        match yes_no("Null samples used in CRC calculations", true) {
            Some(v) => {
                if v != "Yes" {
                    s.account("Null samples should be used in CRC calculations", 5, false, false);
                }
            }
            None => {
                if eac {
                    s.account("Could not verify null samples", 0, false, false);
                }
            }
        }
        if spaced_value(&lines, "Normalize to")
            .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit() || c == '%' || c == ' '))
        {
            s.account("Normalization should be not be active", 100, false, false);
        }
        match spaced_value(&lines, "Gap handling").filter(|v| !v.is_empty()) {
            Some(v) => {
                if v.contains("Not detected") {
                    s.account("Gap handling was not detected", 10, false, false);
                } else if v.contains("Appended to next track") || v.contains("Left out") {
                    s.account("Gap handling should be appended to previous track", 10, false, false);
                }
            }
            None => {
                if eac {
                    s.account("Could not verify gap handling", 10, false, false);
                }
            }
        }
        match spaced_value(&lines, "Gap status") {
            Some(v) => {
                let v = v.to_ascii_lowercase();
                if v.contains("not") {
                    s.account("Incorrect gap handling", 10, false, false);
                } else if !(v.contains("analyzed") && v.contains("appended")) {
                    s.account("Incomplete gap handling", 10, false, false);
                }
            }
            None => {
                if xld {
                    s.account("Could not verify gap status", 10, false, false);
                }
            }
        }
        match yes_no("Add ID3 tag", true) {
            Some(v) => {
                if v == "Yes" {
                    s.account(
                        "ID3 tags should not be added to FLAC files - they are mainly for MP3 files. FLACs should have vorbis comments for tags instead.",
                        1,
                        false,
                        false,
                    );
                }
            }
            None => {
                if eac {
                    s.account("Could not verify id3 tag setting", 0, false, false);
                }
            }
        }
        if lines.iter().any(|l| {
            find_ci(l, "Use compression offset", 0).is_some_and(|(i, n)| {
                let r = &l[i + n..];
                let t = r.trim_start();
                t.len() < r.len()
                    && t.strip_prefix(':').is_some_and(|v| {
                        v.len() > v.trim_start().len() && v.trim_start().starts_with(|c: char| c.is_ascii_digit())
                    })
            })
        }) {
            s.set_zero("Ripped with compression offset");
        }
        let xld_range = lines.windows(2).enumerate().any(|(i, w)| {
            i > 0
                && starts_ci(w[0], "All Tracks")
                && w[0].len() == 10
                && starts_ci(w[1].trim_start_matches(' '), "Filename")
        });
        if !album_gain(&lines) && xld {
            s.account("Could not verify album gain", 0, false, false);
        }
        let range_eac = lines.iter().enumerate().skip(1).any(|(_, l)| {
            let t = l.trim_start_matches(' ');
            starts_ci(t, "Selected range") || starts_ci(t, "Range status and errors")
        });
        if range_eac || xld_range {
            range = true;
            s.account("Range rip detected", 30, false, false);
        }

        // Tracks.
        let mut session_tracks = 0;
        for (num, body) in track_bodies(&lines, range && !xld) {
            session_tracks += 1;
            let mut t = TrackOut { key: num.clone(), decrease: 0, bad: Vec::new() };
            let account_track = |s: &Scorer, t: &mut TrackOut, msg: &str, pts: u32| {
                t.decrease += pts;
                t.bad.push(s.track_msg(&num, msg, pts));
            };
            let blines: Vec<&str> = body.split('\n').collect();
            // "Filename ((.+)?\.(wav|flac|ape))\n" with /s: "Filename " and later a line ending in .wav/.flac/.ape.
            let fname_ok = filename_ok(&body);
            if !fname_ok && !range {
                let too_long = eac
                    && blines
                        .iter()
                        .find_map(|l| find_ci(l, "Filename ", 0).map(|(i, n)| l[i + n..].len()))
                        .is_some_and(|len| len >= 243);
                if too_long {
                    account_track(&s, &mut t, "Could not verify filename, too long", 0);
                } else {
                    account_track(&s, &mut t, "Could not verify filename or file extension", 1);
                }
            }
            if blines.iter().any(|l| l.to_ascii_lowercase().ends_with("file write error")) && body.contains('\n') {
                account_track(&s, &mut t, "File write error", 20);
            }
            let stat = |label: &str| -> Vec<u64> {
                blines
                    .iter()
                    .filter_map(|l| {
                        let (i, n) = find_ci(l, label, 0)?;
                        let r = &l[i + n..];
                        let t = r.trim_start_matches(' ');
                        if t.len() == r.len() {
                            return None;
                        }
                        let v = t.strip_prefix(": ")?;
                        let d: String = v.chars().take_while(char::is_ascii_digit).collect();
                        d.parse().ok()
                    })
                    .collect()
            };
            let read = stat("Read error");
            for &n in &read {
                if n > 0 {
                    account_track(
                        &s,
                        &mut t,
                        &format!("Read error{} detected", if n == 1 { "" } else { "s" }),
                        n.min(10) as u32,
                    );
                }
            }
            if read.is_empty() && xld {
                account_track(&s, &mut t, "Could not verify read errors", 0);
            }
            let skipped = stat("Skipped (treated as error)");
            for &n in &skipped {
                if n > 0 {
                    account_track(
                        &s,
                        &mut t,
                        &format!("Skipped error{} detected", if n == 1 { "" } else { "s" }),
                        n.min(10) as u32,
                    );
                }
            }
            if skipped.is_empty() && xld && !xld_secure_ripper {
                account_track(&s, &mut t, "Could not verify skipped errors", 0);
            }
            for (label, msg, secure_ripper) in [
                ("Edge jitter error (maybe fixed)", "Could not verify edge jitter errors", false),
                ("Atom jitter error (maybe fixed)", "Could not verify atom jitter errors", false),
                ("Jitter error (maybe fixed)", "Could not verify jitter errors", true),
                ("Retry sector count", "Could not verify retry sector count", true),
            ] {
                if stat(label).is_empty() && xld && xld_secure_ripper == secure_ripper {
                    account_track(&s, &mut t, msg, 0);
                }
            }
            let damaged = stat("Damaged sector count");
            for &n in &damaged {
                if n > 0 {
                    account_track(&s, &mut t, &format!("Damaged sector count of {n}"), n.min(10) as u32);
                }
            }
            if damaged.is_empty() && xld && xld_secure_ripper {
                account_track(&s, &mut t, "Could not verify damaged sector count", 0);
            }
            for (label, msg) in [
                ("Drift error (maybe fixed)", "Could not verify drift errors"),
                ("Dropped bytes error (maybe fixed)", "Could not verify dropped bytes errors"),
                ("Duplicated bytes error (maybe fixed)", "Could not verify duplicated bytes errors"),
            ] {
                if stat(label).is_empty() && xld && !xld_secure_ripper {
                    account_track(&s, &mut t, msg, 0);
                }
            }
            let incons = stat("Inconsistency in error sectors");
            for &n in &incons {
                if n > 0 {
                    account_track(
                        &s,
                        &mut t,
                        &format!("Inconsistenc{} in error sectors detected", if n == 1 { "y" } else { "ies" }),
                        n.min(10) as u32,
                    );
                }
            }
            if incons.is_empty() && xld && !xld_secure_ripper {
                account_track(&s, &mut t, "Could not verify inconsistent error sectors", 0);
            }
            if suspicious_list(&blines) {
                account_track(&s, &mut t, "Suspicious position(s) found", 20);
            }
            if blines.iter().any(|l| has_time_after(l, "Suspicious position")) {
                account_track(&s, &mut t, "Suspicious position(s) found", 20);
            }
            if blines.iter().any(|l| has_time_after(l, "Timing problem")) {
                account_track(&s, &mut t, "Timing problem(s) found", 20);
            }
            if find_ci(&body, "Missing samples", 0).is_some() {
                account_track(&s, &mut t, "Missing sample(s) found", 20);
            }
            let aborted = find_ci(&body, "Copy aborted", 0).is_some();
            if aborted {
                account_track(&s, &mut t, "Copy aborted", 100);
            }
            let pairs = if ripper == Ripper::Eac { eac_test_copy(&blines) } else { xld_test_copy(&blines) };
            for (a, b) in &pairs {
                if a != b {
                    account_track(&s, &mut t, &format!("CRC mismatch: {a} and {b}"), 30);
                    if !secure {
                        t.decrease += 20;
                        let comb = s.combined.map(|_| format!(" ({}) ", s.curr)).unwrap_or_default();
                        let what = if ripper == Ripper::Eac {
                            "done in Secure mode"
                        } else {
                            "done with Secure Ripper / in CDParanoia mode"
                        };
                        t.bad.push(Deduction {
                            message: format!("Rip {comb}was not {what}, and experienced CRC mismatches (-20 points)"),
                            points: 0,
                            notice: false,
                        });
                        secure = true;
                    }
                }
            }
            if pairs.is_empty() && !aborted {
                s.account("Test and copy was not used", 10, false, false);
                if !secure {
                    let msg = if eac {
                        "Rip was not done in Secure mode, and T+C was not used - as a result, we cannot verify the authenticity of the rip (-40 points)"
                    } else {
                        "Rip was not done with Secure Ripper / in CDParanoia mode, and T+C was not used - as a result, we cannot verify the authenticity of the rip (-40 points)"
                    };
                    if s.push(Deduction { message: msg.into(), points: 0, notice: false }) {
                        s.score -= 40;
                    }
                }
            }
            // FinalTracks: a later session's track with the same number replaces the earlier one in its place.
            match track_at.get(&t.key) {
                Some(&i) => tracks[i] = t,
                None => {
                    track_at.insert(t.key.clone(), tracks.len());
                    tracks.push(t);
                }
            }
        }
        if session_tracks == 0 {
            s.reset(match s.combined {
                Some(n) => vec![
                    Deduction { message: format!("Combined Log ({n})"), points: 0, notice: false },
                    Deduction { message: format!("Invalid log ({}), no tracks!", s.curr), points: 0, notice: false },
                ],
                None => vec![Deduction { message: "Invalid log, no tracks!".into(), points: 0, notice: false }],
            });
            s.score = 0;
        }
        if let Some(m) = non_secure {
            s.account(&format!("{m} mode was used"), 20, false, false);
        }
    }
    for t in tracks {
        s.score -= t.decrease as i32;
        s.details.extend(t.bad);
    }
    if let Some(n) = s.combined {
        s.details.insert(0, Deduction { message: format!("Combined Log ({n})"), points: 0, notice: false });
    }
    LogScore { score: Some(s.score), deductions: s.details }
}

/// `<label>(.+)\n+(.+)`: the label with text after it on its line, and a non-empty line later.
fn has_header(lines: &[&str], label: &str) -> bool {
    lines.iter().enumerate().any(|(i, l)| {
        find_ci(l, label.trim_end(), 0).is_some_and(|(p, n)| l.len() > p + n + 1)
            && lines[i + 1..].iter().find(|x| !x.is_empty()).is_some()
    })
}

fn pre99(lines: &[&str], lead: &str, what: &str) -> Option<bool> {
    for l in lines {
        let mut from = 0;
        while let Some((i, n)) = find_ci(l, what, from) {
            let before = &l[..i];
            let up = before.to_ascii_uppercase();
            if up.ends_with(&format!("{lead}NO ")) {
                return Some(false);
            }
            if before.ends_with(lead) {
                return Some(true);
            }
            from = i + n;
        }
    }
    None
}

/// XLD `All Tracks` followed (optionally one line later) by `Album gain : x` and `Peak : y`.
fn album_gain(lines: &[&str]) -> bool {
    (0..lines.len()).any(|i| {
        let Some((p, n)) = find_ci(lines[i], "All Tracks", 0) else { return false };
        if !lines[i][p + n..].trim().is_empty() {
            return false;
        }
        let mut j = i + 1;
        while j < lines.len() && lines[j].trim().is_empty() {
            j += 1;
        }
        let gain = |k: usize| {
            lines.get(k).is_some_and(|l| {
                let t = l.trim_start();
                starts_ci(t, "Album gain")
                    && t[10..].trim_start().starts_with(": ")
                    && t[10..].len() > t[10..].trim_start().len()
            })
        };
        let peak = |k: usize| {
            lines.get(k).is_some_and(|l| {
                let t = l.trim_start();
                starts_ci(t, "Peak")
                    && t[4..].len() > t[4..].trim_start().len()
                    && t[4..].trim_start().starts_with(": ")
            })
        };
        (gain(j) && peak(j + 1)) || (gain(j + 1) && peak(j + 2))
    })
}

/// Track bodies as Logchecker splits them: by `Track N` lines, or for an EAC range rip by `Filename` lines (the key
/// is then the file name). Each body includes its header line.
fn track_bodies(lines: &[&str], eac_range: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if !eac_range {
        let Some((start, end)) = track_listing(lines) else { return out };
        let mut i = start;
        while i < end {
            let Some(num) = track_header(lines[i]) else {
                i += 1;
                continue;
            };
            let mut j = i + 1;
            while j < end && track_header(lines[j]).is_none() {
                j += 1;
            }
            let mut body = lines[i..j].join("\n");
            if j < lines.len() {
                body.push('\n');
            }
            out.push((num.to_owned(), body));
            i = j;
        }
    } else {
        let is_fname = |l: &str| {
            let t = l.trim_start_matches(' ');
            starts_ci(t, "Filename") && t[8..].starts_with(' ')
        };
        let Some(start) = (1..lines.len()).find(|&i| is_fname(lines[i])) else { return out };
        let mut i = start;
        while i < lines.len() {
            let mut j = i + 1;
            while j < lines.len() && !is_fname(lines[j]) {
                j += 1;
            }
            let key = lines[i].trim_start_matches(' ')[8..].trim_start_matches(' ').to_owned();
            let mut body = lines[i..j].join("\n");
            if j < lines.len() {
                body.push('\n');
            }
            out.push((key, body));
            i = j;
        }
    }
    out
}

/// `Filename ((.+)?\.(wav|flac|ape))\n` with `/is`: `Filename ` followed, on its line or a later one, by a line end
/// right after `.wav`, `.flac` or `.ape`.
fn filename_ok(body: &str) -> bool {
    let Some((i, n)) = find_ci(body, "Filename ", 0) else { return false };
    let rest = &body[i + n..];
    // Every line but the last ends with a line end (the lines are counted once, not again for each line).
    let last = rest.split('\n').count() - 1;
    rest.split('\n').enumerate().any(|(k, l)| {
        let l = l.to_ascii_lowercase();
        k < last && [".wav", ".flac", ".ape"].iter().any(|e| l.ends_with(e) && (k > 0 || l.len() > e.len()))
    })
}

fn has_time_after(l: &str, label: &str) -> bool {
    let mut from = 0;
    while let Some((i, n)) = find_ci(l, label, from) {
        let r = &l[i + n..];
        let t = r.trim_start_matches(' ');
        let b = t.as_bytes();
        if t.len() < r.len()
            && b.len() >= 7
            && b[0].is_ascii_digit()
            && b[1] == b':'
            && b[2..4].iter().all(u8::is_ascii_digit)
            && b[4] == b':'
            && b[5..7].iter().all(u8::is_ascii_digit)
        {
            return true;
        }
        from = i + n;
    }
    false
}

/// XLD `List of suspicious positions :` followed by lines ending in `hh:mm:ss`.
fn suspicious_list(lines: &[&str]) -> bool {
    lines.iter().enumerate().any(|(i, l)| {
        find_ci(l, "List of suspicious positions", 0).is_some()
            && lines[i + 1..].first().is_some_and(|x| {
                let t = x.trim_end();
                let b = t.as_bytes();
                b.len() >= 8 && b[b.len() - 3] == b':' && b[b.len() - 6] == b':'
            })
    })
}

/// EAC `Test CRC X` followed (blank lines allowed) by `Copy CRC Y`.
fn eac_test_copy(lines: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some((p, n)) = find_ci(l, "Test CRC ", 0) else { continue };
        let Some(a) = hex_word(&l[p + n..]) else { continue };
        if !l[p + n + 8..].is_empty() {
            continue;
        }
        let next = lines[i + 1..].iter().find(|x| !x.trim().is_empty());
        if let Some(x) = next {
            let t = x.trim_start();
            if let Some(b) = t.get(..9).filter(|p| p.eq_ignore_ascii_case("Copy CRC ")).and_then(|_| hex_word(&t[9..]))
            {
                out.push((a.to_owned(), b.to_owned()));
            }
        }
    }
    out
}

/// XLD `CRC32 hash (test run) : X` then `CRC32 hash : Y` on the next line.
fn xld_test_copy(lines: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some((p, n)) = find_ci(l, "CRC32 hash (test run)", 0) else { continue };
        let Some(a) = l[p + n..].trim_start().strip_prefix(':').map(str::trim_start).and_then(hex_word) else {
            continue;
        };
        let next = lines[i + 1..].iter().find(|x| !x.trim().is_empty());
        if let Some(x) = next {
            let t = x.trim_start();
            if starts_ci(t, "CRC32 hash")
                && !t[10..].trim_start().starts_with('(')
                && let Some(b) = t[10..].trim_start().strip_prefix(':').map(str::trim_start).and_then(hex_word)
            {
                out.push((a.to_owned(), b.to_owned()));
            }
        }
    }
    out
}

fn hex_word(s: &str) -> Option<&str> {
    let h = s.get(..8)?;
    h.bytes().all(|b| b.is_ascii_hexdigit()).then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_format() {
        let d = Deduction { message: "Could not verify read offset".into(), points: 1, notice: false };
        assert_eq!(d.detail(), "Could not verify read offset (-1 point)");
        assert!(php_le_095("0.95"));
        assert!(!php_le_095("0.99 prebeta 1"));
        assert!(version_lt("0.99", "1.0"));
        assert!(!version_lt("1.0", "1.0"));
    }
}
