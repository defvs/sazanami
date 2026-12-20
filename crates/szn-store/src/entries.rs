//! Entries: the SPEC §5 checks on insert, each entry's validity status, re-checks when something it depends on
//! arrives (a `device` or `revoke` entry, a keep-list blob, a retract's target, the clock), the tables derived from
//! valid entries, and the `EntryStore` trait.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::codec::{DecodeError, decode_envelope, entry_id};
use szn_model::entry::{Device, Entry, EntryBody, NoteTarget, Revoke, SignedEntry};
use szn_model::hashes::version_tracks;
use szn_model::keys::{signing_input, verify};
use szn_model::store::{
    EntryBundle, EntryState, EntryStore, FindKeys, FindPage, FindQuery, InsertOutcome, PendingReason, RejectReason,
    SyncItem,
};
use szn_model::validity::{CLOCK_SLACK_MS, KeyState, TargetInfo, Verdict, evaluate};
use szn_model::{BlobHash, EntryId, Error, GroupId, PublicKey, Result, Signature, version_id};

use crate::{Db, Inner, Store, b32, blobs, search, trust};

/// Largest number of entries a `Find` page holds (SPEC §9).
pub const FIND_LIMIT: u32 = 200;

/// The validity status of an entry ID the store knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Valid and interpreted.
    Valid,
    /// Valid, stored and relayed, not interpreted (unknown `type`, other `v`, unknown note kind or target).
    Uninterpreted,
    /// Stored, not interpreted or relayed until the reason clears.
    Pending(PendingReason),
    /// Signed by a revoked device and in no keep list: invalid, bytes kept in case a later `revoke` lists it.
    Revoked,
    /// Invalid; only the ID and envelope are kept.
    Invalid,
    /// Refused by local policy ([`Store::refuse`]); only the ID and envelope are kept.
    Refused,
}

const VALID: i64 = 0;
const UNINTERPRETED: i64 = 1;
const FUTURE: i64 = 2;
const WAITING_KEEP_LIST: i64 = 3;
const UNKNOWN_DEVICE: i64 = 4;
const REVOKED: i64 = 5;
const INVALID: i64 = 6;
const REFUSED: i64 = 7;

/// SQL condition: in the reconciliation set (SPEC §9).
pub(crate) const IN_SYNC_SET: &str = "status IN (0, 1)";
/// SQL condition: a public entry (not one of a private group, SPEC §13).
pub(crate) const PUBLIC: &str = "grp IS NULL";
/// SQL condition: held with its bytes (valid, pending, or signed by a revoked device), as quotas count it (SPEC §6).
pub(crate) const HELD: &str = "status BETWEEN 0 AND 5";
/// SQL condition: waiting for a keep list, signed by an unknown or revoked device, or invalid: what the pending
/// budget of an author counts (SPEC §6).
pub(crate) const PENDING: &str = "status BETWEEN 3 AND 6";
/// Statuses that expire when unused (SPEC §6): signed by a device key with no known `device` entry, or invalid.
pub(crate) const EXPIRES: &str = "status IN (4, 6)";

impl Status {
    fn code(self) -> i64 {
        match self {
            Status::Valid => VALID,
            Status::Uninterpreted => UNINTERPRETED,
            Status::Pending(PendingReason::FromTheFuture) => FUTURE,
            Status::Pending(PendingReason::WaitingForKeepList(_)) => WAITING_KEEP_LIST,
            Status::Pending(_) => UNKNOWN_DEVICE,
            Status::Revoked => REVOKED,
            Status::Invalid => INVALID,
            Status::Refused => REFUSED,
        }
    }

    fn wait_blob(self) -> Option<BlobHash> {
        match self {
            Status::Pending(PendingReason::WaitingForKeepList(b)) => Some(b),
            _ => None,
        }
    }

    fn from_row(code: i64, wait: Option<Vec<u8>>) -> Result<Self> {
        Ok(match code {
            VALID => Status::Valid,
            UNINTERPRETED => Status::Uninterpreted,
            FUTURE => Status::Pending(PendingReason::FromTheFuture),
            WAITING_KEEP_LIST => {
                let b = wait.ok_or_else(|| Error::Backend("pending entry without its keep-list blob".into()))?;
                Status::Pending(PendingReason::WaitingForKeepList(BlobHash(b32(&b)?)))
            }
            UNKNOWN_DEVICE => Status::Pending(PendingReason::UnknownDevice),
            REVOKED => Status::Revoked,
            INVALID => Status::Invalid,
            REFUSED => Status::Refused,
            c => return Err(Error::Backend(format!("unknown entry status {c}").into())),
        })
    }

    /// Whether the entry's bytes are kept.
    fn keeps_bytes(self) -> bool {
        !matches!(self, Status::Invalid | Status::Refused)
    }

    /// Held in the sense of [`EntryState::Held`].
    pub fn held(self) -> bool {
        matches!(self, Status::Valid | Status::Uninterpreted | Status::Pending(_))
    }

    /// In the reconciliation set and relayed.
    pub fn in_sync_set(self) -> bool {
        matches!(self, Status::Valid | Status::Uninterpreted)
    }
}

/// What the store knows of one entry ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryInfo {
    /// The entry ID.
    pub id: EntryId,
    /// `author`.
    pub author: PublicKey,
    /// `signer`.
    pub signer: PublicKey,
    /// `ts`.
    pub ts: u64,
    /// `type`.
    pub type_name: String,
    /// `v`.
    pub v: u64,
    /// Validity.
    pub status: Status,
    /// Why invalid, revoked or refused.
    pub reason: Option<String>,
    /// When the node stored it (local clock, Unix ms).
    pub received: u64,
    /// The user acted on it (follow, download, import): it stays in the unknown-author cache.
    pub kept: bool,
    /// The private group it belongs to (a charter's own ID for a charter); `None` for a public entry.
    pub group: Option<GroupId>,
}

