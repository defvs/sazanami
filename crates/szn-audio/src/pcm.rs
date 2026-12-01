//! The canonical stream `S` (SPEC §2) and the piece grid (SPEC §4).

use szn_model::{PcmFormat, PcmId};

/// Length of the header of `S`.
pub const HEADER_LEN: u64 = 16;

/// Piece size: 1 MiB of `S` (SPEC §4).
pub const PIECE_LEN: u64 = 1 << 20;

/// The 16-byte header of `S`.
pub fn header(format: &PcmFormat) -> [u8; 16] {
    let mut h = [0u8; 16];
    h[..4].copy_from_slice(b"SZP1");
    h[4..8].copy_from_slice(&format.rate.to_le_bytes());
    h[8..10].copy_from_slice(&format.bits.to_le_bytes());
    h[10..12].copy_from_slice(&format.channels.to_le_bytes());
    h
}

/// Parses a header of `S`; `None` unless it is exactly what [`header`] makes for a v1 format.
pub fn parse_header(h: &[u8]) -> Option<PcmFormat> {
    if h.len() < 16 || &h[..4] != b"SZP1" || h[12..16] != [0; 4] {
        return None;
    }
    let format = PcmFormat {
        rate: u32::from_le_bytes(h[4..8].try_into().ok()?),
        bits: u16::from_le_bytes(h[8..10].try_into().ok()?),
        channels: u16::from_le_bytes(h[10..12].try_into().ok()?),
    };
    check_format(format.rate, u32::from(format.bits), u32::from(format.channels)).ok()
}

/// The format v1 stores, or the reason it refuses the audio (SPEC §2): bits 16 or 24, 1 or 2 channels, a rate above
/// 0.
pub fn check_format(rate: u32, bits: u32, channels: u32) -> Result<PcmFormat, String> {
    if bits != 16 && bits != 24 {
        return Err(format!("{bits}-bit audio (v1 takes 16 or 24 bits)"));
    }
    if channels != 1 && channels != 2 {
        return Err(format!("{channels} channels (v1 takes 1 or 2)"));
    }
    if rate == 0 {
        return Err("sample rate 0".into());
    }
    Ok(PcmFormat { rate, bits: bits as u16, channels: channels as u16 })
}

/// Appends LSB-aligned samples to `out` as the sample bytes of `S`: `bits / 8` bytes each, little-endian.
pub fn pack(samples: &[i32], bits: u16, out: &mut Vec<u8>) {
    match bits {
        16 => {
            out.reserve(samples.len() * 2);
            for &s in samples {
                out.extend_from_slice(&(s as i16).to_le_bytes());
            }
        }
        24 => {
            out.reserve(samples.len() * 3);
            for &s in samples {
                out.extend_from_slice(&s.to_le_bytes()[..3]);
            }
        }
        _ => unreachable!("bits are checked when the format is made"),
    }
}

/// Reads the sample bytes of `S` back into LSB-aligned samples. `bytes.len()` must be a multiple of `bits / 8`.
pub fn unpack(bytes: &[u8], bits: u16, out: &mut Vec<i32>) {
    match bits {
        16 => out.extend(bytes.as_chunks::<2>().0.iter().map(|b| i32::from(i16::from_le_bytes(*b)))),
        24 => out.extend(bytes.as_chunks::<3>().0.iter().map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)),
        _ => unreachable!("bits are checked when the format is made"),
    }
}

/// `pcm_id` of a whole `S` held in memory.
pub fn pcm_id(s: &[u8]) -> PcmId {
    PcmId(*blake3::hash(s).as_bytes())
}

/// Bytes `[b0, b1)` of `S` and the frames `[f0, f1)` that cover them (SPEC §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PieceBounds {
    /// Piece index.
    pub k: u32,
    /// First byte of `S`.
    pub b0: u64,
    /// Byte after the last.
    pub b1: u64,
    /// First frame that covers the piece.
    pub f0: u64,
    /// Frame after the last one that covers the piece.
    pub f1: u64,
}

/// Number of pieces of data of `len` bytes (`S` or a blob). Data of 0 bytes has no pieces.
pub fn piece_count(len: u64) -> u32 {
    len.div_ceil(PIECE_LEN) as u32
}

