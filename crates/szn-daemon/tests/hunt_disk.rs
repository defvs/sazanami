//! Many-node rerun (hunt-all), the disk: NODES-5 (a get with nothing to fetch skips the space check), NODES-9
//! (rebuilds slowed by syncs of `downloads.json`) and NODES-11 (the space check leaves out what the rebuild writes
//! from what the node holds).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::daemon::Daemon;
use common::wait_for;
use serde_json::{Value, json};
use szn_fixtures::{Codec, Layout, Rip, RipSpec, sample_disc, write_rip};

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

// NODES-11.
const GIB: u64 = 1 << 30;

/// A folder for a download's output on a file system whose free space stays put while the test runs: below
/// `/dev/shm` (a tmpfs) where there is one with 2 GiB free (a container's is often 64 MB), else in the temp dir.
fn quiet_dir() -> tempfile::TempDir {
    let shm = Path::new("/dev/shm");
    if shm.is_dir()
        && szn_sys::disk::free_space(shm).is_ok_and(|free| free >= 2 * GIB)
        && let Ok(d) = tempfile::Builder::new().prefix("szn-space-").tempdir_in(shm)
    {
        return d;
    }
    tempfile::tempdir().unwrap()
}

fn free_at(dir: &Path) -> u64 {
    szn_sys::disk::free_space(dir).unwrap()
}

/// A node holding an album of four noise tracks of 20 s (some 3.5 MB each), signed from a folder of its library:
/// the node, the record and the rip.
fn holding_an_album() -> (Daemon, String, Rip) {
    let a = Daemon::start_net("");
    let rips = a.dir("rips");
    let rip = write_rip(&rips.join("Album"), &szn_fixtures::album(1611, 4, 20)).unwrap();
    a.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    a.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = a.import(&rip.dir);
    let entry = a.post(&format!("/api/import/{imp}/sign"), json!({}))["entry"].as_str().unwrap().to_owned();
    (a, entry, rip)
}

/// The bytes of the rip's audio files of tracks `ns` (their `orig.size` in the record).
fn audio_size(rip: &Rip, ns: &[u8]) -> u64 {
    let files: std::collections::BTreeSet<&str> =
        rip.tracks.iter().filter(|t| ns.contains(&t.n)).map(|t| t.file.as_str()).collect();
    files.iter().map(|f| std::fs::metadata(rip.dir.join(f)).unwrap().len()).sum()
}

/// Sets `download_keep_free` so that `room` bytes are left in `out` over the 1 GiB margin, gets `entry` into `out`,
/// and returns the answer's status and body.
fn get_with_room(a: &Daemon, entry: &str, out: &Path, room: u64) -> (u16, Value) {
    get_with_room_as(a, json!({ "target": entry, "to": out }), out, room)
}

/// [`get_with_room`] with the get's body (`target`, `to` and its options).
fn get_with_room_as(a: &Daemon, body: Value, out: &Path, room: u64) -> (u16, Value) {
    let keep = free_at(out)
        .checked_sub(GIB + room)
        .unwrap_or_else(|| panic!("{} has less than 1 GiB and {room} bytes free", out.display()));
    a.post("/api/settings", json!({ "download_keep_free": keep }));
    let body = body.to_string();
    let r =
        a.raw("POST", "/api/get", &[("Authorization", &a.bearer()), ("Content-Type", "application/json")], Some(&body));
    (r.status, r.json())
}

fn listed(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect()
}

