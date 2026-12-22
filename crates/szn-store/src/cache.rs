//! The unknown-author cache (SPEC §9): entries stored while their author was outside the replicated feeds (found by
//! `Find`) are kept for 30 days after their last use and within a size setting, least recently used first out, unless
//! the user acted on them (download: [`Store::keep`]; follow: the author becomes replicated and they join the feed,
//! [`Store::drop_unreplicated`]). The feed of an author who leaves the replicated feeds is not a cache: it is dropped
//! at once ([`crate::leaving`]).
//!
//! An author's `device` and `revoke` entries stay while any other entry of theirs does. Small blobs that only pruned
//! entries referenced go with them. Pruned entries are forgotten entirely, so a later `Find` may bring them back.
//!
//! The prune also forgets, whatever the author, entries signed by a device key with no known `device` entry and
//! recorded invalid IDs a week after they came (SPEC §6 "Pending entries"), and once a day deletes the stored blobs
//! that nothing references ([`Store::sweep_blobs`]).

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, params};
use szn_model::codec::decode_entry;
use szn_model::{BlobHash, EntryBody, EntryId, FileRole, PublicKey, Result, TagsSnapshot};

use crate::entries::{EXPIRES, i, u, underive};
use crate::leaving::replicated;
use crate::{Db, Inner, Store, b32, blobs, get_meta, set_meta};

/// How long an unused cached entry stays: 30 days.
pub const CACHE_TTL_MS: u64 = 30 * 24 * 3600 * 1000;
/// The default size of the cache: 256 MiB.
pub const DEFAULT_CACHE_BYTES: u64 = 256 << 20;
/// How long an entry signed by a device key with no known `device` entry, or a recorded invalid ID, stays after it
/// came, whatever its author: 7 days (SPEC §6). Honest peers never send such entries (a response carries the key
/// entries its entries need), so they come from someone signing in another's name; the per-author budget bounds what
/// they take, this only how long they hold it.
pub const PENDING_TTL_MS: u64 = 7 * 24 * 3600 * 1000;
/// A stored blob is deleted when nothing has referenced it for this long after it was stored: 1 day. Imports, avatars,
/// keep lists and downloads store blobs just before (or while) the entry that references them is signed or held.
pub const BLOB_GRACE_MS: u64 = 24 * 3600 * 1000;
/// The prune looks for unreferenced blobs at most once a day: that reads every record the node holds.
const SWEEP_EVERY_MS: u64 = 24 * 3600 * 1000;
/// What a recorded invalid ID (its row, no bytes) counts for in the cache size.
pub const ROW_BYTES: u64 = 128;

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

pub(crate) fn delete_entry(conn: &Connection, rowid: i64, freed: &mut HashSet<BlobHash>) -> Result<()> {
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
        Ok(get_meta(&*self.reader()?, "cache_bytes")?
            .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
            .map_or(DEFAULT_CACHE_BYTES, u64::from_le_bytes))
    }

    /// Sets the cache size in bytes.
    pub fn set_cache_limit(&self, bytes: u64) -> Result<()> {
        set_meta(&self.lock().conn, "cache_bytes", &bytes.to_le_bytes())
    }

    /// Marks an entry as acted on by the user (a download): it stays in the cache, and when its author leaves the
    /// replicated feeds.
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

    /// The entries held in the cache now, and the size the cache limit applies to: their entry bytes and the stored
    /// small blobs they reference, plus 128 bytes per recorded invalid ID.
    pub fn cache_usage(&self) -> Result<(u64, u64)> {
        let list = cached(&*self.reader_fresh()?)?;
        Ok((list.iter().filter(|c| c.held).count() as u64, list.iter().map(|c| c.size).sum()))
    }

    /// Forgets entries signed by an unknown device and recorded invalid IDs a week old, drops cached entries unused
    /// for 30 days, then the least recently used until the cache fits its size; once a day, deletes the stored blobs
    /// nothing references ([`Store::sweep_blobs`]).
    pub fn prune_cache(&self) -> Result<Pruned> {
        let mut out = self.prune_entries()?;
        let now = self.now();
        let last = get_meta(&*self.reader()?, "blob_sweep_ms")?
            .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
            .map(u64::from_le_bytes);
        if last.is_none_or(|t| now.saturating_sub(t) >= SWEEP_EVERY_MS || t > now) {
            let swept = self.sweep_blobs()?;
            set_meta(&self.lock().conn, "blob_sweep_ms", &now.to_le_bytes())?;
            out.blobs += swept.blobs;
            out.bytes += swept.bytes;
        }
        Ok(out)
    }

    fn prune_entries(&self) -> Result<Pruned> {
        let now = self.now();
        let limit = self.cache_limit()?;
        let mut g = self.fresh()?;
        let Inner { conn, keys } = &mut *g;
        let tx = conn.unchecked_transaction().db()?;
        let mut out = Pruned::default();
        let mut freed = HashSet::new();
        let mut authors = HashSet::new();
        let expired: Vec<(i64, Vec<u8>, i64)> = tx
            .prepare(&format!(
                "SELECT rowid, author, coalesce(length(bytes), 0) FROM entries WHERE {EXPIRES} AND received < ?1
                 AND kept = 0"
            ))
            .db()?
            .query_map([i(now.saturating_sub(PENDING_TTL_MS))], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        for (rowid, author, bytes) in expired {
            delete_entry(&tx, rowid, &mut freed)?;
            out.entries += 1;
            out.bytes += u(bytes);
            authors.insert(PublicKey(b32(&author)?));
        }
        let mut list = cached(&tx)?;
        list.sort_by_key(|c| (c.last_used, c.rowid));
        let old = now.saturating_sub(CACHE_TTL_MS);
        let mut total: u64 = list.iter().map(|c| c.size).sum();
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
        for (b, size) in no_longer_named(&tx, freed)? {
            blobs::delete_stored(&tx, &b)?;
            out.blobs += 1;
            out.bytes += size;
        }
        tx.commit().db()?;
        for a in authors {
            keys.remove(&a);
        }
        Ok(out)
    }
}

