//! The release page (`GET /api/release/{id}`) and the artist page (`GET /api/artist`) of the library routes (SPEC
//! §10, Library browsing).

use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{EntryId, FileRole, PcmId, PublicKey, Release, Track, version_id};
use szn_store::Resolved;

use super::query::{self, release_row, secs, signer_row, track_row};
use super::{Catalog, Class};
use crate::show;
use crate::state::Node;

/// `GET /api/release/{id}`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseQuery {
    /// Another record of the version.
    pub record: Option<String>,
    /// The identity asking.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// `GET /api/artist`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtistQuery {
    pub name: String,
    /// Tracks skipped.
    #[serde(default)]
    pub offset: usize,
    /// At most this many tracks (default 100, 1 to 500).
    pub limit: Option<usize>,
    /// The identity asking.
    #[serde(rename = "as")]
    pub as_: Option<String>,
}

/// The release an ID names: a release's `id`, or a version, release entry or track ID as `szn show` takes them; and
/// the record the ID named, if it named one.
fn find(node: &Node, c: &Catalog, id: &str) -> Result<(usize, Option<EntryId>)> {
    let id = id.trim();
    if let Some(&i) = c.by_id.get(id).or_else(|| c.by_id.get(&id.to_ascii_lowercase())) {
        return Ok((i, None));
    }
    if id.starts_with("local-") {
        bail!("no folder of the library is {id}");
    }
    let missing = || anyhow!("{id} is not a release the library shows");
    match crate::resolve::resolve(node, id)? {
        Resolved::Entry(e, t) if t == "release" => {
            let (_, _, r) = show::release(node, &e)?.ok_or_else(|| anyhow!("{id} is not a valid release"))?;
            let i = *c.by_version.get(&version_id(&r)).ok_or_else(missing)?;
            Ok((i, Some(e)))
        }
        Resolved::Entry(_, t) => bail!("{id} is a {t} entry, not a release"),
        Resolved::Version(v) => Ok((*c.by_version.get(&v).ok_or_else(missing)?, None)),
        Resolved::Track(p) => Ok((*c.pcm_rels.get(&p).and_then(|r| r.first()).ok_or_else(missing)?, None)),
        Resolved::Blob(_) => bail!("{id} is a file (blob), not a release"),
    }
}

/// Album fields of `metadata` notes and what the record says for each.
fn album_value(r: &Release, field: &str) -> Option<String> {
    match field {
        "ALBUM" => Some(r.title.clone()),
        "ALBUMARTIST" => Some(r.artist.clone()),
        "DATE" => r.date.clone(),
        "CATALOGNUMBER" => r.catalog.clone(),
        "LABEL" => r.label.clone(),
        "EVENT" => r.event.clone(),
        _ => None,
    }
}

/// What a track says for a track field of `metadata` notes.
fn track_value(t: &Track, field: &str) -> Option<String> {
    match field {
        "TITLE" => t.title.clone(),
        "ARTIST" => t.artist.clone(),
        _ => None,
    }
}

