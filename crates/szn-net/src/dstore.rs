//! The download store (SPEC §9, §10): verified pieces and outboards of downloads in progress, kept so that a
//! restarted node resumes without fetching them again and serves them to other peers at once.
//!
//! Piece state is in `<data_dir>/downloads.sqlite`; the bytes are files under `<data_dir>/downloads/<content id
//! hex>/`: the outboard (`ob`) and one file per piece (`<k>`). A track piece file holds the `first_frame` (u64 LE)
//! and the FLAC stream as received, served as is; a blob piece file holds the piece's bytes. A file is written and
//! renamed into place before its row is committed, so a row always means a verified piece on disk.

#![allow(clippy::disallowed_methods, reason = "the download store, in the data folder")]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use szn_model::{
    BlobHash, BlobStore, ContentId, Error, OutboardSlice, PcmFormat, PcmId, PieceAudio, PieceBitmap, PieceSource,
    Result, TrackHolding, TrackShape, VersionId,
};

use crate::feed::hex;
use crate::limits::PIECE;
use crate::pieces::piece_count;
use crate::records::db_err;
use crate::wire::{Bytes, Fixed, H32, decode, encode};

/// One track of a download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackSpec {
    /// `pcm_id`, format and frames, from the record.
    pub shape: TrackShape,
    /// The record's `orig.size`, if present (for the free-space estimate).
    pub orig_size: Option<u64>,
}

/// One blob of a download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobSpec {
    /// The blob.
    pub hash: BlobHash,
    /// Its size, from the record; [`SMALL_BLOB_MAX`](crate::limits::SMALL_BLOB_MAX) for a blob of at most that
    /// size whose exact size is not known (fetched whole).
    pub size: u64,
}

/// What to download.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadSpec {
    /// For listings.
    pub label: String,
    /// The version: its DHT key is looked up, `Have` asks about it, and the node announces it once it holds a
    /// verified piece.
    pub version: Option<VersionId>,
    /// Tracks.
    pub tracks: Vec<TrackSpec>,
    /// Blobs (the record's files).
    pub blobs: Vec<BlobSpec>,
    /// Peers to ask besides the DHT (peer ID bytes and multiaddrs), e.g. the peer the record came from.
    pub peers: Vec<(libp2p::PeerId, Vec<libp2p::Multiaddr>)>,
    /// A preview (a track listened to before it is downloaded): pieces are fetched in order (tracks in the spec's
    /// order, each from its start), the version is not announced, and the node removes it when it starts.
    pub preview: bool,
}

impl DownloadSpec {
    /// The free-space estimate of SPEC §10: the tracks' `orig.size` when all are present, else 0.7 × the PCM bytes;
    /// plus the blobs' sizes.
    pub fn estimate(&self) -> u64 {
        let audio = if !self.tracks.is_empty() && self.tracks.iter().all(|t| t.orig_size.is_some()) {
            self.tracks.iter().map(|t| t.orig_size.unwrap()).fold(0u64, u64::saturating_add)
        } else {
            let pcm = self
                .tracks
                .iter()
                .map(|t| t.shape.frames.saturating_mul(t.shape.format.frame_size()))
                .fold(0u64, u64::saturating_add);
            (pcm as u128 * 7 / 10) as u64
        };
        self.blobs.iter().map(|b| b.size).fold(audio, u64::saturating_add)
    }

    /// Checks every track's shape and blob's size ([`crate::pieces::check_shape`], [`crate::pieces::check_size`]).
    pub fn validate(&self) -> Result<()> {
        for t in &self.tracks {
            crate::pieces::check_shape(&t.shape)?;
        }
        for b in &self.blobs {
            crate::pieces::check_size(b.size)?;
        }
        Ok(())
    }

    /// The free space needed: 2 × the estimate + 1 GiB.
    pub fn space_needed(&self) -> u64 {
        self.estimate().saturating_mul(2).saturating_add(crate::limits::FREE_SPACE_MARGIN)
    }
}

/// Free bytes for unprivileged users on the file system of `path`.
pub fn free_space(path: &Path) -> Result<u64> {
    szn_sys::disk::free_space(path).map_err(Error::Io)
}

#[derive(Serialize, Deserialize)]
struct SpecRow {
    label: String,
    version: Option<H32>,
    tracks: Vec<(H32, u32, u16, u16, u64, Option<u64>)>,
    blobs: Vec<(H32, u64)>,
    peers: Vec<(Bytes, Vec<Bytes>)>,
    #[serde(default)]
    preview: bool,
}

