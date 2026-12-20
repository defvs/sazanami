//! Bug hunt, data area, part A (writing downloads to disk). Each test is ignored and fails for the reason its
//! finding gives; run with `cargo test -p szn-daemon --test hunt_a -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::{Path, PathBuf};

use common::{have, library, rip, store_in};
use szn_daemon::library::LibraryConfig;

// DATA-15 (half 2).
/// A download with the template `%artist%/%album%/...` of the album "...Like Clockwork" is written to
/// `<library>/Queens of the Stone Age/．..Like Clockwork/` (its first `.` made full width, see szn-audio/tests/hunt_a.rs:
/// a folder `...Like Clockwork` is hidden, and the library never indexes it), and scanned the way `rebuild_now` scans
/// it (one file of each folder written): it is indexed.
#[test]
fn download_into_a_dot_named_album_folder_is_indexed() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let lib_dir = t.path().join("lib");
    let album = lib_dir.join("Queens of the Stone Age").join("\u{ff0e}..Like Clockwork");
    let r = rip(&album, "tracks-flac8-eac");
    let store = store_in(t.path());
    let lib = library(store.clone(), LibraryConfig::default());
    let root = lib.add(&lib_dir, true).unwrap();
    lib.scan(root).unwrap();

    // As rebuild_now: one written file per folder.
    let scan: Vec<PathBuf> = vec![album.join(&r.audio[0])];
    let rep = lib.scan_paths(&scan).unwrap();
    eprintln!("scan_paths: {rep:?}");
    let rel: PathBuf = Path::new("Queens of the Stone Age").join("\u{ff0e}..Like Clockwork").join(&r.audio[0]);
    let row = store.file(root, &rel, None).unwrap();
    assert!(row.is_some(), "{} is not indexed", rel.display());
}

// DATA-28.
/// An empty or cut-short `downloads.json` (a power cut or a crash of the system during a save) does not stop the node
/// from starting (`Jobs::open` is what `Net::start` calls): the file is moved aside to `downloads.json.bad` and the
/// jobs start empty.
#[test]
fn an_empty_downloads_json_does_not_stop_the_node() {
    for bytes in [&b""[..], b"[{\"id\":1,\"download\":7,\"rec"] {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join("downloads.json");
        std::fs::write(&path, bytes).unwrap();
        let r = szn_daemon::net::jobs::Jobs::open(path.clone());
        let jobs = r.unwrap_or_else(|e| panic!("{bytes:?}: {e:#}"));
        assert!(jobs.all().is_empty());
        assert!(!path.exists(), "moved aside");
        assert_eq!(std::fs::read(t.path().join("downloads.json.bad")).unwrap(), bytes);
        assert_eq!(jobs.clear().unwrap(), 0);
        assert_eq!(std::fs::read(&path).unwrap(), b"[]", "saved again");
    }
}
