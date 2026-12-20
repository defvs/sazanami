//! Bug hunt, data area, part A (writing downloads to disk). Each test is ignored and fails for the reason its
//! finding gives; run with `cargo test -p szn-daemon --test hunt_a -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::{Path, PathBuf};

use common::{have, library, rip, store_in};
use szn_daemon::library::LibraryConfig;

/// DATA-15 (half 2): a download written to `<library>/Queens of the Stone Age/...Like Clockwork/` (what the template
/// `%artist%/%album%/...` gives, see szn-audio/tests/hunt_a.rs) is scanned the way `rebuild_now` scans it (one file of
/// each folder written) and never indexed: the job says done, the release is not in the library, not shared, and is
/// offered for download again.
#[test]
#[ignore = "hunt: DATA-15"]
fn download_into_a_dot_named_album_folder_is_indexed() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let album = lib_dir.join("Queens of the Stone Age").join("...Like Clockwork");
    let r = rip(&album, "tracks-flac8-eac");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();

    // As rebuild_now: one written file per folder.
    let scan: Vec<PathBuf> = vec![album.join(&r.audio[0])];
    let rep = lib.scan_paths(&scan).unwrap();
    eprintln!("scan_paths: {rep:?}");
    let rel: PathBuf = Path::new("Queens of the Stone Age").join("...Like Clockwork").join(&r.audio[0]);
    let row = store.file(root, &rel, None).unwrap();
    assert!(row.is_some(), "{} is not indexed", rel.display());
}

/// DATA-28: `downloads.json` is replaced without a sync (`Jobs::save`: write, rename), so a power cut or a crash of
/// the system can leave it empty or cut short; `Jobs::open` then fails, `Net::start` fails with it, and `szn daemon`
/// does not start at all (run.rs `serve`: `spawn_blocking(start).await??`) until the file is deleted by hand.
#[test]
#[ignore = "hunt: DATA-28"]
fn an_empty_downloads_json_does_not_stop_the_node() {
    let t = tempfile::tempdir().unwrap();
    let path = t.path().join("downloads.json");
    std::fs::write(&path, b"").unwrap();
    let r = szn_daemon::net::jobs::Jobs::open(path);
    assert!(r.is_ok(), "{:#}", r.err().unwrap());
}
