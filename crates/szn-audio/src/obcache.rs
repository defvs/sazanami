//! [`OutboardCache`]: the `OutboardStore` of `szn-model` on disk. Outboards of library tracks are computed from `S`
//! on first use (decoding the track, or its materialised copy) and of blobs from the blob store; outboards received
//! from peers are stored as given. Each file holds the data's size (u64 LE) and the outboard. Size-capped, least
//! recently used out first; everything in it can be computed again.

#![allow(clippy::disallowed_methods, reason = "caches in the data folder")]

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use szn_model::{BlobHash, BlobStore, ContentId, Error, OutboardSlice, OutboardStore, PcmFormat, PcmId, Result};

use crate::analyzer::Analyzer;
use crate::decode::Sink;
use crate::dircache::DirCache;
use crate::outboard::{outboard_len, outboard_streaming};
use crate::track::{TrackLocation, TrackLocator, decode_track};
use crate::trackcache::TrackCache;
use crate::{invalid, pcm};

/// See the module documentation.
pub struct OutboardCache {
    files: Arc<DirCache>,
    analyzer: Analyzer,
    locator: Option<Arc<dyn TrackLocator>>,
    tracks: Option<Arc<TrackCache>>,
    blobs: Option<Arc<dyn BlobStore>>,
}

/// Reads what a [`PipeSink`] sends.
struct PipeReader {
    rx: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.buf.len() {
            match self.rx.recv() {
                Ok(b) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Err(_) => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// Sends the bytes of `S` (header and packed samples) down a channel.
struct PipeSink {
    tx: SyncSender<Vec<u8>>,
    bits: u16,
    sent: u64,
}

impl Sink for PipeSink {
    fn format(&mut self, format: PcmFormat) -> Result<()> {
        self.bits = format.bits;
        self.send(pcm::header(&format).to_vec())
    }

    fn samples(&mut self, samples: &[i32]) -> Result<()> {
        let mut b = Vec::with_capacity(samples.len() * usize::from(self.bits) / 8);
        pcm::pack(samples, self.bits, &mut b);
        self.send(b)
    }
}

impl PipeSink {
    fn send(&mut self, b: Vec<u8>) -> Result<()> {
        self.sent += b.len() as u64;
        self.tx.send(b).map_err(|_| Error::Io(io::Error::other("outboard hashing stopped")))
    }
}

/// Reads a blob from a blob store, 1 MiB at a time.
struct BlobReader<'a> {
    store: &'a dyn BlobStore,
    hash: BlobHash,
    size: u64,
    pos: u64,
    buf: Vec<u8>,
    at: usize,
}

impl Read for BlobReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at == self.buf.len() {
            if self.pos >= self.size {
                return Ok(0);
            }
            let got = self
                .store
                .read(&self.hash, self.pos, pcm::PIECE_LEN as u32)
                .map_err(|e| io::Error::other(e.to_string()))?
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "blob went away"))?;
            if got.is_empty() {
                return Ok(0);
            }
            self.pos += got.len() as u64;
            self.buf = got;
            self.at = 0;
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

fn hash_mismatch(what: &str) -> Error {
    Error::Verify(format!("{what} does not hash to the requested id"))
}

impl OutboardCache {
    /// Opens the cache in `dir` (on a local disk), holding at most `cap` bytes. Without sources it only serves
    /// outboards given to [`OutboardStore::put_outboard`].
    pub fn open(dir: &Path, cap: u64, analyzer: Analyzer) -> Result<Self> {
        Ok(Self {
            files: Arc::new(DirCache::open(dir, "obao", cap)?),
            analyzer,
            locator: None,
            tracks: None,
            blobs: None,
        })
    }

    /// The same cache (its files shared) with other sources: what a node serving other folders and blobs vouches
    /// for and computes from (a private group's node).
    pub fn scoped(&self, locator: Arc<dyn TrackLocator>, blobs: Arc<dyn BlobStore>) -> Self {
        Self {
            files: self.files.clone(),
            analyzer: self.analyzer.clone(),
            locator: Some(locator),
            tracks: self.tracks.clone(),
            blobs: Some(blobs),
        }
    }

    /// Computes outboards of the tracks `locator` finds (from `tracks`' materialised copy when it has one).
    pub fn with_tracks(mut self, locator: Arc<dyn TrackLocator>, tracks: Option<Arc<TrackCache>>) -> Self {
        self.locator = Some(locator);
        self.tracks = tracks;
        self
    }

    /// Computes outboards of the blobs `blobs` holds.
    pub fn with_blobs(mut self, blobs: Arc<dyn BlobStore>) -> Self {
        self.blobs = Some(blobs);
        self
    }

    /// The size and whole outboard of `id`, if cached.
    pub fn cached(&self, id: &ContentId) -> Result<Option<(u64, Vec<u8>)>> {
        let Some(path) = self.files.get(&id.0) else { return Ok(None) };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if bytes.len() < 8 {
            self.files.remove(&id.0);
            return Ok(None);
        }
        let size = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        if (bytes.len() - 8) as u64 != outboard_len(size) {
            self.files.remove(&id.0);
            return Ok(None);
        }
        Ok(Some((size, bytes[8..].to_vec())))
    }

    /// Whether the sources vouch for `id`: a track their locator vouches for ([`TrackLocator::vouches`]), or a blob
    /// their blob store holds. A cache without sources keeps only outboards given to it, and vouches for those.
    pub fn vouches(&self, id: &ContentId) -> Result<bool> {
        if self.locator.is_none() && self.blobs.is_none() {
            return Ok(true);
        }
        if let Some(l) = &self.locator
            && l.vouches(&PcmId(id.0))?
        {
            return Ok(true);
        }
        match &self.blobs {
            Some(b) => Ok(b.size(&BlobHash(id.0))?.is_some()),
            None => Ok(false),
        }
    }