/// u64 to the i64 with the same bits, for SQLite.
pub(crate) fn i(x: u64) -> i64 {
    x as i64
}

/// The u64 stored by [`i`].
pub(crate) fn u(x: i64) -> u64 {
    x as u64
}

/// The key state of each author seen, rebuilt when it changes.
pub(crate) type Keys = HashMap<PublicKey, KeyState>;

/// Above this many cached key states the cache starts over.
const KEYS_CACHE_MAX: usize = 4096;

pub(crate) fn key_state<'a>(conn: &Connection, keys: &'a mut Keys, author: &PublicKey) -> Result<&'a KeyState> {
    if !keys.contains_key(author) {
        if keys.len() >= KEYS_CACHE_MAX {
            keys.clear();
        }
        let mut ks = KeyState::new(*author);
        let mut st = conn
            .prepare_cached(
                "SELECT id, bytes FROM entries
                 WHERE author = ?1 AND status = 0 AND v = 1 AND type IN ('device', 'revoke') AND bytes IS NOT NULL",
            )
            .db()?;
        let rows = st.query_map([author.0], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))).db()?;
        for row in rows {
            let (id, bytes) = row.db()?;
            if let Ok(entry) = szn_model::decode_entry(&bytes) {
                ks.add(EntryId(b32(&id)?), &entry);
            }
        }
        for blob in ks.missing_keep_blobs() {
            if let Some(data) = blobs::get_stored(conn, &blob)? {
                ks.add_keep_blob(blob, &data);
            }
        }
        keys.insert(*author, ks);
    }
    Ok(&keys[author])
}

/// The author, `type` and group of a held or recorded entry, for rule 7.
fn target_info(conn: &Connection, id: &EntryId) -> Result<Option<(PublicKey, String, Option<GroupId>)>> {
    conn.prepare_cached("SELECT author, type, grp FROM entries WHERE id = ?1")
        .db()?
        .query_row([id.0], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<Vec<u8>>>(2)?)))
        .optional()
        .db()?
        .map(|(a, t, g)| Ok((PublicKey(b32(&a)?), t, g.map(|g| b32(&g).map(GroupId)).transpose()?)))
        .transpose()
}

/// The group stored with an entry row.
pub(crate) fn row_group(conn: &Connection, rowid: i64) -> Result<Option<GroupId>> {
    let g: Option<Option<Vec<u8>>> = conn
        .prepare_cached("SELECT grp FROM entries WHERE rowid = ?1")
        .db()?
        .query_row([rowid], |r| r.get(0))
        .optional()
        .db()?;
    g.flatten().map(|g| b32(&g).map(GroupId)).transpose()
}

fn verdict(
    conn: &Connection,
    keys: &mut Keys,
    entry: &Entry,
    id: &EntryId,
    grp: Option<&GroupId>,
    now: u64,
) -> Result<(Status, Option<String>)> {
    let target = match &entry.body {
        EntryBody::Retract(r) => target_info(conn, &r.entry)?,
        _ => None,
    };
    // SPEC §13 validity 7: a retract acts only within its own group (or among public entries).
    if let Some((_, _, tg)) = &target
        && tg.as_ref() != grp
    {
        return Ok((Status::Invalid, Some("retract of an entry of another group, or of a public one".into())));
    }
    let ks = key_state(conn, keys, &entry.author)?;
    let t = target.as_ref().map(|(author, type_name, _)| TargetInfo { author: *author, type_name });
    Ok(match evaluate(entry, id, ks, t, now) {
        Verdict::Valid => (Status::Valid, None),
        Verdict::Uninterpreted => (Status::Uninterpreted, None),
        Verdict::Pending(r) => (Status::Pending(r), None),
        Verdict::Revoked => (Status::Revoked, Some("signed by a revoked device key".into())),
        Verdict::Invalid(reason) => (Status::Invalid, Some(reason)),
    })
}

fn outcome(status: Status, reason: Option<String>) -> InsertOutcome {
    match status {
        Status::Valid | Status::Uninterpreted => InsertOutcome::Stored,
        Status::Pending(r) => InsertOutcome::Pending(r),
        Status::Revoked | Status::Invalid | Status::Refused => InsertOutcome::Invalid(reason.unwrap_or_default()),
    }
}

/// The checks before an entry is decoded (SPEC §5 rule 1, in order: size, encoding, signature). A `device` or
/// `revoke` entry counts only with its author's own signature (rule 3): one signed by another key is rejected as a bad
/// signature and leaves no trace, so nobody can fill an author's key entries or quota with forged ones.
fn check_envelope(e: &SignedEntry) -> std::result::Result<szn_model::Envelope, RejectReason> {
    let env = decode_envelope(&e.entry_bytes).map_err(|err| match err {
        DecodeError::TooLarge => RejectReason::TooLarge,
        _ => RejectReason::Encoding,
    })?;
    if !verify(&env.signer, &signing_input(&e.entry_bytes), &e.sig) {
        return Err(RejectReason::Signature);
    }
    if szn_model::validity::root_signed(&env.type_name) && env.signer != env.author {
        return Err(RejectReason::Signature);
    }
    Ok(env)
}

/// Whether an entry that passed [`check_envelope`] may go into the store through this scope (SPEC §13, validity 1):
/// the public node takes public entries only; a group's node takes that group's entries and the public `device` and
/// `revoke` entries it needs to check signatures.
fn in_scope(scope: Option<&GroupId>, id: &EntryId, env: &szn_model::Envelope) -> bool {
    match scope {
        None => !env.is_group_entry(),
        Some(g) => {
            env.scope(id).as_ref() == Some(g)
                || (!env.is_group_entry() && env.v == 1 && szn_model::validity::root_signed(&env.type_name))
        }
    }
}

