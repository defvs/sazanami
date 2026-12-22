//! Backups (SPEC §10, Backups): the file format against the golden vector, what opening refuses, and restores into
//! daemons on 127.0.0.1: the merge rules, entries through the store's checks, and revoking the old install while
//! another node keeps accepting what it signed.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};
use szn_daemon::backup::format::{self, OpenError};
use szn_daemon::backup::restore::{self, RestoreOptions};
use szn_model::cbor;
use szn_model::{KeyRole, SecretKey, Signature, fingerprint, key_to_text, phrase};

const LONG: Duration = Duration::from_secs(120);

fn vector_key(n: usize) -> SecretKey {
    let keys = szn_vectors::load("keys.json");
    SecretKey::from_seed(&szn_vectors::bytes(&keys["valid"][n]["seed"]).try_into().unwrap())
}

fn root_of(d: &Daemon) -> SecretKey {
    szn_daemon::keys::load_root(&d.tmp.path().join("root.key"), || Ok(String::new())).unwrap()
}

fn device_of(d: &Daemon) -> SecretKey {
    let id = d.get("/api/status")["identity"].as_str().unwrap().to_owned();
    szn_daemon::keys::load_device(&d.data.join("identities").join(format!("{id}.key"))).unwrap()
}

fn new_key() -> String {
    key_to_text(&SecretKey::generate().unwrap().public(), KeyRole::Identity)
}

fn follows(d: &Daemon) -> Vec<String> {
    d.get("/api/follows")["following"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["key"].as_str().unwrap().to_owned())
        .collect()
}

fn entry(d: &Daemon, id: &str) -> Option<Value> {
    let r = d.raw("GET", &format!("/api/entries/{id}"), &[("Authorization", &d.bearer())], None);
    (r.status == 200).then(|| r.json())
}

fn file_of(d: &Daemon) -> Vec<u8> {
    d.client.get_bytes("/api/backup/file").unwrap()
}

#[test]
fn golden_vector() {
    let v = szn_vectors::load("backup.json");
    let (root, device) = (vector_key(0), vector_key(1));
    let file = szn_vectors::bytes(&v["file"]);
    let o = format::open(&file, &root).unwrap();
    assert_eq!(o.sealed, szn_vectors::bytes(&v["sealed"]));
    assert_eq!(o.signer, device.public());
    assert_eq!(cbor::encode(&o.backup.to_value()), szn_vectors::bytes(&v["map"]), "the map's CBOR, byte for byte");
    let b = &o.backup;
    assert_eq!((b.made, b.app.as_str(), b.platform.as_str()), (1_796_130_000_000, "0.1.0", "linux"));
    assert_eq!(b.identity, root.public());
    assert_eq!((b.follows.len(), b.limits.len(), b.folders.len(), b.entries.len(), b.blobs.len()), (2, 1, 2, 2, 1));
    assert_eq!(b.limits[0], (b.follows[1], 50_000_000));
    let g = &b.groups[0];
    assert_eq!(
        (g.name.as_str(), g.state.as_str(), g.folder.as_deref()),
        ("テストバンド", "joined", Some("/home/user/Music/Band"))
    );
    assert_eq!(g.invites[0].name.as_deref(), Some("Alice"));
    assert_eq!(b.folders[1].groups, vec![g.id]);
    assert_eq!(b.identities[0].state, "waiting");
    assert_eq!(
        b.settings.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        ["bootstrap", "wifi_only", "upload_slots"],
        "in the map's order (§5: shorter keys first)"
    );
    assert_eq!(b.prefs[0].0, "android");
    assert!(!b.blobs_left_out);
    assert_eq!(format::recipient_text(&root.public()).unwrap(), szn_vectors::text(&v["age"]["recipient_text"]));

    // Fields this version does not know are ignored; a newer version is refused, saying so.
    let (unknown, _) = format::unseal(&szn_vectors::bytes(&v["unknown_fields"]), None).unwrap();
    assert_eq!(&unknown, b);
    let newer = format::unseal(&szn_vectors::bytes(&v["newer"]), None).unwrap_err();
    assert_eq!(newer, OpenError::Newer(2));
    assert!(newer.to_string().contains("newer version of Sazanami"), "{newer}");
    let mut v2 = file.clone();
    v2[17] = b'2';
    assert!(v2.starts_with(b"sazanami backup v2\n"));
    assert_eq!(format::open(&v2, &root).unwrap_err(), OpenError::Newer(2));

    // Round trip with a new ephemeral key: the same backup back.
    let again = format::seal(b, &device).unwrap();
    assert_ne!(again, file);
    let o2 = format::open(&again, &root).unwrap();
    assert_eq!(&o2.backup, b);
}

