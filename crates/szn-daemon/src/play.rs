//! Playing tracks (SPEC §10, Playing): a track as a WAV file read by byte ranges (`GET /api/play/{pcm_id}`), from the
//! library whatever the format of its file, or, for a track a preview or a download fetches, from the pieces that
//! have arrived in the download store.
//!
//! The WAV file is a RIFF header followed by the samples of `S` (SPEC §4: little-endian, interleaved, `bits / 8`
//! bytes each): byte `o ≥ H` of the file is byte `16 + o − H` of `S`, `H` being the header's length (44 bytes;
//! 68 with `WAVE_FORMAT_EXTENSIBLE`, used for 24-bit audio).

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::Result;
use serde_json::{Value, json};
use szn_audio::pieces::{LibraryPieces, decode_piece};
use szn_audio::track::TrackLocator;
use szn_model::{PcmFormat, PcmId, PieceSource, TrackShape};
use szn_net::dstore::DownloadStore;

use crate::api::NetApi;
use crate::library::StoreLocator;
use crate::state::Node;

/// The longest range one request reads.
pub const MAX_LEN: u64 = 4 << 20;

/// Pieces of `S` (1 MiB) kept decoded.
const DECODED_KEPT: usize = 24;

/// Piece length of `S` (SPEC §4).
const PIECE: u64 = szn_audio::pcm::PIECE_LEN;

/// A decoded piece of a track's `S`, by track and piece index.
type Decoded = ((PcmId, u32), Arc<Vec<u8>>);

/// The playing state of a node: its library's pieces and the pieces last decoded.
#[derive(Default)]
pub struct Player {
    locator: OnceLock<Arc<StoreLocator>>,
    pieces: OnceLock<Arc<LibraryPieces>>,
    decoded: Mutex<VecDeque<Decoded>>,
}

/// The length of the WAV header of a format.
pub fn header_len(f: &PcmFormat) -> u64 {
    if extensible(f) { 68 } else { 44 }
}

fn extensible(f: &PcmFormat) -> bool {
    f.bits > 16 || f.channels > 2
}

/// The WAV header of a track of `frames` frames.
pub fn wav_header(f: &PcmFormat, frames: u64) -> Vec<u8> {
    let fs = f.frame_size();
    let data = frames.saturating_mul(fs);
    let hl = header_len(f);
    let riff = u32::try_from(hl - 8 + data).unwrap_or(u32::MAX);
    let data32 = u32::try_from(data).unwrap_or(u32::MAX);
    let ext = extensible(f);
    let mut h = Vec::with_capacity(hl as usize);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&riff.to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&(if ext { 40u32 } else { 16 }).to_le_bytes());
    h.extend_from_slice(&(if ext { 0xFFFEu16 } else { 1 }).to_le_bytes());
    h.extend_from_slice(&f.channels.to_le_bytes());
    h.extend_from_slice(&f.rate.to_le_bytes());
    h.extend_from_slice(&u32::try_from(u64::from(f.rate) * fs).unwrap_or(u32::MAX).to_le_bytes());
    h.extend_from_slice(&(fs as u16).to_le_bytes());
    h.extend_from_slice(&f.bits.to_le_bytes());
    if ext {
        h.extend_from_slice(&22u16.to_le_bytes());
        h.extend_from_slice(&f.bits.to_le_bytes());
        let mask: u32 = if f.channels == 1 { 0x4 } else { 0x3 };
        h.extend_from_slice(&mask.to_le_bytes());
        // KSDATAFORMAT_SUBTYPE_PCM.
        h.extend_from_slice(&[0x01, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    }
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data32.to_le_bytes());
    h
}

/// The size of a track's WAV file.
pub fn wav_size(shape: &TrackShape) -> u64 {
    header_len(&shape.format) + shape.frames * shape.format.frame_size()
}

enum Source {
    Library,
    Store(Arc<DownloadStore>),
}

/// A track that can be read, or is on its way.
struct Track {
    shape: TrackShape,
    source: Source,
    /// Verified pieces in the download store.
    verified: HashSet<u32>,
    failed: Option<String>,
}

