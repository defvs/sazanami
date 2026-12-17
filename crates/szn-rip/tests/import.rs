//! The importer on synthetic rips, with a fake `AudioAnalyzer`: CD track and image rips in ZIPs and folders, a
//! Bandcamp-shaped ZIP, CP932 member names, refused members, renumbering, and the blocking findings.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::fake::{Fake, cd_values, crc32, fake_file, noise, write, zip_stored};
use common::{LogTrack, eac_log, rows};
use szn_model::audio::{CdTrackPosition, FileRef};
use szn_model::draft::{FindingKind, ReleaseDraft, Severity};
use szn_model::release::{DiscLayout, FileRole, ReleaseKind};
use szn_rip::import::import;

/// The synthetic disc: three tracks of 10, 7 and 12 sectors.
const SECTORS: [u32; 3] = [10, 7, 12];
const TOP: &str = "[2020.01.02] [Circle] [CAT-001] Latin Title";

fn pcm(n: usize) -> Vec<u8> {
    noise(n as u32 + 1, SECTORS[n] as usize * 588)
}

fn toc_rows(htoa: u32) -> Vec<(u32, u32, u32)> {
    let mut lba = htoa;
    let mut e = Vec::new();
    for (i, s) in SECTORS.iter().enumerate() {
        e.push((i as u32 + 1, lba, true));
        lba += s;
    }
    rows(&e, lba)
}

fn log_tracks(change: Option<usize>) -> Vec<LogTrack> {
    (0..3)
        .map(|i| {
            let p = CdTrackPosition { first_audio: i == 0, last_audio: i == 2 };
            let v = cd_values(&pcm(i), Some(p));
            let crc = if change == Some(i) { v.crc32 ^ 1 } else { v.crc32 };
            LogTrack { n: i as u32 + 1, crc, crc_skip_zero: None, ar: vec![(2, v.ar.unwrap().ar2)] }
        })
        .collect()
}

fn track_cue() -> Vec<u8> {
    let mut s = String::from("PERFORMER \"サークル\"\r\nTITLE \"アルバム\"\r\n");
    for n in 1..=3 {
        s.push_str(&format!("FILE \"{n:02} - Track.wav\" WAVE\r\n  TRACK {n:02} AUDIO\r\n    INDEX 01 00:00:00\r\n"));
    }
    s.into_bytes()
}

fn image_cue(htoa: u32) -> Vec<u8> {
    let mut s = String::from("PERFORMER \"サークル\"\r\nTITLE \"アルバム\"\r\nFILE \"Range.wav\" WAVE\r\n");
    let mut lba = htoa;
    for (i, sec) in SECTORS.iter().enumerate() {
        s.push_str(&format!("  TRACK {:02} AUDIO\r\n    INDEX 01 00:{:02}:{:02}\r\n", i + 1, lba / 75, lba % 75));
        lba += sec;
    }
    s.into_bytes()
}

fn track_file(n: usize) -> Vec<u8> {
    let t = format!("TITLE=曲{}", n + 1);
    let k = format!("TRACKNUMBER={}", n + 1);
    fake_file(&["ALBUM=アルバム", "ALBUMARTIST=サークル", &t, &k], &pcm(n))
}

/// A track rip ZIP with a top folder; `change` alters one logged CRC.
fn track_zip(change: Option<usize>) -> Vec<u8> {
    let log = eac_log(&toc_rows(0), &log_tracks(change), true, None);
    let cue = track_cue();
    let files: Vec<Vec<u8>> = (0..3).map(track_file).collect();
    let names: Vec<String> = (1..=3).map(|n| format!("{TOP}/{n:02} - Track.flac")).collect();
    let mut m: Vec<(Vec<u8>, bool, Vec<u8>)> = vec![
        (format!("{TOP}/").into_bytes(), false, vec![]),
        (format!("{TOP}/Test.log").into_bytes(), false, log),
        (format!("{TOP}/Test.cue").into_bytes(), false, cue),
        (format!("{TOP}/Test.m3u").into_bytes(), false, b"01 - Track.flac\r\n".to_vec()),
        (format!("{TOP}/Cover.jpg").into_bytes(), false, b"\xff\xd8cover".to_vec()),
        (format!("{TOP}/Scans/Back.jpg").into_bytes(), false, b"\xff\xd8back".to_vec()),
    ];
    for (n, f) in names.into_iter().zip(files) {
        m.push((n.into_bytes(), false, f));
    }
    let refs: Vec<(&[u8], bool, &[u8])> = m.iter().map(|(a, b, c)| (a.as_slice(), *b, c.as_slice())).collect();
    zip_stored(&refs)
}

