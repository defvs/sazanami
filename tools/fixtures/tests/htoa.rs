//! Track rips with a hidden track one audio (HTOA) in its own file, through szn-rip's importer with szn-audio's
//! analyzer, each from its folder and from a ZIP with a top folder: the HTOA's file is track 0 whether it is numbered
//! by the cue, the log's file names, its tag or the files' order; its CRCs bind to a log that gives them; a file that
//! holds only a later track's pre-gap, or track 1's pre-gap on a disc without an HTOA, is no track 0 and blocks
//! signing. Only WAV and this workspace's FLAC encoder are used, so no tool is needed.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::fs;
use std::path::Path;

use szn_fixtures::{Codec, LogKind, Rip, RipSpec, SECTOR, Signal, msf, render, sample_disc, wav, write_rip, zip_dir};
use szn_model::draft::{FindingKind, ReleaseDraft, ReviewFinding, Severity};
use szn_model::release::ReleaseKind;
use szn_model::{PcmFormat, PcmId};
use szn_rip::import::import;

fn analyzer(tmp: &Path) -> szn_audio::Analyzer {
    szn_audio::Analyzer::new(szn_audio::AudioConfig {
        temp_dir: tmp.to_path_buf(),
        ..szn_audio::AudioConfig::default()
    })
}

/// The sample disc (an HTOA and three tracks, track 2 with a pre-gap) as a track rip.
fn spec(codec: Codec, log: LogKind, cue: bool) -> RipSpec {
    let mut s = sample_disc();
    (s.codec, s.log, s.cue) = (codec, Some(log), cue);
    s
}

/// Imports the rip in `tmp/<name>` from its folder and from a ZIP of it with a top folder.
fn import_both(tmp: &Path, name: &str) -> Vec<(String, ReleaseDraft)> {
    let dir = tmp.join(name);
    let zip = tmp.join(format!("{name}.zip"));
    zip_dir(&dir, &zip, Some(name)).unwrap();
    [dir, zip]
        .iter()
        .map(|p| {
            let what = format!("{name} from {}", p.display());
            let d = import(p, &analyzer(tmp)).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(d.release.kind, ReleaseKind::Cd, "{what}: {:#?}", d.findings);
            (what, d)
        })
        .collect()
}

fn tracks(d: &ReleaseDraft) -> Vec<(u32, PcmId)> {
    d.release.discs[0].tracks.iter().map(|t| (t.n, t.pcm_id)).collect()
}

fn want(rip: &Rip) -> Vec<(u32, PcmId)> {
    rip.tracks.iter().map(|t| (u32::from(t.n), t.pcm_id.unwrap())).collect()
}

fn find<'a>(d: &'a ReleaseDraft, severity: Severity, text: &str) -> Option<&'a ReviewFinding> {
    d.findings.iter().find(|f| f.severity == severity && f.message.contains(text))
}

/// The number of values the log matched, from the importer's summary finding.
fn matched(d: &ReleaseDraft) -> usize {
    let f = find(d, Severity::Info, "The log matches the audio (").unwrap_or_else(|| panic!("{:#?}", d.findings));
    let n = f.message.split('(').nth(1).unwrap().split(' ').next().unwrap();
    n.parse().unwrap()
}

/// Renames the rip's audio files, in disc order.
fn rename(rip: &Rip, names: &[String]) {
    for (old, new) in rip.audio.iter().zip(names) {
        fs::rename(rip.dir.join(old), rip.dir.join(new)).unwrap();
    }
}

