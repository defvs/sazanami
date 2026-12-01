//! Synthetic EAC and XLD logs and cue sheets for the tests, in the layout of the OPS fixture logs.
#![allow(dead_code)]

pub mod fake;

use std::fmt::Write;
use std::path::PathBuf;

/// One track of a synthetic log.
#[derive(Clone, Debug, Default)]
pub struct LogTrack {
    pub n: u32,
    /// EAC Copy CRC / XLD CRC32 hash.
    pub crc: u32,
    /// XLD CRC32 hash (skip zero).
    pub crc_skip_zero: Option<u32>,
    /// AccurateRip CRCs: (version, crc); EAC prints the first, XLD all.
    pub ar: Vec<(u8, u32)>,
}

/// TOC rows (n, start, end inclusive) for TOC entries and a lead-out, the way EAC lists them: each track ends where
/// the next starts, the last audio track before a data track in a second session 11400 sectors earlier.
pub fn rows(entries: &[(u32, u32, bool)], leadout: u32) -> Vec<(u32, u32, u32)> {
    let mut out = Vec::new();
    for (i, &(n, lba, audio)) in entries.iter().enumerate() {
        let end = match entries.get(i + 1) {
            None => leadout - 1,
            Some(&(_, next, next_audio)) if audio && !next_audio && i + 1 == entries.len() - 1 => next - 11400 - 1,
            Some(&(_, next, _)) => next - 1,
        };
        out.push((n, lba, end));
    }
    out
}

fn msf_eac(sectors: u32) -> String {
    let (m, s, f) = (sectors / 4500, sectors / 75 % 60, sectors % 75);
    format!("{m}:{s:02}.{f:02}")
}

fn msf_xld(sectors: u32) -> String {
    let (m, s, f) = (sectors / 4500, sectors / 75 % 60, sectors % 75);
    format!("{m:02}:{s:02}:{f:02}")
}

