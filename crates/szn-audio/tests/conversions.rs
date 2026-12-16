//! Conversions of two sample tracks (the shortest 16-bit CD track and the shortest 24-bit digital track of
//! SZN_SAMPLES, default /workspace/sazanami/samples) with the reference tools: every lossless conversion keeps the
//! pcm_id, every file v1 refuses is refused with a reason. Needs `flac`, `metaflac`, `ffmpeg`, `wavpack` and
//! `wvunpack`; skipped with a message when they or the samples are missing. Run in release mode:
//!
//! `cargo test --release -p szn-audio --test conversions -- --nocapture`

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use szn_audio::Analyzer;
use szn_audio::pcm::unpack;
use szn_model::{AudioAnalyzer, EmbeddedChecksum, Error, FileRef, PcmFormat, PcmId, TrackSlice};

const WHOLE: TrackSlice = TrackSlice { start: 0, end: None, cd: false, ar_position: None };
const TOOLS: [&str; 5] = ["flac", "metaflac", "ffmpeg", "wavpack", "wvunpack"];

fn have(tool: &str) -> bool {
    Command::new(tool).arg("--help").output().is_ok()
}

fn run(cmd: &mut Command) {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(out.status.success(), "{cmd:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// ffmpeg with `args`, the last being the output; only the audio is kept (the samples carry cover pictures).
fn ffmpeg(args: &[&str]) {
    let (out, args) = args.split_last().unwrap();
    run(Command::new("ffmpeg").args(["-nostdin", "-v", "error", "-y"]).args(args).args(["-map", "0:a", out]));
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Rate, channels and bits from a FLAC file's STREAMINFO.
fn streaminfo_format(head: &[u8]) -> PcmFormat {
    let b = &head[8..42];
    PcmFormat {
        rate: (u32::from(b[10]) << 12) | (u32::from(b[11]) << 4) | (u32::from(b[12]) >> 4),
        channels: u16::from((b[12] >> 1) & 7) + 1,
        bits: (u16::from(b[12] & 1) << 4 | u16::from(b[13] >> 4)) + 1,
    }
}

/// The shortest FLAC member of the ZIPs in `dir` with this many bits: (zip, raw name, size).
fn shortest(dir: &Path, bits: u16) -> Option<(PathBuf, Vec<u8>)> {
    let mut best: Option<(u64, PathBuf, Vec<u8>)> = None;
    let mut zips: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.map(|e| e.unwrap().path()).collect();
    zips.sort();
    for zip in zips.into_iter().filter(|p| p.extension().is_some_and(|e| e == "zip")) {
        let mut a = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        for i in 0..a.len() {
            let mut f = a.by_index(i).unwrap();
            if !String::from_utf8_lossy(f.name_raw()).to_lowercase().ends_with(".flac") {
                continue;
            }
            let (size, raw) = (f.size(), f.name_raw().to_vec());
            if best.as_ref().is_some_and(|b| b.0 <= size) {
                continue;
            }
            let mut head = [0u8; 42];
            f.read_exact(&mut head).unwrap();
            if streaminfo_format(&head).bits == bits {
                best = Some((size, zip.clone(), raw));
            }
        }
    }
    best.map(|(_, z, r)| (z, r))
}

/// The samples of a plain PCM WAV file (16 or 24 bits in 2 or 3 bytes), which are the body of S.
fn wav_body(path: &Path) -> Vec<u8> {
    let w = std::fs::read(path).unwrap();
    let mut i = 12;
    while i + 8 <= w.len() {
        let len = u32::from_le_bytes(w[i + 4..i + 8].try_into().unwrap()) as usize;
        if &w[i..i + 4] == b"data" {
            return w[i + 8..i + 8 + len].to_vec();
        }
        i += 8 + len + (len & 1);
    }
    panic!("no data chunk in {}", path.display());
}

/// A WAVE_FORMAT_EXTENSIBLE file with `valid` bits in `container`-bit samples, from LSB-aligned samples.
fn wav_ext(format: &PcmFormat, container: u16, valid: u16, samples: &[i32], low_bits: u32) -> Vec<u8> {
    let cb = usize::from(container / 8);
    let shift = u32::from(container - valid);
    let mut data = Vec::with_capacity(samples.len() * cb);
    for &v in samples {
        let x = ((v as i64) << shift) as u32 | low_bits;
        data.extend_from_slice(&x.to_le_bytes()[..cb]);
    }
    let block = cb as u16 * format.channels;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&0xfffeu16.to_le_bytes());
    fmt.extend_from_slice(&format.channels.to_le_bytes());
    fmt.extend_from_slice(&format.rate.to_le_bytes());
    fmt.extend_from_slice(&(format.rate * u32::from(block)).to_le_bytes());
    fmt.extend_from_slice(&block.to_le_bytes());
    fmt.extend_from_slice(&container.to_le_bytes());
    fmt.extend_from_slice(&22u16.to_le_bytes());
    fmt.extend_from_slice(&valid.to_le_bytes());
    fmt.extend_from_slice(&(if format.channels == 1 { 4u32 } else { 3 }).to_le_bytes());
    fmt.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
    let mut w = Vec::new();
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    w.extend_from_slice(&fmt);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    [b"RIFF".to_vec(), (w.len() as u32).to_le_bytes().to_vec(), w].concat()
}

struct Case<'a> {
    a: &'a Analyzer,
    dir: &'a Path,
    pcm_id: PcmId,
    format: PcmFormat,
    kept: usize,
    refused: usize,
}

impl Case<'_> {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn keeps(&mut self, name: &str, checksum: Option<EmbeddedChecksum>) {
        let f = FileRef::Path(self.path(name));
        let r = self.a.analyze(&f, &[WHOLE]).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(r.tracks[0].pcm_id, self.pcm_id, "{name}: pcm_id");
        assert_eq!(r.format, self.format, "{name}");
        if let Some(c) = checksum {
            assert_eq!(r.checksum, c, "{name}: checksum");
        }
        let p = self.a.probe(&f).unwrap_or_else(|e| panic!("{name}: probe: {e}"));
        assert_eq!(p.format, Ok(self.format), "{name}: probe");
        eprintln!("  kept   {name}: checksum {:?}", r.checksum);
        self.kept += 1;
    }

    /// Refused by `analyze`, and already by `probe`.
    fn refuses(&mut self, name: &str, reason: &str) {
        self.refuses_decoding(name, reason);
        let f = FileRef::Path(self.path(name));
        let p = self.a.probe(&f).unwrap_or_else(|e| panic!("{name}: probe: {e}"));
        match p.format {
            Err(msg) => assert!(msg.contains(reason), "{name}: probe says {msg:?}, should say {reason:?}"),
            Ok(f) => panic!("{name}: probe accepts {f:?}"),
        }
    }

    /// Refused by `analyze` (which decodes; `probe` reads headers only).
    fn refuses_decoding(&mut self, name: &str, reason: &str) {
        let f = FileRef::Path(self.path(name));
        match self.a.analyze(&f, &[WHOLE]) {
            Err(Error::Unsupported(msg)) => {
                assert!(msg.contains(reason), "{name}: {msg:?} should say {reason:?}");
                eprintln!("  refused {name}: {msg}");
            }
            other => panic!("{name}: {other:?}, should be refused for {reason:?}"),
        }
        self.refused += 1;
    }
}

