//! Bug hunt (net, downloads): daemon-level findings of the `dl` reviewer. Each test is ignored with its finding's ID
//! and fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code)]

mod common;

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::Duration;

use common::daemon::{Daemon, SLOW};
use common::wait_for;
use serde_json::{Value, json};
use szn_daemon::client::Client;
use szn_daemon::run::{ApiFile, Options};
use szn_daemon::state::{Paths, RootSource};
use szn_model::{BlobHash, PcmFormat, PcmId, TrackShape, VersionId};
use szn_net::dstore::DownloadStore;
use szn_net::{BlobSpec, DownloadSpec, DownloadState, TrackSpec};

/// Where the data dirs go: `SZN_TEST_DIR` (local disk), else the system's temp folder.
fn tempdir(name: &str) -> tempfile::TempDir {
    let base: PathBuf =
        std::env::var_os("SZN_TEST_DIR").filter(|d| !d.is_empty()).map(Into::into).unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&base).unwrap();
    tempfile::Builder::new().prefix(&format!("{name}-")).tempdir_in(base).unwrap()
}

/// Starts a daemon with the network on `data`; returns once its API answers.
fn launch(data: &Path) -> (JoinHandle<anyhow::Result<()>>, Client) {
    let opts = Options {
        data_dir: data.to_owned(),
        config: None,
        listen: Some("127.0.0.1:0".parse().unwrap()),
        embedded: None,
        system_backup: None,
        backup_every: None,
    };
    let thread = std::thread::Builder::new()
        .name("daemon".into())
        .spawn(move || szn_daemon::run::run(opts, szn_daemon::net::starter()))
        .unwrap();
    let api = Paths::new(data).api();
    let up = wait_for(SLOW, || api.exists() || thread.is_finished());
    assert!(!thread.is_finished(), "the daemon stopped at start");
    assert!(up.is_some(), "no api.json after {SLOW:?}");
    let _: ApiFile = serde_json::from_slice(&std::fs::read(&api).unwrap()).unwrap();
    (thread, Client::for_data_dir(data).unwrap())
}

/// A new node whose download store holds one download of `spec` in `state`, and whose `downloads.json` holds job 1 of
/// it (`fields` over a job of the record `aa…`, which the node does not hold); returns its data dir.
fn node_with_job(tmp: &Path, spec: &DownloadSpec, state: DownloadState, fields: Value) -> PathBuf {
    let data = tmp.join("data");
    let paths = Paths::new(&data);
    szn_daemon::state::init(&paths, RootSource::New { out: tmp.join("root.key"), passphrase: None }, None).unwrap();
    let ds = DownloadStore::open(&data.join("net")).unwrap();
    let did = ds.create(spec, 1_796_126_400_000).unwrap();
    ds.set_state(did, &state).unwrap();
    drop(ds);
    let downloads = tmp.join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let mut job = json!({
        "id": 1, "download": did, "record": "aa".repeat(32), "version": spec.version.unwrap().to_hex(),
        "title": spec.label, "out_dir": downloads, "zip": false, "image": false, "apply_corrections": false,
        "replace": false, "state": "running", "output": null, "error": null, "missing": [], "notes": [],
        "tracks": spec.tracks.len(), "tracks_fetched": spec.tracks.len(), "files": spec.blobs.len(),
        "files_fetched": spec.blobs.len(), "bytes_total": spec.estimate(), "started_ms": 1_796_126_400_000u64,
        "finished_ms": null, "fetched_ms": null, "resumed_pieces": 0, "sources": {},
    });
    for (k, v) in fields.as_object().unwrap() {
        job[k] = v.clone();
    }
    std::fs::write(data.join("downloads.json"), serde_json::to_vec(&json!([job])).unwrap()).unwrap();
    let config = format!(
        "accuraterip = false\napi_listen = \"127.0.0.1:0\"\ndownload_dir = {}\nmdns = false\nupnp = false\n\
         p2p_listen = [\"/ip4/127.0.0.1/tcp/0\"]\nbootstrap = []\nsync_interval_secs = 5\nrelay_server = false\n",
        toml::Value::String(downloads.display().to_string())
    );
    std::fs::write(data.join("config.toml"), config).unwrap();
    data
}

