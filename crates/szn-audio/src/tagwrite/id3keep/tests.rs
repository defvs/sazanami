//! What lofty keeps of an ID3v2 tag it rewrites in a WAV or AIFF file. The tags are made here byte by byte, with
//! frames few files have: ID3v2.3's dates and frames ID3v2.4 dropped, binary frames, several pictures, comments and
//! user texts, an unknown ID, and the frame flags (grouping, compression, data length indicator,
//! unsynchronisation).

use std::io::{Seek, SeekFrom, Write as _};

use super::*;
use crate::tagwrite::{Written, writable, write};

/// One frame as stored: its ID, its flag bytes and what follows its header.
struct Raw {
    id: &'static str,
    flags: [u8; 2],
    body: Vec<u8>,
}

fn raw(id: &'static str, body: Vec<u8>) -> Raw {
    Raw { id, flags: [0, 0], body }
}

fn size4(n: usize) -> [u8; 4] {
    [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]
}

/// Unsynchronises: a 00 after every FF.
fn unsync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &x in b {
        out.push(x);
        if x == 0xFF {
            out.push(0);
        }
    }
    out
}

/// An ID3v2.`major` tag with these frames and header flags (0x80: unsynchronised, whole for ID3v2.3).
fn tag(major: u8, flags: u8, frames: &[Raw]) -> Vec<u8> {
    let mut body = Vec::new();
    for f in frames {
        // ID3v2.4 unsynchronises each frame.
        let data = if major == 4 && flags & 0x80 != 0 { unsync(&f.body) } else { f.body.clone() };
        body.extend(f.id.as_bytes());
        body.extend(if major == 4 { size4(data.len()) } else { (data.len() as u32).to_be_bytes() });
        body.extend(f.flags);
        body.extend(data);
    }
    if major == 3 && flags & 0x80 != 0 {
        body = unsync(&body);
    }
    body.extend([0; 32]);
    let mut out = b"ID3".to_vec();
    out.extend([major, 0, flags]);
    out.extend(size4(body.len()));
    out.extend(body);
    out
}

