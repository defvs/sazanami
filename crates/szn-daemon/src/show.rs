//! The release page (`szn show`, SPEC §7): the album group of a record with the reason for each edge, its versions
//! ranked with the reasons, every record with its author's class, notes (corrections applied or only shown), and
//! "also on": other albums holding the same tracks.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};
use serde_json::{Value, json};
use szn_audio::rebuild::Corrections;
use szn_model::{Entry, EntryBody, EntryId, NoteKind, NoteTarget, PcmId, PublicKey, Release, VersionId, version_id};
use szn_store::{EdgeReason, RankReason, Resolved, Status, TrustSets};

use crate::state::Node;
use crate::views::{self, author_json, class_name, root_text};

/// Album fields of `metadata` notes (SPEC §5); every other name is a track field.
pub const ALBUM_FIELDS: [&str; 6] = ["ALBUM", "ALBUMARTIST", "DATE", "CATALOGNUMBER", "LABEL", "EVENT"];

/// A record and its release, when the entry is a valid release.
pub fn release(node: &Node, id: &EntryId) -> Result<Option<(PublicKey, u64, Release)>> {
    Ok(match valid_entry(node, id)? {
        Some(e) => match e.body {
            EntryBody::Release(r) => Some((e.author, e.ts, *r)),
            _ => None,
        },
        None => None,
    })
}

/// An entry the store holds as valid: not pending, revoked, invalid or refused (the store keeps the bytes of a
/// revoked device's entries in case a later revoke keeps them).
pub fn valid_entry(node: &Node, id: &EntryId) -> Result<Option<Entry>> {
    match node.store.entry_info(id)? {
        Some(i) if i.status == Status::Valid => Ok(node.store.entry(id)?),
        _ => Ok(None),
    }
}

/// Why an entry the store holds is not valid, for messages.
fn not_valid(node: &Node, text: &str, id: &EntryId) -> anyhow::Error {
    let why = node.store.entry_info(id).ok().flatten().and_then(|i| i.reason).unwrap_or_else(|| "not valid".into());
    anyhow::anyhow!("{text} is not a valid entry: {why}")
}

/// The display name of a key: its active profile's name.
pub fn name_of(node: &Node, k: &PublicKey) -> Option<String> {
    node.store.profile(k).ok().flatten().map(|(_, p)| p.name)
}

/// The name to show for a key: its active profile's name, else the name one of the node's groups knows it by when it
/// is a member (SPEC §13), and the node's groups it is a member of.
pub fn display_name(node: &Node, k: &PublicKey) -> (Option<String>, Vec<szn_store::MemberOf>) {
    let groups = node.store.member_of(k).unwrap_or_default();
    let name = name_of(node, k)
        .filter(|n| !n.is_empty())
        .or_else(|| groups.iter().find_map(|g| g.name.clone().filter(|n| !n.is_empty())));
    (name, groups)
}

/// An author with class, priority and name (SPEC §10: as [`display_name`] gives it), and `groups` (`[{id, name}]`)
/// when it is a member of one of the node's groups.
pub fn author(node: &Node, k: &PublicKey, t: &TrustSets) -> Value {
    let (name, groups) = display_name(node, k);
    let mut v = author_json(k, Some(t), name.as_deref());
    if !groups.is_empty() {
        v["groups"] =
            json!(groups.iter().map(|g| json!({ "id": g.group.to_hex(), "name": g.group_name })).collect::<Vec<_>>());
    }
    v
}

/// The corrections of a record from followed keys' `metadata` notes (SPEC §5, §6): per field, the highest key in the
/// priority order, its latest note. Album fields from notes on the record or its version; track fields from notes
/// on the track.
pub fn corrections(node: &Node, id: &EntryId, r: &Release, t: &TrustSets) -> Result<(Corrections, Vec<EntryId>)> {
    corrections_by(node, id, r, t).map(|(c, used, _)| (c, used))
}

/// Who set each correction: album fields by name (no track), track fields by track and name.
pub type CorrectionAuthors = HashMap<(Option<PcmId>, String), PublicKey>;

