//! The WAV files `/api/play` serves: the header read by symphonia's WAV reader, the samples decoded by its PCM
//! decoder, packet by packet, from bytes the engine has in hand (so seeking is an offset computed here, and decoding
//! never waits on the network).

use std::io::Cursor;

use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSourceStream, ReadBytes};
use symphonia::core::packet::PacketRef;
use symphonia::core::units::{Duration, Timestamp};
use symphonia::default::codecs::PcmDecoder;
use symphonia::default::formats::WavReader;

/// Bytes enough for any header the node writes (44 bytes, 68 with WAVE_FORMAT_EXTENSIBLE, more with other chunks).
pub const HEADER_MAX: u64 = 16 << 10;
/// Channels played at most.
const MAX_CHANNELS: usize = 8;

/// What a WAV file holds.
#[derive(Clone, Debug)]
pub struct Format {
    pub rate: u32,
    pub channels: usize,
    /// Bytes per frame.
    pub block: u64,
    /// Where the samples start.
    pub data_start: u64,
    /// Frames in the file.
    pub frames: u64,
    params: AudioCodecParameters,
}

impl Format {
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate)
    }

    /// The byte offset of a frame.
    pub fn offset(&self, frame: u64) -> u64 {
        self.data_start + frame.min(self.frames) * self.block
    }
}

/// Why a header could not be read.
#[derive(Debug, PartialEq, Eq)]
pub enum HeaderError {
    /// More bytes are needed.
    Short,
    Bad(String),
}

/// Reads the header from the file's first bytes. `size` (the whole file's, when known) bounds the frames when the
/// data chunk's length is missing or too long.
pub fn parse(head: &[u8], size: Option<u64>) -> Result<Format, HeaderError> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(head.to_vec())), Default::default());
    let reader = match WavReader::try_new(mss, FormatOptions::default()) {
        Ok(r) => r,
        Err(symphonia::core::errors::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(HeaderError::Short);
        }
        Err(e) => return Err(HeaderError::Bad(format!("not a WAV file the player can read: {e}"))),
    };
    let track = reader.tracks().first().ok_or_else(|| HeaderError::Bad("a WAV file without audio".into()))?;
    let num_frames = track.num_frames;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .cloned()
        .ok_or_else(|| HeaderError::Bad("a WAV file without audio".into()))?;
    let data_start = Box::new(reader).into_inner().pos();
    let rate = params.sample_rate.filter(|r| *r > 0).ok_or_else(|| HeaderError::Bad("no sample rate".into()))?;
    let channels = params.channels.as_ref().map(|c| c.count()).unwrap_or(0);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(HeaderError::Bad(format!("{channels} channels")));
    }
    let block = block_align(head).filter(|b| *b > 0 && *b % channels as u64 == 0);
    let block = block.ok_or_else(|| HeaderError::Bad("a WAV file without its frame size".into()))?;
    let in_file = size.map(|s| s.saturating_sub(data_start) / block);
    let frames = match (num_frames, in_file) {
        (Some(n), Some(f)) => n.min(f),
        (Some(n), None) => n,
        (None, Some(f)) => f,
        (None, None) => return Err(HeaderError::Bad("the length of the audio is unknown".into())),
    };
    // The decoder must take the format before playing starts.
    PcmDecoder::try_new(&params, &AudioDecoderOptions::default())
        .map_err(|e| HeaderError::Bad(format!("samples the player cannot decode: {e}")))?;
    Ok(Format { rate, channels, block, data_start, frames, params })
}

/// `nBlockAlign` of the format chunk: the bytes of a frame.
fn block_align(head: &[u8]) -> Option<u64> {
    let mut at = 12usize;
    while at + 8 <= head.len() {
        let id = &head[at..at + 4];
        let len = u32::from_le_bytes(head[at + 4..at + 8].try_into().ok()?) as usize;
        if id == b"fmt " {
            let b = head.get(at + 8 + 12..at + 8 + 14)?;
            return Some(u64::from(u16::from_le_bytes([b[0], b[1]])));
        }
        at = at.checked_add(8 + len + (len & 1))?;
    }
    None
}

/// Turns the file's bytes into samples.
pub struct Decoder {
    pcm: PcmDecoder,
    channels: usize,
    block: u64,
}

