//! Tag writing on every format the importer takes. Files are made at test time with ffmpeg (skipped when it is
//! missing); APE and TAK come from the public samples of ffmpeg's test suite in `SZN_CODEC_SAMPLES` (default
//! /workspace/sazanami/scratch/a1/ext), skipped when absent.

use std::path::{Path, PathBuf};
use std::process::Command;

use szn_model::FileRef;
use szn_model::audio::{AudioAnalyzer, EmbeddedChecksum, TrackSlice};

use super::*;
use crate::analyzer::read_tags;
use crate::flacmeta::{self, Keep};

fn ffmpeg(args: &[&str]) -> bool {
    match Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).status() {
        Ok(s) => s.success(),
        Err(_) => false,
    }
}

/// A one-second stereo sine with tags (and a cover where the format takes one), or `None` without ffmpeg.
fn make(dir: &Path, name: &str, codec: &[&str], cover: bool, meta: &[&str]) -> Option<PathBuf> {
    let png = dir.join("cover.png");
    if !png.exists() && !ffmpeg(&["-f", "lavfi", "-i", "color=c=red:s=8x8", "-frames:v", "1", png.to_str()?]) {
        eprintln!("ffmpeg is missing: tag writing tests on generated files skipped");
        return None;
    }
    let out = dir.join(name);
    let mut args: Vec<&str> = vec!["-f", "lavfi", "-i", "sine=frequency=440:duration=1:sample_rate=44100"];
    if cover {
        args.extend([
            "-i",
            png.to_str()?,
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ]);
    }
    // The WavPack and ALAC encoders take planar samples only.
    let planar = codec.iter().any(|c| ["wavpack", "alac"].contains(c));
    args.extend(["-ac", "2", "-sample_fmt", if planar { "s16p" } else { "s16" }]);
    args.extend(codec);
    for m in meta {
        args.extend(["-metadata", m]);
    }
    args.push(out.to_str()?);
    assert!(ffmpeg(&args), "ffmpeg could not make {name}");
    Some(out)
}

fn analyzer() -> Analyzer {
    Analyzer::default()
}

fn pcm(a: &Analyzer, p: &Path) -> (szn_model::PcmId, EmbeddedChecksum) {
    let slices = [TrackSlice { start: 0, end: None, cd: false, ar_position: None }];
    let r = a.analyze(&FileRef::Path(p.to_path_buf()), &slices).unwrap();
    (r.tracks[0].pcm_id, r.checksum)
}

fn set(edits: &[(&str, &[&str])]) -> Vec<(String, Vec<Vec<u8>>)> {
    edits.iter().map(|(n, vs)| (n.to_string(), vs.iter().map(|v| v.as_bytes().to_vec()).collect())).collect()
}

/// Writes `edits` into a copy of `src` and checks the copy: the tags asked for, the other tags and the pictures as
/// they were, the same audio. Gives the copy back.
fn roundtrip(src: &Path, edits: &[(&str, &[&str])]) -> PathBuf {
    let a = analyzer();
    assert_eq!(writable(&a, &FileRef::Path(src.to_path_buf())), Ok(()), "{}", src.display());
    let old = read_tags(&a, &FileRef::Path(src.to_path_buf())).unwrap();
    let new = comments::replace(&old.file.comments, &set(edits));
    assert!(!comments::same_values(&old.file.comments, &new), "the edits change nothing in {}", src.display());
    let dst = src.with_file_name(format!("fixed-{}", src.file_name().unwrap().to_string_lossy()));
    let made = write(&a, src, &dst, &new).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    assert_eq!(made, Written::Copy, "{}", src.display());
    let back = read_tags(&a, &FileRef::Path(dst.clone())).unwrap();
    assert!(
        comments::same_values(&back.file.comments, &new),
        "{}: {:?} != {:?}",
        src.display(),
        comments::by_name(&back.file.comments),
        comments::by_name(&new)
    );
    assert_eq!(back.file.pictures, old.file.pictures);
    assert_eq!(back.pictures, old.pictures);
    let (before, _) = pcm(&a, src);
    let (after, check) = pcm(&a, &dst);
    assert_eq!(before, after, "{}: the audio changed", src.display());
    assert_ne!(check, EmbeddedChecksum::Mismatch);
    dst
}

