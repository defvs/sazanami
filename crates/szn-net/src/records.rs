//! The DHT's provider record store on SQLite (SPEC §8), and the node's other small tables (announce times, peer
//! cache), in `<data_dir>/net.sqlite`.
//!
//! Remote provider records do not go through [`kad::store::RecordStore::add_provider`]: Kademlia runs with
//! `StoreInserts::FilterBoth`, and the node passes each inbound `AddProvider` to [`ProviderStore::add_remote`] with
//! the address the provider counts against ([`AddrKey`]: its IPv4 address or IPv6 /64, or its relay's), so that the
//! per-address caps apply. Value records are refused (Sazanami uses provider records only).

use std::borrow::Cow;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use libp2p::kad::store::{self, RecordStore};
use libp2p::kad::{ProviderRecord, Record, RecordKey};
use libp2p::{Multiaddr, PeerId};
use rusqlite::{Connection, OptionalExtension, params};
use szn_model::{Error, Result};

use crate::limits::{
    KEYS_PER_IP, KEYS_PER_PEER, PROVIDER_STALE, PROVIDER_TTL, PROVIDERS_PER_KEY, PROVIDERS_PER_KEY_PER_ADDR,
};
use crate::origin::AddrKey;

/// Unix milliseconds now. Injectable for tests.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0))
}

/// Addresses kept per provider record.
pub const ADDRS_PER_PROVIDER: usize = 8;
/// Longest multiaddr kept, in bytes.
const ADDR_MAX: usize = 256;
/// What one stored record costs against the disk budget besides its key, peer ID, address key and addresses: the row
/// and index overhead.
pub const ROW_OVERHEAD: u64 = 64;

pub(crate) fn db_err(e: rusqlite::Error) -> Error {
    Error::Backend(Box::new(e))
}

