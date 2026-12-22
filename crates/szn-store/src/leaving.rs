//! Leaving the replicated feeds (SPEC §6): once the node no longer replicates an author (unfollowed, untrusted,
//! blocked, or no longer trusted by a key the user follows), it drops the author's feed at once. It keeps what the user
//! acted on: the author's records the user downloaded ([`Store::keep`]) or holds a track of (in a library folder or
//! the download store), with what they need to stay valid and named: the author's `device` and `revoke` entries, its
//! active profile, and its retracts of those records. Entries stored while their author was not replicated are the
//! unknown-author cache (SPEC §9, [`crate::cache`]) and follow its own rules. Stored blobs that nothing references any
//! more go with the daily sweep ([`Store::sweep_blobs`]); library files are never touched.
//!
//! [`replicated`] is the one place that says whose entries stay: the cache's prune asks it too. It includes the
//! members of the private groups the node is in (SPEC §13), whom the user need not follow. Group entries are not part
//! of the feed that leaving drops: a removed member's stay (SPEC §13 validity 6), with its `device` and `revoke`
//! entries as cached ones, while the rest of its feed goes as anyone's; a group's entries go when the node leaves it.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};
use szn_model::{PublicKey, Result};

use crate::cache::delete_entry;
use crate::trust::{TrustSets, not_retracted, sets};
use crate::{Db, Inner, Store, b32};

/// What [`Store::drop_unreplicated`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Left {
    /// Authors whose feeds were dropped.
    pub authors: u64,
    /// Entry IDs forgotten (held entries and recorded invalid IDs).
    pub entries: u64,
    /// Entries kept: the records the user acted on and what they need.
    pub kept: u64,
    /// Cached entries moved into the feeds of authors now replicated.
    pub joined: u64,
}

/// The authors whose feeds the node keeps: the replicated authors of SPEC §6 (the node's identities, the keys the user
/// follows and the keys they trust), and the members of every private group the node is in or was in (SPEC §13).
/// Every rule that drops entries because their author is not replicated (leaving the feeds, the unknown-author cache)
/// reads this set. A removed member is not in it: its group entries stay all the same (§13 validity 6, [`drop_feed`]),
/// but its public feed goes once the user no longer follows or trusts it.
pub(crate) fn replicated(conn: &Connection) -> Result<HashSet<PublicKey>> {
    let t: TrustSets = sets(conn)?;
    let mut keep: HashSet<PublicKey> = t.trusted.iter().chain(&t.local).copied().collect();
    let mut st =
        conn.prepare_cached("SELECT DISTINCT m.key FROM group_members m JOIN my_groups g ON g.id = m.grp").db()?;
    for k in st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()? {
        keep.insert(PublicKey(b32(&k.db()?)?));
    }
    Ok(keep)
}

/// The distinct authors that `sql` (`SELECT author FROM entries WHERE ... author > ?1 ORDER BY author LIMIT 1`)
/// walks, one index seek each.
fn authors(conn: &Connection, sql: &str) -> Result<Vec<PublicKey>> {
    let mut st = conn.prepare(sql).db()?;
    let mut out = Vec::new();
    let mut after: Vec<u8> = Vec::new();
    while let Some(a) = st.query_row([&after], |r| r.get::<_, Vec<u8>>(0)).optional().db()? {
        out.push(PublicKey(b32(&a)?));
        after = a;
    }
    Ok(out)
}

