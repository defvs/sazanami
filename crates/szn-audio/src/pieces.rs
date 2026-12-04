//! Pieces of tracks as FLAC streams (SPEC §9 `PieceAudio`): [`FlacPieceDecoder`] turns a received stream into the
//! bytes of `S` it covers, and [`LibraryPieces`] serves the library's tracks, passing original FLAC frames through
//! where it can and encoding otherwise.

use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use szn_model::{
    ContentId, Error, PcmFormat, PcmId, PieceAudio, PieceDecoder, PieceSource, Result, TrackHolding, TrackShape,
};

use crate::analyzer::{Analyzer, detect};
use crate::decode::flac::decode_frames;
use crate::decode::{Kind, riff};
use crate::encode::encode_stream;
use crate::flacindex::IndexCache;
use crate::flacmeta::{self, Keep};
use crate::obcache::OutboardCache;
use crate::pcm::{self, PieceBounds, piece_bounds};
use crate::source;
use crate::track::{TrackLocation, TrackLocator, VecSink};
use crate::trackcache::TrackCache;
use crate::{enc, invalid};

/// How far a piece stream may start before `f0` and end after `f1`, in frames (SPEC §9).
pub const SLACK: u64 = 65535;

/// The largest FLAC stream of a `PieceAudio` (SPEC §9: responses of at most 4 MiB).
pub const MAX_PIECE_FLAC: usize = 4 << 20;

/// The receiver's side of `PieceAudio` (SPEC §9 steps 1–4), with symphonia's FLAC decoder. A decoder panic is caught
/// and reported as bad data.
#[derive(Clone, Copy, Debug, Default)]
pub struct FlacPieceDecoder;

impl PieceDecoder for FlacPieceDecoder {
    fn decode_piece(&self, track: &TrackShape, k: u32, piece: &PieceAudio) -> Result<Vec<u8>> {
        match std::panic::catch_unwind(AssertUnwindSafe(|| decode_piece(track, k, piece))) {
            Ok(Ok(bytes)) => Ok(bytes),
            Ok(Err(e @ (Error::Encoding(_) | Error::Invalid(_)))) => Err(e),
            Ok(Err(e)) => Err(enc(format!("piece stream: {e}"))),
            Err(_) => Err(enc("the FLAC decoder panicked on the piece stream")),
        }
    }
}

/// Bytes `[b0, b1)` of `S` from a piece stream: see [`PieceDecoder::decode_piece`].
pub fn decode_piece(track: &TrackShape, k: u32, piece: &PieceAudio) -> Result<Vec<u8>> {
    let format = track.format;
    let fs = format.frame_size();
    let b = piece_bounds(track.s_len(), fs, k)
        .ok_or_else(|| invalid(format!("no piece {k} in a track of {} frames", track.frames)))?;
    let ff = piece.first_frame;
    if ff > b.f0 || b.f0 - ff > SLACK {
        return Err(invalid(format!("first_frame {ff} outside [f0 − 65535, f0] for f0 = {}", b.f0)));
    }
    if piece.flac.len() > MAX_PIECE_FLAC {
        return Err(invalid(format!("piece stream of {} bytes", piece.flac.len())));
    }
    let mut r = &piece.flac[..];
    let meta = flacmeta::read_meta(&mut r, Keep::StreamInfo)?;
    let mut si = meta.streaminfo;
    if (si.rate, si.bits, si.channels) != (format.rate, u32::from(format.bits), u32::from(format.channels)) {
        return Err(invalid(format!(
            "piece STREAMINFO says {} Hz, {} bits, {} channels; the track is {} Hz, {} bits, {} channels",
            si.rate, si.bits, si.channels, format.rate, format.bits, format.channels
        )));
    }
    // Total samples and MD5 may be 0 (SPEC §9) and are not used: the sample count would make the demuxer expect
    // that many samples from 0.
    si.total_samples = 0;
    si.md5 = [0; 16];
    let ch = usize::from(format.channels);
    let span_bytes = ((b.f1 - b.f0) * fs) as usize;
    let mut span = vec![0u8; span_bytes];
    let limit = b.f1 + SLACK;
    let mut at = ff;
    let mut next_ts: Option<u64> = None;
    let mut packed = Vec::new();
    let frame_bytes = r.len();
    let mut framed = 0usize;
    decode_frames(&si, r, |ts, bytes, samples| {
        framed += bytes;
        if next_ts.is_some_and(|t| t != ts) {
            return Err(enc(format!("piece frames do not follow each other (sample {ts} after {next_ts:?})")));
        }
        let n = (samples.len() / ch) as u64;
        next_ts = Some(ts + n);
        let (p0, p1) = (at, at + n);
        if p1 > limit {
            return Err(invalid(format!("piece stream goes past frame {limit} (f1 + 65535)")));
        }
        let (lo, hi) = (p0.max(b.f0), p1.min(b.f1));
        if lo < hi {
            packed.clear();
            pcm::pack(&samples[(lo - p0) as usize * ch..(hi - p0) as usize * ch], format.bits, &mut packed);
            let o = ((lo - b.f0) * fs) as usize;
            span[o..o + packed.len()].copy_from_slice(&packed);
        }
        at = p1;
        Ok(true)
    })?;
    // symphonia drops what it cannot frame (a frame whose CRC fails, bytes after the last frame): a dropped first
    // frame would otherwise shift every sample.
    if framed != frame_bytes {
        return Err(enc(format!("the piece stream has {frame_bytes} bytes of frames, of which {framed} decode")));
    }
    if at < b.f1 {
        return Err(invalid(format!("piece stream ends at frame {at}, before f1 = {}", b.f1)));
    }
    Ok(cut(&format, &b, fs, &span))
}

