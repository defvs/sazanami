//! FLAC metadata blocks: reading them from a stream as raw bytes, STREAMINFO, VORBIS_COMMENT and PICTURE fields, and
//! writing a FLAC header back.

use std::io::{self, Read};

use szn_model::Result;

use crate::enc;

/// Block types.
pub const STREAMINFO: u8 = 0;
/// PADDING.
pub const PADDING: u8 = 1;
/// SEEKTABLE.
pub const SEEKTABLE: u8 = 3;
/// VORBIS_COMMENT.
pub const VORBIS_COMMENT: u8 = 4;
/// CUESHEET.
pub const CUESHEET: u8 = 5;
/// PICTURE.
pub const PICTURE: u8 = 6;

/// The STREAMINFO fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamInfo {
    /// Minimum block size in samples.
    pub min_block: u16,
    /// Maximum block size in samples.
    pub max_block: u16,
    /// Minimum frame size in bytes (0: unknown).
    pub min_frame: u32,
    /// Maximum frame size in bytes (0: unknown).
    pub max_frame: u32,
    /// Sample rate in Hz.
    pub rate: u32,
    /// Number of channels.
    pub channels: u32,
    /// Bits per sample.
    pub bits: u32,
    /// Total samples per channel (0: unknown).
    pub total_samples: u64,
    /// MD5 of the samples (all zero: unknown).
    pub md5: [u8; 16],
}

impl StreamInfo {
    /// Parses the 34 bytes of a STREAMINFO block.
    pub fn parse(b: &[u8]) -> Result<Self> {
        if b.len() != 34 {
            return Err(enc(format!("STREAMINFO of {} bytes", b.len())));
        }
        let x = u64::from_be_bytes(b[10..18].try_into().unwrap());
        let si = StreamInfo {
            min_block: u16::from_be_bytes([b[0], b[1]]),
            max_block: u16::from_be_bytes([b[2], b[3]]),
            min_frame: u32::from_be_bytes([0, b[4], b[5], b[6]]),
            max_frame: u32::from_be_bytes([0, b[7], b[8], b[9]]),
            rate: (x >> 44) as u32,
            channels: ((x >> 41) & 7) as u32 + 1,
            bits: ((x >> 36) & 31) as u32 + 1,
            total_samples: x & ((1 << 36) - 1),
            md5: b[18..34].try_into().unwrap(),
        };
        if si.min_block < 16 || si.max_block < si.min_block {
            return Err(enc(format!("STREAMINFO block sizes {}..{}", si.min_block, si.max_block)));
        }
        Ok(si)
    }

    /// The 34 bytes of the block.
    pub fn to_bytes(&self) -> [u8; 34] {
        let mut b = [0u8; 34];
        b[0..2].copy_from_slice(&self.min_block.to_be_bytes());
        b[2..4].copy_from_slice(&self.max_block.to_be_bytes());
        b[4..7].copy_from_slice(&self.min_frame.to_be_bytes()[1..]);
        b[7..10].copy_from_slice(&self.max_frame.to_be_bytes()[1..]);
        let x = (u64::from(self.rate) << 44)
            | (u64::from(self.channels - 1) << 41)
            | (u64::from(self.bits - 1) << 36)
            | (self.total_samples & ((1 << 36) - 1));
        b[10..18].copy_from_slice(&x.to_be_bytes());
        b[18..34].copy_from_slice(&self.md5);
        b
    }

    /// Whether the MD5 is set.
    pub fn has_md5(&self) -> bool {
        self.md5 != [0; 16]
    }
}

/// One metadata block other than STREAMINFO.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Block type.
    pub kind: u8,
    /// Block data (empty when the reader was told not to keep it).
    pub data: Vec<u8>,
}

/// The metadata of a FLAC stream.
#[derive(Clone, Debug)]
pub struct FlacMeta {
    /// The STREAMINFO block.
    pub streaminfo: StreamInfo,
    /// Its raw bytes.
    pub streaminfo_raw: [u8; 34],
    /// The other blocks in file order.
    pub blocks: Vec<Block>,
    /// Bytes before the first audio frame (ID3v2 prefix, `fLaC`, all blocks).
    pub audio_offset: u64,
}

impl FlacMeta {
    /// The blocks of one type.
    pub fn of_kind(&self, kind: u8) -> impl Iterator<Item = &Block> {
        self.blocks.iter().filter(move |b| b.kind == kind)
    }
}