#[test]
fn opening_refuses_cleanly() {
    let v = szn_vectors::load("backup.json");
    let (root, device, other) = (vector_key(0), vector_key(1), vector_key(2));
    let file = szn_vectors::bytes(&v["file"]);

    // Another identity's root key: refused, naming whose the file is.
    let e = format::open(&file, &other).unwrap_err();
    assert_eq!(e, OpenError::OtherIdentity { file: root.public(), given: other.public() });
    let msg = e.to_string();
    assert!(msg.contains(&fingerprint(&root.public(), KeyRole::Identity)), "{msg}");
    assert!(msg.contains(&key_to_text(&root.public(), KeyRole::Identity)), "{msg}");

    // The identity line changed to another identity: the age file is not for it.
    let text = key_to_text(&root.public(), KeyRole::Identity);
    let swapped = String::from_utf8_lossy(&file[..19 + text.len()])
        .replace(&text, &key_to_text(&other.public(), KeyRole::Identity))
        .into_bytes();
    let mut f = swapped;
    f.extend_from_slice(&file[19 + text.len()..]);
    assert!(matches!(format::open(&f, &other).unwrap_err(), OpenError::Damaged(_)));

    // Not a backup at all, or cut before its second line.
    for bad in [&b""[..], b"hello\n", &file[..10]] {
        assert_eq!(format::open(bad, &root).unwrap_err(), OpenError::NotABackup, "{bad:?}");
    }
    // Damaged or cut short anywhere after: refused as damaged.
    let mut flipped = file.clone();
    let n = flipped.len();
    flipped[n - 5] ^= 1;
    let mut header = file.clone();
    header[120] ^= 1;
    for (what, bad) in [
        ("a payload byte changed", flipped),
        ("a header byte changed", header),
        ("the last byte cut", file[..n - 1].to_vec()),
        ("half of it", file[..n / 2].to_vec()),
        ("only the two lines", file[..19 + text.len() + 1].to_vec()),
    ] {
        match format::open(&bad, &root) {
            Err(OpenError::Damaged(why)) => assert!(!why.is_empty(), "{what}"),
            other => panic!("{what}: {other:?}"),
        }
    }

    // Signed by a key that is no device of the identity: refused.
    let o = format::open(&file, &root).unwrap();
    let forged = format::seal(&o.backup, &other).unwrap();
    assert_eq!(format::open(&forged, &root).unwrap_err(), OpenError::Signer);
    // A sealed plaintext whose signature does not match.
    let mut sealed = format::seal_plain(&o.backup, &device).unwrap();
    let k = sealed.len() - 3;
    sealed[k] ^= 1;
    assert!(matches!(format::unseal(&sealed, None).unwrap_err(), OpenError::Damaged(_)));
    // Another identity than the node's.
    let good = format::seal_plain(&o.backup, &device).unwrap();
    assert!(matches!(format::unseal(&good, Some(&other.public())).unwrap_err(), OpenError::OtherIdentity { .. }));
}

/// A node's backup opens with its root key file and with its words; a restore that does not check out changes
/// nothing on the node.
#[test]
fn words_key_file_and_nothing_written() {
    let a = Daemon::start("");
    let b = Daemon::start("");
    a.post("/api/follow", json!({ "key": new_key() }));
    let file = file_of(&a);
    assert!(file.starts_with(b"sazanami backup v1\n"));
    let root = root_of(&a);
    let from_file = format::open(&file, &root).unwrap();
    let words = phrase::to_words(&root.seed());
    let from_words = SecretKey::from_seed(&phrase::from_words(&words).unwrap());
    let o = format::open(&file, &from_words).unwrap();
    assert_eq!(o.backup, from_file.backup);
    assert_eq!(o.backup.follows.len(), 1);
    let e = format::open(&file, &root_of(&b)).unwrap_err();
    assert!(matches!(e, OpenError::OtherIdentity { .. }), "{e}");
    assert!(e.to_string().contains(a.get("/api/status")["fp"].as_str().unwrap()), "{e}");

    // Into another identity's node: refused, nothing added.
    let before = follows(&b);
    let msg = b.post_refused("/api/backup/restore", json!({ "sealed": hex::encode(&o.sealed) }), 400);
    assert!(msg.contains("is for the identity"), "{msg}");
    // Damaged contents into its own node: refused, nothing added.
    let mut bad = o.sealed.clone();
    let n = bad.len();
    bad[n - 2] ^= 1;
    let a_before = follows(&a);
    a.post_refused("/api/backup/restore", json!({ "sealed": hex::encode(&bad) }), 400);
    assert_eq!(follows(&a), a_before);
    assert_eq!(follows(&b), before);
}