/// Opens `net.sqlite` (WAL, busy timeout) and creates the tables.
pub(crate) fn open_db(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).map_err(db_err)?;
    conn.busy_timeout(Duration::from_secs(5)).map_err(db_err)?;
    conn.pragma_update(None, "journal_mode", "WAL").map_err(db_err)?;
    conn.pragma_update(None, "synchronous", "NORMAL").map_err(db_err)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS providers (
            key BLOB NOT NULL,
            peer BLOB NOT NULL,
            ip BLOB,
            addrs BLOB NOT NULL,
            expires_ms INTEGER NOT NULL,
            refreshed_ms INTEGER NOT NULL,
            bytes INTEGER NOT NULL,
            added_ms INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (key, peer)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS providers_expires ON providers (expires_ms);
        CREATE INDEX IF NOT EXISTS providers_peer ON providers (peer);
        CREATE INDEX IF NOT EXISTS providers_ip ON providers (ip);
        CREATE TABLE IF NOT EXISTS provided (
            key BLOB PRIMARY KEY,
            expires_ms INTEGER NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS announced (
            key BLOB PRIMARY KEY,
            last_ms INTEGER NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS peer_cache (
            peer BLOB PRIMARY KEY,
            addrs BLOB NOT NULL,
            seen_ms INTEGER NOT NULL
        ) WITHOUT ROWID;",
    )
    .map_err(db_err)?;
    // Stores made before the per-address rules: `added_ms` (when the record was first stored), and the address key
    // of IPv6 providers (their /64, the first 8 bytes).
    let has_added: bool = conn
        .query_row("SELECT COUNT(*) FROM pragma_table_info('providers') WHERE name = 'added_ms'", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(db_err)?
        > 0;
    if !has_added {
        conn.execute_batch(
            "ALTER TABLE providers ADD COLUMN added_ms INTEGER NOT NULL DEFAULT 0;
             UPDATE providers SET added_ms = refreshed_ms;
             UPDATE providers SET ip = substr(ip, 1, 8) WHERE length(ip) = 16;",
        )
        .map_err(db_err)?;
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS providers_added ON providers (added_ms);").map_err(db_err)?;
    Ok(conn)
}

/// The per-address limits for a record of `key` to count against `from` (`ipb`, its bytes): the refusal when the
/// address already has 10,000 keys, or 2 of the key's providers (not for this machine).
fn addr_caps(tx: &rusqlite::Transaction<'_>, key: &[u8], ipb: &[u8], from: &AddrKey) -> Result<Option<AddOutcome>> {
    let per_ip: i64 =
        tx.query_row("SELECT COUNT(*) FROM providers WHERE ip = ?1", [ipb], |r| r.get(0)).map_err(db_err)?;
    if per_ip as u64 >= KEYS_PER_IP {
        return Ok(Some(AddOutcome::IpCap));
    }
    // Peers on this machine (the local harness and test networks) may hold every place of a key.
    if !from.is_loopback() {
        let here: i64 = tx
            .query_row("SELECT COUNT(*) FROM providers WHERE key = ?1 AND ip = ?2", params![key, ipb], |r| r.get(0))
            .map_err(db_err)?;
        if here as usize >= PROVIDERS_PER_KEY_PER_ADDR {
            return Ok(Some(AddOutcome::KeyAddrCap));
        }
    }
    Ok(None)
}

/// Concatenated length-prefixed multiaddrs.
pub(crate) fn pack_addrs<'a>(addrs: impl IntoIterator<Item = &'a Multiaddr>) -> Vec<u8> {
    let mut out = Vec::new();
    for a in addrs.into_iter().filter(|a| a.len() <= ADDR_MAX).take(ADDRS_PER_PROVIDER) {
        let b = a.to_vec();
        out.extend_from_slice(&(b.len() as u16).to_le_bytes());
        out.extend_from_slice(&b);
    }
    out
}

pub(crate) fn unpack_addrs(mut b: &[u8]) -> Vec<Multiaddr> {
    let mut out = Vec::new();
    while b.len() >= 2 {
        let n = u16::from_le_bytes([b[0], b[1]]) as usize;
        if b.len() < 2 + n {
            break;
        }
        if let Ok(a) = Multiaddr::try_from(b[2..2 + n].to_vec()) {
            out.push(a);
        }
        b = &b[2 + n..];
    }
    out
}

/// What [`ProviderStore::add_remote`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddOutcome {
    /// A new record.
    Added,
    /// The provider's record for that key was renewed.
    Refreshed,
    /// The key was full: the record replaced the provider with the oldest refresh, older than 24 hours.
    Replaced,
    /// Refused: the provider already has 2,000 keys stored here.
    PeerCap,
    /// Refused: the provider's address already has 10,000 keys stored here.
    IpCap,
    /// Refused: the provider's address already has 2 of the key's providers (not for this machine).
    KeyAddrCap,
    /// Refused: the key has 20 providers, all refreshed in the last 24 hours (the older providers are kept).
    KeyFull,
    /// Refused: where the record came from is not known.
    NoOrigin,
    /// Refused: not a 32-byte key.
    BadKey,
}

impl AddOutcome {
    /// Whether the record was refused.
    pub fn refused(self) -> bool {
        !matches!(self, Self::Added | Self::Refreshed | Self::Replaced)
    }
}

/// Counts for tests and status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    /// Remote provider records.
    pub records: u64,
    /// Distinct keys among them.
    pub keys: u64,
    /// Their cost against the budget.
    pub bytes: u64,
    /// Keys this node provides itself.
    pub provided: u64,
    /// Records evicted by the budget since start.
    pub evicted: u64,
    /// Records refused since start (every [`AddOutcome`] but `Added`, `Refreshed` and `Replaced`).
    pub refused: u64,
}

/// The Kademlia record store: provider records only, with the caps and budget of SPEC §8.
pub struct ProviderStore {
    conn: Connection,
    local: PeerId,
    budget: u64,
    clock: Clock,
    bytes: u64,
    evicted: u64,
    refused: u64,
    last_prune_ms: u64,
}

impl ProviderStore {
    /// Opens or creates the store in `path` (`net.sqlite`), for a node with ID `local` and a disk budget of `budget`
    /// bytes.
    pub fn open(path: &Path, local: PeerId, budget: u64, clock: Clock) -> Result<Self> {
        let conn = open_db(path)?;
        let mut s = Self { conn, local, budget, clock, bytes: 0, evicted: 0, refused: 0, last_prune_ms: 0 };
        s.prune();
        s.bytes = s.sum_bytes()?;
        Ok(s)
    }

    /// The database, for the node's other tables.
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// The clock.
    pub(crate) fn clock(&self) -> &Clock {
        &self.clock
    }

    fn sum_bytes(&self) -> Result<u64> {
        self.conn
            .query_row("SELECT COALESCE(SUM(bytes), 0) FROM providers", [], |r| r.get::<_, i64>(0))
            .map(|v| v as u64)
            .map_err(db_err)
    }

    /// The cost of a record against the budget.
    pub fn record_cost(key: &[u8], peer: &PeerId, from: Option<&AddrKey>, addrs: &[u8]) -> u64 {
        ROW_OVERHEAD
            + key.len() as u64
            + peer.to_bytes().len() as u64
            + from.map_or(0, |k| k.to_bytes().len() as u64)
            + addrs.len() as u64
    }

