//! Pieces of the owner's sample tracks (SZN_SAMPLES, default /workspace/sazanami/samples), read in place. Skipped
//! with a message when the folder is missing. Run in release mode:
//!
//! `cargo test --release -p szn-audio --test pieces -- --nocapture`
//!
//! For a 16-bit and a 24-bit track (stored ZIP members) and a deflated member: the outboard computed from the
//! library equals the one of `S` decoded here, whose root is the analyzer's pcm_id; every piece served, with original
//! frames passed through and re-encoded, decodes to its bytes of `S` and passes the outboard; passed-through pieces
//! are the file's own frame bytes; damaged pieces are refused.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use szn_audio::flacindex::FrameIndex;
use szn_audio::flacmeta::{self, Keep, StreamInfo};
use szn_audio::obcache::OutboardCache;
use szn_audio::outboard::{check_piece, outboard};
use szn_audio::pcm::{self, piece_bounds};
use szn_audio::pieces::{FlacMode, FlacPieceDecoder, LibraryPieces, SLACK};
use szn_audio::track::{MemLocator, TrackLocation, decode_track};
use szn_audio::trackcache::TrackCache;
use szn_audio::{Analyzer, AudioConfig};
use szn_model::{
    AudioAnalyzer, ContentId, Error, FileRef, PcmFormat, PcmId, PieceAudio, PieceDecoder, PieceSource, Result,
    TrackShape, TrackSlice,
};

fn samples_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("SZN_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/samples".into()));
    if dir.join("cd").is_dir() || dir.join("digital").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipped: no sample folder at {} (set SZN_SAMPLES)", dir.display());
        None
    }
}

/// The `.flac` members of the ZIPs in `dir`, in name order, each with whether it is compressed.
fn flac_members(dir: &Path) -> Vec<(FileRef, bool)> {
    let mut zips: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("zip")))
        .collect();
    zips.sort();
    let mut out = Vec::new();
    for zip in zips {
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        for i in 0..z.len() {
            let f = z.by_index_raw(i).unwrap();
            if f.name_raw().to_ascii_lowercase().ends_with(b".flac") {
                let compressed = f.compression() != zip::CompressionMethod::Stored;
                out.push((FileRef::ZipMember { zip: zip.clone(), raw_name: f.name_raw().to_vec() }, compressed));
            }
        }
    }
    out
}