/// An image rip ZIP of the same disc, with `htoa` sectors of hidden track one audio before track 1.
fn image_zip(htoa: u32) -> Vec<u8> {
    let mut image = noise(99, htoa as usize * 588);
    for n in 0..3 {
        image.extend(pcm(n));
    }
    let tracks = log_tracks(None);
    let log = eac_log(&toc_rows(htoa), &tracks, true, Some(crc32(&image)));
    let flac = fake_file(&["ALBUM=アルバム", "ALBUMARTIST=サークル"], &image);
    zip_stored(&[
        (format!("{TOP}/Range.log").as_bytes(), false, &log),
        (format!("{TOP}/Range.cue").as_bytes(), false, &image_cue(htoa)),
        (format!("{TOP}/Range.flac").as_bytes(), false, &flac),
    ])
}

fn has(d: &ReleaseDraft, kind: FindingKind, severity: Severity, text: &str) -> bool {
    d.findings.iter().any(|f| f.kind == kind && f.severity == severity && f.message.contains(text))
}

fn roles(d: &ReleaseDraft) -> Vec<(Option<&str>, FileRole)> {
    d.release.files.iter().map(|f| (f.path.as_deref(), f.role)).collect()
}

#[test]
fn cd_track_rip() {
    let dir = tempfile::tempdir().unwrap();
    let zip = write(dir.path(), &format!("{TOP}.zip"), &track_zip(None));
    let d = import(&zip, &Fake).unwrap();
    let r = &d.release;
    assert_eq!(r.kind, ReleaseKind::Cd);
    assert_eq!(r.folder, TOP);
    let c = r.container.as_ref().unwrap();
    assert_eq!((c.zip.as_str(), c.root.as_deref()), (format!("{TOP}.zip").as_str(), Some(TOP)));
    assert_eq!((r.title.as_str(), r.artist.as_str()), ("アルバム", "サークル"));
    assert_eq!(r.title_latin.as_deref(), Some("Latin Title"));
    assert_eq!(r.artist_latin.as_deref(), Some("Circle"));
    assert_eq!((r.date.as_deref(), r.catalog.as_deref()), (Some("2020-01-02"), Some("CAT-001")));
    assert_eq!(
        roles(&d),
        [
            (Some("Cover.jpg"), FileRole::Cover),
            (Some("Scans/Back.jpg"), FileRole::Scan),
            (Some("Test.cue"), FileRole::Cue),
            (Some("Test.log"), FileRole::Log),
            (Some("Test.m3u"), FileRole::Playlist),
            (None, FileRole::Tags),
            (None, FileRole::Thumb),
        ]
    );
    assert_eq!(r.discs.len(), 1);
    let disc = &r.discs[0];
    let cd = disc.cd.as_ref().unwrap();
    assert_eq!((cd.layout, cd.leadout, cd.toc.len()), (DiscLayout::Tracks, 29, 3));
    assert_eq!(cd.software.as_deref(), Some("Exact Audio Copy 1.6"));
    assert_eq!((cd.drive.as_deref(), cd.read_offset), (Some("TEST DRIVE"), Some(6)));
    let logged = log_tracks(None);
    for (i, t) in disc.tracks.iter().enumerate() {
        assert_eq!(t.n, i as u32 + 1);
        assert_eq!(t.path.as_deref(), Some(format!("{:02} - Track.flac", i + 1).as_str()));
        assert_eq!(t.title.as_deref(), Some(format!("曲{}", i + 1).as_str()));
        assert_eq!((t.crc32, t.ar2), (Some(logged[i].crc), Some(logged[i].ar[0].1)));
        assert_eq!(t.frames, u64::from(SECTORS[i]) * 588);
        assert!(t.orig.is_some());
    }
    assert_eq!(d.tracks.len(), 3);
    assert!(matches!(&d.tracks[0].file, FileRef::ZipMember { raw_name, .. } if raw_name.ends_with(b"01 - Track.flac")));
    assert!(has(&d, FindingKind::LogMismatch, Severity::Info, "The log matches the audio (6 values checked)"));
    // The log's paths (C:\rip\…) name no user: nothing to highlight.
    assert!(d.findings.iter().all(|f| f.severity != Severity::Highlight), "{:?}", d.findings);
    assert!(has(&d, FindingKind::LogDeduction, Severity::Info, "Log score 100"));
    assert!(!d.blocked(), "{:?}", d.findings);
    // Every blob is there once, the tags snapshot decodes to what the draft holds.
    let tags = d.tags.as_ref().unwrap();
    assert_eq!(tags.files.len(), 3);
    assert_eq!(tags.files[0].path.as_deref(), Some("01 - Track.flac"));
    for f in &r.files {
        assert_eq!(d.blobs.iter().filter(|b| b.hash == f.blob).count(), 1, "{:?}", f.path);
    }
    let tag_file = r.files.iter().find(|f| f.role == FileRole::Tags).unwrap();
    let tag_blob = d.blobs.iter().find(|b| b.hash == tag_file.blob).unwrap();
    let szn_model::draft::BlobSource::Made(b) = &tag_blob.source else { panic!("{:?}", tag_blob.source) };
    assert_eq!(*b, tags.to_cbor());
    // The importer's snapshot round-trips through szn-model's decoder unchanged.
    let decoded = szn_model::release::TagsSnapshot::from_cbor(b).unwrap();
    assert_eq!(&decoded, tags);
    assert_eq!(decoded.to_cbor(), *b);
}

