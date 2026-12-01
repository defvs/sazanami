//! Parsing one session of an English EAC or XLD log (`\n` line ends).

use super::lang::find_ci;
use super::{ArResult, ArStatus, LogTrack, Ripper, Session, Settings, TocRow};

/// Parses one session's English text.
pub fn parse_session(text: String) -> Session {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut s = Session { text: String::new(), ..Session::default() };
    s.ripper = if lines.iter().any(|l| find_ci(l, "EAC extraction logfile from ", 0).is_some()) {
        Some(Ripper::Eac)
    } else if lines.iter().any(|l| find_ci(l, "XLD extraction logfile from ", 0).is_some()) {
        Some(Ripper::Xld)
    } else {
        None
    };
    s.version = version(&lines);
    s.settings = settings(&lines);
    s.mp3 = is_mp3(&s.settings);
    s.toc = lines.iter().filter_map(|l| toc_row(l)).collect();
    let xld =
        s.ripper == Some(Ripper::Xld) || s.version.as_deref().is_some_and(|v| v.chars().all(|c| c.is_ascii_digit()));
    s.range = is_range(&lines);
    s.tracks = if s.range && !xld { range_tracks(&lines) } else { track_sections(&lines) };
    s.ar_summary = lines.iter().filter_map(|l| summary_line(l)).collect();
    s.xld_disc_id = lines.iter().find_map(|l| xld_disc_id(l));
    s.text = text;
    s
}

fn version(lines: &[&str]) -> Option<String> {
    for l in lines {
        if let Some((i, n)) = find_ci(l, "Exact Audio Copy ", 0) {
            let rest = &l[i + n..];
            if let Some(f) = rfind_ci(rest, " from") {
                let v = rest[..f].trim_start_matches('V');
                if !v.is_empty() {
                    return Some(v.to_owned());
                }
            }
        }
        if let Some((i, n)) = find_ci(l, "X Lossless Decoder version ", 0) {
            let digits: String = l[i + n..].chars().take_while(char::is_ascii_digit).collect();
            if !digits.is_empty() {
                return Some(digits);
            }
        }
    }
    None
}

fn rfind_ci(hay: &str, needle: &str) -> Option<usize> {
    let mut last = None;
    let mut from = 0;
    while let Some((i, n)) = find_ci(hay, needle, from) {
        last = Some(i);
        from = i + n.max(1);
    }
    last
}

/// The value of the first line holding `label`, optional spaces, `:`, then the rest (trimmed).
pub(crate) fn field<'a>(lines: &[&'a str], label: &str) -> Option<&'a str> {
    lines.iter().find_map(|l| field_in(l, label))
}

pub(crate) fn field_in<'a>(l: &'a str, label: &str) -> Option<&'a str> {
    let mut from = 0;
    while let Some((i, n)) = find_ci(l, label, from) {
        let rest = l[i + n..].trim_start_matches(' ');
        if let Some(v) = rest.strip_prefix(':') {
            return Some(v.trim());
        }
        from = i + n;
    }
    None
}