/// A `get` of a release the node holds whole writes the whole release into the output folder (the rebuild), though
/// it fetches nothing. The space check counts it: with room for half of it over the 1 GiB margin, the get is refused
/// up front and nothing is written; with room for it and a half, it is done. Before, the check counted only what is
/// fetched (nothing) and took the first get, which in the rerun's 1.2 GiB release failed on ENOSPC 9 s later.
#[test]
fn a_get_of_a_release_held_whole_needs_room_for_the_rebuild() {
    let (a, entry, rip) = holding_an_album();
    let size = audio_size(&rip, &[1, 2, 3, 4]);
    let out = quiet_dir();

    let (status, v) = get_with_room(&a, &entry, out.path(), size / 2);
    eprintln!("room for half of the release's {size} bytes: {status} {v}");
    assert_eq!(status, 400, "the get is refused: {v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("not enough free space") && e.contains("written from the library"), "{e}");
    assert!(!e.contains("the estimate"), "nothing is fetched: {e}");
    assert_eq!(a.get("/api/downloads")["downloads"], json!([]), "no job");
    assert!(listed(out.path()).is_empty(), "nothing written: {:?}", listed(out.path()));

    let (status, job) = get_with_room(&a, &entry, out.path(), size + size / 2);
    assert_eq!(status, 200, "room for the release and a half: {job}");
    assert_eq!(job["tracks_fetched"], 0, "{job:#}");
    let job = wait_end(&a, &job);
    assert_eq!(job["state"], "done", "{job:#}");
}

/// A ZIP `get` writes the release's files, then copies them into the ZIP beside them: twice the release at its
/// peak. With room for the release and a half (enough for the same get as files), the ZIP get is refused up front and
/// nothing is written; with room for twice the release and a half, it is done. Before, the check counted one copy.
#[test]
fn a_zip_get_needs_room_for_the_zip_too() {
    let (a, entry, rip) = holding_an_album();
    let size = audio_size(&rip, &[1, 2, 3, 4]);
    let out = quiet_dir();
    let zip = |room| get_with_room_as(&a, json!({ "target": entry, "to": out.path(), "zip": true }), out.path(), room);

    let (status, v) = zip(size + size / 2);
    eprintln!("room for the release's {size} bytes and a half: {status} {v}");
    assert_eq!(status, 400, "the ZIP get is refused: {v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("not enough free space") && e.contains("for the ZIP"), "{e}");
    assert_eq!(a.get("/api/downloads")["downloads"], json!([]), "no job");
    assert!(listed(out.path()).is_empty(), "nothing written: {:?}", listed(out.path()));

    let (status, job) = zip(2 * size + size / 2);
    assert_eq!(status, 200, "room for twice the release and a half: {job}");
    let job = wait_end(&a, &job);
    assert_eq!(job["state"], "done", "{job:#}");
    let written: Vec<_> =
        listed(out.path()).into_iter().filter(|p| p.extension().is_some_and(|x| x == "zip")).collect();
    assert_eq!(written.len(), 1, "one ZIP: {:?}", listed(out.path()));
}

/// A `get` of a release the node holds in part (tracks 1 and 2 here; 3 and 4 to fetch) needs 2 × the estimate of what
/// is fetched, plus the files the rebuild writes from the library. With room for 2 × the estimate and half of the
/// held files over the 1 GiB margin, the get is refused up front; with room for all of it and half of the held files
/// more, it starts. Before, the held files were left out and the first get started.
#[test]
fn a_get_of_a_release_held_in_part_needs_room_for_the_rebuild() {
    let (a, entry, rip) = holding_an_album();
    let (held, fetched) = (audio_size(&rip, &[1, 2]), audio_size(&rip, &[3, 4]));
    for t in rip.tracks.iter().filter(|t| t.n >= 3) {
        std::fs::remove_file(rip.dir.join(&t.file)).unwrap();
    }
    let out = quiet_dir();

    let (status, v) = get_with_room(&a, &entry, out.path(), 2 * fetched + held / 2);
    eprintln!("room for 2 × the {fetched} bytes fetched and half of the {held} held: {status} {v}");
    assert_eq!(status, 400, "the get is refused: {v}");
    let e = v["error"].as_str().unwrap();
    assert!(e.contains("2 × the estimate of") && e.contains("written from the library"), "{e}");
    assert_eq!(a.get("/api/downloads")["downloads"], json!([]), "no job");
    assert!(listed(out.path()).is_empty(), "nothing written: {:?}", listed(out.path()));

    let (status, job) = get_with_room(&a, &entry, out.path(), 2 * fetched + held + held / 2);
    assert_eq!(status, 200, "room for all of it and half of the held files more: {job}");
    assert_eq!((&job["tracks"], &job["tracks_fetched"]), (&json!(4), &json!(2)), "{job:#}");
    a.post(&format!("/api/downloads/{}/cancel", job["id"]), json!({}));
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
