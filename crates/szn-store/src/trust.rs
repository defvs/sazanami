//! Trust computation (SPEC §6): follows in priority order, the trusted and blocked sets, and quotas.
//!
//! Every identity the node holds counts as followed, first in priority (the main one, then the others in the order
//! added): their `trust` and `block` entries apply, their notes win over every other followed key's, and their records
//! are trusted. Only the main identity's follow list adds more followed keys.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::{EntryId, PublicKey, Result};

use crate::entries::{IN_SYNC_SET, u};
use crate::{Db, Store, b32, get_meta};

/// How the user's node treats an author.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AuthorClass {
    /// The user's main identity.
    Own,
    /// A key the user follows, or another identity of the node.
    Followed,
    /// Trusted by a followed key, not followed.
    Trusted,
    /// Blocked by the user or a followed key.
    Blocked,
    /// None of the above.
    Unknown,
}

/// The trust sets of SPEC §6.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustSets {
    /// The user's main identity, when set.
    pub own: Option<PublicKey>,
    /// Every identity this node holds a device key for, the main one first, whether it can sign or not. They all count
    /// as followed; their feeds are replicated without a quota, announced and never pruned.
    pub local: Vec<PublicKey>,
    /// Followed keys in priority order: the node's identities first (`local`), then the keys the main identity
    /// follows.
    pub followed: Vec<PublicKey>,
    /// `followed` ∪ keys with an active `trust` from a followed key, minus `blocked`.
    pub trusted: HashSet<PublicKey>,
    /// Keys with an active `block` from the user or a followed key, minus keys the user follows.
    pub blocked: HashSet<PublicKey>,
    /// For each trusted key that is not followed, the followed keys whose `trust` entries name it.
    pub trusted_by: HashMap<PublicKey, Vec<PublicKey>>,
    /// For each blocked key, the followed keys (or the user) whose `block` entries name it.
    pub blocked_by: HashMap<PublicKey, Vec<PublicKey>>,
}

impl TrustSets {
    /// The class of an author.
    pub fn class(&self, key: &PublicKey) -> AuthorClass {
        if self.own == Some(*key) {
            AuthorClass::Own
        } else if self.followed.contains(key) {
            AuthorClass::Followed
        } else if self.trusted.contains(key) {
            AuthorClass::Trusted
        } else if self.blocked.contains(key) {
            AuthorClass::Blocked
        } else {
            AuthorClass::Unknown
        }
    }

    /// Whether `key` is one of this node's identities.
    pub fn is_local(&self, key: &PublicKey) -> bool {
        self.local.contains(key)
    }

    /// Whether records by `key` count (the user, followed or trusted).
    pub fn is_trusted(&self, key: &PublicKey) -> bool {
        self.trusted.contains(key)
    }

    /// The position of a followed key in the priority order (0 is the main identity).
    pub fn priority(&self, key: &PublicKey) -> Option<usize> {
        self.followed.iter().position(|k| k == key)
    }
}

/// Register kinds in the `registers` table.
pub(crate) const TRUST: i64 = 0;
pub(crate) const BLOCK: i64 = 1;

/// SQL condition on a table aliased `t` with `id` and `author` columns: no valid retract of the entry by its author.
pub(crate) fn not_retracted(t: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM retracts x JOIN entries xe ON xe.rowid = x.entry
                     WHERE x.target = {t}.id AND xe.author = {t}.author)"
    )
}

/// The keys `author` has an active `trust` (kind 0) or `block` (kind 1) for: per register key, the valid,
/// non-retracted entry with the highest `(ts, entry_id)`, and whether it is a trust/block rather than an
/// untrust/unblock (SPEC §5 Clocks).
pub(crate) fn active(conn: &Connection, author: &PublicKey, kind: i64) -> Result<Vec<PublicKey>> {
    let mut st = conn
        .prepare_cached(&format!(
            "SELECT r.key, r.on_, r.ts, r.id FROM registers r WHERE r.author = ?1 AND r.kind = ?2 AND {}",
            not_retracted("r")
        ))
        .db()?;
    let rows = st
        .query_map(params![author.0, kind], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?, r.get::<_, Vec<u8>>(3)?))
        })
        .db()?;
    let mut latest: HashMap<[u8; 32], ((u64, EntryId), bool)> = HashMap::new();
    for row in rows {
        let (key, on, ts, id) = row.db()?;
        let order = (u(ts), EntryId(b32(&id)?));
        let e = latest.entry(b32(&key)?).or_insert((order, on));
        if order > e.0 {
            *e = (order, on);
        }
    }
    let mut keys: Vec<PublicKey> = latest.into_iter().filter(|(_, (_, on))| *on).map(|(k, _)| PublicKey(k)).collect();
    keys.sort();
    Ok(keys)
}

