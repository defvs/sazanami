//! Identity and curation (SPEC §5, §6): follows and their priority order, profile, follow link, trust and block,
//! notes, retracts, devices, mirror mode; search.

use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{
    Block, EntryBody, EntryId, GroupId, KeyRole, KeyTarget, Note, NoteKind, NoteTarget, Profile, PublicKey, Retract,
    Trust, fingerprint, follow_link,
};

use szn_model::validity::Register;
use szn_store::trust::MAX_LIMIT;
use szn_store::{QuotaLevel, QuotaMeasure, QuotaUse};

use crate::resolve;
use crate::show::{author, name_of};
use crate::state::Node;
use crate::views::{self, class_name, device_text, root_text};

/// The keys followed, in priority order, with their quota use (SPEC §6), and the active trusts and blocks of the
/// identity acted as (`own`). A followed key in `relay_only` gets `reach: "relay_only"`: its feed holders answer only
/// through a relay (SPEC §8).
pub fn following(node: &Node, as_: Option<&str>, relay_only: &HashSet<PublicKey>) -> Result<Value> {
    let me = node.resolve_as(as_)?;
    let t = node.store.trust_sets()?;
    let quotas = node.store.replicated()?;
    let mut out = Vec::new();
    for k in node.store.follows()? {
        let q = quotas.iter().find(|q| q.author == k);
        let mut v = listed(node, &k, &t)?;
        if let Some(q) = q {
            v["entries"] = json!(q.entries);
            v["blob_bytes"] = json!(q.blob_bytes);
            v["quota"] = quota_json(q);
        }
        v["trusts"] = json!(node.store.active_registers(&k, false)?.iter().map(root_text).collect::<Vec<_>>());
        v["blocks"] = json!(node.store.active_registers(&k, true)?.iter().map(root_text).collect::<Vec<_>>());
        if relay_only.contains(&k) {
            v["reach"] = json!("relay_only");
        }
        out.push(v);
    }
    let trusted: Vec<Value> = quotas
        .iter()
        .filter(|q| q.class == szn_store::AuthorClass::Trusted)
        .map(|q| {
            let mut v = listed(node, &q.author, &t)?;
            v["by"] = json!(t.trusted_by.get(&q.author).map(|b| b.iter().map(root_text).collect::<Vec<_>>()));
            v["entries"] = json!(q.entries);
            v["blob_bytes"] = json!(q.blob_bytes);
            v["quota"] = quota_json(q);
            Ok(v)
        })
        .collect::<Result<_>>()?;
    let blocked: Vec<Value> = t
        .blocked
        .iter()
        .map(|k| {
            let mut v = listed(node, k, &t)?;
            v["by"] = json!(t.blocked_by.get(k).map(|b| b.iter().map(root_text).collect::<Vec<_>>()));
            Ok(v)
        })
        .collect::<Result<_>>()?;
    let own = json!({
        "key": root_text(&me),
        "trusts": node.store.active_registers(&me, false)?.iter().map(|k| author(node, k, &t)).collect::<Vec<_>>(),
        "blocks": node.store.active_registers(&me, true)?.iter().map(|k| author(node, k, &t)).collect::<Vec<_>>(),
    });
    Ok(json!({ "following": out, "trusted": trusted, "blocked": blocked, "own": own }))
}

/// An author of the follows lists, with its picture and how many visible records it has (the app's tables show both).
fn listed(node: &Node, k: &PublicKey, t: &szn_store::TrustSets) -> Result<Value> {
    let mut v = author(node, k, t);
    v["avatar"] = json!(node.store.profile(k)?.and_then(|(_, p)| p.avatar).map(|a| a.to_hex()));
    v["records"] = json!(node.store.records_by(k)?.len());
    Ok(v)
}

