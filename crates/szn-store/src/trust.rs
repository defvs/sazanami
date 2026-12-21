//! Trust computation (SPEC §6): follows in priority order, the trusted and blocked sets, and quotas.
//!
//! Every identity the node holds counts as followed, first in priority (the main one, then the others in the order
//! added): their `trust` and `block` entries apply, their notes win over every other followed key's, and their records
//! are trusted. Only the main identity's follow list adds more followed keys.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::{EntryId, PublicKey, Result};

use crate::entries::{HELD, PENDING, u};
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

/// SQL condition on a table aliased `t` with an `entry` column (the entry's rowid): the entry is public, or of a
/// private group its author is a member of (SPEC §13, validity 6).
pub(crate) fn counts_in_group(t: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM entries ge WHERE ge.rowid = {t}.entry AND ge.grp IS NOT NULL
                     AND NOT EXISTS (SELECT 1 FROM group_members gm WHERE gm.grp = ge.grp AND gm.key = ge.author))"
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
    /// Entries held (in the reconciliation set, pending, or signed by a revoked device).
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

/// The largest limit the user can set (bytes of small blobs).
pub const MAX_LIMIT: u64 = i64::MAX as u64;

/// From this share of a limit on (in percent), the node warns that the author is near it.
pub const WARN_PERCENT: u64 = 80;

/// Most `device` and `revoke` entries the node takes from one author with a quota (SPEC §6).
pub const MAX_KEY_ENTRIES: u64 = 1_000;

/// Most entries of one replicated author the node holds or records while their signer is unknown or revoked, or
/// that broke a validity rule (SPEC §6 "Pending entries"): anyone can sign those in any author's name.
pub const MAX_PENDING: u64 = 1_000;
/// Most bytes of such entries the node keeps for one replicated author.
pub const MAX_PENDING_BYTES: u64 = 4 << 20;

impl Quota {
    /// The quota of an author whose limit the user set to `bytes` of small blobs: the entry and per-day limits scale
    /// with it as in the default quotas, one entry per 5,000 bytes and one entry a day per 50,000 bytes (SPEC §6).
    pub fn of_bytes(bytes: u64) -> Quota {
        Quota { entries: bytes.div_ceil(5_000), blob_bytes: bytes, per_day: bytes.div_ceil(50_000) }
    }
}

/// How close an author is to its quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum QuotaLevel {
    /// Under 80 % of every limit, or no quota.
    Ok,
    /// At 80 % of the entry or blob limit or more, under every limit.
    Near,
    /// At or over a limit.
    Over,
}

/// One of the three limits of a quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuotaMeasure {
    /// Entries held.
    Entries,
    /// Bytes of small blobs.
    BlobBytes,
    /// Entries on the busiest UTC day.
    PerDay,
}

/// What the node syncs of a replicated author (SPEC §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyncScope {
    /// Every entry: no quota, or under it.
    All,
    /// Control entries only ([`szn_model::validity::CONTROL_TYPES`]): at or over the quota, under twice its entry and
    /// blob limits.
    Control,
    /// `device` and `revoke` entries only: at twice the entry or blob limit or more.
    Keys,
}

/// What a replicated author uses of their quota.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaUse {
    /// The author.
    pub author: PublicKey,
    /// Own, followed or trusted.
    pub class: AuthorClass,
    /// Entries held: in the reconciliation set, pending (§5), or signed by a revoked device (their bytes are kept).
    pub entries: u64,
    /// Bytes of the stored small blobs they reference.
    pub blob_bytes: u64,
    /// The most entries held on one UTC day (by `ts`).
    pub busiest_day: u64,
    /// Entries held or recorded whose signer is unknown or revoked, or that broke a validity rule: at most
    /// [`MAX_PENDING`] (statuses 3 to 6 of the store).
    pub pending: u64,
    /// The bytes of those held, at most [`MAX_PENDING_BYTES`].
    pub pending_bytes: u64,
    /// `device` and `revoke` entries signed by the author's root key that the node holds or has recorded as invalid
    /// (rule 3: no other key can add to them).
    pub key_entries: u64,
    /// The quota in force: `None` for the user's identities (no limit).
    pub quota: Option<Quota>,
    /// The quota of the author's class, `None` for the user's identities.
    pub default: Option<Quota>,
    /// The limit the user set for this author (bytes of small blobs), when set; `quota` is then
    /// [`Quota::of_bytes`] of it.
    pub limit: Option<u64>,
    /// For a key trusted and not followed, the budget it shares with the other keys charged to the same followed
    /// author (SPEC §6 "Trusted keys share"); `None` for the others.
    pub pool: Option<PoolUse>,
}