/// The cache: entries of authors that are not replicated and that the user has not kept. Held entries count their
/// bytes and their stored small blobs; recorded invalid IDs count [`ROW_BYTES`] and go after 30 days like the rest
/// (a week, through the expiry of [`PENDING_TTL_MS`]).
fn cached(conn: &Connection) -> Result<Vec<Cached>> {
    let feeds = replicated(conn)?;
    let mut authors = conn.prepare("SELECT DISTINCT author FROM entries").db()?;
    let authors: Vec<Vec<u8>> = authors.query_map([], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()?;
    let mut st = conn
        .prepare_cached(
            "SELECT e.rowid, v = 1 AND type IN ('device', 'revoke'), bytes IS NOT NULL, coalesce(length(bytes), 0),
                    (SELECT coalesce(sum(b.size), 0) FROM small_blobs s JOIN blobs b ON b.hash = s.blob
                     WHERE s.entry = e.rowid),
                    CASE WHEN bytes IS NULL THEN received ELSE last_used END
             FROM entries e WHERE author = ?1 AND kept = 0 AND grp IS NULL",
        )
        .db()?;
    let mut out = Vec::new();
    for a in authors {
        let author = PublicKey(b32(&a)?);
        if feeds.contains(&author) {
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
            let (bytes, size) = (u(bytes), if held { u(bytes) + u(blobs) } else { ROW_BYTES });
            out.push(Cached { rowid, author, key_entry, held, bytes, size, last_used: u(last_used) });
        }
    }
    Ok(out)
}

impl Store {
    /// Deletes the stored blobs nothing references, stored more than a day ago ([`BLOB_GRACE_MS`]). A blob is
    /// referenced when it is a file of a release the node holds (any status with its bytes, cached ones included: the
    /// catalog, downloads and rebuilds read those), a picture in the tags snapshot of such a release, a profile's
    /// avatar, a keep list, or a blob a pending entry waits for. Library files are never touched.
    pub fn sweep_blobs(&self) -> Result<Pruned> {
        let started = self.now();
        let before = started.saturating_sub(BLOB_GRACE_MS);
        // Read with a reader (it does not hold up the writer); entries stored since are read again below.
        let (mut unused, last) = {
            let r = self.reader()?;
            let unused = unreferenced(&r, before)?;
            let last: i64 = r.query_row("SELECT coalesce(max(rowid), 0) FROM entries", [], |r| r.get(0)).db()?;
            let mut unused = unused;
            drop_referenced(&r, &mut unused, 0)?;
            (unused, last)
        };
        if unused.is_empty() {
            return Ok(Pruned::default());
        }
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        let still = unreferenced(&tx, before)?;
        unused.retain(|h, _| still.contains_key(h));
        drop_referenced(&tx, &mut unused, last)?;
        // A tags snapshot stored since (fetched for a download) may name older pictures.
        let recent: Vec<Vec<u8>> = tx
            .prepare("SELECT hash FROM blobs WHERE added >= ?1 AND size <= ?2")
            .db()?
            .query_map(params![i(started), i(blobs::PIECE)], |r| r.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        for h in recent {
            if unused.is_empty() {
                break;
            }
            drop_pictures(&tx, &mut unused, &BlobHash(b32(&h)?))?;
        }
        let mut out = Pruned::default();
        for (hash, size) in unused {
            blobs::delete_stored(&tx, &hash)?;
            out.blobs += 1;
            out.bytes += size;
        }
        tx.commit().db()?;
        Ok(out)
    }
}

/// The blobs of `freed` (the small blobs of entries just deleted) that are stored and that nothing held names any more,
/// with their sizes: no small-blob, keep-list or waiting reference, no file of a valid entry (`entry_blobs`), and no
/// blob of a held entry that is not valid (pending, revoked), which has no rows in those tables. Pictures named only
/// inside tags snapshots are not looked for here: freed blobs are logs, cues, playlists, tags snapshots, thumbnails
/// (always encoded by the importer), keep lists and avatars.
fn no_longer_named(conn: &Connection, freed: HashSet<BlobHash>) -> Result<HashMap<BlobHash, u64>> {
    let mut out = HashMap::new();
    let mut named = conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM small_blobs WHERE blob = ?1) OR EXISTS (SELECT 1 FROM keep_blobs WHERE blob = ?1)
               OR EXISTS (SELECT 1 FROM entry_blobs WHERE blob = ?1)",
        )
        .db()?;
    for b in freed {
        if !named.query_row([b.0], |r| r.get::<_, bool>(0)).db()?
            && let Some(size) = blobs::stored_size(conn, &b)?
        {
            out.insert(b, size);
        }
    }
    drop(named);
    if out.is_empty() {
        return Ok(out);
    }
    let mut st = conn
        .prepare(
            "SELECT wait_blob, NULL FROM entries WHERE status = 3 AND wait_blob IS NOT NULL
             UNION ALL
             SELECT NULL, bytes FROM entries WHERE status != 0 AND bytes IS NOT NULL
               AND type IN ('release', 'profile', 'revoke')",
        )
        .db()?;
    let rows = st.query_map([], |r| Ok((r.get::<_, Option<Vec<u8>>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))).db()?;
    for row in rows {
        match row.db()? {
            (Some(wait), _) => {
                out.remove(&BlobHash(b32(&wait)?));
            }
            (None, Some(bytes)) => {
                let Ok(e) = decode_entry(&bytes) else { continue };
                for b in szn_model::refs::blobs(&e) {
                    out.remove(&b);
                }
            }
            (None, None) => {}
        }
        if out.is_empty() {
            break;
        }
    }
    Ok(out)
}

