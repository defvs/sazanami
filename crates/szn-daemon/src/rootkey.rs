//! Entries the root key signs, made by a client of the API (`szn identity` and `szn device`, the phone app) and
//! handed to the daemon as wire bytes through `POST /api/entries`: the root key never goes to the daemon.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use szn_model::{BlobHash, Device, EntryBody, EntryId, KeyRole, PublicKey, Revoke, SecretKey, key_to_text};

use crate::client::{Client, query};
use crate::keys;
use crate::state::{self, Paths};

/// Most entry IDs a revoke holds itself; more go to a keep-list blob (entries are at most 256 KiB).
pub const INLINE_KEEP: usize = 6000;

/// The node's identities (`GET /api/identities`).
pub fn identities(c: &Client) -> Result<Vec<Value>> {
    Ok(c.get("/api/identities")?["identities"].as_array().cloned().unwrap_or_default())
}

/// Signs a root entry and hands it to the daemon. The root key's identity must be one of the node's.
pub fn submit(c: &Client, root: &SecretKey, body: EntryBody) -> Result<Value> {
    let mine = key_to_text(&root.public(), KeyRole::Identity);
    if !identities(c)?.iter().any(|i| i["key"].as_str() == Some(mine.as_str())) {
        bail!("{mine} is not an identity of this node; add it first with szn identity join --root-key <file>");
    }
    let e = state::sign_root(root, body)?;
    c.post("/api/entries", &json!({ "wire": hex::encode(e.to_wire()) }))
}

/// Adds an identity to the running node (`POST /api/identities`) and, with its root key, authorises the new device
/// key at once. Answers the identity's row, its `state` as it is after the device entry.
pub fn join(
    c: &Client,
    data_dir: &Path,
    key: &PublicKey,
    root: Option<&SecretKey>,
    label: Option<String>,
) -> Result<Value> {
    let mut v = c.post("/api/identities", &json!({ "key": key_to_text(key, KeyRole::Identity) }))?;
    if let Some(root) = root
        && v["state"] == "waiting"
    {
        let device = crate::resolve::device_key(v["device"].as_str().unwrap_or_default())?;
        held_device(data_dir, key, &device)?;
        let e = state::sign_root(root, EntryBody::Device(Device { key: device, label }))?;
        c.post("/api/entries", &json!({ "wire": hex::encode(e.to_wire()) }))?;
        let now = identities(c)?;
        if let Some(i) = now.iter().find(|i| i["key"] == v["key"]) {
            v["state"] = i["state"].clone();
        }
    }
    Ok(v)
}

/// Refuses a device key that is not the one this node holds for `identity` (`identities/<szn1…>.key` of the data
/// dir, read here): the root key signs only a key of this node, whatever the API answered.
pub fn held_device(data_dir: &Path, identity: &PublicKey, device: &PublicKey) -> Result<()> {
    let path = Paths::new(data_dir).device_key(identity);
    let held = keys::load_device(&path).context("reading this node's device key for the identity")?.public();
    if held != *device {
        bail!(
            "nothing signed: the API answer names device key {}, but this node's key for the identity is {} ({}); \
             the program answering on the API port may not be this node's daemon",
            key_to_text(device, KeyRole::Device),
            key_to_text(&held, KeyRole::Device),
            path.display()
        );
    }
    Ok(())
}

/// The IDs of the entries a device signed for the root key's identity (`GET /api/devices/{key}/entries`).
pub fn device_entries(c: &Client, root: &SecretKey, device: &PublicKey) -> Result<Vec<EntryId>> {
    let as_ = key_to_text(&root.public(), KeyRole::Identity);
    let device = key_to_text(device, KeyRole::Device);
    let listed = c.get(&format!("/api/devices/{}/entries?as={}", query(&device), query(&as_)))?;
    let mut ids = Vec::new();
    for e in listed.as_array().into_iter().flatten() {
        ids.push(e["id"].as_str().unwrap_or_default().parse::<EntryId>().context("entry ID")?);
    }
    Ok(ids)
}

/// Revokes a device of the root key's identity, keeping the entries in `keep` (sorted and deduplicated here; more
/// than [`INLINE_KEEP`] go to a keep-list blob). Answers the daemon's answer to the entry and how many are kept.
pub fn revoke(c: &Client, root: &SecretKey, device: &PublicKey, mut keep: Vec<EntryId>) -> Result<(Value, usize)> {
    keep.sort();
    keep.dedup();
    let kept = keep.len();
    let (keep, keep_blob) = if keep.len() > INLINE_KEEP {
        let blob = szn_model::codec::encode_keep_list(&keep);
        let h = c.post("/api/blobs", &json!({ "hex": hex::encode(&blob) }))?;
        let h = h["hash"].as_str().unwrap_or_default().parse::<BlobHash>().context("blob hash")?;
        (Some(Vec::new()), Some(h))
    } else {
        (Some(keep), None)
    };
    let v = submit(c, root, EntryBody::Revoke(Revoke { key: *device, keep, keep_blob }))?;
    Ok((v, kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security review M1: joining with the root key signs only the device key this node holds for the identity,
    /// read from the data dir, not one named by whatever answers on the API port.
    #[test]
    fn join_signs_only_the_held_device_key() {
        let dir = std::env::temp_dir().join(format!("szn-rootkey-held-device-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths::new(&dir);
        let identity = SecretKey::generate().unwrap().public();
        let held = SecretKey::generate().unwrap();
        szn_sys::private::create_dir_all(&paths.identities()).unwrap();
        keys::save_device(&paths.device_key(&identity), &held).unwrap();
        assert!(held_device(&dir, &identity, &held.public()).is_ok());
        let other = SecretKey::generate().unwrap().public();
        let e = held_device(&dir, &identity, &other).unwrap_err().to_string();
        assert!(e.starts_with("nothing signed"), "{e}");
        let unknown = SecretKey::generate().unwrap().public();
        assert!(held_device(&dir, &unknown, &held.public()).is_err(), "no key held for that identity");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