fn yes_no(v: Option<&str>) -> Option<bool> {
    let v = v?.split_whitespace().next()?.to_ascii_lowercase();
    match v.as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn settings(lines: &[&str]) -> Settings {
    let mut s = Settings {
        drive: field(lines, "Used drive").map(str::to_owned),
        media_type: field(lines, "Media type").map(str::to_owned),
        read_mode: field(lines, "Read mode").and_then(|v| {
            let w: String = v.chars().take_while(char::is_ascii_alphabetic).collect();
            (!w.is_empty()).then_some(w)
        }),
        ripper_mode: field(lines, "Ripper mode").map(str::to_owned),
        accurate_stream: yes_no(field(lines, "Utilize accurate stream")),
        defeat_cache: yes_no(field(lines, "Defeat audio cache")),
        c2: yes_no(field(lines, "Make use of C2 pointers")),
        read_offset: field(lines, "Read offset correction").and_then(int),
        combined_offset: field(lines, "Combined read/write offset correction").and_then(int),
        overread: yes_no(field(lines, "Overread into Lead-In and Lead-Out")),
        fill_silence: yes_no(field(lines, "Fill up missing offset samples with silence")),
        delete_silence: lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "Delete leading and trailing silent blocks", 0)?;
            yes_no(l[i + n..].split_once(':').map(|(_, v)| v.trim()))
        }),
        null_samples: yes_no(field(lines, "Null samples used in CRC calculations")),
        normalize: field(lines, "Normalize to").map(str::to_owned),
        gap_handling: field(lines, "Gap handling").or_else(|| field(lines, "Gap status")).map(str::to_owned),
        output_format: field(lines, "Used output format").map(str::to_owned),
        compressor: field(lines, "Command line compressor").map(str::to_owned),
        id3: yes_no(field(lines, "Add ID3 tag")),
        max_retry: field(lines, "Max retry count").and_then(|v| v.parse().ok()),
    };
    // XLD "Disable audio cache : OK ..." / "YES".
    if s.defeat_cache.is_none()
        && let Some(v) = field(lines, "Disable audio cache")
    {
        s.defeat_cache = Some(v.starts_with("OK") || v.starts_with("YES"));
    }
    // EAC before 0.99: "Read mode : Secure with NO C2, accurate stream, disable cache".
    if s.c2.is_none() {
        s.c2 = lines.iter().find_map(|l| {
            let (i, n) = find_ci(l, "with ", 0).filter(|&(i, n)| {
                let r = &l[i + n..];
                r.starts_with("C2") || r.to_ascii_uppercase().starts_with("NO C2")
            })?;
            Some(!l[i + n..].to_ascii_uppercase().starts_with("NO "))
        });
    }
    if s.accurate_stream.is_none() {
        s.accurate_stream = pre99_flag(lines, ", ", "accurate stream");
    }
    if s.defeat_cache.is_none() {
        s.defeat_cache = pre99_flag(lines, " ", "disable cache");
    }
    s
}

/// `<lead>(NO )?<what>`: Some(true) without NO, Some(false) with it.
fn pre99_flag(lines: &[&str], lead: &str, what: &str) -> Option<bool> {
    for l in lines {
        if let Some((i, _)) = find_ci(l, what, 0) {
            let before = &l[..i];
            if before.to_ascii_uppercase().ends_with(&format!("{lead}NO ")) {
                return Some(false);
            }
            if before.ends_with(lead) {
                return Some(true);
            }
        }
    }
    None
}

fn int(v: &str) -> Option<i32> {
    let t: String = v
        .chars()
        .enumerate()
        .take_while(|&(i, c)| c.is_ascii_digit() || (i == 0 && (c == '+' || c == '-')))
        .map(|(_, c)| c)
        .collect();
    t.trim_start_matches('+').parse().ok()
}

fn is_mp3(s: &Settings) -> bool {
    let fmt = s.output_format.as_deref().is_some_and(|f| {
        let u = f.to_ascii_uppercase();
        u.ends_with("MP3") || u.contains(" MP3")
    });
    let comp = s.compressor.as_deref().is_some_and(|c| {
        let l = c.to_ascii_lowercase();
        l.contains("mp3.exe") || l.contains("lame.exe")
    });
    fmt || comp
}

/// A TOC table row: `n | start | length | start sector | end sector`.
fn toc_row(l: &str) -> Option<TocRow> {
    let f: Vec<&str> = l.split('|').map(str::trim).collect();
    if f.len() != 5 {
        return None;
    }
    let num = |s: &str| {
        (!s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u32>().ok())
            .flatten()
    };
    let time = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b':' || b == b'.');
    if f[0].len() > 3 || !time(f[1]) || !time(f[2]) {
        return None;
    }
    let (n, start, end) = (num(f[0])?, num(f[3])?, num(f[4])?);
    Some(TocRow { n, start, end })
}

fn is_range(lines: &[&str]) -> bool {
    lines.iter().enumerate().skip(1).any(|(_, l)| {
        let t = l.trim_start_matches(' ');
        starts_ci(t, "Selected range") || starts_ci(t, "Range status and errors")
    }) || lines.windows(2).any(|w| {
        starts_ci(w[0], "All Tracks")
            && w[0][10..].trim().is_empty()
            && starts_ci(w[1].trim_start_matches(' '), "Filename")
    })
}

pub(crate) fn starts_ci(s: &str, p: &str) -> bool {
    s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p)
}

/// `Track <spaces><1-3 digits>` at the start of a line: the track number's digits.
pub(crate) fn track_header(l: &str) -> Option<&str> {
    if !starts_ci(l, "Track") {
        return None;
    }
    let rest = &l[5..];
    let digits = rest.trim_start_matches(' ');
    if digits.len() == rest.len() {
        return None;
    }
    let n = digits.bytes().take_while(u8::is_ascii_digit).count().min(3);
    (n > 0).then(|| &digits[..n])
}