/// Stored blobs stored before `before` that no small-blob, keep-list or waiting reference names, with their sizes.
fn unreferenced(conn: &Connection, before: u64) -> Result<HashMap<BlobHash, u64>> {
    let mut st = conn
        .prepare(
            "SELECT hash, size FROM blobs b WHERE added < ?1
               AND NOT EXISTS (SELECT 1 FROM small_blobs s WHERE s.blob = b.hash)
               AND NOT EXISTS (SELECT 1 FROM keep_blobs k WHERE k.blob = b.hash)",
        )
        .db()?;
    let mut out = HashMap::new();
    for row in st.query_map([i(before)], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))).db()? {
        let (hash, size) = row.db()?;
        out.insert(BlobHash(b32(&hash)?), u(size));
    }
    if out.is_empty() {
        return Ok(out);
    }
    let mut st = conn.prepare("SELECT wait_blob FROM entries WHERE status = 3 AND wait_blob IS NOT NULL").db()?;
    for b in st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()? {
        out.remove(&BlobHash(b32(&b.db()?)?));
    }
    Ok(out)
}

/// Takes out of `unused` the blobs that the entries held with a rowid over `after` reference: release files and the
/// pictures of their tags snapshots, avatars, keep lists.
fn drop_referenced(conn: &Connection, unused: &mut HashMap<BlobHash, u64>, after: i64) -> Result<()> {
    if unused.is_empty() {
        return Ok(());
    }
    let mut tags = Vec::new();
    let mut st = conn
        .prepare(
            "SELECT bytes FROM entries WHERE rowid > ?1 AND bytes IS NOT NULL AND type IN ('release', 'profile', 'revoke')",
        )
        .db()?;
    for row in st.query_map([after], |r| r.get::<_, Vec<u8>>(0)).db()? {
        let Ok(e) = decode_entry(&row.db()?) else { continue };
        match e.body {
            EntryBody::Release(r) => {
                for f in &r.files {
                    unused.remove(&f.blob);
                    if f.role == FileRole::Tags {
                        tags.push(f.blob);
                    }
                }
            }
            EntryBody::Profile(p) => {
                if let Some(a) = p.avatar {
                    unused.remove(&a);
                }
            }
            EntryBody::Revoke(r) => {
                if let Some(b) = r.keep_blob {
                    unused.remove(&b);
                }
            }
            _ => {}
        }
        if unused.is_empty() {
            return Ok(());
        }
    }
    drop(st);
    tags.sort();
    tags.dedup();
    for t in tags {
        drop_pictures(conn, unused, &t)?;
        if unused.is_empty() {
            break;
        }
    }
    Ok(())
}

/// Takes out of `unused` the pictures of a stored tags snapshot.
fn drop_pictures(conn: &Connection, unused: &mut HashMap<BlobHash, u64>, tags: &BlobHash) -> Result<()> {
    let Some(data) = blobs::get_stored(conn, tags)? else { return Ok(()) };
    if let Ok(snap) = TagsSnapshot::from_cbor(&data) {
        for f in &snap.files {
            for p in &f.pictures {
                unused.remove(&p.blob);
            }
        }
    }
    Ok(())
}
