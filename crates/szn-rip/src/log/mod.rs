//! EAC and XLD rip logs: decoding, language detection and translation, splitting combined logs, and the parse of each
//! session into settings, TOC and per-track values. Scoring is in [`score`].

pub(crate) mod lang;
mod lang_data;
mod parse;
pub mod score;

pub use parse::parse_session;

use crate::text::{self, Decoded};

/// The program that wrote a log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ripper {
    /// Exact Audio Copy.
    Eac,
    /// X Lossless Decoder.
    Xld,
    /// whipper (recognised, not parsed).
    Whipper,
}

impl Ripper {
    /// The name as Logchecker reports it.
    pub const fn name(self) -> &'static str {
        match self {
            Ripper::Eac => "EAC",
            Ripper::Xld => "XLD",
            Ripper::Whipper => "whipper",
        }
    }
}

/// A rip log, decoded and parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RipLog {
    /// The file as decoded (the original text, before translation).
    pub decoded: Decoded,
    /// The ripper, by Logchecker's rules; `None` when unknown.
    pub ripper: Option<Ripper>,
    /// The ripper's version as the last session states it (`1.6`, `0.99 prebeta 5`, `20181001`).
    pub version: Option<String>,
    /// The EAC interface language (Logchecker's code; `en` for XLD and when unknown).
    pub language: &'static str,
    /// The language's own and English names, when the log was translated.
    pub translated_from: Option<(&'static str, &'static str)>,
    /// Whether the language of an EAC log could not be determined (English assumed).
    pub language_unknown: bool,
    /// The log in English with `\n` line ends (lone `\r` removed, as Logchecker does).
    pub english: String,
    /// The sessions (more than one in a combined log), in order.
    pub sessions: Vec<Session>,
}

impl RipLog {
    /// Whether the log carries a checksum (an EAC `==== Log checksum ... ====` line or an XLD signature block).
    /// Whether it is valid is not checked.
    pub fn has_checksum(&self) -> bool {
        self.sessions.iter().any(|s| s.checksum)
    }

    /// Whether the log combines several rips.
    pub fn combined(&self) -> bool {
        self.sessions.len() > 1
    }
}

/// One rip of a (possibly combined) log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// The session's English text, `\n` line ends.
    pub text: String,
    /// `EAC extraction logfile from` (EAC) or `XLD extraction logfile from` (XLD) is present.
    pub ripper: Option<Ripper>,
    /// The version stated in this session.
    pub version: Option<String>,
    /// The settings block.
    pub settings: Settings,
    /// The TOC table, as listed.
    pub toc: Vec<TocRow>,
    /// A range (image) rip: EAC `Range status and errors`/`Selected range`, or an XLD `All Tracks` filename.
    pub range: bool,
    /// The per-track sections, in order. An EAC range rip has one, with `n` = `None`, for the range.
    pub tracks: Vec<LogTrack>,
    /// AccurateRip results listed outside the track sections (EAC range-rip summary), by track number.
    pub ar_summary: Vec<(u32, ArResult)>,
    /// The AccurateRip disc ID XLD prints (`id1`, `id2`, CDDB ID).
    pub xld_disc_id: Option<[u32; 3]>,
    /// The rip was encoded to MP3.
    pub mp3: bool,
    /// The session ends with a checksum line or an XLD signature.
    pub checksum: bool,
}

/// The settings block of a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// `Used drive`.
    pub drive: Option<String>,
    /// XLD `Media type`.
    pub media_type: Option<String>,
    /// EAC `Read mode` (first word: `Secure`, `Burst`, ...).
    pub read_mode: Option<String>,
    /// XLD `Ripper mode`.
    pub ripper_mode: Option<String>,
    /// `Utilize accurate stream` (or the pre-0.99 read mode suffix).
    pub accurate_stream: Option<bool>,
    /// `Defeat audio cache` (or the pre-0.99 read mode suffix), or XLD `Disable audio cache` OK/YES.
    pub defeat_cache: Option<bool>,
    /// `Make use of C2 pointers`.
    pub c2: Option<bool>,
    /// `Read offset correction`.
    pub read_offset: Option<i32>,
    /// `Combined read/write offset correction`.
    pub combined_offset: Option<i32>,
    /// `Overread into Lead-In and Lead-Out`.
    pub overread: Option<bool>,
    /// `Fill up missing offset samples with silence`.
    pub fill_silence: Option<bool>,
    /// `Delete leading and trailing silent blocks`.
    pub delete_silence: Option<bool>,
    /// `Null samples used in CRC calculations`.
    pub null_samples: Option<bool>,
    /// `Normalize to`.
    pub normalize: Option<String>,
    /// EAC `Gap handling` or XLD `Gap status`.
    pub gap_handling: Option<String>,
    /// `Used output format`.
    pub output_format: Option<String>,
    /// `Command line compressor`.
    pub compressor: Option<String>,
    /// `Add ID3 tag`.
    pub id3: Option<bool>,
    /// XLD `Max retry count`.
    pub max_retry: Option<u32>,
}