const LOG_ENDS: [&str; 7] = [
    "None of the tracks are present in the AccurateRip database",
    "No errors occurred",
    "All tracks accurately ripped",
    "No tracks could be verified as accurate",
    "track(s) not present in the AccurateRip database",
    "End of status report",
    "There were errors",
];

/// Logchecker's test for a line that belongs to a track section: whitespace, a space, then a letter.
pub(crate) fn indented_text(l: &str) -> bool {
    let b = l.as_bytes();
    (0..b.len().saturating_sub(2))
        .any(|i| (b[i] == b' ' || b[i] == b'\t') && b[i + 1] == b' ' && b[i + 2].is_ascii_alphabetic())
}

/// The track listing as Logchecker cuts it: from the first `Track N` line (not the first line) to the last indented
/// line, stopping before a closing status line. Returns line indices `[start, end)`.
pub(crate) fn track_listing(lines: &[&str]) -> Option<(usize, usize)> {
    let start = (1..lines.len()).find(|&i| track_header(lines[i]).is_some())?;
    let mut i = lines.len() as isize - 1;
    while i >= start as isize {
        let l = lines[i as usize];
        if LOG_ENDS.iter().any(|e| l.ends_with(e)) {
            i -= 1;
            break;
        }
        if indented_text(l) {
            break;
        }
        i -= 1;
    }
    let end = (i + 1).max(start as isize) as usize;
    Some((start, end))
}

fn track_sections(lines: &[&str]) -> Vec<LogTrack> {
    let Some((start, end)) = track_listing(lines) else { return Vec::new() };
    let mut out = Vec::new();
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
        let mut t = track_body(&lines[i + 1..j]);
        t.n = num.parse().ok();
        t.line = i as u32 + 1;
        out.push(t);
        i = j;
    }
    out
}

fn range_tracks(lines: &[&str]) -> Vec<LogTrack> {
    let Some(start) = (1..lines.len()).find(|&i| {
        let t = lines[i].trim_start_matches(' ');
        starts_ci(t, "Filename") && t[8..].starts_with(' ')
    }) else {
        return Vec::new();
    };
    let mut t = track_body(&lines[start..]);
    t.n = None;
    t.line = start as u32 + 1;
    vec![t]
}

fn hex8(s: &str) -> Option<u32> {
    let h = s.trim().get(..8)?;
    if h.bytes().all(|b| b.is_ascii_hexdigit()) { u32::from_str_radix(h, 16).ok() } else { None }
}

/// `h:mm:ss.ff` (EAC) or `mm:ss:ff` (XLD) in sectors.
fn msf(v: &str) -> Option<u32> {
    let parts: Vec<&str> = v.trim().split([':', '.']).collect();
    let nums: Vec<u64> = parts.iter().map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let s = match nums[..] {
        [h, m, s, f] => ((h.checked_mul(60)? + m).checked_mul(60)? + s).checked_mul(75)?.checked_add(f)?,
        [m, s, f] => (m.checked_mul(60)? + s).checked_mul(75)?.checked_add(f)?,
        _ => return None,
    };
    u32::try_from(s).ok()
}