/// `GET /api/release/{id}`.
pub fn release(node: &Node, c: &Catalog, id: &str, q: &ReleaseQuery, downloads: Option<Value>) -> Result<Value> {
    if let Some(a) = q.as_.as_deref() {
        node.resolve_as(Some(a))?;
    }
    let (i, named) = find(node, c, id)?;
    let rel = &c.rels[i];
    let Some(version) = rel.version else { return local_page(node, c, i) };
    let record = match q.record.as_deref() {
        Some(text) => {
            let e = crate::resolve::entry(node, text)?;
            match show::release(node, &e)? {
                Some((_, _, r)) if version_id(&r) == version => e,
                Some(_) => bail!("{text} is a record of another version"),
                None => bail!("{text} is not a valid release"),
            }
        }
        None => named.or(rel.record).ok_or_else(|| anyhow!("{id} has no record"))?,
    };
    let (author, ts, r) = show::release(node, &record)?.ok_or_else(|| anyhow!("{id}: its record is not valid"))?;
    let t = &c.trust;

    // The row, with what the record shown says.
    let mut v = release_row(node, c, i);
    let year = super::year_of(r.date.as_deref());
    v["record"] = json!(record.to_hex());
    v["title"] = json!(r.title);
    v["artist"] = json!(r.artist);
    v["kind"] = json!(r.kind.name());
    v["date"] = json!(r.date);
    v["year"] = json!(year);
    v["label"] = json!(r.label);
    v["catalog"] = json!(r.catalog);
    v["signer"] = signer_row(node, c, &author);
    if let Some(f) = r.files.iter().find(|f| f.role == FileRole::Thumb) {
        v["thumb"] = json!(node.store.stored_blob_size(&f.blob)?.map(|_| f.blob.to_hex()));
    }
    v["credits"] = json!(c.splitter.lock().unwrap().split(&r.artist));
    v["event"] = json!(r.event);
    v["store"] = match &r.digital {
        Some(d) => json!({ "store": d.store, "url": d.url, "as_downloaded": d.as_downloaded }),
        None => Value::Null,
    };
    // A log and an AccurateRip match exist only for a CD rip.
    v["log"] = match node.store.facts_of(&record, &version)? {
        Some(f) if matches!(r.kind, szn_model::ReleaseKind::Cd) => {
            json!({ "score": f.log_score, "accuraterip": f.accurate_rip })
        }
        _ => Value::Null,
    };
    v["signed_ms"] = json!(ts);
    v["group"] = crate::private_groups::entry_group_ref(node, &record);
    v["folder"] = folder_json(c, rel);
    v["reach"] = reach_json(c, rel);

    // Discs, with sizes from the catalog's tracks of the version.
    let sizes: HashMap<(u32, u32, PcmId), u64> =
        c.tracks[rel.tracks.clone()].iter().map(|x| ((x.disc, x.n, x.pcm), x.size)).collect();
    let thumb = v["thumb"].clone();
    let groups = query::groups_json(c, &rel.groups);
    let short = json!({ "id": rel.id, "title": r.title, "artist": r.artist, "year": year });
    let mut splitter = c.splitter.lock().unwrap();
    v["discs"] = json!(
        r.discs
            .iter()
            .map(|d| {
                let tracks: Vec<Value> = d
                    .tracks
                    .iter()
                    .map(|tr| {
                        json!({
                            "pcm_id": tr.pcm_id.to_hex(),
                            "disc": d.n,
                            "n": tr.n,
                            "title": tr.title,
                            "artist": tr.artist.as_deref().unwrap_or(&r.artist),
                            "credits": splitter.split(tr.artist.as_deref().unwrap_or(&r.artist)),
                            "seconds": secs(super::seconds(tr.frames, tr.rate)),
                            "size": sizes.get(&(d.n, tr.n, tr.pcm_id)).copied().unwrap_or(0),
                            "held": c.here.contains(&tr.pcm_id),
                            "class": rel.class.name(),
                            "thumb": thumb,
                            "groups": groups,
                            "release": short,
                        })
                    })
                    .collect();
                json!({ "n": d.n, "title": Value::Null, "tracks": tracks })
            })
            .collect::<Vec<_>>()
    );
    drop(splitter);

    // Files: the audio files the tracks came from, then the others.
    let mut files: Vec<(String, Value)> = Vec::new();
    let mut audio: HashMap<&str, (u64, Option<String>, bool)> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for tr in r.discs.iter().flat_map(|d| &d.tracks) {
        let Some(p) = tr.path.as_deref() else { continue };
        let here = c.here.contains(&tr.pcm_id);
        let e = audio.entry(p).or_insert_with(|| {
            order.push(p);
            (tr.orig.map_or(0, |o| o.size), tr.orig.map(|o| szn_model::BlobHash(o.blake3).to_hex()), true)
        });
        e.2 &= here;
    }
    for p in order {
        let (size, blob, held) = &audio[p];
        files.push((p.to_owned(), json!({ "path": p, "role": "audio", "size": size, "blob": blob, "held": held })));
    }
    for f in r.files.iter().filter(|f| !f.role.pathless()) {
        let p = f.path.clone().unwrap_or_default();
        let held = crate::browse::held(node, &f.blob);
        files.push((
            p.clone(),
            json!({ "path": p, "role": f.role.name(), "size": f.size, "blob": f.blob.to_hex(), "held": held }),
        ));
    }
    files.sort_by(|a, b| szn_rip::classify::natural_cmp(&a.0, &b.0));
    v["files"] = json!(files.into_iter().map(|f| f.1).collect::<Vec<_>>());

    // The album group: its versions, and the notes on its records.
    let group = node.store.group(&record)?;
    let mut versions = Vec::new();
    let mut members: HashMap<EntryId, Release> = HashMap::new();
    members.insert(record, r.clone());
    match &group {
        Some(g) => {
            for rv in &g.ranking {
                let Some(&o) = c.by_version.get(&rv.version) else { continue };
                versions.push(version_json(
                    node,
                    c,
                    o,
                    rv.version == version,
                    (rv.version == version).then_some(record),
                )?);
            }
            for m in &g.members {
                if let std::collections::hash_map::Entry::Vacant(e) = members.entry(m.entry)
                    && let Some((_, _, mr)) = show::release(node, &m.entry)?
                {
                    e.insert(mr);
                }
            }
        }
        None => versions.push(version_json(node, c, i, true, Some(record))?),
    }
    v["versions"] = json!(versions);
    let mut can: HashMap<PublicKey, bool> = HashMap::new();
    let mut notes = Vec::new();
    for (mut n, a) in show::notes_json(node, &members, t)? {
        let ok = *can.entry(a).or_insert_with(|| node.can_sign(&a).is_ok());
        n["retractable"] = json!(ok);
        notes.push(n);
    }
    v["notes"] = json!(notes);

    // Corrections from followed keys' metadata notes.
    let (fixes, _, by) = show::corrections_by(node, &record, &r, t)?;
    let mut corrections = Vec::new();
    for (field, suggested) in &fixes.album {
        let current = album_value(&r, field);
        if current.as_deref() == Some(suggested.as_str()) {
            continue;
        }
        let who = by.get(&(None, field.clone())).map(|k| signer_row(node, c, k));
        corrections.push(
            json!({ "field": field, "track": Value::Null, "current": current, "suggested": suggested, "by": who }),
        );
    }
    for d in &r.discs {
        for tr in &d.tracks {
            let Some(m) = fixes.tracks.get(&tr.pcm_id) else { continue };
            for (field, suggested) in m {
                let current = track_value(tr, field);
                if current.as_deref() == Some(suggested.as_str()) {
                    continue;
                }
                let who = by.get(&(Some(tr.pcm_id), field.clone())).map(|k| signer_row(node, c, k));
                corrections.push(json!({
                    "field": field,
                    "track": { "pcm_id": tr.pcm_id.to_hex(), "disc": d.n, "n": tr.n },
                    "current": current,
                    "suggested": suggested,
                    "by": who,
                }));
            }
        }
    }
    v["corrections"] = json!(corrections);

    v["also_on"] = json!(also_on(node, c, i));
    v["more_by"] = json!(more_by(node, c, i));
    let (vh, rh) = (version.to_hex(), record.to_hex());
    v["job"] = downloads
        .and_then(|d| {
            d["downloads"]
                .as_array()?
                .iter()
                .find(|j| {
                    (j["version"].as_str() == Some(vh.as_str()) || j["record"].as_str() == Some(rh.as_str()))
                        && matches!(j["state"].as_str(), Some("running" | "rebuilding"))
                })
                .cloned()
        })
        .unwrap_or(Value::Null);
    v["can_edit"] = json!(node.can_sign(&author).is_ok());
    v["can_sign"] = json!(false);
    Ok(v)
}