fn values(p: &Path, name: &str) -> Vec<String> {
    let t = read_tags(&analyzer(), &FileRef::Path(p.to_path_buf())).unwrap();
    comments::by_name(&t.file.comments)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.iter().map(|x| String::from_utf8_lossy(x).into_owned()).collect())
        .unwrap_or_default()
}

const META: &[&str] = &["title=Old", "artist=Someone", "album=Album", "genre=Rock", "date=2021", "comment=Note"];

fn edits() -> Vec<(&'static str, &'static [&'static str])> {
    vec![("TITLE", &["New title, 新しい"]), ("ARTIST", &["One", "Two"]), ("MOOD", &["calm"]), ("GENRE", &[])]
}

#[test]
fn flac_keeps_everything_else_byte_for_byte() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = make(dir.path(), "a.flac", &["-c:a", "flac"], true, META) else { return };
    let dst = roundtrip(&src, &edits());
    assert_eq!(values(&dst, "TITLE"), ["New title, 新しい"]);
    assert_eq!(values(&dst, "ARTIST"), ["One", "Two"]);
    assert_eq!(values(&dst, "ALBUM"), ["Album"]);
    assert!(values(&dst, "GENRE").is_empty());
    // Every block but VORBIS_COMMENT and every audio byte are the old ones.
    let (a, b) = (std::fs::read(&src).unwrap(), std::fs::read(&dst).unwrap());
    let ma = flacmeta::read_meta(&mut &a[..], Keep::All).unwrap();
    let mb = flacmeta::read_meta(&mut &b[..], Keep::All).unwrap();
    assert_eq!(a[ma.audio_offset as usize..], b[mb.audio_offset as usize..]);
    let others = |m: &flacmeta::FlacMeta| {
        m.blocks.iter().filter(|b| b.kind != flacmeta::VORBIS_COMMENT).cloned().collect::<Vec<_>>()
    };
    assert_eq!(others(&ma), others(&mb));
    assert!(ma.blocks.iter().any(|b| b.kind == flacmeta::PICTURE));
    // Comments of other names keep their bytes and order.
    let vc = |m: &flacmeta::FlacMeta| {
        let b = m.blocks.iter().find(|b| b.kind == flacmeta::VORBIS_COMMENT).unwrap();
        flacmeta::VorbisComment::parse(&b.data).unwrap()
    };
    let (va, vb) = (vc(&ma), vc(&mb));
    assert_eq!(va.vendor, vb.vendor);
    let keep = |v: &flacmeta::VorbisComment| {
        v.comments
            .iter()
            .filter(|c| !matches!(comments::name(c).as_deref(), Some("TITLE" | "ARTIST" | "MOOD" | "GENRE")))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(keep(&va), keep(&vb));
}

#[test]
fn flac_with_id3_before_and_no_comment_block() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = make(dir.path(), "plain.flac", &["-c:a", "flac", "-map_metadata", "-1"], false, &[]) else {
        return;
    };
    // Drop the VORBIS_COMMENT block and put a small ID3v2 tag in front.
    let bytes = std::fs::read(&src).unwrap();
    let meta = flacmeta::read_meta(&mut &bytes[..], Keep::All).unwrap();
    let blocks: Vec<_> = meta.blocks.iter().filter(|b| b.kind != flacmeta::VORBIS_COMMENT).cloned().collect();
    let mut id3 = b"ID3\x03\x00\x00\x00\x00\x00\x0a".to_vec();
    id3.extend_from_slice(&[0; 10]);
    let mut out = id3.clone();
    out.extend_from_slice(&flacmeta::write_header(&meta.streaminfo_raw, &blocks).unwrap());
    out.extend_from_slice(&bytes[meta.audio_offset as usize..]);
    let src2 = dir.path().join("bare.flac");
    std::fs::write(&src2, &out).unwrap();
    let dst = roundtrip(&src2, &[("TITLE", &["Added"])]);
    assert_eq!(values(&dst, "TITLE"), ["Added"]);
    assert!(std::fs::read(&dst).unwrap().starts_with(&id3));
}

