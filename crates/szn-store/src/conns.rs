//! The store's connections to its database: one writer and a few read-only readers.
//!
//! Every write goes through the writer, under one lock. Calls that only read take a reader instead, so they never
//! wait for a write: in WAL mode a reader sees the database as it was when its read began, while the writer commits
//! (and checkpoints, with an fsync that can take seconds on a busy disk). Readers are opened when first needed, at
//! most [`READERS`]; a call that finds them all busy waits for one. Each reader call runs in one read transaction, so
//! its queries see one state of the database. A reader sees every write committed before its call began.

use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OpenFlags};
use szn_model::Result;

use crate::{Db, Inner};

/// The most read-only connections a store opens.
pub const READERS: usize = 4;

/// The writer, held: [`Inner`] under the store's lock. When it is released, the count of rows the writer has changed
/// is kept for [`crate::Store::changes`], which then needs no lock.
pub(crate) struct Writer<'a> {
    pub(crate) guard: MutexGuard<'a, Inner>,
    pub(crate) changes: &'a AtomicU64,
}

impl Deref for Writer<'_> {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.guard
    }
}

impl DerefMut for Writer<'_> {
    fn deref_mut(&mut self) -> &mut Inner {
        &mut self.guard
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        self.changes.store(self.guard.conn.total_changes(), Ordering::Release);
    }
}

/// The read-only connections of a store.
pub(crate) struct Readers {
    path: PathBuf,
    pool: Mutex<Pool>,
    freed: Condvar,
}

struct Pool {
    idle: Vec<Connection>,
    open: usize,
}

impl Readers {
    pub(crate) fn new(path: &Path) -> Self {
        Self { path: path.to_path_buf(), pool: Mutex::new(Pool { idle: Vec::new(), open: 0 }), freed: Condvar::new() }
    }

    fn pool(&self) -> MutexGuard<'_, Pool> {
        self.pool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A reader, in a read transaction until it is dropped.
    pub(crate) fn get(&self) -> Result<Reader<'_>> {
        let conn = self.take()?;
        if let Err(e) = conn.execute_batch("BEGIN").db() {
            self.give(None);
            return Err(e);
        }
        Ok(Reader { conn: Some(conn), readers: self })
    }

    fn take(&self) -> Result<Connection> {
        let mut p = self.pool();
        loop {
            if let Some(c) = p.idle.pop() {
                return Ok(c);
            }
            if p.open < READERS {
                p.open += 1;
                drop(p);
                return open(&self.path).inspect_err(|_| self.pool().open -= 1);
            }
            p = self.freed.wait(p).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Returns a reader to the pool; `None` closes it (a failed one).
    fn give(&self, conn: Option<Connection>) {
        let mut p = self.pool();
        match conn {
            Some(c) => p.idle.push(c),
            None => p.open -= 1,
        }
        drop(p);
        self.freed.notify_one();
    }

    /// How many readers are open (tests).
    #[cfg(test)]
    pub(crate) fn open_count(&self) -> usize {
        self.pool().open
    }
}

/// A read-only connection, taken from the pool, in a read transaction.
pub(crate) struct Reader<'a> {
    conn: Option<Connection>,
    readers: &'a Readers,
}

impl Deref for Reader<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("a reader holds its connection until dropped")
    }
}

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            let ok = c.is_autocommit() || c.execute_batch("COMMIT").is_ok();
            self.readers.give(ok.then_some(c));
        }
    }
}