    /// Deletes expired records (at most once a second unless forced by the caller's clock moving).
    pub fn prune(&mut self) -> usize {
        let now = (self.clock)();
        if now < self.last_prune_ms + 1000 && self.last_prune_ms != 0 {
            return 0;
        }
        self.last_prune_ms = now.max(1);
        let gone: i64 = self
            .conn
            .query_row("SELECT COALESCE(SUM(bytes), 0) FROM providers WHERE expires_ms <= ?1", [now as i64], |r| {
                r.get(0)
            })
            .unwrap_or(0);
        let n = self.conn.execute("DELETE FROM providers WHERE expires_ms <= ?1", [now as i64]).unwrap_or(0);
        let _ = self.conn.execute("DELETE FROM provided WHERE expires_ms <= ?1", [now as i64]);
        self.bytes = self.bytes.saturating_sub(gone as u64);
        n
    }

    /// Stores a provider record received from the network (an inbound `AddProvider`) from a provider that counts
    /// against address `from` (its IPv4 address or IPv6 /64, or for a peer reached through a relay, the relay's;
    /// `None`: not known, and the record is refused).
    pub fn add_remote(&mut self, record: &ProviderRecord, from: Option<AddrKey>) -> Result<AddOutcome> {
        let outcome = self.add_remote_inner(record, from);
        if outcome.as_ref().is_ok_and(|o| o.refused()) {
            self.refused += 1;
        }
        outcome
    }