impl Settings {
    /// Whether the gaps were appended to the previous track (EAC `Appended to previous track`, XLD `Analyzed,
    /// Appended`): the layout SPEC §3 track boundaries assume.
    pub fn gaps_appended_to_previous(&self) -> bool {
        self.gap_handling.as_deref().is_some_and(|g| {
            let g = g.to_ascii_lowercase();
            g.contains("appended to previous track")
                || (g.contains("analyzed") && g.contains("appended") && !g.contains("not"))
        })
    }
}

/// One row of the TOC table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TocRow {
    /// Track number.
    pub n: u32,
    /// Start sector (the index 01 LBA).
    pub start: u32,
    /// End sector (inclusive).
    pub end: u32,
}

/// One track section (or the range of a range rip).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogTrack {
    /// Track number; `None` for an EAC range.
    pub n: Option<u32>,
    /// Line of the section's first line within the session text, from 1.
    pub line: u32,
    /// `Filename`.
    pub filename: Option<String>,
    /// `Pre-gap length` in sectors.
    pub pregap: Option<u32>,
    /// EAC `Test CRC`, XLD `CRC32 hash (test run)`.
    pub test_crc: Option<u32>,
    /// EAC `Copy CRC` (or `CRC` for EAC copies without test), XLD `CRC32 hash`.
    pub copy_crc: Option<u32>,
    /// XLD `CRC32 hash (skip zero)`.
    pub crc_skip_zero: Option<u32>,
    /// AccurateRip results for this track.
    pub ar: Vec<ArResult>,
    /// `Copy OK`.
    pub copy_ok: bool,
    /// `Copy aborted`.
    pub aborted: bool,
    /// Error lines (suspicious positions, timing problems, missing samples, file write errors, XLD error counts).
    pub errors: Vec<String>,
}

/// One AccurateRip result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArResult {
    /// AccurateRip version the value is for: 1, 2, or `None` when the log does not say.
    pub version: Option<u8>,
    /// The CRC the ripper computed, when the log gives it.
    pub crc: Option<u32>,
    /// The outcome.
    pub status: ArStatus,
}

/// The outcome of an AccurateRip check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArStatus {
    /// Matched, with the database's confidence (and the total submissions, when given).
    Accurate {
        /// Submissions matching this CRC.
        confidence: u32,
        /// All submissions for the track, when the log gives them.
        total: Option<u32>,
    },
    /// The track is not in the database.
    NotPresent,
    /// The ripper computed the CRC but did not check it against the database.
    Unchecked,
    /// The database has the track with other CRCs.
    Mismatch {
        /// The CRC the database returned, when given.
        db_crc: Option<u32>,
        /// The database's confidence for its CRC, when given.
        confidence: Option<u32>,
    },
}

/// Decodes and parses a log file. Never fails: an unrecognised file gives a log with no ripper and no sessions.
pub fn parse(bytes: &[u8]) -> RipLog {
    let decoded = text::decode(bytes);
    parse_decoded(decoded)
}

/// Parses an already decoded log.
pub fn parse_decoded(decoded: Decoded) -> RipLog {
    let t = &decoded.text;
    let ripper = detect_ripper(t);
    let mut language = "en";
    let mut translated_from = None;
    let mut language_unknown = false;
    let mut english = t.clone();
    if ripper == Some(Ripper::Eac) {
        match lang::detect(t) {
            Some(l) if l.code != "en" => {
                language = l.code;
                translated_from = Some((l.name, l.name_english));
                english = lang::translate(t, l);
            }
            Some(_) => {}
            None => language_unknown = true,
        }
    }
    let english = english.replace("\r\n", "\n").replace('\r', "");
    let mut sessions = Vec::new();
    if matches!(ripper, Some(Ripper::Eac | Ripper::Xld)) {
        let en = language == "en";
        for s in split_sessions(&english, en) {
            let mut session = parse_session(s);
            session.checksum =
                session.text.split('\n').any(|l| is_checksum_line(l, en)) || has_xld_signature(&session.text);
            sessions.push(session);
        }
    }
    let version = sessions.iter().rev().find_map(|s| s.version.clone());
    RipLog { decoded, ripper, version, language, translated_from, language_unknown, english, sessions }
}

/// Logchecker's ripper rule: whipper, then XLD, then EAC by name, then `EAC` on the first line.
fn detect_ripper(t: &str) -> Option<Ripper> {
    if t.contains("Log created by: whipper") {
        Some(Ripper::Whipper)
    } else if t.contains("X Lossless Decoder version") {
        Some(Ripper::Xld)
    } else if t.contains("Exact Audio Copy")
        || t.split('\n').next().is_some_and(|l| t.contains('\n') && l.contains("EAC"))
    {
        Some(Ripper::Eac)
    } else {
        None
    }
}

