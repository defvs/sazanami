//! Backups (SPEC §10, Backups): one file, encrypted to the node's main identity, that brings back what a restore from
//! the recovery words alone does not: the follows and their order, the limits, the groups with their entries and
//! the founder's invites, the entries of every identity the node holds with their small blobs, the settings, the
//! library folders and their sharing, the other identities, and the app's preferences. It holds no private key.
//!
//! [`collect`] reads it from the node and [`make`] seals it; [`apply`] puts one back into a node, adding and removing
//! nothing else. [`auto`] makes the automatic copies; [`restore`] is the root key holder's side (the CLI, the apps);
//! [`names`] names a restore's settings for the apps.

pub mod auto;
pub mod format;
pub mod names;
pub mod restore;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value as Json, json};
use szn_model::cbor::Value;
use szn_model::invite::Invite;
use szn_model::{
    BlobHash, BlobStore, EntryBody, EntryState, EntryStore, GroupId, InsertOutcome, KeyRole, PendingReason, PublicKey,
    decode_entry, decode_envelope, entry_id, fingerprint, key_to_text,
};
use szn_store::{GroupScope, GroupState, InviteRow, PrivateGroup};
use szn_sys::vfs;

pub use format::{Backup, OpenError, Opened};

use crate::config::Config;
use crate::state::{Node, Standing, now_ms};

/// The largest backup Android's own backup takes for the app (25 MB): past it, the copy kept for it leaves out the
/// small blobs.
pub const SYSTEM_BACKUP_MAX: u64 = 25 * 1000 * 1000;

/// The `meta` key of the app preferences the apps give (`POST /api/backup/prefs`).
const PREFS_META: &str = "backup_prefs";

/// Settings that belong to one computer: a backup made on another system does not set them.
const MACHINE_SETTINGS: &[&str] = &[
    "api_listen",
    "api_host_names",
    "p2p_listen",
    "p2p_external",
    "net_profile",
    "download_dir",
    "backup_dir",
    "ffmpeg",
    "ffprobe",
];

/// Settings naming a file or folder: set only when it exists.
const PATH_SETTINGS: &[&str] = &["download_dir", "backup_dir", "ffmpeg", "ffprobe"];

/// What the node holds now, as a backup: its small blobs with them or not (keep lists always).
pub fn collect(node: &Node, blobs: bool) -> Result<Backup> {
    let locals = node.locals();
    let mut identities = Vec::new();
    for l in locals.iter().filter(|l| l.identity != node.identity) {
        identities.push(format::OtherIdentity { key: l.identity, state: node.standing(l)?.name().to_owned() });
    }
    let groups = node.store.private_groups()?;
    let mut gb = Vec::new();
    for g in &groups {
        let invites = if g.is_founder() {
            node.store
                .group_invite_rows(&g.id)?
                .into_iter()
                .map(|r| format::InviteBackup {
                    invite: r.invite.to_cbor(),
                    name: r.name,
                    created: r.created,
                    used: r.used,
                    used_by: r.used_by,
                    cancelled: r.cancelled,
                })
                .collect()
        } else {
            Vec::new()
        };
        gb.push(format::GroupBackup {
            id: g.id,
            name: g.name.clone(),
            founder: g.founder,
            identity: g.identity,
            state: g.state.name().to_owned(),
            joined: g.joined,
            folder: g.folder.as_deref().and_then(Path::to_str).map(str::to_owned),
            invite: g.invite.as_ref().map(Invite::to_cbor),
            error: g.error.clone(),
            invites,
        });
    }
    let download = szn_sys::path::canonical(node.download_dir()).unwrap_or_else(|_| node.download_dir());
    let root_groups = node.store.root_groups()?;
    let mut folders = Vec::new();
    for r in node.store.roots()? {
        let Some(path) = r.path.to_str() else {
            tracing::warn!("backup: {} is left out (not UTF-8)", r.path.display());
            continue;
        };
        if r.path == download {
            continue;
        }
        let groups = root_groups.iter().filter(|(root, _)| *root == r.id).map(|(_, g)| *g).collect();
        folders.push(format::FolderBackup { path: path.to_owned(), shared: r.shared, groups });
    }
    let authors: Vec<PublicKey> = locals.iter().map(|l| l.identity).collect();
    let group_ids: Vec<GroupId> = groups.iter().map(|g| g.id).collect();
    let entries = node.store.backup_entries(&authors, &group_ids)?;
    let mut held = Vec::new();
    let mut seen = HashSet::new();
    let mut left_out = false;
    for e in &entries {
        let Ok(entry) = decode_entry(&e.entry_bytes) else { continue };
        let keep_list = matches!(&entry.body, EntryBody::Revoke(_));
        if !blobs && !keep_list {
            left_out |= !szn_model::refs::small_blobs(&entry).is_empty();
            continue;
        }
        for h in szn_model::refs::small_blobs(&entry) {
            if seen.insert(h)
                && let Some(b) = node.blobs.get(&h)?
            {
                held.push(b);
            }
        }
    }
    Ok(Backup {
        made: now_ms(),
        app: env!("CARGO_PKG_VERSION").to_owned(),
        platform: std::env::consts::OS.to_owned(),
        identity: node.identity,
        devices: locals.iter().map(|l| format::DeviceRef { identity: l.identity, device: l.device.public() }).collect(),
        identities,
        follows: node.store.follows()?,
        limits: node.store.limits_all()?,
        groups: gb,
        folders,
        settings: settings_of(&node.config_file)?,
        prefs: prefs(node)?,
        entries,
        blobs: held,
        blobs_left_out: left_out,
    })
}

