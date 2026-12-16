//! Every preset rip read back through szn-audio: the files decode to the generator's `pcm_id`s and CD values in every
//! codec and layout, the logs and cues carry them, v1 refuses the 20-bit FLAC and the WavPack hybrid, and the image
//! layout rebuilt from the track rip has the range CRC of the image rip's log. Skipped with a message when the
//! `flac` or `wavpack` tool is missing.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::path::Path;
use std::process::Command;

use szn_audio::rebuild::{Layout as RebuildLayout, Options, TrackAudio, rebuild};
use szn_audio::track::{TrackLocation, decode_track};
use szn_audio::{Analyzer, AudioConfig, pcm};
use szn_fixtures::{Codec, Layout, LogKind, Rip, RipSpec, presets, write_rip, zip_dir};
use szn_model::mem::MemBlobStore;
use szn_model::{
    AudioAnalyzer, BlobStore, CdDisc, CdTrackPosition, Disc, DiscLayout, EmbeddedChecksum, Error, FileRef, FileRole,
    PcmFormat, PcmId, Release, ReleaseFile, ReleaseKind, Result, Track, TrackShape, TrackSlice,
};

fn have_tools() -> bool {
    let ok = ["flac", "wavpack"].iter().all(|t| Command::new(t).arg("--help").output().is_ok());
    if !ok {
        eprintln!("skipped: the flac and wavpack tools are needed");
    }
    ok
}

fn whole() -> TrackSlice {
    TrackSlice { start: 0, end: None, cd: false, ar_position: None }
}