/// Text in an encoding: 0 Latin-1, 1 UTF-16 with a byte order mark (little-endian), 2 UTF-16BE, 3 UTF-8.
fn enc(e: u8, s: &str) -> Vec<u8> {
    match e {
        0 => s.chars().map(|c| c as u8).collect(),
        1 => [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect(),
        2 => s.encode_utf16().flat_map(u16::to_be_bytes).collect(),
        _ => s.as_bytes().to_vec(),
    }
}

fn nul(e: u8) -> Vec<u8> {
    if e == 1 || e == 2 { vec![0, 0] } else { vec![0] }
}

/// Strings in an encoding, apart by NUL, after the encoding byte.
fn strs(e: u8, v: &[&str]) -> Vec<u8> {
    let mut out = vec![e];
    for (i, s) in v.iter().enumerate() {
        if i > 0 {
            out.extend(nul(e));
        }
        out.extend(enc(e, s));
    }
    out
}

fn text(id: &'static str, e: u8, v: &[&str]) -> Raw {
    raw(id, strs(e, v))
}

/// A frame with a language, a description and a text (COMM, USLT).
fn lang_text(id: &'static str, e: u8, lang: &str, desc: &str, t: &str) -> Raw {
    raw(id, [vec![e], lang.as_bytes().to_vec(), enc(e, desc), nul(e), enc(e, t)].concat())
}

fn png(rgb: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(3, 2, image::Rgb(rgb));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn apic(e: u8, kind: u8, desc: &str, data: &[u8]) -> Raw {
    raw("APIC", [vec![e], b"image/png\0".to_vec(), vec![kind], enc(e, desc), nul(e), data.to_vec()].concat())
}

fn zlib(b: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(b).unwrap();
    z.finish().unwrap()
}

/// Frames both versions have, text in encoding `e`.
fn common(e: u8) -> Vec<Raw> {
    let priv_data =
        [b"WM/MediaClassPrimaryID\0".to_vec(), vec![0xBC, 0x7D, 0x60, 0xD1, 0xFF, 0x00, 0xFF, 0xE0]].concat();
    vec![
        text("TIT2", e, &["Old title"]),
        text("TPE1", e, &["Someone"]),
        text("TALB", e, &["Album"]),
        raw("PRIV", priv_data),
        raw(
            "GEOB",
            [vec![e], b"application/octet-stream\0".to_vec(), enc(e, "a.bin"), nul(e), enc(e, "blob"), nul(e)]
                .concat()
                .into_iter()
                .chain([0, 1, 2, 0xFF, 0, 3])
                .collect(),
        ),
        raw("UFID", b"http://musicbrainz.org\0f3b3a8f2-1c3c-4b0a-9f0e-6f3b2c1d0e9a".to_vec()),
        raw("POPM", b"someone@example.com\0\xC4\x00\x00\x01\x02".to_vec()),
        raw("PCNT", vec![0, 0, 0, 0x2A]),
        lang_text("USLT", e, "eng", "words", "la la\nla"),
        raw(
            "SYLT",
            [vec![e], b"eng".to_vec(), vec![2, 1], enc(e, "sung"), nul(e)]
                .into_iter()
                .chain([enc(e, "one"), nul(e), 1000u32.to_be_bytes().to_vec()])
                .chain([enc(e, "two"), nul(e), 2000u32.to_be_bytes().to_vec()])
                .collect::<Vec<_>>()
                .concat(),
        ),
        raw("TXXX", strs(e, &["MOOD", "calm"])),
        raw("TXXX", strs(e, &["CATALOGNUMBER", "ABC-123"])),
        raw("TXXX", strs(0, &["Release type", "album"])),
        lang_text("COMM", e, "eng", "", "A note"),
        lang_text("COMM", e, "fra", "ID", "Une remarque"),
        lang_text("COMM", 0, "deu", "x", "y"),
        apic(e, 3, "front", &png([255, 0, 0])),
        apic(e, 4, "back", &png([0, 0, 255])),
        raw("XABC", vec![1, 2, 3, 0, 0xFF, 5]),
        raw("WOAR", b"https://example.com/artist".to_vec()),
        raw("WXXX", [vec![e], enc(e, "shop"), nul(e), b"https://example.com/shop".to_vec()].concat()),
    ]
}

/// An ID3v2.3 tag: the frames of [`common`] in UTF-16, the date in three frames, frames ID3v2.4 dropped.
fn v23() -> Vec<Raw> {
    let mut f = common(1);
    f.extend([
        text("TYER", 0, &["2021"]),
        text("TDAT", 0, &["0403"]),
        text("TIME", 0, &["0506"]),
        raw("RVAD", vec![0x03, 0x10, 0x01, 0x20, 0x00, 0x10, 0, 0, 0, 0]),
        raw("EQUA", vec![0x10, 0x80, 0x64, 0x00, 0x10]),
        text("TSIZ", 1, &["123456"]),
        text("TRDA", 1, &["4 March 2021"]),
        raw("IPLS", strs(1, &["producer", "Someone Else"])),
    ]);
    f
}

/// An ID3v2.4 tag: the frames of [`common`] in UTF-8, a multi-valued user text, text in UTF-16BE.
fn v24() -> Vec<Raw> {
    let mut f = common(3);
    f.extend([
        text("TDRC", 0, &["2021-03-04T05:06"]),
        text("TDOR", 3, &["1999"]),
        raw("TXXX", strs(3, &["ARTISTS", "One", "Two"])),
        text("TCOM", 2, &["Écrit par"]),
        raw("TIPL", strs(3, &["producer", "Someone Else"])),
        raw("WXXX", [vec![2], enc(2, "label"), nul(2), b"https://example.com/label".to_vec()].concat()),
    ]);
    f
}

/// Frames with flags, for an ID3v2.`major` tag, each with what it shows.
fn flagged(major: u8) -> Vec<(&'static str, Raw)> {
    let grouped = strs(0, &["GROUPED", "yes"]);
    let zipped = strs(0, &["ZIPPED", "compressed text, compressed text, compressed text"]);
    let both = strs(0, &["GROUPED AND ZIPPED", "compressed text, compressed text"]);
    let binary = vec![0x10, 0xFF, 0x00, 0xFF, 0xE0, 0x20, 0xFF];
    if major == 3 {
        vec![
            ("grouping", Raw { id: "TXXX", flags: [0, 0x20], body: [vec![0x07], grouped].concat() }),
            (
                "compression",
                Raw {
                    id: "TXXX",
                    flags: [0, 0x80],
                    body: [(zipped.len() as u32).to_be_bytes().to_vec(), zlib(&zipped)].concat(),
                },
            ),
            (
                "status flags",
                Raw { id: "PRIV", flags: [0xE0, 0], body: [b"status\0".to_vec(), binary.clone()].concat() },
            ),
            (
                "grouping and compression",
                Raw {
                    id: "TXXX",
                    flags: [0, 0xA0],
                    body: [(both.len() as u32).to_be_bytes().to_vec(), vec![0x07], zlib(&both)].concat(),
                },
            ),
            (
                "encryption",
                Raw { id: "PRIV", flags: [0, 0x40], body: [vec![0x81], b"enc\0".to_vec(), binary].concat() },
            ),
        ]
    } else {
        vec![
            ("grouping", Raw { id: "TXXX", flags: [0, 0x40], body: [vec![0x07], grouped].concat() }),
            (
                "compression",
                Raw { id: "TXXX", flags: [0, 0x09], body: [size4(zipped.len()).to_vec(), zlib(&zipped)].concat() },
            ),
            (
                "data length indicator",
                Raw {
                    id: "PRIV",
                    flags: [0, 0x01],
                    body: [size4(binary.len() + 4).to_vec(), b"dli\0".to_vec(), binary.clone()].concat(),
                },
            ),
            (
                "unsynchronisation",
                Raw { id: "PRIV", flags: [0, 0x02], body: unsync(&[b"unsync\0".to_vec(), binary.clone()].concat()) },
            ),
            (
                "status flags",
                Raw { id: "PRIV", flags: [0x70, 0], body: [b"status\0".to_vec(), binary.clone()].concat() },
            ),
            (
                "grouping and compression",
                Raw {
                    id: "TXXX",
                    flags: [0, 0x49],
                    body: [vec![0x07], size4(both.len()).to_vec(), zlib(&both)].concat(),
                },
            ),
            (
                "encryption",
                Raw {
                    id: "PRIV",
                    flags: [0, 0x05],
                    body: [vec![0x81], size4(binary.len() + 4).to_vec(), b"enc\0".to_vec(), binary].concat(),
                },
            ),
        ]
    }
}

/// The tags read and saved again by lofty alone, with no flags cleared: the frames lost.
fn lofty_alone(kind: Kind, tags: &[Vec<u8>]) -> std::result::Result<Vec<String>, String> {
    use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
    use lofty::file::AudioFile;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a");
    std::fs::write(&path, small(kind, tags)).unwrap();
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let options = ParseOptions::new().read_properties(false).parsing_mode(ParsingMode::BestAttempt);
    if kind == Kind::Wav {
        let f = lofty::iff::wav::WavFile::read_from(&mut file, options).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).unwrap();
        f.save_to(&mut file, WriteOptions::default()).map_err(|e| e.to_string())?;
    } else {
        let f = lofty::iff::aiff::AiffFile::read_from(&mut file, options).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).unwrap();
        f.save_to(&mut file, WriteOptions::default()).map_err(|e| e.to_string())?;
    }
    drop(file);
    Ok(lost(tags, &tags_at(kind, &path).unwrap(), &[]))
}