/// The backup file of the node now, signed with its device key for the main identity.
pub fn make(node: &Node, blobs: bool) -> Result<(Vec<u8>, Backup)> {
    let local = node.local(&node.identity)?;
    if node.standing(&local)? == Standing::Revoked {
        bail!("this node's device key was revoked: its backups would not open");
    }
    let b = collect(node, blobs)?;
    let file = format::seal(&b, &local.device)?;
    Ok((file, b))
}

/// The file name of a backup made at `ms` (UTC): `sazanami-backup-YYYY-MM-DD-HHMMSS.szbackup`.
pub fn file_name(ms: u64) -> String {
    let secs = ms / 1000;
    let (y, m, d) = civil(secs / 86_400);
    let s = secs % 86_400;
    format!("sazanami-backup-{y:04}-{m:02}-{d:02}-{:02}{:02}{:02}.{}", s / 3600, s / 60 % 60, s % 60, format::EXTENSION)
}

/// The date of a day counted from 1970-01-01 (proleptic Gregorian calendar).
fn civil(days: u64) -> (i64, u64, u64) {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u64;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u64;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Writes a file only its owner can read (where files have modes), atomically: a temporary file in the same folder,
/// then renamed over `path`. A user's folder goes through [`szn_sys::vfs`].
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| anyhow!("{}: no folder", path.display()))?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| anyhow!("{}: no file name", path.display()))?;
    let tmp = dir.join(format!(".{name}.{}.tmp", crate::state::random_hex(4)?));
    let written = (|| -> std::io::Result<()> {
        let mut f = if vfs::is_mounted(&tmp) { vfs::create_new(&tmp)? } else { szn_sys::private::create_new(&tmp)? };
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        vfs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = vfs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    Ok(())
}

/// The settings set in the settings file, as CBOR values (the keys this version knows).
#[allow(clippy::disallowed_methods, reason = "the settings file")]
fn settings_of(file: &Path) -> Result<Vec<(String, Value)>> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let table: toml::Table = toml::from_str(&text).with_context(|| format!("reading {}", file.display()))?;
    let known = known_settings();
    let mut out: Vec<(String, Value)> = table
        .iter()
        .filter(|(k, _)| known.contains(*k))
        .filter_map(|(k, v)| Some((k.clone(), toml_to_cbor(v)?)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn known_settings() -> HashSet<String> {
    match serde_json::to_value(Config::default()) {
        Ok(Json::Object(m)) => m.keys().cloned().collect(),
        _ => HashSet::new(),
    }
}

fn toml_to_cbor(v: &toml::Value) -> Option<Value> {
    Some(match v {
        toml::Value::String(s) => Value::text(s.clone()),
        toml::Value::Integer(n) => Value::int(*n),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Array(a) => Value::Array(a.iter().map(toml_to_cbor).collect::<Option<_>>()?),
        toml::Value::Table(t) => {
            Value::Map(t.iter().map(|(k, v)| Some((k.clone(), toml_to_cbor(v)?))).collect::<Option<_>>()?)
        }
        toml::Value::Datetime(d) => Value::text(d.to_string()),
        toml::Value::Float(_) => return None,
    })
}

/// A CBOR value as JSON (byte strings as hex).
pub fn cbor_to_json(v: &Value) -> Json {
    match v {
        Value::Uint(n) => json!(n),
        Value::Nint(n) => json!(-1 - (*n as i128) as i64),
        Value::Bytes(b) => json!(hex::encode(b)),
        Value::Text(t) => json!(t),
        Value::Array(a) => Json::Array(a.iter().map(cbor_to_json).collect()),
        Value::Map(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), cbor_to_json(v))).collect()),
        Value::Bool(b) => json!(b),
    }
}

