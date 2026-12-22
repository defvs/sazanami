//! Bug hunt, data area C (import, rip logs and checks): failing tests that show each finding. Each is ignored with
//! its finding's id; run them with `cargo test -p szn-rip --test hunt_c -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::fake::{Fake, cd_values, fake_file, noise, write, zip_stored};
use common::{LogTrack, eac_log, rows};
use std::collections::BTreeMap;
use szn_model::audio::CdTrackPosition;
use szn_model::release::{FileRole, ReleaseKind};

use szn_rip::import::import;
use szn_rip::tagedit::{self, set_one, shown};

/// Three tracks of 10, 7 and 12 sectors after `htoa` sectors of hidden track one audio.
const SECTORS: [u32; 3] = [10, 7, 12];
const HTOA: u32 = 5;

fn pcm(n: usize) -> Vec<u8> {
    noise(n as u32 + 1, SECTORS[n] as usize * 588)
}

// DATA-16.
/// A track rip with an HTOA file (track 0) that carries no album tags, as EAC leaves a range copied by hand: the
/// release title, artist, date and catalog come from track 1's tags, not from the folder name, and a tag fix of
/// track 1's ALBUM moves the release title along.
#[test]
fn htoa_file_does_not_hide_the_album_tags() {
    let mut e = Vec::new();
    let mut lba = HTOA;
    for (i, s) in SECTORS.iter().enumerate() {
        e.push((i as u32 + 1, lba, true));
        lba += s;
    }
    let toc = rows(&e, lba);
    let tracks: Vec<LogTrack> = (0..3)
        .map(|i| {
            let p = CdTrackPosition { first_audio: i == 0, last_audio: i == 2 };
            let v = cd_values(&pcm(i), Some(p));
            LogTrack { n: i as u32 + 1, crc: v.crc32, crc_skip_zero: None, ar: vec![(2, v.ar.unwrap().ar2)] }
        })
        .collect();
    let log = eac_log(&toc, &tracks, true, None);
    let top = "My Rip";
    let mut m: Vec<(Vec<u8>, Vec<u8>)> = vec![
        (format!("{top}/Rip.log").into_bytes(), log),
        (format!("{top}/00 - Hidden.flac").into_bytes(), fake_file(&["TITLE=Hidden"], &noise(77, HTOA as usize * 588))),
    ];
    for n in 0..3 {
        let t = format!("TITLE=Song {}", n + 1);
        let k = format!("TRACKNUMBER={}", n + 1);
        let f = fake_file(
            &["ALBUM=Album", "ALBUMARTIST=Circle", "DATE=2019-05-06", "CATALOGNUMBER=CAT-9", &t, &k],
            &pcm(n),
        );
        m.push((format!("{top}/{:02} - Song.flac", n + 1).into_bytes(), f));
    }
    let refs: Vec<(&[u8], bool, &[u8])> = m.iter().map(|(a, c)| (a.as_slice(), true, c.as_slice())).collect();
    let dir = tempfile::tempdir().unwrap();
    let d = import(&write(dir.path(), &format!("{top}.zip"), &zip_stored(&refs)), &Fake).unwrap();
    let r = &d.release;
    assert_eq!(r.kind, ReleaseKind::Cd, "{:?}", d.findings);
    let ns: Vec<u32> = r.discs[0].tracks.iter().map(|t| t.n).collect();
    assert_eq!(ns, [0, 1, 2, 3], "the hidden file is track 0");
    assert_eq!(
        (r.title.as_str(), r.artist.as_str(), r.date.as_deref(), r.catalog.as_deref()),
        ("Album", "Circle", Some("2019-05-06"), Some("CAT-9")),
        "the release fields come from track 1's tags, not the HTOA file's (missing) ones"
    );
    // A tag fix of the first numbered track's ALBUM: the release title, which came from it, follows.
    let base = d.tags.clone().unwrap();
    let path = r.discs[0].tracks[1].path.clone().unwrap();
    let file = base.files.iter().find(|f| f.path.as_deref() == Some(&path)).unwrap();
    let wanted = BTreeMap::from([(path, set_one(&shown(file), "ALBUM", "Album (Remaster)"))]);
    let mut d = d;
    tagedit::apply(&mut d, &base, &wanted).unwrap();
    assert_eq!(d.release.title, "Album (Remaster)", "the title follows track 1's ALBUM");
}

