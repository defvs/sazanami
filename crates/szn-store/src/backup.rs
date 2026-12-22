//! What a backup file takes from the store and gives back to it (SPEC §10, Backups): the entries of the node's
//! identities and groups, the author limits, the founder's invites as they stand, and a digest of what an automatic
//! copy follows.

use rusqlite::{OptionalExtension, params};
use szn_model::invite::Invite;
use szn_model::{Error, GroupId, PublicKey, Result, Signature, SignedEntry};

use crate::entries::{i, u};
use crate::{Db, Store, b32};

/// One of the founder's invites with everything the store keeps of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteRow {
    /// The invite.
    pub invite: Invite,
    /// Who it is for, as the founder named it.
    pub name: Option<String>,
    /// When it was made (Unix ms).
    pub created: u64,
    /// When it was used (Unix ms).
    pub used: Option<u64>,
    /// The identity that used it.
    pub used_by: Option<PublicKey>,
    /// When it was cancelled (Unix ms).
    pub cancelled: Option<u64>,
}

fn sig_of(s: Vec<u8>) -> Result<Signature> {
    let s: [u8; 64] = s.try_into().map_err(|_| Error::Backend("stored signature of the wrong length".into()))?;
    Ok(Signature(s))
}

impl Store {
    /// Every author limit the user set: `(key, bytes)`, by key.
    pub fn limits_all(&self) -> Result<Vec<(PublicKey, u64)>> {
        let g = self.reader()?;
        let mut st = g.prepare_cached("SELECT key, bytes FROM author_limits ORDER BY key").db()?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))).db()?;
        rows.map(|r| {
            let (k, n) = r.db()?;
            Ok((PublicKey(b32(&k)?), u(n)))
        })
        .collect()
    }

    /// The entries held with their bytes (valid, pending, or signed by a revoked device) that are authored by one of
    /// `authors` (in any scope) or belong to one of `groups`, with the public `device` and `revoke` entries of every
    /// author of those group entries: `device` and `revoke` entries first, then by `ts` and ID.
    pub fn backup_entries(&self, authors: &[PublicKey], groups: &[GroupId]) -> Result<Vec<SignedEntry>> {
        type Row = (Vec<u8>, Vec<u8>, Vec<u8>, bool, i64);
        let g = self.reader_fresh()?;
        let cols = "SELECT id, bytes, sig, type IN ('device', 'revoke') AND grp IS NULL, ts FROM entries";
        let held = "status BETWEEN 0 AND 5 AND bytes IS NOT NULL AND sig IS NOT NULL";
        let by_author = format!("{cols} WHERE author = ?1 AND {held}");
        let by_group = format!("{cols} WHERE grp = ?1 AND {held}");
        let members = format!(
            "{cols} WHERE grp IS NULL AND type IN ('device', 'revoke') AND {held}
               AND author IN (SELECT DISTINCT author FROM entries WHERE grp = ?1)"
        );
        let mut rows: Vec<Row> = Vec::new();
        let keys = authors
            .iter()
            .map(|a| (&by_author, a.0))
            .chain(groups.iter().map(|x| (&by_group, x.0)))
            .chain(groups.iter().map(|x| (&members, x.0)));
        for (sql, key) in keys {
            let mut st = g.prepare_cached(sql).db()?;
            let found = st.query_map([key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).db()?;
            for row in found {
                rows.push(row.db()?);
            }
        }
        // Key entries first (so that what they authorise is valid when it goes in), then by time.
        rows.sort_by(|a, b| b.3.cmp(&a.3).then(a.4.cmp(&b.4)).then(a.0.cmp(&b.0)));
        let mut seen = std::collections::HashSet::new();
        rows.retain(|r| seen.insert(r.0.clone()));
        rows.into_iter()
            .map(|(_, bytes, sig, _, _)| Ok(SignedEntry { entry_bytes: bytes, sig: sig_of(sig)? }))
            .collect()
    }

    /// The founder's invites of a group with when they were used or cancelled, oldest first.
    pub fn group_invite_rows(&self, id: &GroupId) -> Result<Vec<InviteRow>> {
        let g = self.reader()?;
        let mut st = g
            .prepare(
                "SELECT data, name, created, used, used_by, cancelled FROM group_invites WHERE grp = ?1
                 ORDER BY created, token",
            )
            .db()?;
        type Row = (Vec<u8>, Option<String>, i64, Option<i64>, Option<Vec<u8>>, Option<i64>);
        let rows = st
            .query_map([id.0], |r| -> rusqlite::Result<Row> {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .db()?;
        let mut out = Vec::new();
        for row in rows {
            let (data, name, created, used, used_by, cancelled) = row.db()?;
            out.push(InviteRow {
                invite: Invite::from_cbor(&data).map_err(|e| Error::Encoding(e.0))?,
                name,
                created: u(created),
                used: used.map(u),
                used_by: used_by.map(|k| b32(&k).map(PublicKey)).transpose()?,
                cancelled: cancelled.map(u),
            });
        }
        Ok(out)
    }

    /// Puts back one of the founder's invites as a backup holds it; false (and no change) when the store has its
    /// token already.
    pub fn restore_group_invite(&self, row: &InviteRow) -> Result<bool> {
        let n = self
            .lock()
            .conn
            .execute(
                "INSERT OR IGNORE INTO group_invites (token, grp, name, data, created, expires, used, used_by, cancelled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    row.invite.token,
                    row.invite.group.0,
                    row.name,
                    row.invite.to_cbor(),
                    i(row.created),
                    i(row.invite.expires),
                    row.used.map(i),
                    row.used_by.map(|k| k.0.to_vec()),
                    row.cancelled.map(i),
                ],
            )
            .db()?;
        Ok(n > 0)
    }

    /// A value kept for the node itself (`meta`), under a name starting with `backup_`.
    pub fn backup_meta(&self, name: &str) -> Result<Option<Vec<u8>>> {
        debug_assert!(name.starts_with("backup_"));
        let r = self.reader()?;
        crate::get_meta(&r, name)
    }

    /// Sets a value of [`Store::backup_meta`].
    pub fn set_backup_meta(&self, name: &str, value: &[u8]) -> Result<()> {
        debug_assert!(name.starts_with("backup_"));
        crate::set_meta(&self.lock().conn, name, value)
    }

    /// A digest of what a change of makes a new automatic backup copy due: the follows and their order, the author
    /// limits, the node's identities, its groups and their states, the founder's invites, and the library folders with
    /// their sharing.
    pub fn backup_digest(&self) -> Result<[u8; 32]> {
        let g = self.reader_fresh()?;
        let mut h = blake3::Hasher::new();
        for (what, sql) in [
            ("follows", "SELECT key, priority FROM follows ORDER BY priority, key"),
            ("limits", "SELECT key, bytes FROM author_limits ORDER BY key"),
            ("identities", "SELECT key, NULL FROM identities ORDER BY key"),
            ("groups", "SELECT id, state FROM my_groups ORDER BY id"),
            (
                "invites",
                "SELECT token, coalesce(used, 0) + 2 * coalesce(cancelled, 0) FROM group_invites ORDER BY token",
            ),
            ("folders", "SELECT path, shared FROM library_roots ORDER BY path"),
            ("shares", "SELECT root, grp FROM root_groups ORDER BY root, grp"),
        ] {
            h.update(what.as_bytes());
            let mut st = g.prepare_cached(sql).db()?;
            let mut rows = st.query([]).db()?;
            while let Some(r) = rows.next().db()? {
                let a: rusqlite::types::Value = r.get(0).db()?;
                let b: rusqlite::types::Value = r.get(1).db()?;
                for v in [a, b] {
                    match v {
                        rusqlite::types::Value::Blob(x) => {
                            h.update(&(x.len() as u64).to_le_bytes());
                            h.update(&x);
                        }
                        rusqlite::types::Value::Integer(n) => {
                            h.update(&n.to_le_bytes());
                        }
                        rusqlite::types::Value::Text(t) => {
                            h.update(&(t.len() as u64).to_le_bytes());
                            h.update(t.as_bytes());
                        }
                        _ => {
                            h.update(&[0xff]);
                        }
                    }
                }
            }
        }
        Ok(*h.finalize().as_bytes())
    }

    /// Whether the store holds an entry with its bytes (valid, pending, or signed by a revoked device).
    pub fn holds_entry(&self, id: &szn_model::EntryId) -> Result<bool> {
        let g = self.reader()?;
        Ok(g.query_row(
            "SELECT 1 FROM entries WHERE id = ?1 AND status BETWEEN 0 AND 5 AND bytes IS NOT NULL",
            [id.0],
            |_| Ok(()),
        )
        .optional()
        .db()?
        .is_some())
    }
}