impl Track {
    /// Bytes of `S` from its start that can be read.
    fn ready_s(&self) -> u64 {
        match self.source {
            Source::Library => self.shape.s_len(),
            Source::Store(_) => {
                let mut k = 0u32;
                while self.verified.contains(&k) {
                    k += 1;
                }
                (u64::from(k) * PIECE).min(self.shape.s_len())
            }
        }
    }
}

/// A track's shape from a record holding it.
fn shape_from_records(node: &Node, pcm: &PcmId) -> Result<Option<TrackShape>> {
    for id in node.store.records_with_track(pcm)? {
        if let Some((_, _, r)) = crate::show::release(node, &id)?
            && let Some(t) = r.discs.iter().flat_map(|d| &d.tracks).find(|t| t.pcm_id == *pcm)
        {
            let format = PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels };
            return Ok(Some(TrackShape { pcm_id: *pcm, format, frames: t.frames }));
        }
    }
    Ok(None)
}

impl Player {
    fn locator(&self, node: &Node) -> Arc<StoreLocator> {
        self.locator.get_or_init(|| Arc::new(StoreLocator::new(node.store.clone(), false))).clone()
    }

    fn library(&self, node: &Node) -> Result<Arc<LibraryPieces>> {
        if let Some(p) = self.pieces.get() {
            return Ok(p.clone());
        }
        let locator: Arc<dyn TrackLocator> = self.locator(node);
        let p = Arc::new(LibraryPieces::new(node.analyzer.clone(), locator, node.track_cache()?));
        Ok(self.pieces.get_or_init(|| p).clone())
    }

    fn find(&self, node: &Node, net: Option<&dyn NetApi>, pcm: &PcmId) -> Result<Option<Track>> {
        if let Some(loc) = self.locator(node).locate(pcm)?.into_iter().next() {
            let shape = TrackShape { pcm_id: *pcm, format: loc.format, frames: loc.frames };
            return Ok(Some(Track { shape, source: Source::Library, verified: HashSet::new(), failed: None }));
        }
        let Some(a) = net.and_then(|n| n.arriving(pcm)) else { return Ok(None) };
        let shape = match a.shape {
            Some(s) => s,
            None => match shape_from_records(node, pcm)? {
                Some(s) => s,
                None => return Ok(None),
            },
        };
        let verified = a.store.verified(&pcm.0)?;
        Ok(Some(Track { shape, source: Source::Store(a.store), verified, failed: a.failed }))
    }

    /// Bytes `[b0, b1)` of `S` of piece `k`; `None` when the piece is not there.
    fn piece(&self, node: &Node, t: &Track, k: u32) -> Result<Option<Arc<Vec<u8>>>> {
        let key = (t.shape.pcm_id, k);
        if let Some((_, b)) = self.decoded.lock().unwrap().iter().find(|(x, _)| *x == key) {
            return Ok(Some(b.clone()));
        }
        let audio = match &t.source {
            Source::Library => self.library(node)?.piece_audio(&t.shape.pcm_id, k)?,
            Source::Store(s) if t.verified.contains(&k) => s.piece_audio(&t.shape.pcm_id, k)?,
            Source::Store(_) => None,
        };
        let Some(audio) = audio else { return Ok(None) };
        let bytes = Arc::new(decode_piece(&t.shape, k, &audio)?);
        let mut d = self.decoded.lock().unwrap();
        d.push_back((key, bytes.clone()));
        while d.len() > DECODED_KEPT {
            d.pop_front();
        }
        Ok(Some(bytes))
    }