/// A release of one 3 MiB file.
fn blob_spec() -> DownloadSpec {
    DownloadSpec {
        label: "Artist - Album".into(),
        version: Some(VersionId([7; 32])),
        tracks: Vec::new(),
        blobs: vec![BlobSpec { hash: BlobHash([9; 32]), size: 3 << 20 }],
        peers: Vec::new(),
        preview: false,
    }
}

fn list(c: &Client) -> Vec<Value> {
    c.get("/api/downloads").unwrap()["downloads"].as_array().cloned().unwrap_or_default()
}

/// Waits until job 1 reads `failed`; returns the list then.
fn wait_failed(c: &Client) -> Vec<Value> {
    let mut l = Vec::new();
    let failed = wait_for(SLOW, || {
        l = list(c);
        l.iter().any(|v| v["id"] == 1 && v["state"] == "failed")
    });
    assert!(failed.is_some(), "the job does not fail: {l:#?}");
    l
}

fn stop(thread: JoinHandle<anyhow::Result<()>>, client: &Client) {
    client.post("/api/shutdown", &json!({})).unwrap();
    thread.join().unwrap().unwrap();
}

/// What the download store holds once the daemon has stopped.
fn left(data: &Path) -> Vec<i64> {
    DownloadStore::open(&data.join("net")).unwrap().ids(None).unwrap()
}

/// NET-7: a failed job's `szn-net` download is never removed. Its pieces stay in the download store, and once the job
/// is cleared (or after a restart, as finished jobs are not kept) `/api/downloads` lists the download as `orphaned`,
/// which the app shows as "Downloading", for good: no call takes it away (`cancel` wants a job). Here the job failed
/// because two runs of its rebuild were cut short (SPEC §10); a download failing on its own ends the same way.
#[test]
fn a_failed_download_is_not_left_downloading() {
    let tmp = tempdir("dl2");
    // What a daemon killed twice while rebuilding leaves: the download fetched whole, the job `rebuilding`, two runs.
    let fields = json!({ "state": "rebuilding", "fetched_ms": 1_796_126_460_000u64, "rebuild_starts": 2 });
    let data = node_with_job(tmp.path(), &blob_spec(), DownloadState::Complete, fields);

    let (thread, client) = launch(&data);
    let before = list(&client);
    let failed = before.iter().any(|v| v["id"] == 1 && v["state"] == "failed");
    client.post("/api/downloads/clear", &json!({})).unwrap();
    let after = list(&client);
    stop(thread, &client);
    let left = left(&data);

    assert!(failed, "the job fails at start: {before:#?}");
    let orphans: Vec<&Value> = after.iter().filter(|v| v["state"] == "orphaned").collect();
    assert!(
        orphans.is_empty(),
        "after the failed job was cleared, its download is listed as downloading: {orphans:#?}; the download store \
         still holds downloads {left:?}"
    );
    assert!(left.is_empty(), "the download store still holds downloads {left:?}");
}

/// NET-7 (DATA-25): a rebuild that fails (here its record is gone) leaves the job `failed` with every fetched piece in
/// the download store. Finished jobs are not kept across a restart, so the next start lists the download as `orphaned`
/// ("Downloading") for good, its pieces never freed. NODES-4: the failed job showed none of its bytes done.
#[test]
fn a_failed_rebuild_does_not_keep_its_pieces_for_good() {
    let tmp = tempdir("dl2");
    let fields = json!({ "state": "rebuilding", "fetched_ms": 1_796_126_460_000u64, "rebuild_starts": 0 });
    let data = node_with_job(tmp.path(), &blob_spec(), DownloadState::Complete, fields);

    let (thread, client) = launch(&data);
    let failed = wait_failed(&client);
    stop(thread, &client);
    let (thread, client) = launch(&data);
    let after = list(&client);
    stop(thread, &client);
    let left = left(&data);

    let job = failed.iter().find(|v| v["id"] == 1).unwrap();
    assert!(job["error"].as_str().is_some_and(|e| !e.is_empty()), "the rebuild fails with an error: {job:#}");
    assert!(after.is_empty(), "after a restart the failed rebuild's download is still listed: {after:#?}");
    assert!(left.is_empty(), "after a restart the download store still holds downloads {left:?}");
    assert_eq!(job["bytes_done"], job["bytes_total"], "every piece came: {job:#}");
}

