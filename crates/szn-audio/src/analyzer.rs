//! [`Analyzer`]: the `AudioAnalyzer` of `szn-model` for the user's files.

use std::io::Read;

use md5::Digest;
use szn_model::release::TagsFile;
use szn_model::{
    AudioAnalyzer, AudioProbe, CdTrackPosition, EmbeddedChecksum, FileAnalysis, FileRef, OrigFile, PcmFormat, PcmId,
    Result, TrackAudioFacts, TrackSlice,
};

use crate::cd::CdAccumulator;
use crate::config::AudioConfig;
use crate::decode::{self, Kind, Sink, alac, ffmpeg, flac, riff};
use crate::flacmeta::{self, Keep};
use crate::headers::{self, EmbeddedMd5};
use crate::pcm::{self, check_format};
use crate::source;
use crate::tags::{self, Tags};
use crate::{enc, invalid, unsupported};

/// Reads and decodes the user's audio files.
#[derive(Clone, Debug, Default)]
pub struct Analyzer {
    /// External tools and the temporary folder.
    pub config: AudioConfig,
}

impl Analyzer {
    /// An analyzer with these settings.
    pub fn new(config: AudioConfig) -> Self {
        Self { config }
    }
}

const NOT_AUDIO: &str = "not a FLAC, WAV, AIFF, ALAC, WavPack, APE, TAK or TTA file";

/// The container of a file from its first bytes (looking past an ID3v2 tag).
pub fn detect(file: &FileRef) -> Result<Option<Kind>> {
    source::read_with(file, |r| {
        let mut head = [0u8; 16];
        let n = read_up_to(r, &mut head)?;
        if let Some(k) = decode::sniff(&head[..n]) {
            return Ok(Some(k));
        }
        let Some(id3) = flacmeta::id3v2_len(&head[..n]) else { return Ok(None) };
        let mut after = [0u8; 16];
        let kept = head.get(id3 as usize..n).unwrap_or(&[]);
        after[..kept.len()].copy_from_slice(kept);
        let skip = id3.saturating_sub(n as u64);
        if std::io::copy(&mut r.take(skip), &mut std::io::sink())? != skip {
            return Ok(None);
        }
        let m = kept.len() + read_up_to(r, &mut after[kept.len()..])?;
        Ok(decode::sniff_after_id3(&after[..m]))
    })
}

