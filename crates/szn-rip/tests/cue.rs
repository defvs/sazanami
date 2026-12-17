//! Cue sheets: separate and embedded, INDEX 00/01, HTOA, data tracks, and the encodings rippers write.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use encoding_rs::SHIFT_JIS;
use szn_rip::cue::{CueIndex, CueSheet, ImageSlice};
use szn_rip::text;
use szn_rip::toc::Toc;

const IMAGE: &str = "REM GENRE Anime\r
REM DATE 2019\r
REM DISCID 1A02B303\r
REM COMMENT \"ExactAudioCopy v1.6\"\r
CATALOG 4580000000001\r
PERFORMER \"テストサークル\"\r
TITLE \"一枚目のアルバム\"\r
FILE \"テストサークル - 一枚目のアルバム.flac\" WAVE\r
  TRACK 01 AUDIO\r
    TITLE \"序曲\"\r
    PERFORMER \"テストサークル\"\r
    ISRC JPX000000001\r
    INDEX 00 00:00:00\r
    INDEX 01 00:32:00\r
  TRACK 02 AUDIO\r
    TITLE \"二曲目\"\r
    FLAGS DCP PRE\r
    INDEX 00 03:59:70\r
    INDEX 01 04:01:70\r
  TRACK 03 AUDIO\r
    TITLE \"三曲目\"\r
    INDEX 01 07:00:00\r
";

fn check_image(c: &CueSheet) {
    assert!(c.problems.is_empty(), "{:?}", c.problems);
    assert_eq!(c.title.as_deref(), Some("一枚目のアルバム"));
    assert_eq!(c.performer.as_deref(), Some("テストサークル"));
    assert_eq!(c.catalog.as_deref(), Some("4580000000001"));
    assert_eq!(c.rem("DATE"), Some("2019"));
    assert_eq!(c.rem("COMMENT"), Some("ExactAudioCopy v1.6"));
    assert_eq!(c.files.len(), 1);
    assert_eq!(c.files[0].name, "テストサークル - 一枚目のアルバム.flac");
    assert_eq!(c.tracks.len(), 3);
    assert_eq!(c.tracks[0].title.as_deref(), Some("序曲"));
    assert_eq!(c.tracks[0].isrc.as_deref(), Some("JPX000000001"));
    assert_eq!(c.tracks[1].flags, ["DCP", "PRE"]);
    assert_eq!(c.tracks[1].index0(), Some(CueIndex { number: 0, file: 0, sectors: 3 * 4500 + 59 * 75 + 70 }));
    assert!(c.is_image());
    // Track 1's INDEX 01 at 32 seconds: the HTOA is track 0. Gaps go to the previous track.
    let s = c.image_slices().unwrap();
    assert_eq!(
        s,
        [
            ImageSlice { n: 0, start: 0, end: Some(32 * 75 * 588) },
            ImageSlice { n: 1, start: 32 * 75 * 588, end: Some((4 * 4500 + 75 + 70) * 588) },
            ImageSlice { n: 2, start: (4 * 4500 + 75 + 70) * 588, end: Some(7 * 4500 * 588) },
            ImageSlice { n: 3, start: 7 * 4500 * 588, end: None },
        ]
    );
}

#[test]
fn encodings() {
    // UTF-8 with and without a BOM, Shift_JIS (no BOM), UTF-16LE with a BOM, UTF-16BE without one.
    let mut bom = vec![0xEF, 0xBB, 0xBF];
    bom.extend_from_slice(IMAGE.as_bytes());
    let (sjis, _, bad) = SHIFT_JIS.encode(IMAGE);
    assert!(!bad);
    let mut le = vec![0xFF, 0xFE];
    le.extend(IMAGE.encode_utf16().flat_map(u16::to_le_bytes));
    let be: Vec<u8> = IMAGE.encode_utf16().flat_map(u16::to_be_bytes).collect();
    for (bytes, enc) in [
        (IMAGE.as_bytes().to_vec(), "UTF-8"),
        (bom, "UTF-8"),
        (sjis.into_owned(), "Shift_JIS"),
        (le, "UTF-16LE"),
        (be, "UTF-16BE"),
    ] {
        let c = CueSheet::parse(&bytes);
        assert_eq!(c.encoding, enc);
        check_image(&c);
    }
}

#[test]
fn embedded_vorbis_comment() {
    // A CUESHEET Vorbis comment holds the same text (A1's tag reader gives its value as bytes).
    let c = CueSheet::parse_decoded(&text::decode(IMAGE.replace("\r\n", "\n").as_bytes()));
    check_image(&c);
}