fn rowids(conn: &Connection, sql: &str, author: &PublicKey) -> Result<Vec<i64>> {
    conn.prepare_cached(sql).db()?.query_map([author.0], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()
}

fn mark_kept(conn: &Connection, rows: &[i64]) -> Result<u64> {
    let mut st = conn.prepare_cached("UPDATE entries SET kept = 1 WHERE rowid = ?1 AND kept = 0").db()?;
    let mut n = 0;
    for r in rows {
        n += st.execute([r]).db()? as u64;
    }
    Ok(n)
}

/// The entries of an author ([`FEED`] `AND author = ?1`) that leaving the feeds drops but for what the user acted on:
/// its public feed. Group entries stay while the node is in their group, a removed member's included (SPEC §13
/// validity 6: they count again if the identity is admitted again).
const FEED: &str = "cached = 0 AND kept = 0 AND grp IS NULL";

/// Drops the feed of an author the node no longer replicates, but for what the user acted on and its group entries.
/// Returns the entries forgotten and those newly kept.
fn drop_feed(conn: &Connection, author: &PublicKey) -> Result<(u64, u64)> {
    // The records the user holds a track of.
    let held = rowids(
        conn,
        "SELECT r.entry FROM records r JOIN entries e ON e.rowid = r.entry
         WHERE e.author = ?1 AND e.cached = 0 AND e.kept = 0 AND e.grp IS NULL
           AND EXISTS (SELECT 1 FROM record_tracks t WHERE t.entry = r.entry
                       AND (EXISTS (SELECT 1 FROM track_locations l WHERE l.pcm_id = t.pcm_id)
                            OR EXISTS (SELECT 1 FROM held_tracks h WHERE h.pcm_id = t.pcm_id)))",
        author,
    )?;
    let mut kept = mark_kept(conn, &held)?;
    let acted: bool =
        conn.prepare_cached("SELECT 1 FROM entries WHERE author = ?1 AND kept = 1").db()?.exists([author.0]).db()?;
    if acted {
        // What the kept entries need: the keys that sign them, the name shown with them, and the retracts that hide
        // some of them still.
        let mut need = rowids(
            conn,
            "SELECT rowid FROM entries WHERE author = ?1 AND kept = 0 AND bytes IS NOT NULL
               AND v = 1 AND type IN ('device', 'revoke')",
            author,
        )?;
        need.extend(rowids(
            conn,
            &format!(
                "SELECT r.entry FROM registers r WHERE r.author = ?1 AND r.kind = 2 AND {}
                 ORDER BY r.ts DESC, r.id DESC LIMIT 1",
                not_retracted("r")
            ),
            author,
        )?);
        need.extend(rowids(
            conn,
            "SELECT x.entry FROM retracts x JOIN entries xe ON xe.rowid = x.entry JOIN entries t ON t.id = x.target
             WHERE xe.author = ?1 AND t.author = ?1 AND t.kept = 1",
            author,
        )?);
        kept += mark_kept(conn, &need)?;
    } else {
        // The author's cached entries and group entries, if any, keep the keys that sign them, as cached entries: the
        // cache keeps an author's key entries while anything else of theirs is held.
        conn.prepare_cached(
            "UPDATE entries SET cached = 1 WHERE author = ?1 AND cached = 0 AND kept = 0 AND bytes IS NOT NULL
               AND v = 1 AND type IN ('device', 'revoke')
               AND EXISTS (SELECT 1 FROM entries c WHERE c.author = ?1 AND (c.cached = 1 OR c.grp IS NOT NULL)
                           AND NOT (c.v = 1 AND c.type IN ('device', 'revoke')))",
        )
        .db()?
        .execute([author.0])
        .db()?;
    }
    let gone = rowids(conn, &format!("SELECT rowid FROM entries WHERE author = ?1 AND {FEED}"), author)?;
    let mut freed = HashSet::new();
    for r in &gone {
        delete_entry(conn, *r, &mut freed)?;
    }
    Ok((gone.len() as u64, kept))
}

impl Store {
    /// Drops the feeds of the authors the node no longer replicates, but for what the user acted on (see the module
    /// documentation and SPEC §6 "Leaving the replicated feeds"), and moves the cached entries of authors now
    /// replicated into their feeds. Call it after anything that can change the trust sets (a follow or unfollow, a
    /// trust, untrust, block or unblock, a sync round that brought a followed key's), and at start, for feeds left
    /// while the daemon was stopped or before this rule. The node's identities are always replicated.
    pub fn drop_unreplicated(&self) -> Result<Left> {
        let mut g = self.fresh()?;
        let Inner { conn, keys } = &mut *g;
        let tx = conn.unchecked_transaction().db()?;
        let feeds = replicated(&tx)?;
        let mut out = Left::default();
        for a in authors(&tx, "SELECT author FROM entries WHERE cached = 1 AND author > ?1 ORDER BY author LIMIT 1")? {
            if feeds.contains(&a) {
                out.joined += tx
                    .prepare_cached("UPDATE entries SET cached = 0 WHERE author = ?1 AND cached = 1")
                    .db()?
                    .execute([a.0])
                    .db()? as u64;
            }
        }
        let mut left = Vec::new();
        for a in authors(&tx, "SELECT author FROM entries WHERE author > ?1 ORDER BY author LIMIT 1")? {
            if feeds.contains(&a) {
                continue;
            }
            let fed = tx
                .prepare_cached(&format!("SELECT 1 FROM entries WHERE author = ?1 AND {FEED}"))
                .db()?
                .exists([a.0])
                .db()?;
            if fed {
                let (gone, kept) = drop_feed(&tx, &a)?;
                out.authors += 1;
                out.entries += gone;
                out.kept += kept;
                left.push(a);
            }
        }
        tx.commit().db()?;
        for a in left {
            keys.remove(&a);
        }
        Ok(out)
    }
}
