//! ALAC in MP4 through symphonia. The MP4 reader needs to seek (the `moov` atom may come last).

use symphonia::core::codecs::audio::well_known::CODEC_ID_ALAC;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::default::codecs::AlacDecoder;
use symphonia::default::formats::IsoMp4Reader;
use szn_model::{PcmFormat, Result};

use super::Sink;
use crate::pcm::check_format;
use crate::source::ReadSeek;
use crate::{enc, sym, unsupported};

/// What the MP4 header says of its ALAC track.
#[derive(Clone, Debug)]
pub struct AlacHeader {
    /// The format of `S`, or why v1 refuses the file.
    pub format: std::result::Result<PcmFormat, String>,
    /// Frames in the track, when the container says.
    pub frames: Option<u64>,
}

struct MediaBox(Box<dyn ReadSeek>, u64);

impl std::io::Read for MediaBox {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Seek for MediaBox {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.0.seek(pos)
    }
}

impl symphonia::core::io::MediaSource for MediaBox {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.1)
    }
}

fn open(
    reader: Box<dyn ReadSeek>,
    len: u64,
) -> Result<(IsoMp4Reader<'static>, u32, AudioCodecParameters, Option<u64>)> {
    let mss = MediaSourceStream::new(Box::new(MediaBox(reader, len)), Default::default());
    let mp4 = IsoMp4Reader::try_new(mss, FormatOptions::default()).map_err(sym)?;
    let mut found = None;
    for t in mp4.tracks() {
        if let Some(p) = t.codec_params.as_ref().and_then(|p| p.audio()) {
            if found.is_some() {
                return Err(unsupported("MP4 file with more than one audio track"));
            }
            found = Some((t.id, p.clone(), t.num_frames));
        }
    }
    let (id, params, frames) = found.ok_or_else(|| unsupported("MP4 file without audio"))?;
    Ok((mp4, id, params, frames))
}

/// The bit depth from the ALAC magic cookie (24 bytes, or 48 with the `frma` and `alac` atom headers before it).
fn cookie_bits(params: &AudioCodecParameters) -> Result<u32> {
    let cookie = params.extra_data.as_deref().ok_or_else(|| enc("ALAC track without magic cookie"))?;
    if cookie.len() != 24 && cookie.len() != 48 {
        return Err(enc(format!("ALAC magic cookie of {} bytes", cookie.len())));
    }
    Ok(u32::from(cookie[cookie.len() - 24 + 5]))
}

fn layout(params: &AudioCodecParameters) -> Result<std::result::Result<PcmFormat, String>> {
    if params.codec != CODEC_ID_ALAC {
        return Ok(Err("MP4 audio that is not ALAC".to_string()));
    }
    let bits = cookie_bits(params)?;
    let channels = params.channels.as_ref().map(|c| c.count() as u32).ok_or_else(|| enc("ALAC without channels"))?;
    let rate = params.sample_rate.ok_or_else(|| enc("ALAC without sample rate"))?;
    Ok(check_format(rate, bits, channels))
}

/// Reads the MP4 header.
pub fn header(reader: Box<dyn ReadSeek>, len: u64) -> Result<AlacHeader> {
    let (_, _, params, frames) = open(reader, len)?;
    Ok(AlacHeader { format: layout(&params)?, frames })
}

/// Decodes the ALAC track. symphonia returns the samples shifted left by `32 − bits`; they are shifted back.
/// Returns the frames decoded and the container's frame count.
pub fn decode(reader: Box<dyn ReadSeek>, len: u64, sink: &mut dyn Sink) -> Result<(u64, Option<u64>)> {
    let (mut mp4, id, params, container_frames) = open(reader, len)?;
    let format = layout(&params)?.map_err(unsupported)?;
    sink.format(format)?;
    let mut decoder = AlacDecoder::try_new(&params, &AudioDecoderOptions::default()).map_err(sym)?;
    let shift = 32 - u32::from(format.bits);
    let mask = (1i32 << shift) - 1;
    let channels = u64::from(format.channels);
    let mut buf: Vec<i32> = Vec::new();
    let mut frames = 0u64;
    while let Some(packet) = mp4.next_packet().map_err(sym)? {
        if packet.track_id != id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(sym)?;
        buf.clear();
        decoded.copy_to_vec_interleaved(&mut buf);
        for s in &mut buf {
            if *s & mask != 0 {
                return Err(enc("ALAC decoder gave samples that are not left-aligned"));
            }
            *s >>= shift;
        }
        frames += buf.len() as u64 / channels;
        sink.samples(&buf)?;
    }
    Ok((frames, container_frames))
}