struct NewRow<'a> {
    id: &'a EntryId,
    env: &'a szn_model::Envelope,
    signed: &'a SignedEntry,
    status: Status,
    reason: Option<&'a str>,
    now: u64,
    /// Stored in the unknown-author cache rather than in the author's feed.
    cached: bool,
}

fn insert_row(conn: &Connection, row: NewRow<'_>) -> Result<i64> {
    let keep = row.status.keeps_bytes();
    conn.prepare_cached(
        "INSERT INTO entries
             (id, author, signer, ts, type, v, bytes, sig, status, wait_blob, reason, received, last_used, grp, cached)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?13, ?14)",
    )
    .db()?
    .execute(params![
        row.id.0,
        row.env.author.0,
        row.env.signer.0,
        i(row.env.ts),
        row.env.type_name,
        i(row.env.v),
        keep.then_some(&row.signed.entry_bytes),
        keep.then_some(row.signed.sig.0.as_slice()),
        row.status.code(),
        row.status.wait_blob().map(|b| b.0),
        row.reason,
        i(row.now),
        row.env.scope(row.id).map(|g| g.0),
        row.cached,
    ])
    .db()?;
    Ok(conn.last_insert_rowid())
}

/// An entry about to be stored, as [`Store::insert_if`] shows it to its caller.
#[derive(Clone, Copy, Debug)]
pub struct Arrival<'a> {
    /// Its `author`.
    pub author: &'a PublicKey,
    /// Its `type`.
    pub type_name: &'a str,
    /// Its `ts`.
    pub ts: u64,
    /// The length of its `entry_bytes`.
    pub size: u64,
    /// The status it would be stored with.
    pub status: Status,
    /// A valid `revoke` of a device key the author has authorised and not revoked yet: it changes what the node
    /// accepts from the author.
    pub revokes_device: bool,
}

/// Whether and where an arriving entry is stored (see [`Store::insert_if`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
    /// Not stored or recorded: the ID stays unknown.
    No,
    /// Stored in its author's feed, which the node replicates (SPEC §6).
    Feed,
    /// Stored in the unknown-author cache (SPEC §9): its author is not replicated.
    Cache,
}

/// Whether and where an arriving entry is stored (see [`Store::insert_if`]).
pub type Fits<'a> = &'a mut dyn FnMut(&Arrival<'_>) -> Take;

fn insert_in(
    conn: &Connection,
    keys: &mut Keys,
    e: &SignedEntry,
    id: &EntryId,
    env: &szn_model::Envelope,
    now: u64,
    fits: Fits<'_>,
) -> Result<InsertOutcome> {
    let arrival = |status, revokes_device| Arrival {
        author: &env.author,
        type_name: &env.type_name,
        ts: env.ts,
        size: e.entry_bytes.len() as u64,
        status,
        revokes_device,
    };
    let grp = env.scope(id);
    let entry = match env.to_entry().and_then(|entry| {
        szn_model::validity::check_scope(env).map_err(szn_model::codec::BodyError)?;
        Ok(entry)
    }) {
        Ok(entry) => entry,
        Err(err) => {
            let cached = match fits(&arrival(Status::Invalid, false)) {
                Take::No => return Ok(InsertOutcome::Known),
                take => take == Take::Cache,
            };
            let row = NewRow { id, env, signed: e, status: Status::Invalid, reason: Some(&err.0), now, cached };
            insert_row(conn, row)?;
            // An invalid target settles its waiting retracts too, as when it arrives first.
            recheck_retracts(conn, keys, id, now)?;
            return Ok(InsertOutcome::Invalid(err.0));
        }
    };
    let (status, reason) = verdict(conn, keys, &entry, id, grp.as_ref(), now)?;
    let revokes_device = status == Status::Valid
        && match &entry.body {
            EntryBody::Revoke(r) => {
                let ks = key_state(conn, keys, &entry.author)?;
                ks.is_authorised(&r.key) && !ks.is_revoked(&r.key)
            }
            _ => false,
        };
    let cached = match fits(&arrival(status, revokes_device)) {
        Take::No => return Ok(InsertOutcome::Known),
        take => take == Take::Cache,
    };
    let rowid = insert_row(conn, NewRow { id, env, signed: e, status, reason: reason.as_deref(), now, cached })?;
    changed(conn, keys, rowid, id, &entry, None, status, now)?;
    recheck_retracts(conn, keys, id, now)?;
    Ok(outcome(status, reason))
}

/// Checks again the retracts that arrived before their target `id`, now stored (rule 7), whether the target is valid
/// or not, so that the order of arrival does not change their status.
fn recheck_retracts(conn: &Connection, keys: &mut Keys, id: &EntryId, now: u64) -> Result<()> {
    let retracts: Vec<i64> = conn
        .prepare_cached("SELECT entry FROM retracts WHERE target = ?1")
        .db()?
        .query_map([id.0], |r| r.get(0))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    for r in retracts {
        reevaluate(conn, keys, r, now)?;
    }
    Ok(())
}

/// Updates the derived tables after an entry's status went from `old` to `new`, and re-checks the entries that
/// depend on it.
#[allow(clippy::too_many_arguments)]
fn changed(
    conn: &Connection,
    keys: &mut Keys,
    rowid: i64,
    id: &EntryId,
    entry: &Entry,
    old: Option<Status>,
    new: Status,
    now: u64,
) -> Result<()> {
    let was = old == Some(Status::Valid);
    let is = new == Status::Valid;
    if was == is {
        return Ok(());
    }
    if was {
        underive(conn, rowid)?;
    } else {
        derive(conn, rowid, id, entry)?;
    }
    match &entry.body {
        // A new device key can only make entries valid: re-check those waiting for it.
        EntryBody::Device(Device { key, .. }) => {
            keys.remove(&entry.author);
            recheck(conn, keys, &entry.author, key, &[UNKNOWN_DEVICE], now)
        }
        EntryBody::Revoke(Revoke { key, .. }) => {
            keys.remove(&entry.author);
            recheck(conn, keys, &entry.author, key, &[VALID, UNINTERPRETED, FUTURE, WAITING_KEEP_LIST, REVOKED], now)
        }
        _ => Ok(()),
    }
}

/// Re-checks the entries of `author` signed by `device` whose status is one of `statuses`.
fn recheck(
    conn: &Connection,
    keys: &mut Keys,
    author: &PublicKey,
    device: &PublicKey,
    statuses: &[i64],
    now: u64,
) -> Result<()> {
    let list = statuses.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
    let rows: Vec<i64> = conn
        .prepare(&format!(
            "SELECT rowid FROM entries WHERE author = ?1 AND signer = ?2 AND bytes IS NOT NULL AND status IN ({list})"
        ))
        .db()?
        .query_map(params![author.0, device.0], |r| r.get(0))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    for rowid in rows {
        reevaluate(conn, keys, rowid, now)?;
    }
    Ok(())
}

/// Checks one stored entry again and records a changed status.
fn reevaluate(conn: &Connection, keys: &mut Keys, rowid: i64, now: u64) -> Result<()> {
    let row = conn
        .prepare_cached("SELECT id, bytes, status, wait_blob, grp FROM entries WHERE rowid = ?1")
        .db()?
        .query_row([rowid], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, Option<Vec<u8>>>(1)?,
                r.get::<_, i64>(2)?,
                r.get(3)?,
                r.get::<_, Option<Vec<u8>>>(4)?,
            ))
        })
        .optional()
        .db()?;
    let Some((id, Some(bytes), code, wait, grp)) = row else { return Ok(()) };
    let id = EntryId(b32(&id)?);
    let grp = grp.map(|g| b32(&g).map(GroupId)).transpose()?;
    let old = Status::from_row(code, wait)?;
    let Ok(entry) = szn_model::decode_entry(&bytes) else { return Ok(()) };
    let (new, reason) = verdict(conn, keys, &entry, &id, grp.as_ref(), now)?;
    if new == old {
        return Ok(());
    }
    conn.prepare_cached(
        "UPDATE entries SET status = ?2, wait_blob = ?3, reason = ?4,
             bytes = CASE WHEN ?5 THEN bytes END, sig = CASE WHEN ?5 THEN sig END
         WHERE rowid = ?1",
    )
    .db()?
    .execute(params![rowid, new.code(), new.wait_blob().map(|b| b.0), reason, new.keeps_bytes()])
    .db()?;
    changed(conn, keys, rowid, &id, &entry, Some(old), new, now)
}