/// A FLAC CUESHEET block body: CD, three tracks (the second a data track) and the lead-out.
fn flac_block(lead_out: u64) -> Vec<u8> {
    let mut b = Vec::new();
    let mut cat = b"4580000000001".to_vec();
    cat.resize(128, 0);
    b.extend(cat);
    b.extend(88200u64.to_be_bytes());
    b.push(0x80);
    b.extend([0u8; 258]);
    b.push(4);
    let track = |b: &mut Vec<u8>, offset: u64, n: u8, data: bool, idx: &[(u64, u8)]| {
        b.extend(offset.to_be_bytes());
        b.push(n);
        let mut isrc = if n == 1 { b"JPX000000001".to_vec() } else { vec![0; 12] };
        isrc.resize(12, 0);
        b.extend(isrc);
        b.push(if data { 0x80 } else { 0 });
        b.extend([0u8; 13]);
        b.push(idx.len() as u8);
        for &(o, num) in idx {
            b.extend(o.to_be_bytes());
            b.push(num);
            b.extend([0u8; 3]);
        }
    };
    track(&mut b, 0, 1, false, &[(0, 0), (588 * 150, 1)]);
    track(&mut b, 588 * 20_000, 2, false, &[(0, 1)]);
    track(&mut b, 588 * 40_000, 3, true, &[(0, 1)]);
    track(&mut b, lead_out, 170, false, &[]);
    b
}

#[test]
fn flac_cuesheet_block() {
    let body = flac_block(588 * 60_000);
    let c = CueSheet::from_flac_block(&body).unwrap();
    assert_eq!(c.catalog.as_deref(), Some("4580000000001"));
    assert_eq!(c.tracks.len(), 3);
    assert_eq!(c.tracks[0].index0().unwrap().sectors, 0);
    assert_eq!(c.tracks[0].start().unwrap().sectors, 150);
    assert_eq!(c.tracks[0].isrc.as_deref(), Some("JPX000000001"));
    assert_eq!(c.data_tracks(), [3]);
    // With its 4-byte header too.
    let mut with_header = vec![0x85];
    with_header.extend(&(body.len() as u32).to_be_bytes()[1..]);
    with_header.extend(&body);
    assert_eq!(CueSheet::from_flac_block(&with_header), Some(c.clone()));
    // Truncated or with trailing bytes: refused.
    assert_eq!(CueSheet::from_flac_block(&body[..body.len() - 1]), None);
    let mut long = body.clone();
    long.push(0);
    assert_eq!(CueSheet::from_flac_block(&long), None);
    assert_eq!(CueSheet::from_flac_block(&[]), None);
}

#[test]
fn track_rip_with_gaps_appended() {
    // EAC's "gaps appended to previous track" cue: track 2's INDEX 00 is in track 1's file.
    let c = CueSheet::parse(
        b"FILE \"01 - One.wav\" WAVE\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    INDEX 00 04:10:30\n\
FILE \"02 - Two.wav\" WAVE\n    INDEX 01 00:00:00\n  TRACK 03 AUDIO\n    INDEX 00 03:00:00\nFILE \"03 - Three.wav\" WAVE\n    INDEX 01 00:00:00\n",
    );
    assert!(c.problems.is_empty(), "{:?}", c.problems);
    assert!(!c.is_image());
    assert_eq!(c.image_slices(), None);
    assert_eq!(c.track_files(), [(1, 0), (2, 1), (3, 2)]);
    assert_eq!(c.tracks[1].file, 0, "the TRACK line is under the first FILE");
    assert_eq!(c.tracks[1].index0(), Some(CueIndex { number: 0, file: 0, sectors: 4 * 4500 + 10 * 75 + 30 }));
}

#[test]
fn data_tracks_and_toc() {
    // A mixed-mode CD: track 1 is data; the TOC from the log's table takes the cue's word for it.
    let c = CueSheet::parse(
        b"FILE \"image.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"02.wav\" WAVE\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n",
    );
    assert_eq!(c.data_tracks(), [1]);
    let rows = [
        szn_rip::log::TocRow { n: 1, start: 0, end: 19_999 },
        szn_rip::log::TocRow { n: 2, start: 20_000, end: 64_999 },
    ];
    let t = Toc::from_rows(&rows, &c.data_tracks()).unwrap();
    assert_eq!((t.first_audio(), t.last_audio(), t.has_htoa()), (2, 2, false));
    assert_eq!(t.sectors(2), Some((20_000, 65_000)));
}

#[test]
fn malformed_lines_are_listed() {
    let c = CueSheet::parse(
        b"TRACK 01 AUDIO\nFILE \"a.wav\" WAVE\n  TRACK 00 AUDIO\n  TRACK 01 AUDIO\n    INDEX 01 00:61:00\n    INDEX 01 00:00:00\nBOGUS x\n",
    );
    let lines: Vec<u32> = c.problems.iter().map(|p| p.0).collect();
    assert_eq!(lines, [1, 3, 5, 7]);
    assert_eq!(c.tracks.len(), 1);
    assert_eq!(c.tracks[0].indexes.len(), 1);
}