impl From<&DownloadSpec> for SpecRow {
    fn from(s: &DownloadSpec) -> Self {
        Self {
            label: s.label.clone(),
            version: s.version.map(|v| Fixed(v.0)),
            tracks: s
                .tracks
                .iter()
                .map(|t| {
                    let f = t.shape.format;
                    (Fixed(t.shape.pcm_id.0), f.rate, f.bits, f.channels, t.shape.frames, t.orig_size)
                })
                .collect(),
            blobs: s.blobs.iter().map(|b| (Fixed(b.hash.0), b.size)).collect(),
            peers: s
                .peers
                .iter()
                .map(|(p, a)| (Bytes(p.to_bytes()), a.iter().map(|m| Bytes(m.to_vec())).collect()))
                .collect(),
            preview: s.preview,
        }
    }
}

impl From<SpecRow> for DownloadSpec {
    fn from(r: SpecRow) -> Self {
        Self {
            label: r.label,
            version: r.version.map(|v| VersionId(v.0)),
            tracks: r
                .tracks
                .into_iter()
                .map(|(id, rate, bits, channels, frames, orig_size)| TrackSpec {
                    shape: TrackShape { pcm_id: PcmId(id.0), format: PcmFormat { rate, bits, channels }, frames },
                    orig_size,
                })
                .collect(),
            blobs: r.blobs.into_iter().map(|(h, size)| BlobSpec { hash: BlobHash(h.0), size }).collect(),
            peers: r
                .peers
                .into_iter()
                .filter_map(|(p, a)| {
                    Some((
                        libp2p::PeerId::from_bytes(&p.0).ok()?,
                        a.into_iter().filter_map(|m| libp2p::Multiaddr::try_from(m.0).ok()).collect(),
                    ))
                })
                .collect(),
            preview: r.preview,
        }
    }
}

/// A download's ID in the store.
pub type DownloadId = i64;

/// Where a download is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    /// Fetching (or waiting for peers).
    Running,
    /// Stopped by the user with its pieces kept; not resumed when the node starts.
    Paused,
    /// Every piece and blob verified.
    Complete,
    /// Stopped for good, with the reason (e.g. the record's size does not match the data).
    Failed(String),
}

impl DownloadState {
    fn to_row(&self) -> (&'static str, Option<&str>) {
        match self {
            Self::Running => ("running", None),
            Self::Paused => ("paused", None),
            Self::Complete => ("complete", None),
            Self::Failed(e) => ("failed", Some(e)),
        }
    }

    fn from_row(state: &str, error: Option<String>) -> Self {
        match state {
            "running" => Self::Running,
            "paused" => Self::Paused,
            "complete" => Self::Complete,
            _ => Self::Failed(error.unwrap_or_default()),
        }
    }
}

/// A download in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadInfo {
    /// ID.
    pub id: DownloadId,
    /// Label.
    pub label: String,
    /// State.
    pub state: DownloadState,
    /// Verified pieces.
    pub pieces_done: u64,
    /// All pieces.
    pub pieces_total: u64,
    /// Bytes of `S` and blobs verified.
    pub bytes_done: u64,
    /// Bytes of `S` and blobs in all.
    pub bytes_total: u64,
    /// A preview ([`DownloadSpec::preview`]).
    pub preview: bool,
}

/// A piece of a track or blob, kept or to fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentKind {
    /// A track: pieces are fetched with `PieceAudio`.
    Track(TrackShape),
    /// A blob of this size: pieces are fetched with `PieceBlob` (or the whole with `/szn/blob/1` when ≤ 1 MiB).
    Blob(u64),
}

impl ContentKind {
    /// Length of the data (`S` or the blob).
    pub fn size(&self) -> u64 {
        match self {
            Self::Track(t) => t.s_len(),
            Self::Blob(n) => *n,
        }
    }
}

/// Verified pieces and outboards of downloads.
pub struct DownloadStore {
    dir: PathBuf,
    conn: Mutex<Connection>,
}