/// Whether the writer loses a frame with flags of [`flagged`]: lofty does not write an encrypted frame back right,
/// and reads the extra bytes of an ID3v2.3 frame both grouped and compressed in the ID3v2.4 order.
fn writer_loses(major: u8, what: &str) -> bool {
    what == "encryption" || (major == 3 && what == "grouping and compression")
}

/// lofty writes a WXXX frame's URL in the encoding of its description, where it must be Latin-1; the writer stores
/// such a frame in UTF-8.
fn utf16_url(f: &Raw) -> bool {
    f.id == "WXXX" && matches!(f.body[0], 1 | 2)
}

/// One tag tried: what it shows, and whether the writer and lofty alone lose frames of it.
struct Case {
    what: String,
    tag: Vec<u8>,
    writer_loses: bool,
    lofty_loses: bool,
}

/// What is tried: every frame in one tag, each frame alone (with a title), each frame with flags, two frames lofty
/// takes for one, and every frame in an unsynchronised tag.
fn cases(major: u8) -> Vec<Case> {
    let frames = || if major == 3 { v23() } else { v24() };
    let e = if major == 3 { 1 } else { 3 };
    let title = || text("TIT2", e, &["x"]);
    let case = |what: String, tag: Vec<u8>, writer_loses: bool, lofty_loses: bool| Case {
        what,
        tag,
        writer_loses,
        lofty_loses: writer_loses || lofty_loses,
    };
    let mut out = vec![case("every frame".into(), tag(major, 0, &frames()), false, frames().iter().any(utf16_url))];
    for f in frames() {
        let (what, lofty_loses) = (format!("{} alone", f.id), utf16_url(&f));
        let t = if f.id == "TIT2" { tag(major, 0, &[f]) } else { tag(major, 0, &[title(), f]) };
        out.push(case(what, t, false, lofty_loses));
    }
    for (what, f) in flagged(major) {
        let lofty_loses = !["grouping", "status flags"].contains(&what);
        out.push(case(what.into(), tag(major, 0, &[title(), f]), writer_loses(major, what), lofty_loses));
    }
    let twice = [raw("TXXX", strs(e, &["MOOD", "calm"])), raw("TXXX", strs(e, &["MOOD", "bright"]))];
    out.push(case("two TXXX of one description".into(), tag(major, 0, &twice), true, true));
    out.push(case("two TIT2".into(), tag(major, 0, &[title(), text("TIT2", e, &["y"])]), true, true));
    out.push(case("tag unsynchronisation".into(), tag(major, 0x80, &frames()), false, true));
    out
}