fn convert(a: &Analyzer, zip: &Path, raw: &[u8]) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let src = d.join("src.flac");
    let (mut archive, m) = szn_audio::source::find_member(zip, raw).unwrap();
    std::io::copy(&mut archive.by_index(m.index).unwrap(), &mut std::fs::File::create(&src).unwrap()).unwrap();
    let base = a.analyze(&FileRef::Path(src.clone()), &[WHOLE]).unwrap();
    let format = base.format;
    eprintln!("{} ({format:?}, {} frames)", String::from_utf8_lossy(raw), base.frames);
    let mut c = Case { a, dir: d, pcm_id: base.tracks[0].pcm_id, format, kept: 0, refused: 0 };
    let bits = format.bits;

    // FLAC levels and back from WAV.
    run(Command::new("flac").args(["-s", "-d", "-o", s(&c.path("src.wav")), s(&src)]));
    c.keeps("src.wav", Some(EmbeddedChecksum::Absent));
    for level in ["-0", "-8"] {
        let out = c.path(&format!("l{level}.flac"));
        run(Command::new("flac").args(["-s", level, "-o", s(&out), s(&c.path("src.wav"))]));
        c.keeps(&format!("l{level}.flac"), Some(EmbeddedChecksum::Match));
    }
    // Retagged with metaflac: no tags, new tags, a picture, padding.
    std::fs::copy(&src, c.path("retag.flac")).unwrap();
    let png = c.path("cover.png");
    image::RgbImage::from_pixel(64, 64, image::Rgb([10, 20, 30])).save(&png).unwrap();
    run(Command::new("metaflac").args([
        "--remove",
        "--block-type=PICTURE",
        "--dont-use-padding",
        s(&c.path("retag.flac")),
    ]));
    run(Command::new("metaflac").args(["--remove-all-tags", "--dont-use-padding", s(&c.path("retag.flac"))]));
    run(Command::new("metaflac").args([
        "--set-tag=TITLE=retagged",
        "--set-tag=ARTIST=someone",
        &format!("--import-picture-from={}", s(&png)),
        "--add-padding=70000",
        s(&c.path("retag.flac")),
    ]));
    c.keeps("retag.flac", Some(EmbeddedChecksum::Match));
    let tags = szn_audio::analyzer::read_tags(a, &FileRef::Path(c.path("retag.flac"))).unwrap();
    assert_eq!(tags.file.comments, vec![b"TITLE=retagged".to_vec(), b"ARTIST=someone".to_vec()]);
    assert_eq!(tags.file.pictures.len(), 1);
    // AIFF (flac and ffmpeg), ALAC, TTA, WavPack with MD5 and back.
    run(Command::new("flac").args(["-s", "-d", "--force-aiff-format", "-o", s(&c.path("flac.aiff")), s(&src)]));
    c.keeps("flac.aiff", Some(EmbeddedChecksum::Absent));
    let be = if bits == 16 { "pcm_s16be" } else { "pcm_s24be" };
    ffmpeg(&["-i", s(&src), "-c:a", be, s(&c.path("ff.aiff"))]);
    c.keeps("ff.aiff", None);
    ffmpeg(&["-i", s(&src), "-c:a", "alac", s(&c.path("alac.m4a"))]);
    c.keeps("alac.m4a", Some(EmbeddedChecksum::Absent));
    ffmpeg(&["-i", s(&c.path("src.wav")), "-c:a", "tta", s(&c.path("ff.tta"))]);
    c.keeps("ff.tta", Some(EmbeddedChecksum::Absent));
    // Input before `-o`: WavPack on Windows ignores `-o` and takes the first name as the input.
    run(Command::new("wavpack").args(["-q", "-m", s(&c.path("src.wav")), "-o", s(&c.path("md5.wv"))]));
    c.keeps("md5.wv", Some(EmbeddedChecksum::Match));
    run(Command::new("wavpack").args(["-q", "-hh", "-x3", s(&c.path("src.wav")), "-o", s(&c.path("hh.wv"))]));
    c.keeps("hh.wv", Some(EmbeddedChecksum::Absent));
    run(Command::new("wvunpack").args(["-q", s(&c.path("md5.wv")), "-o", s(&c.path("back.wav"))]));
    c.keeps("back.wav", None);
    run(Command::new("flac").args(["-s", "-o", s(&c.path("back.flac")), s(&c.path("back.wav"))]));
    c.keeps("back.flac", Some(EmbeddedChecksum::Match));
    // The same samples in a wider container (valid bits below the container size).
    let mut samples = Vec::new();
    unpack(&wav_body(&c.path("src.wav")), bits, &mut samples);
    std::fs::write(c.path("wide.wav"), wav_ext(&format, bits + 8, bits, &samples, 0)).unwrap();
    c.keeps("wide.wav", None);

    // Refused.
    std::fs::write(c.path("lowbits.wav"), wav_ext(&format, bits + 8, bits, &samples, 1)).unwrap();
    c.refuses_decoding("lowbits.wav", "nonzero bits below");
    let s20: Vec<i32> = samples.iter().map(|&v| if bits == 16 { v << 4 } else { v >> 4 }).collect();
    std::fs::write(c.path("w20.wav"), wav_ext(&format, 24, 20, &s20, 0)).unwrap();
    c.refuses("w20.wav", "20-bit");
    run(Command::new("flac").args(["-s", "-o", s(&c.path("b20.flac")), s(&c.path("w20.wav"))]));
    c.refuses("b20.flac", "20-bit");
    run(Command::new("wavpack").args(["-q", "-b384", s(&c.path("src.wav")), "-o", s(&c.path("hybrid.wv"))]));
    c.refuses("hybrid.wv", "hybrid");
    run(Command::new("wavpack").args(["-q", "-b384", "-c", s(&c.path("src.wav")), "-o", s(&c.path("hybridc.wv"))]));
    c.refuses("hybridc.wv", "hybrid");
    ffmpeg(&["-i", s(&src), "-c:a", "pcm_f32le", s(&c.path("float.wav"))]);
    c.refuses("float.wav", "float");
    ffmpeg(&["-i", s(&src), "-c:a", "pcm_f32be", s(&c.path("float.aiff"))]);
    c.refuses("float.aiff", "float");
    let pan = "pan=3c|c0=c0|c1=c1|c2=c0";
    ffmpeg(&[
        "-i",
        s(&src),
        "-af",
        pan,
        "-c:a",
        if bits == 16 { "pcm_s16le" } else { "pcm_s24le" },
        s(&c.path("3ch.wav")),
    ]);
    c.refuses("3ch.wav", "3 channels");
    ffmpeg(&["-i", s(&src), "-af", pan, "-c:a", "flac", s(&c.path("3ch.flac"))]);
    c.refuses("3ch.flac", "3 channels");
    run(Command::new("wavpack").args(["-q", s(&c.path("3ch.wav")), "-o", s(&c.path("3ch.wv"))]));
    c.refuses("3ch.wv", "3 channels");
    ffmpeg(&["-i", s(&src), "-c:a", "pcm_s32le", s(&c.path("s32.wav"))]);
    c.refuses("s32.wav", "32-bit");
    ffmpeg(&["-i", s(&src), "-c:a", "pcm_u8", s(&c.path("u8.wav"))]);
    c.refuses("u8.wav", "8-bit");
    eprintln!("  {} kept, {} refused", c.kept, c.refused);
}

#[test]
fn conversions() {
    if let Some(t) = TOOLS.iter().find(|t| !have(t)) {
        eprintln!("skipped: {t} is missing");
        return;
    }
    let samples = PathBuf::from(std::env::var("SZN_SAMPLES").unwrap_or_else(|_| "/workspace/sazanami/samples".into()));
    let (Some(cd), Some(digital)) = (shortest(&samples.join("cd"), 16), shortest(&samples.join("digital"), 24)) else {
        eprintln!("skipped: no 16-bit and 24-bit sample tracks under {}", samples.display());
        return;
    };
    let a = Analyzer::default();
    std::thread::scope(|s| {
        let a = &a;
        let h1 = s.spawn(move || convert(a, &cd.0, &cd.1));
        let h2 = s.spawn(move || convert(a, &digital.0, &digital.1));
        h1.join().unwrap();
        h2.join().unwrap();
    });
}