/// `reach` of a release page: whether a library folder holding a track of it here is shared publicly, and the groups
/// such folders are shared with.
fn reach_json(c: &Catalog, rel: &super::Rel) -> Value {
    let mut groups: Vec<_> = rel.reach.1.iter().filter_map(|r| c.root_groups.get(r)).flatten().copied().collect();
    groups.sort_unstable();
    groups.dedup();
    json!({ "public": rel.reach.0, "groups": super::query::groups_json(c, &groups) })
}

/// `folder` of a release page: the library folder holding it here, whether it is shared publicly, and the groups it
/// is shared with.
fn folder_json(c: &Catalog, rel: &super::Rel) -> Value {
    rel.folder.as_ref().map_or(Value::Null, |f| {
        let groups = c.root_groups.get(&f.2).map(Vec::as_slice).unwrap_or_default();
        json!({ "path": f.0.display().to_string(), "shared": f.1, "groups": super::query::groups_json(c, groups) })
    })
}

/// A version of the album group.
fn version_json(node: &Node, c: &Catalog, i: usize, current: bool, record: Option<EntryId>) -> Result<Value> {
    let r = &c.rels[i];
    let record = record.or(r.record);
    // When its record was signed, and, for a CD rip, its log's score and AccurateRip match (as on the page).
    let (mut signed_ms, mut log) = (Value::Null, Value::Null);
    if let (Some(e), Some(version)) = (record, r.version)
        && let Some((_, ts, rel)) = show::release(node, &e)?
    {
        signed_ms = json!(ts);
        if matches!(rel.kind, szn_model::ReleaseKind::Cd)
            && let Some(f) = node.store.facts_of(&e, &version)?
        {
            log = json!({ "score": f.log_score, "accuraterip": f.accurate_rip });
        }
    }
    Ok(json!({
        "record": record.map(|e| e.to_hex()),
        "group": record.map_or(Value::Null, |e| crate::private_groups::entry_group_ref(node, &e)),
        "version": r.version.map(|v| v.to_hex()),
        "title": r.title,
        "artist": r.artist,
        "kind": r.kind,
        "date": r.date,
        "signer": r.signer.map(|k| signer_row(node, c, &k)),
        "class": r.class.name(),
        "current": current,
        "signed_ms": signed_ms,
        "log": log,
    }))
}

