//! Synthetic rips for tests: noise, tones and silence written as FLAC (the `flac` tool at any level, or this
//! workspace's encoder), WAV or WavPack (lossless or hybrid), in track or image layout, with a hidden track one audio
//! (HTOA) and pre-gaps, a cue sheet, and an EAC or XLD log made from the public fixture logs
//! (`tests/fixtures/logs/ops`) as templates, with this rip's TOC, CRCs and AccurateRip values filled in. A 20-bit
//! format gives a 20-bit FLAC or WAV, and `Codec::WavPackHybrid` a hybrid WavPack file, for refusal tests.
//!
//! `Codec::Flac`, `Codec::WavPack` and `Codec::WavPackHybrid` run the `flac` and `wavpack` tools.

#![allow(clippy::disallowed_methods, reason = "never runs on a phone: plain files on the host")]

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use szn_audio::cd::CdAccumulator;
use szn_audio::encode::FlacWriter;
use szn_audio::{pcm, tags};
use szn_model::{CdTrackPosition, CdValues, PcmFormat, PcmId, TagsFile, TocEntry};

pub mod logs;

pub use logs::LogKind;

/// Frames per CD sector.
pub const SECTOR: u64 = 588;

/// The audio of a track.
#[derive(Clone, Debug, PartialEq)]
pub enum Signal {
    /// White noise at full scale: the top bits of the LCG of the golden vectors (`x = 1664525·x + 1013904223`),
    /// started from `seed`, one value per sample.
    Noise { seed: u32 },
    /// A sine at `hz`, `level` of full scale (0 to 1); the right channel is a quarter period ahead.
    Tone { hz: f64, level: f64 },
    /// Zero samples.
    Silence,
    /// Signals one after another, each for its number of frames, cut at the track's end; silence after the last.
    Segments(Vec<(u64, Signal)>),
}

/// One track.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSpec {
    /// Title.
    pub title: String,
    /// Length in frames; a whole number of sectors (588 frames) on CD rips.
    pub frames: u64,
    /// The audio.
    pub signal: Signal,
    /// Pre-gap in sectors: the end of the previous track that is this track's index 00 (gaps are appended to the
    /// previous track, as EAC and XLD do by default). 0 on track 1, whose pre-gap is the HTOA.
    pub gap: u64,
}

impl TrackSpec {
    /// A track without a pre-gap.
    pub fn new(title: &str, frames: u64, signal: Signal) -> Self {
        Self { title: title.into(), frames, signal, gap: 0 }
    }

    /// The same track with a pre-gap of `sectors`.
    pub fn with_gap(mut self, sectors: u64) -> Self {
        self.gap = sectors;
        self
    }
}

/// How the audio is split into files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One file per track, the HTOA in its own file (`00 - <title>`).
    Tracks,
    /// One file for the whole disc, HTOA first.
    Image,
}

/// How audio files are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// The `flac` tool at this level (0 to 8), with Vorbis comments.
    Flac { level: u8 },
    /// This workspace's FLAC encoder (16 or 24 bits only), with Vorbis comments.
    FlacInternal,
    /// WAV (WAVE_FORMAT_PCM; WAVE_FORMAT_EXTENSIBLE for 20 bits), no tags.
    Wav,
    /// The `wavpack` tool, lossless, with its MD5 and APEv2 tags.
    WavPack,
    /// The `wavpack` tool in hybrid mode at 384 kbit/s with a correction file (`.wv` and `.wvc`).
    WavPackHybrid,
}

impl Codec {
    fn ext(self) -> &'static str {
        match self {
            Codec::Flac { .. } | Codec::FlacInternal => "flac",
            Codec::Wav => "wav",
            Codec::WavPack | Codec::WavPackHybrid => "wv",
        }
    }
}