/// What the trusted keys charged to one followed author use together of the budget they share (SPEC §6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolUse {
    /// The followed author they are charged to: for each key, the first followed key in the priority order whose
    /// `trust` names it.
    pub by: PublicKey,
    /// How many keys share it.
    pub keys: u64,
    /// Their entries held, together.
    pub entries: u64,
    /// The bytes of the stored small blobs they reference, together.
    pub blob_bytes: u64,
    /// The budget: the entry and small-blob limits of the quota in force of `by` (there is no shared per-day limit).
    pub quota: Quota,
}

impl PoolUse {
    /// How close the keys are to the budget, together.
    pub fn level(&self) -> QuotaLevel {
        level_of(self.entries, self.blob_bytes, None, &self.quota)
    }

    /// The measure closest to the budget, with what is used and the budget.
    pub fn measure(&self) -> (QuotaMeasure, u64, u64) {
        closest(self.entries, self.blob_bytes, &self.quota)
    }

    /// Whether the keys hold twice the budget or more (they then sync only `device` and `revoke`).
    fn twice(&self) -> bool {
        self.entries >= self.quota.entries.saturating_mul(2)
            || self.blob_bytes >= self.quota.blob_bytes.saturating_mul(2)
    }
}

/// The level of a use against a quota; the per-day limit counts only once reached.
fn level_of(entries: u64, blob_bytes: u64, busiest_day: Option<u64>, q: &Quota) -> QuotaLevel {
    if entries >= q.entries || blob_bytes >= q.blob_bytes || busiest_day.is_some_and(|d| d >= q.per_day) {
        return QuotaLevel::Over;
    }
    let near = |used: u64, of: u64| u128::from(used) * 100 >= u128::from(of) * u128::from(WARN_PERCENT);
    if near(entries, q.entries) || near(blob_bytes, q.blob_bytes) { QuotaLevel::Near } else { QuotaLevel::Ok }
}

/// The entry or blob measure closest to its limit (blob bytes on a tie).
fn closest(entries: u64, blob_bytes: u64, q: &Quota) -> (QuotaMeasure, u64, u64) {
    let (e, b) = ((QuotaMeasure::Entries, entries, q.entries), (QuotaMeasure::BlobBytes, blob_bytes, q.blob_bytes));
    if above(e.1, e.2.max(1), b.1, b.2.max(1)) { e } else { b }
}

/// Whether `a / b > c / d` (with `b`, `d` > 0).
fn above(a: u64, b: u64, c: u64, d: u64) -> bool {
    u128::from(a) * u128::from(d) > u128::from(c) * u128::from(b)
}

impl QuotaUse {
    /// At or over one of the limits, or the budget it shares: the node syncs only the author's control entries,
    /// keeps what it holds and shows a warning.
    pub fn full(&self) -> bool {
        self.level() == QuotaLevel::Over
    }

    /// How close the author is to its quota, or to the budget it shares if that is closer. The per-day limit counts
    /// only once reached.
    pub fn level(&self) -> QuotaLevel {
        let Some(q) = self.quota else { return QuotaLevel::Ok };
        let own = level_of(self.entries, self.blob_bytes, Some(self.busiest_day), &q);
        self.pool.as_ref().map_or(own, |p| own.max(p.level()))
    }

    /// Whether [`QuotaUse::measure`] shows the shared budget: the author shares one and the budget is what the
    /// warning is about (at a higher level than its own quota, or both near and the budget closer).
    pub fn shared(&self) -> bool {
        let (Some(q), Some(p)) = (self.quota, &self.pool) else { return false };
        let own = level_of(self.entries, self.blob_bytes, Some(self.busiest_day), &q);
        let (_, pu, po) = p.measure();
        let (_, ou, oo) = closest(self.entries, self.blob_bytes, &q);
        match p.level().cmp(&own) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => own == QuotaLevel::Near && above(pu, po.max(1), ou, oo.max(1)),
        }
    }

    /// The measure to show, with what is used and the limit: the entry or blob limit, whichever the author is
    /// closest to (blob bytes on a tie), or the per-day limit when that is the only one reached; for a key that shares
    /// a budget and is closer to it ([`QuotaUse::shared`]), the budget's. `None` without a quota.
    pub fn measure(&self) -> Option<(QuotaMeasure, u64, u64)> {
        let q = self.quota?;
        if self.shared() {
            return self.pool.as_ref().map(PoolUse::measure);
        }
        let closest = closest(self.entries, self.blob_bytes, &q);
        if closest.1 < closest.2 && self.busiest_day >= q.per_day {
            return Some((QuotaMeasure::PerDay, self.busiest_day, q.per_day));
        }
        Some(closest)
    }

    /// What the node syncs of this author now.
    pub fn scope(&self) -> SyncScope {
        match self.quota {
            Some(q) if self.full() => {
                if self.entries < q.entries.saturating_mul(2)
                    && self.blob_bytes < q.blob_bytes.saturating_mul(2)
                    && !self.pool.as_ref().is_some_and(PoolUse::twice)
                {
                    SyncScope::Control
                } else {
                    SyncScope::Keys
                }
            }
            _ => SyncScope::All,
        }
    }
}

