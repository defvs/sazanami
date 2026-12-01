//! EAC and XLD logs of a synthetic rip. The header (ripper version, date, drive and settings) is taken from a public
//! fixture log (`tests/fixtures/logs/ops`: EAC `en_2.log`, XLD `xld_perfect.log`) with the album line and the CRC and
//! gap settings replaced; the TOC, the track or range results and the summary are written for the rip. The template's
//! plugin sections and log checksum or signature are left out (they cannot be made for new content).

use std::io;

use crate::{Layout, Rip, RipSpec, RipTrack, accuraterip_ids, other};

/// The ripper whose log is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    /// Exact Audio Copy: UTF-16LE with a BOM, CRLF; a range log for images.
    Eac,
    /// X Lossless Decoder: UTF-8, LF.
    Xld,
}

const EAC_TEMPLATE: &[u8] = include_bytes!("../../../tests/fixtures/logs/ops/eac/originals/en_2.log");
const XLD_TEMPLATE: &[u8] = include_bytes!("../../../tests/fixtures/logs/ops/xld/originals/xld_perfect.log");

/// The log file's bytes.
pub(crate) fn log(kind: LogKind, spec: &RipSpec, rip: &Rip) -> io::Result<Vec<u8>> {
    if rip.leadout.is_none() || rip.disc.is_none() {
        return Err(other("logs are for CD rips"));
    }
    Ok(match kind {
        LogKind::Eac => {
            let text = eac(spec, rip).join("\r\n") + "\r\n";
            let mut out = vec![0xff, 0xfe];
            for u in text.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        LogKind::Xld => (xld(spec, rip)?.join("\n") + "\n").into_bytes(),
    })
}

/// The text of a UTF-16LE template, BOM and CRs removed.
fn utf16(b: &[u8]) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    String::from_utf16_lossy(&units).trim_start_matches('\u{feff}').replace('\r', "")
}

