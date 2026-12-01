//! The piece grid (SPEC §4) and the receiver's cut of a `PieceAudio` stream (§9 steps 3–4).

use std::ops::Range;

use szn_model::{Error, PcmFormat, Result, TrackShape};

use crate::limits::{PIECE, PIECE_FRAME_SLACK};

/// The 16-byte header of `S` (SPEC §2).
pub fn s_header(format: &PcmFormat) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..4].copy_from_slice(b"SZP1");
    h[4..8].copy_from_slice(&format.rate.to_le_bytes());
    h[8..10].copy_from_slice(&format.bits.to_le_bytes());
    h[10..12].copy_from_slice(&format.channels.to_le_bytes());
    h
}

/// Number of 1 MiB pieces of data of `size` bytes (at least 1, so that an empty blob has one empty piece).
pub fn piece_count(size: u64) -> u32 {
    size.div_ceil(PIECE).max(1) as u32
}

/// Checks a track's shape against SPEC §5 (`rate` > 0, `bits` 16 or 24, `channels` 1 or 2, `frames` > 0) and that
/// its pieces can be numbered on the wire ([`check_size`]). Shapes from signed records pass the first part already;
/// the scheduler checks again so that a bad shape cannot reach the piece arithmetic.
pub fn check_shape(track: &TrackShape) -> Result<()> {
    let f = &track.format;
    if f.rate == 0 || !matches!(f.bits, 16 | 24) || !matches!(f.channels, 1 | 2) || track.frames == 0 {
        return Err(Error::Invalid(format!(
            "track of {} Hz, {} bits, {} channels, {} frames (SPEC §5)",
            f.rate, f.bits, f.channels, track.frames
        )));
    }
    let len = track
        .frames
        .checked_mul(f.frame_size())
        .and_then(|b| b.checked_add(16))
        .ok_or_else(|| Error::Invalid(format!("a track of {} frames overflows", track.frames)))?;
    check_size(len)
}

/// Checks that data of `size` bytes has at most `u32::MAX` pieces, so that each has an index on the wire.
pub fn check_size(size: u64) -> Result<()> {
    if size.div_ceil(PIECE) > u32::MAX as u64 {
        return Err(Error::Invalid(format!("{size} bytes have more pieces than the wire can number")));
    }
    Ok(())
}

/// Bytes `[b0, b1)` of piece `k` of data of `size` bytes. `None` if `k` is past the end.
pub fn byte_range(size: u64, k: u32) -> Option<Range<u64>> {
    if k >= piece_count(size) {
        return None;
    }
    let b0 = k as u64 * PIECE;
    Some(b0..size.min(b0 + PIECE))
}

/// The bounds of piece `k` of a track: bytes `[b0, b1)` of `S` and frames `[f0, f1)` that cover them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackPiece {
    /// First byte of `S`.
    pub b0: u64,
    /// Byte after the last.
    pub b1: u64,
    /// First frame that covers the piece.
    pub f0: u64,
    /// Frame after the last that covers the piece.
    pub f1: u64,
}

impl TrackPiece {
    /// Piece `k` of `track`; `None` if `k` is past the end.
    pub fn new(track: &TrackShape, k: u32) -> Option<Self> {
        let fs = track.format.frame_size();
        let r = byte_range(track.s_len(), k)?;
        let f0 = (r.start.max(16) - 16) / fs;
        let f1 = (r.end - 16).div_ceil(fs);
        Some(Self { b0: r.start, b1: r.end, f0, f1 })
    }

    /// Length in bytes.
    pub fn len(&self) -> u64 {
        self.b1 - self.b0
    }

    /// Whether the piece is empty (never, for a valid track).
    pub fn is_empty(&self) -> bool {
        self.b1 == self.b0
    }
}