fn count(conn: &Connection, sql: &str, author: &PublicKey) -> Result<u64> {
    let n: Option<i64> = conn.prepare_cached(sql).db()?.query_row([author.0], |r| r.get(0)).optional().db()?;
    Ok(n.map(u).unwrap_or(0))
}

fn quota_use(
    conn: &Connection,
    author: &PublicKey,
    class: AuthorClass,
    local: bool,
    limit: Option<u64>,
) -> Result<QuotaUse> {
    let entries = count(conn, &format!("SELECT count(*) FROM entries WHERE author = ?1 AND {HELD}"), author)?;
    let busiest_day = count(
        conn,
        &format!(
            "SELECT count(*) AS n FROM entries WHERE author = ?1 AND {HELD} AND ts >= 0
             GROUP BY ts / 86400000 ORDER BY n DESC LIMIT 1"
        ),
        author,
    )?;
    let pending = count(conn, &format!("SELECT count(*) FROM entries WHERE author = ?1 AND {PENDING}"), author)?;
    let pending_bytes = count(
        conn,
        &format!("SELECT coalesce(sum(length(bytes)), 0) FROM entries WHERE author = ?1 AND {PENDING}"),
        author,
    )?;
    let blob_bytes = count(
        conn,
        "SELECT coalesce(sum(b.size), 0) FROM blobs b WHERE b.hash IN (
             SELECT s.blob FROM small_blobs s JOIN entries e ON e.rowid = s.entry WHERE e.author = ?1)",
        author,
    )?;
    let key_entries = count(
        conn,
        "SELECT count(*) FROM entries WHERE author = ?1 AND signer = author AND type IN ('device', 'revoke')",
        author,
    )?;
    let default = match class {
        _ if local => None,
        AuthorClass::Own => None,
        AuthorClass::Followed => Some(FOLLOWED_QUOTA),
        _ => Some(TRUSTED_QUOTA),
    };
    let limit = default.and(limit);
    Ok(QuotaUse {
        author: *author,
        class,
        entries,
        blob_bytes,
        busiest_day,
        pending,
        pending_bytes,
        key_entries,
        quota: limit.map(Quota::of_bytes).or(default),
        default,
        limit,
        pool: None,
    })
}

/// The followed author a trusted key is charged to, if it shares a budget: a key trusted and not followed, with no
/// limit set by the user, whose first truster in the priority order is not one of the node's identities (a key the
/// user trusts keeps its own quota, as one with a limit set does).
fn pooled_by(t: &TrustSets, lim: &HashMap<PublicKey, u64>, key: &PublicKey) -> Option<PublicKey> {
    if lim.contains_key(key) {
        return None;
    }
    // `trusted_by` holds no followed key.
    let first = *t.trusted_by.get(key)?.first()?;
    (!t.is_local(&first)).then_some(first)
}

/// The quota in force of a followed author that is not one of the node's identities.
fn followed_quota(lim: &HashMap<PublicKey, u64>, key: &PublicKey) -> Quota {
    lim.get(key).copied().map_or(FOLLOWED_QUOTA, Quota::of_bytes)
}

/// Fills in the shared budget of each trusted key in `uses` from the uses of the keys charged with it, all of which
/// `uses` must hold.
fn fill_pools(t: &TrustSets, lim: &HashMap<PublicKey, u64>, uses: &mut [QuotaUse]) {
    let mut pools: HashMap<PublicKey, PoolUse> = HashMap::new();
    for u in uses.iter() {
        if let Some(by) = pooled_by(t, lim, &u.author) {
            let p = pools.entry(by).or_insert_with(|| PoolUse {
                by,
                keys: 0,
                entries: 0,
                blob_bytes: 0,
                quota: followed_quota(lim, &by),
            });
            p.keys += 1;
            p.entries += u.entries;
            p.blob_bytes += u.blob_bytes;
        }
    }
    for u in uses.iter_mut() {
        u.pool = pooled_by(t, lim, &u.author).and_then(|by| pools.get(&by).cloned());
    }
}

fn limits(conn: &Connection) -> Result<HashMap<PublicKey, u64>> {
    let mut st = conn.prepare_cached("SELECT key, bytes FROM author_limits").db()?;
    let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))).db()?;
    let mut out = HashMap::new();
    for row in rows {
        let (k, n) = row.db()?;
        out.insert(PublicKey(b32(&k)?), u(n));
    }
    Ok(out)
}

