//! Blobs (SPEC §4): stored copies in pieces of 1 MiB, each compressed with zstd when that makes it smaller, so that a
//! piece read decompresses one piece; and plain library files whose BLAKE3 is known.

use std::io::{Read, Seek, SeekFrom};

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::codec::blob_hash;
use szn_model::store::BlobStore;
use szn_model::{BlobHash, Error, Result};

use crate::entries::{blob_added, i, u};
use crate::{Db, Inner, Store, library};

/// Bytes per stored piece: the piece size of SPEC §4.
pub(crate) const PIECE: u64 = 1 << 20;

/// zstd level for stored pieces.
const LEVEL: i32 = 3;

pub(crate) fn stored_size(conn: &Connection, hash: &BlobHash) -> Result<Option<u64>> {
    let size: Option<i64> = conn
        .prepare_cached("SELECT size FROM blobs WHERE hash = ?1")
        .db()?
        .query_row([hash.0], |r| r.get(0))
        .optional()
        .db()?;
    Ok(size.map(u))
}

fn piece(conn: &Connection, hash: &BlobHash, k: u64, size: u64) -> Result<Vec<u8>> {
    let (z, data): (bool, Vec<u8>) = conn
        .prepare_cached("SELECT zstd, data FROM blob_pieces WHERE hash = ?1 AND k = ?2")
        .db()?
        .query_row(params![hash.0, i(k)], |r| Ok((r.get(0)?, r.get(1)?)))
        .db()?;
    if !z {
        return Ok(data);
    }
    let len = (size - k * PIECE).min(PIECE) as usize;
    zstd::bulk::decompress(&data, len).map_err(Error::Io)
}

/// Bytes `[start, end)` of a stored blob, `end` clamped to its size.
fn read_stored(conn: &Connection, hash: &BlobHash, start: u64, end: u64) -> Result<Option<Vec<u8>>> {
    let Some(size) = stored_size(conn, hash)? else { return Ok(None) };
    let end = end.min(size);
    if start >= end {
        return Ok(Some(Vec::new()));
    }
    let mut out = Vec::with_capacity((end - start) as usize);
    for k in start / PIECE..=(end - 1) / PIECE {
        let p = piece(conn, hash, k, size)?;
        let base = k * PIECE;
        let s = (start.max(base) - base) as usize;
        let e = (end.min(base + p.len() as u64) - base) as usize;
        out.extend_from_slice(&p[s..e]);
    }
    Ok(Some(out))
}

/// The whole stored blob.
pub(crate) fn get_stored(conn: &Connection, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
    read_stored(conn, hash, 0, u64::MAX)
}

/// Whether the blob is stored or indexed as a library file (without opening the file).
pub(crate) fn held(conn: &Connection, hash: &BlobHash) -> Result<bool> {
    Ok(stored_size(conn, hash)?.is_some() || !library::blob_files(conn, hash)?.is_empty())
}

/// Stores a blob; returns whether it is new. Storing a blob already stored starts its grace again (the prune deletes
/// a blob nothing references only a day after it was last stored).
pub(crate) fn put_stored(conn: &Connection, data: &[u8], now: u64) -> Result<(BlobHash, bool)> {
    let hash = blob_hash(data);
    if stored_size(conn, &hash)?.is_some() {
        conn.prepare_cached("UPDATE blobs SET added = ?2 WHERE hash = ?1 AND added < ?2")
            .db()?
            .execute(params![hash.0, i(now)])
            .db()?;
        return Ok((hash, false));
    }
    conn.prepare_cached("INSERT INTO blobs (hash, size, added) VALUES (?1, ?2, ?3)")
        .db()?
        .execute(params![hash.0, i(data.len() as u64), i(now)])
        .db()?;
    let mut st = conn.prepare_cached("INSERT INTO blob_pieces (hash, k, zstd, data) VALUES (?1, ?2, ?3, ?4)").db()?;
    for (k, chunk) in data.chunks(PIECE as usize).enumerate() {
        let z = zstd::bulk::compress(chunk, LEVEL).map_err(Error::Io)?;
        let (zstd, bytes) = if z.len() < chunk.len() { (true, z.as_slice()) } else { (false, chunk) };
        st.execute(params![hash.0, k as i64, zstd, bytes]).db()?;
    }
    Ok((hash, true))
}

/// Stores the blob `hash` of `size` bytes from its pieces, a piece at a time, checking their lengths and hash.
fn put_stored_pieces(
    conn: &Connection,
    hash: &BlobHash,
    size: u64,
    piece: &mut dyn FnMut(u64) -> Result<Vec<u8>>,
    now: u64,
) -> Result<()> {
    let wrong = || Error::Io(std::io::Error::other("the pieces are not the blob"));
    conn.prepare_cached("INSERT INTO blobs (hash, size, added) VALUES (?1, ?2, ?3)")
        .db()?
        .execute(params![hash.0, i(size), i(now)])
        .db()?;
    let mut st = conn.prepare_cached("INSERT INTO blob_pieces (hash, k, zstd, data) VALUES (?1, ?2, ?3, ?4)").db()?;
    let mut h = blake3::Hasher::new();
    for k in 0..size.div_ceil(PIECE) {
        let chunk = piece(k)?;
        if chunk.len() as u64 != (size - k * PIECE).min(PIECE) {
            return Err(wrong());
        }
        h.update(&chunk);
        let z = zstd::bulk::compress(&chunk, LEVEL).map_err(Error::Io)?;
        let (zstd, bytes) = if z.len() < chunk.len() { (true, z.as_slice()) } else { (false, chunk.as_slice()) };
        st.execute(params![hash.0, i(k), zstd, bytes]).db()?;
    }
    if *h.finalize().as_bytes() != hash.0 {
        return Err(wrong());
    }
    Ok(())
}

