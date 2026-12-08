//! [`LibraryBlobs`]: release files (logs, cues, scans) served by BLAKE3 from the store or from shared library
//! folders.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

use szn_audio::dircache::DirCache;
use szn_audio::source::{find_member, open_seekable, read_with};
use szn_model::{BlobHash, BlobStore, FileRef, Result};
use szn_store::{LibraryFile, Shares, Store};

use super::walk;

/// Blobs from the store first, else from a file of a shared library folder (a plain file or a ZIP member) whose
/// BLAKE3, as indexed, is the blob's. [`BlobStore::get`] checks the BLAKE3 of what it read; [`BlobStore::read`] serves
/// only files unchanged since they were indexed (and checks the BLAKE3 when it reads a whole file). [`BlobStore::put`]
/// stores in the store.
///
/// With a member cache ([`LibraryBlobs::with_members`]), a deflated ZIP member read by ranges is inflated once into
/// the cache (its BLAKE3 checked) and read from there, instead of from its start at every read.
///
/// The node's own instance serves every stored blob and the files of publicly shared folders; a node serving peers
/// uses one scoped to what it may serve ([`LibraryBlobs::scoped`], SPEC §13).
pub struct LibraryBlobs {
    store: Arc<Store>,
    members: Option<Arc<DirCache>>,
    /// What a serving node may serve: stored blobs by [`Store::blob_in`], files of the folders of these shares.
    scope: Option<Shares>,
}

/// Bytes `[offset, offset + len)` of a file (fewer at its end).
fn read_range(file: &FileRef, offset: u64, len: u64) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    match open_seekable(file)? {
        Some((mut r, _)) => {
            r.seek(SeekFrom::Start(offset))?;
            r.take(len).read_to_end(&mut out)?;
        }
        None => read_with(file, |r| {
            io::copy(&mut r.take(offset), &mut io::sink())?;
            r.take(len).read_to_end(&mut out)?;
            Ok(())
        })?,
    }
    Ok(out)
}

/// Whether a file is as indexed: a plain file by size and modification time; a member by the ZIP's modification
/// time, else by its size and CRC-32 in the central directory.
fn fresh(file: &FileRef, row: &LibraryFile) -> bool {
    match file {
        FileRef::Path(p) => {
            std::fs::metadata(p).is_ok_and(|m| (m.len(), walk::mtime_ms(&m)) == (row.size, row.mtime_ms))
        }
        FileRef::ZipMember { zip, raw_name } => {
            std::fs::metadata(zip).is_ok_and(|m| walk::mtime_ms(&m) == row.mtime_ms)
                || find_member(zip, raw_name).is_ok_and(|(_, m)| (m.size, Some(m.crc32)) == (row.size, row.crc32))
        }
    }
}

impl LibraryBlobs {
    /// Blobs of the store and of its shared library folders.
    pub fn new(store: Arc<Store>) -> Self {
        Self { store, members: None, scope: None }
    }

    /// Keeps deflated ZIP members inflated in `cache` (keyed by BLAKE3) once read by ranges.
    pub fn with_members(mut self, cache: DirCache) -> Self {
        self.members = Some(Arc::new(cache));
        self
    }

    /// The blobs a node serving peers in `shares` may serve (the member cache shared): the public node's
    /// ([`Shares::Public`]) or a group's.
    pub fn scoped(&self, shares: Shares) -> Self {
        Self { store: self.store.clone(), members: self.members.clone(), scope: Some(shares) }
    }

    /// The size of a blob of the store that this instance serves.
    fn stored_size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        match self.store.stored_blob_size(hash)? {
            Some(s) if self.stored_in_scope(hash)? => Ok(Some(s)),
            _ => Ok(None),
        }
    }

    fn stored_in_scope(&self, hash: &BlobHash) -> Result<bool> {
        match self.scope {
            None => Ok(true),
            Some(s) => self.store.blob_in(hash, s),
        }
    }

    fn files(&self, hash: &BlobHash) -> Result<Vec<(FileRef, LibraryFile)>> {
        self.files_in(hash, self.scope.unwrap_or(Shares::Public))
    }

    fn files_in(&self, hash: &BlobHash, shares: Shares) -> Result<Vec<(FileRef, LibraryFile)>> {
        Ok(self
            .store
            .files_by_blake3_in(hash, shares)?
            .into_iter()
            .map(|(root, _, f)| {
                let path: PathBuf = root.path.join(&f.path);
                let file = match &f.member {
                    Some(raw) => FileRef::ZipMember { zip: path, raw_name: raw.clone() },
                    None => FileRef::Path(path),
                };
                (file, f)
            })
            .collect())
    }
}

impl LibraryBlobs {
    /// The size of a blob the user's own node can read: stored, or a file of any library folder, shared or not, as
    /// indexed (for the local API only; peers get only shared folders).
    pub fn local_size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        if let Some(s) = self.store.stored_blob_size(hash)? {
            return Ok(Some(s));
        }
        Ok(self.files_in(hash, Shares::All)?.into_iter().find(|(f, row)| fresh(f, row)).map(|(_, row)| row.size))
    }

    /// A whole blob from the store or any library folder, shared or not, its BLAKE3 checked (for the local API only).
    pub fn local_get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        if let Some(b) = self.store.read_stored_blob(hash, 0, u64::MAX)? {
            return Ok(Some(b));
        }
        for (file, row) in self.files_in(hash, Shares::All)? {
            let Ok(data) = read_range(&file, 0, row.size.saturating_add(1)) else { continue };
            if data.len() as u64 == row.size && blake3::hash(&data).as_bytes() == hash.as_bytes() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}