/// A rip to write.
#[derive(Clone, Debug, PartialEq)]
pub struct RipSpec {
    /// Album artist.
    pub artist: String,
    /// Album title.
    pub album: String,
    /// Audio format: 16 or 24 bits as v1 takes them, 20 bits for refusal tests. Logs and cues need 44100/16/2.
    pub format: PcmFormat,
    /// Hidden track one audio: the audio before track 1, which starts at its end.
    pub htoa: Option<TrackSpec>,
    /// Tracks 1 to N.
    pub tracks: Vec<TrackSpec>,
    /// Files per track or one image.
    pub layout: Layout,
    /// How the audio is written.
    pub codec: Codec,
    /// The log to write, if any.
    pub log: Option<LogKind>,
    /// Whether to write a cue sheet.
    pub cue: bool,
    /// EAC's "Null samples used in CRC calculations": the log's Copy CRCs are crc32 when set, crc32_skip_zero when
    /// not. XLD logs carry both.
    pub null_samples: bool,
    /// The AccurateRip result in the log: accurately ripped with this confidence, or (`None`, EAC only) not in the
    /// database.
    pub ar_confidence: Option<u32>,
}

impl RipSpec {
    /// A CD rip of `tracks`: `flac -8` files, one per track, with a cue and an EAC log; null samples used in CRCs,
    /// accurately ripped with confidence 3.
    pub fn cd(artist: &str, album: &str, tracks: Vec<TrackSpec>) -> Self {
        Self {
            artist: artist.into(),
            album: album.into(),
            format: PcmFormat::CD,
            htoa: None,
            tracks,
            layout: Layout::Tracks,
            codec: Codec::Flac { level: 8 },
            log: Some(LogKind::Eac),
            cue: true,
            null_samples: true,
            ar_confidence: Some(3),
        }
    }

    /// Whether the format is CD audio (44100/16/2), which has a TOC, CD values, logs and cues.
    pub fn is_cd(&self) -> bool {
        self.format == PcmFormat::CD
    }

    /// The HTOA (as track 0) and the tracks, in disc order.
    pub fn all_tracks(&self) -> impl Iterator<Item = (u8, &TrackSpec)> {
        self.htoa.iter().map(|t| (0, t)).chain(self.tracks.iter().enumerate().map(|(i, t)| (i as u8 + 1, t)))
    }

    /// The name stem of the image, cue and log: `<artist> - <album>`, with characters Windows refuses replaced.
    pub fn stem(&self) -> String {
        clean(&format!("{} - {}", self.artist, self.album))
    }
}

/// One track as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RipTrack {
    /// Track number; 0 is the HTOA.
    pub n: u8,
    /// Title.
    pub title: String,
    /// The audio file holding it, relative to the rip's folder.
    pub file: String,
    /// First frame in that file (0 in track layout).
    pub start: u64,
    /// Frames.
    pub frames: u64,
    /// Pre-gap in sectors (see [`TrackSpec::gap`]).
    pub gap: u64,
    /// `BLAKE3(S)`; `None` for formats v1 refuses.
    pub pcm_id: Option<PcmId>,
    /// CD values on CD rips; AccurateRip values on tracks 1 to N, with the first and last track positions.
    pub cd: Option<CdValues>,
    /// Largest absolute sample value.
    pub peak: u32,
}

/// A written rip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rip {
    /// Its folder.
    pub dir: PathBuf,
    /// Every file written, relative to `dir`, in the order written.
    pub files: Vec<String>,
    /// The audio files (a WavPack correction file not included).
    pub audio: Vec<String>,
    /// The cue sheet.
    pub cue: Option<String>,
    /// The log.
    pub log: Option<String>,
    /// The HTOA (as track 0) and the tracks, in disc order.
    pub tracks: Vec<RipTrack>,
    /// The TOC on CD rips: index 01 positions in sectors, lead-in excluded; track 1 starts after the HTOA.
    pub toc: Vec<TocEntry>,
    /// The lead-out position in sectors on CD rips.
    pub leadout: Option<u32>,
    /// CD values (no AccurateRip) of the whole disc, HTOA included: the image, or a range rip of the disc.
    pub disc: Option<CdValues>,
    /// Largest absolute sample value on the disc.
    pub peak: u32,
}

impl Rip {
    /// The tracks numbered 1 to N.
    pub fn numbered(&self) -> impl Iterator<Item = &RipTrack> {
        self.tracks.iter().filter(|t| t.n > 0)
    }
}