#[test]
fn wav_info_and_id3() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = make(dir.path(), "a.wav", &["-c:a", "pcm_s16le"], false, META) else { return };
    let dst = roundtrip(&src, &edits());
    assert_eq!(values(&dst, "ALBUM"), ["Album"]);
    // Once more on the fixed copy: the ID3v2 tag made by the first write is edited in place.
    roundtrip(&dst, &[("MOOD", &["warm"]), ("TITLE", &["Third"])]);
}

#[test]
fn aiff_text_chunks_and_id3() {
    let dir = tempfile::tempdir().unwrap();
    let Some(src) = make(dir.path(), "a.aiff", &["-c:a", "pcm_s16be", "-write_id3v2", "1"], false, META) else {
        return;
    };
    let dst = roundtrip(&src, &edits());
    assert_eq!(values(&dst, "ALBUM"), ["Album"]);
}

#[test]
fn alac_mp4() {
    let dir = tempfile::tempdir().unwrap();
    let meta = [META, &["track=3/12", "disc=1/2", "album_artist=Band"]].concat();
    let Some(src) = make(dir.path(), "a.m4a", &["-c:a", "alac"], true, &meta) else { return };
    let mut e = edits();
    e.push(("TRACKTOTAL", &["13"]));
    let dst = roundtrip(&src, &e);
    assert_eq!(values(&dst, "TRACKNUMBER"), ["3"]);
    assert_eq!(values(&dst, "TRACKTOTAL"), ["13"]);
    assert_eq!(values(&dst, "DISCTOTAL"), ["2"]);
    assert_eq!(values(&dst, "ALBUMARTIST"), ["Band"]);
}

#[test]
fn wavpack_and_tta() {
    let dir = tempfile::tempdir().unwrap();
    let Some(wv) = make(dir.path(), "a.wv", &["-c:a", "wavpack"], false, META) else { return };
    let dst = roundtrip(&wv, &edits());
    assert_eq!(values(&dst, "ALBUM"), ["Album"]);
    let Some(tta) = make(dir.path(), "a.tta", &["-c:a", "tta"], false, META) else { return };
    roundtrip(&tta, &edits());
}

#[test]
fn ape_and_tak_samples() {
    let dir = std::env::var_os("SZN_CODEC_SAMPLES")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/workspace/sazanami/scratch/a1/ext"));
    let tmp = tempfile::tempdir().unwrap();
    for name in ["luckynight.ape", "lostchord-tak_2_2_0.tak", "luckynight.wv", "luckynight.tta"] {
        let from = dir.join(name);
        if !from.exists() {
            eprintln!("{} is missing: skipped", from.display());
            continue;
        }
        let src = tmp.path().join(name);
        std::fs::copy(&from, &src).unwrap();
        let dst = roundtrip(&src, &[("TITLE", &["Fixed"]), ("MOOD", &["calm", "warm"])]);
        // Everything before the APEv2 tag is the old bytes.
        let (a, b) = (std::fs::read(&src).unwrap(), std::fs::read(&dst).unwrap());
        let cut = ape_start(&a);
        assert!(cut > a.len() / 2 && b.len() > cut && a[..cut] == b[..cut], "{name}: the bytes before the tag changed");
        if a[a.len() - 128..].starts_with(b"TAG") {
            assert!(b.ends_with(&a[a.len() - 128..]), "{name}: the ID3v1 tag is not kept at the end");
        }
    }
}

/// Where a file's APEv2 tag starts (its header, when it has one), or where it would go (before an ID3v1 tag).
fn ape_start(b: &[u8]) -> usize {
    let mut n = b.len();
    if n >= 128 && &b[n - 128..n - 125] == b"TAG" {
        n -= 128;
    }
    if n < 32 || &b[n - 32..n - 24] != b"APETAGEX" {
        return n;
    }
    let le = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize;
    n - le(n - 20) - if le(n - 12) & (1 << 31) != 0 { 32 } else { 0 }
}

