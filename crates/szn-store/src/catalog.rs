//! Bulk reads for the daemon's library browsing (SPEC §10, Library browsing): every visible record with its release,
//! the whole library index, every active profile, and a stamp that changes when any of them may have changed.

use std::collections::HashMap;

use rusqlite::OptionalExtension;
use szn_model::{EntryBody, EntryId, Error, GroupId, Profile, PublicKey, Release, Result, VersionId};

use crate::library::{FILE_COLUMNS, TRACK_COLUMNS, bytes_path, file_from_row, track_from_row};
use crate::trust::not_retracted;
use crate::{Db, LibraryFile, LibraryRoot, RecordFacts, Store, TrackLocation, b32};

/// A visible record with its release.
#[derive(Clone, Debug)]
pub struct VisibleRelease {
    /// The record.
    pub entry: EntryId,
    /// Its author.
    pub author: PublicKey,
    /// Its version.
    pub version: VersionId,
    /// Its `ts`.
    pub ts: u64,
    /// The release.
    pub release: Release,
    /// The private group the record was signed for; `None` for a public record.
    pub group: Option<GroupId>,
}

/// The library index in full.
#[derive(Clone, Debug, Default)]
pub struct LibraryIndex {
    /// The library folders.
    pub roots: Vec<LibraryRoot>,
    /// Every file, with its ID.
    pub files: Vec<(i64, LibraryFile)>,
    /// Every track location, with the ID of its file.
    pub tracks: Vec<(i64, TrackLocation)>,
}