/// What the node knows of an identity (`GET /api/key/{key}`): its class, profile and follow link; whether the user
/// follows it and whether the identity acted as trusts or blocks it; its own active trusts and blocks; the followed
/// keys that trust or block it (these four lists as user rows); how many visible records it has.
pub fn key_info(node: &Node, key: &str, as_: Option<&str>) -> Result<Value> {
    let k = resolve::identity_key(key)?;
    let me = node.resolve_as(as_)?;
    let t = node.store.trust_sets()?;
    let mut v = author(node, &k, &t);
    if let Some((id, p)) = node.store.profile(&k)? {
        v["profile"] = json!(id.to_hex());
        v["about"] = json!(p.about);
        v["avatar"] = json!(p.avatar.map(|a| a.to_hex()));
    }
    // User rows (SPEC §10, Library browsing).
    let list = |keys: &[PublicKey]| -> Result<Vec<Value>> {
        keys.iter().map(|x| crate::catalog::query::key_row(node, x, &t)).collect()
    };
    v["link"] = json!(follow_link(&k));
    v["local"] = json!(node.locals().iter().any(|l| l.identity == k));
    v["followed"] = json!(node.store.follows()?.contains(&k));
    v["you_trust"] = json!(node.store.active_registers(&me, false)?.contains(&k));
    v["you_block"] = json!(node.store.active_registers(&me, true)?.contains(&k));
    v["trusts"] = json!(list(&node.store.active_registers(&k, false)?)?);
    v["blocks"] = json!(list(&node.store.active_registers(&k, true)?)?);
    v["trusted_by"] = json!(list(t.trusted_by.get(&k).map(Vec::as_slice).unwrap_or_default())?);
    v["blocked_by"] = json!(list(t.blocked_by.get(&k).map(Vec::as_slice).unwrap_or_default())?);
    v["records"] = json!(node.store.records_by(&k)?.len());
    v["quota"] = node.store.quota_use(&k)?.as_ref().map(quota_json).unwrap_or(Value::Null);
    Ok(v)
}

/// What an author uses of its quota (SPEC §6, §10 `quota`): `null` without a quota (the node's identities).
pub fn quota_json(q: &QuotaUse) -> Value {
    let (Some(quota), Some(default), Some((measure, used, of))) = (q.quota, q.default, q.measure()) else {
        return Value::Null;
    };
    json!({
        "level": match q.level() {
            QuotaLevel::Ok => "ok",
            QuotaLevel::Near => "near",
            QuotaLevel::Over => "over",
        },
        "measure": match measure {
            QuotaMeasure::Entries => "entries",
            QuotaMeasure::BlobBytes => "blob_bytes",
            QuotaMeasure::PerDay => "per_day",
        },
        "used": used,
        "of": of,
        "entries": q.entries,
        "blob_bytes": q.blob_bytes,
        "busiest_day": q.busiest_day,
        "limit": quota.blob_bytes,
        "limit_entries": quota.entries,
        "limit_per_day": quota.per_day,
        "default_limit": default.blob_bytes,
        "custom": q.limit.is_some(),
        "shared": q.shared(),
        "pool": q.pool.as_ref().map(|p| json!({
            "by": root_text(&p.by),
            "keys": p.keys,
            "entries": p.entries,
            "blob_bytes": p.blob_bytes,
            "limit": p.quota.blob_bytes,
            "limit_entries": p.quota.entries,
        })),
    })
}

/// The authors among `uses` near or at their quotas, each as an author with its `quota`.
pub fn quota_warnings(node: &Node, uses: &[QuotaUse]) -> Result<Vec<Value>> {
    let t = node.store.trust_sets()?;
    Ok(uses
        .iter()
        .filter(|q| q.level() != QuotaLevel::Ok)
        .map(|q| {
            let mut v = author(node, &q.author, &t);
            v["quota"] = quota_json(q);
            v
        })
        .collect())
}