/// Re-checks the entries a newly stored keep-list blob may make valid.
pub(crate) fn blob_added(conn: &Connection, keys: &mut Keys, hash: &BlobHash, now: u64) -> Result<()> {
    let revokes: Vec<(Vec<u8>, Vec<u8>)> = conn
        .prepare_cached("SELECT author, device FROM keep_blobs WHERE blob = ?1")
        .db()?
        .query_map([hash.0], |r| Ok((r.get(0)?, r.get(1)?)))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    for (author, device) in revokes {
        let author = PublicKey(b32(&author)?);
        keys.remove(&author);
        recheck(conn, keys, &author, &PublicKey(b32(&device)?), &[WAITING_KEEP_LIST, REVOKED], now)?;
    }
    Ok(())
}

/// Entries whose `ts` the clock has reached are checked again (SPEC §5 Clocks).
pub(crate) fn promote_due(conn: &Connection, keys: &mut Keys, now: u64) -> Result<()> {
    let due: Vec<i64> = conn
        .prepare_cached("SELECT rowid FROM entries WHERE status = 2 AND ts >= 0 AND ts <= ?1")
        .db()?
        .query_map([due_by(now)], |r| r.get(0))
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()?;
    if due.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().db()?;
    for rowid in due {
        reevaluate(&tx, keys, rowid, now)?;
    }
    tx.commit().db()
}

/// Whether a pending entry has come due (what [`promote_due`] would make valid).
pub(crate) fn any_due(conn: &Connection, now: u64) -> Result<bool> {
    conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM entries WHERE status = 2 AND ts >= 0 AND ts <= ?1)")
        .db()?
        .query_row([due_by(now)], |r| r.get(0))
        .db()
}

/// The latest `ts` of a pending entry that is due at `now`.
fn due_by(now: u64) -> i64 {
    i(now.saturating_add(CLOCK_SLACK_MS).min(i64::MAX as u64))
}

fn target_parts(t: &NoteTarget) -> (i64, [u8; 32]) {
    match t {
        NoteTarget::Entry(x) => (0, x.0),
        NoteTarget::Version(x) => (1, x.0),
        NoteTarget::Track(x) => (2, x.0),
        NoteTarget::Toc(x) => (3, x.0),
    }
}

