//! Bug hunt (data area): settings, the download folder and backups, confirmed on a daemon run in this process
//! without a network. Each test failed on dev a0ed1ff.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;

use common::daemon::{Daemon, SLOW};
use common::wait_for;
use serde_json::{Value, json};
use szn_daemon::client::Client;
use szn_daemon::run::Options;
use szn_daemon::state::{Paths, RootSource};

/// The library folder entry of `/api/library` for `path`.
fn folder(d: &Daemon, path: &Path) -> Value {
    let all = d.get("/api/library");
    all["folders"].as_array().unwrap().iter().find(|f| f["path"] == json!(path)).cloned().unwrap_or(Value::Null)
}

/// DATA-6: a download folder made private with `szn library add <folder> --no-share` was shared again at the next
/// start. The library folder's sharing is now written to `download_dir_shared`.
#[test]
fn hunt_unshared_download_folder_is_shared_again_at_start() {
    let mut d = Daemon::start("");
    let dl = szn_sys::path::canonical(d.tmp.path().join("downloads")).unwrap();
    assert_eq!(folder(&d, &dl)["shared"], true);
    d.post("/api/library/add", json!({ "path": dl, "shared": false, "scan": false }));
    assert_eq!(folder(&d, &dl)["shared"], false);
    d.restart();
    assert_eq!(folder(&d, &dl)["shared"], false, "the folder was made private; a restart shares it again");
}

/// DATA-6: a private library folder chosen as the download folder was shared with everyone, without a word. It now
/// keeps its sharing, and `download_dir_shared` takes it.
#[test]
fn hunt_private_folder_made_download_folder_is_shared() {
    let d = Daemon::start("");
    let music = szn_sys::path::canonical(d.dir("music")).unwrap();
    std::fs::write(music.join("private.txt"), b"x").unwrap();
    d.post("/api/library/add", json!({ "path": music, "shared": false, "scan": false }));
    assert_eq!(folder(&d, &music)["shared"], false);
    d.post("/api/settings", json!({ "download_dir": music }));
    assert_eq!(folder(&d, &music)["shared"], false, "a private folder became public by being picked for downloads");
}

/// DATA-23: a download folder on a drive that is not plugged in (its mount point not writable, as `/media/<user>` or
/// a missing Windows drive letter) stopped the daemon at start, so the app could not even change the setting. It is
/// now offline, and the daemon starts.
#[cfg(unix)]
#[test]
fn hunt_download_folder_on_a_missing_drive_stops_the_daemon() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let source = RootSource::New { out: tmp.path().join("root.key"), passphrase: None };
    szn_daemon::state::init(&Paths::new(&data), source, None).unwrap();
    let media = tmp.path().join("media");
    std::fs::create_dir(&media).unwrap();
    std::fs::set_permissions(&media, std::fs::Permissions::from_mode(0o555)).unwrap();
    let dl = toml::Value::String(media.join("USB").join("Music").join("Sazanami").display().to_string());
    let config =
        format!("accuraterip = false\napi_listen = \"127.0.0.1:0\"\ndownload_dir = {dl}\nmdns = false\nupnp = false\n");
    std::fs::write(data.join("config.toml"), config).unwrap();
    let opts = Options {
        data_dir: data.clone(),
        config: None,
        listen: Some("127.0.0.1:0".parse().unwrap()),
        embedded: None,
        system_backup: None,
        backup_every: None,
    };
    let thread = std::thread::spawn(move || szn_daemon::run::run(opts, None));
    let api = Paths::new(&data).api();
    wait_for(SLOW, || api.exists() || thread.is_finished());
    let stopped = thread.is_finished();
    if !stopped {
        let c = Client::for_data_dir(&data).unwrap();
        c.post("/api/shutdown", &json!({})).unwrap();
    }
    let res = thread.join().unwrap();
    std::fs::set_permissions(&media, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!stopped, "the daemon stopped at start: {:?}", res.err());
}

/// DATA-35: `backup_auto = true` without `backup_dir` in the settings file was taken as it is: no copy was ever made,
/// and the status named no error (`POST /api/settings` refuses the same settings). The status now says why.
#[test]
fn hunt_backup_auto_without_folder_is_accepted_from_the_file() {
    let d = Daemon::start("backup_auto = true\n");
    let s = d.get("/api/backup");
    assert!(s["auto"] == false || !s["error"].is_null(), "copies are on, none can be made, and nothing says so: {s}");
}

