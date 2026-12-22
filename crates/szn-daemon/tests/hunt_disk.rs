//! Many-node rerun (hunt-all), the disk: NODES-5 (a get with nothing to fetch skips the space check).

#![allow(clippy::disallowed_methods, reason = "tests: plain files on the host")]

mod common;

use common::daemon::Daemon;
use serde_json::json;
use szn_fixtures::{Codec, Layout, RipSpec, sample_disc, write_rip};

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
