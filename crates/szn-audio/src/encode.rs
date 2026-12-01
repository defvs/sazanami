//! FLAC encoding with flacenc (pure Rust): piece streams (SPEC §9) and whole files (the materialised track cache,
//! the rebuild writer).
//!
//! Frames have a fixed block size of [`BLOCK`] samples (the last one may be shorter) and are numbered from 0, so
//! STREAMINFO's minimum and maximum block sizes are both [`BLOCK`]. STREAMINFO's sample count, MD5 and frame sizes
//! are filled in at the end.
//!
//! flacenc limits Rice parameters to 14 and misjudges the size of residuals that need larger ones: on loud or noisy
//! 24-bit audio its frames can be many times the raw size (frames of a sample track came to hundreds of MB, which
//! symphonia refuses). A frame that would be larger than its samples' raw size is encoded again with verbatim subframes,
//! so no frame is larger than raw plus a few header bytes.

use std::io::{Seek, SeekFrom, Write};

use flacenc::component::BitRepr;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Fill, FrameBuf};
use md5::Digest;
use szn_model::{PcmFormat, Result};

use crate::flacmeta::{self, Block, StreamInfo};
use crate::{enc, pcm};

/// Samples per channel in each FLAC frame.
pub const BLOCK: usize = 4096;

/// Offset of the STREAMINFO data in a FLAC file without an ID3v2 prefix.
const STREAMINFO_AT: u64 = 8;

/// Encodes interleaved samples into FLAC frames.
pub struct FrameEncoder {
    format: PcmFormat,
    config: Verified<flacenc::config::Encoder>,
    verbatim: Verified<flacenc::config::Encoder>,
    info: flacenc::component::StreamInfo,
    fb: FrameBuf,
    pending: Vec<i32>,
    frame_number: usize,
    total: u64,
    md5: md5::Md5,
    min_frame: u32,
    max_frame: u32,
    packed: Vec<u8>,
}

fn flacenc_err(e: impl std::fmt::Display) -> szn_model::Error {
    enc(format!("FLAC encoder: {e}"))
}

impl FrameEncoder {
    /// An encoder for audio of this format.
    pub fn new(format: PcmFormat) -> Result<Self> {
        let channels = usize::from(format.channels);
        let config = flacenc::config::Encoder::default().into_verified().map_err(|(_, e)| flacenc_err(e))?;
        let mut verbatim = flacenc::config::Encoder::default();
        verbatim.subframe_coding.use_fixed = false;
        verbatim.subframe_coding.use_lpc = false;
        let verbatim = verbatim.into_verified().map_err(|(_, e)| flacenc_err(e))?;
        let info = flacenc::component::StreamInfo::new(format.rate as usize, channels, usize::from(format.bits))
            .map_err(flacenc_err)?;
        Ok(Self {
            format,
            config,
            verbatim,
            info,
            fb: FrameBuf::with_size(channels, BLOCK).map_err(flacenc_err)?,
            pending: Vec::with_capacity(BLOCK * channels),
            frame_number: 0,
            total: 0,
            md5: md5::Md5::new(),
            min_frame: u32::MAX,
            max_frame: 0,
            packed: Vec::new(),
        })
    }

    /// The format being encoded.
    pub fn format(&self) -> PcmFormat {
        self.format
    }

    /// Frames given so far.
    pub fn frames(&self) -> u64 {
        self.total
    }

    /// Adds interleaved, LSB-aligned samples (whole frames) and appends the FLAC frames completed to `out`.
    pub fn push(&mut self, mut samples: &[i32], out: &mut Vec<u8>) -> Result<()> {
        let ch = usize::from(self.format.channels);
        if !samples.len().is_multiple_of(ch) {
            return Err(crate::invalid("samples are not whole frames"));
        }
        self.packed.clear();
        pcm::pack(samples, self.format.bits, &mut self.packed);
        self.md5.update(&self.packed);
        self.total += (samples.len() / ch) as u64;
        let block = BLOCK * ch;
        if !self.pending.is_empty() {
            let take = (block - self.pending.len()).min(samples.len());
            self.pending.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.pending.len() == block {
                let full = std::mem::take(&mut self.pending);
                self.encode_block(&full, out)?;
                self.pending = full;
                self.pending.clear();
            }
        }
        while samples.len() >= block {
            self.encode_block(&samples[..block], out)?;
            samples = &samples[block..];
        }
        self.pending.extend_from_slice(samples);
        Ok(())
    }

