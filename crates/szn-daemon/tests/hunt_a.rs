//! Bug hunt, data area, part A (writing downloads to disk). Each test is ignored and fails for the reason its
//! finding gives; run with `cargo test -p szn-daemon --test hunt_a -- --ignored`.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::daemon::Daemon;
use common::{have, library, rip, store_in, wait_for};
use serde_json::{Value, json};
use szn_daemon::library::LibraryConfig;
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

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
        assert!(jobs.clear().unwrap().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), b"[]", "saved again");
    }
}

/// How long joining or a download may take on a loaded machine.
const LONG: Duration = Duration::from_secs(120);

fn identity(d: &Daemon) -> String {
    d.get("/api/status")["identity"].as_str().unwrap().to_owned()
}

fn wait_group(d: &Daemon, id: &str, what: &str, cond: impl Fn(&Value) -> bool) {
    let mut v = Value::Null;
    let ok = wait_for(LONG, || {
        v = d.get(&format!("/api/groups/{id}"));
        cond(&v)
    });
    assert!(ok.is_some(), "{what}: {v:#}");
}

/// The founder `f` invites `m`, who joins; returns once each sees the other online.
fn joined(f: &Daemon, m: &Daemon, id: &str) {
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    m.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(m, id, "joins", |v| v["state"] == "joined");
    let (fk, mk) = (identity(f), identity(m));
    for (d, other) in [(f, &mk), (m, &fk)] {
        wait_group(d, id, "members online", |v| {
            v["members"].as_array().is_some_and(|l| l.iter().any(|x| x["key"] == other.as_str() && x["online"] == true))
        });
    }
}

/// The FLAC files below a folder.
fn flacs(dir: &Path) -> usize {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).fold(0, |n, p| {
        if p.is_dir() { n + flacs(&p) } else { n + usize::from(p.extension().is_some_and(|x| x == "flac")) }
    })
}

// DATA-21.
/// A track the library held when a download was planned (not fetched), whose file is deleted before the release is
/// rebuilt, is fetched then: the download ends with every track, none missing.
#[test]
fn a_held_track_gone_before_the_rebuild_is_fetched() {
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    joined(&f, &a, &id);
    // F signs an album for the group from a folder it does not share with the group yet: A's download waits.
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    f.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);

    // A holds track 1 in its library.
    let mine = a.dir("mine");
    let own = write_rip(&mine.join("Album"), &spec).unwrap();
    let one = own.tracks.iter().find(|t| t.n == 1).unwrap().file.clone();
    for file in own.audio.iter().filter(|x| **x != one) {
        std::fs::remove_file(own.dir.join(file)).unwrap();
    }
    a.post("/api/library/add", json!({ "path": mine, "shared": false, "groups": [], "scan": false }));
    a.post("/api/library/scan", json!({ "path": mine }));

    let job = a.post("/api/get", json!({ "target": entry }));
    let job_of = || {
        let list = a.get("/api/downloads")["downloads"].clone();
        list.as_array().unwrap().iter().find(|x| x["id"] == job["id"]).cloned().unwrap_or_default()
    };
    let mut d = Value::Null;
    let waits = wait_for(LONG, || {
        d = job_of();
        d["waiting"] == "not_held"
    });
    assert!(waits.is_some(), "{d:#}");
    let (tracks, fetched) = (d["tracks"].as_u64().unwrap(), d["tracks_fetched"].as_u64().unwrap());
    assert_eq!(fetched + 1, tracks, "track 1 is held, not fetched: {d:#}");

    // Its file goes; then F shares the folder with the group, and A's download goes on.
    std::fs::remove_file(own.dir.join(&one)).unwrap();
    f.post("/api/library/add", json!({ "path": rips, "groups": [id] }));
    let done = wait_for(LONG, || {
        d = job_of();
        matches!(d["state"].as_str(), Some("done" | "failed"))
    });
    assert!(done.is_some() && d["state"] == "done", "{d:#}");
    assert_eq!(d["missing"], json!([]), "{d:#}");
    let out = PathBuf::from(d["output"].as_str().unwrap());
    assert_eq!(flacs(&out), rip.audio.len(), "{d:#}");
}
