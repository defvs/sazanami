//! Read queries the daemon's views need: register timestamps for signing (SPEC §5 Clocks), the active profile of a
//! key, the notes on a target, ID prefixes, the entries of an author, and records whose ranking facts are not known.

use rusqlite::{OptionalExtension, params};
use szn_model::validity::Register;
use szn_model::{BlobHash, EntryBody, EntryId, HexPrefix, NoteTarget, PcmId, Profile, PublicKey, Result, VersionId};

use crate::entries::{IN_SYNC_SET, u};
use crate::trust::{BLOCK, TRUST, counts_in_group, not_retracted};
use crate::{Db, Store, b32};

const PROFILE: i64 = 2;

/// What an ID prefix names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// An entry the store holds (any status but invalid), with its type.
    Entry(EntryId, String),
    /// The version of at least one record.
    Version(VersionId),
    /// A track of a record or of the library.
    Track(PcmId),
    /// A stored blob, or a library file with that BLAKE3.
    Blob(BlobHash),
}

/// A visible record (valid, not retracted, not superseded), for browsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordRow {
    /// The record.
    pub entry: EntryId,
    /// Its author.
    pub author: PublicKey,
    /// Its version.
    pub version: VersionId,
    /// `title`.
    pub title: String,
    /// `artist`.
    pub artist: String,
    /// Its `ts`.
    pub ts: u64,
}

/// A note on a target, as the notes table holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteRef {
    /// The note entry.
    pub id: EntryId,
    /// Its author.
    pub author: PublicKey,
    /// Its kind name.
    pub kind: String,
    /// Its `ts`.
    pub ts: u64,
}

fn target_parts(t: &NoteTarget) -> (i64, [u8; 32]) {
    match t {
        NoteTarget::Entry(e) => (0, e.0),
        NoteTarget::Version(v) => (1, v.0),
        NoteTarget::Track(p) => (2, p.0),
        NoteTarget::Toc(t) => (3, t.0),
    }
}

impl Store {
    /// The `ts` of every entry of `author` in a register, for [`szn_model::validity::signing_ts`].
    pub fn register_ts(&self, author: &PublicKey, register: &Register) -> Result<Vec<u64>> {
        let g = self.reader()?;
        let (kind, key) = match register {
            Register::Trust(k) => (TRUST, Some(k.0)),
            Register::Block(k) => (BLOCK, Some(k.0)),
            Register::Profile => (PROFILE, None),
        };
        let mut st = g.prepare_cached("SELECT ts FROM registers WHERE author = ?1 AND kind = ?2 AND key IS ?3").db()?;
        let rows = st.query_map(params![author.0, kind, key], |r| r.get::<_, i64>(0)).db()?;
        rows.map(|r| r.db().map(u)).collect()
    }

    /// The active `profile` of a key: its valid, non-retracted profile entry with the highest `(ts, entry_id)`.
    pub fn profile(&self, author: &PublicKey) -> Result<Option<(EntryId, Profile)>> {
        let id: Option<Vec<u8>> = {
            let g = self.reader_fresh()?;
            g.query_row(
                &format!(
                    "SELECT r.id FROM registers r WHERE r.author = ?1 AND r.kind = ?2 AND {}
                         ORDER BY r.ts DESC, r.id DESC LIMIT 1",
                    not_retracted("r")
                ),
                params![author.0, PROFILE],
                |r| r.get(0),
            )
            .optional()
            .db()?
        };
        let Some(id) = id else { return Ok(None) };
        let id = EntryId(b32(&id)?);
        Ok(match self.entry(&id)?.map(|e| e.body) {
            Some(EntryBody::Profile(p)) => Some((id, p)),
            _ => None,
        })
    }