fn limit(conn: &Connection, key: &PublicKey) -> Result<Option<u64>> {
    let n: Option<i64> = conn
        .prepare_cached("SELECT bytes FROM author_limits WHERE key = ?1")
        .db()?
        .query_row([key.0], |r| r.get(0))
        .optional()
        .db()?;
    Ok(n.map(u))
}

impl Store {
    /// The keys the main identity follows, in priority order (the node's identities are not listed; they always come
    /// first).
    pub fn follows(&self) -> Result<Vec<PublicKey>> {
        follows(&*self.reader()?)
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
        let g = self.reader_fresh()?;
        sets(&g)
    }

    /// The replicated authors (followed keys in priority order, the node's identities first, then other trusted keys
    /// by key) with what they use of their quotas.
    pub fn replicated(&self) -> Result<Vec<QuotaUse>> {
        let g = self.reader_fresh()?;
        let t = sets(&g)?;
        let lim = limits(&g)?;
        let mut others: Vec<PublicKey> = t.trusted.iter().filter(|k| !t.followed.contains(k)).copied().collect();
        others.sort();
        let mut uses = t
            .followed
            .iter()
            .chain(&others)
            .map(|k| quota_use(&g, k, t.class(k), t.is_local(k), lim.get(k).copied()))
            .collect::<Result<Vec<_>>>()?;
        fill_pools(&t, &lim, &mut uses);
        Ok(uses)
    }

    /// What one author uses of their quota, if the node replicates the author.
    pub fn quota_use(&self, key: &PublicKey) -> Result<Option<QuotaUse>> {
        let g = self.reader_fresh()?;
        let t = sets(&g)?;
        if !t.followed.contains(key) && !t.trusted.contains(key) {
            return Ok(None);
        }
        let lim = limits(&g)?;
        let Some(by) = pooled_by(&t, &lim, key) else {
            return quota_use(&g, key, t.class(key), t.is_local(key), lim.get(key).copied()).map(Some);
        };
        // The keys charged with it, itself among them.
        let mut keys: Vec<PublicKey> =
            t.trusted_by.keys().filter(|k| pooled_by(&t, &lim, k) == Some(by)).copied().collect();
        keys.sort();
        let mut uses = keys
            .iter()
            .map(|k| quota_use(&g, k, t.class(k), t.is_local(k), lim.get(k).copied()))
            .collect::<Result<Vec<_>>>()?;
        fill_pools(&t, &lim, &mut uses);
        Ok(uses.into_iter().find(|u| u.author == *key))
    }

    /// The entries held of an author on each UTC day by `ts`, as [`QuotaUse::busiest_day`] counts them: by day number
    /// (`ts / 86,400,000`), the days with none left out.
    pub fn held_per_day(&self, author: &PublicKey) -> Result<HashMap<u64, u64>> {
        let g = self.reader()?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT ts / 86400000, count(*) FROM entries WHERE author = ?1 AND {HELD} AND ts >= 0
                 GROUP BY ts / 86400000"
            ))
            .db()?;
        let rows = st.query_map([author.0], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).db()?;
        let mut out = HashMap::new();
        for row in rows {
            let (day, n) = row.db()?;
            out.insert(u(day), u(n));
        }
        Ok(out)
    }

    /// The replicated authors not at or over a quota: those whose every entry is synced ([`SyncScope::All`]).
    pub fn sync_authors(&self) -> Result<Vec<PublicKey>> {
        Ok(self.replicated()?.into_iter().filter(|q| !q.full()).map(|q| q.author).collect())
    }

    /// The limit the user set for an author (bytes of small blobs), if any.
    pub fn limit(&self, key: &PublicKey) -> Result<Option<u64>> {
        limit(&*self.reader()?, key)
    }

    /// Sets the user's limit for an author, in bytes of small blobs (at most [`MAX_LIMIT`]; the entry and per-day
    /// limits scale with it, [`Quota::of_bytes`]), or puts back the default (`None`). It applies while the author is
    /// followed or trusted, and not to the node's identities.
    pub fn set_limit(&self, key: &PublicKey, bytes: Option<u64>) -> Result<()> {
        let g = self.lock();
        match bytes {
            Some(n) => g
                .conn
                .execute(
                    "INSERT INTO author_limits (key, bytes) VALUES (?1, ?2)
                     ON CONFLICT (key) DO UPDATE SET bytes = excluded.bytes",
                    params![key.0, n.min(MAX_LIMIT) as i64],
                )
                .db()?,
            None => g.conn.execute("DELETE FROM author_limits WHERE key = ?1", [key.0]).db()?,
        };
        Ok(())
    }
}