/// [`corrections`], with who set each one.
pub fn corrections_by(
    node: &Node,
    id: &EntryId,
    r: &Release,
    t: &TrustSets,
) -> Result<(Corrections, Vec<EntryId>, CorrectionAuthors)> {
    let version = version_id(r);
    let tracks: Vec<_> = r.discs.iter().flat_map(|d| &d.tracks).map(|t| t.pcm_id).collect();
    let mut targets = vec![NoteTarget::Entry(*id), NoteTarget::Version(version)];
    targets.extend(tracks.iter().map(|p| NoteTarget::Track(*p)));
    let mut notes = Vec::new();
    for n in node.store.notes_on(&targets)? {
        let Some(prio) = t.priority(&n.author) else { continue };
        if n.kind != "metadata" {
            continue;
        }
        let Some(e) = node.store.entry(&n.id)? else { continue };
        let EntryBody::Note(note) = e.body else { continue };
        notes.push((prio, std::cmp::Reverse((e.ts, n.id)), note, e.author));
    }
    notes.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut c = Corrections::default();
    let mut used = Vec::new();
    let mut by = CorrectionAuthors::new();
    for (_, std::cmp::Reverse((_, nid)), note, author) in &notes {
        let Some(fields) = &note.fields else { continue };
        let mut took = false;
        match note.target {
            NoteTarget::Entry(_) | NoteTarget::Version(_) => {
                for (k, v) in fields.iter().filter(|(k, _)| ALBUM_FIELDS.contains(&k.as_str())) {
                    if !c.album.contains_key(k) {
                        c.album.insert(k.clone(), v.clone());
                        by.insert((None, k.clone()), *author);
                        took = true;
                    }
                }
            }
            NoteTarget::Track(p) => {
                let slot = c.tracks.entry(p).or_default();
                for (k, v) in fields.iter().filter(|(k, _)| !ALBUM_FIELDS.contains(&k.as_str())) {
                    if !slot.contains_key(k) {
                        slot.insert(k.clone(), v.clone());
                        by.insert((Some(p), k.clone()), *author);
                        took = true;
                    }
                }
            }
            NoteTarget::Toc(_) => {}
        }
        if took {
            used.push(*nid);
        }
    }
    c.tracks.retain(|_, m| !m.is_empty());
    Ok((c, used, by))
}

fn reason_text(node: &Node, r: &RankReason) -> Value {
    let who = |k: &PublicKey| {
        display_name(node, k).0.unwrap_or_else(|| szn_model::fingerprint(k, szn_model::KeyRole::Identity))
    };
    match r {
        RankReason::BadRip { by, note } => {
            json!({"kind": "bad_rip", "by": root_text(by), "note": note.to_hex(), "text": format!("marked bad rip by {}", who(by))})
        }
        RankReason::Preferred { by, note } => {
            json!({"kind": "preferred", "by": root_text(by), "note": note.to_hex(), "text": format!("preferred by {}", who(by))})
        }
        RankReason::Verified { from_audio } => json!({"kind": "verified", "from_audio": from_audio,
            "text": if *from_audio { "verified accurate (your audio)" } else { "verified accurate (record)" }}),
        RankReason::TrustedAuthors(n) => json!({"kind": "trusted_authors", "n": n,
            "text": format!("{n} trusted author{}", if *n == 1 { "" } else { "s" })}),
        RankReason::LogScore { score, from_audio } => {
            json!({"kind": "log_score", "score": score, "from_audio": from_audio,
            "text": format!("log score {score}")})
        }
    }
}

fn edge_reason(r: &EdgeReason) -> Value {
    match r {
        EdgeReason::Version(v) => json!({"version": v.to_hex()}),
        EdgeReason::Toc(t) => json!({"toc": t.to_hex()}),
        EdgeReason::MbRelease(s) => json!({"mb_release": s}),
        EdgeReason::Vgmdb(s) => json!({"vgmdb": s}),
        EdgeReason::SameRelease { note, by } => json!({"same_release": {"note": note.to_hex(), "by": root_text(by)}}),
    }
}