/// A size in bytes: digits with an optional fraction, then an optional unit, `B`, `K`, `M`, `G` or `T` (powers of
/// 1000, with or without a `B`) or `KiB`, `MiB`, `GiB`, `TiB` (powers of 1024), in any case.
pub fn parse_size(text: &str) -> Result<u64> {
    let t = text.trim();
    let split = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let unit = unit.trim().to_ascii_lowercase();
    let scale: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => bail!("{t} is not a size (for example 500M, 2G or 1.5GB)"),
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    if (whole.is_empty() && frac.is_empty()) || frac.contains('.') || frac.len() > 12 {
        bail!("{t} is not a size (for example 500M, 2G or 1.5GB)");
    }
    let whole: u128 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| anyhow!("{t} is too large"))? };
    let frac_num: u128 = if frac.is_empty() { 0 } else { frac.parse()? };
    let bytes = whole.checked_mul(u128::from(scale)).ok_or_else(|| anyhow!("{t} is too large"))?
        + frac_num * u128::from(scale) / 10u128.pow(frac.len() as u32);
    u64::try_from(bytes).ok().filter(|n| *n <= MAX_LIMIT).ok_or_else(|| anyhow!("{t} is too large"))
}

/// The limit a `limit` value asks for, given the limit in force (`None`: the default).
fn limit_bytes(limit: &Value, current: u64) -> Result<Option<u64>> {
    let bytes = match limit {
        Value::Number(n) => n.as_u64().filter(|n| *n <= MAX_LIMIT).ok_or_else(|| anyhow!("{n} is not a size"))?,
        Value::String(s) if s.trim().eq_ignore_ascii_case("double") => current.saturating_mul(2).min(MAX_LIMIT),
        Value::String(s) if s.trim().eq_ignore_ascii_case("default") => return Ok(None),
        Value::String(s) => parse_size(s)?,
        _ => bail!("the limit is a number of bytes, a size, \"double\" or \"default\""),
    };
    if bytes == 0 {
        bail!("the limit is at least 1 byte");
    }
    Ok(Some(bytes))
}

/// Sets the user's limit for a followed or trusted author (SPEC §6): a number of bytes, a size text
/// ([`parse_size`]), `double` (twice the limit in force) or `default`. Answers the author with its `quota`.
pub fn set_limit(node: &Node, key: &str, limit: &Value) -> Result<Value> {
    let k = resolve::identity_key(key)?;
    let Some(q) = node.store.quota_use(&k)? else {
        bail!("{} is neither followed nor trusted", root_text(&k));
    };
    let Some(quota) = q.quota else { bail!("your identities have no limit") };
    node.store.set_limit(&k, limit_bytes(limit, quota.blob_bytes)?)?;
    node.store.forget_refused(&k)?;
    let t = node.store.trust_sets()?;
    let mut v = author(node, &k, &t);
    v["quota"] = node.store.quota_use(&k)?.as_ref().map(quota_json).unwrap_or(Value::Null);
    Ok(v)
}

/// Follows a key (last in the priority order), with a limit when given (as [`set_limit`] takes it).
pub fn follow(node: &Node, key: &str, limit: Option<&Value>) -> Result<PublicKey> {
    let k = resolve::identity_key(key)?;
    if k == node.identity || node.locals().iter().any(|l| l.identity == k) {
        bail!("that is your own identity");
    }
    if let Some(l) = limit {
        limit_bytes(l, 1)?;
    }
    node.store.follow(&k)?;
    node.store.forget_refused(&k)?;
    node.drop_unreplicated();
    if let Some(l) = limit {
        set_limit(node, key, l)?;
    }
    Ok(k)
}

/// Stops following a key. Its feed is dropped unless the key stays replicated (SPEC §6), and so are those of the keys
/// only it trusted.
pub fn unfollow(node: &Node, key: &str) -> Result<PublicKey> {
    let k = resolve::identity_key(key)?;
    node.store.unfollow(&k)?;
    node.drop_unreplicated();
    Ok(k)
}

/// Sets the priority order: the keys given first, in that order, then the other followed keys as they were.
pub fn order(node: &Node, keys: &[String]) -> Result<()> {
    let current = node.store.follows()?;
    let mut new = Vec::new();
    for k in keys {
        let k = resolve::identity_key(k)?;
        if !current.contains(&k) {
            bail!("{} is not followed", root_text(&k));
        }
        new.push(k);
    }
    for k in current {
        if !new.contains(&k) {
            new.push(k);
        }
    }
    node.store.set_follows(&new)?;
    node.drop_unreplicated();
    Ok(())
}