/// A JSON value as CBOR: whole numbers only; `null` members left out.
pub fn json_to_cbor(v: &Json) -> Result<Option<Value>> {
    Ok(Some(match v {
        Json::Null => return Ok(None),
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match (n.as_u64(), n.as_i64()) {
            (Some(u), _) => Value::Uint(u),
            (None, Some(i)) => Value::int(i),
            _ => bail!("{n}: only whole numbers"),
        },
        Json::String(s) => Value::text(s.clone()),
        Json::Array(a) => {
            Value::Array(a.iter().map(json_to_cbor).filter_map(Result::transpose).collect::<Result<_>>()?)
        }
        Json::Object(m) => {
            let mut items = Vec::new();
            for (k, v) in m {
                if let Some(v) = json_to_cbor(v)? {
                    items.push((k.clone(), v));
                }
            }
            Value::Map(items)
        }
    }))
}

/// The app preferences kept for backups, by platform.
fn prefs(node: &Node) -> Result<Vec<(String, Value)>> {
    let Some(bytes) = node.store.backup_meta(PREFS_META)? else { return Ok(Vec::new()) };
    match szn_model::cbor::decode_strict(&bytes) {
        Ok(Value::Map(m)) => Ok(m),
        _ => Ok(Vec::new()),
    }
}

/// `POST /api/backup/prefs`: the app's preferences for `platform` (a JSON object), kept for the next backups.
pub fn set_prefs(node: &Node, platform: &str, p: &Json) -> Result<()> {
    if platform.is_empty() || platform.len() > 32 || !platform.bytes().all(|c| c.is_ascii_lowercase()) {
        bail!("platform: a short lowercase name, such as android");
    }
    if !p.is_object() {
        bail!("prefs: an object");
    }
    let v = json_to_cbor(p)?.unwrap_or(Value::Map(Vec::new()));
    let mut all = prefs(node)?;
    all.retain(|(k, _)| k != platform);
    all.push((platform.to_owned(), v));
    node.store.set_backup_meta(PREFS_META, &szn_model::cbor::encode(&Value::Map(all)))?;
    Ok(())
}

/// Adds the backup's app preferences of the systems the node keeps none for.
fn keep_prefs(node: &Node, b: &Backup) -> Result<()> {
    let mut all = prefs(node)?;
    let before = all.len();
    for (k, v) in &b.prefs {
        if !all.iter().any(|(have, _)| have == k) {
            all.push((k.clone(), v.clone()));
        }
    }
    if all.len() > before {
        node.store.set_backup_meta(PREFS_META, &szn_model::cbor::encode(&Value::Map(all)))?;
    }
    Ok(())
}

/// What a restore puts back besides follows, limits, groups, invites, entries and identities.
#[derive(Clone, Copy, Debug, Default)]
pub struct ApplyOptions {
    /// The settings.
    pub settings: bool,
    /// The library folders and their sharing.
    pub folders: bool,
}

/// What [`apply`] did, for the network to act on and the caller to show.
pub struct Applied {
    /// The report (`POST /api/backup/restore`'s answer).
    pub report: Json,
    /// The groups whose nodes start.
    pub start: Vec<GroupId>,
    /// The settings before and after, when some were set.
    pub settings: Option<(Config, Config)>,
}

/// Counts of entries put back.
#[derive(Default)]
struct Counts {
    stored: u64,
    known: u64,
    invalid: u64,
    rejected: u64,
    skipped: u64,
    blobs: u64,
}