fn other(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

/// `name` with the characters Windows refuses in file names replaced by `_`.
pub fn clean(name: &str) -> String {
    name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect()
}

/// Writes the rip into `dir` (created if missing) and returns what was written.
pub fn write_rip(dir: &Path, spec: &RipSpec) -> io::Result<Rip> {
    check(spec)?;
    fs::create_dir_all(dir)?;
    let format = spec.format;
    let ch = usize::from(format.channels);
    let v1 = pcm::check_format(format.rate, u32::from(format.bits), u32::from(format.channels)).is_ok();
    let cd = spec.is_cd();
    let last = spec.tracks.len() as u8;

    // Samples and values of every track.
    let mut bodies = Vec::new();
    let mut tracks = Vec::new();
    let mut disc_acc = CdAccumulator::new(None);
    let mut disc_peak = 0;
    let mut at = 0;
    for (n, t) in spec.all_tracks() {
        let samples = render(&t.signal, format, t.frames);
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        let (pcm_id, values) = if v1 {
            let mut s = pcm::header(&format).to_vec();
            pcm::pack(&samples, format.bits, &mut s);
            let position = (n > 0).then_some(CdTrackPosition { first_audio: n == 1, last_audio: n == last });
            let values = cd.then(|| {
                let mut acc = CdAccumulator::new(position);
                acc.update(&s[16..]);
                disc_acc.update(&s[16..]);
                acc.finish()
            });
            (Some(pcm::pcm_id(&s)), values)
        } else {
            (None, None)
        };
        disc_peak = disc_peak.max(peak);
        let file = match spec.layout {
            Layout::Tracks => format!("{:02} - {}.{}", n, clean(&t.title), spec.codec.ext()),
            Layout::Image => format!("{}.{}", spec.stem(), spec.codec.ext()),
        };
        let start = if spec.layout == Layout::Image { at } else { 0 };
        tracks.push(RipTrack {
            n,
            title: t.title.clone(),
            file,
            start,
            frames: t.frames,
            gap: t.gap,
            pcm_id,
            cd: values,
            peak,
        });
        at += t.frames;
        bodies.push(samples);
    }

    let mut toc = Vec::new();
    let mut leadout = None;
    if cd {
        let mut lba = 0;
        for t in &tracks {
            if t.n > 0 {
                toc.push(TocEntry { n: t.n, lba: lba as u32, audio: true });
            }
            lba += t.frames / SECTOR;
        }
        leadout = Some(lba as u32);
    }

    let mut rip = Rip {
        dir: dir.to_path_buf(),
        files: Vec::new(),
        audio: Vec::new(),
        cue: None,
        log: None,
        tracks,
        toc,
        leadout,
        disc: cd.then(|| disc_acc.finish()),
        peak: disc_peak,
    };

    // Audio files.
    match spec.layout {
        Layout::Tracks => {
            for (t, samples) in rip.tracks.iter().zip(&bodies) {
                let tags = vec![
                    ("ARTIST", spec.artist.clone()),
                    ("ALBUM", spec.album.clone()),
                    ("TITLE", t.title.clone()),
                    ("TRACKNUMBER", t.n.to_string()),
                ];
                let written = write_audio(dir, &t.file, format, samples, &tags, spec.codec)?;
                rip.audio.push(t.file.clone());
                rip.files.extend(written);
            }
        }
        Layout::Image => {
            let mut all = Vec::with_capacity(bodies.iter().map(Vec::len).sum());
            for b in &bodies {
                all.extend_from_slice(b);
            }
            debug_assert_eq!(all.len() as u64, at * ch as u64);
            let tags =
                vec![("ARTIST", spec.artist.clone()), ("ALBUM", spec.album.clone()), ("TITLE", spec.album.clone())];
            let file = rip.tracks[0].file.clone();
            let written = write_audio(dir, &file, format, &all, &tags, spec.codec)?;
            rip.audio.push(file);
            rip.files.extend(written);
        }
    }
    drop(bodies);

    if spec.cue {
        let name = format!("{}.cue", spec.stem());
        fs::write(dir.join(&name), cue(spec, &rip))?;
        rip.files.push(name.clone());
        rip.cue = Some(name);
    }
    if let Some(kind) = spec.log {
        let name = format!("{}.log", spec.stem());
        fs::write(dir.join(&name), logs::log(kind, spec, &rip)?)?;
        rip.files.push(name.clone());
        rip.log = Some(name);
    }
    Ok(rip)
}

fn check(spec: &RipSpec) -> io::Result<()> {
    let f = spec.format;
    if ![16, 20, 24].contains(&f.bits) || !(1..=2).contains(&f.channels) || f.rate == 0 {
        return Err(other(format!("the generator writes 16, 20 or 24 bits, 1 or 2 channels, not {f:?}")));
    }
    if spec.tracks.is_empty() || spec.tracks.len() > 99 {
        return Err(other("a rip has 1 to 99 tracks"));
    }
    if !spec.is_cd() && (spec.log.is_some() || spec.cue || spec.htoa.is_some()) {
        return Err(other("logs, cues and HTOA are for CD audio (44100/16/2)"));
    }
    let mut prev = None;
    for (n, t) in spec.all_tracks() {
        if t.frames == 0 || (spec.is_cd() && t.frames % SECTOR != 0) {
            return Err(other(format!("track {n}: {} frames (CD tracks are whole sectors)", t.frames)));
        }
        if t.gap > 0 && (n < 2 || prev.is_none_or(|p| t.gap > p)) {
            return Err(other(format!("track {n}: a pre-gap of {} sectors does not fit", t.gap)));
        }
        prev = Some(t.frames / SECTOR);
    }
    if spec.codec == Codec::FlacInternal && f.bits == 20 {
        return Err(other("this workspace's FLAC encoder writes 16 or 24 bits"));
    }
    if spec.log == Some(LogKind::Xld) && spec.ar_confidence.is_none() {
        return Err(other("XLD logs are written for accurately ripped discs only"));
    }
    Ok(())
}

/// Interleaved, LSB-aligned samples of `signal` for `frames` frames.
pub fn render(signal: &Signal, format: PcmFormat, frames: u64) -> Vec<i32> {
    let ch = usize::from(format.channels);
    let mut out = Vec::with_capacity(frames as usize * ch);
    render_into(signal, format, frames, &mut out);
    out
}

fn render_into(signal: &Signal, format: PcmFormat, frames: u64, out: &mut Vec<i32>) {
    let ch = usize::from(format.channels);
    let n = frames as usize * ch;
    match signal {
        Signal::Noise { seed } => {
            let mut x = *seed;
            let shift = 32 - u32::from(format.bits);
            out.extend((0..n).map(|_| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                (x as i32) >> shift
            }));
        }
        Signal::Tone { hz, level } => {
            let amp = level.clamp(0.0, 1.0) * f64::from((1u32 << (format.bits - 1)) - 1);
            let w = std::f64::consts::TAU * hz / f64::from(format.rate);
            for i in 0..frames {
                for c in 0..ch {
                    let phase = if c == 1 { std::f64::consts::FRAC_PI_2 } else { 0.0 };
                    out.push((amp * (w * i as f64 + phase).sin()).round() as i32);
                }
            }
        }
        Signal::Silence => out.resize(out.len() + n, 0),
        Signal::Segments(parts) => {
            let mut left = frames;
            for (len, s) in parts {
                let len = (*len).min(left);
                render_into(s, format, len, out);
                left -= len;
            }
            out.resize(out.len() + left as usize * ch, 0);
        }
    }
}