fn eac_text(path: &Path) -> String {
    let b = std::fs::read(path).unwrap();
    assert_eq!(&b[..2], &[0xff, 0xfe], "EAC logs are UTF-16LE with a BOM");
    let units: Vec<u16> = b[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    let text = String::from_utf16(&units).unwrap();
    assert!(text.ends_with("End of status report\r\n") && !text.replace("\r\n", "").contains('\n'));
    text.replace("\r\n", "\n")
}

fn log_text(rip: &Rip, kind: LogKind) -> String {
    let path = rip.dir.join(rip.log.as_ref().unwrap());
    match kind {
        LogKind::Eac => eac_text(&path),
        LogKind::Xld => std::fs::read_to_string(path).unwrap(),
    }
}

/// The analyzer's view of every track of the rip: each audio file read with the rip's slices.
fn analyse(a: &Analyzer, rip: &Rip, file: impl Fn(&str) -> FileRef) -> Vec<(PcmId, Option<szn_model::CdValues>)> {
    let last = rip.tracks.iter().map(|t| t.n).max().unwrap();
    let mut out = Vec::new();
    for name in &rip.audio {
        let tracks: Vec<_> = rip.tracks.iter().filter(|t| &t.file == name).collect();
        let slices: Vec<TrackSlice> = tracks
            .iter()
            .map(|t| TrackSlice {
                start: t.start,
                end: Some(t.start + t.frames),
                cd: rip.disc.is_some(),
                ar_position: (t.n > 0).then_some(CdTrackPosition { first_audio: t.n == 1, last_audio: t.n == last }),
            })
            .collect();
        let fa = a.analyze(&file(name), &slices).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_ne!(fa.checksum, EmbeddedChecksum::Mismatch, "{name}");
        if name.ends_with(".flac") || name.ends_with(".wv") {
            assert_eq!(fa.checksum, EmbeddedChecksum::Match, "{name}: embedded MD5");
        }
        out.extend(fa.tracks.iter().map(|t| (t.pcm_id, t.cd)));
    }
    out
}

fn expected(rip: &Rip) -> Vec<(PcmId, Option<szn_model::CdValues>)> {
    rip.tracks.iter().map(|t| (t.pcm_id.unwrap(), t.cd)).collect()
}

fn check_log(name: &str, spec: &RipSpec, rip: &Rip) {
    let Some(kind) = spec.log else { return };
    let text = log_text(rip, kind);
    assert!(text.contains("\nSynthetic Artist / Synthetic Album\n"), "{name}: album line");
    assert!(!text.contains("Log checksum") && !text.contains("SIGNATURE") && !text.contains("Praga Khan"), "{name}");
    let numbered: Vec<_> = rip.numbered().collect();
    let disc = rip.disc.unwrap();
    match (kind, spec.layout) {
        (LogKind::Eac, Layout::Tracks) => {
            let setting = if spec.null_samples { ": Yes" } else { ": No" };
            assert!(text.contains(&format!("Null samples used in CRC calculations       {setting}")), "{name}");
            assert!(text.contains("Gap handling                                : Appended to previous track"));
            assert_eq!(text.matches("     Copy CRC ").count(), numbered.len(), "{name}");
            let mut at = 0;
            for t in &numbered {
                let v = t.cd.unwrap();
                let crc = if spec.null_samples { v.crc32 } else { v.crc32_skip_zero };
                let block = format!("Track {:>2}\n", t.n);
                let i = at + text[at..].find(&block).unwrap_or_else(|| panic!("{name}: track {}", t.n));
                let end = text[i..].find("Copy OK").unwrap() + i;
                let b = &text[i..end];
                assert!(b.contains(&format!("     Test CRC {crc:08X}\n     Copy CRC {crc:08X}\n")), "{name}: {b}");
                match spec.ar_confidence {
                    Some(c) => {
                        let ar = v.ar.unwrap().ar2;
                        assert!(b.contains(&format!("Accurately ripped (confidence {c})  [{ar:08X}]  (AR v2)")), "{b}")
                    }
                    None => assert!(b.contains("Track not present in AccurateRip database")),
                }
                at = end;
            }
            assert!(text.contains("Pre-gap length  0:00:02.40\n"), "{name}: track 1 pre-gap with the HTOA");
            assert!(text.contains("Pre-gap length  0:00:00.30\n"), "{name}: track 2 pre-gap");
            assert!(text.contains("        1  |  0:00.40 |  0:04.00 |        40    |      339   \n"), "{name}: TOC");
            assert!(text.contains("        3  |  0:07.15 |  0:04.50 |       540    |      889   \n"), "{name}: TOC");
        }
        (LogKind::Eac, Layout::Image) => {
            assert!(!text.contains("Gap handling"));
            assert!(text.contains(&format!("     Copy CRC {:08X}\n     Copy OK\n", disc.crc32)), "{name}");
            for t in &numbered {
                let ar = t.cd.unwrap().ar.unwrap().ar2;
                let line = format!("Track {:>2}  accurately ripped (confidence 3)  [{ar:08X}]  (AR v2)\n", t.n);
                assert!(text.contains(&line), "{name}: {line}");
            }
        }
        (LogKind::Xld, layout) => {
            assert!(text.contains("Gap status              : Analyzed, Appended (except HTOA)\n"), "{name}");
            assert!(text.contains("AccurateRip Summary (DiscID: 00000712-0000170c-11000b03)\n"), "{name}");
            for t in &numbered {
                let v = t.cd.unwrap();
                let ar = v.ar.unwrap();
                let block = format!(
                    "    CRC32 hash               : {:08X}\n    CRC32 hash (skip zero)   : {:08X}\n    \
                     AccurateRip v1 signature : {:08X}\n    AccurateRip v2 signature : {:08X}\n",
                    v.crc32, v.crc32_skip_zero, ar.ar1, ar.ar2
                );
                assert!(text.contains(&block), "{name}: track {}", t.n);
            }
            assert!(text.contains("    Pre-gap length : 00:02:40\n"), "{name}");
            if layout == Layout::Image {
                assert!(text.contains(&format!("    CRC32 hash               : {:08X}\n", disc.crc32)), "{name}");
            }
        }
    }
}

/// The sample disc in every codec, layout and log, and the files v1 refuses.
#[test]
fn presets_read_back() {
    if !have_tools() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let a = Analyzer::new(AudioConfig::default());
    let mut ids: Option<Vec<PcmId>> = None;
    for (name, spec) in presets() {
        let dir = tmp.path().join(name);
        let rip = write_rip(&dir, &spec).unwrap_or_else(|e| panic!("{name}: {e}"));
        for f in &rip.files {
            assert!(dir.join(f).is_file(), "{name}: {f}");
        }
        if spec.format.bits == 20 {
            assert!(rip.tracks.iter().all(|t| t.pcm_id.is_none() && t.cd.is_none()));
            for f in &rip.audio {
                match a.analyze(&FileRef::Path(dir.join(f)), &[whole()]) {
                    Err(Error::Unsupported(msg)) => assert!(msg.contains("20-bit"), "{name}: {msg}"),
                    other => panic!("{name}: {other:?}"),
                }
            }
            continue;
        }
        if spec.codec == Codec::WavPackHybrid {
            assert_eq!(rip.files, ["01 - Refused.wv", "01 - Refused.wvc"]);
            match a.analyze(&FileRef::Path(dir.join(&rip.audio[0])), &[whole()]) {
                Err(Error::Unsupported(msg)) => assert!(msg.contains("hybrid"), "{name}: {msg}"),
                other => panic!("{name}: {other:?}"),
            }
            continue;
        }
        let got = analyse(&a, &rip, |f| FileRef::Path(dir.join(f)));
        assert_eq!(got, expected(&rip), "{name}");
        let these: Vec<PcmId> = got.iter().map(|g| g.0).collect();
        assert_eq!(these.len(), 4, "{name}: HTOA and three tracks");
        match &ids {
            Some(first) => assert_eq!(&these, first, "{name}: same pcm_ids as the first preset"),
            None => ids = Some(these),
        }
        let quiet = rip.tracks[3].cd.unwrap();
        assert_ne!(quiet.crc32, quiet.crc32_skip_zero);
        check_log(name, &spec, &rip);

        // Read from a ZIP of the folder, under a top folder.
        let zip = tmp.path().join(format!("{name}.zip"));
        zip_dir(&dir, &zip, Some(name)).unwrap();
        let raw = |f: &str| FileRef::ZipMember { zip: zip.clone(), raw_name: format!("{name}/{f}").into_bytes() };
        assert_eq!(analyse(&a, &rip, raw), expected(&rip), "{name}: from its ZIP");
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        let mut names: Vec<String> =
            (0..z.len()).map(|i| z.by_index_raw(i).unwrap().name().unwrap().into_owned()).collect();
        names.sort();
        let mut want: Vec<String> = rip.files.iter().map(|f| format!("{name}/{f}")).collect();
        want.push(format!("{name}/"));
        want.sort();
        assert_eq!(names, want, "{name}: ZIP members");
        println!("{name}: {} files, read back", rip.files.len());
    }
}

#[test]
fn cue_sheets() {
    let tmp = tempfile::tempdir().unwrap();
    let mut spec = szn_fixtures::sample_disc();
    spec.codec = Codec::FlacInternal;
    spec.log = None;
    let rip = write_rip(&tmp.path().join("t"), &spec).unwrap();
    let cue = std::fs::read_to_string(rip.dir.join(rip.cue.as_ref().unwrap())).unwrap();
    let head = "REM DISCID 11000B03\r\nREM COMMENT \"ExactAudioCopy v1.3\"\r\nPERFORMER \"Synthetic Artist\"\r\n\
                TITLE \"Synthetic Album\"\r\n";
    let track = |n: u8, title: &str| {
        format!("  TRACK {n:02} AUDIO\r\n    TITLE \"{title}\"\r\n    PERFORMER \"Synthetic Artist\"\r\n")
    };
    let want = [
        head.to_string(),
        "FILE \"00 - Hidden.flac\" WAVE\r\n".into(),
        track(1, "Noise"),
        "    INDEX 00 00:00:00\r\nFILE \"01 - Noise.flac\" WAVE\r\n    INDEX 01 00:00:00\r\n".into(),
        track(2, "Tone"),
        "    INDEX 00 00:03:45\r\nFILE \"02 - Tone.flac\" WAVE\r\n    INDEX 01 00:00:00\r\n".into(),
        "FILE \"03 - Quiet Start.flac\" WAVE\r\n".into(),
        track(3, "Quiet Start"),
        "    INDEX 01 00:00:00\r\n".into(),
    ]
    .concat();
    assert_eq!(cue, want);

    spec.layout = Layout::Image;
    let rip = write_rip(&tmp.path().join("i"), &spec).unwrap();
    let cue = std::fs::read_to_string(rip.dir.join(rip.cue.as_ref().unwrap())).unwrap();
    let want = [
        head.to_string(),
        "FILE \"Synthetic Artist - Synthetic Album.flac\" WAVE\r\n".into(),
        track(1, "Noise"),
        "    INDEX 00 00:00:00\r\n    INDEX 01 00:00:40\r\n".into(),
        track(2, "Tone"),
        "    INDEX 00 00:04:10\r\n    INDEX 01 00:04:40\r\n".into(),
        track(3, "Quiet Start"),
        "    INDEX 01 00:07:15\r\n".into(),
    ]
    .concat();
    assert_eq!(cue, want);
    assert_eq!(rip.files, ["Synthetic Artist - Synthetic Album.flac", "Synthetic Artist - Synthetic Album.cue"]);
}

/// Collects `S`.
struct SBytes(Vec<u8>, u16);

impl szn_audio::decode::Sink for SBytes {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        self.0.extend_from_slice(&pcm::header(&format));
        self.1 = format.bits;
        Ok(())
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        pcm::pack(samples, self.1, &mut self.0);
        Ok(())
    }
}