    fn encode_block(&mut self, samples: &[i32], out: &mut Vec<u8>) -> Result<()> {
        self.fb.fill_interleaved(samples).map_err(flacenc_err)?;
        let number = self.frame_number;
        let mut frame =
            flacenc::encode_fixed_size_frame(&self.config, &self.fb, number, &self.info).map_err(flacenc_err)?;
        // The samples' raw size plus room for the frame header, subframe headers and CRC. The size is counted before
        // the frame is written: flacenc writes frames through a per-thread buffer that keeps the size of the largest.
        let raw = samples.len() * usize::from(self.format.bits) / 8 + 32;
        if frame.count_bits() > raw * 8 {
            frame =
                flacenc::encode_fixed_size_frame(&self.verbatim, &self.fb, number, &self.info).map_err(flacenc_err)?;
        }
        let start = out.len();
        let mut sink = flacenc::bitsink::ByteSink::new();
        frame.write(&mut sink).map_err(flacenc_err)?;
        out.extend_from_slice(sink.as_slice());
        let len = (out.len() - start) as u32;
        self.min_frame = self.min_frame.min(len);
        self.max_frame = self.max_frame.max(len);
        self.frame_number += 1;
        Ok(())
    }

    /// Encodes the samples left and returns the STREAMINFO of the whole stream.
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<StreamInfo> {
        if !self.pending.is_empty() {
            let rest = std::mem::take(&mut self.pending);
            self.encode_block(&rest, out)?;
        }
        Ok(StreamInfo {
            min_block: BLOCK as u16,
            max_block: BLOCK as u16,
            min_frame: if self.frame_number == 0 { 0 } else { self.min_frame },
            max_frame: self.max_frame,
            rate: self.format.rate,
            channels: u32::from(self.format.channels),
            bits: u32::from(self.format.bits),
            total_samples: self.total,
            md5: self.md5.finalize().into(),
        })
    }
}

/// A STREAMINFO for a stream not yet encoded (no sample count, sizes or MD5).
pub fn empty_streaminfo(format: PcmFormat) -> StreamInfo {
    StreamInfo {
        min_block: BLOCK as u16,
        max_block: BLOCK as u16,
        min_frame: 0,
        max_frame: 0,
        rate: format.rate,
        channels: u32::from(format.channels),
        bits: u32::from(format.bits),
        total_samples: 0,
        md5: [0; 16],
    }
}

/// A complete FLAC stream (STREAMINFO and frames, no other block) of interleaved samples held in memory.
pub fn encode_stream(format: PcmFormat, samples: &[i32]) -> Result<Vec<u8>> {
    let mut e = FrameEncoder::new(format)?;
    let mut frames = Vec::with_capacity(samples.len() * usize::from(format.bits) / 8 * 3 / 4 + 1024);
    e.push(samples, &mut frames)?;
    let si = e.finish(&mut frames)?;
    let mut out = flacmeta::write_header(&si.to_bytes(), &[])?;
    out.extend_from_slice(&frames);
    Ok(out)
}

/// Writes a FLAC file as samples arrive: the header (with the given blocks after STREAMINFO) first, frames as they
/// are encoded, and STREAMINFO again at the end, with the sample count, MD5 and frame sizes.
pub struct FlacWriter<W: Write + Seek> {
    w: W,
    enc: FrameEncoder,
    buf: Vec<u8>,
}

impl<W: Write + Seek> FlacWriter<W> {
    /// Starts a FLAC file at the current position of `w`, which must be its start.
    pub fn new(mut w: W, format: PcmFormat, blocks: &[Block]) -> Result<Self> {
        let header = flacmeta::write_header(&empty_streaminfo(format).to_bytes(), blocks)?;
        w.write_all(&header)?;
        Ok(Self { w, enc: FrameEncoder::new(format)?, buf: Vec::new() })
    }

    /// Adds interleaved, LSB-aligned samples (whole frames).
    pub fn push(&mut self, samples: &[i32]) -> Result<()> {
        self.buf.clear();
        self.enc.push(samples, &mut self.buf)?;
        self.w.write_all(&self.buf)?;
        Ok(())
    }

    /// Frames given so far.
    pub fn frames(&self) -> u64 {
        self.enc.frames()
    }

