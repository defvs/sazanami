//! WAV and AIFF, read directly so that the bit rules of SPEC §2 apply to the container values exactly.

use std::io::{self, Read};

use szn_model::{PcmFormat, Result};

use super::{Sink, Unpacker};
use crate::enc;
use crate::pcm::check_format;

/// The PCM layout of a WAV or AIFF file, read from its header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmHeader {
    /// The format of `S`, or why v1 refuses the file.
    pub format: std::result::Result<PcmFormat, String>,
    /// Bytes per sample in the container.
    pub container_bytes: usize,
    /// Valid bits per sample.
    pub bits: u32,
    /// Channels.
    pub channels: u32,
    /// Big-endian samples (AIFF).
    pub big_endian: bool,
    /// Frames in the file.
    pub frames: u64,
}

fn read_exact<R: Read + ?Sized>(r: &mut R, buf: &mut [u8], what: &str) -> Result<()> {
    r.read_exact(buf).map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => enc(format!("{what} cut short")),
        _ => e.into(),
    })
}

fn skip<R: Read + ?Sized>(r: &mut R, n: u64, what: &str) -> Result<()> {
    if io::copy(&mut r.take(n), &mut io::sink())? != n {
        return Err(enc(format!("{what} cut short")));
    }
    Ok(())
}

const PCM_GUID_TAIL: [u8; 14] = [0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];

/// Reads a WAV header up to the start of the `data` chunk's samples.
pub fn wav_header<R: Read + ?Sized>(r: &mut R) -> Result<PcmHeader> {
    let mut h = [0u8; 12];
    read_exact(r, &mut h, "WAV header")?;
    if &h[..4] != b"RIFF" || &h[8..] != b"WAVE" {
        return Err(enc("not a RIFF WAVE file"));
    }
    let mut fmt: Option<Vec<u8>> = None;
    loop {
        let mut c = [0u8; 8];
        read_exact(r, &mut c, "WAV file without data chunk")?;
        let size = u32::from_le_bytes(c[4..].try_into().unwrap());
        match &c[..4] {
            b"fmt " => {
                if fmt.is_some() {
                    return Err(enc("second fmt chunk"));
                }
                if !(16..=1024).contains(&size) {
                    return Err(enc(format!("fmt chunk of {size} bytes")));
                }
                let mut b = vec![0u8; size as usize];
                read_exact(r, &mut b, "fmt chunk")?;
                skip(r, u64::from(size & 1), "fmt chunk")?;
                fmt = Some(b);
            }
            b"data" => {
                let fmt = fmt.ok_or_else(|| enc("data chunk before fmt chunk"))?;
                return wav_layout(&fmt, u64::from(size));
            }
            _ => skip(r, u64::from(size) + u64::from(size & 1), "WAV chunk")?,
        }
    }
}

fn wav_layout(f: &[u8], data_len: u64) -> Result<PcmHeader> {
    let u16_at = |i: usize| u16::from_le_bytes([f[i], f[i + 1]]);
    let tag = u16_at(0);
    let channels = u32::from(u16_at(2));
    let rate = u32::from_le_bytes(f[4..8].try_into().unwrap());
    let block_align = u64::from(u16_at(12));
    let container_bits = u32::from(u16_at(14));
    let mut refuse = None;
    let mut bits = container_bits;
    let mut container_bytes = container_bits.div_ceil(8) as usize;
    match tag {
        1 => {}
        3 => refuse = Some("float PCM".to_string()),
        0xFFFE => {
            if f.len() < 40 {
                return Err(enc("WAVE_FORMAT_EXTENSIBLE fmt chunk too short"));
            }
            let valid = u32::from(u16_at(18));
            let sub = u16_at(24);
            if f[26..40] != PCM_GUID_TAIL || (sub != 1 && sub != 3) {
                refuse = Some("WAV subformat other than integer PCM".to_string());
            } else if sub == 3 {
                refuse = Some("float PCM".to_string());
            }
            if container_bits % 8 != 0 {
                return Err(enc(format!("WAV container of {container_bits} bits")));
            }
            container_bytes = container_bits as usize / 8;
            if valid != 0 {
                if valid > container_bits {
                    return Err(enc(format!("{valid} valid bits in a {container_bits}-bit container")));
                }
                bits = valid;
            }
        }
        other => refuse = Some(format!("WAV format tag 0x{other:04x} (not integer PCM)")),
    }
    let format = match refuse {
        Some(r) => Err(r),
        None => check_format(rate, bits, channels),
    };
    if format.is_ok() && !(2..=4).contains(&container_bytes) {
        return Err(enc(format!("WAV container of {container_bytes} bytes")));
    }
    let frame = channels as u64 * container_bytes as u64;
    if format.is_ok() && block_align != frame {
        return Err(enc(format!("WAV block align {block_align}, expected {frame}")));
    }
    if format.is_ok() && !data_len.is_multiple_of(frame) {
        return Err(enc("WAV data chunk is not whole frames"));
    }
    let frames = data_len.checked_div(frame).unwrap_or(0);
    Ok(PcmHeader { format, container_bytes, bits, channels, big_endian: false, frames })
}