#[test]
fn cd_log_that_does_not_match() {
    let dir = tempfile::tempdir().unwrap();
    let zip = write(dir.path(), "x.zip", &track_zip(Some(1)));
    let d = import(&zip, &Fake).unwrap();
    assert!(has(&d, FindingKind::LogMismatch, Severity::Warning, "Track 2: the log's Copy CRC"));
    assert!(has(&d, FindingKind::LogMismatch, Severity::Warning, "1 of 6 values differ"));
    assert_eq!(d.release.kind, ReleaseKind::Cd);
}

#[test]
fn image_rip_slices_into_the_track_rips_pcm_ids() {
    let dir = tempfile::tempdir().unwrap();
    let tracks = import(&write(dir.path(), "t.zip", &track_zip(None)), &Fake).unwrap();
    for htoa in [0, 5] {
        let d = import(&write(dir.path(), "i.zip", &image_zip(htoa)), &Fake).unwrap();
        let disc = &d.release.discs[0];
        assert_eq!(disc.cd.as_ref().unwrap().layout, DiscLayout::Image);
        let audio: Vec<_> = disc.tracks.iter().filter(|t| t.n > 0).collect();
        assert_eq!(audio.len(), 3);
        for (a, b) in audio.iter().zip(&tracks.release.discs[0].tracks) {
            assert_eq!((a.n, a.pcm_id, a.crc32, a.ar2), (b.n, b.pcm_id, b.crc32, b.ar2));
            assert_eq!(a.path.as_deref(), Some("Range.flac"));
        }
        assert_eq!(disc.tracks.len(), 3 + usize::from(htoa > 0));
        if htoa > 0 {
            assert_eq!((disc.tracks[0].n, disc.tracks[0].frames, disc.tracks[0].ar2), (0, 5 * 588, None));
        }
        let slices: Vec<_> = d.tracks.iter().map(|t| t.frames.unwrap()).collect();
        assert_eq!(slices.last().unwrap().1, u64::from(htoa + 29) * 588);
        assert!(has(&d, FindingKind::LogMismatch, Severity::Info, "The log matches the audio"), "{:?}", d.findings);
        assert!(!d.blocked());
    }
}

