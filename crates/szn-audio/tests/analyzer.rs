//! The analyzer on the golden vectors and on small files made here.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::io::Write;
use std::path::{Path, PathBuf};

use md5::Digest;
use szn_audio::Analyzer;
use szn_audio::pcm::{header, pack};
use szn_model::{AudioAnalyzer, CdTrackPosition, EmbeddedChecksum, Error, FileRef, PcmFormat, TrackSlice};
use szn_vectors::{array, bytes, hash, lcg_samples, load, uint};

fn whole(cd: bool) -> TrackSlice {
    TrackSlice { start: 0, end: None, cd, ar_position: None }
}

fn slice(start: u64, end: Option<u64>) -> TrackSlice {
    TrackSlice { start, end, cd: false, ar_position: None }
}

fn s_of(format: &PcmFormat, body: &[u8]) -> Vec<u8> {
    [header(format).to_vec(), body.to_vec()].concat()
}

fn write(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

fn zip_of(dir: &Path, members: &[(&str, &[u8], bool)]) -> PathBuf {
    let p = dir.join("test.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
    for (name, data, deflate) in members {
        let method = if *deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        z.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap();
    p
}

fn member(zip: &Path, name: &str) -> FileRef {
    FileRef::ZipMember { zip: zip.to_path_buf(), raw_name: name.as_bytes().to_vec() }
}

/// A canonical WAV file (PCM, 44-byte header).
pub fn wav(format: &PcmFormat, body: &[u8]) -> Vec<u8> {
    let fs = format.frame_size() as u32;
    let mut w = Vec::new();
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + body.len() as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes());
    w.extend_from_slice(&format.channels.to_le_bytes());
    w.extend_from_slice(&format.rate.to_le_bytes());
    w.extend_from_slice(&(format.rate * fs).to_le_bytes());
    w.extend_from_slice(&(fs as u16).to_le_bytes());
    w.extend_from_slice(&format.bits.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(body.len() as u32).to_le_bytes());
    w.extend_from_slice(body);
    w
}

#[test]
fn flac_inputs() {
    let v = load("pcm.json");
    let a = Analyzer::default();
    for case in array(&v["flac_inputs"]) {
        let dir = tempfile::tempdir().unwrap();
        let flac = bytes(&case["flac"]);
        let bits = uint(&case["bits"]) as u32;
        let ch = uint(&case["channels"]) as usize;
        let frames = uint(&case["frames"]);
        let format = PcmFormat { rate: uint(&case["rate"]) as u32, bits: bits as u16, channels: ch as u16 };
        let samples = lcg_samples(uint(&case["generator"]["seed"]) as u32, frames as usize * ch, bits);
        let first: Vec<i64> = array(&case["first_samples"]).iter().map(|x| x.as_i64().unwrap()).collect();
        assert_eq!(samples[..8].iter().map(|&x| i64::from(x)).collect::<Vec<_>>(), first);
        let mut body = Vec::new();
        pack(&samples, format.bits, &mut body);
        let s = s_of(&format, &body);
        assert_eq!(*blake3::hash(&s).as_bytes(), hash(&case["pcm_id"]));

        let path = write(dir.path(), "a.flac", &flac);
        let fa = a.analyze(&FileRef::Path(path.clone()), &[whole(true)]).unwrap();
        assert_eq!(fa.format, format);
        assert_eq!(fa.frames, frames);
        assert_eq!(fa.checksum, EmbeddedChecksum::Match);
        assert_eq!(fa.orig.size, flac.len() as u64);
        assert_eq!(fa.orig.blake3, *blake3::hash(&flac).as_bytes());
        let t = &fa.tracks[0];
        assert_eq!(t.pcm_id.0, hash(&case["pcm_id"]));
        assert_eq!(t.pcm_id.0, hash(&case["s_blake3"]));
        assert_eq!(t.md5.to_vec(), bytes(&case["md5"]));
        assert_eq!(t.frames, frames);
        assert_eq!(t.cd.is_some(), format == PcmFormat::CD);

        // Slices.
        let fs = format.frame_size() as usize;
        let cuts = [(0u64, Some(100u64)), (100, Some(600)), (250, None), (599, None)];
        let slices: Vec<_> = cuts.iter().map(|&(s, e)| slice(s, e)).collect();
        let fa = a.analyze(&FileRef::Path(path.clone()), &slices).unwrap();
        assert_eq!(fa.checksum, EmbeddedChecksum::Match, "whole-file MD5 with several slices");
        for (t, (s, e)) in fa.tracks.iter().zip(cuts) {
            let e = e.unwrap_or(frames);
            let part = &body[s as usize * fs..e as usize * fs];
            assert_eq!(t.pcm_id.0, *blake3::hash(&s_of(&format, part)).as_bytes());
            assert_eq!(t.md5, <[u8; 16]>::from(md5::Md5::digest(part)));
            assert_eq!(t.frames, e - s);
        }
        for bad in [slice(0, Some(601)), slice(600, None), slice(10, Some(10))] {
            assert!(matches!(a.analyze(&FileRef::Path(path.clone()), &[bad]), Err(Error::Invalid(_))));
        }

        // Probe.
        let p = a.probe(&FileRef::Path(path.clone())).unwrap();
        assert_eq!(p.format, Ok(format));
        assert_eq!(p.frames, Some(frames));

        // ZIP members, stored and deflated.
        let z = zip_of(dir.path(), &[("dir/stored.flac", &flac, false), ("deflated.flac", &flac, true)]);
        for name in ["dir/stored.flac", "deflated.flac"] {
            let fz = a.analyze(&member(&z, name), &[whole(false)]).unwrap();
            assert_eq!(fz.tracks[0].pcm_id.0, hash(&case["pcm_id"]), "{name}");
            assert_eq!(fz.orig.blake3, *blake3::hash(&flac).as_bytes());
            assert_eq!(fz.checksum, EmbeddedChecksum::Match);
            assert_eq!(a.probe(&member(&z, name)).unwrap().format, Ok(format));
        }
        assert!(matches!(a.analyze(&member(&z, "missing.flac"), &[whole(false)]), Err(Error::Io(_))));

        // A wrong STREAMINFO MD5 is reported, not refused.
        let mut wrong = flac.clone();
        wrong[30] ^= 1;
        let p = write(dir.path(), "md5.flac", &wrong);
        let fa = a.analyze(&FileRef::Path(p), &[whole(false)]).unwrap();
        assert_eq!(fa.checksum, EmbeddedChecksum::Mismatch);
        assert_eq!(fa.tracks[0].pcm_id.0, hash(&case["pcm_id"]));

        // A damaged frame is an error, never a silent gap.
        for at in [flac.len() / 2, flac.len() - 3] {
            let mut bad = flac.clone();
            bad[at] ^= 0x10;
            let p = write(dir.path(), "bad.flac", &bad);
            let r = a.analyze(&FileRef::Path(p), &[whole(false)]);
            assert!(matches!(r, Err(Error::Encoding(_))), "flipped byte {at}: {r:?}");
        }
        // A cut file too.
        let p = write(dir.path(), "cut.flac", &flac[..flac.len() - 100]);
        assert!(a.analyze(&FileRef::Path(p), &[whole(false)]).is_err());
    }
}

/// The track bodies of cd.json, generated as its description says.
fn cd_body(t: &szn_vectors::Value) -> Vec<u8> {
    let frames = uint(&t["frames"]) as usize;
    let mut s = lcg_samples(uint(&t["generator"]["seed"]) as u32, frames * 2, 16);
    for (key, chans) in [("zero", &[0usize, 1][..]), ("zero_left", &[0][..]), ("zero_right", &[1][..])] {
        for r in array(&t["generator"][key]) {
            for f in uint(&r[0]) as usize..uint(&r[1]) as usize {
                for &c in chans {
                    s[2 * f + c] = 0;
                }
            }
        }
    }
    let mut b = Vec::new();
    pack(&s, 16, &mut b);
    assert_eq!(*blake3::hash(&b).as_bytes(), hash(&t["body_blake3"]));
    b
}

#[test]
fn cd_vectors_through_wav() {
    let v = load("cd.json");
    let a = Analyzer::default();
    let dir = tempfile::tempdir().unwrap();
    for disc in array(&v["discs"]) {
        let tracks = array(&disc["tracks"]);
        let bodies: Vec<Vec<u8>> = tracks.iter().map(cd_body).collect();
        let pos = |t: &szn_vectors::Value| CdTrackPosition {
            first_audio: t["first_audio"].as_bool().unwrap(),
            last_audio: t["last_audio"].as_bool().unwrap(),
        };
        let check = |facts: &szn_model::TrackAudioFacts, t: &szn_vectors::Value| {
            let cd = facts.cd.unwrap();
            assert_eq!(u64::from(cd.crc32), uint(&t["crc32"]));
            assert_eq!(u64::from(cd.crc32_skip_zero), uint(&t["crc32_skip_zero"]));
            let ar = cd.ar.unwrap();
            assert_eq!((u64::from(ar.ar1), u64::from(ar.ar2)), (uint(&t["ar1"]), uint(&t["ar2"])));
            assert_eq!(facts.pcm_id.0, hash(&t["pcm_id"]));
        };
        // Track layout: one WAV per track.
        for (t, b) in tracks.iter().zip(&bodies) {
            let p = write(dir.path(), "t.wav", &wav(&PcmFormat::CD, b));
            let s = TrackSlice { start: 0, end: None, cd: true, ar_position: Some(pos(t)) };
            let fa = a.analyze(&FileRef::Path(p), &[s]).unwrap();
            assert_eq!(fa.checksum, EmbeddedChecksum::Absent);
            check(&fa.tracks[0], t);
        }
        // Image layout: one WAV, a slice per track, and the whole image.
        let image = bodies.concat();
        let p = write(dir.path(), "image.wav", &wav(&PcmFormat::CD, &image));
        let mut slices = Vec::new();
        let mut start = 0;
        for t in tracks {
            let end = start + uint(&t["frames"]);
            slices.push(TrackSlice { start, end: Some(end), cd: true, ar_position: Some(pos(t)) });
            start = end;
        }
        slices.push(whole(true));
        let fa = a.analyze(&FileRef::Path(p), &slices).unwrap();
        for (facts, t) in fa.tracks.iter().zip(tracks) {
            check(facts, t);
        }
        let img = fa.tracks.last().unwrap().cd.unwrap();
        assert_eq!(u64::from(img.crc32), uint(&disc["image_crc32"]));
        assert_eq!(u64::from(img.crc32_skip_zero), uint(&disc["image_crc32_skip_zero"]));
        assert!(img.ar.is_none());
    }
}

#[test]
fn not_audio() {
    let a = Analyzer::default();
    let dir = tempfile::tempdir().unwrap();
    let p = write(dir.path(), "x.txt", b"hello, this is not audio at all");
    let probe = a.probe(&FileRef::Path(p.clone())).unwrap();
    assert!(probe.format.is_err());
    assert!(matches!(a.analyze(&FileRef::Path(p), &[whole(false)]), Err(Error::Unsupported(_))));
    let p = write(dir.path(), "empty", b"");
    assert!(a.probe(&FileRef::Path(p.clone())).unwrap().format.is_err());
}

#[test]
fn thumbnail_of_png() {
    let a = Analyzer::default();
    let img = image::RgbaImage::from_fn(600, 300, |x, _| image::Rgba([255, 0, 0, if x < 300 { 0 } else { 255 }]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let t = a.thumbnail(&png).unwrap();
    let back = image::load_from_memory(&t).unwrap().to_rgb8();
    assert_eq!(back.dimensions(), (256, 128));
    let left = back.get_pixel(10, 64).0;
    let right = back.get_pixel(250, 64).0;
    assert!(left.iter().all(|&c| c > 240), "transparent on white: {left:?}");
    assert!(right[0] > 230 && right[1] < 30, "{right:?}");
}