/// A clean import: nothing blocks, the log matches with no warning, the tracks are the rip's with track 0 first and
/// its CRCs (no AccurateRip values) in the record.
fn clean(what: &str, d: &ReleaseDraft, rip: &Rip) {
    assert!(!d.blocked(), "{what}: {:#?}", d.findings);
    let warned = |f: &ReviewFinding| f.kind == FindingKind::LogMismatch && f.severity == Severity::Warning;
    assert!(!d.findings.iter().any(warned), "{what}: {:#?}", d.findings);
    assert!(matched(d) > 0, "{what}");
    assert_eq!(tracks(d), want(rip), "{what}: tracks");
    let (t0, r0) = (&d.release.discs[0].tracks[0], &rip.tracks[0]);
    let v = r0.cd.unwrap();
    assert_eq!((t0.n, t0.frames, t0.crc32, t0.crc32_skip_zero), (0, r0.frames, Some(v.crc32), Some(v.crc32_skip_zero)));
    assert_eq!((t0.ar1, t0.ar2), (None, None), "{what}: track 0 has no AccurateRip values");
}

#[test]
fn htoa_file_is_track_0_by_the_cue() {
    // EAC's cue: the first FILE holds only track 1's INDEX 00; untagged WAV and tagged FLAC, EAC and XLD logs.
    let tmp = tempfile::tempdir().unwrap();
    for (name, codec, log) in [
        ("wav-eac", Codec::Wav, LogKind::Eac),
        ("wav-xld", Codec::Wav, LogKind::Xld),
        ("flac-eac", Codec::FlacInternal, LogKind::Eac),
    ] {
        let rip = write_rip(&tmp.path().join(name), &spec(codec, log, true)).unwrap();
        let cue = fs::read_to_string(rip.dir.join(rip.cue.as_ref().unwrap())).unwrap();
        assert!(cue.contains("FILE \"00 - Hidden.") && !cue.contains("TRACK 00"));
        for (what, d) in import_both(tmp.path(), name) {
            clean(&what, &d, &rip);
        }
    }
}

#[test]
fn htoa_file_is_track_0_without_a_cue() {
    let tmp = tempfile::tempdir().unwrap();
    // By the log's file names, which list no HTOA (the first file is the only one left), with and without tags.
    for (name, codec, log) in
        [("names-wav-eac", Codec::Wav, LogKind::Eac), ("names-flac-xld", Codec::FlacInternal, LogKind::Xld)]
    {
        let rip = write_rip(&tmp.path().join(name), &spec(codec, log, false)).unwrap();
        for (what, d) in import_both(tmp.path(), name) {
            clean(&what, &d, &rip);
        }
    }
    // By the tags (TRACKNUMBER=0): files named by title alone, so the log's names match none and the name order
    // (Hidden, Noise, Quiet Start, Tone) is not the disc's.
    let rip = write_rip(&tmp.path().join("tags"), &spec(Codec::FlacInternal, LogKind::Eac, false)).unwrap();
    rename(&rip, &rip.tracks.iter().map(|t| format!("{}.flac", t.title)).collect::<Vec<_>>());
    for (what, d) in import_both(tmp.path(), "tags") {
        clean(&what, &d, &rip);
        let paths: Vec<_> = d.release.discs[0].tracks.iter().map(|t| t.path.clone().unwrap()).collect();
        assert_eq!(paths, ["Hidden.flac", "Noise.flac", "Tone.flac", "Quiet Start.flac"], "{what}");
    }
    // By order: untagged files the log does not name, one more than the TOC's audio tracks.
    let rip = write_rip(&tmp.path().join("order"), &spec(Codec::Wav, LogKind::Eac, false)).unwrap();
    rename(&rip, &["Part A.wav", "Part B.wav", "Part C.wav", "Part D.wav"].map(String::from));
    for (what, d) in import_both(tmp.path(), "order") {
        clean(&what, &d, &rip);
    }
}