/// Puts a backup of the node's main identity back into the node, adding and removing nothing else: follows not
/// followed yet are appended in the backup's order; a limit is set where none is; groups the node is not in are
/// added; entries go in through the store's checks as from the network (a group's through its scope), with the small
/// blobs of those held; the founder's invites are put back; the other identities come back as `identity join` adds
/// them (a new device key each, waiting for its root key); with `o`, the settings and the folders that exist.
pub fn apply(node: &Node, b: &Backup, o: &ApplyOptions) -> Result<Applied> {
    if b.identity != node.identity {
        bail!(
            "this backup is for the identity {}, and this node's is {}",
            fingerprint(&b.identity, KeyRole::Identity),
            node.identity_fp()
        );
    }
    // Other identities first: their entries then go into their feeds.
    let mut identities = Vec::new();
    for i in &b.identities {
        let (l, added) = node.add_identity(&i.key)?;
        let device = l.device.public();
        identities.push(json!({
            "key": key_to_text(&i.key, KeyRole::Identity),
            "fp": fingerprint(&i.key, KeyRole::Identity),
            "device": key_to_text(&device, KeyRole::Device),
            "device_fp": fingerprint(&device, KeyRole::Device),
            "state": node.standing(&l)?.name(),
            "added": added,
        }));
    }
    let locals: HashSet<PublicKey> = node.locals().iter().map(|l| l.identity).collect();

    // Follows, appended in order.
    let had: HashSet<PublicKey> = node.store.follows()?.into_iter().collect();
    let mut follows_added = 0u64;
    for k in &b.follows {
        if had.contains(k) || locals.contains(k) {
            continue;
        }
        node.store.follow(k)?;
        node.store.forget_refused(k)?;
        follows_added += 1;
    }
    let mut limits_set = 0u64;
    for (k, n) in &b.limits {
        if node.store.limit(k)?.is_none() {
            node.store.set_limit(k, Some(*n))?;
            limits_set += 1;
        }
    }

    // Group rows, before their entries.
    let mut groups = Vec::new();
    let mut new_groups = Vec::new();
    let mut in_backup = HashSet::new();
    for g in &b.groups {
        in_backup.insert(g.id);
        let state = match g.state.as_str() {
            "joining" => GroupState::Joining,
            "joined" => GroupState::Joined,
            "refused" => GroupState::Refused,
            "removed" => GroupState::Removed,
            _ => GroupState::Joined,
        };
        let added = node.store.private_group(&g.id)?.is_none();
        if added {
            // An invite this version cannot read is left out, not the rest of the restore.
            let invite = g.invite.as_deref().and_then(|i| match Invite::from_cbor(i) {
                Ok(i) => Some(i),
                Err(e) => {
                    tracing::warn!("restore: group {}: its invite cannot be read: {e}", g.name);
                    None
                }
            });
            let row = PrivateGroup {
                id: g.id,
                name: g.name.clone(),
                founder: g.founder,
                identity: g.identity,
                state,
                folder: None,
                joined: g.joined,
                invite,
                error: g.error.clone(),
                created: None,
            };
            node.store.add_private_group(&row)?;
            new_groups.push((row, g.folder.clone()));
        }
        groups.push((g, added, state));
    }

    // Entries.
    let blobs: HashMap<BlobHash, &Vec<u8>> = b.blobs.iter().map(|x| (szn_model::codec::blob_hash(x), x)).collect();
    let scopes: HashMap<GroupId, GroupScope> =
        in_backup.iter().map(|g| (*g, GroupScope::new(node.store.clone(), *g))).collect();
    let any_scope = b.groups.first().and_then(|g| scopes.get(&g.id));
    let mut n = Counts::default();
    let mut first_rejected = None;
    for e in &b.entries {
        let id = entry_id(&e.entry_bytes);
        let Ok(env) = decode_envelope(&e.entry_bytes) else {
            n.invalid += 1;
            continue;
        };
        let store: &dyn EntryStore = match env.scope(&id) {
            Some(g) => match scopes.get(&g) {
                Some(s) => s,
                None => {
                    n.skipped += 1;
                    continue;
                }
            },
            // Another member's `device` and `revoke` entries go in with the group's (no quota there).
            None if !locals.contains(&env.author) => match any_scope {
                Some(s) => s,
                None => {
                    n.skipped += 1;
                    continue;
                }
            },
            None => &*node.store,
        };
        // The small blobs go in with an entry held now whose signer is known, as with a sync answer's.
        let with_blobs = match store.insert(e)? {
            InsertOutcome::Stored => {
                n.stored += 1;
                true
            }
            InsertOutcome::Pending(r) => {
                n.stored += 1;
                r != PendingReason::UnknownDevice
            }
            InsertOutcome::Known => {
                n.known += 1;
                store.state(&id)? == EntryState::Held
            }
            InsertOutcome::Invalid(_) => {
                n.invalid += 1;
                false
            }
            InsertOutcome::Rejected(r) => {
                n.rejected += 1;
                first_rejected.get_or_insert_with(|| format!("{r:?}"));
                false
            }
            other => {
                n.rejected += 1;
                first_rejected.get_or_insert_with(|| format!("{other:?}"));
                false
            }
        };
        // The node's own entries stay in its cache, as when it signs them.
        if locals.contains(&env.author) && store.state(&id)? == EntryState::Held {
            node.store.keep(&id)?;
        }
        if with_blobs && let Ok(entry) = decode_entry(&e.entry_bytes) {
            for h in szn_model::refs::small_blobs(&entry) {
                if let Some(x) = blobs.get(&h)
                    && BlobStore::size(&*node.store, &h)?.is_none()
                {
                    BlobStore::put(&*node.store, x)?;
                    n.blobs += 1;
                }
            }
        }
    }
    if let Some(r) = &first_rejected {
        tracing::warn!("restore: {} entries refused, the first: {r}", n.rejected);
    }

    // The new groups' folders and `peer` entries, then the invites.
    let mut start = Vec::new();
    let mut group_folders: HashMap<GroupId, String> = HashMap::new();
    for (row, folder) in &new_groups {
        if !matches!(row.state, GroupState::Joined | GroupState::Joining) {
            continue;
        }
        let kept = folder.as_deref().map(PathBuf::from).filter(|p| vfs::is_dir(p));
        let made = match &kept {
            Some(p) => crate::private_groups::share_with(node, p, &row.id).and_then(|(_, p)| {
                node.store.set_private_group_folder(&row.id, Some(&p))?;
                Ok(())
            }),
            None => crate::private_groups::make_folder(node, row),
        };
        if let Err(e) = made {
            tracing::warn!("restore: the folder of group {}: {e:#}", row.name);
        }
        if let Some(f) = folder {
            group_folders.insert(row.id, f.clone());
        }
        match node.can_sign(&row.identity) {
            Ok(_) => {
                if let Err(e) = crate::private_groups::sign_peer(node, row, Vec::new()) {
                    tracing::warn!("restore: the peer entry of group {}: {e:#}", row.name);
                }
            }
            Err(e) => tracing::info!("restore: group {}: {e:#}", row.name),
        }
        start.push(row.id);
    }
    let mut invites = 0u64;
    let mut group_report = Vec::new();
    for (g, added, state) in &groups {
        let mut restored = 0u64;
        for i in &g.invites {
            let invite = match Invite::from_cbor(&i.invite) {
                Ok(x) => x,
                Err(e) => {
                    tracing::warn!("restore: group {}: the invite {:?} cannot be read: {e}", g.name, i.name);
                    continue;
                }
            };
            if invite.group != g.id {
                continue;
            }
            let row = InviteRow {
                invite,
                name: i.name.clone(),
                created: i.created,
                used: i.used,
                used_by: i.used_by,
                cancelled: i.cancelled,
            };
            if node.store.restore_group_invite(&row)? {
                restored += 1;
            }
        }
        invites += restored;
        let now = node.store.private_group(&g.id)?;
        group_report.push(json!({
            "id": g.id.to_hex(),
            "name": g.name,
            "role": if g.founder == g.identity { "founder" } else { "member" },
            "state": now.as_ref().map(|x| x.state.name()).unwrap_or(state.name()),
            "added": added,
            "folder": now.and_then(|x| x.folder),
            "invites": restored,
        }));
    }
    node.drop_unreplicated();

    // Settings.
    let mut settings = None;
    let settings_report = if o.settings {
        let (r, changed) = apply_settings(node, b)?;
        settings = changed;
        r
    } else {
        Json::Null
    };

    // Folders.
    let mut folders = Vec::new();
    let mine: HashSet<GroupId> = node.store.private_groups()?.iter().map(|g| g.id).collect();
    for f in &b.folders {
        let path = PathBuf::from(&f.path);
        let groups: Vec<GroupId> = f.groups.iter().filter(|g| mine.contains(g)).copied().collect();
        let hex_groups: Vec<String> = f.groups.iter().map(|g| g.to_hex()).collect();
        let replaced = group_folders.values().any(|p| *p == f.path) && !vfs::is_dir(&path);
        if replaced {
            continue;
        }
        let state = if !o.folders {
            "not_restored"
        } else if !vfs::is_dir(&path) {
            "missing"
        } else {
            match crate::librarian::add_to(node, &path, Some(f.shared), Some(&groups), true) {
                Ok(v) if v["added"] == true => "added",
                Ok(_) => "kept",
                Err(e) => {
                    tracing::warn!("restore: folder {}: {e:#}", path.display());
                    "failed"
                }
            }
        };
        folders.push(json!({ "path": f.path, "shared": f.shared, "groups": hex_groups, "state": state }));
    }

    // The apps' preferences of the systems this node keeps none for, for its next backups (those it keeps stay).
    keep_prefs(node, b)?;

    let report = json!({
        "identity": key_to_text(&b.identity, KeyRole::Identity),
        "fp": fingerprint(&b.identity, KeyRole::Identity),
        "made": b.made,
        "app": b.app,
        "platform": b.platform,
        "follows": { "added": follows_added, "in_backup": b.follows.len() },
        "limits": { "set": limits_set, "in_backup": b.limits.len() },
        "groups": group_report,
        "invites": invites,
        "entries": {
            "in_backup": b.entries.len(), "stored": n.stored, "known": n.known, "invalid": n.invalid,
            "refused": n.rejected, "skipped": n.skipped,
        },
        "blobs": { "in_backup": b.blobs.len(), "stored": n.blobs, "left_out": b.blobs_left_out },
        "identities": identities,
        "settings": settings_report,
        "folders": folders,
        "devices": b.devices.iter().map(|d| json!({
            "identity": key_to_text(&d.identity, KeyRole::Identity),
            "device": key_to_text(&d.device, KeyRole::Device),
            "device_fp": fingerprint(&d.device, KeyRole::Device),
        })).collect::<Vec<_>>(),
        "prefs": Json::Object(b.prefs.iter().map(|(k, v)| (k.clone(), cbor_to_json(v))).collect::<Map<_, _>>()),
    });
    Ok(Applied { report, start, settings })
}