/// `szn profile set`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    /// Display name (kept when not given).
    pub name: Option<String>,
    /// Free text; empty removes it.
    pub about: Option<String>,
    /// A JPEG or PNG file of at most 256 KiB; empty removes it.
    pub avatar: Option<String>,
    /// The identity to act as (`--as`); the main one when absent.
    #[serde(default, rename = "as")]
    pub as_: Option<String>,
}

/// Publishes a new profile from the current one and the changes.
pub fn set_profile(node: &Node, req: &ProfileRequest) -> Result<EntryId> {
    let identity = node.signer(req.as_.as_deref())?;
    let cur = node.store.profile(&identity)?.map(|(_, p)| p);
    let name = match (&req.name, &cur) {
        (Some(n), _) if !n.trim().is_empty() => n.trim().to_owned(),
        (None, Some(c)) => c.name.clone(),
        _ => bail!("a profile needs a name"),
    };
    let about = match &req.about {
        Some(a) if a.is_empty() => None,
        Some(a) => Some(a.clone()),
        None => cur.as_ref().and_then(|c| c.about.clone()),
    };
    let avatar = match &req.avatar {
        Some(p) if p.is_empty() => None,
        Some(p) => {
            let bytes = szn_sys::vfs::read(std::path::Path::new(p)).map_err(|e| anyhow!("{p}: {e}"))?;
            if bytes.len() > 256 * 1024 {
                bail!("the avatar is {} bytes; at most 256 KiB", bytes.len());
            }
            if !(bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"\x89PNG\r\n\x1a\n")) {
                bail!("the avatar must be a JPEG or PNG file");
            }
            Some(szn_model::BlobStore::put(&*node.store, &bytes)?)
        }
        None => cur.as_ref().and_then(|c| c.avatar),
    };
    node.publish_as(&identity, EntryBody::Profile(Profile { name, about, avatar }))
}

/// The follow link, key and fingerprint of the main identity or another identity of the node.
pub fn link(node: &Node, as_: Option<&str>) -> Result<Value> {
    let identity = node.resolve_as(as_)?;
    Ok(json!({
        "link": follow_link(&identity),
        "key": root_text(&identity),
        "fp": fingerprint(&identity, KeyRole::Identity),
        "name": name_of(node, &identity),
    }))
}

/// `trust`, `untrust`, `block` or `unblock` of a key.
pub fn register(node: &Node, what: &str, key: &str, text: Option<String>, as_: Option<&str>) -> Result<EntryId> {
    let identity = node.signer(as_)?;
    let k = resolve::identity_key(key)?;
    if k == identity {
        bail!("that is your own identity");
    }
    let body = match what {
        "trust" => EntryBody::Trust(Trust { key: k, note: text }),
        "untrust" => EntryBody::Untrust(KeyTarget { key: k }),
        "block" => EntryBody::Block(Block { key: k, reason: text }),
        "unblock" => EntryBody::Unblock(KeyTarget { key: k }),
        _ => bail!("unknown action {what}"),
    };
    let id = node.publish_as(&identity, body)?;
    node.store.forget_refused(&k)?;
    node.drop_unreplicated();
    Ok(id)
}

/// `szn note`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoteRequest {
    /// What the note is about (an ID; `toc:<hex>` for a TOC).
    pub target: String,
    /// `preferred`, `bad_rip`, `metadata`, `same_release` or `comment`.
    pub kind: String,
    /// Free text.
    pub text: Option<String>,
    /// Vorbis comment names to values (`metadata`).
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    /// The other release (`same_release`).
    pub other: Option<String>,
    /// The identity to act as (`--as`); the main one when absent.
    #[serde(default, rename = "as")]
    pub as_: Option<String>,
    /// The private group to sign the note for (SPEC §13), as the node's identity in it.
    #[serde(default)]
    pub group: Option<String>,
}