impl LibraryBlobs {
    /// Bytes `[offset, offset + len)` of a deflated ZIP member from the member cache, inflating the member into it
    /// first; `None` when the file is read in place (a plain file, a stored member, a member larger than the cache,
    /// no cache) or does not hash to `hash` any more.
    fn member_range(
        &self,
        hash: &BlobHash,
        file: &FileRef,
        size: u64,
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>> {
        let (Some(cache), FileRef::ZipMember { .. }) = (&self.members, file) else { return Ok(None) };
        let path = match cache.get(&hash.0) {
            Some(p) => p,
            None => {
                if size > cache.cap() || open_seekable(file)?.is_some() {
                    return Ok(None);
                }
                let lock = cache.making(&hash.0);
                let made = {
                    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
                    match cache.get(&hash.0) {
                        Some(p) => Ok(Some(p)),
                        None => inflate_into(cache, hash, file, size),
                    }
                };
                drop(lock);
                cache.made(&hash.0);
                match made? {
                    Some(p) => p,
                    None => return Ok(None),
                }
            }
        };
        match read_range(&FileRef::Path(path), offset, len) {
            Ok(b) => Ok(Some(b)),
            Err(szn_model::Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether a blob is served only from a deflated ZIP member not inflated yet.
    fn deflated_only(&self, hash: &BlobHash) -> Result<bool> {
        if self.stored_size(hash)?.is_some() || self.members.as_ref().is_some_and(|c| c.contains(&hash.0)) {
            return Ok(false);
        }
        let files = self.files(hash)?;
        let in_place = |f: &FileRef| matches!(f, FileRef::Path(_)) || matches!(open_seekable(f), Ok(Some(_)));
        Ok(!files.is_empty() && !files.iter().any(|(f, _)| in_place(f)))
    }

    /// Drops the inflated members no shared library folder holds any more (after a folder was un-shared or removed);
    /// returns how many.
    pub fn sweep_members(&self) -> Result<usize> {
        let Some(cache) = &self.members else { return Ok(0) };
        let mut n = 0;
        for key in cache.keys() {
            if self.files(&BlobHash(key))?.is_empty() {
                cache.remove(&key);
                n += 1;
            }
        }
        Ok(n)
    }
}

/// Inflates a ZIP member into the cache, keeping it only if it has `size` bytes hashing to `hash`.
fn inflate_into(cache: &DirCache, hash: &BlobHash, file: &FileRef, size: u64) -> Result<Option<std::path::PathBuf>> {
    let mut tmp = cache.temp()?;
    let mut h = blake3::Hasher::new();
    let n = read_with(file, |r| {
        let mut w = io::BufWriter::new(tmp.as_file_mut());
        let mut tee = TeeWriter { w: &mut w, h: &mut h };
        let n = io::copy(&mut r.take(size.saturating_add(1)), &mut tee)?;
        io::Write::flush(&mut w)?;
        Ok(n)
    })?;
    if n != size || h.finalize().as_bytes() != hash.as_bytes() {
        return Ok(None);
    }
    Ok(Some(cache.commit(&hash.0, tmp)?))
}

/// Writes to `w` and hashes what it writes.
struct TeeWriter<'a, W: io::Write> {
    w: &'a mut W,
    h: &'a mut blake3::Hasher,
}

impl<W: io::Write> io::Write for TeeWriter<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.w.write(buf)?;
        self.h.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.w.flush()
    }
}

impl BlobStore for LibraryBlobs {
    fn needs_decode(&self, hash: &BlobHash) -> Result<bool> {
        self.deflated_only(hash)
    }

    fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        if let Some(s) = self.stored_size(hash)? {
            return Ok(Some(s));
        }
        Ok(self.files(hash)?.into_iter().find(|(f, row)| fresh(f, row)).map(|(_, row)| row.size))
    }

    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        if self.stored_in_scope(hash)?
            && let Some(b) = self.store.read_stored_blob(hash, 0, u64::MAX)?
        {
            return Ok(Some(b));
        }
        for (file, row) in self.files(hash)? {
            let Ok(data) = read_range(&file, 0, row.size.saturating_add(1)) else { continue };
            if data.len() as u64 == row.size && blake3::hash(&data).as_bytes() == hash.as_bytes() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }

    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        if self.stored_in_scope(hash)?
            && let Some(b) = self.store.read_stored_blob(hash, offset, u64::from(len))?
        {
            return Ok(Some(b));
        }
        for (file, row) in self.files(hash)? {
            if !fresh(&file, &row) {
                continue;
            }
            let read = match self.member_range(hash, &file, row.size, offset, u64::from(len)) {
                Ok(Some(data)) => Ok(data),
                _ => read_range(&file, offset, u64::from(len)),
            };
            let Ok(data) = read else { continue };
            let whole = offset == 0 && data.len() as u64 == row.size;
            if whole && blake3::hash(&data).as_bytes() != hash.as_bytes() {
                continue;
            }
            return Ok(Some(data));
        }
        Ok(None)
    }

    fn put(&self, data: &[u8]) -> Result<BlobHash> {
        BlobStore::put(&*self.store, data)
    }

    fn put_pieces(&self, hash: &BlobHash, size: u64, piece: &mut dyn FnMut(u64) -> Result<Vec<u8>>) -> Result<()> {
        self.store.put_pieces(hash, size, piece)
    }
}
