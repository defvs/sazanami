//! Container headers of the formats ffmpeg decodes (SPEC §12): WavPack, APE, TAK and TTA. They are parsed before
//! ffmpeg runs, to refuse hybrid, DSD and float files, to know the container's frame count, and to find the file's
//! own MD5.

use std::io::SeekFrom;

use szn_model::{PcmFormat, Result};

use crate::decode::Kind;
use crate::enc;
use crate::flacmeta::id3v2_len;
use crate::pcm::check_format;
use crate::source::ReadSeek;

/// The file's own checksum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmbeddedMd5 {
    /// MD5 of the samples as `S` stores them (WavPack, TAK).
    Pcm([u8; 16]),
    /// MD5 of byte ranges of the file, in this order (APE).
    FileRanges {
        /// The stored MD5.
        md5: [u8; 16],
        /// `(offset, length)` pairs.
        ranges: Vec<(u64, u64)>,
    },
}

/// What a container header says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// The container.
    pub kind: Kind,
    /// The format of `S`, or why v1 refuses the file.
    pub format: std::result::Result<PcmFormat, String>,
    /// Bits per sample the header declares.
    pub bits: u32,
    /// Frames, when the header knows.
    pub frames: Option<u64>,
    /// The file's own checksum, when it has one.
    pub md5: Option<EmbeddedMd5>,
}

fn read_at(r: &mut dyn ReadSeek, offset: u64, buf: &mut [u8]) -> Result<()> {
    r.seek(SeekFrom::Start(offset))?;
    r.read_exact(buf).map_err(|e| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => enc("header cut short"),
        _ => e.into(),
    })
}

fn le16(b: &[u8], i: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[i], b[i + 1]]))
}

fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