/// The template's lines before the TOC, with the album line (the first one after the `logfile from` line) replaced,
/// each `key : value` line passed through `edit` (`None` drops it), and trailing blank lines removed.
fn header(template: &str, album: &str, edit: impl Fn(&str, &str) -> Option<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut album_next = false;
    for line in template.lines() {
        if line.starts_with("TOC of the extracted CD") {
            break;
        }
        if line.contains("extraction logfile from") {
            album_next = true;
        } else if album_next && !line.trim().is_empty() {
            album_next = false;
            out.push(album.to_string());
            continue;
        }
        match line.split_once(':') {
            Some((key, _)) if !album_next => {
                if let Some(value) = edit(key.trim(), line) {
                    out.push(value);
                }
            }
            _ => out.push(line.to_string()),
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

/// `line` with the value after its first colon replaced.
fn set(line: &str, value: &str) -> String {
    let i = line.find(':').unwrap_or(line.len());
    format!("{}: {value}", &line[..i])
}

/// The TOC table, with times from `time`.
fn toc(rip: &Rip, time: fn(u64) -> String) -> Vec<String> {
    let leadout = u64::from(rip.leadout.unwrap_or(0));
    let mut out = vec![
        "     Track |   Start  |  Length  | Start sector | End sector ".to_string(),
        "    ---------------------------------------------------------".to_string(),
    ];
    for (i, t) in rip.toc.iter().enumerate() {
        let start = u64::from(t.lba);
        let end = rip.toc.get(i + 1).map_or(leadout, |n| u64::from(n.lba));
        out.push(format!(
            "{:>9}  | {:>8} | {:>8} | {:>9}    | {:>8}   ",
            t.n,
            time(start),
            time(end - start),
            start,
            end - 1
        ));
    }
    out
}

/// `m:ss.ff`, EAC's TOC times.
fn eac_time(s: u64) -> String {
    format!("{}:{:02}.{:02}", s / 4500, s / 75 % 60, s % 75)
}

/// `mm:ss:ff`, XLD's TOC and pre-gap times.
fn xld_time(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 4500, s / 75 % 60, s % 75)
}

/// `h:mm:ss.ff`, EAC's pre-gap lengths.
fn eac_gap(s: u64) -> String {
    format!("{}:{:02}:{:02}.{:02}", s / 270000, s / 4500 % 60, s / 75 % 60, s % 75)
}

/// The pre-gap of a track in sectors as rippers report it: track 1's includes the 2-second lead-in and the HTOA.
fn pregap(rip: &Rip, t: &RipTrack) -> u64 {
    if t.n == 1 { 150 + u64::from(rip.toc[0].lba) } else { t.gap }
}

fn crc(spec: &RipSpec, t: &RipTrack) -> u32 {
    let v = t.cd.expect("CD values");
    if spec.null_samples { v.crc32 } else { v.crc32_skip_zero }
}

fn ar2(t: &RipTrack) -> u32 {
    t.cd.and_then(|v| v.ar).map_or(0, |a| a.ar2)
}

fn ar1(t: &RipTrack) -> u32 {
    t.cd.and_then(|v| v.ar).map_or(0, |a| a.ar1)
}

/// EAC's peak level: percent of 32767, rounded down to 0.1.
fn eac_peak(peak: u32) -> String {
    let tenths = u64::from(peak) * 1000 / 32767;
    format!("{}.{} %", tenths / 10, tenths % 10)
}

fn eac(spec: &RipSpec, rip: &Rip) -> Vec<String> {
    let image = spec.layout == Layout::Image;
    let mut out = header(&utf16(EAC_TEMPLATE), &format!("{} / {}", spec.artist, spec.album), |key, line| match key {
        "Null samples used in CRC calculations" => Some(set(line, if spec.null_samples { "Yes" } else { "No" })),
        "Gap handling" if image => None,
        "Gap handling" => Some(set(line, "Appended to previous track")),
        _ => Some(line.to_string()),
    });
    out.extend(["".into(), "".into(), "TOC of the extracted CD".into(), "".into()]);
    out.extend(toc(rip, eac_time));
    out.extend(["".into(), "".into()]);
    let folder = format!("C:\\Rips\\{}\\", spec.stem());
    let numbered: Vec<&RipTrack> = rip.numbered().collect();
    let conf = spec.ar_confidence;
    if image {
        let disc = rip.disc.expect("disc values");
        let range_crc = if spec.null_samples { disc.crc32 } else { disc.crc32_skip_zero };
        let wav = format!("{folder}{}.wav", spec.stem());
        out.extend(["Range status and errors".into(), "".into(), "Selected range".into(), "".into()]);
        out.push(format!("     Filename {wav}"));
        out.push("".into());
        out.push(format!("     Peak level {}", eac_peak(rip.peak)));
        out.push("     Extraction speed 8.0 X".into());
        out.push("     Range quality 100.0 %".into());
        out.push(format!("     Test CRC {range_crc:08X}"));
        out.push(format!("     Copy CRC {range_crc:08X}"));
        out.push("     Copy OK".into());
        out.extend([
            "".into(),
            "No errors occurred".into(),
            "".into(),
            "".into(),
            "AccurateRip summary".into(),
            "".into(),
        ]);
        for t in &numbered {
            out.push(match conf {
                Some(c) => format!("Track {:>2}  accurately ripped (confidence {c})  [{:08X}]  (AR v2)", t.n, ar2(t)),
                None => format!("Track {:>2}  not present in database", t.n),
            });
        }
        out.push("".into());
        out.push(match conf {
            Some(_) => "All tracks accurately ripped".into(),
            None => "None of the tracks are present in the AccurateRip database".into(),
        });
        out.extend(["".into(), "End of status report".into()]);
        return out;
    }
    for t in &numbered {
        out.push(format!("Track {:>2}", t.n));
        out.push("".into());
        let stem = t.file.rsplit_once('.').map_or(t.file.as_str(), |(s, _)| s);
        out.push(format!("     Filename {folder}{stem}.wav"));
        out.push("".into());
        let gap = pregap(rip, t);
        if gap > 0 {
            out.push(format!("     Pre-gap length  {}", eac_gap(gap)));
            out.push("".into());
        }
        out.push(format!("     Peak level {}", eac_peak(t.peak)));
        out.push("     Extraction speed 8.0 X".into());
        out.push("     Track quality 100.0 %".into());
        out.push(format!("     Test CRC {:08X}", crc(spec, t)));
        out.push(format!("     Copy CRC {:08X}", crc(spec, t)));
        out.push(match conf {
            Some(c) => format!("     Accurately ripped (confidence {c})  [{:08X}]  (AR v2)", ar2(t)),
            None => "     Track not present in AccurateRip database".into(),
        });
        out.push("     Copy OK".into());
        out.push("".into());
    }
    out.push("".into());
    out.push(match conf {
        Some(_) => "All tracks accurately ripped".into(),
        None => "None of the tracks are present in the AccurateRip database".into(),
    });
    out.extend(["".into(), "No errors occurred".into(), "".into(), "End of status report".into()]);
    out
}

/// XLD's peak: a fraction of 32768 with 6 decimals.
fn xld_peak(peak: u32) -> String {
    format!("{:.6}", f64::from(peak) / 32768.0)
}

const XLD_STATS: [&str; 5] = [
    "    Statistics",
    "        Read error                           : 0",
    "        Jitter error (maybe fixed)           : 0",
    "        Retry sector count                   : 0",
    "        Damaged sector count                 : 0",
];

fn xld(spec: &RipSpec, rip: &Rip) -> io::Result<Vec<String>> {
    let Some(c) = spec.ar_confidence else {
        return Err(other("XLD logs are written for accurately ripped discs only"));
    };
    let htoa = rip.tracks.first().is_some_and(|t| t.n == 0);
    let text = String::from_utf8_lossy(XLD_TEMPLATE).replace('\r', "");
    let mut out = header(&text, &format!("{} / {}", spec.artist, spec.album), |key, line| match key {
        "Gap status" => Some(set(line, if htoa { "Analyzed, Appended (except HTOA)" } else { "Analyzed, Appended" })),
        _ => Some(line.to_string()),
    });
    out.extend(["".into(), "TOC of the extracted CD".into()]);
    out.extend(toc(rip, xld_time));
    out.push("".into());
    let (id1, id2, cddb) = accuraterip_ids(&rip.toc, rip.leadout.unwrap_or(0));
    out.push(format!("AccurateRip Summary (DiscID: {id1:08x}-{id2:08x}-{cddb:08x})"));
    let numbered: Vec<&RipTrack> = rip.numbered().collect();
    for t in &numbered {
        out.push(format!("    Track {:02} : OK (v1+v2, confidence {}/{})", t.n, 2 * c, 2 * c));
    }
    out.push("        ->All tracks accurately ripped.".into());
    out.push("".into());
    let folder = format!("/Users/rip/Music/{}/", spec.stem());
    out.push("All Tracks".into());
    if spec.layout == Layout::Image {
        let disc = rip.disc.expect("disc values");
        out.push(format!("    Filename : {folder}{}", rip.tracks[0].file));
        out.push(format!("    Peak                     : {}", xld_peak(rip.peak)));
        out.push(format!("    CRC32 hash (test run)    : {:08X}", disc.crc32));
        out.push(format!("    CRC32 hash               : {:08X}", disc.crc32));
        out.push(format!("    CRC32 hash (skip zero)   : {:08X}", disc.crc32_skip_zero));
    } else {
        out.push(format!("    Peak                     : {}", xld_peak(rip.peak)));
    }
    out.extend(XLD_STATS.iter().map(|s| s.to_string()));
    out.push("".into());
    for t in &numbered {
        let v = t.cd.expect("CD values");
        out.push(format!("Track {:02}", t.n));
        if spec.layout == Layout::Tracks {
            out.push(format!("    Filename : {folder}{}", t.file));
        }
        let gap = pregap(rip, t);
        if gap > 0 {
            out.push(format!("    Pre-gap length : {}", xld_time(gap)));
        }
        out.push("".into());
        out.push(format!("    Peak                     : {}", xld_peak(t.peak)));
        out.push(format!("    CRC32 hash (test run)    : {:08X}", v.crc32));
        out.push(format!("    CRC32 hash               : {:08X}", v.crc32));
        out.push(format!("    CRC32 hash (skip zero)   : {:08X}", v.crc32_skip_zero));
        out.push(format!("    AccurateRip v1 signature : {:08X}", ar1(t)));
        out.push(format!("    AccurateRip v2 signature : {:08X}", ar2(t)));
        out.push(format!("        ->Accurately ripped (v1+v2, confidence {c}+{c}/{})", 2 * c));
        out.extend(XLD_STATS.iter().map(|s| s.to_string()));
        out.push("".into());
    }
    out.extend(["No errors occurred".into(), "".into(), "End of status report".into()]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates() {
        let eac = header(&utf16(EAC_TEMPLATE), "A / B", |k, l| (k != "Gap handling").then(|| set(l, "X")));
        assert_eq!(eac[0], "Exact Audio Copy V1.3 from 2. September 2016");
        assert_eq!(eac[4], "A / B");
        assert!(eac.iter().any(|l| l == "Null samples used in CRC calculations       : X"));
        assert!(!eac.iter().any(|l| l.starts_with("Gap handling")));
        assert!(eac.last().unwrap().starts_with("Additional command line options : X"));
        let xld = header(&String::from_utf8_lossy(XLD_TEMPLATE), "A / B", |_, l| Some(l.to_string()));
        assert_eq!(xld[4], "A / B");
        assert!(xld.last().unwrap().starts_with("Gap status"));
        assert_eq!(eac_time(22817), "5:04.17");
        assert_eq!(xld_time(12282), "02:43:57");
        assert_eq!(eac_gap(150), "0:00:02.00");
        assert_eq!(eac_peak(32571), "99.4 %");
    }

    #[test]
    fn toc_rows() {
        let rip = Rip {
            dir: Default::default(),
            files: vec![],
            audio: vec![],
            cue: None,
            log: None,
            tracks: vec![],
            toc: vec![
                szn_model::TocEntry { n: 1, lba: 0, audio: true },
                szn_model::TocEntry { n: 2, lba: 22817, audio: true },
            ],
            leadout: Some(39730),
            disc: None,
            peak: 0,
        };
        let rows = toc(&rip, eac_time);
        assert_eq!(rows[2], "        1  |  0:00.00 |  5:04.17 |         0    |    22816   ");
        assert_eq!(rows[3], "        2  |  5:04.17 |  3:45.38 |     22817    |    39729   ");
    }
}
