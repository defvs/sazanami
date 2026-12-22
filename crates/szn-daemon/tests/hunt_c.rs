//! Bug hunt, data area C (import, rip logs and checks): failing tests that show each finding, on a daemon run in
//! this process (no network) and synthetic rips of a fictional release. Each is ignored with its finding's id; run
//! them with `cargo test -p szn-daemon --test hunt_c -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::daemon::Daemon;
use serde_json::json;
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

/// The sample disc's tracks as a store download: no log, no cue, no HTOA.
fn digital() -> RipSpec {
    RipSpec {
        artist: "Velvet Lantern Ensemble".into(),
        album: "Tidewater Glass".into(),
        layout: Layout::Tracks,
        codec: Codec::FlacInternal,
        log: None,
        cue: false,
        htoa: None,
        ..sample_disc()
    }
}

// DATA-30.
/// Two files whose names differ only in case (a Linux folder) block signing; dropping one of them, which the
/// review offers, unblocks it, and taking it back blocks again.
#[test]
fn dropping_a_colliding_file_unblocks_signing() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join("Tidewater Glass"), &digital()).unwrap();
    std::fs::write(rip.dir.join("notes.txt"), b"one").unwrap();
    std::fs::write(rip.dir.join("NOTES.txt"), b"two").unwrap();
    if std::fs::read(rip.dir.join("notes.txt")).unwrap() == b"two" {
        eprintln!("skipped: this file system folds case, so the two names are one file");
        d.stop();
        return;
    }
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(v["blocked"], true, "the collision blocks: {}", v["findings"]);
    let v = d.post(&format!("/api/import/{id}/edit"), json!({ "drop": ["NOTES.txt"] }));
    assert_eq!(v["blocked"], false, "one of the two dropped, nothing collides any more: {}", v["findings"]);
    let v = d.post(&format!("/api/import/{id}/edit"), json!({ "undrop": ["NOTES.txt"] }));
    assert_eq!(v["blocked"], true, "taken back, the two collide again: {}", v["findings"]);
    let v = d.post(&format!("/api/import/{id}/edit"), json!({ "drop": ["notes.txt"] }));
    assert_eq!(v["blocked"], false, "{}", v["findings"]);
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert!(s["entry"].is_string(), "{s}");
    d.stop();
}

// DATA-43.
/// Edits of a signed import are refused, as tag edits are (they were accepted, and answered with a changed draft
/// nothing would use).
#[test]
fn edits_of_a_signed_import_are_refused() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join("Tidewater Glass"), &digital()).unwrap();
    let (id, _) = d.import(&rip.dir);
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert!(s["entry"].is_string(), "{s}");
    let msg = d.post_refused(&format!("/api/import/{id}/edit"), json!({ "set": { "title": "Other" } }), 400);
    assert!(msg.contains("signed"), "{msg}");
    d.stop();
}

// DATA-31.
/// A rip signed without its log is an "other" release; once the log is back in the folder, editing the record
/// (SPEC §12: the folder imported again, filled from the record) gives a CD with its log, and says so (the record's
/// kind "other" was carried over and refused on a draft with a TOC, failing the import). The reverse, a CD record
/// whose log is gone, is signed as "other".
#[test]
fn editing_a_record_after_adding_its_log() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join("Tidewater Glass"), &sample_disc()).unwrap();
    let log = rip.dir.join(rip.log.as_deref().unwrap());
    let aside = d.dir("aside").join("rip.log");
    std::fs::rename(&log, &aside).unwrap();
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["release"]["kind"], "other", "no log, no TOC: {v}");
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    let entry = s["entry"].as_str().unwrap().to_owned();
    std::fs::rename(&aside, &log).unwrap();
    let e = d.post("/api/import", json!({ "record": entry, "path": rip.dir }))["id"].as_u64().unwrap();
    let ev = d.wait_import(e);
    assert_eq!(ev["state"], "ready", "{ev}");
    assert_eq!(ev["release"]["kind"], "cd", "{ev}");
    let said = |v: &serde_json::Value, m: &str| v["findings"].as_array().unwrap().iter().any(|f| f["message"] == m);
    assert!(said(&ev, "The record said Other; with the log added, it is signed as a CD."), "{}", ev["findings"]);
    let name = rip.log.as_deref().unwrap();
    assert!(!ev["dropped"].as_array().unwrap().iter().any(|p| p == name), "the log is kept: {}", ev["dropped"]);
    let s = d.post(&format!("/api/import/{e}/sign"), json!({}));
    let cd = s["entry"].as_str().unwrap().to_owned();
    // The log gone again: the CD record is edited into an "other" one.
    std::fs::rename(&log, &aside).unwrap();
    let e = d.post("/api/import", json!({ "record": cd, "path": rip.dir }))["id"].as_u64().unwrap();
    let ev = d.wait_import(e);
    assert_eq!(ev["state"], "ready", "{ev}");
    assert_eq!(ev["release"]["kind"], "other", "{ev}");
    assert!(said(&ev, "The record said CD; with no usable log, it is signed as Other."), "{}", ev["findings"]);
    d.stop();
}

// DATA-32.
/// A panic in an import thread (here a debug build's overflow check, on an APE header claiming a frames length
/// near 2^64) fails the import instead of leaving it "running" for good, where `szn import` would wait with no end.
/// It also fails, by aborting the test, if a profile ever sets `panic = "abort"`.
#[test]
fn a_panic_in_the_importer_fails_the_import() {
    let d = Daemon::start("");
    let dir = d.dir("rips").join("Crash");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ape = Vec::new();
    ape.extend(b"MAC ");
    ape.extend(3990u16.to_le_bytes());
    ape.extend([0, 0]);
    for v in [52u32, 24, 0, 0, u32::MAX, u32::MAX, 0] {
        // Descriptor, header, seek table, WAV header and frames (64 bits) lengths, then the terminating data's.
        ape.extend(v.to_le_bytes());
    }
    ape.extend([0; 16]);
    ape.extend([0, 0, 0, 0]);
    for v in [1u32, 1, 1] {
        // Blocks per frame, final frame's blocks, total frames.
        ape.extend(v.to_le_bytes());
    }
    ape.extend(16u16.to_le_bytes());
    ape.extend(2u16.to_le_bytes());
    ape.extend(44100u32.to_le_bytes());
    ape.extend([0; 64]);
    std::fs::write(dir.join("01.ape"), &ape).unwrap();
    let (_, v) = d.import(&dir);
    if cfg!(debug_assertions) {
        assert_eq!(v["state"], "failed", "{v}");
        assert_eq!(v["error"], "reading the files failed (internal error)", "{v}");
    } else {
        assert_ne!(v["state"], "running", "{v}");
    }
    d.stop();
}
