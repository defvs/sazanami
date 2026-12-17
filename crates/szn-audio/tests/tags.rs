//! Tags snapshots of the owner's sample FLACs (SZN_SAMPLES, default /workspace/sazanami/samples), read in place.
//! Skipped with a message when the folder is missing. Run in release mode:
//!
//! `cargo test --release -p szn-audio --test tags -- --nocapture`
//!
//! For every FLAC member: the snapshot's vendor, comments (raw bytes, file order), pictures (every field as stored,
//! data by hash) and cue sheet equal what a separate reader here finds in the metadata blocks; the snapshot
//! re-embedded into a newly encoded FLAC file reads back the same.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use szn_audio::analyzer::read_tags;
use szn_audio::encode::FlacWriter;
use szn_audio::flacmeta::{Keep, read_meta};
use szn_audio::tags::{from_flac, to_flac_blocks};
use szn_audio::{Analyzer, AudioConfig};
use szn_model::{AudioAnalyzer, FileRef, PcmFormat};

fn samples_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("SZN_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/samples".into()));
    if dir.join("cd").is_dir() || dir.join("digital").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipped: no sample folder at {} (set SZN_SAMPLES)", dir.display());
        None
    }
}

fn flac_members(dir: &Path) -> Vec<FileRef> {
    let mut zips: Vec<PathBuf> = ["cd", "digital"]
        .iter()
        .filter_map(|d| std::fs::read_dir(dir.join(d)).ok())
        .flatten()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "zip"))
        .collect();
    zips.sort();
    let mut out = Vec::new();
    for zip in zips {
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        for i in 0..z.len() {
            let f = z.by_index_raw(i).unwrap();
            if f.name_raw().to_ascii_lowercase().ends_with(b".flac") {
                out.push(FileRef::ZipMember { zip: zip.clone(), raw_name: f.name_raw().to_vec() });
            }
        }
    }
    out
}

fn u32be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The metadata blocks of a FLAC stream, read here without the crate's reader.
fn blocks(r: &mut dyn Read) -> Vec<(u8, Vec<u8>)> {
    let mut m = [0u8; 10];
    r.read_exact(&mut m[..4]).unwrap();
    if &m[..3] == b"ID3" {
        r.read_exact(&mut m[4..]).unwrap();
        let size = m[6..10].iter().fold(0u64, |a, &b| (a << 7) | u64::from(b)) + if m[5] & 0x10 != 0 { 10 } else { 0 };
        std::io::copy(&mut r.take(size), &mut std::io::sink()).unwrap();
        r.read_exact(&mut m[..4]).unwrap();
    }
    assert_eq!(&m[..4], b"fLaC");
    let mut out = Vec::new();
    loop {
        let mut h = [0u8; 4];
        r.read_exact(&mut h).unwrap();
        let mut data = vec![0u8; u32::from_be_bytes([0, h[1], h[2], h[3]]) as usize];
        r.read_exact(&mut data).unwrap();
        out.push((h[0] & 0x7f, data));
        if h[0] & 0x80 != 0 {
            return out;
        }
    }
}

#[derive(Default)]
struct Counts {
    files: usize,
    comments: usize,
    not_utf8: usize,
    without_eq: usize,
    pictures: usize,
    zero_size_pictures: usize,
    cuesheets: usize,
    reembedded: usize,
}