fn track_body(body: &[&str]) -> LogTrack {
    let mut t = LogTrack::default();
    let mut xld_sig: [Option<u32>; 3] = [None; 3]; // unversioned, v1, v2
    let mut xld_result = false;
    for l in body {
        let tl = l.trim();
        if starts_ci(tl, "Filename") {
            let rest = tl[8..].trim_start();
            let rest = rest.strip_prefix(':').map_or(rest, str::trim_start);
            if t.filename.is_none() && !rest.is_empty() {
                t.filename = Some(rest.to_owned());
            }
        } else if let Some(v) = field_in(tl, "Pre-gap length").or_else(|| strip_ci(tl, "Pre-gap length")) {
            t.pregap = msf(v);
        } else if let Some(v) = strip_ci(tl, "Test CRC ") {
            t.test_crc = hex8(v);
        } else if let Some(v) = strip_ci(tl, "Copy CRC ") {
            t.copy_crc = hex8(v);
        } else if let Some(v) = field_in(tl, "CRC32 hash (test run)") {
            t.test_crc = hex8(v);
        } else if let Some(v) = field_in(tl, "CRC32 hash (skip zero)") {
            t.crc_skip_zero = hex8(v);
        } else if starts_ci(tl, "CRC32 hash ") || starts_ci(tl, "CRC32 hash:") {
            if let Some(v) = field_in(tl, "CRC32 hash") {
                t.copy_crc = hex8(v);
            }
        } else if let Some(v) = field_in(tl, "AccurateRip v1 signature") {
            xld_sig[1] = hex8(v);
        } else if let Some(v) = field_in(tl, "AccurateRip v2 signature") {
            xld_sig[2] = hex8(v);
        } else if let Some(v) = field_in(tl, "AccurateRip signature") {
            xld_sig[0] = hex8(v);
        } else if let Some(r) = tl.strip_prefix("->") {
            xld_result = true;
            t.ar.extend(xld_ar(r, xld_sig));
        } else if let Some(r) = eac_ar(tl) {
            t.ar.push(r);
        } else if starts_ci(tl, "Copy OK") {
            t.copy_ok = true;
        } else if find_ci(tl, "Copy aborted", 0).is_some() {
            t.aborted = true;
            t.errors.push(tl.to_owned());
        } else if [
            "Suspicious position",
            "Timing problem",
            "Missing samples",
            "File write error",
            "List of suspicious positions",
        ]
        .iter()
        .any(|p| find_ci(tl, p, 0).is_some())
        {
            t.errors.push(tl.to_owned());
        } else if let Some(v) =
            ["Read error", "Skipped (treated as error)", "Inconsistency in error sectors", "Damaged sector count"]
                .iter()
                .find_map(|p| field_in(tl, p).filter(|_| starts_ci(tl, p)))
            && v.parse::<u32>().is_ok_and(|n| n > 0)
        {
            t.errors.push(tl.to_owned());
        }
    }
    if !xld_result {
        // Signatures without a result line: AccurateRip was not queried.
        for (v, s) in [(None, xld_sig[0]), (Some(1), xld_sig[1]), (Some(2), xld_sig[2])] {
            if s.is_some() {
                t.ar.push(ArResult { version: v, crc: s, status: ArStatus::Unchecked });
            }
        }
    }
    t
}

fn strip_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    starts_ci(s, p).then(|| &s[p.len()..])
}

/// `(confidence N)`, `[XXXXXXXX]` and `(AR vN)` parts of an EAC AccurateRip line.
fn eac_ar(tl: &str) -> Option<ArResult> {
    let lower = tl.to_ascii_lowercase();
    let version = if lower.contains("(ar v2)") {
        Some(2)
    } else if lower.contains("(ar v1)") {
        Some(1)
    } else {
        None
    };
    let brackets: Vec<u32> = tl.split('[').skip(1).filter_map(|p| p.split(']').next().and_then(hex8)).collect();
    let confidence =
        lower.find("(confidence ").and_then(|i| lower[i + 12..].split(')').next()?.trim().parse::<u32>().ok());
    if lower.starts_with("accurately ripped") {
        Some(ArResult {
            version,
            crc: brackets.first().copied(),
            status: ArStatus::Accurate { confidence: confidence?, total: None },
        })
    } else if lower.starts_with("cannot be verified as accurate") {
        Some(ArResult {
            version,
            crc: brackets.first().copied(),
            status: ArStatus::Mismatch { db_crc: brackets.get(1).copied(), confidence },
        })
    } else if lower.starts_with("track not present in accuraterip database") {
        Some(ArResult { version, crc: None, status: ArStatus::NotPresent })
    } else {
        None
    }
}