/// The sections of an XLD log for track 0, put before track 1's: the HTOA's CRCs, `crc32` changed by `flip`.
fn xld_track_0(rip: &Rip, flip: u32) {
    let path = rip.dir.join(rip.log.as_ref().unwrap());
    let log = fs::read_to_string(&path).unwrap();
    let t = &rip.tracks[0];
    let v = t.cd.unwrap();
    let section = format!(
        "Track 00\n    Filename : /Users/rip/Music/x/{}\n\n    Peak                     : 0.250000\n    CRC32 hash (test \
         run)    : {:08X}\n    CRC32 hash               : {:08X}\n    CRC32 hash (skip zero)   : {:08X}\n    \
         Statistics\n        Read error                           : 0\n\n",
        t.file,
        v.crc32 ^ flip,
        v.crc32 ^ flip,
        v.crc32_skip_zero
    );
    let at = log.find("\nTrack 01\n").unwrap() + 1;
    fs::write(&path, format!("{}{section}{}", &log[..at], &log[at..])).unwrap();
}

#[test]
fn htoa_crcs_in_the_log_are_bound() {
    // The generator's logs give no values for track 0. An XLD log with a `Track 00` section: its CRC32 hash and
    // CRC32 hash (skip zero) are checked against track 0, and a wrong one is a mismatch.
    let tmp = tempfile::tempdir().unwrap();
    let base = write_rip(&tmp.path().join("base"), &spec(Codec::FlacInternal, LogKind::Xld, true)).unwrap();
    let without: Vec<usize> = import_both(tmp.path(), "base").iter().map(|(_, d)| matched(d)).collect();
    let rip = write_rip(&tmp.path().join("ok"), &spec(Codec::FlacInternal, LogKind::Xld, true)).unwrap();
    xld_track_0(&rip, 0);
    for ((what, d), n) in import_both(tmp.path(), "ok").iter().zip(&without) {
        clean(what, d, &base);
        assert_eq!(matched(d), n + 2, "{what}: track 0's two CRCs checked too");
    }
    let rip = write_rip(&tmp.path().join("bad"), &spec(Codec::FlacInternal, LogKind::Xld, true)).unwrap();
    xld_track_0(&rip, 1);
    for ((what, d), n) in import_both(tmp.path(), "bad").iter().zip(&without) {
        let crc = rip.tracks[0].cd.unwrap().crc32;
        let msg = format!("Track 0: the log's CRC32 hash {:08X} does not match the audio ({crc:08X})", crc ^ 1);
        assert!(find(d, Severity::Warning, &msg).is_some(), "{what}: {:#?}", d.findings);
        assert!(find(d, Severity::Warning, &format!("(1 of {} values differ)", n + 2)).is_some(), "{what}");
        assert_eq!(tracks(d), want(&rip), "{what}");
    }
}

/// WAV samples of `sectors` sectors of noise.
fn noise_wav(seed: u32, sectors: u64) -> Vec<u8> {
    wav(PcmFormat::CD, &render(&Signal::Noise { seed }, PcmFormat::CD, sectors * SECTOR))
}

#[test]
fn a_later_pre_gap_in_its_own_file_is_not_track_0() {
    // Track 2's 30-sector pre-gap, the end of track 1, cut into a file of its own that the cue gives only track 2's
    // INDEX 00.
    let tmp = tempfile::tempdir().unwrap();
    let rip = write_rip(&tmp.path().join("gap"), &spec(Codec::Wav, LogKind::Eac, true)).unwrap();
    let t1 = &rip.tracks[1];
    assert_eq!((t1.n, t1.frames / SECTOR, rip.tracks[2].gap), (1, 300, 30));
    let samples = render(&Signal::Noise { seed: 1 }, PcmFormat::CD, t1.frames);
    let cut = 270 * SECTOR as usize * 2;
    fs::write(rip.dir.join(&t1.file), wav(PcmFormat::CD, &samples[..cut])).unwrap();
    fs::write(rip.dir.join("01 - Noise (gap).wav"), wav(PcmFormat::CD, &samples[cut..])).unwrap();
    let cue_path = rip.dir.join(rip.cue.as_ref().unwrap());
    let cue = fs::read_to_string(&cue_path).unwrap();
    let index = format!("    INDEX 00 {}\r\n", msf(270));
    assert_eq!(cue.matches(&index).count(), 1);
    fs::write(&cue_path, cue.replace(&index, "FILE \"01 - Noise (gap).wav\" WAVE\r\n    INDEX 00 00:00:00\r\n"))
        .unwrap();
    for (what, d) in import_both(tmp.path(), "gap") {
        let f = find(&d, Severity::Blocking, "only the pre-gap of track 2").unwrap_or_else(|| panic!("{what}"));
        assert_eq!(f.file.as_deref(), Some("01 - Noise (gap).wav"), "{what}");
        let got = tracks(&d);
        assert_eq!(got.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 1, 2, 3], "{what}");
        let w = want(&rip);
        assert_eq!((got[0], got[2], got[3]), (w[0], w[2], w[3]), "{what}: track 0 is the HTOA's own file");
        assert!(d.release.discs[0].tracks.iter().all(|t| t.path.as_deref() != Some("01 - Noise (gap).wav")));
        assert!(find(&d, Severity::Warning, "Track 1 has 158760 frames; the log's TOC gives 176400").is_some());
    }
}