/// One record's summary: fields as corrected, status.
pub fn record_json(
    node: &Node,
    id: &EntryId,
    author: &PublicKey,
    ts: u64,
    r: &Release,
    t: &TrustSets,
) -> Result<Value> {
    let (c, _) = corrections(node, id, r, t)?;
    let mut v = views::release_json(r);
    if let Some(files) = v["files"].as_array_mut() {
        for (f, rf) in files.iter_mut().zip(&r.files) {
            f["held"] = json!(crate::browse::held(node, &rf.blob));
        }
    }
    v["thumb"] = json!(crate::browse::thumb(node, r));
    v["entry"] = json!(id.to_hex());
    v["group"] = crate::private_groups::entry_group_ref(node, id);
    v["ts"] = json!(ts);
    v["author"] = self::author(node, author, t);
    v["visible"] = json!(node.store.is_visible(id)?);
    v["retracted"] = json!(node.store.is_retracted(id)?);
    v["superseded_by"] = json!(node.store.superseded_by(id)?.iter().map(|e| e.to_hex()).collect::<Vec<_>>());
    let shown = |field: &str, orig: &str| c.album.get(field).cloned().unwrap_or_else(|| orig.to_owned());
    v["shown"] = json!({
        "title": shown("ALBUM", &r.title),
        "artist": shown("ALBUMARTIST", &r.artist),
        "catalog": c.album.get("CATALOGNUMBER").cloned().or(r.catalog.clone()),
    });
    v["corrections"] = json!({
        "album": c.album,
        "tracks": c.tracks.iter().map(|(p, m)| (p.to_hex(), json!(m))).collect::<BTreeMap<_, _>>(),
    });
    let held: usize =
        r.discs.iter().flat_map(|d| &d.tracks).filter(|t| node.store.in_library(&t.pcm_id).unwrap_or(false)).count();
    v["held_tracks"] = json!(held);
    v["track_count"] = json!(r.discs.iter().map(|d| d.tracks.len()).sum::<usize>());
    Ok(v)
}

/// The record a typed ID leads to, for `show` and `get`: a release entry, the top visible record of a version, or
/// the first record holding a track.
pub fn record_for(node: &Node, text: &str) -> Result<EntryId> {
    match crate::resolve::resolve(node, text)? {
        Resolved::Entry(id, t) if t == "release" => Ok(id),
        Resolved::Entry(_, t) => bail!("{text} is a {t} entry, not a release"),
        Resolved::Version(v) => {
            best_record(node, &v)?.ok_or_else(|| anyhow::anyhow!("no valid record of version {text}"))
        }
        Resolved::Track(p) => {
            let recs = node.store.records_with_track(&p)?;
            let vis: Vec<_> = recs.iter().filter(|r| node.store.is_visible(r).unwrap_or(false)).copied().collect();
            vis.first().or(recs.first()).copied().ok_or_else(|| anyhow::anyhow!("no record holds track {text}"))
        }
        Resolved::Blob(_) => bail!("{text} is a file (blob), not a release"),
    }
}

/// The record `get <version>` rebuilds from: the version's visible records ranked by their author (own, then
/// followed in priority order, then trusted, then the rest), newest first among equals (SPEC §10: the top-ranked
/// record).
pub fn best_record(node: &Node, v: &VersionId) -> Result<Option<EntryId>> {
    let t = node.store.trust_sets()?;
    let mut recs = Vec::new();
    for id in node.store.records_of_version(v)? {
        let Some(e) = node.store.entry(&id)? else { continue };
        let visible = node.store.is_visible(&id)?;
        let rank = match t.class(&e.author) {
            szn_store::AuthorClass::Own => 0,
            szn_store::AuthorClass::Followed => 1 + t.priority(&e.author).unwrap_or(0),
            szn_store::AuthorClass::Trusted => 100_000,
            szn_store::AuthorClass::Unknown => 200_000,
            szn_store::AuthorClass::Blocked => 300_000,
        };
        recs.push((!visible, rank, std::cmp::Reverse(e.ts), id));
    }
    recs.sort();
    Ok(recs.first().map(|r| r.3))
}

/// The release page of a typed ID.
pub fn show(node: &Node, text: &str) -> Result<Value> {
    if let Resolved::Entry(id, t) = crate::resolve::resolve(node, text)?
        && t != "release"
    {
        let e = valid_entry(node, &id)?.ok_or_else(|| not_valid(node, text, &id))?;
        let trust = node.store.trust_sets()?;
        let mut v = views::entry_json(&id, &e, Some(&trust));
        v["author"] = author(node, &e.author, &trust);
        v["group"] = crate::private_groups::entry_group_ref(node, &id);
        return Ok(json!({ "entry": v }));
    }
    let record = record_for(node, text)?;
    if release(node, &record)?.is_none() {
        return Err(not_valid(node, text, &record));
    }
    page(node, &record)
}

