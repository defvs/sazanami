//! Automatic backup copies (SPEC §10, Backups), with a test timing (a copy every 2 s): copies made on
//! schedule and after a change, written whole as private files, the last `backup_keep` kept, no other file touched.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::json;
use szn_daemon::backup::format;

fn copies(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().unwrap().to_str().unwrap().starts_with("sazanami-backup-"))
        .collect();
    v.sort();
    v
}

#[test]
fn copies_on_schedule_kept_n_private() {
    common::daemon::set_backup_every(Duration::from_secs(2));
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("copies");
    std::fs::create_dir_all(&dir).unwrap();
    // Files the daemon did not make: never touched, even one named as its copies are.
    let notes = dir.join("notes.txt");
    let foreign = dir.join("sazanami-backup-2020-01-01-000000.szbackup");
    std::fs::write(&notes, "mine").unwrap();
    std::fs::write(&foreign, "not a copy of this daemon").unwrap();
    let extra = format!(
        "backup_auto = true\nbackup_dir = {}\nbackup_keep = 3\n",
        toml::Value::String(dir.display().to_string())
    );
    let d = Daemon::start(&extra);

    // Copies every 2 s: after a while, the last 3 of its own and the two other files.
    let made = wait_for(Duration::from_secs(60), || {
        let s = d.get("/api/backup");
        s["last"]["time"].as_u64().is_some_and(|t| t > 0) && copies(&dir).len() >= 4 && {
            std::thread::sleep(Duration::from_millis(100));
            true
        }
    });
    assert!(made.is_some(), "copies: {:?}", copies(&dir));
    std::thread::sleep(Duration::from_secs(5));
    let s = d.get("/api/backup");
    let kept = s["copies"].as_array().unwrap().clone();
    assert_eq!(kept.len(), 3, "{s:#}");
    let all = copies(&dir);
    assert_eq!(all.len(), 4, "3 copies and the other file: {all:?}");
    assert!(all.contains(&foreign));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(&foreign).unwrap(), "not a copy of this daemon");
    let root = szn_daemon::keys::load_root(&d.tmp.path().join("root.key"), || Ok(String::new())).unwrap();
    for p in all.iter().filter(|p| **p != foreign) {
        let bytes = std::fs::read(p).unwrap();
        format::open(&bytes, &root).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600, "{}", p.display());
        }
    }
    // No temporary file left behind.
    let names: Vec<String> =
        std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");

    // A change: the next copy holds it.
    let key = szn_model::key_to_text(&szn_model::SecretKey::generate().unwrap().public(), szn_model::KeyRole::Identity);
    d.post("/api/follow", json!({ "key": key }));
    let followed = wait_for(Duration::from_secs(30), || {
        let s = d.get("/api/backup");
        let Some(p) = s["last"]["path"].as_str() else { return false };
        std::fs::read(p).ok().and_then(|b| format::open(&b, &root).ok()).is_some_and(|o| o.backup.follows.len() == 1)
    });
    assert!(followed.is_some(), "a copy after the follow");

    // Off: no more copies.
    d.post("/api/settings", json!({ "backup_auto": false }));
    std::thread::sleep(Duration::from_secs(1));
    let last = d.get("/api/backup")["last"]["time"].as_u64();
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(d.get("/api/backup")["last"]["time"].as_u64(), last);
    assert_eq!(d.get("/api/backup")["auto"], false);
}