    /// Writes the last frame and the final STREAMINFO, and returns the writer and STREAMINFO.
    pub fn finish(mut self) -> Result<(W, StreamInfo)> {
        self.buf.clear();
        let si = self.enc.finish(&mut self.buf)?;
        self.w.write_all(&self.buf)?;
        let end = self.w.stream_position()?;
        self.w.seek(SeekFrom::Start(STREAMINFO_AT))?;
        self.w.write_all(&si.to_bytes())?;
        self.w.seek(SeekFrom::Start(end))?;
        self.w.flush()?;
        Ok((self.w, si))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::flac::decode_frames;
    use crate::flacmeta::{Keep, read_meta};

    fn decode_all(stream: &[u8]) -> (StreamInfo, Vec<i32>) {
        let mut r = stream;
        let meta = read_meta(&mut r, Keep::StreamInfo).unwrap();
        let mut out = Vec::new();
        let mut next = 0;
        decode_frames(&meta.streaminfo, r, |ts, _, s| {
            assert_eq!(ts, next);
            next += (s.len() / meta.streaminfo.channels as usize) as u64;
            out.extend_from_slice(s);
            Ok(true)
        })
        .unwrap();
        (meta.streaminfo, out)
    }

    fn signal(n: usize, ch: usize, bits: u32, seed: u32) -> Vec<i32> {
        let amp = (1i64 << (bits - 1)) - 1;
        let mut x = seed;
        (0..n * ch)
            .map(|i| {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let tone = ((i / ch) as f64 * 0.031).sin() * amp as f64 * 0.6;
                let noise = (x >> 16) as i64 % (amp / 8 + 1);
                (tone as i64 + noise).clamp(-amp - 1, amp) as i32
            })
            .collect()
    }

    #[test]
    fn round_trips() {
        for (bits, ch) in [(16u16, 2u16), (24, 2), (16, 1), (24, 1)] {
            for n in [1usize, 2, 5, 31, 32, 4095, 4096, 4097, 3 * 4096 + 17] {
                let format = PcmFormat { rate: 44100, bits, channels: ch };
                let s = signal(n, usize::from(ch), u32::from(bits), n as u32);
                let stream = encode_stream(format, &s).unwrap();
                let (si, back) = decode_all(&stream);
                assert_eq!(back, s, "{bits}/{ch} {n}");
                assert_eq!(si.total_samples, n as u64);
                let mut packed = Vec::new();
                pcm::pack(&s, bits, &mut packed);
                assert_eq!(si.md5, <[u8; 16]>::from(md5::Md5::digest(&packed)));
            }
        }
    }

    /// Full-scale noise, where flacenc's own frames are several times the raw size, stays near the raw size.
    #[test]
    fn noise_stays_near_raw_size() {
        for (bits, ch) in [(24u16, 2u16), (16, 2), (24, 1)] {
            let format = PcmFormat { rate: 44100, bits, channels: ch };
            let n = 10 * BLOCK + 5;
            let mut x = 7u32;
            let s: Vec<i32> = (0..n * usize::from(ch))
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    (x as i32) >> (32 - bits)
                })
                .collect();
            let stream = encode_stream(format, &s).unwrap();
            let raw = s.len() * usize::from(bits) / 8;
            assert!(stream.len() <= raw + 11 * 32 + 42, "{bits}/{ch}: {} bytes for {raw} raw", stream.len());
            assert_eq!(decode_all(&stream).1, s);
        }
    }

    #[test]
    fn writer_in_uneven_pushes() {
        let format = PcmFormat { rate: 48000, bits: 24, channels: 2 };
        let s = signal(20000, 2, 24, 9);
        let mut w = FlacWriter::new(std::io::Cursor::new(Vec::new()), format, &[]).unwrap();
        for part in s.chunks(2 * 777) {
            w.push(part).unwrap();
        }
        let (cur, si) = w.finish().unwrap();
        let bytes = cur.into_inner();
        assert_eq!(&bytes[8..42], &si.to_bytes());
        let (_, back) = decode_all(&bytes);
        assert_eq!(back, s);
        assert_eq!(bytes, encode_stream(format, &s).unwrap());
    }

    /// Encoding speed, for the report: `cargo test --release -p szn-audio encode_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn encode_speed() {
        for bits in [16u16, 24] {
            let format = PcmFormat { rate: 44100, bits, channels: 2 };
            let s = signal(44100 * 60, 2, u32::from(bits), 1);
            let t = std::time::Instant::now();
            let out = encode_stream(format, &s).unwrap();
            let secs = t.elapsed().as_secs_f64();
            eprintln!("{bits}-bit: 60 s of audio in {secs:.2} s ({:.0}x real time), {} bytes", 60.0 / secs, out.len());
        }
    }
}
