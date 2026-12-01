//! FLAC audio frames through symphonia.
//!
//! The metadata is read by [`crate::flacmeta`]; symphonia is given `fLaC`, the STREAMINFO block alone and the audio
//! frames, so that odd tags never stop decoding. symphonia's demuxer finds frames by searching for sync codes and
//! matching CRC-16s, and drops data it cannot frame; callers therefore check that the packets' sample numbers
//! follow each other ([`decode_frames`] reports them).

use std::io::{Cursor, Read};

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::default::codecs::FlacDecoder;
use symphonia::default::formats::FlacReader;
use szn_model::Result;

use crate::flacmeta::StreamInfo;
use crate::{enc, sym};

/// Decodes the audio frames of a FLAC stream whose metadata has been read (`frames` starts at the first frame
/// header). For each packet, `on_packet(first sample number, bytes of the frame, samples)` gets interleaved
/// LSB-aligned samples and returns whether to go on.
pub fn decode_frames(
    streaminfo: &StreamInfo,
    frames: impl Read + Send + Sync,
    mut on_packet: impl FnMut(u64, usize, &[i32]) -> Result<bool>,
) -> Result<()> {
    let Some(mut reader) = frame_reader(streaminfo, frames)? else { return Ok(()) };
    let params = reader
        .tracks()
        .first()
        .and_then(|t| t.codec_params.as_ref())
        .and_then(|p| p.audio())
        .cloned()
        .ok_or_else(|| enc("FLAC stream without audio parameters"))?;
    let mut decoder = FlacDecoder::try_new(&params, &AudioDecoderOptions::default()).map_err(sym)?;
    let shift = 32 - streaminfo.bits;
    let mask = if shift == 0 { 0 } else { (1i32 << shift) - 1 };
    let mut buf: Vec<i32> = Vec::new();
    while let Some(packet) = reader.next_packet().map_err(eof_is_damage)? {
        let ts = u64::try_from(packet.pts.get()).map_err(|_| enc("negative FLAC timestamp"))?;
        let decoded = decoder.decode(&packet).map_err(sym)?;
        buf.clear();
        decoded.copy_to_vec_interleaved(&mut buf);
        for s in &mut buf {
            if *s & mask != 0 {
                return Err(enc("FLAC decoder gave samples that are not left-aligned"));
            }
            *s >>= shift;
        }
        if !on_packet(ts, packet.data.len(), &buf)? {
            break;
        }
    }
    Ok(())
}

/// symphonia's reader over the frames, or `None` when there are none (symphonia refuses a stream without frames).
fn frame_reader<'s>(
    streaminfo: &StreamInfo,
    mut frames: impl Read + Send + Sync + 's,
) -> Result<Option<FlacReader<'s>>> {
    let mut first = [0u8; 1];
    let got = loop {
        match frames.read(&mut first) {
            Ok(n) => break n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    };
    if got == 0 {
        return Ok(None);
    }
    let mut prefix = Vec::with_capacity(43);
    prefix.extend_from_slice(b"fLaC");
    prefix.extend_from_slice(&[0x80, 0, 0, 34]);
    prefix.extend_from_slice(&streaminfo.to_bytes());
    prefix.push(first[0]);
    let src = Cursor::new(prefix).chain(frames);
    let mss = MediaSourceStream::new(Box::new(ReadOnlySource::new(src)), Default::default());
    FlacReader::try_new(mss, FormatOptions::default()).map(Some).map_err(eof_is_damage)
}

/// Splits the audio frames of a FLAC stream into frames without decoding them. For each one, `on_frame(first sample
/// number, samples per channel, bytes)` returns whether to go on. Frames symphonia cannot frame are dropped, so
/// callers check that the byte counts add up.
pub fn demux_frames(
    streaminfo: &StreamInfo,
    frames: impl Read + Send + Sync,
    mut on_frame: impl FnMut(u64, u64, usize) -> Result<bool>,
) -> Result<()> {
    let Some(mut reader) = frame_reader(streaminfo, frames)? else { return Ok(()) };
    while let Some(packet) = reader.next_packet().map_err(eof_is_damage)? {
        let ts = u64::try_from(packet.pts.get()).map_err(|_| enc("negative FLAC timestamp"))?;
        if !on_frame(ts, packet.dur.get(), packet.data.len())? {
            break;
        }
    }
    Ok(())
}

/// symphonia reports a stream that ends before STREAMINFO's sample count, or a damaged last frame, as an unexpected
/// end of file: that is a fault of the file, not of reading it.
fn eof_is_damage(e: symphonia::core::errors::Error) -> szn_model::Error {
    match e {
        symphonia::core::errors::Error::IoError(io) if io.kind() == std::io::ErrorKind::UnexpectedEof => {
            enc("FLAC audio ends early or its last frame is damaged")
        }
        e => sym(e),
    }
}