/// NET-14: a track whose download failed plays as "waiting" or "arriving" for good: `/api/play` takes `failed` from
/// previews only, so the app waits for pieces that never come. NET-7 for a download that fails on its own: after
/// `clear`, it is listed `orphaned`.
#[test]
fn a_track_of_a_failed_download_plays_as_failed() {
    let tmp = tempdir("dl2");
    let pcm = PcmId([5; 32]);
    let shape = TrackShape { pcm_id: pcm, format: PcmFormat { rate: 44_100, bits: 16, channels: 2 }, frames: 441_000 };
    let spec = DownloadSpec { tracks: vec![TrackSpec { shape, orig_size: None }], blobs: Vec::new(), ..blob_spec() };
    // A download that failed: its job, `running`, learns it at start.
    let why = DownloadState::Failed("storing blobs: no space left on device".into());
    let data = node_with_job(tmp.path(), &spec, why, json!({}));

    let (thread, client) = launch(&data);
    wait_failed(&client);
    let state = client.get(&format!("/api/play/{}/state", pcm.to_hex())).unwrap();
    client.post("/api/downloads/clear", &json!({})).unwrap();
    let after = list(&client);
    stop(thread, &client);
    let left = left(&data);

    assert_eq!(state["state"], "failed", "a track of the failed download: {state:#}");
    assert!(state["error"].as_str().is_some_and(|e| e.contains("no space")), "{state:#}");
    assert!(after.is_empty(), "after the failed job was cleared: {after:#?}");
    assert!(left.is_empty(), "the download store still holds downloads {left:?}");
}

/// NET-7 (NODES-4): a failed job can be cancelled, and its pieces go. Before, `cancel` answered "download 1 is failed"
/// and nothing removed them while the daemon ran.
#[test]
fn a_failed_download_can_be_cancelled() {
    let tmp = tempdir("dl2");
    let why = DownloadState::Failed("storing blobs: no space left on device".into());
    let data = node_with_job(tmp.path(), &blob_spec(), why, json!({}));

    let (thread, client) = launch(&data);
    wait_failed(&client);
    let cancelled = client.post("/api/downloads/1/cancel", &json!({})).map_err(|e| format!("{e:#}"));
    let after = list(&client);
    stop(thread, &client);
    let left = left(&data);

    assert_eq!(cancelled, Ok(json!({ "cancelled": 1 })), "cancelling the failed job");
    let job = after.iter().find(|v| v["id"] == 1).cloned().unwrap_or_default();
    assert_eq!(job["state"], "cancelled", "{job:#}");
    assert!(left.is_empty(), "the download store still holds downloads {left:?}");
}

/// How long a group's joining, or a download between two nodes, may take on a loaded machine.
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

/// Makes a folder writable again when dropped.
#[cfg(unix)]
struct Writable(PathBuf);