/// A WAV file of interleaved, LSB-aligned samples: WAVE_FORMAT_PCM for 16 and 24 bits, WAVE_FORMAT_EXTENSIBLE with
/// 20 valid bits in 24-bit samples for 20 bits.
pub fn wav(format: PcmFormat, samples: &[i32]) -> Vec<u8> {
    let container = format.bits.div_ceil(8) * 8;
    let cb = usize::from(container / 8);
    let shift = u32::from(container - format.bits);
    let mut data = Vec::with_capacity(samples.len() * cb);
    for &v in samples {
        data.extend_from_slice(&((v as i64) << shift).to_le_bytes()[..cb]);
    }
    let block = cb as u16 * format.channels;
    let ext = container != format.bits;
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&(if ext { 0xfffeu16 } else { 1 }).to_le_bytes());
    fmt.extend_from_slice(&format.channels.to_le_bytes());
    fmt.extend_from_slice(&format.rate.to_le_bytes());
    fmt.extend_from_slice(&(format.rate * u32::from(block)).to_le_bytes());
    fmt.extend_from_slice(&block.to_le_bytes());
    fmt.extend_from_slice(&container.to_le_bytes());
    if ext {
        fmt.extend_from_slice(&22u16.to_le_bytes());
        fmt.extend_from_slice(&format.bits.to_le_bytes());
        fmt.extend_from_slice(&(if format.channels == 1 { 4u32 } else { 3 }).to_le_bytes());
        fmt.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
    }
    let mut w = Vec::with_capacity(data.len() + 64);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&((4 + 8 + fmt.len() + 8 + data.len()) as u32).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    w.extend_from_slice(&fmt);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(data.len() as u32).to_le_bytes());
    w.extend_from_slice(&data);
    w
}