/// `S` of each track, decoded from the track rip's files.
struct Decoded(HashMap<PcmId, Vec<u8>>);

impl TrackAudio for Decoded {
    fn open(&self, track: &TrackShape) -> Result<Option<Box<dyn Read + '_>>> {
        Ok(self.0.get(&track.pcm_id).map(|s| Box::new(Cursor::new(&s[..])) as Box<dyn Read>))
    }
}

/// An image + cue rip matches the same disc ripped as tracks, and the image layout rebuilt from the track rip's
/// record has the image rip's range CRC.
#[test]
fn image_rebuild_has_the_range_crc() {
    if !have_tools() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let a = Analyzer::new(AudioConfig::default());
    let spec = szn_fixtures::sample_disc();
    let rip = write_rip(&tmp.path().join("tracks"), &spec).unwrap();
    let image_spec = RipSpec { layout: Layout::Image, codec: Codec::Flac { level: 0 }, ..spec.clone() };
    let image = write_rip(&tmp.path().join("image"), &image_spec).unwrap();
    let log = eac_text(&image.dir.join(image.log.as_ref().unwrap()));
    let range_crc = log.split("     Copy CRC ").nth(1).unwrap()[..8].to_string();

    // The image's slices are the track rip's tracks.
    let path = |r: &Rip, f: &str| FileRef::Path(r.dir.join(f));
    assert_eq!(analyse(&a, &image, |f| path(&image, f)), analyse(&a, &rip, |f| path(&rip, f)));

    // A record of the track rip, as an importer would make it, and its audio decoded from the files.
    let blobs = MemBlobStore::new();
    let log_bytes = std::fs::read(rip.dir.join(rip.log.as_ref().unwrap())).unwrap();
    let log_file = ReleaseFile {
        path: rip.log.clone(),
        role: FileRole::Log,
        disc: None,
        blob: blobs.put(&log_bytes).unwrap(),
        size: log_bytes.len() as u64,
    };
    let mut audio = HashMap::new();
    let mut tracks = Vec::new();
    for t in &rip.tracks {
        let loc = TrackLocation { file: path(&rip, &t.file), start: 0, frames: t.frames, format: PcmFormat::CD };
        let mut s = SBytes(Vec::new(), 16);
        decode_track(&a, &loc, &mut s).unwrap();
        assert_eq!(pcm::pcm_id(&s.0), t.pcm_id.unwrap());
        audio.insert(t.pcm_id.unwrap(), s.0);
        let cd = t.cd.unwrap();
        tracks.push(Track {
            n: u32::from(t.n),
            pcm_id: t.pcm_id.unwrap(),
            rate: 44100,
            bits: 16,
            channels: 2,
            frames: t.frames,
            title: Some(t.title.clone()),
            artist: None,
            path: Some(t.file.clone()),
            orig: None,
            crc32: Some(cd.crc32),
            crc32_skip_zero: Some(cd.crc32_skip_zero),
            ar1: cd.ar.map(|v| v.ar1),
            ar2: cd.ar.map(|v| v.ar2),
        });
    }
    let cd = CdDisc {
        toc: rip.toc.clone(),
        leadout: rip.leadout.unwrap(),
        layout: DiscLayout::Tracks,
        software: None,
        drive: None,
        read_offset: None,
        gap_mode: None,
    };
    let release = Release {
        kind: ReleaseKind::Cd,
        folder: "Synthetic Artist - Synthetic Album".into(),
        container: None,
        title: spec.album.clone(),
        artist: spec.artist.clone(),
        title_latin: None,
        artist_latin: None,
        catalog: None,
        event: None,
        label: None,
        date: None,
        ids: None,
        claimed_ripper: None,
        comment: None,
        digital: None,
        discs: vec![Disc { n: 1, cd: Some(cd), tracks }],
        files: vec![log_file],
        supersedes: None,
    };
    let out = tmp.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let opts = Options { layout: RebuildLayout::Image, ..Options::default() };
    let r = rebuild(&a, &release, None, &Decoded(audio), &blobs, &out, &opts).unwrap();
    assert!(r.missing.is_empty(), "{:?}", r.missing);
    let flac = r.path.join("Synthetic Artist - Synthetic Album.flac");
    let whole = TrackSlice { start: 0, end: None, cd: true, ar_position: None };
    let fa = a.analyze(&FileRef::Path(flac), &[whole]).unwrap();
    assert_eq!(format!("{:08X}", fa.tracks[0].cd.unwrap().crc32), range_crc, "rebuilt image against the range CRC");
    assert_eq!(fa.frames, image.tracks.iter().map(|t| t.frames).sum::<u64>());
    let cue = std::fs::read_to_string(r.path.join("Synthetic Artist - Synthetic Album.cue")).unwrap();
    let generated = std::fs::read_to_string(image.dir.join(image.cue.as_ref().unwrap())).unwrap();
    let index01 = |c: &str| c.lines().filter(|l| l.contains("INDEX 01")).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(index01(&cue), index01(&generated));
    assert_eq!(std::fs::read(r.path.join(rip.log.as_ref().unwrap())).unwrap(), log_bytes);
    println!("rebuilt image: crc32 {range_crc} as in the image rip's log; notes {:?}", r.notes);
}