/// A fake APEv2 file: audio bytes, a tag with a header, an ID3v1 tag.
fn ape_file(items: &[(&str, u32, &[u8])], header: bool, version: u32) -> Vec<u8> {
    let mut body = Vec::new();
    for (k, flags, v) in items {
        body.extend_from_slice(&(v.len() as u32).to_le_bytes());
        body.extend_from_slice(&flags.to_le_bytes());
        body.extend_from_slice(k.as_bytes());
        body.push(0);
        body.extend_from_slice(v);
    }
    let edge = |extra: u32| {
        let mut b = b"APETAGEX".to_vec();
        b.extend_from_slice(&version.to_le_bytes());
        b.extend_from_slice(&(body.len() as u32 + 32).to_le_bytes());
        b.extend_from_slice(&(items.len() as u32).to_le_bytes());
        b.extend_from_slice(&((if header { 1u32 << 31 } else { 0 }) | extra).to_le_bytes());
        b.extend_from_slice(&[0; 8]);
        b
    };
    let mut f = b"wvpk-audio-bytes".to_vec();
    if header {
        f.extend(edge(1 << 29));
    }
    f.extend_from_slice(&body);
    f.extend(edge(0));
    let mut v1 = b"TAG".to_vec();
    v1.resize(128, b' ');
    f.extend(v1);
    f
}

#[test]
fn apev2_items_keep_their_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("x.wv");
    std::fs::write(
        &src,
        ape_file(
            &[
                ("Title", 0, b"Old"),
                ("Cover Art (Front)", 2, b"c.jpg\0\xff\xd8\xff\xe0"),
                ("Year", 1, b"2020"),
                ("Artist", 0, b"A\0B"),
                ("Genre", 0, b"Rock"),
            ],
            true,
            2000,
        ),
    )
    .unwrap();
    let dst = dir.path().join("y.wv");
    apev2::write(&src, &dst, &set(&[("ARTIST", &["C"]), ("DATE", &["2024"]), ("Mood", &["calm"]), ("GENRE", &[])]))
        .unwrap();
    let mut r = std::fs::File::open(&dst).unwrap();
    let len = r.metadata().unwrap().len();
    let t = crate::tags::from_apev2_file(&mut r, len).unwrap();
    let got: Vec<String> = t.file.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    assert_eq!(got, ["TITLE=Old", "DATE=2024", "ARTIST=C", "MOOD=calm"]);
    assert_eq!(t.pictures, [b"\xff\xd8\xff\xe0".to_vec()]);
    let b = std::fs::read(&dst).unwrap();
    assert!(b.starts_with(b"wvpk-audio-bytesAPETAGEX"));
    assert_eq!(&b[b.len() - 128..b.len() - 125], b"TAG");
    // The old "Year" item was read-only (flag 1) and keeps that flag and its key spelling.
    assert!(b.windows(5).any(|w| w == b"Year\0"));
    assert!(b.windows(6).any(|w| w == b"Title\0"));
}

#[test]
fn not_writable() {
    let dir = tempfile::tempdir().unwrap();
    let mut r = std::io::Cursor::new(ape_file(&[("Title", 0, b"Old")], false, 1000));
    let len = r.get_ref().len() as u64;
    assert_eq!(apev2::check(&mut r, len), Err("This file has an APEv1 tag.".into()));
    let mut lead = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
    lead.extend(ape_file(&[("Title", 0, b"Old")], false, 2000));
    let len = lead.len() as u64;
    assert!(apev2::check(&mut std::io::Cursor::new(lead), len).is_err());
    let Some(src) = make(dir.path(), "two.flac", &["-c:a", "flac"], false, META) else { return };
    let bytes = std::fs::read(&src).unwrap();
    let meta = flacmeta::read_meta(&mut &bytes[..], Keep::All).unwrap();
    let mut blocks = meta.blocks.clone();
    let vc = blocks.iter().find(|b| b.kind == flacmeta::VORBIS_COMMENT).unwrap().clone();
    blocks.push(vc);
    let mut out = flacmeta::write_header(&meta.streaminfo_raw, &blocks).unwrap();
    out.extend_from_slice(&bytes[meta.audio_offset as usize..]);
    std::fs::write(&src, out).unwrap();
    let a = analyzer();
    assert_eq!(
        writable(&a, &FileRef::Path(src.clone())),
        Err("This FLAC file has more than one VORBIS_COMMENT block.".into())
    );
    assert!(write(&a, &src, &dir.path().join("no.flac"), &[b"TITLE=x".to_vec()]).is_err());
    assert!(!dir.path().join("no.flac").exists());
}