fn run(cmd: &mut Command) -> io::Result<()> {
    let out = cmd.output().map_err(|e| other(format!("{cmd:?}: {e}")))?;
    if !out.status.success() {
        return Err(other(format!("{cmd:?}: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(())
}

/// Writes one audio file named `name` in `dir`; returns the names written (two for WavPack hybrid).
fn write_audio(
    dir: &Path,
    name: &str,
    format: PcmFormat,
    samples: &[i32],
    tags: &[(&str, String)],
    codec: Codec,
) -> io::Result<Vec<String>> {
    let path = dir.join(name);
    if codec == Codec::Wav {
        fs::write(&path, wav(format, samples))?;
        return Ok(vec![name.into()]);
    }
    if codec == Codec::FlacInternal {
        let file = TagsFile {
            path: None,
            disc: None,
            n: None,
            vendor: b"szn-fixtures".to_vec(),
            comments: tags.iter().map(|(k, v)| format!("{k}={v}").into_bytes()).collect(),
            pictures: Vec::new(),
            cuesheet: None,
        };
        let blocks = tags::to_flac_blocks(&file, &[]).map_err(|e| other(e.to_string()))?;
        let mut w = FlacWriter::new(fs::File::create(&path)?, format, &blocks).map_err(|e| other(e.to_string()))?;
        for chunk in samples.chunks(4096 * usize::from(format.channels)) {
            w.push(chunk).map_err(|e| other(e.to_string()))?;
        }
        let (mut f, _) = w.finish().map_err(|e| other(e.to_string()))?;
        f.flush()?;
        return Ok(vec![name.into()]);
    }
    let tmp = dir.join(format!(".{name}.tmp.wav"));
    fs::write(&tmp, wav(format, samples))?;
    let result = (|| {
        let mut cmd;
        let mut written = vec![name.to_string()];
        match codec {
            Codec::Flac { level } => {
                cmd = Command::new("flac");
                cmd.args(["-s", "-f", &format!("-{}", level.min(8))]);
                for (k, v) in tags {
                    cmd.arg("-T").arg(format!("{k}={v}"));
                }
                cmd.arg("-o").arg(&path).arg(&tmp);
            }
            Codec::WavPack | Codec::WavPackHybrid => {
                cmd = Command::new("wavpack");
                cmd.args(["-q", "-y", "-m"]);
                if codec == Codec::WavPackHybrid {
                    cmd.args(["-b384", "-c"]);
                    written.push(format!("{}.wvc", name.strip_suffix(".wv").unwrap_or(name)));
                }
                for (k, v) in tags {
                    let key = match *k {
                        "TRACKNUMBER" => "Track".to_string(),
                        k => k[..1].to_string() + &k[1..].to_lowercase(),
                    };
                    cmd.arg("-w").arg(format!("{key}={v}"));
                }
                // The input first: WavPack on Windows ignores `-o` and takes the first name as the input.
                cmd.arg(&tmp).arg("-o").arg(&path);
            }
            Codec::Wav | Codec::FlacInternal => unreachable!(),
        }
        run(&mut cmd)?;
        Ok(written)
    })();
    let _ = fs::remove_file(&tmp);
    result
}

/// `m:ss:ff` (minutes, seconds, sectors) of a sector count, as in cue sheets.
pub fn msf(sectors: u64) -> String {
    format!("{:02}:{:02}:{:02}", sectors / 4500, sectors / 75 % 60, sectors % 75)
}

/// AccurateRip disc IDs (id1, id2, CDDB ID) of an audio-only TOC: id1 is the sum of the track LBAs and the lead-out,
/// id2 the sum of max(LBA, 1) × track number plus lead-out × (count + 1), and the CDDB ID the FreeDB disc ID.
pub fn accuraterip_ids(toc: &[TocEntry], leadout: u32) -> (u32, u32, u32) {
    let (mut id1, mut id2) = (0u32, 0u32);
    for t in toc {
        id1 = id1.wrapping_add(t.lba);
        id2 = id2.wrapping_add(t.lba.max(1).wrapping_mul(u32::from(t.n)));
    }
    id1 = id1.wrapping_add(leadout);
    id2 = id2.wrapping_add(leadout.wrapping_mul(toc.len() as u32 + 1));
    (id1, id2, cddb_id(toc, leadout))
}

/// The FreeDB (CDDB) disc ID.
pub fn cddb_id(toc: &[TocEntry], leadout: u32) -> u32 {
    let digits = |mut s: u32| {
        let mut sum = 0;
        while s > 0 {
            sum += s % 10;
            s /= 10;
        }
        sum
    };
    let n: u32 = toc.iter().map(|t| digits((t.lba + 150) / 75)).sum();
    let first = toc.first().map_or(0, |t| (t.lba + 150) / 75);
    let t = (leadout + 150) / 75 - first;
    ((n % 0xff) << 24) | (t << 8) | toc.len() as u32
}

/// The cue sheet, as EAC writes it: one FILE per track with pre-gaps at the end of the previous file and the HTOA as
/// track 1's index 00 in its own file, or one FILE for the image. CRLF line ends, UTF-8.
fn cue(spec: &RipSpec, rip: &Rip) -> String {
    let q = |s: &str| s.replace('"', "'");
    let mut c = String::new();
    let mut line = |s: String| {
        c.push_str(&s);
        c.push_str("\r\n");
    };
    if let Some(leadout) = rip.leadout {
        line(format!("REM DISCID {:08X}", cddb_id(&rip.toc, leadout)));
    }
    line("REM COMMENT \"ExactAudioCopy v1.3\"".into());
    line(format!("PERFORMER \"{}\"", q(&spec.artist)));
    line(format!("TITLE \"{}\"", q(&spec.album)));
    let track_head = |line: &mut dyn FnMut(String), t: &RipTrack| {
        line(format!("  TRACK {:02} AUDIO", t.n));
        line(format!("    TITLE \"{}\"", q(&t.title)));
        line(format!("    PERFORMER \"{}\"", q(&spec.artist)));
    };
    let file = |line: &mut dyn FnMut(String), name: &str| line(format!("FILE \"{}\" WAVE", q(name)));
    let numbered: Vec<&RipTrack> = rip.numbered().collect();
    let htoa = rip.tracks.iter().find(|t| t.n == 0);
    match spec.layout {
        Layout::Tracks => {
            let mut prev: Option<&RipTrack> = None;
            for t in numbered {
                if let Some(h) = htoa.filter(|_| t.n == 1) {
                    file(&mut line, &h.file);
                    track_head(&mut line, t);
                    line("    INDEX 00 00:00:00".into());
                    file(&mut line, &t.file);
                } else if let Some(p) = prev.filter(|_| t.gap > 0) {
                    track_head(&mut line, t);
                    line(format!("    INDEX 00 {}", msf(p.frames / SECTOR - t.gap)));
                    file(&mut line, &t.file);
                } else {
                    file(&mut line, &t.file);
                    track_head(&mut line, t);
                }
                line("    INDEX 01 00:00:00".into());
                prev = Some(t);
            }
        }
        Layout::Image => {
            file(&mut line, &rip.tracks[0].file);
            for t in numbered {
                track_head(&mut line, t);
                let at = t.start / SECTOR;
                if t.n == 1 && htoa.is_some() {
                    line("    INDEX 00 00:00:00".into());
                } else if t.gap > 0 {
                    line(format!("    INDEX 00 {}", msf(at - t.gap)));
                }
                line(format!("    INDEX 01 {}", msf(at)));
            }
        }
    }
    c
}

/// Zips the files under `src` (sorted, recursively) into `zip`, under the top folder `root` or none, with a folder
/// entry for each folder. Audio and pictures are stored, other files deflated.
pub fn zip_dir(src: &Path, zip: &Path, root: Option<&str>) -> io::Result<()> {
    use zip::write::SimpleFileOptions;
    fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, Option<PathBuf>)>) -> io::Result<()> {
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<io::Result<_>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = format!("{rel}{}", e.file_name().to_string_lossy());
            if e.file_type()?.is_dir() {
                out.push((format!("{name}/"), None));
                walk(&e.path(), &format!("{name}/"), out)?;
            } else {
                out.push((name, Some(e.path())));
            }
        }
        Ok(())
    }
    let prefix = root.map(|r| format!("{r}/")).unwrap_or_default();
    let mut members = Vec::new();
    if let Some(r) = root {
        members.push((format!("{r}/"), None));
    }
    walk(src, &prefix, &mut members)?;
    let mut w = zip::ZipWriter::new(fs::File::create(zip)?);
    let z = |e: zip::result::ZipError| other(e.to_string());
    for (name, path) in members {
        match path {
            None => w.add_directory(name.trim_end_matches('/'), SimpleFileOptions::default()).map_err(z)?,
            Some(p) => {
                let stored = ["flac", "wav", "wv", "wvc", "jpg", "jpeg", "png"]
                    .iter()
                    .any(|x| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(x)));
                let method = if stored { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
                let size = fs::metadata(&p)?.len();
                let opts = SimpleFileOptions::default().compression_method(method).large_file(size >= 1 << 32);
                w.start_file(name, opts).map_err(z)?;
                io::copy(&mut fs::File::open(&p)?, &mut w)?;
            }
        }
    }
    w.finish().map_err(z)?;
    Ok(())
}

/// A small disc for tests and the presets: an HTOA of 40 sectors and three tracks (noise, a tone with a 30-sector
/// pre-gap, silence then noise), 11.8 seconds in all.
pub fn sample_disc() -> RipSpec {
    let mut spec = RipSpec::cd(
        "Synthetic Artist",
        "Synthetic Album",
        vec![
            TrackSpec::new("Noise", 300 * SECTOR, Signal::Noise { seed: 1 }),
            TrackSpec::new("Tone", 200 * SECTOR, Signal::Tone { hz: 440.0, level: 0.5 }).with_gap(30),
            TrackSpec::new(
                "Quiet Start",
                350 * SECTOR,
                Signal::Segments(vec![(50 * SECTOR + 17, Signal::Silence), (u64::MAX, Signal::Noise { seed: 3 })]),
            ),
        ],
    );
    spec.htoa = Some(TrackSpec::new("Hidden", 40 * SECTOR, Signal::Tone { hz: 220.0, level: 0.25 }));
    spec
}

/// A larger CD rip for transfer tests: `tracks` noise tracks of about `seconds` each (whole sectors), with its own
/// artist, album and audio for each `seed`, written by this workspace's FLAC encoder (no external tool) with a cue and
/// an EAC log. Noise does not compress: about 10 MB per minute.
pub fn album(seed: u32, tracks: usize, seconds: u64) -> RipSpec {
    let frames = (seconds * 44100).div_ceil(SECTOR).max(1) * SECTOR;
    let list = (0..tracks)
        .map(|i| {
            let s = seed.wrapping_mul(1000).wrapping_add(i as u32 + 1);
            TrackSpec::new(&format!("Noise {}", i + 1), frames, Signal::Noise { seed: s })
        })
        .collect();
    let mut spec = RipSpec::cd(&format!("Synthetic Artist {seed}"), &format!("Synthetic Album {seed}"), list);
    spec.codec = Codec::FlacInternal;
    spec
}

/// Named rips covering the generator's options: the sample disc as tracks and as an image with EAC and XLD logs, in
/// each codec, a disc not in AccurateRip with null samples left out of CRCs, and the 20-bit FLAC and WavPack hybrid
/// files v1 refuses.
pub fn presets() -> Vec<(&'static str, RipSpec)> {
    let base = sample_disc();
    let with = |f: &dyn Fn(&mut RipSpec)| {
        let mut s = base.clone();
        f(&mut s);
        s
    };
    let refused = |bits: u16, codec: Codec| RipSpec {
        format: PcmFormat { rate: 44100, bits, channels: 2 },
        htoa: None,
        tracks: vec![TrackSpec::new("Refused", 100 * SECTOR, Signal::Noise { seed: 7 })],
        codec,
        log: None,
        cue: false,
        ..base.clone()
    };
    vec![
        ("tracks-flac8-eac", base.clone()),
        ("image-flac0-eac", with(&|s| (s.layout, s.codec) = (Layout::Image, Codec::Flac { level: 0 }))),
        ("tracks-flac5-xld", with(&|s| (s.codec, s.log) = (Codec::Flac { level: 5 }, Some(LogKind::Xld)))),
        (
            "image-wavpack-xld",
            with(&|s| (s.layout, s.codec, s.log) = (Layout::Image, Codec::WavPack, Some(LogKind::Xld))),
        ),
        ("tracks-wav-eac-not-in-ar", with(&|s| (s.codec, s.null_samples, s.ar_confidence) = (Codec::Wav, false, None))),
        ("tracks-internal-flac", with(&|s| (s.codec, s.log, s.cue) = (Codec::FlacInternal, None, false))),
        ("flac-20-bit", refused(20, Codec::Flac { level: 5 })),
        ("wavpack-hybrid", refused(16, Codec::WavPackHybrid)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toc(lbas: &[u32]) -> Vec<TocEntry> {
        lbas.iter().enumerate().map(|(i, &lba)| TocEntry { n: i as u8 + 1, lba, audio: true }).collect()
    }

    /// The disc IDs printed in the XLD fixture logs, from their TOCs.
    #[test]
    fn accuraterip_ids_of_xld_logs() {
        let perfect = toc(&[
            35, 12282, 26497, 43755, 57205, 80650, 94935, 108775, 119970, 134315, 150340, 165437, 184252, 200492,
            215830, 230282,
        ]);
        assert_eq!(accuraterip_ids(&perfect, 258750), (0x001fcbda, 0x01800a88, 0xe40d7a10));
        assert_eq!(accuraterip_ids(&toc(&[0, 13527, 29475]), 42905), (0x00014f93, 0x0004617c, 0x1e023c03));
    }

    #[test]
    fn signals() {
        let f = PcmFormat::CD;
        let s = render(&Signal::Segments(vec![(3, Signal::Silence), (2, Signal::Noise { seed: 1 })]), f, 7);
        assert_eq!(s.len(), 14);
        assert!(s[..6].iter().all(|&x| x == 0) && s[6..10].iter().all(|&x| x != 0) && s[10..].iter().all(|&x| x == 0));
        let t = render(&Signal::Tone { hz: 441.0, level: 1.0 }, f, 100);
        assert_eq!((t[0], t[1], t[100]), (0, 32767, 0));
        assert_eq!(*t.iter().max().unwrap(), 32767);
        let n = render(&Signal::Noise { seed: 5 }, PcmFormat { bits: 20, ..f }, 1000);
        assert!(n.iter().all(|&x| (-(1 << 19)..1 << 19).contains(&x)) && n.iter().any(|&x| x.abs() > 1 << 18));
    }

    #[test]
    fn wav_header() {
        let w = wav(PcmFormat { rate: 44100, bits: 20, channels: 2 }, &[1, -1]);
        assert_eq!(&w[20..22], &0xfffeu16.to_le_bytes());
        assert_eq!(w.len(), 12 + 8 + 40 + 8 + 6);
        assert_eq!(&w[w.len() - 6..], &[0x10, 0, 0, 0xf0, 0xff, 0xff]);
        assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
    }

    #[test]
    fn refused_specs() {
        let dir = std::env::temp_dir();
        let mut s = sample_disc();
        s.tracks[0].gap = 1;
        assert!(write_rip(&dir, &s).is_err());
        let mut s = sample_disc();
        s.tracks[1].frames += 1;
        assert!(write_rip(&dir, &s).is_err());
        let mut s = sample_disc();
        s.tracks[1].gap = 301;
        assert!(write_rip(&dir, &s).is_err());
        let mut s = sample_disc();
        s.format.rate = 48000;
        assert!(write_rip(&dir, &s).is_err());
    }
}
