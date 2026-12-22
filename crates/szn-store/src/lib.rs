//! SQLite storage for Sazanami.
//!
//! One [`Store`] holds a node's database: entries with their validity state and what they mean (records, notes,
//! registers, retracts), blobs compressed with zstd, the library index (files, ZIP members with their raw names, track
//! locations), follows, the unknown-author cache and the feeds of authors no longer replicated, private groups
//! (SPEC §13), full-text search (SPEC §11), trust and quotas (§6), album groups and
//! ranking (§7), and announces (§8). It implements the `EntryStore`, `BlobStore` and `AnnounceSource` traits of
//! `szn-model`.
//!
//! The database must be on a local file system (SQLite's locking does not work over NFS). Calls block; async callers
//! use `spawn_blocking`. Writes take the one writer connection under a lock; calls that only read take one of a few
//! read-only connections and never wait for a write (see `conns`).

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]
#![warn(missing_docs)]

mod announce;
pub mod backup;
mod blobs;
pub mod cache;
pub mod catalog;
mod conns;
mod entries;
pub mod groups;
mod leaving;
pub mod library;
pub mod private_groups;
mod schema;
pub mod search;
pub mod trust;
pub mod views;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::validity::KeyState;
use szn_model::{Error, PublicKey, Result};

pub use backup::InviteRow;
pub use cache::Pruned;
pub(crate) use conns::{Reader, Readers, Writer};
pub use entries::{Arrival, EntryInfo, FIND_LIMIT, Fits, Status, Take};
pub use groups::{EdgeReason, Group, GroupEdge, GroupMember, RankReason, RankedVersion, RecordFacts};
pub use leaving::Left;
pub use library::{LibraryFile, LibraryRoot, Shares, TrackLocation, TrackStats};
pub use private_groups::{
    GroupInvite, GroupMemberInfo, GroupNode, GroupScope, GroupState, InviteRefusal, InviteState, MemberOf, PeerOwner,
    PrivateGroup,
};
pub use search::SearchHit;
pub use trust::{AuthorClass, PoolUse, Quota, QuotaLevel, QuotaMeasure, QuotaUse, SyncScope, TrustSets};
pub use views::{NoteRef, RecordRow, Resolved};

/// Where a device key stands for an author (SPEC §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceState {
    /// No valid `device` entry for it is held (yet).
    Unknown,
    /// A valid `device` entry and no `revoke`.
    Authorised,
    /// A valid `revoke`: entries it signs from now on are invalid.
    Revoked,
}

/// The local clock in Unix milliseconds.
pub type Clock = Box<dyn Fn() -> u64 + Send + Sync>;

/// The system clock.
pub fn system_clock() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// rusqlite errors as the shared error type.
pub(crate) trait Db<T> {
    fn db(self) -> Result<T>;
}

impl<T> Db<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|e| Error::Backend(Box::new(e)))
    }
}

/// 32 bytes from a BLOB column.
pub(crate) fn b32(v: &[u8]) -> Result<[u8; 32]> {
    v.try_into().map_err(|_| Error::Backend("a 32-byte column holds another length".into()))
}

/// A node's database.
pub struct Store {
    /// Declared before the writer so they close first: the writer, closed last, checkpoints and removes the WAL.
    readers: Readers,
    inner: Mutex<Inner>,
    /// Rows the writer had changed when it was last released.
    changes: AtomicU64,
    clock: Clock,
}

pub(crate) struct Inner {
    pub(crate) conn: Connection,
    /// Key state of authors, rebuilt when one of their `device` or `revoke` entries or keep-list blobs arrives.
    pub(crate) keys: HashMap<PublicKey, KeyState>,
}

