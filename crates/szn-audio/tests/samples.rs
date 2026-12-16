//! The analyzer on the owner's sample rips, read in place (SZN_SAMPLES, default /workspace/sazanami/samples, with
//! `cd/` and `digital/` folders of ZIPs). Skipped with a message when the folder is missing. Run in release mode:
//!
//! `cargo test --release -p szn-audio --test samples -- --nocapture`
//!
//! For every FLAC member: pcm_id and orig are the same read from the ZIP and from an unpacked copy, the STREAMINFO
//! MD5 matches, the format is STREAMINFO's; for the CD rips, crc32 (or crc32_skip_zero) equals the EAC log's Copy
//! CRC and AccurateRip v1/v2 equal the log's values, with the first and last track taken from the log's TOC.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use szn_audio::Analyzer;
use szn_model::{AudioAnalyzer, CdTrackPosition, EmbeddedChecksum, FileRef, TrackSlice};

fn samples_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("SZN_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/samples".into()));
    if dir.join("cd").is_dir() || dir.join("digital").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipped: no sample folder at {} (set SZN_SAMPLES)", dir.display());
        None
    }
}

fn zips(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(rd) => rd.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "zip")).collect(),
        Err(_) => Vec::new(),
    };
    v.sort();
    v
}

/// What an EAC log says of each track.
#[derive(Default, Debug)]
struct LogTrack {
    copy_crc: Option<u32>,
    ar: Option<(u8, u32)>,
}

struct EacLog {
    tracks: BTreeMap<u32, LogTrack>,
    toc: Vec<u32>,
    nulls_used: Option<bool>,
}

fn log_text(data: &[u8]) -> String {
    if let Some(rest) = data.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(data).into_owned()
}

fn hex32(s: &str) -> Option<u32> {
    (s.len() == 8).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

fn is_time(s: &str) -> bool {
    let Some((m, rest)) = s.split_once(':') else { return false };
    let Some((sec, frac)) = rest.split_once('.') else { return false };
    [m, sec, frac].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_eac(text: &str) -> EacLog {
    let mut log = EacLog { tracks: BTreeMap::new(), toc: Vec::new(), nulls_used: None };
    let mut current: Option<u32> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Null samples used in CRC calculations") {
            let v = rest.trim_start_matches([' ', ':']).trim().to_ascii_lowercase();
            log.nulls_used = Some(v == "yes");
        }
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() >= 3
            && line.starts_with(' ')
            && is_time(cells[1])
            && let Ok(n) = cells[0].parse()
        {
            log.toc.push(n);
        }
        if let Some(n) = t.strip_prefix("Track").map(str::trim).and_then(|n| n.parse::<u32>().ok()) {
            current = Some(n);
            log.tracks.entry(n).or_default();
            continue;
        }
        let Some(n) = current else { continue };
        let entry = log.tracks.get_mut(&n).unwrap();
        if let Some(rest) = t.strip_prefix("Copy CRC ") {
            entry.copy_crc = hex32(rest.trim());
        }
        if t.starts_with("Accurately ripped") {
            let crc = t.split_once('[').and_then(|(_, r)| r.split_once(']')).and_then(|(h, _)| hex32(h));
            let ver = t.split_once("(AR v").and_then(|(_, r)| r.chars().next()).and_then(|c| c.to_digit(10));
            if let (Some(crc), Some(ver)) = (crc, ver) {
                entry.ar = Some((ver as u8, crc));
            }
        }
    }
    log
}

struct Job {
    zip: PathBuf,
    raw_name: Vec<u8>,
    cd: Option<(CdTrackPosition, LogTrack, Option<bool>)>,
}

#[derive(Default, Debug)]
struct Totals {
    tracks: u64,
    md5_ok: u64,
    zip_eq_file: u64,
    bits16: u64,
    bits24: u64,
    crc: u64,
    crc_ok: u64,
    ar1: u64,
    ar1_ok: u64,
    ar2: u64,
    ar2_ok: u64,
    failures: Vec<String>,
}

fn jobs(dir: &Path) -> Vec<Job> {
    let mut jobs = Vec::new();
    for (sub, is_cd) in [("cd", true), ("digital", false)] {
        for zip in zips(&dir.join(sub)) {
            let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
            let mut flacs = Vec::new();
            let mut log: Option<EacLog> = None;
            for i in 0..archive.len() {
                let mut f = archive.by_index(i).unwrap();
                let raw = f.name_raw().to_vec();
                let lower = String::from_utf8_lossy(&raw).to_lowercase();
                if lower.ends_with(".flac") {
                    flacs.push(raw);
                } else if is_cd && lower.ends_with(".log") {
                    let mut data = Vec::new();
                    f.read_to_end(&mut data).unwrap();
                    log = Some(parse_eac(&log_text(&data)));
                }
            }
            flacs.sort();
            let (first, last) = match &log {
                Some(l) if !l.toc.is_empty() => (*l.toc.iter().min().unwrap(), *l.toc.iter().max().unwrap()),
                Some(l) => (*l.tracks.keys().min().unwrap(), *l.tracks.keys().max().unwrap()),
                None => (1, flacs.len() as u32),
            };
            for (i, raw_name) in flacs.into_iter().enumerate() {
                let n = i as u32 + 1;
                let cd = is_cd.then(|| {
                    let l = log.as_mut().expect("CD rip without a log");
                    let pos = CdTrackPosition { first_audio: n == first, last_audio: n == last };
                    (pos, l.tracks.remove(&n).unwrap_or_default(), l.nulls_used)
                });
                jobs.push(Job { zip: zip.clone(), raw_name, cd });
            }
        }
    }
    jobs
}

