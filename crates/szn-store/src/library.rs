//! The library index: library folders, the files in them (ZIP members with their raw name bytes, SPEC §11), and
//! where each track's audio is (file, first frame, end frame).
//!
//! The audio crate scans the folders and fills the index; the store keeps it and answers "where is this `pcm_id`".
//! A file is found again by (root, relative path, member name); its size, mtime and, for a ZIP member, the central
//! directory CRC-32 tell whether it changed. A changed file loses its tracks until they are set again. Files are
//! also found by the hash of their raw audio bytes, so that a tag edit needs no decode.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, params};
use szn_model::{FileRef, GroupId, PcmFormat, PcmId, Result};

use crate::entries::{i, u};
use crate::{Db, Store};

/// A path as stored in the index: its bytes on Unix, WTF-8 on Windows (lossless both ways).
pub(crate) fn path_bytes(p: &Path) -> Vec<u8> {
    szn_sys::path::to_bytes(p.as_os_str())
}

pub(crate) fn bytes_path(b: &[u8]) -> PathBuf {
    szn_sys::path::from_bytes(b)
}

/// Which library folders a lookup reads: every one (the user's own use), those shared publicly (the public node),
/// those shared with a group (its node, SPEC §13), or those shared with anyone (what the caches may keep).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shares {
    /// Every folder.
    All,
    /// Folders shared publicly.
    Public,
    /// Folders shared with the group.
    Group(GroupId),
    /// Folders shared publicly or with any group.
    Any,
}

impl Shares {
    /// [`Shares::Public`] or [`Shares::All`].
    pub fn shared_only(shared: bool) -> Self {
        if shared { Shares::Public } else { Shares::All }
    }

    /// The SQL parameters of [`ROOT_IN`]: the kind and the group's ID.
    fn params(self) -> (i64, Vec<u8>) {
        match self {
            Shares::All => (0, Vec::new()),
            Shares::Public => (1, Vec::new()),
            Shares::Group(g) => (2, g.0.to_vec()),
            Shares::Any => (3, Vec::new()),
        }
    }
}

/// Whether the library folder `r` is in the scope of [`Shares::params`] bound to `?2` and `?3`.
const ROOT_IN: &str = "(?2 = 0 OR (?2 = 1 AND r.shared) OR (?2 = 2 AND EXISTS (SELECT 1 FROM root_groups rg
                       WHERE rg.root = r.id AND rg.grp = ?3)) OR (?2 = 3 AND (r.shared OR EXISTS (SELECT 1
                       FROM root_groups rg WHERE rg.root = r.id))))";

/// A library folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryRoot {
    /// Its ID in the index.
    pub id: i64,
    /// The folder.
    pub path: PathBuf,
    /// Whether its audio and files are served to peers.
    pub shared: bool,
}

/// One file of a library folder: a plain file, or a member of a ZIP file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryFile {
    /// The library folder's ID.
    pub root: i64,
    /// The file's path relative to the folder (the ZIP's, for a member).
    pub path: PathBuf,
    /// For a ZIP member: its name exactly as stored in the central directory.
    pub member: Option<Vec<u8>>,
    /// The member name as decoded (UTF-8 flag, or detected encoding such as CP932).
    pub name: Option<String>,
    /// Size in bytes (uncompressed, for a member).
    pub size: u64,
    /// Modification time, Unix ms (of the ZIP, for a member).
    pub mtime_ms: u64,
    /// For a member: the central directory CRC-32.
    pub crc32: Option<u32>,
    /// BLAKE3 of the bytes, when known (the file is then served as that blob).
    pub blake3: Option<[u8; 32]>,
    /// The hash of the raw audio bytes (without tags), when known.
    pub audio_hash: Option<[u8; 32]>,
}