impl Decoder {
    pub fn new(f: &Format) -> Result<Self, String> {
        let pcm = PcmDecoder::try_new(&f.params, &AudioDecoderOptions::default()).map_err(|e| e.to_string())?;
        Ok(Self { pcm, channels: f.channels, block: f.block })
    }

    /// Decodes whole frames (`bytes` from a frame boundary, `first` its number), appending interleaved samples in
    /// -1..1 to `out`. Returns the frames decoded.
    pub fn decode(&mut self, bytes: &[u8], first: u64, out: &mut Vec<f32>) -> Result<usize, String> {
        let frames = bytes.len() as u64 / self.block;
        if frames == 0 {
            return Ok(0);
        }
        let bytes = &bytes[..(frames * self.block) as usize];
        let pts = Timestamp::new(i64::try_from(first).unwrap_or(i64::MAX));
        let packet = PacketRef::new(0, pts, Duration::new(frames), bytes);
        let buf = self.pcm.decode_ref(&packet).map_err(|e| e.to_string())?;
        let mut tmp: Vec<f32> = Vec::new();
        buf.copy_to_vec_interleaved(&mut tmp);
        let n = tmp.len() / self.channels;
        out.extend_from_slice(&tmp[..n * self.channels]);
        Ok(n)
    }
}

/// A WAV file of interleaved samples, as the node writes one (for tests).
#[cfg(test)]
pub fn write(rate: u32, bits: u16, channels: u16, samples: &[i32]) -> Vec<u8> {
    let extensible = bits > 16 || channels > 2;
    let bytes = u32::from(bits / 8);
    let data_len = samples.len() as u32 * bytes;
    let fmt_len: u32 = if extensible { 40 } else { 16 };
    let mut v = Vec::new();
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(4 + 8 + fmt_len + 8 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&fmt_len.to_le_bytes());
    v.extend_from_slice(&(if extensible { 0xFFFEu16 } else { 1 }).to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * bytes * u32::from(channels)).to_le_bytes());
    v.extend_from_slice(&(bytes as u16 * channels).to_le_bytes());
    v.extend_from_slice(&bits.to_le_bytes());
    if extensible {
        v.extend_from_slice(&22u16.to_le_bytes());
        v.extend_from_slice(&bits.to_le_bytes());
        let mask: u32 = if channels == 1 { 0x4 } else { 0x3 };
        v.extend_from_slice(&mask.to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_PCM
        v.extend_from_slice(&[
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
        ]);
    }
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes()[..bytes as usize]);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_16_and_24_bit_files() {
        for (bits, channels, rate) in [(16u16, 2u16, 44_100u32), (24, 2, 96_000), (24, 1, 192_000), (16, 1, 48_000)] {
            let max = (1i32 << (bits - 1)) - 1;
            let samples: Vec<i32> = (0..1000 * i32::from(channels)).map(|i| (i * 37) % max - max / 2).collect();
            let file = write(rate, bits, channels, &samples);
            assert!(matches!(parse(&file[..20], None), Err(HeaderError::Short)));
            let f = parse(&file, Some(file.len() as u64)).unwrap();
            assert_eq!((f.rate, f.channels, f.frames), (rate, usize::from(channels), 1000));
            assert_eq!(f.data_start, if bits > 16 { 68 } else { 44 });
            let mut d = Decoder::new(&f).unwrap();
            let mut out = Vec::new();
            // From frame 10, as after a seek.
            let at = f.offset(10) as usize;
            let n = d.decode(&file[at..at + 100 * f.block as usize + 1], 10, &mut out).unwrap();
            assert_eq!(n, 100);
            let scale = (1i64 << (bits - 1)) as f32;
            for (i, s) in out.iter().enumerate() {
                let want = samples[10 * usize::from(channels) + i] as f32 / scale;
                assert!((s - want).abs() < 1e-6, "{bits}-bit sample {i}: {s} vs {want}");
            }
        }
    }

    #[test]
    fn refuses_what_is_not_wav() {
        assert!(matches!(parse(b"fLaC\0\0\0\"0123456789012345678901234567890123", None), Err(HeaderError::Bad(_))));
        let mut file = write(44_100, 16, 2, &[0; 8]);
        file[22] = 0;
        assert!(matches!(parse(&file, None), Err(HeaderError::Bad(_))));
    }
}