/// The merge rules: follows appended in the backup's order without duplicates, limits only where none is set,
/// groups and their invites added, the node's entries back through the store's checks (a bad one left out),
/// settings and folders only when asked.
#[test]
fn restore_merges_into_a_running_node() {
    let music = tempfile::tempdir().unwrap();
    let shared = music.path().join("Music");
    std::fs::create_dir_all(&shared).unwrap();
    // The node keeps folders by their canonical path (macOS's temp folder is behind a symlink; Windows normalizes).
    let shared = szn_sys::path::canonical(&shared).unwrap();
    let a = Daemon::start_net("");
    let ks: Vec<String> = (0..3).map(|_| new_key()).collect();
    for k in &ks {
        a.post("/api/follow", json!({ "key": k }));
    }
    a.post("/api/limit", json!({ "key": ks[1], "limit": "20 MB" }));
    a.post("/api/limit", json!({ "key": ks[2], "limit": "30 MB" }));
    let profile = a.post("/api/profile", json!({ "name": "Founder" }));
    let g = a.post("/api/groups", json!({ "name": "Band" }));
    let gid = g["id"].as_str().unwrap().to_owned();
    let inv = a.post(&format!("/api/groups/{gid}/invite"), json!({ "name": "Alice" }));
    a.post("/api/library/add", json!({ "path": shared, "shared": true, "scan": false, "groups": [gid] }));
    a.post("/api/settings", json!({ "upload_slots": 3 }));
    let file = file_of(&a);
    let root = root_of(&a);
    let device = device_of(&a);
    let profile_id = profile["id"].as_str().or(profile["entry"].as_str()).map(str::to_owned);
    drop(a);

    // A new install of the same identity that follows someone else, and one of the same keys with its own limit.
    let b = Daemon::start_as(&root, "", true);
    let k4 = new_key();
    b.post("/api/follow", json!({ "key": k4 }));
    b.post("/api/follow", json!({ "key": ks[2], "limit": "5 MB" }));
    let opened = restore::open(&file, &root).unwrap();
    let r = restore::restore(&b.client, &opened, &root, &RestoreOptions::default()).unwrap();
    assert_eq!(follows(&b), [k4.clone(), ks[2].clone(), ks[0].clone(), ks[1].clone()], "{r:#}");
    assert_eq!((r["follows"]["added"].as_u64(), r["follows"]["in_backup"].as_u64()), (Some(2), Some(3)));
    let limit = |k: &str| b.get(&format!("/api/key/{k}"))["quota"]["limit"].as_u64();
    assert_eq!(limit(&ks[1]), Some(20_000_000), "a limit set where none was");
    assert_eq!(limit(&ks[2]), Some(5_000_000), "the limit set here is kept");
    assert_eq!(r["limits"]["set"], 1);
    // The group, still founded by this identity, with its invite.
    let gb = b.get(&format!("/api/groups/{gid}"));
    assert_eq!((gb["role"].as_str(), gb["state"].as_str()), (Some("founder"), Some("joined")), "{gb:#}");
    let invites = gb["invites"].as_array().unwrap();
    assert!(invites.iter().any(|i| i["name"] == "Alice" && i["state"] == "open"), "{gb:#}");
    assert_eq!(r["invites"], 1);
    assert!(inv["link"].is_string());
    // The node's own entries, valid.
    if let Some(id) = &profile_id {
        assert_eq!(entry(&b, id).map(|e| e["status"].clone()), Some(json!("valid")));
    }
    assert_eq!(entry(&b, &gid).map(|e| e["status"].clone()), Some(json!("valid")), "the charter");
    assert_eq!(r["entries"]["refused"], 0, "{r:#}");
    assert_eq!(r["entries"]["invalid"], 0, "{r:#}");
    // Settings and folders were not asked for.
    assert_eq!(b.get("/api/settings")["settings"]["upload_slots"], 8);
    assert!(r["folders"].as_array().unwrap().iter().all(|f| f["state"] == "not_restored"), "{r:#}");

    // Again, with the settings and the folders: nothing added twice; the folder back with its sharing.
    let r2 = restore::restore(
        &b.client,
        &opened,
        &root,
        &RestoreOptions { settings: true, folders: true, revoke_old: false },
    )
    .unwrap();
    assert_eq!(
        (r2["follows"]["added"].as_u64(), r2["limits"]["set"].as_u64(), r2["invites"].as_u64()),
        (Some(0), Some(0), Some(0))
    );
    assert_eq!(follows(&b).len(), 4);
    assert_eq!(r2["groups"][0]["added"], false);
    assert!(r2["settings"]["applied"].as_array().unwrap().contains(&json!("upload_slots")), "{r2:#}");
    assert_eq!(b.get("/api/settings")["settings"]["upload_slots"], 3);
    let f = r2["folders"].as_array().unwrap().iter().find(|f| f["path"] == shared.to_str().unwrap()).unwrap();
    assert_eq!(f["state"], "added", "{r2:#}");
    let lib = b.get("/api/library");
    let root_row = lib["folders"].as_array().unwrap().iter().find(|x| x["path"] == shared.to_str().unwrap()).unwrap();
    assert_eq!(root_row["shared"], true, "{root_row:#}");
    assert!(root_row.to_string().contains(&gid[..8]), "shared with the group: {root_row:#}");

    // A backup holding a forged entry: it goes through the store's checks and is left out.
    let mut forged = opened.backup.clone();
    let mut bad = forged.entries[forged.entries.len() - 1].clone();
    bad.sig = Signature([7; 64]);
    let bad_id = szn_model::entry_id(&bad.entry_bytes);
    // A changed entry (another `ts`) with the old signature.
    let mut changed = forged.entries[forged.entries.len() - 1].clone();
    let n = changed.entry_bytes.len();
    changed.entry_bytes[n - 1] ^= 1;
    let changed_id = szn_model::entry_id(&changed.entry_bytes);
    forged.entries.push(changed);
    forged.entries.retain(|e| szn_model::entry_id(&e.entry_bytes) != bad_id);
    forged.entries.push(bad);
    let sealed = format::seal_plain(&forged, &device).unwrap();
    let r3 = b.post("/api/backup/restore", json!({ "sealed": hex::encode(&sealed) }));
    let e = &r3["entries"];
    assert!(e["refused"].as_u64().unwrap() + e["invalid"].as_u64().unwrap() >= 1, "{r3:#}");
    assert!(entry(&b, &changed_id.to_hex()).is_none_or(|x| x["status"] != "valid"), "the changed entry is not valid");
}