/// Fills the derived tables for a valid entry.
fn derive(conn: &Connection, rowid: i64, id: &EntryId, entry: &Entry) -> Result<()> {
    let mut st = conn.prepare_cached("INSERT OR IGNORE INTO mentions (key, entry) VALUES (?1, ?2)").db()?;
    for m in szn_model::refs::mentions(entry) {
        st.execute(params![m, rowid]).db()?;
    }
    let mut st = conn.prepare_cached("INSERT OR IGNORE INTO small_blobs (entry, blob) VALUES (?1, ?2)").db()?;
    for b in szn_model::refs::small_blobs(entry) {
        st.execute(params![rowid, b.0]).db()?;
    }
    let mut st = conn.prepare_cached("INSERT OR IGNORE INTO entry_blobs (blob, entry) VALUES (?1, ?2)").db()?;
    for b in szn_model::refs::blobs(entry) {
        st.execute(params![b.0, rowid]).db()?;
    }
    let author = entry.author.0;
    let register = |kind: i64, key: Option<&PublicKey>, on: bool| -> Result<()> {
        conn.prepare_cached(
            "INSERT INTO registers (entry, author, kind, key, on_, ts, id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .db()?
        .execute(params![rowid, author, kind, key.map(|k| k.0), on, i(entry.ts), id.0])
        .db()?;
        Ok(())
    };
    match &entry.body {
        EntryBody::Release(r) => {
            let ids = r.ids.as_ref();
            conn.prepare_cached(
                "INSERT INTO records (entry, version, kind, title, artist, mb_release, vgmdb, supersedes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .db()?
            .execute(params![
                rowid,
                version_id(r).0,
                r.kind.name(),
                r.title,
                r.artist,
                ids.and_then(|i| i.mb_release.as_deref()),
                ids.and_then(|i| i.vgmdb.as_deref()),
                r.supersedes.map(|s| s.0),
            ])
            .db()?;
            let mut st = conn.prepare_cached("INSERT INTO record_tocs (entry, disc, toc) VALUES (?1, ?2, ?3)").db()?;
            for d in &r.discs {
                if let Some(toc) = d.cd.as_ref().and_then(|cd| cd.toc_id()) {
                    st.execute(params![rowid, d.n, toc.0]).db()?;
                }
            }
            let mut st =
                conn.prepare_cached("INSERT OR IGNORE INTO record_tracks (pcm_id, entry) VALUES (?1, ?2)").db()?;
            for p in version_tracks(r) {
                st.execute(params![p.0, rowid]).db()?;
            }
            conn.prepare_cached("INSERT INTO search (rowid, norm) VALUES (?1, ?2)")
                .db()?
                .execute(params![rowid, search::index_text(r)])
                .db()?;
        }
        EntryBody::Trust(t) => register(0, Some(&t.key), true)?,
        EntryBody::Untrust(k) => register(0, Some(&k.key), false)?,
        EntryBody::Block(b) => register(1, Some(&b.key), true)?,
        EntryBody::Unblock(k) => register(1, Some(&k.key), false)?,
        EntryBody::Profile(_) => register(2, None, true)?,
        EntryBody::Note(n) => {
            let (tk, t) = target_parts(&n.target);
            let other = n.other.as_ref().map(target_parts);
            conn.prepare_cached(
                "INSERT INTO notes (entry, author, kind, target_kind, target, other_kind, other, ts, id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .db()?
            .execute(params![
                rowid,
                author,
                n.kind.name(),
                tk,
                t,
                other.map(|o| o.0),
                other.map(|o| o.1),
                i(entry.ts),
                id.0
            ])
            .db()?;
        }
        EntryBody::Retract(r) => {
            conn.prepare_cached("INSERT INTO retracts (entry, target) VALUES (?1, ?2)")
                .db()?
                .execute(params![rowid, r.entry.0])
                .db()?;
        }
        EntryBody::Revoke(Revoke { key, keep_blob: Some(b), .. }) => {
            conn.prepare_cached("INSERT INTO keep_blobs (entry, blob, author, device) VALUES (?1, ?2, ?3, ?4)")
                .db()?
                .execute(params![rowid, b.0, author, key.0])
                .db()?;
        }
        EntryBody::Member(_) | EntryBody::Unmember(_) | EntryBody::Peer(_) => {
            let Some(grp) = row_group(conn, rowid)? else { return Ok(()) };
            match &entry.body {
                EntryBody::Peer(p) => {
                    conn.prepare_cached(
                        "INSERT INTO group_peers (entry, grp, author, signer, peer, name, ts, id)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    )
                    .db()?
                    .execute(params![rowid, grp.0, author, entry.signer.0, p.peer, p.name, i(entry.ts), id.0])
                    .db()?;
                }
                body => {
                    let (key, on, name) = match body {
                        EntryBody::Member(m) => (m.key, true, m.name.as_deref()),
                        EntryBody::Unmember(k) => (k.key, false, None),
                        _ => unreachable!(),
                    };
                    conn.prepare_cached(
                        "INSERT INTO group_certs (entry, grp, author, key, on_, name, ts, id)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    )
                    .db()?
                    .execute(params![rowid, grp.0, author, key.0, on, name, i(entry.ts), id.0])
                    .db()?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Empties the derived tables of an entry that is no longer valid (or is deleted).
pub(crate) fn underive(conn: &Connection, rowid: i64) -> Result<()> {
    for table in [
        "mentions",
        "small_blobs",
        "entry_blobs",
        "records",
        "record_tocs",
        "record_tracks",
        "registers",
        "notes",
        "retracts",
        "keep_blobs",
        "group_certs",
        "group_peers",
    ] {
        conn.prepare_cached(&format!("DELETE FROM {table} WHERE entry = ?1")).db()?.execute([rowid]).db()?;
    }
    conn.prepare_cached("DELETE FROM search WHERE rowid = ?1").db()?.execute([rowid]).db()?;
    Ok(())
}

fn signed(bytes: Vec<u8>, sig: Vec<u8>) -> Result<SignedEntry> {
    let sig: [u8; 64] = sig.try_into().map_err(|_| Error::Backend("stored signature of the wrong length".into()))?;
    Ok(SignedEntry { entry_bytes: bytes, sig: Signature(sig) })
}

/// The held entries among `ids` that are in the reconciliation set of the scope (the public one, or a group's: its
/// entries by its members), with the key entries and small blobs that travel with them (SPEC §5, §9, §13).
pub(crate) fn bundle_of(
    conn: &Connection,
    ids: impl IntoIterator<Item = EntryId>,
    scope: Option<&GroupId>,
) -> Result<EntryBundle> {
    let mut bundle = EntryBundle::default();
    let mut rowids = Vec::new();
    let mut authors: Vec<[u8; 32]> = Vec::new();
    let mut seen = HashSet::new();
    let mut st = conn
        .prepare_cached(&format!(
            "SELECT rowid, bytes, sig, author, signer FROM entries
             WHERE id = ?1 AND {IN_SYNC_SET} AND bytes IS NOT NULL
               AND (CASE WHEN ?2 IS NULL THEN grp IS NULL
                         ELSE grp = ?2 AND author IN (SELECT key FROM group_members WHERE grp = ?2) END)"
        ))
        .db()?;
    let g = scope.map(|g| g.0);
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let row = st
            .query_row(params![id.0, g], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, Vec<u8>>(3)?,
                    r.get::<_, Vec<u8>>(4)?,
                ))
            })
            .optional()
            .db()?;
        if let Some((rowid, bytes, sig, author, signer)) = row {
            bundle.entries.push(signed(bytes, sig)?);
            rowids.push(rowid);
            let author = b32(&author)?;
            if signer != author && !authors.contains(&author) {
                authors.push(author);
            }
        }
    }
    let mut st = conn
        .prepare_cached(
            "SELECT rowid, bytes, sig FROM entries
             WHERE author = ?1 AND status = 0 AND v = 1 AND type IN ('device', 'revoke') AND bytes IS NOT NULL
               AND grp IS NULL
             ORDER BY ts, id",
        )
        .db()?;
    for a in &authors {
        let rows = st.query_map([a], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?))).db()?;
        for row in rows {
            let (rowid, bytes, sig) = row.db()?;
            bundle.key_entries.push(signed(bytes, sig)?);
            rowids.push(rowid);
        }
    }
    let mut st = conn.prepare_cached("SELECT blob FROM small_blobs WHERE entry = ?1 ORDER BY blob").db()?;
    let mut seen = HashSet::new();
    for rowid in rowids {
        let list: Vec<Vec<u8>> = st.query_map([rowid], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()?;
        for b in list {
            let b = BlobHash(b32(&b)?);
            if seen.insert(b) && blobs::held(conn, &b)? {
                bundle.blobs.push(b);
            }
        }
    }
    Ok(bundle)
}

fn decode_cursor(c: &[u8]) -> Result<(u8, [u8; 32])> {
    match c {
        [rank, id @ ..] if id.len() == 32 => Ok((*rank, b32(id)?)),
        _ => Err(Error::Encoding("bad Find cursor".into())),
    }
}

fn encode_cursor((rank, id): (u8, [u8; 32])) -> Vec<u8> {
    let mut c = vec![rank];
    c.extend_from_slice(&id);
    c
}

/// Where an entry of `author` goes when the caller does not say: its feed while the author is replicated, else the
/// unknown-author cache.
fn take_by(replicated: &HashSet<PublicKey>, author: &PublicKey) -> Take {
    if replicated.contains(author) { Take::Feed } else { Take::Cache }
}

impl Store {
    /// Inserts an entry in a scope (public, or a private group's); `fits` says whether and where it goes, or, when
    /// `None`, the trust sets now ([`take_by`]).
    pub(crate) fn insert_checked(
        &self,
        e: &SignedEntry,
        refuse: Option<&str>,
        fits: Option<Fits<'_>>,
        scope: Option<&GroupId>,
    ) -> Result<InsertOutcome> {
        let id = entry_id(&e.entry_bytes);
        let now = self.now();
        let mut g = self.lock();
        let Inner { conn, keys } = &mut *g;
        let known: Option<i64> = conn
            .prepare_cached("SELECT 1 FROM entries WHERE id = ?1")
            .db()?
            .query_row([id.0], |r| r.get(0))
            .optional()
            .db()?;
        if known.is_some() {
            return Ok(InsertOutcome::Known);
        }
        let env = match check_envelope(e) {
            Ok(env) => env,
            Err(reason) => return Ok(InsertOutcome::Rejected(reason)),
        };
        if !in_scope(scope, &id, &env) {
            return Ok(InsertOutcome::Rejected(RejectReason::Scope));
        }
        let tx = conn.unchecked_transaction().db()?;
        let res = (|| {
            let mut by_trust;
            let fits: Fits<'_> = match fits {
                Some(f) => f,
                None => {
                    let replicated = crate::leaving::replicated(&tx)?;
                    by_trust = move |a: &Arrival<'_>| take_by(&replicated, a.author);
                    &mut by_trust
                }
            };
            match refuse {
                Some(reason) => {
                    let cached = fits(&Arrival {
                        author: &env.author,
                        type_name: &env.type_name,
                        ts: env.ts,
                        size: e.entry_bytes.len() as u64,
                        status: Status::Refused,
                        revokes_device: false,
                    }) == Take::Cache;
                    let status = Status::Refused;
                    let row = NewRow { id: &id, env: &env, signed: e, status, reason: Some(reason), now, cached };
                    insert_row(&tx, row).map(|_| InsertOutcome::Invalid(reason.to_string()))
                }
                None => insert_in(&tx, keys, e, &id, &env, now, fits),
            }
        })();
        // The key cache may hold rows of this transaction: it starts over when they go, a failed commit included.
        match res.and_then(|out| tx.commit().db().map(|()| out)) {
            Ok(out) => Ok(out),
            Err(err) => {
                keys.clear();
                Err(err)
            }
        }
    }

    /// Records an entry as refused by local policy (for example its author is blocked) without storing it: its ID
    /// reads as [`EntryState::Invalid`], so it is not fetched again until [`Store::forget_refused`] clears the
    /// author's refusals. The size, encoding and signature checks run first, as for [`EntryStore::insert`].
    pub fn refuse(&self, e: &SignedEntry, reason: &str) -> Result<InsertOutcome> {
        self.insert_checked(e, Some(reason), None, None)
    }

    /// Inserts an entry as [`EntryStore::insert`] does, if `fits` takes it. After the size, encoding and signature
    /// checks, `fits` sees the entry's author, type and the status it would be stored with (the store's lock is held:
    /// it must not call the store), and says where it goes: the author's feed, or the unknown-author cache
    /// ([`Store::drop_unreplicated`] drops the first once the author is not replicated, the cache's own rules the
    /// second). When it says no, nothing is recorded and the outcome is [`InsertOutcome::Known`]: the ID stays unknown,
    /// so a later sync may fetch it again.
    pub fn insert_if(&self, e: &SignedEntry, fits: Fits<'_>) -> Result<InsertOutcome> {
        self.insert_checked(e, None, Some(fits), None)
    }

    /// Forgets the refused entry IDs of an author (after an unblock, or a raised quota), so they can be fetched again.
    pub fn forget_refused(&self, author: &PublicKey) -> Result<usize> {
        let g = self.lock();
        g.conn.execute("DELETE FROM entries WHERE author = ?1 AND status = ?2", params![author.0, REFUSED]).db()
    }

    /// Several entries, `device` and `revoke` entries first (as a response's entries go in); each into its author's
    /// feed or the unknown-author cache by the trust sets before the first.
    pub fn insert_all(&self, entries: &[SignedEntry]) -> Result<Vec<InsertOutcome>> {
        self.insert_all_in(entries, None)
    }

    /// [`Store::insert_all`] in a scope: public (`None`) or a private group's.
    pub(crate) fn insert_all_in(&self, entries: &[SignedEntry], scope: Option<&GroupId>) -> Result<Vec<InsertOutcome>> {
        let mut order: Vec<usize> = (0..entries.len()).collect();
        let root = |e: &SignedEntry| {
            decode_envelope(&e.entry_bytes)
                .is_ok_and(|env| env.v == 1 && szn_model::validity::root_signed(&env.type_name))
        };
        order.sort_by_key(|&n| !root(&entries[n]));
        let replicated = crate::leaving::replicated(&*self.reader_fresh()?)?;
        let mut out = vec![InsertOutcome::Known; entries.len()];
        for n in order {
            // A group's entries are its members' feeds, kept while the node is in the group.
            let mut take = |a: &Arrival<'_>| if scope.is_some() { Take::Feed } else { take_by(&replicated, a.author) };
            out[n] = self.insert_checked(&entries[n], None, Some(&mut take), scope)?;
        }
        Ok(out)
    }

    /// What the store knows of an entry ID.
    pub fn entry_info(&self, id: &EntryId) -> Result<Option<EntryInfo>> {
        let g = self.reader()?;
        let row = g
            .query_row(
                "SELECT author, signer, ts, type, v, status, wait_blob, reason, received, kept, grp FROM entries
                 WHERE id = ?1",
                [id.0],
                |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, Option<Vec<u8>>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, bool>(9)?,
                        r.get::<_, Option<Vec<u8>>>(10)?,
                    ))
                },
            )
            .optional()
            .db()?;
        row.map(|(author, signer, ts, type_name, v, status, wait, reason, received, kept, grp)| {
            Ok(EntryInfo {
                id: *id,
                author: PublicKey(b32(&author)?),
                signer: PublicKey(b32(&signer)?),
                ts: u(ts),
                type_name,
                v: u(v),
                status: Status::from_row(status, wait)?,
                reason,
                received: u(received),
                kept,
                group: grp.map(|g| b32(&g).map(GroupId)).transpose()?,
            })
        })
        .transpose()
    }

    /// The decoded entry, when held (in any status that keeps the bytes).
    pub fn entry(&self, id: &EntryId) -> Result<Option<Entry>> {
        let g = self.reader()?;
        let bytes: Option<Option<Vec<u8>>> =
            g.query_row("SELECT bytes FROM entries WHERE id = ?1", [id.0], |r| r.get(0)).optional().db()?;
        bytes.flatten().map(|b| szn_model::decode_entry(&b).map_err(|e| Error::Encoding(e.to_string()))).transpose()
    }

    /// Runs the clock rule for entries that were from the future (also done by every view).
    pub fn refresh(&self) -> Result<()> {
        let now = self.now();
        let mut g = self.lock();
        let Inner { conn, keys } = &mut *g;
        promote_due(conn, keys, now).inspect_err(|_| keys.clear())
    }

    /// The writer, after the clock rule ran.
    pub(crate) fn fresh(&self) -> Result<crate::Writer<'_>> {
        let now = self.now();
        let mut g = self.lock();
        let Inner { conn, keys } = &mut *g;
        if let Err(e) = promote_due(conn, keys, now) {
            keys.clear();
            return Err(e);
        }
        Ok(g)
    }
}

