//! Bug hunt (apps, lib): what the apps send to share or stop sharing a release or a folder, and what the node shows
//! afterwards (and after a restart). A daemon run in this process on a new node in a temp dir, without a network.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::time::Duration;

use common::daemon::Daemon;
use common::*;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

const ALBUM: &str = "Tidewater Glass";

/// A shared library folder holding one release folder, scanned; the release's id.
fn one_release(d: &Daemon) -> String {
    let lib = d.dir("lib");
    let spec = RipSpec {
        artist: "Velvet Lantern Ensemble".into(),
        album: ALBUM.into(),
        layout: Layout::Tracks,
        codec: Codec::FlacInternal,
        ..sample_disc()
    };
    write_rip(&lib.join(ALBUM), &spec).unwrap();
    let lib = szn_sys::path::canonical(&lib).unwrap();
    d.post("/api/library/add", json!({ "path": lib, "shared": true }));
    let mut rows = Vec::new();
    let found = wait_for(common::daemon::SLOW, || {
        rows = d.get("/api/browse?kind=releases")["items"].as_array().cloned().unwrap_or_default();
        rows.len() == 1 && rows[0]["tracks"] == 4
    });
    assert!(found.is_some(), "{rows:?}");
    rows[0]["id"].as_str().unwrap().to_owned()
}

/// Stop sharing on the release page (Android ReleaseModel.setShared, desktop ReleasePage.qml) sends the release's own
/// folder with `scan: false`. Inside a larger library folder, that adds a nested library folder that nothing scans:
/// the release stays indexed under the shared outer folder, so the page read again still says it is shared (and it is
/// still served) until the outer folder's next scan.
#[test]
#[ignore = "hunt: APPS-7, fixed by DATA-7"]
fn hunt_lib_stop_sharing_a_release_in_a_library_folder() {
    let d = Daemon::start("");
    let id = one_release(&d);
    let page = d.get(&format!("/api/release/{id}"));
    assert_eq!(page["folder"]["shared"], true, "{}", page["folder"]);
    let path = page["folder"]["path"].clone();
    assert!(path.as_str().unwrap().ends_with(ALBUM), "the release's own folder: {path}");

    // What the app sends on "Stop sharing folder".
    let r = d.post("/api/library/add", json!({ "path": path, "shared": false, "scan": false }));
    assert_eq!((r["added"].clone(), r["shared"].clone()), (json!(true), json!(false)), "{r}");

    // The page as the app reads it again (and a few seconds later).
    let mut folder = Value::Null;
    let settled = wait_for(Duration::from_secs(8), || {
        let ids: Vec<String> = d.get("/api/browse?kind=releases")["items"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
        let Some(now) = ids.first() else { return false };
        folder = d.get(&format!("/api/release/{now}"))["folder"].clone();
        folder["shared"] == false
    });
    assert!(settled.is_some(), "the release still shows as shared after Stop sharing: {folder}");
    d.stop();
}

/// The download folder's public sharing is the `download_dir_shared` setting: the node sets the folder from it at each
/// start (settings::add_download_dir). The desktop Folders pane (FoldersPane.qml) changes the download folder's groups
/// with `library/add`, its public flag sent unchanged, then its public sharing with the setting: made private with a
/// group joined, it stays private after the next start.
#[test]
fn hunt_lib_download_folder_unshared_from_the_folders_pane_stays_unshared_after_a_restart() {
    let mut d = Daemon::start("");
    let dir = d.get("/api/settings")["download_dir"].clone();
    assert!(dir.is_string(), "{dir}");
    let shared = |d: &Daemon| {
        let folders = d.get("/api/library")["folders"].as_array().cloned().unwrap_or_default();
        folders.iter().find(|f| f["path"] == dir).map(|f| f["shared"].clone())
    };
    assert_eq!(shared(&d), Some(json!(true)), "the download folder, shared by default");

    // What the desktop pane sends on Share with, Everyone off, with a group joined: the groups (none picked here) with
    // the public flag as it is, then the setting.
    d.post("/api/library/add", json!({ "path": dir, "shared": true, "groups": [], "scan": false }));
    assert_eq!(shared(&d), Some(json!(true)), "the groups' change leaves the public flag");
    d.post("/api/settings", json!({ "download_dir_shared": false }));
    assert_eq!(shared(&d), Some(json!(false)), "unshared at once");

    d.restart();
    assert_eq!(shared(&d), Some(json!(false)), "the download folder is shared with everyone again after a restart");

    // And shared again the same way, it stays shared.
    d.post("/api/settings", json!({ "download_dir_shared": true }));
    assert_eq!(shared(&d), Some(json!(true)), "shared at once");
    d.restart();
    assert_eq!(shared(&d), Some(json!(true)), "the download folder is private again after a restart");
    d.stop();
}

/// The Folders pane (Android FoldersPane.ScanningSettings, desktop FoldersPane.qml) offers "Rescan every: Never" as
/// `rescan_minutes = 0`, as config.rs documents it. The watcher takes 0 as 100 ms (library/watch.rs): every library
/// folder is scanned again and again, for ever.
#[test]
#[ignore = "hunt: APPS-19"]
fn hunt_lib_rescan_never_does_not_rescan() {
    let d = Daemon::start("rescan_minutes = 0\nwatch = false\n");
    one_release(&d);
    let scanned = |d: &Daemon| d.get("/api/library")["folders"][0]["last_scan_ms"].clone();
    // The first scan, settled.
    let mut first = Value::Null;
    wait_for(Duration::from_secs(5), || {
        first = scanned(&d);
        d.get("/api/library")["folders"][0]["scanning"].is_null()
    });
    std::thread::sleep(Duration::from_secs(3));
    let later = scanned(&d);
    assert_eq!(first, later, "the folder was scanned again within 3 s with rescan set to never");
    d.stop();
}
