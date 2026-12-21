//! Album groups and ranking (SPEC §7), and the supersede and retract views (SPEC §5).
//!
//! Only visible records take part: valid releases that are neither retracted nor superseded. Choices SPEC leaves
//! open, taken here:
//! - a `same_release` note's `track` target resolves to no record (a shared `pcm_id` never groups);
//! - a record by an unknown or blocked author that matches no trusted record forms a group of its own, even when
//!   other unknown records share its version;
//! - "first trusted record" picks, within one rule, the record with the lowest entry ID; the TOC rule goes in disc
//!   order, and rule 3 tries `mb_release` before `vgmdb`;
//! - log scores and "verified" come from [`RecordFacts`] of records by the user or trusted authors (set by the rip
//!   crate), or from the user's own audio once held ([`Store::set_version_facts`]), which replaces them.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, params};
use szn_model::{EntryId, PcmId, PublicKey, Result, TocId, VersionId};

use crate::entries::u;
use crate::trust::{AuthorClass, TrustSets, counts_in_group, not_retracted, sets};
use crate::{Db, Store, b32};

/// Why two records are in one group.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EdgeReason {
    /// Rule 1: the same version.
    Version(VersionId),
    /// Rule 2: the same TOC.
    Toc(TocId),
    /// Rule 3: the same MusicBrainz release.
    MbRelease(String),
    /// Rule 3: the same VGMdb ID.
    Vgmdb(String),
    /// Rule 4: a trusted key's `same_release` note.
    SameRelease {
        /// The note.
        note: EntryId,
        /// Its author.
        by: PublicKey,
    },
}

/// An edge between two records of a group (`a` < `b`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupEdge {
    /// One record.
    pub a: EntryId,
    /// The other.
    pub b: EntryId,
    /// Why.
    pub reason: EdgeReason,
}

/// A record in a group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMember {
    /// The record.
    pub entry: EntryId,
    /// Its author.
    pub author: PublicKey,
    /// How the user treats the author.
    pub class: AuthorClass,
    /// Its version.
    pub version: VersionId,
    /// Joined through the one edge to the first trusted record it matches (unknown or blocked author).
    pub attached: bool,
}

/// What a record's log and AccurateRip results give, as checked by the rip crate (SPEC §7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RecordFacts {
    /// AccurateRip match on every track.
    pub accurate_rip: bool,
    /// AccurateRip not known yet (the lookup failed, or lookups were off): read as not accurate, and `accurate_rip`
    /// is then false. The node asks again later ([`Store::records_ar_unknown`]); it never leaves the node.
    pub ar_unknown: bool,
    /// The score of the record's log, when the log binds to the record.
    pub log_score: Option<u32>,
}

impl RecordFacts {
    /// Verified accurate: AccurateRip match on every track, or a bound log scoring 100.
    pub fn verified(&self) -> bool {
        self.accurate_rip || self.log_score == Some(100)
    }

    /// The `accurate` column: 1 accurate, 0 not, 2 not known yet.
    fn accurate_column(&self) -> i64 {
        if self.ar_unknown { 2 } else { i64::from(self.accurate_rip) }
    }

    /// From an `accurate, log_score` row; every read of the `accurate` column goes through it, so that 2 (not known
    /// yet) reads as not accurate.
    pub(crate) fn from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let accurate: i64 = r.get(0)?;
        Ok(Self { accurate_rip: accurate == 1, ar_unknown: accurate == 2, log_score: r.get(1)? })
    }
}

/// Why a version ranks where it does (SPEC §7, in order).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RankReason {
    /// A followed key's `bad_rip` note: at the bottom, flagged.
    BadRip {
        /// The followed key (or the user).
        by: PublicKey,
        /// The note.
        note: EntryId,
    },
    /// A followed key's `preferred` note: at the top.
    Preferred {
        /// The followed key (or the user).
        by: PublicKey,
        /// The note.
        note: EntryId,
    },
    /// Verified accurate.
    Verified {
        /// From the user's own audio rather than trusted records.
        from_audio: bool,
    },
    /// Distinct trusted authors (the user included) with a visible record of the version.
    TrustedAuthors(u32),
    /// The best log score.
    LogScore {
        /// The score.
        score: u32,
        /// From the user's own audio rather than trusted records.
        from_audio: bool,
    },
}