/// Other releases holding one of its numbered tracks, in the catalog's order.
fn also_on(node: &Node, c: &Catalog, i: usize) -> Vec<Value> {
    let mut seen: HashSet<usize> = HashSet::from([i]);
    let mut out = Vec::new();
    for t in c.tracks[c.rels[i].tracks.clone()].iter().filter(|t| t.n >= 1) {
        for &o in c.pcm_rels.get(&t.pcm).into_iter().flatten() {
            if seen.insert(o) {
                out.push(o);
            }
        }
    }
    out.sort_by(|&a, &b| query::rel_cmp(c, a, b, query::Sort::Artist, false));
    out.into_iter().map(|o| release_row(node, c, o)).collect()
}

/// The most releases `more_by` lists.
const MORE_BY: usize = 60;

/// Other releases of its first credited artist, newest first.
fn more_by(node: &Node, c: &Catalog, i: usize) -> Vec<Value> {
    let Some(&a) = c.rels[i].credits.first() else { return Vec::new() };
    let mut list: Vec<usize> = c.artists[a].releases.iter().copied().filter(|&o| o != i).collect();
    list.sort_by(|&x, &y| query::rel_cmp(c, x, y, query::Sort::Date, true));
    list.into_iter().take(MORE_BY).map(|o| release_row(node, c, o)).collect()
}