impl Store {
    /// Opens or creates the database at `path` with the system clock.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_clock(path, Box::new(system_clock))
    }

    /// Opens or creates the database at `path` with the given clock (tests use a fixed one).
    pub fn open_with_clock(path: &Path, clock: Clock) -> Result<Self> {
        let conn = Connection::open(path).db()?;
        schema::init(&conn)?;
        let changes = AtomicU64::new(conn.total_changes());
        Ok(Self {
            inner: Mutex::new(Inner { conn, keys: HashMap::new() }),
            changes,
            readers: Readers::new(path),
            clock,
        })
    }

    /// The writer connection, for writes (and the reads that go with them).
    pub(crate) fn lock(&self) -> Writer<'_> {
        Writer { guard: self.inner.lock().unwrap_or_else(|e| e.into_inner()), changes: &self.changes }
    }

    /// A read-only connection, for calls that only read: it does not wait for the writer.
    pub(crate) fn reader(&self) -> Result<Reader<'_>> {
        self.readers.get()
    }

    /// A read-only connection, after the pending entries that have come due are made valid (rare; that takes the
    /// writer): for reads of what entries mean.
    pub(crate) fn reader_fresh(&self) -> Result<Reader<'_>> {
        let r = self.reader()?;
        if !entries::any_due(&r, self.now())? {
            return Ok(r);
        }
        drop(r);
        drop(self.fresh()?);
        self.reader()
    }

    pub(crate) fn now(&self) -> u64 {
        (self.clock)()
    }

    /// The user's main identity key, once set: the one whose follows drive browsing, search, ranking and downloads,
    /// with every identity of the node counted as followed (SPEC §6).
    pub fn identity(&self) -> Result<Option<PublicKey>> {
        get_meta(&*self.reader()?, "identity")?.map(|v| b32(&v).map(PublicKey)).transpose()
    }

    /// Sets the user's main identity key (and adds it to [`Store::identities`]).
    pub fn set_identity(&self, key: &PublicKey) -> Result<()> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        set_meta(&tx, "identity", &key.0)?;
        add_identity(&tx, key)?;
        tx.commit().db()
    }

    /// The identities this node holds a device key for, in the order added (the main one first, as `szn init` adds
    /// it). They all count as followed, and their feeds are replicated without a quota, announced and never pruned,
    /// like the main identity's.
    pub fn identities(&self) -> Result<Vec<PublicKey>> {
        trust::local(&*self.reader()?)
    }

    /// Adds an identity this node holds a device key for; no change if it is there already.
    pub fn add_identity(&self, key: &PublicKey) -> Result<()> {
        add_identity(&self.lock().conn, key)
    }

    /// Where a device key stands for an author: no valid `device` entry yet, authorised, or revoked.
    pub fn device_status(&self, author: &PublicKey, device: &PublicKey) -> Result<DeviceState> {
        let mut g = self.fresh()?;
        let Inner { conn, keys } = &mut *g;
        let ks = entries::key_state(conn, keys, author)?;
        Ok(if ks.is_revoked(device) {
            DeviceState::Revoked
        } else if ks.is_authorised(device) {
            DeviceState::Authorised
        } else {
            DeviceState::Unknown
        })
    }

    /// Whether the node is in mirror mode (it then announces `szn/v1/mirror`).
    pub fn mirror(&self) -> Result<bool> {
        Ok(get_meta(&*self.reader()?, "mirror")?.is_some_and(|v| v == [1]))
    }

    /// Turns mirror mode on or off.
    pub fn set_mirror(&self, on: bool) -> Result<()> {
        set_meta(&self.lock().conn, "mirror", &[on as u8])
    }
}

fn add_identity(conn: &Connection, key: &PublicKey) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO identities (key, added) VALUES (?1, (SELECT coalesce(max(added), -1) + 1 FROM identities))",
        [key.0],
    )
    .db()?;
    Ok(())
}

pub(crate) fn get_meta(conn: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional().db()
}

pub(crate) fn set_meta(conn: &Connection, key: &str, value: &[u8]) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = ?2",
        params![key, value],
    )
    .db()?;
    Ok(())
}