/// What rewriting a tag in a WAV or AIFF file keeps, frame by frame: the writer (`trial`, as `writable` runs it)
/// keeps every frame but an encrypted one, an ID3v2.3 one both grouped and compressed, and the second of two frames
/// lofty takes for one; lofty alone also loses the frames stored with flags and a UTF-16 WXXX frame's URL.
#[test]
fn rewriting_keeps_unusual_frames() {
    let mut table = String::new();
    let mut wrong = Vec::new();
    for kind in [Kind::Wav, Kind::Aiff] {
        for major in [3u8, 4] {
            for c in cases(major) {
                let ours = trial(kind, std::slice::from_ref(&c.tag)).map_err(|e| e.to_string());
                let alone = lofty_alone(kind, std::slice::from_ref(&c.tag));
                table += &format!("{kind:?} ID3v2.{major} {}: writer {ours:?}, lofty alone {alone:?}\n", c.what);
                if ours.as_ref().is_ok_and(Vec::is_empty) == c.writer_loses
                    || alone.as_ref().is_ok_and(Vec::is_empty) == c.lofty_loses
                {
                    wrong.push(format!("{kind:?} ID3v2.{major} {}", c.what));
                }
            }
        }
    }
    println!("{table}");
    assert!(wrong.is_empty(), "not as expected: {wrong:?}\n{table}");
}

