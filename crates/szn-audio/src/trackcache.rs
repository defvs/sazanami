//! The materialised track cache (DESIGN, Transfer): tracks whose file cannot be read at an offset without decoding
//! from its start (a deflated ZIP member, ALAC, the ffmpeg formats) are decoded once into a FLAC file of their own,
//! named by `pcm_id`, and later pieces pass its frames through. Size-capped, least recently used out first.

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use szn_model::{Error, PcmFormat, PcmId, Result};

use crate::analyzer::Analyzer;
use crate::decode::Sink;
use crate::dircache::DirCache;
use crate::encode::FlacWriter;
use crate::track::{HashingSink, TrackLocation, decode_track};

/// See the module documentation.
pub struct TrackCache {
    files: DirCache,
}

/// Encodes what it is given into a FLAC file.
struct FlacSink<W: std::io::Write + std::io::Seek> {
    writer: Option<FlacWriter<W>>,
    out: Option<W>,
    format: PcmFormat,
}

impl<W: std::io::Write + std::io::Seek> Sink for FlacSink<W> {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        let out = self.out.take().ok_or_else(|| crate::enc("format given twice"))?;
        if format != self.format {
            return Err(Error::Verify(format!("{format:?}, expected {:?}", self.format)));
        }
        self.writer = Some(FlacWriter::new(out, format, &[])?);
        Ok(())
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        self.writer.as_mut().ok_or_else(|| crate::enc("samples before format"))?.push(samples)
    }
}

impl TrackCache {
    /// Opens the cache in `dir` (on a local disk), holding at most `cap` bytes.
    pub fn open(dir: &Path, cap: u64) -> Result<Self> {
        Ok(Self { files: DirCache::open(dir, "flac", cap)? })
    }

    /// Whether the track is cached.
    pub fn contains(&self, pcm_id: &PcmId) -> bool {
        self.files.contains(&pcm_id.0)
    }

    /// The cached FLAC file of a track, if any (marked as just used).
    pub fn get(&self, pcm_id: &PcmId) -> Option<PathBuf> {
        self.files.get(&pcm_id.0)
    }

    /// Drops a track from the cache.
    pub fn remove(&self, pcm_id: &PcmId) {
        self.files.remove(&pcm_id.0)
    }

    /// Bytes held.
    pub fn total(&self) -> u64 {
        self.files.total()
    }

    /// The tracks held.
    pub fn keys(&self) -> Vec<PcmId> {
        self.files.keys().into_iter().map(PcmId).collect()
    }

    /// The cached FLAC file of a track, decoding it from `loc` first if needed. The FLAC file is kept only if the
    /// audio decoded hashes to `pcm_id` ([`Error::Verify`] otherwise: the library file changed).
    pub fn materialise(&self, analyzer: &Analyzer, pcm_id: &PcmId, loc: &TrackLocation) -> Result<PathBuf> {
        let lock = self.files.making(&pcm_id.0);
        let result = {
            let _held = lock.lock().unwrap();
            match self.get(pcm_id) {
                Some(p) => Ok(p),
                None => self.make(analyzer, pcm_id, loc),
            }
        };
        drop(lock);
        self.files.made(&pcm_id.0);
        result
    }

    fn make(&self, analyzer: &Analyzer, pcm_id: &PcmId, loc: &TrackLocation) -> Result<PathBuf> {
        let tmp = self.files.temp()?;
        let out = BufWriter::with_capacity(1 << 20, tmp.as_file().try_clone()?);
        let mut flac = FlacSink { writer: None, out: Some(out), format: loc.format };
        let (got, frames) = {
            let mut hashing = HashingSink::new(&mut flac);
            decode_track(analyzer, loc, &mut hashing)?;
            (hashing.pcm_id(), hashing.frames)
        };
        if frames != loc.frames || got != *pcm_id {
            return Err(Error::Verify(format!(
                "{} decodes to {frames} frames with another pcm_id than the library's",
                loc_name(loc)
            )));
        }
        let writer = flac.writer.ok_or_else(|| crate::enc("no audio"))?;
        let (mut w, _) = writer.finish()?;
        std::io::Write::flush(&mut w)?;
        drop(w);
        self.files.commit(&pcm_id.0, tmp)
    }
}

fn loc_name(loc: &TrackLocation) -> String {
    match &loc.file {
        szn_model::FileRef::Path(p) => p.display().to_string(),
        szn_model::FileRef::ZipMember { zip, raw_name } => {
            format!("{}:{}", zip.display(), crate::source::show_raw(raw_name))
        }
    }
}