    /// The valid, non-retracted notes whose `target` or `other` is one of `targets`, oldest first.
    pub fn notes_on(&self, targets: &[NoteTarget]) -> Result<Vec<NoteRef>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT n.id, n.author, n.kind, n.ts FROM notes n
                 WHERE ((n.target_kind = ?1 AND n.target = ?2) OR (n.other_kind = ?1 AND n.other = ?2)) AND {} AND {}",
                not_retracted("n"),
                counts_in_group("n")
            ))
            .db()?;
        let mut out = Vec::new();
        for t in targets {
            let (kind, bytes) = target_parts(t);
            let rows = st
                .query_map(params![kind, bytes], |r| {
                    Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
                })
                .db()?;
            for row in rows {
                let (id, author, kind, ts) = row.db()?;
                let n = NoteRef { id: EntryId(b32(&id)?), author: PublicKey(b32(&author)?), kind, ts: u(ts) };
                if !out.contains(&n) {
                    out.push(n);
                }
            }
        }
        out.sort_by_key(|n| (n.ts, n.id));
        Ok(out)
    }

    /// What an ID prefix may name: entries, versions, tracks and blobs whose ID starts with it.
    pub fn resolve(&self, prefix: &HexPrefix) -> Result<Vec<Resolved>> {
        let (lo, hi) = prefix.bounds();
        let g = self.reader()?;
        let mut out = Vec::new();
        let ids = |sql: &str| -> Result<Vec<(Vec<u8>, Option<String>)>> {
            let mut st = g.prepare_cached(sql).db()?;
            let rows = st
                .query_map(params![lo, hi], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<String>>(1)?)))
                .db()?;
            rows.map(|r| r.db()).collect()
        };
        for (id, t) in ids("SELECT id, type FROM entries WHERE id BETWEEN ?1 AND ?2 AND bytes IS NOT NULL LIMIT 20")? {
            out.push(Resolved::Entry(EntryId(b32(&id)?), t.unwrap_or_default()));
        }
        for (v, _) in ids("SELECT DISTINCT version, NULL FROM records WHERE version BETWEEN ?1 AND ?2 LIMIT 20")? {
            out.push(Resolved::Version(VersionId(b32(&v)?)));
        }
        for (p, _) in ids("SELECT pcm_id, NULL FROM record_tracks WHERE pcm_id BETWEEN ?1 AND ?2
             UNION SELECT pcm_id, NULL FROM track_locations WHERE pcm_id BETWEEN ?1 AND ?2 LIMIT 20")?
        {
            out.push(Resolved::Track(PcmId(b32(&p)?)));
        }
        for (b, _) in ids("SELECT hash, NULL FROM blobs WHERE hash BETWEEN ?1 AND ?2
             UNION SELECT blake3, NULL FROM library_files WHERE blake3 BETWEEN ?1 AND ?2 LIMIT 20")?
        {
            out.push(Resolved::Blob(BlobHash(b32(&b)?)));
        }
        out.retain(|r| {
            let bytes = match r {
                Resolved::Entry(e, _) => &e.0,
                Resolved::Version(v) => &v.0,
                Resolved::Track(p) => &p.0,
                Resolved::Blob(b) => &b.0,
            };
            prefix.matches(bytes)
        });
        Ok(out)
    }

    /// The entries of an author in the reconciliation set (valid or uninterpreted), of one type when `type_name` is
    /// given: `(ts, id, type)`, oldest first.
    pub fn entries_of(&self, author: &PublicKey, type_name: Option<&str>) -> Result<Vec<(u64, EntryId, String)>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(&format!(
                "SELECT ts, id, type FROM entries WHERE author = ?1 AND {IN_SYNC_SET} AND (?2 IS NULL OR type = ?2)
                 ORDER BY ts, id"
            ))
            .db()?;
        let rows = st
            .query_map(params![author.0, type_name], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?))
            })
            .db()?;
        rows.map(|r| {
            let (ts, id, t) = r.db()?;
            Ok((u(ts), EntryId(b32(&id)?), t))
        })
        .collect()
    }

    /// Valid release records by these authors whose ranking facts ([`Store::set_record_facts`]) are not set yet.
    pub fn records_missing_facts(&self, authors: &[PublicKey], limit: usize) -> Result<Vec<EntryId>> {
        self.authors_records(
            "SELECT e.id FROM records r JOIN entries e ON e.rowid = r.entry
             WHERE e.author = ?1 AND e.status = 0 AND NOT EXISTS (SELECT 1 FROM record_facts f WHERE f.entry = e.id)
             LIMIT ?2",
            authors,
            limit,
        )
    }

    /// Valid release records by these authors whose AccurateRip result is not known yet
    /// ([`crate::RecordFacts::ar_unknown`]).
    pub fn records_ar_unknown(&self, authors: &[PublicKey], limit: usize) -> Result<Vec<EntryId>> {
        self.authors_records(
            "SELECT e.id FROM records r JOIN entries e ON e.rowid = r.entry JOIN record_facts f ON f.entry = e.id
             WHERE e.author = ?1 AND e.status = 0 AND f.accurate = 2
             LIMIT ?2",
            authors,
            limit,
        )
    }

    /// The records `sql` gives for each author (`?1`) in turn, up to `limit` (`?2`) in all.
    fn authors_records(&self, sql: &str, authors: &[PublicKey], limit: usize) -> Result<Vec<EntryId>> {
        let g = self.reader_fresh()?;
        let mut st = g.prepare_cached(sql).db()?;
        let mut out = Vec::new();
        for a in authors {
            let rows = st.query_map(params![a.0, limit as i64], |r| r.get::<_, Vec<u8>>(0)).db()?;
            for r in rows {
                out.push(EntryId(b32(&r.db()?)?));
            }
            if out.len() >= limit {
                break;
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    /// Every visible record; with `held`, only those with a track in a library folder.
    pub fn visible_records(&self, held: bool) -> Result<Vec<RecordRow>> {
        let g = self.reader_fresh()?;
        let held = if held {
            "AND EXISTS (SELECT 1 FROM record_tracks t JOIN track_locations l ON l.pcm_id = t.pcm_id
                         WHERE t.entry = v.entry)"
        } else {
            ""
        };
        let mut st = g
            .prepare_cached(&format!(
                "SELECT v.id, v.author, v.version, v.title, v.artist, e.ts FROM visible_records v
                 JOIN entries e ON e.rowid = v.entry WHERE e.status = 0 {held}"
            ))
            .db()?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .db()?;
        rows.map(|r| {
            let (id, author, version, title, artist, ts) = r.db()?;
            Ok(RecordRow {
                entry: EntryId(b32(&id)?),
                author: PublicKey(b32(&author)?),
                version: VersionId(b32(&version)?),
                title,
                artist,
                ts: u(ts),
            })
        })
        .collect()
    }

    /// The valid release records of a version.
    pub fn records_of_version(&self, version: &VersionId) -> Result<Vec<EntryId>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(
                "SELECT e.id FROM records r JOIN entries e ON e.rowid = r.entry WHERE r.version = ?1 AND e.status = 0
                 ORDER BY e.ts, e.id",
            )
            .db()?;
        let rows = st.query_map([version.0], |r| r.get::<_, Vec<u8>>(0)).db()?;
        rows.map(|r| Ok(EntryId(b32(&r.db()?)?))).collect()
    }

    /// The valid release records holding a track (by its `pcm_id`, track 0 excluded).
    pub fn records_with_track(&self, pcm_id: &PcmId) -> Result<Vec<EntryId>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare_cached(
                "SELECT e.id FROM record_tracks t JOIN entries e ON e.rowid = t.entry WHERE t.pcm_id = ?1
                 AND e.status = 0 ORDER BY e.ts, e.id",
            )
            .db()?;
        let rows = st.query_map([pcm_id.0], |r| r.get::<_, Vec<u8>>(0)).db()?;
        rows.map(|r| Ok(EntryId(b32(&r.db()?)?))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use szn_model::{Entry, Note, NoteKind, SecretKey, Trust};

    fn signed(root: &SecretKey, dev: &SecretKey, ts: u64, body: EntryBody) -> szn_model::SignedEntry {
        let e = Entry { v: 1, author: root.public(), signer: dev.public(), ts, body };
        dev.sign_entry(&e).unwrap()
    }

    #[test]
    fn registers_profiles_notes_prefixes() {
        use szn_model::EntryStore;
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_with_clock(&d.path().join("s.sqlite"), Box::new(|| 2_000_000)).unwrap();
        let root = SecretKey::from_seed(&[1; 32]);
        let dev = SecretKey::from_seed(&[2; 32]);
        let dev_e = Entry {
            v: 1,
            author: root.public(),
            signer: root.public(),
            ts: 1000,
            body: EntryBody::Device(szn_model::Device { key: dev.public(), label: None }),
        };
        s.insert(&root.sign_entry(&dev_e).unwrap()).unwrap();
        let other = SecretKey::from_seed(&[3; 32]).public();
        let t = signed(&root, &dev, 1500, EntryBody::Trust(Trust { key: other, note: None }));
        s.insert(&t).unwrap();
        assert_eq!(s.register_ts(&root.public(), &Register::Trust(other)).unwrap(), vec![1500]);
        assert!(s.register_ts(&root.public(), &Register::Block(other)).unwrap().is_empty());

        for (ts, name) in [(1600, "old"), (1700, "new")] {
            let p = Profile { name: name.into(), about: None, avatar: None };
            s.insert(&signed(&root, &dev, ts, EntryBody::Profile(p))).unwrap();
        }
        assert_eq!(s.profile(&root.public()).unwrap().unwrap().1.name, "new");
        assert_eq!(s.register_ts(&root.public(), &Register::Profile).unwrap().len(), 2);

        let tid = szn_model::entry_id(&t.entry_bytes);
        let note = Note {
            target: NoteTarget::Entry(tid),
            kind: NoteKind::Comment,
            text: Some("x".into()),
            fields: None,
            other: None,
        };
        let n = signed(&root, &dev, 1800, EntryBody::Note(note));
        s.insert(&n).unwrap();
        let notes = s.notes_on(&[NoteTarget::Entry(tid)]).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].kind, "comment");

        let prefix: HexPrefix = tid.to_hex()[..10].parse().unwrap();
        assert!(s.resolve(&prefix).unwrap().contains(&Resolved::Entry(tid, "trust".into())));
        assert_eq!(s.entries_of(&root.public(), Some("profile")).unwrap().len(), 2);
        assert_eq!(s.entries_of(&root.public(), None).unwrap().len(), 5);
    }
}
