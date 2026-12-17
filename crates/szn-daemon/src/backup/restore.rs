//! The root key holder's side of a restore (the CLI, the apps): the backup file is opened with the root key and
//! checked whole first; its sealed contents go to the node (`POST /api/backup/restore`, or [`super::apply`] on a node
//! not running yet); then, when asked, the install that made it is revoked, its entries kept.

use anyhow::{Result, anyhow};
use serde_json::{Value as Json, json};
use szn_model::{
    BlobHash, EntryBody, EntryId, KeyRole, PublicKey, Revoke, SecretKey, fingerprint, key_from_text, key_to_text,
};

use super::format::{Backup, Opened};
use super::{ApplyOptions, apply};
use crate::client::Client;
use crate::rootkey::INLINE_KEEP;
use crate::state::{Node, sign_root};

/// What a restore puts back besides what it always does.
#[derive(Clone, Copy, Debug, Default)]
pub struct RestoreOptions {
    /// The settings.
    pub settings: bool,
    /// The library folders and their sharing.
    pub folders: bool,
    /// Revoke the device key of the install that made the backup, keeping what it signed.
    pub revoke_old: bool,
}

/// Opens a backup file with the root key, as [`super::format::open`], with its message as the error.
pub fn open(file: &[u8], root: &SecretKey) -> Result<Opened> {
    super::format::open(file, root).map_err(|e| anyhow!("{e}"))
}

/// The device keys of the backup's identity that the install which made it held, but this node's.
fn old_devices(b: &Backup, this: Option<PublicKey>) -> Vec<PublicKey> {
    b.devices.iter().filter(|d| d.identity == b.identity && Some(d.device) != this).map(|d| d.device).collect()
}

/// The entries a revocation of an old device keeps: every entry it signed for the identity but its `peer` entries
/// (which name a group node that went with it), from `GET /api/devices/{key}/entries`'s rows.
fn keep_of(rows: &Json) -> Result<Vec<EntryId>> {
    let mut keep = Vec::new();
    for e in rows.as_array().into_iter().flatten() {
        if e["type"].as_str() == Some("peer") {
            continue;
        }
        keep.push(e["id"].as_str().unwrap_or_default().parse::<EntryId>().map_err(|_| anyhow!("bad entry ID"))?);
    }
    keep.sort();
    keep.dedup();
    Ok(keep)
}

/// The `revoke` body keeping `keep`: inline up to [`INLINE_KEEP`], else in a keep-list blob stored with `put`.
fn revoke_body(
    device: &PublicKey,
    keep: Vec<EntryId>,
    put: impl FnOnce(&[u8]) -> Result<BlobHash>,
) -> Result<EntryBody> {
    let (keep, keep_blob) = if keep.len() > INLINE_KEEP {
        let blob = szn_model::codec::encode_keep_list(&keep);
        (Some(Vec::new()), Some(put(&blob)?))
    } else {
        (Some(keep), None)
    };
    Ok(EntryBody::Revoke(Revoke { key: *device, keep, keep_blob }))
}

fn revoked_row(device: &PublicKey, entry: Option<&str>, kept: usize, outcome: &str) -> Json {
    json!({
        "device": key_to_text(device, KeyRole::Device),
        "device_fp": fingerprint(device, KeyRole::Device),
        "entry": entry,
        "kept": kept,
        "outcome": outcome,
    })
}

/// Restores a backup opened with `root` into the running node at `c`.
pub fn restore(c: &Client, opened: &Opened, root: &SecretKey, o: &RestoreOptions) -> Result<Json> {
    let body = json!({ "sealed": hex::encode(&opened.sealed), "settings": o.settings, "folders": o.folders });
    let mut report = c.post("/api/backup/restore", &body)?;
    if o.revoke_old {
        report["revoked"] = json!(revoke_online(c, &opened.backup, root)?);
    }
    Ok(report)
}