/// Publishes a note; returns it and its group. A public note may not name an entry of a group.
pub fn note(node: &Node, req: &NoteRequest) -> Result<(EntryId, Option<GroupId>)> {
    let group = req
        .group
        .as_deref()
        .filter(|g| !g.trim().is_empty())
        .map(|g| crate::private_groups::signing_in(node, g, req.as_.as_deref()))
        .transpose()?;
    let identity = match &group {
        Some(g) => g.identity,
        None => node.signer(req.as_.as_deref())?,
    };
    let kind = views::note_kind(&req.kind).ok_or_else(|| anyhow!("unknown note kind {}", req.kind))?;
    let target = resolve::note_target(node, &req.target)?;
    let other = req.other.as_deref().map(|o| resolve::note_target(node, o)).transpose()?;
    for t in std::iter::once(&target).chain(other.as_ref()) {
        if let NoteTarget::Entry(e) = t
            && let Some(g) = crate::private_groups::entry_group(node, e)?
            && group.as_ref().is_none_or(|x| x.id != g)
        {
            let name = crate::private_groups::group_ref(node, Some(&g))["name"].as_str().unwrap_or("?").to_owned();
            bail!("{} is a record of the group {name}: a note about it is signed for that group", e.to_hex());
        }
    }
    match kind {
        NoteKind::SameRelease if other.is_none() => bail!("a same_release note needs --other"),
        NoteKind::Metadata if req.fields.is_empty() => bail!("a metadata note needs at least one --field"),
        _ => {}
    }
    let fields =
        (!req.fields.is_empty()).then(|| req.fields.iter().map(|(k, v)| (k.to_ascii_uppercase(), v.clone())).collect());
    let gid = group.map(|g| g.id);
    let note = Note { target, kind, text: req.text.clone(), fields, other };
    Ok((node.publish_in(&identity, EntryBody::Note(note), gid.as_ref())?, gid))
}

/// Retracts one of the entries of the identity acted as, in the entry's own group (SPEC §13); returns the retract and
/// its group.
pub fn retract(node: &Node, entry: &str, as_: Option<&str>) -> Result<(EntryId, Option<GroupId>)> {
    let identity = node.signer(as_)?;
    let id = resolve::entry(node, entry)?;
    let e = crate::show::valid_entry(node, &id)?.ok_or_else(|| anyhow!("{entry} is not a valid entry"))?;
    if e.author != identity {
        if node.device_of(&e.author).is_some() {
            bail!("{entry} is by {}: retract it with --as {}", node.label(&e.author), root_text(&e.author));
        }
        bail!("{entry} is not yours");
    }
    if matches!(e.body, EntryBody::Device(_) | EntryBody::Revoke(_) | EntryBody::Retract(_)) {
        bail!("device, revoke and retract entries cannot be retracted");
    }
    if matches!(e.body, EntryBody::Group(_) | EntryBody::Member(_) | EntryBody::Unmember(_) | EntryBody::Peer(_)) {
        bail!("group, member, unmember and peer entries cannot be retracted (szn group remove, szn group leave)");
    }
    let group = crate::private_groups::entry_group(node, &id)?;
    if let Some(g) = &group {
        crate::private_groups::signing_in(node, &g.to_hex(), None)?;
    }
    let register = matches!(Register::of(&e.body), Some(Register::Trust(_) | Register::Block(_)));
    let id = node.publish_in(&identity, EntryBody::Retract(Retract { entry: id }), group.as_ref())?;
    if register {
        // A trust or block taken back.
        node.drop_unreplicated();
    }
    Ok((id, group))
}

/// An identity's devices: key, fingerprint, label, revoked, this computer.
pub fn devices(node: &Node, as_: Option<&str>) -> Result<Value> {
    let identity = node.resolve_as(as_)?;
    let this = node.device_of(&identity);
    let mut devs: BTreeMap<PublicKey, Value> = BTreeMap::new();
    for (ts, id, _) in node.store.entries_of(&identity, Some("device"))? {
        let Some(e) = node.store.entry(&id)? else { continue };
        let EntryBody::Device(d) = e.body else { continue };
        let v = devs.entry(d.key).or_insert_with(|| {
            json!({ "key": device_text(&d.key), "fp": fingerprint(&d.key, KeyRole::Device), "added": ts,
                    "this": Some(d.key) == this, "revoked": false })
        });
        if d.label.is_some() {
            v["label"] = json!(d.label);
        }
    }
    for (_, id, _) in node.store.entries_of(&identity, Some("revoke"))? {
        let Some(e) = node.store.entry(&id)? else { continue };
        if let EntryBody::Revoke(r) = e.body
            && let Some(v) = devs.get_mut(&r.key)
        {
            v["revoked"] = json!(true);
            v["revoke_entry"] = json!(id.to_hex());
        }
    }
    Ok(json!({ "identity": root_text(&identity), "devices": devs.into_values().collect::<Vec<_>>() }))
}