/// XLD result line after `->`, with the signatures printed before it (unversioned, v1, v2).
fn xld_ar(r: &str, sig: [Option<u32>; 3]) -> Vec<ArResult> {
    let lower = r.to_ascii_lowercase();
    let not_present = lower.contains("not present");
    let accurate = lower.starts_with("accurately ripped");
    // "(v1+v2, confidence 12+17/50)", "(v2, confidence 17/50)", "(AR2, confidence 7)".
    let inner = lower.split_once('(').and_then(|(_, x)| x.split(')').next()).unwrap_or("");
    let (which, conf) =
        inner.split_once("confidence").map_or((inner, ""), |(a, b)| (a.trim().trim_end_matches(','), b.trim()));
    let (confs, total) = conf.split_once('/').map_or((conf, None), |(c, t)| (c, t.trim().parse::<u32>().ok()));
    let confs: Vec<u32> = confs.split('+').filter_map(|c| c.trim().parse().ok()).collect();
    let mut out = Vec::new();
    let status_for = |idx: Option<usize>| -> ArStatus {
        if not_present {
            ArStatus::NotPresent
        } else if let (true, Some(i)) = (accurate, idx) {
            ArStatus::Accurate { confidence: confs.get(i).copied().unwrap_or(0), total }
        } else {
            ArStatus::Mismatch { db_crc: None, confidence: None }
        }
    };
    if sig[1].is_some() || sig[2].is_some() {
        let parts: Vec<&str> = which.split('+').map(str::trim).collect();
        for (v, s) in [(1u8, sig[1]), (2u8, sig[2])] {
            if s.is_none() {
                continue;
            }
            let idx = parts.iter().position(|p| *p == format!("v{v}"));
            out.push(ArResult { version: Some(v), crc: s, status: status_for(idx) });
        }
    } else if sig[0].is_some() || not_present || accurate {
        out.push(ArResult { version: None, crc: sig[0], status: status_for(Some(0)) });
    }
    out
}

/// An EAC range-rip AccurateRip summary line: `Track  3  accurately ripped (confidence 5)  [CRC]  (AR v2)`.
fn summary_line(l: &str) -> Option<(u32, ArResult)> {
    let num = track_header(l)?;
    let rest = l[l.find(num)? + num.len()..].trim();
    let lower = rest.to_ascii_lowercase();
    let r = if lower.starts_with("accurately ripped") || lower.starts_with("cannot be verified") {
        let mut x = rest.to_owned();
        x[..1].make_ascii_uppercase();
        eac_ar(&x)?
    } else if lower.starts_with("not present in database") {
        ArResult { version: None, crc: None, status: ArStatus::NotPresent }
    } else {
        return None;
    };
    Some((num.parse().ok()?, r))
}

/// `AccurateRip Summary (DiscID: 001fcbda-01800a88-e40d7a10)`.
fn xld_disc_id(l: &str) -> Option<[u32; 3]> {
    let (i, n) = find_ci(l, "(DiscID: ", 0)?;
    let ids: Vec<u32> = l[i + n..]
        .split(')')
        .next()?
        .split('-')
        .map(|h| u32::from_str_radix(h.trim(), 16).ok())
        .collect::<Option<_>>()?;
    ids.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces() {
        assert_eq!(msf("0:00:02.00"), Some(150));
        assert_eq!(msf("00:02:35"), Some(185));
        assert_eq!(
            toc_row("        2  |  5:04.17 |  3:45.38 |     22817    |    39729   "),
            Some(TocRow { n: 2, start: 22817, end: 39729 })
        );
        assert_eq!(toc_row("        1  |    306   |    294   |      8     "), None);
        assert_eq!(track_header("Track 12"), Some("12"));
        assert_eq!(track_header("Track  1"), Some("1"));
        assert_eq!(track_header("Track | CTDB Status"), None);
        let r = eac_ar(
            "Cannot be verified as accurate (confidence 2)  [D6F8E8B3], AccurateRip returned [3C9F5AA5]  (AR v2)",
        )
        .unwrap();
        assert_eq!(
            r,
            ArResult {
                version: Some(2),
                crc: Some(0xD6F8E8B3),
                status: ArStatus::Mismatch { db_crc: Some(0x3C9F5AA5), confidence: Some(2) }
            }
        );
        let r = xld_ar("Accurately ripped (v2, confidence 17/50)", [None, Some(1), Some(2)]);
        assert_eq!(r[0].status, ArStatus::Mismatch { db_crc: None, confidence: None });
        assert_eq!(r[1].status, ArStatus::Accurate { confidence: 17, total: Some(50) });
        assert_eq!(
            xld_disc_id("AccurateRip Summary (DiscID: 001fcbda-01800a88-e40d7a10)"),
            Some([0x001fcbda, 0x01800a88, 0xe40d7a10])
        );
        let (n, r) = summary_line("Track  3  accurately ripped (confidence 5)  [ABCDEF12]  (AR v2)").unwrap();
        assert_eq!((n, r.crc, r.version), (3, Some(0xABCDEF12), Some(2)));
    }
}