/// Deletes a stored blob.
pub(crate) fn delete_stored(conn: &Connection, hash: &BlobHash) -> Result<()> {
    conn.prepare_cached("DELETE FROM blob_pieces WHERE hash = ?1").db()?.execute([hash.0]).db()?;
    conn.prepare_cached("DELETE FROM blobs WHERE hash = ?1").db()?.execute([hash.0]).db()?;
    Ok(())
}

/// Bytes `[start, end)` of a library file with this BLAKE3, if one is indexed and still has its indexed size. The
/// receiver checks pieces against the outboard, so a file changed in place without a new size is caught there.
fn read_library(conn: &Connection, hash: &BlobHash, start: u64, end: u64) -> Result<Option<Vec<u8>>> {
    for (path, size) in library::blob_files(conn, hash)? {
        let Ok(mut f) = szn_sys::vfs::open(&path) else { continue };
        if f.metadata().map(|m| m.len()).ok() != Some(size) {
            continue;
        }
        let end = end.min(size);
        if start >= end {
            return Ok(Some(Vec::new()));
        }
        f.seek(SeekFrom::Start(start))?;
        let mut out = vec![0; (end - start) as usize];
        f.read_exact(&mut out)?;
        return Ok(Some(out));
    }
    Ok(None)
}

fn library_size(conn: &Connection, hash: &BlobHash) -> Result<Option<u64>> {
    for (path, size) in library::blob_files(conn, hash)? {
        if szn_sys::vfs::metadata(&path).map(|m| m.len()).ok() == Some(size) {
            return Ok(Some(size));
        }
    }
    Ok(None)
}

impl Store {
    fn read_range(&self, hash: &BlobHash, start: u64, end: u64) -> Result<Option<Vec<u8>>> {
        let g = self.reader()?;
        match read_stored(&g, hash, start, end)? {
            Some(b) => Ok(Some(b)),
            None => read_library(&g, hash, start, end),
        }
    }

    /// The size of a stored blob (library files not included).
    pub fn stored_blob_size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        stored_size(&*self.reader()?, hash)
    }

    /// Bytes `[offset, offset + len)` of a stored blob, shorter at its end (library files not included).
    pub fn read_stored_blob(&self, hash: &BlobHash, offset: u64, len: u64) -> Result<Option<Vec<u8>>> {
        read_stored(&*self.reader()?, hash, offset, offset.saturating_add(len))
    }

    /// Stored blob bytes and count (library files not included).
    pub fn stored_blobs(&self) -> Result<(u64, u64)> {
        self.reader()?
            .query_row("SELECT count(*), coalesce(sum(size), 0) FROM blobs", [], |r| Ok((u(r.get(0)?), u(r.get(1)?))))
            .db()
    }
}

impl BlobStore for Store {
    fn size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        let g = self.reader()?;
        match stored_size(&g, hash)? {
            Some(s) => Ok(Some(s)),
            None => library_size(&g, hash),
        }
    }

    fn get(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        self.read_range(hash, 0, u64::MAX)
    }

    fn read(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        self.read_range(hash, offset, offset.saturating_add(u64::from(len)))
    }

    /// Stores the blob. A keep-list blob that some revoke names makes the store check that device's entries again.
    fn put(&self, data: &[u8]) -> Result<BlobHash> {
        let now = self.now();
        let mut g = self.lock();
        let Inner { conn, keys } = &mut *g;
        let tx = conn.unchecked_transaction().db()?;
        let res = put_stored(&tx, data, now).and_then(|(hash, new)| {
            if new {
                blob_added(&tx, keys, &hash, now)?;
            }
            Ok(hash)
        });
        // The key cache may hold rows of this transaction: it starts over when they go, a failed commit included.
        match res.and_then(|hash| tx.commit().db().map(|()| hash)) {
            Ok(hash) => Ok(hash),
            Err(e) => {
                keys.clear();
                Err(e)
            }
        }
    }

    /// Stores the blob a piece at a time in one transaction, never whole in memory; nothing is kept unless the pieces
    /// are the blob.
    fn put_pieces(&self, hash: &BlobHash, size: u64, piece: &mut dyn FnMut(u64) -> Result<Vec<u8>>) -> Result<()> {
        let now = self.now();
        let mut g = self.lock();
        let Inner { conn, keys } = &mut *g;
        if stored_size(conn, hash)?.is_some() {
            return Ok(());
        }
        let tx = conn.unchecked_transaction().db()?;
        let res = put_stored_pieces(&tx, hash, size, piece, now).and_then(|()| blob_added(&tx, keys, hash, now));
        match res.and_then(|()| tx.commit().db()) {
            Ok(()) => Ok(()),
            Err(e) => {
                keys.clear();
                Err(e)
            }
        }
    }
}