#[test]
fn a_pre_gap_file_without_an_htoa_in_the_toc_is_not_track_0() {
    // A disc without an HTOA, with a file the cue gives only track 1's INDEX 00, at the start of the first FILE.
    let tmp = tempfile::tempdir().unwrap();
    let mut s = spec(Codec::Wav, LogKind::Eac, true);
    s.htoa = None;
    let rip = write_rip(&tmp.path().join("lead"), &s).unwrap();
    fs::write(rip.dir.join("00 - Lead.wav"), noise_wav(9, 20)).unwrap();
    let cue_path = rip.dir.join(rip.cue.as_ref().unwrap());
    let cue = fs::read_to_string(&cue_path).unwrap();
    let first = "FILE \"01 - Noise.wav\" WAVE\r\n";
    let index = "    INDEX 01 00:00:00\r\n";
    let (a, b) = cue.split_once(first).unwrap();
    let (track, rest) = b.split_once(index).unwrap();
    let cue = format!("{a}FILE \"00 - Lead.wav\" WAVE\r\n{track}    INDEX 00 00:00:00\r\n{first}{index}{rest}");
    fs::write(&cue_path, cue).unwrap();
    for (what, d) in import_both(tmp.path(), "lead") {
        let f = find(&d, Severity::Blocking, "only track 1's pre-gap")
            .unwrap_or_else(|| panic!("{what}: {:#?}", d.findings));
        assert_eq!(f.file.as_deref(), Some("00 - Lead.wav"), "{what}");
        assert_eq!(tracks(&d), want(&rip), "{what}: tracks 1 to 3, no track 0");
        assert!(find(&d, Severity::Info, "The log matches the audio").is_some(), "{what}: {:#?}", d.findings);
    }
}

#[test]
fn track_0_without_an_htoa_in_the_toc_blocks() {
    // A tagged HTOA file (TRACKNUMBER=0) with the log of the same disc ripped without its HTOA (track 1 at LBA 0).
    let tmp = tempfile::tempdir().unwrap();
    let rip = write_rip(&tmp.path().join("t0"), &spec(Codec::FlacInternal, LogKind::Eac, false)).unwrap();
    let mut s = spec(Codec::FlacInternal, LogKind::Eac, false);
    s.htoa = None;
    let other = write_rip(&tmp.path().join("no-htoa"), &s).unwrap();
    let log = rip.log.as_ref().unwrap();
    fs::copy(other.dir.join(other.log.as_ref().unwrap()), rip.dir.join(log)).unwrap();
    for (what, d) in import_both(tmp.path(), "t0") {
        let f = find(&d, Severity::Blocking, "Track 0 is a hidden track one audio, but the log's TOC has none");
        assert_eq!(f.and_then(|f| f.file.as_deref()), Some("00 - Hidden.flac"), "{what}: {:#?}", d.findings);
        assert_eq!(tracks(&d), want(&rip), "{what}");
        assert!(find(&d, Severity::Info, "The log matches the audio").is_some(), "{what}: {:#?}", d.findings);
    }
}