impl EntryStore for Store {
    /// The rows the writer had changed when it was last released: every write moves it.
    fn generation(&self) -> Option<u64> {
        Some(self.changes.load(std::sync::atomic::Ordering::Acquire))
    }

    fn state(&self, id: &EntryId) -> Result<EntryState> {
        let g = self.reader()?;
        let row: Option<(i64, Option<Vec<u8>>)> = g
            .prepare_cached("SELECT status, wait_blob FROM entries WHERE id = ?1")
            .db()?
            .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .db()?;
        Ok(match row {
            None => EntryState::Unknown,
            Some((code, wait)) => {
                if Status::from_row(code, wait)?.held() {
                    EntryState::Held
                } else {
                    EntryState::Invalid
                }
            }
        })
    }

    /// Held entries in any status that is not invalid: valid, uninterpreted or pending. What to send peers comes from
    /// [`EntryStore::bundle`], which leaves pending entries out.
    fn get(&self, id: &EntryId) -> Result<Option<SignedEntry>> {
        let g = self.reader()?;
        let row: Option<(Vec<u8>, Vec<u8>)> = g
            .prepare_cached(&format!(
                "SELECT bytes, sig FROM entries WHERE id = ?1 AND status IN (0, 1, 2, 3, 4) AND {PUBLIC}"
            ))
            .db()?
            .query_row([id.0], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .db()?;
        row.map(|(b, s)| signed(b, s)).transpose()
    }

    /// Public entries only: a group entry is rejected ([`RejectReason::Scope`]); group entries go in through
    /// [`crate::GroupScope`]. Into the author's feed while the author is replicated, else into the unknown-author
    /// cache.
    fn insert(&self, entry: &SignedEntry) -> Result<InsertOutcome> {
        self.insert_checked(entry, None, None, None)
    }

    fn sync_items(&self, authors: &[PublicKey]) -> Result<Vec<SyncItem>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(&format!("SELECT ts, id FROM entries WHERE author = ?1 AND {IN_SYNC_SET} AND {PUBLIC}"))
            .db()?;
        let mut items = Vec::new();
        for a in authors.iter().collect::<HashSet<_>>() {
            let rows = st.query_map([a.0], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))).db()?;
            for row in rows {
                let (ts, id) = row.db()?;
                items.push(SyncItem { ts: u(ts), id: EntryId(b32(&id)?) });
            }
        }
        items.sort();
        Ok(items)
    }

    fn sync_items_typed(&self, authors: &[PublicKey], types: &[String]) -> Result<Vec<SyncItem>> {
        let g = self.reader_fresh()?;
        let marks = (0..types.len()).map(|n| format!("?{}", n + 2)).collect::<Vec<_>>().join(", ");
        let mut st = g
            .prepare(&format!(
                "SELECT ts, id FROM entries WHERE author = ?1 AND {IN_SYNC_SET} AND {PUBLIC} AND type IN ({marks})"
            ))
            .db()?;
        let mut items = Vec::new();
        for a in authors.iter().collect::<HashSet<_>>() {
            let args = std::iter::once(rusqlite::types::Value::Blob(a.0.to_vec()))
                .chain(types.iter().map(|t| rusqlite::types::Value::Text(t.clone())));
            let rows = st
                .query_map(rusqlite::params_from_iter(args), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
                .db()?;
            for row in rows {
                let (ts, id) = row.db()?;
                items.push(SyncItem { ts: u(ts), id: EntryId(b32(&id)?) });
            }
        }
        items.sort();
        Ok(items)
    }

    fn bundle(&self, ids: &[EntryId]) -> Result<EntryBundle> {
        let g = self.reader_fresh()?;
        bundle_of(&g, ids.iter().copied(), None)
    }

    /// Matches in the order `authors_first`, then the user's trusted authors (SPEC §6), then others, each by entry
    /// ID. The cursor is the rank and ID of the last entry returned (33 bytes). At most [`FIND_LIMIT`] per page.
    fn find(&self, query: &FindQuery) -> Result<FindPage> {
        let g = self.reader_fresh()?;
        find_in(&g, query, None)
    }
}