/// Bytes of an ID3v2 tag at the start of the file (0 if none).
fn id3_prefix(r: &mut dyn ReadSeek) -> Result<u64> {
    let mut h = [0u8; 10];
    r.seek(SeekFrom::Start(0))?;
    let mut n = 0;
    while n < 10 {
        let k = r.read(&mut h[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(if n == 10 { id3v2_len(&h).unwrap_or(0) } else { 0 })
}

/// Parses the header of a WavPack, APE, TAK or TTA file.
pub fn parse(kind: Kind, r: &mut dyn ReadSeek, len: u64) -> Result<Header> {
    match kind {
        Kind::WavPack => wavpack(r, len),
        Kind::Ape => ape(r),
        Kind::Tak => tak(r),
        Kind::Tta => tta(r),
        _ => Err(crate::invalid(format!("{} is not decoded by ffmpeg", kind.name()))),
    }
}

const WV_RATES: [u32; 15] =
    [6000, 8000, 9600, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000, 192000];
const WV_MONO: u32 = 0x4;
const WV_HYBRID: u32 = 0x8;
const WV_FLOAT: u32 = 0x80;
const WV_INT32: u32 = 0x100;
const WV_FINAL: u32 = 0x1000;
const WV_DSD: u32 = 0x8000_0000;
const WV_ID_MD5: u8 = 0x26;
const WV_ID_SAMPLE_RATE: u8 = 0x27;
const WV_ID_DSD_BLOCK: u8 = 0x0e;
const WV_ID_CHANNEL_INFO: u8 = 0x0d;

/// The metadata sub-blocks of a WavPack block body: `(function id, data)`.
fn wv_sub_blocks(body: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut p = 0;
    while p + 2 <= body.len() {
        let id = body[p];
        let (size, hdr) = if id & 0x80 != 0 {
            if p + 4 > body.len() {
                break;
            }
            ((usize::from(body[p + 1]) | usize::from(body[p + 2]) << 8 | usize::from(body[p + 3]) << 16) * 2, 4)
        } else {
            (usize::from(body[p + 1]) * 2, 2)
        };
        let data_len = if id & 0x40 != 0 { size.saturating_sub(1) } else { size };
        let start = p + hdr;
        if start + size > body.len() {
            break;
        }
        out.push((id & 0x3f, &body[start..start + data_len]));
        p = start + size;
    }
    out
}

fn wavpack(r: &mut dyn ReadSeek, len: u64) -> Result<Header> {
    let mut h = [0u8; 32];
    read_at(r, 0, &mut h)?;
    if &h[..4] != b"wvpk" {
        return Err(enc("not a WavPack file"));
    }
    let version = le16(&h, 8);
    if !(0x402..=0x410).contains(&version) {
        return Err(crate::unsupported(format!("WavPack stream version 0x{version:x}")));
    }
    let block_len = u64::from(le32(&h, 4)) + 8;
    if !(32..=1 << 24).contains(&block_len) {
        return Err(enc("bad WavPack block size"));
    }
    let flags = le32(&h, 24);
    let total = le32(&h, 12);
    let frames = (total != u32::MAX).then(|| u64::from(total) + (u64::from(h[11]) << 32) - u64::from(h[11]));
    let mut first = vec![0u8; (block_len - 32) as usize];
    read_at(r, 32, &mut first)?;
    let subs = wv_sub_blocks(&first);
    let bytes = (flags & 3) + 1;
    let shift = (flags >> 13) & 0x1f;
    let bits = (bytes * 8).saturating_sub(shift);
    // A first block that is not also the final one starts a multichannel stream; the channel info sub-block
    // gives the count.
    let channels = if flags & WV_FINAL != 0 {
        if flags & WV_MONO != 0 { 1 } else { 2 }
    } else {
        match subs.iter().find(|(id, _)| *id == WV_ID_CHANNEL_INFO).map(|(_, d)| *d) {
            Some(d) if d.len() >= 6 => u32::from(d[0]) + (u32::from(d[2] & 0xf) << 8) + 1,
            Some(d) if !d.is_empty() => u32::from(d[0]),
            _ => 3,
        }
        .max(3)
    };
    let idx = ((flags >> 23) & 0xf) as usize;
    let rate = match WV_RATES.get(idx) {
        Some(&r) => Some(r),
        None => subs.iter().find(|(id, _)| *id == WV_ID_SAMPLE_RATE).and_then(|(_, d)| match d.len() {
            3 => Some(u32::from_le_bytes([d[0], d[1], d[2], 0])),
            4 => Some(u32::from_le_bytes([d[0], d[1], d[2], d[3]])),
            _ => None,
        }),
    };
    let dsd = flags & WV_DSD != 0 || subs.iter().any(|(id, _)| *id == WV_ID_DSD_BLOCK);
    let format = if flags & WV_HYBRID != 0 {
        Err("WavPack hybrid (lossy part only would be decoded)".to_string())
    } else if dsd {
        Err("WavPack DSD".to_string())
    } else if flags & WV_FLOAT != 0 {
        Err("float PCM".to_string())
    } else if flags & WV_INT32 != 0 {
        Err("32-bit audio (v1 takes 16 or 24 bits)".to_string())
    } else if channels > 2 {
        Err(format!("{channels} channels (v1 takes 1 or 2)"))
    } else {
        match rate {
            Some(rate) => check_format(rate, bits, channels),
            None => Err("WavPack without sample rate".to_string()),
        }
    };
    // The MD5 is in the first block or in a block without samples at the end: walk the block headers.
    let mut md5 = subs.iter().find(|(id, _)| *id == WV_ID_MD5).and_then(|(_, d)| d.get(..16));
    let mut found: Option<[u8; 16]> = md5.map(|m| m.try_into().unwrap());
    let mut pos = block_len;
    let mut blocks = 1u64;
    while found.is_none() && pos + 32 <= len {
        let mut bh = [0u8; 32];
        read_at(r, pos, &mut bh)?;
        if &bh[..4] != b"wvpk" {
            break;
        }
        let bl = u64::from(le32(&bh, 4)) + 8;
        if !(32..=1 << 24).contains(&bl) {
            return Err(enc("bad WavPack block size"));
        }
        if le32(&bh, 20) == 0 {
            let mut body = vec![0u8; (bl - 32) as usize];
            read_at(r, pos + 32, &mut body)?;
            md5 = wv_sub_blocks(&body).iter().find(|(id, _)| *id == WV_ID_MD5).and_then(|(_, d)| d.get(..16));
            found = md5.map(|m| m.try_into().unwrap());
        }
        pos += bl;
        blocks += 1;
        if blocks > 10_000_000 {
            break;
        }
    }
    Ok(Header { kind: Kind::WavPack, format, bits, frames, md5: found.map(EmbeddedMd5::Pcm) })
}

const APE_FLOAT: u32 = 4096;

fn ape(r: &mut dyn ReadSeek) -> Result<Header> {
    let base = id3_prefix(r)?;
    let mut d = [0u8; 52];
    read_at(r, base, &mut d[..6])?;
    if &d[..4] != b"MAC " {
        return Err(enc("not an APE file"));
    }
    let version = le16(&d, 4);
    if version >= 3980 {
        read_at(r, base, &mut d)?;
        let desc_len = u64::from(le32(&d, 8));
        let header_len = u64::from(le32(&d, 12));
        let seek_len = u64::from(le32(&d, 16));
        let wav_len = u64::from(le32(&d, 20));
        let frames_len = u64::from(le32(&d, 24)) | (u64::from(le32(&d, 28)) << 32);
        let term_len = u64::from(le32(&d, 32));
        let md5: [u8; 16] = d[36..52].try_into().unwrap();
        if desc_len < 52 || header_len < 24 {
            return Err(enc("APE descriptor too short"));
        }
        let mut h = [0u8; 24];
        read_at(r, base + desc_len, &mut h)?;
        let flags = le16(&h, 2);
        let per_frame = u64::from(le32(&h, 4));
        let final_blocks = u64::from(le32(&h, 8));
        let total_frames = u64::from(le32(&h, 12));
        let bits = le16(&h, 16);
        let channels = le16(&h, 18);
        let rate = le32(&h, 20);
        let samples = if total_frames == 0 { 0 } else { (total_frames - 1) * per_frame + final_blocks };
        let format =
            if flags & APE_FLOAT != 0 { Err("float PCM".to_string()) } else { check_format(rate, bits, channels) };
        let header_at = base + desc_len;
        let seek_at = header_at + header_len;
        let wav_at = seek_at + seek_len;
        let frames_at = wav_at + wav_len;
        let term_at = frames_at + frames_len;
        let md5 = (md5 != [0; 16]).then(|| EmbeddedMd5::FileRanges {
            md5,
            ranges: vec![
                (wav_at, wav_len),
                (frames_at, frames_len),
                (term_at, term_len),
                (header_at, 24),
                (seek_at, seek_len),
            ],
        });
        Ok(Header { kind: Kind::Ape, format, bits, frames: Some(samples), md5 })
    } else {
        // Old header: no MD5.
        let mut h = [0u8; 32];
        read_at(r, base, &mut h)?;
        let compression = le16(&h, 6);
        let flags = le16(&h, 8);
        let channels = le16(&h, 10);
        let rate = le32(&h, 12);
        let total_frames = u64::from(le32(&h, 24));
        let final_blocks = u64::from(le32(&h, 28));
        let bits = if flags & 1 != 0 {
            8
        } else if flags & 8 != 0 {
            24
        } else {
            16
        };
        let per_frame = if version >= 3950 {
            73728 * 4
        } else if version >= 3900 || (version >= 3800 && compression == 4000) {
            73728
        } else {
            9216
        };
        let samples = if total_frames == 0 { 0 } else { (total_frames - 1) * per_frame + final_blocks };
        Ok(Header {
            kind: Kind::Ape,
            format: check_format(rate, bits, channels),
            bits,
            frames: Some(samples),
            md5: None,
        })
    }
}

/// Reads `n` bits least significant first, as TAK's bit reader does.
struct LeBits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl LeBits<'_> {
    fn get(&mut self, n: u32) -> Result<u64> {
        let mut v = 0u64;
        for i in 0..n {
            let byte = *self.data.get(self.pos / 8).ok_or_else(|| enc("TAK STREAMINFO cut short"))?;
            v |= u64::from((byte >> (self.pos % 8)) & 1) << i;
            self.pos += 1;
        }
        Ok(v)
    }
}

fn tak(r: &mut dyn ReadSeek) -> Result<Header> {
    let base = id3_prefix(r)?;
    let mut m = [0u8; 4];
    read_at(r, base, &mut m)?;
    if &m != b"tBaK" {
        return Err(enc("not a TAK file"));
    }
    let mut pos = base + 4;
    let mut info = None;
    let mut md5 = None;
    for _ in 0..64 {
        let mut h = [0u8; 4];
        read_at(r, pos, &mut h)?;
        let kind = h[0] & 0x7f;
        let size = u64::from(u32::from_le_bytes([h[1], h[2], h[3], 0]));
        pos += 4;
        match kind {
            0 => break,
            1 => {
                if !(4..=256).contains(&size) {
                    return Err(enc("bad TAK STREAMINFO size"));
                }
                let mut b = vec![0u8; size as usize - 3];
                read_at(r, pos, &mut b)?;
                let mut bits = LeBits { data: &b, pos: 0 };
                let _codec = bits.get(6)?;
                let _profile = bits.get(4)?;
                let _frame_duration = bits.get(4)?;
                let samples = bits.get(35)?;
                let data_type = bits.get(3)?;
                let rate = bits.get(18)? as u32 + 6000;
                let bps = bits.get(5)? as u32 + 8;
                let channels = bits.get(4)? as u32 + 1;
                info = Some((samples, data_type, rate, bps, channels));
            }
            6 => {
                if size != 19 {
                    return Err(enc("bad TAK MD5 size"));
                }
                let mut b = [0u8; 16];
                read_at(r, pos, &mut b)?;
                md5 = Some(b);
            }
            _ => {}
        }
        pos += size;
    }
    let (samples, data_type, rate, bits, channels) = info.ok_or_else(|| enc("TAK file without STREAMINFO"))?;
    let format = if data_type != 0 {
        Err(format!("TAK data type {data_type} (not integer PCM)"))
    } else {
        check_format(rate, bits, channels)
    };
    let frames = (samples != (1 << 35) - 1).then_some(samples);
    Ok(Header { kind: Kind::Tak, format, bits, frames, md5: md5.map(EmbeddedMd5::Pcm) })
}

fn tta(r: &mut dyn ReadSeek) -> Result<Header> {
    let base = id3_prefix(r)?;
    let mut h = [0u8; 22];
    read_at(r, base, &mut h)?;
    if &h[..4] != b"TTA1" {
        return Err(enc("not a TTA file"));
    }
    let fmt = le16(&h, 4);
    let channels = le16(&h, 6);
    let bits = le16(&h, 8);
    let rate = le32(&h, 10);
    let samples = u64::from(le32(&h, 14));
    let format = match fmt {
        1 => check_format(rate, bits, channels),
        2 => Err("encrypted TTA".to_string()),
        3 => Err("float PCM".to_string()),
        other => Err(format!("TTA format {other}")),
    };
    Ok(Header { kind: Kind::Tta, format, bits, frames: Some(samples), md5: None })
}

/// Checks an [`EmbeddedMd5::FileRanges`] against the file.
pub fn check_file_md5(r: &mut dyn ReadSeek, md5: &[u8; 16], ranges: &[(u64, u64)]) -> Result<bool> {
    use md5::Digest;
    let mut h = md5::Md5::new();
    let mut buf = vec![0u8; 256 * 1024];
    for &(offset, len) in ranges {
        r.seek(SeekFrom::Start(offset))?;
        let mut left = len;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            r.read_exact(&mut buf[..n]).map_err(|_| enc("file shorter than its header says"))?;
            h.update(&buf[..n]);
            left -= n as u64;
        }
    }
    Ok(h.finalize().as_slice() == md5)
}