impl DownloadStore {
    /// Opens or creates the store under `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Self> {
        let dir = data_dir.join("downloads");
        fs::create_dir_all(&dir)?;
        let conn = Connection::open(data_dir.join("downloads.sqlite")).map_err(db_err)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(db_err)?;
        conn.pragma_update(None, "journal_mode", "WAL").map_err(db_err)?;
        conn.pragma_update(None, "synchronous", "NORMAL").map_err(db_err)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS downloads (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                label TEXT NOT NULL,
                spec BLOB NOT NULL,
                state TEXT NOT NULL,
                error TEXT,
                created_ms INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS content (
                id BLOB PRIMARY KEY,
                kind INTEGER NOT NULL,
                size INTEGER NOT NULL,
                rate INTEGER,
                bits INTEGER,
                channels INTEGER,
                frames INTEGER,
                outboard INTEGER NOT NULL DEFAULT 0
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS members (
                download INTEGER NOT NULL,
                content BLOB NOT NULL,
                PRIMARY KEY (download, content)
            ) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS members_content ON members (content);
            CREATE TABLE IF NOT EXISTS pieces (
                content BLOB NOT NULL,
                k INTEGER NOT NULL,
                len INTEGER NOT NULL,
                PRIMARY KEY (content, k)
            ) WITHOUT ROWID;",
        )
        .map_err(db_err)?;
        Ok(Self { dir, conn: Mutex::new(conn) })
    }

    fn content_dir(&self, id: &[u8; 32]) -> PathBuf {
        self.dir.join(hex(id))
    }

    /// The directory of a content's files (for tests and cleanup checks).
    pub fn content_path(&self, id: &ContentId) -> PathBuf {
        self.content_dir(&id.0)
    }

