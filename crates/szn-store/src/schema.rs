//! The database schema.
//!
//! `entries` holds every entry ID the node knows: held entries with their bytes and validity status, and IDs recorded
//! as invalid or refused (bytes dropped). The tables after it are derived from valid entries only: they are filled
//! when an entry becomes valid and emptied when it stops being valid (a revoke arriving, a retract's target turning
//! out to be another author's), so that every view reads them without re-checking validity.

use rusqlite::Connection;
use szn_model::Result;

use crate::Db;

/// Schema version in `PRAGMA user_version`.
const VERSION: i64 = 5;

const SCHEMA: &str = r#"
CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;
-- The identities this node holds a device key for, the main one (meta `identity`) included, in the order added.
CREATE TABLE identities (key BLOB PRIMARY KEY, added INTEGER NOT NULL) WITHOUT ROWID;

-- Every entry ID the node knows. ts and v are u64 values stored with their bits as i64.
CREATE TABLE entries (
    rowid INTEGER PRIMARY KEY,
    id BLOB NOT NULL UNIQUE,
    author BLOB NOT NULL,
    signer BLOB NOT NULL,
    ts INTEGER NOT NULL,
    type TEXT NOT NULL,
    v INTEGER NOT NULL,
    bytes BLOB,               -- entry_bytes; NULL once invalid or refused
    sig BLOB,
    status INTEGER NOT NULL,  -- see entries.rs
    wait_blob BLOB,           -- the keep-list blob a pending entry waits for
    reason TEXT,              -- why invalid or refused
    received INTEGER NOT NULL,
    last_used INTEGER NOT NULL,
    kept INTEGER NOT NULL DEFAULT 0  -- the user acted on it: never dropped (SPEC §6, §9)
);
CREATE INDEX entries_author ON entries (author, status);
CREATE INDEX entries_signer ON entries (author, signer);
CREATE INDEX entries_status_ts ON entries (status, ts);

-- Derived from valid entries.
CREATE TABLE mentions (key BLOB NOT NULL, entry INTEGER NOT NULL, PRIMARY KEY (key, entry)) WITHOUT ROWID;
CREATE INDEX mentions_entry ON mentions (entry);
CREATE TABLE small_blobs (entry INTEGER NOT NULL, blob BLOB NOT NULL, PRIMARY KEY (entry, blob)) WITHOUT ROWID;
CREATE INDEX small_blobs_blob ON small_blobs (blob);
CREATE TABLE records (
    entry INTEGER PRIMARY KEY,
    version BLOB NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    artist TEXT NOT NULL,
    mb_release TEXT,
    vgmdb TEXT,
    supersedes BLOB
);
CREATE INDEX records_version ON records (version);
CREATE INDEX records_mb ON records (mb_release) WHERE mb_release IS NOT NULL;
CREATE INDEX records_vgmdb ON records (vgmdb) WHERE vgmdb IS NOT NULL;
CREATE INDEX records_supersedes ON records (supersedes) WHERE supersedes IS NOT NULL;
CREATE TABLE record_tocs (entry INTEGER NOT NULL, disc INTEGER NOT NULL, toc BLOB NOT NULL, PRIMARY KEY (entry, disc));
CREATE INDEX record_tocs_toc ON record_tocs (toc);
-- The version's tracks (n >= 1) of each record.
CREATE TABLE record_tracks (pcm_id BLOB NOT NULL, entry INTEGER NOT NULL, PRIMARY KEY (pcm_id, entry)) WITHOUT ROWID;
CREATE INDEX record_tracks_entry ON record_tracks (entry);
-- kind: 0 trust/untrust, 1 block/unblock, 2 profile; on: 1 for trust, block and profile.
CREATE TABLE registers (
    entry INTEGER PRIMARY KEY,
    author BLOB NOT NULL,
    kind INTEGER NOT NULL,
    key BLOB,
    on_ INTEGER NOT NULL,
    ts INTEGER NOT NULL,
    id BLOB NOT NULL
);
CREATE INDEX registers_author ON registers (author, kind);
-- target_kind and other_kind: 0 entry, 1 version, 2 track, 3 toc.
CREATE TABLE notes (
    entry INTEGER PRIMARY KEY,
    author BLOB NOT NULL,
    kind TEXT NOT NULL,
    target_kind INTEGER NOT NULL,
    target BLOB NOT NULL,
    other_kind INTEGER,
    other BLOB,
    ts INTEGER NOT NULL,
    id BLOB NOT NULL
);
CREATE INDEX notes_author ON notes (author, kind);
CREATE INDEX notes_target ON notes (target);
CREATE INDEX notes_other ON notes (other) WHERE other IS NOT NULL;
CREATE TABLE retracts (entry INTEGER PRIMARY KEY, target BLOB NOT NULL);
CREATE INDEX retracts_target ON retracts (target);
CREATE TABLE keep_blobs (entry INTEGER PRIMARY KEY, blob BLOB NOT NULL, author BLOB NOT NULL, device BLOB NOT NULL);
CREATE INDEX keep_blobs_blob ON keep_blobs (blob);
-- SPEC §11: one row per release record (rowid = entries.rowid), its normalised fields joined by newlines, which a
-- normalised query never contains, so no match spans two fields.
CREATE VIRTUAL TABLE search USING fts5 (norm, tokenize = 'trigram');