/// Bytes `[b0, b1)` of `S`, from the sample bytes of frames `[f0, f1)` (the header from the format).
fn cut(format: &PcmFormat, b: &PieceBounds, fs: u64, span: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((b.b1 - b.b0) as usize);
    if b.b0 < pcm::HEADER_LEN {
        out.extend_from_slice(&pcm::header(format)[b.b0 as usize..pcm::HEADER_LEN.min(b.b1) as usize]);
    }
    let span_b0 = pcm::HEADER_LEN + b.f0 * fs;
    let from = (b.b0.max(pcm::HEADER_LEN) - span_b0) as usize;
    let to = (b.b1.max(pcm::HEADER_LEN) - span_b0) as usize;
    out.extend_from_slice(&span[from..to]);
    out
}

/// How [`LibraryPieces`] makes pieces of seekable FLAC files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlacMode {
    /// Original frames passed through where they cover the piece within the track (the default).
    PassThrough,
    /// Always decoded and encoded (tests, and peers that want it).
    Encode,
}

/// Serves pieces of the library's tracks (the `PieceSource` of SPEC §9 for library files):
/// - seekable FLAC (a plain file or a stored ZIP member): original frames passed through, or decoded from the frame
///   before the piece and encoded when a frame straddles the start of the track in an image file;
/// - seekable WAV and AIFF: the piece's frames read and encoded;
/// - anything else (deflated members, ALAC, the ffmpeg formats): decoded once into the materialised track cache, whose
///   frames are then passed through.
///
/// With an outboard cache, each piece served is decoded again and checked against the track's outboard when that is
/// cached, so that a library file changed since it was indexed is noticed before a peer is sent bad data.
///
/// A track is served (from the track cache too) only while the locator vouches for it
/// ([`TrackLocator::vouches`]): serving goes through a locator of the shared folders, so a materialised copy made
/// for playback, for a rebuild, or before its folder was un-shared or removed is not served.
pub struct LibraryPieces {
    analyzer: Analyzer,
    locator: Arc<dyn TrackLocator>,
    cache: Arc<TrackCache>,
    outboards: Option<Arc<OutboardCache>>,
    indexes: IndexCache,
    /// Tracks found seekable in place (no whole decode needed), for [`PieceSource::needs_decode`].
    seekable: Mutex<HashMap<PcmId, bool>>,
    /// How seekable FLAC files are served.
    pub flac_mode: FlacMode,
}

/// Tracks whose seekability [`LibraryPieces`] remembers.
const SEEKABLE_KEPT: usize = 4096;

impl LibraryPieces {
    /// Pieces of the tracks `locator` finds, with `cache` for those that must be decoded first.
    pub fn new(analyzer: Analyzer, locator: Arc<dyn TrackLocator>, cache: Arc<TrackCache>) -> Self {
        Self {
            analyzer,
            locator,
            cache,
            outboards: None,
            indexes: IndexCache::new(64),
            seekable: Mutex::new(HashMap::new()),
            flac_mode: FlacMode::PassThrough,
        }
    }

