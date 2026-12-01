//! The unknown-author cache (SPEC §9): entries by authors outside the replicated feeds (found by `Find`) are kept for
//! 30 days after their last use and within a size setting, least recently used first out, unless the user acted on
//! them (download, import: [`Store::keep`]; follow: the author becomes replicated).
//!
//! An author's `device` and `revoke` entries stay while any other entry of theirs does. Small blobs that only pruned
//! entries referenced go with them. Pruned entries are forgotten entirely, so a later `Find` may bring them back.

use std::collections::HashSet;

use rusqlite::{Connection, params};
use szn_model::{BlobHash, EntryId, PublicKey, Result};

use crate::entries::{i, u, underive};
use crate::trust::sets;
use crate::{Db, Inner, Store, b32, blobs, get_meta, set_meta};

/// How long an unused cached entry stays: 30 days.
pub const CACHE_TTL_MS: u64 = 30 * 24 * 3600 * 1000;
/// The default size of the cache: 256 MiB.
pub const DEFAULT_CACHE_BYTES: u64 = 256 << 20;

/// What a prune removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    /// Entry IDs forgotten (held entries and recorded invalid IDs).
    pub entries: u64,
    /// Stored blobs deleted (those no remaining entry references).
    pub blobs: u64,
    /// Bytes freed: the entries' bytes and the deleted blobs' sizes.
    pub bytes: u64,
}

/// One cached entry.
struct Cached {
    rowid: i64,
    author: PublicKey,
    /// A `device` or `revoke` entry.
    key_entry: bool,
    /// Its bytes are kept (not a recorded invalid ID).
    held: bool,
    /// Its bytes.
    bytes: u64,
    /// Its bytes and the stored small blobs it references (a blob two entries reference counts for each).
    size: u64,
    /// Last use; for a recorded invalid ID, when it was received.
    last_used: u64,
}

fn delete_entry(conn: &Connection, rowid: i64, freed: &mut HashSet<BlobHash>) -> Result<()> {
    let mut st = conn.prepare_cached("SELECT blob FROM small_blobs WHERE entry = ?1").db()?;
    for b in st.query_map([rowid], |r| r.get::<_, Vec<u8>>(0)).db()? {
        freed.insert(BlobHash(b32(&b.db()?)?));
    }
    underive(conn, rowid)?;
    conn.prepare_cached("DELETE FROM entries WHERE rowid = ?1").db()?.execute([rowid]).db()?;
    Ok(())
}

impl Store {
    /// The cache size setting in bytes.
    pub fn cache_limit(&self) -> Result<u64> {
        let g = self.lock();
        Ok(get_meta(&g.conn, "cache_bytes")?
            .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
            .map_or(DEFAULT_CACHE_BYTES, u64::from_le_bytes))
    }

    /// Sets the cache size in bytes.
    pub fn set_cache_limit(&self, bytes: u64) -> Result<()> {
        set_meta(&self.lock().conn, "cache_bytes", &bytes.to_le_bytes())
    }

    /// Marks an entry as acted on by the user (download, import): it stays in the cache.
    pub fn keep(&self, id: &EntryId) -> Result<bool> {
        let g = self.lock();
        Ok(g.conn.execute("UPDATE entries SET kept = 1 WHERE id = ?1", [id.0]).db()? > 0)
    }

    /// Records a use of an entry (shown, looked up), for the cache's least-recently-used order.
    pub fn touch(&self, id: &EntryId) -> Result<()> {
        let now = self.now();
        let g = self.lock();
        g.conn
            .execute("UPDATE entries SET last_used = max(last_used, ?2) WHERE id = ?1", params![id.0, i(now)])
            .db()?;
        Ok(())
    }