/// The release page of a record.
pub fn page(node: &Node, record: &EntryId) -> Result<Value> {
    let t = node.store.trust_sets()?;
    let group = node.store.group(record)?;
    let mut members: Vec<EntryId> = match &group {
        Some(g) => g.members.iter().map(|m| m.entry).collect(),
        None => vec![*record],
    };
    if !members.contains(record) {
        members.insert(0, *record);
    }
    let mut records = serde_json::Map::new();
    let mut releases: HashMap<EntryId, Release> = HashMap::new();
    for id in &members {
        if let Some((a, ts, r)) = release(node, id)? {
            records.insert(id.to_hex(), record_json(node, id, &a, ts, &r, &t)?);
            releases.insert(*id, r);
        }
    }
    let versions: Vec<Value> = match &group {
        Some(g) => g
            .ranking
            .iter()
            .enumerate()
            .map(|(i, v)| {
                json!({
                    "rank": i + 1, "version": v.version.to_hex(),
                    "records": v.records.iter().map(|e| e.to_hex()).collect::<Vec<_>>(),
                    "flagged": v.flagged, "preferred": v.preferred, "verified": v.verified,
                    "trusted_authors": v.trusted_authors, "log_score": v.log_score,
                    "reasons": v.reasons.iter().map(|r| reason_text(node, r)).collect::<Vec<_>>(),
                })
            })
            .collect(),
        None => Vec::new(),
    };
    let group_json = group.as_ref().map(|g| {
        json!({
            "members": g.members.iter().map(|m| json!({
                "entry": m.entry.to_hex(), "author": root_text(&m.author), "class": class_name(m.class),
                "version": m.version.to_hex(), "attached": m.attached,
            })).collect::<Vec<_>>(),
            "edges": g.edges.iter().map(|e| json!({"a": e.a.to_hex(), "b": e.b.to_hex(), "reason": edge_reason(&e.reason)})).collect::<Vec<_>>(),
        })
    });
    let notes: Vec<Value> = notes_json(node, &releases, &t)?.into_iter().map(|n| n.0).collect();
    // "Also on": other records holding a track of the shown record.
    let mut also = Vec::new();
    if let Some(r) = releases.get(record) {
        let member_set: HashSet<&EntryId> = members.iter().collect();
        for d in &r.discs {
            for tr in d.tracks.iter().filter(|t| t.n >= 1) {
                let mut on = Vec::new();
                for other in node.store.records_with_track(&tr.pcm_id)? {
                    if member_set.contains(&other) || !node.store.is_visible(&other)? {
                        continue;
                    }
                    if let Some((a, _, o)) = release(node, &other)? {
                        on.push(json!({"entry": other.to_hex(), "title": o.title, "artist": o.artist,
                            "version": version_id(&o).to_hex(), "author": author(node, &a, &t)}));
                    }
                }
                if !on.is_empty() {
                    also.push(
                        json!({"disc": d.n, "n": tr.n, "pcm_id": tr.pcm_id.to_hex(), "title": tr.title, "records": on}),
                    );
                }
            }
        }
    }
    Ok(json!({
        "record": record.to_hex(),
        "group": group_json,
        "versions": versions,
        "records": records,
        "notes": notes,
        "also_on": also,
    }))
}

/// The notes on some records, their versions, tracks and TOCs, each with whether it is applied, and its author.
pub fn notes_json(node: &Node, releases: &HashMap<EntryId, Release>, t: &TrustSets) -> Result<Vec<(Value, PublicKey)>> {
    let mut targets = Vec::new();
    for (id, r) in releases {
        targets.push(NoteTarget::Entry(*id));
        targets.push(NoteTarget::Version(version_id(r)));
        for d in &r.discs {
            targets.extend(d.tracks.iter().map(|t| NoteTarget::Track(t.pcm_id)));
            if let Some(cd) = &d.cd
                && let Some(toc) = szn_model::toc_id(&cd.toc, cd.leadout)
            {
                targets.push(NoteTarget::Toc(toc));
            }
        }
    }
    let mut applied = HashSet::new();
    for (id, r) in releases {
        applied.extend(corrections(node, id, r, t)?.1);
    }
    let decisions = node.store.note_decisions(&releases.values().map(version_id).collect::<Vec<_>>())?;
    let deciding: HashSet<EntryId> = decisions.values().map(|(_, n, _)| *n).collect();
    let mut notes = Vec::new();
    for n in node.store.notes_on(&targets)? {
        let Some(e) = node.store.entry(&n.id)? else { continue };
        let EntryBody::Note(note) = &e.body else { continue };
        let mut v = views::body_json(&e.body);
        v["id"] = json!(n.id.to_hex());
        v["group"] = crate::private_groups::entry_group_ref(node, &n.id);
        v["ts"] = json!(e.ts);
        v["author"] = author(node, &e.author, t);
        v["applied"] = json!(match note.kind {
            NoteKind::Metadata => applied.contains(&n.id),
            NoteKind::Preferred | NoteKind::BadRip => deciding.contains(&n.id),
            NoteKind::SameRelease => t.is_trusted(&e.author),
            NoteKind::Comment => false,
        });
        notes.push((v, e.author));
    }
    Ok(notes)
}