    fn add_remote_inner(&mut self, record: &ProviderRecord, from: Option<AddrKey>) -> Result<AddOutcome> {
        let key = record.key.as_ref();
        if key.len() != 32 {
            return Ok(AddOutcome::BadKey);
        }
        let Some(from) = from else { return Ok(AddOutcome::NoOrigin) };
        self.prune();
        let now = (self.clock)();
        let peer = record.provider.to_bytes();
        let ipb = from.to_bytes();
        let addrs = pack_addrs(&record.addresses);
        let cost = Self::record_cost(key, &record.provider, Some(&from), &addrs);
        let expires = now + PROVIDER_TTL.as_millis() as u64;
        let tx = self.conn.transaction().map_err(db_err)?;
        let old: Option<(i64, Vec<u8>)> = tx
            .query_row("SELECT bytes, ip FROM providers WHERE key = ?1 AND peer = ?2", params![key, peer], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(db_err)?;
        if let Some((old, old_ip)) = old {
            // A refresh from another address moves the record there, within that address's limits.
            if old_ip != ipb
                && let Some(refused) = addr_caps(&tx, key, &ipb, &from)?
            {
                return Ok(refused);
            }
            tx.execute(
                "UPDATE providers SET ip = ?3, addrs = ?4, expires_ms = ?5, refreshed_ms = ?6, bytes = ?7
                 WHERE key = ?1 AND peer = ?2",
                params![key, peer, ipb, addrs, expires as i64, now as i64, cost as i64],
            )
            .map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            self.bytes = self.bytes + cost - old as u64;
            self.enforce_budget()?;
            return Ok(AddOutcome::Refreshed);
        }
        let per_peer: i64 =
            tx.query_row("SELECT COUNT(*) FROM providers WHERE peer = ?1", [&peer], |r| r.get(0)).map_err(db_err)?;
        if per_peer as u64 >= KEYS_PER_PEER {
            return Ok(AddOutcome::PeerCap);
        }
        if let Some(refused) = addr_caps(&tx, key, &ipb, &from)? {
            return Ok(refused);
        }
        let mut outcome = AddOutcome::Added;
        let full: Vec<(Vec<u8>, i64, i64)> = {
            let mut st = tx
                .prepare_cached(
                    "SELECT peer, refreshed_ms, bytes FROM providers WHERE key = ?1 ORDER BY refreshed_ms, peer",
                )
                .map_err(db_err)?;
            st.query_map([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db_err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db_err)?
        };
        let mut freed = 0u64;
        if full.len() >= PROVIDERS_PER_KEY {
            // The provider with the oldest refresh if older than 24 hours; else the providers stored keep their
            // places, so that new peer IDs cannot push them out.
            let oldest = &full[0];
            if now.saturating_sub(oldest.1 as u64) <= PROVIDER_STALE.as_millis() as u64 {
                return Ok(AddOutcome::KeyFull);
            }
            tx.execute("DELETE FROM providers WHERE key = ?1 AND peer = ?2", params![key, oldest.0]).map_err(db_err)?;
            freed = oldest.2 as u64;
            outcome = AddOutcome::Replaced;
        }
        tx.execute(
            "INSERT INTO providers (key, peer, ip, addrs, expires_ms, refreshed_ms, bytes, added_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6)",
            params![key, peer, ipb, addrs, expires as i64, now as i64, cost as i64],
        )
        .map_err(db_err)?;
        tx.commit().map_err(db_err)?;
        self.bytes = self.bytes + cost - freed;
        self.enforce_budget()?;
        Ok(outcome)
    }

    /// Evicts the records stored last until the store fits its budget: the older providers stay, so that a flood of
    /// new records cannot push them out.
    fn enforce_budget(&mut self) -> Result<()> {
        while self.bytes > self.budget {
            let rows: Vec<(Vec<u8>, Vec<u8>, i64)> = {
                let mut st = self
                    .conn
                    .prepare_cached("SELECT key, peer, bytes FROM providers ORDER BY added_ms DESC, key, peer LIMIT 64")
                    .map_err(db_err)?;
                st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(db_err)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(db_err)?
            };
            if rows.is_empty() {
                self.bytes = 0;
                break;
            }
            let tx = self.conn.transaction().map_err(db_err)?;
            for (k, p, b) in rows {
                if self.bytes <= self.budget {
                    break;
                }
                tx.execute("DELETE FROM providers WHERE key = ?1 AND peer = ?2", params![k, p]).map_err(db_err)?;
                self.bytes = self.bytes.saturating_sub(b as u64);
                self.evicted += 1;
            }
            tx.commit().map_err(db_err)?;
        }
        Ok(())
    }

    /// Counts.
    pub fn stats(&self) -> StoreStats {
        let one = |sql: &str| self.conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap_or(0) as u64;
        StoreStats {
            records: one("SELECT COUNT(*) FROM providers"),
            keys: one("SELECT COUNT(DISTINCT key) FROM providers"),
            bytes: self.bytes,
            provided: one("SELECT COUNT(*) FROM provided"),
            evicted: self.evicted,
            refused: self.refused,
        }
    }

    /// Remote providers stored for a key, with their addresses.
    pub fn remote_providers(&self, key: &[u8]) -> Vec<(PeerId, Vec<Multiaddr>)> {
        let now = (self.clock)() as i64;
        let Ok(mut st) = self.conn.prepare_cached(
            "SELECT peer, addrs FROM providers WHERE key = ?1 AND expires_ms > ?2 ORDER BY refreshed_ms DESC",
        ) else {
            return Vec::new();
        };
        let rows = st.query_map(params![key, now], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)));
        let Ok(rows) = rows else { return Vec::new() };
        rows.filter_map(|r| r.ok())
            .filter_map(|(p, a)| Some((PeerId::from_bytes(&p).ok()?, unpack_addrs(&a))))
            .collect()
    }

    /// Number of keys stored for a remote peer.
    pub fn keys_of_peer(&self, peer: &PeerId) -> u64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM providers WHERE peer = ?1", [peer.to_bytes()], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as u64
    }

    /// Number of keys stored for an IP address (its IPv4 address, or its IPv6 /64).
    pub fn keys_of_ip(&self, ip: IpAddr) -> u64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM providers WHERE ip = ?1", [AddrKey::of_ip(ip).to_bytes()], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as u64
    }

    fn instant(&self, expires_ms: i64) -> Instant {
        let now = (self.clock)();
        Instant::now() + Duration::from_millis((expires_ms as u64).saturating_sub(now))
    }
}

impl RecordStore for ProviderStore {
    type RecordsIter<'a> = std::iter::Empty<Cow<'a, Record>>;
    type ProvidedIter<'a> = std::vec::IntoIter<Cow<'a, ProviderRecord>>;