/// The page of a folder no one signed.
fn local_page(node: &Node, c: &Catalog, i: usize) -> Result<Value> {
    let rel = &c.rels[i];
    let lf = rel.local.map(|l| &c.locals[l]).ok_or_else(|| anyhow!("{} has no folder", rel.id))?;
    let mut v = release_row(node, c, i);
    v["credits"] = json!(c.splitter.lock().unwrap().split(&rel.artist));
    v["event"] = Value::Null;
    v["store"] = match &lf.store {
        Some(s) => json!({ "store": s, "url": Value::Null, "as_downloaded": Value::Null }),
        None => Value::Null,
    };
    v["log"] = Value::Null;
    v["signed_ms"] = Value::Null;
    v["folder"] = folder_json(c, rel);
    v["reach"] = reach_json(c, rel);
    v["group"] = Value::Null;
    let mut discs: Vec<(u32, Vec<Value>)> = Vec::new();
    for ti in rel.tracks.clone() {
        let d = c.tracks[ti].disc;
        match discs.last_mut() {
            Some(x) if x.0 == d => x.1.push(track_row(node, c, ti)),
            _ => discs.push((d, vec![track_row(node, c, ti)])),
        }
    }
    v["discs"] =
        json!(discs.into_iter().map(|(n, t)| json!({ "n": n, "title": Value::Null, "tracks": t })).collect::<Vec<_>>());
    v["files"] = json!(
        lf.files
            .iter()
            .map(|(p, size, blake3, audio)| {
                let role = if *audio {
                    "audio"
                } else {
                    match szn_rip::classify::classify(p) {
                        szn_rip::classify::Kind::File(r) => r.name(),
                        szn_rip::classify::Kind::Audio => "audio",
                    }
                };
                json!({
                    "path": p,
                    "role": role,
                    "size": size,
                    "blob": blake3.map(|b| szn_model::BlobHash(b).to_hex()),
                    "held": true,
                })
            })
            .collect::<Vec<_>>()
    );
    v["versions"] = json!([]);
    v["also_on"] = json!(also_on(node, c, i));
    v["more_by"] = json!(more_by(node, c, i));
    v["notes"] = json!([]);
    v["corrections"] = json!([]);
    v["job"] = Value::Null;
    v["can_edit"] = json!(false);
    v["can_sign"] = json!(rel.class == Class::Local);
    Ok(v)
}

/// `GET /api/artist`.
pub fn artist(node: &Node, c: &Catalog, q: &ArtistQuery) -> Result<Value> {
    if let Some(a) = q.as_.as_deref() {
        node.resolve_as(Some(a))?;
    }
    let a =
        *c.artist_ids.get(&super::norm(&q.name)).ok_or_else(|| anyhow!("no artist named {} in the library", q.name))?;
    let mut v = query::artist_row(node, c, a);
    let art = &c.artists[a];
    let rows = |list: &[usize]| {
        let mut list = list.to_vec();
        list.sort_by(|&x, &y| query::rel_cmp(c, x, y, query::Sort::Date, true));
        list.into_iter().map(|i| release_row(node, c, i)).collect::<Vec<_>>()
    };
    v["releases"] = json!(rows(&art.releases));
    v["appears"] = json!(rows(&art.appears));
    // Tracks by their release's date, newest first, then in release order.
    let mut tracks = art.tracks.clone();
    tracks.sort_by(|&x, &y| {
        let (tx, ty) = (&c.tracks[x], &c.tracks[y]);
        query::rel_cmp(c, tx.rel, ty.rel, query::Sort::Date, true).then((tx.disc, tx.n, x).cmp(&(ty.disc, ty.n, y)))
    });
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let total = tracks.len();
    let items: Vec<Value> = tracks.into_iter().skip(q.offset).take(limit).map(|t| track_row(node, c, t)).collect();
    let next = (q.offset + limit < total).then_some(q.offset + limit);
    v["tracks"] = json!({ "items": items, "total": total, "next": next });
    Ok(v)
}
