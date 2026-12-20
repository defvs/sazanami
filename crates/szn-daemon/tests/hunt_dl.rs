//! Bug hunt (net, downloads): daemon-level findings of the `dl` reviewer. Each test is ignored with its finding's ID
//! and fails on the code it was written against.

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]
#![allow(dead_code)]

mod common;

use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use common::daemon::SLOW;
use common::wait_for;
use serde_json::{Value, json};
use szn_daemon::client::Client;
use szn_daemon::run::{ApiFile, Options};
use szn_daemon::state::{Paths, RootSource};
use szn_model::{BlobHash, VersionId};
use szn_net::dstore::DownloadStore;
use szn_net::{BlobSpec, DownloadSpec, DownloadState};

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

/// NET-7: a failed job's `szn-net` download is never removed. Its pieces stay in the download store, and once the job
/// is cleared (or after a restart, as finished jobs are not kept) `/api/downloads` lists the download as `orphaned`,
/// which the app shows as "Downloading", for good: no call takes it away (`cancel` wants a job). Here the job failed
/// because two runs of its rebuild were cut short (SPEC §10); a download failing on its own ends the same way.
#[test]
#[ignore = "hunt: NET-7"]
fn a_failed_download_is_not_left_downloading() {
    let tmp = tempdir("dl2");
    let data = tmp.path().join("data");
    let paths = Paths::new(&data);
    szn_daemon::state::init(&paths, RootSource::New { out: tmp.path().join("root.key"), passphrase: None }, None)
        .unwrap();
    // What a daemon killed twice while rebuilding leaves: the download fetched whole, the job `rebuilding`, two runs.
    let ds = DownloadStore::open(&data.join("net")).unwrap();
    let spec = DownloadSpec {
        label: "Artist - Album".into(),
        version: Some(VersionId([7; 32])),
        tracks: Vec::new(),
        blobs: vec![BlobSpec { hash: BlobHash([9; 32]), size: 3 << 20 }],
        peers: Vec::new(),
        preview: false,
    };
    let did = ds.create(&spec, 1_796_126_400_000).unwrap();
    ds.set_state(did, &DownloadState::Complete).unwrap();
    drop(ds);
    let downloads = tmp.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let job = json!({
        "id": 1, "download": did, "record": "aa".repeat(32), "version": "07".repeat(32), "title": "Artist - Album",
        "out_dir": downloads, "zip": false, "image": false, "apply_corrections": false, "replace": false,
        "state": "rebuilding", "output": null, "error": null, "missing": [], "notes": [],
        "tracks": 0, "tracks_fetched": 0, "files": 1, "files_fetched": 1, "bytes_total": 3 << 20,
        "started_ms": 1_796_126_400_000u64, "finished_ms": null, "fetched_ms": 1_796_126_460_000u64,
        "resumed_pieces": 0, "sources": {}, "rebuild_starts": 2,
    });
    std::fs::write(data.join("downloads.json"), serde_json::to_vec(&json!([job])).unwrap()).unwrap();
    let config = format!(
        "accuraterip = false\napi_listen = \"127.0.0.1:0\"\ndownload_dir = {}\nmdns = false\nupnp = false\n\
         p2p_listen = [\"/ip4/127.0.0.1/tcp/0\"]\nbootstrap = []\nsync_interval_secs = 5\nrelay_server = false\n",
        toml::Value::String(downloads.display().to_string())
    );
    std::fs::write(data.join("config.toml"), config).unwrap();

    let (thread, client) = launch(&data);
    let list = |c: &Client| -> Vec<Value> {
        c.get("/api/downloads").unwrap()["downloads"].as_array().cloned().unwrap_or_default()
    };
    let before = list(&client);
    let failed = before.iter().any(|v| v["id"] == 1 && v["state"] == "failed");
    client.post("/api/downloads/clear", &json!({})).unwrap();
    let after = list(&client);
    client.post("/api/shutdown", &json!({})).unwrap();
    thread.join().unwrap().unwrap();
    let left = DownloadStore::open(&data.join("net")).unwrap().ids(None).unwrap();

    assert!(failed, "the job fails at start: {before:#?}");
    let orphans: Vec<&Value> = after.iter().filter(|v| v["state"] == "orphaned").collect();
    assert!(
        orphans.is_empty(),
        "after the failed job was cleared, its download is listed as downloading: {orphans:#?}; the download store \
         still holds downloads {left:?}"
    );
}