    /// Checks every piece served against the track's outboard when `outboards` has it.
    pub fn with_outboards(mut self, outboards: Arc<OutboardCache>) -> Self {
        self.outboards = Some(outboards);
        self
    }

    /// Serves piece `k` from one location, without the track cache; `None` if the file is not seekable or its
    /// frames cannot be cut out.
    pub fn piece_from(&self, loc: &TrackLocation, k: u32, mode: FlacMode) -> Result<Option<PieceAudio>> {
        let fs = loc.format.frame_size();
        let Some(b) = piece_bounds(pcm::HEADER_LEN + loc.frames * fs, fs, k) else { return Ok(None) };
        let Some(kind) = detect(&loc.file)? else { return Ok(None) };
        let Some((mut r, len)) = source::open_seekable(&loc.file)? else { return Ok(None) };
        let (a, z) = (loc.start + b.f0, loc.start + b.f1);
        if a == z {
            // A track without frames: piece 0 is the header alone.
            return Ok(Some(PieceAudio { first_frame: b.f0, flac: encode_stream(loc.format, &[])? }));
        }
        let samples = match kind {
            Kind::Flac => {
                let Some(idx) = self.indexes.get(&loc.file, &mut *r, len)? else { return Ok(None) };
                let si = idx.streaminfo;
                if (si.rate, si.bits, si.channels)
                    != (loc.format.rate, u32::from(loc.format.bits), u32::from(loc.format.channels))
                {
                    return Err(Error::Verify("the FLAC file's format is not the track's".into()));
                }
                let (i, j) = idx.covering(a, z).ok_or_else(|| {
                    Error::Verify(format!("the FLAC file has {} frames, fewer than the track", idx.total()))
                })?;
                let first = idx.marks[i].0;
                let frames = idx.read_frames(&mut *r, i, j)?;
                let mut si = si;
                si.total_samples = 0;
                si.md5 = [0; 16];
                if mode == FlacMode::PassThrough && first >= loc.start {
                    let mut flac = flacmeta::write_header(&si.to_bytes(), &[])?;
                    flac.extend_from_slice(&frames);
                    if flac.len() <= MAX_PIECE_FLAC {
                        return Ok(Some(PieceAudio { first_frame: first - loc.start, flac }));
                    }
                }
                let ch = usize::from(loc.format.channels);
                let mut out = Vec::with_capacity(((z - a) as usize) * ch);
                let mut next = first;
                decode_frames(&si, &frames[..], |ts, _, s| {
                    if ts != next {
                        return Err(Error::Verify(format!("FLAC frame at sample {ts}, expected {next}")));
                    }
                    let n = (s.len() / ch) as u64;
                    let (lo, hi) = (a.max(ts), z.min(ts + n));
                    if lo < hi {
                        out.extend_from_slice(&s[(lo - ts) as usize * ch..(hi - ts) as usize * ch]);
                    }
                    next = ts + n;
                    Ok(true)
                })?;
                out
            }
            Kind::Wav | Kind::Aiff => {
                r.seek(SeekFrom::Start(0))?;
                let h = if kind == Kind::Wav { riff::wav_header(&mut r)? } else { riff::aiff_header(&mut r)? };
                if h.format.as_ref().ok() != Some(&loc.format) {
                    return Err(Error::Verify("the file's format is not the track's".into()));
                }
                if h.frames < loc.start + loc.frames {
                    return Err(Error::Verify(format!("the file has {} frames, fewer than the track", h.frames)));
                }
                let data_start = r.stream_position()?;
                let frame_bytes = h.channels as u64 * h.container_bytes as u64;
                r.seek(SeekFrom::Start(data_start + a * frame_bytes))?;
                let mut sink = VecSink::default();
                riff::decode_pcm(&mut r, &riff::PcmHeader { frames: z - a, ..h }, &mut sink)?;
                sink.samples
            }
            _ => return Ok(None),
        };
        let expected = (z - a) as usize * usize::from(loc.format.channels);
        if samples.len() != expected {
            return Err(Error::Verify("the file has fewer frames than the track".into()));
        }
        Ok(Some(PieceAudio { first_frame: b.f0, flac: encode_stream(loc.format, &samples)? }))
    }

