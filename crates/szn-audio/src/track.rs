//! Library tracks: where a track's audio is (a whole file, or a slice of an image file), and decoding it to `S`.

use std::collections::HashMap;
use std::sync::Mutex;

use szn_model::{Error, FileRef, PcmFormat, PcmId, Result, TrackShape};

use crate::analyzer::{Analyzer, detect};
use crate::decode::Sink;
use crate::{enc, pcm, unsupported};

/// Where the library holds a track: frames `[start, start + frames)` of an audio file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrackLocation {
    /// The file (a ZIP member or a plain file).
    pub file: FileRef,
    /// The track's first frame in the file (0 for a track file).
    pub start: u64,
    /// The track's frames.
    pub frames: u64,
    /// The format of `S`.
    pub format: PcmFormat,
}

impl TrackLocation {
    /// The track's shape, for piece bounds.
    pub fn shape(&self, pcm_id: PcmId) -> TrackShape {
        TrackShape { pcm_id, format: self.format, frames: self.frames }
    }
}

/// Finds library tracks by `pcm_id` (the daemon's library index implements it).
pub trait TrackLocator: Send + Sync {
    /// Where the library holds the track, best first (seekable FLAC files first); empty if nowhere.
    fn locate(&self, pcm_id: &PcmId) -> Result<Vec<TrackLocation>>;

    /// Whether the library holds the track at all, whether its file is on disk or not: a copy of it made earlier (the
    /// materialised track cache, the outboard cache) may be used only then. By default, whether `locate` finds it.
    fn vouches(&self, pcm_id: &PcmId) -> Result<bool> {
        Ok(!self.locate(pcm_id)?.is_empty())
    }
}

/// Track locations in a map (tests, tools).
#[derive(Default)]
pub struct MemLocator {
    map: Mutex<HashMap<PcmId, Vec<TrackLocation>>>,
}

impl MemLocator {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a location of a track.
    pub fn insert(&self, pcm_id: PcmId, loc: TrackLocation) {
        self.map.lock().unwrap().entry(pcm_id).or_default().push(loc);
    }
}

impl TrackLocator for MemLocator {
    fn locate(&self, pcm_id: &PcmId) -> Result<Vec<TrackLocation>> {
        Ok(self.map.lock().unwrap().get(pcm_id).cloned().unwrap_or_default())
    }
}

/// Passes on frames `[start, end)` of what a decoder gives.
struct SliceSink<'a> {
    inner: &'a mut dyn Sink,
    want: PcmFormat,
    start: u64,
    end: u64,
    pos: u64,
    channels: usize,
}

impl Sink for SliceSink<'_> {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        if format != self.want {
            return Err(Error::Verify(format!("the file is {format:?}, the track {:?}", self.want)));
        }
        self.channels = usize::from(format.channels);
        self.inner.format(format)
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        let n = (samples.len() / self.channels) as u64;
        let (p0, p1) = (self.pos, self.pos + n);
        self.pos = p1;
        let (a, b) = (self.start.max(p0), self.end.min(p1));
        if a < b {
            let ch = self.channels;
            self.inner.samples(&samples[(a - p0) as usize * ch..(b - p0) as usize * ch])?;
        }
        Ok(())
    }
}

/// Decodes a library track to `sink` (its format, then its samples). The file must decode to at least the track's
/// frames in the track's format, or the result is [`Error::Verify`]: the file changed since it was indexed. The
/// `pcm_id` is the caller's to check.
pub fn decode_track(analyzer: &Analyzer, loc: &TrackLocation, sink: &mut dyn Sink) -> Result<()> {
    let kind = detect(&loc.file)?.ok_or_else(|| unsupported("not an audio file"))?;
    let end = loc.start + loc.frames;
    let mut s = SliceSink { inner: sink, want: loc.format, start: loc.start, end, pos: 0, channels: 1 };
    analyzer.decode_file(&loc.file, kind, &mut s)?;
    if s.pos < end {
        return Err(Error::Verify(format!("the file has {} frames, the track ends at {end}", s.pos)));
    }
    Ok(())
}

/// Hashes `S` as samples arrive (`pcm_id`), and passes the samples on.
pub struct HashingSink<'a> {
    /// Where samples go.
    pub inner: &'a mut dyn Sink,
    hasher: blake3::Hasher,
    bits: u16,
    packed: Vec<u8>,
    /// Frames seen.
    pub frames: u64,
    channels: u64,
}

impl<'a> HashingSink<'a> {
    /// Hashes and passes on to `inner`.
    pub fn new(inner: &'a mut dyn Sink) -> Self {
        Self { inner, hasher: blake3::Hasher::new(), bits: 16, packed: Vec::new(), frames: 0, channels: 1 }
    }

    /// `BLAKE3(S)`.
    pub fn pcm_id(&self) -> PcmId {
        PcmId(*self.hasher.finalize().as_bytes())
    }
}

impl Sink for HashingSink<'_> {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        self.hasher.update(&pcm::header(&format));
        self.bits = format.bits;
        self.channels = u64::from(format.channels);
        self.inner.format(format)
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        self.packed.clear();
        pcm::pack(samples, self.bits, &mut self.packed);
        self.hasher.update(&self.packed);
        self.frames += samples.len() as u64 / self.channels;
        self.inner.samples(samples)
    }
}

/// A sink that keeps nothing.
pub struct NullSink;

impl Sink for NullSink {
    fn format(&mut self, _: PcmFormat) -> Result<()> {
        Ok(())
    }

    fn samples(&mut self, _: &[i32]) -> Result<()> {
        Ok(())
    }
}

/// Collects samples in memory.
#[derive(Default)]
pub struct VecSink {
    /// The format given.
    pub format: Option<PcmFormat>,
    /// Interleaved samples.
    pub samples: Vec<i32>,
}

impl Sink for VecSink {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        if self.format.replace(format).is_some() {
            return Err(enc("format given twice"));
        }
        Ok(())
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        self.samples.extend_from_slice(samples);
        Ok(())
    }
}
