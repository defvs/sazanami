//! What the root key signs on a running node (SPEC §10 `POST /api/entries`): another identity added to the node
//! (Settings, Identity, "Add an identity") and a device revoked. The root key comes from its recovery words or from
//! the root key file the user picked (a descriptor this library reads and closes); it is used here and dropped, and
//! never reaches Kotlin or the daemon. The entries are made with [`szn_daemon::rootkey`], as `szn identity` and
//! `szn device revoke` make them.

use std::fs::File;
use std::path::Path;

use serde_json::Value;
use szn_daemon::client::Client;
use szn_daemon::{keys, rootkey};
use szn_model::{KeyRole, SecretKey, fingerprint, key_to_text, phrase};

use crate::identity::{Identity, NewIdentity, key_of_file, key_of_words};
use crate::{SznError, fd};

fn failed(e: anyhow::Error) -> SznError {
    SznError::failed(&e)
}

fn passphrase(p: Option<String>) -> Option<String> {
    p.filter(|p| !p.is_empty())
}

fn label(l: Option<String>) -> Option<String> {
    l.filter(|l| !l.trim().is_empty())
}

/// The identity row the daemon answered, as the app's [`Identity`].
fn identity_of(v: &Value) -> Identity {
    let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Identity { identity: text("key"), fingerprint: text("fp"), device: text("device") }
}

/// Adds the root key's identity to the node and authorises this node's new device key for it. An identity the node
/// has already is refused: its device key is authorised already, or was revoked.
fn join(c: &Client, data: &Path, root: &SecretKey, device_label: Option<String>) -> Result<Identity, SznError> {
    let mine = key_to_text(&root.public(), KeyRole::Identity);
    if rootkey::identities(c).map_err(failed)?.iter().any(|i| i["key"].as_str() == Some(mine.as_str())) {
        return Err(SznError::AlreadySetUp(format!(
            "This node has identity {} already.",
            fingerprint(&root.public(), KeyRole::Identity)
        )));
    }
    let v = rootkey::join(c, data, &root.public(), Some(root), label(device_label)).map_err(failed)?;
    tracing::info!("identity added: {}", v["fp"].as_str().unwrap_or_default());
    Ok(identity_of(&v))
}

/// A new identity on the node: makes its root key, writes the root key file to the adopted descriptor (encrypted when
/// a passphrase is given), then adds it. Nothing is added when the file cannot be written.
pub(crate) fn add_new(
    c: &Client,
    data: &Path,
    root_key_file: File,
    pass: Option<String>,
    device_label: Option<String>,
) -> Result<NewIdentity, SznError> {
    let key = SecretKey::generate().map_err(|e| SznError::Failed(format!("making the root key: {e}")))?;
    let bytes = keys::root_file_bytes(&key, passphrase(pass).as_deref()).map_err(|e| SznError::failed(&e))?;
    fd::write_all(root_key_file, &bytes)?;
    let words = phrase::to_words(&key.seed());
    let identity = join(c, data, &key, device_label)?;
    Ok(NewIdentity { identity, words })
}

/// An existing identity added from its recovery words; the root key file is written back to the descriptor first
/// when one is given.
pub(crate) fn add_words(
    c: &Client,
    data: &Path,
    words: &str,
    root_key_file: Option<File>,
    pass: Option<String>,
    device_label: Option<String>,
) -> Result<Identity, SznError> {
    let key = key_of_words(words)?;
    if let Some(f) = root_key_file {
        let bytes = keys::root_file_bytes(&key, passphrase(pass).as_deref()).map_err(|e| SznError::failed(&e))?;
        fd::write_all(f, &bytes)?;
    }
    join(c, data, &key, device_label)
}

/// An existing identity added from its root key file.
pub(crate) fn add_file(
    c: &Client,
    data: &Path,
    root_key_file: File,
    pass: Option<String>,
    device_label: Option<String>,
) -> Result<Identity, SznError> {
    let bytes = fd::read_key_file(root_key_file)?;
    let key = key_of_file(&bytes, pass)?;
    join(c, data, &key, device_label)
}