/// One version of a group, ranked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedVersion {
    /// The version.
    pub version: VersionId,
    /// The group's records of this version.
    pub records: Vec<EntryId>,
    /// A followed key's `bad_rip` decides it.
    pub flagged: bool,
    /// A followed key's `preferred` decides it.
    pub preferred: bool,
    /// Verified accurate.
    pub verified: bool,
    /// Distinct trusted authors with a record of it.
    pub trusted_authors: u32,
    /// The best log score.
    pub log_score: Option<u32>,
    /// The reasons, in ranking order.
    pub reasons: Vec<RankReason>,
}

impl RankedVersion {
    fn key(&self) -> (u8, bool, Reverse<u32>, Reverse<Option<u32>>, VersionId) {
        let tier = if self.preferred {
            0
        } else if self.flagged {
            2
        } else {
            1
        };
        (tier, !self.verified, Reverse(self.trusted_authors), Reverse(self.log_score), self.version)
    }
}

/// An album group: its records, the edges joining them, and its versions ranked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    /// The records, by entry ID.
    pub members: Vec<GroupMember>,
    /// The edges, each with its reason.
    pub edges: Vec<GroupEdge>,
    /// The versions, best first.
    pub ranking: Vec<RankedVersion>,
}

#[derive(Clone, Debug)]
struct Rec {
    id: EntryId,
    author: PublicKey,
    version: VersionId,
    tocs: Vec<TocId>,
    mb: Option<String>,
    vgmdb: Option<String>,
}

const REC: &str = "SELECT entry, id, author, version, mb_release, vgmdb FROM visible_records";