/// DATA-36: the backup folder could not be cleared through `POST /api/settings` once set. `backup_dir: null` now
/// removes its line from the settings file.
#[test]
fn hunt_backup_folder_cannot_be_cleared() {
    let d = Daemon::start("");
    let dir = szn_sys::path::canonical(d.dir("backups")).unwrap();
    d.post("/api/settings", json!({ "backup_dir": dir }));
    let r = d.client.post("/api/settings", &json!({ "backup_auto": false, "backup_dir": null }));
    assert!(r.is_ok(), "{:?}", r.err());
    assert!(d.get("/api/settings")["settings"]["backup_dir"].is_null());
    let file = std::fs::read_to_string(d.data.join("config.toml")).unwrap();
    assert!(!file.contains("backup_dir"), "{file}");
    // Copies on without a folder are still refused.
    let r = d.client.post("/api/settings", &json!({ "backup_auto": true }));
    assert!(r.is_err_and(|e| format!("{e:#}").contains("backup_dir")));
}

/// DATA-38: one invite a restore cannot read stopped the restore half-way (follows, limits and earlier groups
/// written; entries, settings and folders not), and the restore was reported as failed. It is now left out.
#[test]
fn a_restore_leaves_out_an_invite_it_cannot_read() {
    use szn_daemon::backup::{format, restore};
    let a = Daemon::start_net("");
    let g = a.post("/api/groups", json!({ "name": "Band" }));
    let gid = g["id"].as_str().unwrap().to_owned();
    a.post(&format!("/api/groups/{gid}/invite"), json!({ "name": "Alice" }));
    a.post(&format!("/api/groups/{gid}/invite"), json!({ "name": "Bob" }));
    let file = a.client.get_bytes("/api/backup/file").unwrap();
    let root = szn_daemon::keys::load_root(&a.tmp.path().join("root.key"), || Ok(String::new())).unwrap();
    let id = a.get("/api/status")["identity"].as_str().unwrap().to_owned();
    let device = szn_daemon::keys::load_device(&a.data.join("identities").join(format!("{id}.key"))).unwrap();
    drop(a);

    let b = Daemon::start_as(&root, "", true);
    let mut backup = restore::open(&file, &root).unwrap().backup;
    let invites = &mut backup.groups.iter_mut().find(|x| x.id.to_hex() == gid).unwrap().invites;
    assert_eq!(invites.len(), 2);
    invites[0].invite = vec![0xff, 0x00, 0x13];
    let sealed = format::seal_plain(&backup, &device).unwrap();
    let r = b.client.post("/api/backup/restore", &json!({ "sealed": hex::encode(&sealed) }));
    let r = r.unwrap_or_else(|e| panic!("the restore failed on the unreadable invite: {e:#}"));
    assert_eq!(r["invites"], 1, "{r:#}");
    assert!(r["entries"]["stored"].as_u64().unwrap() + r["entries"]["known"].as_u64().unwrap() > 0, "{r:#}");
}

/// DATA-29: what a signing cut short left (its work folder in `tmp`, its hidden copies beside the files, named in its
/// list) stayed for good. `tagfix::sweep_left` deletes it, and the daemon calls it as it starts.
#[cfg(unix)]
#[test]
fn a_cut_short_signing_is_cleared_at_start() {
    use std::os::unix::ffi::OsStrExt;
    let mut left = Vec::new();
    let mut file = None;
    let d = Daemon::start_with("", |data| {
        let tmp = Paths::new(data).tmp();
        let work = tmp.join("tagfix-0123456789abcdef");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("t.wav"), "work").unwrap();
        let music = data.parent().unwrap().join("music");
        std::fs::create_dir_all(&music).unwrap();
        let copy = music.join(".t.wav.0123abcd.szn-tmp");
        std::fs::write(&copy, "copy").unwrap();
        std::fs::write(music.join("t.wav"), "file").unwrap();
        let list = tmp.join("tagfix-0123456789abcdef.pending");
        std::fs::write(&list, format!("{}\n", hex::encode(copy.as_os_str().as_bytes()))).unwrap();
        left = vec![work, list, copy];
        file = Some(music.join("t.wav"));
    });
    for p in &left {
        assert!(!p.exists(), "{} is still there after the start", p.display());
    }
    assert_eq!(std::fs::read_to_string(file.unwrap()).unwrap(), "file");
    d.stop();
}
