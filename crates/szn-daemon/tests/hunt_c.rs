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

/// Two files whose names differ only in case (a Linux folder) block signing; dropping one of them, which the
/// review offers, must unblock it. The blocking finding is made once at import and never looked at again.
#[test]
#[ignore = "hunt: DATA-30"]
fn dropping_a_colliding_file_unblocks_signing() {
    let d = Daemon::start("");
    let rip = write_rip(&d.dir("rips").join("Tidewater Glass"), &digital()).unwrap();
    std::fs::write(rip.dir.join("notes.txt"), b"one").unwrap();
    std::fs::write(rip.dir.join("NOTES.txt"), b"two").unwrap();
    let (id, v) = d.import(&rip.dir);
    assert_eq!(v["state"], "ready", "{v}");
    assert_eq!(v["blocked"], true, "the collision blocks: {}", v["findings"]);
    let v = d.post(&format!("/api/import/{id}/edit"), json!({ "drop": ["NOTES.txt"] }));
    assert_eq!(v["blocked"], false, "one of the two dropped, nothing collides any more: {}", v["findings"]);
    let s = d.post(&format!("/api/import/{id}/sign"), json!({}));
    assert!(s["entry"].is_string(), "{s}");
    d.stop();
}

/// Edits of a signed import are refused, as tag edits are; `edit` accepts them, answers with the changed draft,
/// and nothing ever uses it.
#[test]
#[ignore = "hunt: DATA-43"]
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

/// A rip signed without its log is an "other" release; once the log is back in the folder, editing the record
/// (SPEC §12: the folder imported again, filled from the record) fails the whole import: the record's `kind`
/// "other" is refused on a draft that now has a TOC, and a failed import cannot be edited.
#[test]
#[ignore = "hunt: DATA-31"]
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
    d.stop();
}