    /// The keys of the outboards held.
    pub fn keys(&self) -> Vec<ContentId> {
        self.files.keys().into_iter().map(ContentId).collect()
    }

    /// Forgets an outboard.
    pub fn remove(&self, id: &ContentId) {
        self.files.remove(&id.0)
    }

    /// The size and whole outboard of `id`, computed and cached if needed; `None` if this node has neither the
    /// track nor the blob. An outboard cached earlier is given only while the sources vouch for its track or blob
    /// ([`OutboardCache::vouches`]): one received during a download, or of a folder since un-shared, is not.
    pub fn get(&self, id: &ContentId) -> Result<Option<(u64, Vec<u8>)>> {
        if !self.vouches(id)? {
            return Ok(None);
        }
        if let Some(x) = self.cached(id)? {
            return Ok(Some(x));
        }
        let lock = self.files.making(&id.0);
        let result = {
            let _held = lock.lock().unwrap();
            match self.cached(id)? {
                Some(x) => Ok(Some(x)),
                None => self.compute(id),
            }
        };
        drop(lock);
        self.files.made(&id.0);
        let computed = result?;
        if let Some((size, ob)) = &computed {
            self.store(id, *size, ob)?;
        }
        Ok(computed)
    }

    fn store(&self, id: &ContentId, size: u64, outboard: &[u8]) -> Result<()> {
        let mut tmp = self.files.temp()?;
        tmp.write_all(&size.to_le_bytes())?;
        tmp.write_all(outboard)?;
        self.files.commit(&id.0, tmp)?;
        Ok(())
    }

    fn compute(&self, id: &ContentId) -> Result<Option<(u64, Vec<u8>)>> {
        let pcm_id = PcmId(id.0);
        if let Some(locator) = &self.locator {
            let mut locs = Vec::new();
            if let Some(path) = self.tracks.as_ref().and_then(|t| t.get(&pcm_id)) {
                let file = szn_model::FileRef::Path(path);
                let head = crate::source::head(&file, 42)?;
                let si = crate::flacmeta::read_meta(&mut &head[..], crate::flacmeta::Keep::StreamInfo)?.streaminfo;
                let format = pcm::check_format(si.rate, si.bits, si.channels).map_err(crate::enc)?;
                locs.push(TrackLocation { file, start: 0, frames: si.total_samples, format });
            }
            locs.extend(locator.locate(&pcm_id)?);
            let mut last_err = None;
            for loc in &locs {
                match self.track_outboard(loc) {
                    Ok((root, size, ob)) if root == id.0 => return Ok(Some((size, ob))),
                    Ok(_) => last_err = Some(hash_mismatch("the library track")),
                    Err(e) => last_err = Some(e),
                }
            }
            if let Some(e) = last_err {
                return Err(e);
            }
        }
        if let Some(blobs) = &self.blobs {
            let hash = BlobHash(id.0);
            if let Some(size) = blobs.size(&hash)? {
                let r = BlobReader { store: &**blobs, hash, size, pos: 0, buf: Vec::new(), at: 0 };
                let mut ob = Vec::with_capacity(outboard_len(size) as usize);
                let root = outboard_streaming(r, size, &mut ob)?;
                if root != id.0 {
                    return Err(hash_mismatch("the blob"));
                }
                return Ok(Some((size, ob)));
            }
        }
        Ok(None)
    }

    /// Root, size and outboard of a library track's `S`, decoded in this thread and hashed in another.
    fn track_outboard(&self, loc: &TrackLocation) -> Result<([u8; 32], u64, Vec<u8>)> {
        let size = pcm::HEADER_LEN + loc.frames * loc.format.frame_size();
        let (tx, rx) = sync_channel::<Vec<u8>>(8);
        std::thread::scope(|s| {
            let hasher = s.spawn(move || {
                let mut ob = Vec::with_capacity(outboard_len(size) as usize);
                let r = PipeReader { rx, buf: Vec::new(), pos: 0 };
                outboard_streaming(r, size, &mut ob).map(|root| (root, ob))
            });
            let mut sink = PipeSink { tx, bits: 16, sent: 0 };
            let decoded = decode_track(&self.analyzer, loc, &mut sink);
            let sent = sink.sent;
            drop(sink);
            let hashed = hasher.join().map_err(|_| Error::Io(io::Error::other("outboard thread panicked")))?;
            decoded?;
            if sent != size {
                return Err(Error::Verify(format!("the track decodes to {sent} bytes of S, not {size}")));
            }
            let (root, ob) = hashed?;
            Ok((root, size, ob))
        })
    }
}

impl OutboardStore for OutboardCache {
    /// An outboard not cached yet is computed from the whole track or blob.
    fn needs_decode(&self, id: &ContentId) -> Result<bool> {
        Ok(!self.files.contains(&id.0) && self.vouches(id)?)
    }

    fn outboard(&self, id: &ContentId, offset: u64, len: u32) -> Result<Option<OutboardSlice>> {
        let Some((size, ob)) = self.get(id)? else { return Ok(None) };
        let start = offset.min(ob.len() as u64) as usize;
        let end = (start as u64 + u64::from(len)).min(ob.len() as u64) as usize;
        Ok(Some(OutboardSlice { size, data: ob[start..end].to_vec() }))
    }

    fn put_outboard(&self, id: &ContentId, size: u64, outboard: &[u8]) -> Result<()> {
        if outboard.len() as u64 != outboard_len(size) {
            return Err(invalid(format!("outboard of {} bytes for {size} bytes of data", outboard.len())));
        }
        self.store(id, size, outboard)
    }
}