    /// Piece `k` from the materialised copy, if there is one.
    fn cached_piece(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>> {
        let Some(path) = self.cache.get(pcm_id) else { return Ok(None) };
        let file = szn_model::FileRef::Path(path);
        let head = match source::head(&file, 42) {
            Ok(h) => h,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let meta = flacmeta::read_meta(&mut &head[..], Keep::StreamInfo)?;
        let si = meta.streaminfo;
        let format = pcm::check_format(si.rate, si.bits, si.channels).map_err(enc)?;
        let loc = TrackLocation { file, start: 0, frames: si.total_samples, format };
        match self.piece_from(&loc, k, FlacMode::PassThrough) {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            r => r,
        }
    }

    fn find(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>> {
        // A materialised copy outlives the library entry it was made from (or was made for playback or a rebuild
        // from a folder that is not shared): it is used only while the locator still vouches for the track.
        if !self.locator.vouches(pcm_id)? {
            return Ok(None);
        }
        if let Some(p) = self.cached_piece(pcm_id, k)? {
            return Ok(Some(p));
        }
        let locs = self.locator.locate(pcm_id)?;
        let Some(first) = locs.first() else { return Ok(None) };
        let fs = first.format.frame_size();
        if piece_bounds(pcm::HEADER_LEN + first.frames * fs, fs, k).is_none() {
            return Ok(None);
        }
        let mut last_err = None;
        for loc in &locs {
            match self.piece_from(loc, k, self.flac_mode) {
                Ok(Some(p)) => return Ok(Some(p)),
                Ok(None) => {}
                Err(e) => last_err = Some(e),
            }
        }
        for loc in &locs {
            match self.cache.materialise(&self.analyzer, pcm_id, loc) {
                Ok(_) => {
                    if let Some(p) = self.cached_piece(pcm_id, k)? {
                        return Ok(Some(p));
                    }
                }
                Err(e) => last_err = Some(e),
            }
        }
        last_err.map_or(Ok(None), Err)
    }
}

impl LibraryPieces {
    /// Whether one of the track's files can be read in place, piece by piece: a FLAC, WAV or AIFF file or stored ZIP
    /// member (remembered per track).
    fn seekable_in_place(&self, pcm_id: &PcmId, locs: &[TrackLocation]) -> bool {
        if let Some(&s) = self.seekable.lock().unwrap().get(pcm_id) {
            return s;
        }
        let s = locs.iter().any(|loc| {
            matches!(detect(&loc.file), Ok(Some(Kind::Flac | Kind::Wav | Kind::Aiff)))
                && matches!(source::open_seekable(&loc.file), Ok(Some(_)))
        });
        let mut m = self.seekable.lock().unwrap();
        if m.len() >= SEEKABLE_KEPT {
            m.clear();
        }
        m.insert(*pcm_id, s);
        s
    }
}

impl PieceSource for LibraryPieces {
    /// A track served but neither seekable in place nor materialised yet takes a whole decode.
    fn needs_decode(&self, pcm_id: &PcmId) -> Result<bool> {
        if !self.locator.vouches(pcm_id)? || self.cache.contains(pcm_id) {
            return Ok(false);
        }
        let locs = self.locator.locate(pcm_id)?;
        Ok(!locs.is_empty() && !self.seekable_in_place(pcm_id, &locs))
    }

    fn holding(&self, pcm_id: &PcmId) -> Result<Option<TrackHolding>> {
        if self.locator.vouches(pcm_id)? && (self.cache.contains(pcm_id) || !self.locator.locate(pcm_id)?.is_empty()) {
            Ok(Some(TrackHolding::Complete))
        } else {
            Ok(None)
        }
    }

    fn piece_audio(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>> {
        let Some(piece) = self.find(pcm_id, k)? else { return Ok(None) };
        if let Some(obs) = &self.outboards
            && let Some((size, ob)) = obs.cached(&ContentId(pcm_id.0))?
        {
            let format = flacmeta::read_meta(&mut &piece.flac[..], Keep::StreamInfo)?.streaminfo;
            let format = pcm::check_format(format.rate, format.bits, format.channels).map_err(enc)?;
            let fs = format.frame_size();
            let shape = TrackShape { pcm_id: *pcm_id, format, frames: (size - pcm::HEADER_LEN) / fs };
            let checked = decode_piece(&shape, k, &piece)
                .and_then(|bytes| crate::outboard::check_piece(&pcm_id.0, size, &ob, k, &bytes));
            if let Err(e) = checked {
                return Err(Error::Verify(format!("piece {k} made from the library does not verify: {e}")));
            }
        }
        Ok(Some(piece))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::Path;

    use szn_model::{BlobStore, FileRef, OutboardStore};

    use crate::AudioConfig;
    use crate::encode::BLOCK;
    use crate::flacmeta::StreamInfo;
    use crate::outboard::{check_piece, outboard};
    use crate::track::MemLocator;

    const PIECE: usize = pcm::PIECE_LEN as usize;

    /// A tone with a little noise, different per channel and seed.
    fn audio(frames: usize, format: PcmFormat, seed: u64) -> Vec<i32> {
        let ch = usize::from(format.channels);
        let amp = f64::from((1u32 << (format.bits - 1)) - 1);
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut out = Vec::with_capacity(frames * ch);
        for i in 0..frames {
            let t = i as f64 / f64::from(format.rate);
            for c in 0..ch {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let noise = ((x >> 40) as f64 / f64::from(1u32 << 24) - 0.5) * 0.05;
                let tone = 0.6 * (t * (220.0 + 110.0 * c as f64 + seed as f64) * std::f64::consts::TAU).sin();
                out.push(((tone + noise) * amp) as i32);
            }
        }
        out
    }

    fn s_of(format: PcmFormat, samples: &[i32]) -> Vec<u8> {
        let mut s = pcm::header(&format).to_vec();
        pcm::pack(samples, format.bits, &mut s);
        s
    }

    fn wav_of(format: PcmFormat, samples: &[i32]) -> Vec<u8> {
        let fs = format.frame_size() as u32;
        let mut body = Vec::new();
        pcm::pack(samples, format.bits, &mut body);
        let mut w = b"RIFF".to_vec();
        w.extend_from_slice(&(36 + body.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&format.channels.to_le_bytes());
        w.extend_from_slice(&format.rate.to_le_bytes());
        w.extend_from_slice(&(format.rate * fs).to_le_bytes());
        w.extend_from_slice(&(fs as u16).to_le_bytes());
        w.extend_from_slice(&format.bits.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(body.len() as u32).to_le_bytes());
        w.extend_from_slice(&body);
        w
    }

    fn file(dir: &Path, name: &str, data: &[u8]) -> FileRef {
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        FileRef::Path(p)
    }

    fn member(dir: &Path, name: &str, data: &[u8], deflate: bool) -> FileRef {
        let p = dir.join(format!("{name}.zip"));
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        let method = if deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        z.start_file(name, zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
        z.write_all(data).unwrap();
        z.finish().unwrap();
        FileRef::ZipMember { zip: p, raw_name: name.as_bytes().to_vec() }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
    }

    struct Track {
        format: PcmFormat,
        samples: Vec<i32>,
        s: Vec<u8>,
        shape: TrackShape,
        ob: Vec<u8>,
    }

    impl Track {
        fn new(format: PcmFormat, frames: usize, seed: u64) -> Self {
            let samples = audio(frames, format, seed);
            let s = s_of(format, &samples);
            let (root, ob) = outboard(&s);
            assert_eq!(PcmId(root), pcm::pcm_id(&s));
            let shape = TrackShape { pcm_id: PcmId(root), format, frames: frames as u64 };
            Self { format, samples, s, shape, ob }
        }

        fn loc(&self, file: FileRef, start: u64) -> TrackLocation {
            TrackLocation { file, start, frames: self.shape.frames, format: self.format }
        }

        fn bounds(&self, k: u32) -> PieceBounds {
            piece_bounds(self.s.len() as u64, self.format.frame_size(), k).unwrap()
        }

        /// Asks `src` for every piece; each must decode to its bytes of `S` and pass the outboard.
        fn serve_all(&self, src: &dyn PieceSource) -> Vec<PieceAudio> {
            assert_eq!(src.holding(&self.shape.pcm_id).unwrap(), Some(TrackHolding::Complete));
            let n = pcm::piece_count(self.s.len() as u64);
            let pieces = (0..n)
                .map(|k| {
                    let p = src.piece_audio(&self.shape.pcm_id, k).unwrap().unwrap();
                    let got = FlacPieceDecoder.decode_piece(&self.shape, k, &p).unwrap();
                    let b0 = k as usize * PIECE;
                    let b1 = (b0 + PIECE).min(self.s.len());
                    assert!(got == self.s[b0..b1], "piece {k}");
                    check_piece(&self.shape.pcm_id.0, self.s.len() as u64, &self.ob, k, &got).unwrap();
                    p
                })
                .collect();
            assert!(src.piece_audio(&self.shape.pcm_id, n).unwrap().is_none());
            pieces
        }
    }

    fn library(
        dir: &Path,
        locs: &[(PcmId, TrackLocation)],
        mode: FlacMode,
    ) -> (LibraryPieces, Arc<TrackCache>, Arc<OutboardCache>) {
        let analyzer = Analyzer::new(AudioConfig::default());
        let locator = Arc::new(MemLocator::new());
        for (id, loc) in locs {
            locator.insert(*id, loc.clone());
        }
        let cache = Arc::new(TrackCache::open(&dir.join("tracks"), 1 << 30).unwrap());
        let obs = OutboardCache::open(&dir.join("outboards"), 1 << 30, analyzer.clone())
            .unwrap()
            .with_tracks(locator.clone(), Some(cache.clone()));
        let obs = Arc::new(obs);
        let mut lp = LibraryPieces::new(analyzer, locator, cache.clone()).with_outboards(obs.clone());
        lp.flac_mode = mode;
        (lp, cache, obs)
    }

    #[test]
    fn every_location_serves_every_piece() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let format = PcmFormat { rate: 44100, bits: 24, channels: 2 };
        let t = Track::new(format, 600_001, 1);
        let flac = encode_stream(format, &t.samples).unwrap();
        let image: Vec<i32> = [audio(5000, format, 2), t.samples.clone(), audio(7000, format, 3)].concat();
        let image_flac = encode_stream(format, &image).unwrap();
        let cases = [
            ("flac", t.loc(file(d, "t.flac", &flac), 0), Some(&flac)),
            ("wav", t.loc(file(d, "t.wav", &wav_of(format, &t.samples)), 0), None),
            ("image flac", t.loc(file(d, "i.flac", &image_flac), 5000), Some(&image_flac)),
            ("image wav", t.loc(file(d, "i.wav", &wav_of(format, &image)), 5000), None),
            ("stored member", t.loc(member(d, "s.flac", &flac, false), 0), Some(&flac)),
            ("deflated member", t.loc(member(d, "d.flac", &flac, true), 0), None),
        ];
        for (name, loc, original) in &cases {
            for mode in [FlacMode::PassThrough, FlacMode::Encode] {
                let (lp, cache, obs) =
                    library(&d.join(format!("{name} {mode:?}")), &[(t.shape.pcm_id, loc.clone())], mode);
                let (size, ob) = obs.get(&ContentId(t.shape.pcm_id.0)).unwrap().unwrap();
                assert!(size == t.s.len() as u64 && ob == t.ob, "{name}: outboard");
                let pieces = t.serve_all(&lp);
                let materialised = *name == "deflated member";
                assert_eq!(cache.contains(&t.shape.pcm_id), materialised, "{name}");
                for (k, p) in pieces.iter().enumerate() {
                    let b = t.bounds(k as u32);
                    let straddles = loc.start > 0 && k == 0;
                    if materialised {
                        assert!(p.first_frame % BLOCK as u64 == 0, "{name}: piece {k} from the cache");
                    } else if let (Some(orig), FlacMode::PassThrough, false) = (original, mode, straddles) {
                        assert!((loc.start + p.first_frame) % BLOCK as u64 == 0 && p.first_frame <= b.f0);
                        assert!(contains(orig, &p.flac[42..]), "{name}: piece {k} passed through");
                    } else {
                        assert_eq!(p.first_frame, b.f0, "{name} {mode:?}: piece {k} encoded");
                    }
                }
            }
        }
    }

    #[test]
    fn short_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        // No frames; one frame; one frame in piece 1; a 16-bit mono track of exactly one piece.
        let stereo = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let mono = PcmFormat { rate: 48000, bits: 16, channels: 1 };
        for (i, (format, frames)) in
            [(stereo, 0), (stereo, 1), (stereo, (PIECE + 4 - 16) / 4), (mono, (PIECE - 16) / 2)].into_iter().enumerate()
        {
            let t = Track::new(format, frames, 10 + i as u64);
            let flac = file(d, &format!("{i}.flac"), &encode_stream(format, &t.samples).unwrap());
            let wav = file(d, &format!("{i}.wav"), &wav_of(format, &t.samples));
            for (j, loc) in [t.loc(flac, 0), t.loc(wav, 0)].into_iter().enumerate() {
                for mode in [FlacMode::PassThrough, FlacMode::Encode] {
                    let (lp, _, _) =
                        library(&d.join(format!("{i} {j} {mode:?}")), &[(t.shape.pcm_id, loc.clone())], mode);
                    let n = t.serve_all(&lp).len();
                    assert_eq!(n, pcm::piece_count(t.s.len() as u64) as usize);
                }
            }
        }
    }

    #[test]
    fn bad_pieces_are_refused() {
        let format = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let t = Track::new(format, 600_000, 4);
        let (k, b) = (1, t.bounds(1));
        let n = t.shape.frames;
        // Track frames [a, z), silence past the end.
        let frames = |a: u64, z: u64| -> Vec<i32> {
            (a..z)
                .flat_map(|f| if f < n { t.samples[f as usize * 2..f as usize * 2 + 2].to_vec() } else { vec![0, 0] })
                .collect()
        };
        let piece = |a: u64, z: u64| PieceAudio { first_frame: a, flac: encode_stream(format, &frames(a, z)).unwrap() };
        let dec = |p: &PieceAudio| FlacPieceDecoder.decode_piece(&t.shape, k, p);
        let invalid = |r: Result<Vec<u8>>| matches!(r, Err(Error::Invalid(_)));
        let want = &t.s[b.b0 as usize..b.b1 as usize];
        for (a, z) in [(b.f0, b.f1), (b.f0 - SLACK, b.f1), (b.f0, b.f1 + SLACK), (b.f0 - SLACK, b.f1 + SLACK)] {
            assert!(dec(&piece(a, z)).unwrap() == want, "[{a}, {z})");
        }
        // first_frame outside [f0 − 65535, f0].
        assert!(invalid(dec(&piece(b.f0 - SLACK - 1, b.f1))));
        let mut late = piece(b.f0, b.f1);
        late.first_frame += 1;
        assert!(invalid(dec(&late)));
        // Too many frames, too few.
        assert!(invalid(dec(&piece(b.f0, b.f1 + SLACK + 1))));
        assert!(invalid(dec(&piece(b.f0 + 1, b.f1))));
        assert!(invalid(dec(&piece(b.f0, b.f1 - 1))));
        // A STREAMINFO that is not the track's.
        let good = piece(b.f0, b.f1);
        for (rate, bits, channels) in [(48000, 16, 2), (44100, 24, 2), (44100, 16, 1)] {
            let mut p = good.clone();
            let mut si = StreamInfo::parse(&p.flac[8..42]).unwrap();
            (si.rate, si.bits, si.channels) = (rate, bits, channels);
            p.flac[8..42].copy_from_slice(&si.to_bytes());
            assert!(invalid(dec(&p)), "{rate} {bits} {channels}");
        }
        // A flipped bit anywhere in the frames (first frame, middle, last frame's CRC), or bytes after them.
        for at in [42 + 6, 42 + 40, good.flac.len() / 2, good.flac.len() - 1] {
            let mut p = good.clone();
            p.flac[at] ^= 0x10;
            assert!(dec(&p).is_err(), "bit flipped at {at}");
        }
        let mut p = good.clone();
        p.flac.extend_from_slice(b"TAG");
        assert!(dec(&p).is_err());
        // A damaged first frame in a stream that goes on past f1: symphonia drops the frame, and without the byte
        // count the other samples would land one frame early.
        let long = piece(b.f0, b.f1 + BLOCK as u64);
        let mut p = long.clone();
        p.flac[42 + 40] ^= 0x10;
        assert!(matches!(dec(&p), Err(Error::Encoding(_))));
        // The same stream without its first frame, still claiming to start at f0: it decodes, and only the outboard
        // sees the shift.
        let idx = crate::flacindex::FrameIndex::build(&mut std::io::Cursor::new(&long.flac), long.flac.len() as u64)
            .unwrap()
            .unwrap();
        let mut p = long.clone();
        p.flac.drain(42..idx.marks[1].1 as usize);
        let got = dec(&p).unwrap();
        assert!(check_piece(&t.shape.pcm_id.0, t.s.len() as u64, &t.ob, k, &got).is_err());
        // A sample changed in a stream that decodes cleanly: only the outboard sees it.
        let mut s2 = frames(b.f0, b.f1);
        s2[1000] ^= 1;
        let p = PieceAudio { first_frame: b.f0, flac: encode_stream(format, &s2).unwrap() };
        let got = dec(&p).unwrap();
        assert!(got != want);
        assert!(check_piece(&t.shape.pcm_id.0, t.s.len() as u64, &t.ob, k, &got).is_err());
        // Not FLAC, too big, a piece the track does not have.
        assert!(dec(&PieceAudio { first_frame: b.f0, flac: b"fLaC".to_vec() }).is_err());
        let mut big = good.clone();
        big.flac.resize(MAX_PIECE_FLAC + 1, 0);
        assert!(invalid(dec(&big)));
        assert!(invalid(FlacPieceDecoder.decode_piece(&t.shape, 3, &good)));
    }

    #[test]
    fn changed_library_files_are_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let format = PcmFormat { rate: 44100, bits: 16, channels: 2 };
        let t = Track::new(format, 600_000, 5);
        let wav = file(d, "t.wav", &wav_of(format, &t.samples));
        let zipped = member(d, "t.flac", &encode_stream(format, &t.samples).unwrap(), true);
        let (lp, cache, obs) =
            library(&d.join("lib"), &[(t.shape.pcm_id, t.loc(wav.clone(), 0))], FlacMode::PassThrough);
        // Without a cached outboard nothing is checked; with one, every piece is.
        let mut changed = t.samples.clone();
        changed[2 * 300_000] ^= 1;
        let FileRef::Path(wav_path) = &wav else { unreachable!() };
        std::fs::write(wav_path, wav_of(format, &changed)).unwrap();
        assert!(lp.piece_audio(&t.shape.pcm_id, 1).unwrap().is_some());
        obs.put_outboard(&ContentId(t.shape.pcm_id.0), t.s.len() as u64, &t.ob).unwrap();
        assert!(lp.piece_audio(&t.shape.pcm_id, 0).unwrap().is_some());
        assert!(matches!(lp.piece_audio(&t.shape.pcm_id, 1), Err(Error::Verify(_))));
        assert!(matches!(obs.put_outboard(&ContentId([7; 32]), 100_000, &t.ob), Err(Error::Invalid(_))));
        // Materialising a changed file: nothing is kept.
        let FileRef::ZipMember { zip, .. } = &zipped else { unreachable!() };
        let zipped2 = member(d, "t2.flac", &encode_stream(format, &changed).unwrap(), true);
        let FileRef::ZipMember { zip: zip2, .. } = &zipped2 else { unreachable!() };
        std::fs::rename(zip2, zip).unwrap();
        let zipped = FileRef::ZipMember { zip: zip.clone(), raw_name: b"t2.flac".to_vec() };
        let analyzer = Analyzer::new(AudioConfig::default());
        assert!(matches!(
            cache.materialise(&analyzer, &t.shape.pcm_id, &t.loc(zipped.clone(), 0)),
            Err(Error::Verify(_))
        ));
        assert!(!cache.contains(&t.shape.pcm_id) && cache.total() == 0);
        // Outboards of a changed file are not kept either.
        let (_, _, obs2) = library(&d.join("lib2"), &[(t.shape.pcm_id, t.loc(zipped, 0))], FlacMode::PassThrough);
        assert!(matches!(obs2.get(&ContentId(t.shape.pcm_id.0)), Err(Error::Verify(_))));
        assert!(obs2.cached(&ContentId(t.shape.pcm_id.0)).unwrap().is_none());
    }

    #[test]
    fn outboards_of_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = Arc::new(szn_model::mem::MemBlobStore::new());
        let data: Vec<u8> = (0..3 * PIECE + 12345).map(|i| (i * 31 % 251) as u8).collect();
        let hash = blobs.put(&data).unwrap();
        let obs =
            OutboardCache::open(dir.path(), 1 << 20, Analyzer::new(AudioConfig::default())).unwrap().with_blobs(blobs);
        let (root, ob) = outboard(&data);
        assert_eq!(root, hash.0);
        let id = ContentId(hash.0);
        assert_eq!(obs.get(&id).unwrap().unwrap(), (data.len() as u64, ob.clone()));
        let slice = obs.outboard(&id, 64, 128).unwrap().unwrap();
        assert_eq!((slice.size, &slice.data[..]), (data.len() as u64, &ob[64..192]));
        assert!(obs.outboard(&ContentId([1; 32]), 0, 64).unwrap().is_none());
        // Cached across opens.
        drop(obs);
        let obs = OutboardCache::open(dir.path(), 1 << 20, Analyzer::new(AudioConfig::default())).unwrap();
        assert_eq!(obs.cached(&id).unwrap().unwrap(), (data.len() as u64, ob));
    }
}