/// Where one track's audio is in a library file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrackLocation {
    /// The track's first frame in the file (0 for a track file).
    pub start: u64,
    /// The frame after its last; `None` for the end of the file.
    pub stop: Option<u64>,
    /// The track.
    pub pcm_id: PcmId,
    /// Its format.
    pub format: PcmFormat,
    /// Its number of frames.
    pub frames: u64,
}

pub(crate) fn file_from_row(r: &Row<'_>) -> rusqlite::Result<(i64, LibraryFile)> {
    let opt32 = |v: Option<Vec<u8>>| v.and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok());
    Ok((
        r.get(0)?,
        LibraryFile {
            root: r.get(1)?,
            path: bytes_path(&r.get::<_, Vec<u8>>(2)?),
            member: r.get(3)?,
            name: r.get(4)?,
            size: u(r.get(5)?),
            mtime_ms: u(r.get(6)?),
            crc32: r.get::<_, Option<i64>>(7)?.map(|c| c as u32),
            blake3: opt32(r.get(8)?),
            audio_hash: opt32(r.get(9)?),
        },
    ))
}

pub(crate) const FILE_COLUMNS: &str = "id, root, path, member, name, size, mtime, crc32, blake3, audio_hash";

pub(crate) fn track_from_row(r: &Row<'_>) -> rusqlite::Result<TrackLocation> {
    let pcm: Vec<u8> = r.get(2)?;
    Ok(TrackLocation {
        start: u(r.get(0)?),
        stop: r.get::<_, Option<i64>>(1)?.map(u),
        pcm_id: PcmId(pcm.as_slice().try_into().unwrap_or([0; 32])),
        format: PcmFormat { rate: r.get(3)?, bits: r.get(4)?, channels: r.get(5)? },
        frames: u(r.get(6)?),
    })
}

pub(crate) const TRACK_COLUMNS: &str = "start, stop, pcm_id, rate, bits, channels, frames";

/// Track counts of a library folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrackStats {
    /// Files holding at least one track.
    pub files: u64,
    /// Track locations.
    pub tracks: u64,
    /// Distinct `pcm_id`s.
    pub pcm_ids: u64,
}

/// Plain library files with this BLAKE3, as absolute paths with their indexed size.
pub(crate) fn blob_files(conn: &Connection, hash: &szn_model::BlobHash) -> Result<Vec<(PathBuf, u64)>> {
    let mut st = conn
        .prepare_cached(
            "SELECT r.path, f.path, f.size FROM library_files f JOIN library_roots r ON r.id = f.root
             WHERE f.blake3 = ?1 AND f.member IS NULL",
        )
        .db()?;
    let rows =
        st.query_map([hash.0], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?))).db()?;
    rows.map(|row| {
        let (root, rel, size) = row.db()?;
        Ok((bytes_path(&root).join(bytes_path(&rel)), u(size)))
    })
    .collect()
}