pub(crate) fn follows(conn: &Connection) -> Result<Vec<PublicKey>> {
    let mut st = conn.prepare_cached("SELECT key FROM follows ORDER BY priority").db()?;
    let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
    rows.map(|k| Ok(PublicKey(b32(&k.db()?)?))).collect()
}

pub(crate) fn own(conn: &Connection) -> Result<Option<PublicKey>> {
    get_meta(conn, "identity")?.map(|v| b32(&v).map(PublicKey)).transpose()
}

/// This node's identities: the main one first, then the others in the order added.
pub(crate) fn local(conn: &Connection) -> Result<Vec<PublicKey>> {
    let own = own(conn)?;
    let mut st = conn.prepare_cached("SELECT key FROM identities ORDER BY added").db()?;
    let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
    let mut out: Vec<PublicKey> = own.into_iter().collect();
    for k in rows {
        let k = PublicKey(b32(&k.db()?)?);
        if !out.contains(&k) {
            out.push(k);
        }
    }
    Ok(out)
}

/// The trust sets from the node's identities, the follows and the active `trust` and `block` entries.
pub(crate) fn sets(conn: &Connection) -> Result<TrustSets> {
    let own = own(conn)?;
    let local = local(conn)?;
    let mut followed = local.clone();
    for k in follows(conn)? {
        if !followed.contains(&k) {
            followed.push(k);
        }
    }
    let followed_set: HashSet<PublicKey> = followed.iter().copied().collect();
    let mut blocked_by: HashMap<PublicKey, Vec<PublicKey>> = HashMap::new();
    let mut trusted_by: HashMap<PublicKey, Vec<PublicKey>> = HashMap::new();
    for f in &followed {
        for k in active(conn, f, BLOCK)? {
            if !followed_set.contains(&k) {
                blocked_by.entry(k).or_default().push(*f);
            }
        }
        for k in active(conn, f, TRUST)? {
            if !followed_set.contains(&k) {
                trusted_by.entry(k).or_default().push(*f);
            }
        }
    }
    let blocked: HashSet<PublicKey> = blocked_by.keys().copied().collect();
    trusted_by.retain(|k, _| !blocked.contains(k));
    let trusted = followed_set.iter().chain(trusted_by.keys()).copied().collect();
    Ok(TrustSets { own, local, followed, trusted, blocked, trusted_by, blocked_by })
}

/// A replicated author's quota (SPEC §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Quota {
    /// Entries in the reconciliation set.
    pub entries: u64,
    /// Bytes of the stored small blobs those entries reference.
    pub blob_bytes: u64,
    /// Entries whose `ts` falls on one UTC day.
    pub per_day: u64,
}

/// The quota of a followed key.
pub const FOLLOWED_QUOTA: Quota = Quota { entries: 200_000, blob_bytes: 1_000_000_000, per_day: 20_000 };
/// The quota of a key trusted but not followed.
pub const TRUSTED_QUOTA: Quota = Quota { entries: 20_000, blob_bytes: 100_000_000, per_day: 2_000 };

/// What a replicated author uses of their quota.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaUse {
    /// The author.
    pub author: PublicKey,
    /// Own, followed or trusted.
    pub class: AuthorClass,
    /// Entries in the reconciliation set.
    pub entries: u64,
    /// Bytes of the stored small blobs they reference.
    pub blob_bytes: u64,
    /// The most entries on one UTC day (by `ts`).
    pub busiest_day: u64,
    /// `None` for the user's identities (no limit).
    pub quota: Option<Quota>,
}