/// Sets the backup's settings one at a time: those this version knows, not those of another system's computer
/// ([`MACHINE_SETTINGS`]), not a path that does not exist here; each through `POST /api/settings`'s checks.
fn apply_settings(node: &Node, b: &Backup) -> Result<(Json, Option<(Config, Config)>)> {
    let known = known_settings();
    let other_system = b.platform != std::env::consts::OS;
    let (mut applied, mut skipped, mut restart) = (Vec::new(), Vec::new(), Vec::new());
    let mut first_old: Option<Config> = None;
    let mut last_new: Option<Config> = None;
    let now = serde_json::to_value(node.settings())?;
    // `backup_auto` needs `backup_dir`: it goes last.
    let mut order: Vec<&(String, Value)> = b.settings.iter().collect();
    order.sort_by_key(|(k, _)| k == "backup_auto");
    for (k, v) in order {
        let value = cbor_to_json(v);
        let why = if !known.contains(k) {
            Some("unknown".to_owned())
        } else if other_system && MACHINE_SETTINGS.contains(&k.as_str()) {
            Some(format!("made on {}", b.platform))
        } else if PATH_SETTINGS.contains(&k.as_str())
            && value.as_str().map(Path::new).is_some_and(|p| p.is_absolute() && !vfs::exists(p))
        {
            Some("missing".to_owned())
        } else if now.get(k) == Some(&value) {
            None
        } else {
            match crate::settings::change(node, &json!({ k.clone(): value.clone() })) {
                Ok((old, new)) => {
                    first_old.get_or_insert(old);
                    last_new = Some(new);
                    applied.push(k.clone());
                    if crate::settings::RESTART.contains(&k.as_str()) {
                        restart.push(k.clone());
                    }
                    None
                }
                Err(e) => Some(format!("{e:#}")),
            }
        };
        if let Some(why) = why {
            skipped.push(json!({ "key": k, "value": value, "why": why }));
        }
    }
    let changed = first_old.zip(last_new);
    Ok((json!({ "applied": applied, "skipped": skipped, "restart": restart }), changed))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::disallowed_methods, reason = "tests: plain files in a temp dir")]

    use super::*;

    #[test]
    fn write_private_is_atomic_and_private() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.szbackup");
        let other = tmp.path().join("other.txt");
        std::fs::write(&other, "x").unwrap();
        write_private(&p, b"first").unwrap();
        write_private(&p, b"second").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second");
        assert_eq!(std::fs::read(&other).unwrap(), b"x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 2, "no temporary file left: {names:?}");
        // A folder that is not there: an error, nothing written.
        assert!(write_private(&tmp.path().join("gone/b.szbackup"), b"x").is_err());
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name(1_796_126_400_000), "sazanami-backup-2026-12-01-120000.szbackup");
        assert_eq!(file_name(0), "sazanami-backup-1970-01-01-000000.szbackup");
        assert_eq!(file_name(951_782_400_000 + 3_723_000), "sazanami-backup-2000-02-29-010203.szbackup");
    }
}
