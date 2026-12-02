//! Identity and curation (SPEC §5, §6): follows and their priority order, profile, follow link, trust and block,
//! notes, retracts, devices, mirror mode; search.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use szn_model::{
    Block, EntryBody, EntryId, KeyRole, KeyTarget, Note, NoteKind, Profile, PublicKey, Retract, Trust, fingerprint,
    follow_link,
};

use crate::resolve;
use crate::show::{author, name_of};
use crate::state::Node;
use crate::views::{self, class_name, device_text, root_text};

/// The keys followed, in priority order, with their quota use (SPEC §6), and the active trusts and blocks of the
/// identity acted as (`own`).
pub fn following(node: &Node, as_: Option<&str>) -> Result<Value> {
    let me = node.resolve_as(as_)?;
    let t = node.store.trust_sets()?;
    let quotas = node.store.replicated()?;
    let mut out = Vec::new();
    for k in node.store.follows()? {
        let q = quotas.iter().find(|q| q.author == k);
        let mut v = author(node, &k, &t);
        if let Some(q) = q {
            v["entries"] = json!(q.entries);
            v["blob_bytes"] = json!(q.blob_bytes);
            v["over_quota"] = json!(q.full());
        }
        v["trusts"] = json!(node.store.active_registers(&k, false)?.iter().map(root_text).collect::<Vec<_>>());
        v["blocks"] = json!(node.store.active_registers(&k, true)?.iter().map(root_text).collect::<Vec<_>>());
        out.push(v);
    }
    let trusted: Vec<Value> = quotas
        .iter()
        .filter(|q| q.class == szn_store::AuthorClass::Trusted)
        .map(|q| {
            let mut v = author(node, &q.author, &t);
            v["by"] = json!(t.trusted_by.get(&q.author).map(|b| b.iter().map(root_text).collect::<Vec<_>>()));
            v["entries"] = json!(q.entries);
            v["over_quota"] = json!(q.full());
            v
        })
        .collect();
    let blocked: Vec<Value> = t
        .blocked
        .iter()
        .map(|k| {
            let mut v = author(node, k, &t);
            v["by"] = json!(t.blocked_by.get(k).map(|b| b.iter().map(root_text).collect::<Vec<_>>()));
            v
        })
        .collect();
    let own = json!({
        "key": root_text(&me),
        "trusts": node.store.active_registers(&me, false)?.iter().map(|k| author(node, k, &t)).collect::<Vec<_>>(),
        "blocks": node.store.active_registers(&me, true)?.iter().map(|k| author(node, k, &t)).collect::<Vec<_>>(),
    });
    Ok(json!({ "following": out, "trusted": trusted, "blocked": blocked, "own": own }))
}

/// What the node knows of an identity (`GET /api/key/{key}`): its class, profile and follow link; whether the user
/// follows it and whether the identity acted as trusts or blocks it; its own active trusts and blocks; the followed
/// keys that trust or block it; how many visible records it has.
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
    let list = |keys: &[PublicKey]| keys.iter().map(|x| author(node, x, &t)).collect::<Vec<_>>();
    v["link"] = json!(follow_link(&k));
    v["local"] = json!(node.locals().iter().any(|l| l.identity == k));
    v["followed"] = json!(node.store.follows()?.contains(&k));
    v["you_trust"] = json!(node.store.active_registers(&me, false)?.contains(&k));
    v["you_block"] = json!(node.store.active_registers(&me, true)?.contains(&k));
    v["trusts"] = json!(list(&node.store.active_registers(&k, false)?));
    v["blocks"] = json!(list(&node.store.active_registers(&k, true)?));
    v["trusted_by"] = json!(list(t.trusted_by.get(&k).map(Vec::as_slice).unwrap_or_default()));
    v["blocked_by"] = json!(list(t.blocked_by.get(&k).map(Vec::as_slice).unwrap_or_default()));
    v["records"] = json!(node.store.records_by(&k)?.len());
    Ok(v)
}

/// Follows a key (last in the priority order).
pub fn follow(node: &Node, key: &str) -> Result<PublicKey> {
    let k = resolve::identity_key(key)?;
    if k == node.identity {
        bail!("that is your own identity");
    }
    node.store.follow(&k)?;
    node.store.forget_refused(&k)?;
    Ok(k)
}

/// Stops following a key.
pub fn unfollow(node: &Node, key: &str) -> Result<PublicKey> {
    let k = resolve::identity_key(key)?;
    node.store.unfollow(&k)?;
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
    Ok(node.store.set_follows(&new)?)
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
            let bytes = std::fs::read(p).map_err(|e| anyhow!("{p}: {e}"))?;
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
}

/// Publishes a note.
pub fn note(node: &Node, req: &NoteRequest) -> Result<EntryId> {
    let identity = node.signer(req.as_.as_deref())?;
    let kind = views::note_kind(&req.kind).ok_or_else(|| anyhow!("unknown note kind {}", req.kind))?;
    let target = resolve::note_target(node, &req.target)?;
    let other = req.other.as_deref().map(|o| resolve::note_target(node, o)).transpose()?;
    match kind {
        NoteKind::SameRelease if other.is_none() => bail!("a same_release note needs --other"),
        NoteKind::Metadata if req.fields.is_empty() => bail!("a metadata note needs at least one --field"),
        _ => {}
    }
    let fields =
        (!req.fields.is_empty()).then(|| req.fields.iter().map(|(k, v)| (k.to_ascii_uppercase(), v.clone())).collect());
    node.publish_as(&identity, EntryBody::Note(Note { target, kind, text: req.text.clone(), fields, other }))
}

/// Retracts one of the entries of the identity acted as.
pub fn retract(node: &Node, entry: &str, as_: Option<&str>) -> Result<EntryId> {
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
    node.publish_as(&identity, EntryBody::Retract(Retract { entry: id }))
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
        None => json!({ "id": id.to_hex(), "type": info.type_name, "author": author(node, &info.author, &t) }),
    };
    v["status"] = json!(views::status_name(info.status));
    v["reason"] = json!(info.reason);
    v["received"] = json!(info.received);
    Ok(v)
}
