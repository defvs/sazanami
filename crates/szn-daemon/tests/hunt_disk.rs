//! Many-node rerun (hunt-all), the disk: NODES-5 (a get with nothing to fetch skips the space check) and NODES-9
//! (rebuilds slowed by syncs of `downloads.json`).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

const LONG: Duration = Duration::from_secs(120);

fn wait_group(d: &Daemon, id: &str, what: &str, cond: impl Fn(&Value) -> bool) -> Value {
    let mut v = Value::Null;
    let ok = wait_for(LONG, || {
        v = d.get(&format!("/api/groups/{id}"));
        cond(&v)
    });
    assert!(ok.is_some(), "{what}: {v:#}");
    v
}

/// Waits until job `job` of `d` is `done`, `failed` or `cancelled`; returns it.
fn wait_end(d: &Daemon, job: &Value) -> Value {
    let mut j = Value::Null;
    let ended = wait_for(LONG, || {
        let list = d.get("/api/downloads")["downloads"].clone();
        j = list.as_array().unwrap().iter().find(|x| x["id"] == job["id"]).cloned().unwrap_or_default();
        matches!(j["state"].as_str(), Some("done" | "failed" | "cancelled"))
    });
    assert!(ended.is_some(), "the download does not end: {j:#}");
    j
}

// NODES-5.
/// A `get` of a release whose tracks the node all holds (nothing to fetch) is refused up front when its output folder
/// lacks the space (here `download_keep_free` asks for more than any disk has), as a get that fetches is: it does not
/// start a rebuild that writes the release and fails on a full disk.
#[test]
fn a_get_with_nothing_to_fetch_is_refused_for_space() {
    let a = Daemon::start_net("download_keep_free = 1000000000000000000\n");
    let rips = a.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    a.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    a.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = a.import(&rip.dir);
    let entry = a.post(&format!("/api/import/{imp}/sign"), json!({}))["entry"].as_str().unwrap().to_owned();

    let e = a.post_refused("/api/get", json!({ "target": entry }), 400);
    assert!(e.contains("not enough free space"), "{e}");
    assert_eq!(a.get("/api/downloads")["downloads"], json!([]), "no job");
    let out = a.tmp.path().join("downloads");
    let written: Vec<_> = std::fs::read_dir(&out).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    assert!(written.is_empty(), "nothing written: {written:?}");
}

// NODES-9.
/// A download writes its job to `downloads.json` (each write synced) only for what a crash must not lose: the new job,
/// the start of its rebuild and its end. Its counters and its state `rebuilding` go with the next of these. Before, they
/// were each a synced write too, 7 for one download; on a busy disk, where a sync takes from a tenth of a second to
/// seconds, the rebuilds took several times as long as without them, and ended together.
#[test]
fn a_download_writes_its_job_three_times() {
    use notify::Watcher as _;

    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    a.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(&a, &id, "A joins", |v| v["state"] == "joined");
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    f.post("/api/library/add", json!({ "path": rips, "groups": ["band"], "scan": false }));
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);

    // Each write of the jobs makes `downloads.json.tmp` anew (then renames it over `downloads.json`).
    let writes = Arc::new(AtomicUsize::new(0));
    let w = writes.clone();
    let mut watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        if let Ok(ev) = ev
            && matches!(ev.kind, notify::EventKind::Create(_))
            && ev.paths.iter().any(|p| p.file_name().is_some_and(|n| n == "downloads.json.tmp"))
        {
            w.fetch_add(1, Ordering::SeqCst);
        }
    })
    .unwrap();
    watcher.watch(&a.data, notify::RecursiveMode::NonRecursive).unwrap();

    let job = wait_end(&a, &a.post("/api/get", json!({ "target": entry })));
    assert_eq!(job["state"], "done", "{job:#}");
    // The last write may still be on its way once the job reads `done`.
    wait_for(Duration::from_secs(20), || writes.load(Ordering::SeqCst) >= 3);
    std::thread::sleep(Duration::from_secs(1));
    let n = writes.load(Ordering::SeqCst);
    assert_eq!(n, 3, "downloads.json written {n} times for one download (the job, its rebuild's start, its end)");
}
