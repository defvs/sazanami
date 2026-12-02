//! [`LibraryBlobs`]: release files (logs, cues, scans) served by BLAKE3 from the store or from shared library
//! folders.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

use szn_audio::source::{find_member, open_seekable, read_with};
use szn_model::{BlobHash, BlobStore, FileRef, Result};
use szn_store::{LibraryFile, Store};

use super::walk;

/// Blobs from the store first, else from a file of a shared library folder (a plain file or a ZIP member) whose
/// BLAKE3, as indexed, is the blob's. [`BlobStore::get`] checks the BLAKE3 of what it read; [`BlobStore::read`] serves
/// only files unchanged since they were indexed (and checks the BLAKE3 when it reads a whole file). [`BlobStore::put`]
/// stores in the store.
pub struct LibraryBlobs {
    store: Arc<Store>,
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
        Self { store }
    }

    fn files(&self, hash: &BlobHash) -> Result<Vec<(FileRef, LibraryFile)>> {
        self.files_in(hash, true)
    }

    fn files_in(&self, hash: &BlobHash, shared_only: bool) -> Result<Vec<(FileRef, LibraryFile)>> {
        Ok(self
            .store
            .files_by_blake3(hash, shared_only)?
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
        Ok(self.files_in(hash, false)?.into_iter().find(|(f, row)| fresh(f, row)).map(|(_, row)| row.size))
    }

    /// A whole blob from the store or any library folder, shared or not, its BLAKE3 checked (for the local API only).
    pub fn local_get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        if let Some(b) = self.store.read_stored_blob(hash, 0, u64::MAX)? {
            return Ok(Some(b));
        }
        for (file, row) in self.files_in(hash, false)? {
            let Ok(data) = read_range(&file, 0, row.size.saturating_add(1)) else { continue };
            if data.len() as u64 == row.size && blake3::hash(&data).as_bytes() == hash.as_bytes() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}

impl BlobStore for LibraryBlobs {
    fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        if let Some(s) = self.store.stored_blob_size(hash)? {
            return Ok(Some(s));
        }
        Ok(self.files(hash)?.into_iter().find(|(f, row)| fresh(f, row)).map(|(_, row)| row.size))
    }

    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        if let Some(b) = self.store.read_stored_blob(hash, 0, u64::MAX)? {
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
        if let Some(b) = self.store.read_stored_blob(hash, offset, u64::from(len))? {
            return Ok(Some(b));
        }
        for (file, row) in self.files(hash)? {
            if !fresh(&file, &row) {
                continue;
            }
            let Ok(data) = read_range(&file, offset, u64::from(len)) else { continue };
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
}