-- Releases that are valid, not retracted and not superseded (SPEC §5).
CREATE VIEW visible_records AS
SELECT r.entry, r.version, r.kind, r.title, r.artist, r.mb_release, r.vgmdb, e.id, e.author
FROM records r JOIN entries e ON e.rowid = r.entry
WHERE NOT EXISTS (
        SELECT 1 FROM retracts x JOIN entries xe ON xe.rowid = x.entry WHERE x.target = e.id AND xe.author = e.author)
  AND NOT EXISTS (
        SELECT 1 FROM records s JOIN entries se ON se.rowid = s.entry
        WHERE s.supersedes = e.id AND se.author = e.author
          AND NOT EXISTS (
                SELECT 1 FROM retracts y JOIN entries ye ON ye.rowid = y.entry
                WHERE y.target = se.id AND ye.author = se.author));

-- Blobs, in pieces of 1 MiB, each compressed with zstd when that makes it smaller.
CREATE TABLE blobs (hash BLOB PRIMARY KEY, size INTEGER NOT NULL, added INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE blob_pieces (
    hash BLOB NOT NULL,
    k INTEGER NOT NULL,
    zstd INTEGER NOT NULL,
    data BLOB NOT NULL,
    PRIMARY KEY (hash, k)
) WITHOUT ROWID;

-- Keys the user follows, in priority order (0 first).
CREATE TABLE follows (key BLOB PRIMARY KEY, priority INTEGER NOT NULL) WITHOUT ROWID;
-- Ranking inputs (SPEC §7): what a record's log and AccurateRip give, from the rip crate; what the user's own audio
-- gives once held.
CREATE TABLE record_facts (entry BLOB PRIMARY KEY, accurate INTEGER NOT NULL, log_score INTEGER) WITHOUT ROWID;
CREATE TABLE version_facts (version BLOB PRIMARY KEY, accurate INTEGER NOT NULL, log_score INTEGER) WITHOUT ROWID;
CREATE TABLE version_use (version BLOB PRIMARY KEY, last_used INTEGER NOT NULL) WITHOUT ROWID;
-- Tracks with verified pieces in the download store (library tracks are in track_locations).
CREATE TABLE held_tracks (pcm_id BLOB PRIMARY KEY, since INTEGER NOT NULL) WITHOUT ROWID;

-- The library index. Paths are raw bytes (OS strings); ZIP member names are the raw bytes of the central directory.
CREATE TABLE library_roots (id INTEGER PRIMARY KEY, path BLOB NOT NULL UNIQUE, shared INTEGER NOT NULL);
CREATE TABLE library_files (
    id INTEGER PRIMARY KEY,
    root INTEGER NOT NULL REFERENCES library_roots (id) ON DELETE CASCADE,
    path BLOB NOT NULL,             -- relative path of the file, or of the ZIP for a member
    member BLOB,                    -- raw member name; NULL for a plain file
    member_key BLOB NOT NULL,       -- member, or empty for a plain file (for the unique key)
    name TEXT,                      -- the member name as decoded, for display
    size INTEGER NOT NULL,
    mtime INTEGER NOT NULL,         -- Unix ms (of the ZIP for a member)
    crc32 INTEGER,                  -- members: the central directory CRC-32
    blake3 BLOB,                    -- BLAKE3 of the file's bytes, when known
    audio_hash BLOB,                -- hash of the raw audio bytes, so a tag edit needs no decode
    seen INTEGER NOT NULL,          -- last scan that found it
    UNIQUE (root, path, member_key)
);
CREATE INDEX library_files_blake3 ON library_files (blake3) WHERE blake3 IS NOT NULL;
CREATE INDEX library_files_audio ON library_files (audio_hash) WHERE audio_hash IS NOT NULL;
CREATE TABLE track_locations (
    file INTEGER NOT NULL REFERENCES library_files (id) ON DELETE CASCADE,
    start INTEGER NOT NULL,         -- first frame in the file
    stop INTEGER,                   -- frame after the last; NULL for the end of the file
    pcm_id BLOB NOT NULL,
    rate INTEGER NOT NULL,
    bits INTEGER NOT NULL,
    channels INTEGER NOT NULL,
    frames INTEGER NOT NULL,
    PRIMARY KEY (file, start)
);
CREATE INDEX track_locations_pcm ON track_locations (pcm_id);
"#;

/// The schema version [`SCHEMA`] makes.
const BASE_VERSION: i64 = 2;

/// The changes from each version to the next, from [`BASE_VERSION`] on.
const MIGRATIONS: [&str; 3] = [
    // 3: the per-author limits the user sets (SPEC §6), in bytes of small blobs.
    "CREATE TABLE author_limits (key BLOB PRIMARY KEY, bytes INTEGER NOT NULL) WITHOUT ROWID;",
    // 4: the files downloads wrote besides the releases' tracks (SPEC §10): the library scan never decodes them.
    "CREATE TABLE download_extras (blake3 BLOB PRIMARY KEY, size INTEGER NOT NULL, added INTEGER NOT NULL) WITHOUT ROWID;
     CREATE INDEX download_extras_size ON download_extras (size);",
    // 5: private groups (SPEC §13).
    MIGRATION_5,
];

/// Private groups (SPEC §13): each entry's group (`grp`, NULL for a public entry; a charter's is its own ID), the
/// certificates and `peer` entries derived from valid group entries, the groups the node is in, the founder's invites,
/// and the groups each library folder is shared with. Records count only while their author is a member, and a
/// `supersedes` only within its own group.
const MIGRATION_5: &str = r#"
ALTER TABLE entries ADD COLUMN grp BLOB;
CREATE INDEX entries_grp ON entries (grp, author) WHERE grp IS NOT NULL;

-- Valid `member` (on_ = 1) and `unmember` (on_ = 0) entries.
CREATE TABLE group_certs (
    entry INTEGER PRIMARY KEY,
    grp BLOB NOT NULL,
    author BLOB NOT NULL,
    key BLOB NOT NULL,
    on_ INTEGER NOT NULL,
    name TEXT,
    ts INTEGER NOT NULL,
    id BLOB NOT NULL
);
CREATE INDEX group_certs_key ON group_certs (grp, key);
-- Valid `peer` entries.
CREATE TABLE group_peers (
    entry INTEGER PRIMARY KEY,
    grp BLOB NOT NULL,
    author BLOB NOT NULL,
    signer BLOB NOT NULL,
    peer BLOB NOT NULL,
    name TEXT,
    ts INTEGER NOT NULL,
    id BLOB NOT NULL
);
CREATE INDEX group_peers_signer ON group_peers (grp, signer);

-- Every blob a valid entry names (release files of any size, keep lists, avatars): a stored blob only entries of
-- groups name is served only by those groups' nodes.
CREATE TABLE entry_blobs (blob BLOB NOT NULL, entry INTEGER NOT NULL, PRIMARY KEY (blob, entry)) WITHOUT ROWID;
CREATE INDEX entry_blobs_entry ON entry_blobs (entry);

-- A group's founder: the author of its valid charter.
CREATE VIEW group_founders AS
SELECT id AS grp, author AS key, ts FROM entries WHERE type = 'group' AND status = 0 AND grp = id;
-- The members of each group: the founder, and each key whose active certificate entry by the founder is a `member`.
CREATE VIEW group_members AS
SELECT f.grp, f.key, 1 AS founder, f.ts AS since, NULL AS cert FROM group_founders f
UNION ALL
SELECT c.grp, c.key, 0, c.ts, c.id FROM group_certs c JOIN group_founders f ON f.grp = c.grp AND f.key = c.author
WHERE c.on_ = 1 AND c.key != f.key
  AND NOT EXISTS (SELECT 1 FROM group_certs d WHERE d.grp = c.grp AND d.key = c.key AND d.author = c.author
                  AND (d.ts > c.ts OR (d.ts = c.ts AND d.id > c.id)));
-- The `peer` entries that count: the active one per (group, signer), while its author is a member.
CREATE VIEW group_nodes AS
SELECT p.grp, p.author, p.signer, p.peer, p.name, p.ts, p.id FROM group_peers p
WHERE EXISTS (SELECT 1 FROM group_members m WHERE m.grp = p.grp AND m.key = p.author)
  AND NOT EXISTS (SELECT 1 FROM group_peers q WHERE q.grp = p.grp AND q.signer = p.signer
                  AND (q.ts > p.ts OR (q.ts = p.ts AND q.id > p.id)));

DROP VIEW IF EXISTS visible_records;
CREATE VIEW visible_records AS
SELECT r.entry, r.version, r.kind, r.title, r.artist, r.mb_release, r.vgmdb, e.id, e.author, e.grp
FROM records r JOIN entries e ON e.rowid = r.entry
WHERE (e.grp IS NULL OR EXISTS (SELECT 1 FROM group_members m WHERE m.grp = e.grp AND m.key = e.author))
  AND NOT EXISTS (
        SELECT 1 FROM retracts x JOIN entries xe ON xe.rowid = x.entry WHERE x.target = e.id AND xe.author = e.author)
  AND NOT EXISTS (
        SELECT 1 FROM records s JOIN entries se ON se.rowid = s.entry
        WHERE s.supersedes = e.id AND se.author = e.author AND se.grp IS e.grp
          AND NOT EXISTS (
                SELECT 1 FROM retracts y JOIN entries ye ON ye.rowid = y.entry
                WHERE y.target = se.id AND ye.author = se.author));

-- The groups the node is in. state: 0 joining, 1 joined, 2 refused, 3 removed. invite: the invite's CBOR while
-- joining. folder: the group folder's path (raw bytes).
CREATE TABLE my_groups (
    id BLOB PRIMARY KEY,
    name TEXT NOT NULL,
    founder BLOB NOT NULL,
    identity BLOB NOT NULL,
    state INTEGER NOT NULL,
    folder BLOB,
    joined INTEGER NOT NULL,
    invite BLOB,
    error TEXT
) WITHOUT ROWID;
-- The founder's invites: data is the invite's CBOR.
CREATE TABLE group_invites (
    token BLOB PRIMARY KEY,
    grp BLOB NOT NULL,
    name TEXT,
    data BLOB NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    used INTEGER,
    used_by BLOB,
    cancelled INTEGER
) WITHOUT ROWID;
-- The groups a library folder is shared with.
CREATE TABLE root_groups (
    root INTEGER NOT NULL REFERENCES library_roots (id) ON DELETE CASCADE,
    grp BLOB NOT NULL,
    PRIMARY KEY (root, grp)
) WITHOUT ROWID;
"#;
/// `entries.cached`: entries stored while their author was not replicated (a `Find` answer), the unknown-author cache
/// (SPEC §9). The others are the author's feed, dropped once the author leaves the replicated feeds (SPEC §6); those
/// held before the column existed count as feed entries, so that the feeds of authors already left are dropped too.
/// It is added wherever it is missing, without a new schema version, so that it never takes a version number another
/// change needs and builds that know only this version still open the database.
fn ensure_cached(conn: &Connection) -> Result<()> {
    let has: i64 = conn
        .query_row("SELECT count(*) FROM pragma_table_info('entries') WHERE name = 'cached'", [], |r| r.get(0))
        .db()?;
    if has == 0 {
        conn.execute_batch(
            "ALTER TABLE entries ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
             CREATE INDEX IF NOT EXISTS entries_cached ON entries (author) WHERE cached = 1;",
        )
        .db()?;
    }
    Ok(())
}

/// Sets the connection up, creates the schema in a new database and brings an older one up to date.
pub(crate) fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )
    .db()?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).db()?;
    if version == VERSION {
        return ensure_cached(conn);
    }
    if version != 0 && !(BASE_VERSION..VERSION).contains(&version) {
        return Err(szn_model::Error::Unsupported(format!("database schema version {version}")));
    }
    let tx = conn.unchecked_transaction().db()?;
    let from = if version == 0 {
        tx.execute_batch(SCHEMA).db()?;
        BASE_VERSION
    } else {
        version
    };
    for step in &MIGRATIONS[(from - BASE_VERSION) as usize..] {
        tx.execute_batch(step).db()?;
    }
    if from < 5 {
        fill_entry_blobs(&tx)?;
    }
    ensure_cached(&tx)?;
    tx.pragma_update(None, "user_version", VERSION).db()?;
    tx.commit().db()
}

/// Fills `entry_blobs` (version 5) from the valid entries stored before it.
fn fill_entry_blobs(conn: &Connection) -> Result<()> {
    let mut st = conn
        .prepare("SELECT rowid, bytes FROM entries WHERE status = 0 AND bytes IS NOT NULL AND type IN ('release', 'revoke', 'profile')")
        .db()?;
    let rows: Vec<(i64, Vec<u8>)> =
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).db()?.collect::<rusqlite::Result<_>>().db()?;
    let mut ins = conn.prepare("INSERT OR IGNORE INTO entry_blobs (blob, entry) VALUES (?1, ?2)").db()?;
    for (rowid, bytes) in rows {
        let Ok(entry) = szn_model::decode_entry(&bytes) else { continue };
        for b in szn_model::refs::blobs(&entry) {
            ins.execute(rusqlite::params![b.0, rowid]).db()?;
        }
    }
    Ok(())
}