/// The node's identities, the main one first, with this node's device key for each and whether it can sign.
pub fn identities(node: &Node) -> Result<Value> {
    let mut out = Vec::new();
    for l in node.locals() {
        out.push(identity_json(node, &l)?);
    }
    Ok(json!({ "identities": out }))
}

fn identity_json(node: &Node, l: &crate::state::Local) -> Result<Value> {
    let device = l.device.public();
    Ok(json!({
        "key": root_text(&l.identity),
        "fp": fingerprint(&l.identity, KeyRole::Identity),
        "name": name_of(node, &l.identity),
        "main": l.identity == node.identity,
        "device": device_text(&device),
        "device_fp": fingerprint(&device, KeyRole::Device),
        "state": node.standing(l)?.name(),
    }))
}

/// Adds an identity to the node with a new device key for it (`szn identity new|join`), or shows the one it holds.
pub fn add_identity(node: &Node, key: &str) -> Result<Value> {
    let k = resolve::identity_key(key)?;
    let (l, new) = node.add_identity(&k)?;
    let mut v = identity_json(node, &l)?;
    v["new"] = json!(new);
    Ok(v)
}

/// The entries a device of an identity signed (for a keep list).
pub fn device_entries(node: &Node, key: &str, as_: Option<&str>) -> Result<Value> {
    let identity = node.resolve_as(as_)?;
    let k = resolve::device_key(key)?;
    let mut out = Vec::new();
    for (ts, id, t) in node.store.entries_of(&identity, None)? {
        let Some(info) = node.store.entry_info(&id)? else { continue };
        if info.signer == k {
            out.push(json!({ "id": id.to_hex(), "ts": ts, "type": t }));
        }
    }
    Ok(json!(out))
}

/// Search results with author classes; blocked authors left out (SPEC §6).
pub fn search(node: &Node, q: &str, limit: usize) -> Result<Value> {
    let t = node.store.trust_sets()?;
    let hits = node.store.search(q, limit)?;
    Ok(json!(
        hits.iter()
            .filter(|h| h.class != szn_store::AuthorClass::Blocked)
            .map(|h| {
                let r = crate::show::release(node, &h.entry).ok().flatten().map(|(_, _, r)| r);
                json!({
                    "entry": h.entry.to_hex(), "version": h.version.to_hex(), "title": h.title, "artist": h.artist,
                    "author": author(node, &h.author, &t), "class": class_name(h.class),
                    "kind": r.as_ref().map(|r| r.kind.name()), "date": r.as_ref().and_then(|r| r.date.clone()),
                    "thumb": r.as_ref().and_then(|r| crate::browse::thumb(node, r)),
                })
            })
            .collect::<Vec<_>>()
    ))
}

/// One entry, with its store status.
pub fn entry(node: &Node, text: &str) -> Result<Value> {
    let id = resolve::entry(node, text)?;
    let t = node.store.trust_sets()?;
    let info = node.store.entry_info(&id)?.ok_or_else(|| anyhow!("unknown entry"))?;
    let mut v = match node.store.entry(&id)? {
        Some(e) => views::entry_json(&id, &e, Some(&t)),
        None => json!({ "id": id.to_hex(), "type": info.type_name }),
    };
    v["author"] = author(node, &info.author, &t);
    v["group"] = crate::private_groups::group_ref(node, info.group.as_ref());
    v["status"] = json!(views::status_name(info.status));
    v["reason"] = json!(info.reason);
    v["received"] = json!(info.received);
    Ok(v)
}