/// Whether a line is an EAC checksum line: `====`, spaces, word characters and spaces, spaces, `====` (with `Log
/// checksum` first for English logs).
pub(crate) fn is_checksum_line(line: &str, english: bool) -> bool {
    let Some(rest) = line.find("====").map(|i| &line[i + 4..]) else { return false };
    let inner_end = match rest.find("====") {
        Some(e) => e,
        None => return false,
    };
    let inner = &rest[..inner_end];
    if !inner.starts_with(' ') || !inner.ends_with(' ') {
        return false;
    }
    let body = inner.trim_matches(' ');
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ') {
        return false;
    }
    !english || body.to_ascii_lowercase().starts_with("log checksum ")
}

fn is_session_delimiter(line: &str) -> bool {
    // Logchecker splits on "\n====[ ]+[\d\w ]+[ ]+====" whatever the language.
    line.starts_with("====") && is_checksum_line(line, false)
}

fn starts_with_ci(s: &str, p: &str) -> bool {
    s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)
}

/// Splits a log into sessions as Logchecker does: after each checksum line when the log has one, else after each
/// XLD signature, else after each `End of status report` line (dropping what follows one when it holds the CUETools
/// DB plugin's section).
fn split_sessions(english: &str, en: bool) -> Vec<String> {
    let lines: Vec<&str> = english.split('\n').collect();
    let mut pieces: Vec<Vec<&str>> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let has_checksum = lines.iter().any(|l| is_checksum_line(l, en));
    let has_xld_sig = english.to_ascii_uppercase().contains("BEGIN XLD SIGNATURE")
        && english.to_ascii_uppercase().contains("END XLD SIGNATURE");
    if has_checksum {
        for (i, l) in lines.iter().enumerate() {
            cur.push(l);
            if i > 0 && is_session_delimiter(l) {
                pieces.push(std::mem::take(&mut cur));
            }
        }
    } else if has_xld_sig {
        let mut in_sig = false;
        for (i, l) in lines.iter().enumerate() {
            cur.push(l);
            let u = l.to_ascii_uppercase();
            if i > 0 && l.starts_with('-') && u.contains("BEGIN XLD SIGNATURE") {
                in_sig = true;
            }
            if in_sig && u.contains("END XLD SIGNATURE") {
                in_sig = false;
                pieces.push(std::mem::take(&mut cur));
            }
        }
    } else {
        // Pieces between "End of status report" lines, each line ending the piece before it; a piece holding the
        // CTDB plugin section is dropped whole.
        for (i, l) in lines.iter().enumerate() {
            if i > 0 && starts_with_ci(l, "End of status report") {
                if cur.iter().any(|x| has_ctdb(x)) {
                    cur.clear();
                }
                cur.push(l);
                pieces.push(std::mem::take(&mut cur));
                continue;
            }
            cur.push(l);
        }
        if cur.iter().any(|x| has_ctdb(x)) {
            cur.clear();
        }
    }
    if !cur.is_empty() {
        pieces.push(cur);
    }
    let mut out: Vec<String> = Vec::new();
    for p in pieces {
        let s = p.join("\n");
        let t = s.trim();
        if t.is_empty() || t.chars().all(|c| c == '-') {
            continue;
        }
        // A piece that is only a checksum line belongs to the session before it (a hand-translated log whose
        // checksum line lost its words; Logchecker counts it as a second, unrecognized log).
        if let Some(prev) = out.last_mut().filter(|_| !t.contains('\n') && is_session_delimiter(t)) {
            prev.push('\n');
            prev.push_str(&s);
            continue;
        }
        out.push(s);
    }
    out
}

fn has_xld_signature(t: &str) -> bool {
    let u = t.to_ascii_uppercase();
    u.find("-BEGIN XLD SIGNATURE").is_some_and(|b| u[b..].contains("END XLD SIGNATURE-"))
}

fn has_ctdb(l: &str) -> bool {
    lang::find_ci(l, "---- CUETools DB Plugin V", 0).is_some_and(|(i, n)| l.len() > i + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_lines() {
        assert!(is_checksum_line("==== Log checksum 988EFADE206779DAC2CCDD10 ====", true));
        assert!(!is_checksum_line("==== Контрольная сумма 988E ====", true));
        assert!(is_checksum_line("==== Kontrolni soucet 988E ====", false));
        assert!(!is_checksum_line("=== Log checksum 98 ===", true));
    }

    #[test]
    fn sessions_split_on_status_report() {
        let t = "EAC extraction logfile from x\n\nTrack  1\n  Copy OK\nEnd of status report\n\n---- CUETools DB Plugin V2.1.6\n\n[CTDB TOCID: x] found\n";
        let s = split_sessions(t, true);
        assert_eq!(s.len(), 1, "the CTDB section after the status report is dropped, as Logchecker does");
        assert!(s[0].ends_with("End of status report"));
        let t = "EAC extraction logfile from x\nTrack  1\nEnd of status report\n\n====  E8FB6FCD ====\n";
        assert_eq!(split_sessions(t, true).len(), 1, "a lone checksum line stays with its session");
        let t = "EAC extraction logfile from x\nTrack  1\nEnd of status report\nEAC extraction logfile from y\nTrack  1\nEnd of status report\n";
        assert_eq!(split_sessions(t, true).len(), 2);
    }
}