    /// The entries held in the cache now and their size (entry bytes and the stored small blobs they reference).
    pub fn cache_usage(&self) -> Result<(u64, u64)> {
        let g = self.fresh()?;
        let list = cached(&g.conn)?;
        let held: Vec<&Cached> = list.iter().filter(|c| c.held).collect();
        Ok((held.len() as u64, held.iter().map(|c| c.size).sum()))
    }

    /// Drops cached entries unused for 30 days, then the least recently used until the cache fits its size.
    pub fn prune_cache(&self) -> Result<Pruned> {
        let now = self.now();
        let limit = self.cache_limit()?;
        let mut g = self.fresh()?;
        let Inner { conn, keys } = &mut *g;
        let tx = conn.unchecked_transaction().db()?;
        let mut list = cached(&tx)?;
        list.sort_by_key(|c| (c.last_used, c.rowid));
        let old = now.saturating_sub(CACHE_TTL_MS);
        let mut total: u64 = list.iter().map(|c| c.size).sum();
        let mut out = Pruned::default();
        let mut freed = HashSet::new();
        let mut authors = HashSet::new();
        for c in list.iter().filter(|c| !c.key_entry) {
            if c.last_used >= old && total <= limit {
                break;
            }
            delete_entry(&tx, c.rowid, &mut freed)?;
            total -= c.size;
            out.entries += 1;
            out.bytes += c.bytes;
            authors.insert(c.author);
        }
        // Key entries go once nothing else of their author is held.
        let mut rest = tx
            .prepare("SELECT 1 FROM entries WHERE author = ?1 AND NOT (v = 1 AND type IN ('device', 'revoke')) LIMIT 1")
            .db()?;
        for c in list.iter().filter(|c| c.key_entry) {
            if !rest.exists([c.author.0]).db()? {
                delete_entry(&tx, c.rowid, &mut freed)?;
                out.entries += 1;
                out.bytes += c.bytes;
                authors.insert(c.author);
            }
        }
        drop(rest);
        for b in freed {
            let used: bool = tx.prepare_cached("SELECT 1 FROM small_blobs WHERE blob = ?1").db()?.exists([b.0]).db()?;
            if !used && let Some(size) = blobs::stored_size(&tx, &b)? {
                blobs::delete_stored(&tx, &b)?;
                out.blobs += 1;
                out.bytes += size;
            }
        }
        tx.commit().db()?;
        for a in authors {
            keys.remove(&a);
        }
        Ok(out)
    }
}

/// The cache: entries of authors that are not replicated and that the user has not kept. Held entries count their
/// bytes and their stored small blobs; recorded invalid IDs count nothing and go after 30 days like the rest.
fn cached(conn: &Connection) -> Result<Vec<Cached>> {
    let trust = sets(conn)?;
    let mut authors = conn.prepare("SELECT DISTINCT author FROM entries").db()?;
    let authors: Vec<Vec<u8>> = authors.query_map([], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()?;
    let mut st = conn
        .prepare_cached(
            "SELECT e.rowid, v = 1 AND type IN ('device', 'revoke'), bytes IS NOT NULL, coalesce(length(bytes), 0),
                    (SELECT coalesce(sum(b.size), 0) FROM small_blobs s JOIN blobs b ON b.hash = s.blob
                     WHERE s.entry = e.rowid),
                    CASE WHEN bytes IS NULL THEN received ELSE last_used END
             FROM entries e WHERE author = ?1 AND kept = 0",
        )
        .db()?;
    let mut out = Vec::new();
    for a in authors {
        let author = PublicKey(b32(&a)?);
        if trust.is_trusted(&author) || trust.is_local(&author) {
            continue;
        }
        let rows = st
            .query_map([&a], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, bool>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .db()?;
        for row in rows {
            let (rowid, key_entry, held, bytes, blobs, last_used) = row.db()?;
            let (bytes, size) = (u(bytes), u(bytes) + u(blobs));
            out.push(Cached { rowid, author, key_entry, held, bytes, size, last_used: u(last_used) });
        }
    }
    Ok(out)
}