/// The §9 bounds of a stream of `frames` decoded frames starting at `first_frame`, for piece `piece`: `f0 − 65535 ≤
/// first_frame ≤ f0` and `f1 ≤ first_frame + frames ≤ f1 + 65535`.
pub fn check_stream_bounds(piece: &TrackPiece, first_frame: u64, frames: u64) -> Result<()> {
    if first_frame > piece.f0 || first_frame + PIECE_FRAME_SLACK < piece.f0 {
        return Err(Error::Invalid(format!("first_frame {first_frame} outside f0 {} − 65535 ..= f0", piece.f0)));
    }
    let end = first_frame.checked_add(frames).ok_or_else(|| Error::Invalid("frame count overflows".into()))?;
    if end < piece.f1 || end > piece.f1 + PIECE_FRAME_SLACK {
        return Err(Error::Invalid(format!("stream ends at frame {end}, outside f1 {} ..= f1 + 65535", piece.f1)));
    }
    Ok(())
}

/// The largest number of frames a stream for `piece` may decode to (§9), for decoders that stop early.
pub fn max_stream_frames(piece: &TrackPiece, first_frame: u64) -> u64 {
    (piece.f1 + PIECE_FRAME_SLACK).saturating_sub(first_frame)
}

/// The receiver's steps 3–4 of §9: places `samples` (the decoded frames, `S` layout without header) at byte `16 +
/// first_frame × fs` of `S` and returns bytes `[b0, b1)` of piece `k`, with the header built from `track` for piece
/// 0. Checks the stream bounds first.
pub fn cut(track: &TrackShape, k: u32, first_frame: u64, samples: &[u8]) -> Result<Vec<u8>> {
    let piece = TrackPiece::new(track, k).ok_or_else(|| Error::Invalid(format!("no piece {k}")))?;
    let fs = track.format.frame_size();
    if !(samples.len() as u64).is_multiple_of(fs) {
        return Err(Error::Invalid("samples are not whole frames".into()));
    }
    check_stream_bounds(&piece, first_frame, samples.len() as u64 / fs)?;
    let mut out = Vec::with_capacity(piece.len() as usize);
    if piece.b0 < 16 {
        out.extend_from_slice(&s_header(&track.format)[piece.b0 as usize..16.min(piece.b1) as usize]);
    }
    // Byte offset in S of samples[0].
    let start = 16 + first_frame * fs;
    let from = piece.b0.max(16) - start;
    let to = piece.b1 - start;
    out.extend_from_slice(&samples[from as usize..to as usize]);
    debug_assert_eq!(out.len() as u64, piece.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_model::PcmId;

    fn shape(bits: u16, channels: u16, frames: u64) -> TrackShape {
        TrackShape { pcm_id: PcmId([0; 32]), format: PcmFormat { rate: 44100, bits, channels }, frames }
    }

    #[test]
    fn shapes() {
        for (bits, ch) in [(16, 1), (16, 2), (24, 1), (24, 2)] {
            check_shape(&shape(bits, ch, 1)).unwrap();
        }
        for (bits, ch, frames) in
            [(8, 2, 10), (20, 2, 10), (32, 2, 10), (0, 2, 10), (16, 0, 10), (16, 3, 10), (16, 2, 0)]
        {
            assert!(check_shape(&shape(bits, ch, frames)).is_err(), "{bits} {ch} {frames}");
        }
        let mut no_rate = shape(16, 2, 10);
        no_rate.format.rate = 0;
        assert!(check_shape(&no_rate).is_err());
        assert!(check_shape(&shape(24, 2, u64::MAX / 6 + 1)).is_err(), "overflow");
        // u32::MAX pieces are numbered 0 ..= u32::MAX − 1; one more byte needs another piece.
        let max = u32::MAX as u64 * PIECE;
        check_size(max).unwrap();
        assert!(check_size(max + 1).is_err());
        check_shape(&shape(16, 2, (max - 16) / 4)).unwrap();
        assert!(check_shape(&shape(16, 2, (max - 16) / 4 + 1)).is_err());
        check_size(0).unwrap();
    }

    #[test]
    fn vectors() {
        let v = szn_vectors::load("pieces.json");
        for t in szn_vectors::array(&v["tracks"]) {
            let track = shape(
                szn_vectors::uint(&t["bits"]) as u16,
                szn_vectors::uint(&t["channels"]) as u16,
                szn_vectors::uint(&t["frames"]),
            );
            assert_eq!(track.s_len(), szn_vectors::uint(&t["size"]));
            let pieces = szn_vectors::array(&t["pieces"]);
            assert_eq!(piece_count(track.s_len()) as usize, pieces.len());
            for p in pieces {
                let k = szn_vectors::uint(&p["k"]) as u32;
                let got = TrackPiece::new(&track, k).unwrap();
                let want = TrackPiece {
                    b0: szn_vectors::uint(&p["b0"]),
                    b1: szn_vectors::uint(&p["b1"]),
                    f0: szn_vectors::uint(&p["f0"]),
                    f1: szn_vectors::uint(&p["f1"]),
                };
                assert_eq!(got, want, "{} piece {k}", szn_vectors::text(&t["name"]));
            }
            assert_eq!(TrackPiece::new(&track, pieces.len() as u32), None);
        }
        for b in szn_vectors::array(&v["blobs"]) {
            let size = szn_vectors::uint(&b["size"]);
            let pieces = szn_vectors::array(&b["pieces"]);
            assert_eq!(piece_count(size) as usize, pieces.len());
            for p in pieces {
                let r = byte_range(size, szn_vectors::uint(&p["k"]) as u32).unwrap();
                assert_eq!((r.start, r.end), (szn_vectors::uint(&p["b0"]), szn_vectors::uint(&p["b1"])));
            }
        }
    }

    /// The receiver's cut gives bytes `[b0, b1)` of `S` for every piece of every vector track, from streams that
    /// start exactly at `f0` and from streams with the largest slack on both sides.
    #[test]
    fn cut_vectors() {
        let v = szn_vectors::load("pieces.json");
        for t in szn_vectors::array(&v["tracks"]) {
            let track = shape(
                szn_vectors::uint(&t["bits"]) as u16,
                szn_vectors::uint(&t["channels"]) as u16,
                szn_vectors::uint(&t["frames"]),
            );
            let fs = track.format.frame_size();
            let mut s = s_header(&track.format).to_vec();
            s.extend((0..track.frames * fs).map(|i| (i * 7 + i / 251) as u8));
            let samples = &s[16..];
            for p in szn_vectors::array(&t["pieces"]) {
                let k = szn_vectors::uint(&p["k"]) as u32;
                let piece = TrackPiece::new(&track, k).unwrap();
                let want = &s[piece.b0 as usize..piece.b1 as usize];
                let exact = &samples[(piece.f0 * fs) as usize..(piece.f1 * fs) as usize];
                assert_eq!(cut(&track, k, piece.f0, exact).unwrap(), want);
                // A stream that starts up to 65535 frames early and ends up to 65535 frames late (cut to the
                // track's ends: the fake has nothing outside it, so pad with junk past the track's end).
                let first = piece.f0.saturating_sub(PIECE_FRAME_SLACK);
                let mut wide = samples[(first * fs) as usize..(piece.f1 * fs) as usize].to_vec();
                wide.extend(std::iter::repeat_n(0xAA, (PIECE_FRAME_SLACK * fs) as usize));
                assert_eq!(cut(&track, k, first, &wide).unwrap(), want);
                // One frame short at either end, or one frame too many, or starting too early or late, is refused.
                assert!(cut(&track, k, piece.f0, &exact[..exact.len() - fs as usize]).is_err());
                assert!(cut(&track, k, piece.f0 + 1, &exact[fs as usize..]).is_err());
                if piece.f0 > PIECE_FRAME_SLACK {
                    let early = piece.f0 - PIECE_FRAME_SLACK - 1;
                    let long = samples[(early * fs) as usize..(piece.f1 * fs) as usize].to_vec();
                    assert!(cut(&track, k, early, &long).is_err());
                }
                let mut too_long = wide.clone();
                too_long.extend(std::iter::repeat_n(0, fs as usize));
                assert!(cut(&track, k, first, &too_long).is_err());
                assert!(cut(&track, k, piece.f0, &exact[1..]).is_err(), "not whole frames");
            }
        }
    }

    #[test]
    fn header() {
        let v = szn_vectors::load("pcm.json");
        for case in szn_vectors::array(&v["cases"]) {
            let f = PcmFormat {
                rate: szn_vectors::uint(&case["rate"]) as u32,
                bits: szn_vectors::uint(&case["bits"]) as u16,
                channels: szn_vectors::uint(&case["channels"]) as u16,
            };
            assert_eq!(s_header(&f).to_vec(), szn_vectors::bytes(&case["header"]));
        }
    }
}
