//! The watcher: changes are picked up within seconds when watching, by the periodic rescan when not; folders added
//! later are scanned. Needs the `flac` tool (skips without it).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::time::Duration;

use common::*;
use szn_daemon::library::{LibraryConfig, Watcher};

fn tracks(lib: &szn_daemon::library::Library) -> u64 {
    lib.status().unwrap().iter().map(|s| s.tracks).sum()
}

#[test]
fn watcher_picks_up_a_copied_file() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src");
    let r = rip(&src, "tracks-flac8-eac");
    let lib_dir = t.path().join("lib");
    std::fs::create_dir_all(lib_dir.join("Album")).unwrap();
    std::fs::copy(src.join(&r.audio[1]), lib_dir.join("Album/01.flac")).unwrap();
    let cfg = LibraryConfig {
        rescan_interval: Duration::from_secs(3600),
        watch: true,
        threads: 0,
        debounce: Duration::from_millis(300),
    };
    let lib = library(store_in(t.path()), cfg);
    lib.add(&lib_dir, true).unwrap();
    let w = Watcher::start(lib.clone()).unwrap();
    wait_for(Duration::from_secs(10), || tracks(&lib) == 1).expect("the first scan");
    assert!(lib.status().unwrap()[0].watch_error.is_none());

    std::fs::copy(src.join(&r.audio[2]), lib_dir.join("Album/02.flac")).unwrap();
    let took = wait_for(Duration::from_secs(5), || tracks(&lib) == 2).expect("the copied file within 5 s");
    eprintln!("a copied file was indexed {took:?} after the copy");
    let last = lib.status().unwrap()[0].last_report.clone().unwrap();
    assert!(!last.full, "only what changed was scanned: {last:?}");

    std::fs::remove_file(lib_dir.join("Album/01.flac")).unwrap();
    wait_for(Duration::from_secs(5), || tracks(&lib) == 1).expect("the deleted file within 5 s");

    // A folder added while the watcher runs is scanned and watched.
    let other = t.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::copy(src.join(&r.audio[3]), other.join("03.flac")).unwrap();
    lib.add(&other, false).unwrap();
    wait_for(Duration::from_secs(10), || tracks(&lib) == 2).expect("the added folder");
    std::fs::copy(src.join(&r.audio[0]), other.join("00.flac")).unwrap();
    wait_for(Duration::from_secs(5), || tracks(&lib) == 3).expect("a file copied into the added folder");
    drop(w);
}

#[test]
fn periodic_rescan_without_watching() {
    if !have("flac") {
        return;
    }
    let t = tempfile::tempdir().unwrap();
    let src = t.path().join("src");
    let r = rip(&src, "tracks-flac8-eac");
    let lib_dir = t.path().join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    let cfg = LibraryConfig {
        rescan_interval: Duration::from_secs(1),
        watch: false,
        threads: 2,
        debounce: Duration::from_millis(300),
    };
    let lib = library(store_in(t.path()), cfg);
    lib.add(&lib_dir, true).unwrap();
    let w = Watcher::start(lib.clone()).unwrap();
    wait_for(Duration::from_secs(5), || lib.status().unwrap()[0].last_scan_ms.is_some()).expect("the first scan");
    std::fs::copy(src.join(&r.audio[1]), lib_dir.join("01.flac")).unwrap();
    let took = wait_for(Duration::from_secs(6), || tracks(&lib) == 1).expect("the periodic rescan");
    eprintln!("picked up by the periodic rescan after {took:?}");
    assert!(lib.status().unwrap()[0].last_report.as_ref().unwrap().full);
    drop(w);
}