/// The bounds of piece `k` of `S` of `s_len` bytes with frames of `fs` bytes; `None` if there is no piece `k`.
pub fn piece_bounds(s_len: u64, fs: u64, k: u32) -> Option<PieceBounds> {
    let b0 = u64::from(k) * PIECE_LEN;
    if b0 >= s_len || s_len < HEADER_LEN || fs == 0 {
        return None;
    }
    let b1 = s_len.min(b0 + PIECE_LEN);
    let f0 = (b0.max(HEADER_LEN) - HEADER_LEN) / fs;
    let f1 = (b1 - HEADER_LEN).div_ceil(fs);
    Some(PieceBounds { k, b0, b1, f0, f1 })
}

/// The byte range `[b0, b1)` of piece `k` of a blob of `len` bytes.
pub fn blob_piece(len: u64, k: u32) -> Option<(u64, u64)> {
    let b0 = u64::from(k) * PIECE_LEN;
    (b0 < len).then(|| (b0, len.min(b0 + PIECE_LEN)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_vectors::{array, bytes, hash, load, uint};

    #[test]
    fn pcm_vectors() {
        let v = load("pcm.json");
        for case in array(&v["cases"]) {
            let format =
                check_format(uint(&case["rate"]) as u32, uint(&case["bits"]) as u32, uint(&case["channels"]) as u32)
                    .unwrap();
            let h = header(&format);
            assert_eq!(h.to_vec(), bytes(&case["header"]));
            assert_eq!(parse_header(&h), Some(format));
            let samples: Vec<i32> = array(&case["samples"]).iter().map(|x| x.as_i64().unwrap() as i32).collect();
            let mut s = h.to_vec();
            pack(&samples, format.bits, &mut s);
            assert_eq!(s, bytes(&case["s"]), "{}", case["name"]);
            assert_eq!(pcm_id(&s).0, hash(&case["pcm_id"]));
            let mut back = Vec::new();
            unpack(&s[16..], format.bits, &mut back);
            assert_eq!(back, samples);
            use md5::Digest;
            assert_eq!(md5::Md5::digest(&s[16..]).to_vec(), bytes(&case["md5"]));
            assert_eq!((s.len() as u64 - 16) / format.frame_size(), uint(&case["frames"]));
        }
    }

    #[test]
    fn formats_refused() {
        assert!(check_format(44100, 20, 2).unwrap_err().contains("20-bit"));
        assert!(check_format(44100, 8, 2).is_err());
        assert!(check_format(44100, 32, 2).is_err());
        assert!(check_format(44100, 16, 3).unwrap_err().contains("3 channels"));
        assert!(check_format(44100, 16, 0).is_err());
        assert!(check_format(0, 16, 2).is_err());
        let mut h = header(&PcmFormat::CD);
        assert!(parse_header(&h).is_some());
        h[12] = 1;
        assert!(parse_header(&h).is_none());
    }

    #[test]
    fn pieces_vectors() {
        let v = load("pieces.json");
        for t in array(&v["tracks"]) {
            let fs = uint(&t["frame_size"]);
            let size = uint(&t["size"]);
            let pieces = array(&t["pieces"]);
            assert_eq!(piece_count(size) as usize, pieces.len());
            for p in pieces {
                let b = piece_bounds(size, fs, uint(&p["k"]) as u32).unwrap();
                assert_eq!(
                    [u64::from(b.k), b.b0, b.b1, b.f0, b.f1],
                    [uint(&p["k"]), uint(&p["b0"]), uint(&p["b1"]), uint(&p["f0"]), uint(&p["f1"])],
                    "{}",
                    t["name"]
                );
            }
            assert!(piece_bounds(size, fs, pieces.len() as u32).is_none());
        }
        for b in array(&v["blobs"]) {
            let size = uint(&b["size"]);
            let pieces = array(&b["pieces"]);
            assert_eq!(piece_count(size) as usize, pieces.len());
            for (k, p) in pieces.iter().enumerate() {
                assert_eq!(blob_piece(size, k as u32), Some((uint(&p["b0"]), uint(&p["b1"]))));
            }
            assert_eq!(blob_piece(size, pieces.len() as u32), None);
        }
    }
}