#[test]
fn bandcamp_zip() {
    let dir = tempfile::tempdir().unwrap();
    let mut m = Vec::new();
    for n in [2, 1] {
        let name = format!("Artist - Album - {n:02} Song.flac");
        let t = format!("TRACKNUMBER={n}");
        let mut tags = vec!["ALBUM=Album", "ARTIST=Artist", &t, "COMMENT=Visit https://artist.bandcamp.com"];
        if n == 1 {
            tags.push("DESCRIPTION=Bought by fan@example.org");
        }
        let f = fake_file(&tags, &noise(n, 600));
        m.push((name.into_bytes(), true, f));
    }
    m.push((b"cover.png".to_vec(), true, b"\x89PNGcover".to_vec()));
    let refs: Vec<(&[u8], bool, &[u8])> = m.iter().map(|(a, b, c)| (a.as_slice(), *b, c.as_slice())).collect();
    let d = import(&write(dir.path(), "Artist - Album.zip", &zip_stored(&refs)), &Fake).unwrap();
    let r = &d.release;
    assert_eq!(r.kind, ReleaseKind::Digital);
    let dg = r.digital.as_ref().unwrap();
    assert_eq!((dg.store.as_str(), dg.url.as_deref()), ("bandcamp", Some("https://artist.bandcamp.com")));
    assert_eq!(r.folder, "Artist - Album");
    assert_eq!(r.container.as_ref().unwrap().root, None);
    assert_eq!(r.discs[0].cd, None);
    let t = &r.discs[0].tracks;
    assert_eq!((t[0].n, t[0].path.as_deref()), (1, Some("Artist - Album - 01 Song.flac")));
    assert_eq!(t[0].crc32, None);
    assert_eq!(roles(&d)[0], (Some("cover.png"), FileRole::Cover));
    // The store's URL is not personal; the buyer's e-mail address is.
    let personal: Vec<_> = d.findings.iter().filter(|f| f.severity == Severity::Highlight).collect();
    assert_eq!(personal.len(), 1, "{personal:?}");
    assert_eq!(personal[0].kind, FindingKind::PersonalEmail);
    assert_eq!(personal[0].file.as_deref(), Some("Artist - Album - 01 Song.flac"));
    assert_eq!(personal[0].message, "tag e-mail address: fan@example.org");
}

#[test]
fn cp932_names_and_refused_members() {
    let dir = tempfile::tempdir().unwrap();
    // 東方/01 曲.flac and 東方/曲.log in CP932, without the UTF-8 flag; and two members that must be refused.
    let top = b"\x93\x8c\x95\xfb/".to_vec();
    let f1 = [top.clone(), b"01 \x8b\xc8.flac".to_vec()].concat();
    let audio = fake_file(&["TITLE=a"], &noise(1, 600));
    let d = import(
        &write(
            dir.path(),
            "cp932.zip",
            &zip_stored(&[
                (&f1, false, &audio),
                (&[top.clone(), b"a:b?.txt".to_vec()].concat(), false, b"x"),
                (b"../evil.txt", false, b"x"),
                (b"/abs.txt", false, b"x"),
            ]),
        ),
        &Fake,
    )
    .unwrap();
    let r = &d.release;
    assert_eq!(r.container.as_ref().unwrap().root.as_deref(), Some("東方"));
    assert_eq!(r.discs[0].tracks[0].path.as_deref(), Some("01 曲.flac"));
    assert!(matches!(&d.tracks[0].file, FileRef::ZipMember { raw_name, .. } if *raw_name == f1));
    assert!(has(&d, FindingKind::Other, Severity::Info, "decoded as Shift_JIS"));
    assert!(has(
        &d,
        FindingKind::Unsupported,
        Severity::Warning,
        "../evil.txt: left out (the name has a `..` component)"
    ));
    assert!(has(&d, FindingKind::Unsupported, Severity::Warning, "/abs.txt: left out (the name is absolute)"));
    assert_eq!(roles(&d)[0], (Some("a：b？.txt"), FileRole::Other));
    assert!(has(&d, FindingKind::NameMapped, Severity::Info, "\"a:b?.txt\" becomes \"a：b？.txt\""));
    assert!(has(&d, FindingKind::Renumbered, Severity::Info, "numbered 1 to 1"));
    assert_eq!(r.kind, ReleaseKind::Other);
}