/// The names edited are set aside; text encodings, a terminating NUL and the storage flags carry no data; a frame
/// whose flags say it is stored otherwise than it is counts as lost.
#[test]
fn lost_compares_frame_data() {
    let old =
        [tag(4, 0, &[text("TIT2", 0, &["Old"]), text("TPE1", 0, &["Someone"]), raw("PRIV", b"o\0\xFF\x00".to_vec())])];
    let new = [tag(
        4,
        0,
        &[text("TIT2", 3, &["New"]), text("TPE1", 3, &["Someone\0"]), raw("PRIV", b"o\0\xFF\x00".to_vec())],
    )];
    assert_eq!(lost(&old, &new, &["TITLE".to_owned()]), Vec::<String>::new());
    assert_eq!(lost(&old, &new, &[]), ["TIT2"]);
    let stored = |flags: [u8; 2], body: Vec<u8>| tag(4, 0, &[Raw { id: "PRIV", flags, body }]);
    let plain = stored([0, 0], b"o\0\xFF\x00".to_vec());
    let unsynced = stored([0, 0x02], unsync(b"o\0\xFF\x00"));
    let indicated = stored([0, 0x01], [size4(4).to_vec(), b"o\0\xFF\x00".to_vec()].concat());
    let zipped = stored([0, 0x09], [size4(4).to_vec(), zlib(b"o\0\xFF\x00")].concat());
    for t in [&unsynced, &indicated, &zipped] {
        assert_eq!(lost(std::slice::from_ref(t), std::slice::from_ref(&plain), &[]), Vec::<String>::new());
    }
    // As lofty alone writes them: the flags kept, the data plain.
    let flags_only = stored([0, 0x02], b"o\0\xFF\x00".to_vec());
    assert_eq!(lost(&[unsynced], &[flags_only], &[]), ["PRIV"]);
    let flags_only = stored([0, 0x01], b"o\0\xFF\x00".to_vec());
    assert_eq!(lost(&[indicated], &[flags_only], &[]), ["PRIV"]);
    let flags_only = stored([0, 0x09], b"o\0\xFF\x00".to_vec());
    assert_eq!(lost(&[zipped], &[flags_only], &[]).len(), 1);
    // ID3v2.3's date in three frames is one TDRC.
    let old = [tag(3, 0, &[text("TYER", 0, &["2021"]), text("TDAT", 0, &["0403"]), text("TIME", 0, &["0506"])])];
    let same = [tag(4, 0, &[text("TDRC", 3, &["2021-03-04T05:06"])])];
    let day = [tag(4, 0, &[text("TDRC", 3, &["2021-03-04"])])];
    assert_eq!(lost(&old, &same, &[]), Vec::<String>::new());
    assert_eq!(lost(&old, &day, &[]), ["TDRC"]);
    assert_eq!(lost(&old, &day, &["DATE".to_owned()]), Vec::<String>::new());
    // A tag that cannot be read counts as lost.
    let v22 = [b"ID3\x02\0\0".to_vec(), size4(10).to_vec(), b"TT2\0\0\x04\0abc".to_vec()].concat();
    assert_eq!(lost(&[v22], &[], &[]).len(), 1);
}

/// Every frame the writer keeps, with the flags it keeps, in one tag of an ID3v2.`major` file.
fn keepable(major: u8) -> Vec<u8> {
    let mut frames = if major == 3 { v23() } else { v24() };
    frames.extend(flagged(major).into_iter().filter(|f| !writer_loses(major, f.0)).map(|(_, f)| f));
    tag(major, 0x80, &frames)
}

/// A WAV or AIFF file with every kind of frame takes a new title: the other frames stay, ID3v2.3's date as one
/// TDRC, and the audio is the same.
#[test]
fn writes_and_keeps_unusual_frames() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [Kind::Wav, Kind::Aiff] {
        for major in [3u8, 4] {
            let src = dir.path().join(format!("{kind:?}{major}"));
            let dst = dir.path().join(format!("{kind:?}{major}.new"));
            std::fs::write(&src, audio_file(kind, &[keepable(major)])).unwrap();
            assert_eq!(writable(&analyzer(), &FileRef::Path(src.clone())), Ok(()), "{kind:?} {major}");
            let new = fixed(&src, &[("TITLE", &["New title"][..])]);
            assert_eq!(write(&analyzer(), &src, &dst, &new).unwrap(), Written::Copy, "{kind:?} {major}");
            let (old_tags, new_tags) = (tags_at(kind, &src).unwrap(), tags_at(kind, &dst).unwrap());
            assert_eq!(lost(&old_tags, &new_tags, &["TITLE".to_owned()]), Vec::<String>::new(), "{kind:?} {major}");
            assert_eq!(lost(&old_tags, &new_tags, &[]), ["TIT2"], "{kind:?} {major}");
            let back = crate::analyzer::read_tags(&analyzer(), &FileRef::Path(dst.clone())).unwrap();
            let comments: Vec<String> =
                back.file.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect();
            assert!(comments.contains(&"TITLE=New title".to_owned()), "{comments:?}");
            assert!(comments.contains(&"DATE=2021-03-04T05:06".to_owned()), "{comments:?}");
            assert_eq!(pcm(&dst), pcm(&src), "{kind:?} {major}");
        }
    }
}