// DATA-44.
/// A release split into discs by DISCNUMBER tags (all files in one folder): a cover at the release's root belongs
/// to the whole release, not to disc 1.
#[test]
fn root_files_of_tag_split_discs_belong_to_no_disc() {
    let a = fake_file(&["ALBUM=X", "DISCNUMBER=1", "TRACKNUMBER=1"], &noise(1, 600));
    let b = fake_file(&["ALBUM=X", "DISCNUMBER=2", "TRACKNUMBER=1"], &noise(2, 600));
    let zip = zip_stored(&[
        (b"X/a.flac", true, &a),
        (b"X/b.flac", true, &b),
        (b"X/cover.jpg", true, b"\xff\xd8cover"),
        (b"X/notes.txt", true, b"notes"),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let d = import(&write(dir.path(), "X.zip", &zip), &Fake).unwrap();
    let r = &d.release;
    assert_eq!(r.discs.len(), 2, "two discs by tag");
    let discs: Vec<(Option<&str>, Option<u32>)> = r
        .files
        .iter()
        .filter(|f| f.role != FileRole::Tags && f.role != FileRole::Thumb)
        .map(|f| (f.path.as_deref(), f.disc))
        .collect();
    assert_eq!(discs, [(Some("cover.jpg"), None), (Some("notes.txt"), None)]);
}

// DATA-24.
/// An image rip whose image was renamed after ripping ("Range.flac" to "Album.flac"; the cue still says
/// `FILE "Range.wav"`): the folder's only cue, with one `FILE`, slices the disc's only audio file, and the review
/// says so.
#[test]
fn renamed_image_keeps_its_cue() {
    let mut e = Vec::new();
    let mut lba = 0;
    for (i, s) in SECTORS.iter().enumerate() {
        e.push((i as u32 + 1, lba, true));
        lba += s;
    }
    let toc = rows(&e, lba);
    let mut image = Vec::new();
    for n in 0..3 {
        image.extend(pcm(n));
    }
    let tracks: Vec<LogTrack> = (0..3)
        .map(|i| {
            let p = CdTrackPosition { first_audio: i == 0, last_audio: i == 2 };
            let v = cd_values(&pcm(i), Some(p));
            LogTrack { n: i as u32 + 1, crc: v.crc32, crc_skip_zero: None, ar: vec![(2, v.ar.unwrap().ar2)] }
        })
        .collect();
    let log = eac_log(&toc, &tracks, true, Some(common::fake::crc32(&image)));
    let mut cue = String::from("PERFORMER \"Circle\"\r\nTITLE \"Album\"\r\nFILE \"Range.wav\" WAVE\r\n");
    let mut at = 0;
    for (i, s) in SECTORS.iter().enumerate() {
        cue.push_str(&format!("  TRACK {:02} AUDIO\r\n    INDEX 01 00:{:02}:{:02}\r\n", i + 1, at / 75, at % 75));
        at += s;
    }
    let flac = fake_file(&["ALBUM=Album", "ALBUMARTIST=Circle"], &image);
    let zip = zip_stored(&[
        (b"Album/Range.log", true, &log),
        (b"Album/Range.cue", true, cue.as_bytes()),
        (b"Album/Album.flac", true, &flac),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let d = import(&write(dir.path(), "Album.zip", &zip), &Fake).unwrap();
    let msgs: Vec<&str> = d.findings.iter().map(|f| f.message.as_str()).collect();
    assert!(!d.blocked(), "signing is blocked: {msgs:?}");
    assert_eq!(d.release.kind, ReleaseKind::Cd, "{msgs:?}");
    assert_eq!(d.release.discs[0].tracks.len(), 3);
    assert!(
        msgs.contains(&"Range.cue names Range.wav; it is used for Album.flac, the only audio file beside it."),
        "{msgs:?}"
    );
    // With two cues beside the image, neither naming it, none is guessed.
    let zip = zip_stored(&[
        (b"Album/Range.log", true, &log),
        (b"Album/Range.cue", true, cue.as_bytes()),
        (b"Album/Other.cue", true, cue.as_bytes()),
        (b"Album/Album.flac", true, &flac),
    ]);
    let d = import(&write(dir.path(), "Album2.zip", &zip), &Fake).unwrap();
    assert!(d.blocked(), "{:?}", d.findings);
}