    /// Records a new download and its content.
    pub fn create(&self, spec: &DownloadSpec, now_ms: u64) -> Result<DownloadId> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute(
            "INSERT INTO downloads (label, spec, state, created_ms) VALUES (?1, ?2, 'running', ?3)",
            params![spec.label, encode(&SpecRow::from(spec)), now_ms as i64],
        )
        .map_err(db_err)?;
        let id = tx.last_insert_rowid();
        for t in &spec.tracks {
            let f = t.shape.format;
            tx.execute(
                "INSERT OR IGNORE INTO content (id, kind, size, rate, bits, channels, frames) VALUES (?1, 0, ?2, ?3, ?4, ?5, ?6)",
                params![t.shape.pcm_id.0, t.shape.s_len() as i64, f.rate, f.bits, f.channels, t.shape.frames as i64],
            )
            .map_err(db_err)?;
            tx.execute(
                "INSERT OR IGNORE INTO members (download, content) VALUES (?1, ?2)",
                params![id, t.shape.pcm_id.0],
            )
            .map_err(db_err)?;
        }
        for b in &spec.blobs {
            tx.execute(
                "INSERT OR IGNORE INTO content (id, kind, size) VALUES (?1, 1, ?2)",
                params![b.hash.0, b.size as i64],
            )
            .map_err(db_err)?;
            tx.execute("INSERT OR IGNORE INTO members (download, content) VALUES (?1, ?2)", params![id, b.hash.0])
                .map_err(db_err)?;
        }
        tx.commit().map_err(db_err)?;
        Ok(id)
    }

    /// The spec of a download.
    pub fn spec(&self, id: DownloadId) -> Result<Option<DownloadSpec>> {
        let conn = self.conn.lock().unwrap();
        let row: Option<Vec<u8>> = conn
            .query_row("SELECT spec FROM downloads WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        row.map(|b| decode::<SpecRow>(&b).map(Into::into).map_err(|e| Error::Encoding(e.to_string()))).transpose()
    }

    /// Downloads in a given state (`None`: all), oldest first.
    pub fn ids(&self, state: Option<&DownloadState>) -> Result<Vec<DownloadId>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare("SELECT id, state FROM downloads ORDER BY id").map_err(db_err)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(db_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(db_err)?;
        Ok(rows.into_iter().filter(|(_, s)| state.is_none_or(|w| w.to_row().0 == s)).map(|(id, _)| id).collect())
    }

    /// Sets a download's state.
    pub fn set_state(&self, id: DownloadId, state: &DownloadState) -> Result<()> {
        let (s, e) = state.to_row();
        self.conn
            .lock()
            .unwrap()
            .execute("UPDATE downloads SET state = ?2, error = ?3 WHERE id = ?1", params![id, s, e])
            .map(|_| ())
            .map_err(db_err)
    }

    /// A download's state and progress, from its pieces kept here.
    pub fn info(&self, id: DownloadId) -> Result<Option<DownloadInfo>> {
        self.info_with(id, &|_, _| false)
    }

    /// [`DownloadStore::info`], counting as done each track or blob not all kept here that `held` says the node holds
    /// elsewhere (`held(id, is_track)`): a blob fetched whole goes to the blob store, and a track or blob may be held
    /// before the download starts.
    pub fn info_with(&self, id: DownloadId, held: &dyn Fn(&[u8; 32], bool) -> bool) -> Result<Option<DownloadInfo>> {
        let (label, state, error, preview, rows) = {
            let conn = self.conn.lock().unwrap();
            let head: Option<(String, String, Option<String>, Vec<u8>)> = conn
                .query_row("SELECT label, state, error, spec FROM downloads WHERE id = ?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()
                .map_err(db_err)?;
            let Some((label, state, error, spec)) = head else { return Ok(None) };
            let preview = decode::<SpecRow>(&spec).is_ok_and(|s| s.preview);
            let mut st = conn
                .prepare(
                    "SELECT c.id, c.kind, c.size, (SELECT COUNT(*) FROM pieces p WHERE p.content = c.id),
                            (SELECT COALESCE(SUM(len), 0) FROM pieces p WHERE p.content = c.id)
                     FROM members m JOIN content c ON c.id = m.content WHERE m.download = ?1",
                )
                .map_err(db_err)?;
            let rows = st
                .query_map([id], |r| {
                    Ok((
                        r.get::<_, [u8; 32]>(0)?,
                        r.get::<_, i64>(1)? == 0,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, i64>(3)? as u64,
                        r.get::<_, i64>(4)? as u64,
                    ))
                })
                .map_err(db_err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(db_err)?;
            (label, state, error, preview, rows)
        };
        let mut info = DownloadInfo {
            id,
            label,
            state: DownloadState::from_row(&state, error),
            pieces_done: 0,
            pieces_total: 0,
            bytes_done: 0,
            bytes_total: 0,
            preview,
        };
        for (content, track, size, n, bytes) in rows {
            let pieces = piece_count(size) as u64;
            info.pieces_total += pieces;
            info.bytes_total += size;
            if n < pieces && held(&content, track) {
                info.pieces_done += pieces;
                info.bytes_done += size;
            } else {
                info.pieces_done += n.min(pieces);
                info.bytes_done += bytes.min(size);
            }
        }
        Ok(Some(info))
    }

    /// Every download with its progress.
    pub fn list(&self) -> Result<Vec<DownloadInfo>> {
        self.list_with(&|_, _| false)
    }

    /// [`DownloadStore::list`] with what the node holds elsewhere counted as done ([`DownloadStore::info_with`]).
    pub fn list_with(&self, held: &dyn Fn(&[u8; 32], bool) -> bool) -> Result<Vec<DownloadInfo>> {
        let ids = self.ids(None)?;
        Ok(ids.into_iter().filter_map(|id| self.info_with(id, held).ok().flatten()).collect())
    }

    fn kind(&self, conn: &Connection, id: &[u8; 32]) -> Result<Option<ContentKind>> {
        conn.query_row("SELECT kind, size, rate, bits, channels, frames FROM content WHERE id = ?1", [id], |r| {
            Ok(if r.get::<_, i64>(0)? == 0 {
                ContentKind::Track(TrackShape {
                    pcm_id: PcmId(*id),
                    format: PcmFormat { rate: r.get(2)?, bits: r.get(3)?, channels: r.get(4)? },
                    frames: r.get::<_, i64>(5)? as u64,
                })
            } else {
                ContentKind::Blob(r.get::<_, i64>(1)? as u64)
            })
        })
        .optional()
        .map_err(db_err)
    }

    /// Verified pieces of a content.
    pub fn verified(&self, id: &[u8; 32]) -> Result<HashSet<u32>> {
        let conn = self.conn.lock().unwrap();
        let mut st = conn.prepare_cached("SELECT k FROM pieces WHERE content = ?1").map_err(db_err)?;
        let rows = st.query_map([id], |r| r.get::<_, u32>(0)).map_err(db_err)?;
        rows.collect::<rusqlite::Result<HashSet<u32>>>().map_err(db_err)
    }

    /// The shape of a track some download fetches.
    pub fn track_shape(&self, pcm_id: &PcmId) -> Result<Option<TrackShape>> {
        let conn = self.conn.lock().unwrap();
        Ok(match self.kind(&conn, &pcm_id.0)? {
            Some(ContentKind::Track(shape)) => Some(shape),
            _ => None,
        })
    }

    fn write_file(&self, id: &[u8; 32], name: &str, parts: &[&[u8]]) -> Result<()> {
        let dir = self.content_dir(id);
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("{name}.tmp"));
        let mut data = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
        for p in parts {
            data.extend_from_slice(p);
        }
        fs::write(&tmp, &data)?;
        fs::rename(&tmp, dir.join(name))?;
        Ok(())
    }

    /// The verified outboard of a content, if kept.
    pub fn outboard(&self, id: &[u8; 32]) -> Result<Option<Vec<u8>>> {
        let has: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT outboard FROM content WHERE id = ?1", [id], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        if has != Some(1) {
            return Ok(None);
        }
        match fs::read(self.content_dir(id).join("ob")) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Keeps a verified outboard.
    pub fn put_outboard(&self, id: &[u8; 32], ob: &[u8]) -> Result<()> {
        self.commit_file(id, "ob", &[ob], |c| c.execute("UPDATE content SET outboard = 1 WHERE id = ?1", [id]))
    }

    /// Writes a file, then runs `commit` if the content is still part of a download. A download cancelled while a
    /// piece was being verified leaves nothing behind: the file is deleted again.
    fn commit_file(
        &self,
        id: &[u8; 32],
        name: &str,
        parts: &[&[u8]],
        commit: impl FnOnce(&Connection) -> rusqlite::Result<usize>,
    ) -> Result<()> {
        self.write_file(id, name, parts)?;
        let conn = self.conn.lock().unwrap();
        let live =
            conn.query_row("SELECT 1 FROM content WHERE id = ?1", [id], |_| Ok(())).optional().map_err(db_err)?;
        if live.is_none() {
            drop(conn);
            let dir = self.content_dir(id);
            let _ = fs::remove_file(dir.join(name));
            let _ = fs::remove_dir(&dir);
            return Err(Error::Invalid("the download was removed".into()));
        }
        commit(&conn).map(|_| ()).map_err(db_err)
    }

    /// A slice of a kept outboard, for `Outboard` requests.
    pub fn outboard_slice(&self, id: &[u8; 32], offset: u64, len: u32) -> Result<Option<OutboardSlice>> {
        let kind = {
            let conn = self.conn.lock().unwrap();
            self.kind(&conn, id)?
        };
        let Some(kind) = kind else { return Ok(None) };
        let Some(ob) = self.outboard(id)? else { return Ok(None) };
        let start = (offset.min(ob.len() as u64)) as usize;
        let end = (offset.saturating_add(len as u64).min(ob.len() as u64)) as usize;
        Ok(Some(OutboardSlice { size: kind.size(), data: ob[start..end].to_vec() }))
    }

    /// Keeps a verified track piece (`len` bytes of `S`): the stream as received.
    pub fn put_track_piece(&self, pcm: &PcmId, k: u32, piece: &PieceAudio, len: u64) -> Result<()> {
        self.add_piece(&pcm.0, k, len, &[&piece.first_frame.to_le_bytes(), &piece.flac])
    }

    /// Keeps a verified blob piece.
    pub fn put_blob_piece(&self, hash: &BlobHash, k: u32, data: &[u8]) -> Result<()> {
        self.add_piece(&hash.0, k, data.len() as u64, &[data])
    }

    fn add_piece(&self, id: &[u8; 32], k: u32, len: u64, parts: &[&[u8]]) -> Result<()> {
        self.commit_file(id, &k.to_string(), parts, |c| {
            c.execute("INSERT OR REPLACE INTO pieces (content, k, len) VALUES (?1, ?2, ?3)", params![id, k, len as i64])
        })
    }

    fn read_piece_file(&self, id: &[u8; 32], k: u32) -> Result<Option<Vec<u8>>> {
        let held: Option<i64> = self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT len FROM pieces WHERE content = ?1 AND k = ?2", params![id, k], |r| r.get(0))
            .optional()
            .map_err(db_err)?;
        if held.is_none() {
            return Ok(None);
        }
        match fs::read(self.content_dir(id).join(k.to_string())) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// A kept blob piece.
    pub fn blob_piece(&self, hash: &BlobHash, k: u32) -> Result<Option<Vec<u8>>> {
        self.read_piece_file(&hash.0, k)
    }

    /// A whole blob, if every piece is kept: for small blobs (at most 1 MiB); larger ones are read by ranges
    /// ([`DownloadStore::read_blob`]).
    pub fn blob(&self, hash: &BlobHash) -> Result<Option<Vec<u8>>> {
        let kind = {
            let conn = self.conn.lock().unwrap();
            self.kind(&conn, &hash.0)?
        };
        let Some(ContentKind::Blob(size)) = kind else { return Ok(None) };
        let mut out = Vec::with_capacity(size as usize);
        for k in 0..piece_count(size) {
            match self.blob_piece(hash, k)? {
                Some(p) => out.extend_from_slice(&p),
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }

    /// The size of a blob kept whole (from its pieces' lengths), without reading it.
    pub fn blob_size(&self, hash: &BlobHash) -> Result<Option<u64>> {
        let conn = self.conn.lock().unwrap();
        let Some(ContentKind::Blob(size)) = self.kind(&conn, &hash.0)? else { return Ok(None) };
        let (n, len): (u32, i64) = conn
            .query_row("SELECT count(*), coalesce(sum(len), 0) FROM pieces WHERE content = ?1", [&hash.0], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(db_err)?;
        Ok((n == piece_count(size)).then_some(len as u64))
    }

    /// Bytes `[offset, offset + len)` of a blob kept whole (shorter at its end), reading only the pieces they are in.
    pub fn read_blob(&self, hash: &BlobHash, offset: u64, len: u32) -> Result<Option<Vec<u8>>> {
        let Some(size) = self.blob_size(hash)? else { return Ok(None) };
        let end = offset.saturating_add(u64::from(len)).min(size);
        if offset >= end {
            return Ok(Some(Vec::new()));
        }
        let mut out = Vec::with_capacity((end - offset) as usize);
        for k in offset / PIECE..=(end - 1) / PIECE {
            let Some(p) = self.blob_piece(hash, k as u32)? else { return Ok(None) };
            let base = k * PIECE;
            let s = (offset.max(base) - base) as usize;
            let e = (end.min(base + p.len() as u64) - base) as usize;
            if s > e {
                return Ok(None);
            }
            out.extend_from_slice(&p[s..e]);
        }
        Ok(Some(out))
    }

    /// Stores a blob kept whole in `blobs`, a piece at a time ([`BlobStore::put_pieces`]): a large blob is never in
    /// memory whole. False when it is not kept whole.
    pub fn store_blob(&self, hash: &BlobHash, blobs: &dyn BlobStore) -> Result<bool> {
        let Some(size) = self.blob_size(hash)? else { return Ok(false) };
        blobs.put_pieces(hash, size, &mut |k| {
            self.blob_piece(hash, k as u32)?.ok_or_else(|| Error::Io(std::io::ErrorKind::NotFound.into()))
        })?;
        Ok(true)
    }

    /// Whether a blob is kept whole.
    pub fn has_blob(&self, hash: &BlobHash) -> Result<bool> {
        let kind = {
            let conn = self.conn.lock().unwrap();
            self.kind(&conn, &hash.0)?
        };
        let Some(ContentKind::Blob(size)) = kind else { return Ok(false) };
        Ok(self.verified(&hash.0)?.len() as u32 == piece_count(size))
    }

    /// Stops a download and deletes its pieces, outboards and files, except content another download shares.
    pub fn remove(&self, id: DownloadId) -> Result<()> {
        let gone: Vec<Vec<u8>> = {
            let mut conn = self.conn.lock().unwrap();
            let tx = conn.transaction().map_err(db_err)?;
            let gone: Vec<Vec<u8>> = {
                let mut st = tx
                    .prepare(
                        "SELECT content FROM members m WHERE download = ?1
                         AND NOT EXISTS (SELECT 1 FROM members o WHERE o.content = m.content AND o.download != ?1)",
                    )
                    .map_err(db_err)?;
                st.query_map([id], |r| r.get(0)).map_err(db_err)?.collect::<rusqlite::Result<_>>().map_err(db_err)?
            };
            for c in &gone {
                tx.execute("DELETE FROM pieces WHERE content = ?1", [c]).map_err(db_err)?;
                tx.execute("DELETE FROM content WHERE id = ?1", [c]).map_err(db_err)?;
            }
            tx.execute("DELETE FROM members WHERE download = ?1", [id]).map_err(db_err)?;
            tx.execute("DELETE FROM downloads WHERE id = ?1", [id]).map_err(db_err)?;
            tx.commit().map_err(db_err)?;
            gone
        };
        for c in gone {
            if let Ok(id) = <[u8; 32]>::try_from(c.as_slice()) {
                remove_dir_racing(&self.content_dir(&id))?;
            }
        }
        Ok(())
    }

    /// Number of kept content entries (for tests).
    pub fn content_count(&self) -> Result<u64> {
        self.conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM content", [], |r| r.get::<_, i64>(0))
            .map(|n| n as u64)
            .map_err(db_err)
    }

    /// Versions of downloads holding at least one verified piece, for announcing (previews are not announced).
    pub fn versions_with_pieces(&self) -> Result<Vec<(VersionId, u64)>> {
        let rows: Vec<(i64, Vec<u8>, i64)> = {
            let conn = self.conn.lock().unwrap();
            let mut st = conn
                .prepare(
                    "SELECT d.id, d.spec, d.created_ms FROM downloads d WHERE EXISTS (
                        SELECT 1 FROM members m JOIN pieces p ON p.content = m.content WHERE m.download = d.id)",
                )
                .map_err(db_err)?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db_err)?
                .collect::<rusqlite::Result<_>>()
                .map_err(db_err)?
        };
        Ok(rows
            .into_iter()
            .filter_map(|(_, spec, created)| {
                let spec: DownloadSpec = decode::<SpecRow>(&spec).ok()?.into();
                if spec.preview {
                    return None;
                }
                Some((spec.version?, created as u64))
            })
            .collect())
    }
}

impl PieceSource for DownloadStore {
    fn holding(&self, pcm_id: &PcmId) -> Result<Option<TrackHolding>> {
        let kind = {
            let conn = self.conn.lock().unwrap();
            self.kind(&conn, &pcm_id.0)?
        };
        let Some(ContentKind::Track(shape)) = kind else { return Ok(None) };
        let held = self.verified(&pcm_id.0)?;
        if held.is_empty() {
            return Ok(None);
        }
        let n = piece_count(shape.s_len());
        if held.len() as u32 == n {
            return Ok(Some(TrackHolding::Complete));
        }
        let mut bm = PieceBitmap::new(n);
        for k in held.into_iter().filter(|k| *k < n) {
            bm.set(k);
        }
        Ok(Some(TrackHolding::Partial(bm)))
    }

    fn piece_audio(&self, pcm_id: &PcmId, k: u32) -> Result<Option<PieceAudio>> {
        let Some(b) = self.read_piece_file(&pcm_id.0, k)? else { return Ok(None) };
        if b.len() < 8 {
            return Err(Error::Invalid(format!("piece file of {} bytes", b.len())));
        }
        Ok(Some(PieceAudio { first_frame: u64::from_le_bytes(b[..8].try_into().unwrap()), flac: b[8..].to_vec() }))
    }
}

/// Removes a content directory that piece writes may still be racing (see `commit_file`): a write that lands while
/// it is being emptied makes the last step fail ("directory not empty", or on Windows a file still open), and the
/// writer then removes its file, and maybe the directory, itself. So it tries again for a while; gone is done.
fn remove_dir_racing(dir: &Path) -> Result<()> {
    let mut tries = 0;
    loop {
        match fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if tries >= 100 => return Err(e.into()),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> DownloadSpec {
        DownloadSpec {
            label: "test".into(),
            version: Some(VersionId([9; 32])),
            tracks: vec![TrackSpec {
                shape: TrackShape { pcm_id: PcmId([1; 32]), format: PcmFormat::CD, frames: 600_000 },
                orig_size: None,
            }],
            blobs: vec![BlobSpec { hash: BlobHash([2; 32]), size: 3_000_000 }],
            peers: vec![(libp2p::PeerId::random(), vec!["/ip4/127.0.0.1/tcp/1".parse().unwrap()])],
            preview: false,
        }
    }

    #[test]
    fn estimate() {
        let mut s = spec();
        // 0.7 × 2,400,000 PCM bytes + 3,000,000.
        assert_eq!(s.estimate(), 1_680_000 + 3_000_000);
        s.tracks[0].orig_size = Some(1_000_000);
        assert_eq!(s.estimate(), 4_000_000);
        assert_eq!(s.space_needed(), 8_000_000 + (1 << 30));
        s.tracks[0].shape.frames = u64::MAX;
        s.tracks[0].orig_size = None;
        assert_eq!(s.space_needed(), u64::MAX);
        assert!(free_space(Path::new("/")).unwrap() > 0);
    }

    #[test]
    fn validate() {
        spec().validate().unwrap();
        let mut s = spec();
        s.tracks[0].shape.format.channels = 6;
        assert!(s.validate().is_err());
        let mut s = spec();
        s.tracks[0].shape.frames = u64::MAX;
        assert!(s.validate().is_err());
        let mut s = spec();
        s.blobs[0].size = u64::MAX;
        assert!(s.validate().is_err());
    }

    #[test]
    fn pieces_resume_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let s = DownloadStore::open(dir.path()).unwrap();
        let sp = spec();
        let id = s.create(&sp, 5).unwrap();
        assert_eq!(s.spec(id).unwrap().unwrap(), sp);
        let pcm = PcmId([1; 32]);
        assert_eq!(s.holding(&pcm).unwrap(), None);
        s.put_outboard(&pcm.0, &[7; 640]).unwrap();
        s.put_track_piece(&pcm, 1, &PieceAudio { first_frame: 200_000, flac: vec![5; 100] }, 1 << 20).unwrap();
        let mut bm = PieceBitmap::new(3);
        bm.set(1);
        assert_eq!(s.holding(&pcm).unwrap(), Some(TrackHolding::Partial(bm)));
        assert_eq!(s.piece_audio(&pcm, 1).unwrap().unwrap().first_frame, 200_000);
        assert_eq!(s.piece_audio(&pcm, 0).unwrap(), None);
        assert_eq!(
            s.outboard_slice(&pcm.0, 600, 100).unwrap().unwrap(),
            OutboardSlice { size: 2_400_016, data: vec![7; 40] }
        );
        assert_eq!(s.versions_with_pieces().unwrap(), vec![(VersionId([9; 32]), 5)]);
        // A second download sharing the track keeps it when the first is removed.
        let mut other = spec();
        other.blobs.clear();
        let id2 = s.create(&other, 6).unwrap();
        drop(s);
        // Reopen: the state is kept.
        let s = DownloadStore::open(dir.path()).unwrap();
        assert_eq!(s.verified(&pcm.0).unwrap(), HashSet::from([1]));
        assert_eq!(s.outboard(&pcm.0).unwrap().unwrap().len(), 640);
        assert_eq!(s.ids(Some(&DownloadState::Running)).unwrap(), vec![id, id2]);
        let blob = BlobHash([2; 32]);
        s.put_blob_piece(&blob, 2, &[3; 10]).unwrap();
        assert!(s.content_path(&ContentId::from(blob)).exists());
        let info = s.info(id).unwrap().unwrap();
        assert_eq!((info.pieces_done, info.pieces_total, info.bytes_done), (2, 6, (1 << 20) + 10));
        // A track or blob the node holds elsewhere counts as done (a blob fetched whole goes to the blob store).
        let info = s.info_with(id, &|c, track| !track && *c == blob.0).unwrap().unwrap();
        assert_eq!((info.pieces_done, info.bytes_done), (1 + 3, (1 << 20) + 3_000_000));
        for i in s.list_with(&|_, _| true).unwrap() {
            assert_eq!((i.pieces_done, i.bytes_done), (i.pieces_total, i.bytes_total));
        }
        s.remove(id).unwrap();
        assert!(!s.content_path(&ContentId::from(blob)).exists());
        assert!(s.content_path(&ContentId::from(pcm)).exists());
        assert_eq!(s.content_count().unwrap(), 1);
        s.remove(id2).unwrap();
        assert!(!s.content_path(&ContentId::from(pcm)).exists());
        assert_eq!(s.content_count().unwrap(), 0);
        assert!(s.list().unwrap().is_empty());
    }

    /// Security review M6: a blob of several pieces is sized, read by ranges and stored in the node's store a piece at
    /// a time, never whole; one not kept whole is none of these.
    #[test]
    fn large_blobs_by_pieces() {
        let dir = tempfile::tempdir().unwrap();
        let s = DownloadStore::open(dir.path()).unwrap();
        let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
        let hash = BlobHash(*blake3::hash(&data).as_bytes());
        let mut sp = spec();
        sp.blobs[0] = BlobSpec { hash, size: data.len() as u64 };
        s.create(&sp, 5).unwrap();
        let piece = PIECE as usize;
        let blobs = szn_model::mem::MemBlobStore::new();
        for k in 0..2 {
            s.put_blob_piece(&hash, k, &data[k as usize * piece..][..piece]).unwrap();
        }
        assert_eq!(s.blob_size(&hash).unwrap(), None);
        assert_eq!(s.read_blob(&hash, 0, 10).unwrap(), None);
        assert!(!s.store_blob(&hash, &blobs).unwrap());
        s.put_blob_piece(&hash, 2, &data[2 * piece..]).unwrap();
        assert_eq!(s.blob_size(&hash).unwrap(), Some(3_000_000));
        assert_eq!(s.read_blob(&hash, PIECE - 5, 10).unwrap().unwrap(), data[piece - 5..][..10]);
        assert_eq!(s.read_blob(&hash, 2_999_990, 100).unwrap().unwrap(), data[2_999_990..]);
        assert_eq!(s.read_blob(&hash, 3_000_000, 100).unwrap().unwrap(), b"");
        assert!(s.store_blob(&hash, &blobs).unwrap());
        assert_eq!(blobs.get(&hash).unwrap().unwrap(), data);
    }
}