/// An English EAC 1.6 log, UTF-16LE with a byte order mark as EAC writes it. `range` makes it a range (image) rip
/// whose Copy CRC is `range` and whose AccurateRip results are in a summary.
pub fn eac_log(toc: &[(u32, u32, u32)], tracks: &[LogTrack], null_samples: bool, range: Option<u32>) -> Vec<u8> {
    let mut s = String::new();
    s.push_str("Exact Audio Copy V1.6 from 23. October 2020\r\n\r\nEAC extraction logfile from 1. December 2026, 12:00\r\n\r\n");
    s.push_str("Test Artist / Test Album\r\n\r\n");
    s.push_str("Used drive  : TEST    DRIVE   Adapter: 0  ID: 0\r\n\r\n");
    s.push_str("Read mode               : Secure\r\nUtilize accurate stream : Yes\r\nDefeat audio cache      : Yes\r\nMake use of C2 pointers : No\r\n\r\n");
    s.push_str(
        "Read offset correction                      : 6\r\nOverread into Lead-In and Lead-Out          : No\r\n",
    );
    s.push_str(
        "Fill up missing offset samples with silence : Yes\r\nDelete leading and trailing silent blocks   : No\r\n",
    );
    let _ = write!(s, "Null samples used in CRC calculations       : {}\r\n", if null_samples { "Yes" } else { "No" });
    s.push_str("Used interface                              : Native Win32 interface for Win NT & 2000\r\n");
    s.push_str("Gap handling                                : Appended to previous track\r\n\r\n");
    s.push_str(
        "Used output format              : User Defined Encoder\r\nSelected bitrate                : 1024 kBit/s\r\n",
    );
    s.push_str("Quality                         : High\r\nAdd ID3 tag                     : No\r\n");
    s.push_str("Command line compressor         : C:\\Program Files\\Exact Audio Copy\\Flac\\flac.exe\r\n");
    s.push_str("Additional command line options : -8 %source% -o %dest%\r\n\r\n\r\n");
    s.push_str("TOC of the extracted CD\r\n\r\n     Track |   Start  |  Length  | Start sector | End sector \r\n");
    s.push_str("    ---------------------------------------------------------\r\n");
    for &(n, a, b) in toc {
        let _ =
            write!(s, "      {n:>2}  | {:>8} | {:>8} |    {a:>6}    |   {b:>6}   \r\n", msf_eac(a), msf_eac(b + 1 - a));
    }
    s.push_str("\r\n\r\n");
    let ar_line = |v: u8, c: u32| format!("Accurately ripped (confidence 5)  [{c:08X}]  (AR v{v})");
    match range {
        Some(crc) => {
            s.push_str("Range status and errors\r\n\r\nSelected range\r\n\r\n     Filename C:\\rip\\Range.wav\r\n\r\n");
            s.push_str("     Peak level 100.0 %\r\n     Extraction speed 1.0 X\r\n     Range quality 100.0 %\r\n");
            let _ = write!(
                s,
                "     Test CRC {crc:08X}\r\n     Copy CRC {crc:08X}\r\n     Copy OK\r\n\r\nNo errors occurred\r\n\r\n"
            );
            s.push_str("AccurateRip summary\r\n\r\n");
            for t in tracks {
                if let Some(&(v, c)) = t.ar.first() {
                    let _ =
                        write!(s, "Track {:>2}  {}\r\n", t.n, ar_line(v, c).replacen("Accurately", "accurately", 1));
                }
            }
            s.push_str("\r\nAll tracks accurately ripped\r\n\r\n");
        }
        None => {
            for t in tracks {
                let _ = write!(s, "Track {:>2}\r\n\r\n     Filename C:\\rip\\{:02} - Track.wav\r\n\r\n", t.n, t.n);
                s.push_str("     Peak level 100.0 %\r\n     Extraction speed 1.0 X\r\n     Track quality 100.0 %\r\n");
                let _ = write!(s, "     Test CRC {:08X}\r\n     Copy CRC {:08X}\r\n", t.crc, t.crc);
                match t.ar.first() {
                    Some(&(v, c)) => {
                        let _ = write!(s, "     {}\r\n", ar_line(v, c));
                    }
                    None => s.push_str("     Track not present in AccurateRip database\r\n"),
                }
                s.push_str("     Copy OK\r\n\r\n");
            }
            s.push_str("No errors occurred\r\n\r\n");
        }
    }
    s.push_str("End of status report\r\n\r\n");
    let mut out = vec![0xFF, 0xFE];
    out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// An XLD log (UTF-8).
pub fn xld_log(toc: &[(u32, u32, u32)], tracks: &[LogTrack]) -> Vec<u8> {
    let mut s = String::new();
    s.push_str(
        "X Lossless Decoder version 20230627 (156.2)\n\nXLD extraction logfile from 2026-12-01 12:00:00 +0000\n\n",
    );
    s.push_str("Test Artist / Test Album\n\nUsed drive : TEST DRIVE (revision 1.00)\nMedia type : Pressed CD\n\n");
    s.push_str(
        "Ripper mode             : XLD Secure Ripper\nDisable audio cache     : OK\nMake use of C2 pointers : NO\n",
    );
    s.push_str(
        "Read offset correction  : 6\nMax retry count         : 20\nGap status              : Analyzed, Appended\n\n",
    );
    s.push_str("TOC of the extracted CD\n     Track |   Start  |  Length  | Start sector | End sector \n");
    s.push_str("    ---------------------------------------------------------\n");
    for &(n, a, b) in toc {
        let _ = writeln!(s, "       {n:>2}  | {} | {} |    {a:>6}    |   {b:>6}   ", msf_xld(a), msf_xld(b + 1 - a));
    }
    s.push_str("\nAccurateRip Summary\n");
    for t in tracks {
        let _ = writeln!(s, "    Track {:02} : OK (v1+v2, confidence 5+5/10)", t.n);
    }
    s.push_str("        ->All tracks accurately ripped.\n\n");
    for t in tracks {
        let _ = writeln!(s, "Track {:02}\n    Filename : /Users/test/Music/{:02} Track.flac\n", t.n, t.n);
        let _ =
            writeln!(s, "    CRC32 hash (test run)    : {:08X}\n    CRC32 hash               : {:08X}", t.crc, t.crc);
        if let Some(z) = t.crc_skip_zero {
            let _ = writeln!(s, "    CRC32 hash (skip zero)   : {z:08X}");
        }
        for &(v, c) in &t.ar {
            let _ = writeln!(s, "    AccurateRip v{v} signature : {c:08X}");
        }
        s.push_str("        ->Accurately ripped (v1+v2, confidence 5+5/10)\n");
        s.push_str("    Statistics\n        Read error                           : 0\n        Jitter error (maybe fixed)           : 0\n");
        s.push_str(
            "        Retry sector count                   : 0\n        Damaged sector count                 : 0\n\n",
        );
    }
    s.push_str("No errors occurred\n\nEnd of status report\n");
    s.into_bytes()
}

/// The owner's sample folder, or `None` (with a message) when it is missing.
pub fn samples() -> Option<PathBuf> {
    let p = PathBuf::from("/workspace/sazanami/samples");
    if p.join("cd").is_dir() {
        Some(p)
    } else {
        eprintln!("skipped: the owner's samples are not at {}", p.display());
        None
    }
}

/// The members of a ZIP whose names end with `suffix`, as (name, bytes).
pub fn zip_members(zip: &std::path::Path, suffix: &str) -> Vec<(String, Vec<u8>)> {
    use std::io::Read;
    let mut a = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    let mut out = Vec::new();
    for i in 0..a.len() {
        let mut f = a.by_index(i).unwrap();
        let name = f.name().unwrap().into_owned();
        if name.to_lowercase().ends_with(suffix) {
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            out.push((name, b));
        }
    }
    out
}

/// The names of a ZIP's members ending with `suffix`.
pub fn zip_names(zip: &std::path::Path, suffix: &str) -> Vec<String> {
    let a = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
    a.file_names().map(|n| n.unwrap().into_owned()).filter(|n| n.to_lowercase().ends_with(suffix)).collect()
}

/// The sample ZIPs of `cd/` or `digital/`, sorted.
pub fn sample_zips(samples: &std::path::Path, kind: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(samples.join(kind))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .collect();
    v.sort();
    v
}