/// Which block data [`read_meta`] keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Only STREAMINFO.
    StreamInfo,
    /// Everything except PADDING and SEEKTABLE data.
    Tags,
    /// Everything.
    All,
}

fn read_exact<R: Read + ?Sized>(r: &mut R, buf: &mut [u8]) -> Result<()> {
    r.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => enc("FLAC metadata cut short"),
        _ => e.into(),
    })
}

fn skip<R: Read + ?Sized>(r: &mut R, n: u64) -> Result<()> {
    let got = io::copy(&mut r.take(n), &mut io::sink())?;
    if got != n {
        return Err(enc("FLAC metadata cut short"));
    }
    Ok(())
}

/// Size of an ID3v2 tag from its 10-byte header, footer included.
pub fn id3v2_len(h: &[u8]) -> Option<u64> {
    if h.len() < 10 || &h[..3] != b"ID3" || h[6..10].iter().any(|b| b & 0x80 != 0) {
        return None;
    }
    let size = h[6..10].iter().fold(0u64, |a, &b| (a << 7) | u64::from(b));
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// Reads `fLaC` and the metadata blocks (after an optional ID3v2 tag), leaving `r` at the first audio frame.
/// STREAMINFO must come first and appear once.
pub fn read_meta<R: Read + ?Sized>(r: &mut R, keep: Keep) -> Result<FlacMeta> {
    let mut magic = [0u8; 4];
    read_exact(r, &mut magic)?;
    let mut offset = 4u64;
    if &magic[..3] == b"ID3" {
        let mut h = [0u8; 10];
        h[..4].copy_from_slice(&magic);
        read_exact(r, &mut h[4..])?;
        let len = id3v2_len(&h).ok_or_else(|| enc("bad ID3v2 header before FLAC"))?;
        skip(r, len - 10)?;
        read_exact(r, &mut magic)?;
        offset = len + 4;
    }
    if &magic != b"fLaC" {
        return Err(enc("not a FLAC stream"));
    }
    let mut streaminfo = None;
    let mut blocks = Vec::new();
    loop {
        let mut h = [0u8; 4];
        read_exact(r, &mut h)?;
        offset += 4;
        let last = h[0] & 0x80 != 0;
        let kind = h[0] & 0x7f;
        let len = u32::from_be_bytes([0, h[1], h[2], h[3]]);
        offset += u64::from(len);
        if kind == 127 {
            return Err(enc("invalid FLAC metadata block type 127"));
        }
        if streaminfo.is_none() {
            if kind != STREAMINFO {
                return Err(enc("FLAC stream without STREAMINFO first"));
            }
            let mut b = [0u8; 34];
            if len != 34 {
                return Err(enc(format!("STREAMINFO of {len} bytes")));
            }
            read_exact(r, &mut b)?;
            streaminfo = Some((StreamInfo::parse(&b)?, b));
        } else if kind == STREAMINFO {
            return Err(enc("second STREAMINFO block"));
        } else {
            let keep_data = match keep {
                Keep::StreamInfo => false,
                Keep::Tags => kind != PADDING && kind != SEEKTABLE,
                Keep::All => true,
            };
            if keep_data {
                let mut data = vec![0u8; len as usize];
                read_exact(r, &mut data)?;
                blocks.push(Block { kind, data });
            } else {
                skip(r, u64::from(len))?;
                blocks.push(Block { kind, data: Vec::new() });
            }
        }
        if last {
            break;
        }
    }
    let (streaminfo, streaminfo_raw) = streaminfo.unwrap();
    Ok(FlacMeta { streaminfo, streaminfo_raw, blocks, audio_offset: offset })
}

/// Writes `fLaC`, STREAMINFO and `blocks` in order (the last one flagged last).
pub fn write_header(streaminfo: &[u8; 34], blocks: &[Block]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(42 + blocks.iter().map(|b| b.data.len() + 4).sum::<usize>());
    out.extend_from_slice(b"fLaC");
    let all = std::iter::once((STREAMINFO, &streaminfo[..])).chain(blocks.iter().map(|b| (b.kind, &b.data[..])));
    let n = blocks.len() + 1;
    for (i, (kind, data)) in all.enumerate() {
        if data.len() >= 1 << 24 {
            return Err(crate::invalid(format!("FLAC metadata block of {} bytes", data.len())));
        }
        let last = if i + 1 == n { 0x80 } else { 0 };
        out.push(last | kind);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// A VORBIS_COMMENT block: vendor and comments, raw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VorbisComment {
    /// Vendor string.
    pub vendor: Vec<u8>,
    /// Comments in order.
    pub comments: Vec<Vec<u8>>,
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(enc(format!("{what} cut short")));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u32_le(&mut self, what: &str) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4, what)?.try_into().unwrap()))
    }
    fn u32_be(&mut self, what: &str) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4, what)?.try_into().unwrap()))
    }
}