fn read_all(file: &FileRef) -> Vec<u8> {
    szn_audio::source::read_with(file, |r| {
        let mut out = Vec::new();
        r.read_to_end(&mut out)?;
        Ok(out)
    })
    .unwrap()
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

fn check_track(name: &str, file: FileRef, expect_bits: u16, cache_dir: &Path) {
    let t0 = Instant::now();
    let analyzer = Analyzer::new(AudioConfig::default());
    let whole = TrackSlice { start: 0, end: None, cd: false, ar_position: None };
    let analysis = analyzer.analyze(&file, &[whole]).unwrap();
    let format = analysis.format;
    assert_eq!(format.bits, expect_bits, "{name}");
    let loc = TrackLocation { file: file.clone(), start: 0, frames: analysis.frames, format };
    let mut s = SBytes(Vec::new(), 16);
    decode_track(&analyzer, &loc, &mut s).unwrap();
    let s = s.0;
    let (root, ob) = outboard(&s);
    let pcm_id = PcmId(root);
    assert_eq!(pcm_id, analysis.tracks[0].pcm_id, "{name}");
    let shape = TrackShape { pcm_id, format, frames: analysis.frames };
    let original = read_all(&file);
    let stored = szn_audio::source::open_seekable(&file).unwrap().is_some();
    let index = FrameIndex::build(&mut std::io::Cursor::new(&original), original.len() as u64).unwrap().unwrap();
    println!(
        "{name}: {} Hz, {} bits, {} frames, S of {} bytes, {} pieces, {} member; analysed and decoded in {:.1} s",
        format.rate,
        format.bits,
        shape.frames,
        s.len(),
        pcm::piece_count(s.len() as u64),
        if stored { "stored" } else { "deflated" },
        t0.elapsed().as_secs_f64()
    );

    for mode in [FlacMode::PassThrough, FlacMode::Encode] {
        let dir = cache_dir.join(format!("{name} {mode:?}"));
        let locator = Arc::new(MemLocator::new());
        locator.insert(pcm_id, loc.clone());
        let tracks = Arc::new(TrackCache::open(&dir.join("tracks"), 1 << 30).unwrap());
        let obs = OutboardCache::open(&dir.join("outboards"), 1 << 30, analyzer.clone())
            .unwrap()
            .with_tracks(locator.clone(), Some(tracks.clone()));
        let obs = Arc::new(obs);
        let t1 = Instant::now();
        let (size, got_ob) = obs.get(&ContentId(pcm_id.0)).unwrap().unwrap();
        assert!(size == s.len() as u64 && got_ob == ob, "{name}: outboard from the library");
        let ob_secs = t1.elapsed().as_secs_f64();
        let mut lp = LibraryPieces::new(analyzer.clone(), locator, tracks.clone()).with_outboards(obs);
        lp.flac_mode = mode;
        let t2 = Instant::now();
        let n = pcm::piece_count(s.len() as u64);
        let (mut passed, mut flac_bytes) = (0, 0usize);
        for k in 0..n {
            let p = lp.piece_audio(&pcm_id, k).unwrap().unwrap();
            let got = FlacPieceDecoder.decode_piece(&shape, k, &p).unwrap();
            let b = piece_bounds(s.len() as u64, format.frame_size(), k).unwrap();
            assert!(got == s[b.b0 as usize..b.b1 as usize], "{name} {mode:?}: piece {k}");
            check_piece(&pcm_id.0, s.len() as u64, &ob, k, &got).unwrap();
            flac_bytes += p.flac.len();
            if let Some(i) = index.marks.iter().position(|m| m.0 == p.first_frame)
                && original.get(index.marks[i].1 as usize..index.marks[i].1 as usize + p.flac.len() - 42)
                    == Some(&p.flac[42..])
            {
                passed += 1;
            }
            if k == 1 {
                refusals(name, &shape, k, &p, &index, &original);
            }
        }
        assert!(lp.piece_audio(&pcm_id, n).unwrap().is_none());
        match (mode, stored) {
            (FlacMode::PassThrough, true) => assert_eq!(passed, n, "{name}: every piece passed through"),
            (_, true) => assert_eq!(passed, 0, "{name}: re-encoded pieces are not the file's frames"),
            (_, false) => assert!(tracks.contains(&pcm_id), "{name}: materialised"),
        }
        println!(
            "  {mode:?}: outboard from the library in {ob_secs:.1} s; {n} pieces served, decoded and checked in {:.1} s \
             ({passed} of the file's own frames), {:.2} MiB of FLAC for {:.2} MiB of S",
            t2.elapsed().as_secs_f64(),
            flac_bytes as f64 / f64::from(1 << 20),
            s.len() as f64 / f64::from(1 << 20)
        );
    }
}

/// Damaged versions of a good piece are refused.
fn refusals(name: &str, shape: &TrackShape, k: u32, good: &PieceAudio, index: &FrameIndex, original: &[u8]) {
    let dec = |p: &PieceAudio| FlacPieceDecoder.decode_piece(shape, k, p);
    let invalid = |r: Result<Vec<u8>>| matches!(r, Err(Error::Invalid(_)));
    for at in [42 + 20, good.flac.len() / 2, good.flac.len() - 2] {
        let mut p = good.clone();
        p.flac[at] ^= 0x04;
        assert!(dec(&p).is_err(), "{name}: bit flipped at {at}");
    }
    let mut p = good.clone();
    let mut si = StreamInfo::parse(&p.flac[8..42]).unwrap();
    si.bits = if shape.format.bits == 16 { 24 } else { 16 };
    p.flac[8..42].copy_from_slice(&si.to_bytes());
    assert!(invalid(dec(&p)), "{name}: wrong STREAMINFO");
    let b = piece_bounds(shape.s_len(), shape.format.frame_size(), k).unwrap();
    let mut p = good.clone();
    p.first_frame = b.f0 + 1;
    assert!(invalid(dec(&p)), "{name}: first_frame after f0");
    // The file's own frames from the piece's first one to past f1 + 65535.
    let i = index.marks.partition_point(|m| m.0 <= good.first_frame) - 1;
    let j = index.marks.partition_point(|m| m.0 < b.f1 + SLACK + 1);
    if j < index.marks.len() {
        let mut long = flacmeta::write_header(&good.flac[8..42].try_into().unwrap(), &[]).unwrap();
        long.extend_from_slice(&original[index.marks[i].1 as usize..index.marks[j].1 as usize]);
        let p = PieceAudio { first_frame: index.marks[i].0, flac: long };
        assert!(invalid(dec(&p)), "{name}: too many frames");
    }
    let meta = flacmeta::read_meta(&mut &good.flac[..], Keep::StreamInfo).unwrap();
    assert_eq!(meta.audio_offset, 42);
}

#[test]
fn sample_pieces() {
    let Some(dir) = samples_dir() else { return };
    // Picked by property, not by name: the first stored and the first compressed 16-bit CD track, and the first
    // 24-bit digital track (stored if there is one).
    let analyzer = Analyzer::new(AudioConfig::default());
    let bits = |f: &FileRef| analyzer.probe(f).ok().and_then(|p| p.format.ok()).map(|f| f.bits);
    let cd = flac_members(&dir.join("cd"));
    let digital = flac_members(&dir.join("digital"));
    let stored16 = cd.iter().find(|(f, c)| !c && bits(f) == Some(16));
    let deflated16 = cd.iter().find(|(f, c)| *c && bits(f) == Some(16));
    let hires = digital.iter().filter(|(f, _)| bits(f) == Some(24));
    let track24 = hires.clone().find(|(_, c)| !c).or_else(|| hires.clone().next());
    let (Some(stored16), Some(deflated16), Some(track24)) = (stored16, deflated16, track24) else {
        eprintln!("skipped: the samples need a stored and a compressed 16-bit CD FLAC and a 24-bit digital FLAC");
        return;
    };
    let cache = tempfile::tempdir().unwrap();
    check_track("16-bit", stored16.0.clone(), 16, cache.path());
    check_track("24-bit", track24.0.clone(), 24, cache.path());
    check_track("deflated", deflated16.0.clone(), 16, cache.path());
}