    /// `GET /api/play/{pcm_id}/state`.
    pub fn state(&self, node: &Node, net: Option<&dyn NetApi>, pcm: &PcmId) -> Result<Value> {
        let seconds = |s: &TrackShape| s.frames as f64 / f64::from(s.format.rate.max(1));
        let Some(t) = self.find(node, net, pcm)? else {
            let shape = shape_from_records(node, pcm)?;
            return Ok(json!({
                "held": false, "size": shape.as_ref().map(wav_size), "ready": 0,
                "seconds": shape.as_ref().map(seconds), "state": "none", "error": null,
            }));
        };
        let size = wav_size(&t.shape);
        let ready_s = t.ready_s();
        let ready = if ready_s >= 16 { header_len(&t.shape.format) + ready_s - 16 } else { 0 };
        let state = match (&t.source, &t.failed) {
            (Source::Library, _) => "held",
            (_, Some(_)) => "failed",
            _ if t.verified.is_empty() => "waiting",
            _ => "arriving",
        };
        Ok(json!({
            "held": matches!(t.source, Source::Library), "size": size, "ready": ready, "seconds": seconds(&t.shape),
            "state": state, "error": t.failed,
        }))
    }

    /// Bytes `[offset, offset + len)` of a track's WAV file (`len` at most [`MAX_LEN`]); for a track that is
    /// arriving, those from `offset` on that have arrived.
    pub fn read(&self, node: &Node, net: Option<&dyn NetApi>, pcm: &PcmId, offset: u64, len: u64) -> Result<Chunk> {
        let Some(t) = self.find(node, net, pcm)? else { return Ok(Chunk::Unknown) };
        let size = wav_size(&t.shape);
        if offset >= size {
            return Ok(Chunk::Past(size));
        }
        let end = offset + len.clamp(1, MAX_LEN).min(size - offset);
        let header = wav_header(&t.shape.format, t.shape.frames);
        let hl = header.len() as u64;
        let mut out = Vec::with_capacity((end - offset) as usize);
        if offset < hl {
            out.extend_from_slice(&header[offset as usize..end.min(hl) as usize]);
        }
        if end > hl {
            // Bytes [s0, s1) of S.
            let (s0, s1) = (16 + offset.max(hl) - hl, 16 + end - hl);
            let mut at = s0;
            while at < s1 {
                let k = (at / PIECE) as u32;
                let Some(b) = self.piece(node, &t, k)? else { break };
                let b0 = u64::from(k) * PIECE;
                let from = (at - b0) as usize;
                let to = ((s1 - b0) as usize).min(b.len());
                if from >= to {
                    break;
                }
                out.extend_from_slice(&b[from..to]);
                at = b0 + to as u64;
            }
        }
        Ok(match (out.is_empty(), t.failed) {
            (false, _) => Chunk::Bytes(out, size),
            (true, Some(e)) => Chunk::Failed(e),
            (true, None) => Chunk::NotYet,
        })
    }
}

/// What [`Player::read`] read.
pub enum Chunk {
    /// The bytes, and the file's size.
    Bytes(Vec<u8>, u64),
    /// Nothing has arrived from the offset on yet.
    NotYet,
    /// The offset is past the end of a file of this size.
    Past(u64),
    /// The track is neither held nor fetched.
    Unknown,
    /// Its preview, or every download fetching it, failed, and nothing has arrived from the offset on.
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let cd = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let h = wav_header(&cd, 1000);
        assert_eq!(h.len() as u64, header_len(&cd));
        assert_eq!(h.len(), 44);
        assert_eq!(&h[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 36 + 4000);
        assert_eq!(u16::from_le_bytes(h[20..22].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 4000);
        let hi = PcmFormat { rate: 96000, bits: 24, channels: 2 };
        let h = wav_header(&hi, 10);
        assert_eq!(h.len(), 68);
        assert_eq!(u16::from_le_bytes(h[20..22].try_into().unwrap()), 0xFFFE);
        assert_eq!(u16::from_le_bytes(h[32..34].try_into().unwrap()), 6);
        assert_eq!(&h[60..64], b"data");
        assert_eq!(u32::from_le_bytes(h[64..68].try_into().unwrap()), 60);
        let shape = TrackShape { pcm_id: PcmId([0; 32]), format: hi, frames: 10 };
        assert_eq!(wav_size(&shape), 128);
    }
}