impl VorbisComment {
    /// Parses a VORBIS_COMMENT block.
    pub fn parse(data: &[u8]) -> Result<Self> {
        const W: &str = "VORBIS_COMMENT";
        let mut c = Cursor(data);
        let n = c.u32_le(W)? as usize;
        let vendor = c.take(n, W)?.to_vec();
        let count = c.u32_le(W)?;
        let mut comments = Vec::with_capacity((count as usize).min(data.len() / 4));
        for _ in 0..count {
            let n = c.u32_le(W)? as usize;
            comments.push(c.take(n, W)?.to_vec());
        }
        Ok(Self { vendor, comments })
    }

    /// The block's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.vendor);
        out.extend_from_slice(&(self.comments.len() as u32).to_le_bytes());
        for c in &self.comments {
            out.extend_from_slice(&(c.len() as u32).to_le_bytes());
            out.extend_from_slice(c);
        }
        out
    }
}

/// A PICTURE block's fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureBlock {
    /// Picture type.
    pub picture_type: u32,
    /// MIME type bytes.
    pub mime: Vec<u8>,
    /// Description bytes.
    pub desc: Vec<u8>,
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// Colour depth.
    pub depth: u32,
    /// Indexed colours.
    pub colors: u32,
    /// The picture data.
    pub data: Vec<u8>,
}

impl PictureBlock {
    /// Parses a PICTURE block.
    pub fn parse(data: &[u8]) -> Result<Self> {
        const W: &str = "PICTURE";
        let mut c = Cursor(data);
        let picture_type = c.u32_be(W)?;
        let n = c.u32_be(W)? as usize;
        let mime = c.take(n, W)?.to_vec();
        let n = c.u32_be(W)? as usize;
        let desc = c.take(n, W)?.to_vec();
        let width = c.u32_be(W)?;
        let height = c.u32_be(W)?;
        let depth = c.u32_be(W)?;
        let colors = c.u32_be(W)?;
        let n = c.u32_be(W)? as usize;
        let data = c.take(n, W)?.to_vec();
        Ok(Self { picture_type, mime, desc, width, height, depth, colors, data })
    }

    /// The block's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.mime.len() + self.desc.len() + self.data.len());
        out.extend_from_slice(&self.picture_type.to_be_bytes());
        out.extend_from_slice(&(self.mime.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.mime);
        out.extend_from_slice(&(self.desc.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.desc);
        for v in [self.width, self.height, self.depth, self.colors, self.data.len() as u32] {
            out.extend_from_slice(&v.to_be_bytes());
        }
        out.extend_from_slice(&self.data);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaminfo_round_trip() {
        let si = StreamInfo {
            min_block: 4096,
            max_block: 4096,
            min_frame: 14,
            max_frame: 16000,
            rate: 44100,
            channels: 2,
            bits: 16,
            total_samples: 12_345_678,
            md5: [7; 16],
        };
        let b = si.to_bytes();
        assert_eq!(StreamInfo::parse(&b).unwrap(), si);
    }

    #[test]
    fn header_round_trip() {
        let si = StreamInfo {
            min_block: 4096,
            max_block: 4096,
            min_frame: 0,
            max_frame: 0,
            rate: 96000,
            channels: 1,
            bits: 24,
            total_samples: 0,
            md5: [0; 16],
        };
        let vc = VorbisComment { vendor: b"v".to_vec(), comments: vec![b"A=1".to_vec(), vec![0xff, 0xfe]] };
        let blocks =
            vec![Block { kind: VORBIS_COMMENT, data: vc.to_bytes() }, Block { kind: PADDING, data: vec![0; 10] }];
        let h = write_header(&si.to_bytes(), &blocks).unwrap();
        let mut r = &h[..];
        let m = read_meta(&mut r, Keep::All).unwrap();
        assert!(r.is_empty());
        assert_eq!(m.audio_offset, h.len() as u64);
        assert_eq!(m.streaminfo, si);
        assert_eq!(m.blocks, blocks);
        assert_eq!(VorbisComment::parse(&m.blocks[0].data).unwrap(), vc);
        let m = read_meta(&mut &h[..], Keep::Tags).unwrap();
        assert!(m.blocks[1].data.is_empty());
    }
}