/// Revokes `device` (`szd1…`) of `identity` (`szn1…`), keeping every entry it signed (`szn device revoke
/// --keep-all`): a lost or sold phone stops signing, what it signed stays. The root key file must be the identity's.
pub(crate) fn revoke(
    c: &Client,
    identity: &str,
    device: &str,
    root_key_file: File,
    pass: Option<String>,
) -> Result<u64, SznError> {
    let bytes = fd::read_key_file(root_key_file)?;
    let root = key_of_file(&bytes, pass)?;
    let identity = szn_daemon::resolve::identity_key(identity).map_err(failed)?;
    if root.public() != identity {
        return Err(SznError::BadKeyFile("This is the root key of another identity.".into()));
    }
    let device = szn_daemon::resolve::device_key(device).map_err(failed)?;
    let keep = rootkey::device_entries(c, &root, &device).map_err(failed)?;
    let (v, kept) = rootkey::revoke(c, &root, &device, keep).map_err(failed)?;
    tracing::info!("device revoked: entry {}, {kept} entries kept", v["id"].as_str().unwrap_or_default());
    Ok(kept as u64)
}

#[cfg(all(test, unix))]
mod tests {
    use crate::fd::tests::{for_reading, for_writing};
    use crate::node::tests::{node, running};
    use crate::{NodeState, SznError};

    /// Another identity, made new, from its words and from its file; then a device revoked with the root key file.
    #[test]
    fn add_identities_and_revoke_a_device() {
        let tmp = tempfile::tempdir().unwrap();
        let n = node(tmp.path());
        n.start().unwrap();
        assert!(matches!(n.wait_running(60_000), NodeState::Running { .. }));
        let main = running(&n, "/api/identities")["identities"][0].clone();

        // New: the file is written, the identity is active at once.
        let made = n.add_new_identity(for_writing(&tmp.path().join("other.key")), None, Some("phone".into())).unwrap();
        assert_eq!(made.words.split(' ').count(), 24);
        let ids = running(&n, "/api/identities");
        let row = ids["identities"].as_array().unwrap().iter().find(|i| i["key"] == made.identity.identity.as_str());
        assert_eq!(row.unwrap()["state"], "active", "{ids}");
        // The same one again is refused.
        let again = n.add_identity_from_words(made.words.clone(), None, None, None);
        assert!(matches!(again, Err(SznError::AlreadySetUp(_))), "{again:?}");

        // From words (a third identity, written back with a passphrase), then the file needs it.
        let third = tmp.path().join("third.key");
        std::fs::write(&third, b"").unwrap();
        let words = szn_model::phrase::to_words(&szn_model::SecretKey::generate().unwrap().seed());
        let w = n.add_identity_from_words(words, Some(for_writing(&third)), Some("pass".into()), None).unwrap();
        assert!(w.identity.starts_with("szn1"));
        assert!(crate::identity::root_key_file_locked(for_reading(&third)).unwrap());

        // A second device of the main identity, added with its root key, then revoked: the wrong file is refused,
        // the main root key file revokes it.
        let root_bytes = std::fs::read(tmp.path().join("root.key")).unwrap();
        let root = szn_daemon::keys::root_from_bytes(&root_bytes, || Ok(String::new())).unwrap();
        let second = szn_model::SecretKey::generate().unwrap().public();
        let body = szn_model::EntryBody::Device(szn_model::Device { key: second, label: Some("old".into()) });
        let wire = hex::encode(szn_daemon::state::sign_root(&root, body).unwrap().to_wire());
        let a = n.request("POST".into(), "/api/entries".into(), Some(format!("{{\"wire\":\"{wire}\"}}")), 0).unwrap();
        assert_eq!(a.status, 200, "{}", String::from_utf8_lossy(&a.body));
        let second = szn_model::key_to_text(&second, szn_model::KeyRole::Device);
        let main_key = main["key"].as_str().unwrap().to_string();
        let wrong = n.revoke_device(main_key.clone(), second.clone(), for_reading(&tmp.path().join("other.key")), None);
        assert!(matches!(wrong, Err(SznError::BadKeyFile(_))), "{wrong:?}");
        let kept = n.revoke_device(main_key, second.clone(), for_reading(&tmp.path().join("root.key")), None);
        assert_eq!(kept.unwrap(), 0);
        let devices = running(&n, "/api/devices");
        let row = devices["devices"].as_array().unwrap().iter().find(|d| d["key"] == second.as_str()).cloned();
        assert_eq!(row.unwrap()["revoked"], true, "{devices}");
        assert_eq!(n.stop(60_000), NodeState::Stopped);
    }
}