/// The sample rate of an 80-bit IEEE extended number, if it is a whole number of Hz that fits a u32.
fn ext80_rate(b: &[u8; 10]) -> Option<u32> {
    let exp = i32::from(u16::from_be_bytes([b[0], b[1]]) & 0x7fff);
    let negative = b[0] & 0x80 != 0;
    let mant = u64::from_be_bytes(b[2..10].try_into().unwrap());
    if negative || mant == 0 {
        return None;
    }
    // value = mant × 2^(exp − 16383 − 63)
    let e = exp - 16383 - 63;
    if e >= 0 {
        return None;
    }
    let s = (-e) as u32;
    if s >= 64 || mant & ((1u64 << s) - 1) != 0 {
        return None;
    }
    u32::try_from(mant >> s).ok()
}

/// Reads an AIFF or AIFF-C header up to the first sample of the `SSND` chunk.
pub fn aiff_header<R: Read + ?Sized>(r: &mut R) -> Result<PcmHeader> {
    let mut h = [0u8; 12];
    read_exact(r, &mut h, "AIFF header")?;
    let aifc = match &h[8..] {
        b"AIFF" if &h[..4] == b"FORM" => false,
        b"AIFC" if &h[..4] == b"FORM" => true,
        _ => return Err(enc("not an AIFF file")),
    };
    let mut comm: Option<PcmHeader> = None;
    loop {
        let mut c = [0u8; 8];
        read_exact(r, &mut c, "AIFF file without SSND chunk")?;
        let size = u32::from_be_bytes(c[4..].try_into().unwrap());
        match &c[..4] {
            b"COMM" => {
                if !(18..=1024).contains(&size) {
                    return Err(enc(format!("COMM chunk of {size} bytes")));
                }
                let mut b = vec![0u8; size as usize];
                read_exact(r, &mut b, "COMM chunk")?;
                skip(r, u64::from(size & 1), "COMM chunk")?;
                let channels = u32::from(u16::from_be_bytes([b[0], b[1]]));
                let frames = u64::from(u32::from_be_bytes(b[2..6].try_into().unwrap()));
                let bits = u32::from(u16::from_be_bytes([b[6], b[7]]));
                let rate = ext80_rate(b[8..18].try_into().unwrap());
                let mut big_endian = true;
                let mut refuse = None;
                if aifc {
                    if b.len() < 22 {
                        return Err(enc("AIFF-C COMM chunk without compression type"));
                    }
                    match &b[18..22] {
                        b"NONE" | b"twos" => {}
                        b"sowt" => big_endian = false,
                        b"fl32" | b"FL32" | b"fl64" | b"FL64" => refuse = Some("float PCM".to_string()),
                        other => {
                            refuse = Some(format!("AIFF-C compression {}", String::from_utf8_lossy(other)));
                        }
                    }
                }
                let format = match (refuse, rate) {
                    (Some(r), _) => Err(r),
                    (None, None) => Err("sample rate that is not a whole number of Hz".to_string()),
                    (None, Some(rate)) => check_format(rate, bits, channels),
                };
                let container_bytes = bits.div_ceil(8) as usize;
                comm = Some(PcmHeader { format, container_bytes, bits, channels, big_endian, frames });
            }
            b"SSND" => {
                let comm = comm.ok_or_else(|| enc("SSND chunk before COMM chunk (not supported)"))?;
                let mut b = [0u8; 8];
                read_exact(r, &mut b, "SSND chunk")?;
                let offset = u64::from(u32::from_be_bytes(b[..4].try_into().unwrap()));
                skip(r, offset, "SSND chunk")?;
                let data_len = u64::from(size).checked_sub(8 + offset).ok_or_else(|| enc("SSND offset too large"))?;
                let need = comm.frames * comm.channels as u64 * comm.container_bytes as u64;
                if comm.format.is_ok() && data_len < need {
                    return Err(enc("SSND chunk shorter than COMM says"));
                }
                return Ok(comm);
            }
            _ => skip(r, u64::from(size) + u64::from(size & 1), "AIFF chunk")?,
        }
    }
}

/// Decodes the samples after [`wav_header`] or [`aiff_header`]. Returns the frames given to `sink`.
pub fn decode_pcm<R: Read + ?Sized>(r: &mut R, h: &PcmHeader, sink: &mut dyn Sink) -> Result<u64> {
    let format = h.format.clone().map_err(crate::unsupported)?;
    sink.format(format)?;
    let unpacker = Unpacker::new(h.container_bytes, h.bits, h.big_endian);
    let frame = h.channels as usize * h.container_bytes;
    let per_read = (256 * 1024 / frame).max(1);
    let mut buf = vec![0u8; per_read * frame];
    let mut samples = Vec::with_capacity(per_read * h.channels as usize);
    let mut left = h.frames;
    while left > 0 {
        let n = (left.min(per_read as u64)) as usize;
        read_exact(r, &mut buf[..n * frame], "audio data")?;
        samples.clear();
        unpacker.unpack(&buf[..n * frame], &mut samples)?;
        sink.samples(&samples)?;
        left -= n as u64;
    }
    Ok(h.frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ext80() {
        // 44100 Hz as written by most tools.
        let b = [0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0];
        assert_eq!(ext80_rate(&b), Some(44100));
        let b = [0x40, 0x0f, 0xbb, 0x80, 0, 0, 0, 0, 0, 0];
        assert_eq!(ext80_rate(&b), Some(96000));
        // 0.5 Hz
        let b = [0x3f, 0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(ext80_rate(&b), None);
    }
}
