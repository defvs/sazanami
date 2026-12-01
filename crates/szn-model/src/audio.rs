//! Audio facts and pieces shared by `szn-audio`, `szn-rip` and `szn-net` (SPEC §2–§4, §9).

use std::path::PathBuf;

use crate::error::Result;
use crate::id::PcmId;

/// Where an audio or release file lives in the library.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FileRef {
    /// A plain file.
    Path(PathBuf),
    /// A member of a ZIP archive.
    ZipMember {
        /// The ZIP file.
        zip: PathBuf,
        /// The member's name exactly as stored in the ZIP's central directory (CP932, UTF-8 or other bytes), so
        /// that it can be found and decoded again (SPEC §11).
        raw_name: Vec<u8>,
    },
}

/// The sample format of `S` (SPEC §2). v1 accepts bits 16 or 24 and 1 or 2 channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PcmFormat {
    /// Sample rate in Hz.
    pub rate: u32,
    /// Valid bits per sample: 16 or 24.
    pub bits: u16,
    /// 1 or 2.
    pub channels: u16,
}

impl PcmFormat {
    /// 44100 Hz, 16-bit, stereo.
    pub const CD: PcmFormat = PcmFormat { rate: 44100, bits: 16, channels: 2 };

    /// Frame size `fs` = channels × bits / 8 bytes.
    pub const fn frame_size(&self) -> u64 {
        self.channels as u64 * (self.bits as u64 / 8)
    }
}

/// Where a track sits on its disc, which changes its AccurateRip values (SPEC §3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CdTrackPosition {
    /// The lowest-numbered audio track of the TOC: the first 2939 frames are left out.
    pub first_audio: bool,
    /// The highest-numbered audio track of the TOC: the last 2940 frames are left out.
    pub last_audio: bool,
}

/// AccurateRip v1 and v2 for one position.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccurateRip {
    /// The position the values were computed for.
    pub position: CdTrackPosition,
    /// v1.
    pub ar1: u32,
    /// v2.
    pub ar2: u32,
}

/// The CD values of a 44100/16/2 track (SPEC §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CdValues {
    /// CRC-32 over the sample bytes.
    pub crc32: u32,
    /// CRC-32 over the sample bytes without the 16-bit samples equal to 0.
    pub crc32_skip_zero: u32,
    /// AccurateRip values; `None` for track 0 or when no position was given.
    pub ar: Option<AccurateRip>,
}

/// What decoding one track gives: its identity, format, length and checksums.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrackAudioFacts {
    /// `BLAKE3(S)`.
    pub pcm_id: PcmId,
    /// The format of `S`.
    pub format: PcmFormat,
    /// Number of frames.
    pub frames: u64,
    /// MD5 of `S` without its header: what FLAC stores in STREAMINFO.
    pub md5: [u8; 16],
    /// Present only for 44100/16/2 tracks when the caller asked for CD values.
    pub cd: Option<CdValues>,
}

/// What a receiver knows of a track from its record, enough to place and check pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrackShape {
    /// `BLAKE3(S)`.
    pub pcm_id: PcmId,
    /// The record's rate, bits and channels.
    pub format: PcmFormat,
    /// The record's `frames`.
    pub frames: u64,
}

impl TrackShape {
    /// The length of `S`: `16 + frames × fs`.
    pub const fn s_len(&self) -> u64 {
        16 + self.frames * self.format.frame_size()
    }
}

/// A `PieceAudio` response (SPEC §9): a complete FLAC stream whose decoded frames start at `first_frame` of the
/// track and cover the piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PieceAudio {
    /// The track frame the stream's first decoded frame lands on.
    pub first_frame: u64,
    /// A complete FLAC stream (STREAMINFO included).
    pub flac: Vec<u8>,
}

/// Which pieces of a track a node can serve: bit `k` is bit `k % 8` (least significant first) of byte `k / 8`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PieceBitmap {
    /// Number of pieces of the track.
    pub pieces: u32,
    /// `ceil(pieces / 8)` bytes; bits past `pieces` are 0.
    pub bits: Vec<u8>,
}

impl PieceBitmap {
    /// A bitmap of `pieces` pieces, none held.
    pub fn new(pieces: u32) -> Self {
        Self { pieces, bits: vec![0; pieces.div_ceil(8) as usize] }
    }

    /// Whether piece `k` is held.
    pub fn get(&self, k: u32) -> bool {
        k < self.pieces && self.bits[(k / 8) as usize] & (1 << (k % 8)) != 0
    }

    /// Marks piece `k` as held. Panics if `k` is out of range.
    pub fn set(&mut self, k: u32) {
        assert!(k < self.pieces, "piece {k} of {}", self.pieces);
        self.bits[(k / 8) as usize] |= 1 << (k % 8);
    }

    /// Number of pieces held.
    pub fn count(&self) -> u32 {
        self.bits.iter().map(|b| b.count_ones()).sum()
    }
}

/// How much of a track a node can serve (a `Have` response, SPEC §9).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TrackHolding {
    /// Every piece.
    Complete,
    /// Some pieces.
    Partial(PieceBitmap),
}

/// Serves pieces of tracks to peers (SPEC §9 `Have` and `PieceAudio`).
///
/// Implemented by `szn-audio` for library tracks (FLAC frame pass-through or encoding from the materialised track
/// cache) and by `szn-net` for its download store (the `first_frame` and FLAC stream received, served as is).
///
/// Calls block (file reads, decoding, encoding): async callers use `tokio::task::spawn_blocking`.
pub trait PieceSource: Send + Sync {
    /// Which pieces of the track this source can serve now; `None` if it has none.
    fn holding(&self, pcm_id: &PcmId) -> Result<Option<TrackHolding>>;

    /// Piece `k` of the track as a FLAC stream meeting the bounds of SPEC §9 (`f0 − 65535 ≤ first_frame ≤ f0`, at
    /// most 65535 frames past `f1`); `None` if this source cannot serve it.
    fn piece_audio(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>>;
}

/// Turns a received `PieceAudio` into the bytes of `S` it covers (SPEC §9, receiver steps 1–4).
///
/// Implemented by `szn-audio`; `szn-net` calls it, then checks the result against the outboard (step 5).
pub trait PieceDecoder: Send + Sync {
    /// Checks STREAMINFO against `track.format`, decodes with the frame limits of SPEC §9 (stopping as soon as they
    /// are exceeded), places the frames at byte `16 + first_frame × fs` of `S`, and returns bytes `[b0, b1)` of
    /// piece `k` (piece 0 starts with the header built from `track`). Errors are [`Error::Encoding`] or
    /// [`Error::Invalid`]: the peer sent bad data.
    ///
    /// [`Error::Encoding`]: crate::Error::Encoding
    /// [`Error::Invalid`]: crate::Error::Invalid
    fn decode_piece(&self, track: &TrackShape, k: u32, piece: &PieceAudio) -> Result<Vec<u8>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap() {
        let mut b = PieceBitmap::new(10);
        assert_eq!(b.bits.len(), 2);
        b.set(0);
        b.set(9);
        assert!(b.get(0) && b.get(9) && !b.get(1) && !b.get(10));
        assert_eq!(b.bits, [0x01, 0x02]);
        assert_eq!(b.count(), 2);
    }

    #[test]
    fn shape() {
        let t = TrackShape { pcm_id: PcmId([0; 32]), format: PcmFormat::CD, frames: 1_000_000 };
        assert_eq!(t.s_len(), 4_000_016);
        let f = PcmFormat { rate: 96000, bits: 24, channels: 2 };
        assert_eq!(f.frame_size(), 6);
    }
}