/// [`EntryStore::find`] in a scope: public entries (`None`), or a group's entries by its members.
pub(crate) fn find_in(conn: &Connection, query: &FindQuery, scope: Option<&GroupId>) -> Result<FindPage> {
    let after = query.cursor.as_deref().map(decode_cursor).transpose()?;
    let trust = trust::sets(conn)?;
    let keys: Vec<[u8; 32]> = match &query.keys {
        FindKeys::Tracks(ids) => ids.iter().map(|i| i.0).collect(),
        FindKeys::Tocs(ids) => ids.iter().map(|i| i.0).collect(),
    };
    let mut st = conn
        .prepare_cached(
            "SELECT e.id, e.author FROM mentions m JOIN entries e ON e.rowid = m.entry
             WHERE m.key = ?1 AND e.status = 0
               AND (CASE WHEN ?2 IS NULL THEN e.grp IS NULL
                         ELSE e.grp = ?2 AND e.author IN (SELECT key FROM group_members WHERE grp = ?2) END)",
        )
        .db()?;
    let mut matches: HashMap<[u8; 32], u8> = HashMap::new();
    for k in keys.iter().collect::<HashSet<_>>() {
        let rows = st
            .query_map(params![k, scope.map(|g| g.0)], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .db()?;
        for row in rows {
            let (id, author) = row.db()?;
            let author = PublicKey(b32(&author)?);
            let rank = if query.authors_first.contains(&author) {
                0
            } else if trust.is_trusted(&author) {
                1
            } else {
                2
            };
            matches.insert(b32(&id)?, rank);
        }
    }
    let mut list: Vec<(u8, [u8; 32])> = matches.into_iter().map(|(id, rank)| (rank, id)).collect();
    list.sort();
    list.retain(|x| after.is_none_or(|c| *x > c));
    let limit = query.limit.min(FIND_LIMIT) as usize;
    let page = &list[..limit.min(list.len())];
    let cursor = (list.len() > page.len() && !page.is_empty()).then(|| encode_cursor(page[page.len() - 1]));
    Ok(FindPage { bundle: bundle_of(conn, page.iter().map(|(_, id)| EntryId(*id)), scope)?, cursor })
}