#[test]
fn folder_import_and_blocking_findings() {
    let dir = tempfile::tempdir().unwrap();
    let rel = dir.path().join("Album");
    std::fs::create_dir(&rel).unwrap();
    write(&rel, "b.flac", &fake_file(&["X-UNSUPPORTED"], &noise(1, 600)));
    write(&rel, "a.flac", &fake_file(&["X-BADMD5", "TRACKNUMBER=7"], &noise(2, 600)));
    let d = import(&rel, &Fake).unwrap();
    assert_eq!((d.release.folder.as_str(), d.release.container.as_ref()), ("Album", None));
    assert!(has(&d, FindingKind::Unsupported, Severity::Blocking, "20-bit samples"));
    assert!(has(&d, FindingKind::ChecksumMismatch, Severity::Blocking, "checksum"));
    assert!(d.blocked());
    // The unsupported file is not a track; the other keeps its tag number.
    assert_eq!(d.release.discs[0].tracks.iter().map(|t| t.n).collect::<Vec<_>>(), [7]);
    assert!(matches!(&d.tracks[0].file, FileRef::Path(p) if p.ends_with("a.flac")));
}

#[test]
fn colliding_paths_block() {
    let dir = tempfile::tempdir().unwrap();
    let audio = fake_file(&[], &noise(1, 600));
    let d = import(
        &write(
            dir.path(),
            "c.zip",
            &zip_stored(&[(b"a.flac", true, &audio), (b"Info.txt", true, b"x"), (b"info.TXT", true, b"y")]),
        ),
        &Fake,
    )
    .unwrap();
    assert!(has(&d, FindingKind::Other, Severity::Blocking, "collide"));
}

#[test]
fn two_discs_by_folder() {
    let dir = tempfile::tempdir().unwrap();
    let log = eac_log(&toc_rows(0), &log_tracks(None), true, None);
    let mut m: Vec<(Vec<u8>, bool, Vec<u8>)> = Vec::new();
    // "Disc 10" sorts after "Disc 2" in natural order.
    for d in ["Disc 10", "Disc 2"] {
        m.push((format!("{TOP}/{d}/Rip.log").into_bytes(), true, log.clone()));
        for n in 0..3 {
            m.push((format!("{TOP}/{d}/{:02} - Track.flac", n + 1).into_bytes(), true, track_file(n)));
        }
    }
    let refs: Vec<(&[u8], bool, &[u8])> = m.iter().map(|(a, b, c)| (a.as_slice(), *b, c.as_slice())).collect();
    let d = import(&write(dir.path(), "two.zip", &zip_stored(&refs)), &Fake).unwrap();
    let r = &d.release;
    assert_eq!(r.kind, ReleaseKind::Cd);
    assert_eq!(r.discs.iter().map(|d| (d.n, d.tracks.len())).collect::<Vec<_>>(), [(1, 3), (2, 3)]);
    assert_eq!(r.discs[0].tracks[0].path.as_deref(), Some("Disc 2/01 - Track.flac"));
    assert_eq!(r.discs[1].tracks[2].path.as_deref(), Some("Disc 10/03 - Track.flac"));
    let logs: Vec<_> =
        r.files.iter().filter(|f| f.role == FileRole::Log).map(|f| (f.path.as_deref(), f.disc)).collect();
    assert_eq!(logs, [(Some("Disc 10/Rip.log"), Some(2)), (Some("Disc 2/Rip.log"), Some(1))]);
    let matched = d.findings.iter().filter(|f| f.message.starts_with("The log matches the audio (6 values")).count();
    assert_eq!(matched, 2);
    assert!(!d.blocked());
}

#[test]
fn image_without_a_cue_is_not_a_cd() {
    let dir = tempfile::tempdir().unwrap();
    let mut image = Vec::new();
    for n in 0..3 {
        image.extend(pcm(n));
    }
    let log = eac_log(&toc_rows(0), &log_tracks(None), true, Some(crc32(&image)));
    let flac = fake_file(&["ALBUM=アルバム"], &image);
    let d = import(
        &write(dir.path(), "i.zip", &zip_stored(&[(b"Range.log", true, &log), (b"Range.flac", true, &flac)])),
        &Fake,
    )
    .unwrap();
    assert!(has(&d, FindingKind::Unsupported, Severity::Blocking, "without a cue sheet"));
    assert!(has(&d, FindingKind::Other, Severity::Warning, "imported as \"other\""));
    assert_eq!(d.release.kind, ReleaseKind::Other);
    assert_eq!(d.release.discs[0].tracks.len(), 1);
}