#[cfg(unix)]
impl Drop for Writable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// NET-7 (NODES-4): A's rebuild fails with every piece fetched (its group folder takes no new file, as when the disk is
/// full), and the job keeps its pieces. A new `get` of the record uses them and is done; then nothing of either is left
/// in the download store. Before, the retry's cleanup freed nothing: the failed download still listed the same pieces.
#[cfg(unix)]
#[test]
fn a_retry_leaves_no_pieces_behind() {
    use std::os::unix::fs::PermissionsExt;
    use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    a.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(&a, &id, "A joins", |v| v["state"] == "joined");
    // F signs an album for the group from a folder it shares with the group.
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    f.post("/api/library/add", json!({ "path": rips, "groups": ["band"], "scan": false }));
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    let g = wait_group(&a, &id, "A holds the record", |v| v["records"] == 1 && v["folder"].is_string());

    // A's group folder, where its downloads of the group go, takes no new file.
    let folder = PathBuf::from(g["folder"].as_str().unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let writable = Writable(folder.clone());
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    if std::fs::write(folder.join(".probe"), b"").is_ok() {
        eprintln!("skipped: {} stays writable (run as root?)", folder.display());
        return;
    }
    let first = wait_end(&a, &a.post("/api/get", json!({ "target": entry })));
    let store = DownloadStore::open(&a.data.join("groups").join(&id).join("net")).unwrap();
    let kept = store.content_count().unwrap();
    drop(writable);
    let second = wait_end(&a, &a.post("/api/get", json!({ "target": entry })));
    let (left, content) = (store.ids(None).unwrap(), store.content_count().unwrap());

    assert_eq!(first["state"], "failed", "{first:#}");
    assert!(kept > 0, "the failed job keeps its pieces");
    assert_eq!(second["state"], "done", "{second:#}");
    assert!(
        left.is_empty() && content == 0,
        "after the retry the download store holds downloads {left:?} and {content} files' or tracks' pieces"
    );
    assert_eq!(first["bytes_done"], first["bytes_total"], "every piece came: {first:#}");
}

/// The files this process holds open under `dir`, removed ones too.
#[cfg(target_os = "linux")]
fn open_under(dir: &Path) -> Vec<PathBuf> {
    let fds = std::fs::read_dir("/proc/self/fd").unwrap();
    fds.filter_map(|e| std::fs::read_link(e.ok()?.path()).ok()).filter(|p| p.starts_with(dir)).collect()
}

/// NET-8: A leaves a group while a `get` of one of its records is prepared (fetching the record's tags snapshot, over
/// 1 MiB so feed sync did not bring it, from a member gone). The `get` then starts its download on the group's stopped
/// node. It does not run on there (it stops when the node is let go, right after the `get` answers), but the job read
/// "the node of the group Band is not running", not what leaving says of the group's other downloads.
#[cfg(target_os = "linux")]
#[test]
fn leaving_a_group_while_a_get_is_prepared_leaves_no_download_running() {
    use std::process::Command;
    use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

    if Command::new("metaflac").arg("--version").output().is_err() {
        eprintln!("skipped: no metaflac");
        return;
    }
    let f = Daemon::start_net("");
    let a = Daemon::start_net("");
    let id = f.post("/api/groups", json!({ "name": "Band" }))["id"].as_str().unwrap().to_owned();
    let inv = f.post(&format!("/api/groups/{id}/invite"), json!({ "name": "Alice" }));
    a.post("/api/groups/join", json!({ "link": inv["link"] }));
    wait_group(&a, &id, "A joins", |v| v["state"] == "joined");
    // F signs an album for the group whose tags snapshot is over 1 MiB (two long tags in one file; `metaflac` takes
    // at most 1 MB a tag).
    let rips = f.dir("rips");
    let spec = RipSpec { log: None, cue: false, layout: Layout::Tracks, codec: Codec::FlacInternal, ..sample_disc() };
    let rip = write_rip(&rips.join("Album"), &spec).unwrap();
    let text = f.dir("tags").join("text.txt");
    std::fs::write(&text, "la ".repeat(200_000)).unwrap();
    let tags = ["LYRICS", "COMMENT"].map(|t| format!("--set-tag-from-file={t}={}", text.display()));
    assert!(Command::new("metaflac").args(tags).arg(rip.dir.join(&rip.audio[0])).status().unwrap().success());
    f.post("/api/library/add", json!({ "path": rips, "shared": false, "groups": [], "scan": false }));
    f.post("/api/library/scan", json!({ "path": rips }));
    let (imp, _) = f.import(&rip.dir);
    let entry =
        f.post(&format!("/api/import/{imp}/sign"), json!({ "group": id }))["entry"].as_str().unwrap().to_owned();
    wait_group(&a, &id, "A holds the record", |v| v["records"] == 1);

    // F goes: A's `get` waits for the snapshot (2 minutes at most).
    f.stop();
    let client = Client::for_data_dir(&a.data).unwrap();
    let get = std::thread::spawn(move || client.post("/api/get", &json!({ "target": entry })).unwrap());
    let mut list = Value::Null;
    let fetching = wait_for(LONG, || {
        list = a.get("/api/downloads")["downloads"].clone();
        list.as_array().unwrap().iter().any(|d| d["state"] == "orphaned")
    });
    assert!(fetching.is_some(), "A's `get` does not fetch the tags snapshot: {list:#}");
    // The group's node holds its download store open (a download running there would too).
    let groups = a.data.join("groups").join(&id).canonicalize().unwrap();
    let held = open_under(&groups);
    assert!(held.iter().any(|p| p.ends_with("net/downloads.sqlite")), "{held:?}");

    // A leaves the group meanwhile.
    a.post(&format!("/api/groups/{id}/leave"), json!({}));
    let job = get.join().unwrap();
    let mut open = Vec::new();
    let closed = wait_for(Duration::from_secs(20), || {
        open = open_under(&groups);
        open.is_empty()
    });
    let after = wait_end(&a, &job);

    assert!(closed.is_some(), "a download runs on the group's stopped node, holding {open:?}");
    assert_eq!(after["state"], "failed", "{after:#}");
    assert_eq!(after["error"], "this node left the group Band", "{after:#}");
}
