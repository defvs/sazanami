//! TAK, APE, WavPack and TTA through ffmpeg, on the public lossless samples of ffmpeg's test suite (the
//! `lossless-audio` folder: luckynight.{flac,ape,tta,wv} and lostchord-tak_{1_0,2_2_0}.tak), read from
//! SZN_CODEC_SAMPLES (default /workspace/sazanami/scratch/a1/ext). Skipped with a message when missing.
//!
//! Every encoding of luckynight decodes to the pcm_id of the FLAC, and the embedded checksums are checked; both TAK
//! 1.0 file of lostchord is refused (ffmpeg cannot decode it) and the TAK 2.2 file decodes.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::path::PathBuf;

use szn_audio::Analyzer;
use szn_model::{AudioAnalyzer, EmbeddedChecksum, Error, FileRef, TrackSlice};

fn dir() -> Option<PathBuf> {
    let d = PathBuf::from(
        std::env::var("SZN_CODEC_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/scratch/a1/ext".into()),
    );
    if d.join("luckynight.flac").is_file() {
        Some(d)
    } else {
        eprintln!("skipped: no codec samples at {} (set SZN_CODEC_SAMPLES)", d.display());
        None
    }
}

const WHOLE: TrackSlice = TrackSlice { start: 0, end: None, cd: true, ar_position: None };

#[test]
fn codec_samples() {
    let Some(d) = dir() else { return };
    let a = Analyzer::default();
    let flac = a.analyze(&FileRef::Path(d.join("luckynight.flac")), &[WHOLE]).unwrap();
    assert_eq!(flac.checksum, EmbeddedChecksum::Match);
    for (name, want) in [
        ("luckynight.ape", EmbeddedChecksum::Match),
        ("luckynight.tta", EmbeddedChecksum::Absent),
        ("luckynight.wv", EmbeddedChecksum::Absent),
    ] {
        let f = FileRef::Path(d.join(name));
        let r = a.analyze(&f, &[WHOLE]).unwrap_or_else(|e| panic!("{name}: {e}"));
        eprintln!("{name}: {:?} {} frames, checksum {:?}", r.format, r.frames, r.checksum);
        assert_eq!(r.tracks[0].pcm_id, flac.tracks[0].pcm_id, "{name}");
        assert_eq!(r.tracks[0].cd, flac.tracks[0].cd, "{name}");
        assert_eq!(r.checksum, want, "{name}");
        let p = a.probe(&f).unwrap();
        assert_eq!(p.format, Ok(r.format));
        assert_eq!(p.frames, Some(r.frames));
        let comments: Vec<String> = p.tags.comments.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect();
        eprintln!("  tags: {comments:?}");
    }
    // ffmpeg cannot decode TAK 1.0's features: refused, not taken for damage.
    let old = a.analyze(&FileRef::Path(d.join("lostchord-tak_1_0.tak")), &[WHOLE]);
    assert!(matches!(old, Err(Error::Unsupported(_))), "{old:?}");
    let name = "lostchord-tak_2_2_0.tak";
    let f = FileRef::Path(d.join(name));
    let r = a.analyze(&f, &[WHOLE]).unwrap_or_else(|e| panic!("{name}: {e}"));
    eprintln!("{name}: {:?} {} frames, checksum {:?}", r.format, r.frames, r.checksum);
    assert_ne!(r.checksum, EmbeddedChecksum::Mismatch, "{name}");
    let p = a.probe(&f).unwrap();
    assert_eq!(p.format, Ok(r.format));
    assert_eq!(p.frames, Some(r.frames));
}