/// A file whose tag would lose a frame takes no tags: `writable` says so, and `write` finds it and leaves nothing.
/// The tags: two user texts of one description (lofty keeps one), an encrypted frame (lofty writes its extra bytes in
/// the wrong order and size), one with a method symbol lofty does not write.
#[test]
fn a_tag_that_would_lose_frames_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let encrypted = |method: u8| Raw {
        id: "PRIV",
        flags: [0, 0x05],
        body: [vec![method], size4(6).to_vec(), b"enc\0\x01\x02".to_vec()].concat(),
    };
    let twice = |e: u8| [raw("TXXX", strs(e, &["MOOD", "calm"])), raw("TXXX", strs(e, &["MOOD", "bright"]))];
    let tags = [
        (3, twice(1).into_iter().collect::<Vec<_>>()),
        (4, twice(3).into_iter().collect()),
        (4, vec![encrypted(0x81)]),
        (4, vec![encrypted(0x80)]),
    ];
    for kind in [Kind::Wav, Kind::Aiff] {
        for (i, (major, frames)) in tags.iter().enumerate() {
            let src = dir.path().join(format!("{kind:?}{i}"));
            let dst = dir.path().join(format!("{kind:?}{i}.new"));
            let frames: Vec<Raw> = std::iter::once(text("TIT2", 0, &["Old"]))
                .chain(frames.iter().map(|f| Raw { id: f.id, flags: f.flags, body: f.body.clone() }))
                .collect();
            let bytes = audio_file(kind, &[tag(*major, 0, &frames)]);
            std::fs::write(&src, &bytes).unwrap();
            let file = FileRef::Path(src.clone());
            assert_eq!(writable(&analyzer(), &file), Err(LOST.to_owned()), "{kind:?} {i}");
            let new = fixed(&src, &[("TITLE", &["New title"][..])]);
            let made = write(&analyzer(), &src, &dst, &new);
            assert!(matches!(&made, Ok(Written::NotWritable(why)) if why == LOST), "{kind:?} {i}: {made:?}");
            assert!(!dst.exists(), "{kind:?} {i}");
            assert_eq!(std::fs::read(&src).unwrap(), bytes, "{kind:?} {i}");
        }
    }
}

/// A tenth of a second of a stereo sine, as a WAV or AIFF file with these ID3v2 tags.
fn audio_file(kind: Kind, tags: &[Vec<u8>]) -> Vec<u8> {
    let wav = kind == Kind::Wav;
    let frames = 4410u32;
    let mut pcm = Vec::new();
    for i in 0..frames {
        let v = ((f64::from(i) * 440.0 * std::f64::consts::TAU / 44100.0).sin() * 12000.0) as i16;
        for _ in 0..2 {
            pcm.extend(if wav { v.to_le_bytes() } else { v.to_be_bytes() });
        }
    }
    let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = if wav {
        vec![(b"fmt ", vec![1, 0, 2, 0, 0x44, 0xAC, 0, 0, 0x10, 0xB1, 2, 0, 4, 0, 16, 0]), (b"data", pcm)]
    } else {
        let mut comm = vec![0, 2];
        comm.extend(frames.to_be_bytes());
        comm.extend([0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        vec![(b"COMM", comm), (b"SSND", [vec![0; 8], pcm].concat())]
    };
    chunks.extend(tags.iter().map(|t| (if wav { b"id3 " } else { b"ID3 " }, t.clone())));
    let size = |n: usize| if wav { (n as u32).to_le_bytes() } else { (n as u32).to_be_bytes() };
    let mut body = if wav { b"WAVE".to_vec() } else { b"AIFF".to_vec() };
    for (id, data) in chunks {
        body.extend(id);
        body.extend(size(data.len()));
        body.extend(&data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    [if wav { b"RIFF".to_vec() } else { b"FORM".to_vec() }, size(body.len()).to_vec(), body].concat()
}

fn analyzer() -> crate::analyzer::Analyzer {
    crate::analyzer::Analyzer::default()
}

/// The fixes `edits` of the file's tags as `write` takes them.
fn fixed(p: &Path, edits: &[(&str, &[&str])]) -> Vec<Vec<u8>> {
    let old = crate::analyzer::read_tags(&analyzer(), &FileRef::Path(p.to_path_buf())).unwrap();
    let set: Vec<(String, Vec<Vec<u8>>)> =
        edits.iter().map(|(n, vs)| (n.to_string(), vs.iter().map(|v| v.as_bytes().to_vec()).collect())).collect();
    crate::comments::replace(&old.file.comments, &set)
}

fn pcm(p: &Path) -> szn_model::PcmId {
    use szn_model::audio::{AudioAnalyzer, TrackSlice};
    let slices = [TrackSlice { start: 0, end: None, cd: false, ar_position: None }];
    analyzer().analyze(&FileRef::Path(p.to_path_buf()), &slices).unwrap().tracks[0].pcm_id
}
