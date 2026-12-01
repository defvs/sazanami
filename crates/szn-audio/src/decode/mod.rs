//! Decoders: each one gives interleaved, LSB-aligned samples (SPEC §2) to a [`Sink`].

pub mod alac;
pub mod ffmpeg;
pub mod flac;
pub mod riff;

use szn_model::{PcmFormat, Result};

/// Receives decoded audio.
pub trait Sink {
    /// Called once, before any samples, with the format of `S`.
    fn format(&mut self, format: PcmFormat) -> Result<()>;
    /// Interleaved samples, LSB-aligned, whole frames.
    fn samples(&mut self, samples: &[i32]) -> Result<()>;
    /// Called before any samples when the file carries an MD5 of all its samples.
    fn file_has_md5(&mut self) {}
}

/// The container formats v1 reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// FLAC (an ID3v2 tag before `fLaC` is skipped).
    Flac,
    /// RIFF WAVE.
    Wav,
    /// AIFF or AIFF-C.
    Aiff,
    /// MP4 (ALAC inside).
    Mp4,
    /// WavPack.
    WavPack,
    /// Monkey's Audio.
    Ape,
    /// TAK.
    Tak,
    /// TTA.
    Tta,
}

impl Kind {
    /// Whether ffmpeg decodes it.
    pub fn uses_ffmpeg(self) -> bool {
        matches!(self, Kind::WavPack | Kind::Ape | Kind::Tak | Kind::Tta)
    }

    /// A short name for messages.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Flac => "FLAC",
            Kind::Wav => "WAV",
            Kind::Aiff => "AIFF",
            Kind::Mp4 => "MP4",
            Kind::WavPack => "WavPack",
            Kind::Ape => "APE",
            Kind::Tak => "TAK",
            Kind::Tta => "TTA",
        }
    }
}

/// Bytes [`sniff`] needs at most: an ID3v2 header and the magic after it is found by [`sniff_after_id3`].
pub const SNIFF_LEN: usize = 16;

/// The format of a file from its first bytes (and, after an ID3v2 tag, from the bytes after it).
pub fn sniff(head: &[u8]) -> Option<Kind> {
    let m = |at: usize, magic: &[u8]| head.len() >= at + magic.len() && &head[at..at + magic.len()] == magic;
    if m(0, b"fLaC") {
        Some(Kind::Flac)
    } else if m(0, b"RIFF") && m(8, b"WAVE") {
        Some(Kind::Wav)
    } else if m(0, b"FORM") && (m(8, b"AIFF") || m(8, b"AIFC")) {
        Some(Kind::Aiff)
    } else if m(4, b"ftyp") {
        Some(Kind::Mp4)
    } else if m(0, b"wvpk") {
        Some(Kind::WavPack)
    } else if m(0, b"MAC ") {
        Some(Kind::Ape)
    } else if m(0, b"tBaK") {
        Some(Kind::Tak)
    } else if m(0, b"TTA1") {
        Some(Kind::Tta)
    } else {
        None
    }
}

/// The format of a file that starts with an ID3v2 tag, from the bytes after the tag (FLAC, APE, TTA and TAK files
/// are sometimes written that way).
pub fn sniff_after_id3(after: &[u8]) -> Option<Kind> {
    match sniff(after)? {
        k @ (Kind::Flac | Kind::Ape | Kind::Tta | Kind::Tak) => Some(k),
        _ => None,
    }
}

/// Turns container values into LSB-aligned samples (SPEC §2): sign-extends `container_bytes`-byte values and shifts
/// them right by `container_bits − bits`, refusing a nonzero bit below the valid bits.
pub(crate) struct Unpacker {
    pub container_bytes: usize,
    pub shift: u32,
    pub big_endian: bool,
}

impl Unpacker {
    pub fn new(container_bytes: usize, bits: u32, big_endian: bool) -> Self {
        Self { container_bytes, shift: container_bytes as u32 * 8 - bits, big_endian }
    }

    /// Appends the samples of `data` (whole samples) to `out`.
    pub fn unpack(&self, data: &[u8], out: &mut Vec<i32>) -> Result<()> {
        let cb = self.container_bytes;
        let mask = (1i32 << self.shift) - 1;
        out.reserve(data.len() / cb);
        for s in data.chunks_exact(cb) {
            // The value big-endian in the top `cb` bytes, then shifted down to sign-extend it.
            let mut b = [0u8; 4];
            if self.big_endian {
                b[..cb].copy_from_slice(s);
            } else {
                for (i, &x) in s.iter().rev().enumerate() {
                    b[i] = x;
                }
            }
            let v = i32::from_be_bytes(b) >> ((4 - cb) * 8);
            if v & mask != 0 {
                return Err(crate::unsupported(format!(
                    "nonzero bits below the {} valid bits",
                    cb as u32 * 8 - self.shift
                )));
            }
            out.push(v >> self.shift);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacker() {
        let mut out = Vec::new();
        Unpacker::new(2, 16, false).unpack(&[0x01, 0x80, 0xff, 0x7f], &mut out).unwrap();
        assert_eq!(out, [-32767, 32767]);
        out.clear();
        Unpacker::new(3, 24, false).unpack(&[0x01, 0x00, 0x80, 0x02, 0x00, 0x00], &mut out).unwrap();
        assert_eq!(out, [-8388607, 2]);
        out.clear();
        Unpacker::new(3, 24, true).unpack(&[0x80, 0x00, 0x01], &mut out).unwrap();
        assert_eq!(out, [-8388607]);
        out.clear();
        // 24 valid bits in a 32-bit container.
        Unpacker::new(4, 24, false).unpack(&[0x00, 0x01, 0x00, 0x80], &mut out).unwrap();
        assert_eq!(out, [-8388607]);
        assert!(Unpacker::new(4, 24, false).unpack(&[0x01, 0x01, 0x00, 0x80], &mut out).is_err());
        out.clear();
        Unpacker::new(2, 16, true).unpack(&[0xff, 0xfe], &mut out).unwrap();
        assert_eq!(out, [-2]);
    }
}