fn read_up_to(r: &mut dyn Read, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = r.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

/// Header facts and tags of a file, without decoding.
struct Probed {
    format: std::result::Result<PcmFormat, String>,
    frames: Option<u64>,
    tags: Tags,
}

impl Analyzer {
    fn probe_full(&self, file: &FileRef) -> Result<Option<Probed>> {
        let Some(kind) = detect(file)? else { return Ok(None) };
        let probed = match kind {
            Kind::Flac => {
                let meta = source::read_with(file, |r| flacmeta::read_meta(r, Keep::Tags))?;
                let si = meta.streaminfo;
                Probed {
                    format: check_format(si.rate, si.bits, si.channels),
                    frames: (si.total_samples != 0).then_some(si.total_samples),
                    tags: tags::from_flac(&meta)?,
                }
            }
            Kind::Wav | Kind::Aiff => {
                let mut o = source::open(&self.config, file)?;
                let h = if kind == Kind::Wav {
                    riff::wav_header(&mut o.reader)?
                } else {
                    riff::aiff_header(&mut o.reader)?
                };
                let tags =
                    if kind == Kind::Wav { tags::from_wav(&mut *o.reader)? } else { tags::from_aiff(&mut *o.reader)? };
                Probed { format: h.format, frames: Some(h.frames), tags }
            }
            Kind::Mp4 => {
                let mut o = source::open(&self.config, file)?;
                let tags = tags::from_mp4(&mut *o.reader)?;
                let len = o.len;
                let h = alac::header(o.reader, len)?;
                Probed { format: h.format, frames: h.frames, tags }
            }
            Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => {
                let mut o = source::open(&self.config, file)?;
                let h = headers::parse(kind, &mut *o.reader, o.len)?;
                let tags = tags::from_apev2_file(&mut *o.reader, o.len)?;
                Probed { format: h.format, frames: h.frames, tags }
            }
        };
        Ok(Some(probed))
    }
}

/// One requested slice being hashed.
struct SliceAcc {
    start: u64,
    end: Option<u64>,
    want_cd: bool,
    ar: Option<CdTrackPosition>,
    hasher: blake3::Hasher,
    md5: md5::Md5,
    cd: Option<CdAccumulator>,
}

/// Hashes the decoded audio for each slice (and the whole file when its own MD5 needs it).
struct AnalysisSink {
    format: Option<PcmFormat>,
    pos: u64,
    whole_md5: Option<md5::Md5>,
    slices: Vec<SliceAcc>,
    bytes: Vec<u8>,
}

impl AnalysisSink {
    fn new(slices: &[TrackSlice]) -> Self {
        Self {
            format: None,
            pos: 0,
            whole_md5: None,
            slices: slices
                .iter()
                .map(|s| SliceAcc {
                    start: s.start,
                    end: s.end,
                    want_cd: s.cd,
                    ar: s.ar_position,
                    hasher: blake3::Hasher::new(),
                    md5: md5::Md5::new(),
                    cd: None,
                })
                .collect(),
            bytes: Vec::new(),
        }
    }

    /// Whether a single slice covers the whole file, so that its MD5 is the file's.
    fn single_whole(&self) -> bool {
        self.slices.len() == 1 && self.slices[0].start == 0 && self.slices[0].end.is_none()
    }
}

impl Sink for AnalysisSink {
    fn file_has_md5(&mut self) {
        if !self.single_whole() {
            self.whole_md5 = Some(md5::Md5::new());
        }
    }

    fn format(&mut self, format: PcmFormat) -> Result<()> {
        if self.format.is_some() {
            return Err(enc("format given twice"));
        }
        self.format = Some(format);
        let h = pcm::header(&format);
        for s in &mut self.slices {
            s.hasher.update(&h);
            if s.want_cd && format == PcmFormat::CD {
                s.cd = Some(CdAccumulator::new(s.ar));
            }
        }
        Ok(())
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        let format = self.format.ok_or_else(|| enc("samples before format"))?;
        let ch = usize::from(format.channels);
        if !samples.len().is_multiple_of(ch) {
            return Err(enc("samples are not whole frames"));
        }
        let n = (samples.len() / ch) as u64;
        self.bytes.clear();
        pcm::pack(samples, format.bits, &mut self.bytes);
        if let Some(m) = &mut self.whole_md5 {
            m.update(&self.bytes);
        }
        let fs = format.frame_size();
        let (p0, p1) = (self.pos, self.pos + n);
        for s in &mut self.slices {
            let a = s.start.max(p0);
            let b = s.end.map_or(p1, |e| e.min(p1));
            if a >= b {
                continue;
            }
            let bytes = &self.bytes[((a - p0) * fs) as usize..((b - p0) * fs) as usize];
            s.hasher.update(bytes);
            s.md5.update(bytes);
            if let Some(cd) = &mut s.cd {
                cd.update(bytes);
            }
        }
        self.pos = p1;
        Ok(())
    }
}

/// What decoding a whole file gives besides the samples.
pub struct Decoded {
    /// The file's size and hash.
    pub orig: OrigFile,
    /// The file's own MD5 of its samples (FLAC, WavPack, TAK).
    pub pcm_md5: Option<[u8; 16]>,
    /// A checksum checked otherwise (APE).
    pub other_check: Option<bool>,
}

impl Analyzer {
    /// Decodes a whole file of a known kind to `sink`, with the checks of [`AudioAnalyzer::analyze`] on the
    /// stream (sample numbers, counts) but not the embedded checksum, which is returned.
    pub fn decode_file(&self, file: &FileRef, kind: Kind, sink: &mut dyn Sink) -> Result<Decoded> {
        match kind {
            Kind::Flac => {
                let (md5, orig) = source::stream(file, |r| {
                    let meta = flacmeta::read_meta(r, Keep::StreamInfo)?;
                    let si = meta.streaminfo;
                    let format = check_format(si.rate, si.bits, si.channels).map_err(unsupported)?;
                    if si.has_md5() {
                        sink.file_has_md5();
                    }
                    sink.format(format)?;
                    let ch = u64::from(format.channels);
                    let mut next = 0u64;
                    flac::decode_frames(&si, &mut *r, |ts, _, samples| {
                        if ts != next {
                            return Err(enc(format!(
                                "FLAC frames do not follow each other at sample {next} (next frame at {ts})"
                            )));
                        }
                        next += samples.len() as u64 / ch;
                        sink.samples(samples)?;
                        Ok(true)
                    })?;
                    if si.total_samples != 0 && next != si.total_samples {
                        return Err(enc(format!(
                            "FLAC decoded to {next} samples, STREAMINFO says {}",
                            si.total_samples
                        )));
                    }
                    Ok(si.has_md5().then_some(si.md5))
                })?;
                Ok(Decoded { orig, pcm_md5: md5, other_check: None })
            }
            Kind::Wav | Kind::Aiff => {
                let ((), orig) = source::stream(file, |r| {
                    let h = if kind == Kind::Wav { riff::wav_header(r)? } else { riff::aiff_header(r)? };
                    riff::decode_pcm(r, &h, sink)?;
                    Ok(())
                })?;
                Ok(Decoded { orig, pcm_md5: None, other_check: None })
            }
            Kind::Mp4 => {
                let o = source::open(&self.config, file)?;
                let orig_known = o.orig;
                let len = o.len;
                let (decoded, orig) = std::thread::scope(|s| {
                    let hash = (orig_known.is_none()).then(|| s.spawn(|| source::hash_file(file)));
                    let decoded = alac::decode(o.reader, len, sink);
                    let orig = match hash {
                        Some(h) => h.join().map_err(|_| enc("hash thread panicked")).and_then(|r| r),
                        None => Ok(orig_known.unwrap()),
                    };
                    (decoded, orig)
                });
                let (frames, container) = decoded?;
                if let Some(c) = container
                    && c != frames
                {
                    return Err(enc(format!("ALAC decoded to {frames} frames, the container says {c}")));
                }
                Ok(Decoded { orig: orig?, pcm_md5: None, other_check: None })
            }
            Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta => self.decode_ffmpeg(file, kind, sink),
        }
    }

    fn decode_ffmpeg(&self, file: &FileRef, kind: Kind, sink: &mut dyn Sink) -> Result<Decoded> {
        // `opened` keeps the temporary file of an unpacked member alive until decoding ends.
        let mut opened = source::open_local(&self.config, file)?;
        let (len, orig) = (opened.len, opened.orig);
        let path = opened.path.clone().ok_or_else(|| enc("no local path"))?;
        let reader = &mut opened.reader;
        let h = headers::parse(kind, &mut *reader, len)?;
        let header_format = h.format.clone().map_err(unsupported)?;
        let p = ffmpeg::probe(&self.config, &path)?;
        let bits = ffmpeg::bits(&p, h.bits)?;
        let format = check_format(header_format.rate, bits, u32::from(header_format.channels)).map_err(unsupported)?;
        if p.rate != format.rate || p.channels != u32::from(format.channels) {
            return Err(enc(format!(
                "ffprobe says {} Hz, {} channels; the header {} Hz, {} channels",
                p.rate, p.channels, format.rate, format.channels
            )));
        }
        let (pcm_md5, other) = match &h.md5 {
            Some(EmbeddedMd5::Pcm(m)) => (Some(*m), None),
            Some(EmbeddedMd5::FileRanges { md5, ranges }) => {
                (None, Some(headers::check_file_md5(&mut *reader, md5, ranges)?))
            }
            None => (None, None),
        };
        if pcm_md5.is_some() {
            sink.file_has_md5();
        }
        let (frames, orig) = std::thread::scope(|s| {
            let hash = orig.is_none().then(|| s.spawn(|| source::hash_file(file)));
            let frames = ffmpeg::decode(&self.config, &path, format, sink);
            let orig = match hash {
                Some(h) => h.join().map_err(|_| enc("hash thread panicked")).and_then(|r| r),
                None => Ok(orig.unwrap()),
            };
            (frames, orig)
        });
        drop(opened);
        let frames = frames?;
        if let Some(c) = h.frames
            && c != frames
        {
            return Err(enc(format!("{} decoded to {frames} frames, the header says {c}", kind.name())));
        }
        Ok(Decoded { orig: orig?, pcm_md5, other_check: other })
    }
}

impl AudioAnalyzer for Analyzer {
    fn probe(&self, file: &FileRef) -> Result<AudioProbe> {
        match self.probe_full(file)? {
            Some(p) => Ok(AudioProbe { format: p.format, frames: p.frames, tags: p.tags.file }),
            None => Ok(AudioProbe {
                format: Err(NOT_AUDIO.to_string()),
                frames: None,
                tags: TagsFile {
                    path: None,
                    disc: None,
                    n: None,
                    vendor: Vec::new(),
                    comments: Vec::new(),
                    pictures: Vec::new(),
                    cuesheet: None,
                },
            }),
        }
    }

    fn analyze(&self, file: &FileRef, slices: &[TrackSlice]) -> Result<FileAnalysis> {
        for s in slices {
            if s.end.is_some_and(|e| e <= s.start) {
                return Err(invalid(format!("empty slice [{}, {:?})", s.start, s.end)));
            }
        }
        let kind = detect(file)?.ok_or_else(|| unsupported(NOT_AUDIO))?;
        let mut sink = AnalysisSink::new(slices);
        let d = self.decode_file(file, kind, &mut sink)?;
        let format = sink.format.ok_or_else(|| enc("no audio"))?;
        let total = sink.pos;
        let whole_md5: Option<[u8; 16]> = sink.whole_md5.take().map(|m| m.finalize().into());
        let mut tracks = Vec::with_capacity(slices.len());
        for s in sink.slices {
            let end = s.end.unwrap_or(total);
            if end > total || s.start >= end {
                return Err(invalid(format!("slice [{}, {end}) outside the file's {total} frames", s.start)));
            }
            tracks.push(TrackAudioFacts {
                pcm_id: PcmId(*s.hasher.finalize().as_bytes()),
                format,
                frames: end - s.start,
                md5: s.md5.finalize().into(),
                cd: s.cd.map(CdAccumulator::finish),
            });
        }
        let file_md5 = match whole_md5 {
            Some(m) => Some(m),
            None if slices.len() == 1 && slices[0].start == 0 && slices[0].end.is_none() => Some(tracks[0].md5),
            None => None,
        };
        let checksum = match (d.pcm_md5, d.other_check) {
            (Some(m), _) => {
                let got = file_md5.ok_or_else(|| enc("file MD5 not computed"))?;
                if got == m { EmbeddedChecksum::Match } else { EmbeddedChecksum::Mismatch }
            }
            (None, Some(true)) => EmbeddedChecksum::Match,
            (None, Some(false)) => EmbeddedChecksum::Mismatch,
            (None, None) => EmbeddedChecksum::Absent,
        };
        Ok(FileAnalysis { format, frames: total, orig: d.orig, checksum, tracks })
    }

    fn embedded_picture(&self, file: &FileRef, index: u32) -> Result<Vec<u8>> {
        let p = self.probe_full(file)?.ok_or_else(|| unsupported(NOT_AUDIO))?;
        p.tags.pictures.into_iter().nth(index as usize).ok_or_else(|| invalid(format!("no picture {index}")))
    }

    fn thumbnail(&self, image: &[u8]) -> Result<Vec<u8>> {
        crate::thumb::thumbnail(image)
    }
}

/// The tags of a file with its picture data (for the rebuild writer and tests).
pub fn read_tags(analyzer: &Analyzer, file: &FileRef) -> Result<Tags> {
    Ok(analyzer.probe_full(file)?.ok_or_else(|| unsupported(NOT_AUDIO))?.tags)
}