fn revoke_online(c: &Client, b: &Backup, root: &SecretKey) -> Result<Vec<Json>> {
    let me = key_to_text(&root.public(), KeyRole::Identity);
    let devices = c.get(&format!("/api/devices?as={}", crate::client::query(&me)))?;
    let rows = devices["devices"].as_array().cloned().unwrap_or_default();
    let this = rows
        .iter()
        .find(|d| d["this"] == true)
        .and_then(|d| key_from_text(d["key"].as_str().unwrap_or_default(), KeyRole::Device).ok());
    let revoked = |k: &PublicKey| {
        let text = key_to_text(k, KeyRole::Device);
        rows.iter().any(|d| d["key"].as_str() == Some(text.as_str()) && d["revoked"] == true)
    };
    let mut out = Vec::new();
    for d in old_devices(b, this) {
        if revoked(&d) {
            out.push(revoked_row(&d, None, 0, "revoked already"));
            continue;
        }
        let dev = key_to_text(&d, KeyRole::Device);
        let rows =
            c.get(&format!("/api/devices/{}/entries?as={}", crate::client::query(&dev), crate::client::query(&me)))?;
        let keep = keep_of(&rows)?;
        let kept = keep.len();
        let body = revoke_body(&d, keep, |blob| {
            let h = c.post("/api/blobs", &json!({ "hex": hex::encode(blob) }))?;
            h["hash"].as_str().unwrap_or_default().parse::<BlobHash>().map_err(|_| anyhow!("blob hash"))
        })?;
        let v = crate::rootkey::submit(c, root, body)?;
        out.push(revoked_row(&d, v["id"].as_str(), kept, v["outcome"].as_str().unwrap_or_default()));
    }
    Ok(out)
}

/// Restores a backup opened with `root` into a node that is not running (`szn init --backup`).
pub fn restore_offline(node: &Node, opened: &Opened, root: &SecretKey, o: &RestoreOptions) -> Result<Json> {
    let a = apply(node, &opened.backup, &ApplyOptions { settings: o.settings, folders: o.folders })?;
    let mut report = a.report;
    if o.revoke_old {
        let b = &opened.backup;
        let this = node.device_of(&node.identity);
        let status = |d: &PublicKey| node.store.device_status(&b.identity, d);
        let mut out = Vec::new();
        for d in old_devices(b, this) {
            if status(&d)? == szn_store::DeviceState::Revoked {
                out.push(revoked_row(&d, None, 0, "revoked already"));
                continue;
            }
            let rows = crate::actions::device_entries(node, &key_to_text(&d, KeyRole::Device), None)?;
            let keep = keep_of(&rows)?;
            let kept = keep.len();
            let body = revoke_body(&d, keep, |blob| Ok(szn_model::BlobStore::put(&*node.store, blob)?))?;
            let (id, outcome) = node.submit(&sign_root(root, body)?)?;
            out.push(revoked_row(&d, Some(&id.to_hex()), kept, &format!("{outcome:?}")));
        }
        report["revoked"] = json!(out);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(i: u32) -> EntryId {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&i.to_be_bytes());
        EntryId(b)
    }

    #[test]
    fn keep_list_leaves_out_peer_entries() {
        let rows = json!([
            { "id": id(2).to_hex(), "type": "release" },
            { "id": id(1).to_hex(), "type": "profile" },
            { "id": id(3).to_hex(), "type": "peer" },
            { "id": id(1).to_hex(), "type": "profile" },
        ]);
        assert_eq!(keep_of(&rows).unwrap(), vec![id(1), id(2)]);
        assert!(keep_of(&json!([{ "id": "not hex", "type": "release" }])).is_err());
    }

    #[test]
    fn keep_list_inline_then_in_a_blob() {
        let device = SecretKey::generate().unwrap().public();
        let small: Vec<EntryId> = (0..INLINE_KEEP as u32).map(id).collect();
        let EntryBody::Revoke(r) = revoke_body(&device, small.clone(), |_| panic!("no blob")).unwrap() else {
            panic!("not a revoke")
        };
        assert_eq!((r.key, r.keep, r.keep_blob), (device, Some(small), None));

        let big: Vec<EntryId> = (0..=INLINE_KEEP as u32).map(id).collect();
        let mut stored = None;
        let EntryBody::Revoke(r) = revoke_body(&device, big.clone(), |blob| {
            stored = Some(blob.to_vec());
            Ok(szn_model::codec::blob_hash(blob))
        })
        .unwrap() else {
            panic!("not a revoke")
        };
        let blob = stored.unwrap();
        assert_eq!(r.keep, Some(Vec::new()));
        assert_eq!(r.keep_blob, Some(szn_model::codec::blob_hash(&blob)));
        assert_eq!(szn_model::codec::decode_keep_list(&blob).unwrap(), big);
    }
}