/// Opens a read-only connection to the database (which the writer has created and set up in WAL mode).
fn open(path: &Path) -> Result<Connection> {
    let conn =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).db()?;
    conn.execute_batch("PRAGMA busy_timeout = 5000;").db()?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use szn_model::conformance::{T0, TestIdentity, id_of, test_release};
    use szn_model::store::{EntryStore, InsertOutcome, PendingReason};
    use szn_model::validity::CLOCK_SLACK_MS;
    use szn_model::{EntryBody, PcmId, PublicKey, SecretKey};

    use super::READERS;
    use crate::{Status, Store};

    /// Far longer than any call that does not wait; a call that waits for the writer or for a reader runs into it.
    const WAIT: Duration = Duration::from_secs(10);

    fn store() -> (Store, Arc<AtomicU64>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(AtomicU64::new(T0 + 3_600_000));
        let c = clock.clone();
        let s =
            Store::open_with_clock(&dir.path().join("s.sqlite"), Box::new(move || c.load(Ordering::SeqCst))).unwrap();
        (s, clock, dir)
    }

    fn key(n: u8) -> PublicKey {
        SecretKey::from_seed(&[n; 32]).public()
    }

    #[test]
    fn reads_do_not_wait_for_the_writer() {
        let (s, _clock, _dir) = store();
        s.follow(&key(1)).unwrap();
        let changes = s.changes().unwrap();
        let (held_tx, held_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (read_tx, read_rx) = mpsc::channel();
        std::thread::scope(|sc| {
            let s = &s;
            sc.spawn(move || {
                let g = s.lock();
                g.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
                g.conn.execute("INSERT INTO follows (key, priority) VALUES (?1, 1)", [key(2).0]).unwrap();
                held_tx.send(()).unwrap();
                // Until the test is done reading (or has failed).
                let _ = go_rx.recv();
                g.conn.execute_batch("COMMIT").unwrap();
            });
            held_rx.recv_timeout(WAIT).expect("the writer is held");
            sc.spawn(move || {
                let _ = read_tx.send((s.follows().unwrap(), s.identity().unwrap(), s.changes().unwrap()));
            });
            let read = read_rx.recv_timeout(WAIT);
            drop(go_tx);
            let (follows, identity, during) = read.expect("reads went on while the writer was held");
            // The open write transaction is not seen; the last commit is.
            assert_eq!(follows, vec![key(1)]);
            assert_eq!(identity, None);
            assert_eq!(during, changes);
        });
        assert_eq!(s.follows().unwrap(), vec![key(1), key(2)]);
        assert!(s.changes().unwrap() > changes);
    }

    #[test]
    fn readers_refuse_writes() {
        let (s, _clock, _dir) = store();
        let r = s.reader().unwrap();
        let err = r.execute("INSERT INTO follows (key, priority) VALUES (?1, 0)", [key(1).0]).unwrap_err();
        assert_eq!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::ReadOnly), "{err}");
        drop(r);
        assert!(s.follows().unwrap().is_empty());
    }

    #[test]
    fn at_most_readers_are_open() {
        let (s, _clock, _dir) = store();
        s.follow(&key(1)).unwrap();
        let held: Vec<_> = (0..READERS).map(|_| s.reader().unwrap()).collect();
        assert_eq!(s.readers.open_count(), READERS);
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|sc| {
            let s = &s;
            sc.spawn(move || {
                let _ = tx.send(s.follows().map(|f| f.len()));
            });
            // Every reader is taken: the call waits for one to come back.
            assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
            drop(held);
            assert_eq!(rx.recv_timeout(WAIT).expect("a returned reader wakes the waiting call").unwrap(), 1);
        });
        assert_eq!(s.readers.open_count(), READERS);
    }

    #[test]
    fn reads_make_due_entries_valid_first() {
        let (s, clock, _dir) = store();
        let a = TestIdentity::new(10);
        assert_eq!(s.insert(&a.device_entry(T0)).unwrap(), InsertOutcome::Stored);
        let now = clock.load(Ordering::SeqCst);
        let release = test_release("Ahead", &[PcmId([1; 32])], None, &[]);
        let ahead = a.sign(now + CLOCK_SLACK_MS + 1, EntryBody::Release(Box::new(release)));
        assert_eq!(s.insert(&ahead).unwrap(), InsertOutcome::Pending(PendingReason::FromTheFuture));
        assert!(s.visible_releases().unwrap().is_empty());
        let changes = s.changes().unwrap();
        // The clock moves on: the next read of what entries mean makes the entry valid (on the writer) first.
        clock.store(now + 1, Ordering::SeqCst);
        assert!(s.changes().unwrap() > changes);
        assert_eq!(s.entry_info(&id_of(&ahead)).unwrap().unwrap().status, Status::Valid);
        assert_eq!(s.visible_releases().unwrap().len(), 1);
    }

    #[test]
    fn the_writer_closes_last() {
        let (s, _clock, dir) = store();
        s.follow(&key(1)).unwrap();
        assert_eq!(s.follows().unwrap(), vec![key(1)]);
        assert_eq!(s.readers.open_count(), 1);
        let wal = dir.path().join("s.sqlite-wal");
        assert!(wal.exists());
        drop(s);
        // The readers closed first, so the writer was the last connection: it checkpointed and removed the WAL.
        assert!(!wal.exists());
    }
}