impl Store {
    /// Text that changes when the visible records, the trust sets, the node's identities, the profiles, the library
    /// index or the stored blobs may have changed (counts and highest row IDs of the tables they come from, the
    /// follows in order, the folders with their sharing (publicly and with groups), the node's groups with their state
    /// and name, the files' sizes and times, the count and newest time of the stored blobs). Cheap next to reading
    /// them.
    pub fn catalog_stamp(&self) -> Result<String> {
        let g = self.reader_fresh()?;
        let (a, b, c): (String, String, String) = g
            .query_row(
                "SELECT
                   (SELECT count(*) FROM entries WHERE status = 0) || ',' || (SELECT count(*) FROM entries) || ','
                     || (SELECT ifnull(max(rowid), 0) FROM entries) || ',' || (SELECT count(*) FROM records) || ','
                     || (SELECT ifnull(max(entry), 0) FROM records) || ',' || (SELECT count(*) FROM retracts) || ','
                     || (SELECT ifnull(max(entry), 0) FROM retracts) || ',' || (SELECT count(*) FROM registers) || ','
                     || (SELECT ifnull(max(entry), 0) FROM registers) || ',' || (SELECT count(*) FROM identities),
                   (SELECT ifnull(group_concat(hex(key) || ':' || priority, ','), '') FROM follows) || ';'
                     || (SELECT ifnull(group_concat(id || ':' || shared, ','), '') FROM library_roots) || ';'
                     || (SELECT ifnull(group_concat(hex(id) || ':' || state || ':' || name, ','), '') FROM my_groups)
                     || ';' || (SELECT ifnull(group_concat(root || ':' || hex(grp), ','), '') FROM root_groups),
                   (SELECT count(*) || ',' || ifnull(max(id), 0) || ',' || total(size) || ',' || total(mtime)
                      FROM library_files) || ','
                     || (SELECT count(*) FROM track_locations) || ','
                     || (SELECT ifnull(max(rowid), 0) FROM track_locations) || ','
                     || (SELECT count(*) || ',' || ifnull(max(added), 0) FROM blobs)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .db()?;
        Ok(format!("{a};{b};{c}"))
    }

    /// How many rows the store has changed since it was opened, in any table: while it stays the same, so does
    /// [`Store::catalog_stamp`].
    pub fn changes(&self) -> Result<u64> {
        drop(self.reader_fresh()?);
        Ok(self.changes.load(std::sync::atomic::Ordering::Acquire))
    }

    /// Every visible record (valid, not retracted, not superseded) with its release. The rows are read in one read
    /// transaction and decoded after it.
    pub fn visible_releases(&self) -> Result<Vec<VisibleRelease>> {
        type Row = (Vec<u8>, Vec<u8>, Vec<u8>, Option<Vec<u8>>);
        let rows: Vec<Row> = {
            let g = self.reader_fresh()?;
            // The `visible_records` view, written out: the `+` keeps SQLite from walking each author's entries for
            // every record (seconds on thousands of records) instead of looking retracts and supersedes up by target.
            let mut st = g
                .prepare(
                    "SELECT e.id, r.version, e.bytes, e.grp FROM records r JOIN entries e ON e.rowid = r.entry
                     WHERE e.status = 0 AND e.bytes IS NOT NULL
                       AND (e.grp IS NULL
                            OR EXISTS (SELECT 1 FROM group_members m WHERE m.grp = e.grp AND m.key = e.author))
                       AND NOT EXISTS (
                           SELECT 1 FROM retracts x JOIN entries xe ON xe.rowid = x.entry
                           WHERE x.target = e.id AND +xe.author = e.author)
                       AND NOT EXISTS (
                           SELECT 1 FROM records s JOIN entries se ON se.rowid = s.entry
                           WHERE s.supersedes = e.id AND +se.author = e.author AND se.grp IS e.grp
                             AND NOT EXISTS (
                                 SELECT 1 FROM retracts y JOIN entries ye ON ye.rowid = y.entry
                                 WHERE y.target = se.id AND +ye.author = se.author))",
                )
                .db()?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .db()?
                .collect::<rusqlite::Result<_>>()
                .db()?
        };
        let mut out = Vec::with_capacity(rows.len());
        for (id, version, bytes, grp) in rows {
            let e = szn_model::decode_entry(&bytes).map_err(|e| Error::Encoding(e.to_string()))?;
            if let EntryBody::Release(r) = e.body {
                out.push(VisibleRelease {
                    entry: EntryId(b32(&id)?),
                    author: e.author,
                    version: VersionId(b32(&version)?),
                    ts: e.ts,
                    release: *r,
                    group: grp.map(|g| b32(&g).map(GroupId)).transpose()?,
                });
            }
        }
        Ok(out)
    }

    /// The library index in full: folders, files and track locations.
    pub fn library_index(&self) -> Result<LibraryIndex> {
        let g = self.reader()?;
        let mut st = g.prepare("SELECT id, path, shared FROM library_roots ORDER BY id").db()?;
        let roots = st
            .query_map([], |r| {
                Ok(LibraryRoot { id: r.get(0)?, path: bytes_path(&r.get::<_, Vec<u8>>(1)?), shared: r.get(2)? })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        let mut st = g.prepare(&format!("SELECT {FILE_COLUMNS} FROM library_files")).db()?;
        let files = st.query_map([], file_from_row).db()?.collect::<rusqlite::Result<_>>().db()?;
        let mut st = g.prepare(&format!("SELECT {TRACK_COLUMNS}, file FROM track_locations")).db()?;
        let tracks =
            st.query_map([], |r| Ok((r.get(7)?, track_from_row(r)?))).db()?.collect::<rusqlite::Result<_>>().db()?;
        Ok(LibraryIndex { roots, files, tracks })
    }

    /// The active profile of every key that has one (as [`Store::profile`] picks it).
    pub fn profiles(&self) -> Result<HashMap<PublicKey, Profile>> {
        let rows: Vec<(Vec<u8>, Vec<u8>)> = {
            let g = self.reader_fresh()?;
            // Registers of kind 2 are profiles; the latest per author comes first.
            let mut st = g
                .prepare(&format!(
                    "SELECT r.author, e.bytes FROM registers r JOIN entries e ON e.id = r.id
                     WHERE r.kind = 2 AND e.bytes IS NOT NULL AND {}
                     ORDER BY r.author, r.ts DESC, r.id DESC",
                    not_retracted("r")
                ))
                .db()?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).db()?.collect::<rusqlite::Result<_>>().db()?
        };
        let mut out = HashMap::new();
        for (author, bytes) in rows {
            let key = PublicKey(b32(&author)?);
            if out.contains_key(&key) {
                continue;
            }
            let e = szn_model::decode_entry(&bytes).map_err(|e| Error::Encoding(e.to_string()))?;
            if let EntryBody::Profile(p) = e.body {
                out.insert(key, p);
            }
        }
        Ok(out)
    }

    /// What a record's log and AccurateRip results give, else what the node's own audio of its version gives.
    pub fn facts_of(&self, record: &EntryId, version: &VersionId) -> Result<Option<RecordFacts>> {
        let g = self.reader()?;
        let read = |sql: &str, key: &[u8; 32]| {
            g.query_row(sql, [key], |r| Ok(RecordFacts { accurate_rip: r.get(0)?, log_score: r.get(1)? }))
                .optional()
                .db()
        };
        match read("SELECT accurate, log_score FROM record_facts WHERE entry = ?1", &record.0)? {
            Some(f) => Ok(Some(f)),
            None => read("SELECT accurate, log_score FROM version_facts WHERE version = ?1", &version.0),
        }
    }
}