fn recs(conn: &Connection, filter: &str, key: &dyn rusqlite::ToSql) -> Result<Vec<Rec>> {
    let mut st = conn.prepare_cached(&format!("{REC} WHERE {filter} ORDER BY id")).db()?;
    let rows = st
        .query_map([key], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, Vec<u8>>(2)?,
                r.get::<_, Vec<u8>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .db()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .db()?;
    let mut tocs = conn.prepare_cached("SELECT toc FROM record_tocs WHERE entry = ?1 ORDER BY disc").db()?;
    rows.into_iter()
        .map(|(rowid, id, author, version, mb, vgmdb)| {
            let t: Vec<Vec<u8>> = tocs.query_map([rowid], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()?;
            Ok(Rec {
                id: EntryId(b32(&id)?),
                author: PublicKey(b32(&author)?),
                version: VersionId(b32(&version)?),
                tocs: t.iter().map(|t| b32(t).map(TocId)).collect::<Result<_>>()?,
                mb,
                vgmdb,
            })
        })
        .collect()
}

fn by_id(conn: &Connection, id: &EntryId) -> Result<Option<Rec>> {
    Ok(recs(conn, "id = ?1", &id.0)?.pop())
}

fn by_version(conn: &Connection, v: &VersionId) -> Result<Vec<Rec>> {
    recs(conn, "version = ?1", &v.0)
}

fn by_toc(conn: &Connection, t: &TocId) -> Result<Vec<Rec>> {
    recs(conn, "entry IN (SELECT entry FROM record_tocs WHERE toc = ?1)", &t.0)
}

/// Records sharing a key with `r` by rules 1–3, with the reason, rule by rule (TOCs in disc order).
fn matches(conn: &Connection, r: &Rec) -> Result<Vec<(Vec<Rec>, EdgeReason)>> {
    let mut out = vec![(by_version(conn, &r.version)?, EdgeReason::Version(r.version))];
    for t in &r.tocs {
        out.push((by_toc(conn, t)?, EdgeReason::Toc(*t)));
    }
    if let Some(mb) = &r.mb {
        out.push((recs(conn, "mb_release = ?1", mb)?, EdgeReason::MbRelease(mb.clone())));
    }
    if let Some(v) = &r.vgmdb {
        out.push((recs(conn, "vgmdb = ?1", v)?, EdgeReason::Vgmdb(v.clone())));
    }
    Ok(out)
}

/// The records a note target names, for `same_release` (a track names none).
fn resolve(conn: &Connection, kind: i64, key: &[u8; 32]) -> Result<Vec<Rec>> {
    match kind {
        0 => Ok(by_id(conn, &EntryId(*key))?.into_iter().collect()),
        1 => by_version(conn, &VersionId(*key)),
        3 => by_toc(conn, &TocId(*key)),
        _ => Ok(Vec::new()),
    }
}

/// Records joined to `r` by trusted keys' `same_release` notes.
fn same_release(conn: &Connection, trust: &TrustSets, r: &Rec) -> Result<Vec<(Vec<Rec>, EdgeReason)>> {
    let mut st = conn
        .prepare_cached(&format!(
            "SELECT n.id, n.author, n.target_kind, n.target, n.other_kind, n.other FROM notes n
             WHERE n.kind = 'same_release' AND n.other IS NOT NULL AND (n.target = ?1 OR n.other = ?1) AND {} AND {}",
            not_retracted("n"),
            counts_in_group("n")
        ))
        .db()?;
    let mut keys: Vec<(i64, [u8; 32])> = vec![(0, r.id.0), (1, r.version.0)];
    keys.extend(r.tocs.iter().map(|t| (3, t.0)));
    let mut out = Vec::new();
    for (kind, key) in keys {
        let rows = st
            .query_map([key], |q| {
                Ok((
                    q.get::<_, Vec<u8>>(0)?,
                    q.get::<_, Vec<u8>>(1)?,
                    q.get::<_, i64>(2)?,
                    q.get::<_, Vec<u8>>(3)?,
                    q.get::<_, i64>(4)?,
                    q.get::<_, Vec<u8>>(5)?,
                ))
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()?;
        for (id, author, tk, t, ok, o) in rows {
            let by = PublicKey(b32(&author)?);
            if !trust.is_trusted(&by) {
                continue;
            }
            let (t, o) = (b32(&t)?, b32(&o)?);
            let reason = EdgeReason::SameRelease { note: EntryId(b32(&id)?), by };
            if (tk, t) == (kind, key) {
                out.push((resolve(conn, ok, &o)?, reason.clone()));
            }
            if (ok, o) == (kind, key) {
                out.push((resolve(conn, tk, &t)?, reason));
            }
        }
    }
    Ok(out)
}

fn edge(x: EntryId, y: EntryId, reason: EdgeReason) -> GroupEdge {
    let (a, b) = if x < y { (x, y) } else { (y, x) };
    GroupEdge { a, b, reason }
}

/// The first trusted record an untrusted record matches, by rule 1, 2, then 3.
fn attach(conn: &Connection, trust: &TrustSets, r: &Rec) -> Result<Option<(Rec, EdgeReason)>> {
    for (list, reason) in matches(conn, r)? {
        if let Some(t) = list.into_iter().find(|t| t.id != r.id && trust.is_trusted(&t.author)) {
            return Ok(Some((t, reason)));
        }
    }
    Ok(None)
}

fn member(trust: &TrustSets, r: &Rec, attached: bool) -> GroupMember {
    GroupMember { entry: r.id, author: r.author, class: trust.class(&r.author), version: r.version, attached }
}

/// The group of a trusted record: the connected component of the edges among trusted records, plus the untrusted
/// records whose first trusted match is in it.
fn component(conn: &Connection, trust: &TrustSets, seed: Rec) -> Result<(Vec<Rec>, Vec<GroupMember>, Vec<GroupEdge>)> {
    let mut members: BTreeMap<EntryId, Rec> = BTreeMap::new();
    let mut edges = BTreeSet::new();
    let mut queue = vec![seed.clone()];
    members.insert(seed.id, seed);
    while let Some(r) = queue.pop() {
        let mut found = matches(conn, &r)?;
        found.extend(same_release(conn, trust, &r)?);
        for (list, reason) in found {
            for o in list.into_iter().filter(|o| o.id != r.id && trust.is_trusted(&o.author)) {
                edges.insert(edge(r.id, o.id, reason.clone()));
                if let std::collections::btree_map::Entry::Vacant(slot) = members.entry(o.id) {
                    slot.insert(o.clone());
                    queue.push(o);
                }
            }
        }
    }
    let mut attached: BTreeMap<EntryId, Rec> = BTreeMap::new();
    for r in members.values() {
        for (list, _) in matches(conn, r)? {
            for c in list.into_iter().filter(|c| !trust.is_trusted(&c.author)) {
                if attached.contains_key(&c.id) {
                    continue;
                }
                if let Some((t, reason)) = attach(conn, trust, &c)?
                    && members.contains_key(&t.id)
                {
                    edges.insert(edge(c.id, t.id, reason));
                    attached.insert(c.id, c);
                }
            }
        }
    }
    let mut out: Vec<GroupMember> = members.values().map(|r| member(trust, r, false)).collect();
    out.extend(attached.values().map(|r| member(trust, r, true)));
    out.sort_by_key(|m| m.entry);
    let all = members.into_values().chain(attached.into_values()).collect();
    Ok((all, out, edges.into_iter().collect()))
}

/// A followed key's `preferred` and `bad_rip` notes with the versions each applies to.
struct KeyNotes(Vec<((u64, EntryId), bool, Vec<VersionId>)>);

fn key_notes(conn: &Connection, key: &PublicKey) -> Result<KeyNotes> {
    let mut st = conn
        .prepare_cached(&format!(
            "SELECT n.id, n.ts, n.kind, n.target_kind, n.target FROM notes n
             WHERE n.author = ?1 AND n.kind IN ('preferred', 'bad_rip') AND {} AND {}",
            not_retracted("n"),
            counts_in_group("n")
        ))
        .db()?;
    let rows = st
        .query_map([key.0], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Vec<u8>>(4)?,
            ))
        })
        .db()?
        .collect::<rusqlite::Result<Vec<_>>>()
        .db()?;
    let mut out = Vec::new();
    for (id, ts, kind, tk, target) in rows {
        let versions: Vec<Vec<u8>> = match tk {
            1 => vec![target],
            0 => conn
                .prepare_cached("SELECT r.version FROM records r JOIN entries e ON e.rowid = r.entry WHERE e.id = ?1")
                .db()?
                .query_map([&target], |r| r.get(0))
                .db()?
                .collect::<rusqlite::Result<_>>()
                .db()?,
            2 => conn
                .prepare_cached(
                    "SELECT DISTINCT r.version FROM record_tracks t JOIN records r ON r.entry = t.entry
                     WHERE t.pcm_id = ?1",
                )
                .db()?
                .query_map([&target], |r| r.get(0))
                .db()?
                .collect::<rusqlite::Result<_>>()
                .db()?,
            _ => vec![],
        };
        let versions = versions.iter().map(|v| b32(v).map(VersionId)).collect::<Result<_>>()?;
        out.push(((u(ts), EntryId(b32(&id)?)), kind == "bad_rip", versions));
    }
    Ok(KeyNotes(out))
}

fn facts(conn: &Connection, table: &str, column: &str, key: &[u8; 32]) -> Result<Option<RecordFacts>> {
    conn.prepare_cached(&format!("SELECT accurate, log_score FROM {table} WHERE {column} = ?1"))
        .db()?
        .query_row([key], RecordFacts::from_row)
        .optional()
        .db()
}

/// Ranks the versions of a group's records.
fn rank(conn: &Connection, trust: &TrustSets, records: &[Rec]) -> Result<Vec<RankedVersion>> {
    let mut versions: BTreeMap<VersionId, Vec<&Rec>> = BTreeMap::new();
    for r in records {
        versions.entry(r.version).or_default().push(r);
    }
    let notes: Vec<(PublicKey, KeyNotes)> =
        trust.followed.iter().map(|k| Ok((*k, key_notes(conn, k)?))).collect::<Result<_>>()?;
    let mut out = Vec::new();
    for (version, recs) in versions {
        let mut reasons = Vec::new();
        let (mut flagged, mut preferred) = (false, false);
        // The highest-priority followed key with a note on this version decides; its latest note counts.
        for (by, KeyNotes(list)) in &notes {
            let latest = list.iter().filter(|(_, _, vs)| vs.contains(&version)).max_by_key(|(order, _, _)| *order);
            if let Some(((_, note), bad, _)) = latest {
                if *bad {
                    flagged = true;
                    reasons.push(RankReason::BadRip { by: *by, note: *note });
                } else {
                    preferred = true;
                    reasons.push(RankReason::Preferred { by: *by, note: *note });
                }
                break;
            }
        }
        let trusted: Vec<&&Rec> = recs.iter().filter(|r| trust.is_trusted(&r.author)).collect();
        let (verified, log_score, from_audio) = match facts(conn, "version_facts", "version", &version.0)? {
            Some(f) => (f.verified(), f.log_score, true),
            None => {
                let mut list = Vec::new();
                for r in &trusted {
                    list.extend(facts(conn, "record_facts", "entry", &r.id.0)?);
                }
                (list.iter().any(RecordFacts::verified), list.iter().filter_map(|f| f.log_score).max(), false)
            }
        };
        let mut authors: Vec<PublicKey> = trusted.iter().map(|r| r.author).collect();
        authors.sort();
        authors.dedup();
        if verified {
            reasons.push(RankReason::Verified { from_audio });
        }
        reasons.push(RankReason::TrustedAuthors(authors.len() as u32));
        if let Some(score) = log_score {
            reasons.push(RankReason::LogScore { score, from_audio });
        }
        out.push(RankedVersion {
            version,
            records: recs.iter().map(|r| r.id).collect(),
            flagged,
            preferred,
            verified,
            trusted_authors: authors.len() as u32,
            log_score,
            reasons,
        });
    }
    out.sort_by_key(RankedVersion::key);
    Ok(out)
}

impl Store {
    /// The album group of a visible record, with the reason for each edge and its versions ranked; `None` when the
    /// record is not a visible release.
    pub fn group(&self, record: &EntryId) -> Result<Option<Group>> {
        let g = self.reader_fresh()?;
        let conn = &g;
        let trust = sets(conn)?;
        let Some(seed) = by_id(conn, record)? else { return Ok(None) };
        let anchor = if trust.is_trusted(&seed.author) {
            Some(seed.clone())
        } else {
            attach(conn, &trust, &seed)?.map(|(t, _)| t)
        };
        let (records, members, edges) = match anchor {
            Some(a) => component(conn, &trust, a)?,
            None => (vec![seed.clone()], vec![member(&trust, &seed, false)], vec![]),
        };
        let ranking = rank(conn, &trust, &records)?;
        Ok(Some(Group { members, edges, ranking }))
    }

    /// Sets what a record's log and AccurateRip results give (the rip crate checks them).
    pub fn set_record_facts(&self, record: &EntryId, facts: RecordFacts) -> Result<()> {
        let g = self.lock();
        g.conn
            .execute(
                "INSERT INTO record_facts (entry, accurate, log_score) VALUES (?1, ?2, ?3)
                 ON CONFLICT (entry) DO UPDATE SET accurate = ?2, log_score = ?3",
                params![record.0, facts.accurate_column(), facts.log_score],
            )
            .db()?;
        Ok(())
    }

    /// Sets the AccurateRip result of a record whose result was not known yet ([`RecordFacts::ar_unknown`]); a known
    /// result is left as it is.
    pub fn set_record_ar(&self, record: &EntryId, accurate_rip: bool) -> Result<()> {
        let g = self.lock();
        g.conn
            .execute(
                "UPDATE record_facts SET accurate = ?2 WHERE entry = ?1 AND accurate = 2",
                params![record.0, i64::from(accurate_rip)],
            )
            .db()?;
        Ok(())
    }

    /// Sets what the user's own audio of a version gives (binding and AccurateRip recomputed from the real PCM), or
    /// clears it.
    pub fn set_version_facts(&self, version: &VersionId, facts: Option<RecordFacts>) -> Result<()> {
        let g = self.lock();
        match facts {
            Some(f) => g.conn.execute(
                "INSERT INTO version_facts (version, accurate, log_score) VALUES (?1, ?2, ?3)
                 ON CONFLICT (version) DO UPDATE SET accurate = ?2, log_score = ?3",
                params![version.0, f.accurate_column(), f.log_score],
            ),
            None => g.conn.execute("DELETE FROM version_facts WHERE version = ?1", [version.0]),
        }
        .db()?;
        Ok(())
    }

    /// Whether a valid retract by the entry's author hides it.
    pub fn is_retracted(&self, id: &EntryId) -> Result<bool> {
        let g = self.reader_fresh()?;
        let n: Option<i64> = g
            .query_row(
                "SELECT 1 FROM retracts x JOIN entries xe ON xe.rowid = x.entry JOIN entries t ON t.id = x.target
                 WHERE x.target = ?1 AND xe.author = t.author LIMIT 1",
                [id.0],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        Ok(n.is_some())
    }

    /// The valid, non-retracted releases by the same author (and of the same group, SPEC §13) that supersede a
    /// release (SPEC §5): while there is one, the release is hidden.
    pub fn superseded_by(&self, id: &EntryId) -> Result<Vec<EntryId>> {
        let g = self.reader_fresh()?;
        let mut st = g
            .prepare(&format!(
                "SELECT e.id FROM records s JOIN entries e ON e.rowid = s.entry
                 JOIN entries t ON t.id = s.supersedes JOIN records tr ON tr.entry = t.rowid
                 WHERE s.supersedes = ?1 AND e.author = t.author AND e.grp IS t.grp AND {} ORDER BY e.id",
                not_retracted("e")
            ))
            .db()?;
        let rows = st.query_map([id.0], |r| r.get::<_, Vec<u8>>(0)).db()?;
        rows.map(|r| Ok(EntryId(b32(&r.db()?)?))).collect()
    }

    /// The visible releases (valid, not retracted, not superseded) of an author, by entry ID, each with the distinct
    /// tracks of its version (track 0 left out), by `pcm_id`.
    pub fn records_by(&self, author: &PublicKey) -> Result<Vec<(EntryId, Vec<PcmId>)>> {
        let g = self.reader_fresh()?;
        let mut st = g.prepare("SELECT entry, id FROM visible_records WHERE author = ?1 ORDER BY id").db()?;
        let rows = st
            .query_map([author.0], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()?;
        let mut tracks = g.prepare_cached("SELECT pcm_id FROM record_tracks WHERE entry = ?1 ORDER BY pcm_id").db()?;
        let mut out = Vec::with_capacity(rows.len());
        for (entry, id) in rows {
            let t = tracks
                .query_map([entry], |r| r.get::<_, Vec<u8>>(0))
                .db()?
                .map(|p| Ok(PcmId(b32(&p.db()?)?)))
                .collect::<Result<Vec<_>>>()?;
            out.push((EntryId(b32(&id)?), t));
        }
        Ok(out)
    }

    /// Whether a release is shown: valid, not retracted, not superseded.
    pub fn is_visible(&self, id: &EntryId) -> Result<bool> {
        let g = self.reader_fresh()?;
        let n: Option<i64> =
            g.query_row("SELECT 1 FROM visible_records WHERE id = ?1", [id.0], |r| r.get(0)).optional().db()?;
        Ok(n.is_some())
    }

    /// The active `trust` (`block` when `blocks`) keys of an author: per key, its latest valid, non-retracted entry
    /// is a `trust` (`block`).
    pub fn active_registers(&self, author: &PublicKey, blocks: bool) -> Result<Vec<PublicKey>> {
        let g = self.reader_fresh()?;
        crate::trust::active(&g, author, if blocks { crate::trust::BLOCK } else { crate::trust::TRUST })
    }

    /// The decision of the notes on each version: for every version some followed key has a `preferred` or
    /// `bad_rip` note on, the deciding key, its note, and whether it is `bad_rip`.
    pub fn note_decisions(&self, versions: &[VersionId]) -> Result<HashMap<VersionId, (PublicKey, EntryId, bool)>> {
        let g = self.reader_fresh()?;
        let trust = sets(&g)?;
        let notes: Vec<(PublicKey, KeyNotes)> =
            trust.followed.iter().map(|k| Ok((*k, key_notes(&g, k)?))).collect::<Result<_>>()?;
        let mut out = HashMap::new();
        for v in versions {
            for (by, KeyNotes(list)) in &notes {
                if let Some(((_, note), bad, _)) =
                    list.iter().filter(|(_, _, vs)| vs.contains(v)).max_by_key(|(order, _, _)| *order)
                {
                    out.insert(*v, (*by, *note, *bad));
                    break;
                }
            }
        }
        Ok(out)
    }
}