impl QuotaUse {
    /// At or over one of the limits: the node stops syncing the author, keeps what it holds and shows a warning.
    pub fn full(&self) -> bool {
        self.quota.is_some_and(|q| {
            self.entries >= q.entries || self.blob_bytes >= q.blob_bytes || self.busiest_day >= q.per_day
        })
    }
}

fn quota_use(conn: &Connection, author: &PublicKey, class: AuthorClass, local: bool) -> Result<QuotaUse> {
    let entries: i64 = conn
        .prepare_cached(&format!("SELECT count(*) FROM entries WHERE author = ?1 AND {IN_SYNC_SET}"))
        .db()?
        .query_row([author.0], |r| r.get(0))
        .db()?;
    let busiest: Option<i64> = conn
        .prepare_cached(&format!(
            "SELECT count(*) AS n FROM entries WHERE author = ?1 AND {IN_SYNC_SET} AND ts >= 0
             GROUP BY ts / 86400000 ORDER BY n DESC LIMIT 1"
        ))
        .db()?
        .query_row([author.0], |r| r.get(0))
        .optional()
        .db()?;
    let bytes: i64 = conn
        .prepare_cached(
            "SELECT coalesce(sum(b.size), 0) FROM blobs b WHERE b.hash IN (
                 SELECT s.blob FROM small_blobs s JOIN entries e ON e.rowid = s.entry WHERE e.author = ?1)",
        )
        .db()?
        .query_row([author.0], |r| r.get(0))
        .db()?;
    let quota = match class {
        _ if local => None,
        AuthorClass::Own => None,
        AuthorClass::Followed => Some(FOLLOWED_QUOTA),
        _ => Some(TRUSTED_QUOTA),
    };
    Ok(QuotaUse {
        author: *author,
        class,
        entries: u(entries),
        blob_bytes: u(bytes),
        busiest_day: busiest.map(u).unwrap_or(0),
        quota,
    })
}

impl Store {
    /// The keys the main identity follows, in priority order (the node's identities are not listed; they always come
    /// first).
    pub fn follows(&self) -> Result<Vec<PublicKey>> {
        follows(&self.lock().conn)
    }

    /// Replaces the followed keys, highest priority first.
    pub fn set_follows(&self, keys: &[PublicKey]) -> Result<()> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        tx.execute("DELETE FROM follows", []).db()?;
        let mut seen = HashSet::new();
        for (n, k) in keys.iter().filter(|k| seen.insert(**k)).enumerate() {
            tx.execute("INSERT INTO follows (key, priority) VALUES (?1, ?2)", params![k.0, n as i64]).db()?;
        }
        tx.commit().db()
    }

    /// Follows a key, last in priority; no change if already followed.
    pub fn follow(&self, key: &PublicKey) -> Result<()> {
        let g = self.lock();
        g.conn
            .execute(
                "INSERT OR IGNORE INTO follows (key, priority)
                 VALUES (?1, (SELECT coalesce(max(priority), -1) + 1 FROM follows))",
                [key.0],
            )
            .db()?;
        Ok(())
    }

    /// Stops following a key.
    pub fn unfollow(&self, key: &PublicKey) -> Result<()> {
        self.lock().conn.execute("DELETE FROM follows WHERE key = ?1", [key.0]).db().map(|_| ())
    }

    /// The trust sets now.
    pub fn trust_sets(&self) -> Result<TrustSets> {
        let g = self.fresh()?;
        sets(&g.conn)
    }

    /// The replicated authors (followed keys in priority order, the node's identities first, then other trusted keys
    /// by key) with what they use of their quotas.
    pub fn replicated(&self) -> Result<Vec<QuotaUse>> {
        let g = self.fresh()?;
        let t = sets(&g.conn)?;
        let mut others: Vec<PublicKey> = t.trusted.iter().filter(|k| !t.followed.contains(k)).copied().collect();
        others.sort();
        t.followed.iter().chain(&others).map(|k| quota_use(&g.conn, k, t.class(k), t.is_local(k))).collect()
    }

    /// The authors to sync now: the replicated authors that are not at or over a quota.
    pub fn sync_authors(&self) -> Result<Vec<PublicKey>> {
        Ok(self.replicated()?.into_iter().filter(|q| !q.full()).map(|q| q.author).collect())
    }
}