/// Moves the files of folder `from` whose path lies below `below` to folder `to`, with their tracks: the rest of the
/// path joined to `prefix`. A file `to` already holds at that place stays, and the moved one is dropped. Returns how
/// many moved.
fn move_files(conn: &Connection, from: i64, below: &Path, to: i64, prefix: &Path) -> Result<usize> {
    // Bytes first (a superset: `a/bc` starts with the bytes of `a/b`), then by path components.
    let start = path_bytes(below);
    let rows: Vec<(i64, Vec<u8>, Vec<u8>)> = {
        let mut st = conn
            .prepare("SELECT id, path, member_key FROM library_files WHERE root = ?1 AND substr(path, 1, ?2) = ?3")
            .db()?;
        st.query_map(params![from, start.len() as i64, start], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?
    };
    let mut n = 0;
    for (id, path, key) in rows {
        let Ok(rest) = bytes_path(&path).strip_prefix(below).map(|r| prefix.join(r)) else { continue };
        let moved = path_bytes(&rest);
        let taken = conn
            .query_row(
                "SELECT 1 FROM library_files WHERE root = ?1 AND path = ?2 AND member_key = ?3",
                params![to, moved, key],
                |_| Ok(()),
            )
            .optional()
            .db()?
            .is_some();
        if taken {
            conn.execute("DELETE FROM library_files WHERE id = ?1", [id]).db()?;
        } else {
            conn.execute("UPDATE library_files SET root = ?2, path = ?3 WHERE id = ?1", params![id, to, moved]).db()?;
            n += 1;
        }
    }
    Ok(n)
}

impl Store {
    /// Adds a library folder (or changes whether it is shared) and returns its ID. A file is indexed once, under the
    /// deepest library folder (SPEC §10): what the folders it is in held below it is now its own, with no decode.
    pub fn add_root(&self, path: &Path, shared: bool) -> Result<i64> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        tx.execute(
            "INSERT INTO library_roots (path, shared) VALUES (?1, ?2)
             ON CONFLICT (path) DO UPDATE SET shared = ?2",
            params![path_bytes(path), shared],
        )
        .db()?;
        let id: i64 =
            tx.query_row("SELECT id FROM library_roots WHERE path = ?1", [path_bytes(path)], |r| r.get(0)).db()?;
        let mut outer: Vec<(i64, PathBuf)> = {
            let mut st = tx.prepare("SELECT id, path FROM library_roots WHERE id != ?1").db()?;
            st.query_map([id], |r| Ok((r.get(0)?, bytes_path(&r.get::<_, Vec<u8>>(1)?))))
                .db()?
                .collect::<rusqlite::Result<Vec<_>>>()
                .db()?
        };
        outer.retain(|(_, p)| p != path && path.starts_with(p));
        // The deepest first: where two held the same file, its row is the one kept.
        outer.sort_by_key(|(_, p)| std::cmp::Reverse(p.components().count()));
        for (o, p) in outer {
            if let Ok(below) = path.strip_prefix(&p) {
                move_files(&tx, o, below, id, Path::new(""))?;
            }
        }
        tx.commit().db()?;
        Ok(id)
    }

    /// The library folders.
    pub fn roots(&self) -> Result<Vec<LibraryRoot>> {
        let g = self.reader()?;
        let mut st = g.prepare("SELECT id, path, shared FROM library_roots ORDER BY id").db()?;
        let rows = st
            .query_map([], |r| {
                Ok(LibraryRoot { id: r.get(0)?, path: bytes_path(&r.get::<_, Vec<u8>>(1)?), shared: r.get(2)? })
            })
            .db()?;
        rows.collect::<rusqlite::Result<_>>().db()
    }

    /// Removes a library folder with its files and tracks.
    pub fn remove_root(&self, id: i64) -> Result<()> {
        self.lock().conn.execute("DELETE FROM library_roots WHERE id = ?1", [id]).db().map(|_| ())
    }

    /// Removes a library folder that lies in folder `into`, at `prefix` (its path relative to `into`): its files and
    /// tracks are now `into`'s, at `prefix` joined with their path, with no decode.
    pub fn remove_root_into(&self, id: i64, into: i64, prefix: &Path) -> Result<()> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        move_files(&tx, id, Path::new(""), into, prefix)?;
        tx.execute("DELETE FROM library_roots WHERE id = ?1", [id]).db()?;
        tx.commit().db()
    }

    /// Moves the files of folder `from` whose path lies below `below` to folder `to`, at the rest of their path, with
    /// their tracks: a library folder added inside another while that one was scanned takes what the scan wrote
    /// there. A file `to` already holds at that place stays, and the moved one is dropped. Returns how many moved.
    pub fn move_files(&self, from: i64, below: &Path, to: i64) -> Result<usize> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        let n = move_files(&tx, from, below, to, Path::new(""))?;
        tx.commit().db()?;
        Ok(n)
    }

    /// Adds or updates a file, marking it seen at `seen_ms`, and returns its ID. When its size, mtime or CRC-32
    /// changed, its tracks are dropped (set them again with [`Store::set_tracks`]).
    pub fn put_file(&self, file: &LibraryFile, seen_ms: u64) -> Result<i64> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        let path = path_bytes(&file.path);
        let key = file.member.clone().unwrap_or_default();
        let old: Option<(i64, i64, i64, Option<i64>)> = tx
            .query_row(
                "SELECT id, size, mtime, crc32 FROM library_files WHERE root = ?1 AND path = ?2 AND member_key = ?3",
                params![file.root, path, key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .db()?;
        let crc = file.crc32.map(i64::from);
        let id = match old {
            Some((id, size, mtime, old_crc)) => {
                if (size, mtime, old_crc) != (i(file.size), i(file.mtime_ms), crc) {
                    tx.execute("DELETE FROM track_locations WHERE file = ?1", [id]).db()?;
                }
                tx.execute(
                    "UPDATE library_files SET name = ?2, size = ?3, mtime = ?4, crc32 = ?5, blake3 = ?6, audio_hash = ?7,
                         seen = ?8
                     WHERE id = ?1",
                    params![id, file.name, i(file.size), i(file.mtime_ms), crc, file.blake3, file.audio_hash, i(seen_ms)],
                )
                .db()?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO library_files
                         (root, path, member, member_key, name, size, mtime, crc32, blake3, audio_hash, seen)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        file.root,
                        path,
                        file.member,
                        key,
                        file.name,
                        i(file.size),
                        i(file.mtime_ms),
                        crc,
                        file.blake3,
                        file.audio_hash,
                        i(seen_ms)
                    ],
                )
                .db()?;
                tx.last_insert_rowid()
            }
        };
        tx.commit().db()?;
        Ok(id)
    }

    /// A file by its place: folder, relative path, and member name for a ZIP member.
    pub fn file(&self, root: i64, path: &Path, member: Option<&[u8]>) -> Result<Option<(i64, LibraryFile)>> {
        let g = self.reader()?;
        g.query_row(
            &format!("SELECT {FILE_COLUMNS} FROM library_files WHERE root = ?1 AND path = ?2 AND member_key = ?3"),
            params![root, path_bytes(path), member.unwrap_or_default()],
            file_from_row,
        )
        .optional()
        .db()
    }

    /// The files of a folder, by path and member name.
    pub fn files(&self, root: i64) -> Result<Vec<(i64, LibraryFile)>> {
        let g = self.reader()?;
        let mut st = g
            .prepare(&format!("SELECT {FILE_COLUMNS} FROM library_files WHERE root = ?1 ORDER BY path, member_key"))
            .db()?;
        st.query_map([root], file_from_row).db()?.collect::<rusqlite::Result<_>>().db()
    }

    /// When the latest of these files was written ([`Store::put_file`]'s `seen_ms`; an unchanged file is not written
    /// again), 0 for none.
    pub fn last_seen(&self, ids: &[i64]) -> Result<u64> {
        let g = self.reader()?;
        let mut st = g.prepare_cached("SELECT seen FROM library_files WHERE id = ?1").db()?;
        let mut last = 0;
        for id in ids {
            if let Some(s) = st.query_row([id], |r| r.get::<_, i64>(0)).optional().db()? {
                last = last.max(u(s));
            }
        }
        Ok(last)
    }

    /// Removes a file and its tracks.
    pub fn remove_file(&self, id: i64) -> Result<()> {
        self.lock().conn.execute("DELETE FROM library_files WHERE id = ?1", [id]).db().map(|_| ())
    }

    /// Removes the files of a folder not seen since `seen_ms` (after a full scan), and returns how many.
    pub fn remove_unseen(&self, root: i64, seen_ms: u64) -> Result<usize> {
        let g = self.lock();
        g.conn.execute("DELETE FROM library_files WHERE root = ?1 AND seen < ?2", params![root, i(seen_ms)]).db()
    }

    /// Replaces the tracks of a file.
    pub fn set_tracks(&self, file: i64, tracks: &[TrackLocation]) -> Result<()> {
        let g = self.lock();
        let tx = g.conn.unchecked_transaction().db()?;
        tx.execute("DELETE FROM track_locations WHERE file = ?1", [file]).db()?;
        {
            let mut st = tx
                .prepare(&format!(
                    "INSERT INTO track_locations (file, {TRACK_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"
                ))
                .db()?;
            for t in tracks {
                st.execute(params![
                    file,
                    i(t.start),
                    t.stop.map(i),
                    t.pcm_id.0,
                    t.format.rate,
                    t.format.bits,
                    t.format.channels,
                    i(t.frames)
                ])
                .db()?;
            }
        }
        tx.commit().db()
    }

    /// The tracks of a file, by first frame.
    pub fn tracks(&self, file: i64) -> Result<Vec<TrackLocation>> {
        let g = self.reader()?;
        let mut st =
            g.prepare(&format!("SELECT {TRACK_COLUMNS} FROM track_locations WHERE file = ?1 ORDER BY start")).db()?;
        st.query_map([file], track_from_row).db()?.collect::<rusqlite::Result<_>>().db()
    }

    /// The tracks of another file with the same raw audio bytes, if one has them (a tag edit or a copy needs no
    /// decode).
    pub fn tracks_by_audio_hash(&self, audio_hash: &[u8; 32]) -> Result<Option<Vec<TrackLocation>>> {
        let file: Option<i64> = {
            let g = self.reader()?;
            g.query_row(
                "SELECT f.id FROM library_files f WHERE f.audio_hash = ?1
                       AND EXISTS (SELECT 1 FROM track_locations t WHERE t.file = f.id) LIMIT 1",
                [audio_hash],
                |r| r.get(0),
            )
            .optional()
            .db()?
        };
        file.map(|f| self.tracks(f)).transpose()
    }

    /// Where a track is in the library: each file holding it, with the track's place in it. `shared_only` leaves out
    /// folders that are not shared (for serving peers).
    pub fn locations(&self, pcm_id: &PcmId, shared_only: bool) -> Result<Vec<(FileRef, TrackLocation)>> {
        self.locations_in(pcm_id, Shares::shared_only(shared_only))
    }

    /// [`Store::locations`] in the folders of `shares`.
    pub fn locations_in(&self, pcm_id: &PcmId, shares: Shares) -> Result<Vec<(FileRef, TrackLocation)>> {
        let g = self.reader()?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT {}, r.path, f.path, f.member FROM track_locations t
                 JOIN library_files f ON f.id = t.file JOIN library_roots r ON r.id = f.root
                 WHERE t.pcm_id = ?1 AND {ROOT_IN} ORDER BY f.id, t.start",
                TRACK_COLUMNS.split(", ").map(|c| format!("t.{c}")).collect::<Vec<_>>().join(", ")
            ))
            .db()?;
        let (kind, grp) = shares.params();
        let rows = st
            .query_map(params![pcm_id.0, kind, grp], |r| {
                let t = track_from_row(r)?;
                let root = bytes_path(&r.get::<_, Vec<u8>>(7)?);
                let rel = bytes_path(&r.get::<_, Vec<u8>>(8)?);
                let member: Option<Vec<u8>> = r.get(9)?;
                let path = root.join(rel);
                let file = match member {
                    Some(raw_name) => FileRef::ZipMember { zip: path, raw_name },
                    None => FileRef::Path(path),
                };
                Ok((file, t))
            })
            .db()?;
        rows.collect::<rusqlite::Result<_>>().db()
    }

    /// The files (plain files and ZIP members) whose BLAKE3 is `hash`, with their folder and ID. `shared_only` leaves
    /// out folders that are not shared (for serving peers).
    pub fn files_by_blake3(
        &self,
        hash: &szn_model::BlobHash,
        shared_only: bool,
    ) -> Result<Vec<(LibraryRoot, i64, LibraryFile)>> {
        self.files_by_blake3_in(hash, Shares::shared_only(shared_only))
    }

    /// [`Store::files_by_blake3`] in the folders of `shares`.
    pub fn files_by_blake3_in(
        &self,
        hash: &szn_model::BlobHash,
        shares: Shares,
    ) -> Result<Vec<(LibraryRoot, i64, LibraryFile)>> {
        let g = self.reader()?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT {}, r.path, r.shared FROM library_files f JOIN library_roots r ON r.id = f.root
                 WHERE f.blake3 = ?1 AND {ROOT_IN} ORDER BY f.id",
                FILE_COLUMNS.split(", ").map(|c| format!("f.{c}")).collect::<Vec<_>>().join(", ")
            ))
            .db()?;
        let (kind, grp) = shares.params();
        let rows = st
            .query_map(params![hash.0, kind, grp], |r| {
                let (id, file) = file_from_row(r)?;
                let root =
                    LibraryRoot { id: file.root, path: bytes_path(&r.get::<_, Vec<u8>>(10)?), shared: r.get(11)? };
                Ok((root, id, file))
            })
            .db()?;
        rows.collect::<rusqlite::Result<_>>().db()
    }

    /// Track counts of a folder: files holding tracks, track locations, distinct `pcm_id`s.
    pub fn track_stats(&self, root: i64) -> Result<TrackStats> {
        let g = self.reader()?;
        g.query_row(
            "SELECT count(DISTINCT t.file), count(*), count(DISTINCT t.pcm_id)
                 FROM track_locations t JOIN library_files f ON f.id = t.file WHERE f.root = ?1",
            [root],
            |r| Ok(TrackStats { files: u(r.get(0)?), tracks: u(r.get(1)?), pcm_ids: u(r.get(2)?) }),
        )
        .db()
    }

    /// Whether any library folder (shared or not) holds the track.
    pub fn in_library(&self, pcm_id: &PcmId) -> Result<bool> {
        let g = self.reader()?;
        let n: Option<i64> = g
            .query_row("SELECT 1 FROM track_locations WHERE pcm_id = ?1 LIMIT 1", [pcm_id.0], |r| r.get(0))
            .optional()
            .db()?;
        Ok(n.is_some())
    }

    /// Whether a library folder holds the track in its index (on disk or not); `shared_only` counts only shared
    /// folders: what the node may serve, from a cached copy too.
    pub fn holds_track(&self, pcm_id: &PcmId, shared_only: bool) -> Result<bool> {
        self.holds_track_in(pcm_id, Shares::shared_only(shared_only))
    }

    /// Whether a blob of the store (not a library file) may be served in `shares` (SPEC §13): by a group's node when an
    /// entry of the group names it; by the public node unless only entries of groups name it.
    pub fn blob_in(&self, hash: &szn_model::BlobHash, shares: Shares) -> Result<bool> {
        let named = |grp: &str| {
            format!(
                "EXISTS (SELECT 1 FROM entry_blobs b JOIN entries e ON e.rowid = b.entry WHERE b.blob = ?1 AND {grp})"
            )
        };
        let g = self.reader()?;
        let ok: bool = match shares {
            Shares::All | Shares::Any => true,
            Shares::Public => g
                .prepare_cached(&format!("SELECT NOT {} OR {}", named("e.grp IS NOT NULL"), named("e.grp IS NULL")))
                .db()?
                .query_row([hash.0], |r| r.get(0))
                .db()?,
            Shares::Group(id) => g
                .prepare_cached(&format!("SELECT {}", named("e.grp = ?2")))
                .db()?
                .query_row(params![hash.0, id.0], |r| r.get(0))
                .db()?,
        };
        Ok(ok)
    }

    /// [`Store::holds_track`] in the folders of `shares`.
    pub fn holds_track_in(&self, pcm_id: &PcmId, shares: Shares) -> Result<bool> {
        let g = self.reader()?;
        let (kind, grp) = shares.params();
        let n: Option<i64> = g
            .prepare_cached(&format!(
                "SELECT 1 FROM track_locations t JOIN library_files f ON f.id = t.file
                 JOIN library_roots r ON r.id = f.root WHERE t.pcm_id = ?1 AND {ROOT_IN} LIMIT 1"
            ))
            .db()?
            .query_row(params![pcm_id.0, kind, grp], |r| r.get(0))
            .optional()
            .db()?;
        Ok(n.is_some())
    }

    /// Records files a download writes besides the release's tracks (extras), by BLAKE3 and size: the library scan
    /// hashes such a file and never reads it as audio (SPEC §10). Bytes the index already holds as an audio file with
    /// tracks are not recorded (the user's own file: a record cannot hide it).
    pub fn add_download_extras(&self, files: &[([u8; 32], u64)]) -> Result<()> {
        let now = self.now();
        let mut g = self.lock();
        let tx = g.conn.transaction().db()?;
        {
            let mut st = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO download_extras (blake3, size, added) SELECT ?1, ?2, ?3
                     WHERE NOT EXISTS (SELECT 1 FROM library_files f JOIN track_locations t ON t.file = f.id
                                       WHERE f.blake3 = ?1 AND f.size = ?2)",
                )
                .db()?;
            for (hash, size) in files {
                st.execute(params![hash, i(*size), i(now)]).db()?;
            }
        }
        tx.commit().db()
    }

    /// Whether some download extra has this size (a file of another size is not one).
    pub fn download_extra_size(&self, size: u64) -> Result<bool> {
        let g = self.reader()?;
        let n: Option<i64> = g
            .prepare_cached("SELECT 1 FROM download_extras WHERE size = ?1 LIMIT 1")
            .db()?
            .query_row([i(size)], |r| r.get(0))
            .optional()
            .db()?;
        Ok(n.is_some())
    }

    /// Whether a file with these bytes is a download extra ([`Store::add_download_extras`]).
    pub fn is_download_extra(&self, blake3: &[u8; 32], size: u64) -> Result<bool> {
        let g = self.reader()?;
        let n: Option<i64> = g
            .prepare_cached("SELECT 1 FROM download_extras WHERE blake3 = ?1 AND size = ?2")
            .db()?
            .query_row(params![blake3, i(size)], |r| r.get(0))
            .optional()
            .db()?;
        Ok(n.is_some())
    }

    /// Whether the download store holds verified pieces of a track ([`Store::set_download_track`]).
    pub fn download_track_held(&self, pcm_id: &PcmId) -> Result<bool> {
        let g = self.reader()?;
        let n: Option<i64> =
            g.query_row("SELECT 1 FROM held_tracks WHERE pcm_id = ?1", [pcm_id.0], |r| r.get(0)).optional().db()?;
        Ok(n.is_some())
    }

    /// Records that the download store holds verified pieces of a track (for `szn/v1/version` announces), or no
    /// longer does.
    pub fn set_download_track(&self, pcm_id: &PcmId, held: bool) -> Result<()> {
        let now = self.now();
        let g = self.lock();
        if held {
            g.conn
                .execute("INSERT OR IGNORE INTO held_tracks (pcm_id, since) VALUES (?1, ?2)", params![pcm_id.0, i(now)])
                .db()?;
        } else {
            g.conn.execute("DELETE FROM held_tracks WHERE pcm_id = ?1", [pcm_id.0]).db()?;
        }
        Ok(())
    }

    /// Records that the user or a peer used a version now (the announce budget keeps recently used versions first).
    pub fn touch_version(&self, version: &szn_model::VersionId) -> Result<()> {
        let now = self.now();
        let g = self.lock();
        g.conn
            .execute(
                "INSERT INTO version_use (version, last_used) VALUES (?1, ?2)
                 ON CONFLICT (version) DO UPDATE SET last_used = max(last_used, ?2)",
                params![version.0, i(now)],
            )
            .db()?;
        Ok(())
    }
}