#[test]
fn deflated_members_are_read_decompressed() {
    use std::io::Write;
    let log = eac_log(&toc_rows(0), &log_tracks(None), true, None);
    let cue = track_cue();
    let mut members: Vec<(String, Vec<u8>)> = vec![
        ("Rip/Test.log".into(), log.clone()),
        ("Rip/Test.cue".into(), cue),
        ("Rip/Cover.jpg".into(), vec![7; 500]),
    ];
    for n in 0..3 {
        members.push((format!("Rip/{:02} - Track.flac", n + 1), track_file(n)));
    }
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in &members {
        w.start_file(name.as_str(), o).unwrap();
        w.write_all(data).unwrap();
    }
    let bytes = w.finish().unwrap().into_inner();
    let dir = tempfile::tempdir().unwrap();
    let d = import(&write(dir.path(), "deflated.zip", &bytes), &Fake).unwrap();
    assert_eq!(d.release.kind, ReleaseKind::Cd);
    assert!(has(&d, FindingKind::LogMismatch, Severity::Info, "The log matches the audio (6 values checked)"));
    let log_file = d.release.files.iter().find(|f| f.role == FileRole::Log).unwrap();
    assert_eq!((log_file.blob.0, log_file.size), (*blake3::hash(&log).as_bytes(), log.len() as u64));
    assert_eq!(d.release.discs[0].tracks.len(), 3);
    assert!(!d.blocked(), "{:?}", d.findings);
}

/// A 16-bit stereo 44.1 kHz WAV file.
fn wav(pcm: &[u8]) -> Vec<u8> {
    let mut b = b"RIFF".to_vec();
    b.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    for v in [1u16, 2] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&44_100u32.to_le_bytes());
    b.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    for v in [4u16, 16] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    b.extend_from_slice(pcm);
    b
}

/// With szn-audio's analyzer: a track rip and an image rip of the same disc, as WAV folders, give the same pcm_ids,
/// and both logs bind (the test's CRC and AccurateRip formulas agree with the analyzer's).
#[test]
fn image_and_track_rips_with_the_real_analyzer() {
    let dir = tempfile::tempdir().unwrap();
    let analyzer = szn_audio::Analyzer::new(szn_audio::AudioConfig {
        temp_dir: dir.path().to_path_buf(),
        ..szn_audio::AudioConfig::default()
    });
    let tracks_dir = dir.path().join(TOP);
    std::fs::create_dir(&tracks_dir).unwrap();
    write(&tracks_dir, "Test.log", &eac_log(&toc_rows(0), &log_tracks(None), true, None));
    write(&tracks_dir, "Test.cue", &track_cue());
    for n in 0..3 {
        write(&tracks_dir, &format!("{:02} - Track.wav", n + 1), &wav(&pcm(n)));
    }
    let t = import(&tracks_dir, &analyzer).unwrap();
    let image_dir = dir.path().join("Image");
    std::fs::create_dir(&image_dir).unwrap();
    let image: Vec<u8> = (0..3).flat_map(pcm).collect();
    write(&image_dir, "Range.log", &eac_log(&toc_rows(0), &log_tracks(None), true, Some(crc32(&image))));
    write(&image_dir, "Range.cue", &image_cue(0));
    write(&image_dir, "Range.wav", &wav(&image));
    let i = import(&image_dir, &analyzer).unwrap();
    for d in [&t, &i] {
        assert_eq!(d.release.kind, ReleaseKind::Cd);
        assert!(has(d, FindingKind::LogMismatch, Severity::Info, "The log matches the audio"), "{:?}", d.findings);
        assert!(!d.blocked(), "{:?}", d.findings);
    }
    assert_eq!(i.release.discs[0].cd.as_ref().unwrap().layout, DiscLayout::Image);
    let ids =
        |d: &ReleaseDraft| d.release.discs[0].tracks.iter().map(|t| (t.n, t.pcm_id, t.frames)).collect::<Vec<_>>();
    assert_eq!(ids(&t), ids(&i));
    assert_eq!(ids(&t).len(), 3);
}