#[test]
fn sample_tags() {
    let Some(dir) = samples_dir() else { return };
    let analyzer = Analyzer::new(AudioConfig::default());
    let tmp = tempfile::tempdir().unwrap();
    let mut n = Counts::default();
    for file in flac_members(&dir) {
        let name = match &file {
            FileRef::ZipMember { raw_name, .. } => String::from_utf8_lossy(raw_name).into_owned(),
            FileRef::Path(p) => p.display().to_string(),
        };
        let raw = szn_audio::source::read_with(&file, |r| Ok(blocks(r))).unwrap();
        let tags = read_tags(&analyzer, &file).unwrap();
        let probe = analyzer.probe(&file).unwrap();
        assert_eq!(probe.tags, tags.file, "{name}: probe and read_tags");
        let t = &tags.file;
        assert!(t.path.is_none() && t.disc.is_none() && t.n.is_none());

        // Vorbis comments: the first block's vendor, every block's comments in order.
        let mut vendor = None;
        let mut comments = Vec::new();
        for (_, d) in raw.iter().filter(|b| b.0 == 4) {
            let vl = u32le(d, 0) as usize;
            vendor.get_or_insert_with(|| d[4..4 + vl].to_vec());
            let count = u32le(d, 4 + vl);
            let mut p = 8 + vl;
            for _ in 0..count {
                let l = u32le(d, p) as usize;
                comments.push(d[p + 4..p + 4 + l].to_vec());
                p += 4 + l;
            }
        }
        assert_eq!(t.vendor, vendor.unwrap_or_default(), "{name}: vendor");
        assert_eq!(t.comments, comments, "{name}: comments");
        n.comments += comments.len();
        n.not_utf8 += comments.iter().filter(|c| std::str::from_utf8(c).is_err()).count();
        n.without_eq += comments.iter().filter(|c| !c.contains(&b'=')).count();

        // Pictures, every field as stored.
        let pics: Vec<&Vec<u8>> = raw.iter().filter(|b| b.0 == 6).map(|b| &b.1).collect();
        assert_eq!(t.pictures.len(), pics.len(), "{name}: pictures");
        assert_eq!(tags.pictures.len(), pics.len());
        for ((p, data), d) in t.pictures.iter().zip(&tags.pictures).zip(pics) {
            let ml = u32be(d, 4) as usize;
            let dl = u32be(d, 8 + ml) as usize;
            let at = 12 + ml + dl;
            assert_eq!(p.picture_type, u32be(d, 0));
            assert_eq!(p.mime.as_bytes(), &d[8..8 + ml]);
            assert_eq!(p.desc, &d[12 + ml..12 + ml + dl]);
            let dims = [u32be(d, at), u32be(d, at + 4), u32be(d, at + 8), u32be(d, at + 12)];
            assert_eq!([p.width, p.height, p.depth, p.colors], dims, "{name}: picture fields");
            let len = u32be(d, at + 16) as usize;
            assert_eq!(&data[..], &d[at + 20..at + 20 + len]);
            assert_eq!(p.blob.0, *blake3::hash(data).as_bytes());
            n.pictures += 1;
            n.zero_size_pictures += usize::from(p.width == 0 && p.height == 0);
        }
        let cue = raw.iter().find(|b| b.0 == 5).map(|b| b.1.clone());
        n.cuesheets += usize::from(cue.is_some());
        assert_eq!(t.cuesheet, cue, "{name}: cue sheet");

        // Re-embedded into a new FLAC file (a second of audio), then read back.
        let format = probe.format.clone().unwrap();
        let blocks = to_flac_blocks(t, &tags.pictures).unwrap();
        let mut w = FlacWriter::new(Cursor::new(Vec::new()), format, &blocks).unwrap();
        let ch = usize::from(format.channels);
        let samples: Vec<i32> = (0..format.rate as usize * ch).map(|i| ((i * 7919) % 2001) as i32 - 1000).collect();
        w.push(&samples).unwrap();
        let (out, _) = w.finish().unwrap();
        let out = out.into_inner();
        let back = from_flac(&read_meta(&mut &out[..], Keep::Tags).unwrap()).unwrap();
        assert_eq!(back, tags, "{name}: re-embedded");
        let p = tmp.path().join("re.flac");
        std::fs::write(&p, &out).unwrap();
        let again = read_tags(&analyzer, &FileRef::Path(p.clone())).unwrap();
        assert_eq!(again, tags, "{name}: re-embedded, read as a file");
        let fa = analyzer.probe(&FileRef::Path(p)).unwrap();
        assert_eq!(fa.format, Ok(format as PcmFormat));
        n.reembedded += 1;
        n.files += 1;
    }
    println!(
        "{} FLAC files: {} comments ({} not UTF-8, {} without '='), {} pictures ({} stored as 0×0), {} cue sheets; \
         {} re-embedded and read back the same",
        n.files, n.comments, n.not_utf8, n.without_eq, n.pictures, n.zero_size_pictures, n.cuesheets, n.reembedded
    );
    assert!(n.files > 0);
}