    fn get(&self, _: &RecordKey) -> Option<Cow<'_, Record>> {
        None
    }

    fn put(&mut self, _: Record) -> store::Result<()> {
        Err(store::Error::MaxRecords)
    }

    fn remove(&mut self, _: &RecordKey) {}

    fn records(&self) -> Self::RecordsIter<'_> {
        std::iter::empty()
    }

    /// Called by Kademlia for the node's own records (`start_providing`). Remote records arrive through
    /// [`ProviderStore::add_remote`]; one that comes here anyway is refused (where it came from is not known).
    fn add_provider(&mut self, record: ProviderRecord) -> store::Result<()> {
        if record.provider != self.local {
            return match self.add_remote(&record, None) {
                Ok(o) if !o.refused() => Ok(()),
                _ => Err(store::Error::MaxProvidedKeys),
            };
        }
        let expires = (self.clock)() + PROVIDER_TTL.as_millis() as u64;
        self.conn
            .execute(
                "INSERT INTO provided (key, expires_ms) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET expires_ms = excluded.expires_ms",
                params![record.key.as_ref(), expires as i64],
            )
            .map(|_| ())
            .map_err(|e| {
                tracing::warn!("record store: {e}");
                store::Error::MaxProvidedKeys
            })
    }

    fn providers(&self, key: &RecordKey) -> Vec<ProviderRecord> {
        let now = (self.clock)() as i64;
        let mut out = Vec::new();
        if let Ok(Some(exp)) = self
            .conn
            .query_row(
                "SELECT expires_ms FROM provided WHERE key = ?1 AND expires_ms > ?2",
                params![key.as_ref(), now],
                |r| r.get::<_, i64>(0),
            )
            .optional()
        {
            out.push(ProviderRecord {
                key: key.clone(),
                provider: self.local,
                expires: Some(self.instant(exp)),
                addresses: Vec::new(),
            });
        }
        let Ok(mut st) = self.conn.prepare_cached(
            "SELECT peer, addrs, expires_ms FROM providers WHERE key = ?1 AND expires_ms > ?2
             ORDER BY refreshed_ms DESC LIMIT 20",
        ) else {
            return out;
        };
        if let Ok(rows) = st.query_map(params![key.as_ref(), now], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?))
        }) {
            for (p, a, e) in rows.filter_map(|r| r.ok()) {
                if let Ok(provider) = PeerId::from_bytes(&p) {
                    out.push(ProviderRecord {
                        key: key.clone(),
                        provider,
                        expires: Some(self.instant(e)),
                        addresses: unpack_addrs(&a),
                    });
                }
            }
        }
        out
    }

    fn provided(&self) -> Self::ProvidedIter<'_> {
        let now = (self.clock)() as i64;
        let mut out = Vec::new();
        if let Ok(mut st) = self.conn.prepare_cached("SELECT key, expires_ms FROM provided WHERE expires_ms > ?1")
            && let Ok(rows) = st.query_map([now], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
        {
            for (k, e) in rows.filter_map(|r| r.ok()) {
                out.push(Cow::Owned(ProviderRecord {
                    key: RecordKey::new(&k),
                    provider: self.local,
                    expires: Some(self.instant(e)),
                    addresses: Vec::new(),
                }));
            }
        }
        out.into_iter()
    }

    fn remove_provider(&mut self, key: &RecordKey, provider: &PeerId) {
        if *provider == self.local {
            let _ = self.conn.execute("DELETE FROM provided WHERE key = ?1", [key.as_ref()]);
            return;
        }
        let peer = provider.to_bytes();
        if let Ok(Some(b)) = self
            .conn
            .query_row("SELECT bytes FROM providers WHERE key = ?1 AND peer = ?2", params![key.as_ref(), peer], |r| {
                r.get::<_, i64>(0)
            })
            .optional()
        {
            let _ =
                self.conn.execute("DELETE FROM providers WHERE key = ?1 AND peer = ?2", params![key.as_ref(), peer]);
            self.bytes = self.bytes.saturating_sub(b as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::limits::DEFAULT_RECORD_BUDGET;

    const HOUR: u64 = 3_600_000;

    struct Fixture {
        _dir: tempfile::TempDir,
        store: ProviderStore,
        now: Arc<AtomicU64>,
    }

    fn fixture(budget: u64) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let now = Arc::new(AtomicU64::new(1_796_126_400_000));
        let n = now.clone();
        let clock: Clock = Arc::new(move || n.load(Ordering::SeqCst));
        let store = ProviderStore::open(&dir.path().join("net.sqlite"), PeerId::random(), budget, clock).unwrap();
        Fixture { _dir: dir, store, now }
    }

    fn key(n: u32) -> RecordKey {
        RecordKey::new(blake3::hash(&n.to_le_bytes()).as_bytes())
    }

    fn rec(k: &RecordKey, p: PeerId) -> ProviderRecord {
        ProviderRecord::new(k.clone(), p, vec!["/ip4/127.0.0.1/tcp/4001".parse().unwrap()])
    }

    const IP: Option<AddrKey> = Some(AddrKey::V4([127, 0, 0, 1]));

    fn ip(n: u8) -> Option<AddrKey> {
        Some(AddrKey::V4([10, 0, 0, n]))
    }

    fn v6(s: &str) -> Option<AddrKey> {
        Some(AddrKey::of_ip(s.parse().unwrap()))
    }

    /// Security review M15: a full key keeps its providers; new peer IDs are refused rather than replacing them.
    #[test]
    fn twenty_per_key_older_kept() {
        let mut f = fixture(DEFAULT_RECORD_BUDGET);
        let k = key(1);
        let peers: Vec<PeerId> = (0..20).map(|_| PeerId::random()).collect();
        for (i, p) in peers.iter().enumerate() {
            assert_eq!(f.store.add_remote(&rec(&k, *p), ip(i as u8)).unwrap(), AddOutcome::Added);
            f.now.fetch_add(1000, Ordering::SeqCst);
        }
        // Refreshing a stored provider does not count as a new one.
        assert_eq!(f.store.add_remote(&rec(&k, peers[3]), ip(3)).unwrap(), AddOutcome::Refreshed);
        assert_eq!(f.store.providers(&k).len(), 20);
        // Full, oldest refresh under 24 hours: newcomers are refused, whatever their address.
        for n in 0..30 {
            assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(100 + n)).unwrap(), AddOutcome::KeyFull);
            f.now.fetch_add(1000, Ordering::SeqCst);
        }
        let held: Vec<PeerId> = f.store.remote_providers(k.as_ref()).into_iter().map(|(p, _)| p).collect();
        assert!(held.len() == 20 && peers.iter().all(|p| held.contains(p)));
        assert_eq!(f.store.stats().refused, 30);
        // Every stored provider refreshed except one; 25 hours later that one is the oldest and over 24 hours old,
        // so it is the one replaced.
        let stale = peers[0];
        f.now.fetch_add(25 * HOUR, Ordering::SeqCst);
        for (i, p) in peers.iter().enumerate().skip(1) {
            assert_eq!(f.store.add_remote(&rec(&k, *p), ip(i as u8)).unwrap(), AddOutcome::Refreshed);
        }
        let newcomer = PeerId::random();
        assert_eq!(f.store.add_remote(&rec(&k, newcomer), ip(98)).unwrap(), AddOutcome::Replaced);
        let after: Vec<PeerId> = f.store.remote_providers(k.as_ref()).into_iter().map(|(p, _)| p).collect();
        assert!(!after.contains(&stale) && after.contains(&newcomer) && after.len() == 20);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(97)).unwrap(), AddOutcome::KeyFull);
        // Other keys are unaffected; non-32-byte keys are refused.
        assert_eq!(f.store.add_remote(&rec(&key(2), newcomer), ip(98)).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.add_remote(&rec(&RecordKey::new(b"short"), newcomer), IP).unwrap(), AddOutcome::BadKey);
    }

    #[test]
    fn oldest_replaced_after_24_hours() {
        let mut f = fixture(DEFAULT_RECORD_BUDGET);
        let k = key(7);
        let first = PeerId::random();
        f.store.add_remote(&rec(&k, first), IP).unwrap();
        f.now.fetch_add(25 * HOUR, Ordering::SeqCst);
        for _ in 0..19 {
            f.store.add_remote(&rec(&k, PeerId::random()), IP).unwrap();
        }
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), IP).unwrap(), AddOutcome::Replaced);
        assert!(!f.store.remote_providers(k.as_ref()).iter().any(|(p, _)| *p == first));
    }

    /// Security review M15: at most 2 of a key's providers per address, an IPv6 /64 counting as one address; this
    /// machine excepted.
    #[test]
    fn two_per_key_per_address() {
        let mut f = fixture(DEFAULT_RECORD_BUDGET);
        let k = key(1);
        let first = PeerId::random();
        assert_eq!(f.store.add_remote(&rec(&k, first), ip(1)).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(1)).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(1)).unwrap(), AddOutcome::KeyAddrCap);
        // A refresh from another address moves the record there only within that address's limits, so that refreshes
        // cannot gather places on one address.
        let moved = PeerId::random();
        assert_eq!(f.store.add_remote(&rec(&k, moved), ip(9)).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.add_remote(&rec(&k, moved), ip(1)).unwrap(), AddOutcome::KeyAddrCap);
        assert_eq!(f.store.add_remote(&rec(&k, first), ip(9)).unwrap(), AddOutcome::Refreshed);
        assert_eq!(f.store.add_remote(&rec(&k, first), ip(9)).unwrap(), AddOutcome::Refreshed);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(9)).unwrap(), AddOutcome::KeyAddrCap);
        assert_eq!(f.store.add_remote(&rec(&k, first), ip(1)).unwrap(), AddOutcome::Refreshed);
        // IPv4 addresses are exact.
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), ip(2)).unwrap(), AddOutcome::Added);
        // An IPv6 /64 is one address.
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), v6("2001:db8:1:2::1")).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), v6("2001:db8:1:2::2")).unwrap(), AddOutcome::Added);
        let third = f.store.add_remote(&rec(&k, PeerId::random()), v6("2001:db8:1:2:ffff::3")).unwrap();
        assert_eq!(third, AddOutcome::KeyAddrCap);
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), v6("2001:db8:1:3::1")).unwrap(), AddOutcome::Added);
        // A relay known only by its peer ID is one address too.
        let relay = Some(AddrKey::Peer(PeerId::random()));
        for want in [AddOutcome::Added, AddOutcome::Added, AddOutcome::KeyAddrCap] {
            assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), relay).unwrap(), want);
        }
        // This machine may fill the key; a stored provider can still refresh.
        for _ in 0..PROVIDERS_PER_KEY - 9 {
            assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), IP).unwrap(), AddOutcome::Added);
        }
        assert_eq!(f.store.add_remote(&rec(&k, PeerId::random()), IP).unwrap(), AddOutcome::KeyFull);
        assert_eq!(f.store.add_remote(&rec(&k, first), ip(1)).unwrap(), AddOutcome::Refreshed);
        // Unknown origin: refused.
        assert_eq!(f.store.add_remote(&rec(&key(2), PeerId::random()), None).unwrap(), AddOutcome::NoOrigin);
        assert_eq!(f.store.stats().refused, 7);
    }

    #[test]
    fn caps_per_peer_and_ip() {
        let mut f = fixture(DEFAULT_RECORD_BUDGET);
        let p = PeerId::random();
        for n in 0..KEYS_PER_PEER as u32 {
            assert_eq!(f.store.add_remote(&rec(&key(n), p), ip(1)).unwrap(), AddOutcome::Added);
        }
        assert_eq!(f.store.add_remote(&rec(&key(5_000_000), p), ip(1)).unwrap(), AddOutcome::PeerCap);
        // A stored key can still be refreshed.
        assert_eq!(f.store.add_remote(&rec(&key(17), p), ip(1)).unwrap(), AddOutcome::Refreshed);
        assert_eq!(f.store.keys_of_peer(&p), KEYS_PER_PEER);
        // Four more peers on the same IP fill it to 10,000, then the IP is full for everyone.
        for j in 1..5 {
            let q = PeerId::random();
            for n in 0..KEYS_PER_PEER as u32 {
                assert_eq!(f.store.add_remote(&rec(&key(n + j * 10_000), q), ip(1)).unwrap(), AddOutcome::Added);
            }
        }
        assert_eq!(f.store.keys_of_ip(std::net::Ipv4Addr::new(10, 0, 0, 1).into()), KEYS_PER_IP);
        assert_eq!(f.store.add_remote(&rec(&key(1), PeerId::random()), ip(1)).unwrap(), AddOutcome::IpCap);
        // Another IP is not affected.
        assert_eq!(f.store.add_remote(&rec(&key(1), PeerId::random()), ip(2)).unwrap(), AddOutcome::Added);
        // IPv4-mapped IPv6 counts as the IPv4 address.
        let mapped = AddrKey::of_ip(IpAddr::V6(std::net::Ipv4Addr::new(10, 0, 0, 1).to_ipv6_mapped()));
        assert_eq!(f.store.add_remote(&rec(&key(2), PeerId::random()), Some(mapped)).unwrap(), AddOutcome::IpCap);
        assert_eq!(f.store.stats().refused, 3);
        // Once expired, the records no longer count.
        f.now.fetch_add(49 * HOUR, Ordering::SeqCst);
        assert_eq!(f.store.add_remote(&rec(&key(5_000_000), p), ip(1)).unwrap(), AddOutcome::Added);
        assert_eq!(f.store.stats().records, 1);
    }

    /// Security review M15: over the budget, the records stored last go first.
    #[test]
    fn budget_evicts_newest() {
        let p0 = PeerId::random();
        let cost = ProviderStore::record_cost(&[0; 32], &p0, IP.as_ref(), &pack_addrs(&rec(&key(0), p0).addresses));
        let mut f = fixture(cost * 10);
        let peers: Vec<PeerId> = (0..15).map(|_| PeerId::random()).collect();
        for (i, p) in peers.iter().enumerate() {
            f.store.add_remote(&rec(&key(i as u32), *p), IP).unwrap();
            f.now.fetch_add(60_000, Ordering::SeqCst);
        }
        let s = f.store.stats();
        assert_eq!((s.records, s.evicted), (10, 5));
        assert!(s.bytes <= cost * 10);
        // The ten stored first stayed.
        for (i, p) in peers.iter().enumerate() {
            let held = f.store.remote_providers(key(i as u32).as_ref()).iter().any(|(q, _)| q == p);
            assert_eq!(held, i < 10, "record {i}");
        }
        // A refresh keeps a record's place.
        f.store.add_remote(&rec(&key(0), peers[0]), IP).unwrap();
        f.store.add_remote(&rec(&key(99), PeerId::random()), IP).unwrap();
        assert!(f.store.remote_providers(key(0).as_ref()).iter().any(|(q, _)| *q == peers[0]));
        assert!(f.store.remote_providers(key(99).as_ref()).is_empty());
        assert_eq!(f.store.stats().records, 10);
        // Expired records make room again.
        f.now.fetch_add(49 * HOUR, Ordering::SeqCst);
        let newcomer = PeerId::random();
        f.store.add_remote(&rec(&key(99), newcomer), IP).unwrap();
        assert_eq!(f.store.remote_providers(key(99).as_ref())[0].0, newcomer);
        // The total survives a reopen.
        let path = f._dir.path().join("net.sqlite");
        let bytes = f.store.stats().bytes;
        drop(f.store);
        let n = f.now.clone();
        let again = ProviderStore::open(&path, PeerId::random(), cost * 10, Arc::new(move || n.load(Ordering::SeqCst)))
            .unwrap();
        assert_eq!(again.stats().bytes, bytes);
    }

    /// A store made before the per-address rules opens with `added_ms` and IPv6 /64 keys.
    #[test]
    fn old_store_migrates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("net.sqlite");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(
                "CREATE TABLE providers (key BLOB NOT NULL, peer BLOB NOT NULL, ip BLOB, addrs BLOB NOT NULL,
                 expires_ms INTEGER NOT NULL, refreshed_ms INTEGER NOT NULL, bytes INTEGER NOT NULL,
                 PRIMARY KEY (key, peer)) WITHOUT ROWID;",
            )
            .unwrap();
            let ip6: std::net::Ipv6Addr = "2001:db8:1:2::7".parse().unwrap();
            c.execute(
                "INSERT INTO providers VALUES (?1, ?2, ?3, x'', 9999999999999, 5, 100)",
                params![[1u8; 32].as_slice(), PeerId::random().to_bytes(), ip6.octets().as_slice()],
            )
            .unwrap();
        }
        let s = ProviderStore::open(&path, PeerId::random(), DEFAULT_RECORD_BUDGET, system_clock()).unwrap();
        assert_eq!(s.keys_of_ip("2001:db8:1:2::1".parse().unwrap()), 1);
        let added: i64 = s.conn().query_row("SELECT added_ms FROM providers", [], |r| r.get(0)).unwrap();
        assert_eq!(added, 5);
    }

    #[test]
    fn local_records_and_values() {
        let mut f = fixture(DEFAULT_RECORD_BUDGET);
        let local = f.store.local;
        let k = key(3);
        f.store.add_provider(ProviderRecord::new(k.clone(), local, vec![])).unwrap();
        assert_eq!(f.store.provided().count(), 1);
        assert_eq!(f.store.providers(&k).len(), 1);
        assert_eq!(f.store.stats().records, 0);
        f.store.remove_provider(&k, &local);
        assert_eq!(f.store.provided().count(), 0);
        assert!(f.store.put(Record::new(k.clone(), vec![1])).is_err());
        assert!(f.store.get(&k).is_none());
        // Addresses round-trip, at most 8 kept.
        let addrs: Vec<Multiaddr> =
            (0..12).map(|i| format!("/ip6/::1/udp/{}/quic-v1", 4000 + i).parse().unwrap()).collect();
        let p = PeerId::random();
        f.store.add_remote(&ProviderRecord::new(k.clone(), p, addrs.clone()), IP).unwrap();
        assert_eq!(f.store.remote_providers(k.as_ref())[0].1, addrs[..8].to_vec());
        f.store.remove_provider(&k, &p);
        assert_eq!(f.store.stats(), StoreStats::default());
    }
}