/// Revoking the old install: its device key is revoked with its entries kept, and another node that gets the
/// identity's feed from the new install only still takes those entries as valid.
#[test]
fn revoke_keeps_the_old_entries_valid_elsewhere() {
    let a = Daemon::start_net("");
    let profile = a.post("/api/profile", json!({ "name": "Old install" }));
    let trust = a.post("/api/trust", json!({ "key": new_key(), "text": "good rips" }));
    let ids: Vec<String> = [&profile, &trust]
        .iter()
        .map(|v| v["id"].as_str().or(v["entry"].as_str()).unwrap_or_else(|| panic!("no entry id: {v}")).to_owned())
        .collect();
    let identity = a.get("/api/status")["identity"].as_str().unwrap().to_owned();
    let old_device = a.get("/api/status")["device"].as_str().unwrap().to_owned();
    let file = file_of(&a);
    let root = root_of(&a);
    drop(a);

    let b = Daemon::start_as(&root, "", true);
    let opened = restore::open(&file, &root).unwrap();
    let r = restore::restore(&b.client, &opened, &root, &RestoreOptions { revoke_old: true, ..Default::default() })
        .unwrap();
    let rev = &r["revoked"][0];
    assert_eq!(rev["device"], old_device.as_str(), "{r:#}");
    assert!(rev["kept"].as_u64().unwrap() >= 2, "{r:#}");
    let revoke_id = rev["entry"].as_str().unwrap().to_owned();
    let devices = b.get("/api/devices");
    let old = devices["devices"].as_array().unwrap().iter().find(|d| d["key"] == old_device.as_str()).unwrap();
    assert_eq!(old["revoked"], true, "{devices:#}");
    for id in &ids {
        assert_eq!(entry(&b, id).unwrap()["status"], "valid", "{id}");
    }
    // Revoking again finds it revoked.
    let again = restore::restore(&b.client, &opened, &root, &RestoreOptions { revoke_old: true, ..Default::default() })
        .unwrap();
    assert_eq!(again["revoked"][0]["outcome"], "revoked already");

    // Another node follows the identity and syncs from the new install alone.
    let c = Daemon::start_net("");
    c.post("/api/follow", json!({ "key": identity }));
    let addr = b.get("/api/status")["net"]["listen"][0].as_str().unwrap().to_owned();
    c.post("/api/peers/connect", json!({ "addr": addr }));
    let got = wait_for(LONG, || {
        c.post("/api/sync", json!({}));
        entry(&c, &revoke_id).is_some() && ids.iter().all(|id| entry(&c, id).is_some_and(|e| e["status"] == "valid"))
    });
    let states: Vec<Value> =
        ids.iter().map(|id| entry(&c, id).map(|e| e["status"].clone()).unwrap_or(Value::Null)).collect();
    assert!(got.is_some(), "the revocation and the kept entries reach the other node: {states:?}");
}