/// Rate, channels and bits from the STREAMINFO of a FLAC file's first bytes.
fn streaminfo_format(head: &[u8]) -> (u32, u16, u16) {
    let b = &head[8..42];
    let rate = (u32::from(b[10]) << 12) | (u32::from(b[11]) << 4) | (u32::from(b[12]) >> 4);
    let channels = u16::from((b[12] >> 1) & 7) + 1;
    let bits = (u16::from(b[12] & 1) << 4 | u16::from(b[13] >> 4)) + 1;
    (rate, channels, bits)
}

fn run(a: &Analyzer, job: &Job, totals: &Mutex<Totals>) {
    let name = String::from_utf8_lossy(&job.raw_name).into_owned();
    let fail = |msg: String| totals.lock().unwrap().failures.push(format!("{name}: {msg}"));
    let slice = TrackSlice { start: 0, end: None, cd: job.cd.is_some(), ar_position: job.cd.as_ref().map(|c| c.0) };
    let member = FileRef::ZipMember { zip: job.zip.clone(), raw_name: job.raw_name.clone() };
    let from_zip = match a.analyze(&member, &[slice]) {
        Ok(f) => f,
        Err(e) => return fail(format!("from the ZIP: {e}")),
    };
    // An unpacked copy on local disk.
    let (mut archive, m) = szn_audio::source::find_member(&job.zip, &job.raw_name).unwrap();
    let index = m.index;
    let mut tmp = tempfile::NamedTempFile::new().unwrap();
    std::io::copy(&mut archive.by_index(index).unwrap(), tmp.as_file_mut()).unwrap();
    let mut head = vec![0u8; 42];
    std::fs::File::open(tmp.path()).unwrap().read_exact(&mut head).unwrap();
    let from_file = match a.analyze(&FileRef::Path(tmp.path().to_path_buf()), &[slice]) {
        Ok(f) => f,
        Err(e) => return fail(format!("unpacked: {e}")),
    };
    let mut t = totals.lock().unwrap();
    t.tracks += 1;
    let (z, f) = (&from_zip.tracks[0], &from_file.tracks[0]);
    if z == f && from_zip.orig == from_file.orig && from_zip.frames == from_file.frames {
        t.zip_eq_file += 1;
    } else {
        t.failures.push(format!("{name}: ZIP and unpacked differ"));
    }
    if from_zip.checksum == EmbeddedChecksum::Match && from_file.checksum == EmbeddedChecksum::Match {
        t.md5_ok += 1;
    } else {
        t.failures.push(format!("{name}: STREAMINFO MD5 {:?}", from_zip.checksum));
    }
    let (rate, channels, bits) = streaminfo_format(&head);
    if (z.format.rate, z.format.channels, z.format.bits) != (rate, channels, bits) {
        t.failures.push(format!("{name}: format {:?}, STREAMINFO {rate}/{bits}/{channels}", z.format));
    }
    match z.format.bits {
        16 => t.bits16 += 1,
        24 => t.bits24 += 1,
        b => t.failures.push(format!("{name}: {b} bits")),
    }
    if let Some((_, log, nulls_used)) = &job.cd {
        let Some(cd) = z.cd else {
            t.failures.push(format!("{name}: no CD values for {:?}", z.format));
            return;
        };
        if let Some(want) = log.copy_crc {
            let got = if *nulls_used == Some(false) { cd.crc32_skip_zero } else { cd.crc32 };
            t.crc += 1;
            if got == want {
                t.crc_ok += 1;
            } else {
                t.failures.push(format!("{name}: crc32 {got:08X}, log {want:08X}"));
            }
        }
        if let Some((ver, want)) = log.ar {
            let ar = cd.ar.unwrap();
            let got = if ver == 1 { ar.ar1 } else { ar.ar2 };
            let t = &mut *t;
            let (n, ok) = if ver == 1 { (&mut t.ar1, &mut t.ar1_ok) } else { (&mut t.ar2, &mut t.ar2_ok) };
            *n += 1;
            if got == want {
                *ok += 1;
            } else {
                let msg = format!("{name}: AR v{ver} {got:08X}, log {want:08X}");
                t.failures.push(msg);
            }
        }
    }
}

#[test]
fn sample_rips() {
    let Some(dir) = samples_dir() else { return };
    let jobs = jobs(&dir);
    let a = Analyzer::default();
    let totals = Mutex::new(Totals::default());
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(i) else { break };
                    run(&a, job, &totals);
                }
            });
        }
    });
    let t = totals.into_inner().unwrap();
    eprintln!(
        "tracks {}: ZIP = unpacked {}, MD5 {}, 16-bit {}, 24-bit {}; Copy CRC {}/{}, AR v1 {}/{}, AR v2 {}/{}",
        t.tracks, t.zip_eq_file, t.md5_ok, t.bits16, t.bits24, t.crc_ok, t.crc, t.ar1_ok, t.ar1, t.ar2_ok, t.ar2
    );
    for f in &t.failures {
        eprintln!("FAIL {f}");
    }
    assert!(t.failures.is_empty(), "{} failures", t.failures.len());
    assert_eq!(t.tracks as usize, jobs.len());
    assert!(t.tracks > 0);
}
